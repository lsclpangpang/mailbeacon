//! Incremental MIME metadata. Entries never imply that the source bytes are still cached.
use crate::{
    mail_ref::{MessageRef, namespace},
    search_index::SearchTarget,
};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mailbeacon_parser::MimeHeaders;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

pub const PARSER_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub source: MessageRef,
    pub part_id: usize,
    pub raw_hash: String,
    pub parser_version: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    #[serde(flatten)]
    pub reference: AttachmentRef,
    pub filename: String,
    pub mime: String,
    pub size: usize,
    pub sender: String,
    pub message_date: i64,
    pub availability: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Query {
    pub targets: Vec<SearchTarget>,
    pub query: String,
    pub kind: String,
    pub sender: String,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub page_size: usize,
    pub cursor: Option<String>,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            targets: vec![],
            query: String::new(),
            kind: "all".into(),
            sender: String::new(),
            after: None,
            before: None,
            page_size: 100,
            cursor: None,
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub account_id: String,
    pub receive_epoch: u64,
    pub folder: String,
    pub indexed_messages: u64,
    pub parsed_messages: u64,
    pub attachment_count: u64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub items: Vec<Item>,
    pub coverage: Vec<Coverage>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub revision: u64,
    pub catalog_incomplete: Vec<String>,
}
#[derive(Serialize, Deserialize)]
struct Cursor {
    revision: u64,
    mail_revision: u64,
    fingerprint: String,
    offset: usize,
}

/// Hash the exact raw MIME bytes, before parser normalization.
pub fn raw_hash(raw: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, raw)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Add an independent schema and clean metadata when its exact mail snapshot disappears.
pub fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS attachment_metadata (
      account_id TEXT NOT NULL, receive_epoch INTEGER NOT NULL, storage_account TEXT NOT NULL,
      folder TEXT NOT NULL, uid_validity INTEGER NOT NULL, uid INTEGER NOT NULL, part_id INTEGER NOT NULL,
      filename TEXT NOT NULL,mime TEXT NOT NULL,sender TEXT NOT NULL,message_date INTEGER NOT NULL,item TEXT NOT NULL,
      PRIMARY KEY(account_id,receive_epoch,folder,uid_validity,uid,part_id));
      CREATE TABLE IF NOT EXISTS attachment_sources (
      storage_account TEXT NOT NULL,folder TEXT NOT NULL,uid_validity INTEGER NOT NULL,uid INTEGER NOT NULL,
      raw_hash TEXT NOT NULL,parser_version INTEGER NOT NULL,
      PRIMARY KEY(storage_account,folder,uid_validity,uid));
      CREATE INDEX IF NOT EXISTS attachment_metadata_source ON attachment_metadata(storage_account,folder,uid_validity,uid);
      CREATE TABLE IF NOT EXISTS attachment_revision (id INTEGER PRIMARY KEY CHECK(id=1),revision INTEGER NOT NULL);
      INSERT OR IGNORE INTO attachment_revision VALUES(1,0);
      CREATE TRIGGER IF NOT EXISTS attachment_mail_removed AFTER DELETE ON mail_index BEGIN
      DELETE FROM attachment_metadata WHERE storage_account=OLD.account_id AND folder=OLD.folder AND uid_validity=OLD.uid_validity AND uid=OLD.uid;
      DELETE FROM attachment_sources WHERE storage_account=OLD.account_id AND folder=OLD.folder AND uid_validity=OLD.uid_validity AND uid=OLD.uid;
      UPDATE attachment_revision SET revision=revision+1 WHERE id=1; END;
      INSERT OR IGNORE INTO productivity_migrations VALUES ('attachment-metadata-v1');")?;
    Ok(())
}

/// Parse ordinary attachments while retaining the parser's original index for existing actions.
pub fn parse(source: &MessageRef, raw: &[u8], fallback_date: i64) -> Result<Vec<Item>> {
    source.validate()?;
    if raw.len() > crate::body_store::MAX_FILE {
        bail!("邮件超过附件元数据解析上限");
    }
    parse_with_hash(source, raw, fallback_date, &raw_hash(raw))
}

fn parse_with_hash(
    source: &MessageRef,
    raw: &[u8],
    fallback_date: i64,
    hash: &str,
) -> Result<Vec<Item>> {
    let fixed = crate::mime::fix_headers(raw);
    let message = crate::mime::parse(&fixed)?;
    Ok(parse_from_message(source, &message, fallback_date, hash))
}

/// Extract attachment metadata from an already-parsed MIME message (avoids double parsing and keeps heavy CPU work outside DB locks).
pub(crate) fn parse_from_message(
    source: &MessageRef,
    message: &mailbeacon_parser::Message<'_>,
    fallback_date: i64,
    hash: &str,
) -> Vec<Item> {
    let sender = message
        .from()
        .map(|a| {
            a.iter()
                .map(|p| {
                    format!(
                        "{} <{}>",
                        p.name.as_deref().unwrap_or(""),
                        p.address.as_deref().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let date = message
        .date()
        .map(|d| d.to_timestamp() * 1000)
        .unwrap_or(fallback_date);
    let mut items = Vec::new();
    for (part_id, part) in message.attachments().enumerate() {
        let disposition = part.content_disposition().map(|d| d.ctype());
        if disposition.is_some_and(|d| d.eq_ignore_ascii_case("inline"))
            || (part.content_id().is_some()
                && !disposition.is_some_and(|d| d.eq_ignore_ascii_case("attachment")))
        {
            continue;
        }
        let filename = part
            .attachment_name()
            .map(str::to_string)
            .unwrap_or_else(|| format!("附件{}", part_id + 1));
        let mime = part
            .content_type()
            .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")))
            .unwrap_or_else(|| "application/octet-stream".into());
        items.push(Item {
            reference: AttachmentRef {
                source: source.clone(),
                part_id,
                raw_hash: hash.to_string(),
                parser_version: PARSER_VERSION,
            },
            filename,
            mime,
            size: part.len(),
            sender: sender.clone(),
            message_date: date,
            availability: "unknown".into(),
        });
    }
    items
}

/// Persist pre-parsed attachment metadata inside the caller's transaction without hashing or MIME parsing under lock.
pub(crate) fn replace_prepared(
    conn: &Connection,
    source: &MessageRef,
    hash: &str,
    items: &[Item],
) -> Result<bool> {
    source.validate()?;
    let key = namespace(&source.account_id, source.receive_epoch);
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM mail_index i JOIN mail_index_meta m ON i.account_id=m.account_id AND i.folder=m.folder AND i.uid_validity=m.uid_validity WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3 AND i.uid=?4)",
        params![key, source.folder, source.uid_validity, source.uid],
        |r| r.get(0),
    )?;
    if !exists {
        bail!("原邮件快照已失效，未建立附件索引");
    }
    let previous: Option<(String, u32)> = conn
        .query_row(
            "SELECT raw_hash,parser_version FROM attachment_sources WHERE storage_account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
            params![key, source.folder, source.uid_validity, source.uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if previous
        .as_ref()
        .is_some_and(|(h, v)| h == hash && *v == PARSER_VERSION)
    {
        return Ok(false);
    }
    conn.execute(
        "DELETE FROM attachment_metadata WHERE storage_account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
        params![key, source.folder, source.uid_validity, source.uid],
    )?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO attachment_metadata VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
    )?;
    for item in items {
        insert.execute(params![
            source.account_id,
            source.receive_epoch,
            key,
            source.folder,
            source.uid_validity,
            source.uid,
            item.reference.part_id as i64,
            item.filename,
            item.mime,
            item.sender,
            item.message_date,
            serde_json::to_string(item)?
        ])?;
    }
    conn.execute(
        "INSERT OR REPLACE INTO attachment_sources VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            key,
            source.folder,
            source.uid_validity,
            source.uid,
            hash,
            PARSER_VERSION
        ],
    )?;
    conn.execute(
        "UPDATE attachment_revision SET revision=revision+1 WHERE id=1",
        [],
    )?;
    Ok(true)
}

/// Replace one proven message's metadata inside the caller's database transaction.
pub fn replace(
    conn: &Connection,
    source: &MessageRef,
    raw: &[u8],
    fallback_date: i64,
) -> Result<bool> {
    source.validate()?;
    if raw.len() > crate::body_store::MAX_FILE {
        bail!("邮件超过附件元数据解析上限");
    }
    let key = namespace(&source.account_id, source.receive_epoch);
    let hash = raw_hash(raw);
    let exists:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM mail_index i JOIN mail_index_meta m ON i.account_id=m.account_id AND i.folder=m.folder AND i.uid_validity=m.uid_validity WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3 AND i.uid=?4)",params![key,source.folder,source.uid_validity,source.uid],|r|r.get(0))?;
    if !exists {
        bail!("原邮件快照已失效，未建立附件索引");
    }
    let previous:Option<(String,u32)>=conn.query_row("SELECT raw_hash,parser_version FROM attachment_sources WHERE storage_account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",params![key,source.folder,source.uid_validity,source.uid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if previous
        .as_ref()
        .is_some_and(|(h, v)| h == &hash && *v == PARSER_VERSION)
    {
        return Ok(false);
    }
    let items = parse_with_hash(source, raw, fallback_date, &hash)?;
    conn.execute("DELETE FROM attachment_metadata WHERE storage_account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",params![key,source.folder,source.uid_validity,source.uid])?;
    for item in &items {
        conn.execute(
            "INSERT INTO attachment_metadata VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                source.account_id,
                source.receive_epoch,
                key,
                source.folder,
                source.uid_validity,
                source.uid,
                item.reference.part_id as i64,
                item.filename,
                item.mime,
                item.sender,
                item.message_date,
                serde_json::to_string(item)?
            ],
        )?;
    }
    conn.execute(
        "INSERT OR REPLACE INTO attachment_sources VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            key,
            source.folder,
            source.uid_validity,
            source.uid,
            hash,
            PARSER_VERSION
        ],
    )?;
    conn.execute(
        "UPDATE attachment_revision SET revision=revision+1 WHERE id=1",
        [],
    )?;
    Ok(true)
}

/// Validate source/part/content together before any preview or export reads decoded bytes.
pub fn verified_bytes(reference: &AttachmentRef, raw: &[u8]) -> Result<(String, String, Vec<u8>)> {
    reference.source.validate()?;
    if reference.parser_version != PARSER_VERSION || raw_hash(raw) != reference.raw_hash {
        bail!("附件原文或解析版本已改变，请刷新附件列表");
    }
    let items = parse(&reference.source, raw, 0)?;
    let item = items
        .into_iter()
        .find(|i| i.reference.part_id == reference.part_id)
        .context("普通附件不存在，请刷新列表")?;
    let (_, bytes) = crate::imap::attachment_bytes(raw, reference.part_id)?;
    Ok((item.filename, item.mime, bytes))
}

/// Query only parsed metadata; this function performs no network or filesystem reads.
pub fn query(conn: &Connection, input: &Query) -> Result<Page> {
    let mut normalized = input.clone();
    normalized.cursor = None;
    normalized.targets.sort();
    normalized.targets.dedup();
    normalized.page_size = normalized.page_size.clamp(1, 200);
    if normalized.targets.len() > 200
        || normalized.targets.iter().any(|t| {
            t.account_id.is_empty()
                || t.receive_epoch == 0
                || t.folder.is_empty()
                || t.folder.starts_with("__")
        })
    {
        bail!("附件范围无效或超过200个文件夹");
    }
    if !matches!(
        normalized.kind.as_str(),
        "all" | "pdf" | "image" | "spreadsheet" | "other"
    ) {
        bail!("附件类型筛选无效");
    }
    let revision: u64 = conn.query_row(
        "SELECT revision FROM attachment_revision WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    let mail_revision: u64 = conn.query_row(
        "SELECT revision FROM mail_index_revision WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    let fingerprint = raw_hash(&serde_json::to_vec(&normalized)?);
    let offset = if let Some(cursor) = &input.cursor {
        let old: Cursor = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(cursor)
                .context("附件分页已失效，请刷新")?,
        )
        .context("附件分页已失效，请刷新")?;
        if old.revision != revision
            || old.mail_revision != mail_revision
            || old.fingerprint != fingerprint
        {
            bail!("附件索引或条件已改变，请刷新");
        }
        old.offset
    } else {
        0
    };
    let mut coverage = Vec::new();
    let mut clauses = Vec::new();
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    for target in &normalized.targets {
        let key = namespace(&target.account_id, target.receive_epoch);
        let counts:(u64,u64)=conn.query_row("SELECT COUNT(*),COALESCE(SUM(EXISTS(SELECT 1 FROM attachment_sources s WHERE s.storage_account=i.account_id AND s.folder=i.folder AND s.uid_validity=i.uid_validity AND s.uid=i.uid AND s.parser_version=?3)),0) FROM mail_index i JOIN mail_index_meta m ON i.account_id=m.account_id AND i.folder=m.folder AND i.uid_validity=m.uid_validity WHERE i.account_id=?1 AND i.folder=?2",params![key,target.folder,PARSER_VERSION],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let count:u64=conn.query_row("SELECT COUNT(*) FROM attachment_metadata a JOIN mail_index_meta m ON a.storage_account=m.account_id AND a.folder=m.folder AND a.uid_validity=m.uid_validity WHERE a.storage_account=?1 AND a.folder=?2",params![key,target.folder],|r|r.get(0))?;
        coverage.push(Coverage {
            account_id: target.account_id.clone(),
            receive_epoch: target.receive_epoch,
            folder: target.folder.clone(),
            indexed_messages: counts.0,
            parsed_messages: counts.1,
            attachment_count: count,
        });
        clauses.push("(a.storage_account=? AND a.folder=?)".to_string());
        values.extend([key.into(), target.folder.clone().into()]);
    }
    if clauses.is_empty() {
        return Ok(Page {
            items: vec![],
            coverage,
            has_more: false,
            next_cursor: None,
            revision,
            catalog_incomplete: vec![],
        });
    }
    let mut filter_sql = format!("WHERE ({})", clauses.join(" OR "));
    for (field, value) in [
        ("filename", &normalized.query),
        ("sender", &normalized.sender),
    ] {
        if !value.trim().is_empty() {
            filter_sql.push_str(&format!(" AND instr(lower(a.{field}),?)>0"));
            values.push(value.trim().to_lowercase().into());
        }
    }
    match normalized.kind.as_str(){"pdf"=>filter_sql.push_str(" AND lower(a.mime)='application/pdf'"),"image"=>filter_sql.push_str(" AND lower(a.mime) LIKE 'image/%'"),"spreadsheet"=>filter_sql.push_str(" AND (lower(a.mime) LIKE '%spreadsheet%' OR lower(a.mime) LIKE '%excel%' OR lower(a.mime)='text/csv')"),"other"=>filter_sql.push_str(" AND lower(a.mime) NOT LIKE 'image/%' AND lower(a.mime)!='application/pdf' AND lower(a.mime) NOT LIKE '%spreadsheet%' AND lower(a.mime) NOT LIKE '%excel%' AND lower(a.mime)!='text/csv'"),_=>{}}
    if let Some(v) = normalized.after {
        filter_sql.push_str(" AND a.message_date>=?");
        values.push(v.into());
    }
    if let Some(v) = normalized.before {
        filter_sql.push_str(" AND a.message_date<?");
        values.push(v.into());
    }
    let sql = format!(
        "WITH matched AS (
            SELECT a.item AS item,
                   a.message_date AS message_date,
                   a.storage_account AS storage_account,
                   a.folder AS folder,
                   a.uid_validity AS uid_validity,
                   a.uid AS uid,
                   a.part_id AS part_id,
                   ROW_NUMBER() OVER (
                       PARTITION BY a.storage_account,
                           CASE WHEN i.gm_msgid != '' THEN 'gm:' || i.gm_msgid
                                ELSE 'raw:' || a.folder || char(31) || a.uid_validity || char(31) || a.uid
                           END,
                           a.part_id
                       ORDER BY
                           CASE
                               WHEN upper(a.folder) = 'INBOX' THEN 0
                               WHEN fs.role = 'all' THEN 1
                               ELSE 2
                           END ASC,
                           a.uid DESC
                   ) AS rn
            FROM attachment_metadata a
            JOIN mail_index i
              ON a.storage_account = i.account_id
             AND a.folder = i.folder
             AND a.uid_validity = i.uid_validity
             AND a.uid = i.uid
            JOIN mail_index_meta m
              ON i.account_id = m.account_id
             AND i.folder = m.folder
             AND i.uid_validity = m.uid_validity
            LEFT JOIN mail_folder_snapshot fs
              ON fs.account_id = a.storage_account
             AND fs.folder = a.folder
            {filter_sql}
        )
        SELECT item FROM matched
        WHERE rn = 1
        ORDER BY message_date DESC, storage_account, folder, uid_validity, uid DESC, part_id
        LIMIT ? OFFSET ?"
    );
    values.push(((normalized.page_size + 1) as i64).into());
    values.push(i64::try_from(offset)?.into());
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), |r| {
        r.get::<_, String>(0)
    })?;
    let mut items = Vec::new();
    for row in rows {
        items.push(serde_json::from_str::<Item>(&row?).context("附件索引损坏，请重新解析邮件")?);
    }
    let has_more = items.len() > normalized.page_size;
    items.truncate(normalized.page_size);
    let next_cursor = if has_more {
        Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
            revision,
            mail_revision,
            fingerprint,
            offset: offset + items.len(),
        })?))
    } else {
        None
    };
    Ok(Page {
        items,
        coverage,
        has_more,
        next_cursor,
        revision,
        catalog_incomplete: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn source() -> MessageRef {
        MessageRef {
            account_id: "a".into(),
            receive_epoch: 2,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 1,
        }
    }
    pub fn raw() -> Vec<u8> {
        b"From: sender@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhello\r\n--x\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=same.png\r\n\r\nfirst\r\n--x\r\nContent-Type: image/png\r\nContent-Disposition: inline; filename=signature.png\r\nContent-ID: <sig>\r\n\r\ninline\r\n--x\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=same.png\r\n\r\nsecond\r\n--x--\r\n".to_vec()
    }
    #[test]
    fn same_name_parts_keep_identity_and_inline_is_excluded() {
        let items = parse(&source(), &raw(), 42).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].filename, items[1].filename);
        assert_ne!(items[0].reference.part_id, items[1].reference.part_id);
        assert_eq!(items[0].reference.source.receive_epoch, 2);
    }
    #[test]
    fn changed_raw_or_parser_never_reuses_old_part() {
        let bytes = raw();
        let mut r = parse(&source(), &bytes, 0).unwrap().remove(0).reference;
        assert!(verified_bytes(&r, &bytes).is_ok());
        let mut changed = bytes.clone();
        changed.extend_from_slice(b"changed");
        assert!(verified_bytes(&r, &changed).is_err());
        r.parser_version += 1;
        assert!(verified_bytes(&r, &bytes).is_err());
    }

    #[test]
    fn replace_skips_reparse_and_revision_bump_when_hash_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let index = crate::search_index::SearchIndex::open(&dir.path().join("local.db")).unwrap();
        let src = source();
        let key = namespace(&src.account_id, src.receive_epoch);
        let summary = crate::imap::Summary {
            account_id: src.account_id.clone(),
            receive_epoch: src.receive_epoch,
            uid_validity: src.uid_validity,
            folder: src.folder.clone(),
            uid: src.uid,
            from_name: "Sender".into(),
            from_addr: "sender@example.test".into(),
            to: "me@example.test".into(),
            subject: "Att".into(),
            date: 100,
            seen: false,
            flagged: false,
            attachment: true,
            recipients: vec![],
            message_id: String::new(),
            in_reply_to: String::new(),
            references: vec![],
            ..Default::default()
        };
        index.record_snapshot(&key, "INBOX", 7).unwrap();
        index
            .upsert_summaries(&key, "INBOX", 7, &[summary])
            .unwrap();

        let bytes = raw();
        index.index_attachments(&src, &bytes).unwrap();
        let first_page = index
            .attachment_page(&Query {
                targets: vec![SearchTarget {
                    account_id: src.account_id.clone(),
                    receive_epoch: src.receive_epoch,
                    folder: src.folder.clone(),
                }],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(first_page.items.len(), 2);

        // Second call with identical raw bytes must early-exit without bumping revision
        index.index_attachments(&src, &bytes).unwrap();
        let second_page = index
            .attachment_page(&Query {
                targets: vec![SearchTarget {
                    account_id: src.account_id.clone(),
                    receive_epoch: src.receive_epoch,
                    folder: src.folder.clone(),
                }],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(second_page.revision, first_page.revision);
        assert_eq!(second_page.items.len(), 2);
    }

    #[test]
    fn query_left_join_folder_snapshot_dedup_priority_and_eqp() {
        let dir = tempfile::tempdir().unwrap();
        let index = crate::search_index::SearchIndex::open(&dir.path().join("local.db")).unwrap();
        index
            .save_folders(
                "g",
                1,
                &[
                    crate::imap::Folder {
                        path: "INBOX".into(),
                        name: "Inbox".into(),
                        role: "inbox".into(),
                    },
                    crate::imap::Folder {
                        path: "[Gmail]/All Mail".into(),
                        name: "All Mail".into(),
                        role: "all".into(),
                    },
                    crate::imap::Folder {
                        path: "Work".into(),
                        name: "Work".into(),
                        role: "other".into(),
                    },
                    crate::imap::Folder {
                        path: "[Gmail]/Trash".into(),
                        name: "Trash".into(),
                        role: "trash".into(),
                    },
                    crate::imap::Folder {
                        path: "[Gmail]/Spam".into(),
                        name: "Spam".into(),
                        role: "junk".into(),
                    },
                ],
            )
            .unwrap();
        let key = namespace("g", 1);
        let bytes = raw();
        let seed = |folder: &str, uid: u32, date: i64, gm: &str| {
            let src = MessageRef {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: folder.into(),
                uid_validity: 7,
                uid,
            };
            let summary = crate::imap::Summary {
                account_id: "g".into(),
                receive_epoch: 1,
                uid_validity: 7,
                folder: folder.into(),
                uid,
                subject: format!("att-{folder}-{uid}"),
                date,
                attachment: true,
                gm_msgid: Some(gm.into()),
                ..Default::default()
            };
            index.record_snapshot(&key, folder, 7).unwrap();
            index.upsert_summaries(&key, folder, 7, &[summary]).unwrap();
            index.index_attachments(&src, &bytes).unwrap();
        };

        // 1. INBOX beats All Mail / Work / Trash / Spam / Unlisted (missing snapshot row)
        for (folder, uid) in [
            ("INBOX", 2),
            ("[Gmail]/All Mail", 200),
            ("Work", 300),
            ("[Gmail]/Trash", 400),
            ("[Gmail]/Spam", 500),
            ("Unlisted", 600),
        ] {
            seed(folder, uid, 3000, "gm-1");
        }
        // 2. All Mail beats Work / Trash / Spam / Unlisted when INBOX absent
        for (folder, uid) in [
            ("[Gmail]/All Mail", 5),
            ("Work", 301),
            ("[Gmail]/Trash", 401),
            ("[Gmail]/Spam", 501),
            ("Unlisted", 601),
        ] {
            seed(folder, uid, 2000, "gm-2");
        }
        // 3. Among rank-2 folders (other/trash/junk/missing), highest UID wins
        for (folder, uid) in [
            ("Work", 10),
            ("[Gmail]/Trash", 20),
            ("[Gmail]/Spam", 30),
            ("Unlisted", 40),
        ] {
            seed(folder, uid, 1000, "gm-3");
        }

        let targets = vec![
            SearchTarget {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "INBOX".into(),
            },
            SearchTarget {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "[Gmail]/All Mail".into(),
            },
            SearchTarget {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "Work".into(),
            },
            SearchTarget {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "[Gmail]/Trash".into(),
            },
            SearchTarget {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "[Gmail]/Spam".into(),
            },
            SearchTarget {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "Unlisted".into(),
            },
        ];
        let page = index
            .attachment_page(&Query {
                targets,
                page_size: 50,
                ..Default::default()
            })
            .unwrap();
        // Each message has 2 attachment parts, so 3 deduplicated messages => 6 items
        assert_eq!(page.items.len(), 6);
        let mut by_source: Vec<(String, u32)> = page
            .items
            .iter()
            .map(|i| (i.reference.source.folder.clone(), i.reference.source.uid))
            .collect();
        by_source.dedup();
        assert_eq!(
            by_source,
            vec![
                ("INBOX".into(), 2),
                ("Unlisted".into(), 40),
                ("[Gmail]/All Mail".into(), 5),
            ]
        );

        // Verify EQP uses LEFT JOIN mail_folder_snapshot with zero correlated subqueries
        let conn = index.read_lock();
        let plan: Vec<String> = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 WITH matched AS (
                     SELECT a.item AS item,
                            a.message_date AS message_date,
                            a.storage_account AS storage_account,
                            a.folder AS folder,
                            a.uid_validity AS uid_validity,
                            a.uid AS uid,
                            a.part_id AS part_id,
                            ROW_NUMBER() OVER (
                                PARTITION BY a.storage_account,
                                    CASE WHEN i.gm_msgid != '' THEN 'gm:' || i.gm_msgid
                                         ELSE 'raw:' || a.folder || char(31) || a.uid_validity || char(31) || a.uid
                                    END,
                                    a.part_id
                                ORDER BY
                                    CASE
                                        WHEN upper(a.folder) = 'INBOX' THEN 0
                                        WHEN fs.role = 'all' THEN 1
                                        ELSE 2
                                    END ASC,
                                    a.uid DESC
                            ) AS rn
                     FROM attachment_metadata a
                     JOIN mail_index i
                       ON a.storage_account = i.account_id
                      AND a.folder = i.folder
                      AND a.uid_validity = i.uid_validity
                      AND a.uid = i.uid
                     JOIN mail_index_meta m
                       ON i.account_id = m.account_id
                      AND i.folder = m.folder
                      AND i.uid_validity = m.uid_validity
                     LEFT JOIN mail_folder_snapshot fs
                       ON fs.account_id = a.storage_account
                      AND fs.folder = a.folder
                     WHERE (a.storage_account=?1 AND a.folder=?2)
                 )
                 SELECT item FROM matched
                 WHERE rn = 1
                 ORDER BY message_date DESC, storage_account, folder, uid_validity, uid DESC, part_id
                 LIMIT 20 OFFSET 0",
            )
            .unwrap()
            .query_map(params![key, "INBOX"], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let joined = plan.join("\n");
        assert!(
            !joined.contains("CORRELATED SCALAR SUBQUERY"),
            "attachment_index::query must not run correlated subquery, got:\n{joined}"
        );
        assert!(
            joined.contains("fs USING") && joined.contains("mail_folder_snapshot"),
            "attachment_index::query must LEFT JOIN mail_folder_snapshot via index, got:\n{joined}"
        );
    }
}
