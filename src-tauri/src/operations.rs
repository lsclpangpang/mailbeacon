//! Explicit, durable outcomes for user-initiated mail mutations.
use crate::{AppState, download_protocol, imap, lanes::Stream, mail_ref::MessageRef};
use anyhow::{Result, anyhow, bail};
use async_imap::{
    Session,
    imap_proto::{AttributeValue, Response, ResponseCode, Status, rfc4315::UidSetMember},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Mutex,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub operation_id: String,
    pub action: String,
    pub items: Vec<MessageRef>,
    pub value: Option<bool>,
    pub target: Option<String>,
    #[serde(default)]
    pub permanent_confirmed: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Undo {
    pub destination: MessageRef,
    pub original: MessageRef,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemResult {
    pub source: MessageRef,
    pub status: String,
    pub message: String,
    pub undo: Option<Undo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags_revision: Option<u64>,
}
impl ItemResult {
    fn new(source: &MessageRef, status: &str, message: impl ToString) -> Self {
        Self {
            source: source.clone(),
            status: status.into(),
            message: message.to_string(),
            undo: None,
            flags_revision: None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub operation_id: String,
    pub items: Vec<ItemResult>,
    pub undo_token: Option<String>,
    pub expires_at: i64,
}
pub struct Journal(Mutex<Connection>);
impl Journal {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS mail_operations (id TEXT PRIMARY KEY, request TEXT NOT NULL, result TEXT NOT NULL, finished INTEGER NOT NULL DEFAULT 0, undo_used INTEGER NOT NULL DEFAULT 0);")?;
        // An interrupted mutation has no safe replay. Its per-item checkpoints are retained.
        db.execute("UPDATE mail_operations SET finished=1 WHERE finished=0", [])?;
        Ok(Self(Mutex::new(db)))
    }
    fn claim(&self, request: &Request) -> Result<Option<Outcome>> {
        if request.operation_id.is_empty()
            || request.operation_id.len() > 128
            || request.items.is_empty()
            || request.items.len() > 2000
        {
            bail!("操作请求无效或超过每次 2000 封，请重新选择");
        }
        let mut unique = HashSet::new();
        if request.items.iter().any(|m| !unique.insert(m)) {
            bail!("操作中包含重复邮件");
        }
        let encoded = serde_json::to_string(request)?;
        let db = self.0.lock().unwrap();
        let old: Option<(String, String)> = db
            .query_row(
                "SELECT request,result FROM mail_operations WHERE id=?1",
                [&request.operation_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((old_request, result)) = old {
            if old_request != encoded {
                bail!("操作编号已用于其他请求，已阻止重复提交");
            }
            return Ok(Some(serde_json::from_str(&result)?));
        }
        let outcome = Outcome {
            operation_id: request.operation_id.clone(),
            items: request
                .items
                .iter()
                .map(|m| ItemResult::new(m, "unknown", "尚未确认完成，请刷新核对；不会自动重试"))
                .collect(),
            undo_token: None,
            expires_at: 0,
        };
        db.execute(
            "INSERT INTO mail_operations (id,request,result) VALUES (?1,?2,?3)",
            params![
                request.operation_id,
                encoded,
                serde_json::to_string(&outcome)?
            ],
        )?;
        Ok(None)
    }
    fn save(&self, result: &Outcome, finished: bool) -> Result<()> {
        self.0.lock().unwrap().execute(
            "UPDATE mail_operations SET result=?2,finished=?3 WHERE id=?1",
            params![
                result.operation_id,
                serde_json::to_string(result)?,
                finished
            ],
        )?;
        Ok(())
    }
    fn take_undo(&self, token: &str, now: i64) -> Result<Vec<Undo>> {
        let db = self.0.lock().unwrap();
        let (json, used, finished): (String, bool, bool) = db.query_row(
            "SELECT result,undo_used,finished FROM mail_operations WHERE id=?1",
            [token],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let result: Outcome = serde_json::from_str(&json)?;
        if used
            || !finished
            || result.undo_token.as_deref() != Some(token)
            || now >= result.expires_at
        {
            bail!("撤销已过期或已执行，请到目标文件夹核对");
        }
        db.execute(
            "UPDATE mail_operations SET undo_used=1 WHERE id=?1",
            [token],
        )?;
        Ok(result.items.into_iter().filter_map(|m| m.undo).collect())
    }
    pub fn recent(&self) -> Result<Vec<Outcome>> {
        let db = self.0.lock().unwrap();
        let mut stmt =
            db.prepare("SELECT result FROM mail_operations ORDER BY rowid DESC LIMIT 30")?;
        let values = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        values
            .into_iter()
            .map(|s| serde_json::from_str(&s).map_err(Into::into))
            .collect()
    }
}

const MAX_BATCH_UIDS: usize = 250;
const MAX_OPERATION_ITEMS: usize = 2000;

fn expand_uid_members(values: &[UidSetMember], max_len: usize) -> Option<Vec<u32>> {
    if values.is_empty() || max_len == 0 || max_len > MAX_OPERATION_ITEMS {
        return None;
    }
    let mut total: u64 = 0;
    for member in values {
        let len = match member {
            UidSetMember::Uid(u) => {
                if *u == 0 {
                    return None;
                }
                1
            }
            UidSetMember::UidRange(r) => {
                let (start, end) = (*r.start(), *r.end());
                if start == 0 || end == 0 || start > end {
                    return None;
                }
                u64::from(end) - u64::from(start) + 1
            }
        };
        total = total.checked_add(len)?;
        if total > max_len as u64 {
            return None;
        }
    }
    let mut out = Vec::with_capacity(total as usize);
    let mut seen = HashSet::with_capacity(total as usize);
    for member in values {
        match member {
            UidSetMember::Uid(u) => {
                if !seen.insert(*u) {
                    return None;
                }
                out.push(*u);
            }
            UidSetMember::UidRange(r) => {
                for u in *r.start()..=*r.end() {
                    if !seen.insert(u) {
                        return None;
                    }
                    out.push(u);
                }
            }
        }
    }
    Some(out)
}

fn copy_mappings(
    code: &ResponseCode<'_>,
    expected: &[u32],
) -> Option<(u32, HashMap<u32, u32>)> {
    match code {
        ResponseCode::CopyUid(validity, from, to)
            if *validity > 0 && !expected.is_empty() && expected.len() <= MAX_OPERATION_ITEMS =>
        {
            let from_uids = expand_uid_members(from, expected.len())?;
            let to_uids = expand_uid_members(to, expected.len())?;
            if from_uids.is_empty() || from_uids.len() != to_uids.len() {
                return None;
            }
            let expected_set: HashSet<u32> = expected.iter().copied().collect();
            if from_uids.iter().any(|u| !expected_set.contains(u)) {
                return None;
            }
            let map: HashMap<u32, u32> = from_uids.into_iter().zip(to_uids).collect();
            Some((*validity, map))
        }
        _ => None,
    }
}

fn copy_mapping(code: &ResponseCode<'_>, expected: u32) -> Option<(u32, u32)> {
    let (validity, map) = copy_mappings(code, &[expected])?;
    Some((validity, *map.get(&expected)?))
}

#[derive(Default)]
struct Reply {
    mapping: Option<(u32, u32)>,
    flags: Option<Vec<String>>,
}

#[derive(Default)]
struct BatchReply {
    mappings: Option<(u32, HashMap<u32, u32>)>,
    flags_by_uid: HashMap<u32, Vec<String>>,
}

// Preserve tagged AND untagged COPYUID, but only after the matching tagged OK.
async fn batch_command<T: Stream>(
    s: &mut Session<T>,
    text: &str,
    expected_uids: &[u32],
) -> Result<BatchReply> {
    let expected_set: HashSet<u32> = expected_uids.iter().copied().collect();
    tokio::time::timeout(imap::OP_TIMEOUT, async {
        let tag = s.run_command(text).await?;
        let mut reply = BatchReply::default();
        loop {
            let next = s
                .read_response()
                .await?
                .ok_or_else(|| anyhow!("连接中断，服务器未确认操作结果"))?;
            match next.parsed() {
                Response::Done {
                    tag: actual,
                    status,
                    outcome,
                } => {
                    if actual != &tag || *status != Status::Ok {
                        bail!("服务器未确认操作成功：{outcome:?}");
                    }
                    if let Some(code) = &outcome.code {
                        reply.mappings = copy_mappings(code, expected_uids).or(reply.mappings);
                    }
                    return Ok(reply);
                }
                Response::Data {
                    status: Status::Bye,
                    ..
                } => bail!("服务器断开连接，结果尚未确认"),
                Response::Data {
                    status: Status::Ok,
                    outcome,
                } => {
                    if let Some(code) = &outcome.code {
                        reply.mappings = copy_mappings(code, expected_uids).or(reply.mappings);
                    }
                }
                Response::Fetch(_, attrs) => {
                    let uid = attrs.iter().find_map(|a| match a {
                        AttributeValue::Uid(u) if expected_set.contains(u) => Some(*u),
                        _ => None,
                    });
                    if let Some(uid) = uid {
                        let flags = attrs
                            .iter()
                            .find_map(|a| match a {
                                AttributeValue::Flags(flags) => {
                                    Some(flags.iter().map(ToString::to_string).collect())
                                }
                                _ => None,
                            })
                            .unwrap_or_default();
                        reply.flags_by_uid.insert(uid, flags);
                    }
                }
                _ => {}
            }
        }
    })
    .await?
}

async fn command<T: Stream>(s: &mut Session<T>, text: &str, uid: u32) -> Result<Reply> {
    let mut batch = batch_command(s, text, &[uid]).await?;
    Ok(Reply {
        mapping: batch
            .mappings
            .and_then(|(v, m)| m.get(&uid).copied().map(|dst| (v, dst))),
        flags: batch.flags_by_uid.remove(&uid),
    })
}
async fn validity<T: Stream>(s: &mut Session<T>, folder: &str) -> Result<u32> {
    let result = tokio::time::timeout(
        imap::OP_TIMEOUT,
        download_protocol::checked_command(
            s,
            &format!("SELECT {}", download_protocol::quoted_mailbox(folder)?),
        ),
    )
    .await??;
    result
        .into_iter()
        .find_map(|r| match r {
            download_protocol::ArchiveData::Validity(v) if v > 0 => Some(v),
            _ => None,
        })
        .ok_or_else(|| anyhow!("服务器未确认文件夹代际，已停止操作"))
}
// Once a modifying command has been issued, any failure is conservatively unknown.
// COPY + STORE + EXPUNGE can partially succeed even when a later command says NO.
#[cfg(test)]
async fn mutate<T: Stream>(
    s: &mut Session<T>,
    source: &MessageRef,
    epoch: u64,
    action: &str,
    value: Option<bool>,
    target: Option<&str>,
    confirmed: bool,
    expected_target_validity: Option<u32>,
) -> ItemResult {
    let mut started = false;
    let result: Result<Option<Undo>> = async {
        source.validate()?;
        if source.receive_epoch != epoch {
            bail!("账户收信服务器已变化，请刷新后重新选择");
        }
        if let Some(expected) = expected_target_validity {
            let actual = validity(s, target.ok_or_else(|| anyhow!("缺少撤销目标"))?).await?;
            if actual != expected {
                bail!("原文件夹已被替换，无法安全撤销");
            }
        }
        let actual = validity(s, &source.folder).await?;
        source.validate_current(epoch, actual)?;
        let flags = command(
            s,
            &format!("UID FETCH {} (UID FLAGS)", source.uid),
            source.uid,
        )
        .await?
        .flags
        .ok_or_else(|| anyhow!("原邮件已不存在，请刷新列表"))?;
        if action == "seen" || action == "flagged" {
            let value = value.ok_or_else(|| anyhow!("缺少标记值"))?;
            let flag = if action == "seen" {
                "\\Seen"
            } else {
                "\\Flagged"
            };
            if flags.iter().any(|f| f.eq_ignore_ascii_case(flag)) == value {
                return Ok(None);
            }
            started = true;
            command(
                s,
                &format!(
                    "UID STORE {} {}FLAGS.SILENT ({flag})",
                    source.uid,
                    if value { "+" } else { "-" }
                ),
                source.uid,
            )
            .await?;
            let after = command(
                s,
                &format!("UID FETCH {} (UID FLAGS)", source.uid),
                source.uid,
            )
            .await?
            .flags
            .ok_or_else(|| anyhow!("标记后邮件已消失"))?;
            if after.iter().any(|f| f.eq_ignore_ascii_case(flag)) != value {
                bail!("服务器未保留请求的标记，请刷新核对");
            }
            return Ok(None);
        }
        if target.is_none() && !confirmed {
            bail!("彻底删除前需要确认；尚未删除邮件");
        }
        let caps = tokio::time::timeout(imap::OP_TIMEOUT, s.capabilities()).await??;
        let can_move = caps.has_str("MOVE");
        let uidplus = caps.has_str("UIDPLUS");
        if (target.is_none() || !can_move) && !uidplus {
            bail!("服务器无法按单封安全删除，已停止操作");
        }
        let mapped = if let Some(target) = target {
            if imap::mailbox_eq(&source.folder, target) {
                bail!("邮件已在目标文件夹");
            }
            let mailbox = download_protocol::quoted_mailbox(target)?;
            started = true;
            let reply = command(
                s,
                &format!(
                    "UID {} {} {mailbox}",
                    if can_move { "MOVE" } else { "COPY" },
                    source.uid
                ),
                source.uid,
            )
            .await?;
            if reply.mapping.is_none() {
                bail!(if can_move {
                    "服务器未返回可靠的移动编号，结果待确认；请刷新目标文件夹核对，勿重复操作"
                } else {
                    "服务器未返回可靠的复制编号，副本可能已建立；已保留原邮件，请核对后再处理"
                });
            }
            reply.mapping
        } else {
            None
        };
        if target.is_none() || !can_move {
            started = true;
            command(
                s,
                &format!("UID STORE {} +FLAGS.SILENT (\\Deleted)", source.uid),
                source.uid,
            )
            .await?;
            command(s, &format!("UID EXPUNGE {}", source.uid), source.uid).await?;
        }
        // A tagged OK on MOVE may be a no-op for a vanished UID. Verify source removal.
        if command(
            s,
            &format!("UID FETCH {} (UID FLAGS)", source.uid),
            source.uid,
        )
        .await?
        .flags
        .is_some()
        {
            bail!("服务器未移除原邮件，请刷新核对，勿重复操作");
        }
        Ok(target
            .zip(mapped)
            .map(|(folder, (uid_validity, uid))| Undo {
                original: source.clone(),
                destination: MessageRef {
                    folder: folder.into(),
                    uid_validity,
                    uid,
                    ..source.clone()
                },
            }))
    }
    .await;
    match result {
        Ok(undo) => ItemResult {
            undo,
            ..ItemResult::new(source, "succeeded", "已完成")
        },
        Err(e) => ItemResult::new(
            source,
            if started { "unknown" } else { "failed" },
            format!("{e:#}"),
        ),
    }
}

#[derive(Debug)]
struct BatchMutationError(Vec<ItemResult>);
impl std::fmt::Display for BatchMutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let msg = self
            .0
            .first()
            .map(|r| r.message.as_str())
            .unwrap_or("批量操作未确认完成");
        write!(f, "{msg}")
    }
}
impl std::error::Error for BatchMutationError {}

#[cfg(test)]
async fn mutate_indexed<T: Stream>(
    session: &mut Session<T>,
    index: Option<&crate::search_index::SearchIndex>,
    source: &MessageRef,
    epoch: u64,
    action: &str,
    value: Option<bool>,
    target: Option<&str>,
    confirmed: bool,
    expected_target_validity: Option<u32>,
) -> ItemResult {
    let mut outcome = mutate(
        session,
        source,
        epoch,
        action,
        value,
        target,
        confirmed,
        expected_target_validity,
    )
    .await;
    if matches!(action, "seen" | "flagged") && outcome.status == "succeeded" {
        if let Some(index) = index {
            match index.confirm_source_flags(
                source,
                (action == "seen").then_some(value.unwrap_or(false)),
                (action == "flagged").then_some(value.unwrap_or(false)),
            ) {
                Ok(revision) => outcome.flags_revision = Some(revision),
                Err(error) => eprintln!("更新标记后的索引失败：{error:#}"),
            }
        }
    }
    if !matches!(action, "seen" | "flagged")
        && matches!(outcome.status.as_str(), "succeeded" | "unknown")
    {
        if let Some(index) = index {
            let namespace = crate::mail_ref::namespace(&source.account_id, source.receive_epoch);
            let source_result = if outcome.status == "succeeded" {
                index.remove_confirmed(&namespace, &source.folder, source.uid_validity, source.uid)
            } else {
                index.invalidate_folder(&namespace, &source.folder)
            };
            if let Err(error) = source_result {
                eprintln!("更新移动后的源索引失败：{error:#}");
            }
            if let Some(folder) = target {
                if let Err(error) = index.invalidate_folder(&namespace, folder) {
                    eprintln!("失效移动后的目标索引失败：{error:#}");
                }
            }
        }
    }
    outcome
}

/// Execute a homogeneous group `(account_id, receive_epoch, folder, uid_validity)` in `O(1)`
/// IMAP round-trips (`<= MAX_BATCH_UIDS` per command) while preserving exact per-UID safety.
/// Returns `(results, Option<(selected_folder, selected_validity)>, connection_healthy)`.
async fn mutate_batch<T: Stream>(
    s: &mut Session<T>,
    sources: &[MessageRef],
    epoch: u64,
    action: &str,
    value: Option<bool>,
    target: Option<&str>,
    confirmed: bool,
    expected_target_validity: Option<u32>,
    cached_selected_validity: Option<u32>,
) -> (Vec<ItemResult>, Option<(String, u32)>, bool) {
    if sources.is_empty() {
        return (Vec::new(), None, true);
    }
    for src in sources {
        if let Err(e) = src.validate() {
            return (
                sources
                    .iter()
                    .map(|m| ItemResult::new(m, "failed", format!("{e:#}")))
                    .collect(),
                None,
                true,
            );
        }
        if src.receive_epoch != epoch {
            return (
                sources
                    .iter()
                    .map(|m| {
                        ItemResult::new(m, "failed", "账户收信服务器已变化，请刷新后重新选择")
                    })
                    .collect(),
                None,
                true,
            );
        }
    }
    let folder = &sources[0].folder;
    let expected_validity = sources[0].uid_validity;

    // 1. Optional undo target UIDVALIDITY check (forces re-selecting source afterwards).
    let mut reuse_selected = cached_selected_validity;
    if let Some(expected) = expected_target_validity {
        let Some(target_folder) = target else {
            return (
                sources
                    .iter()
                    .map(|m| ItemResult::new(m, "failed", "缺少撤销目标"))
                    .collect(),
                None,
                true,
            );
        };
        reuse_selected = None;
        match validity(s, target_folder).await {
            Ok(actual) => {
                if actual != expected {
                    return (
                        sources
                            .iter()
                            .map(|m| ItemResult::new(m, "failed", "原文件夹已被替换，无法安全撤销"))
                            .collect(),
                        Some((target_folder.to_string(), actual)),
                        true,
                    );
                }
            }
            Err(e) => {
                let healthy = !download_protocol::connection_problem(&e);
                return (
                    sources
                        .iter()
                        .map(|m| ItemResult::new(m, "failed", format!("{e:#}")))
                        .collect(),
                    None,
                    healthy,
                );
            }
        }
    }

    // 2. Ensure source mailbox is selected with matching UIDVALIDITY (0 RTT when already selected).
    let (actual_validity, mut selected_after) = match reuse_selected {
        Some(v) if v == expected_validity => (v, Some((folder.clone(), v))),
        _ => match validity(s, folder).await {
            Ok(v) => (v, Some((folder.clone(), v))),
            Err(e) => {
                let healthy = !download_protocol::connection_problem(&e);
                return (
                    sources
                        .iter()
                        .map(|m| ItemResult::new(m, "failed", format!("{e:#}")))
                        .collect(),
                    None,
                    healthy,
                );
            }
        },
    };
    if let Err(e) = sources[0].validate_current(epoch, actual_validity) {
        return (
            sources
                .iter()
                .map(|m| ItemResult::new(m, "failed", format!("{e:#}")))
                .collect(),
            selected_after,
            true,
        );
    }

    // Pre-validate action parameters once for the whole batch.
    if action == "seen" || action == "flagged" {
        if value.is_none() {
            return (
                sources
                    .iter()
                    .map(|m| ItemResult::new(m, "failed", "缺少标记值"))
                    .collect(),
                selected_after,
                true,
            );
        }
    } else {
        if target.is_none() && !confirmed {
            return (
                sources
                    .iter()
                    .map(|m| ItemResult::new(m, "failed", "彻底删除前需要确认；尚未删除邮件"))
                    .collect(),
                selected_after,
                true,
            );
        }
        if let Some(target_folder) = target {
            if imap::mailbox_eq(folder, target_folder) {
                return (
                    sources
                        .iter()
                        .map(|m| ItemResult::new(m, "failed", "邮件已在目标文件夹"))
                        .collect(),
                    selected_after,
                    true,
                );
            }
            if let Err(e) = download_protocol::quoted_mailbox(target_folder) {
                return (
                    sources
                        .iter()
                        .map(|m| ItemResult::new(m, "failed", format!("{e:#}")))
                        .collect(),
                    selected_after,
                    true,
                );
            }
        }
    }

    // Query capabilities once for move/delete batches.
    let can_move = if action == "seen" || action == "flagged" {
        false
    } else {
        match tokio::time::timeout(imap::OP_TIMEOUT, s.capabilities()).await {
            Ok(Ok(caps)) => {
                let can_move = caps.has_str("MOVE");
                let uidplus = caps.has_str("UIDPLUS");
                if (target.is_none() || !can_move) && !uidplus {
                    return (
                        sources
                            .iter()
                            .map(|m| {
                                ItemResult::new(m, "failed", "服务器无法按单封安全删除，已停止操作")
                            })
                            .collect(),
                        selected_after,
                        true,
                    );
                }
                can_move
            }
            Ok(Err(e)) => {
                return (
                    sources
                        .iter()
                        .map(|m| ItemResult::new(m, "failed", format!("{e:#}")))
                        .collect(),
                    None,
                    false,
                );
            }
            Err(_) => {
                return (
                    sources
                        .iter()
                        .map(|m| ItemResult::new(m, "failed", "读取服务器能力超时"))
                        .collect(),
                    None,
                    false,
                );
            }
        }
    };

    let mut all_results = Vec::with_capacity(sources.len());
    let mut healthy = true;
    for (chunk_idx, chunk) in sources.chunks(MAX_BATCH_UIDS).enumerate() {
        if !healthy {
            all_results.extend(chunk.iter().map(|m| {
                ItemResult::new(
                    m,
                    "failed",
                    "前序批次连接异常中断，尚未执行本批邮件；请刷新后重试",
                )
            }));
            let _ = chunk_idx;
            continue;
        }
        let (chunk_results, chunk_healthy) =
            mutate_chunk(s, chunk, action, value, target, can_move).await;
        if !chunk_healthy {
            healthy = false;
            selected_after = None;
        }
        all_results.extend(chunk_results);
    }
    (all_results, selected_after, healthy)
}

async fn mutate_chunk<T: Stream>(
    s: &mut Session<T>,
    chunk: &[MessageRef],
    action: &str,
    value: Option<bool>,
    target: Option<&str>,
    can_move: bool,
) -> (Vec<ItemResult>, bool) {
    let uids: Vec<u32> = chunk.iter().map(|m| m.uid).collect();
    let set = imap::uid_set(&uids);
    let preflight = match batch_command(s, &format!("UID FETCH {set} (UID FLAGS)"), &uids).await {
        Ok(r) => r,
        Err(e) => {
            let healthy = !download_protocol::connection_problem(&e);
            return (
                chunk
                    .iter()
                    .map(|m| ItemResult::new(m, "failed", format!("{e:#}")))
                    .collect(),
                healthy,
            );
        }
    };

    let mut results: Vec<Option<ItemResult>> = vec![None; chunk.len()];
    let mut active_indices = Vec::with_capacity(chunk.len());
    for (idx, src) in chunk.iter().enumerate() {
        if preflight.flags_by_uid.contains_key(&src.uid) {
            active_indices.push(idx);
        } else {
            results[idx] = Some(ItemResult::new(src, "failed", "原邮件已不存在，请刷新列表"));
        }
    }
    if active_indices.is_empty() {
        return (results.into_iter().map(|r| r.unwrap()).collect(), true);
    }

    if action == "seen" || action == "flagged" {
        let desired = value.unwrap_or(false);
        let flag = if action == "seen" {
            "\\Seen"
        } else {
            "\\Flagged"
        };
        let mut need_store = Vec::new();
        for idx in active_indices {
            let src = &chunk[idx];
            let has_flag = preflight
                .flags_by_uid
                .get(&src.uid)
                .is_some_and(|f| f.iter().any(|x| x.eq_ignore_ascii_case(flag)));
            if has_flag == desired {
                results[idx] = Some(ItemResult::new(src, "succeeded", "已完成"));
            } else {
                need_store.push(idx);
            }
        }
        if need_store.is_empty() {
            return (results.into_iter().map(|r| r.unwrap()).collect(), true);
        }
        let store_uids: Vec<u32> = need_store.iter().map(|&i| chunk[i].uid).collect();
        let store_set = imap::uid_set(&store_uids);
        let op = if desired { "+" } else { "-" };
        if let Err(e) = batch_command(
            s,
            &format!("UID STORE {store_set} {op}FLAGS.SILENT ({flag})"),
            &store_uids,
        )
        .await
        {
            let msg = format!("{e:#}");
            for idx in need_store {
                results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", &msg));
            }
            return (
                results.into_iter().map(|r| r.unwrap()).collect(),
                !download_protocol::connection_problem(&e),
            );
        }
        let after = match batch_command(
            s,
            &format!("UID FETCH {store_set} (UID FLAGS)"),
            &store_uids,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("{e:#}");
                for idx in need_store {
                    results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", &msg));
                }
                return (
                    results.into_iter().map(|r| r.unwrap()).collect(),
                    !download_protocol::connection_problem(&e),
                );
            }
        };
        for idx in need_store {
            let src = &chunk[idx];
            match after.flags_by_uid.get(&src.uid) {
                None => {
                    results[idx] = Some(ItemResult::new(src, "unknown", "标记后邮件已消失"));
                }
                Some(flags)
                    if flags.iter().any(|x| x.eq_ignore_ascii_case(flag)) != desired =>
                {
                    results[idx] = Some(ItemResult::new(
                        src,
                        "unknown",
                        "服务器未保留请求的标记，请刷新核对",
                    ));
                }
                Some(_) => {
                    results[idx] = Some(ItemResult::new(src, "succeeded", "已完成"));
                }
            }
        }
        return (results.into_iter().map(|r| r.unwrap()).collect(), true);
    }

    // Move / Copy+Delete / Permanent Delete path
    let active_uids: Vec<u32> = active_indices.iter().map(|&i| chunk[i].uid).collect();
    let active_set = imap::uid_set(&active_uids);
    let mut copy_map: Option<(u32, HashMap<u32, u32>)> = None;
    let mut delete_indices = active_indices.clone();

    if let Some(target_folder) = target {
        let mailbox = download_protocol::quoted_mailbox(target_folder).unwrap();
        let verb = if can_move { "MOVE" } else { "COPY" };
        let reply = match batch_command(
            s,
            &format!("UID {verb} {active_set} {mailbox}"),
            &active_uids,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("{e:#}");
                for idx in active_indices {
                    results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", &msg));
                }
                return (
                    results.into_iter().map(|r| r.unwrap()).collect(),
                    !download_protocol::connection_problem(&e),
                );
            }
        };
        let Some((dest_validity, map)) = reply.mappings else {
            let msg = if can_move {
                "服务器未返回可靠的移动编号，结果待确认；请刷新目标文件夹核对，勿重复操作"
            } else {
                "服务器未返回可靠的复制编号，副本可能已建立；已保留原邮件，请核对后再处理"
            };
            for idx in active_indices {
                results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", msg));
            }
            return (results.into_iter().map(|r| r.unwrap()).collect(), true);
        };
        // Only UIDs with verified COPYUID receipts proceed to source deletion/verification.
        let mut verified = Vec::with_capacity(active_indices.len());
        for idx in active_indices {
            if map.contains_key(&chunk[idx].uid) {
                verified.push(idx);
            } else {
                let msg = if can_move {
                    "服务器未返回该邮件的移动编号，结果待确认；请刷新目标文件夹核对，勿重复操作"
                } else {
                    "服务器未返回该邮件的复制编号，已保留原邮件，请核对后再处理"
                };
                results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", msg));
            }
        }
        copy_map = Some((dest_validity, map));
        delete_indices = verified;
    }

    if delete_indices.is_empty() {
        return (results.into_iter().map(|r| r.unwrap()).collect(), true);
    }
    let delete_uids: Vec<u32> = delete_indices.iter().map(|&i| chunk[i].uid).collect();
    let delete_set = imap::uid_set(&delete_uids);

    if target.is_none() || !can_move {
        if let Err(e) = batch_command(
            s,
            &format!("UID STORE {delete_set} +FLAGS.SILENT (\\Deleted)"),
            &delete_uids,
        )
        .await
        {
            let msg = format!("{e:#}");
            for idx in delete_indices {
                results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", &msg));
            }
            return (
                results.into_iter().map(|r| r.unwrap()).collect(),
                !download_protocol::connection_problem(&e),
            );
        }
        if let Err(e) =
            batch_command(s, &format!("UID EXPUNGE {delete_set}"), &delete_uids).await
        {
            let msg = format!("{e:#}");
            for idx in delete_indices {
                results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", &msg));
            }
            return (
                results.into_iter().map(|r| r.unwrap()).collect(),
                !download_protocol::connection_problem(&e),
            );
        }
    }

    let after = match batch_command(
        s,
        &format!("UID FETCH {delete_set} (UID FLAGS)"),
        &delete_uids,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => {
            let msg = format!("{e:#}");
            for idx in delete_indices {
                results[idx] = Some(ItemResult::new(&chunk[idx], "unknown", &msg));
            }
            return (
                results.into_iter().map(|r| r.unwrap()).collect(),
                !download_protocol::connection_problem(&e),
            );
        }
    };

    for idx in delete_indices {
        let src = &chunk[idx];
        if after.flags_by_uid.contains_key(&src.uid) {
            results[idx] = Some(ItemResult::new(
                src,
                "unknown",
                "服务器未移除原邮件，请刷新核对，勿重复操作",
            ));
        } else {
            let undo = target.and_then(|folder| {
                let (uid_validity, map) = copy_map.as_ref()?;
                let &dst_uid = map.get(&src.uid)?;
                Some(Undo {
                    original: src.clone(),
                    destination: MessageRef {
                        folder: folder.into(),
                        uid_validity: *uid_validity,
                        uid: dst_uid,
                        ..src.clone()
                    },
                })
            });
            results[idx] = Some(ItemResult {
                undo,
                ..ItemResult::new(src, "succeeded", "已完成")
            });
        }
    }
    (results.into_iter().map(|r| r.unwrap()).collect(), true)
}

async fn mutate_batch_indexed<T: Stream>(
    session: &mut Session<T>,
    index: Option<&crate::search_index::SearchIndex>,
    sources: &[MessageRef],
    epoch: u64,
    action: &str,
    value: Option<bool>,
    target: Option<&str>,
    confirmed: bool,
    expected_target_validity: Option<u32>,
    cached_selected_validity: Option<u32>,
) -> (Vec<ItemResult>, Option<(String, u32)>, bool) {
    let (mut outcomes, selected_after, healthy) = mutate_batch(
        session,
        sources,
        epoch,
        action,
        value,
        target,
        confirmed,
        expected_target_validity,
        cached_selected_validity,
    )
    .await;
    let Some(first) = sources.first() else {
        return (outcomes, selected_after, healthy);
    };
    if matches!(action, "seen" | "flagged") {
        let succeeded_uids: Vec<u32> = outcomes
            .iter()
            .filter(|o| o.status == "succeeded")
            .map(|o| o.source.uid)
            .collect();
        if !succeeded_uids.is_empty() {
            if let Some(index) = index {
                match index.confirm_source_flags_batch(
                    &first.account_id,
                    first.receive_epoch,
                    &first.folder,
                    first.uid_validity,
                    &succeeded_uids,
                    (action == "seen").then_some(value.unwrap_or(false)),
                    (action == "flagged").then_some(value.unwrap_or(false)),
                ) {
                    Ok(revision) => {
                        for item in &mut outcomes {
                            if item.status == "succeeded" {
                                item.flags_revision = Some(revision);
                            }
                        }
                    }
                    Err(error) => eprintln!("更新批量标记后的索引失败：{error:#}"),
                }
            }
        }
    } else {
        let any_unknown = outcomes.iter().any(|o| o.status == "unknown");
        let succeeded_uids: Vec<u32> = outcomes
            .iter()
            .filter(|o| o.status == "succeeded")
            .map(|o| o.source.uid)
            .collect();
        if (any_unknown || !succeeded_uids.is_empty())
            && let Some(index) = index
        {
            let namespace = crate::mail_ref::namespace(&first.account_id, first.receive_epoch);
            if any_unknown {
                if let Err(error) = index.invalidate_folder(&namespace, &first.folder) {
                    eprintln!("失效移动后的源索引失败：{error:#}");
                }
            } else {
                for &uid in &succeeded_uids {
                    if let Err(error) =
                        index.remove_confirmed(&namespace, &first.folder, first.uid_validity, uid)
                    {
                        eprintln!("更新移动后的源索引失败：{error:#}");
                        break;
                    }
                }
            }
            if let Some(folder) = target {
                if let Err(error) = index.invalidate_folder(&namespace, folder) {
                    eprintln!("失效移动后的目标索引失败：{error:#}");
                }
            }
        }
    }
    (outcomes, selected_after, healthy)
}

async fn run_group(
    state: &AppState,
    request: &Request,
    sources: &[MessageRef],
    expected_target_validity: Option<u32>,
) -> Vec<ItemResult> {
    let Some(first) = sources.first() else {
        return Vec::new();
    };
    let account = match state.account(&first.account_id) {
        Ok((a, _)) => a,
        Err(e) => {
            return sources
                .iter()
                .map(|s| ItemResult::new(s, "failed", &e))
                .collect();
        }
    };
    if account.receive_epoch != first.receive_epoch {
        return sources
            .iter()
            .map(|s| ItemResult::new(s, "failed", "收信服务器已变化，请刷新后重新选择"))
            .collect();
    }
    if state.is_pop3(&first.account_id).unwrap_or(false) {
        if request.action == "seen"
            && first.folder == "INBOX"
            && sources.iter().all(|s| s.uid > 0)
            && let Some(value) = request.value
        {
            let uids: Vec<u32> = sources.iter().map(|s| s.uid).collect();
            return match state
                .pop3_mailbox(&first.account_id)
                .set_read_confirmed(&uids, value)
                .await
            {
                Ok(()) => sources
                    .iter()
                    .map(|s| ItemResult::new(s, "succeeded", "已保存本地已读状态"))
                    .collect(),
                Err(e) => {
                    let msg = format!("{e:#}");
                    sources
                        .iter()
                        .map(|s| ItemResult::new(s, "failed", &msg))
                        .collect()
                }
            };
        }
        return sources
            .iter()
            .map(|s| ItemResult::new(s, "failed", "POP3 不支持此操作"))
            .collect();
    }

    let group_sources = sources.to_vec();
    let req = request.clone();
    let index = state.search_index().ok().cloned();
    let cached_folders = state
        .folders
        .lock()
        .unwrap()
        .get(&first.account_id)
        .cloned()
        .or_else(|| {
            index
                .as_ref()
                .and_then(|i| i.catalog_folders(&first.account_id, account.receive_epoch).ok())
        })
        .unwrap_or_default();
    let account_id = first.account_id.clone();

    let result = state
        .with_cmd(&account_id, move |c, acct| {
            Box::pin(async move {
                let mut refreshed_folders: Option<Vec<crate::imap::Folder>> = None;
                let target = if req.action == "seen" || req.action == "flagged" {
                    None
                } else {
                    match (!cached_folders.is_empty()).then(|| {
                        crate::resolve_move_target(
                            &cached_folders,
                            &group_sources[0].folder,
                            &req.action,
                            req.target.as_deref(),
                        )
                    }) {
                        Some(Ok(resolved)) => resolved,
                        _ => {
                            let fresh = imap::list_folders(&mut c.s).await?;
                            let resolved = crate::resolve_move_target(
                                &fresh,
                                &group_sources[0].folder,
                                &req.action,
                                req.target.as_deref(),
                            )?;
                            refreshed_folders = Some(fresh);
                            resolved
                        }
                    }
                };
                let cached_selected = c
                    .selected
                    .as_ref()
                    .filter(|sel| imap::mailbox_eq(&sel.folder, &group_sources[0].folder))
                    .map(|sel| sel.uid_validity);
                let (outcomes, selected_after, healthy) = mutate_batch_indexed(
                    &mut c.s,
                    index.as_deref(),
                    &group_sources,
                    acct.receive_epoch,
                    &req.action,
                    req.value,
                    target.as_deref(),
                    req.permanent_confirmed,
                    expected_target_validity,
                    cached_selected,
                )
                .await;
                match selected_after {
                    Some((sel_folder, sel_validity)) => c.set_selected(sel_folder, sel_validity),
                    None => c.clear_selected(),
                }
                if !healthy {
                    return Err(BatchMutationError(outcomes).into());
                }
                Ok((outcomes, refreshed_folders))
            })
        })
        .await;

    match result {
        Ok((outcomes, refreshed_folders)) => {
            if let Some(fresh) = refreshed_folders {
                if let Ok(index) = state.search_index() {
                    let _ = index.save_folders(&first.account_id, first.receive_epoch, &fresh);
                }
                state
                    .folders
                    .lock()
                    .unwrap()
                    .insert(first.account_id.clone(), fresh);
            }
            if !matches!(request.action.as_str(), "seen" | "flagged") {
                let moved_uids: Vec<u32> = outcomes
                    .iter()
                    .filter(|o| o.status == "succeeded")
                    .map(|o| o.source.uid)
                    .collect();
                if !moved_uids.is_empty() {
                    let moved_set: HashSet<u32> = moved_uids.iter().copied().collect();
                    let namespace =
                        crate::mail_ref::namespace(&first.account_id, first.receive_epoch);
                    let disk = {
                        let mut cache = state.bodies.lock().unwrap();
                        cache.retain(|((account, folder, _, uid), _)| {
                            !(account == &namespace
                                && folder == &first.folder
                                && moved_set.contains(uid))
                        });
                        cache.disk.clone()
                    };
                    if let Some(disk) = disk {
                        disk.remove(&namespace, &first.folder, Some(&moved_uids));
                    }
                    if first.folder.eq_ignore_ascii_case("INBOX") {
                        if let Some(live) = state.live.lock().unwrap().get_mut(&first.account_id) {
                            crate::remove_moved_inbox(live, &moved_uids);
                        }
                    }
                }
            }
            outcomes
        }
        Err(e) => e
            .downcast_ref::<BatchMutationError>()
            .map(|e| e.0.clone())
            .unwrap_or_else(|| {
                let msg = format!("{e:#}");
                sources
                    .iter()
                    .map(|s| ItemResult::new(s, "failed", &msg))
                    .collect()
            }),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct GroupKey {
    account_id: String,
    receive_epoch: u64,
    folder: String,
    uid_validity: u32,
    expected_target_validity: Option<u32>,
}

async fn execute(state: &AppState, request: Request, undo: &[Undo]) -> Result<Outcome> {
    if !matches!(
        request.action.as_str(),
        "seen" | "flagged" | "archive" | "trash" | "junk" | "inbox" | "move"
    ) {
        bail!("未知操作");
    }
    let journal = state
        .operations
        .as_ref()
        .map_err(|e| anyhow!("操作记录不可用，尚未执行：{e}"))?;
    if let Some(previous) = journal.claim(&request)? {
        return Ok(previous);
    }
    let mut outcome = Outcome {
        operation_id: request.operation_id.clone(),
        items: request
            .items
            .iter()
            .map(|m| ItemResult::new(m, "unknown", "等待服务器确认"))
            .collect(),
        undo_token: None,
        expires_at: 0,
    };

    // Group items sharing (account_id, receive_epoch, folder, uid_validity, expected_target_validity)
    // while preserving each item's exact slot in `outcome.items`.
    let mut group_order: Vec<GroupKey> = Vec::new();
    let mut groups: HashMap<GroupKey, Vec<(usize, MessageRef)>> = HashMap::new();
    for (i, source) in request.items.iter().enumerate() {
        let expected_target_validity = undo
            .iter()
            .find(|u| u.destination == *source)
            .map(|u| u.original.uid_validity);
        let key = GroupKey {
            account_id: source.account_id.clone(),
            receive_epoch: source.receive_epoch,
            folder: source.folder.clone(),
            uid_validity: source.uid_validity,
            expected_target_validity,
        };
        let entry = groups.entry(key.clone());
        if matches!(entry, std::collections::hash_map::Entry::Vacant(_)) {
            group_order.push(key);
        }
        entry.or_default().push((i, source.clone()));
    }

    for key in group_order {
        let Some(entries) = groups.remove(&key) else {
            continue;
        };
        // The account repair writer cannot change credentials/endpoints during a mutation.
        let _guard = state.account_gate(&key.account_id).read_owned().await;
        let sources: Vec<MessageRef> = entries.iter().map(|(_, s)| s.clone()).collect();
        let results = run_group(state, &request, &sources, key.expected_target_validity).await;
        for ((idx, _), item_result) in entries.into_iter().zip(results) {
            outcome.items[idx] = item_result;
        }
        journal.save(&outcome, false)?;
    }

    if undo.is_empty() && outcome.items.iter().any(|m| m.undo.is_some()) {
        outcome.undo_token = Some(request.operation_id.clone());
        outcome.expires_at = chrono::Utc::now().timestamp_millis() + 10_000;
    }
    journal.save(&outcome, true)?;
    Ok(outcome)
}
#[tauri::command]
pub async fn execute_mail_operation(
    state: tauri::State<'_, AppState>,
    request: Request,
) -> crate::CmdResult<Outcome> {
    execute(&state, request, &[]).await.map_err(crate::err)
}
#[tauri::command]
pub async fn undo_mail_operation(
    state: tauri::State<'_, AppState>,
    token: String,
) -> crate::CmdResult<Outcome> {
    let journal = state.operations.as_ref().map_err(Clone::clone)?;
    let receipts = journal
        .take_undo(&token, chrono::Utc::now().timestamp_millis())
        .map_err(crate::err)?;
    let mut outcomes = Vec::new();
    // Batch receipts that share destination folder & original target folder into a single request.
    let mut batch_order: Vec<(String, u64, String, u32, String, u32)> = Vec::new();
    let mut batches: HashMap<(String, u64, String, u32, String, u32), Vec<Undo>> = HashMap::new();
    for receipt in receipts {
        let key = (
            receipt.destination.account_id.clone(),
            receipt.destination.receive_epoch,
            receipt.destination.folder.clone(),
            receipt.destination.uid_validity,
            receipt.original.folder.clone(),
            receipt.original.uid_validity,
        );
        let entry = batches.entry(key.clone());
        if matches!(entry, std::collections::hash_map::Entry::Vacant(_)) {
            batch_order.push(key);
        }
        entry.or_default().push(receipt);
    }
    for (i, key) in batch_order.into_iter().enumerate() {
        let Some(group) = batches.remove(&key) else {
            continue;
        };
        let request = Request {
            operation_id: format!("undo:{token}:{i}"),
            action: "move".into(),
            items: group.iter().map(|r| r.destination.clone()).collect(),
            value: None,
            target: Some(key.4),
            permanent_confirmed: false,
        };
        outcomes.extend(
            execute(&state, request, &group)
                .await
                .map_err(crate::err)?
                .items,
        );
    }
    Ok(Outcome {
        operation_id: format!("undo:{token}"),
        items: outcomes,
        undo_token: None,
        expires_at: 0,
    })
}
#[tauri::command]
pub fn list_mail_operations(state: tauri::State<'_, AppState>) -> crate::CmdResult<Vec<Outcome>> {
    state
        .operations
        .as_ref()
        .map_err(Clone::clone)?
        .recent()
        .map_err(crate::err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> MessageRef {
        MessageRef {
            account_id: "a".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 1,
        }
    }
    fn request() -> Request {
        Request {
            operation_id: "op-1".into(),
            action: "archive".into(),
            items: vec![source()],
            value: None,
            target: None,
            permanent_confirmed: false,
        }
    }
    async fn index_headers(
        index: &crate::search_index::SearchIndex,
        server: &crate::test_imap::Shared,
        folder: &str,
    ) {
        let account = crate::mail_ref::namespace("a", 1);
        crate::search_index::index_headers_resilient(
            || {
                let server = server.clone();
                async move { Ok(crate::test_imap::session(server).await) }
            },
            index,
            &account,
            folder,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn flag_confirmation_returns_the_single_final_index_revision_without_fetching_a_body() {
        let index = crate::search_index::SearchIndex::in_memory().unwrap();
        let account = crate::mail_ref::namespace("a", 1);
        let server = crate::test_imap::state("IMAP4rev1", &[("INBOX", 7)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: original\r\n\r\nbody", &[]);
        index_headers(&index, &server, "INBOX").await;
        server.lock().unwrap().commands.clear();
        let mut session = crate::test_imap::session(server.clone()).await;
        for (action, value) in [
            ("flagged", true),
            ("seen", true),
            ("flagged", true),
            ("flagged", false),
        ] {
            let before = index.flags_revision(&account, "INBOX");
            let result = mutate_indexed(
                &mut session,
                Some(&index),
                &source(),
                1,
                action,
                Some(value),
                None,
                false,
                None,
            )
            .await;
            assert_eq!(result.status, "succeeded");
            assert_eq!(result.flags_revision, Some(before + 1));
            assert_eq!(
                result.flags_revision,
                Some(index.flags_revision(&account, "INBOX"))
            );
            let summary = index.snapshot_summary(&source()).unwrap();
            assert_eq!(
                if action == "seen" {
                    summary.seen
                } else {
                    summary.flagged
                },
                value
            );
            let payload = serde_json::to_value(&result).unwrap();
            assert_eq!(payload["flagsRevision"], before + 1);
            assert_eq!(payload["source"]["receiveEpoch"], 1);
            assert_eq!(payload["source"]["uidValidity"], 7);
        }
        assert!(
            !server
                .lock()
                .unwrap()
                .commands
                .iter()
                .any(|cmd| cmd.contains("BODY") || cmd.contains("RFC822"))
        );
    }

    #[tokio::test]
    async fn rejected_flag_mutation_has_no_confirmed_revision_and_legacy_results_still_decode() {
        let index = crate::search_index::SearchIndex::in_memory().unwrap();
        let account = crate::mail_ref::namespace("a", 1);
        let server = crate::test_imap::state("IMAP4rev1", &[("INBOX", 8)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: unrelated\r\n\r\nbody", &[]);
        let mut session = crate::test_imap::session(server.clone()).await;
        let result = mutate_indexed(
            &mut session,
            Some(&index),
            &source(),
            1,
            "flagged",
            Some(true),
            None,
            false,
            None,
        )
        .await;
        assert_eq!(result.status, "failed");
        assert_eq!(result.flags_revision, None);
        assert_eq!(index.flags_revision(&account, "INBOX"), 0);
        let old =
            serde_json::to_value(ItemResult::new(&source(), "succeeded", "old record")).unwrap();
        assert!(old.get("flagsRevision").is_none());
        assert!(
            serde_json::from_value::<ItemResult>(old)
                .unwrap()
                .flags_revision
                .is_none()
        );
    }

    #[tokio::test]
    async fn moving_into_indexed_empty_trash_and_undo_rebuild_both_real_uid_lists() {
        for caps in ["IMAP4rev1 MOVE UIDPLUS", "IMAP4rev1 UIDPLUS"] {
            let index = crate::search_index::SearchIndex::in_memory().unwrap();
            let account = crate::mail_ref::namespace("a", 1);
            let server = crate::test_imap::state(caps, &[("INBOX", 7), ("Deleted Messages", 9)]);
            server
                .lock()
                .unwrap()
                .add("INBOX", "Subject: original\r\n\r\nbody", &[]);
            server.lock().unwrap().mailbox("Deleted Messages").next_uid = 12;
            index_headers(&index, &server, "INBOX").await;
            index_headers(&index, &server, "Deleted Messages").await;
            assert_eq!(
                index
                    .listed(&account, "Deleted Messages")
                    .unwrap()
                    .unwrap()
                    .len(),
                0
            );
            let mut session = crate::test_imap::session(server.clone()).await;
            let moved = mutate_indexed(
                &mut session,
                Some(&index),
                &source(),
                1,
                "trash",
                None,
                Some("Deleted Messages"),
                false,
                None,
            )
            .await;
            assert_eq!(moved.status, "succeeded");
            assert!(index.listed(&account, "INBOX").unwrap().unwrap().is_empty());
            assert!(
                index
                    .listed(&account, "Deleted Messages")
                    .unwrap()
                    .is_none()
            );
            index_headers(&index, &server, "Deleted Messages").await;
            assert!(index.listed(&account, "INBOX").unwrap().unwrap().is_empty());
            let trash = index.listed(&account, "Deleted Messages").unwrap().unwrap();
            assert_eq!(trash.len(), 1);
            assert_eq!(trash[0].uid, 12);
            assert_eq!(trash[0].uid_validity, 9);
            assert_eq!(trash[0].subject, "original");
            let receipt = moved.undo.unwrap();
            let restored = mutate_indexed(
                &mut session,
                Some(&index),
                &receipt.destination,
                1,
                "move",
                None,
                Some("INBOX"),
                false,
                Some(7),
            )
            .await;
            assert_eq!(restored.status, "succeeded");
            assert!(
                index
                    .listed(&account, "Deleted Messages")
                    .unwrap()
                    .unwrap()
                    .is_empty()
            );
            assert!(index.listed(&account, "INBOX").unwrap().is_none());
            index_headers(&index, &server, "INBOX").await;
            assert!(
                index
                    .listed(&account, "Deleted Messages")
                    .unwrap()
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(index.listed(&account, "INBOX").unwrap().unwrap()[0].uid, 2);
        }
    }

    #[tokio::test]
    async fn unconfirmed_copy_invalidates_both_indexes_without_claiming_success() {
        let index = crate::search_index::SearchIndex::in_memory().unwrap();
        let account = crate::mail_ref::namespace("a", 1);
        let server = crate::test_imap::state("IMAP4rev1 UIDPLUS", &[("INBOX", 7), ("Trash", 9)]);
        {
            let mut state = server.lock().unwrap();
            state.add("INBOX", "Subject: original\r\n\r\nbody", &[]);
            state.omit_copyuid = true;
        }
        for folder in ["INBOX", "Trash"] {
            index_headers(&index, &server, folder).await;
        }
        let mut session = crate::test_imap::session(server.clone()).await;
        let outcome = mutate_indexed(
            &mut session,
            Some(&index),
            &source(),
            1,
            "trash",
            None,
            Some("Trash"),
            false,
            None,
        )
        .await;
        assert_eq!(outcome.status, "unknown");
        assert!(outcome.undo.is_none());
        for folder in ["INBOX", "Trash"] {
            assert!(index.listed(&account, folder).unwrap().is_none());
            index_headers(&index, &server, folder).await;
            assert_eq!(index.listed(&account, folder).unwrap().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn concurrent_old_header_and_full_workers_cannot_hide_target_or_resurrect_source() {
        for full in [false, true] {
            for folder in ["INBOX", "Trash"] {
                let index =
                    std::sync::Arc::new(crate::search_index::SearchIndex::in_memory().unwrap());
                let account = crate::mail_ref::namespace("a", 1);
                let server = crate::test_imap::state(
                    "IMAP4rev1 MOVE UIDPLUS",
                    &[("INBOX", 7), ("Trash", 9)],
                );
                server
                    .lock()
                    .unwrap()
                    .add("INBOX", "Subject: moving\r\n\r\nbody", &[]);
                let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
                let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
                // Source: capture an old FETCH payload; target: capture the old empty UID set.
                let prefix = if folder == "INBOX" {
                    "UID FETCH"
                } else {
                    "UID SEARCH"
                };
                server.lock().unwrap().pause_reply = Some((prefix.into(), ready_tx, resume_rx));
                let worker = {
                    let (index, server, account) = (index.clone(), server.clone(), account.clone());
                    tokio::spawn(async move {
                        let connect = || {
                            let server = server.clone();
                            async move { Ok(crate::test_imap::session(server).await) }
                        };
                        if full {
                            crate::search_index::index_folder_resilient(
                                connect,
                                &index,
                                &account,
                                folder,
                                |_| {},
                            )
                            .await
                        } else {
                            crate::search_index::index_headers_resilient(
                                connect, &index, &account, folder,
                            )
                            .await
                        }
                    })
                };
                tokio::time::timeout(std::time::Duration::from_secs(2), ready_rx)
                    .await
                    .unwrap()
                    .unwrap();
                let mut mutation_session = crate::test_imap::session(server.clone()).await;
                let moved = mutate_indexed(
                    &mut mutation_session,
                    Some(&index),
                    &source(),
                    1,
                    "trash",
                    None,
                    Some("Trash"),
                    false,
                    None,
                )
                .await;
                assert_eq!(moved.status, "succeeded");
                resume_tx.send(()).unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(2), worker)
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                let items = index
                    .listed(&account, folder)
                    .unwrap()
                    .expect("worker must finish fresh enumeration");
                if folder == "INBOX" {
                    assert!(
                        items.is_empty(),
                        "stale FETCH must not resurrect moved mail"
                    );
                } else {
                    assert_eq!(
                        items.len(),
                        1,
                        "stale empty enumeration must not hide moved mail"
                    );
                }
                assert!(
                    server
                        .lock()
                        .unwrap()
                        .commands
                        .iter()
                        .filter(|c| c.starts_with("UID SEARCH"))
                        .count()
                        >= 2
                );
            }
        }
    }

    #[tokio::test]
    async fn confirmed_server_success_is_not_reported_as_failed_when_cache_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.db");
        let index = crate::search_index::SearchIndex::open(&path).unwrap();
        let server =
            crate::test_imap::state("IMAP4rev1 MOVE UIDPLUS", &[("INBOX", 7), ("Trash", 9)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: original\r\n\r\nbody", &[]);
        for folder in ["INBOX", "Trash"] {
            index_headers(&index, &server, folder).await;
        }
        Connection::open(&path).unwrap().execute_batch(
            "CREATE TRIGGER fail_cache_update BEFORE UPDATE ON mail_index_meta BEGIN SELECT RAISE(FAIL, 'simulated cache failure'); END;"
        ).unwrap();
        let mut session = crate::test_imap::session(server.clone()).await;
        let outcome = mutate_indexed(
            &mut session,
            Some(&index),
            &source(),
            1,
            "trash",
            None,
            Some("Trash"),
            false,
            None,
        )
        .await;
        assert_eq!(outcome.status, "succeeded");
        assert!(outcome.undo.is_some());
        assert!(server.lock().unwrap().mailbox("INBOX").messages.is_empty());
        assert_eq!(server.lock().unwrap().mailbox("Trash").messages.len(), 1);
    }

    #[test]
    fn operation_claim_is_durable_and_never_replays_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("operations.db");
        let store = Journal::open(&path).unwrap();
        assert!(store.claim(&request()).unwrap().is_none());
        assert!(store.claim(&request()).unwrap().is_some());
        drop(store);
        let store = Journal::open(&path).unwrap();
        let recovered = store.claim(&request()).unwrap().unwrap();
        assert_eq!(recovered.items[0].status, "unknown");
        let mut changed = request();
        changed.items[0].uid = 2;
        assert!(store.claim(&changed).is_err());
    }
    #[tokio::test]
    async fn changed_mailbox_identity_never_mutates_a_reused_uid() {
        let server =
            crate::test_imap::state("IMAP4rev1 MOVE UIDPLUS", &[("INBOX", 8), ("Archive", 9)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: new\r\n\r\nbody", &[]);
        let mut s = crate::test_imap::session(server.clone()).await;
        let result = mutate(
            &mut s,
            &source(),
            1,
            "archive",
            None,
            Some("Archive"),
            false,
            None,
        )
        .await;
        assert_eq!(result.status, "failed");
        assert!(
            !server
                .lock()
                .unwrap()
                .commands
                .iter()
                .any(|c| c.contains("UID MOVE") || c.contains("UID STORE"))
        );
    }
    #[tokio::test]
    async fn permanent_delete_requires_confirmation_and_uidplus() {
        let server = crate::test_imap::state("IMAP4rev1 UIDPLUS", &[("INBOX", 7)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: test\r\n\r\nbody", &[]);
        let mut s = crate::test_imap::session(server.clone()).await;
        let result = mutate(&mut s, &source(), 1, "trash", None, None, false, None).await;
        assert_eq!(result.status, "failed");
        assert!(
            !server
                .lock()
                .unwrap()
                .commands
                .iter()
                .any(|c| c.contains("UID STORE"))
        );
    }
    #[tokio::test]
    async fn copy_followed_by_delete_failure_is_unknown_and_not_undoable() {
        let server = crate::test_imap::state("IMAP4rev1 UIDPLUS", &[("INBOX", 7), ("Archive", 9)]);
        {
            let mut st = server.lock().unwrap();
            st.add("INBOX", "Subject: test\r\n\r\nbody", &[]);
            st.fail.push("UID STORE".into());
        }
        let mut s = crate::test_imap::session(server.clone()).await;
        let result = mutate(
            &mut s,
            &source(),
            1,
            "archive",
            None,
            Some("Archive"),
            false,
            None,
        )
        .await;
        assert_eq!(result.status, "unknown");
        assert!(result.undo.is_none());
        assert_eq!(server.lock().unwrap().mailbox("Archive").messages.len(), 1);
    }
    #[tokio::test]
    async fn successful_move_can_only_undo_the_uid_returned_by_copyuid() {
        let server =
            crate::test_imap::state("IMAP4rev1 MOVE UIDPLUS", &[("INBOX", 7), ("Archive", 9)]);
        {
            let mut st = server.lock().unwrap();
            st.add("INBOX", "Subject: original\r\n\r\nbody", &[]);
            st.add("Archive", "Subject: unrelated\r\n\r\nbody", &[]);
        }
        let mut s = crate::test_imap::session(server.clone()).await;
        let result = mutate(
            &mut s,
            &source(),
            1,
            "archive",
            None,
            Some("Archive"),
            false,
            None,
        )
        .await;
        assert_eq!(result.status, "succeeded");
        let undo = result.undo.expect("COPYUID should allow precise undo");
        assert_eq!(undo.destination.uid, 2);
        let restored = mutate(
            &mut s,
            &undo.destination,
            1,
            "move",
            None,
            Some("INBOX"),
            false,
            Some(7),
        )
        .await;
        assert_eq!(restored.status, "succeeded");
        let mut st = server.lock().unwrap();
        assert_eq!(st.mailbox("Archive").messages.len(), 1);
        assert_eq!(st.mailbox("Archive").messages[0].uid, 1);
        assert_eq!(st.mailbox("INBOX").messages.len(), 1);
    }
    #[tokio::test]
    async fn removing_flags_is_verified_and_keeps_other_flags() {
        let server = crate::test_imap::state("IMAP4rev1 UIDPLUS", &[("INBOX", 7)]);
        server.lock().unwrap().add(
            "INBOX",
            "Subject: original\r\n\r\nbody",
            &["\\Seen", "\\Flagged"],
        );
        let mut s = crate::test_imap::session(server.clone()).await;
        assert_eq!(
            mutate(&mut s, &source(), 1, "seen", Some(false), None, false, None)
                .await
                .status,
            "succeeded"
        );
        let flags = server.lock().unwrap().mailbox("INBOX").messages[0]
            .flags
            .clone();
        assert_eq!(flags, vec!["\\Flagged"]);
    }
    #[test]
    fn undo_token_is_single_use_and_expiration_is_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let store = Journal::open(&dir.path().join("operations.db")).unwrap();
        store.claim(&request()).unwrap();
        let mut item = ItemResult::new(&source(), "succeeded", "");
        item.undo = Some(Undo {
            original: source(),
            destination: MessageRef {
                folder: "Archive".into(),
                uid_validity: 9,
                uid: 2,
                ..source()
            },
        });
        let result = Outcome {
            operation_id: "op-1".into(),
            items: vec![item],
            undo_token: Some("op-1".into()),
            expires_at: 1000,
        };
        store.save(&result, true).unwrap();
        assert!(store.take_undo("op-1", 1000).is_err());
        assert_eq!(store.take_undo("op-1", 999).unwrap().len(), 1);
        assert!(store.take_undo("op-1", 999).is_err());
    }
    #[test]
    fn only_exact_single_uid_copy_receipts_authorize_undo() {
        use async_imap::imap_proto::{ResponseCode, rfc4315::UidSetMember};
        assert_eq!(
            copy_mapping(
                &ResponseCode::CopyUid(9, vec![UidSetMember::Uid(1)], vec![UidSetMember::Uid(4)]),
                1
            ),
            Some((9, 4))
        );
        assert!(
            copy_mapping(
                &ResponseCode::CopyUid(
                    9,
                    vec![UidSetMember::UidRange(1..=u32::MAX)],
                    vec![UidSetMember::Uid(4)]
                ),
                1
            )
            .is_none()
        );
        assert!(
            copy_mapping(
                &ResponseCode::CopyUid(0, vec![UidSetMember::Uid(1)], vec![UidSetMember::Uid(4)]),
                1
            )
            .is_none()
        );
    }
    #[tokio::test]
    async fn disappearance_between_preflight_and_move_never_reports_success() {
        for caps in ["IMAP4rev1 MOVE UIDPLUS", "IMAP4rev1 UIDPLUS"] {
            let server = crate::test_imap::state(caps, &[("INBOX", 7), ("Archive", 9)]);
            {
                let mut st = server.lock().unwrap();
                st.add("INBOX", "Subject: concurrent\r\n\r\nbody", &[]);
                st.vanish_before_move = true;
            }
            let mut session = crate::test_imap::session(server.clone()).await;
            let result = mutate(
                &mut session,
                &source(),
                1,
                "archive",
                None,
                Some("Archive"),
                false,
                None,
            )
            .await;
            assert_eq!(
                result.status, "unknown",
                "{caps}: tagged OK on a vanished UID is not proof of a move"
            );
            assert!(result.undo.is_none());
            let mut st = server.lock().unwrap();
            assert!(st.mailbox("Archive").messages.is_empty());
            assert!(
                !st.commands
                    .iter()
                    .any(|c| c.starts_with("UID STORE") || c.starts_with("UID EXPUNGE"))
            );
        }
    }

    #[tokio::test]
    async fn copying_without_a_receipt_keeps_the_original() {
        let server = crate::test_imap::state("IMAP4rev1 UIDPLUS", &[("INBOX", 7), ("Archive", 9)]);
        {
            let mut st = server.lock().unwrap();
            st.add("INBOX", "Subject: keep original\r\n\r\nbody", &[]);
            st.omit_copyuid = true;
        }
        let mut session = crate::test_imap::session(server.clone()).await;
        let result = mutate(
            &mut session,
            &source(),
            1,
            "archive",
            None,
            Some("Archive"),
            false,
            None,
        )
        .await;
        assert_eq!(result.status, "unknown");
        assert!(result.undo.is_none());
        let mut st = server.lock().unwrap();
        assert_eq!(st.mailbox("Archive").messages.len(), 1);
        assert_eq!(st.mailbox("INBOX").messages.len(), 1);
        assert!(
            !st.commands
                .iter()
                .any(|c| c.starts_with("UID STORE") || c.starts_with("UID EXPUNGE"))
        );
    }

    #[tokio::test]
    async fn move_without_copyuid_is_unknown_even_if_source_disappears() {
        let server = crate::test_imap::state("IMAP4rev1 MOVE", &[("INBOX", 7), ("Archive", 9)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: no receipt\r\n\r\nbody", &[]);
        let mut session = crate::test_imap::session(server.clone()).await;
        let result = mutate(
            &mut session,
            &source(),
            1,
            "archive",
            None,
            Some("Archive"),
            false,
            None,
        )
        .await;
        assert_eq!(result.status, "unknown");
        assert!(result.undo.is_none());
    }

    #[test]
    fn batch_copyuid_expands_ranges_and_rejects_unbounded_or_mismatched_sets() {
        use async_imap::imap_proto::{ResponseCode, rfc4315::UidSetMember};
        let (_, map) = copy_mappings(
            &ResponseCode::CopyUid(
                9,
                vec![UidSetMember::UidRange(1..=3), UidSetMember::Uid(7)],
                vec![UidSetMember::UidRange(101..=104)],
            ),
            &[1, 2, 3, 7],
        )
        .unwrap();
        assert_eq!(map.get(&1), Some(&101));
        assert_eq!(map.get(&3), Some(&103));
        assert_eq!(map.get(&7), Some(&104));

        // DoS guard: 1..=u32::MAX must be rejected before allocating.
        assert!(
            copy_mappings(
                &ResponseCode::CopyUid(
                    9,
                    vec![UidSetMember::UidRange(1..=u32::MAX)],
                    vec![UidSetMember::UidRange(1..=u32::MAX)],
                ),
                &[1, 2],
            )
            .is_none()
        );
        // Unexpected UID outside `expected` must be rejected.
        assert!(
            copy_mappings(
                &ResponseCode::CopyUid(
                    9,
                    vec![UidSetMember::UidRange(1..=3)],
                    vec![UidSetMember::UidRange(11..=13)],
                ),
                &[1, 2],
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn batch_flag_and_archive_execute_in_constant_round_trips_for_twenty_messages() {
        let index = crate::search_index::SearchIndex::in_memory().unwrap();
        let server =
            crate::test_imap::state("IMAP4rev1 MOVE UIDPLUS", &[("INBOX", 7), ("Archive", 9)]);
        let mut sources = Vec::new();
        for uid in 1..=20 {
            server.lock().unwrap().add(
                "INBOX",
                &format!("Subject: batch-{uid}\r\n\r\nbody-{uid}"),
                &[],
            );
            sources.push(MessageRef {
                account_id: "a".into(),
                receive_epoch: 1,
                folder: "INBOX".into(),
                uid_validity: 7,
                uid,
            });
        }
        index_headers(&index, &server, "INBOX").await;
        let mut session = crate::test_imap::session(server.clone()).await;
        server.lock().unwrap().commands.clear();
        // 1) Batch mark seen across 20 messages (cached_selected_validity = None -> 1 SELECT + 1 FETCH + 1 STORE + 1 FETCH = 4 commands!)
        let (seen_outcomes, selected, healthy) = mutate_batch_indexed(
            &mut session,
            Some(&index),
            &sources,
            1,
            "seen",
            Some(true),
            None,
            false,
            None,
            None,
        )
        .await;
        assert!(healthy);
        assert_eq!(selected, Some(("INBOX".into(), 7)));
        assert!(seen_outcomes.iter().all(|o| o.status == "succeeded"));
        let seen_cmds = server.lock().unwrap().commands.len();
        assert!(
            seen_cmds <= 4,
            "20-message flag batch must take <= 4 IMAP commands, got {seen_cmds}"
        );

        server.lock().unwrap().commands.clear();
        // 2) Batch archive across 20 messages reusing selected INBOX (0 SELECT + 1 CAPABILITY + 1 FETCH + 1 MOVE + 1 FETCH = 4 commands!)
        let (move_outcomes, _, healthy) = mutate_batch_indexed(
            &mut session,
            Some(&index),
            &sources,
            1,
            "archive",
            None,
            Some("Archive"),
            false,
            None,
            Some(7),
        )
        .await;
        assert!(healthy);
        assert_eq!(move_outcomes.len(), 20);
        for (i, out) in move_outcomes.iter().enumerate() {
            assert_eq!(out.status, "succeeded");
            let undo = out.undo.as_ref().expect("each moved item gets COPYUID undo");
            assert_eq!(undo.original.uid, (i + 1) as u32);
            assert_eq!(undo.destination.folder, "Archive");
            assert_eq!(undo.destination.uid_validity, 9);
            assert_eq!(undo.destination.uid, (i + 1) as u32);
        }
        let move_cmds = server.lock().unwrap().commands.len();
        assert!(
            move_cmds <= 4,
            "20-message archive batch reusing SELECT must take <= 4 IMAP commands, got {move_cmds}"
        );
    }
}
