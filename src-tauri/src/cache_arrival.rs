//! Durable queue for genuinely new INBOX mail. Historical cache warming keeps
//! its own smaller size limit; arrivals use the complete-cache 32 MiB limit.
//! The cursor and pending identities are published together, so a restart never
//! skips a discovered message merely because its body was still downloading.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Manager as _, async_runtime::JoinHandle};
use tokio::{sync::Notify, time::timeout};

use crate::{
    body_store::{BodyStore, CacheOrigin, MAX_FILE},
    config::{Account, ReceiveProtocol},
    download_protocol::{ArchiveData, checked_boundary, checked_command, checked_search},
    imap::{self, Imap, OP_TIMEOUT, Summary},
    mail_ref::MessageRef,
};

const INBOX: &str = "INBOX";
const RETRY: Duration = Duration::from_secs(60);
const MAX_ATTEMPTS: u32 = 12;
const MAX_PERMANENT_ATTEMPTS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttemptOutcome {
    Succeeded,
    TransientFailure,
    PermanentFailure,
}

fn retry_delay_ms(attempts: u32) -> i64 {
    // 1m, 2m, 4m, 8m, 15m, 30m, 60m
    const SCHEDULE_SECS: [i64; 7] = [60, 120, 240, 480, 900, 1800, 3600];
    let idx = attempts.saturating_sub(1) as usize;
    SCHEDULE_SECS[idx.min(SCHEDULE_SECS.len() - 1)] * 1000
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    source: MessageRef,
    date: i64,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    retry_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Queue {
    version: u8,
    account: String,
    epoch: u64,
    validity: u32,
    /// Discovery watermark, not a download-completion watermark.
    highwater: u32,
    pending: Vec<Pending>,
}

impl Queue {
    fn matches(&self, account: &Account, validity: u32) -> bool {
        self.account == account.id
            && self.epoch == account.receive_epoch
            && self.validity == validity
    }

    fn insert(&mut self, source: MessageRef, date: i64) {
        if source.validate().is_err()
            || source.account_id != self.account
            || source.receive_epoch != self.epoch
            || source.uid_validity != self.validity
            || source.folder != INBOX
            || self.pending.iter().any(|p| p.source == source)
        {
            return;
        }
        self.pending.push(Pending {
            source,
            date,
            attempts: 0,
            retry_at: 0,
        });
    }
}

struct Worker {
    wake: Arc<Notify>,
    task: JoinHandle<()>,
}

#[derive(Debug, PartialEq, Eq)]
enum IdleAction {
    BlockedUntilRevisionChange,
    WaitDisabledOrBaseline,
    ParkUntilWake,
    WaitRetry(Duration),
    ConnectNow,
}

fn decide_idle_action(
    body_cache_enabled: bool,
    queue: Option<&Queue>,
    observed_upper: Option<(u64, u32, u32)>,
    blocked_revision: Option<(u64, u64)>,
    receive_epoch: u64,
    connection_revision: u64,
    now_ms: i64,
) -> IdleAction {
    if blocked_revision == Some((receive_epoch, connection_revision)) {
        return IdleAction::BlockedUntilRevisionChange;
    }
    let Some(queue) = queue.filter(|_| body_cache_enabled) else {
        return IdleAction::WaitDisabledOrBaseline;
    };
    let needs_discovery = observed_upper.is_some_and(|(epoch, validity, upper)| {
        epoch == receive_epoch && validity == queue.validity && upper > queue.highwater
    });
    if needs_discovery || queue.pending.iter().any(|p| p.retry_at <= now_ms) {
        return IdleAction::ConnectNow;
    }
    if let Some(earliest) = queue.pending.iter().map(|p| p.retry_at).min() {
        let delay_ms = (earliest - now_ms).max(1) as u64;
        return IdleAction::WaitRetry(Duration::from_millis(delay_ms));
    }
    IdleAction::ParkUntilWake
}

pub(crate) struct Manager {
    dir: PathBuf,
    queues: Mutex<HashMap<String, Queue>>,
    observed_upper: Mutex<HashMap<String, (u64, u32, u32)>>,
    workers: Mutex<HashMap<String, Worker>>,
}

impl Manager {
    pub fn new(dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            dir,
            queues: Mutex::default(),
            observed_upper: Mutex::default(),
            workers: Mutex::default(),
        })
    }

    fn path(&self, account: &str) -> PathBuf {
        // A stable, path-safe key. The embedded account is checked after loading.
        self.dir
            .join(format!("{}.json", crate::body_store::folder_hash(account)))
    }

    fn load(&self, account: &str) -> Result<Option<Queue>> {
        let path = self.path(account);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            metadata.is_file()
                && !crate::private_fs::is_link(&metadata)
                && metadata.len() <= 64 * 1024 * 1024,
            "新邮件缓存队列文件无效"
        );
        let queue: Queue = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            queue.version == 1 && queue.account == account && queue.epoch > 0 && queue.validity > 0,
            "新邮件缓存队列身份无效"
        );
        ensure!(
            queue.pending.iter().all(|p| p.source.validate().is_ok()
                && p.source.account_id == account
                && p.source.receive_epoch == queue.epoch
                && p.source.uid_validity == queue.validity
                && p.source.folder == INBOX),
            "新邮件缓存队列包含过期身份"
        );
        Ok(Some(queue))
    }

    fn save(&self, queue: &Queue) -> Result<()> {
        crate::private_fs::create_private_dir(&self.dir)?;
        crate::durable_fs::atomic_write(&self.path(&queue.account), &serde_json::to_vec(queue)?)
    }

    /// Called only after the sync connection has confirmed the mailbox identity.
    /// A first installation (or a new receiving identity) starts at today's
    /// boundary: its existing first page is history, not a batch of new mail.
    pub fn observe_boundary(&self, account: &Account, validity: u32, upper: u32) -> Result<()> {
        if account.receive_protocol != ReceiveProtocol::Imap || validity == 0 {
            return Ok(());
        }
        let mut queues = self.queues.lock().unwrap();
        let in_memory = queues.get(&account.id).cloned();
        let previous = match in_memory.clone() {
            Some(queue) => Some(queue),
            None => self.load(&account.id)?,
        };
        let queue = match previous.clone() {
            Some(mut queue) if queue.matches(account, validity) => {
                if !account.body_cache.enabled {
                    queue.highwater = queue.highwater.max(upper);
                }
                queue
            }
            Some(queue) if queue.epoch > account.receive_epoch => return Ok(()),
            _ => Queue {
                version: 1,
                account: account.id.clone(),
                epoch: account.receive_epoch,
                validity,
                highwater: upper,
                pending: Vec::new(),
            },
        };
        let changed = previous.as_ref() != Some(&queue);
        if changed {
            self.save(&queue)?;
        }
        let needs_wake = in_memory.is_none() || changed || upper > queue.highwater;
        queues.insert(account.id.clone(), queue);
        drop(queues);
        let prev_upper = self
            .observed_upper
            .lock()
            .unwrap()
            .insert(account.id.clone(), (account.receive_epoch, validity, upper));
        if needs_wake || prev_upper != Some((account.receive_epoch, validity, upper)) {
            self.wake(&account.id);
        }
        Ok(())
    }

    /// The caller supplies only verified, post-rule arrivals, never a first page.
    /// Do not advance discovery here: a reconnect may have fetched only 100
    /// summaries while more than 100 messages arrived during shutdown.
    pub fn enqueue(&self, account: &Account, messages: &[Summary]) -> Result<()> {
        if messages.is_empty() {
            return Ok(());
        }
        let mut queues = self.queues.lock().unwrap();
        let Some(old) = queues.get(&account.id) else {
            return Ok(());
        };
        if old.epoch != account.receive_epoch {
            return Ok(());
        }
        let mut queue = old.clone();
        for message in messages {
            let Ok(source) = message.message_ref() else {
                continue;
            };
            if !account.body_cache.enabled {
                if source.receive_epoch == queue.epoch && source.uid_validity == queue.validity {
                    queue.highwater = queue.highwater.max(source.uid);
                }
            } else {
                queue.insert(source, message.date);
            }
        }
        if queue == *old {
            return Ok(());
        }
        self.save(&queue)?;
        queues.insert(account.id.clone(), queue);
        drop(queues);
        self.wake(&account.id);
        Ok(())
    }

    fn snapshot(&self, account: &Account) -> Option<Queue> {
        self.queues
            .lock()
            .unwrap()
            .get(&account.id)
            .filter(|q| q.epoch == account.receive_epoch)
            .cloned()
    }

    fn discovered(
        &self,
        account: &Account,
        validity: u32,
        upper: u32,
        messages: &[(u32, i64)],
    ) -> Result<()> {
        let mut queues = self.queues.lock().unwrap();
        let Some(old) = queues
            .get(&account.id)
            .filter(|q| q.matches(account, validity))
        else {
            anyhow::bail!("邮箱身份已经更新");
        };
        let mut queue = old.clone();
        for &(uid, date) in messages {
            queue.insert(
                MessageRef {
                    account_id: account.id.clone(),
                    receive_epoch: account.receive_epoch,
                    folder: INBOX.into(),
                    uid_validity: validity,
                    uid,
                },
                date,
            );
        }
        queue.highwater = queue.highwater.max(upper);
        if queue == *old {
            return Ok(());
        }
        self.save(&queue)?;
        queues.insert(account.id.clone(), queue);
        Ok(())
    }

    /// Drop any pre-existing items loaded from disk that already exceeded `MAX_ATTEMPTS`.
    fn prune_exhausted(&self, account: &Account) -> Result<usize> {
        let mut queues = self.queues.lock().unwrap();
        let Some(old) = queues
            .get(&account.id)
            .filter(|q| q.epoch == account.receive_epoch)
        else {
            return Ok(0);
        };
        if !old.pending.iter().any(|p| p.attempts >= MAX_ATTEMPTS) {
            return Ok(0);
        }
        let mut queue = old.clone();
        let before = queue.pending.len();
        queue.pending.retain(|p| p.attempts < MAX_ATTEMPTS);
        let dropped = before - queue.pending.len();
        self.save(&queue)?;
        queues.insert(account.id.clone(), queue);
        Ok(dropped)
    }

    /// Record the result of one download attempt; returns `true` if the item was
    /// dropped from `pending` after hitting its retry cap.
    fn record_attempt(&self, source: &MessageRef, outcome: AttemptOutcome) -> Result<bool> {
        let mut queues = self.queues.lock().unwrap();
        let Some(old) = queues.get(&source.account_id) else {
            return Ok(false);
        };
        let mut queue = old.clone();
        let mut dropped = false;
        match outcome {
            AttemptOutcome::Succeeded => {
                queue.pending.retain(|p| &p.source != source);
            }
            AttemptOutcome::TransientFailure | AttemptOutcome::PermanentFailure => {
                let limit = match outcome {
                    AttemptOutcome::PermanentFailure => MAX_PERMANENT_ATTEMPTS,
                    AttemptOutcome::TransientFailure => MAX_ATTEMPTS,
                    AttemptOutcome::Succeeded => unreachable!(),
                };
                if let Some(pos) = queue.pending.iter().position(|p| &p.source == source) {
                    let next_attempts = queue.pending[pos].attempts.saturating_add(1);
                    if next_attempts >= limit {
                        queue.pending.remove(pos);
                        dropped = true;
                    } else {
                        queue.pending[pos].attempts = next_attempts;
                        queue.pending[pos].retry_at =
                            chrono::Utc::now().timestamp_millis() + retry_delay_ms(next_attempts);
                    }
                }
            }
        }
        if queue == *old {
            return Ok(dropped);
        }
        self.save(&queue)?;
        queues.insert(source.account_id.clone(), queue);
        Ok(dropped)
    }

    #[cfg(test)]
    fn finished(&self, source: &MessageRef, failed: bool) -> Result<()> {
        let outcome = if failed {
            AttemptOutcome::TransientFailure
        } else {
            AttemptOutcome::Succeeded
        };
        self.record_attempt(source, outcome).map(|_| ())
    }

    fn wake(&self, id: &str) {
        if let Some(worker) = self.workers.lock().unwrap().get(id) {
            worker.wake.notify_one();
        }
    }

    /// Idempotent: another arrival never aborts an in-progress large download.
    pub fn start(self: &Arc<Self>, app: &AppHandle, id: &str) {
        let mut workers = self.workers.lock().unwrap();
        if let Some(worker) = workers.get(id).filter(|w| !w.task.inner().is_finished()) {
            worker.wake.notify_one();
            return;
        }
        let wake = Arc::new(Notify::new());
        let manager = self.clone();
        let (app, id, worker_wake) = (app.clone(), id.to_string(), wake.clone());
        let worker_id = id.clone();
        let task = tauri::async_runtime::spawn(async move {
            manager.run(app, worker_id, worker_wake).await;
        });
        workers.insert(id, Worker { wake, task });
    }

    pub fn stop(&self, id: &str) {
        if let Some(worker) = self.workers.lock().unwrap().remove(id) {
            worker.task.abort();
        }
    }

    fn observed_upper_for(&self, id: &str) -> Option<(u64, u32, u32)> {
        self.observed_upper.lock().unwrap().get(id).copied()
    }

    async fn run(self: Arc<Self>, app: AppHandle, id: String, wake: Arc<Notify>) {
        let mut blocked_revision: Option<(u64, u64)> = None;
        loop {
            let Some(state) = app.try_state::<crate::AppState>() else {
                return;
            };
            let Ok(account) = state.configured_account(&id) else {
                return;
            };
            if account.receive_protocol != ReceiveProtocol::Imap {
                return;
            }
            if blocked_revision
                .is_some_and(|rev| rev != (account.receive_epoch, account.connection_revision))
            {
                blocked_revision = None;
            }
            if let Ok(dropped) = self.prune_exhausted(&account)
                && dropped > 0
            {
                eprintln!("新邮件后台缓存已清理 {dropped} 封超过重试上限的历史待缓存项");
            }
            let queue = self.snapshot(&account);
            match decide_idle_action(
                account.body_cache.enabled,
                queue.as_ref(),
                self.observed_upper_for(&id),
                blocked_revision,
                account.receive_epoch,
                account.connection_revision,
                chrono::Utc::now().timestamp_millis(),
            ) {
                IdleAction::BlockedUntilRevisionChange
                | IdleAction::WaitDisabledOrBaseline
                | IdleAction::ParkUntilWake => {
                    wake.notified().await;
                    continue;
                }
                IdleAction::WaitRetry(delay) => {
                    wait(&wake, delay).await;
                    continue;
                }
                IdleAction::ConnectNow => {}
            }
            let result = self.run_connected(&app, &account, &wake).await;
            if let Err(error) = result {
                if crate::proxy::is_non_retryable_auth_or_config(&error) {
                    eprintln!(
                        "新邮件后台缓存因认证或代理配置失败已暂停（等待配置更新）：{error:#}"
                    );
                    blocked_revision = Some((account.receive_epoch, account.connection_revision));
                    continue;
                }
                eprintln!("新邮件后台缓存稍后重试：{error:#}");
                // New mail cannot reset connection-error backoff and hammer a
                // server which has refused this optional background connection,
                // while account config/proxy repair wakes immediately.
                wait_retry_or_revision_changed(
                    &app,
                    &id,
                    (account.receive_epoch, account.connection_revision),
                    &wake,
                    RETRY,
                )
                .await;
            }
        }
    }

    async fn run_connected(
        &self,
        app: &AppHandle,
        account: &Account,
        _wake: &Notify,
    ) -> Result<()> {
        wait_idle(app, account, None).await?;
        let state = app.state::<crate::AppState>();
        let (login_account, secrets) = state.account(&account.id)?;
        ensure!(
            login_account.receive_epoch == account.receive_epoch
                && login_account.connection_revision == account.connection_revision,
            "邮箱配置已经更新"
        );
        let Some(store) = state.body_store() else {
            anyhow::bail!("本地缓存不可用");
        };
        let mut session =
            imap::login_with_proxy(account, &secrets.password, secrets.proxy_password()).await?;
        session.get_mut().set_download_timeout(true);
        loop {
            wait_idle(app, account, None).await?;
            let boundary = checked_boundary(&mut session, INBOX).await?;
            current(app, account)?;
            let queue = self.snapshot(account).context("新邮件队列已更新")?;
            ensure!(
                queue.validity == boundary.uid_validity,
                "收件箱代际已更新，等待收信连接确认"
            );
            self.observed_upper.lock().unwrap().insert(
                account.id.clone(),
                (
                    account.receive_epoch,
                    boundary.uid_validity,
                    boundary.last_uid,
                ),
            );
            if boundary.last_uid > queue.highwater {
                let uids =
                    checked_search(&mut session, queue.highwater + 1, boundary.last_uid).await?;
                // Persist every confirmed UID before querying per-mail metadata.
                // A server omitting SIZE or INTERNALDATE must not make discovery
                // silently jump past a message that still needs downloading.
                let arrivals: Vec<_> = uids.into_iter().map(|uid| (uid, 0)).collect();
                current(app, account)?;
                self.discovered(account, boundary.uid_validity, boundary.last_uid, &arrivals)?;
            }
            let next = self.snapshot(account).and_then(|q| {
                q.pending
                    .into_iter()
                    .find(|p| p.retry_at <= chrono::Utc::now().timestamp_millis())
            });
            let Some(pending) = next else {
                // Close the optional connection while idle, freeing its slot for
                // other devices and foreground readers. The outer loop parks on
                // `wake` without polling IMAP every 30s.
                drop(session);
                return Ok(());
            };
            let result = download(app, account, &store, &mut session, &pending).await;
            match result {
                Ok(()) => {
                    self.record_attempt(&pending.source, AttemptOutcome::Succeeded)?;
                }
                Err(error) => {
                    if current_source(app, account, &pending.source).is_err()
                        || crate::proxy::is_non_retryable_auth_or_config(&error)
                    {
                        return Err(error);
                    }
                    let is_conn = crate::download_protocol::connection_problem(&error);
                    let outcome = if is_conn {
                        AttemptOutcome::TransientFailure
                    } else {
                        AttemptOutcome::PermanentFailure
                    };
                    let dropped = self.record_attempt(&pending.source, outcome)?;
                    if dropped {
                        eprintln!(
                            "新邮件后台缓存重试已达上限，放弃缓存该封邮件（uid={}）：{error:#}",
                            pending.source.uid
                        );
                    }
                    if is_conn {
                        return Err(error);
                    }
                }
            }
        }
    }
}

async fn wait(wake: &Notify, delay: Duration) {
    tokio::select! { _ = wake.notified() => {}, _ = tokio::time::sleep(delay) => {} }
}

async fn wait_retry_or_revision_changed(
    app: &AppHandle,
    id: &str,
    revision: (u64, u64),
    wake: &Notify,
    delay: Duration,
) {
    let deadline = tokio::time::Instant::now() + delay;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => return,
            _ = wake.notified() => {
                let Some(state) = app.try_state::<crate::AppState>() else {
                    return;
                };
                let Ok(latest) = state.configured_account(id) else {
                    return;
                };
                if !latest.body_cache.enabled
                    || (latest.receive_epoch, latest.connection_revision) != revision
                {
                    return;
                }
            }
        }
    }
}

fn current(app: &AppHandle, account: &Account) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let latest = state.configured_account(&account.id)?;
    ensure!(
        latest.connection_revision == account.connection_revision
            && latest.receive_epoch == account.receive_epoch
            && latest.body_cache.enabled,
        "邮箱配置已更新或后台缓存已关闭"
    );
    Ok(())
}

fn current_source(app: &AppHandle, account: &Account, source: &MessageRef) -> Result<()> {
    current(app, account)?;
    ensure!(
        app.state::<crate::AppState>()
            .known_body_validity(&account.id, INBOX)
            .is_none_or(|validity| validity == source.uid_validity),
        "收件箱代际已更新"
    );
    Ok(())
}

async fn wait_idle(
    app: &AppHandle,
    account: &Account,
    leader: Option<&crate::body_download::FlightLeader>,
) -> Result<()> {
    loop {
        current(app, account)?;
        if leader.is_some_and(|l| l.is_promoted()) {
            return Ok(());
        }
        let state = app.state::<crate::AppState>();
        let bulk_active = state
            .bulk_downloads
            .lock()
            .unwrap()
            .get(&account.id)
            .is_some_and(|task| task.status.is_active());
        let auto_active = state
            .auto_downloads
            .lock()
            .unwrap()
            .get(&account.id)
            .is_some_and(|s| matches!(s.state.as_str(), "downloading" | "running" | "starting"));
        if state.turns.idle_for(&account.id) >= crate::cache_warm::IDLE_AFTER_OPEN
            && !state.lanes.reader_busy(&account.id)
            && !bulk_active
            && !auto_active
        {
            return Ok(());
        }
        if let Some(leader) = leader {
            tokio::select! {
                _ = leader.promoted() => return Ok(()),
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        } else {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

async fn metadata<T: crate::lanes::Stream>(
    session: &mut async_imap::Session<T>,
    uids: &[u32],
) -> Result<Vec<(u32, u32, i64)>> {
    if uids.is_empty() {
        return Ok(Vec::new());
    }
    let responses = timeout(
        OP_TIMEOUT,
        checked_command(
            session,
            &format!(
                "UID FETCH {} (UID RFC822.SIZE INTERNALDATE)",
                imap::uid_set(uids)
            ),
        ),
    )
    .await
    .context("查询新邮件大小超时")??;
    let wanted: HashSet<_> = uids.iter().copied().collect();
    let mut found: HashMap<u32, (Option<u32>, i64)> = HashMap::new();
    for response in responses {
        if let ArchiveData::Message {
            uid: Some(uid),
            size,
            date,
            ..
        } = response
        {
            if !wanted.contains(&uid) {
                continue;
            }
            let value = found.entry(uid).or_default();
            if let Some(size) = size {
                ensure!(
                    value.0.is_none_or(|previous| previous == size),
                    "服务器返回的邮件大小冲突"
                );
                value.0 = Some(size);
            }
            if date != 0 {
                value.1 = date;
            }
        }
    }
    ensure!(
        found.values().all(|(size, _)| size.is_some()),
        "服务器未确认新邮件大小"
    );
    let mut result: Vec<_> = found
        .into_iter()
        .filter_map(|(uid, (size, date))| size.map(|size| (uid, size, date)))
        .collect();
    result.sort_unstable_by_key(|m| m.0);
    Ok(result)
}

async fn download(
    app: &AppHandle,
    account: &Account,
    store: &Arc<BodyStore>,
    session: &mut Imap,
    pending: &Pending,
) -> Result<()> {
    let source = &pending.source;
    current_source(app, account, source)?;
    let namespace = crate::mail_ref::namespace(&account.id, account.receive_epoch);
    let cached = {
        let store = store.clone();
        let ns = namespace.clone();
        let validity = source.uid_validity;
        tokio::task::spawn_blocking(move || store.cached_uids(&ns, INBOX, validity)).await?
    };
    if cached.contains(&source.uid) {
        return Ok(());
    }
    if let Some(archives) = app.state::<crate::AppState>().archives() {
        let ns = namespace.clone();
        let validity = source.uid_validity;
        let uid = source.uid;
        let candidates = std::collections::BTreeSet::from([uid]);
        let already_archived = archives
            .scan_within(&namespace, Duration::from_secs(3), move |a| {
                Some(a.uids(&ns, INBOX, validity, &candidates, Duration::from_secs(2)))
            })
            .await
            .is_some_and(|found| found.contains(&uid));
        if already_archived {
            return Ok(());
        }
    }
    let leader = match store.singleflight().acquire(
        &namespace,
        INBOX,
        source.uid_validity,
        source.uid,
        false,
    ) {
        crate::body_download::FlightRole::Leader(leader) => leader,
        crate::body_download::FlightRole::Follower(follower) => {
            let _ = follower.wait().await;
            return Ok(());
        }
    };
    let info = metadata(session, &[source.uid]).await?;
    let Some(&(_, size, date)) = info.first() else {
        ensure!(
            checked_search(session, source.uid, source.uid)
                .await?
                .is_empty(),
            "服务器没有返回仍存在邮件的缓存信息"
        );
        return Ok(());
    };
    if size as usize > MAX_FILE || !store.background_allowed(&namespace, date) {
        return Ok(());
    }
    let ticket = store.begin_write(&namespace, CacheOrigin::Background);
    let resume = {
        let store = store.clone();
        let ns = namespace.clone();
        let source = source.clone();
        let ticket = ticket.clone();
        tokio::task::spawn_blocking(move || {
            let resume = store.load_resume(&ns, INBOX, source.uid_validity, source.uid);
            if resume
                .as_ref()
                .is_some_and(|r| r.total != size || r.raw.len() > size as usize)
            {
                let _ =
                    store.clear_resume_with_ticket(&ticket, INBOX, source.uid_validity, source.uid);
                None
            } else {
                resume
            }
        })
        .await?
    };
    let resumed_bytes = resume.as_ref().map_or(0, |r| r.raw.len() as u64);
    leader.report_progress(resumed_bytes, Some(size), resumed_bytes);
    wait_idle(app, account, Some(&leader)).await?;
    let leader_ref = &leader;
    let fetched = crate::body_download::fetch_controlled(
        session,
        source.uid,
        true,
        resume,
        Some(MAX_FILE),
        |total, received, offset, bytes| {
            let date = if received == 0 { date } else { received };
            let next_received = (offset + bytes.len()) as u64;
            leader_ref.report_progress(next_received, Some(total), resumed_bytes);
            let (store, ticket, source) = (store.clone(), ticket.clone(), source.clone());
            async move {
                current_source(app, account, &source)?;
                let gate = app.state::<crate::AppState>().account_gate(&account.id);
                let _guard = gate.read().await;
                current_source(app, account, &source)?;
                let written = tokio::task::spawn_blocking(move || {
                    store.append_resume_with_ticket(
                        &ticket,
                        INBOX,
                        source.uid_validity,
                        source.uid,
                        total,
                        date,
                        offset,
                        &bytes,
                    )
                })
                .await??;
                ensure!(written, "缓存已清理，停止旧的后台下载");
                drop(_guard);
                wait_idle(app, account, Some(leader_ref)).await
            }
        },
    )
    .await;
    // Keep confirmed ranges on connection failure. A rejected offset/size must
    // not strand this identity in a permanent retry against the same bad bytes.
    if let Err(error) = &fetched {
        if !crate::download_protocol::connection_problem(error)
            && current(app, account).is_ok()
            && store.ticket_valid(&ticket, date)
        {
            let (store, ticket, source) = (store.clone(), ticket.clone(), source.clone());
            tokio::task::spawn_blocking(move || {
                store.clear_resume_with_ticket(&ticket, INBOX, source.uid_validity, source.uid)
            })
            .await??;
        }
    }
    let (raw_arc, received) = leader.finish(fetched)?;
    let received = if received == 0 { date } else { received };
    // Recheck the selected generation and UID after downloading, before a
    // complete cache file becomes visible. BODY.PEEK never marks mail read.
    let boundary = checked_boundary(session, INBOX).await?;
    if boundary.uid_validity != source.uid_validity
        || checked_search(session, source.uid, source.uid)
            .await?
            .is_empty()
    {
        return Ok(());
    }
    let gate = app.state::<crate::AppState>().account_gate(&account.id);
    let _guard = gate.read().await;
    current_source(app, account, source)?;
    let search_index = app.state::<crate::AppState>().search_index.clone().ok();
    let (store, source) = (store.clone(), source.clone());
    tokio::task::spawn_blocking(move || -> Result<()> {
        let needed = (raw_arc.len() as u64).saturating_add(8);
        if store.room(&ticket.account) < needed {
            let limit = store
                .usage(&ticket.account)
                .1
                .saturating_add(store.room(&ticket.account));
            let flags = search_index
                .as_ref()
                .map(|idx| idx.important_flags_by_folder_hash(&ticket.account))
                .unwrap_or_default();
            store.prune_weighted(
                &ticket.account,
                None,
                (limit / 10 * 9).saturating_sub(needed),
                |fh, v, u| {
                    flags
                        .get(&(fh.to_string(), v, u))
                        .copied()
                        .unwrap_or((true, false))
                },
            );
        }
        publish_download(&store, &ticket, &source, &raw_arc, received)?;
        if let Some(index) = search_index {
            let _ = index.index_full_body(&source, &raw_arc);
        }
        Ok(())
    })
    .await??;
    Ok(())
}

fn publish_download(
    store: &BodyStore,
    ticket: &crate::body_store::CacheWriteTicket,
    source: &MessageRef,
    raw: &[u8],
    date: i64,
) -> Result<()> {
    if store.put_with_ticket(ticket, INBOX, source.uid_validity, source.uid, raw, date)? {
        store.clear_resume_with_ticket(ticket, INBOX, source.uid_validity, source.uid)?;
        return Ok(());
    }
    // Cleanup/deletion revokes all old tickets for the namespace. A newer mail
    // outside the cleanup range must stay queued and retry with a new ticket.
    ensure!(
        !store.background_allowed(&ticket.account, date)
            || store
                .cached_uids(&ticket.account, INBOX, source.uid_validity)
                .contains(&source.uid),
        "缓存写入被并发清理打断，将保留新邮件并重试"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[test]
    fn cleanup_of_older_mail_does_not_drop_a_new_arrivals_final_publication() {
        let root = tempfile::tempdir().unwrap();
        let store = BodyStore::new(root.path().join("bodies"), 1_000_000);
        let source = summary(11).message_ref().unwrap();
        let ticket = store.begin_write("test", CacheOrigin::Background);
        store
            .cleanup_with("test", Some(100), 300, |_| Ok(Default::default()))
            .unwrap();
        assert!(publish_download(&store, &ticket, &source, b"new mail", 200).is_err());
        assert!(store.cached_uids("test", INBOX, 7).is_empty());
        assert!(
            publish_download(&store, &ticket, &source, b"old mail", 50).is_ok(),
            "cleaned dates may leave the queue"
        );
        let ticket = store.begin_write("test", CacheOrigin::Background);
        publish_download(&store, &ticket, &source, b"new mail", 200).unwrap();
        assert_eq!(store.get("test", INBOX, 7, 11).unwrap().0, b"new mail");
    }

    async fn scripted(
        response: &'static str,
        status: &'static str,
    ) -> async_imap::Session<tokio::io::DuplexStream> {
        let (client, server) = tokio::io::duplex(8192);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            for (data, status) in [("", "OK login"), (response, status)] {
                let mut command = String::new();
                server.read_line(&mut command).await.unwrap();
                let tag = command.split_whitespace().next().unwrap();
                server
                    .write_all(format!("{data}{tag} {status}\r\n").as_bytes())
                    .await
                    .unwrap();
            }
        });
        async_imap::Client::new(client)
            .login("test", "pw")
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn metadata_uses_only_confirmed_matching_uid_attributes() {
        let mut session = scripted(
            concat!(
                "* 1 FETCH (UID 7 FLAGS (\\Seen))\r\n",
                "* 2 FETCH (UID 8 RFC822.SIZE 999)\r\n",
                "* 1 FETCH (UID 7 RFC822.SIZE 29884416)\r\n",
                "* 1 FETCH (UID 7 INTERNALDATE \"02-Jan-2025 03:04:05 +0000\")\r\n"
            ),
            "OK metadata",
        )
        .await;
        let result = metadata(&mut session, &[7]).await.unwrap();
        assert_eq!(result, vec![(7, 29_884_416, 1_735_787_045_000)]);
        assert!(
            result[0].1 as usize <= MAX_FILE,
            "28.5 MiB arrivals bypass the history limit"
        );
        for (response, status) in [
            ("* 1 FETCH (UID 7 FLAGS (\\Seen))\r\n", "OK incomplete"),
            ("* 1 FETCH (UID 7 RFC822.SIZE 100)\r\n", "NO refused"),
        ] {
            let mut session = scripted(response, status).await;
            assert!(metadata(&mut session, &[7]).await.is_err());
        }
    }

    #[tokio::test]
    async fn new_arrival_does_not_abort_an_existing_worker() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 10).unwrap();
        let task = tauri::async_runtime::spawn(std::future::pending::<()>());
        manager.workers.lock().unwrap().insert(
            account.id.clone(),
            Worker {
                wake: Arc::new(Notify::new()),
                task,
            },
        );
        manager.enqueue(&account, &[summary(11)]).unwrap();
        assert!(
            !manager.workers.lock().unwrap()[&account.id]
                .task
                .inner()
                .is_finished()
        );
        manager.stop(&account.id);
    }

    fn account() -> Account {
        serde_json::from_value(serde_json::json!({"id":"test", "kind":"custom", "email":"test@example.invalid",
            "name":"Test", "imapHost":"example.invalid", "imapPort":993, "smtpHost":"example.invalid", "smtpPort":465})).unwrap()
    }

    fn summary(uid: u32) -> Summary {
        Summary {
            account_id: "test".into(),
            receive_epoch: 1,
            uid_validity: 7,
            folder: INBOX.into(),
            uid,
            date: 1234,
            ..Summary::default()
        }
    }

    #[test]
    fn first_snapshot_is_a_baseline_and_restart_preserves_unfinished_new_mail() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 800).unwrap();
        assert!(manager.snapshot(&account).unwrap().pending.is_empty());
        manager
            .enqueue(&account, &[summary(801), summary(801)])
            .unwrap();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 950).unwrap();
        let q = manager.snapshot(&account).unwrap();
        assert_eq!(
            q.highwater, 800,
            "latest first page must not skip shutdown arrivals"
        );
        assert_eq!(q.pending.len(), 1);
        assert_eq!(q.pending[0].source.uid, 801);
    }

    #[test]
    fn discovery_persists_every_offline_arrival_and_deduplicates_the_fresh_hook() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 10).unwrap();
        manager.enqueue(&account, &[summary(250)]).unwrap();
        let arrivals: Vec<_> = (11..=350).map(|uid| (uid, 1234)).collect();
        manager.discovered(&account, 7, 350, &arrivals).unwrap();
        let restarted = Manager::new(dir.path().to_owned());
        restarted.observe_boundary(&account, 7, 350).unwrap();
        let q = restarted.snapshot(&account).unwrap();
        assert_eq!(q.pending.len(), 340);
        assert_eq!(q.highwater, 350);
    }

    #[test]
    fn epochs_and_uidvalidity_reset_baseline_without_reusing_pending_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = account();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 10).unwrap();
        manager.enqueue(&account, &[summary(11)]).unwrap();
        manager.observe_boundary(&account, 8, 100).unwrap();
        manager.enqueue(&account, &[summary(12)]).unwrap();
        assert!(manager.snapshot(&account).unwrap().pending.is_empty());
        account.receive_epoch = 2;
        manager.observe_boundary(&account, 7, 500).unwrap();
        assert_eq!(manager.snapshot(&account).unwrap().highwater, 500);
        assert!(manager.discovered(&account, 8, 600, &[(600, 1)]).is_err());
    }

    #[test]
    fn failed_publication_does_not_advance_the_memory_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().join("queue"));
        manager.observe_boundary(&account, 7, 10).unwrap();
        fs::remove_dir_all(&manager.dir).unwrap();
        fs::write(&manager.dir, b"blocked directory").unwrap();
        assert!(manager.discovered(&account, 7, 20, &[(20, 1)]).is_err());
        assert_eq!(manager.snapshot(&account).unwrap().highwater, 10);
    }

    #[test]
    fn disabled_arrivals_do_not_build_a_surprise_history_queue() {
        let dir = tempfile::tempdir().unwrap();
        let mut account = account();
        let manager = Manager::new(dir.path().to_owned());
        account.body_cache.enabled = false;
        manager.observe_boundary(&account, 7, 10).unwrap();
        manager.enqueue(&account, &[summary(11)]).unwrap();
        account.body_cache.enabled = true;
        manager.observe_boundary(&account, 7, 11).unwrap();
        let q = manager.snapshot(&account).unwrap();
        assert_eq!(q.highwater, 11);
        assert!(q.pending.is_empty());
    }

    #[test]
    fn failures_back_off_without_removing_the_restart_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 10).unwrap();
        manager
            .enqueue(&account, &[summary(11), summary(12)])
            .unwrap();
        let source = summary(11).message_ref().unwrap();
        manager.finished(&source, true).unwrap();
        let q = manager.snapshot(&account).unwrap();
        assert_eq!(q.pending.len(), 2);
        assert!(q.pending[0].retry_at > chrono::Utc::now().timestamp_millis());
        assert_eq!(q.pending[1].retry_at, 0);
        manager.finished(&source, false).unwrap();
        assert_eq!(manager.snapshot(&account).unwrap().pending.len(), 1);
    }

    #[test]
    fn idle_action_circuits_auth_failures_and_parks_without_30s_polling() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 10).unwrap();
        let empty_q = manager.snapshot(&account).unwrap();

        assert_eq!(
            decide_idle_action(
                true,
                Some(&empty_q),
                manager.observed_upper_for(&account.id),
                None,
                1,
                1,
                1_000,
            ),
            IdleAction::ParkUntilWake
        );

        // Auth/config failure blocks until connection_revision or receive_epoch increments
        assert_eq!(
            decide_idle_action(
                true,
                Some(&empty_q),
                Some((1, 7, 25)),
                Some((1, 1)),
                1,
                1,
                1_000,
            ),
            IdleAction::BlockedUntilRevisionChange
        );
        assert_eq!(
            decide_idle_action(true, Some(&empty_q), Some((1, 7, 25)), None, 1, 2, 1_000,),
            IdleAction::ConnectNow
        );

        manager.enqueue(&account, &[summary(11)]).unwrap();
        let source = summary(11).message_ref().unwrap();
        manager.finished(&source, true).unwrap();
        let backed_off = manager.snapshot(&account).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        assert!(matches!(
            decide_idle_action(
                true,
                Some(&backed_off),
                Some((1, 7, 10)),
                None,
                1,
                1,
                now_ms,
            ),
            IdleAction::WaitRetry(_)
        ));
    }

    #[test]
    fn noop_observe_boundary_and_empty_enqueue_skip_disk_writes() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().join("queue"));
        manager.observe_boundary(&account, 7, 50).unwrap();
        manager.enqueue(&account, &[summary(51)]).unwrap();
        let queue_path = manager.path(&account.id);
        assert!(queue_path.exists());

        // Block the backing directory so any unexpected save() call fails immediately.
        fs::remove_dir_all(&manager.dir).unwrap();
        fs::write(&manager.dir, b"blocked").unwrap();

        // Identical boundary, empty/duplicate enqueue, and no-op discovered must perform zero disk writes.
        manager.observe_boundary(&account, 7, 50).unwrap();
        manager.observe_boundary(&account, 7, 60).unwrap();
        manager.enqueue(&account, &[]).unwrap();
        manager.enqueue(&account, &[summary(51)]).unwrap();
        manager.discovered(&account, 7, 50, &[]).unwrap();
    }

    #[test]
    fn retry_caps_drop_transient_permanent_and_preexisting_exhausted_items() {
        let dir = tempfile::tempdir().unwrap();
        let account = account();
        let manager = Manager::new(dir.path().to_owned());
        manager.observe_boundary(&account, 7, 10).unwrap();
        manager
            .enqueue(&account, &[summary(11), summary(12)])
            .unwrap();

        // Permanent failure drops on the MAX_PERMANENT_ATTEMPTS-th failure.
        let perm = summary(11).message_ref().unwrap();
        for attempt in 1..MAX_PERMANENT_ATTEMPTS {
            let dropped = manager
                .record_attempt(&perm, AttemptOutcome::PermanentFailure)
                .unwrap();
            assert!(!dropped, "should retry on permanent attempt {attempt}");
        }
        assert!(
            manager
                .record_attempt(&perm, AttemptOutcome::PermanentFailure)
                .unwrap(),
            "must drop on attempt {MAX_PERMANENT_ATTEMPTS}"
        );
        assert!(
            manager
                .snapshot(&account)
                .unwrap()
                .pending
                .iter()
                .all(|p| p.source != perm)
        );

        // Transient failure backs off and drops on MAX_ATTEMPTS.
        let trans = summary(12).message_ref().unwrap();
        assert_eq!(retry_delay_ms(1), 60_000);
        assert_eq!(retry_delay_ms(5), 900_000);
        assert_eq!(retry_delay_ms(7), 3_600_000);
        assert_eq!(retry_delay_ms(11), 3_600_000);
        for attempt in 1..MAX_ATTEMPTS {
            let dropped = manager
                .record_attempt(&trans, AttemptOutcome::TransientFailure)
                .unwrap();
            assert!(!dropped, "should retry on transient attempt {attempt}");
        }
        assert!(
            manager
                .record_attempt(&trans, AttemptOutcome::TransientFailure)
                .unwrap(),
            "must drop on attempt {MAX_ATTEMPTS}"
        );
        assert!(manager.snapshot(&account).unwrap().pending.is_empty());

        // Pre-existing stuck file (e.g., attempts=140 from older builds) is pruned immediately.
        let stuck = Queue {
            version: 1,
            account: account.id.clone(),
            epoch: account.receive_epoch,
            validity: 7,
            highwater: 20,
            pending: vec![Pending {
                source: summary(21).message_ref().unwrap(),
                date: 1234,
                attempts: 140,
                retry_at: 0,
            }],
        };
        manager.save(&stuck).unwrap();
        let reloaded = Manager::new(dir.path().to_owned());
        reloaded.observe_boundary(&account, 7, 20).unwrap();
        assert_eq!(reloaded.prune_exhausted(&account).unwrap(), 1);
        assert!(reloaded.snapshot(&account).unwrap().pending.is_empty());
    }
}
