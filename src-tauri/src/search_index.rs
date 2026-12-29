//! 本地邮件搜索索引。
//!
//! 腾讯企业邮 / QQ 的 IMAP SEARCH 会忽略所有文本条件、直接返回整个文件夹
//! （实测：用一个肯定不存在的关键词也能拿到收件箱全部 UID）；Coremail 虽然
//! 支持 `CHARSET UTF-8`，但一次全文搜索要几十秒。所以文本搜索统一改成：
//! 后台把邮件摘要和正文开头增量落进本地 SQLite，搜索只查本地库。
//!
//! 索引分两阶段，因为腾讯服务器对每封邮件都有固定延迟（实测摘要 ~0.15s/封、
//! 正文 ~0.7s/封），大邮箱第一次要跑不少时间：
//! 1. 摘要阶段：主题/发件人/收件人，按 UID 从新到旧，建完就能按主题、发件人搜；
//! 2. 正文阶段：补每封开头 16KB 的正文，搜索才覆盖正文里的关键词。
//! 进度会通过事件推给界面；两阶段都按 UID 从新到旧，最近常搜的邮件先可用。

use std::{
    collections::{HashMap, HashSet},
    fmt,
    future::Future,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use async_imap::Session;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

use crate::imap::{self, Preview, Summary};
#[path = "flag_query.rs"]
mod flag_query;
#[path = "search_query.rs"]
mod query;
#[path = "sidebar_query.rs"]
mod sidebar_query;
#[allow(unused_imports)]
pub use flag_query::{PendingFlagRow, PropagatedFlagUpdate};
#[allow(unused_imports)]
pub use query::{Coverage, SearchPage, SearchRequest, SearchTarget, SnapshotPage};
#[allow(unused_imports)]
pub use sidebar_query::SidebarAccountSqlCounts;

pub(crate) fn serialize_gm_labels(labels: &[String]) -> String {
    if labels.is_empty() {
        return String::new();
    }
    let mut normalized = Vec::with_capacity(labels.len());
    for raw in labels {
        let norm = imap::normalize_gmail_label(raw);
        if !norm.is_empty() && !normalized.contains(&norm) {
            normalized.push(norm);
        }
    }
    if normalized.is_empty() {
        String::new()
    } else {
        serde_json::to_string(&normalized).unwrap_or_default()
    }
}

pub(crate) fn sync_starred_label(labels: &mut Vec<String>, flagged: bool) {
    for item in labels.iter_mut() {
        *item = imap::normalize_gmail_label(item);
    }
    if flagged {
        if !labels.iter().any(|l| l == "\\Starred") {
            labels.push("\\Starred".into());
        }
    } else {
        labels.retain(|l| l != "\\Starred");
    }
}

/// 本地索引表。和通讯录共用 local.db，但用自己的表、不改 PRAGMA user_version。
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS mail_index (
    account_id TEXT NOT NULL,
    folder TEXT NOT NULL,
    uid INTEGER NOT NULL,
    uid_validity INTEGER NOT NULL DEFAULT 0,
    date INTEGER NOT NULL DEFAULT 0,
    summary TEXT NOT NULL,
    haystack TEXT NOT NULL DEFAULT '',
    has_body INTEGER NOT NULL DEFAULT 0,
    -- 1 = 这份摘要是用会修邮件头编码的解析器建的；0 = 旧版本建的、可能带着乱码，
    -- 索引时按 U+FFFD 找出来重新取一次
    encoding_fixed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, folder, uid)
);
CREATE TABLE IF NOT EXISTS mail_index_meta (
    account_id TEXT NOT NULL,
    folder TEXT NOT NULL,
    uid_validity INTEGER NOT NULL DEFAULT 0,
    complete INTEGER NOT NULL DEFAULT 0,
    indexed INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    body_indexed INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, folder)
);
"#;

/// 摘要阶段每批多少封：只取必要邮件头字段，适当放大批次减少串行 RTT。
const BATCH_HEADERS: usize = 120;
/// 正文阶段每批多少封：每封开头 16KB，服务器每封约 0.7 秒。
const BATCH_BODIES: usize = 20;
/// 一次搜索最多返回多少封，避免关键词太宽时把界面卡住。
const SEARCH_LIMIT: usize = 2000;
/// 共享 `local.db` 的 WAL 文件大小上限（8 MB），PASSIVE 自动检查点在重置时会截断回此上限。
pub(crate) const WAL_JOURNAL_SIZE_LIMIT: i64 = 8_388_608;
/// WAL 独立只读连接的 SQLite 页缓存上限（16 MB），避免与写连接 32 MB 缓存重复占满 RSS。
pub(crate) const READ_CONN_CACHE_SIZE: i64 = -16_000;

/// 建索引的进度，会随 `searchIndex` 事件推给界面，也作为 search_messages 的返回值。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub running: bool,
    pub complete: bool,
    /// 已完成摘要索引的数量（主题/发件人/收件人可用）
    pub indexed: u32,
    pub total: u32,
    /// 已补正文开头的数量（正文关键词可用）
    pub body_indexed: u32,
    pub body_total: u32,
    pub error: Option<String>,
}

#[derive(Default)]
struct SidebarAccountRevs {
    next_rev: u64,
    by_storage: HashMap<String, u64>,
    removed_by_account: HashMap<String, u64>,
}

pub struct SearchIndex {
    conn: Mutex<Connection>,
    /// WAL 模式下独立的只读连接：UI 搜索、分页、侧栏计数与后台写事务零锁竞争并发执行。
    read_conn: Option<Mutex<Connection>>,
    // Structural generation (folder invalidation, UID removal, UIDVALIDITY replacement).
    // Never bumped by flag-only mutations so reading/starring mail never aborts indexing.
    revisions: Mutex<HashMap<(String, String), u64>>,
    // Flag mutation generation (seen / flagged confirmations vs delayed server flag reads).
    flags_revisions: Mutex<HashMap<(String, String), u64>>,
    // An online page can be actionable before its first summary reaches the index.
    unindexed_flags: Mutex<HashMap<(String, String, u32, u32), flag_query::PendingFlags>>,
    // Per-storage-namespace revision bumped after committed DB mutations affecting sidebar counts.
    // Leaf lock: NEVER hold while acquiring flags_revisions / revisions / conn / read_conn.
    sidebar_account_revs: Mutex<SidebarAccountRevs>,
    // In-memory freshness check timestamp for no-op STATUS checks, avoiding SQLite WAL writes.
    // Key: (storage_account, folder) -> (uid_validity, Instant). Leaf lock.
    meta_checked_at: Mutex<HashMap<(String, String), (u32, Instant)>>,
}

#[derive(Debug)]
struct StaleIndexPass;
impl fmt::Display for StaleIndexPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("文件夹已变化，重新核对索引")
    }
}
impl std::error::Error for StaleIndexPass {}

struct FolderPass<'a> {
    index: &'a SearchIndex,
    key: (String, String),
    revision: u64,
    flags_revision: u64,
}
impl FolderPass<'_> {
    fn ensure_current(&self) -> Result<()> {
        let revisions = self.index.revisions.lock().unwrap();
        if revisions.get(&self.key).copied().unwrap_or(0) != self.revision {
            return Err(StaleIndexPass.into());
        }
        Ok(())
    }

    // Keep the structural revision check and each database mutation atomic against invalidation.
    // Always follow lock order: flags_revisions -> revisions -> conn -> unindexed_flags.
    fn write<T>(&self, action: impl FnOnce(&SearchIndex) -> Result<T>) -> Result<T> {
        let revisions = self.index.revisions.lock().unwrap();
        if revisions.get(&self.key).copied().unwrap_or(0) != self.revision {
            return Err(StaleIndexPass.into());
        }
        action(self.index)
    }

    // Apply a background server FLAGS snapshot only if no local flag confirmation happened
    // since this pass began; discard stale flag snapshots without aborting the index pass.
    #[cfg(test)]
    fn write_flags(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        flags: &[(u32, bool, bool)],
    ) -> Result<bool> {
        let states: Vec<imap::FlagState> = flags
            .iter()
            .map(|&(uid, seen, flagged)| imap::FlagState {
                uid,
                seen,
                flagged,
                gm_msgid: None,
                gm_labels: None,
            })
            .collect();
        self.write_flag_states(account_id, folder, uid_validity, &states)
    }

    fn write_flag_states(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        flags: &[imap::FlagState],
    ) -> Result<bool> {
        self.ensure_current()?;
        if uid_validity > 0 {
            Ok(self
                .index
                .update_flag_states_if_current(
                    account_id,
                    folder,
                    uid_validity,
                    self.flags_revision,
                    flags,
                )?
                .0)
        } else {
            let current_flag_rev = self.index.flags_revision(account_id, folder);
            if current_flag_rev != self.flags_revision {
                return Ok(false);
            }
            let plain: Vec<(u32, bool, bool)> =
                flags.iter().map(|f| (f.uid, f.seen, f.flagged)).collect();
            self.write(|index| index.update_flags(account_id, folder, &plain))?;
            Ok(true)
        }
    }
}

impl SearchIndex {
    /// 打开（或创建）本地索引库。与通讯录共用一个 local.db。
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("打开本地数据库 {} 失败", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL").ok();
        conn.pragma_update(None, "journal_size_limit", WAL_JOURNAL_SIZE_LIMIT)
            .ok();
        conn.pragma_update(None, "temp_store", "MEMORY").ok();
        conn.pragma_update(None, "cache_size", -32000).ok();
        conn.pragma_update(None, "mmap_size", 134_217_728i64).ok();
        let wal_path = {
            let mut os = path.as_os_str().to_os_string();
            os.push("-wal");
            std::path::PathBuf::from(os)
        };
        let wal_oversized_before = std::fs::metadata(&wal_path)
            .map(|m| m.len() > WAL_JOURNAL_SIZE_LIMIT as u64)
            .unwrap_or(false);
        conn.execute_batch(SCHEMA).context("创建搜索索引表失败")?;
        let _ = conn.execute("DROP INDEX IF EXISTS mail_index_folder", []);
        let fts_rebuilt = query::init(&conn)?;
        let wal_active = conn
            .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
            .is_ok_and(|mode| mode.eq_ignore_ascii_case("wal"));
        if wal_active {
            let wal_oversized_after = std::fs::metadata(&wal_path)
                .map(|m| m.len() > WAL_JOURNAL_SIZE_LIMIT as u64)
                .unwrap_or(false);
            if fts_rebuilt || wal_oversized_before || wal_oversized_after {
                let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                });
            }
        }
        let read_conn = if wal_active {
            Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .ok()
            .map(|rc| {
                let _ = rc.busy_timeout(Duration::from_secs(5));
                let _ = rc.pragma_update(None, "temp_store", "MEMORY");
                let _ = rc.pragma_update(None, "cache_size", READ_CONN_CACHE_SIZE);
                let _ = rc.pragma_update(None, "mmap_size", 134_217_728i64);
                let _ = rc.pragma_update(None, "query_only", true);
                Mutex::new(rc)
            })
        } else {
            None
        };
        Ok(Self {
            conn: Mutex::new(conn),
            read_conn,
            revisions: Mutex::default(),
            flags_revisions: Mutex::default(),
            unindexed_flags: Mutex::default(),
            sidebar_account_revs: Mutex::default(),
            meta_checked_at: Mutex::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        let _ = query::init(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            read_conn: None,
            revisions: Mutex::default(),
            flags_revisions: Mutex::default(),
            unindexed_flags: Mutex::default(),
            sidebar_account_revs: Mutex::default(),
            meta_checked_at: Mutex::default(),
        })
    }

    /// 应用退出前尝试回收 WAL，避免残留大体积 `-wal` 文件；仅短暂等待，永不阻塞退出。
    pub fn checkpoint_on_exit(&self) {
        let _read_guard = match &self.read_conn {
            Some(rc) => match rc.lock() {
                Ok(guard) => Some(guard),
                Err(_) => return,
            },
            None => None,
        };
        let Ok(conn) = self.conn.lock() else {
            return;
        };
        let _ = conn.busy_timeout(Duration::from_millis(200));
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_secs(5));
    }

    pub(crate) fn read_lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        match &self.read_conn {
            Some(rc) => rc.lock().unwrap(),
            None => self.lock(),
        }
    }

    #[cfg(test)]
    pub(crate) fn structure_revision(&self, account: &str, folder: &str) -> u64 {
        self.revisions
            .lock()
            .unwrap()
            .get(&(account.into(), folder.into()))
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn sidebar_account_revision(&self, account: &str, epoch: u64) -> u64 {
        let key = crate::mail_ref::namespace(account, epoch);
        let revs = self.sidebar_account_revs.lock().unwrap();
        let storage_rev = revs.by_storage.get(&key).copied().unwrap_or(0);
        let removed_rev = revs.removed_by_account.get(account).copied().unwrap_or(0);
        storage_rev.max(removed_rev)
    }

    #[cfg(test)]
    pub(crate) fn sidebar_storage_revision(&self, storage: &str) -> u64 {
        let (account, _) = parse_storage_namespace(storage);
        let revs = self.sidebar_account_revs.lock().unwrap();
        let storage_rev = revs.by_storage.get(storage).copied().unwrap_or(0);
        let removed_rev = revs.removed_by_account.get(account).copied().unwrap_or(0);
        storage_rev.max(removed_rev)
    }

    pub(super) fn bump_sidebar_account_rev(&self, storage: &str) {
        let mut revs = self.sidebar_account_revs.lock().unwrap();
        revs.next_rev = revs.next_rev.wrapping_add(1);
        let next = revs.next_rev;
        revs.by_storage.insert(storage.to_owned(), next);
    }

    pub(super) fn clear_meta_checked_at(&self, storage: &str, folder: &str) {
        self.meta_checked_at
            .lock()
            .unwrap()
            .remove(&(storage.to_owned(), folder.to_owned()));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap()
    }

    /// A move or explicit refresh makes the previous UID enumeration untrustworthy.
    /// Preserve cached mail for offline reading, but never serve it as a complete list.
    pub fn invalidate_folder(&self, account_id: &str, folder: &str) -> Result<()> {
        {
            let mut revisions = self.revisions.lock().unwrap();
            *revisions
                .entry((account_id.to_owned(), folder.to_owned()))
                .or_default() += 1;
            let conn = self.lock();
            conn.execute(
                "UPDATE mail_index_meta SET complete=0,total=0,highest_modseq=0 WHERE account_id=?1 AND folder=?2",
                params![account_id, folder],
            )?;
            conn.execute(
                "DELETE FROM mail_sidebar_status WHERE account_id=?1 AND folder=?2",
                params![account_id, folder],
            )?;
        }
        self.clear_meta_checked_at(account_id, folder);
        self.bump_sidebar_account_rev(account_id);
        Ok(())
    }

    /// A confirmed move removes an exact identity without discarding a complete source list.
    pub fn remove_confirmed(
        &self,
        account: &str,
        folder: &str,
        validity: u32,
        uid: u32,
    ) -> Result<()> {
        let removed = {
            let mut revisions = self.revisions.lock().unwrap();
            *revisions
                .entry((account.to_owned(), folder.to_owned()))
                .or_default() += 1;
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            let removed = tx.execute(
                "DELETE FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![account, folder, validity, uid],
            )?;
            // A zero total on an incomplete folder is the invalidation marker; never clear it here.
            tx.execute(
                "UPDATE mail_index_meta SET
                    complete=CASE WHEN complete=1 OR (total>0 AND indexed=total AND total=?4) THEN 1 ELSE 0 END,
                    total=MAX(0,total-?4),
                    indexed=(SELECT COUNT(*) FROM mail_index WHERE account_id=?1 AND folder=?2),
                    body_indexed=(SELECT COALESCE(SUM(has_body),0) FROM mail_index WHERE account_id=?1 AND folder=?2)
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
                params![account, folder, validity, removed],
            )?;
            tx.commit()?;
            removed
        };
        if removed > 0 {
            self.bump_sidebar_account_rev(account);
        }
        Ok(())
    }

    /// 本地库里记着的进度（没有索引过就是默认值）。
    pub fn progress(&self, account_id: &str, folder: &str) -> Result<Progress> {
        let meta = self.folder_meta(account_id, folder)?;
        let (indexed, body_indexed) = self.stats(account_id, folder)?;
        Ok(Progress {
            running: false,
            complete: meta
                .as_ref()
                .map(|(_, complete, ..)| *complete)
                .unwrap_or(false),
            indexed,
            total: meta
                .as_ref()
                .map(|(_, _, total, _)| *total)
                .unwrap_or(indexed),
            body_indexed,
            body_total: indexed,
            error: None,
        })
    }

    /// (UIDVALIDITY, 是否完整, 上次枚举到的总数, 上次记录的摘要数)
    fn folder_meta(&self, account_id: &str, folder: &str) -> Result<Option<(u32, bool, u32, u32)>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT uid_validity, complete, total, indexed FROM mail_index_meta
                 WHERE account_id = ?1 AND folder = ?2",
                params![account_id, folder],
                |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, u32>(2)?,
                        row.get::<_, u32>(3)?,
                    ))
                },
            )
            .optional()?)
    }

    /// (已索引摘要数, 已补正文数)
    fn stats(&self, account_id: &str, folder: &str) -> Result<(u32, u32)> {
        let conn = self.lock();
        Ok(conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(has_body), 0) FROM mail_index
             WHERE account_id = ?1 AND folder = ?2",
            params![account_id, folder],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub(crate) fn save_meta(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        complete: bool,
        indexed: u32,
        total: u32,
        body_indexed: u32,
    ) -> Result<()> {
        self.save_meta_with_cursors(
            account_id,
            folder,
            uid_validity,
            complete,
            indexed,
            total,
            body_indexed,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn save_meta_with_cursors(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        complete: bool,
        indexed: u32,
        total: u32,
        body_indexed: u32,
        uid_next: Option<u32>,
        highest_modseq: Option<u64>,
    ) -> Result<()> {
        let (changed, sidebar_changed) = {
            let conn = self.lock();
            let old: Option<(u32, bool, u32, u32, i64)> = conn
                .query_row(
                    "SELECT uid_validity, complete != 0, indexed, total, updated_at
                     FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                    params![account_id, folder],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let changed = conn.execute(
                "INSERT INTO mail_index_meta
                     (account_id, folder, uid_validity, complete, indexed, total, body_indexed, updated_at, uid_next, highest_modseq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(account_id, folder) DO UPDATE SET
                     uid_validity = excluded.uid_validity,
                     complete = excluded.complete,
                     indexed = excluded.indexed,
                     total = excluded.total,
                     body_indexed = excluded.body_indexed,
                     updated_at = excluded.updated_at,
                     uid_next = CASE WHEN excluded.uid_next > 0 THEN excluded.uid_next ELSE mail_index_meta.uid_next END,
                     highest_modseq = CASE WHEN excluded.highest_modseq > 0 THEN excluded.highest_modseq ELSE mail_index_meta.highest_modseq END
                     WHERE mail_index_meta.uid_validity = excluded.uid_validity",
                params![
                    account_id,
                    folder,
                    uid_validity,
                    i64::from(complete),
                    indexed,
                    total,
                    body_indexed,
                    chrono::Utc::now().timestamp_millis(),
                    uid_next.unwrap_or(0),
                    highest_modseq.unwrap_or(0),
                ],
            )?;
            let sidebar_changed = changed > 0
                && match old {
                    None => true,
                    Some((old_uv, old_complete, old_indexed, old_total, old_updated_at)) => {
                        old_uv != uid_validity
                            || old_complete != complete
                            || old_indexed != indexed
                            || old_total != total
                            || old_updated_at == 0
                    }
                };
            (changed, sidebar_changed)
        };
        if changed > 0 {
            self.clear_meta_checked_at(account_id, folder);
        }
        if sidebar_changed {
            self.bump_sidebar_account_rev(account_id);
        }
        Ok(())
    }

    /// 返回文件夹 `mail_index_meta.updated_at` 距今的时长；从未记录或时间戳为 0 时返回 `None`（视为需校验）。
    #[allow(dead_code)]
    pub fn meta_age(&self, account_id: &str, folder: &str) -> Result<Option<Duration>> {
        let row: Option<(u32, i64)> = {
            let conn = self.read_lock();
            conn.query_row(
                "SELECT uid_validity, updated_at FROM mail_index_meta WHERE account_id=?1 AND folder=?2 AND uid_validity > 0",
                params![account_id, folder],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        };
        let Some((db_uid_validity, updated_at)) = row.filter(|&(_, ts)| ts > 0) else {
            return Ok(None);
        };
        let elapsed_ms = chrono::Utc::now()
            .timestamp_millis()
            .saturating_sub(updated_at)
            .max(0) as u64;
        let mut age = Duration::from_millis(elapsed_ms);
        if let Some(&(checked_uv, checked_at)) = self
            .meta_checked_at
            .lock()
            .unwrap()
            .get(&(account_id.to_owned(), folder.to_owned()))
            && checked_uv == db_uid_validity
        {
            age = age.min(checked_at.elapsed());
        }
        Ok(Some(age))
    }

    /// 轻量刷新内存中的新鲜度计时（例如 `STATUS` 校验确认无新信/变更后），避免无变更时写入 SQLite WAL。
    #[allow(dead_code)]
    pub fn touch_meta_updated_at(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
    ) -> Result<()> {
        if uid_validity == 0 {
            return Ok(());
        }
        self.meta_checked_at.lock().unwrap().insert(
            (account_id.to_owned(), folder.to_owned()),
            (uid_validity, Instant::now()),
        );
        Ok(())
    }

    fn max_stored_uid(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
    ) -> Result<Option<u32>> {
        Ok(self.lock().query_row(
            "SELECT MAX(uid) FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
            params![account_id, folder, uid_validity],
            |r| r.get(0),
        )?)
    }

    /// 开始处理一个文件夹：UIDVALIDITY 变了就清空旧索引，并返回已有进度。
    fn begin_folder(&self, account_id: &str, folder: &str, uid_validity: u32) -> Result<Progress> {
        let mut revisions = self.revisions.lock().unwrap();
        let (progress, replaced) = self.begin_folder_locked(account_id, folder, uid_validity)?;
        if replaced {
            *revisions
                .entry((account_id.to_owned(), folder.to_owned()))
                .or_default() += 1;
        }
        Ok(progress)
    }

    fn begin_folder_locked(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
    ) -> Result<(Progress, bool)> {
        // Generation checks and replacement share one write transaction: an older worker
        // cannot clear a newer generation between separate lock acquisitions.
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let existing: Option<u32> = tx
            .query_row(
                "SELECT uid_validity FROM mail_index_meta WHERE account_id = ?1 AND folder = ?2",
                params![account_id, folder],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some_and(|stored| uid_validity > 0 && stored > uid_validity) {
            anyhow::bail!("旧文件夹索引任务已过期，请重新同步");
        }
        let replaced = uid_validity != 0 && existing.is_some_and(|stored| stored != uid_validity);
        if replaced {
            tx.execute(
                "DELETE FROM mail_index WHERE account_id = ?1 AND folder = ?2",
                params![account_id, folder],
            )?;
            tx.execute(
                "DELETE FROM mail_index_meta WHERE account_id = ?1 AND folder = ?2",
                params![account_id, folder],
            )?;
        }
        let mutated = existing.is_none() || replaced;
        if mutated {
            tx.execute("INSERT INTO mail_index_meta (account_id,folder,uid_validity,complete,indexed,total,body_indexed,updated_at) VALUES (?1,?2,?3,0,0,0,0,?4)",
                params![account_id, folder, uid_validity, chrono::Utc::now().timestamp_millis()])?;
        }
        tx.commit()?;
        drop(conn);
        if mutated {
            self.clear_meta_checked_at(account_id, folder);
            self.bump_sidebar_account_rev(account_id);
        }
        Ok((self.progress(account_id, folder)?, replaced))
    }

    /// 查询账号下所有未读或星标邮件的 `(folder_hash, uid_validity, uid) -> (seen, flagged)` 映射，
    /// 供 `BodyStore::prune_weighted` 在容量淘汰时优先保护星标与未读邮件。
    pub(crate) fn important_flags_by_folder_hash(
        &self,
        storage_account: &str,
    ) -> HashMap<(String, u32, u32), (bool, bool)> {
        let conn = self.read_lock();
        let Ok(mut stmt) = conn.prepare_cached(
            "SELECT folder, uid_validity, uid, seen, flagged \
             FROM mail_index \
             WHERE account_id = ?1 \
               AND (seen = 0 OR flagged = 1)",
        ) else {
            return HashMap::new();
        };
        let mut folder_hashes: HashMap<String, String> = HashMap::new();
        let mut out = HashMap::new();
        let Ok(rows) = stmt.query_map(params![storage_account], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, u32>(2)?,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, i64>(4)? != 0,
            ))
        }) else {
            return HashMap::new();
        };
        for row in rows.flatten() {
            let (folder, validity, uid, seen, flagged) = row;
            if validity == 0 || uid == 0 {
                continue;
            }
            let fh = folder_hashes
                .entry(folder)
                .or_insert_with_key(|f| crate::body_store::folder_hash(f))
                .clone();
            out.insert((fh, validity, uid), (seen, flagged));
        }
        out
    }

    fn stored_uids(&self, account_id: &str, folder: &str) -> Result<Vec<u32>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT uid FROM mail_index WHERE account_id = ?1 AND folder = ?2 ORDER BY uid",
        )?;
        let rows = stmt.query_map(params![account_id, folder], |row| row.get::<_, u32>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 还没补正文的 UID，从新到旧（最近的邮件先补）。
    fn uids_without_body(&self, account_id: &str, folder: &str) -> Result<Vec<u32>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT uid FROM mail_index
             WHERE account_id = ?1 AND folder = ?2 AND has_body = 0
             ORDER BY uid DESC",
        )?;
        let rows = stmt.query_map(params![account_id, folder], |row| row.get::<_, u32>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn count(&self, account_id: &str, folder: &str) -> Result<u32> {
        Ok(self.lock().query_row(
            "SELECT COUNT(*) FROM mail_index WHERE account_id = ?1 AND folder = ?2",
            params![account_id, folder],
            |row| row.get(0),
        )?)
    }

    /// 摘要是否已经覆盖整个文件夹：列表可以直接用本地索引，不必再分页。
    ///
    /// `complete` 表示连正文索引都跑完了；正文阶段之前摘要就齐了，这时
    /// （`indexed == total`）也能直接列出全部邮件，用户不用等正文索引。
    fn headers_ready(meta: Option<&(u32, bool, u32, u32)>) -> bool {
        meta.is_some_and(|(_, complete, total, indexed)| {
            *complete || (*total > 0 && indexed == total)
        })
    }

    /// 这个文件夹建索引时记下的 UIDVALIDITY；还没建过索引时为 None。
    pub fn folder_validity(&self, account_id: &str, folder: &str) -> Result<Option<u32>> {
        Ok(self
            .folder_meta(account_id, folder)?
            .map(|(validity, ..)| validity)
            .filter(|validity| *validity != 0))
    }

    /// 旧版本建索引时把邮件头里没做 RFC 2047 编码的 GBK 字节按 UTF-8 解，
    /// 发件人/主题变成 U+FFFD。这些行要重新取一次摘要（`encoding_fixed` 置 1
    /// 后就不再选出来，不会反复重拉）。
    fn uids_with_broken_encoding(&self, account_id: &str, folder: &str) -> Result<Vec<u32>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT uid FROM mail_index
             WHERE account_id = ?1 AND folder = ?2 AND encoding_fixed = 0
               AND instr(summary, ?3) > 0
             ORDER BY uid DESC",
        )?;
        let rows = stmt.query_map(params![account_id, folder, "\u{fffd}"], |row| {
            row.get::<_, u32>(0)
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Shared with list_messages: only an explicit first-page refresh invalidates
    /// coverage. Pagination and index-completion reloads must not restart indexing.
    #[allow(dead_code)]
    pub(crate) fn list_request_snapshot(
        &self,
        account: &str,
        folder: &str,
        before: Option<u32>,
        force: bool,
    ) -> Result<Option<Vec<Summary>>> {
        Ok(self
            .list_request_snapshot_with_revision(account, folder, before, force)?
            .map(|(items, _)| items))
    }

    #[allow(dead_code)]
    pub(crate) fn list_request_snapshot_with_revision(
        &self,
        account: &str,
        folder: &str,
        before: Option<u32>,
        force: bool,
    ) -> Result<Option<(Vec<Summary>, u64)>> {
        if before.is_some() {
            return Ok(None);
        }
        if force {
            self.invalidate_folder(account, folder)?;
            return Ok(None);
        }
        self.listed_with_revision(account, folder)
    }

    /// 列表用：本地索引里这个文件夹的全部摘要，按收件时间从新到旧。
    ///
    /// 索引还没覆盖整个文件夹时返回 `None`，调用方继续用服务器分页；返回
    /// `Some` 时就是整个文件夹，界面不用再「加载更早」。
    #[allow(dead_code)]
    pub fn listed(&self, account_id: &str, folder: &str) -> Result<Option<Vec<Summary>>> {
        Ok(self
            .listed_with_revision(account_id, folder)?
            .map(|(items, _)| items))
    }

    /// 同 `listed`，同时在相同锁保护下返回底层源文件夹对应的 `flags_revision`。
    /// 若该文件夹是 Gmail 标签目录且 `[Gmail]/All Mail` 已就绪，直接从 `All Mail` 按 `X-GM-LABELS` 投影
    /// （保留真实的 `All Mail` `MessageRef`）。
    pub fn listed_with_revision(
        &self,
        account_id: &str,
        folder: &str,
    ) -> Result<Option<(Vec<Summary>, u64)>> {
        // Respect lock order: flags_revisions -> revisions -> read_conn;
        // 锁内只收集原始 JSON 字符串，释放全部锁后再做 serde 反序列化，避免长时阻塞写入与其他读者。
        let (raw_gmail, raw_plain, rev) = {
            let flags_revs = self.flags_revisions.lock().unwrap();
            let _revision = self.revisions.lock().unwrap();
            let conn = self.read_lock();
            let tx = conn.unchecked_transaction()?;
            let conn: &Connection = &tx;
            let meta: Option<(u32, bool, u32, u32)> = conn
                .query_row(
                    "SELECT uid_validity, complete != 0, total, indexed
                     FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                    params![account_id, folder],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;

            if let Some((all_mail, all_uv, label)) =
                query::gmail_projection_for_folder_conn(&conn, account_id, folder)?
            {
                let rev = flags_revs
                    .get(&(account_id.to_owned(), all_mail.clone()))
                    .copied()
                    .unwrap_or(0);
                let mut stmt = conn.prepare_cached(
                    "SELECT summary, date, uid FROM mail_index
                     WHERE account_id = ?1 AND folder = ?2 AND uid_validity = ?3
                       AND gm_labels != ''
                       AND EXISTS (SELECT 1 FROM json_each(gm_labels) WHERE value = ?4)
                     ORDER BY date DESC, uid DESC",
                )?;
                let rows = stmt
                    .query_map(params![account_id, all_mail, all_uv, label], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, u32>(2)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                (Some((all_mail, all_uv, rows)), None, rev)
            } else {
                let ready = Self::headers_ready(meta.as_ref());
                if !ready {
                    return Ok(None);
                }
                let validity = meta.map(|(v, _, _, _)| v).unwrap_or(0);
                let rev = flags_revs
                    .get(&(account_id.to_owned(), folder.to_owned()))
                    .copied()
                    .unwrap_or(0);
                let rows: Vec<(String, u32)> = if validity > 0 {
                    let mut stmt = conn.prepare_cached(
                        "SELECT summary, uid_validity FROM mail_index
                         WHERE account_id = ?1 AND folder = ?2 AND uid_validity = ?3
                         ORDER BY date DESC, uid DESC",
                    )?;
                    stmt.query_map(params![account_id, folder, validity], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?
                } else {
                    let mut stmt = conn.prepare_cached(
                        "SELECT summary, uid_validity FROM mail_index
                         WHERE account_id = ?1 AND folder = ?2
                         ORDER BY date DESC, uid DESC",
                    )?;
                    stmt.query_map(params![account_id, folder], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?
                };
                (None, Some(rows), rev)
            }
        };

        if let Some((all_mail, all_uv, rows)) = raw_gmail {
            let mut items = Vec::with_capacity(rows.len());
            for (json, date, uid) in rows {
                if let Ok(mut summary) = serde_json::from_str::<Summary>(&json) {
                    query::stamp(&mut summary, account_id, all_uv);
                    summary.folder = all_mail.clone();
                    summary.uid = uid;
                    summary.date = date;
                    items.push(summary);
                }
            }
            return Ok(Some((items, rev)));
        }
        let rows = raw_plain.unwrap_or_default();
        let mut items = Vec::with_capacity(rows.len());
        for (json, validity) in rows {
            // 索引内容损坏时跳过这一封，不影响其他邮件
            if let Ok(mut summary) = serde_json::from_str::<Summary>(&json) {
                query::stamp(&mut summary, account_id, validity);
                items.push(summary);
            }
        }
        Ok(Some((items, rev)))
    }

    /// 用服务器最新的已读/星标刷新已索引的邮件。只改本地已经有的 UID。
    pub fn update_flags(
        &self,
        account_id: &str,
        folder: &str,
        flags: &[(u32, bool, bool)],
    ) -> Result<()> {
        if flags.is_empty() {
            return Ok(());
        }
        let mut sidebar_changed = false;
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        {
            let mut read = tx.prepare(
                "SELECT summary, gm_msgid FROM mail_index
                 WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
            )?;
            let mut write = tx.prepare(
                "UPDATE mail_index SET summary = ?4, seen = ?5, flagged = ?6, gm_labels = ?7
                 WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
            )?;
            for &(uid, seen, flagged) in flags {
                let stored: Option<(String, String)> = read
                    .query_row(params![account_id, folder, uid], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })
                    .optional()?;
                let Some((json, col_gm)) = stored else {
                    continue;
                };
                let Ok(mut summary) = serde_json::from_str::<Summary>(&json) else {
                    continue;
                };
                let gm_msgid = summary.gm_msgid.as_deref().unwrap_or(&col_gm).to_string();
                let before_labels = summary.gm_labels.clone();
                if !gm_msgid.is_empty() {
                    sync_starred_label(&mut summary.gm_labels, flagged);
                }
                let flagged_or_labels_changed =
                    summary.flagged != flagged || summary.gm_labels != before_labels;
                if summary.seen == seen && !flagged_or_labels_changed {
                    continue;
                }
                summary.seen = seen;
                summary.flagged = flagged;
                let labels_col = serialize_gm_labels(&summary.gm_labels);
                write.execute(params![
                    account_id,
                    folder,
                    uid,
                    serde_json::to_string(&summary)?,
                    i64::from(seen),
                    i64::from(flagged),
                    labels_col,
                ])?;
                if flagged_or_labels_changed {
                    sidebar_changed = true;
                }
            }
        }
        tx.commit()?;
        drop(conn);
        if sidebar_changed {
            self.bump_sidebar_account_rev(account_id);
        }
        Ok(())
    }

    /// 界面改了某几封的已读或星标：只更新给出的字段，其余保持不变。
    pub fn set_flags(
        &self,
        account_id: &str,
        folder: &str,
        uids: &[u32],
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<()> {
        self.set_flags_at_validity(account_id, folder, uids, seen, flagged, None)
            .map(|_| ())
    }

    fn set_flags_at_validity(
        &self,
        account_id: &str,
        folder: &str,
        uids: &[u32],
        seen: Option<bool>,
        flagged: Option<bool>,
        validity: Option<u32>,
    ) -> Result<u64> {
        Ok(self
            .set_flags_at_validity_detailed(
                account_id, folder, uids, seen, flagged, validity, false,
            )?
            .0)
    }

    /// 邮件在服务器上被删除或移走：从本地索引里去掉，列表立即不再显示。
    pub fn remove_uids(&self, account_id: &str, folder: &str, uids: &[u32]) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let removed = {
            let mut revisions = self.revisions.lock().unwrap();
            *revisions
                .entry((account_id.to_owned(), folder.to_owned()))
                .or_default() += 1;
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            let mut removed = 0;
            {
                let mut stmt = tx.prepare(
                    "DELETE FROM mail_index WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
                )?;
                for uid in uids {
                    removed += stmt.execute(params![account_id, folder, uid])?;
                }
            }
            tx.execute("UPDATE mail_index_meta SET
                complete=CASE WHEN complete=1 OR (total>0 AND indexed=total AND total=?3) THEN 1 ELSE 0 END,
                total=MAX(0,total-?3),
                indexed=(SELECT COUNT(*) FROM mail_index WHERE account_id=?1 AND folder=?2),
                body_indexed=(SELECT COALESCE(SUM(has_body),0) FROM mail_index WHERE account_id=?1 AND folder=?2),
                updated_at=?4
                WHERE account_id=?1 AND folder=?2",params![account_id,folder,removed,chrono::Utc::now().timestamp_millis()])?;
            tx.commit()?;
            removed
        };
        if removed > 0 {
            self.bump_sidebar_account_rev(account_id);
        }
        Ok(())
    }

    /// 写入（或更新）邮件摘要。
    ///
    /// 索引阶段用来补缺的邮件头；收信时也用它把新邮件、以及服务器上最新的
    /// 已读/星标状态写回本地，列表就不用等下一次索引。已经补过正文的邮件
    /// 保留原来的正文索引，不会被重新写回的摘要清掉。
    pub fn upsert_summaries(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        summaries: &[Summary],
    ) -> Result<()> {
        if summaries.is_empty() {
            return Ok(());
        }
        if self.folder_meta(account_id, folder)?.is_none() {
            self.record_snapshot(account_id, folder, uid_validity)?;
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let current: u32 = tx.query_row(
            "SELECT uid_validity FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
            params![account_id, folder],
            |r| r.get(0),
        )?;
        if current != uid_validity {
            anyhow::bail!("旧文件夹索引任务已过期，请重新同步");
        }
        let mut sidebar_changed = false;
        {
            let mut read_existing = tx.prepare_cached(
                "SELECT uid_validity, flagged != 0, gm_msgid, gm_thrid, gm_labels FROM mail_index
                 WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
            )?;
            let mut stmt = tx.prepare(
                "INSERT INTO mail_index
                     (account_id, folder, uid, uid_validity, date, summary, haystack, has_body, encoding_fixed,
                      seen, flagged, message_id, gm_msgid, gm_thrid, gm_labels)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 1, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(account_id, folder, uid) DO UPDATE SET
                     uid_validity = excluded.uid_validity,
                     date = excluded.date,
                     summary = excluded.summary,
                     haystack = CASE WHEN mail_index.has_body = 1
                         THEN mail_index.haystack ELSE excluded.haystack END,
                     has_body = mail_index.has_body,
                     encoding_fixed = 1,
                     seen = excluded.seen,
                     flagged = excluded.flagged,
                     message_id = excluded.message_id,
                     gm_msgid = CASE WHEN excluded.gm_msgid != '' THEN excluded.gm_msgid
                                     WHEN mail_index.uid_validity = excluded.uid_validity THEN mail_index.gm_msgid
                                     ELSE '' END,
                     gm_thrid = CASE WHEN excluded.gm_thrid != '' THEN excluded.gm_thrid
                                     WHEN mail_index.uid_validity = excluded.uid_validity THEN mail_index.gm_thrid
                                     ELSE '' END,
                     gm_labels = CASE WHEN excluded.gm_labels != '' OR excluded.gm_msgid != '' THEN excluded.gm_labels
                                      WHEN mail_index.uid_validity = excluded.uid_validity THEN mail_index.gm_labels
                                      ELSE '' END
                 WHERE mail_index.uid_validity != excluded.uid_validity
                    OR mail_index.date != excluded.date
                    OR mail_index.summary != excluded.summary
                    OR (mail_index.has_body != 1 AND mail_index.haystack != excluded.haystack)
                    OR mail_index.encoding_fixed != 1
                    OR mail_index.seen != excluded.seen
                    OR mail_index.flagged != excluded.flagged
                    OR mail_index.message_id != excluded.message_id
                    OR mail_index.gm_msgid != (CASE WHEN excluded.gm_msgid != '' THEN excluded.gm_msgid
                                                    WHEN mail_index.uid_validity = excluded.uid_validity THEN mail_index.gm_msgid
                                                    ELSE '' END)
                    OR mail_index.gm_thrid != (CASE WHEN excluded.gm_thrid != '' THEN excluded.gm_thrid
                                                    WHEN mail_index.uid_validity = excluded.uid_validity THEN mail_index.gm_thrid
                                                    ELSE '' END)
                    OR mail_index.gm_labels != (CASE WHEN excluded.gm_labels != '' OR excluded.gm_msgid != '' THEN excluded.gm_labels
                                                     WHEN mail_index.uid_validity = excluded.uid_validity THEN mail_index.gm_labels
                                                     ELSE '' END)",
            )?;
            for summary in summaries {
                let mut merged = summary.clone();
                let existing: Option<(u32, bool, String, String, String)> = read_existing
                    .query_row(params![account_id, folder, summary.uid], |r| {
                        Ok((
                            r.get::<_, u32>(0)?,
                            r.get::<_, bool>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    })
                    .optional()?;
                if merged.gm_msgid.as_deref().is_none_or(str::is_empty)
                    && let Some((old_uv, _, old_gm, old_thr, old_labels)) = existing.as_ref()
                    && *old_uv == uid_validity
                {
                    if !old_gm.is_empty() {
                        merged.gm_msgid = Some(old_gm.clone());
                    }
                    if merged.gm_thrid.as_deref().is_none_or(str::is_empty) && !old_thr.is_empty() {
                        merged.gm_thrid = Some(old_thr.clone());
                    }
                    if merged.gm_labels.is_empty()
                        && !old_labels.is_empty()
                        && let Ok(parsed) = serde_json::from_str::<Vec<String>>(old_labels)
                    {
                        merged.gm_labels = parsed;
                    }
                }
                if merged.gm_msgid.as_deref().is_some_and(|s| !s.is_empty()) {
                    for label in &mut merged.gm_labels {
                        *label = imap::normalize_gmail_label(label);
                    }
                }
                let gm_msgid_col = merged.gm_msgid.as_deref().unwrap_or("");
                let gm_thrid_col = merged.gm_thrid.as_deref().unwrap_or("");
                let gm_labels_col = serialize_gm_labels(&merged.gm_labels);
                let written = stmt.execute(params![
                    account_id,
                    folder,
                    merged.uid,
                    uid_validity,
                    merged.date,
                    serde_json::to_string(&merged)?,
                    haystack(&merged, ""),
                    i64::from(merged.seen),
                    i64::from(merged.flagged),
                    merged.message_id,
                    gm_msgid_col,
                    gm_thrid_col,
                    gm_labels_col,
                ])?;
                if written > 0 {
                    match existing {
                        None => sidebar_changed = true,
                        Some((old_uv, old_flagged, old_gm, _, old_labels)) => {
                            let next_gm = if !gm_msgid_col.is_empty() {
                                gm_msgid_col
                            } else if old_uv == uid_validity {
                                old_gm.as_str()
                            } else {
                                ""
                            };
                            let next_labels =
                                if !gm_labels_col.is_empty() || !gm_msgid_col.is_empty() {
                                    gm_labels_col.as_str()
                                } else if old_uv == uid_validity {
                                    old_labels.as_str()
                                } else {
                                    ""
                                };
                            if old_uv != uid_validity
                                || old_flagged != merged.flagged
                                || old_gm != next_gm
                                || old_labels != next_labels
                            {
                                sidebar_changed = true;
                            }
                        }
                    }
                }
            }
        }
        tx.commit()?;
        drop(conn);
        if sidebar_changed {
            self.bump_sidebar_account_rev(account_id);
        }
        Ok(())
    }

    /// 正文阶段：给已经建过摘要的邮件补正文开头，并更新可搜索文本。
    fn update_bodies(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        texts: &[(u32, String)],
    ) -> Result<()> {
        if texts.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        {
            let mut read = tx.prepare(
                "SELECT summary FROM mail_index
                 WHERE account_id = ?1 AND folder = ?2 AND uid = ?3 AND uid_validity = ?4",
            )?;
            let mut write = tx.prepare(
                "UPDATE mail_index SET haystack = ?4, has_body = 1, body_coverage = CASE WHEN body_coverage='full' THEN 'full' ELSE 'prefix' END
                 WHERE account_id = ?1 AND folder = ?2 AND uid = ?3 AND uid_validity = ?5 AND body_coverage != 'full'",
            )?;
            for (uid, body) in texts {
                let summary: Option<String> = read
                    .query_row(params![account_id, folder, uid, uid_validity], |row| {
                        row.get(0)
                    })
                    .optional()?;
                let Some(json) = summary else { continue };
                let Ok(summary) = serde_json::from_str::<Summary>(&json) else {
                    continue;
                };
                write.execute(params![
                    account_id,
                    folder,
                    uid,
                    haystack(&summary, body),
                    uid_validity
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 测试用：直接写一整条记录（含正文）。
    #[cfg(test)]
    fn upsert(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        rows: &[(Summary, String)],
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO mail_index
                     (account_id, folder, uid, uid_validity, date, summary, haystack, has_body,
                      seen, flagged, message_id, gm_msgid, gm_thrid, gm_labels)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT(account_id, folder, uid) DO UPDATE SET
                     uid_validity = excluded.uid_validity,
                     date = excluded.date,
                     summary = excluded.summary,
                     haystack = excluded.haystack,
                     has_body = excluded.has_body,
                     seen = excluded.seen,
                     flagged = excluded.flagged,
                     message_id = excluded.message_id,
                     gm_msgid = excluded.gm_msgid,
                     gm_thrid = excluded.gm_thrid,
                     gm_labels = excluded.gm_labels",
            )?;
            for (summary, body) in rows {
                let gm_labels_col = serialize_gm_labels(&summary.gm_labels);
                stmt.execute(params![
                    account_id,
                    folder,
                    summary.uid,
                    uid_validity,
                    summary.date,
                    serde_json::to_string(summary)?,
                    haystack(summary, body),
                    i64::from(!body.trim().is_empty()),
                    i64::from(summary.seen),
                    i64::from(summary.flagged),
                    summary.message_id,
                    summary.gm_msgid.as_deref().unwrap_or(""),
                    summary.gm_thrid.as_deref().unwrap_or(""),
                    gm_labels_col,
                ])?;
            }
        }
        tx.commit()?;
        drop(conn);
        self.bump_sidebar_account_rev(account_id);
        Ok(())
    }

    /// 在当前账号的文件夹里搜索主题、发件人、收件人和正文开头。
    pub fn search(&self, account_id: &str, folder: &str, query: &str) -> Result<Vec<Summary>> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let raw_rows: Vec<String> = {
            let conn = self.read_lock();
            if let Some(fts_expr) = query::fts5_trigram_match_expr(&needle) {
                let mut stmt = conn.prepare_cached(
                    "SELECT summary FROM mail_index
                     WHERE account_id = ?1 AND folder = ?2
                       AND mail_index.rowid IN (SELECT rowid FROM mail_index_fts WHERE mail_index_fts MATCH ?3)
                       AND instr(haystack, ?4) > 0
                     ORDER BY date DESC, uid DESC LIMIT ?5",
                )?;
                stmt.query_map(
                    params![account_id, folder, fts_expr, needle, SEARCH_LIMIT as i64],
                    |row| row.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
            } else {
                let mut stmt = conn.prepare_cached(
                    "SELECT summary FROM mail_index
                     WHERE account_id = ?1 AND folder = ?2 AND instr(haystack, ?3) > 0
                     ORDER BY date DESC, uid DESC LIMIT ?4",
                )?;
                stmt.query_map(
                    params![account_id, folder, needle, SEARCH_LIMIT as i64],
                    |row| row.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
            }
        };
        let mut out = Vec::with_capacity(raw_rows.len());
        for json in raw_rows {
            // 索引内容损坏时跳过这一封，不影响其他结果
            if let Ok(summary) = serde_json::from_str::<Summary>(&json) {
                out.push(summary);
            }
        }
        Ok(out)
    }

    /// 界面删账号时清掉该账号的索引，避免本地库越积越大。
    pub fn remove_account(&self, account_id: &str) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO removed_mail_accounts VALUES(?1)",
            [account_id],
        )?;
        let prefix = format!("{account_id}\u{1f}receive:");
        for table in [
            "mail_index",
            "mail_index_meta",
            "mail_folder_snapshot",
            "mail_sidebar_status",
            "mail_sidebar_revision",
            "mail_pending_flags",
        ] {
            tx.execute(
                &format!(
                    "DELETE FROM {table} WHERE account_id=?1 OR substr(account_id,1,length(?2))=?2"
                ),
                params![account_id, prefix],
            )?;
        }
        tx.commit()?;
        drop(conn);
        self.flags_revisions
            .lock()
            .unwrap()
            .retain(|(account, _), _| account != account_id && !account.starts_with(&prefix));
        self.revisions
            .lock()
            .unwrap()
            .retain(|(account, _), _| account != account_id && !account.starts_with(&prefix));
        self.unindexed_flags
            .lock()
            .unwrap()
            .retain(|(account, _, _, _), _| account != account_id && !account.starts_with(&prefix));
        self.meta_checked_at
            .lock()
            .unwrap()
            .retain(|(account, _), _| account != account_id && !account.starts_with(&prefix));
        {
            let mut revs = self.sidebar_account_revs.lock().unwrap();
            revs.by_storage
                .retain(|k, _| k.as_str() != account_id && !k.starts_with(&prefix));
            revs.next_rev = revs.next_rev.wrapping_add(1);
            let next = revs.next_rev;
            revs.removed_by_account.insert(account_id.to_owned(), next);
        }
        Ok(())
    }
}

/// 从两端往中间取：最新和最旧的邮件都先索引。
///
/// 用户既会搜最近的邮件，也会翻很早的旧邮件；只从新到旧会让最旧的那批
/// 排到最后，只从旧到新又会让最近的排到最后，交替取可以把两端都提前。
fn interleave_from_ends(uids: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(uids.len());
    let (mut front, mut back) = (0, uids.len());
    while front < back {
        out.push(uids[front]);
        front += 1;
        if front < back {
            back -= 1;
            out.push(uids[back]);
        }
    }
    out
}

/// 拼一个用于子串匹配的小写文本：主题、发件人、收件人、正文开头。
fn haystack(summary: &Summary, body: &str) -> String {
    let mut text = String::with_capacity(body.len() + 256);
    for part in [
        summary.subject.as_str(),
        summary.from_name.as_str(),
        summary.from_addr.as_str(),
        summary.to.as_str(),
    ] {
        text.push_str(part);
        text.push('\n');
    }
    for addr in &summary.recipients {
        text.push_str(addr);
        text.push('\n');
    }
    text.push_str(body);
    text.to_lowercase()
}

/// 一批取多少封随服务器速度调整：超时减半（最少 1 封），之后每成功一批长回四分之一。
#[derive(Clone, Copy, Debug)]
struct Batch {
    size: usize,
    max: usize,
}

impl Batch {
    fn new(max: usize) -> Self {
        Self { size: max, max }
    }
    fn shrink(&mut self) {
        self.size = (self.size / 2).max(1);
    }
    fn grow(&mut self) {
        self.size = (self.size + self.size.div_ceil(4)).min(self.max);
    }
}

/// 一次索引任务跨重连保留的状态：批次大小，以及服务器上的 UID 列表（大文件夹枚举一次就够）。
struct Run {
    headers: Batch,
    bodies: Batch,
    uids: Option<(u32, Vec<u32>)>,
    revision: Option<u64>,
    /// 上次单独取正文超时的那一封
    slow_body: Option<u32>,
    caps: Option<imap::ServerCaps>,
}

impl Run {
    fn pass<'a>(
        &mut self,
        index: &'a SearchIndex,
        account: &str,
        folder: &str,
    ) -> Result<FolderPass<'a>> {
        let key = (account.to_owned(), folder.to_owned());
        let flags_revision = index.flags_revision(account, folder);
        let revision = index
            .revisions
            .lock()
            .unwrap()
            .get(&key)
            .copied()
            .unwrap_or(0);
        if self.revision.is_some_and(|old| old != revision) {
            return Err(StaleIndexPass.into());
        }
        self.revision = Some(revision);
        Ok(FolderPass {
            index,
            key,
            revision,
            flags_revision,
        })
    }
    /// 单独取 `uid` 的正文失败后，要不要跳过它的正文：只算超时（断线不是这封邮件的问题），
    /// 而且同一封连续超时第二次才跳过，免得服务器偶尔慢一下就丢掉正文。
    fn skip_body_after(&mut self, uid: u32, error: &anyhow::Error) -> bool {
        if !error.chain().any(|c| c.is::<tokio::time::error::Elapsed>()) {
            return false;
        }
        if self.slow_body == Some(uid) {
            self.slow_body = None;
            return true;
        }
        self.slow_body = Some(uid);
        false
    }
}

impl Default for Run {
    fn default() -> Self {
        Self {
            headers: Batch::new(BATCH_HEADERS),
            bodies: Batch::new(BATCH_BODIES),
            uids: None,
            revision: None,
            slow_body: None,
            caps: None,
        }
    }
}

/// 连续这么多次重连都没有任何进展才放弃。批次从 40 减半到 1 要 6 次，留些余量。
const MAX_STALLED_ATTEMPTS: u32 = 8;

/// 增量索引一个文件夹：先补摘要（主题/发件人），再补正文开头。只用一条连接，出错就停
/// （测试用；App 里用 `index_folder_resilient`）。
///
/// 用独立连接（调用方自己登录），不占用界面操作的命令连接；`report` 每完成
/// 一批就回调一次，用来更新进度和推送 `searchIndex` 事件。中断后重开会接着
/// 已索引的部分继续，只补缺的。
#[cfg(test)]
pub async fn index_folder<T, F>(
    session: &mut Session<T>,
    index: &SearchIndex,
    account_id: &str,
    folder: &str,
    mut report: F,
) -> Result<Progress>
where
    T: AsyncRead + AsyncWrite + Unpin + fmt::Debug + Send,
    F: FnMut(&Progress),
{
    let mut no_local = |_: u32, _: u32| std::future::ready(None::<Vec<u8>>);
    index_pass(
        session,
        index,
        account_id,
        folder,
        &mut Run::default(),
        &mut no_local,
        &mut report,
    )
    .await
}

/// 后台索引整个失败（重连多次都没进展、服务器回了意外的错误）以后多久再试：
/// 1、5、15 分钟，之后每 30 分钟一次。不然要等用户下次搜索才会接着建。
pub fn retry_delay(failures: u32) -> Duration {
    const MINUTES: [u64; 4] = [1, 5, 15, 30];
    let i = (failures.max(1) as usize - 1).min(MINUTES.len() - 1);
    Duration::from_secs(MINUTES[i] * 60)
}

/// 密码或代理鉴权/配置错了重试只会触发风控或死循环，其余错误都值得过一阵再试。
pub fn worth_retrying(e: &anyhow::Error) -> bool {
    !crate::proxy::is_non_retryable_auth_or_config(e) && !format!("{e:#}").contains("登录失败")
}

/// 邮件多、服务器慢时也能建完的索引：超时或断线后缩小批次、重新登录接着建
/// （已建好的部分不重拉）；某一封的正文单独取也超时就跳过它的正文。
/// 连续多次重连都没有进展才报错；服务器拒绝命令之类的错误不重试。
#[allow(dead_code)]
pub async fn index_folder_resilient<T, C, Fut, F>(
    connect: C,
    index: &SearchIndex,
    account_id: &str,
    folder: &str,
    report: F,
) -> Result<Progress>
where
    T: AsyncRead + AsyncWrite + Unpin + fmt::Debug + Send,
    C: FnMut() -> Fut,
    Fut: Future<Output = Result<Session<T>>>,
    F: FnMut(&Progress),
{
    index_folder_resilient_with_local(
        connect,
        index,
        account_id,
        folder,
        |_, _| std::future::ready(None),
        report,
    )
    .await
}

/// 同 `index_folder_resilient`，但在拉取远程 `BODY.PEEK[]<0.16384>` 前优先查询本地原文缓存：
/// 命中本地完整 MIME 时直接做全文与附件索引，零 IMAP 请求。
pub async fn index_folder_resilient_with_local<T, C, Fut, L, LFut, F>(
    mut connect: C,
    index: &SearchIndex,
    account_id: &str,
    folder: &str,
    mut local_raw: L,
    mut report: F,
) -> Result<Progress>
where
    T: AsyncRead + AsyncWrite + Unpin + fmt::Debug + Send,
    C: FnMut() -> Fut,
    Fut: Future<Output = Result<Session<T>>>,
    L: FnMut(u32, u32) -> LFut,
    LFut: Future<Output = Option<Vec<u8>>>,
    F: FnMut(&Progress),
{
    let mut run = Run::default();
    let mut stalled = 0;
    loop {
        let before = index.stats(account_id, folder)?;
        let attempt = async {
            let mut session = connect().await?;
            let progress = index_pass(
                &mut session,
                index,
                account_id,
                folder,
                &mut run,
                &mut local_raw,
                &mut report,
            )
            .await?;
            let _ = timeout(Duration::from_millis(1500), session.logout()).await;
            Ok::<Progress, anyhow::Error>(progress)
        }
        .await;
        let error = match attempt {
            Ok(progress) => return Ok(progress),
            Err(e) if e.is::<StaleIndexPass>() => {
                run = Run::default();
                stalled = 0;
                continue;
            }
            Err(e) if crate::download_protocol::connection_problem(&e) => e,
            Err(e) => return Err(e),
        };
        stalled = if index.stats(account_id, folder)? == before {
            stalled + 1
        } else {
            0
        };
        if stalled >= MAX_STALLED_ATTEMPTS {
            return Err(error.context(format!("连续重试 {stalled} 次都没有进展")));
        }
        // 连接已不可用（超时后结果未知）：稍等再重新登录，等得越来越久
        tokio::time::sleep(Duration::from_secs(1 << stalled.min(5))).await;
    }
}

/// 阶段一：补齐缺的邮件头，再用服务器最新的已读/星标刷新一遍。
///
/// 完整索引（搜索用）和只建摘要的列表索引（`index_headers_pass`）共用这一段。
/// 列表和搜索结果都直接读本地索引，旧邮件不能一直显示成未读；标记刷新只是
/// 锦上添花：服务器慢、超时都不该让整个索引失败，下次索引或收信时会再补。
#[allow(clippy::too_many_arguments)]
async fn index_summaries<T, F>(
    session: &mut Session<T>,
    index: &SearchIndex,
    account_id: &str,
    folder: &str,
    uid_validity: u32,
    caps: imap::ServerCaps,
    pass: &FolderPass<'_>,
    run: &mut Run,
    progress: &mut Progress,
    report: &mut F,
) -> Result<bool>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
    F: FnMut(&Progress),
{
    let all = match &run.uids {
        Some((validity, uids)) if *validity == uid_validity => uids.clone(),
        _ => {
            let uids = imap::all_uids(session).await?;
            run.uids = Some((uid_validity, uids.clone()));
            uids
        }
    };
    let all_set: HashSet<u32> = all.iter().copied().collect();
    let stored_set: HashSet<u32> = index.stored_uids(account_id, folder)?.into_iter().collect();

    let stale: Vec<u32> = stored_set.difference(&all_set).copied().collect();
    if !stale.is_empty() {
        let removed = pass.write(|index| {
            let mut conn = index.lock();
            let tx = conn.transaction()?;
            let mut removed = 0usize;
            {
                let mut stmt = tx.prepare_cached(
                    "DELETE FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid=?3 AND uid_validity=?4",
                )?;
                for uid in &stale {
                    removed += stmt.execute(params![account_id, folder, uid, uid_validity])?;
                }
            }
            tx.commit()?;
            Ok(removed)
        })?;
        if removed > 0 {
            index.bump_sidebar_account_rev(account_id);
        }
    }

    // 摘要阶段：从最新和最旧两端交替，两端都能较快搜到。
    let mut missing: Vec<u32> = all_set.difference(&stored_set).copied().collect();
    // 旧解析器留下的乱码行也重新取一次（取完 encoding_fixed=1，下次不再重拉）
    let mut queued: HashSet<u32> = missing.iter().copied().collect();
    for uid in index.uids_with_broken_encoding(account_id, folder)? {
        if all_set.contains(&uid) && queued.insert(uid) {
            missing.push(uid);
        }
    }
    missing.sort_unstable_by(|a, b| b.cmp(a));
    let missing = interleave_from_ends(&missing);

    progress.total = all.len() as u32;
    progress.indexed = index.count(account_id, folder)?;
    pass.write(|index| {
        index.save_meta(
            account_id,
            folder,
            uid_validity,
            false,
            progress.indexed,
            progress.total,
            progress.body_indexed,
        )
    })?;
    report(progress);

    let mut rest = &missing[..];
    while !rest.is_empty() {
        let (chunk, after) = rest.split_at(run.headers.size.min(rest.len()));
        let mut summaries = match imap::fetch_summaries_with_caps(
            session,
            &imap::uid_set(chunk),
            account_id,
            folder,
            caps,
        )
        .await
        {
            Ok(summaries) => summaries,
            Err(e) => {
                if crate::download_protocol::connection_problem(&e) {
                    run.headers.shrink();
                }
                return Err(e);
            }
        };
        run.headers.grow();
        rest = after;
        if uid_validity > 0 {
            pass.ensure_current()?;
            let _ = index.upsert_snapshot_summaries(
                account_id,
                folder,
                uid_validity,
                Some(pass.flags_revision),
                &mut summaries,
            )?;
            pass.ensure_current()?;
        } else {
            pass.write(|index| {
                index.upsert_summaries(account_id, folder, uid_validity, &summaries)
            })?;
        }
        progress.indexed = index.count(account_id, folder)?;
        pass.write(|index| {
            index.save_meta(
                account_id,
                folder,
                uid_validity,
                false,
                progress.indexed,
                progress.total,
                progress.body_indexed,
            )
        })?;
        report(progress);
    }

    let flags_applied =
        refresh_flags(session, pass, account_id, folder, uid_validity, caps).await?;
    Ok(flags_applied)
}

fn parse_storage_namespace(storage: &str) -> (&str, u64) {
    if let Some((id, suffix)) = storage.rsplit_once('\u{1f}') {
        if let Some(epoch) = suffix
            .strip_prefix("receive:")
            .and_then(|s| s.parse::<u64>().ok())
        {
            return (id, epoch);
        }
    }
    (storage, crate::mail_ref::initial_epoch())
}

/// 用服务器上最新的已读/星标（及 Gmail `X-GM-LABELS`）刷新本地索引（失败或期间发生过本地标记确认均不中断索引）。
async fn refresh_flags<T>(
    session: &mut Session<T>,
    pass: &FolderPass<'_>,
    account_id: &str,
    folder: &str,
    uid_validity: u32,
    caps: imap::ServerCaps,
) -> Result<bool>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let old_modseq: u64 = if caps.condstore {
        pass.index
            .lock()
            .query_row(
                "SELECT highest_modseq FROM mail_index_meta WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
                params![account_id, folder, uid_validity],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0)
    } else {
        0
    };
    let (flag_caps, since) = if caps.condstore && old_modseq > 0 {
        (caps, Some(old_modseq))
    } else {
        (
            imap::ServerCaps {
                condstore: false,
                ..caps
            },
            None,
        )
    };
    if let Ok(flags) = imap::fetch_flags_with_caps(session, "1:*", flag_caps, since).await {
        return pass.write_flag_states(account_id, folder, uid_validity, &flags);
    }
    Ok(false)
}

async fn index_pass<T, L, LFut, F>(
    session: &mut Session<T>,
    index: &SearchIndex,
    account_id: &str,
    folder: &str,
    run: &mut Run,
    local_raw: &mut L,
    report: &mut F,
) -> Result<Progress>
where
    T: AsyncRead + AsyncWrite + Unpin + fmt::Debug + Send,
    L: FnMut(u32, u32) -> LFut,
    LFut: Future<Output = Option<Vec<u8>>>,
    F: FnMut(&Progress),
{
    let pass = run.pass(index, account_id, folder)?;
    let caps = match run.caps {
        Some(c) => c,
        None => {
            let detected = imap::server_caps(session).await.unwrap_or_default();
            run.caps = Some(detected);
            detected
        }
    };
    let selected = imap::select_mailbox_info(session, folder).await?;
    let uid_validity = selected.uid_validity;

    let mut progress = pass.write(|index| {
        index
            .begin_folder_locked(account_id, folder, uid_validity)
            .map(|(p, _)| p)
    })?;
    progress.running = true;
    progress.complete = false;
    progress.error = None;
    report(&progress);

    let flags_applied = index_summaries(
        session,
        index,
        account_id,
        folder,
        uid_validity,
        caps,
        &pass,
        run,
        &mut progress,
        report,
    )
    .await?;
    let next_modseq = flags_applied.then_some(selected.highest_modseq).flatten();

    // 阶段二：正文开头。优先直接复用本地已缓存完整原文（零网络往返），仅对缺失项走 IMAP。
    let pending = index.uids_without_body(account_id, folder)?;
    let (public_account, receive_epoch) = parse_storage_namespace(account_id);
    let mut remote_pending = Vec::with_capacity(pending.len());
    let mut local_hits = 0usize;
    for &uid in &pending {
        let mut indexed_locally = false;
        if let Some(raw) = local_raw(uid_validity, uid).await {
            if uid_validity > 0 && uid > 0 {
                let source = crate::mail_ref::MessageRef {
                    account_id: public_account.to_owned(),
                    receive_epoch,
                    folder: folder.to_owned(),
                    uid_validity,
                    uid,
                };
                indexed_locally = pass
                    .write(|index| index.index_full_body(&source, &raw))
                    .is_ok();
            } else if let Ok(parsed) = crate::mime::parse(&crate::mime::fix_headers(&raw)) {
                let mut text = String::new();
                for n in 0..parsed.text_body_count().max(parsed.html_body.len()) {
                    if let Some(body) = parsed.body_text(n) {
                        text.push_str(&body);
                        text.push('\n');
                    }
                }
                let batch = [(uid, text)];
                indexed_locally = pass
                    .write(|index| index.update_bodies(account_id, folder, uid_validity, &batch))
                    .is_ok();
            }
        }
        if indexed_locally {
            local_hits += 1;
            if local_hits % BATCH_BODIES == 0 {
                progress.body_indexed = index.stats(account_id, folder)?.1;
                pass.write(|index| {
                    index.save_meta_with_cursors(
                        account_id,
                        folder,
                        uid_validity,
                        false,
                        progress.indexed,
                        progress.total,
                        progress.body_indexed,
                        selected.uid_next,
                        selected.highest_modseq,
                    )
                })?;
                report(&progress);
            }
        } else {
            remote_pending.push(uid);
        }
    }
    if local_hits % BATCH_BODIES != 0 {
        progress.body_indexed = index.stats(account_id, folder)?.1;
        pass.write(|index| {
            index.save_meta_with_cursors(
                account_id,
                folder,
                uid_validity,
                false,
                progress.indexed,
                progress.total,
                progress.body_indexed,
                selected.uid_next,
                selected.highest_modseq,
            )
        })?;
        report(&progress);
    }

    let mut rest = &remote_pending[..];
    while !rest.is_empty() {
        let (chunk, after) = rest.split_at(run.bodies.size.min(rest.len()));
        let previews: Vec<Preview> =
            match imap::fetch_body_texts(session, &imap::uid_set(chunk)).await {
                Ok(previews) => previews,
                Err(e) => {
                    if crate::download_protocol::connection_problem(&e) {
                        if let [uid] = chunk {
                            // 单独取这一封也反复超时：跳过它的正文（主题、发件人照样能搜），免得卡住整个索引
                            if run.skip_body_after(*uid, &e) {
                                pass.write(|index| {
                                    index.skip_body(account_id, folder, uid_validity, *uid)
                                })?;
                            }
                        } else {
                            run.bodies.shrink();
                        }
                    }
                    return Err(e);
                }
            };
        run.bodies.grow();
        rest = after;
        let texts: Vec<(u32, String)> = previews
            .into_iter()
            .map(|Preview { uid, text }| (uid, text))
            .collect();
        pass.write(|index| index.update_bodies(account_id, folder, uid_validity, &texts))?;
        progress.body_indexed = index.stats(account_id, folder)?.1;
        pass.write(|index| {
            index.save_meta_with_cursors(
                account_id,
                folder,
                uid_validity,
                false,
                progress.indexed,
                progress.total,
                progress.body_indexed,
                selected.uid_next,
                next_modseq,
            )
        })?;
        report(&progress);
    }

    progress.running = false;
    progress.complete = true;
    progress.indexed = index.count(account_id, folder)?;
    progress.body_indexed = index.stats(account_id, folder)?.1;
    progress.body_total = progress.indexed;
    pass.write(|index| {
        index.save_meta_with_cursors(
            account_id,
            folder,
            uid_validity,
            true,
            progress.indexed,
            progress.total,
            progress.body_indexed,
            selected.uid_next,
            next_modseq,
        )
    })?;
    report(&progress);
    pass.write(|_| Ok(progress))
}

/// 只建摘要（并刷新已读/星标）、不下载正文开头的索引。
///
/// 打开一个还没索引过的文件夹时用：列表要读本地索引，只需要摘要；正文索引
/// 留给搜索时再补（每封约 0.7 秒，比摘要贵得多）。失败时和其它索引一样自动
/// 重连重试；服务器一直慢的话下次打开文件夹还会再试。
pub async fn index_headers_resilient<T, C, Fut>(
    mut connect: C,
    index: &SearchIndex,
    account_id: &str,
    folder: &str,
) -> Result<Progress>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
    C: FnMut() -> Fut,
    Fut: Future<Output = Result<Session<T>>>,
{
    let mut run = Run::default();
    let mut stalled = 0;
    loop {
        let before = index.stats(account_id, folder)?;
        let attempt = async {
            let mut session = connect().await?;
            let progress =
                index_headers_pass(&mut session, index, account_id, folder, &mut run).await?;
            let _ = timeout(Duration::from_millis(1500), session.logout()).await;
            Ok::<Progress, anyhow::Error>(progress)
        }
        .await;
        let error = match attempt {
            Ok(progress) => return Ok(progress),
            Err(e) if e.is::<StaleIndexPass>() => {
                run = Run::default();
                stalled = 0;
                continue;
            }
            Err(e) if crate::download_protocol::connection_problem(&e) => e,
            Err(e) => return Err(e),
        };
        stalled = if index.stats(account_id, folder)? == before {
            stalled + 1
        } else {
            0
        };
        if stalled >= MAX_STALLED_ATTEMPTS {
            return Err(error.context(format!("连续重试 {stalled} 次都没有进展")));
        }
        tokio::time::sleep(Duration::from_secs(1 << stalled.min(5))).await;
    }
}

async fn index_headers_pass<T>(
    session: &mut Session<T>,
    index: &SearchIndex,
    account_id: &str,
    folder: &str,
    run: &mut Run,
) -> Result<Progress>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let pass = run.pass(index, account_id, folder)?;
    let caps = match run.caps {
        Some(c) => c,
        None => {
            let detected = imap::server_caps(session).await.unwrap_or_default();
            run.caps = Some(detected);
            detected
        }
    };
    let selected = imap::select_mailbox_info(session, folder).await?;
    let uid_validity = selected.uid_validity;

    let mut progress = pass.write(|index| {
        index
            .begin_folder_locked(account_id, folder, uid_validity)
            .map(|(p, _)| p)
    })?;
    progress.running = true;
    progress.complete = false;
    progress.error = None;
    let flags_applied = index_summaries(
        session,
        index,
        account_id,
        folder,
        uid_validity,
        caps,
        &pass,
        run,
        &mut progress,
        &mut |_| {},
    )
    .await?;

    progress.running = false;
    progress.indexed = index.count(account_id, folder)?;
    progress.body_indexed = index.stats(account_id, folder)?.1;
    progress.body_total = progress.indexed;
    // 空文件夹没有正文可补，直接算完整；否则 complete 保持 false，
    // 用户搜索这个文件夹时再补正文
    let complete = progress.total == 0;
    progress.complete = complete;
    let next_modseq = flags_applied.then_some(selected.highest_modseq).flatten();
    pass.write(|index| {
        index.save_meta_with_cursors(
            account_id,
            folder,
            uid_validity,
            complete,
            progress.indexed,
            progress.total,
            progress.body_indexed,
            selected.uid_next,
            next_modseq,
        )
    })?;
    pass.write(|_| Ok(progress))
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct DeltaOutcome {
    pub validity: u32,
    pub added: usize,
    pub removed: usize,
    pub flags_updated: Vec<imap::FlagState>,
    pub propagated: Vec<PropagatedFlagUpdate>,
    pub highest_modseq: Option<u64>,
    pub uid_next: Option<u32>,
    pub full_rebuild_needed: bool,
}

/// 增量同步已建好摘要索引的文件夹（如 Gmail `[Gmail]/All Mail` 或任意非 `INBOX` 文件夹）：
/// 1. 若尚未就绪或 `UIDVALIDITY` 改变，返回 `full_rebuild_needed = true` 交由完整索引重建；
/// 2. 通过 `UID SEARCH UID {max+1}:* UNDELETED` 拉取新到达邮件摘要；
/// 3. 若远端 `EXISTS` 与本地条数不一致，对比 `all_uids` 清理已移走/删除的旧 UID；
/// 4. 支持 `CONDSTORE` 时用 `CHANGEDSINCE` 仅拉取发生变动的标记与 `X-GM-LABELS`，否则对近期窗口同步标记。
#[allow(dead_code)]
pub async fn sync_folder_delta<T>(
    session: &mut Session<T>,
    index: &SearchIndex,
    storage: &str,
    folder: &str,
    caps: imap::ServerCaps,
) -> Result<DeltaOutcome>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let selected = imap::select_mailbox_info(session, folder).await?;
    let validity = selected.uid_validity;
    if validity == 0 {
        return Ok(DeltaOutcome {
            full_rebuild_needed: true,
            ..Default::default()
        });
    }

    let meta: Option<(u32, bool, u32, u32, u32, u64)> = index
        .lock()
        .query_row(
            "SELECT uid_validity, complete!=0, total, indexed, uid_next, highest_modseq
             FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
            params![storage, folder],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((old_validity, complete, total, recorded_indexed, old_uid_next, old_modseq)) = meta
    else {
        return Ok(DeltaOutcome {
            validity,
            highest_modseq: selected.highest_modseq,
            uid_next: selected.uid_next,
            full_rebuild_needed: true,
            ..Default::default()
        });
    };
    let actual_before = index.count(storage, folder)?;
    let headers_ready =
        complete || (total > 0 && recorded_indexed == total && actual_before == total);
    if old_validity != validity || !headers_ready {
        return Ok(DeltaOutcome {
            validity,
            highest_modseq: selected.highest_modseq,
            uid_next: selected.uid_next,
            full_rebuild_needed: true,
            ..Default::default()
        });
    }

    let mut added = 0usize;
    let max_uid = index
        .max_stored_uid(storage, folder, validity)?
        .unwrap_or(0);
    let may_have_new = selected
        .uid_next
        .is_none_or(|n| n > max_uid.saturating_add(1))
        || old_uid_next == 0
        || selected.exists.is_some_and(|ex| ex > actual_before);
    if may_have_new {
        let mut new_uids = imap::new_uids_after(session, max_uid).await?;
        new_uids.sort_unstable_by(|a, b| b.cmp(a));
        for chunk in new_uids.chunks(BATCH_HEADERS) {
            let rev = index.flags_revision(storage, folder);
            let mut summaries = imap::fetch_summaries_with_caps(
                session,
                &imap::uid_set(chunk),
                storage,
                folder,
                caps,
            )
            .await?;
            if !summaries.is_empty() {
                let _ = index.upsert_snapshot_summaries(
                    storage,
                    folder,
                    validity,
                    Some(rev),
                    &mut summaries,
                )?;
                added += summaries.len();
            }
        }
    }

    let mut removed = 0usize;
    let after_add_count = index.count(storage, folder)?;
    if selected.exists.is_some_and(|ex| ex != after_add_count) {
        let remote_uids = imap::all_uids(session).await?;
        let remote_set: HashSet<u32> = remote_uids.iter().copied().collect();
        let stored_uids = index.stored_uids(storage, folder)?;
        let stored_set: HashSet<u32> = stored_uids.iter().copied().collect();

        let gone: Vec<u32> = stored_uids
            .into_iter()
            .filter(|u| !remote_set.contains(u))
            .collect();
        if !gone.is_empty() {
            index.remove_uids(storage, folder, &gone)?;
            removed += gone.len();
        }

        let mut backfilled_older: Vec<u32> = remote_uids
            .into_iter()
            .filter(|u| !stored_set.contains(u))
            .collect();
        if !backfilled_older.is_empty() {
            backfilled_older.sort_unstable_by(|a, b| b.cmp(a));
            for chunk in backfilled_older.chunks(BATCH_HEADERS) {
                let rev = index.flags_revision(storage, folder);
                let mut summaries = imap::fetch_summaries_with_caps(
                    session,
                    &imap::uid_set(chunk),
                    storage,
                    folder,
                    caps,
                )
                .await?;
                if !summaries.is_empty() {
                    let _ = index.upsert_snapshot_summaries(
                        storage,
                        folder,
                        validity,
                        Some(rev),
                        &mut summaries,
                    )?;
                    added += summaries.len();
                }
            }
        }
    }

    let flag_rev = index.flags_revision(storage, folder);
    let current_count = index.count(storage, folder)?;
    let fetched_flags = if current_count == 0 {
        Vec::new()
    } else if caps.condstore && old_modseq > 0 {
        if selected.highest_modseq.is_some_and(|ms| ms <= old_modseq) {
            Vec::new()
        } else {
            imap::fetch_flags_with_caps(session, "1:*", caps, Some(old_modseq)).await?
        }
    } else if current_count <= 1000 {
        let plain_caps = imap::ServerCaps {
            condstore: false,
            ..caps
        };
        imap::fetch_flags_with_caps(session, "1:*", plain_caps, None).await?
    } else {
        let mut recent = index.stored_uids(storage, folder)?;
        let keep_from = recent.len().saturating_sub(200);
        let tail = recent.split_off(keep_from);
        let plain_caps = imap::ServerCaps {
            condstore: false,
            ..caps
        };
        imap::fetch_flags_with_caps(session, &imap::uid_set(&tail), plain_caps, None).await?
    };

    let mut flags_updated = Vec::new();
    let mut propagated = Vec::new();
    if !fetched_flags.is_empty() {
        let (applied, updates) = index.update_flag_states_if_current(
            storage,
            folder,
            validity,
            flag_rev,
            &fetched_flags,
        )?;
        if applied {
            flags_updated = fetched_flags;
            propagated = updates;
        }
    }

    let final_indexed = index.count(storage, folder)?;
    let (_, body_indexed) = index.stats(storage, folder)?;
    let final_complete = (complete && added == 0) || final_indexed == 0;
    index.save_meta_with_cursors(
        storage,
        folder,
        validity,
        final_complete,
        final_indexed,
        final_indexed,
        body_indexed,
        selected.uid_next,
        selected.highest_modseq,
    )?;

    Ok(DeltaOutcome {
        validity,
        added,
        removed,
        flags_updated,
        propagated,
        highest_modseq: selected.highest_modseq,
        uid_next: selected.uid_next,
        full_rebuild_needed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(uid: u32, subject: &str, from_name: &str, from_addr: &str, to: &str) -> Summary {
        Summary {
            account_id: "acct".into(),
            receive_epoch: 1,
            uid_validity: 0,
            folder: "INBOX".into(),
            uid,
            from_name: from_name.into(),
            from_addr: from_addr.into(),
            to: to.into(),
            subject: subject.into(),
            date: 1_700_000_000_000 + i64::from(uid),
            seen: false,
            flagged: false,
            attachment: false,
            recipients: vec![to.to_lowercase()],
            message_id: format!("<{uid}@example.com>"),
            in_reply_to: String::new(),
            references: Vec::new(),
            ..Default::default()
        }
    }

    fn row(uid: u32, subject: &str, body: &str) -> (Summary, String) {
        (
            summary(uid, subject, "张三", "zhang@example.com", "me@example.com"),
            body.into(),
        )
    }

    #[test]
    fn invalidation_rejects_empty_and_nonempty_complete_lists_without_losing_cached_rows() {
        let index = SearchIndex::in_memory().unwrap();
        index.begin_folder("acct", "Trash", 9).unwrap();
        index.save_meta("acct", "Trash", 9, true, 0, 0, 0).unwrap();
        index
            .upsert("acct", "INBOX", 7, &[row(1, "retained", "offline body")])
            .unwrap();
        index.save_meta("acct", "INBOX", 7, false, 1, 1, 1).unwrap();
        assert!(index.listed("acct", "Trash").unwrap().is_some());
        assert!(index.listed("acct", "INBOX").unwrap().is_some());
        for folder in ["Trash", "INBOX"] {
            index.invalidate_folder("acct", folder).unwrap();
            assert!(
                index.listed("acct", folder).unwrap().is_none(),
                "{folder} must be re-enumerated"
            );
            let p = index.progress("acct", folder).unwrap();
            assert!(!p.complete);
            assert_eq!(p.total, 0);
        }
        assert_eq!(
            index.search("acct", "INBOX", "offline body").unwrap().len(),
            1
        );
    }

    #[test]
    fn invalidation_survives_restart_and_does_not_invalidate_other_folders() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.db");
        let index = SearchIndex::open(&path).unwrap();
        for folder in ["Trash", "Archive"] {
            index.begin_folder("acct", folder, 9).unwrap();
            index.save_meta("acct", folder, 9, true, 0, 0, 0).unwrap();
        }
        index
            .upsert("acct", "INBOX", 7, &[row(1, "retained", "offline body")])
            .unwrap();
        index.save_meta("acct", "INBOX", 7, true, 1, 1, 1).unwrap();
        index.invalidate_folder("acct", "INBOX").unwrap();
        index.invalidate_folder("acct", "Trash").unwrap();
        drop(index);
        let index = SearchIndex::open(&path).unwrap();
        assert!(index.listed("acct", "Trash").unwrap().is_none());
        assert!(index.listed("acct", "Archive").unwrap().is_some());
        assert!(index.listed("acct", "INBOX").unwrap().is_none());
        assert_eq!(
            index.search("acct", "INBOX", "offline body").unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn explicit_first_page_refresh_recovers_an_old_complete_empty_snapshot() {
        let index = SearchIndex::in_memory().unwrap();
        index.begin_folder("acct", "Trash", 9).unwrap();
        index.save_meta("acct", "Trash", 9, true, 0, 0, 0).unwrap();
        let server = crate::test_imap::state("IMAP4rev1 UIDPLUS", &[("Trash", 9)]);
        server.lock().unwrap().mailbox("Trash").next_uid = 42;
        server
            .lock()
            .unwrap()
            .add("Trash", "Subject: moved already\r\n\r\nbody", &[]);
        assert!(
            index
                .list_request_snapshot("acct", "Trash", None, false)
                .unwrap()
                .unwrap()
                .is_empty()
        );
        assert!(
            index
                .list_request_snapshot("acct", "Trash", Some(50), true)
                .unwrap()
                .is_none()
        );
        assert!(
            index.progress("acct", "Trash").unwrap().complete,
            "pagination must not invalidate coverage"
        );
        assert!(
            index
                .list_request_snapshot("acct", "Trash", None, true)
                .unwrap()
                .is_none(),
            "force must bypass old complete cache"
        );
        assert!(!index.progress("acct", "Trash").unwrap().complete);
        // The command's None branch can now fetch the actual server UID, not a guessed source UID.
        let mut session = crate::test_imap::session(server.clone()).await;
        session.select("Trash").await.unwrap();
        let (uids, _) = imap::page_uids_matching_limited(&mut session, "", None, 40)
            .await
            .unwrap();
        let items = imap::fetch_summaries(&mut session, &imap::uid_set(&uids), "acct", "Trash")
            .await
            .unwrap();
        assert_eq!(items.iter().map(|m| m.uid).collect::<Vec<_>>(), [42]);
        index_headers_resilient(
            || {
                let server = server.clone();
                async move { Ok(crate::test_imap::session(server).await) }
            },
            &index,
            "acct",
            "Trash",
        )
        .await
        .unwrap();
        assert_eq!(
            index
                .list_request_snapshot("acct", "Trash", None, false)
                .unwrap()
                .unwrap()[0]
                .uid,
            42
        );
    }

    #[test]
    fn confirmed_source_removal_preserves_ready_counts_and_invalidated_coverage() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert(
                "acct",
                "INBOX",
                7,
                &[row(1, "one", "body"), row(2, "two", "body")],
            )
            .unwrap();
        index.save_meta("acct", "INBOX", 7, false, 2, 2, 2).unwrap();
        index.remove_confirmed("acct", "INBOX", 7, 1).unwrap();
        assert_eq!(index.listed("acct", "INBOX").unwrap().unwrap().len(), 1);
        assert_eq!(index.progress("acct", "INBOX").unwrap().total, 1);
        assert_eq!(index.progress("acct", "INBOX").unwrap().body_indexed, 1);
        // Replaying cache cleanup must not deduct another row; stale identities cannot delete new mail.
        index.remove_confirmed("acct", "INBOX", 7, 1).unwrap();
        index.remove_confirmed("acct", "INBOX", 6, 2).unwrap();
        assert_eq!(index.progress("acct", "INBOX").unwrap().total, 1);
        index.invalidate_folder("acct", "INBOX").unwrap();
        index.remove_confirmed("acct", "INBOX", 7, 2).unwrap();
        assert!(index.listed("acct", "INBOX").unwrap().is_none());
        assert!(!index.progress("acct", "INBOX").unwrap().complete);
    }

    #[test]
    fn search_matches_subject_sender_recipient_and_body() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert(
                "acct",
                "INBOX",
                1,
                &[
                    row(1, "2025年报价单", "请查收正文里的合同编号 A-123"),
                    row(2, "Weekly Report", "build passed"),
                ],
            )
            .unwrap();
        let uid = |result: Vec<Summary>| result.into_iter().map(|m| m.uid).collect::<Vec<_>>();

        assert_eq!(uid(index.search("acct", "INBOX", "报价单").unwrap()), [1]);
        assert_eq!(uid(index.search("acct", "INBOX", "合同编号").unwrap()), [1]);
        let mut by_name = uid(index.search("acct", "INBOX", "张三").unwrap());
        by_name.sort_unstable();
        assert_eq!(by_name, [1, 2]);
        // ASCII 不区分大小写；收件人也能搜到
        assert_eq!(uid(index.search("acct", "INBOX", "WEEKLY").unwrap()), [2]);
        let mut by_recipient = uid(index.search("acct", "INBOX", "ME@EXAMPLE").unwrap());
        by_recipient.sort_unstable();
        assert_eq!(by_recipient, [1, 2]);
        assert!(
            index
                .search("acct", "INBOX", "不存在的词")
                .unwrap()
                .is_empty()
        );
        // 不同文件夹 / 不同账号不串结果
        assert!(index.search("acct", "Sent", "报价单").unwrap().is_empty());
        assert!(index.search("other", "INBOX", "报价单").unwrap().is_empty());
    }

    #[test]
    fn failed_indexing_is_retried_later_with_growing_waits() {
        let minutes = |n| retry_delay(n).as_secs() / 60;
        assert_eq!([1, 2, 3, 4, 10].map(minutes), [1, 5, 15, 30, 30]);
        assert!(worth_retrying(&anyhow::anyhow!(
            "连续重试 8 次都没有进展: 拉取正文超时"
        )));
        let auth = anyhow::Error::from(crate::imap::AuthFailed("NO".into()));
        assert!(!worth_retrying(&auth), "{auth:#}");
        let proxy_auth = anyhow::Error::from(crate::proxy::ProxyError::AuthFailed("407".into()));
        assert!(!worth_retrying(&proxy_auth), "{proxy_auth:#}");
        let proxy_cfg = anyhow::Error::from(crate::proxy::ProxyError::Config("bad port".into()));
        assert!(!worth_retrying(&proxy_cfg), "{proxy_cfg:#}");
    }

    #[test]
    fn index_order_takes_both_newest_and_oldest_first() {
        assert_eq!(interleave_from_ends(&[9, 8, 7, 6, 5]), [9, 5, 8, 6, 7]);
        assert_eq!(interleave_from_ends(&[3, 2, 1]), [3, 1, 2]);
        assert_eq!(interleave_from_ends(&[1]), [1]);
        assert!(interleave_from_ends(&[]).is_empty());
    }

    #[test]
    fn uid_validity_change_clears_folder() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert("acct", "INBOX", 1, &[row(1, "报价单", "正文")])
            .unwrap();
        index.save_meta("acct", "INBOX", 1, true, 1, 1, 1).unwrap();
        assert_eq!(index.progress("acct", "INBOX").unwrap().indexed, 1);

        let progress = index.begin_folder("acct", "INBOX", 2).unwrap();
        assert!(!progress.complete);
        assert_eq!(progress.indexed, 0);
        assert!(index.search("acct", "INBOX", "报价单").unwrap().is_empty());
    }

    fn utf8_mail(subject_b64: &str, body_b64: &str) -> String {
        format!(
            "From: =?UTF-8?B?5byg5LiJ?= <zhang@example.com>\r\n\
             To: me@example.com\r\n\
             Subject: =?UTF-8?B?{subject_b64}?=\r\n\
             Date: Mon, 20 Oct 2025 10:00:00 +0800\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=UTF-8\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n\
             {body_b64}\r\n"
        )
    }

    fn gbk_mail() -> String {
        // 主题"报价单"、正文"发票已开好，请查收"都用 GBK 编码，验证解码后才建索引
        "From: =?GBK?B?sai827Wl?= <billing@example.com>\r\n\
         To: me@example.com\r\n\
         Subject: =?GBK?B?sai827Wl?=\r\n\
         Date: Tue, 21 Oct 2025 10:00:00 +0800\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=GBK\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\r\n\
         =B7=A2=C6=B1=D2=D1=BF=AA=BA=C3=A3=AC=C7=EB=B2=E9=CA=D5\r\n"
            .to_string()
    }

    /// 真正下载邮件内容（摘要或正文）的 FETCH 次数；只刷新已读/星标的
    /// `UID FETCH … (UID FLAGS)` 不算，它不重新下载邮件。
    fn fetch_count(server: &crate::test_imap::Shared) -> usize {
        server
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|command| {
                command.starts_with("UID FETCH")
                    && !(command.contains("FLAGS") && !command.contains("BODY"))
            })
            .count()
    }

    async fn index_test_folder(server: &crate::test_imap::Shared, index: &SearchIndex) -> Progress {
        let mut session = crate::test_imap::session(server.clone()).await;
        index_folder(&mut session, index, "acct", "INBOX", |_| {})
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn index_folder_decodes_headers_and_bodies_and_is_incremental() {
        let server = crate::test_imap::state("", &[("INBOX", 1)]);
        server.lock().unwrap().add(
            "INBOX",
            &utf8_mail(
                "MjAyNeW5tOaKpeS7t+WNlQ==",
                "6K+35p+l5pS26ZmE5Lu26YeM55qE5ZCI5ZCM77yM57yW5Y+3IEEtMTIz44CC",
            ),
            &[],
        );
        server.lock().unwrap().add("INBOX", &gbk_mail(), &[]);

        let index = SearchIndex::in_memory().unwrap();
        let progress = index_test_folder(&server, &index).await;
        assert!(progress.complete);
        assert_eq!(progress.indexed, 2);
        assert_eq!(progress.total, 2);
        assert_eq!(progress.body_indexed, 2);
        assert_eq!(progress.body_total, 2);

        // base64 主题、GBK 主题、GBK QP 正文都解码后进了索引
        let subjects: Vec<String> = index
            .search("acct", "INBOX", "报价单")
            .unwrap()
            .into_iter()
            .map(|m| m.subject)
            .collect();
        assert_eq!(subjects.len(), 2);
        assert!(subjects.iter().any(|s| s.contains("2025年报价单")));
        assert!(subjects.iter().any(|s| s == "报价单"));
        assert_eq!(index.search("acct", "INBOX", "合同").unwrap().len(), 1);
        assert_eq!(
            index.search("acct", "INBOX", "发票已开好").unwrap().len(),
            1
        );
        assert_eq!(index.search("acct", "INBOX", "张三").unwrap().len(), 1);

        // 再跑一次：没有新邮件就不该再 FETCH
        let before = fetch_count(&server);
        let progress = index_test_folder(&server, &index).await;
        assert!(progress.complete);
        assert_eq!(progress.indexed, 2);
        assert_eq!(progress.body_indexed, 2);
        assert_eq!(fetch_count(&server), before, "增量索引不应重拉已索引邮件");
        assert_eq!(index.search("acct", "INBOX", "报价单").unwrap().len(), 2);

        // 新到一封：只补这一封的摘要和正文
        server
            .lock()
            .unwrap()
            .add("INBOX", &utf8_mail("5paw5Lq66YKu5Lu2", "5L2g5aW9"), &[]);
        let progress = index_test_folder(&server, &index).await;
        assert!(progress.complete);
        assert_eq!(progress.indexed, 3);
        assert_eq!(progress.body_indexed, 3);
        assert_eq!(index.search("acct", "INBOX", "新人邮件").unwrap().len(), 1);
        assert_eq!(index.search("acct", "INBOX", "你好").unwrap().len(), 1);
    }

    #[tokio::test]
    async fn index_folder_drops_messages_deleted_on_server() {
        let server = crate::test_imap::state("", &[("INBOX", 7)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", &utf8_mail("5oql5Lu35Y2V", "5q2j5paH"), &[]);
        let index = SearchIndex::in_memory().unwrap();
        index_test_folder(&server, &index).await;
        assert_eq!(index.search("acct", "INBOX", "报价单").unwrap().len(), 1);

        server.lock().unwrap().mailbox("INBOX").messages.clear();
        let progress = index_test_folder(&server, &index).await;
        assert!(progress.complete);
        assert_eq!(progress.indexed, 0);
        assert!(index.search("acct", "INBOX", "报价单").unwrap().is_empty());
    }

    #[tokio::test]
    async fn partial_index_is_searchable_before_bodies_finish() {
        let server = crate::test_imap::state("", &[("INBOX", 3)]);
        for mail in [
            utf8_mail("5oql5Lu35Y2V", "5q2j5paH"),
            utf8_mail("5Lya6K6u6YCa55+l", "5Y2g5Lya"),
        ] {
            server.lock().unwrap().add("INBOX", &mail, &[]);
        }
        let index = SearchIndex::in_memory().unwrap();
        let mut session = crate::test_imap::session(server.clone()).await;
        // 只跑摘要阶段：模拟“正文还没补完”的中间状态
        let mailbox = session.select("INBOX").await.unwrap();
        let validity = mailbox.uid_validity.unwrap_or(0);
        let mut progress = index.begin_folder("acct", "INBOX", validity).unwrap();
        progress.running = true;
        progress.total = 2;
        let summaries = imap::fetch_summaries(&mut session, "1:2", "acct", "INBOX")
            .await
            .unwrap();
        index
            .upsert_summaries("acct", "INBOX", validity, &summaries)
            .unwrap();
        // 主题马上可搜，正文还搜不到
        assert_eq!(index.search("acct", "INBOX", "报价单").unwrap().len(), 1);
        assert!(index.search("acct", "INBOX", "正文").unwrap().is_empty());
        assert_eq!(index.uids_without_body("acct", "INBOX").unwrap(), [2, 1]);

        // 正文阶段补上后，正文也能搜
        let previews = imap::fetch_body_texts(&mut session, "1:2").await.unwrap();
        let texts: Vec<(u32, String)> = previews
            .into_iter()
            .map(|Preview { uid, text }| (uid, text))
            .collect();
        index
            .update_bodies("acct", "INBOX", validity, &texts)
            .unwrap();
        assert_eq!(index.search("acct", "INBOX", "正文").unwrap().len(), 1);
        assert!(index.uids_without_body("acct", "INBOX").unwrap().is_empty());
    }

    fn plain_mail(n: u32) -> String {
        format!(
            "From: Sender {n} <s{n}@example.com>\r\nTo: me@example.com\r\n\
             Subject: subject-{n}\r\nDate: Mon, 20 Oct 2025 10:00:00 +0800\r\n\r\nbody-{n}\r\n"
        )
    }

    fn mailbox_with(count: u32) -> crate::test_imap::Shared {
        let server = crate::test_imap::state("", &[("INBOX", 5)]);
        for n in 1..=count {
            server.lock().unwrap().add("INBOX", &plain_mail(n), &[]);
        }
        server
    }

    /// 带自动重连的索引；返回结果和登录次数。
    async fn index_resilient(
        server: &crate::test_imap::Shared,
        index: &SearchIndex,
    ) -> (Result<Progress>, usize) {
        let logins = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = logins.clone();
        let server = server.clone();
        let result = index_folder_resilient(
            move || {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let server = server.clone();
                async move { Ok(crate::test_imap::session(server).await) }
            },
            index,
            "acct",
            "INBOX",
            |_| {},
        )
        .await;
        (result, logins.load(std::sync::atomic::Ordering::SeqCst))
    }

    fn searches(server: &crate::test_imap::Shared) -> usize {
        server
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|c| c.starts_with("UID SEARCH"))
            .count()
    }

    // 邮件多、服务器慢：一批太大就超时。批次要自动缩小，重连后接着索引，最终建完。
    #[tokio::test(start_paused = true)]
    async fn slow_servers_get_smaller_batches_until_indexing_completes() {
        let server = mailbox_with(60);
        server.lock().unwrap().stall_fetch_over = Some(3);
        let index = SearchIndex::in_memory().unwrap();
        let (result, logins) = index_resilient(&server, &index).await;
        let progress = result.expect("超时后应该缩小批次继续，而不是报错");
        assert!(progress.complete);
        assert_eq!((progress.indexed, progress.body_indexed), (60, 60));
        assert_eq!(index.search("acct", "INBOX", "body-42").unwrap().len(), 1);
        assert!(logins > 1, "超时后的连接不能再用，要重新登录");
        assert_eq!(searches(&server), 1, "重连后不必再枚举一遍所有邮件");
    }

    // 某一封的正文怎么都取不回来：跳过它的正文，其他邮件照常建完，它的主题仍可搜。
    #[tokio::test(start_paused = true)]
    async fn a_mail_whose_body_never_arrives_is_skipped() {
        let server = mailbox_with(8);
        server.lock().unwrap().stall_bodies = vec![5];
        let index = SearchIndex::in_memory().unwrap();
        let (result, _) = index_resilient(&server, &index).await;
        let progress = result.expect("一封邮件取不回正文不该让整个索引失败");
        assert!(progress.complete);
        assert_eq!(progress.indexed, 8);
        assert_eq!(index.search("acct", "INBOX", "subject-5").unwrap().len(), 1);
        assert_eq!(index.search("acct", "INBOX", "body-6").unwrap().len(), 1);
        assert!(index.search("acct", "INBOX", "body-5").unwrap().is_empty());
    }

    // 服务器完全不回：重试几次没有任何进展就报错，不能无休止地重连。
    #[tokio::test(start_paused = true)]
    async fn indexing_gives_up_when_nothing_progresses() {
        let server = mailbox_with(4);
        server.lock().unwrap().stall_fetch_over = Some(0);
        let index = SearchIndex::in_memory().unwrap();
        let (result, logins) = index_resilient(&server, &index).await;
        let err = format!("{:#}", result.unwrap_err());
        assert!(err.contains("超时"), "{err}");
        assert!(logins <= 8, "重试次数要有上限：{logins}");
    }

    // 不是超时/断线的错误（比如服务器拒绝命令）照旧直接报错，不重试。
    #[tokio::test(start_paused = true)]
    async fn rejected_commands_are_not_retried() {
        let server = mailbox_with(2);
        server.lock().unwrap().fail.push("SELECT".into());
        let index = SearchIndex::in_memory().unwrap();
        let (result, logins) = index_resilient(&server, &index).await;
        assert!(format!("{:#}", result.unwrap_err()).contains("打开文件夹"));
        assert_eq!(logins, 1);
    }

    // 单独取一封正文失败时：断线不算它的错，超时一次也可能只是服务器那会儿慢，
    // 同一封连续超时两次才跳过它的正文。
    #[tokio::test]
    async fn a_body_is_skipped_only_after_timing_out_twice_on_its_own() {
        async fn timed_out() -> anyhow::Error {
            let elapsed = timeout(Duration::ZERO, std::future::pending::<()>())
                .await
                .unwrap_err();
            anyhow::Error::new(elapsed).context("拉取正文超时")
        }
        let dropped = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
        let mut run = Run::default();
        assert!(!run.skip_body_after(7, &dropped), "断线不跳过");
        assert!(
            !run.skip_body_after(7, &timed_out().await),
            "第一次超时先重试"
        );
        assert!(
            !run.skip_body_after(8, &timed_out().await),
            "换了一封重新计数"
        );
        assert!(
            run.skip_body_after(8, &timed_out().await),
            "同一封第二次超时才跳过"
        );
    }

    /// 真实账号冒烟：只读，用来确认真实 IMAP 服务器上的增量索引和中文搜索。
    /// 不放进 CI：需要 `MP_EMAIL` / `MP_HOST` / `MP_PASS` 环境变量。
    #[tokio::test]
    #[ignore]
    async fn real_account_index_smoke() {
        let email = std::env::var("MP_EMAIL").expect("MP_EMAIL");
        let host = std::env::var("MP_HOST").expect("MP_HOST");
        let pass = std::env::var("MP_PASS").expect("MP_PASS");
        let account = crate::config::Account {
            receive_epoch: 1,
            connection_revision: 1,
            previous_archive_dirs: Vec::new(),
            id: "probe".into(),
            kind: "custom".into(),
            email,
            name: String::new(),
            alias: String::new(),
            signature: String::new(),
            auto_download: Default::default(),
            body_cache: Default::default(),
            archive_dirs: Vec::new(),
            receive_protocol: Default::default(),
            pop3_host: String::new(),
            pop3_port: 995,
            pop3_tls: true,
            imap_host: host,
            imap_port: 993,
            smtp_host: String::new(),
            smtp_port: 465,
            proxy: Default::default(),
        };
        let dir = tempfile::tempdir().unwrap();
        let index = SearchIndex::open(&dir.path().join("index.db")).unwrap();
        let mut session = crate::imap::login(&account, &pass).await.unwrap();
        let started = std::time::Instant::now();
        let progress = index_folder(&mut session, &index, "probe", "INBOX", |p| {
            if p.indexed % 200 == 0 || p.body_indexed % 200 == 0 || p.complete {
                eprintln!(
                    "摘要 {}/{}，正文 {}/{}，用时 {:.0}s",
                    p.indexed,
                    p.total,
                    p.body_indexed,
                    p.body_total,
                    started.elapsed().as_secs_f32()
                );
            }
        })
        .await
        .unwrap();
        eprintln!(
            "索引完成：摘要 {}/{}，正文 {}/{}，用时 {:.1} 分钟",
            progress.indexed,
            progress.total,
            progress.body_indexed,
            progress.body_total,
            started.elapsed().as_secs_f32() / 60.0
        );
        assert!(progress.complete);
        assert!(progress.indexed > 0);

        // 用最旧一封的主题里的中文片段回搜：旧邮件没有加载到界面上，正是要覆盖的场景
        let (uid, json): (u32, String) = index
            .lock()
            .query_row(
                "SELECT uid, summary FROM mail_index
                 WHERE account_id = 'probe' AND folder = 'INBOX'
                 ORDER BY uid ASC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let oldest: Summary = serde_json::from_str(&json).unwrap();
        let term: String = oldest
            .subject
            .chars()
            .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
            .take(2)
            .collect();
        assert!(
            term.chars().count() >= 2,
            "最旧一封主题里没有中文：{:?}",
            oldest.subject
        );
        let found = index.search("probe", "INBOX", &term).unwrap();
        eprintln!(
            "搜索 {:?} 命中 {} 封，最旧一封 uid={} found={}",
            term,
            found.len(),
            uid,
            found.iter().any(|m| m.uid == uid)
        );
        assert!(found.iter().any(|m| m.uid == uid));

        // 第二次走增量：不应再下载任何邮件
        let again = index_folder(&mut session, &index, "probe", "INBOX", |_| {})
            .await
            .unwrap();
        assert!(again.complete);
        assert_eq!(again.indexed, progress.indexed);
        eprintln!("增量索引完成：{} 封", again.indexed);
    }

    #[test]
    fn listed_returns_the_whole_folder_once_headers_are_indexed() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert(
                "acct",
                "INBOX",
                1,
                &[row(1, "旧邮件", "正文"), row(2, "新邮件", "正文")],
            )
            .unwrap();
        // 摘要齐了、正文还没补：列表已经可以直接用本地索引
        index.save_meta("acct", "INBOX", 1, false, 2, 2, 1).unwrap();
        let items = index.listed("acct", "INBOX").unwrap().unwrap();
        assert_eq!(
            items.iter().map(|m| m.uid).collect::<Vec<_>>(),
            [2, 1],
            "按收件时间从新到旧"
        );
        // 还有邮件的摘要没建：继续走服务器分页
        index.save_meta("acct", "INBOX", 1, false, 2, 3, 1).unwrap();
        assert!(index.listed("acct", "INBOX").unwrap().is_none());
        // 正文索引也跑完时同样能列出全部
        index.save_meta("acct", "INBOX", 1, true, 2, 2, 2).unwrap();
        assert_eq!(index.listed("acct", "INBOX").unwrap().unwrap().len(), 2);
        // 别的账号、别的文件夹不串
        assert!(index.listed("other", "INBOX").unwrap().is_none());
        assert!(index.listed("acct", "Sent").unwrap().is_none());
    }

    #[test]
    fn server_flags_refresh_indexed_mail_and_keep_body_search() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert("acct", "INBOX", 1, &[row(1, "报价单", "合同编号 A-123")])
            .unwrap();
        index.save_meta("acct", "INBOX", 1, true, 1, 1, 1).unwrap();
        index
            .update_flags("acct", "INBOX", &[(1, true, true), (99, false, false)])
            .unwrap();
        let items = index.listed("acct", "INBOX").unwrap().unwrap();
        assert!(items[0].seen && items[0].flagged);
        assert_eq!(
            index.search("acct", "INBOX", "合同编号").unwrap().len(),
            1,
            "标记变化不影响正文搜索"
        );
    }

    #[test]
    fn ui_flags_update_only_the_given_field() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert("acct", "INBOX", 1, &[row(1, "a", "")])
            .unwrap();
        index.save_meta("acct", "INBOX", 1, true, 1, 1, 1).unwrap();
        index
            .set_flags("acct", "INBOX", &[1], Some(true), None)
            .unwrap();
        let items = index.listed("acct", "INBOX").unwrap().unwrap();
        assert!(items[0].seen && !items[0].flagged);
        index
            .set_flags("acct", "INBOX", &[1], None, Some(true))
            .unwrap();
        let items = index.listed("acct", "INBOX").unwrap().unwrap();
        assert!(items[0].seen && items[0].flagged);
    }

    #[test]
    fn old_background_flags_cannot_overwrite_a_confirmed_user_flag() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert("acct", "INBOX", 1, &[row(1, "a", "")])
            .unwrap();
        index.save_meta("acct", "INBOX", 1, true, 1, 1, 1).unwrap();
        let mut run = Run::default();
        let background = run.pass(&index, "acct", "INBOX").unwrap();

        // The background FETCH started before the user's STORE was confirmed.
        index
            .set_flags("acct", "INBOX", &[1], None, Some(true))
            .unwrap();
        let applied = background
            .write_flags("acct", "INBOX", 1, &[(1, false, false)])
            .unwrap();

        assert!(
            !applied,
            "a delayed pre-mutation flag snapshot must be discarded"
        );
        assert!(
            background.write(|_| Ok(())).is_ok(),
            "flag mutations must not abort structural/body index writes"
        );
        assert!(index.listed("acct", "INBOX").unwrap().unwrap()[0].flagged);
    }

    #[test]
    fn upserting_a_summary_keeps_the_indexed_body() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert("acct", "INBOX", 1, &[row(1, "a", "正文关键字")])
            .unwrap();
        index.save_meta("acct", "INBOX", 1, true, 1, 1, 1).unwrap();
        let mut fresh = row(1, "a", "").0;
        fresh.seen = true;
        index
            .upsert_summaries("acct", "INBOX", 1, &[fresh])
            .unwrap();
        assert_eq!(
            index.search("acct", "INBOX", "正文关键字").unwrap().len(),
            1,
            "重新写入摘要不会清掉正文索引"
        );
        assert!(index.listed("acct", "INBOX").unwrap().unwrap()[0].seen);
    }

    #[tokio::test]
    async fn headers_index_makes_the_list_local_without_downloading_bodies() {
        let server = mailbox_with(3);
        let index = SearchIndex::in_memory().unwrap();
        let shared = server.clone();
        let progress = index_headers_resilient(
            move || {
                let shared = shared.clone();
                async move { Ok(crate::test_imap::session(shared).await) }
            },
            &index,
            "acct",
            "INBOX",
        )
        .await
        .unwrap();
        assert_eq!((progress.indexed, progress.total), (3, 3));
        assert!(!progress.complete, "只建摘要，正文索引等搜索时再补");
        // 列表已经能读本地、按时间从新到旧
        let items = index.listed("acct", "INBOX").unwrap().unwrap();
        assert_eq!(items.iter().map(|m| m.uid).collect::<Vec<_>>(), [3, 2, 1]);
        // 主题能搜，正文还没下
        assert_eq!(index.search("acct", "INBOX", "subject-2").unwrap().len(), 1);
        assert!(index.search("acct", "INBOX", "body-2").unwrap().is_empty());
        let commands = server.lock().unwrap().commands.clone();
        assert!(
            !commands.iter().any(|c| c.contains("BODY.PEEK[]<0.")),
            "不该下载正文：{commands:?}"
        );
    }

    #[test]
    fn summaries_with_broken_encoding_are_refetched_once() {
        let index = SearchIndex::in_memory().unwrap();
        let mut broken = row(1, "主题", "").0;
        broken.from_name = "\u{fffd}\u{fffd}".into();
        index
            .upsert("acct", "INBOX", 1, &[(broken, String::new())])
            .unwrap();
        assert_eq!(
            index.uids_with_broken_encoding("acct", "INBOX").unwrap(),
            [1]
        );
        // 重新取到修好的摘要后不再重拉
        index
            .upsert_summaries("acct", "INBOX", 1, &[row(1, "主题", "").0])
            .unwrap();
        assert!(
            index
                .uids_with_broken_encoding("acct", "INBOX")
                .unwrap()
                .is_empty()
        );
        assert!(
            index
                .uids_with_broken_encoding("acct", "Sent")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn removed_mail_disappears_from_the_local_list() {
        let index = SearchIndex::in_memory().unwrap();
        index
            .upsert(
                "acct",
                "INBOX",
                1,
                &[row(1, "旧邮件", ""), row(2, "新邮件", "")],
            )
            .unwrap();
        index.save_meta("acct", "INBOX", 1, true, 2, 2, 2).unwrap();
        index.remove_uids("acct", "INBOX", &[2]).unwrap();
        let items = index.listed("acct", "INBOX").unwrap().unwrap();
        assert_eq!(items.iter().map(|m| m.uid).collect::<Vec<_>>(), [1]);
    }

    #[tokio::test]
    async fn flag_mutations_do_not_abort_or_reconnect_active_index_pass() {
        let server = crate::test_imap::state("IMAP4rev1", &[("INBOX", 7)]);
        for uid in 1..=5 {
            server.lock().unwrap().add(
                "INBOX",
                &format!("Subject: mail-{uid}\r\n\r\nsearchable-body-{uid}"),
                &[],
            );
        }
        let index = SearchIndex::in_memory().unwrap();
        let logins = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let logins_in_connect = logins.clone();
        let before_struct = index.structure_revision("acct", "INBOX");
        let mut flipped = false;
        let progress = index_folder_resilient(
            || {
                let server = server.clone();
                let logins = logins_in_connect.clone();
                async move {
                    logins.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(crate::test_imap::session(server).await)
                }
            },
            &index,
            "acct",
            "INBOX",
            |p| {
                // Simulate user reading & starring uid 1 mid-indexing!
                if !flipped && p.indexed > 0 {
                    flipped = true;
                    let src = crate::mail_ref::MessageRef {
                        account_id: "acct".into(),
                        receive_epoch: 1,
                        folder: "INBOX".into(),
                        uid_validity: 7,
                        uid: 1,
                    };
                    index
                        .confirm_source_flags(&src, Some(true), Some(true))
                        .unwrap();
                }
            },
        )
        .await
        .unwrap();
        assert!(flipped, "callback must have mutated flags mid-pass");
        assert!(progress.complete);
        assert_eq!(
            logins.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "flag confirmations must never trigger StaleIndexPass reconnects"
        );
        assert_eq!(
            index.structure_revision("acct", "INBOX"),
            before_struct,
            "flag confirmations must not bump structure_revision"
        );
        let listed = index.listed("acct", "INBOX").unwrap().unwrap();
        let uid1 = listed.iter().find(|m| m.uid == 1).unwrap();
        assert!(
            uid1.seen && uid1.flagged,
            "confirmed flags must survive refresh_flags"
        );
    }

    #[tokio::test]
    async fn index_folder_reuses_locally_cached_raw_bodies_without_imap_body_fetch() {
        let server = crate::test_imap::state("IMAP4rev1", &[("INBOX", 9)]);
        let raw1 = b"From: alice@example.com\r\nSubject: Cached One\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nlocal-zero-rtt-token-alpha".to_vec();
        let raw2 = b"From: bob@example.com\r\nSubject: Remote Two\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nremote-fallback-token-beta".to_vec();
        server
            .lock()
            .unwrap()
            .add("INBOX", std::str::from_utf8(&raw1).unwrap(), &[]);
        server
            .lock()
            .unwrap()
            .add("INBOX", std::str::from_utf8(&raw2).unwrap(), &[]);
        let index = SearchIndex::in_memory().unwrap();
        let key = crate::mail_ref::namespace("acct", 2);
        let progress = index_folder_resilient_with_local(
            || {
                let server = server.clone();
                async move { Ok(crate::test_imap::session(server).await) }
            },
            &index,
            &key,
            "INBOX",
            move |validity, uid| {
                let raw1 = raw1.clone();
                async move {
                    if validity == 9 && uid == 1 {
                        Some(raw1)
                    } else {
                        None
                    }
                }
            },
            |_| {},
        )
        .await
        .unwrap();
        assert!(progress.complete);
        assert_eq!(
            index
                .search(&key, "INBOX", "local-zero-rtt-token-alpha")
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            index
                .search(&key, "INBOX", "remote-fallback-token-beta")
                .unwrap()
                .len(),
            1
        );
        let body_fetches: Vec<String> = server
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|c| c.contains("BODY.PEEK[]<0."))
            .cloned()
            .collect();
        assert_eq!(
            body_fetches.len(),
            1,
            "only uncached uid 2 should hit IMAP BODY.PEEK: {body_fetches:?}"
        );
        assert!(
            body_fetches[0].starts_with("UID FETCH 2 "),
            "cached uid 1 must not be fetched over IMAP: {body_fetches:?}"
        );
    }

    #[test]
    fn wal_journal_size_limit_startup_truncation_and_exit_checkpoint_bound_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.db");
        let wal_path = dir.path().join("local.db-wal");

        // 1. Fresh open sets journal_size_limit == 8_388_608
        let index = SearchIndex::open(&path).unwrap();
        let limit: i64 = index
            .lock()
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .unwrap();
        assert_eq!(limit, WAL_JOURNAL_SIZE_LIMIT);

        // 2. Write data while read_conn is alive -> checkpoint_on_exit truncates WAL to 0
        index.record_snapshot("acct", "INBOX", 7).unwrap();
        let batch: Vec<Summary> = (1..=20u32)
            .map(|uid| summary(uid, "wal-exit-check", "A", "a@x.test", "b@x.test"))
            .collect();
        index.upsert_summaries("acct", "INBOX", 7, &batch).unwrap();
        assert!(
            std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0) > 0,
            "writes with open read_conn should create a non-empty WAL"
        );
        index.checkpoint_on_exit();
        assert_eq!(
            std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0),
            0,
            "checkpoint_on_exit must truncate WAL to 0 bytes"
        );
        drop(index);

        // 3. Simulate a pre-existing bloated (>8MB) WAL file before startup:
        // keep a secondary reader connection open while writing >8.5MB with autocheckpoint=0,
        // then drop the writer cleanly only after SearchIndex::open sees the oversized WAL,
        // OR drop both without checkpointing by leaving a reader open until after write.
        {
            let mut raw_w = Connection::open(&path).unwrap();
            let raw_r =
                Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .unwrap();
            raw_w.pragma_update(None, "journal_mode", "WAL").unwrap();
            raw_w.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
            raw_w
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS _wal_pad(id INTEGER PRIMARY KEY, b BLOB)",
                )
                .unwrap();
            // Pin a read mark while writing ~9 MB so WAL grows past 8 MB
            raw_r
                .execute_batch("BEGIN; SELECT COUNT(*) FROM _wal_pad;")
                .unwrap();
            let blob = vec![0xABu8; 4000];
            {
                let tx = raw_w.transaction().unwrap();
                let mut stmt = tx.prepare("INSERT INTO _wal_pad(b) VALUES(?1)").unwrap();
                for _ in 0..2400 {
                    stmt.execute([&blob]).unwrap();
                }
                drop(stmt);
                tx.commit().unwrap();
            }
            let bloated = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
            assert!(
                bloated > WAL_JOURNAL_SIZE_LIMIT as u64,
                "setup expected WAL > 8MB, got {bloated}"
            );
            raw_r.execute_batch("ROLLBACK;").unwrap();
            // Open SearchIndex while raw_r is still open (so closing raw_w does not auto-delete WAL),
            // then drop raw_r/raw_w and verify reopening SearchIndex truncates the oversized WAL.
            drop(raw_w);
            // Closing raw_w while raw_r is still open keeps the oversized WAL intact on disk!
            let still_bloated = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
            assert!(
                still_bloated > WAL_JOURNAL_SIZE_LIMIT as u64,
                "WAL should remain >8MB while another connection exists, got {still_bloated}"
            );
            // Open SearchIndex::open BEFORE dropping raw_r? No, raw_r holds no active tx,
            // so SearchIndex::open's startup PRAGMA wal_checkpoint(TRUNCATE) can truncate it immediately!
            let reopened = SearchIndex::open(&path).unwrap();
            let after_open = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
            assert_eq!(
                after_open, 0,
                "SearchIndex::open must truncate pre-existing oversized (>8MB) WAL before opening read_conn"
            );
            drop(reopened);
            drop(raw_r);
        }

        // 4. Verify contacts::Db, send_records::Store, credentials::Store share local.db cleanly
        let index = SearchIndex::open(&path).unwrap();
        let contacts_db = crate::contacts::Db::open(&path).unwrap();
        let send_store = crate::send_records::Store::open(dir.path()).unwrap();
        let cred_store = crate::credentials::Store::open(dir.path()).unwrap();
        contacts_db
            .record_received("Test", "test@example.com")
            .unwrap();
        assert_eq!(send_store.count("acct").unwrap(), 0);
        assert!(cred_store.load("acct").unwrap().is_none());
        index.checkpoint_on_exit();
    }

    #[test]
    fn meta_checked_at_respects_changed_modseq_and_avoids_sqlite_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.db");
        let wal_path = dir.path().join("local.db-wal");
        let index = SearchIndex::open(&path).unwrap();
        let key = crate::mail_ref::namespace("acct", 1);

        index.record_snapshot(&key, "INBOX", 9).unwrap();
        index
            .save_meta_with_cursors(&key, "INBOX", 9, true, 1, 1, 1, Some(2), Some(100))
            .unwrap();
        let old_ts = chrono::Utc::now().timestamp_millis() - 120_000;
        index
            .lock()
            .execute(
                "UPDATE mail_index_meta SET updated_at=?3 WHERE account_id=?1 AND folder=?2",
                params![key, "INBOX", old_ts],
            )
            .unwrap();
        // Checkpoint so WAL size is deterministic before touch_meta_updated_at
        index.checkpoint_on_exit();
        let wal_before = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        let rev_before = index.sidebar_account_revision("acct", 1);

        let age_before = index.meta_age(&key, "INBOX").unwrap().unwrap();
        assert!(
            age_before >= Duration::from_secs(100),
            "expected old DB age before touch, got {age_before:?}"
        );

        // Touching with wrong uid_validity must NOT shorten meta_age
        index.touch_meta_updated_at(&key, "INBOX", 8).unwrap();
        assert!(
            index.meta_age(&key, "INBOX").unwrap().unwrap() >= Duration::from_secs(100),
            "mismatched uid_validity must not mask old DB age"
        );

        // Touching with matching uid_validity refreshes meta_age in memory with 0 SQLite writes
        index.touch_meta_updated_at(&key, "INBOX", 9).unwrap();
        let age_after_touch = index.meta_age(&key, "INBOX").unwrap().unwrap();
        assert!(
            age_after_touch < Duration::from_secs(5),
            "matching touch_meta_updated_at must make meta_age fresh, got {age_after_touch:?}"
        );
        let db_ts_after: i64 = index
            .lock()
            .query_row(
                "SELECT updated_at FROM mail_index_meta WHERE account_id=?1 AND folder='INBOX'",
                [&key],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            db_ts_after, old_ts,
            "touch_meta_updated_at must not write SQLite"
        );
        let wal_after = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert_eq!(
            wal_after, wal_before,
            "touch_meta_updated_at must not grow WAL"
        );
        assert_eq!(
            index.sidebar_account_revision("acct", 1),
            rev_before,
            "touch_meta_updated_at must not bump sidebar_account_rev"
        );

        // changed_modseq writes updated_at=0 in SQLite -> meta_age MUST return None (never masked!)
        index
            .record_sidebar_status_full("acct", 1, "INBOX", 9, 1, Some(2), Some(105))
            .unwrap();
        assert!(
            index.meta_age(&key, "INBOX").unwrap().is_none(),
            "changed_modseq updated_at=0 must return None from meta_age"
        );
        // Even a late touch_meta_updated_at while DB updated_at=0 must NEVER mask updated_at=0!
        index.touch_meta_updated_at(&key, "INBOX", 9).unwrap();
        assert!(
            index.meta_age(&key, "INBOX").unwrap().is_none(),
            "in-memory meta_checked_at must never mask DB updated_at=0"
        );

        // Restore updated_at > 0, touch, then verify invalidate_folder & begin_folder & remove_account evict it
        index
            .save_meta_with_cursors(&key, "INBOX", 9, true, 1, 1, 1, Some(2), Some(105))
            .unwrap();
        index
            .lock()
            .execute(
                "UPDATE mail_index_meta SET updated_at=?3 WHERE account_id=?1 AND folder=?2",
                params![key, "INBOX", old_ts],
            )
            .unwrap();
        index.touch_meta_updated_at(&key, "INBOX", 9).unwrap();
        assert!(index.meta_age(&key, "INBOX").unwrap().unwrap() < Duration::from_secs(5));

        index.invalidate_folder(&key, "INBOX").unwrap();
        assert!(
            index.meta_age(&key, "INBOX").unwrap().unwrap() >= Duration::from_secs(100),
            "invalidate_folder must evict meta_checked_at"
        );

        index.touch_meta_updated_at(&key, "INBOX", 9).unwrap();
        index.begin_folder(&key, "INBOX", 10).unwrap();
        assert!(
            !index
                .meta_checked_at
                .lock()
                .unwrap()
                .contains_key(&(key.clone(), "INBOX".into())),
            "begin_folder replacement must evict meta_checked_at"
        );

        index.touch_meta_updated_at(&key, "INBOX", 10).unwrap();
        index.remove_account("acct").unwrap();
        assert!(
            index.meta_checked_at.lock().unwrap().is_empty(),
            "remove_account must evict meta_checked_at"
        );
    }

    #[test]
    fn read_conn_cache_size_is_16mb_while_writer_stays_32mb() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.db");
        let index = SearchIndex::open(&path).unwrap();
        assert!(
            index.read_conn.is_some(),
            "file-backed WAL SearchIndex must open a dedicated read_conn"
        );
        let writer_cache: i64 = index
            .lock()
            .pragma_query_value(None, "cache_size", |r| r.get(0))
            .unwrap();
        let reader_cache: i64 = index
            .read_lock()
            .pragma_query_value(None, "cache_size", |r| r.get(0))
            .unwrap();
        let reader_query_only: i64 = index
            .read_lock()
            .pragma_query_value(None, "query_only", |r| r.get(0))
            .unwrap();
        assert_eq!(
            writer_cache, -32_000,
            "writer conn cache_size must stay -32000"
        );
        assert_eq!(
            reader_cache, READ_CONN_CACHE_SIZE,
            "read_conn cache_size must be tuned to -16000 (16 MB)"
        );
        assert_eq!(reader_cache, -16_000);
        assert_eq!(reader_query_only, 1);
    }

    #[test]
    fn search_fts5_parity_across_ascii_cjk_short_and_special_chars_with_eqp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.db");
        let index = SearchIndex::open(&path).unwrap();

        let mk_row = |uid: u32, date: i64, subject: &str, from_name: &str, body: &str| {
            let mut s = summary(
                uid,
                subject,
                from_name,
                "alice@example.test",
                "me@example.test",
            );
            s.date = date;
            (s, body.to_string())
        };
        index
            .upsert(
                "acct",
                "INBOX",
                7,
                &[
                    mk_row(
                        1,
                        100,
                        "Quarterly Invoice #2026",
                        "Alice",
                        "invoice-2026-alpha total $100",
                    ),
                    mk_row(
                        2,
                        200,
                        r#"Quote "Hello" and """triple""" test"#,
                        "Bob",
                        "foo-bar_baz alpha*beta ***stars*** ---dashes---",
                    ),
                    mk_row(
                        3,
                        300,
                        "Boolean THIS AND THAT OR NOT NEAR(a, b)",
                        "Carol",
                        "col:val (paren) ^caret +plus price: 50%",
                    ),
                    mk_row(
                        4,
                        400,
                        "2026年度季度财务报表",
                        "张三",
                        "合同编号A1 发票已开好 报价单汇总",
                    ),
                    mk_row(5, 500, "简短中文：报价", "李四", "ab xy -a *b \"c"),
                    mk_row(
                        6,
                        500,
                        "Same Date Tie Break",
                        "王五",
                        "quarterly invoice tie",
                    ),
                ],
            )
            .unwrap();
        // Isolation rows in other folder / account
        index
            .upsert(
                "acct",
                "Sent",
                7,
                &[mk_row(
                    99,
                    999,
                    "Quarterly Invoice #2026",
                    "Alice",
                    "报价单汇总",
                )],
            )
            .unwrap();
        index
            .upsert(
                "other",
                "INBOX",
                7,
                &[mk_row(
                    98,
                    998,
                    "Quarterly Invoice #2026",
                    "Alice",
                    "报价单汇总",
                )],
            )
            .unwrap();

        let queries = [
            // ASCII >= 3 chars (FTS5 path)
            "invoice",
            "INVOICE",
            "  Quarterly Invoice  ",
            "invoice-2026-alpha",
            "foo-bar",
            "alpha*beta",
            "***",
            "---",
            r#""hello""#,
            r#"""""#,
            r#"triple"""#,
            "AND",
            "OR NOT",
            "NEAR(a, b)",
            "col:val",
            "(paren)",
            "^caret",
            "+plus",
            "50%",
            "$100",
            // CJK >= 3 chars (FTS5 path)
            "季度财务",
            "报价单",
            "合同编号",
            "发票已开好",
            // Short < 3 chars (instr fallback path)
            "ab",
            "xy",
            "a",
            "-a",
            "*b",
            "\"c",
            "OR",
            "报价",
            "张三",
            "中",
            "报",
            // Edge / empty / NUL / non-matching
            "",
            "   ",
            "foo\0bar",
            "nonexistent-token-xyz",
            "不存在词",
        ];

        for q in queries {
            let actual: Vec<u32> = index
                .search("acct", "INBOX", q)
                .unwrap_or_else(|e| panic!("search failed for query {q:?}: {e}"))
                .into_iter()
                .map(|s| s.uid)
                .collect();
            let needle = q.trim().to_lowercase();
            let expected: Vec<u32> = if needle.is_empty() {
                Vec::new()
            } else {
                let conn = index.lock();
                let mut stmt = conn
                    .prepare(
                        "SELECT uid FROM mail_index
                         WHERE account_id = ?1 AND folder = ?2 AND instr(haystack, ?3) > 0
                         ORDER BY date DESC, uid DESC LIMIT ?4",
                    )
                    .unwrap();
                stmt.query_map(params!["acct", "INBOX", needle, SEARCH_LIMIT as i64], |r| {
                    r.get::<_, u32>(0)
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
            };
            assert_eq!(
                actual, expected,
                "FTS5/instr parity mismatch for query {q:?}"
            );
        }

        // Verify EXPLAIN QUERY PLAN uses mail_index_fts when needle has >= 3 chars
        let fts_expr = query::fts5_trigram_match_expr("invoice").unwrap();
        let plan: Vec<String> = index
            .read_lock()
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT summary FROM mail_index
                 WHERE account_id = ?1 AND folder = ?2
                   AND mail_index.rowid IN (SELECT rowid FROM mail_index_fts WHERE mail_index_fts MATCH ?3)
                   AND instr(haystack, ?4) > 0
                 ORDER BY date DESC, uid DESC LIMIT ?5",
            )
            .unwrap()
            .query_map(
                params!["acct", "INBOX", fts_expr, "invoice", SEARCH_LIMIT as i64],
                |r| r.get::<_, String>(3),
            )
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let joined = plan.join("\n");
        assert!(
            joined.contains("mail_index_fts"),
            "SearchIndex::search (>=3 chars) must use mail_index_fts, got:\n{joined}"
        );
    }
}

#[cfg(test)]
#[path = "search_query_tests.rs"]
mod query_tests;

#[cfg(test)]
#[path = "sidebar_count_tests.rs"]
mod sidebar_count_tests;
