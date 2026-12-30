//! 持久发送记录：本地提交标识只防本机重复调用，不代表 SMTP 恰好发送一次。
use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Buffered,
    Paused,
    Cancelled,
    Prepared,
    Submitting,
    Accepted,
    Rejected,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CopyStatus {
    Pending,
    Saved,
    Failed,
    #[serde(alias = "skipped", alias = "not_applicable")]
    NotApplicable,
}

fn default_true() -> bool {
    true
}

pub const COPY_BACKOFF_MS: [i64; 5] = [15_000, 60_000, 5 * 60_000, 15 * 60_000, 60 * 60_000];

pub fn copy_backoff_ms(attempts: u32) -> i64 {
    let idx = (attempts.saturating_sub(1) as usize).min(COPY_BACKOFF_MS.len() - 1);
    COPY_BACKOFF_MS[idx]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub account_id: String,
    pub from: String,
    pub subject: String,
    pub recipients: Vec<String>,
    pub message_id: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub status: Status,
    pub copy_status: CopyStatus,
    pub error: Option<String>,
    pub copy_error: Option<String>,
    pub endpoint: String,
    pub scheduled_id: Option<u32>,
    pub previous_id: Option<String>,
    pub raw_hash: String,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub accepted_at: Option<i64>,
    #[serde(default)]
    pub deadline: Option<i64>,
    #[serde(default)]
    pub copy_attempts: u32,
    #[serde(default)]
    pub next_copy_at: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub draft_refs: Vec<crate::drafts::DraftRef>,
    #[serde(default = "default_true")]
    pub drafts_cleaned: bool,
}
/// 调用方先组好实际 SMTP 原文，再将原文与信封一起持久化。
pub struct NewRecord {
    pub id: String,
    pub account_id: String,
    pub from: String,
    pub subject: String,
    pub recipients: Vec<String>,
    pub message_id: String,
    pub endpoint: String,
    pub scheduled_id: Option<u32>,
    pub previous_id: Option<String>,
}
pub struct Store {
    conn: Mutex<Connection>,
    dir: PathBuf,
    account_revs: Mutex<HashMap<String, u64>>,
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn valid_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 160
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        bail!("无效的发送记录标识");
    }
    Ok(())
}
fn hash(raw: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, raw)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
/// 使用系统随机数生成本机提交标识。
pub fn new_id() -> Result<String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("无法生成发送标识"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn read_record(conn: &Connection, id: &str) -> Result<Option<Record>> {
    let json: Option<String> = conn
        .query_row("SELECT record FROM send_records WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?;
    json.map(|v| serde_json::from_str(&v).map_err(Into::into))
        .transpose()
}
fn write_record(conn: &Connection, record: &Record) -> Result<()> {
    conn.execute(
        "UPDATE send_records SET record=?2 WHERE id=?1",
        params![record.id, serde_json::to_string(record)?],
    )?;
    Ok(())
}
impl Store {
    fn persist_file(&self, id: &str, extension: &str, raw: &[u8]) -> Result<()> {
        valid_id(id)?;
        let path = self.dir.join(format!("{id}.{extension}"));
        if path.exists() {
            if std::fs::read(&path)? != raw {
                bail!("持久原文已存在且内容不同");
            }
            return Ok(());
        }
        crate::durable_fs::atomic_create(&path, raw)?;
        Ok(())
    }
    /// Commit SMTP outcome and follow-up activation atomically; never infer acceptance.
    pub(crate) fn finish_submission(
        &self,
        id: &str,
        outcome: std::result::Result<(), SendError>,
        at: i64,
    ) -> Result<Record> {
        let mut conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut record = read_record(&tx, id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
        if record.status != Status::Submitting {
            bail!("提交状态已经变化");
        }
        match outcome {
            Ok(()) => {
                record.status = Status::Accepted;
                record.accepted_at = Some(at);
                record.error = None;
            }
            Err(SendError::Rejected(e) | SendError::Transient(e)) => {
                record.status = Status::Rejected;
                record.error = Some(e);
            }
            Err(SendError::Unknown(e)) => {
                record.status = Status::Unknown;
                record.error = Some(e);
            }
        }
        record.updated_at = at;
        record.version += 1;
        write_record(&tx, &record)?;
        reminders::activate_followup(&tx, &record)?;
        tx.commit()?;
        if record.status == Status::Accepted {
            // 已确认接受的邮件不可再撤销，立即释放冗余草稿原文文件。
            let _ = std::fs::remove_file(self.dir.join(format!("{id}.draft")));
        }
        Ok(record)
    }
    /// 服务端已发送文件夹核对命中 Message-ID 后，将 Unknown 记录原子晋升为 Accepted + Saved。
    pub(crate) fn confirm_unknown_as_accepted(&self, id: &str, at: i64) -> Result<Record> {
        let mut conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut record = read_record(&tx, id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
        if record.status == Status::Accepted {
            return Ok(record);
        }
        if record.status != Status::Unknown {
            bail!("仅待确认状态的记录可标记为已送达");
        }
        record.status = Status::Accepted;
        if record.accepted_at.is_none() {
            record.accepted_at = Some(at);
        }
        record.error = None;
        record.copy_status = CopyStatus::Saved;
        record.copy_error = None;
        record.next_copy_at = 0;
        record.updated_at = at;
        record.version += 1;
        write_record(&tx, &record)?;
        reminders::activate_followup(&tx, &record)?;
        tx.commit()?;
        let _ = std::fs::remove_file(self.dir.join(format!("{id}.draft")));
        Ok(record)
    }
    /// 与联系人共用 local.db，但不接管其 user_version。仅在启动时恢复中断状态。
    pub fn open(config: &Path) -> Result<Self> {
        std::fs::create_dir_all(config)?;
        let dir = config.join("send-records");
        crate::private_fs::create_private_dir(&dir)?;
        let mut conn = Connection::open(config.join("local.db"))?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(
            None,
            "journal_size_limit",
            crate::search_index::WAL_JOURNAL_SIZE_LIMIT,
        )
        .ok();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS send_records (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, created_at INTEGER NOT NULL, previous_id TEXT UNIQUE, record TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS send_records_account ON send_records(account_id, created_at DESC);
             CREATE INDEX IF NOT EXISTS send_records_status ON send_records(json_extract(record, '$.status'));
             CREATE INDEX IF NOT EXISTS send_records_copy_status ON send_records(json_extract(record, '$.copyStatus')) WHERE json_extract(record, '$.status') = 'accepted';",
        )?;
        {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            buffer::init(&tx)?;
            reminders::init(&tx)?;
            tx.commit()?;
        }
        let store = Self {
            conn: Mutex::new(conn),
            dir,
            account_revs: Mutex::default(),
        };
        let interrupted: Vec<Record> = {
            let c = store.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
            let mut stmt = c.prepare(
                "SELECT record FROM send_records WHERE json_extract(record, '$.status') IN ('buffered', 'submitting')",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.map(|r| Ok(serde_json::from_str(&r?)?))
                .collect::<Result<Vec<_>>>()?
        };
        for record in interrupted {
            if record.status == Status::Buffered {
                store.update(&record.id, |r| {
                    r.status = Status::Paused;
                    r.error = Some("上次退出时尚未提交，请确认发送或恢复草稿".into());
                    Ok(())
                })?;
            } else if record.status == Status::Submitting {
                store.update(&record.id, |r| {
                    r.status = Status::Unknown;
                    r.error = Some(
                        "上次提交中断，邮件可能已经发出；不会自动重发。请先检查已发送记录。".into(),
                    );
                    Ok(())
                })?;
            }
        }
        store.reconcile_followups()?;
        Ok(store)
    }
    /// 先原子落盘并同步原文，再提交记录；失败时不允许开始 SMTP。
    pub fn prepare(&self, input: NewRecord, raw: &[u8]) -> Result<Record> {
        self.prepare_with_state(input, raw, Status::Prepared, None)
    }
    /// 导入旧版中断提交时，第一次落库就必须保持未知，不能留下可提交的中间态。
    pub fn import_unknown(&self, input: NewRecord, raw: &[u8], reason: String) -> Result<Record> {
        self.prepare_with_state(input, raw, Status::Unknown, Some(reason))
    }
    fn prepare_with_state(
        &self,
        input: NewRecord,
        raw: &[u8],
        status: Status,
        error: Option<String>,
    ) -> Result<Record> {
        valid_id(&input.id)?;
        if input.recipients.is_empty() {
            bail!("没有收件人");
        }
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let raw_hash = hash(raw);
        if let Some(existing) = read_record(&conn, &input.id)? {
            if existing.raw_hash != raw_hash
                || existing.account_id != input.account_id
                || existing.recipients != input.recipients
            {
                bail!("提交标识已用于另一封邮件");
            }
            return Ok(existing);
        }
        self.persist_file(&input.id, "eml", raw)?;
        let record = Record {
            id: input.id,
            account_id: input.account_id,
            from: input.from,
            subject: input.subject,
            recipients: input.recipients,
            message_id: input.message_id,
            endpoint: input.endpoint,
            scheduled_id: input.scheduled_id,
            previous_id: input.previous_id,
            created_at: now(),
            updated_at: now(),
            status,
            copy_status: CopyStatus::Pending,
            error,
            copy_error: None,
            raw_hash,
            version: 1,
            accepted_at: None,
            deadline: None,
            copy_attempts: 0,
            next_copy_at: 0,
            draft_refs: Vec::new(),
            drafts_cleaned: true,
        };
        conn.execute("INSERT INTO send_records(id,account_id,created_at,previous_id,record) VALUES(?1,?2,?3,?4,?5)", params![record.id, record.account_id, record.created_at, record.previous_id, serde_json::to_string(&record)?])?;
        drop(conn);
        self.bump_account_rev(&record.account_id);
        Ok(record)
    }
    pub fn attach_draft_refs(
        &self,
        id: &str,
        draft_refs: Vec<crate::drafts::DraftRef>,
    ) -> Result<Record> {
        if draft_refs.is_empty() {
            return self.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"));
        }
        self.update(id, |r| {
            if r.draft_refs.is_empty() {
                r.draft_refs = draft_refs;
                r.drafts_cleaned = false;
            }
            Ok(())
        })
    }
    pub fn mark_drafts_cleaned(&self, id: &str) -> Result<Record> {
        self.update(id, |r| {
            r.drafts_cleaned = true;
            Ok(())
        })
    }
    pub fn get(&self, id: &str) -> Result<Option<Record>> {
        valid_id(id)?;
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        read_record(&conn, id)
    }
    pub fn find_by_previous_id(&self, previous_id: &str) -> Result<Option<Record>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let json: Option<String> = conn
            .query_row(
                "SELECT record FROM send_records WHERE previous_id=?1",
                [previous_id],
                |r| r.get(0),
            )
            .optional()?;
        json.map(|v| serde_json::from_str(&v).map_err(Into::into))
            .transpose()
    }
    pub fn scheduled_records(
        &self,
        account: &str,
        scheduled_id: u32,
        legacy_key: &str,
    ) -> Result<Vec<Record>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        Self::scheduled_records_in(&conn, account, scheduled_id, Some(legacy_key))
    }
    fn scheduled_records_in(
        conn: &Connection,
        account: &str,
        scheduled_id: u32,
        legacy_key: Option<&str>,
    ) -> Result<Vec<Record>> {
        // Older manual retries kept only previous_id. Follow their entire chain,
        // including after an upgrade with an interrupted submission.
        let mut stmt = conn.prepare(
            "WITH RECURSIVE attempts(id) AS (
                 SELECT id FROM send_records
                 WHERE account_id=?1 AND (id=?2 OR json_extract(record, '$.scheduledId')=?3)
                 UNION
                 SELECT child.id FROM send_records child JOIN attempts a ON child.previous_id=a.id
                 WHERE child.account_id=?1
             )
             SELECT record FROM send_records WHERE id IN (SELECT id FROM attempts)
             ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![account, legacy_key, scheduled_id], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    #[allow(dead_code)]
    pub fn list(&self, account: Option<&str>) -> Result<Vec<Record>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let mut stmt = conn.prepare("SELECT record FROM send_records WHERE (?1 IS NULL OR account_id=?1) ORDER BY created_at DESC,id DESC")?;
        let rows = stmt.query_map([account], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    pub fn list_page(
        &self,
        account: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Record>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let mut stmt = conn.prepare(
            "SELECT record FROM send_records
             WHERE (?1 IS NULL OR account_id=?1)
             ORDER BY created_at DESC, id DESC
             LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![account, limit as i64, offset as i64], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    pub fn count(&self, account: &str) -> Result<u64> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM send_records WHERE account_id=?1",
            [account],
            |r| r.get(0),
        )?)
    }
    pub fn account_revision(&self, account: &str) -> u64 {
        self.account_revs
            .lock()
            .unwrap()
            .get(account)
            .copied()
            .unwrap_or(0)
    }
    pub(crate) fn bump_account_rev(&self, account: &str) {
        let mut revs = self.account_revs.lock().unwrap();
        *revs.entry(account.to_owned()).or_default() += 1;
    }
    pub fn raw(&self, id: &str) -> Result<Vec<u8>> {
        let record = self.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
        let raw =
            std::fs::read(self.dir.join(format!("{id}.eml"))).context("本地发送原文无法读取")?;
        if hash(&raw) != record.raw_hash {
            bail!("发送原文校验失败，已停止发送或补存");
        }
        Ok(raw)
    }
    pub fn update(
        &self,
        id: &str,
        change: impl FnOnce(&mut Record) -> Result<()>,
    ) -> Result<Record> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let mut record = read_record(&conn, id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
        change(&mut record)?;
        record.updated_at = now();
        record.version += 1;
        write_record(&conn, &record)?;
        Ok(record)
    }
    /// 只有 prepared 能进入网络提交，终态及运行中的重复请求均不会再次发送。
    pub fn begin(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let mut record = read_record(&conn, id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
        if record.status != Status::Prepared {
            return Ok(false);
        }
        let replacement: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM send_records WHERE previous_id=?1)",
            [id],
            |r| r.get(0),
        )?;
        if replacement {
            record.status = Status::Rejected;
            record.error = Some("此提交已由手动重新发送的记录接管，不会重复发送".into());
        } else {
            record.status = Status::Submitting;
        }
        record.updated_at = now();
        record.version += 1;
        write_record(&conn, &record)?;
        Ok(!replacement)
    }
    #[allow(dead_code)]
    pub fn pending_copies(&self) -> Result<Vec<Record>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let mut stmt = conn.prepare(
            "SELECT record FROM send_records
             WHERE json_extract(record, '$.status') = 'accepted'
               AND (
                   json_extract(record, '$.copyStatus') NOT IN ('saved', 'notApplicable')
                   OR COALESCE(json_extract(record, '$.draftsCleaned'), 1) = 0
               )
             ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    pub fn due_copies(&self, now_ms: i64) -> Result<Vec<Record>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let mut stmt = conn.prepare(
            "SELECT record FROM send_records
             WHERE json_extract(record, '$.status') = 'accepted'
               AND (
                   json_extract(record, '$.copyStatus') NOT IN ('saved', 'notApplicable')
                   OR COALESCE(json_extract(record, '$.draftsCleaned'), 1) = 0
               )
               AND COALESCE(json_extract(record, '$.nextCopyAt'), 0) <= ?1
             ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([now_ms], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    pub fn next_copy_wake_duration(&self, now_ms: i64) -> Result<Option<Duration>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("发送记录锁不可用"))?;
        let earliest: Option<i64> = conn.query_row(
            "SELECT MIN(COALESCE(json_extract(record, '$.nextCopyAt'), 0))
             FROM send_records
             WHERE json_extract(record, '$.status') = 'accepted'
               AND (
                   json_extract(record, '$.copyStatus') NOT IN ('saved', 'notApplicable')
                   OR COALESCE(json_extract(record, '$.draftsCleaned'), 1) = 0
               )",
            [],
            |r| r.get(0),
        )?;
        Ok(earliest.map(|target| {
            if target <= now_ms {
                Duration::ZERO
            } else {
                Duration::from_millis((target - now_ms) as u64)
            }
        }))
    }
    pub fn copy_not_applicable(&self, id: &str, reason: Option<String>) -> Result<Record> {
        self.update(id, |r| {
            if r.status != Status::Accepted {
                bail!("只有服务器确认接受的邮件可以更新副本状态");
            }
            r.copy_status = CopyStatus::NotApplicable;
            r.copy_error = reason;
            r.next_copy_at = 0;
            Ok(())
        })
    }
    #[allow(dead_code)]
    pub fn copy_result(&self, id: &str, result: std::result::Result<(), String>) -> Result<Record> {
        self.copy_result_at(id, result, now())
    }
    pub fn copy_result_at(
        &self,
        id: &str,
        result: std::result::Result<(), String>,
        at: i64,
    ) -> Result<Record> {
        self.update(id, |r| {
            if r.status != Status::Accepted {
                bail!("只有服务器确认接受的邮件可以补存");
            }
            match result {
                Ok(()) => {
                    r.copy_status = CopyStatus::Saved;
                    r.copy_error = None;
                    r.next_copy_at = 0;
                }
                Err(e) => {
                    r.copy_status = CopyStatus::Failed;
                    r.copy_error = Some(e);
                    r.copy_attempts = r.copy_attempts.saturating_add(1);
                    r.next_copy_at = at + copy_backoff_ms(r.copy_attempts);
                }
            }
            Ok(())
        })
    }
}
/// 明确未接受分为永久拒绝（Rejected）与瞬态未接受（Transient）；传输中断等不确定错误必须保留 Unknown。
pub enum SendError {
    Rejected(String),
    Transient(String),
    Unknown(String),
}
/// 原子领取本机提交；网络调用仅发生在原文完整、提交状态已持久化之后。
pub async fn execute<F, Fut>(store: &Store, id: &str, send: F) -> Result<Record>
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: Future<Output = std::result::Result<(), SendError>>,
{
    let raw = store.raw(id)?;
    if !store.begin(id)? {
        return store.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"));
    }
    let outcome = send(raw).await;
    let saved = store.finish_submission(id, outcome, now());
    if saved.is_err() {
        // 最终记账失败也不得重新发送；即使此写入失败，重启会将 submitting 恢复为 unknown。
        let _ = store.update(id, |r| {
            r.status = Status::Unknown;
            r.error = Some("提交后的本地记录保存失败，结果需要确认；不会自动重发。".into());
            Ok(())
        });
    }
    saved
}

#[path = "send_buffer.rs"]
pub(crate) mod buffer;
#[cfg(test)]
#[path = "send_records/buffer_tests.rs"]
mod buffer_tests;
#[cfg(test)]
#[path = "send_records/reminder_tests.rs"]
mod reminder_tests;
#[path = "mail_reminders.rs"]
pub(crate) mod reminders;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod wal_pragma_tests {
    use super::*;

    #[test]
    fn send_records_sets_wal_size_limit_and_keeps_synchronous_full() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let conn = store.conn.lock().unwrap();
        let limit: i64 = conn
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .unwrap();
        let sync_mode: i64 = conn
            .pragma_query_value(None, "synchronous", |r| r.get(0))
            .unwrap();
        assert_eq!(limit, crate::search_index::WAL_JOURNAL_SIZE_LIMIT);
        assert_eq!(sync_mode, 2, "send_records must keep synchronous=FULL");
    }
}
