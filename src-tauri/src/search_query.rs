//! Query/snapshot contract shared by online search and offline reading.
use super::*;
use crate::mail_ref::{MessageRef, namespace};
use anyhow::bail;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub struct SearchTarget {
    pub account_id: String,
    pub receive_epoch: u64,
    pub folder: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchRequest {
    pub query: String,
    pub targets: Vec<SearchTarget>,
    pub unread_only: bool,
    pub flagged_only: bool,
    pub attachment_only: bool,
    pub sender: String,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub page_size: usize,
    pub cursor: Option<String>,
    pub sort: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub account_id: String,
    pub receive_epoch: u64,
    pub folder: String,
    pub uid_validity: Option<u32>,
    pub indexed: u32,
    pub total: Option<u32>,
    pub full: u32,
    pub prefix: u32,
    pub skipped: u32,
    pub snapshot_at: Option<i64>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags_revision: Option<u64>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPage {
    pub items: Vec<Summary>,
    pub coverage: Vec<Coverage>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags_revision: Option<u64>,
}

/// A local browsing page. Local pagination and whole-folder coverage are independent.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotPage {
    #[serde(flatten)]
    pub page: SearchPage,
    pub headers_complete: bool,
}

impl std::ops::Deref for SnapshotPage {
    type Target = SearchPage;

    fn deref(&self) -> &Self::Target {
        &self.page
    }
}

#[derive(Serialize, Deserialize)]
struct SnapshotCursor {
    target: SearchTarget,
    uid_validity: u32,
    date: i64,
    uid: u32,
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    revision: u64,
    query: String,
    offset: usize,
}

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    Ok(conn
        .prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |row| row.get(1))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn init(conn: &Connection) -> Result<bool> {
    let columns = table_columns(conn, "mail_index")?;
    if !columns.iter().any(|c| c == "body_coverage") {
        conn.execute(
            "ALTER TABLE mail_index ADD COLUMN body_coverage TEXT NOT NULL DEFAULT 'none'",
            [],
        )?;
        // Previous has_body only certifies that a prefix attempt finished, never full text.
        conn.execute(
            "UPDATE mail_index SET body_coverage='prefix' WHERE has_body=1",
            [],
        )?;
    }
    for (col, ddl) in [
        ("encoding_fixed", "INTEGER NOT NULL DEFAULT 0"),
        ("local_checked", "INTEGER NOT NULL DEFAULT 0"),
        ("seen", "INTEGER NOT NULL DEFAULT 0"),
        ("flagged", "INTEGER NOT NULL DEFAULT 0"),
        ("message_id", "TEXT NOT NULL DEFAULT ''"),
        ("gm_msgid", "TEXT NOT NULL DEFAULT ''"),
        ("gm_thrid", "TEXT NOT NULL DEFAULT ''"),
        ("gm_labels", "TEXT NOT NULL DEFAULT ''"),
        ("modseq", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !columns.iter().any(|c| c == col) {
            conn.execute(
                &format!("ALTER TABLE mail_index ADD COLUMN {col} {ddl}"),
                [],
            )?;
        }
    }

    let meta_columns = table_columns(conn, "mail_index_meta")?;
    for (col, ddl) in [
        ("uid_next", "INTEGER NOT NULL DEFAULT 0"),
        ("highest_modseq", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !meta_columns.iter().any(|c| c == col) {
            conn.execute(
                &format!("ALTER TABLE mail_index_meta ADD COLUMN {col} {ddl}"),
                [],
            )?;
        }
    }

    conn.execute_batch("CREATE TABLE IF NOT EXISTS mail_folder_snapshot (
        account_id TEXT NOT NULL, folder TEXT NOT NULL, name TEXT NOT NULL, role TEXT NOT NULL,
        verified_at INTEGER NOT NULL, PRIMARY KEY(account_id,folder));
        CREATE INDEX IF NOT EXISTS mail_index_snapshot_page ON mail_index(account_id,folder,uid_validity,date DESC,uid DESC);
        CREATE INDEX IF NOT EXISTS mail_index_gm_msgid ON mail_index(account_id,gm_msgid) WHERE gm_msgid != '';
        CREATE INDEX IF NOT EXISTS mail_index_message_id ON mail_index(account_id,message_id) WHERE message_id != '';
        CREATE INDEX IF NOT EXISTS mail_index_flags_view ON mail_index(account_id,folder,uid_validity,seen,flagged,date DESC,uid DESC);
        CREATE INDEX IF NOT EXISTS mail_index_broken_encoding ON mail_index(account_id,folder,uid DESC) WHERE encoding_fixed = 0;
        CREATE TABLE IF NOT EXISTS mail_pending_flags (
            account_id TEXT NOT NULL,
            folder TEXT NOT NULL,
            uid_validity INTEGER NOT NULL,
            uid INTEGER NOT NULL,
            gm_msgid TEXT NOT NULL DEFAULT '',
            seen INTEGER,
            flagged INTEGER,
            intent_seq INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_retry_at INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (account_id, folder, uid_validity, uid)
        );
        CREATE INDEX IF NOT EXISTS mail_pending_flags_due ON mail_pending_flags(account_id, next_retry_at);
        CREATE INDEX IF NOT EXISTS mail_pending_flags_gm_msgid ON mail_pending_flags(account_id, gm_msgid) WHERE gm_msgid != '';
        CREATE TABLE IF NOT EXISTS mail_index_revision (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        INSERT OR IGNORE INTO mail_index_revision VALUES(1,0);
        CREATE TRIGGER IF NOT EXISTS mail_index_insert_rev AFTER INSERT ON mail_index BEGIN UPDATE mail_index_revision SET revision=revision+1 WHERE id=1; END;
        DROP TRIGGER IF EXISTS mail_index_update_rev;
        CREATE TRIGGER mail_index_update_rev AFTER UPDATE OF summary,haystack,body_coverage ON mail_index WHEN OLD.summary != NEW.summary OR OLD.haystack != NEW.haystack OR OLD.body_coverage != NEW.body_coverage BEGIN UPDATE mail_index_revision SET revision=revision+1 WHERE id=1; END;
        CREATE TRIGGER IF NOT EXISTS mail_index_delete_rev AFTER DELETE ON mail_index BEGIN UPDATE mail_index_revision SET revision=revision+1 WHERE id=1; END;")?;
    // This connection owns every background index writer. A process-local tombstone
    // blocks stale jobs without leaving permanent restrictions on future app runs.
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS removed_mail_accounts (account_id TEXT PRIMARY KEY);",
    )?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS mail_sidebar_status(account_id TEXT NOT NULL,folder TEXT NOT NULL,uid_validity INTEGER NOT NULL,total INTEGER NOT NULL,updated_at INTEGER NOT NULL,uid_next INTEGER NOT NULL DEFAULT 0,highest_modseq INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(account_id,folder));
        CREATE TABLE IF NOT EXISTS mail_sidebar_revision(account_id TEXT NOT NULL,folder TEXT NOT NULL,revision INTEGER NOT NULL,PRIMARY KEY(account_id,folder));
        CREATE TRIGGER IF NOT EXISTS sidebar_mail_insert AFTER INSERT ON mail_index BEGIN DELETE FROM mail_sidebar_status WHERE account_id=NEW.account_id AND folder=NEW.folder; INSERT INTO mail_sidebar_revision VALUES(NEW.account_id,NEW.folder,1) ON CONFLICT(account_id,folder) DO UPDATE SET revision=revision+1; END;
        CREATE TRIGGER IF NOT EXISTS sidebar_mail_delete AFTER DELETE ON mail_index BEGIN DELETE FROM mail_sidebar_status WHERE account_id=OLD.account_id AND folder=OLD.folder; INSERT INTO mail_sidebar_revision VALUES(OLD.account_id,OLD.folder,1) ON CONFLICT(account_id,folder) DO UPDATE SET revision=revision+1; END;
        CREATE TRIGGER IF NOT EXISTS sidebar_meta_insert AFTER INSERT ON mail_index_meta BEGIN DELETE FROM mail_sidebar_status WHERE account_id=NEW.account_id AND folder=NEW.folder; INSERT INTO mail_sidebar_revision VALUES(NEW.account_id,NEW.folder,1) ON CONFLICT(account_id,folder) DO UPDATE SET revision=revision+1; END;
        CREATE TRIGGER IF NOT EXISTS sidebar_meta_update AFTER UPDATE OF total,uid_validity ON mail_index_meta WHEN OLD.total!=NEW.total OR OLD.uid_validity!=NEW.uid_validity BEGIN DELETE FROM mail_sidebar_status WHERE account_id=NEW.account_id AND folder=NEW.folder; INSERT INTO mail_sidebar_revision VALUES(NEW.account_id,NEW.folder,1) ON CONFLICT(account_id,folder) DO UPDATE SET revision=revision+1; END;
        CREATE TRIGGER IF NOT EXISTS sidebar_meta_delete AFTER DELETE ON mail_index_meta BEGIN DELETE FROM mail_sidebar_status WHERE account_id=OLD.account_id AND folder=OLD.folder; INSERT INTO mail_sidebar_revision VALUES(OLD.account_id,OLD.folder,1) ON CONFLICT(account_id,folder) DO UPDATE SET revision=revision+1; END;")?;
    let sidebar_columns = table_columns(conn, "mail_sidebar_status")?;
    for (col, ddl) in [
        ("uid_next", "INTEGER NOT NULL DEFAULT 0"),
        ("highest_modseq", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !sidebar_columns.iter().any(|c| c == col) {
            conn.execute(
                &format!("ALTER TABLE mail_sidebar_status ADD COLUMN {col} {ddl}"),
                [],
            )?;
        }
    }
    for table in [
        "mail_index",
        "mail_index_meta",
        "mail_folder_snapshot",
        "mail_sidebar_status",
        "mail_pending_flags",
    ] {
        conn.execute_batch(&format!("CREATE TEMP TRIGGER IF NOT EXISTS block_removed_{table} BEFORE INSERT ON main.{table}
            WHEN EXISTS(SELECT 1 FROM removed_mail_accounts r WHERE NEW.account_id = r.account_id OR substr(NEW.account_id,1,length(r.account_id || char(31) || 'receive:')) = r.account_id || char(31) || 'receive:')
            BEGIN SELECT RAISE(ABORT,'account removed; stale index write refused'); END;"))?;
    }
    let migration = conn.unchecked_transaction()?;
    crate::saved_views::init(&migration)?;
    crate::attachment_index::init(&migration)?;
    let backfilled: bool = migration.query_row(
        "SELECT EXISTS(SELECT 1 FROM productivity_migrations WHERE name='mail-index-unified-v1')",
        [],
        |r| r.get(0),
    )?;
    if !backfilled {
        migration.execute_batch(
            "UPDATE mail_index SET
                seen = CASE WHEN json_extract(summary, '$.seen') = 1 THEN 1 ELSE 0 END,
                flagged = CASE WHEN json_extract(summary, '$.flagged') = 1 THEN 1 ELSE 0 END,
                message_id = COALESCE(json_extract(summary, '$.messageId'), ''),
                gm_msgid = COALESCE(json_extract(summary, '$.gmMsgid'), ''),
                gm_thrid = COALESCE(json_extract(summary, '$.gmThrid'), ''),
                gm_labels = CASE
                    WHEN json_type(summary, '$.gmLabels') = 'array' AND json_array_length(summary, '$.gmLabels') > 0
                    THEN json_extract(summary, '$.gmLabels')
                    ELSE ''
                END;
             INSERT OR IGNORE INTO productivity_migrations VALUES ('mail-index-unified-v1');",
        )?;
    }
    let inc_body_v2: bool = migration.query_row(
        "SELECT EXISTS(SELECT 1 FROM productivity_migrations WHERE name='mail-index-incomplete-body-v2')",
        [],
        |r| r.get(0),
    )?;
    if !inc_body_v2 {
        migration.execute_batch(
            "DROP INDEX IF EXISTS mail_index_incomplete_body;
             CREATE INDEX mail_index_incomplete_body ON mail_index(account_id,folder,uid_validity,local_checked,date DESC,uid DESC) WHERE body_coverage != 'full';
             INSERT OR IGNORE INTO productivity_migrations VALUES ('mail-index-incomplete-body-v2');",
        )?;
    }
    migration.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS mail_index_fts USING fts5(
            haystack,
            content='mail_index',
            content_rowid='rowid',
            tokenize='trigram'
        );
        CREATE TRIGGER IF NOT EXISTS mail_index_fts_ai AFTER INSERT ON mail_index BEGIN
            INSERT INTO mail_index_fts(rowid, haystack) VALUES (NEW.rowid, NEW.haystack);
        END;
        CREATE TRIGGER IF NOT EXISTS mail_index_fts_ad AFTER DELETE ON mail_index BEGIN
            INSERT INTO mail_index_fts(mail_index_fts, rowid, haystack) VALUES('delete', OLD.rowid, OLD.haystack);
        END;
        DROP TRIGGER IF EXISTS mail_index_fts_au;
        CREATE TRIGGER mail_index_fts_au AFTER UPDATE OF haystack ON mail_index
        WHEN OLD.haystack != NEW.haystack BEGIN
            INSERT INTO mail_index_fts(mail_index_fts, rowid, haystack) VALUES('delete', OLD.rowid, OLD.haystack);
            INSERT INTO mail_index_fts(rowid, haystack) VALUES (NEW.rowid, NEW.haystack);
        END;",
    )?;
    let fts_ready: bool = migration.query_row(
        "SELECT EXISTS(SELECT 1 FROM productivity_migrations WHERE name='mail-index-fts5-v1')",
        [],
        |r| r.get(0),
    )?;
    if !fts_ready {
        migration.execute_batch(
            "INSERT INTO mail_index_fts(mail_index_fts) VALUES('rebuild');
             INSERT OR IGNORE INTO productivity_migrations VALUES ('mail-index-fts5-v1');",
        )?;
    }
    migration.commit()?;
    Ok(!fts_ready)
}

/// 为 SQLite FTS5 `trigram` 构造安全的字面短语查询；不足 3 个 Unicode 字符或含 NUL 字节时返回 `None`，
/// 回退至 `instr(haystack, ?)` 以保证 100% 匹配一致性且避免 FTS5 语法错误。
pub(super) fn fts5_trigram_match_expr(needle: &str) -> Option<String> {
    if needle.chars().count() < 3 || needle.contains('\0') {
        return None;
    }
    Some(format!("\"{}\"", needle.replace('"', "\"\"")))
}

fn identity(storage: &str) -> (&str, u64) {
    storage
        .rsplit_once('\u{1f}')
        .and_then(|(id, suffix)| {
            suffix
                .strip_prefix("receive:")?
                .parse()
                .ok()
                .map(|epoch| (id, epoch))
        })
        .unwrap_or((storage, 1))
}
pub(super) fn stamp(summary: &mut Summary, storage: &str, validity: u32) {
    let (id, epoch) = identity(storage);
    summary.account_id = id.into();
    summary.receive_epoch = epoch;
    summary.uid_validity = validity;
}

pub(super) fn gmail_all_mail_source_conn(
    conn: &Connection,
    storage: &str,
) -> Result<Option<(String, u32)>> {
    let row: Option<(String, u32, bool, u32, u32)> = conn
        .query_row(
            "SELECT s.folder, m.uid_validity, m.complete != 0, m.total, m.indexed
             FROM mail_folder_snapshot s
             JOIN mail_index_meta m
               ON s.account_id = m.account_id AND s.folder = m.folder
             WHERE s.account_id = ?1 AND s.role = 'all' AND m.uid_validity > 0
             ORDER BY s.folder
             LIMIT 1",
            [storage],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((all_mail, validity, complete, total, recorded_indexed)) = row else {
        return Ok(None);
    };
    let actual_indexed: u32 = conn.query_row(
        "SELECT COUNT(*) FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
        params![storage, all_mail, validity],
        |r| r.get(0),
    )?;
    let headers_ready =
        complete || (total > 0 && recorded_indexed == total && actual_indexed == total);
    if !headers_ready {
        return Ok(None);
    }
    let has_gmail_identity: bool = if actual_indexed > 0 {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND gm_msgid != '')",
            params![storage, all_mail, validity],
            |r| r.get(0),
        )?
    } else {
        conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM mail_folder_snapshot
                WHERE account_id=?1
                  AND (folder LIKE '[Gmail]/%' OR folder LIKE '[Google Mail]/%' OR role IN ('starred', 'important'))
            )",
            [storage],
            |r| r.get(0),
        )?
    };
    if !has_gmail_identity {
        return Ok(None);
    }
    Ok(Some((all_mail, validity)))
}

/// 若 `folder` 是可从 Gmail `All Mail` 投影的标签文件夹（如 `important`、`starred`、`sent`、`drafts` 或自定义标签），
/// 返回 `(all_mail_folder, all_mail_uid_validity, canonical_gmail_label)`。
/// `INBOX`、`all`、`trash`、`junk` 始终返回 `None`。
pub(super) fn gmail_projection_for_folder_conn(
    conn: &Connection,
    storage: &str,
    folder: &str,
) -> Result<Option<(String, u32, String)>> {
    if folder.eq_ignore_ascii_case("INBOX") || folder.starts_with("__") {
        return Ok(None);
    }
    let Some((all_mail, validity)) = gmail_all_mail_source_conn(conn, storage)? else {
        return Ok(None);
    };
    if imap::mailbox_eq(&all_mail, folder) {
        return Ok(None);
    }
    let role: String = conn
        .query_row(
            "SELECT role FROM mail_folder_snapshot WHERE account_id=?1 AND folder=?2",
            params![storage, folder],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "other".into());
    if matches!(
        role.as_str(),
        "inbox" | "all" | "trash" | "junk" | "outbox" | "local-drafts"
    ) {
        return Ok(None);
    }
    let folder_meta = imap::Folder {
        path: folder.to_string(),
        name: String::new(),
        role,
    };
    let Some(label) = imap::gmail_label_for_folder(&folder_meta) else {
        return Ok(None);
    };
    Ok(Some((all_mail, validity, label)))
}

impl SearchIndex {
    /// 返回已就绪的 Gmail `All Mail` 源文件夹 `(folder_path, uid_validity)`。
    #[allow(dead_code)]
    pub fn gmail_all_mail_source(
        &self,
        account_id: &str,
        epoch: u64,
    ) -> Result<Option<(String, u32)>> {
        let storage = namespace(account_id, epoch);
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        gmail_all_mail_source_conn(&tx, &storage)
    }

    /// 供虚拟视图（`__starred`、`__unread`）直接基于本地 SQLite 快照聚合返回列表与对应的 `flags_revision`。
    #[allow(dead_code)]
    pub fn listed_virtual(
        &self,
        account_id: &str,
        epoch: u64,
        view: &str,
        folders: &[imap::Folder],
    ) -> Result<Option<(Vec<Summary>, u64)>> {
        enum RawVirtual {
            Full(Vec<(String, String, u32, u32, i64)>, u64),
            InboxUnread(u32, Vec<(String, u32, i64)>, u64),
        }
        let storage = namespace(account_id, epoch);
        let raw = {
            // Respect lock order: flags_revisions -> revisions -> read_conn;
            // 单次只读事务内共享同一 WAL 快照，释放全部锁后再做 serde 反序列化。
            let flags_revs = self.flags_revisions.lock().unwrap();
            let _structural_revs = self.revisions.lock().unwrap();
            let conn = self.read_lock();
            let tx = conn.unchecked_transaction()?;
            let conn: &Connection = &tx;
            match view {
                "__starred" => {
                    if let Some((all_mail, uv)) = gmail_all_mail_source_conn(conn, &storage)? {
                        let rev = flags_revs
                            .get(&(storage.clone(), all_mail.clone()))
                            .copied()
                            .unwrap_or(0);
                        let mut stmt = conn.prepare_cached(
                            "SELECT COALESCE(inbox.summary, i.summary),
                                    COALESCE(inbox.folder, i.folder),
                                    COALESCE(inbox.uid_validity, i.uid_validity),
                                    COALESCE(inbox.uid, i.uid),
                                    COALESCE(inbox.date, i.date)
                             FROM mail_index i
                             LEFT JOIN mail_index inbox
                               ON inbox.account_id = i.account_id
                              AND upper(inbox.folder) = 'INBOX'
                              AND inbox.uid_validity > 0
                              AND i.gm_msgid != ''
                              AND inbox.gm_msgid != ''
                              AND inbox.gm_msgid = i.gm_msgid
                             WHERE i.account_id = ?1
                               AND i.folder = ?2
                               AND i.uid_validity = ?3
                               AND i.seen IN (0, 1)
                               AND i.flagged = 1
                             ORDER BY COALESCE(inbox.date, i.date) DESC, i.uid DESC",
                        )?;
                        let rows = stmt
                            .query_map(params![storage, all_mail, uv], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, u32>(2)?,
                                    r.get::<_, u32>(3)?,
                                    r.get::<_, i64>(4)?,
                                ))
                            })?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        Some(RawVirtual::Full(rows, rev))
                    } else {
                        let candidates: Vec<&str> = folders
                            .iter()
                            .filter(|f| {
                                !matches!(
                                    f.role.as_str(),
                                    "trash" | "junk" | "outbox" | "local-drafts" | "starred"
                                )
                            })
                            .map(|f| f.path.as_str())
                            .collect();
                        if candidates.is_empty() {
                            None
                        } else {
                            let mut max_rev = 0u64;
                            let mut clauses = Vec::with_capacity(candidates.len());
                            let mut values: Vec<rusqlite::types::Value> =
                                Vec::with_capacity(candidates.len() * 3);
                            let mut meta_stmt = conn.prepare_cached(
                                "SELECT uid_validity, complete != 0, total, indexed FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                            )?;
                            for &folder in &candidates {
                                let meta: Option<(u32, bool, u32, u32)> = meta_stmt
                                    .query_row(params![storage, folder], |r| {
                                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                                    })
                                    .optional()?;
                                let Some((uv, complete, total, indexed)) = meta else {
                                    return Ok(None);
                                };
                                if uv == 0 || !(complete || (total > 0 && indexed == total)) {
                                    return Ok(None);
                                }
                                max_rev = max_rev.max(
                                    flags_revs
                                        .get(&(storage.clone(), folder.to_string()))
                                        .copied()
                                        .unwrap_or(0),
                                );
                                clauses.push(
                                    "(account_id=? AND folder=? AND uid_validity=? AND seen IN (0, 1) AND flagged = 1)",
                                );
                                values.push(storage.clone().into());
                                values.push(folder.to_string().into());
                                values.push((uv as i64).into());
                            }
                            let sql = format!(
                                "SELECT summary, folder, uid_validity, uid, date FROM mail_index
                                 WHERE {}
                                 ORDER BY date DESC, folder, uid DESC",
                                clauses.join(" OR ")
                            );
                            let mut stmt = conn.prepare(&sql)?;
                            let rows = stmt
                                .query_map(rusqlite::params_from_iter(values), |r| {
                                    Ok((
                                        r.get::<_, String>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, u32>(2)?,
                                        r.get::<_, u32>(3)?,
                                        r.get::<_, i64>(4)?,
                                    ))
                                })?
                                .collect::<rusqlite::Result<Vec<_>>>()?;
                            Some(RawVirtual::Full(rows, max_rev))
                        }
                    }
                }
                "__unread" => {
                    let meta: Option<(u32, bool, u32, u32)> = conn
                        .query_row(
                            "SELECT uid_validity, complete != 0, total, indexed FROM mail_index_meta WHERE account_id=?1 AND folder='INBOX'",
                            [&storage],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((uv, complete, total, indexed)) = meta else {
                        return Ok(None);
                    };
                    if uv == 0 || !(complete || (total > 0 && indexed == total)) {
                        return Ok(None);
                    }
                    let rev = flags_revs
                        .get(&(storage.clone(), "INBOX".into()))
                        .copied()
                        .unwrap_or(0);
                    let mut stmt = conn.prepare_cached(
                        "SELECT summary, uid, date FROM mail_index
                         WHERE account_id=?1 AND folder='INBOX' AND uid_validity=?2 AND seen=0
                         ORDER BY date DESC, uid DESC",
                    )?;
                    let rows = stmt
                        .query_map(params![storage, uv], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, u32>(1)?,
                                r.get::<_, i64>(2)?,
                            ))
                        })?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    Some(RawVirtual::InboxUnread(uv, rows, rev))
                }
                _ => None,
            }
        };

        match raw {
            None => Ok(None),
            Some(RawVirtual::Full(rows, rev)) => {
                let mut items = Vec::with_capacity(rows.len());
                for (json, folder, row_uv, uid, date) in rows {
                    if let Ok(mut s) = serde_json::from_str::<Summary>(&json) {
                        stamp(&mut s, &storage, row_uv);
                        s.folder = folder;
                        s.uid = uid;
                        s.date = date;
                        items.push(s);
                    }
                }
                Ok(Some((items, rev)))
            }
            Some(RawVirtual::InboxUnread(uv, rows, rev)) => {
                let mut items = Vec::with_capacity(rows.len());
                for (json, uid, date) in rows {
                    if let Ok(mut s) = serde_json::from_str::<Summary>(&json) {
                        stamp(&mut s, &storage, uv);
                        s.folder = "INBOX".into();
                        s.uid = uid;
                        s.date = date;
                        items.push(s);
                    }
                }
                Ok(Some((items, rev)))
            }
        }
    }

    /// Persist the proven generation without claiming that a partial list is complete.
    pub fn has_folder_catalog(&self, account: &str, epoch: u64) -> Result<bool> {
        Ok(self.read_lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_folder_snapshot WHERE account_id=?1)",
            [namespace(account, epoch)],
            |r| r.get(0),
        )?)
    }
    pub fn mark_local_checked(&self, source: &MessageRef) -> Result<()> {
        self.lock().execute("UPDATE mail_index SET local_checked=?5 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4", params![namespace(&source.account_id, source.receive_epoch), source.folder, source.uid_validity, source.uid, chrono::Utc::now().timestamp_millis()])?;
        Ok(())
    }
    pub fn record_snapshot(&self, account: &str, folder: &str, validity: u32) -> Result<()> {
        if validity == 0 {
            bail!("服务器未确认文件夹代际，不能建立可读快照");
        }
        self.begin_folder(account, folder, validity)?;
        Ok(())
    }
    /// Check every component before giving an offline reader access to cached MIME bytes.
    pub fn snapshot_reference(&self, source: &MessageRef) -> Result<(Option<i64>, bool)> {
        source.validate()?;
        let key = namespace(&source.account_id, source.receive_epoch);
        let conn = self.read_lock();
        let row:Option<(Option<i64>,String)>=conn.query_row("SELECT m.updated_at,i.body_coverage FROM mail_index i JOIN mail_index_meta m ON i.account_id=m.account_id AND i.folder=m.folder AND i.uid_validity=m.uid_validity WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3 AND i.uid=?4",params![key,source.folder,source.uid_validity,source.uid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        row.map(|(at, coverage)| (at, coverage == "full"))
            .ok_or_else(|| anyhow::anyhow!("该邮件的本地快照身份无法确认，请联网刷新后重试"))
    }
    /// Return an exact, generation-checked summary even when the folder list is incomplete.
    pub fn snapshot_summary(&self, source: &MessageRef) -> Result<Summary> {
        source.validate()?;
        let key = namespace(&source.account_id, source.receive_epoch);
        let raw: Option<String> = self.read_lock().query_row("SELECT i.summary FROM mail_index i JOIN mail_index_meta m ON i.account_id=m.account_id AND i.folder=m.folder AND i.uid_validity=m.uid_validity WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3 AND i.uid=?4", params![key,source.folder,source.uid_validity,source.uid], |row| row.get(0)).optional()?;
        let mut summary: Summary =
            serde_json::from_str(&raw.ok_or_else(|| {
                anyhow::anyhow!("该邮件的本地快照身份无法确认，请联网刷新后重试")
            })?)?;
        stamp(&mut summary, &key, source.uid_validity);
        Ok(summary)
    }
    /// Known identities whose complete local MIME may improve prefix-only search coverage.
    pub fn incomplete_references(
        &self,
        target: &SearchTarget,
        limit: usize,
    ) -> Result<Vec<MessageRef>> {
        let key = namespace(&target.account_id, target.receive_epoch);
        let conn = self.read_lock();
        let mut stmt=conn.prepare_cached("SELECT i.uid,i.uid_validity FROM mail_index i JOIN mail_index_meta m ON i.account_id=m.account_id AND i.folder=m.folder AND i.uid_validity=m.uid_validity WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity>0 AND i.body_coverage!='full' ORDER BY i.local_checked ASC,i.date DESC,i.uid DESC LIMIT ?3")?;
        Ok(stmt
            .query_map(params![key, target.folder, limit as i64], |r| {
                Ok(MessageRef {
                    account_id: target.account_id.clone(),
                    receive_epoch: target.receive_epoch,
                    folder: target.folder.clone(),
                    uid: r.get(0)?,
                    uid_validity: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Persist successfully fetched folder names/roles. Network errors never replace this snapshot.
    pub fn save_folders(
        &self,
        account_id: &str,
        epoch: u64,
        folders: &[imap::Folder],
    ) -> Result<()> {
        let key = namespace(account_id, epoch);
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM mail_folder_snapshot WHERE account_id=?1",
            [&key],
        )?;
        for folder in folders {
            tx.execute(
                "INSERT INTO mail_folder_snapshot VALUES(?1,?2,?3,?4,?5)",
                params![
                    key,
                    folder.path,
                    folder.name,
                    folder.role,
                    chrono::Utc::now().timestamp_millis()
                ],
            )?;
        }
        tx.commit()?;
        drop(conn);
        self.bump_sidebar_account_rev(&key);
        Ok(())
    }
    /// Return folder metadata without contacting the server, including partially indexed folders.
    pub fn saved_folders(&self, account_id: &str, epoch: u64) -> Result<Vec<imap::Folder>> {
        let key = namespace(account_id, epoch);
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        let conn: &Connection = &tx;
        let mut stmt = conn.prepare_cached(
            "SELECT folder,name,role FROM mail_folder_snapshot WHERE account_id=?1 ORDER BY folder",
        )?;
        let mut rows = stmt
            .query_map([&key], |row| {
                Ok(imap::Folder {
                    path: row.get(0)?,
                    name: row.get(1)?,
                    role: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = conn.prepare_cached(
            "SELECT folder FROM mail_index_meta WHERE account_id=?1 AND uid_validity>0 ORDER BY folder",
        )?;
        for folder in stmt.query_map([&key], |r| r.get::<_, String>(0))? {
            let folder = folder?;
            if !rows.iter().any(|f| f.path == folder) {
                rows.push(imap::Folder {
                    name: imap::decode_mutf7(&folder),
                    role: if folder.eq_ignore_ascii_case("INBOX") {
                        "inbox"
                    } else {
                        "other"
                    }
                    .into(),
                    path: folder,
                });
            }
        }
        Ok(rows)
    }
    /// Read persisted rows with a generation-bound position, even while indexing continues.
    /// `has_more` describes local rows only; `headers_complete` certifies folder coverage.
    pub fn snapshot_page(
        &self,
        target: &SearchTarget,
        cursor: Option<String>,
        page_size: usize,
    ) -> Result<SnapshotPage> {
        if target.account_id.is_empty() || target.receive_epoch == 0 || target.folder.is_empty() {
            bail!("本地列表范围包含未确认的邮箱身份");
        }
        let page_size = page_size.clamp(1, 200);
        let storage = namespace(&target.account_id, target.receive_epoch);
        // Respect lock order: flags_revisions -> revisions -> conn.
        let flags_revs = self.flags_revisions.lock().unwrap();
        // WAL 独立读连接开启只读事务，确保单次分页内 meta、coverage 与行集合共享同一快照。
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        let conn: &Connection = &tx;

        if let Some((all_mail, all_uv, label)) =
            gmail_projection_for_folder_conn(&conn, &storage, &target.folder)?
        {
            let folder_flags_rev = flags_revs
                .get(&(storage.clone(), all_mail.clone()))
                .copied()
                .unwrap_or(0);
            drop(flags_revs);
            let position: Option<SnapshotCursor> = cursor
                .map(|encoded| -> Result<_> {
                    let position: SnapshotCursor = serde_json::from_slice(
                        &URL_SAFE_NO_PAD
                            .decode(encoded)
                            .context("本地列表分页已失效，请刷新后重试")?,
                    )
                    .context("本地列表分页已失效，请刷新后重试")?;
                    if position.target != *target || position.uid_validity != all_uv {
                        bail!("邮箱身份已有变化，请刷新本地列表后重试");
                    }
                    Ok(position)
                })
                .transpose()?;
            let snapshot_at: Option<i64> = conn
                .query_row(
                    "SELECT updated_at FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                    params![storage, all_mail],
                    |r| r.get(0),
                )
                .optional()?;
            let (indexed, full, prefix, skipped): (u32, u32, u32, u32) = conn.query_row(
                "SELECT COUNT(*),COALESCE(SUM(body_coverage='full'),0),COALESCE(SUM(body_coverage='prefix'),0),COALESCE(SUM(body_coverage='skipped'),0)
                 FROM mail_index
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3
                   AND gm_labels != ''
                   AND EXISTS (SELECT 1 FROM json_each(gm_labels) WHERE value = ?4)",
                params![storage, all_mail, all_uv, label],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            let coverage = Coverage {
                account_id: target.account_id.clone(),
                receive_epoch: target.receive_epoch,
                folder: target.folder.clone(),
                uid_validity: Some(all_uv),
                indexed,
                total: Some(indexed),
                full,
                prefix,
                skipped,
                snapshot_at,
                error: None,
                flags_revision: Some(folder_flags_rev),
            };
            let mut stmt = conn.prepare(
                "SELECT summary,date,uid FROM mail_index
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3
                   AND gm_labels != ''
                   AND EXISTS (SELECT 1 FROM json_each(gm_labels) WHERE value = ?4)
                   AND (?5 IS NULL OR date<?5 OR (date=?5 AND uid<?6))
                 ORDER BY date DESC,uid DESC LIMIT ?7",
            )?;
            let rows = stmt.query_map(
                params![
                    storage,
                    all_mail,
                    all_uv,
                    label,
                    position.as_ref().map(|p| p.date),
                    position.as_ref().map(|p| p.uid),
                    (page_size + 1) as i64,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, u32>(2)?,
                    ))
                },
            )?;
            let mut items = Vec::new();
            for row in rows {
                let (json, date, uid) = row?;
                let mut summary: Summary =
                    serde_json::from_str(&json).context("本地摘要损坏，请重新建立索引")?;
                stamp(&mut summary, &storage, all_uv);
                summary.folder = all_mail.clone();
                summary.uid = uid;
                summary.date = date;
                items.push(summary);
            }
            let has_more = items.len() > page_size;
            items.truncate(page_size);
            let next_cursor = if has_more {
                let last = items
                    .last()
                    .expect("a nonempty page precedes another local page");
                Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&SnapshotCursor {
                    target: target.clone(),
                    uid_validity: all_uv,
                    date: last.date,
                    uid: last.uid,
                })?))
            } else {
                None
            };
            let revision = conn.query_row(
                "SELECT revision FROM mail_index_revision WHERE id=1",
                [],
                |r| r.get(0),
            )?;
            return Ok(SnapshotPage {
                page: SearchPage {
                    items,
                    coverage: vec![coverage],
                    has_more,
                    next_cursor,
                    revision,
                    flags_revision: Some(folder_flags_rev),
                },
                headers_complete: true,
            });
        }

        let folder_flags_rev = flags_revs
            .get(&(storage.clone(), target.folder.clone()))
            .copied()
            .unwrap_or(0);
        drop(flags_revs);
        let meta: Option<(u32, u32, i64, bool)> = conn.query_row(
            "SELECT uid_validity,total,updated_at,complete FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
            params![storage, target.folder],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).optional()?;
        let validity = meta.filter(|m| m.0 > 0).map(|m| m.0);
        let position: Option<SnapshotCursor> = cursor
            .map(|encoded| -> Result<_> {
                let position: SnapshotCursor = serde_json::from_slice(
                    &URL_SAFE_NO_PAD
                        .decode(encoded)
                        .context("本地列表分页已失效，请刷新后重试")?,
                )
                .context("本地列表分页已失效，请刷新后重试")?;
                if position.target != *target || Some(position.uid_validity) != validity {
                    bail!("邮箱身份已有变化，请刷新本地列表后重试");
                }
                Ok(position)
            })
            .transpose()?;
        let (indexed, full, prefix, skipped): (u32, u32, u32, u32) = conn.query_row(
            "SELECT COUNT(*),COALESCE(SUM(body_coverage='full'),0),COALESCE(SUM(body_coverage='prefix'),0),COALESCE(SUM(body_coverage='skipped'),0) FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
            params![storage, target.folder, validity],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        let headers_complete = validity.is_some()
            && meta
                .is_some_and(|(_, total, _, complete)| complete || (total > 0 && indexed == total));
        let coverage = Coverage {
            account_id: target.account_id.clone(),
            receive_epoch: target.receive_epoch,
            folder: target.folder.clone(),
            uid_validity: validity,
            indexed,
            total: meta.filter(|m| m.1 > 0 || m.3).map(|m| m.1),
            full,
            prefix,
            skipped,
            snapshot_at: meta.map(|m| m.2),
            error: None,
            flags_revision: Some(folder_flags_rev),
        };
        let mut stmt = conn.prepare(
            "SELECT summary,date,uid FROM mail_index
             WHERE account_id=?1 AND folder=?2 AND uid_validity=?3
               AND (?4 IS NULL OR date<?4 OR (date=?4 AND uid<?5))
             ORDER BY date DESC,uid DESC LIMIT ?6",
        )?;
        let rows = stmt.query_map(
            params![
                storage,
                target.folder,
                validity,
                position.as_ref().map(|p| p.date),
                position.as_ref().map(|p| p.uid),
                (page_size + 1) as i64,
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, u32>(2)?,
                ))
            },
        )?;
        let mut items = Vec::new();
        for row in rows {
            let (json, date, uid) = row?;
            let mut summary: Summary =
                serde_json::from_str(&json).context("本地摘要损坏，请重新建立索引")?;
            stamp(
                &mut summary,
                &storage,
                validity.expect("rows require a proven generation"),
            );
            summary.folder = target.folder.clone();
            summary.uid = uid;
            summary.date = date;
            items.push(summary);
        }
        let has_more = items.len() > page_size;
        items.truncate(page_size);
        let next_cursor = if has_more {
            let last = items
                .last()
                .expect("a nonempty page precedes another local page");
            Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&SnapshotCursor {
                target: target.clone(),
                uid_validity: last.uid_validity,
                date: last.date,
                uid: last.uid,
            })?))
        } else {
            None
        };
        let revision = conn.query_row(
            "SELECT revision FROM mail_index_revision WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        Ok(SnapshotPage {
            page: SearchPage {
                items,
                coverage: vec![coverage],
                has_more,
                next_cursor,
                revision,
                flags_revision: Some(folder_flags_rev),
            },
            headers_complete,
        })
    }
    /// Query exact receive namespaces with explicit coverage and revision-bound pagination.
    pub fn search_page(&self, request: &SearchRequest) -> Result<SearchPage> {
        let mut normalized = request.clone();
        normalized.cursor = None;
        normalized.targets.sort();
        normalized.targets.dedup();
        normalized.page_size = normalized.page_size.clamp(1, 200);
        normalized.query = normalized.query.trim().to_lowercase();
        if normalized.sort.is_empty() {
            normalized.sort = "dateDesc".into();
        }
        if !matches!(normalized.sort.as_str(), "dateAsc" | "dateDesc") {
            bail!("搜索排序无效");
        }
        if normalized
            .after
            .zip(normalized.before)
            .is_some_and(|(a, b)| a >= b)
        {
            bail!("搜索日期范围无效");
        }
        if normalized.targets.len() > 200 {
            bail!("本次范围超过 200 个文件夹，请缩小搜索范围");
        }
        if normalized
            .targets
            .iter()
            .any(|t| t.account_id.is_empty() || t.receive_epoch == 0 || t.folder.is_empty())
        {
            bail!("搜索范围包含未确认的邮箱身份");
        }
        let fingerprint = URL_SAFE_NO_PAD.encode(
            ring::digest::digest(&ring::digest::SHA256, &serde_json::to_vec(&normalized)?).as_ref(),
        );
        let flags_revs = self.flags_revisions.lock().unwrap();
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        let conn: &Connection = &tx;
        let revision = conn.query_row(
            "SELECT revision FROM mail_index_revision WHERE id=1",
            [],
            |r| r.get::<_, u64>(0),
        )?;
        let offset = if let Some(cursor) = &request.cursor {
            let cursor: Cursor = serde_json::from_slice(
                &URL_SAFE_NO_PAD
                    .decode(cursor)
                    .context("搜索分页已失效，请刷新结果")?,
            )
            .context("搜索分页已失效，请刷新结果")?;
            if cursor.revision != revision || cursor.query != fingerprint {
                bail!("搜索结果已有变化，请刷新后继续浏览");
            }
            cursor.offset
        } else {
            0
        };
        let mut coverage = Vec::new();
        let mut clauses = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        for target in &normalized.targets {
            let key = namespace(&target.account_id, target.receive_epoch);
            let folder_flags_rev = flags_revs
                .get(&(key.clone(), target.folder.clone()))
                .copied()
                .unwrap_or(0);
            let meta:Option<(u32,u32,i64,bool)>=conn.query_row("SELECT uid_validity,total,updated_at,complete FROM mail_index_meta WHERE account_id=?1 AND folder=?2",params![key,target.folder],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            let validity = meta.filter(|m| m.0 > 0).map(|m| m.0);
            let (indexed,full,prefix,skipped):(u32,u32,u32,u32)=conn.query_row("SELECT COUNT(*),COALESCE(SUM(body_coverage='full'),0),COALESCE(SUM(body_coverage='prefix'),0),COALESCE(SUM(body_coverage='skipped'),0) FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",params![key,target.folder,validity],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
            coverage.push(Coverage {
                account_id: target.account_id.clone(),
                receive_epoch: target.receive_epoch,
                folder: target.folder.clone(),
                uid_validity: validity,
                indexed,
                total: meta.filter(|m| m.1 > 0 || m.3).map(|m| m.1),
                full,
                prefix,
                skipped,
                snapshot_at: meta.map(|m| m.2),
                error: None,
                flags_revision: Some(folder_flags_rev),
            });
            clauses.push(
                "(mail_index.account_id=? AND mail_index.folder=? AND mail_index.uid_validity=?)"
                    .to_string(),
            );
            values.extend([
                key.into(),
                target.folder.clone().into(),
                validity
                    .map(|v| (v as i64).into())
                    .unwrap_or(rusqlite::types::Value::Null),
            ]);
        }
        drop(flags_revs);
        let single_flags_rev = if coverage.len() == 1 {
            coverage[0].flags_revision
        } else {
            None
        };
        if clauses.is_empty() {
            return Ok(SearchPage {
                items: vec![],
                coverage,
                has_more: false,
                next_cursor: None,
                revision,
                flags_revision: single_flags_rev,
            });
        }
        let mut filter_sql = format!("WHERE ({})", clauses.join(" OR "));
        if !normalized.query.is_empty() {
            if let Some(escaped) = fts5_trigram_match_expr(&normalized.query) {
                filter_sql.push_str(
                    " AND mail_index.rowid IN (SELECT rowid FROM mail_index_fts WHERE mail_index_fts MATCH ?) AND instr(mail_index.haystack,?)>0",
                );
                values.push(escaped.into());
                values.push(normalized.query.clone().into());
            } else {
                filter_sql.push_str(" AND instr(mail_index.haystack,?)>0");
                values.push(normalized.query.clone().into());
            }
        }
        if normalized.unread_only {
            filter_sql.push_str(" AND mail_index.seen=0");
        }
        if normalized.flagged_only {
            filter_sql.push_str(" AND mail_index.flagged=1");
        }
        if normalized.attachment_only {
            filter_sql.push_str(" AND json_extract(mail_index.summary,'$.attachment')=1");
        }
        if !normalized.sender.trim().is_empty() {
            filter_sql.push_str(" AND instr(lower(json_extract(mail_index.summary,'$.fromName')||' '||json_extract(mail_index.summary,'$.fromAddr')),?)>0");
            values.push(normalized.sender.trim().to_lowercase().into());
        }
        if let Some(date) = normalized.after {
            filter_sql.push_str(" AND mail_index.date>=?");
            values.push(date.into());
        }
        if let Some(date) = normalized.before {
            filter_sql.push_str(" AND mail_index.date<?");
            values.push(date.into());
        }
        let order_clause = if normalized.sort == "dateAsc" {
            "ORDER BY date ASC,account_id,folder,uid_validity,uid ASC LIMIT ? OFFSET ?"
        } else {
            "ORDER BY date DESC,account_id,folder,uid_validity,uid DESC LIMIT ? OFFSET ?"
        };
        let sql = format!(
            "WITH matched AS (
                SELECT mail_index.summary AS summary,
                       mail_index.account_id AS account_id,
                       mail_index.folder AS folder,
                       mail_index.uid_validity AS uid_validity,
                       mail_index.uid AS uid,
                       mail_index.date AS date,
                       ROW_NUMBER() OVER (
                           PARTITION BY mail_index.account_id,
                               CASE WHEN mail_index.gm_msgid != '' THEN 'gm:' || mail_index.gm_msgid
                                    ELSE 'raw:' || mail_index.folder || char(31) || mail_index.uid_validity || char(31) || mail_index.uid
                               END
                           ORDER BY
                               CASE
                                   WHEN upper(mail_index.folder) = 'INBOX' THEN 0
                                   WHEN fs.role = 'all' THEN 1
                                   ELSE 2
                               END ASC,
                               mail_index.uid DESC
                       ) AS rn
                FROM mail_index
                LEFT JOIN mail_folder_snapshot fs
                  ON fs.account_id = mail_index.account_id
                 AND fs.folder = mail_index.folder
                {filter_sql}
            )
            SELECT summary, account_id, uid_validity
            FROM matched
            WHERE rn = 1
            {order_clause}"
        );
        values.push(((normalized.page_size + 1) as i64).into());
        values.push(i64::try_from(offset)?.into());
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
            ))
        })?;
        let mut items = Vec::new();
        for row in rows {
            let (json, key, validity) = row?;
            let mut summary: Summary =
                serde_json::from_str(&json).context("本地摘要损坏，请重新建立索引")?;
            stamp(&mut summary, &key, validity);
            items.push(summary);
        }
        let has_more = items.len() > normalized.page_size;
        items.truncate(normalized.page_size);
        let next_cursor = if has_more {
            Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
                revision,
                query: fingerprint,
                offset: offset + items.len(),
            })?))
        } else {
            None
        };
        Ok(SearchPage {
            items,
            coverage,
            has_more,
            next_cursor,
            revision,
            flags_revision: single_flags_rev,
        })
    }
    /// Upgrade searchable text from a fully cached MIME message; never parse attachment bodies.
    pub fn index_full_body(&self, source: &MessageRef, raw: &[u8]) -> Result<()> {
        source.validate()?;
        if raw.len() > crate::body_store::MAX_FILE {
            bail!("邮件超过本地全文索引大小上限");
        }
        let fixed = crate::mime::fix_headers(raw);
        let parsed = crate::mime::parse(&fixed)?;
        let mut text = String::new();
        for n in 0..parsed.text_body_count().max(parsed.html_body.len()) {
            if let Some(body) = parsed.body_text(n) {
                text.push_str(&body);
                text.push('\n');
            }
        }
        let hash = crate::attachment_index::raw_hash(raw);
        let parsed_has_date = parsed.date().is_some();
        let mut parsed_attachments =
            crate::attachment_index::parse_from_message(source, &parsed, 0, &hash);
        let key = namespace(&source.account_id, source.receive_epoch);
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let json:Option<String>=tx.query_row("SELECT summary FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",params![key,source.folder,source.uid_validity,source.uid],|r|r.get(0)).optional()?;
        let Some(json) = json else {
            bail!("原邮件快照身份已变化，未更新索引");
        };
        let summary: Summary = serde_json::from_str(&json)?;
        if !parsed_has_date {
            for item in &mut parsed_attachments {
                item.message_date = summary.date;
            }
        }
        tx.execute("UPDATE mail_index SET haystack=?5,has_body=1,body_coverage='full' WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",params![key,source.folder,source.uid_validity,source.uid,haystack(&summary,&text)])?;
        let attachments_changed =
            crate::attachment_index::replace_prepared(&tx, source, &hash, &parsed_attachments)?;
        tx.commit()?;
        drop(conn);
        if attachments_changed {
            self.bump_sidebar_account_rev(&key);
        }
        Ok(())
    }

    /// Read durable smart folder definitions without resolving them against UI selection.
    pub fn saved_views(&self) -> Result<Vec<crate::saved_views::SavedView>> {
        crate::saved_views::list(&self.read_lock())
    }
    /// Persist one explicit smart folder edit using a revision guard.
    pub fn save_view(
        &self,
        id: Option<String>,
        name: String,
        position: i64,
        spec: serde_json::Value,
        expected_revision: Option<u64>,
    ) -> Result<crate::saved_views::SavedView> {
        crate::saved_views::save(
            &mut self.lock(),
            id,
            name,
            position,
            spec,
            expected_revision,
        )
    }
    /// Delete only a smart folder definition.
    pub fn delete_view(&self, id: &str, revision: u64) -> Result<()> {
        crate::saved_views::delete(&self.lock(), id, revision)
    }
    /// Validate a folder against the last successful LIST, without adding stale index folders.
    pub fn catalog_contains(&self, target: &SearchTarget) -> Result<bool> {
        Ok(self.read_lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_folder_snapshot WHERE account_id=?1 AND folder=?2)",
            params![
                namespace(&target.account_id, target.receive_epoch),
                target.folder
            ],
            |r| r.get(0),
        )?)
    }
    /// Return only folders from the last successful LIST, excluding stale indexed folders.
    pub fn catalog_folders(&self, account: &str, epoch: u64) -> Result<Vec<imap::Folder>> {
        let conn = self.read_lock();
        let mut stmt = conn.prepare_cached(
            "SELECT folder,name,role FROM mail_folder_snapshot WHERE account_id=?1 ORDER BY folder",
        )?;
        Ok(stmt
            .query_map([namespace(account, epoch)], |r| {
                Ok(imap::Folder {
                    path: r.get(0)?,
                    name: r.get(1)?,
                    role: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Query metadata only. Opening the attachment center never downloads mailbox bodies.
    pub fn attachment_page(
        &self,
        input: &crate::attachment_index::Query,
    ) -> Result<crate::attachment_index::Page> {
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        crate::attachment_index::query(&tx, input)
    }
    /// Incrementally index already-obtained complete MIME without touching server flags.
    pub fn index_attachments(&self, source: &MessageRef, raw: &[u8]) -> Result<()> {
        let key = namespace(&source.account_id, source.receive_epoch);
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let attachments_changed = crate::attachment_index::replace(&tx, source, raw, 0)?;
        tx.commit()?;
        drop(conn);
        if attachments_changed {
            self.bump_sidebar_account_rev(&key);
        }
        Ok(())
    }
    /// Remember an unavailable prefix separately so skipped mail is never advertised as full text.
    pub fn skip_body(&self, account: &str, folder: &str, validity: u32, uid: u32) -> Result<()> {
        self.lock().execute("UPDATE mail_index SET has_body=1,body_coverage='skipped' WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4 AND body_coverage!='full'",params![account,folder,validity,uid])?;
        Ok(())
    }
}

#[cfg(test)]
mod snapshot_pagination_tests {
    use super::*;

    fn target(account: &str, epoch: u64, folder: &str) -> SearchTarget {
        SearchTarget {
            account_id: account.into(),
            receive_epoch: epoch,
            folder: folder.into(),
        }
    }

    fn insert(index: &SearchIndex, target: &SearchTarget, validity: u32, uid: u32, date: i64) {
        let storage = namespace(&target.account_id, target.receive_epoch);
        index
            .record_snapshot(&storage, &target.folder, validity)
            .unwrap();
        index
            .upsert_summaries(
                &storage,
                &target.folder,
                validity,
                &[Summary {
                    account_id: "unstamped-storage-value".into(),
                    folder: target.folder.clone(),
                    uid,
                    date,
                    subject: format!("mail {uid}"),
                    ..Default::default()
                }],
            )
            .unwrap();
    }

    fn uids(page: &impl Serialize) -> Vec<u32> {
        serde_json::to_value(page).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["uid"].as_u64().unwrap() as u32)
            .collect()
    }

    #[test]
    fn snapshot_cursor_survives_background_insertions_and_unrelated_body_updates() {
        let index = SearchIndex::in_memory().unwrap();
        let inbox = target("a", 1, "INBOX");
        for uid in 1..=5 {
            insert(&index, &inbox, 7, uid, i64::from(uid) * 10);
        }
        let first = index.snapshot_page(&inbox, None, 2).unwrap();
        assert_eq!(uids(&first), [5, 4]);
        insert(&index, &inbox, 7, 6, 60); // A new head must not shift the old page.
        insert(&index, &inbox, 7, 7, 35); // A newly indexed older row belongs in the next page.
        let archive = target("b", 1, "Archive");
        insert(&index, &archive, 9, 1, 1);
        index
            .lock()
            .execute(
                "UPDATE mail_index SET haystack='background body' WHERE account_id='b'",
                [],
            )
            .unwrap();
        let next = index
            .snapshot_page(&inbox, first.next_cursor.clone(), 2)
            .expect("local paging must continue while background indexing changes the database");
        assert_eq!(uids(&next), [7, 3]);
        let last = index
            .snapshot_page(&inbox, next.next_cursor.clone(), 2)
            .unwrap();
        assert_eq!(uids(&last), [2, 1]);
        assert!(!last.has_more);
        assert!(last.next_cursor.is_none());
    }

    #[test]
    fn snapshot_pages_equal_dates_once_and_keeps_complete_message_identity() {
        let index = SearchIndex::in_memory().unwrap();
        let inbox = target("a", 3, "INBOX");
        for uid in 1..=205 {
            insert(&index, &inbox, 9, uid, 42);
        }
        let mut cursor = None;
        let mut found = Vec::new();
        loop {
            let page = index.snapshot_page(&inbox, cursor, 37).unwrap();
            for item in &page.items {
                assert_eq!(
                    (
                        &*item.account_id,
                        item.receive_epoch,
                        &*item.folder,
                        item.uid_validity
                    ),
                    ("a", 3, "INBOX", 9)
                );
                found.push(item.uid);
            }
            if !page.has_more {
                break;
            }
            cursor = page.next_cursor.clone();
        }
        assert_eq!(found, (1..=205).rev().collect::<Vec<_>>());
    }

    #[test]
    fn snapshot_cursor_binds_account_epoch_folder_and_mailbox_generation() {
        let index = SearchIndex::in_memory().unwrap();
        let inbox = target("a", 2, "INBOX");
        for uid in 1..=3 {
            insert(&index, &inbox, 7, uid, i64::from(uid));
        }
        let cursor = index
            .snapshot_page(&inbox, None, 1)
            .unwrap()
            .next_cursor
            .clone();
        for other in [
            target("b", 2, "INBOX"),
            target("a", 1, "INBOX"),
            target("a", 2, "Archive"),
        ] {
            assert!(index.snapshot_page(&other, cursor.clone(), 1).is_err());
        }
        insert(&index, &inbox, 8, 2, 2);
        assert!(index.snapshot_page(&inbox, cursor, 1).is_err());
        let fresh = index.snapshot_page(&inbox, None, 1).unwrap();
        assert_eq!(uids(&fresh), [2]);
        assert_eq!(fresh.items[0].uid_validity, 8);
    }

    #[test]
    fn snapshot_incomplete_metadata_keeps_local_pages_without_claiming_complete_coverage() {
        let index = SearchIndex::in_memory().unwrap();
        let inbox = target("a", 1, "INBOX");
        for uid in 1..=3 {
            insert(&index, &inbox, 7, uid, i64::from(uid));
        }
        index.save_meta("a", "INBOX", 7, true, 3, 3, 0).unwrap();
        index.invalidate_folder("a", "INBOX").unwrap();
        let first = index.snapshot_page(&inbox, None, 2).unwrap();
        assert_eq!(uids(&first), [3, 2]);
        let json = serde_json::to_value(&first).unwrap();
        assert_eq!(json["headersComplete"], false);
        assert_eq!(json["coverage"][0]["total"], serde_json::Value::Null);
        assert!(first.has_more);
        let last = index
            .snapshot_page(&inbox, first.next_cursor.clone(), 2)
            .unwrap();
        assert_eq!(uids(&last), [1]);
        assert!(!last.has_more);
        assert_eq!(
            serde_json::to_value(&last).unwrap()["headersComplete"],
            false
        );
        index.save_meta("a", "INBOX", 7, false, 3, 3, 0).unwrap();
        let complete = index.snapshot_page(&inbox, None, 2).unwrap();
        assert_eq!(
            serde_json::to_value(&complete).unwrap()["headersComplete"],
            true
        );
        assert!(
            complete.has_more,
            "complete coverage can still have another local page"
        );
    }

    #[test]
    fn snapshot_cursor_survives_anchor_deletion_without_skipping_older_rows() {
        let index = SearchIndex::in_memory().unwrap();
        let inbox = target("a", 1, "INBOX");
        for uid in 1..=4 {
            insert(&index, &inbox, 7, uid, i64::from(uid));
        }
        let first = index.snapshot_page(&inbox, None, 2).unwrap();
        assert_eq!(uids(&first), [4, 3]);
        index.remove_confirmed("a", "INBOX", 7, 3).unwrap();
        let second = index
            .snapshot_page(&inbox, first.next_cursor.clone(), 2)
            .expect("confirmed removal must not invalidate an older-row anchor");
        assert_eq!(uids(&second), [2, 1]);
    }
}
