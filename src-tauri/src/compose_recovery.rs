//! Durable editing snapshots. An editor view is never the owner of recovery data.
use crate::smtp::OutgoingAttachment;
use anyhow::{Context, Result, bail};
use base64::Engine;
use mailbeacon_parser::MimeHeaders;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::PathBuf, sync::Mutex};

const MAX_RECORD_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub session_id: String,
    pub revision: u64,
    pub account_id: String,
    pub subject: String,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedAttachment {
    pub name: String,
    pub content_type: String,
    /// 旧版快照内嵌的 Base64 数据；新版置空并走独立二进制 sidecar，读取时保持 100% 向后兼容。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_hash: Option<String>,
    #[serde(default)]
    pub size: usize,
}

pub enum PreparedAttachment {
    CachedBlob {
        name: String,
        content_type: String,
        size: usize,
        blob_hash: String,
    },
    Loaded {
        name: String,
        content_type: String,
        blob_hash: String,
        data: std::sync::Arc<Vec<u8>>,
    },
}

impl PreparedAttachment {
    fn size(&self) -> usize {
        match self {
            Self::CachedBlob { size, .. } => *size,
            Self::Loaded { data, .. } => data.len(),
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn valid_blob_hash(hash: &str) -> Result<()> {
    if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        bail!("恢复草稿附件校验标识无效");
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub session_id: String,
    pub revision: u64,
    pub draft: Value,
    pub editor: Value,
    attachments: Vec<ManagedAttachment>,
    #[serde(default)]
    deleted: bool,
}
impl Snapshot {
    fn summary(&self) -> Summary {
        Summary {
            session_id: self.session_id.clone(),
            revision: self.revision,
            account_id: self.draft["accountId"].as_str().unwrap_or_default().into(),
            subject: self.draft["subject"].as_str().unwrap_or_default().into(),
        }
    }
}

type MsgAttKey = (String, u64, String, u32, Option<u32>, usize);
type MsgAttDesc = (String, String, usize, String);

/// One lock covers revision checks, sidecar blob persistence, and atomic file replacement.
pub struct ComposeRecovery {
    dir: PathBuf,
    lock: Mutex<()>,
    msg_att_cache: Mutex<std::collections::HashMap<MsgAttKey, MsgAttDesc>>,
}
impl ComposeRecovery {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            lock: Mutex::new(()),
            msg_att_cache: Mutex::new(std::collections::HashMap::new()),
        }
    }
    fn blobs_dir(&self) -> PathBuf {
        self.dir.join("blobs")
    }
    fn blob_path(&self, hash: &str) -> Result<PathBuf> {
        valid_blob_hash(hash)?;
        Ok(self.blobs_dir().join(format!("{hash}.bin")))
    }
    pub fn has_valid_blob(&self, hash: &str, expected_size: usize) -> bool {
        let Ok(path) = self.blob_path(hash) else {
            return false;
        };
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == expected_size as u64)
    }
    fn persist_blob_unlocked(&self, hash: &str, bytes: &[u8]) -> Result<()> {
        let path = self.blob_path(hash)?;
        if std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64) {
            return Ok(());
        }
        let blobs = self.blobs_dir();
        crate::private_fs::create_private_dir(&blobs)?;
        crate::durable_fs::atomic_write(&path, bytes)
    }
    pub fn attachment_bytes(&self, att: &ManagedAttachment) -> Result<Vec<u8>> {
        if let Some(ref hash) = att.blob_hash {
            let path = self.blob_path(hash)?;
            let raw = std::fs::read(&path).context("恢复草稿附件数据缺失")?;
            if sha256_hex(&raw) != *hash {
                bail!("恢复草稿附件校验失败");
            }
            return Ok(raw);
        }
        base64::engine::general_purpose::STANDARD
            .decode(&att.data)
            .context("恢复草稿旧版内嵌附件解码失败")
    }
    fn gc_unreferenced_blobs_unlocked(&self) {
        let Ok(blob_entries) = std::fs::read_dir(self.blobs_dir()) else {
            return;
        };
        let mut referenced = std::collections::HashSet::new();
        // 必须完整扫描所有快照才能判断附件未被引用。任何读取失败都留待下次清理。
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries {
            let Ok(entry) = entry else { return };
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json")) else {
                continue;
            };
            let Ok(Some(record)) = self.read(id) else {
                return;
            };
            if !record.deleted {
                for att in record.attachments {
                    if let Some(h) = att.blob_hash {
                        referenced.insert(h);
                    }
                }
            }
        }
        for entry in blob_entries.flatten() {
            let path = entry.path();
            let Some(stem) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".bin"))
            else {
                continue;
            };
            if !referenced.contains(stem) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    fn path(&self, session_id: &str) -> Result<PathBuf> {
        if session_id.len() > 128
            || session_id.is_empty()
            || !session_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            bail!("草稿会话标识无效");
        }
        Ok(self.dir.join(format!("{session_id}.json")))
    }
    fn read(&self, session_id: &str) -> Result<Option<Snapshot>> {
        let path = self.path(session_id)?;
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if meta.len() > MAX_RECORD_BYTES {
            bail!("恢复草稿超过大小限制");
        }
        let record: Snapshot = serde_json::from_slice(&std::fs::read(path)?)
            .context("恢复草稿已损坏，原文件已保留")?;
        if record.session_id != session_id {
            bail!("恢复草稿身份不一致");
        }
        Ok(Some(record))
    }
    fn write(&self, record: &Snapshot) -> Result<()> {
        let path = self.path(&record.session_id)?;
        crate::private_fs::create_private_dir(&self.dir)?;
        let encoded = serde_json::to_vec(record)?;
        if encoded.len() as u64 > MAX_RECORD_BYTES {
            bail!("恢复草稿超过大小限制");
        }
        crate::durable_fs::atomic_write(&path, &encoded)
    }
    /// Commit an entire revision using binary sidecars so 350ms text edits write <10KB JSON.
    #[allow(dead_code)]
    pub fn save(
        &self,
        session_id: &str,
        revision: u64,
        draft: Value,
        editor: Value,
        attachments: Vec<OutgoingAttachment>,
    ) -> Result<Summary> {
        let prepared = attachments
            .into_iter()
            .map(|a| {
                let blob_hash = sha256_hex(&a.data);
                PreparedAttachment::Loaded {
                    name: a.name,
                    content_type: a.content_type,
                    blob_hash,
                    data: std::sync::Arc::new(a.data),
                }
            })
            .collect();
        match self.save_prepared(session_id, revision, draft, editor, prepared)? {
            Some(summary) => Ok(summary),
            None => bail!("恢复草稿附件状态需要刷新"),
        }
    }
    /// Returns `Ok(None)` only when a `CachedBlob` was concurrently GC'd so caller reloads once.
    pub fn save_prepared(
        &self,
        session_id: &str,
        revision: u64,
        draft: Value,
        editor: Value,
        attachments: Vec<PreparedAttachment>,
    ) -> Result<Option<Summary>> {
        self.path(session_id)?;
        crate::drafts::safe_account(draft["accountId"].as_str().unwrap_or_default())?;
        if attachments
            .iter()
            .map(PreparedAttachment::size)
            .sum::<usize>()
            > crate::smtp::MAX_ATTACHMENT_BYTES
        {
            bail!("附件总大小超过上限");
        }
        let managed: Vec<ManagedAttachment> = attachments
            .iter()
            .map(|a| match a {
                PreparedAttachment::CachedBlob {
                    name,
                    content_type,
                    size,
                    blob_hash,
                } => ManagedAttachment {
                    name: name.clone(),
                    content_type: content_type.clone(),
                    data: String::new(),
                    blob_hash: Some(blob_hash.clone()),
                    size: *size,
                },
                PreparedAttachment::Loaded {
                    name,
                    content_type,
                    blob_hash,
                    data,
                } => ManagedAttachment {
                    name: name.clone(),
                    content_type: content_type.clone(),
                    data: String::new(),
                    blob_hash: Some(blob_hash.clone()),
                    size: data.len(),
                },
            })
            .collect();
        let record = Snapshot {
            session_id: session_id.into(),
            revision,
            draft,
            editor,
            deleted: false,
            attachments: managed,
        };
        let _lock = self.lock.lock().unwrap();
        if let Some(previous) = self.read(session_id)? {
            if previous.deleted {
                bail!("写信会话已结束，不可恢复旧保存");
            }
            if previous.revision > revision {
                bail!("草稿保存版本已过期");
            }
            if previous.revision == revision {
                if snapshots_equivalent(&previous, &record) {
                    return Ok(Some(previous.summary()));
                }
                bail!("相同草稿版本包含不同内容");
            }
        }
        for att in &attachments {
            match att {
                PreparedAttachment::CachedBlob {
                    size, blob_hash, ..
                } => {
                    if !self.has_valid_blob(blob_hash, *size) {
                        return Ok(None);
                    }
                }
                PreparedAttachment::Loaded {
                    blob_hash, data, ..
                } => {
                    self.persist_blob_unlocked(blob_hash, data)?;
                }
            }
        }
        self.write(&record)?;
        Ok(Some(record.summary()))
    }
    /// List only live records. Corruption is surfaced rather than silently losing drafts.
    pub fn list(&self) -> Result<Vec<Summary>> {
        let _lock = self.lock.lock().unwrap();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json")) else {
                continue;
            };
            if let Some(record) = self.read(id)? {
                if !record.deleted {
                    out.push(record.summary());
                }
            }
        }
        out.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        Ok(out)
    }
    pub fn list_editable(
        &self,
        sends: &crate::send_records::Store,
        outbox: &crate::outbox::Outbox,
    ) -> Result<Vec<Summary>> {
        let mut editable = Vec::new();
        for record in self.list()? {
            if !session_owned(&record.session_id, sends, outbox)? {
                editable.push(record);
            }
        }
        Ok(editable)
    }
    pub fn restore_editable(
        &self,
        session_id: &str,
        sends: &crate::send_records::Store,
        outbox: &crate::outbox::Outbox,
    ) -> Result<Snapshot> {
        if session_owned(session_id, sends, outbox)? {
            bail!("该草稿已交给发送缓冲，请从发送记录恢复，避免重复发送");
        }
        self.restore(session_id)
    }

    /// Read a confirmed snapshot; attachment bytes are independent of process tokens.
    pub fn restore(&self, session_id: &str) -> Result<Snapshot> {
        let _lock = self.lock.lock().unwrap();
        let record = self.read(session_id)?.context("恢复草稿不存在")?;
        if record.deleted {
            bail!("写信会话已结束");
        }
        Ok(record)
    }
    /// Keep a small tombstone so a late save cannot resurrect a discarded draft.
    pub fn remove(&self, session_id: &str, revision: u64) -> Result<()> {
        let _lock = self.lock.lock().unwrap();
        let old = self.read(session_id)?;
        if old.as_ref().is_some_and(|r| r.deleted) {
            return Ok(());
        }
        if old.as_ref().is_some_and(|r| r.revision > revision) {
            bail!("草稿关闭版本已过期");
        }
        self.write(&Snapshot {
            session_id: session_id.into(),
            revision,
            draft: Value::Null,
            editor: Value::Null,
            attachments: vec![],
            deleted: true,
        })?;
        self.gc_unreferenced_blobs_unlocked();
        Ok(())
    }
    pub fn remove_account(&self, account_id: &str) -> Result<()> {
        for record in self
            .list()?
            .into_iter()
            .filter(|r| r.account_id == account_id)
        {
            self.remove(&record.session_id, record.revision.saturating_add(1))?;
        }
        Ok(())
    }
}

fn session_owned(
    session: &str,
    sends: &crate::send_records::Store,
    outbox: &crate::outbox::Outbox,
) -> Result<bool> {
    Ok(sends.owns_compose_session(session)? || outbox.owns_compose_session(session)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveInput {
    pub session_id: String,
    pub revision: u64,
    pub draft: Value,
    pub editor: Value,
}

#[cfg(test)]
fn embed_cid(html: &str, cid: &str, data: &str) -> String {
    crate::html_mail::embed_cid_in_html(html, cid, data).0
}

/// Make CID images self-contained before persistence; later endpoint changes
/// cannot silently substitute a different message for the quoted original.
fn preserve_quote_images(draft: &mut Value, editor: &mut Value, raw: &[u8]) -> Result<()> {
    let fixed = crate::mime::fix_headers(raw);
    let parsed = crate::mime::parse(&fixed)?;
    let cids = draft["quoteCids"].as_array().cloned().unwrap_or_default();
    for value in cids {
        let cid = value.as_str().context("引用图片标识无效")?;
        let part = parsed
            .attachments()
            .find(|p| {
                p.content_id()
                    .is_some_and(|id| crate::html_mail::cid_matches(id, cid))
            })
            .context("引用图片缺失，草稿尚未完整保存")?;
        let mime = crate::html_mail::sniff_inline_image_mime(part, false)
            .ok_or_else(|| anyhow::anyhow!("引用资源不是可保存的内嵌图片"))?;
        let data = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(part.contents())
        );
        let html = draft["htmlBody"]
            .as_str()
            .context("引用图片正文缺失，草稿尚未完整保存")?;
        let (converted, matched) = crate::html_mail::embed_cid_in_html(html, cid, &data);
        if !matched {
            bail!("引用图片无法完整保存，请检查引用内容后重试");
        }
        draft["htmlBody"] = Value::String(converted);
        for pointer in ["/quote/html", "/quotePreview/html"] {
            if let Some(text) = editor.pointer(pointer).and_then(Value::as_str) {
                let (converted, _) = crate::html_mail::embed_cid_in_html(text, cid, &data);
                *editor.pointer_mut(pointer).unwrap() = Value::String(converted);
            }
        }
    }
    draft["quoteCids"] = serde_json::json!([]);
    draft["quoteSource"] = Value::Null;
    if editor["quote"].is_object() {
        editor["quote"]["cids"] = serde_json::json!([]);
    }
    editor["quoteSource"] = Value::Null;
    Ok(())
}

fn snapshots_equivalent(a: &Snapshot, b: &Snapshot) -> bool {
    if a.session_id != b.session_id
        || a.revision != b.revision
        || a.deleted != b.deleted
        || a.draft != b.draft
        || a.editor != b.editor
        || a.attachments.len() != b.attachments.len()
    {
        return false;
    }
    a.attachments.iter().zip(&b.attachments).all(|(la, lb)| {
        if la.name != lb.name || la.content_type != lb.content_type {
            return false;
        }
        match (&la.blob_hash, &lb.blob_hash) {
            (Some(ha), Some(hb)) => ha == hb && la.size == lb.size,
            (None, Some(hb)) => base64::engine::general_purpose::STANDARD
                .decode(&la.data)
                .is_ok_and(|bytes| bytes.len() == lb.size && sha256_hex(&bytes) == *hb),
            (Some(ha), None) => base64::engine::general_purpose::STANDARD
                .decode(&lb.data)
                .is_ok_and(|bytes| bytes.len() == la.size && sha256_hex(&bytes) == *ha),
            (None, None) => la.data == lb.data,
        }
    })
}

async fn prepare_recovery_attachments(
    state: &crate::AppState,
    refs: &[crate::smtp::AttachmentRef],
    allow_cached_blobs: bool,
) -> Result<Vec<PreparedAttachment>> {
    let mut out = Vec::with_capacity(refs.len());
    let mut sources: std::collections::HashMap<
        (String, u64, String, u32, Option<u32>),
        std::sync::Arc<Vec<u8>>,
    > = std::collections::HashMap::new();
    let mut total = 0usize;
    for r in refs {
        let item = match r {
            crate::smtp::AttachmentRef::File { token } => {
                if allow_cached_blobs {
                    if let Some((name, content_type, size, blob_hash)) =
                        state.attachments.cached_descriptor(token)?
                    {
                        if state.compose_recovery.has_valid_blob(&blob_hash, size) {
                            total += size;
                            if total > crate::smtp::MAX_ATTACHMENT_BYTES {
                                bail!(
                                    "附件总大小超过 {} MB 上限",
                                    crate::smtp::MAX_ATTACHMENT_BYTES / 1024 / 1024
                                );
                            }
                            out.push(PreparedAttachment::CachedBlob {
                                name,
                                content_type,
                                size,
                                blob_hash,
                            });
                            continue;
                        }
                    }
                }
                let (shared, blob_hash) = state.attachments.read_shared_with_hash(token)?;
                PreparedAttachment::Loaded {
                    name: shared.name,
                    content_type: shared.content_type,
                    blob_hash,
                    data: shared.data,
                }
            }
            crate::smtp::AttachmentRef::Message {
                account_id,
                folder,
                uid,
                uid_validity,
                receive_epoch,
                index,
            } => {
                state.account(account_id)?;
                let needs_validity =
                    folder != crate::drafts::LOCAL_DRAFTS && !state.is_pop3(account_id)?;
                if needs_validity && uid_validity.is_none_or(|v| v == 0) {
                    bail!("无法确认附件所在邮件的身份，请重新打开原邮件");
                }
                let cache_key = (
                    account_id.clone(),
                    *receive_epoch,
                    folder.clone(),
                    *uid,
                    *uid_validity,
                    *index,
                );
                let immutable_source = folder != crate::drafts::LOCAL_DRAFTS;
                if allow_cached_blobs && immutable_source {
                    let cached = state
                        .compose_recovery
                        .msg_att_cache
                        .lock()
                        .unwrap()
                        .get(&cache_key)
                        .cloned();
                    if let Some((name, content_type, size, blob_hash)) = cached {
                        if state.compose_recovery.has_valid_blob(&blob_hash, size) {
                            total += size;
                            if total > crate::smtp::MAX_ATTACHMENT_BYTES {
                                bail!(
                                    "附件总大小超过 {} MB 上限",
                                    crate::smtp::MAX_ATTACHMENT_BYTES / 1024 / 1024
                                );
                            }
                            out.push(PreparedAttachment::CachedBlob {
                                name,
                                content_type,
                                size,
                                blob_hash,
                            });
                            continue;
                        }
                    }
                }
                let msg_key = (
                    account_id.clone(),
                    *receive_epoch,
                    folder.clone(),
                    *uid,
                    *uid_validity,
                );
                let raw = match sources.get(&msg_key) {
                    Some(raw) => raw.clone(),
                    None => {
                        let raw = crate::raw_at_context(
                            state,
                            account_id,
                            folder,
                            *uid,
                            *uid_validity,
                            Some(*receive_epoch),
                            false,
                        )
                        .await?;
                        sources.insert(msg_key, raw.clone());
                        raw
                    }
                };
                let part = crate::imap::attachment_part(&raw, *index)?;
                let blob_hash = sha256_hex(&part.data);
                let size = part.data.len();
                if immutable_source {
                    state.compose_recovery.msg_att_cache.lock().unwrap().insert(
                        cache_key,
                        (
                            part.name.clone(),
                            part.content_type.clone(),
                            size,
                            blob_hash.clone(),
                        ),
                    );
                }
                PreparedAttachment::Loaded {
                    name: part.name,
                    content_type: part.content_type,
                    blob_hash,
                    data: std::sync::Arc::new(part.data),
                }
            }
        };
        total += item.size();
        if total > crate::smtp::MAX_ATTACHMENT_BYTES {
            bail!(
                "附件总大小超过 {} MB 上限",
                crate::smtp::MAX_ATTACHMENT_BYTES / 1024 / 1024
            );
        }
        out.push(item);
    }
    Ok(out)
}

#[tauri::command]
pub async fn compose_recovery_save(
    state: tauri::State<'_, crate::AppState>,
    mut input: SaveInput,
) -> crate::CmdResult<Summary> {
    let draft: crate::smtp::Draft =
        serde_json::from_value(input.draft.clone()).map_err(|e| crate::err(e.into()))?;
    let _account = state.account_gate(&draft.account_id).read_owned().await;
    state
        .configured_account(&draft.account_id)
        .map_err(crate::err)?;
    if let Some(raw) = crate::quote_raw(&state, &draft).await? {
        preserve_quote_images(&mut input.draft, &mut input.editor, &raw).map_err(crate::err)?;
    }
    let attachments = prepare_recovery_attachments(&state, &draft.attachments, true)
        .await
        .map_err(crate::err)?;
    if let Some(summary) = state
        .compose_recovery
        .save_prepared(
            &input.session_id,
            input.revision,
            input.draft.clone(),
            input.editor.clone(),
            attachments,
        )
        .map_err(crate::err)?
    {
        return Ok(summary);
    }
    // 罕见并发 GC 竞争下退回全量读取重试一次。
    let reloaded = prepare_recovery_attachments(&state, &draft.attachments, false)
        .await
        .map_err(crate::err)?;
    state
        .compose_recovery
        .save_prepared(
            &input.session_id,
            input.revision,
            input.draft,
            input.editor,
            reloaded,
        )
        .map_err(crate::err)?
        .ok_or_else(|| "恢复草稿保存未完成，请重试".to_string())
}

#[tauri::command]
pub fn compose_recovery_list(
    state: tauri::State<'_, crate::AppState>,
) -> crate::CmdResult<Vec<Summary>> {
    let sends = state.send_records.as_ref().map_err(Clone::clone)?;
    state
        .compose_recovery
        .list_editable(sends, &state.outbox)
        .map_err(crate::err)
}

#[tauri::command]
pub async fn compose_recovery_restore(
    app: tauri::AppHandle,
    session_id: String,
) -> crate::CmdResult<Value> {
    tokio::task::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<crate::AppState>();
        let sends = state.send_records.as_ref().map_err(Clone::clone)?;
        let record = state
            .compose_recovery
            .restore_editable(&session_id, sends, &state.outbox)
            .map_err(crate::err)?;
        state
            .configured_account(record.draft["accountId"].as_str().unwrap_or_default())
            .map_err(crate::err)?;
        let decoded: Vec<_> = record
            .attachments
            .iter()
            .map(|a| {
                state
                    .compose_recovery
                    .attachment_bytes(a)
                    .map(|data| (a, data))
            })
            .collect::<Result<_>>()
            .map_err(crate::err)?;
        let picked: Vec<_> = decoded
            .into_iter()
            .map(|(a, data)| {
                state
                    .attachments
                    .register_bytes(a.name.clone(), a.content_type.clone(), data)
            })
            .collect();
        let mut draft = record.draft;
        draft["attachments"] = Value::Array(
            picked
                .iter()
                .map(|p| serde_json::json!({"kind":"file","token":p.token}))
                .collect(),
        );
        Ok(
            serde_json::json!({"sessionId":record.session_id,"revision":record.revision,"draft":draft,"editor":record.editor,"attachments":picked}),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn compose_recovery_remove(
    state: tauri::State<'_, crate::AppState>,
    session_id: String,
    revision: u64,
) -> crate::CmdResult<()> {
    state
        .compose_recovery
        .remove(&session_id, revision)
        .map_err(crate::err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn complete_snapshot_survives_reopen_without_attachment_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let store = ComposeRecovery::new(dir.path().to_owned());
        store.save("session-1", 1, json!({"accountId":"a", "subject":"恢复", "bcc":"hidden@example.com", "requestReceipt":true, "htmlBody":"<b>正文</b>"}), json!({"html":"<b>正文</b>","followupSeconds":86400}), vec![OutgoingAttachment {name:"同名.pdf".into(),content_type:"application/pdf".into(),data:b"attachment".to_vec()}]).unwrap();
        drop(store);
        let reopened = ComposeRecovery::new(dir.path().to_owned());
        assert_eq!(
            reopened.list().unwrap().len(),
            1,
            "saved compose snapshots must survive process restart"
        );
        let record = reopened.restore("session-1").unwrap();
        assert_eq!(record.draft["bcc"], "hidden@example.com");
        assert_eq!(record.draft["requestReceipt"], true);
        assert!(record.attachments[0].data.is_empty());
        assert!(record.attachments[0].blob_hash.is_some());
        assert_eq!(
            reopened.attachment_bytes(&record.attachments[0]).unwrap(),
            b"attachment"
        );
        assert_eq!(record.editor["followupSeconds"], 86400);
    }
    #[test]
    #[cfg(unix)]
    fn recovery_gc_keeps_live_attachments_when_snapshot_directory_cannot_be_listed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = ComposeRecovery::new(dir.path().to_owned());
        store
            .save(
                "live",
                1,
                json!({"accountId":"a"}),
                json!({}),
                vec![OutgoingAttachment {
                    name: "report.txt".into(),
                    content_type: "text/plain".into(),
                    data: b"report".to_vec(),
                }],
            )
            .unwrap();
        let attachment = store.restore("live").unwrap().attachments.remove(0);
        let previous = std::fs::metadata(dir.path()).unwrap().permissions();
        // Existing files and blobs/ are accessible, but listing the parent can fail.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o300)).unwrap();
        store.gc_unreferenced_blobs_unlocked();
        std::fs::set_permissions(dir.path(), previous).unwrap();
        assert_eq!(store.attachment_bytes(&attachment).unwrap(), b"report");
    }

    #[test]
    fn sidecar_blobs_keep_session_json_tiny_support_legacy_base64_and_gc_on_remove() {
        let dir = tempfile::tempdir().unwrap();
        let store = ComposeRecovery::new(dir.path().to_owned());
        let big_payload = vec![0x5au8; 2 * 1024 * 1024];
        store
            .save(
                "big-session",
                1,
                json!({"accountId":"a", "subject":"大附件编辑"}),
                json!({"html":"<p>第一句</p>"}),
                vec![OutgoingAttachment {
                    name: "archive.bin".into(),
                    content_type: "application/octet-stream".into(),
                    data: big_payload.clone(),
                }],
            )
            .unwrap();
        let json_bytes = std::fs::metadata(dir.path().join("big-session.json"))
            .unwrap()
            .len();
        assert!(
            json_bytes < 10_000,
            "session metadata JSON must stay <10KB even with multi-MB attachment, got {json_bytes}"
        );
        let snap = store.restore("big-session").unwrap();
        let blob_hash = snap.attachments[0].blob_hash.clone().unwrap();
        assert!(store.has_valid_blob(&blob_hash, big_payload.len()));
        // Incremental edit reuses CachedBlob without re-reading raw payload
        let updated = store
            .save_prepared(
                "big-session",
                2,
                json!({"accountId":"a", "subject":"大附件编辑"}),
                json!({"html":"<p>第二句</p>"}),
                vec![PreparedAttachment::CachedBlob {
                    name: "archive.bin".into(),
                    content_type: "application/octet-stream".into(),
                    size: big_payload.len(),
                    blob_hash: blob_hash.clone(),
                }],
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.revision, 2);
        // 重启后只靠已落盘的快照和附件即可恢复到最后一版。
        drop(store);
        let store = ComposeRecovery::new(dir.path().to_owned());
        assert_eq!(store.restore("big-session").unwrap().revision, 2);
        assert_eq!(
            store
                .attachment_bytes(&store.restore("big-session").unwrap().attachments[0])
                .unwrap(),
            big_payload
        );
        // Legacy inline base64 snapshot (without blobHash) remains 100% readable
        let legacy_json = serde_json::to_vec(&json!({
            "sessionId": "legacy-session",
            "revision": 1,
            "draft": {"accountId": "a", "subject": "旧版"},
            "editor": {"html": "old"},
            "attachments": [{
                "name": "legacy.txt",
                "contentType": "text/plain",
                "data": base64::engine::general_purpose::STANDARD.encode(b"legacy-bytes")
            }],
            "deleted": false
        }))
        .unwrap();
        std::fs::write(dir.path().join("legacy-session.json"), legacy_json).unwrap();
        let legacy = store.restore("legacy-session").unwrap();
        assert_eq!(
            store.attachment_bytes(&legacy.attachments[0]).unwrap(),
            b"legacy-bytes"
        );
        // Removing big-session cleans up its unreferenced sidecar blob
        store.remove("big-session", 3).unwrap();
        assert!(!store.has_valid_blob(&blob_hash, big_payload.len()));
    }
    #[test]
    fn stale_revisions_and_late_writes_after_discard_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = ComposeRecovery::new(dir.path().to_owned());
        let draft = json!({"accountId":"a","subject":"new"});
        store
            .save("s", 2, draft.clone(), json!({}), vec![])
            .unwrap();
        assert!(
            store
                .save("s", 1, draft.clone(), json!({}), vec![])
                .is_err()
        );
        assert!(
            store
                .save(
                    "s",
                    2,
                    json!({"accountId":"a","subject":"different"}),
                    json!({}),
                    vec![]
                )
                .is_err()
        );
        store.remove("s", 3).unwrap();
        store.remove("s", 3).unwrap();
        assert!(store.save("s", 4, draft, json!({}), vec![]).is_err());
        assert!(store.restore("s").is_err());
        assert!(store.list().unwrap().is_empty());
    }
    #[test]
    fn failed_write_keeps_previous_snapshot_and_paths_cannot_escape() {
        let dir = tempfile::tempdir().unwrap();
        let store = ComposeRecovery::new(dir.path().to_owned());
        let draft = json!({"accountId":"a"});
        assert!(
            store
                .save("../escape", 1, draft.clone(), json!({}), vec![])
                .is_err()
        );
        store
            .save("s", 1, draft.clone(), json!({"html":"first"}), vec![])
            .unwrap();
        // An invalid next payload never replaces the last confirmed revision.
        assert!(
            store
                .save("s", 2, json!({"accountId":"../other"}), json!({}), vec![])
                .is_err()
        );
        assert_eq!(store.restore("s").unwrap().editor["html"], "first");
    }
    #[test]
    fn quote_cid_bytes_are_embedded_in_both_send_payload_and_editor() {
        let raw=b"MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=x\r\n\r\n--x\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:photo\">\r\n--x\r\nContent-Type: image/png\r\nContent-ID: <photo>\r\nContent-Transfer-Encoding: base64\r\n\r\nYWJj\r\n--x--\r\n";
        let mut draft = json!({"htmlBody":"<img src=\"CID:%70hoto\"><img src=\"cid:photo-other\">","quoteCids":["photo"]});
        let mut editor = json!({"quote":{"html":"<img src=\"cid:photo\">","cids":["photo"]}});
        preserve_quote_images(&mut draft, &mut editor, raw).unwrap();
        assert!(
            draft["htmlBody"]
                .as_str()
                .unwrap()
                .contains("data:image/png;base64,YWJj")
        );
        assert!(
            editor["quote"]["html"]
                .as_str()
                .unwrap()
                .contains("data:image/png;base64,YWJj")
        );
        assert!(
            draft["htmlBody"]
                .as_str()
                .unwrap()
                .contains("cid:photo-other")
        );
        assert_eq!(draft["quoteCids"], json!([]));
    }
    #[test]
    fn queued_sessions_never_return_as_editable_recoveries_even_after_cancel_or_restart() {
        use crate::send_records::{NewRecord, Status, Store, buffer::BufferInput};
        let dir = tempfile::tempdir().unwrap();
        let recovery = ComposeRecovery::new(dir.path().join("compose"));
        let outbox = crate::outbox::Outbox::new(dir.path().join("outbox"));
        for id in ["queued", "unrelated"] {
            recovery
                .save(id, 3, json!({"accountId":"a"}), json!({}), vec![])
                .unwrap();
        }
        let sends = Store::open(dir.path()).unwrap();
        sends
            .enqueue_buffer(
                NewRecord {
                    id: "send1".into(),
                    account_id: "a".into(),
                    from: "a@example.com".into(),
                    subject: "s".into(),
                    recipients: vec!["b@example.com".into()],
                    message_id: "<m@example.com>".into(),
                    endpoint: "a".into(),
                    scheduled_id: None,
                    previous_id: None,
                },
                b"raw",
                b"draft",
                BufferInput {
                    request_id: "request1".into(),
                    payload_hash: "hash".into(),
                    compose_session_id: "queued".into(),
                    compose_revision: 3,
                    deadline: 2000,
                    sender_fingerprint: "smtp-a".into(),
                    receive_epoch: 1,
                    followup_seconds: None,
                    request_receipt: false,
                },
            )
            .unwrap();
        for status in [
            Status::Buffered,
            Status::Paused,
            Status::Submitting,
            Status::Unknown,
            Status::Accepted,
            Status::Rejected,
            Status::Cancelled,
        ] {
            sends
                .update("send1", |r| {
                    r.status = status;
                    Ok(())
                })
                .unwrap();
            assert!(
                recovery
                    .restore_editable("queued", &sends, &outbox)
                    .is_err(),
                "queued session in {status:?} must not become a duplicate editable draft"
            );
            assert_eq!(
                recovery
                    .list_editable(&sends, &outbox)
                    .unwrap()
                    .iter()
                    .map(|r| r.session_id.as_str())
                    .collect::<Vec<_>>(),
                vec!["unrelated"]
            );
        }
        drop(sends);
        let reopened = Store::open(dir.path()).unwrap();
        assert!(
            recovery
                .restore_editable("queued", &reopened, &outbox)
                .is_err()
        );
        assert!(
            recovery
                .restore_editable("unrelated", &reopened, &outbox)
                .is_ok()
        );
    }
    #[test]
    fn scheduled_sessions_cannot_be_restored_before_or_after_the_outbox_item_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = ComposeRecovery::new(dir.path().join("compose"));
        let sends = crate::send_records::Store::open(dir.path()).unwrap();
        let outbox = crate::outbox::Outbox::new(dir.path().join("outbox"));
        recovery
            .save("scheduled", 4, json!({"accountId":"a"}), json!({}), vec![])
            .unwrap();
        let item = outbox
            .add(
                crate::outbox::Item {
                    account_id: "a".into(),
                    compose_session_id: Some("scheduled".into()),
                    compose_revision: Some(4),
                    ..Default::default()
                },
                b"raw",
                b"draft",
            )
            .unwrap();
        assert!(
            recovery
                .restore_editable("scheduled", &sends, &outbox)
                .is_err(),
            "scheduled ownership must block a second editable copy"
        );
        assert!(recovery.list_editable(&sends, &outbox).unwrap().is_empty());
        outbox.remove("a", item.id).unwrap();
        let reopened = crate::outbox::Outbox::new(dir.path().join("outbox"));
        assert!(
            recovery
                .restore_editable("scheduled", &sends, &reopened)
                .is_err()
        );
    }
    #[test]
    fn cid_replacement_decodes_html_entities_without_replacing_a_longer_identifier() {
        assert_eq!(
            embed_cid(
                "<img src=\"CID:photo%26logo\"><img src=\"cid:photo&amp;logo\"><img src=\"cid:photo&amp;logo-other\">",
                "photo&logo",
                "data:image/png;base64,YQ=="
            ),
            "<img src=\"data:image/png;base64,YQ==\"><img src=\"data:image/png;base64,YQ==\"><img src=\"cid:photo&amp;logo-other\">"
        );
    }
    #[test]
    fn unpreserved_quote_image_does_not_report_a_complete_snapshot() {
        let raw=b"MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=x\r\n\r\n--x\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:photo\">\r\n--x\r\nContent-Type: image/png\r\nContent-ID: <photo>\r\nContent-Transfer-Encoding: base64\r\n\r\nYWJj\r\n--x--\r\n";
        let mut draft = json!({"htmlBody":"<img src=\"cid:other\">","quoteCids":["photo"]});
        let mut editor = json!({});
        assert!(preserve_quote_images(&mut draft, &mut editor, raw).is_err());
        assert_eq!(draft["quoteCids"], json!(["photo"]));

        // Octet-stream inline PNG screenshot with uppercase/encoded CID succeeds via magic-byte sniffing
        let raw_octet = b"MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=x\r\n\r\n--x\r\nContent-Type: text/html\r\n\r\n<img src=\"CID:Shot%40Example.com\">\r\n--x\r\nContent-Type: application/octet-stream\r\nContent-ID: <shot@example.com>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--x--\r\n";
        let mut draft_ok = json!({
            "htmlBody": "<p>re</p><blockquote><img src=\"CID:Shot%40Example.com\"></blockquote>",
            "quoteCids": ["shot@example.com"]
        });
        let mut editor_ok = json!({
            "quote": { "html": "<img src=\"CID:Shot%40Example.com\">" }
        });
        preserve_quote_images(&mut draft_ok, &mut editor_ok, raw_octet).unwrap();
        assert!(
            draft_ok["htmlBody"]
                .as_str()
                .unwrap()
                .contains("data:image/png;base64,iVBORw0KGgo=")
        );
    }
}
