//! 后台同步：每个账号保持一条常驻 IMAP 连接盯着收件箱，优先用 IDLE 让服务器主动推送。
//! 断线指数退避重连，系统睡眠唤醒后立即重连，密码错误直接停止（避免触发风控）。

#[cfg(test)]
#[path = "sync_folder_tests.rs"]
mod folder_tests;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    time::timeout,
};

use crate::{
    config::{Account, ReceiveProtocol},
    imap::{self, FlagState, Imap, OP_TIMEOUT, Summary},
};

const INBOX: &str = "INBOX";
/// 支持 IDLE 时，最多等这么久就主动检查一次新邮件。
///
/// 服务器正常会立刻推送 EXISTS；但部分邮箱会保持 IDLE 连接却不及时推送，
/// 而 `wait_with_timeout` 的计时器又会被服务器的 `* OK` 保活不断重置，
/// 所以这里用一层不受保活影响的硬超时（5 分钟），避免每 30s 反复进出 IDLE。
const IDLE_FALLBACK: Duration = Duration::from_secs(300);
/// 兜底检查只拉新邮件；已读/星标/未读数每这么多次兜底做一次完整同步（约 15 分钟）。
const IDLE_FULL_SYNC_EVERY: u32 = 3;
/// 额外监听文件夹在无新事件时的最小检查间隔（手动收取与首次连接不受限）。
const EXTRA_FOLDER_INTERVAL: Duration = Duration::from_secs(120);
/// 不支持 IDLE 时的轮询间隔（静默周期只查新邮件，定期或有服务端推送时再做完整状态同步）
const POLL: Duration = Duration::from_secs(30);
/// 非 IDLE 轮询每这么多次做一次完整标记/未读同步（约 2 分钟）。
const POLL_FULL_SYNC_EVERY: u32 = 4;
/// POP3 每次检查都要重新登录（会话内看不到新邮件），间隔放长以免触发登录风控
const POP3_POLL: Duration = Duration::from_secs(60);
/// 滑动收紧 `cursor.min_uid` 的阈值与保留窗口大小（避免长连接运行数天后每次 FETCH 范围无限扩张）。
const MIN_UID_SLIDE_TRIGGER: usize = 250;
const MIN_UID_SLIDE_KEEP: usize = 150;
/// 10 分钟内掉线达到阈值即视为重连风暴，即使单次在线超过 60 秒也不重置退避。
const RECONNECT_STORM_WINDOW: Duration = Duration::from_secs(10 * 60);
const RECONNECT_STORM_THRESHOLD: usize = 3;
const RECONNECT_HEALTHY_UPTIME: Duration = Duration::from_secs(60);
const RECONNECT_STORM_STEPS_SECS: [u64; 4] = [5, 15, 30, 60];

/// 「立即收信」请求：收信连接查完后回复这次收到几封新邮件，或失败原因。
pub type CheckReply = oneshot::Sender<std::result::Result<usize, String>>;

/// 把界面的「立即收信」交给对应账号的收信连接：连接自己持有游标，由它检查才不会
/// 和后台同步重复提醒或漏掉邮件。每个账号一个队列，重启收信连接时换成新队列。
/// 按账号独立触发轻量重连唤醒（仅唤醒离线或指定账号，绝不踢断其它健康在线账号的 IDLE 连接）。
#[derive(Clone, Default)]
pub struct AccountWakes(Arc<Mutex<HashMap<String, broadcast::Sender<()>>>>);

impl AccountWakes {
    pub fn register(&self, account_id: &str) -> broadcast::Sender<()> {
        let (tx, _) = broadcast::channel(4);
        self.0
            .lock()
            .unwrap()
            .insert(account_id.to_string(), tx.clone());
        tx
    }

    pub fn wake(&self, account_id: &str) -> bool {
        let tx = self.0.lock().unwrap().get(account_id).cloned();
        tx.is_some_and(|tx| tx.send(()).is_ok())
    }

    pub fn is_listening(&self, account_id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .get(account_id)
            .is_some_and(|tx| tx.receiver_count() > 0)
    }

    pub fn remove(&self, account_id: &str) {
        self.0.lock().unwrap().remove(account_id);
    }
}

struct WakeRx {
    global: broadcast::Receiver<()>,
    account: broadcast::Receiver<()>,
}

impl WakeRx {
    async fn recv_one(rx: &mut broadcast::Receiver<()>) {
        match rx.recv().await {
            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
        }
    }

    async fn recv(&mut self) {
        tokio::select! {
            _ = Self::recv_one(&mut self.global) => {}
            _ = Self::recv_one(&mut self.account) => {}
        }
    }
}

#[derive(Clone, Default)]
pub struct CheckMail(Arc<Mutex<HashMap<String, mpsc::UnboundedSender<CheckReply>>>>);

impl CheckMail {
    /// 收信连接启动时登记，返回它要处理的请求队列（替换掉旧连接的队列）。
    pub fn register(&self, account_id: &str) -> mpsc::UnboundedReceiver<CheckReply> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.0.lock().unwrap().insert(account_id.to_string(), tx);
        rx
    }

    pub fn remove(&self, account_id: &str) {
        self.0.lock().unwrap().remove(account_id);
    }

    /// 请该账号立刻检查新邮件，最多等 `wait`。
    pub async fn ask(
        &self,
        account_id: &str,
        wait: Duration,
    ) -> std::result::Result<usize, String> {
        let tx = self
            .0
            .lock()
            .unwrap()
            .get(account_id)
            .cloned()
            .ok_or("这个账号没有在收信（可能授权码有误），请检查账号设置")?;
        let (reply, answer) = oneshot::channel();
        // 队列关了说明收信连接已经停下（比如授权码错误）
        tx.send(reply)
            .map_err(|_| "这个账号没有在收信（可能授权码有误），请检查账号设置".to_string())?;
        match timeout(wait, answer).await {
            Err(_) => Err("收信超时，请稍后再试".into()),
            Ok(Err(_)) => Err("收信中断，正在重新连接，请稍后再试".into()),
            Ok(Ok(result)) => result,
        }
    }
}

/// 回复这次检查，以及检查期间又排进来的请求（连点几下只查一次）。
fn answer_checks(
    first: CheckReply,
    queue: &mut mpsc::UnboundedReceiver<CheckReply>,
    result: &Result<usize>,
) {
    let answer = || match result {
        Ok(n) => Ok(*n),
        Err(e) => Err(format!("{e:#}")),
    };
    let _ = first.send(answer());
    while let Ok(more) = queue.try_recv() {
        let _ = more.send(answer());
    }
}

/// 推给界面的事件，统一走 "mail" 这一个事件名
#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event<'a> {
    #[serde(rename_all = "camelCase")]
    Status {
        account_id: &'a str,
        state: &'a str,
        detail: String,
    },
    #[serde(rename_all = "camelCase")]
    AutoDownload {
        account_id: &'a str,
        state: &'a str,
        detail: String,
        last_path: Option<String>,
        saved_count: u64,
    },
    #[serde(rename_all = "camelCase")]
    BulkDownload {
        account_id: &'a str,
        #[serde(flatten)]
        status: crate::bulk_download::Status,
    },
    /// 重连后的完整首屏，界面用它替换该账号收件箱
    #[serde(rename_all = "camelCase")]
    Inbox {
        account_id: &'a str,
        messages: Vec<Summary>,
        #[serde(skip_serializing_if = "Option::is_none")]
        flags_revision: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    NewMail {
        account_id: &'a str,
        messages: Vec<Summary>,
        #[serde(skip_serializing_if = "Option::is_none")]
        flags_revision: Option<u64>,
    },
    /// Server-confirmed folder contents changed; the previous complete local list is invalid.
    #[serde(rename_all = "camelCase")]
    FolderChanged {
        account_id: &'a str,
        folder: &'a str,
    },
    /// 已加载范围内（uid >= min_uid）的最新状态；不在列表里的说明已在别处删除
    #[serde(rename_all = "camelCase")]
    Flags {
        account_id: &'a str,
        folder: &'a str,
        uid_validity: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        flags_revision: Option<u64>,
        min_uid: u32,
        items: Vec<FlagState>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        partial: bool,
    },
    #[serde(rename_all = "camelCase")]
    Unread {
        account_id: &'a str,
        count: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        flags_revision: Option<u64>,
    },
    /// 收信规则没能执行（例如目标文件夹已被删除），界面提示用户修改规则
    #[serde(rename_all = "camelCase")]
    RuleError { account_id: &'a str, detail: String },
    /// 本地搜索索引的进度：首次搜索时一边建索引一边返回部分结果
    #[serde(rename_all = "camelCase")]
    SearchIndex {
        account_id: &'a str,
        folder: &'a str,
        indexing: crate::search_index::Progress,
    },
    /// 打开文件夹时后台摘要索引任务结束；失败时保留本地列表并提供重试。
    #[serde(rename_all = "camelCase")]
    ListIndex {
        account_id: &'a str,
        folder: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<&'a str>,
    },
    /// 正在下载的邮件原文已经收到多少字节
    #[serde(rename_all = "camelCase")]
    MessageProgress {
        account_id: &'a str,
        folder: &'a str,
        uid: u32,
        uid_validity: Option<u32>,
        received: u64,
        /// 整封大小（服务器给了才有）
        total: Option<u32>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        resumed: bool,
    },
    /// 大邮件先出的文字版（图片和附件还在下载）
    #[serde(rename_all = "camelCase")]
    MessagePartial {
        account_id: &'a str,
        folder: &'a str,
        uid: u32,
        view: &'a crate::imap::MessageView,
    },
    /// 邮件缓存的占用和后台预热进度
    #[serde(rename_all = "camelCase")]
    BodyCache {
        account_id: &'a str,
        #[serde(flatten)]
        progress: crate::cache_warm::Progress,
    },
}

tokio::task_local! { static CONNECTION: (String, u64, u64); }

pub(crate) async fn connection_scope<F: Future>(account: &Account, future: F) -> F::Output {
    CONNECTION
        .scope(
            (
                account.id.clone(),
                account.connection_revision,
                account.receive_epoch,
            ),
            future,
        )
        .await
}

pub fn emit(app: &AppHandle, ev: Event) {
    let context = CONNECTION.try_with(Clone::clone).ok();
    if let Some(state) = app.try_state::<crate::AppState>() {
        // 持有配置锁到记账/发布完成，避免校验与写入之间发生配置替换。
        let store = context.as_ref().map(|_| state.store.lock().unwrap());
        if let Some((id, revision, epoch)) = &context {
            if !store
                .as_ref()
                .unwrap()
                .get(id)
                .is_some_and(|a| a.connection_revision == *revision && a.receive_epoch == *epoch)
            {
                return;
            }
        }
        state.record(&ev);
        match &ev {
            Event::Inbox { account_id, .. } | Event::NewMail { account_id, .. } => {
                let _ = state.download_wake.send(account_id.to_string());
            }
            _ => {}
        }
        // 校验与状态记账完成后立即释放配置锁，避免在锁内做大 JSON 序列化和 IPC 派发。
        drop(store);
        let mut payload = serde_json::to_value(&ev).unwrap_or_default();
        if let Some((_, revision, epoch)) = &context {
            payload["connectionRevision"] = (*revision).into();
            payload["receiveEpoch"] = (*epoch).into();
        }
        let _ = app.emit("mail", payload);
    } else {
        let _ = app.emit("mail", ev);
    }
}

/// 管理账号断线重连的退避节奏，防止长连接周期性掉线引发高频重连风暴。
struct ReconnectBackoff {
    backoff_secs: u64,
    storm_step: usize,
    recent_drops: VecDeque<Instant>,
}

impl Default for ReconnectBackoff {
    fn default() -> Self {
        Self {
            backoff_secs: 1,
            storm_step: 0,
            recent_drops: VecDeque::new(),
        }
    }
}

impl ReconnectBackoff {
    fn on_clean_restart(&mut self) {
        self.backoff_secs = 1;
        self.storm_step = 0;
        self.recent_drops.clear();
    }

    /// 记录一次断线并返回重连前需要等待的时长；`None` 表示立即重连。
    fn on_drop(&mut self, started: Instant, now: Instant) -> Option<Duration> {
        while self
            .recent_drops
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= RECONNECT_STORM_WINDOW)
        {
            self.recent_drops.pop_front();
        }
        self.recent_drops.push_back(now);
        if self.recent_drops.len() == 1 {
            // 距上次断线已超过 10 分钟窗口：清空过期的风暴档位与退避状态。
            self.backoff_secs = 1;
            self.storm_step = 0;
        }

        let in_storm = self.recent_drops.len() >= RECONNECT_STORM_THRESHOLD;
        let healthy_run = now.saturating_duration_since(started) > RECONNECT_HEALTHY_UPTIME;
        if healthy_run && !in_storm {
            self.backoff_secs = 1;
            self.storm_step = 0;
            return None;
        }
        if in_storm {
            let storm_delay = RECONNECT_STORM_STEPS_SECS[self.storm_step];
            let delay = if healthy_run {
                storm_delay
            } else {
                self.backoff_secs.max(storm_delay)
            };
            self.storm_step = (self.storm_step + 1).min(RECONNECT_STORM_STEPS_SECS.len() - 1);
            self.backoff_secs = if healthy_run {
                delay
            } else {
                (delay * 2).min(60)
            };
            return Some(Duration::from_secs(delay));
        }
        let delay = self.backoff_secs;
        self.backoff_secs = (self.backoff_secs * 2).min(60);
        Some(Duration::from_secs(delay))
    }
}

fn emit_status_if_changed(
    app: &AppHandle,
    account_id: &str,
    cursor: &mut Cursor,
    state: &str,
    detail: String,
) {
    if cursor.should_emit_status(state, &detail) {
        emit(
            app,
            Event::Status {
                account_id,
                state,
                detail,
            },
        );
    }
}

pub async fn watch(
    app: AppHandle,
    acct: Account,
    secrets: crate::credentials::AccountSecrets,
    wake: broadcast::Sender<()>,
    account_wake: broadcast::Sender<()>,
    mut checks: mpsc::UnboundedReceiver<CheckReply>,
) {
    let mut cursor = Cursor::default();
    let mut reconnect = ReconnectBackoff::default();
    loop {
        let mut wake_rx = WakeRx {
            global: wake.subscribe(),
            account: account_wake.subscribe(),
        };
        let started = Instant::now();
        if cursor.should_emit_connecting() {
            emit(
                &app,
                Event::Status {
                    account_id: &acct.id,
                    state: "connecting",
                    detail: String::new(),
                },
            );
        }
        match run(
            &app,
            &acct,
            &secrets,
            &mut cursor,
            &mut wake_rx,
            &mut checks,
        )
        .await
        {
            Ok(()) => {
                reconnect.on_clean_restart();
                continue;
            }
            Err(e) if crate::proxy::is_non_retryable_auth_or_config(&e) => {
                emit_status_if_changed(&app, &acct.id, &mut cursor, "error", format!("{e:#}"));
                return;
            }
            Err(e) => {
                emit_status_if_changed(&app, &acct.id, &mut cursor, "offline", format!("{e:#}"));
            }
        }
        // 用了一段时间才断开（多半是网络抖动）：立即重连；连续失败或 10 分钟内频繁掉线则逐步拉长间隔
        let Some(delay) = reconnect.on_drop(started, Instant::now()) else {
            continue;
        };
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = wake_rx.recv() => {
                reconnect.on_clean_restart();
            }
            // 连不上时手动收信：马上告诉界面，并立即重试连接
            Some(reply) = checks.recv() => {
                let down = Err(anyhow::anyhow!("邮箱暂时连不上，正在重新连接"));
                answer_checks(reply, &mut checks, &down);
                continue;
            }
        }
    }
}

/// Sync connections outlive cache-setting changes. Use the current settings
/// under the config lock while retaining the connection's identity fence.
fn with_cache_account(
    state: &crate::AppState,
    connection: &Account,
    action: impl FnOnce(&Account) -> Result<()>,
) -> Result<()> {
    let store = state.store.lock().unwrap();
    if let Some(current) = current_cache_account(connection, store.get(&connection.id)) {
        action(current)?;
    }
    Ok(())
}

fn current_cache_account<'a>(
    connection: &Account,
    current: Option<&'a Account>,
) -> Option<&'a Account> {
    current.filter(|current| {
        current.id == connection.id
            && current.receive_epoch == connection.receive_epoch
            && current.connection_revision == connection.connection_revision
    })
}

/// 额外提醒的文件夹最多看最后这么多封新邮件（一下子移进来很多时不逐封拉取）。
const FOLDER_NOTIFY_MAX: u32 = 50;
/// 服务器收件时间早于上次检查这么久的，是从别处移进来的旧邮件，不提醒。
const FOLDER_NOTIFY_SLACK_MS: i64 = 10 * 60 * 1000;
/// 记住最近提醒过的收件箱邮件，Gmail 标签里的同一封不再提醒。
const RECENT_INBOX: usize = 200;

/// 额外提醒的文件夹上次检查时的位置。
#[derive(Clone, Copy, Debug, PartialEq)]
struct FolderMark {
    validity: u32,
    next: u32,
    /// 上次确认这个位置的时间（毫秒）
    checked_at: i64,
}

/// 额外提醒的文件夹各自看到哪里了。
#[derive(Clone, Default)]
struct FolderCursors(HashMap<String, FolderMark>);

impl FolderCursors {
    /// 有新邮件时返回上次的位置，拉取成功后再 `commit`；
    /// 第一次看到（或文件夹重建）只记位置，不提醒已有的邮件。
    fn check(&mut self, folder: &str, validity: u32, next: u32, now: i64) -> Option<FolderMark> {
        match self.0.get_mut(folder) {
            Some(mark) if mark.validity == validity && next > mark.next => Some(*mark),
            Some(mark) if mark.validity == validity && next == mark.next => {
                mark.checked_at = now;
                None
            }
            _ => {
                self.commit(folder, validity, next, now);
                None
            }
        }
    }

    fn commit(&mut self, folder: &str, validity: u32, next: u32, now: i64) {
        self.0.insert(
            folder.to_string(),
            FolderMark {
                validity,
                next,
                checked_at: now,
            },
        );
    }

    /// 只保留仍在提醒的文件夹。
    fn keep(&mut self, folders: &[String]) {
        self.0.retain(|f, _| folders.contains(f));
    }
}

/// Retry local updates from rule moves and watched-folder checks independently
/// of the healthy IMAP connection and any already acknowledged MOVE.
#[derive(Default)]
struct PendingFolderChanges {
    sources: HashMap<u32, HashSet<u32>>,
    targets: HashSet<String>,
}

impl PendingFolderChanges {
    fn record(
        &mut self,
        actions: &crate::rules::Actions,
        applied: &crate::rules::Applied,
        validity: u32,
    ) {
        if applied.moved.is_empty() {
            return;
        }
        self.sources
            .entry(validity)
            .or_default()
            .extend(applied.moved.iter().copied());
        if let Some(target) = &actions.move_to {
            self.targets.insert(target.clone());
        }
    }

    fn retry(
        &mut self,
        mut remove_source: impl FnMut(u32, &[u32]) -> Result<bool>,
        mut change_target: impl FnMut(&str) -> Result<bool>,
    ) -> Result<()> {
        let mut failure = None;
        self.sources.retain(|validity, uids| {
            match remove_source(*validity, &uids.iter().copied().collect::<Vec<_>>()) {
                Ok(_) => false,
                Err(error) => {
                    failure.get_or_insert(error);
                    true
                }
            }
        });
        self.targets.retain(|folder| match change_target(folder) {
            Ok(_) => false,
            Err(error) => {
                failure.get_or_insert(error);
                true
            }
        });
        failure.map_or(Ok(()), Err)
    }
}

/// 判断两个文件夹里是不是同一封邮件（Gmail 标签）。
type MailKey = String;

fn mail_key(m: &Summary) -> MailKey {
    imap::mail_identity(m)
}

/// 上一次推送给界面的收件箱标记快照，用于抑制无变化的重复 `Event::Flags`。
#[derive(Clone, Debug, PartialEq, Eq)]
struct PublishedFlags {
    uid_validity: u32,
    min_uid: u32,
    flags_revision: Option<u64>,
    items: Vec<FlagState>,
}

/// 跨重连保留的状态，断线期间到达的邮件在重连后补上。
#[derive(Default)]
struct Cursor {
    uid_validity: u32,
    last_uid: u32,
    min_uid: u32,
    /// 连续兜底检查的次数，用于定期插入一次完整的标记/未读同步。
    idle_fallbacks: u32,
    /// 非 IDLE 模式下连续静默轮询的次数，达到 `POLL_FULL_SYNC_EVERY` 时触发完整状态同步。
    poll_ticks: u32,
    pop3_initialized: bool,
    pop3_uidls: HashSet<String>,
    folders: FolderCursors,
    folder_changes: PendingFolderChanges,
    /// A local handoff failure keeps the source visible and retries its rules
    /// without consuming the network-failure budget or reconnecting IMAP.
    pending_rules: Vec<Summary>,
    /// Keep the source-removal range across reconnects until FLAGS and unread
    /// counts have both been confirmed after a deferred rule operation.
    rule_flags_floor: Option<u32>,
    /// 最近提醒过的收件箱邮件
    recent_inbox: VecDeque<MailKey>,
    /// 上次检查额外提醒文件夹的时间
    last_extra_check: Option<Instant>,
    /// 上次发布给前端的收件箱标记集合
    last_flags: Option<PublishedFlags>,
    /// 上次发布给前端的收件箱未读数及对应 flags_revision
    last_unread: Option<(usize, Option<u64>)>,
    /// 上次发布给前端的连接状态 `(state, detail)`
    last_status: Option<(String, String)>,
}

impl Cursor {
    fn remember_inbox(&mut self, mails: &[Summary]) {
        for m in mails {
            self.recent_inbox.push_back(mail_key(m));
        }
        while self.recent_inbox.len() > RECENT_INBOX {
            self.recent_inbox.pop_front();
        }
    }

    fn reset_published_inbox_state(&mut self) {
        self.last_flags = None;
        self.last_unread = None;
    }

    fn should_emit_status(&mut self, state: &str, detail: &str) -> bool {
        if self
            .last_status
            .as_ref()
            .is_some_and(|(last_state, last_detail)| last_state == state && last_detail == detail)
        {
            return false;
        }
        self.last_status = Some((state.to_owned(), detail.to_owned()));
        true
    }

    /// 已经处于离线重试状态时不切回 `connecting`，避免重复失败时 `offline <-> connecting`
    /// 来回闪烁并破坏相同离线错误的去重。
    fn should_emit_connecting(&mut self) -> bool {
        if self.last_status.as_ref().map(|(s, _)| s.as_str()) == Some("offline") {
            return false;
        }
        self.should_emit_status("connecting", "")
    }

    /// POP3 不携带 `flags_revision`：当服务端 UIDL 集合发生变化（新邮件到达或远程删除）时，
    /// 本地已读/未读修改可能与服务端变化相互抵消导致未读数值恰好相同，必须清除 `last_unread`
    /// 以强制下发权威未读数；静默轮询（UIDL 集合不变）照常抑制重复 `Event::Unread`。
    fn update_pop3_snapshot(&mut self, current: HashSet<String>) {
        if self.pop3_uidls != current {
            self.last_unread = None;
            self.pop3_uidls = current;
        }
    }

    fn should_emit_flags(&self, flags_revision: Option<u64>, items: &[FlagState]) -> bool {
        let unchanged = self.rule_flags_floor.is_none()
            && self.last_flags.as_ref().is_some_and(|p| {
                p.uid_validity == self.uid_validity
                    && p.min_uid == self.min_uid
                    && p.flags_revision == flags_revision
                    && p.items == items
            });
        !unchanged
    }

    fn take_flags_to_emit(
        &mut self,
        flags_revision: Option<u64>,
        items: Vec<FlagState>,
    ) -> Option<Vec<FlagState>> {
        if !self.should_emit_flags(flags_revision, &items) {
            return None;
        }
        self.last_flags = Some(PublishedFlags {
            uid_validity: self.uid_validity,
            min_uid: self.min_uid,
            flags_revision,
            items: items.clone(),
        });
        Some(items)
    }

    fn should_emit_unread(&mut self, count: usize, flags_revision: Option<u64>) -> bool {
        let next = (count, flags_revision);
        if self.last_unread == Some(next) {
            return false;
        }
        self.last_unread = Some(next);
        true
    }

    /// 仅在无延迟规则恢复且窗口超过 250 封时将 `min_uid` 滑动到最后 150 封起点，
    /// 并同步裁剪 `last_flags` 以避免下一轮因范围缩小而误发重复 `Event::Flags`。
    fn maybe_slide_min_uid(&mut self) -> bool {
        if self.rule_flags_floor.is_some() || !self.pending_rules.is_empty() {
            return false;
        }
        let Some(last) = self.last_flags.as_mut() else {
            return false;
        };
        if last.uid_validity != self.uid_validity || last.items.len() <= MIN_UID_SLIDE_TRIGGER {
            return false;
        }
        let new_min = last.items[last.items.len() - MIN_UID_SLIDE_KEEP].uid;
        if new_min <= self.min_uid {
            return false;
        }
        self.min_uid = new_min;
        last.min_uid = new_min;
        last.items.retain(|f| f.uid >= new_min);
        true
    }

    /// 非 IDLE 轮询：手动收取或服务端返回 unsolicited 变更时立即升级为完整同步；
    /// 否则每 `POLL_FULL_SYNC_EVERY` 次静默轮询执行一次完整同步。
    fn next_poll_is_full(&mut self, is_manual: bool, unsolicited_change: bool) -> bool {
        if is_manual || unsolicited_change {
            self.poll_ticks = 0;
            return true;
        }
        self.poll_ticks = self.poll_ticks.wrapping_add(1);
        self.poll_ticks % POLL_FULL_SYNC_EVERY == 0
    }
}

fn unsolicited_needs_full_sync(resp: &async_imap::types::UnsolicitedResponse) -> bool {
    use async_imap::imap_proto::Response;
    use async_imap::types::UnsolicitedResponse;
    match resp {
        UnsolicitedResponse::Exists(_)
        | UnsolicitedResponse::Expunge(_)
        | UnsolicitedResponse::Recent(_) => true,
        UnsolicitedResponse::Other(r) => matches!(
            r.parsed(),
            Response::Fetch(..) | Response::Expunge(_) | Response::Vanished { .. }
        ),
        UnsolicitedResponse::Status { .. } => false,
    }
}

fn drain_unsolicited_needs_full_sync<T>(s: &mut async_imap::Session<T>) -> bool
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let mut escalate = false;
    while let Ok(resp) = s.unsolicited_responses.try_recv() {
        if unsolicited_needs_full_sync(&resp) {
            escalate = true;
        }
    }
    escalate
}

/// 返回需要推给界面的摘要、当前全部 UIDL 和本地未读数。
/// `known` 为空时读取最新一页，否则只读取尚未见过的 UIDL。
async fn pop3_snapshot(
    app: &AppHandle,
    acct: &Account,
    secrets: &crate::credentials::AccountSecrets,
    known: Option<&HashSet<String>>,
) -> Result<(Vec<Summary>, HashSet<String>, usize)> {
    let shared = app.state::<crate::AppState>().pop3_mailbox(&acct.id);
    // 检查新邮件必须重新登录：已有的 POP3 会话看不到之后到达的邮件。
    let mut session = crate::pop3::Session::open_with_proxy(
        shared,
        acct,
        &secrets.password,
        secrets.proxy_password(),
        true,
    )
    .await?;
    let all = session.ids();
    let current: HashSet<String> = all
        .iter()
        .filter_map(|id| session.uidl(*id).map(str::to_string))
        .collect();
    let ids: Vec<u32> = match known {
        None => all[all.len().saturating_sub(imap::PAGE)..].to_vec(),
        Some(known) => all
            .into_iter()
            .filter(|id| session.uidl(*id).is_some_and(|uidl| !known.contains(uidl)))
            .collect(),
    };
    let mut messages = session.summaries(&ids).await?;
    let unread = session.unread();
    session.close().await;
    messages.reverse();
    Ok((messages, current, unread))
}

async fn run_pop3(
    app: &AppHandle,
    acct: &Account,
    secrets: &crate::credentials::AccountSecrets,
    cursor: &mut Cursor,
    wake_rx: &mut WakeRx,
    checks: &mut mpsc::UnboundedReceiver<CheckReply>,
) -> Result<()> {
    let was_initialized = cursor.pop3_initialized;
    let known = cursor.pop3_uidls.clone();
    let Some((first, current, unread)) = (tokio::select! {
        _ = wake_rx.recv() => None,
        res = pop3_snapshot(
            app,
            acct,
            secrets,
            if was_initialized { Some(&known) } else { None },
        ) => Some(res?),
    }) else {
        return Ok(());
    };
    cursor.pop3_initialized = true;
    if was_initialized {
        cursor.update_pop3_snapshot(current);
        if !first.is_empty() {
            notify(app, acct, INBOX, "", &first);
            emit(
                app,
                Event::NewMail {
                    account_id: &acct.id,
                    messages: first,
                    flags_revision: None,
                },
            );
        }
    } else {
        cursor.pop3_uidls = current;
        cursor.reset_published_inbox_state();
        emit(
            app,
            Event::Inbox {
                account_id: &acct.id,
                messages: first,
                flags_revision: None,
            },
        );
    }
    if cursor.should_emit_unread(unread, None) {
        emit(
            app,
            Event::Unread {
                account_id: &acct.id,
                count: unread,
                flags_revision: None,
            },
        );
    }
    emit_status_if_changed(
        app,
        &acct.id,
        cursor,
        "online",
        format!("POP3 每 {} 秒检查一次", POP3_POLL.as_secs()),
    );
    loop {
        let mut manual = None;
        tokio::select! {
            _ = tokio::time::sleep(POP3_POLL) => {}
            _ = wake_rx.recv() => return Ok(()),
            Some(reply) = checks.recv() => manual = Some(reply),
        }
        let known = cursor.pop3_uidls.clone();
        let snapshot = pop3_snapshot(app, acct, secrets, Some(&known)).await;
        if let Some(reply) = manual {
            let counted = match &snapshot {
                Ok((fresh, _, _)) => Ok(fresh.len()),
                Err(e) => Err(anyhow::anyhow!("{e:#}")),
            };
            answer_checks(reply, checks, &counted);
        }
        let (fresh, current, unread) = snapshot?;
        if !fresh.is_empty() {
            notify(app, acct, INBOX, "", &fresh);
            emit(
                app,
                Event::NewMail {
                    account_id: &acct.id,
                    messages: fresh,
                    flags_revision: None,
                },
            );
        }
        cursor.update_pop3_snapshot(current);
        if cursor.should_emit_unread(unread, None) {
            emit(
                app,
                Event::Unread {
                    account_id: &acct.id,
                    count: unread,
                    flags_revision: None,
                },
            );
        }
    }
}

/// 等待服务器的 IDLE 事件，但最多等 `fallback`。
///
/// async-imap 的 `wait_with_timeout` 会被服务器发来的任何一行（包括
/// `* OK Still here` 保活）重置计时器；只要服务器定期保活，兜底刷新就
/// 永远不会触发。这里再套一层硬超时，返回 `Ok(true)` 表示服务器有动静，
/// `Ok(false)` 表示到了兜底时间。
async fn wait_with_fallback<T, E, F>(wait: F, fallback: Duration) -> Result<bool>
where
    F: Future<Output = std::result::Result<T, E>>,
    E: Into<anyhow::Error>,
{
    match timeout(fallback, wait).await {
        Ok(Ok(_)) => Ok(true),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Ok(false),
    }
}

async fn run(
    app: &AppHandle,
    acct: &Account,
    secrets: &crate::credentials::AccountSecrets,
    cursor: &mut Cursor,
    wake_rx: &mut WakeRx,
    checks: &mut mpsc::UnboundedReceiver<CheckReply>,
) -> Result<()> {
    if acct.receive_protocol == ReceiveProtocol::Pop3 {
        return run_pop3(app, acct, secrets, cursor, wake_rx, checks).await;
    }
    // 连接与打开收件箱阶段支持被全局切网或单账号轻量唤醒立即抢占取消，避免旧网络 SYN_SENT 硬等剩余 20s。
    let Some((mut s, caps, mb)) = (tokio::select! {
        _ = wake_rx.recv() => None,
        res = async {
            let (mut s, caps) = imap::login_with_proxy_and_caps(
                acct,
                &secrets.password,
                secrets.proxy_password(),
            )
            .await?;
            let mb = timeout(OP_TIMEOUT, s.select(INBOX))
                .await?
                .context("打开收件箱失败")?;
            Ok::<_, anyhow::Error>((s, caps, mb))
        } => Some(res?),
    }) else {
        return Ok(());
    };
    let use_idle = caps.idle;
    let validity = mb.uid_validity.unwrap_or(0);
    // 打开已缓存邮件时直接用这个 UIDVALIDITY 读本地，不用再等一次 SELECT
    if let Some(state) = app.try_state::<crate::AppState>() {
        state.set_server_caps(&acct.id, caps);
        state
            .pending_flag_flusher
            .wake_network_recovered(app, &acct.id);
        state.remember_body_validity(&acct.id, INBOX, validity);
        if state.connection_is_current(acct) {
            if let Some(next) = mb.uid_next {
                if let Err(error) = with_cache_account(&state, acct, |current| {
                    state
                        .cache_arrivals
                        .observe_boundary(current, validity, next.saturating_sub(1))
                }) {
                    eprintln!("保存新邮件缓存基线失败：{error:#}");
                }
            }
        }
    }

    // 重连快路径：若 UIDVALIDITY 与 UIDNEXT 均未前进且本地已持有首屏缓存，无需重拉 100 封完整邮件头，
    // 直接同步一次已读/星标与未读数即可进入 IDLE。
    let unchanged_reconnect = cursor.uid_validity == validity
        && cursor.last_uid > 0
        && mb.uid_next == Some(cursor.last_uid.saturating_add(1))
        && cursor.pending_rules.is_empty()
        && app
            .try_state::<crate::AppState>()
            .and_then(|st| {
                st.live
                    .lock()
                    .unwrap()
                    .get(&acct.id)
                    .map(|live| !live.inbox.is_empty())
            })
            .unwrap_or(false);

    if unchanged_reconnect {
        cursor.idle_fallbacks = 0;
        cursor.poll_ticks = 0;
        refresh_inbox_flags(app, acct, &mut s, cursor, caps).await?;
    } else {
        // 首次连接或断线期间有新邮件/重建时发完整首屏：顺带纠正断线期间在别处做的删除和已读
        let flags_revision = app
            .try_state::<crate::AppState>()
            .and_then(|state| state.flags_revision(acct, INBOX));
        let uids = imap::page_uids(&mut s, None).await?;
        let mut first = if uids.is_empty() {
            Vec::new()
        } else {
            imap::fetch_summaries_with_caps(&mut s, &imap::uid_set(&uids), &acct.id, INBOX, caps)
                .await?
        };
        for m in &mut first {
            m.receive_epoch = acct.receive_epoch;
            m.uid_validity = validity;
        }
        let newest = first.iter().map(|m| m.uid).max().unwrap_or(0);
        // 重连时，断线期间到达的邮件照样执行收信规则、发通知
        let mut missed_to_notify = Vec::new();
        if cursor.uid_validity != validity {
            cursor.pending_rules.clear();
            cursor.rule_flags_floor = None;
            cursor.reset_published_inbox_state();
        }
        let retry_min = cursor.pending_rules.iter().map(|mail| mail.uid).min();
        if let Some(min) = retry_min {
            cursor.rule_flags_floor = Some(cursor.rule_flags_floor.map_or(min, |old| old.min(min)));
        }
        if cursor.uid_validity == validity && cursor.last_uid > 0 {
            let missed: Vec<_> = first
                .iter()
                .filter(|m| m.uid > cursor.last_uid)
                .cloned()
                .collect();
            let done = run_rules(
                app,
                acct,
                &mut s,
                &missed,
                &mut cursor.folder_changes,
                &mut cursor.pending_rules,
            )
            .await?;
            first = done.apply_to(first);
            // 被规则移走的不记：移到提醒的文件夹时由那边提醒
            missed_to_notify = done.apply_to(missed);
        }
        // 本地索引也刷新一遍：列表优先读本地索引，断线期间在别处读过的邮件
        // 不能还显示成未读
        if let Some(state) = app.try_state::<crate::AppState>() {
            if !state.index_snapshot_summaries(acct, INBOX, validity, flags_revision, &mut first) {
                anyhow::bail!("收件箱代际已更新，重新连接后同步");
            }
        }
        rules_saw_except_pending(app, &acct.id, &first, &cursor.pending_rules);
        if let Some(state) = app.try_state::<crate::AppState>() {
            if let Err(error) = with_cache_account(&state, acct, |current| {
                state.cache_arrivals.enqueue(current, &missed_to_notify)
            }) {
                eprintln!("保存重连新邮件缓存队列失败：{error:#}");
            }
        }
        cursor.remember_inbox(&missed_to_notify);
        notify(app, acct, INBOX, "", &missed_to_notify);
        *cursor = Cursor {
            uid_validity: validity,
            last_uid: newest.max(mb.uid_next.unwrap_or(1).saturating_sub(1)),
            min_uid: uids
                .first()
                .copied()
                .into_iter()
                .chain(retry_min)
                .chain(cursor.rule_flags_floor)
                .min()
                .unwrap_or(1),
            idle_fallbacks: 0,
            poll_ticks: 0,
            pop3_initialized: false,
            pop3_uidls: HashSet::new(),
            folders: std::mem::take(&mut cursor.folders),
            folder_changes: std::mem::take(&mut cursor.folder_changes),
            pending_rules: std::mem::take(&mut cursor.pending_rules),
            rule_flags_floor: cursor.rule_flags_floor,
            recent_inbox: std::mem::take(&mut cursor.recent_inbox),
            last_extra_check: None,
            last_flags: None,
            last_unread: None,
            last_status: std::mem::take(&mut cursor.last_status),
        };
        emit(
            app,
            Event::Inbox {
                account_id: &acct.id,
                messages: first,
                flags_revision,
            },
        );
        if cursor.rule_flags_floor.is_some() {
            // A deferred source can be older than the newest page. Confirm its
            // removal now, including when recovery happened during reconnect.
            refresh_inbox_flags(app, acct, &mut s, cursor, caps).await?;
        } else {
            let unread_revision = app
                .try_state::<crate::AppState>()
                .and_then(|state| state.flags_revision(acct, INBOX));
            let count = imap::inbox_unseen_count(&mut s).await?;
            let still_current = app
                .try_state::<crate::AppState>()
                .is_none_or(|state| state.flags_revision(acct, INBOX) == unread_revision);
            if still_current && cursor.should_emit_unread(count, unread_revision) {
                emit(
                    app,
                    Event::Unread {
                        account_id: &acct.id,
                        count,
                        flags_revision: unread_revision,
                    },
                );
            }
        }
    }
    emit_status_if_changed(
        app,
        &acct.id,
        cursor,
        "online",
        if use_idle {
            format!(
                "实时推送（约 {} 分钟兜底检查）",
                IDLE_FALLBACK.as_secs() / 60
            )
        } else {
            format!(
                "每 {} 秒检查新邮件（约 {} 分钟完整同步）",
                POLL.as_secs(),
                POLL.as_secs() * u64::from(POLL_FULL_SYNC_EVERY) / 60
            )
        },
    );
    if caps.gmail_ext
        && let Some(state) = app.try_state::<crate::AppState>()
    {
        state.schedule_gmail_all_mail_delta(app, acct);
    }
    check_extra_folders(app, acct, &mut s, cursor, caps).await?;
    cursor.last_extra_check = Some(Instant::now());

    loop {
        if use_idle {
            let mut idle = s.idle();
            tokio::select! {
                _ = wake_rx.recv() => return Ok(()),
                res = timeout(OP_TIMEOUT, idle.init()) => {
                    res.context("进入 IDLE 超时")??;
                }
            }
            let (wait, _stop) = idle.wait();
            let mut event = false;
            let mut manual = None;
            let woke = tokio::select! {
                // 服务器推送了变化，或者到了兜底时间，都退出 IDLE 主动同步一次。
                got = wait_with_fallback(wait, IDLE_FALLBACK) => { event = got?; false }
                _ = wake_rx.recv() => true,
                // 界面点了「收取」：同样退出 IDLE 立即检查（退出失败时请求随连接一起丢下，界面会提示中断）
                Some(reply) = checks.recv() => { manual = Some(reply); false }
            };
            if woke {
                return Ok(());
            }
            s = tokio::select! {
                _ = wake_rx.recv() => return Ok(()),
                res = timeout(OP_TIMEOUT, idle.done()) => {
                    res.context("退出 IDLE 超时，连接可能已失效")??
                }
            };
            let is_manual = manual.is_some();
            // 有服务器事件或手动收取时做完整同步；纯兜底只查新邮件，定期再补一次完整同步。
            let full = is_manual || event || {
                cursor.idle_fallbacks = cursor.idle_fallbacks.wrapping_add(1);
                cursor.idle_fallbacks % IDLE_FULL_SYNC_EVERY == 0
            };
            let result = tokio::select! {
                _ = wake_rx.recv() => return Ok(()),
                res = refresh(app, acct, &mut s, cursor, full, caps) => res,
            };
            if let Some(reply) = manual {
                answer_checks(reply, checks, &result);
            }
            result?;
            let need_extra = is_manual
                || !cursor.folder_changes.targets.is_empty()
                || cursor
                    .last_extra_check
                    .is_none_or(|t| t.elapsed() >= EXTRA_FOLDER_INTERVAL);
            if need_extra {
                tokio::select! {
                    _ = wake_rx.recv() => return Ok(()),
                    res = check_extra_folders(app, acct, &mut s, cursor, caps) => res?,
                }
                cursor.last_extra_check = Some(Instant::now());
            }
        } else {
            let mut manual = None;
            tokio::select! {
                _ = tokio::time::sleep(POLL) => {}
                _ = wake_rx.recv() => return Ok(()),
                Some(reply) = checks.recv() => manual = Some(reply),
            }
            let is_manual = manual.is_some();
            let result = tokio::select! {
                _ = wake_rx.recv() => return Ok(()),
                res = async {
                    match timeout(OP_TIMEOUT, s.noop()).await.context("NOOP 超时") {
                        Ok(Ok(_)) => {
                            let unsolicited = drain_unsolicited_needs_full_sync(&mut s);
                            let full = cursor.next_poll_is_full(is_manual, unsolicited);
                            refresh(app, acct, &mut s, cursor, full, caps).await
                        }
                        Ok(Err(e)) => Err(e.into()),
                        Err(e) => Err(e),
                    }
                } => res,
            };
            if let Some(reply) = manual {
                answer_checks(reply, checks, &result);
            }
            result?;
            let need_extra = is_manual
                || !cursor.folder_changes.targets.is_empty()
                || cursor
                    .last_extra_check
                    .is_none_or(|t| t.elapsed() >= EXTRA_FOLDER_INTERVAL);
            if need_extra {
                tokio::select! {
                    _ = wake_rx.recv() => return Ok(()),
                    res = check_extra_folders(app, acct, &mut s, cursor, caps) => res?,
                }
                cursor.last_extra_check = Some(Instant::now());
            }
        }
    }
}

/// 服务器有动静（或定时兜底、手动收取）后：拉新邮件；`full` 时再同步已读/星标和未读数。
/// 返回收到的新邮件数。
///
/// 兜底检查通常只做一次新邮件查询（一条命令）；发现新邮件或到达完整同步的
/// 周期时才额外执行 FETCH FLAGS 和 SEARCH UNSEEN。
async fn refresh(
    app: &AppHandle,
    acct: &Account,
    s: &mut Imap,
    cursor: &mut Cursor,
    full: bool,
    caps: imap::ServerCaps,
) -> Result<usize> {
    // 服务器的主动通知（EXISTS/EXPUNGE 等）这里不逐条处理，清空避免通道堆满。
    while s.unsolicited_responses.try_recv().is_ok() {}

    let summary_revision = app
        .try_state::<crate::AppState>()
        .and_then(|state| state.flags_revision(acct, INBOX));
    let new_uids = imap::new_uids_after(s, cursor.last_uid).await?;
    let mut fresh: Vec<_> = if new_uids.is_empty() {
        Vec::new()
    } else {
        imap::fetch_summaries_with_caps(s, &imap::uid_set(&new_uids), &acct.id, INBOX, caps)
            .await?
            .into_iter()
            .filter(|m| m.uid > cursor.last_uid)
            .collect()
    };
    for m in &mut fresh {
        m.receive_epoch = acct.receive_epoch;
        m.uid_validity = cursor.uid_validity;
    }
    // 收到的新邮件数（含被收信规则移走的），手动收取时告诉界面
    let received = fresh.len();
    let has_fresh = received > 0;
    let mut rules_changed = false;
    if has_fresh || !cursor.pending_rules.is_empty() {
        let max = fresh.iter().map(|m| m.uid).max();
        if let Some(min) = cursor.pending_rules.iter().map(|mail| mail.uid).min() {
            // The source was already visible before the handoff failed. Cover
            // its UID in FLAGS even if a reconnect's first page is now newer.
            cursor.min_uid = cursor.min_uid.min(min);
            cursor.rule_flags_floor = Some(cursor.rule_flags_floor.map_or(min, |old| old.min(min)));
        }
        // 规则执行成功（或只是被服务器拒绝）后才算处理过；断线时重连会再处理一次
        let done = run_rules(
            app,
            acct,
            s,
            &fresh,
            &mut cursor.folder_changes,
            &mut cursor.pending_rules,
        )
        .await?;
        rules_changed = !done.moved.is_empty() || !done.read.is_empty() || !done.flagged.is_empty();
        let processed = fresh;
        let mut fresh = done.apply_to(processed.clone());
        // 新邮件立即写进本地索引，列表不用等下一次索引才看到
        if let Some(state) = app.try_state::<crate::AppState>() {
            if !state.index_snapshot_summaries(
                acct,
                INBOX,
                cursor.uid_validity,
                summary_revision,
                &mut fresh,
            ) {
                anyhow::bail!("收件箱代际已更新，重新连接后同步");
            }
        }
        // Only advance after identity checks; a rejected old batch is retried
        // from the existing cursor after reconnecting to the current mailbox.
        rules_saw_except_pending(app, &acct.id, &processed, &cursor.pending_rules);
        if let Some(state) = app.try_state::<crate::AppState>() {
            if let Err(error) = with_cache_account(&state, acct, |current| {
                state.cache_arrivals.enqueue(current, &fresh)
            }) {
                eprintln!("保存新邮件缓存队列失败：{error:#}");
            }
        }
        if let Some(max) = max {
            cursor.last_uid = max;
        }
        cursor.remember_inbox(&fresh);
        notify(app, acct, INBOX, "", &fresh);
        if !fresh.is_empty() {
            emit(
                app,
                Event::NewMail {
                    account_id: &acct.id,
                    messages: fresh,
                    flags_revision: summary_revision,
                },
            );
        }
    }
    if !full && !has_fresh && !rules_changed && cursor.rule_flags_floor.is_none() {
        return Ok(received);
    }
    refresh_inbox_flags(app, acct, s, cursor, caps).await?;
    if caps.gmail_ext
        && (has_fresh || full || rules_changed)
        && let Some(state) = app.try_state::<crate::AppState>()
    {
        state.schedule_gmail_all_mail_delta(app, acct);
    }
    Ok(received)
}

async fn refresh_inbox_flags(
    app: &AppHandle,
    acct: &Account,
    s: &mut Imap,
    cursor: &mut Cursor,
    caps: imap::ServerCaps,
) -> Result<()> {
    let flags_revision = app
        .try_state::<crate::AppState>()
        .and_then(|state| state.flags_revision(acct, INBOX));
    let full_range_caps = imap::ServerCaps {
        condstore: false,
        ..caps
    };
    let mut items =
        imap::fetch_flags_with_caps(s, &format!("{}:*", cursor.min_uid), full_range_caps, None)
            .await?;
    // 列表和搜索结果直接读本地索引，服务器上的已读/星标要同步写回（同时保护本地待写标记并同步 Gmail 兄弟副本）
    let current = if let Some(state) = app.try_state::<crate::AppState>() {
        state.index_flag_states_if_current(
            app,
            acct,
            INBOX,
            cursor.uid_validity,
            flags_revision,
            &mut items,
        )
    } else {
        false
    };
    if current {
        let had_rule_flags_floor = cursor.rule_flags_floor.is_some();
        if let Some(items) = cursor.take_flags_to_emit(flags_revision, items) {
            emit(
                app,
                Event::Flags {
                    account_id: &acct.id,
                    folder: INBOX,
                    uid_validity: cursor.uid_validity,
                    flags_revision,
                    min_uid: cursor.min_uid,
                    items,
                    partial: false,
                },
            );
        }
        let count = imap::inbox_unseen_count(s).await?;
        let still_current = app
            .try_state::<crate::AppState>()
            .is_none_or(|state| state.flags_revision(acct, INBOX) == flags_revision);
        if still_current && cursor.should_emit_unread(count, flags_revision) {
            emit(
                app,
                Event::Unread {
                    account_id: &acct.id,
                    count,
                    flags_revision,
                },
            );
        }
        cursor.rule_flags_floor = None;
        if !had_rule_flags_floor {
            cursor.maybe_slide_min_uid();
        }
    }
    Ok(())
}

/// 对收件箱的新邮件执行收信规则；服务器拒绝的原因推给界面，不影响收信；断线时返回错误。
async fn run_rules(
    app: &AppHandle,
    acct: &Account,
    s: &mut Imap,
    mails: &[Summary],
    changes: &mut PendingFolderChanges,
    deferred: &mut Vec<Summary>,
) -> Result<crate::rules::Applied> {
    let Some(state) = app.try_state::<crate::AppState>() else {
        return Ok(Default::default());
    };
    let _account = state.account_gate(&acct.id).read_owned().await;
    anyhow::ensure!(
        state.connection_is_current(acct),
        "账户连接已更新，重新连接后执行收信规则"
    );
    let retrying = !deferred.is_empty();
    let mut work = mails.to_vec();
    for mail in deferred.iter() {
        if !work
            .iter()
            .any(|current| current.uid == mail.uid && current.uid_validity == mail.uid_validity)
        {
            work.push(mail.clone());
        }
    }
    let candidates = state.rule_memory(&acct.id, |memory| {
        let mut candidates = memory.candidates(mails);
        for retry in memory.pending_candidates(deferred) {
            if !candidates
                .iter()
                .any(|mail| mail.uid == retry.uid && mail.uid_validity == retry.uid_validity)
            {
                candidates.push(retry);
            }
        }
        candidates
    });
    let batches = crate::rules::batches(&state.rules.lock().unwrap(), &candidates);
    if batches.is_empty() {
        rules_saw(app, &acct.id, deferred);
        deferred.clear();
        return Ok(Default::default());
    }
    let validity = candidates.first().map_or(0, |mail| mail.uid_validity);
    // The complete original must be durably handed off before any MOVE can
    // invalidate its INBOX UID. The downloader consumes this independently of
    // its sequential checkpoint, including after a process restart.
    let moving = crate::rules::moving_uids(&batches);
    if let Err(error) =
        crate::auto_download::preserve_rule_mail(app, acct, s, validity, &moving).await
    {
        if !crate::auto_download::rule_mail_local_error(&error)
            && crate::download_protocol::connection_problem(&error)
        {
            return Err(error);
        }
        *deferred = candidates;
        emit(
            app,
            Event::RuleError {
                account_id: &acct.id,
                detail: format!(
                    "自动下载原文暂未保存，邮件保留在收件箱，稍后重试收信规则：{error:#}"
                ),
            },
        );
        return Ok(Default::default());
    }
    // 同一批邮件反复因为连接问题失败时跳过规则，免得账号一直连不上
    let last = work.iter().map(|m| m.uid).max().unwrap_or(0);
    if !state.rule_memory(&acct.id, |m| m.attempt(last)) {
        emit(
            app,
            Event::RuleError {
                account_id: &acct.id,
                detail: "收信规则多次因为连接问题没能执行，这几封新邮件已跳过规则".into(),
            },
        );
        rules_saw(app, &acct.id, deferred);
        deferred.clear();
        return Ok(Default::default());
    }
    let done = crate::rules::execute_with_progress(s, &batches, |actions, applied| {
        let moved: Vec<_> = candidates
            .iter()
            .filter(|mail| applied.moved.contains(&mail.uid))
            .cloned()
            .collect();
        // Remember each acknowledged move before another batch can disconnect.
        let _ = with_cache_account(&state, acct, |_| {
            state.rule_memory(&acct.id, |memory| memory.moved(&moved));
            Ok(())
        });
        changes.record(actions, applied, validity);
        if retrying && !applied.moved.is_empty() {
            // These rows were already visible while local handoff was pending.
            // Publish each confirmed source change even if a later MOVE fails.
            changes.targets.insert(INBOX.to_owned());
        }
        retry_folder_changes(app, acct, changes);
    })
    .await?;
    rules_saw(app, &acct.id, deferred);
    deferred.clear();
    let _ = with_cache_account(&state, acct, |_| {
        state.rule_memory(&acct.id, |memory| memory.succeeded());
        Ok(())
    });
    for detail in &done.errors {
        emit(
            app,
            Event::RuleError {
                account_id: &acct.id,
                detail: detail.clone(),
            },
        );
    }
    Ok(done)
}

fn retry_folder_changes(app: &AppHandle, acct: &Account, changes: &mut PendingFolderChanges) {
    let Some(state) = app.try_state::<crate::AppState>() else {
        return;
    };
    if let Err(error) = changes.retry(
        |validity, uids| state.remove_rule_moves(acct, validity, uids),
        |folder| state.folder_changed(app, acct, folder),
    ) {
        eprintln!("邮件文件夹已变化，本地列表更新稍后重试：{error:#}");
    }
}

/// 记下收件箱里已经看过的邮件，之后只对更新的邮件执行规则。
fn rules_saw(app: &AppHandle, account_id: &str, mails: &[Summary]) {
    if let Some(state) = app.try_state::<crate::AppState>() {
        let now = chrono::Utc::now().timestamp_millis();
        state.rule_memory(account_id, |m| m.saw(mails, now));
    }
}

fn rules_saw_except_pending(
    app: &AppHandle,
    account_id: &str,
    mails: &[Summary],
    pending: &[Summary],
) {
    let completed: Vec<_> = mails
        .iter()
        .filter(|mail| {
            !pending
                .iter()
                .any(|retry| retry.uid == mail.uid && retry.uid_validity == mail.uid_validity)
        })
        .cloned()
        .collect();
    rules_saw(app, account_id, &completed);
}

/// 设置里勾选的其他文件夹（例如规则移走的邮件）也提醒新邮件。
/// 检查期间收件箱来了新邮件时马上同步一次。
async fn check_extra_folders(
    app: &AppHandle,
    acct: &Account,
    s: &mut Imap,
    cursor: &mut Cursor,
    caps: imap::ServerCaps,
) -> Result<()> {
    let state = app.state::<crate::AppState>();
    retry_folder_changes(app, acct, &mut cursor.folder_changes);
    let folders = state.prefs.lock().unwrap().extra_folders(&acct.id).to_vec();
    let (news, inbox_next) = extra_folder_updates(s, &acct.id, &folders, cursor, |folder| {
        if let Err(error) = state.folder_changed(app, acct, folder) {
            // Visible lists explicitly query the server even if a busy local
            // database could not retire its old coverage. Retry that local write
            // separately without reconnecting the healthy receive session.
            emit(
                app,
                Event::FolderChanged {
                    account_id: &acct.id,
                    folder,
                },
            );
            return Err(error);
        }
        Ok(())
    })
    .await?;
    for (folder, mut fresh) in news {
        for m in &mut fresh {
            m.receive_epoch = acct.receive_epoch;
        }
        let label = state
            .folders
            .lock()
            .unwrap()
            .get(&acct.id)
            .and_then(|list| {
                list.iter()
                    .find(|f| f.path == folder)
                    .map(|f| f.name.clone())
            })
            .unwrap_or_else(|| imap::decode_mutf7(&folder));
        notify(app, acct, &folder, &label, &fresh);
    }
    if let Some(next) = inbox_next {
        refresh(app, acct, s, cursor, true, caps).await?;
        // 中间的 UID 可能已经被删掉，拉不到；跳过去，免得以后每次都以为有新邮件
        cursor.last_uid = cursor.last_uid.max(next - 1);
    }
    Ok(())
}

/// 每次检查收件箱后用 STATUS 看一眼各文件夹的 UIDNEXT（每个文件夹一条命令）；
/// 只有真的变了才 EXAMINE 进去拉新邮件摘要，最后切回收件箱继续 IDLE。
///
/// 只提醒真正新到的邮件：从别处移进来的旧邮件（收件时间早于上次检查）和
/// 刚在收件箱提醒过的同一封（Gmail 标签）都跳过。网络出错时位置不前移，由外层重连；
/// 本地列表更新失败则另存待重试，不中断网络检查。第二个返回值是收件箱的 UIDNEXT。
async fn extra_folder_updates<T, F>(
    s: &mut async_imap::Session<T>,
    account_id: &str,
    folders: &[String],
    cursor: &mut Cursor,
    mut changed: F,
) -> Result<(Vec<(String, Vec<Summary>)>, Option<u32>)>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
    F: FnMut(&str) -> Result<()>,
{
    // Commit the sweep together: a later failure must not swallow notifications
    // already collected for an earlier folder.
    let mut positions = cursor.folders.clone();
    positions.keep(folders);
    let mut left_inbox = false;
    let mut news = Vec::new();
    for folder in folders {
        let now = chrono::Utc::now().timestamp_millis();
        let status = match timeout(OP_TIMEOUT, s.status(folder, "(UIDNEXT UIDVALIDITY)"))
            .await
            .context("检查文件夹超时")?
        {
            Ok(status) => status,
            // 文件夹被删或改名：跳过，连接本身没问题
            Err(async_imap::error::Error::No(_) | async_imap::error::Error::Bad(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let (Some(validity), Some(next)) = (status.uid_validity, status.uid_next) else {
            eprintln!(
                "文件夹 {} 的 STATUS 回复里没有 UIDNEXT/UIDVALIDITY，跳过新邮件提醒",
                imap::decode_mutf7(folder)
            );
            continue;
        };
        if positions
            .0
            .get(folder)
            .is_none_or(|mark| mark.validity != validity || mark.next != next)
        {
            // Baselines and rebuilt mailboxes correct stale lists without notifying
            // old mail. Notification age/deduplication filters are applied below.
            if let Err(error) = changed(folder) {
                // Retain immediately: a later network failure must not lose this
                // local retry along with the uncommitted notification positions.
                cursor.folder_changes.targets.insert(folder.clone());
                eprintln!(
                    "本地文件夹列表更新失败（{}），稍后重试：{error:#}",
                    imap::decode_mutf7(folder)
                );
            }
        }
        let Some(mark) = positions.check(folder, validity, next, now) else {
            continue;
        };
        left_inbox = true;
        timeout(OP_TIMEOUT, s.examine(folder))
            .await
            .context("打开文件夹超时")??;
        let from = mark.next.max(next.saturating_sub(FOLDER_NOTIFY_MAX));
        let since = mark.checked_at - FOLDER_NOTIFY_SLACK_MS;
        let mut fresh: Vec<_> = imap::fetch_summaries(s, &format!("{from}:*"), account_id, folder)
            .await?
            .into_iter()
            // "N:*" 在没有新邮件时会返回最后一封
            .filter(|m| m.uid >= from && m.date >= since)
            .filter(|m| !cursor.recent_inbox.contains(&mail_key(m)))
            .collect();
        for m in &mut fresh {
            m.uid_validity = validity;
        }
        positions.commit(folder, validity, next, now);
        if !fresh.is_empty() {
            news.push((folder.clone(), fresh));
        }
    }
    let mut inbox_next = None;
    if left_inbox {
        let mb = timeout(OP_TIMEOUT, s.select(INBOX))
            .await
            .context("切回收件箱超时")?
            .context("切回收件箱失败")?;
        if mb.uid_validity.unwrap_or(0) != cursor.uid_validity {
            anyhow::bail!("收件箱已重建，重新同步");
        }
        // 不在收件箱期间到达的邮件，IDLE 不会再推送
        inbox_next = mb.uid_next.filter(|&n| n > cursor.last_uid + 1);
    }
    cursor.folders = positions;
    Ok((news, inbox_next))
}

#[cfg(test)]
async fn extra_folder_news<T>(
    s: &mut async_imap::Session<T>,
    account_id: &str,
    folders: &[String],
    cursor: &mut Cursor,
) -> Result<(Vec<(String, Vec<Summary>)>, Option<u32>)>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    extra_folder_updates(s, account_id, folders, cursor, |_| Ok(())).await
}

/// Keep a translated folder label in notification text, while routing every
/// individual and summary click with the actual IMAP folder path.
fn notification_payloads(
    prefs: &crate::prefs::Prefs,
    account_id: &str,
    account_email: &str,
    folder: &str,
    label: &str,
    mails: &[(String, String, u32)],
    now: u32,
) -> Vec<crate::prefs::NotifyPayload> {
    let mut payloads = prefs.notification_payloads(account_id, account_email, label, mails, now);
    for payload in &mut payloads {
        payload.folder = folder.to_owned();
    }
    payloads
}

/// 窗口不在前台时弹系统通知；路径用于定位，label 仅用于显示（收件箱为空）。
fn notify(app: &AppHandle, acct: &Account, folder: &str, label: &str, msgs: &[Summary]) {
    if app
        .try_state::<crate::AppState>()
        .is_some_and(|state| !state.connection_is_current(acct))
    {
        return;
    }
    let focused = app
        .get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false);
    if focused {
        return;
    }
    let mails: Vec<_> = msgs
        .iter()
        .filter(|m| !m.seen)
        .map(|m| {
            let from = if m.from_name.is_empty() {
                &m.from_addr
            } else {
                &m.from_name
            };
            (from.clone(), m.subject.clone(), m.uid)
        })
        .collect();
    let Some(state) = app.try_state::<crate::AppState>() else {
        return;
    };
    let shown = notification_payloads(
        &state.prefs.lock().unwrap(),
        &acct.id,
        &acct.email,
        folder,
        label,
        &mails,
        crate::prefs::local_minutes(),
    );
    for payload in shown {
        #[cfg(windows)]
        {
            let result = (|| -> Result<()> {
                let dir = app.path().app_config_dir()?;
                let summary = payload
                    .uid
                    .and_then(|uid| msgs.iter().find(|msg| msg.uid == uid));
                let target = crate::notification_route::Target {
                    account_id: payload.account_id.clone(),
                    folder: payload.folder.clone(),
                    uid: payload.uid,
                    receive_epoch: acct.receive_epoch,
                    uid_validity: summary.map(|msg| msg.uid_validity).filter(|v| *v > 0),
                };
                let now = SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_secs();
                let uri = crate::notification_route::Tickets::new(dir).issue(target, now)?;
                crate::notification_route::show(
                    &app.config().identifier,
                    &payload.title,
                    &payload.body,
                    &uri,
                )
            })();
            if let Err(error) = result {
                eprintln!("显示邮件通知失败：{error:#}");
            }
        }
        #[cfg(not(windows))]
        {
            let summary = payload
                .uid
                .and_then(|uid| msgs.iter().find(|msg| msg.uid == uid));
            let target = crate::notification_route::Target {
                account_id: payload.account_id,
                folder: payload.folder,
                uid: payload.uid,
                receive_epoch: acct.receive_epoch,
                uid_validity: summary.map(|msg| msg.uid_validity).filter(|v| *v > 0),
            };
            crate::show_system_notification(app, &payload.title, &payload.body, Some(target));
        }
    }
}

/// 墙上时钟突然跳了很多，说明电脑刚从睡眠中醒来，旧连接大概率已失效。
pub fn spawn_wake_detector(tx: broadcast::Sender<()>, on_wake: impl Fn() + Send + 'static) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut prev = SystemTime::now();
        loop {
            tick.tick().await;
            let now = SystemTime::now();
            if now
                .duration_since(prev)
                .map_or(true, |d| d > Duration::from_secs(20))
            {
                on_wake();
                let _ = tx.send(());
            }
            prev = now;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_long_lived_sync_connection_uses_the_new_cache_toggle() {
        let mut connection:Account = serde_json::from_value(serde_json::json!({"id":"test", "kind":"custom", "email":"test@example.invalid", "name":"Test", "imapHost":"example.invalid", "imapPort":993, "smtpHost":"example.invalid", "smtpPort":465})).unwrap();
        connection.body_cache.enabled = false;
        let mut current = connection.clone();
        current.body_cache.enabled = true;
        let dir = tempfile::tempdir().unwrap();
        let queue = crate::cache_arrival::Manager::new(dir.path().to_owned());
        queue.observe_boundary(&connection, 7, 10).unwrap();
        let live = current_cache_account(&connection, Some(&current)).unwrap();
        queue.observe_boundary(live, 7, 11).unwrap();
        queue
            .enqueue(
                live,
                &[Summary {
                    account_id: "test".into(),
                    receive_epoch: 1,
                    folder: INBOX.into(),
                    uid_validity: 7,
                    uid: 11,
                    ..Summary::default()
                }],
            )
            .unwrap();
        let path = fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            saved["highwater"], 10,
            "old disabled snapshot must not advance over new arrivals"
        );
        assert_eq!(saved["pending"].as_array().unwrap().len(), 1);
        current.receive_epoch += 1;
        assert!(current_cache_account(&connection, Some(&current)).is_none());
    }

    #[test]
    fn flag_event_contract_carries_the_full_folder_generation_and_snapshot_revision() {
        let flags = serde_json::to_value(Event::Flags {
            account_id: "a",
            folder: "INBOX",
            uid_validity: 7,
            flags_revision: Some(3),
            min_uid: 1,
            items: vec![FlagState {
                uid: 1,
                seen: false,
                flagged: true,
                gm_msgid: None,
                gm_labels: None,
            }],
            partial: false,
        })
        .unwrap();
        assert_eq!(flags["folder"], "INBOX");
        assert_eq!(flags["uidValidity"], 7);
        assert_eq!(flags["flagsRevision"], 3);
        for event in [
            Event::Inbox {
                account_id: "a",
                messages: vec![],
                flags_revision: Some(2),
            },
            Event::NewMail {
                account_id: "a",
                messages: vec![],
                flags_revision: Some(2),
            },
        ] {
            assert_eq!(serde_json::to_value(event).unwrap()["flagsRevision"], 2);
        }
        let pop3 = serde_json::to_value(Event::Inbox {
            account_id: "a",
            messages: vec![],
            flags_revision: None,
        })
        .unwrap();
        assert!(pop3.get("flagsRevision").is_none());
    }

    #[tokio::test]
    async fn check_now_is_answered_by_the_account_watcher() {
        let checks = CheckMail::default();
        let mut rx = checks.register("a");
        let watcher = tokio::spawn(async move {
            let reply = rx.recv().await.unwrap();
            reply.send(Ok(3)).unwrap();
        });
        assert_eq!(checks.ask("a", Duration::from_secs(1)).await, Ok(3));
        watcher.await.unwrap();
    }

    #[tokio::test]
    async fn check_now_reports_why_it_could_not_check() {
        let checks = CheckMail::default();
        let err = checks
            .ask("nobody", Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(err.contains("没有在收信"), "{err}");

        // 收信连接断了：请求被丢下，不能一直等
        let mut rx = checks.register("a");
        let watcher = tokio::spawn(async move { drop(rx.recv().await) });
        let err = checks.ask("a", Duration::from_secs(1)).await.unwrap_err();
        assert!(err.contains("中断"), "{err}");
        watcher.await.unwrap();

        // 一直没回音
        let _rx = checks.register("slow");
        let err = checks
            .ask("slow", Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(err.contains("超时"), "{err}");

        // 账号删掉后不再接受请求
        let _rx = checks.register("gone");
        checks.remove("gone");
        assert!(checks.ask("gone", Duration::from_secs(1)).await.is_err());
    }

    #[tokio::test]
    async fn restarting_a_watcher_routes_checks_to_the_new_one() {
        let checks = CheckMail::default();
        let old = checks.register("a");
        let mut new = checks.register("a");
        drop(old);
        let watcher = tokio::spawn(async move { new.recv().await.unwrap().send(Ok(1)).unwrap() });
        assert_eq!(checks.ask("a", Duration::from_secs(1)).await, Ok(1));
        watcher.await.unwrap();
    }

    #[tokio::test]
    async fn requests_that_pile_up_during_one_check_share_its_result() {
        let checks = CheckMail::default();
        let mut rx = checks.register("a");
        let (first, second) = (checks.clone(), checks.clone());
        let a = tokio::spawn(async move { first.ask("a", Duration::from_secs(1)).await });
        let b = tokio::spawn(async move { second.ask("a", Duration::from_secs(1)).await });
        // 两个请求都到了再处理
        while rx.len() < 2 {
            tokio::task::yield_now().await;
        }
        let reply = rx.recv().await.unwrap();
        answer_checks(reply, &mut rx, &Ok::<usize, anyhow::Error>(2));
        assert_eq!(a.await.unwrap(), Ok(2));
        assert_eq!(b.await.unwrap(), Ok(2));

        let mut rx = checks.register("b");
        let c = {
            let c = checks.clone();
            tokio::spawn(async move { c.ask("b", Duration::from_secs(1)).await })
        };
        let reply = rx.recv().await.unwrap();
        answer_checks(
            reply,
            &mut rx,
            &Err::<usize, _>(anyhow::anyhow!("NO 服务器忙")),
        );
        assert!(c.await.unwrap().unwrap_err().contains("服务器忙"));
    }

    #[test]
    fn notification_display_labels_never_replace_canonical_folder_targets() {
        let mails: Vec<_> = (1..=5)
            .map(|uid| ("Sender".to_string(), "Subject".to_string(), uid))
            .collect();
        let mut prefs = crate::prefs::Prefs::default();
        for mode in [
            crate::prefs::NotifyContent::Full,
            crate::prefs::NotifyContent::Hidden,
        ] {
            prefs.notify_content = mode;
            let payloads = notification_payloads(
                &prefs,
                "acct",
                "mail@example.invalid",
                "INBOX/&Xn9USg-",
                "归档",
                &mails,
                600,
            );
            assert!(!payloads.is_empty());
            assert!(payloads.iter().all(|p| p.folder == "INBOX/&Xn9USg-"));
            if mode == crate::prefs::NotifyContent::Full {
                assert!(payloads[0].title.contains("归档"));
                let summary = payloads.iter().find(|p| p.uid.is_none()).unwrap();
                assert!(summary.body.contains("归档"));
            }
        }
    }

    #[test]
    fn extra_folder_cursor_moves_only_when_committed() {
        let mut seen = FolderCursors::default();
        assert!(
            seen.check("Work", 7, 10, 1_000).is_none(),
            "第一次只记位置，不提醒旧邮件"
        );
        assert!(seen.check("Work", 7, 10, 2_000).is_none());
        let mark = seen.check("Work", 7, 13, 3_000).unwrap();
        assert_eq!(
            (mark.next, mark.checked_at),
            (10, 2_000),
            "没变化的检查也刷新时间"
        );
        // 没提交（例如拉取失败）时，下次还从原位置开始
        assert_eq!(seen.check("Work", 7, 13, 4_000).unwrap().next, 10);
        seen.commit("Work", 7, 13, 4_000);
        assert!(seen.check("Work", 7, 13, 5_000).is_none());
        assert!(
            seen.check("Work", 8, 2, 6_000).is_none(),
            "文件夹重建后重新记位置"
        );
        assert_eq!(seen.check("Work", 8, 3, 7_000).unwrap().next, 2);
        seen.keep(&["Other".to_string()]);
        assert!(
            seen.check("Work", 8, 9, 8_000).is_none(),
            "取消提醒后再加回来不补发旧邮件"
        );
    }

    fn raw(from: &str, subject: &str) -> String {
        raw_at(from, subject, &chrono::Utc::now())
    }

    fn raw_at(from: &str, subject: &str, at: &chrono::DateTime<chrono::Utc>) -> String {
        format!(
            "From: {from}\r\nSubject: {subject}\r\nX-Internal-Date: {}\r\n\r\nbody\r\n",
            at.format("%d-%b-%Y %H:%M:%S +0000")
        )
    }

    fn inbox_cursor() -> Cursor {
        Cursor {
            uid_validity: 3,
            last_uid: 0,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn extra_folders_report_only_new_mail_and_return_to_the_inbox() {
        use crate::test_imap;
        let server = test_imap::state("IDLE", &[("INBOX", 3), ("Work", 7), ("Bills", 9)]);
        {
            let mut st = server.lock().unwrap();
            st.add("Work", &raw("old@x.com", "旧邮件"), &[]);
        }
        let mut s = test_imap::session(server.clone()).await;
        s.select(INBOX).await.unwrap();
        let mut cursor = inbox_cursor();
        let folders = vec!["Work".to_string(), "Gone".to_string()];
        // 第一次只记位置；不存在的文件夹跳过，连接照常可用
        let (news, _) = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        assert!(news.is_empty());
        {
            let mut st = server.lock().unwrap();
            st.add("Work", &raw("boss@x.com", "季度报价"), &[]);
            st.add("Work", &raw("me@x.com", "已读的"), &["\\Seen"]);
            st.commands.clear();
        }
        let (news, inbox_next) = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        assert_eq!(inbox_next, None);
        assert_eq!(news.len(), 1);
        assert_eq!(news[0].0, "Work");
        let subjects: Vec<_> = news[0].1.iter().map(|m| m.subject.as_str()).collect();
        assert_eq!(
            subjects,
            vec!["已读的", "季度报价"],
            "新的在前；已读过滤留给通知层"
        );
        assert!(
            news[0]
                .1
                .iter()
                .all(|m| m.folder == "Work" && m.account_id == "a")
        );
        let commands = server.lock().unwrap().commands.clone();
        assert!(
            commands.iter().any(|c| c.starts_with("EXAMINE")),
            "{commands:?}"
        );
        assert_eq!(
            commands.last().map(String::as_str),
            Some("SELECT \"INBOX\""),
            "{commands:?}"
        );
        // 没有变化时只发 STATUS，不离开收件箱
        server.lock().unwrap().commands.clear();
        let (news, _) = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        assert!(news.is_empty());
        let commands = server.lock().unwrap().commands.clone();
        assert!(
            commands.iter().all(|c| c.starts_with("STATUS")),
            "{commands:?}"
        );
    }

    #[tokio::test]
    async fn old_mail_moved_into_a_watched_folder_is_not_announced() {
        use crate::test_imap;
        let server = test_imap::state("IDLE", &[("INBOX", 3), ("Work", 7)]);
        let mut s = test_imap::session(server.clone()).await;
        s.select(INBOX).await.unwrap();
        let mut cursor = inbox_cursor();
        let folders = vec!["Work".to_string()];
        extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        let last_year = chrono::Utc::now() - chrono::Duration::days(300);
        {
            let mut st = server.lock().unwrap();
            for i in 0..80 {
                st.add(
                    "Work",
                    &raw_at("old@x.com", &format!("旧 {i}"), &last_year),
                    &[],
                );
            }
            st.add("Work", &raw("new@x.com", "新到的"), &[]);
            st.commands.clear();
        }
        let (news, _) = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        let subjects: Vec<_> = news
            .iter()
            .flat_map(|(_, m)| m)
            .map(|m| m.subject.as_str())
            .collect();
        assert_eq!(subjects, vec!["新到的"], "移进来的旧邮件不提醒");
        let commands = server.lock().unwrap().commands.clone();
        let fetch = commands
            .iter()
            .find(|c| c.starts_with("UID FETCH"))
            .unwrap();
        assert!(
            fetch.starts_with("UID FETCH 32:*"),
            "最多只看最后 50 封：{fetch}"
        );
    }

    #[tokio::test]
    async fn mail_already_announced_from_the_inbox_is_not_repeated_for_a_label() {
        use crate::test_imap;
        let server = test_imap::state("IDLE", &[("INBOX", 3), ("Label", 7)]);
        let mut s = test_imap::session(server.clone()).await;
        s.select(INBOX).await.unwrap();
        let mut cursor = inbox_cursor();
        let folders = vec!["Label".to_string()];
        extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        let mail = raw("boss@x.com", "同一封");
        server.lock().unwrap().add("Label", &mail, &[]);
        // 同一封邮件刚在收件箱提醒过（Gmail 标签就是这样）
        let inbox = test_imap::state("", &[("INBOX", 3)]);
        inbox.lock().unwrap().add("INBOX", &mail, &[]);
        let mut other = test_imap::session(inbox).await;
        other.select(INBOX).await.unwrap();
        let seen = imap::fetch_summaries(&mut other, "1", "a", INBOX)
            .await
            .unwrap();
        cursor.remember_inbox(&seen);
        let (news, _) = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        assert!(news.is_empty(), "不重复提醒");
    }

    #[tokio::test]
    async fn failed_fetch_keeps_the_folder_position_for_the_next_try() {
        use crate::test_imap;
        let server = test_imap::state("IDLE", &[("INBOX", 3), ("Work", 7)]);
        let mut s = test_imap::session(server.clone()).await;
        s.select(INBOX).await.unwrap();
        let mut cursor = inbox_cursor();
        let folders = vec!["Work".to_string()];
        extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        {
            let mut st = server.lock().unwrap();
            st.add("Work", &raw("boss@x.com", "季度报价"), &[]);
            st.fail = vec!["EXAMINE".into()];
        }
        assert!(
            extra_folder_news(&mut s, "a", &folders, &mut cursor)
                .await
                .is_err()
        );
        // 重连后再试
        server.lock().unwrap().fail.clear();
        let mut s = test_imap::session(server.clone()).await;
        s.select(INBOX).await.unwrap();
        let (news, _) = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        assert_eq!(news.len(), 1, "上次没拉到的邮件不能丢");
    }

    #[tokio::test]
    async fn inbox_mail_arriving_during_the_folder_check_is_reported() {
        use crate::test_imap;
        let server = test_imap::state("IDLE", &[("INBOX", 3), ("Work", 7)]);
        let mut s = test_imap::session(server.clone()).await;
        s.select(INBOX).await.unwrap();
        let mut cursor = inbox_cursor();
        let folders = vec!["Work".to_string()];
        extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        {
            let mut st = server.lock().unwrap();
            st.add("Work", &raw("boss@x.com", "季度报价"), &[]);
            st.add("INBOX", &raw("x@y.com", "收件箱新邮件"), &[]);
        }
        let (_, inbox_next) = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        assert_eq!(inbox_next, Some(2), "切回收件箱时发现新邮件要马上同步");
    }

    #[tokio::test]
    async fn rebuilt_inbox_after_checking_folders_forces_a_resync() {
        use crate::test_imap;
        let server = test_imap::state("IDLE", &[("INBOX", 3), ("Work", 7)]);
        let mut s = test_imap::session(server.clone()).await;
        let mut cursor = inbox_cursor();
        let folders = vec!["Work".to_string()];
        extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .unwrap();
        {
            let mut st = server.lock().unwrap();
            st.add("Work", &raw("boss@x.com", "新"), &[]);
            st.mailbox("INBOX").validity = 4;
        }
        let error = extra_folder_news(&mut s, "a", &folders, &mut cursor)
            .await
            .err()
            .expect("收件箱重建后必须报错");
        assert!(error.to_string().contains("重新同步"), "{error:#}");
    }

    /// 服务器只发保活、从不推送 EXISTS 时，兜底必须按时结束等待。
    #[tokio::test]
    async fn idle_wait_falls_back_when_no_server_event_arrives() {
        let started = Instant::now();
        let got = wait_with_fallback(
            std::future::pending::<std::result::Result<(), anyhow::Error>>(),
            Duration::from_millis(20),
        )
        .await
        .unwrap();
        assert!(!got);
        assert!(started.elapsed() >= Duration::from_millis(20));
    }

    /// 内层等待再慢（例如被服务器保活反复续期），也不能推迟兜底硬超时。
    #[tokio::test]
    async fn idle_wait_fallback_wins_over_slower_inner_wait() {
        let started = Instant::now();
        let got = wait_with_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok::<(), anyhow::Error>(())
            },
            Duration::from_millis(20),
        )
        .await
        .unwrap();
        assert!(!got);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn idle_wait_returns_server_event_before_fallback() {
        let got = wait_with_fallback(
            async { Ok::<_, anyhow::Error>("exists") },
            Duration::from_secs(30),
        )
        .await
        .unwrap();
        assert!(got);
    }

    /// 连接错误不能被兜底吞掉，必须交给外层重连。
    #[tokio::test]
    async fn idle_wait_propagates_connection_errors() {
        let error = wait_with_fallback::<(), _, _>(
            async { Err::<(), _>(anyhow::anyhow!("连接断开")) },
            Duration::from_secs(30),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("连接断开"));
    }

    fn flag(uid: u32, seen: bool, flagged: bool, labels: Option<&[&str]>) -> FlagState {
        FlagState {
            uid,
            seen,
            flagged,
            gm_msgid: labels.map(|_| format!("gm-{uid}")),
            gm_labels: labels.map(|ls| ls.iter().map(|s| (*s).to_string()).collect()),
        }
    }

    #[test]
    fn flag_state_suppression_emits_only_on_change_revision_floor_or_expunge() {
        let mut cursor = Cursor {
            uid_validity: 7,
            min_uid: 10,
            ..Default::default()
        };
        let base = vec![
            flag(10, false, false, Some(&["\\Inbox"])),
            flag(11, true, false, Some(&["\\Inbox", "Work"])),
        ];

        assert!(
            cursor.take_flags_to_emit(Some(1), base.clone()).is_some(),
            "first snapshot must emit"
        );
        assert!(
            cursor.take_flags_to_emit(Some(1), base.clone()).is_none(),
            "identical FlagState list must suppress duplicate Event::Flags"
        );

        let mut flipped = base.clone();
        flipped[0].seen = true;
        assert!(
            cursor
                .take_flags_to_emit(Some(1), flipped.clone())
                .is_some(),
            "seen flag flip must emit"
        );
        assert!(
            cursor
                .take_flags_to_emit(Some(1), flipped.clone())
                .is_none()
        );

        let mut relabeled = flipped.clone();
        relabeled[1].gm_labels = Some(vec!["\\Inbox".into(), "Work".into(), "\\Important".into()]);
        assert!(
            cursor
                .take_flags_to_emit(Some(1), relabeled.clone())
                .is_some(),
            "Gmail label change must emit"
        );
        assert!(
            cursor
                .take_flags_to_emit(Some(1), relabeled.clone())
                .is_none()
        );

        assert!(
            cursor
                .take_flags_to_emit(Some(2), relabeled.clone())
                .is_some(),
            "flags_revision bump must emit even with identical items"
        );
        assert!(
            cursor
                .take_flags_to_emit(Some(2), relabeled.clone())
                .is_none()
        );

        cursor.rule_flags_floor = Some(5);
        assert!(
            cursor
                .take_flags_to_emit(Some(2), relabeled.clone())
                .is_some(),
            "rule_flags_floor must force emit to confirm deferred source removals"
        );
        cursor.rule_flags_floor = None;
        assert!(
            cursor
                .take_flags_to_emit(Some(2), relabeled.clone())
                .is_none()
        );

        let expunged = vec![relabeled[1].clone()];
        assert!(
            cursor
                .take_flags_to_emit(Some(2), expunged.clone())
                .is_some(),
            "missing UID (remote expunge) must emit"
        );
        assert!(
            cursor
                .take_flags_to_emit(Some(2), expunged.clone())
                .is_none()
        );

        cursor.reset_published_inbox_state();
        assert!(
            cursor.take_flags_to_emit(Some(2), expunged).is_some(),
            "reset after Event::Inbox or uid_validity change must emit again"
        );
    }

    #[test]
    fn unread_and_status_dedup_cover_imap_pop3_and_resets() {
        let mut cursor = Cursor::default();

        // IMAP unread dedup: (count, Some(flags_revision))
        assert!(cursor.should_emit_unread(5, Some(10)));
        assert!(!cursor.should_emit_unread(5, Some(10)));
        assert!(cursor.should_emit_unread(6, Some(10)));
        assert!(!cursor.should_emit_unread(6, Some(10)));
        assert!(cursor.should_emit_unread(6, Some(11)));
        assert!(!cursor.should_emit_unread(6, Some(11)));
        cursor.reset_published_inbox_state();
        assert!(cursor.should_emit_unread(6, Some(11)));

        // POP3 unread dedup: (count, None), plus UIDL-set change invalidation when local read offsets arrival/delete
        let mut pop3_cursor = Cursor {
            pop3_initialized: true,
            pop3_uidls: HashSet::from(["u1".to_string(), "u2".to_string()]),
            ..Default::default()
        };
        assert!(pop3_cursor.should_emit_unread(2, None));
        // Quiet poll (same UIDL set, same count) suppresses duplicate Event::Unread
        pop3_cursor.update_pop3_snapshot(HashSet::from(["u1".to_string(), "u2".to_string()]));
        assert!(!pop3_cursor.should_emit_unread(2, None));
        // Local read reduced UI unread to 1, then u3 arrived -> numeric count is still 2,
        // so UIDL set change must clear last_unread and force authoritative Event::Unread!
        pop3_cursor.update_pop3_snapshot(HashSet::from([
            "u1".to_string(),
            "u2".to_string(),
            "u3".to_string(),
        ]));
        assert!(pop3_cursor.should_emit_unread(2, None));
        assert!(!pop3_cursor.should_emit_unread(2, None));
        // Remote deletion offsetting a local mark-unread also changes UIDL set -> must emit!
        pop3_cursor.update_pop3_snapshot(HashSet::from(["u2".to_string(), "u3".to_string()]));
        assert!(pop3_cursor.should_emit_unread(2, None));
        assert!(pop3_cursor.should_emit_unread(3, None));
        pop3_cursor.reset_published_inbox_state();
        assert!(pop3_cursor.should_emit_unread(3, None));

        // Status dedup: (state, detail) & no offline <-> connecting ping-pong across retries
        assert!(cursor.should_emit_connecting());
        assert!(!cursor.should_emit_connecting());
        assert!(cursor.should_emit_status("online", "实时推送（约 5 分钟兜底检查）"));
        assert!(!cursor.should_emit_status("online", "实时推送（约 5 分钟兜底检查）"));
        assert!(cursor.should_emit_status("offline", "timeout"));
        assert!(
            !cursor.should_emit_connecting(),
            "offline retry must not flip back to connecting and defeat identical-error dedup"
        );
        assert!(!cursor.should_emit_status("offline", "timeout"));
        assert!(cursor.should_emit_status("offline", "tls reset"));
        assert!(cursor.should_emit_status("online", "实时推送（约 5 分钟兜底检查）"));
        assert!(
            cursor.should_emit_connecting(),
            "clean wake/restart from online emits connecting again"
        );
    }

    #[test]
    fn min_uid_slides_safely_only_when_unblocked_and_trims_last_flags_without_spurious_emit() {
        let mut cursor = Cursor {
            uid_validity: 9,
            min_uid: 1,
            ..Default::default()
        };

        let items_250: Vec<FlagState> = (1..=250).map(|uid| flag(uid, true, false, None)).collect();
        assert!(cursor.take_flags_to_emit(Some(1), items_250).is_some());
        assert!(
            !cursor.maybe_slide_min_uid(),
            "exact 250 items must not trigger sliding"
        );
        assert_eq!(cursor.min_uid, 1);

        let items_251: Vec<FlagState> = (1..=251).map(|uid| flag(uid, true, false, None)).collect();
        assert!(cursor.take_flags_to_emit(Some(1), items_251).is_some());

        // Blocked while rule_flags_floor is active
        cursor.rule_flags_floor = Some(1);
        assert!(!cursor.maybe_slide_min_uid());
        assert_eq!(cursor.min_uid, 1);
        cursor.rule_flags_floor = None;

        // Blocked while pending_rules is non-empty
        cursor.pending_rules.push(Summary {
            uid: 50,
            uid_validity: 9,
            ..Summary::default()
        });
        assert!(!cursor.maybe_slide_min_uid());
        assert_eq!(cursor.min_uid, 1);
        cursor.pending_rules.clear();

        // Eligible now: slides to items[251 - 150].uid == 102 and trims last_flags
        assert!(cursor.maybe_slide_min_uid());
        assert_eq!(cursor.min_uid, 102);
        let trimmed = cursor.last_flags.as_ref().unwrap();
        assert_eq!(trimmed.min_uid, 102);
        assert_eq!(trimmed.items.len(), 150);
        assert_eq!(trimmed.items.first().unwrap().uid, 102);
        assert_eq!(trimmed.items.last().unwrap().uid, 251);

        // Next cycle fetches 102:* -> identical 150 items must NOT emit a spurious Event::Flags
        let next_window: Vec<FlagState> = (102..=251)
            .map(|uid| flag(uid, true, false, None))
            .collect();
        assert!(
            cursor
                .take_flags_to_emit(Some(1), next_window.clone())
                .is_none(),
            "next cycle after min_uid slide must not emit spurious Event::Flags"
        );

        // A real change (expunge inside slid window) still emits
        let mut expunged = next_window;
        expunged.retain(|f| f.uid != 200);
        assert!(cursor.take_flags_to_emit(Some(1), expunged).is_some());
    }

    async fn noop_session_with_unsolicited(
        unsolicited_lines: &'static str,
    ) -> async_imap::Session<tokio::io::DuplexStream> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (client, server) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut line = String::new();
            for reply in [
                (String::new(), "OK LOGIN completed"),
                (unsolicited_lines.to_string(), "OK NOOP completed"),
            ] {
                line.clear();
                if server.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                let tag = line.split_whitespace().next().unwrap().to_string();
                server.write_all(reply.0.as_bytes()).await.unwrap();
                server
                    .write_all(format!("{tag} {}\r\n", reply.1).as_bytes())
                    .await
                    .unwrap();
            }
        });
        async_imap::Client::new(client)
            .login("user", "pass")
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn non_idle_cadence_uses_light_polls_and_escalates_on_interval_manual_or_unsolicited() {
        assert_eq!(POLL, Duration::from_secs(30));
        assert_eq!(POLL_FULL_SYNC_EVERY, 4);

        let mut cursor = Cursor::default();
        assert!(!cursor.next_poll_is_full(false, false));
        assert!(!cursor.next_poll_is_full(false, false));
        assert!(!cursor.next_poll_is_full(false, false));
        assert!(cursor.next_poll_is_full(false, false));
        assert!(!cursor.next_poll_is_full(false, false));
        // Manual check escalates immediately and resets quiet counter
        assert!(cursor.next_poll_is_full(true, false));
        assert!(!cursor.next_poll_is_full(false, false));

        // Verify real async-imap NOOP unsolicited response detection
        let mut quiet = noop_session_with_unsolicited("").await;
        quiet.noop().await.unwrap();
        assert!(!drain_unsolicited_needs_full_sync(&mut quiet));

        let mut keepalive = noop_session_with_unsolicited("* OK Still here\r\n").await;
        keepalive.noop().await.unwrap();
        assert!(!drain_unsolicited_needs_full_sync(&mut keepalive));

        for (label, line) in [
            ("EXISTS", "* 5 EXISTS\r\n"),
            ("EXPUNGE", "* 2 EXPUNGE\r\n"),
            ("RECENT", "* 1 RECENT\r\n"),
            ("FETCH", "* 3 FETCH (FLAGS (\\Seen))\r\n"),
            ("VANISHED", "* VANISHED 42\r\n"),
        ] {
            let mut s = noop_session_with_unsolicited(line).await;
            s.noop().await.unwrap();
            let escalated = drain_unsolicited_needs_full_sync(&mut s);
            assert!(
                escalated,
                "unsolicited {label} must escalate non-IDLE poll to full sync"
            );
            assert!(cursor.next_poll_is_full(false, escalated));
        }
    }

    #[test]
    fn reconnect_storm_window_escalates_backoff_and_recovers_after_window() {
        let mut backoff = ReconnectBackoff::default();
        let t0 = Instant::now();

        // First two healthy drops (>60s uptime) within 10 min reconnect immediately
        assert_eq!(
            backoff.on_drop(t0, t0 + Duration::from_secs(120)),
            None,
            "1st healthy drop reconnects immediately"
        );
        assert_eq!(
            backoff.on_drop(t0 + Duration::from_secs(120), t0 + Duration::from_secs(240),),
            None,
            "2nd healthy drop reconnects immediately"
        );
        // 3rd+ drops inside 10 min enter reconnect storm even with >60s uptime: 5 -> 15 -> 30 -> 60 -> 60
        assert_eq!(
            backoff.on_drop(t0 + Duration::from_secs(240), t0 + Duration::from_secs(360),),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            backoff.on_drop(t0 + Duration::from_secs(365), t0 + Duration::from_secs(480),),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            backoff.on_drop(t0 + Duration::from_secs(495), t0 + Duration::from_secs(570),),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            backoff.on_drop(t0 + Duration::from_secs(600), t0 + Duration::from_secs(670),),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            backoff.on_drop(t0 + Duration::from_secs(730), t0 + Duration::from_secs(800),),
            Some(Duration::from_secs(60))
        );

        // Once >10 min pass with no drops, old entries age out and immediate reconnect is restored
        assert_eq!(
            backoff.on_drop(
                t0 + Duration::from_secs(860),
                t0 + Duration::from_secs(1500),
            ),
            None,
            "storm must clear once prior drops fall outside 10-min window"
        );

        // Even a quick failure after >10 min idle must not inherit stale 60s storm backoff
        let mut aged_quick = ReconnectBackoff::default();
        assert_eq!(
            aged_quick.on_drop(t0, t0 + Duration::from_secs(2)),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            aged_quick.on_drop(t0 + Duration::from_secs(3), t0 + Duration::from_secs(5)),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            aged_quick.on_drop(t0 + Duration::from_secs(7), t0 + Duration::from_secs(9)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            aged_quick.on_drop(t0 + Duration::from_secs(14), t0 + Duration::from_secs(16)),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            aged_quick.on_drop(t0 + Duration::from_secs(31), t0 + Duration::from_secs(33)),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            aged_quick.on_drop(t0 + Duration::from_secs(63), t0 + Duration::from_secs(65)),
            Some(Duration::from_secs(60))
        );
        // >10 min later (e.g. waking from sleep) a quick failure starts fresh at 1s, not 60s
        assert_eq!(
            aged_quick.on_drop(t0 + Duration::from_secs(700), t0 + Duration::from_secs(702),),
            Some(Duration::from_secs(1)),
            "aged-out storm state must reset even on a quick failure"
        );

        // Clean restart clears storm state and fast-failure backoff
        let mut quick = ReconnectBackoff::default();
        assert_eq!(
            quick.on_drop(t0, t0 + Duration::from_secs(2)),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            quick.on_drop(t0 + Duration::from_secs(3), t0 + Duration::from_secs(5)),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            quick.on_drop(t0 + Duration::from_secs(7), t0 + Duration::from_secs(9)),
            Some(Duration::from_secs(5))
        );
        quick.on_clean_restart();
        assert_eq!(
            quick.on_drop(t0 + Duration::from_secs(10), t0 + Duration::from_secs(12)),
            Some(Duration::from_secs(1))
        );
    }

    #[tokio::test]
    async fn account_wakes_targets_single_offline_watcher_without_waking_peers_or_spinning_on_close()
     {
        let (global_tx, _) = broadcast::channel(4);
        let wakes = AccountWakes::default();
        let tx_online = wakes.register("online_acct");
        let tx_offline = wakes.register("offline_acct");

        let mut rx_online = WakeRx {
            global: global_tx.subscribe(),
            account: tx_online.subscribe(),
        };
        let mut rx_offline = WakeRx {
            global: global_tx.subscribe(),
            account: tx_offline.subscribe(),
        };
        assert!(wakes.is_listening("online_acct"));
        assert!(wakes.is_listening("offline_acct"));

        assert!(wakes.wake("offline_acct"));
        timeout(Duration::from_millis(50), rx_offline.recv())
            .await
            .expect("offline account should wake immediately");
        assert!(
            timeout(Duration::from_millis(25), rx_online.recv())
                .await
                .is_err(),
            "online account IDLE watcher must NOT be disturbed by peer wake"
        );

        // 即使单账号 sender 被移除并 drop，WakeRx 也不得空转假唤醒
        wakes.remove("offline_acct");
        drop(tx_offline);
        assert!(
            timeout(Duration::from_millis(25), rx_offline.recv())
                .await
                .is_err(),
            "dropped account sender must park rather than busy-spin"
        );
    }
}
