//! MailBeacon 邮件客户端。
//!
//! 每个账号三条 IMAP 连接：
//! - 同步连接（sync.rs）：常驻 IDLE 盯收件箱，新邮件实时推给界面；
//! - 命令连接（lanes.rs）：翻页、摘要、标记、移动等按需操作，空闲超过一分钟先探活再用；
//! - 读信连接（lanes.rs）：下载邮件原文，大邮件不挡住翻页和摘要。

mod account_access;
mod account_repair;
mod app_menu;
mod app_migration;
mod archive_source;
mod attachment_index;
mod attachment_preview;
mod auto_download;
mod body_download;
mod body_store;
mod bulk_download;
mod cache_arrival;
mod cache_attachments;
mod cache_cleanup;
mod cache_policy;
mod cache_warm;
mod compose_recovery;
mod config;
mod contacts;
mod credentials;
#[cfg(test)]
mod download_live_tests;
mod download_protocol;
mod download_resume;
mod drafts;
mod durable_fs;
#[cfg(test)]
mod e2e;
mod export;
mod html_mail;
mod imap;
mod lanes;
#[cfg(target_os = "macos")]
mod macos_notify;
mod mail_read_commands;
mod mail_ref;
mod mime;
mod notification_route;
mod offline;
mod open_with;
mod operations;
mod outbox;
mod pop3;
mod prefs;
mod private_fs;
mod productivity_commands;
mod proxy;
mod remote_image;
mod rules;
mod saved_views;
mod search_index;
mod send_records;
mod sending;
mod sidebar_counts;
mod smtp;
mod sync;
mod system_proxy;
mod templates;
#[cfg(test)]
mod test_imap;
mod threads;
#[cfg(any(target_os = "macos", test))]
mod translation;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use futures::future::BoxFuture;
use serde::Serialize;
use tauri::menu::MenuBuilder;
use tauri::{AppHandle, Emitter, Manager, State, async_runtime::JoinHandle};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use tokio::{sync::broadcast, time::timeout};

use config::{Account, NewAccount, Store};
use imap::{Folder, MessageView, OP_TIMEOUT, Preview, Summary};
#[cfg(test)]
use open_with::open_with_app;
use open_with::{OpenWithApp, installed_apps, is_mac_app, recommended_apps};
use sync::Event;

type CmdResult<T> = std::result::Result<T, String>;

tokio::task_local! {
    /// Capture before an interactive request waits for a connection or text
    /// preview. Cleanup must also revoke these not-yet-downloading operations.
    static CACHE_WRITE_TICKET: Option<body_store::CacheWriteTicket>;
}

fn body_write_ticket(
    disk: Option<&Arc<body_store::BodyStore>>,
    account: &str,
    origin: body_store::CacheOrigin,
) -> Option<body_store::CacheWriteTicket> {
    CACHE_WRITE_TICKET
        .try_with(|ticket| {
            ticket
                .as_ref()
                .filter(|ticket| ticket.account == account && ticket.origin == origin)
                .cloned()
        })
        .ok()
        .flatten()
        .or_else(|| disk.map(|disk| disk.begin_write(account, origin)))
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

type Cmd = lanes::Conn<imap::ImapStream>;

/// UID 只有在同一 UIDVALIDITY 内才唯一，文件夹重建后不能复用旧原文。
type MsgKey = (String, String, u32, u32);
type CachedBody = (Arc<Vec<u8>>, i64);
const BODY_CACHE_BYTES: usize = 64 * 1024 * 1024;
const BODY_CACHE_MAX_ENTRIES: usize = 30;
const VIEW_CACHE_BYTES: usize = 32 * 1024 * 1024;
const VIEW_CACHE_MAX_ENTRIES: usize = 30;
static SEARCH_NETWORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn view_approx_bytes(view: &MessageView) -> usize {
    512 + view.subject.len()
        + view.from.name.len()
        + view.from.addr.len()
        + view.html.as_ref().map_or(0, String::len)
        + view.reply_html.as_ref().map_or(0, String::len)
        + view.text.len()
        + view
            .attachments
            .iter()
            .map(|a| a.name.len() + 32)
            .sum::<usize>()
}

#[derive(Default)]
struct BodyCache {
    removed_accounts: std::collections::HashSet<String>,
    entries: VecDeque<(MsgKey, CachedBody)>,
    bytes: usize,
    /// 已解析完成的 `Arc<MessageView>` 热缓存（严格作为 `entries` 子集同步淘汰），二次点开 <1ms 直接返回
    views: VecDeque<(MsgKey, Arc<MessageView>, usize)>,
    view_bytes: usize,
    /// 磁盘上的原文缓存（只给 IMAP 用），重启后看过的邮件不用重新下载
    disk: Option<Arc<body_store::BodyStore>>,
    /// 自动下载、全量下载存下来的邮件，只读地当缓存用
    archives: Option<Arc<archive_source::ArchiveSource>>,
    /// 本地索引引用：磁盘缓存容量淘汰时查询未读/星标状态做分层保护
    search_index: Option<Arc<search_index::SearchIndex>>,
}

impl BodyCache {
    fn with_disk(disk: Arc<body_store::BodyStore>) -> Self {
        Self {
            disk: Some(disk),
            ..Self::default()
        }
    }

    fn sync_views_to_entries(&mut self) {
        let live: std::collections::HashSet<MsgKey> =
            self.entries.iter().map(|(k, _)| k.clone()).collect();
        self.views.retain(|(k, _, _)| live.contains(k));
        self.view_bytes = self.views.iter().map(|(_, _, cost)| *cost).sum();
    }

    fn insert(&mut self, key: MsgKey, raw: Arc<Vec<u8>>, date: i64) {
        if self
            .removed_accounts
            .contains(mail_ref::storage_account(&key.0))
        {
            return;
        }
        self.entries.retain(|(k, _)| *k != key);
        self.views.retain(|(k, _, _)| *k != key);
        self.bytes = self.entries.iter().map(|(_, (v, _))| v.len()).sum();
        self.view_bytes = self.views.iter().map(|(_, _, cost)| *cost).sum();
        // 大邮件仍可打开/导出，只是不长期留在缓存中。
        if raw.len() > BODY_CACHE_BYTES {
            return;
        }
        while self.entries.len() >= BODY_CACHE_MAX_ENTRIES
            || self.bytes > BODY_CACHE_BYTES - raw.len()
        {
            if let Some((evicted_key, (old, _))) = self.entries.pop_front() {
                self.bytes -= old.len();
                self.views.retain(|(k, _, _)| *k != evicted_key);
            }
        }
        self.view_bytes = self.views.iter().map(|(_, _, cost)| *cost).sum();
        self.bytes += raw.len();
        self.entries.push_back((key, (raw, date)));
    }

    /// 真 LRU 查询：命中时将条目移到队尾（MRU），淘汰时优先驱逐最久未访问的条目。
    fn get(&mut self, key: &MsgKey) -> Option<CachedBody> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, val) = self.entries.remove(pos)?;
        let out = val.clone();
        self.entries.push_back((k, val));
        Some(out)
    }

    fn peek(&self, key: &MsgKey) -> Option<CachedBody> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    fn get_view(&mut self, key: &MsgKey) -> Option<Arc<MessageView>> {
        let pos = self.views.iter().position(|(k, _, _)| k == key)?;
        let (k, view, cost) = self.views.remove(pos)?;
        let out = view.clone();
        self.views.push_back((k, view, cost));
        Some(out)
    }

    fn insert_view(&mut self, key: MsgKey, view: Arc<MessageView>) {
        if view.partial
            || view.download_deferred
            || self
                .removed_accounts
                .contains(mail_ref::storage_account(&key.0))
            || !self.entries.iter().any(|(k, _)| *k == key)
        {
            return;
        }
        let cost = view_approx_bytes(&view);
        if cost > VIEW_CACHE_BYTES {
            return;
        }
        self.views.retain(|(k, _, _)| *k != key);
        self.view_bytes = self.views.iter().map(|(_, _, c)| *c).sum();
        while self.views.len() >= VIEW_CACHE_MAX_ENTRIES
            || self.view_bytes > VIEW_CACHE_BYTES - cost
        {
            if let Some((_, _, old_cost)) = self.views.pop_front() {
                self.view_bytes -= old_cost;
            }
        }
        self.view_bytes += cost;
        self.views.push_back((key, view, cost));
    }

    fn remove_receive_account(&mut self, id: &str) {
        self.removed_accounts.insert(id.to_string());
        self.entries
            .retain(|(key, _)| mail_ref::storage_account(&key.0) != id);
        self.bytes = self.entries.iter().map(|(_, (v, _))| v.len()).sum();
        self.sync_views_to_entries();
    }
    fn remove_account(&mut self, id: &str) {
        self.entries.retain(|(k, _)| k.0 != id);
        self.bytes = self.entries.iter().map(|(_, (v, _))| v.len()).sum();
        self.sync_views_to_entries();
    }

    fn retain(&mut self, keep: impl FnMut(&(MsgKey, CachedBody)) -> bool) {
        self.entries.retain(keep);
        self.bytes = self.entries.iter().map(|(_, (v, _))| v.len()).sum();
        self.sync_views_to_entries();
    }
}

pub(crate) fn parse_or_cached_view(
    cache: &Mutex<BodyCache>,
    key: &MsgKey,
    raw: &[u8],
    date: i64,
    validity: u32,
) -> Result<MessageView> {
    if let Some(view) = cache.lock().unwrap().get_view(key) {
        let mut cloned = (*view).clone();
        cloned.uid_validity = Some(validity);
        return Ok(cloned);
    }
    let mut parsed = imap::parse_message(raw, date)?;
    parsed.uid_validity = Some(validity);
    if !parsed.partial && !parsed.download_deferred {
        cache
            .lock()
            .unwrap()
            .insert_view(key.clone(), Arc::new(parsed.clone()));
    }
    Ok(parsed)
}

pub(crate) async fn parse_or_cached_view_async(
    cache: Arc<Mutex<BodyCache>>,
    key: MsgKey,
    raw: Arc<Vec<u8>>,
    date: i64,
    validity: u32,
) -> Result<MessageView> {
    if let Some(view) = cache.lock().unwrap().get_view(&key) {
        let mut cloned = (*view).clone();
        cloned.uid_validity = Some(validity);
        return Ok(cloned);
    }
    tokio::task::spawn_blocking(move || parse_or_cached_view(&cache, &key, &raw, date, validity))
        .await
        .map_err(|e| anyhow!("解析邮件线程异常：{e}"))?
}

/// 界面启动时一次性拿到的当前状态；之后靠 "mail" 事件增量更新。
#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Live {
    state: String,
    detail: String,
    unread: usize,
    inbox: Vec<Summary>,
}

/// 后台缓存预热任务（见 cache_warm.rs）。`generation` 防止已取消的旧任务改写新任务的进度。
struct WarmJob {
    generation: u64,
    progress: cache_warm::Progress,
    handle: Option<JoinHandle<()>>,
}

/// 本地搜索索引的后台任务状态：进度 + 最近一次检查时间。
/// 建完的进度保留在这里，30 秒内不重复去服务器枚举 UID。
struct SearchJob {
    progress: search_index::Progress,
    checked_at: Instant,
}

struct ListIndexJob {
    started: Option<Instant>,
    active: bool,
    failed: bool,
    refresh_pending: bool,
    account_id: String,
    folder: String,
}

// Called with list_index_jobs locked. Incomplete folders remain queued while a
// different folder owns the shared worker. Explicit refreshes also queue one
// follow-up for the active folder and bypass the ordinary retry cooldown.
fn claim_list_index(
    jobs: &mut HashMap<String, ListIndexJob>,
    running: &AtomicBool,
    key: &str,
    account_id: &str,
    folder: &str,
    force: bool,
) -> bool {
    let job = jobs.entry(key.to_owned()).or_insert_with(|| ListIndexJob {
        started: None,
        active: false,
        failed: false,
        refresh_pending: false,
        account_id: account_id.to_owned(),
        folder: folder.to_owned(),
    });
    if running.load(Ordering::SeqCst) {
        if force || !job.active {
            job.refresh_pending = true;
        }
        return false;
    }
    if !force
        && job.started.is_some_and(|started| {
            let cooldown = if job.failed { 30 } else { 300 };
            started.elapsed() < Duration::from_secs(cooldown)
        })
    {
        return false;
    }
    job.started = Some(Instant::now());
    job.active = true;
    job.failed = false;
    job.refresh_pending = false;
    running.store(true, Ordering::SeqCst);
    true
}

fn finish_list_index(
    jobs: &mut HashMap<String, ListIndexJob>,
    running: &AtomicBool,
    key: &str,
    succeeded: bool,
) {
    if let Some(job) = jobs.get_mut(key) {
        job.active = false;
        job.failed = !succeeded;
        job.started = Some(Instant::now());
    }
    running.store(false, Ordering::SeqCst);
}

fn list_headers_ready(progress: &search_index::Progress) -> bool {
    progress.complete || (progress.total > 0 && progress.indexed == progress.total)
}

#[derive(Default)]
struct BackgroundDeltaJob {
    running: bool,
    dirty: bool,
}

pub struct AppState {
    compose_recovery: compose_recovery::ComposeRecovery,
    send_buffer_wake: tokio::sync::Notify,
    mail_reminders_wake: tokio::sync::Notify,
    compose_publish_gate: tokio::sync::Mutex<()>,
    mail_reminder_scans: Mutex<HashMap<String, Arc<AtomicBool>>>,
    operations: std::result::Result<operations::Journal, String>,
    store: Mutex<Store>,
    credentials: std::result::Result<credentials::Store, String>,
    secrets: Mutex<HashMap<String, credentials::AccountSecrets>>,
    account_gates: Mutex<HashMap<String, Arc<tokio::sync::RwLock<()>>>>,
    watchers: Mutex<HashMap<String, JoinHandle<()>>>,
    download_workers: Mutex<HashMap<String, JoinHandle<()>>>,
    download_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    auto_downloads: Mutex<HashMap<String, auto_download::Status>>,
    bulk_downloads: Mutex<HashMap<String, bulk_download::Task>>,
    download_wake: broadcast::Sender<String>,
    /// 每个账号的命令连接和读信连接
    lanes: lanes::Lanes<imap::ImapStream>,
    /// 每个账号最近一次打开邮件的序号
    turns: Arc<lanes::Turns>,
    /// 所有写入须经 `set_cached_folders` / `clear_cached_folders` 以联动推进 `catalog_revs`。
    folders: Mutex<HashMap<String, Vec<Folder>>>,
    catalog_revs: Mutex<HashMap<String, u64>>,
    live: Mutex<HashMap<String, Live>>,
    /// 摘要请求（部分 FETCH）出错过的账号，不再请求，避免反复断线重连
    no_preview: Mutex<std::collections::HashSet<String>>,
    /// 邮件结构（BODYSTRUCTURE）解析不了的账号，不再先出文字
    no_text_first: Mutex<std::collections::HashSet<String>>,
    /// 最近打开的几封邮件原文，保存附件时不用再下载
    bodies: Arc<Mutex<BodyCache>>,
    /// POP3 账号的稳定 id、列表缓存和本地已读状态；锁同时串行化该账号的 POP3 连接
    pop3: Mutex<HashMap<String, pop3::SharedMailbox>>,
    /// 写信时选中的本地文件（令牌 → 路径）
    attachments: drafts::AttachmentRegistry,
    /// POP3、没有草稿箱或离线时的本地草稿
    local_drafts: drafts::LocalDrafts,
    /// 定时发送的邮件
    outbox: outbox::Outbox,
    send_records: std::result::Result<Arc<send_records::Store>, String>,
    send_records_wake: tokio::sync::Notify,
    send_copy: tokio::sync::Mutex<()>,
    /// 叫醒后台发送任务（刚定了时间、改了时间、立即发送）
    outbox_wake: tokio::sync::Notify,
    /// 后台到点发送和「立即发送」不能同时发同一封
    outbox_send: tokio::sync::Mutex<()>,
    /// 已经发出、但本地副本没删掉的定时邮件：不能再发。
    /// 所有写入须经 `mark_outbox_sent` / `extend_outbox_sent` 以联动推进 `outbox_sent_rev`。
    outbox_sent: Mutex<std::collections::HashSet<(String, u32)>>,
    outbox_sent_rev: AtomicU64,
    /// 本地数据库：通讯录、最近联系人等。打不开时为错误信息，其余功能照常使用。
    db: std::result::Result<contacts::Db, String>,
    /// 已记录过发件人的邮件（账号、文件夹、UID），同一封邮件只记一次
    recorded_senders: Mutex<std::collections::HashSet<(String, String, u32)>>,
    /// 通知、托盘、开机启动等应用偏好（存在本地数据库里）
    prefs: Mutex<prefs::Prefs>,
    /// 收信规则（按顺序执行）
    rules: Mutex<Vec<rules::Rule>>,
    /// 每个账号执行规则时要记住的东西（看到哪里了、移走过哪些、失败了几次）
    rule_memory: Mutex<HashMap<String, rules::Memory>>,
    /// 服务器不支持按邮件头搜索的账号（及发现的时间）：一小时内会话里只显示已加载的邮件
    no_thread_search: Mutex<HashMap<String, Instant>>,
    /// 本地搜索索引：邮件摘要和正文开头存在 local.db，搜索不再依赖服务器 IMAP SEARCH
    search_index: std::result::Result<Arc<search_index::SearchIndex>, String>,
    /// 每个「账号|文件夹」的索引进度（内存里，跨搜索复用）
    search_jobs: Arc<Mutex<HashMap<String, SearchJob>>>,
    sidebar_count_jobs: Mutex<HashMap<String, sidebar_counts::Refresh>>,
    sidebar_counts_cache: Mutex<
        HashMap<
            String,
            (
                sidebar_counts::AccountCountKey,
                sidebar_counts::AccountCounts,
            ),
        >,
    >,
    /// 每个「账号|文件夹」的索引连续失败了几次（决定多久后自动再试），以及是否已经排了一次重试
    search_failures: Arc<Mutex<HashMap<String, (u32, bool)>>>,
    /// 打开没索引过的文件夹时，后台补建摘要索引的上次开始时间（防抖）
    list_index_jobs: Mutex<HashMap<String, ListIndexJob>>,
    /// 各文件夹这次会话里确认过的 UIDVALIDITY（账号|文件夹 → 值）：打开已缓存
    /// 的邮件时先用它读本地缓存，不用每次等服务器 SELECT
    body_validity: Mutex<HashMap<String, u32>>,
    /// 本机安装的 App（「打开方式」兜底）：第一次扫描后缓存，右键附件不用每次重扫
    installed_apps: Mutex<Option<Vec<OpenWithApp>>>,
    /// 同时只允许一个摘要索引补建任务：快速切文件夹时不会同时开好几条连接
    list_index_running: Arc<AtomicBool>,
    /// 每个账号的后台缓存预热：进度和正在跑的任务
    cache_warm: Arc<Mutex<HashMap<String, WarmJob>>>,
    cache_arrivals: Arc<cache_arrival::Manager>,
    cache_cleanup_wake: tokio::sync::Notify,
    server_caps: Mutex<HashMap<String, imap::ServerCaps>>,
    pending_flag_flusher: mail_read_commands::PendingFlagFlusher,
    gmail_delta_jobs: Mutex<HashMap<String, BackgroundDeltaJob>>,
    freshness_jobs: Mutex<HashMap<String, Instant>>,
    wake: broadcast::Sender<()>,
    /// 按账号独立触发的轻量唤醒通道（仅针对离线账号重连，绝不惊扰健康在线 IDLE 会话）
    account_wakes: sync::AccountWakes,
    /// 单账号轻量唤醒的 3 秒最小冷却防抖记录
    offline_wake_cooldown: Mutex<HashMap<String, Instant>>,
    /// 界面「收取」按钮的请求，交给各账号的收信连接处理
    checks: sync::CheckMail,
    /// 主窗口当前是否可见（与前端 `document.hidden` 构成双信号挂起机制）。
    main_window_visible: AtomicBool,
}

impl AppState {
    fn configured_account(&self, id: &str) -> Result<Account> {
        self.store
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("账号不存在"))
    }

    pub(crate) fn receive_namespace(&self, id: &str) -> Result<String> {
        Ok(mail_ref::namespace(
            id,
            self.configured_account(id)?.receive_epoch,
        ))
    }

    pub(crate) fn set_cached_folders(&self, account_id: &str, folders: Vec<Folder>) {
        self.folders
            .lock()
            .unwrap()
            .insert(account_id.to_owned(), folders);
        let mut revs = self.catalog_revs.lock().unwrap();
        *revs.entry(account_id.to_owned()).or_default() += 1;
    }

    pub(crate) fn clear_cached_folders(&self, account_id: &str) {
        self.folders.lock().unwrap().remove(account_id);
        let mut revs = self.catalog_revs.lock().unwrap();
        *revs.entry(account_id.to_owned()).or_default() += 1;
    }

    pub(crate) fn catalog_revision(&self, account_id: &str) -> u64 {
        self.catalog_revs
            .lock()
            .unwrap()
            .get(account_id)
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn mark_outbox_sent(&self, account_id: String, id: u32) {
        let inserted = self.outbox_sent.lock().unwrap().insert((account_id, id));
        if inserted {
            self.outbox_sent_rev.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub(crate) fn extend_outbox_sent(&self, items: impl IntoIterator<Item = (String, u32)>) {
        let changed = {
            let mut sent = self.outbox_sent.lock().unwrap();
            let before = sent.len();
            sent.extend(items);
            sent.len() != before
        };
        if changed {
            self.outbox_sent_rev.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub(crate) fn outbox_sent_revision(&self) -> u64 {
        self.outbox_sent_rev.load(Ordering::Acquire)
    }

    pub(crate) fn evict_sidebar_counts_cache(&self, account_id: &str) {
        self.sidebar_counts_cache.lock().unwrap().remove(account_id);
    }

    /// 接收端点变更后只撤销旧身份的会话数据；磁盘旧快照保留但不再注册为当前缓存。
    pub(crate) fn invalidate_receive_identity(
        &self,
        account_id: &str,
        old_epoch: u64,
        new_epoch: u64,
    ) {
        if old_epoch == new_epoch {
            return;
        }
        let current = self
            .store
            .lock()
            .unwrap()
            .get(account_id)
            .map(|a| a.receive_epoch);
        if current != Some(new_epoch) {
            return;
        }
        if let Ok(records) = &self.send_records {
            if let Err(error) = records.invalidate_reminders(account_id, old_epoch, false) {
                eprintln!("旧邮箱提醒隔离失败：{error:#}");
            } else {
                self.mail_reminders_wake.notify_one();
            }
        }
        if let Some(scan) = self.mail_reminder_scans.lock().unwrap().get(account_id) {
            scan.store(true, Ordering::Release);
        }
        attachment_preview::cancel_account(account_id);
        self.cache_arrivals.stop(account_id);
        self.pending_flag_flusher.stop(account_id);
        self.server_caps.lock().unwrap().remove(account_id);
        let old_key = mail_ref::namespace(account_id, old_epoch);
        let prefix = format!("{old_key}|");
        self.sidebar_count_jobs.lock().unwrap().remove(&old_key);
        self.gmail_delta_jobs.lock().unwrap().remove(&old_key);
        self.freshness_jobs
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(&prefix));
        self.bodies.lock().unwrap().remove_account(&old_key);
        if let Some(disk) = self.body_store() {
            disk.clear_resume_account(&old_key);
        }
        self.body_validity
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(&prefix));
        self.search_jobs
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(&prefix));
        self.search_failures
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(&prefix));
        self.list_index_jobs
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(&prefix));
        self.clear_cached_folders(account_id);
        self.evict_sidebar_counts_cache(account_id);
        self.live.lock().unwrap().remove(account_id);
        self.pop3.lock().unwrap().remove(account_id);
        self.rule_memory.lock().unwrap().remove(account_id);
        self.recorded_senders
            .lock()
            .unwrap()
            .retain(|(id, _, _)| id != account_id);
        self.no_preview.lock().unwrap().remove(account_id);
        self.no_text_first.lock().unwrap().remove(account_id);
        self.no_thread_search.lock().unwrap().remove(account_id);
        if let Some(job) = self.cache_warm.lock().unwrap().remove(account_id) {
            if let Some(handle) = job.handle {
                handle.abort();
            }
        }
        if let Some(archives) = self.archives() {
            archives.remove_account(&old_key);
        }
    }

    fn rule_memory<R>(&self, account_id: &str, f: impl FnOnce(&mut rules::Memory) -> R) -> R {
        f(self
            .rule_memory
            .lock()
            .unwrap()
            .entry(account_id.to_string())
            .or_insert_with(|| rules::Memory::started(chrono::Utc::now().timestamp_millis())))
    }

    fn db(&self) -> Result<&contacts::Db> {
        self.db.as_ref().map_err(|e| anyhow!("{e}"))
    }

    fn credentials(&self) -> Result<&credentials::Store> {
        self.credentials.as_ref().map_err(|e| anyhow!("{e}"))
    }

    pub(crate) fn search_index(&self) -> Result<&Arc<search_index::SearchIndex>> {
        self.search_index.as_ref().map_err(|e| anyhow!("{e}"))
    }

    /// 把服务器上的最新摘要写进本地索引。索引还没建好时忽略（下次索引会补上）：
    /// 列表优先读本地索引，收信、改标记、移动之后要马上把变化写回去。
    pub(crate) fn index_upsert(
        &self,
        account_id: &str,
        folder: &str,
        uid_validity: u32,
        mails: &[Summary],
    ) {
        if mails.is_empty() {
            return;
        }
        let Ok(index) = self.search_index() else {
            return;
        };
        let Ok(acct) = self.configured_account(account_id) else {
            return;
        };
        if mails.iter().any(|m| m.receive_epoch != acct.receive_epoch) {
            return;
        }
        let storage = mail_ref::namespace(account_id, acct.receive_epoch);
        if let Err(e) = index
            .record_snapshot(&storage, folder, uid_validity)
            .and_then(|_| index.upsert_summaries(&storage, folder, uid_validity, mails))
        {
            eprintln!("更新本地索引失败（{folder}）：{e:#}");
        }
    }

    pub(crate) fn set_server_caps(&self, account_id: &str, caps: imap::ServerCaps) {
        self.server_caps
            .lock()
            .unwrap()
            .insert(account_id.to_string(), caps);
    }

    pub(crate) fn server_caps(&self, account_id: &str) -> Option<imap::ServerCaps> {
        self.server_caps.lock().unwrap().get(account_id).copied()
    }

    pub(crate) fn flags_revision(&self, acct: &Account, folder: &str) -> Option<u64> {
        self.search_index().ok().map(|index| {
            index.flags_revision(&mail_ref::namespace(&acct.id, acct.receive_epoch), folder)
        })
    }

    #[allow(dead_code)]
    pub(crate) fn index_flags_if_current(
        &self,
        acct: &Account,
        folder: &str,
        validity: u32,
        revision: Option<u64>,
        flags: &[(u32, bool, bool)],
    ) -> bool {
        if !self.connection_is_current(acct) {
            return false;
        }
        let (Ok(index), Some(revision)) = (self.search_index(), revision) else {
            return false;
        };
        match index.update_flags_if_current(
            &mail_ref::namespace(&acct.id, acct.receive_epoch),
            folder,
            validity,
            revision,
            flags,
        ) {
            Ok(current) => current,
            Err(error) => {
                eprintln!("刷新本地索引的标记失败（{folder}）：{error:#}");
                false
            }
        }
    }

    pub(crate) fn index_flag_states_if_current(
        &self,
        app: &AppHandle,
        acct: &Account,
        folder: &str,
        validity: u32,
        revision: Option<u64>,
        items: &mut [imap::FlagState],
    ) -> bool {
        if !self.connection_is_current(acct) {
            return false;
        }
        let (Ok(index), Some(revision)) = (self.search_index(), revision) else {
            return false;
        };
        let storage = mail_ref::namespace(&acct.id, acct.receive_epoch);
        match index.update_flag_states_if_current(&storage, folder, validity, revision, items) {
            Ok((current, updates)) => {
                if current && !updates.is_empty() {
                    let mut by_sibling_folder: HashMap<
                        (String, u32),
                        (u64, u32, Vec<imap::FlagState>),
                    > = HashMap::new();
                    for u in updates {
                        if imap::mailbox_eq(&u.folder, folder) {
                            if let Some(target) = items.iter_mut().find(|i| i.uid == u.uid) {
                                target.seen = u.seen;
                                target.flagged = u.flagged;
                                if u.gm_labels.is_some() {
                                    target.gm_labels = u.gm_labels;
                                }
                            }
                        } else {
                            let entry = by_sibling_folder
                                .entry((u.folder, u.uid_validity))
                                .or_insert_with(|| (u.flags_revision, u.uid, Vec::new()));
                            entry.0 = entry.0.max(u.flags_revision);
                            entry.1 = entry.1.min(u.uid);
                            entry.2.push(imap::FlagState {
                                uid: u.uid,
                                seen: u.seen,
                                flagged: u.flagged,
                                gm_msgid: u.gm_msgid,
                                gm_labels: u.gm_labels,
                            });
                        }
                    }
                    for ((sib_folder, sib_uv), (sib_rev, min_uid, sib_items)) in by_sibling_folder {
                        sync::emit(
                            app,
                            Event::Flags {
                                account_id: &acct.id,
                                folder: &sib_folder,
                                uid_validity: sib_uv,
                                flags_revision: Some(sib_rev),
                                min_uid,
                                items: sib_items,
                                partial: true,
                            },
                        );
                    }
                }
                current
            }
            Err(error) => {
                eprintln!("刷新本地索引的标记失败（{folder}）：{error:#}");
                false
            }
        }
    }

    pub(crate) fn index_snapshot_summaries(
        &self,
        acct: &Account,
        folder: &str,
        validity: u32,
        revision: Option<u64>,
        mails: &mut [Summary],
    ) -> bool {
        if !self.connection_is_current(acct)
            || mails.iter().any(|m| m.receive_epoch != acct.receive_epoch)
        {
            return false;
        }
        let Ok(index) = self.search_index() else {
            return true;
        };
        index.snapshot_summaries_for_publish(
            &mail_ref::namespace(&acct.id, acct.receive_epoch),
            folder,
            validity,
            revision,
            mails,
        )
    }

    /// 界面改了某几封邮件的标记，同步到本地索引。
    pub(crate) fn index_set_flags(
        &self,
        account_id: &str,
        folder: &str,
        uids: &[u32],
        seen: Option<bool>,
        flagged: Option<bool>,
    ) {
        let Ok(index) = self.search_index() else {
            return;
        };
        let Ok(storage) = self.receive_namespace(account_id) else {
            return;
        };
        if let Err(e) = index.set_flags(&storage, folder, uids, seen, flagged) {
            eprintln!("更新本地索引的标记失败（{folder}）：{e:#}");
        }
    }

    /// 邮件在服务器上被删除或移走，从本地索引里去掉。
    pub(crate) fn index_remove(&self, account_id: &str, folder: &str, uids: &[u32]) {
        let Ok(index) = self.search_index() else {
            return;
        };
        let Ok(storage) = self.receive_namespace(account_id) else {
            return;
        };
        if let Err(e) = index.remove_uids(&storage, folder, uids) {
            eprintln!("清理本地索引失败（{folder}）：{e:#}");
        }
    }

    /// Remove confirmed rule moves only from the receiving connection's exact mailbox.
    /// Keep the configuration lock through the index write so an old connection
    /// cannot remove a reused UID after the account endpoint has changed.
    pub(crate) fn remove_rule_moves(
        &self,
        acct: &Account,
        validity: u32,
        uids: &[u32],
    ) -> Result<bool> {
        let store = self.store.lock().unwrap();
        if !store.get(&acct.id).is_some_and(|current| {
            current.connection_revision == acct.connection_revision
                && current.receive_epoch == acct.receive_epoch
        }) {
            return Ok(false);
        }
        if let Ok(index) = self.search_index() {
            let storage = mail_ref::namespace(&acct.id, acct.receive_epoch);
            for &uid in uids {
                index.remove_confirmed(&storage, "INBOX", validity, uid)?;
            }
        }
        Ok(true)
    }

    /// Retire a changed folder's complete cache before asking the UI to refresh it.
    /// Cached rows stay available offline; the next online load must check the server.
    pub(crate) fn folder_changed(
        &self,
        app: &AppHandle,
        acct: &Account,
        folder: &str,
    ) -> Result<bool> {
        {
            let store = self.store.lock().unwrap();
            if !store.get(&acct.id).is_some_and(|current| {
                current.connection_revision == acct.connection_revision
                    && current.receive_epoch == acct.receive_epoch
            }) {
                return Ok(false);
            }
            if let Ok(index) = self.search_index() {
                index.invalidate_folder(
                    &mail_ref::namespace(&acct.id, acct.receive_epoch),
                    folder,
                )?;
            }
        }
        let key = format!(
            "{}|{folder}",
            mail_ref::namespace(&acct.id, acct.receive_epoch)
        );
        if let Some(job) = self.search_jobs.lock().unwrap().get_mut(&key) {
            if !job.progress.running {
                job.checked_at = Instant::now() - Duration::from_secs(31);
            }
        }
        sync::emit(
            app,
            Event::FolderChanged {
                account_id: &acct.id,
                folder,
            },
        );
        Ok(true)
    }

    /// 有邮件移进了已索引的文件夹：忽略「刚检查过」的防抖，马上让后台补一次索引，
    /// 否则本地列表会一直缺着这几封。
    pub(crate) fn refresh_index_soon(&self, app: &AppHandle, account_id: &str, folder: &str) {
        if let Ok(mut jobs) = self.search_jobs.lock() {
            if let Some(job) = jobs.get_mut(&format!(
                "{}|{folder}",
                self.receive_namespace(account_id).unwrap_or_default()
            )) {
                if !job.progress.running {
                    job.checked_at = Instant::now() - Duration::from_secs(31);
                }
            }
        }
        if let Err(e) = self.ensure_search_index(app, account_id, folder) {
            eprintln!("移动后刷新本地索引失败（{folder}）：{e:#}");
        }
    }

    /// 记下这次会话里服务器确认过的 UIDVALIDITY（收信连接 SELECT 到、或正常
    /// 打开邮件时确认到）。打开已缓存的邮件时用它直接读本地缓存。
    pub(crate) fn remember_body_validity(&self, account_id: &str, folder: &str, validity: u32) {
        if validity == 0 {
            return;
        }
        self.body_validity.lock().unwrap().insert(
            format!(
                "{}|{folder}",
                self.receive_namespace(account_id).unwrap_or_default()
            ),
            validity,
        );
    }

    fn known_body_validity(&self, account_id: &str, folder: &str) -> Option<u32> {
        self.body_validity
            .lock()
            .unwrap()
            .get(&format!(
                "{}|{folder}",
                self.receive_namespace(account_id).ok()?
            ))
            .copied()
    }

    fn preview_validity(
        &self,
        account_id: &str,
        storage: &str,
        folder: &str,
        expected: Option<u32>,
    ) -> Result<Option<u32>> {
        let indexed = self
            .search_index()
            .and_then(|index| index.folder_validity(storage, folder))
            .ok()
            .flatten();
        validate_preview_validity(
            expected,
            indexed,
            self.known_body_validity(account_id, folder),
        )
    }

    /// 打开一个还没索引过的文件夹时，后台补建摘要索引（只摘要，不下正文）。
    /// 建完后列表就能像收件箱一样从本地一次显示全部，不再一页 100 封。
    fn ensure_list_index(&self, app: &AppHandle, account_id: &str, folder: &str, force: bool) {
        let Ok(index) = self.search_index().cloned() else {
            return;
        };
        // 摘要已经有了（正文可能还没补）就不用再建
        let Ok(storage) = self.receive_namespace(account_id) else {
            return;
        };
        let ready = index
            .progress(&storage, folder)
            .map(|progress| list_headers_ready(&progress))
            .unwrap_or(false);
        if ready && !force {
            return;
        }
        let key = format!("{storage}|{folder}");
        // The startup search worker may already be building these headers.
        // Once it fails or stops, ordinary inbox loads must be able to recover.
        if !force
            && self
                .search_jobs
                .lock()
                .unwrap()
                .get(&key)
                .is_some_and(|job| job.progress.running)
        {
            return;
        }
        let (acct, secrets) = match self.account(account_id) {
            Ok(pair) => pair,
            Err(_) => {
                self.list_index_jobs.lock().unwrap().remove(&key);
                return;
            }
        };
        if !claim_list_index(
            &mut self.list_index_jobs.lock().unwrap(),
            &self.list_index_running,
            &key,
            account_id,
            folder,
            force,
        ) {
            return;
        }
        let epoch = acct.receive_epoch;
        let running = self.list_index_running.clone();
        let budget = self.lanes.bg_budget(account_id);
        let (app, account_id, folder) = (app.clone(), account_id.to_string(), folder.to_string());
        tauri::async_runtime::spawn(async move {
            let result = async {
                let _serial = budget.index_serial.lock().await;
                let _long_permit = budget.long_tasks.acquire().await?;
                let _conn_permit = budget.connections.acquire().await?;
                let connect = move || {
                    let (acct, secrets) = (acct.clone(), secrets.clone());
                    async move {
                        imap::login_with_proxy(&acct, &secrets.password, secrets.proxy_password())
                            .await
                    }
                };
                search_index::index_headers_resilient(connect, &index, &storage, &folder).await
            }
            .await;
            if let Err(error) = &result {
                eprintln!("补建摘要索引失败（{folder}）：{error:#}");
            }
            if let Some(state) = app.try_state::<AppState>() {
                finish_list_index(
                    &mut state.list_index_jobs.lock().unwrap(),
                    &running,
                    &key,
                    result.is_ok(),
                );
                state.resume_pending_list_index(&app);
            } else {
                running.store(false, Ordering::SeqCst);
            }
            // Removed/changed accounts must not repopulate the UI after this task finishes.
            if app
                .try_state::<AppState>()
                .and_then(|s| s.configured_account(&account_id).ok())
                .is_none_or(|a| a.receive_epoch != epoch)
            {
                return;
            }
            // 通知界面：这个文件夹现在可以改读本地列表了
            let error = result.err().map(|error| format!("{error:#}"));
            sync::emit(
                &app,
                Event::ListIndex {
                    account_id: &account_id,
                    folder: &folder,
                    error: error.as_deref(),
                },
            );
        });
    }

    fn resume_pending_list_index(&self, app: &AppHandle) {
        loop {
            let pending = {
                let mut jobs = self.list_index_jobs.lock().unwrap();
                let key = jobs
                    .iter()
                    .find(|(_, job)| job.refresh_pending)
                    .map(|(key, _)| key.clone());
                key.and_then(|key| jobs.remove(&key).map(|job| (key, job)))
            };
            let Some((key, job)) = pending else {
                return;
            };
            // Discard old endpoint requests. A removed/broken account must not strand
            // other folders that were queued behind its task.
            if self
                .receive_namespace(&job.account_id)
                .ok()
                .is_none_or(|storage| key != format!("{storage}|{}", job.folder))
            {
                continue;
            }
            self.ensure_list_index(app, &job.account_id, &job.folder, true);
            if self.list_index_running.load(Ordering::SeqCst) {
                return;
            }
        }
    }

    /// 这个文件夹的摘要索引是否已经够用来显示列表。
    fn headers_index_ready(&self, account_id: &str, folder: &str) -> bool {
        self.search_index()
            .ok()
            .and_then(|index| {
                index
                    .progress(&self.receive_namespace(account_id).ok()?, folder)
                    .ok()
            })
            .is_some_and(|progress| list_headers_ready(&progress))
    }

    /// 后台把其它文件夹的摘要索引也逐个建起来（只建摘要、不下正文）：
    /// 这样第一次打开已发送、归档、自定义文件夹也能直接读本地，不用等一页摘要
    /// 从服务器慢慢拉。一次只建一个文件夹，读信时让路；已经建好的跳过。
    fn start_header_index_sweep(&self, app: &AppHandle) {
        let accounts: Vec<String> = self
            .store
            .lock()
            .unwrap()
            .accounts
            .iter()
            .filter(|a| a.receive_protocol == config::ReceiveProtocol::Imap)
            .map(|a| a.id.clone())
            .collect();
        if accounts.is_empty() {
            return;
        }
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            // 启动阶段收件箱同步、索引、缓存预热都在跑，过几分钟再慢慢扫其它文件夹
            tokio::time::sleep(Duration::from_secs(180)).await;
            for account_id in accounts {
                let Some(state) = handle.try_state::<AppState>() else {
                    return;
                };
                let folders = state
                    .with_cmd_low(&account_id, |c, _| {
                        Box::pin(async move { imap::list_folders(&mut c.s).await })
                    })
                    .await
                    .unwrap_or_else(|e| {
                        eprintln!("后台建索引：读取文件夹列表失败（{account_id}）：{e:#}");
                        Vec::new()
                    });
                for folder in folders {
                    let path = folder.path.clone();
                    if path.eq_ignore_ascii_case("INBOX") {
                        continue;
                    }
                    let Some(state) = handle.try_state::<AppState>() else {
                        return;
                    };
                    if state.headers_index_ready(&account_id, &path) {
                        continue;
                    }
                    // 用户正在读信就等一等，别和打开邮件抢带宽
                    loop {
                        let Some(state) = handle.try_state::<AppState>() else {
                            return;
                        };
                        if state.account(&account_id).is_err() {
                            return;
                        }
                        if state.turns.idle_for(&account_id) >= Duration::from_secs(15) {
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    let Some(state) = handle.try_state::<AppState>() else {
                        return;
                    };
                    state.ensure_list_index(&handle, &account_id, &path, false);
                    // 等这个文件夹建完（最长 15 分钟；特别大的下次启动接着建）
                    let deadline = Instant::now() + Duration::from_secs(15 * 60);
                    while Instant::now() < deadline {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        let Some(state) = handle.try_state::<AppState>() else {
                            return;
                        };
                        if state.headers_index_ready(&account_id, &path) {
                            break;
                        }
                        // 任务没在跑：被防抖跳过或失败了，换下一个文件夹
                        if !state.list_index_running.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        });
    }

    fn body_store(&self) -> Option<Arc<body_store::BodyStore>> {
        self.bodies.lock().unwrap().disk.clone()
    }

    fn archives(&self) -> Option<Arc<archive_source::ArchiveSource>> {
        self.bodies.lock().unwrap().archives.clone()
    }

    /// 账号的下载目录改了（自动下载目录、全量下载目录）：重新登记给读信用
    fn refresh_archives(&self, account_id: &str) {
        let Some(archives) = self.archives() else {
            return;
        };
        match self.store.lock().unwrap().get(account_id) {
            Some(acct) => archives.register(acct),
            None => archives.remove_account(account_id),
        }
    }

    /// 统一后台任务礼让判断：用户近期未点开邮件、读信连接空闲、无活跃自动下载/全量下载且无运行中搜索索引。
    pub(crate) fn background_can_run(&self, account_id: &str) -> bool {
        if self.turns.idle_for(account_id) < cache_warm::IDLE_AFTER_OPEN {
            return false;
        }
        if self.lanes.reader_busy(account_id) {
            return false;
        }
        if self
            .bulk_downloads
            .lock()
            .unwrap()
            .get(account_id)
            .is_some_and(|t| t.status.is_active())
        {
            return false;
        }
        if self
            .auto_downloads
            .lock()
            .unwrap()
            .get(account_id)
            .is_some_and(|s| matches!(s.state.as_str(), "downloading" | "running" | "starting"))
        {
            return false;
        }
        let exact_prefix = format!("{account_id}|");
        let epoch_prefix = format!("{account_id}\u{1f}receive:");
        !self.search_jobs.lock().unwrap().iter().any(|(key, job)| {
            job.progress.running
                && (key.starts_with(&exact_prefix) || key.starts_with(&epoch_prefix))
        })
    }

    /// （重新）开始后台预热收件箱：`delay` 后开始，搜索索引在建时先等它建完，
    /// 之后每批都等用户不在读信时才下。`manual` 为界面上「立即更新缓存」：
    /// 不等索引，设置里关了预热也照样跑一遍。
    fn start_cache_warm(&self, app: &AppHandle, account_id: &str, delay: Duration, manual: bool) {
        let Some(acct) = self.store.lock().unwrap().get(account_id).cloned() else {
            return;
        };
        let Some(store) = self.body_store() else {
            return;
        };
        let archives = self.archives();
        let settings = acct.body_cache;
        let limit = settings.limit_bytes();
        // 先记上限：之后打开邮件的写入马上按新上限算（删超出部分在后台做）
        let storage = mail_ref::namespace(&acct.id, acct.receive_epoch);
        store.preset_limit(&storage, limit);
        let id = acct.id.clone();
        let run =
            acct.receive_protocol == config::ReceiveProtocol::Imap && (settings.enabled || manual);
        let progress = cache_warm::Progress {
            state: if run { "waiting" } else { "off" }.into(),
            ..Default::default()
        };
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let jobs = self.cache_warm.clone();
        let publish = {
            let (app, id, jobs) = (app.clone(), id.clone(), jobs.clone());
            move |p: cache_warm::Progress| {
                // 已被新任务取代：不改进度，也不推给界面
                match jobs.lock().unwrap().get_mut(&id) {
                    Some(job) if job.generation == generation => job.progress = p.clone(),
                    _ => return,
                }
                sync::emit(
                    &app,
                    Event::BodyCache {
                        account_id: &id,
                        progress: p,
                    },
                );
            }
        };
        let app = app.clone();
        let secrets = self.secrets.lock().unwrap().get(&id).cloned();
        let task = {
            let (store, id) = (store.clone(), id.clone());
            async move {
                // 上限可能调小了：按星标/未读权重分层淘汰超出的部分（磁盘操作，不占异步线程）
                let (pruned, limit_id) = (store.clone(), storage.clone());
                let search_idx = app
                    .try_state::<AppState>()
                    .and_then(|st| st.search_index.clone().ok());
                let _ = tokio::task::spawn_blocking(move || {
                    pruned.preset_limit(&limit_id, limit);
                    if pruned.usage(&limit_id).1 > limit {
                        let flags = search_idx
                            .as_ref()
                            .map(|idx| idx.important_flags_by_folder_hash(&limit_id))
                            .unwrap_or_default();
                        pruned.prune_weighted(&limit_id, None, limit / 10 * 9, |fh, v, u| {
                            flags
                                .get(&(fh.to_string(), v, u))
                                .copied()
                                .unwrap_or((true, false))
                        });
                    }
                })
                .await;
                publish(progress.with_usage(&store, &storage, limit));
                if !run {
                    return;
                }
                // 本地凭据读取或旧版迁移失败时，不能连接服务器
                let Some(secrets) = secrets else {
                    publish(
                        cache_warm::Progress {
                            state: "error".into(),
                            detail: "缺少授权码，无法连接服务器".into(),
                            ..Default::default()
                        }
                        .with_usage(&store, &storage, limit),
                    );
                    return;
                };
                tokio::time::sleep(delay).await;
                // 搜索索引还在建时先等它（最多半小时），别同时开太多连接
                let index_key = format!("{storage}|INBOX");
                for _ in 0..if manual { 0 } else { 60 } {
                    let Some(state) = app.try_state::<AppState>() else {
                        return;
                    };
                    let indexing = state
                        .search_jobs
                        .lock()
                        .unwrap()
                        .get(&index_key)
                        .is_some_and(|j| j.progress.running);
                    if !indexing {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                let idle = || {
                    let (app, id) = (app.clone(), id.clone());
                    async move {
                        while let Some(state) = app.try_state::<AppState>() {
                            if manual {
                                if !state.lanes.reader_busy(&id) {
                                    break;
                                }
                            } else if state.background_can_run(&id) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                };
                // 下载超时过的邮件跨重试记住：先单独下，还不行就跳过
                let mut trouble = cache_warm::Trouble::default();
                let mut failures = 0;
                // 到目前为止最多处理到第几封：这次超过了才算有进展
                let mut best = 0;
                let mut reached = 0;
                loop {
                    let result = async {
                        let (_long_permit, permit) =
                            if let Some(state) = app.try_state::<AppState>() {
                                let budget = state.lanes.bg_budget(&id);
                                let lp = budget.long_tasks.clone().acquire_owned().await?;
                                let cp = budget.connections.clone().acquire_owned().await?;
                                (Some(lp), Some(cp))
                            } else {
                                (None, None)
                            };
                        let mut session = imap::login_with_proxy(
                            &acct,
                            &secrets.password,
                            secrets.proxy_password(),
                        )
                        .await?;
                        let done = cache_warm::warm_folder(
                            &mut session,
                            store.clone(),
                            (&storage, "INBOX"),
                            cache_warm::Plan {
                                limit,
                                max_mail: settings.max_mail_bytes(),
                                trouble: &mut trouble,
                                archives: archives.clone(),
                            },
                            idle,
                            |p| {
                                reached = reached.max(p.done);
                                publish(p.clone())
                            },
                        )
                        .await;
                        let _ = timeout(Duration::from_secs(5), session.logout()).await;
                        drop(permit);
                        done
                    }
                    .await;
                    let Err(e) = result else {
                        return;
                    };
                    // 有进展就重新计数：长时间预热中偶尔断几次线不算失败
                    failures = if reached > best { 1 } else { failures + 1 };
                    best = best.max(reached);
                    // 断线、超时：等一分钟接着下（已下的不会重下），连续三次没进展就停
                    if failures < 3 && download_protocol::connection_problem(&e) {
                        eprintln!("缓存预热中断，一分钟后继续：{e:#}");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        continue;
                    }
                    eprintln!("缓存预热失败：{e:#}");
                    publish(
                        cache_warm::Progress {
                            state: "error".into(),
                            detail: format!("{e:#}"),
                            ..Default::default()
                        }
                        .with_usage(&store, &storage, limit),
                    );
                    return;
                }
            }
        };
        // 换任务在一个锁里完成：并发的两次启动不会留下取消不了的旧任务
        let mut jobs = self.cache_warm.lock().unwrap();
        if let Some(old) = jobs.remove(&id)
            && let Some(handle) = old.handle
        {
            handle.abort();
        }
        jobs.insert(
            id,
            WarmJob {
                generation,
                progress: cache_warm::Progress {
                    state: if run { "waiting" } else { "off" }.into(),
                    ..Default::default()
                },
                handle: Some(tauri::async_runtime::spawn(task)),
            },
        );
    }

    /// 确保这个文件夹的本地搜索索引可用：需要时起一个后台任务增量补齐，
    /// 立刻返回当前进度。索引用独立的 IMAP 连接，不占用界面操作的命令连接。
    fn ensure_search_index(
        &self,
        app: &AppHandle,
        account_id: &str,
        folder: &str,
    ) -> Result<search_index::Progress> {
        let index = self.search_index()?.clone();
        let (acct, secrets) = self.account(account_id)?;
        let storage = self.receive_namespace(account_id)?;
        let epoch = self.configured_account(account_id)?.receive_epoch;
        let key = format!("{storage}|{folder}");
        let previous = {
            let jobs = self.search_jobs.lock().unwrap();
            match jobs.get(&key) {
                Some(job) if job.progress.running => return Ok(job.progress.clone()),
                // 刚检查过：直接用上次结果，避免每敲一个字都重新枚举服务器
                Some(job) if job.checked_at.elapsed() < Duration::from_secs(30) => {
                    return Ok(job.progress.clone());
                }
                Some(job) => Some(job.progress.clone()),
                None => None,
            }
        };
        let persisted = index.progress(&storage, folder)?;
        let (indexed, total, body_indexed, body_total) = previous.as_ref().map_or(
            (
                persisted.indexed,
                persisted.total,
                persisted.body_indexed,
                persisted.body_total,
            ),
            |p| (p.indexed, p.total, p.body_indexed, p.body_total),
        );
        let initial = search_index::Progress {
            running: true,
            complete: false,
            indexed,
            total,
            body_indexed,
            body_total,
            error: None,
        };
        {
            // 并发搜索可能同时走到这里：只让一个任务真的去连服务器
            let mut jobs = self.search_jobs.lock().unwrap();
            if let Some(job) = jobs.get(&key) {
                if job.progress.running {
                    return Ok(job.progress.clone());
                }
            }
            jobs.insert(
                key.clone(),
                SearchJob {
                    progress: initial.clone(),
                    checked_at: Instant::now(),
                },
            );
        }
        let jobs = self.search_jobs.clone();
        let failures = self.search_failures.clone();
        let bodies = self.bodies.clone();
        let budget = self.lanes.bg_budget(account_id);
        let app = app.clone();
        let account_id = account_id.to_string();
        let folder = folder.to_string();
        let task_initial = initial.clone();
        tauri::async_runtime::spawn(async move {
            let _serial = budget.index_serial.lock().await;
            let Ok(_long_permit) = budget.long_tasks.acquire().await else {
                return;
            };
            let Ok(_permit) = SEARCH_NETWORK.acquire().await else {
                return;
            };
            let Ok(_acct_permit) = budget.connections.acquire().await else {
                return;
            };
            if app
                .try_state::<AppState>()
                .and_then(|s| s.configured_account(&account_id).ok())
                .is_none_or(|a| a.receive_epoch != epoch)
            {
                return;
            }
            let current = Arc::new(Mutex::new(task_initial));
            let report_jobs = jobs.clone();
            let report_current = current.clone();
            let report_app = app.clone();
            let report_account = account_id.clone();
            let report_folder = folder.clone();
            let report_key = key.clone();
            let report = move |p: &search_index::Progress| {
                if report_app
                    .try_state::<AppState>()
                    .and_then(|s| s.configured_account(&report_account).ok())
                    .is_none_or(|a| a.receive_epoch != epoch)
                {
                    return;
                }
                *report_current.lock().unwrap() = p.clone();
                if let Ok(mut map) = report_jobs.lock() {
                    map.insert(
                        report_key.clone(),
                        SearchJob {
                            progress: p.clone(),
                            checked_at: Instant::now(),
                        },
                    );
                }
                sync::emit(
                    &report_app,
                    Event::SearchIndex {
                        account_id: &report_account,
                        folder: &report_folder,
                        indexing: p.clone(),
                    },
                );
            };
            // 邮件多、服务器慢时会超时：自动缩小批次、重新登录接着建，不用等下次搜索
            let connect = move || {
                let (acct, secrets) = (acct.clone(), secrets.clone());
                async move {
                    imap::login_with_proxy(&acct, &secrets.password, secrets.proxy_password()).await
                }
            };
            let local_storage = storage.clone();
            let local_folder = folder.clone();
            let outcome = search_index::index_folder_resilient_with_local(
                connect,
                &index,
                &storage,
                &folder,
                move |validity, uid| {
                    let bodies = bodies.clone();
                    let key = (local_storage.clone(), local_folder.clone(), validity, uid);
                    async move {
                        cached_body_with_origin(&bodies, &key, body_store::CacheOrigin::Background)
                            .await
                            .map(|(raw, _)| (*raw).clone())
                    }
                },
                report,
            )
            .await;
            if app
                .try_state::<AppState>()
                .and_then(|s| s.configured_account(&account_id).ok())
                .is_none_or(|a| a.receive_epoch != epoch)
            {
                return;
            }
            let mut final_progress = current.lock().unwrap().clone();
            final_progress.running = false;
            match outcome {
                Ok(done) => {
                    final_progress = done;
                    failures.lock().unwrap().remove(&key);
                }
                Err(e) => {
                    let error = format!("{e:#}");
                    // 每个文件夹同时只排一次重试，多次搜索失败不会叠出好几条重试
                    let scheduled = search_index::worth_retrying(&e).then(|| {
                        let mut map = failures.lock().unwrap();
                        let (n, pending) = map.entry(key.clone()).or_default();
                        *n += 1;
                        (!std::mem::replace(pending, true)).then_some(*n)
                    });
                    if let Some(Some(n)) = scheduled {
                        let wait = search_index::retry_delay(n);
                        eprintln!(
                            "搜索索引中断（第 {n} 次），{} 分钟后再试：{error}",
                            wait.as_secs() / 60
                        );
                        let (app, account_id, folder, key) =
                            (app.clone(), account_id.clone(), folder.clone(), key.clone());
                        let failures = failures.clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(wait).await;
                            if let Some((_, pending)) = failures.lock().unwrap().get_mut(&key) {
                                *pending = false;
                            }
                            let Some(state) = app.try_state::<AppState>() else {
                                return;
                            };
                            // 账号已删除就不用再建了
                            if state.account(&account_id).is_ok()
                                && let Err(e) =
                                    state.ensure_search_index(&app, &account_id, &folder)
                            {
                                eprintln!("重新建搜索索引失败：{e:#}");
                            }
                        });
                    }
                    final_progress.error = Some(error);
                }
            }
            if let Ok(mut map) = jobs.lock() {
                map.insert(
                    key.clone(),
                    SearchJob {
                        progress: final_progress.clone(),
                        checked_at: Instant::now(),
                    },
                );
            }
            sync::emit(
                &app,
                Event::SearchIndex {
                    account_id: &account_id,
                    folder: &folder,
                    indexing: final_progress,
                },
            );
        });
        Ok(initial)
    }

    /// 打开邮件后记下发件人（见 contacts::sender_worth_recording），同一封邮件只记一次。
    fn record_sender(&self, account_id: &str, folder: &str, uid: u32, name: &str, addr: &str) {
        let Ok(db) = self.db() else {
            return;
        };
        let role = if folder == "INBOX" {
            "inbox".to_string()
        } else if folder == drafts::LOCAL_DRAFTS {
            "local-drafts".to_string()
        } else {
            self.folders
                .lock()
                .unwrap()
                .get(account_id)
                .and_then(|list| {
                    list.iter()
                        .find(|f| f.path == folder)
                        .map(|f| f.role.clone())
                })
                .unwrap_or_else(|| "unknown".into())
        };
        let own: Vec<String> = self
            .store
            .lock()
            .unwrap()
            .accounts
            .iter()
            .map(|a| a.email.clone())
            .collect();
        if !contacts::sender_worth_recording(&role, addr, &own) {
            return;
        }
        let key = (account_id.to_string(), folder.to_string(), uid);
        if !self.recorded_senders.lock().unwrap().insert(key) {
            return;
        }
        let _ = db.record_received(name, addr);
    }

    fn is_pop3(&self, id: &str) -> Result<bool> {
        Ok(self
            .store
            .lock()
            .unwrap()
            .get(id)
            .ok_or_else(|| anyhow!("账号不存在"))?
            .receive_protocol
            == config::ReceiveProtocol::Pop3)
    }

    fn pop3_mailbox(&self, id: &str) -> pop3::SharedMailbox {
        let (dir, epoch) = {
            let store = self.store.lock().unwrap();
            (
                store.dir(),
                store.get(id).map(|a| a.receive_epoch).unwrap_or(1),
            )
        };
        let storage_id = if epoch == 1 {
            id.to_string()
        } else {
            format!("{id}\u{1f}receive:{epoch}")
        };
        self.pop3
            .lock()
            .unwrap()
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(pop3::Handle::load(&dir, &storage_id)))
            .clone()
    }

    async fn pop3_session(&self, id: &str) -> Result<pop3::Session> {
        let (account, secrets) = self.account(id)?;
        pop3::Session::open_with_proxy(
            self.pop3_mailbox(id),
            &account,
            &secrets.password,
            secrets.proxy_password(),
            false,
        )
        .await
    }

    fn download_gate(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.download_gates
            .lock()
            .unwrap()
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    fn start_downloader(&self, app: &AppHandle, id: String) {
        let handle = tauri::async_runtime::spawn(auto_download::watch(app.clone(), id.clone()));
        if let Some(old) = self.download_workers.lock().unwrap().insert(id, handle) {
            old.abort();
        }
    }

    fn account(&self, id: &str) -> Result<(Account, credentials::AccountSecrets)> {
        // Keep configuration stable until its credential is copied. Repair removes
        // the old in-memory secrets before publishing a new configuration.
        let store = self.store.lock().unwrap();
        let acct = store
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let secrets = self
            .secrets
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("没有可用的授权码，请到设置查看该邮箱的错误详情"))?;
        drop(store);
        Ok((acct, secrets))
    }

    /// 在该账号的命令连接上执行一组高优交互操作；出错就丢弃连接，下次重新登录。
    async fn with_cmd<T, F>(&self, id: &str, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(&'c mut Cmd, &'c Account) -> BoxFuture<'c, Result<T>>,
    {
        let (acct, secrets) = self.account(id)?;
        let connect =
            || imap::login_with_proxy_and_caps(&acct, &secrets.password, secrets.proxy_password());
        let mut observed_caps = None;
        let result = sync::connection_scope(
            &acct,
            self.lanes.with_cmd_caps(id, &acct, connect, |c, acct| {
                observed_caps = Some(c.caps);
                f(c, acct)
            }),
        )
        .await;
        if let Some(caps) = observed_caps {
            self.set_server_caps(id, caps);
        }
        anyhow::ensure!(
            self.connection_is_current(&acct),
            "账户连接配置已更新，请重试"
        );
        result
    }

    /// 在命令连接上执行低优请求（列表摘要、会话聚合、后台标已读）；被高优交互请求自动插队。
    pub(crate) async fn with_cmd_low<T, F>(&self, id: &str, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(&'c mut Cmd, &'c Account) -> BoxFuture<'c, Result<T>>,
    {
        let (acct, secrets) = self.account(id)?;
        let connect =
            || imap::login_with_proxy_and_caps(&acct, &secrets.password, secrets.proxy_password());
        let mut observed_caps = None;
        let result = sync::connection_scope(
            &acct,
            self.lanes.with_cmd_low_caps(id, &acct, connect, |c, acct| {
                observed_caps = Some(c.caps);
                f(c, acct)
            }),
        )
        .await;
        if let Some(caps) = observed_caps {
            self.set_server_caps(id, caps);
        }
        anyhow::ensure!(
            self.connection_is_current(&acct),
            "账户连接配置已更新，请重试"
        );
        result
    }

    /// 共享后台连接通道（空闲 30s 自动 LOGOUT 释放，受单账号后台并发信号量约束）。
    pub(crate) async fn with_bg<T, F>(&self, id: &str, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(&'c mut Cmd, &'c Account) -> BoxFuture<'c, Result<T>>,
    {
        let (acct, secrets) = self.account(id)?;
        let connect =
            || imap::login_with_proxy_and_caps(&acct, &secrets.password, secrets.proxy_password());
        let mut observed_caps = None;
        let result = sync::connection_scope(
            &acct,
            self.lanes.with_bg_caps(id, &acct, connect, |c, acct| {
                observed_caps = Some(c.caps);
                f(c, acct)
            }),
        )
        .await;
        if let Some(caps) = observed_caps {
            self.set_server_caps(id, caps);
        }
        anyhow::ensure!(
            self.connection_is_current(&acct),
            "账户连接配置已更新，请重试"
        );
        result
    }

    /// 下载原文用的读信连接，不和摘要、翻页抢一条连接。
    async fn with_reader<T, F>(&self, id: &str, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(&'c mut Cmd, &'c Account) -> BoxFuture<'c, Result<T>>,
    {
        let (acct, secrets) = self.account(id)?;
        let connect =
            || imap::login_with_proxy_and_caps(&acct, &secrets.password, secrets.proxy_password());
        let mut observed_caps = None;
        let result = sync::connection_scope(
            &acct,
            self.lanes.with_reader_caps(id, &acct, connect, |c, acct| {
                observed_caps = Some(c.caps);
                // These are reader/command connections, never the independent
                // IDLE listener. Reset the timer at each operation boundary.
                c.s.get_mut().set_download_timeout(true);
                f(c, acct)
            }),
        )
        .await;
        if let Some(caps) = observed_caps {
            self.set_server_caps(id, caps);
        }
        anyhow::ensure!(
            self.connection_is_current(&acct),
            "账户连接配置已更新，请重试"
        );
        result
    }

    async fn folders(&self, id: &str) -> Result<Vec<Folder>> {
        if self.is_pop3(id)? {
            return Ok(vec![Folder {
                path: "INBOX".into(),
                name: "收件箱".into(),
                role: "inbox".into(),
            }]);
        }
        if let Some(f) = self.folders.lock().unwrap().get(id) {
            return Ok(f.clone());
        }
        let epoch = self.configured_account(id)?.receive_epoch;
        let list = self
            .with_cmd(id, |c, _| {
                Box::pin(async move { imap::list_folders(&mut c.s).await })
            })
            .await?;
        if self.configured_account(id)?.receive_epoch != epoch {
            bail!("收信服务器已更改，请重新加载文件夹");
        }
        if let Ok(index) = self.search_index() {
            index.save_folders(id, epoch, &list)?;
        }
        self.set_cached_folders(id, list.clone());
        Ok(list)
    }

    async fn folder_by_role(&self, id: &str, role: &str) -> Result<Option<String>> {
        Ok(self
            .folders(id)
            .await?
            .into_iter()
            .find(|f| f.role == role)
            .map(|f| f.path))
    }

    /// 同步任务推送事件时顺带记一份，界面（重新）加载时可以直接拿到。
    fn record(&self, ev: &Event) {
        // 全量下载任务在自己的任务锁内记录，防止旧任务事件覆盖新任务。
        if matches!(ev, Event::BulkDownload { .. }) {
            return;
        }
        if let Event::AutoDownload {
            account_id,
            state,
            detail,
            last_path,
            saved_count,
        } = ev
        {
            self.auto_downloads.lock().unwrap().insert(
                account_id.to_string(),
                auto_download::Status {
                    state: state.to_string(),
                    detail: detail.clone(),
                    last_path: last_path.clone(),
                    saved_count: *saved_count,
                },
            );
            return;
        }
        let mut live = self.live.lock().unwrap();
        record_live_event(&mut live, ev);
    }

    fn start_watcher(&self, app: &AppHandle, acct: Account, secrets: credentials::AccountSecrets) {
        let id = acct.id.clone();
        self.cache_arrivals.start(app, &id);
        self.start_downloader(app, id.clone());
        let checks = self.checks.register(&id);
        let acct_wake = self.account_wakes.register(&id);
        let (app, wake) = (app.clone(), self.wake.clone());
        let handle = tauri::async_runtime::spawn(async move {
            sync::connection_scope(
                &acct,
                sync::watch(app, acct.clone(), secrets, wake, acct_wake, checks),
            )
            .await;
        });
        if let Some(old) = self.watchers.lock().unwrap().insert(id, handle) {
            old.abort();
        }
    }

    /// 仅唤醒当前处于 `offline` 状态的账号（可选按 `account_id` 指定，支持每账号 3s 最小冷却防抖），
    /// 仅回收这些离线账号的通道槽位，绝不触发全局 `self.wake`、绝不踢断健康在线账号的 IMAP `IDLE` 连接。
    /// 纯核心路径不引用 `tauri::AppHandle`，避免测试二进制额外拉入 GUI 句柄类型。
    pub(crate) fn wake_offline_accounts_core(
        &self,
        account_id: Option<&str>,
        enforce_cooldown: bool,
        mut on_imap_woken: impl FnMut(&str),
    ) -> usize {
        const COOLDOWN: Duration = Duration::from_secs(3);
        let filter_id = account_id.map(str::trim).filter(|s| !s.is_empty());
        let candidate_ids: Vec<(String, config::ReceiveProtocol)> = {
            let store = self.store.lock().unwrap();
            store
                .accounts
                .iter()
                .filter(|a| filter_id.is_none_or(|wanted| a.id == wanted))
                .map(|a| (a.id.clone(), a.receive_protocol))
                .collect()
        };
        if candidate_ids.is_empty() {
            return 0;
        }
        let offline_targets: Vec<(String, config::ReceiveProtocol)> = {
            let live = self.live.lock().unwrap();
            candidate_ids
                .into_iter()
                .filter(|(id, _)| live.get(id).is_some_and(|l| l.state == "offline"))
                .collect()
        };
        if offline_targets.is_empty() {
            return 0;
        }

        let now = Instant::now();
        let now_epoch_ms = now_ms();
        let mut woken = 0usize;
        for (id, proto) in offline_targets {
            if enforce_cooldown {
                let mut cd = self.offline_wake_cooldown.lock().unwrap();
                if cd
                    .get(&id)
                    .is_some_and(|last| now.saturating_duration_since(*last) < COOLDOWN)
                {
                    continue;
                }
                cd.insert(id.clone(), now);
            } else {
                self.offline_wake_cooldown
                    .lock()
                    .unwrap()
                    .insert(id.clone(), now);
            }

            self.lanes.evict_account(&id);
            if proto == config::ReceiveProtocol::Pop3 {
                if let Some(pop3) = self.pop3.lock().unwrap().get(&id).cloned() {
                    tauri::async_runtime::spawn(async move {
                        pop3.disconnect().await;
                    });
                }
            } else {
                on_imap_woken(&id);
            }
            let _ = self.outbox.reset_transient_backoff(Some(&id), now_epoch_ms);
            if self.account_wakes.wake(&id) {
                woken += 1;
            }
        }
        if woken > 0 {
            system_proxy::invalidate_cache();
            self.outbox_wake.notify_one();
            self.send_records_wake.notify_one();
            self.send_buffer_wake.notify_one();
        }
        woken
    }

    pub(crate) fn wake_offline_accounts_with_app(
        &self,
        app: &AppHandle,
        account_id: Option<&str>,
        enforce_cooldown: bool,
    ) -> usize {
        self.wake_offline_accounts_core(account_id, enforce_cooldown, |id| {
            self.pending_flag_flusher.wake_network_recovered(app, id);
        })
    }

    /// Gmail 实时增量同步 `[Gmail]/All Mail`：把连接初始化、INBOX 新信到达、已读/星标变化或手动收取
    /// 合并为单账号单飞的 `with_bg` 后台增量同步，保持「所有邮件」及各 Gmail 标签投影视图实时更新。
    pub(crate) fn schedule_gmail_all_mail_delta(&self, app: &AppHandle, acct: &Account) {
        if acct.receive_protocol == config::ReceiveProtocol::Pop3 {
            return;
        }
        let key = mail_ref::namespace(&acct.id, acct.receive_epoch);
        {
            let mut jobs = self.gmail_delta_jobs.lock().unwrap();
            let job = jobs.entry(key.clone()).or_default();
            if job.running {
                job.dirty = true;
                return;
            }
            job.running = true;
            job.dirty = false;
        }
        let app = app.clone();
        let account_id = acct.id.clone();
        let epoch = acct.receive_epoch;
        tauri::async_runtime::spawn(async move {
            loop {
                run_gmail_all_mail_delta_once(&app, &account_id, epoch).await;
                let Some(state) = app.try_state::<AppState>() else {
                    return;
                };
                let mut jobs = state.gmail_delta_jobs.lock().unwrap();
                let Some(job) = jobs.get_mut(&key) else {
                    return;
                };
                if job.dirty {
                    job.dirty = false;
                    continue;
                }
                job.running = false;
                return;
            }
        });
    }

    /// 打开任意非 `INBOX` 文件夹命中本地快照时，若上次校验距今 >= 15s，异步在 `with_bg` 做 1-RTT
    /// `STATUS` 新鲜度检查；若有变更则执行 `sync_folder_delta` 并通知前端无缝刷新。
    pub(crate) fn maybe_verify_folder_freshness(
        &self,
        app: &AppHandle,
        account_id: &str,
        folder: &str,
    ) {
        if folder.is_empty()
            || folder.starts_with("__")
            || folder.eq_ignore_ascii_case("INBOX")
            || self.is_pop3(account_id).unwrap_or(true)
        {
            return;
        }
        let Ok(acct) = self.configured_account(account_id) else {
            return;
        };
        let Ok(index) = self.search_index().cloned() else {
            return;
        };
        let storage = mail_ref::namespace(account_id, acct.receive_epoch);

        // 若该文件夹已走 Gmail All Mail 投影，则直接检查 All Mail 新鲜度
        if let Ok(Some((all_mail, _))) = index.gmail_all_mail_source(account_id, acct.receive_epoch)
        {
            let is_trash_or_junk = self
                .folders
                .lock()
                .unwrap()
                .get(account_id)
                .and_then(|list| list.iter().find(|f| imap::mailbox_eq(&f.path, folder)))
                .is_some_and(|f| matches!(f.role.as_str(), "trash" | "junk"));
            if !is_trash_or_junk {
                if index
                    .meta_age(&storage, &all_mail)
                    .ok()
                    .flatten()
                    .is_some_and(|age| age < Duration::from_secs(15))
                {
                    return;
                }
                self.schedule_gmail_all_mail_delta(app, &acct);
                return;
            }
        }

        if index
            .meta_age(&storage, folder)
            .ok()
            .flatten()
            .is_some_and(|age| age < Duration::from_secs(15))
        {
            return;
        }
        let job_key = format!("{storage}|{folder}");
        {
            let mut jobs = self.freshness_jobs.lock().unwrap();
            if jobs
                .get(&job_key)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
            {
                return;
            }
            jobs.insert(job_key.clone(), Instant::now());
        }

        let app = app.clone();
        let account_id = account_id.to_string();
        let folder = folder.to_string();
        let epoch = acct.receive_epoch;
        tauri::async_runtime::spawn(async move {
            verify_folder_freshness_once(&app, &index, &account_id, epoch, &folder).await;
        });
    }
}

const LIVE_INBOX_CAP: usize = 200;

fn record_live_event(live: &mut HashMap<String, Live>, ev: &Event) {
    match ev {
        Event::Status {
            account_id,
            state,
            detail,
        } => {
            let l = live.entry(account_id.to_string()).or_default();
            l.state = state.to_string();
            l.detail = detail.clone();
        }
        Event::Inbox {
            account_id,
            messages,
            ..
        } => {
            let mut inbox = messages.clone();
            inbox.truncate(LIVE_INBOX_CAP);
            live.entry(account_id.to_string()).or_default().inbox = inbox;
        }
        Event::NewMail {
            account_id,
            messages,
            ..
        } => {
            let l = live.entry(account_id.to_string()).or_default();
            let incoming_uids: std::collections::HashSet<u32> =
                messages.iter().map(|m| m.uid).collect();
            let mut all = messages.clone();
            for existing in l.inbox.drain(..) {
                if !incoming_uids.contains(&existing.uid) {
                    all.push(existing);
                }
            }
            all.truncate(LIVE_INBOX_CAP);
            l.inbox = all;
        }
        Event::Unread {
            account_id, count, ..
        } => live.entry(account_id.to_string()).or_default().unread = *count,
        Event::Flags {
            account_id,
            folder,
            min_uid,
            items,
            partial,
            ..
        } => {
            if let Some(l) = live.get_mut(*account_id) {
                let is_inbox = folder.eq_ignore_ascii_case("INBOX");
                let by_uid: HashMap<u32, &imap::FlagState> = if is_inbox {
                    items.iter().map(|f| (f.uid, f)).collect()
                } else {
                    HashMap::new()
                };
                if is_inbox && !*partial {
                    l.inbox
                        .retain(|m| m.uid < *min_uid || by_uid.contains_key(&m.uid));
                }
                let by_gm: HashMap<&str, &imap::FlagState> = items
                    .iter()
                    .filter_map(|f| {
                        f.gm_msgid
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|gm| (gm, f))
                    })
                    .collect();
                for m in &mut l.inbox {
                    let matched = (if is_inbox {
                        by_uid.get(&m.uid).copied()
                    } else {
                        None
                    })
                    .or_else(|| {
                        m.gm_msgid
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .and_then(|gm| by_gm.get(gm).copied())
                    });
                    if let Some(f) = matched {
                        m.seen = f.seen;
                        m.flagged = f.flagged;
                        if let Some(ref labels) = f.gm_labels {
                            m.gm_labels = labels.clone();
                        }
                    }
                }
            }
        }
        Event::AutoDownload { .. }
        | Event::BulkDownload { .. }
        | Event::RuleError { .. }
        | Event::SearchIndex { .. }
        | Event::ListIndex { .. }
        | Event::FolderChanged { .. }
        | Event::MessageProgress { .. }
        | Event::MessagePartial { .. }
        | Event::BodyCache { .. } => {}
    }
}

async fn run_gmail_all_mail_delta_once(app: &AppHandle, account_id: &str, epoch: u64) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let Ok(acct) = state.configured_account(account_id) else {
        return;
    };
    if acct.receive_epoch != epoch || acct.receive_protocol == config::ReceiveProtocol::Pop3 {
        return;
    }
    let Ok(index) = state.search_index().cloned() else {
        return;
    };
    let storage = mail_ref::namespace(account_id, epoch);

    let mut all_mail_opt = state
        .folders
        .lock()
        .unwrap()
        .get(account_id)
        .and_then(|list| {
            list.iter()
                .find(|f| f.role == "all")
                .map(|f| f.path.clone())
        })
        .or_else(|| {
            index
                .saved_folders(account_id, epoch)
                .ok()
                .and_then(|list| {
                    list.iter()
                        .find(|f| f.role == "all")
                        .map(|f| f.path.clone())
                })
        });

    if all_mail_opt.is_none() {
        let idx = index.clone();
        let acct_id = account_id.to_string();
        if let Ok(Some(found)) = state
            .with_bg(account_id, move |c, cur| {
                Box::pin(async move {
                    if cur.receive_epoch != epoch || !c.caps.gmail_ext {
                        return Ok(None);
                    }
                    let (folders, statuses) =
                        imap::list_folders_with_status_info(&mut c.s, Some(c.caps)).await?;
                    let all_mail = folders
                        .iter()
                        .find(|f| f.role == "all")
                        .map(|f| f.path.clone());
                    let _ = idx.save_folders(&acct_id, epoch, &folders);
                    for s in statuses {
                        if let Ok(rev) = idx.sidebar_status_revision(&acct_id, epoch, &s.folder) {
                            let _ = idx.record_sidebar_status_full_if_current(
                                &acct_id,
                                epoch,
                                &s.folder,
                                s.validity,
                                s.messages,
                                s.uid_next,
                                s.highest_modseq,
                                rev,
                            );
                        }
                    }
                    Ok(Some((folders, all_mail)))
                })
            })
            .await
        {
            let (folders, found_all) = found;
            state.set_cached_folders(account_id, folders);
            all_mail_opt = found_all;
        }
    }

    let Some(all_mail) = all_mail_opt else {
        return;
    };

    let ready = index
        .progress(&storage, &all_mail)
        .map(|p| list_headers_ready(&p))
        .unwrap_or(false);
    if !ready {
        state.ensure_list_index(app, account_id, &all_mail, false);
        return;
    }

    let idx = index.clone();
    let storage_ref = storage.clone();
    let all_mail_ref = all_mail.clone();
    let acct_id = account_id.to_string();
    let outcome = state
        .with_bg(account_id, move |c, cur| {
            Box::pin(async move {
                anyhow::ensure!(cur.receive_epoch == epoch, "账号代际已变更");
                let caps = c.caps;
                let rev = idx.sidebar_status_revision(&acct_id, epoch, &all_mail_ref)?;
                if let Ok(status_info) =
                    imap::mailbox_status_info(&mut c.s, &all_mail_ref, caps).await
                {
                    let _ = idx.record_sidebar_status_full_if_current(
                        &acct_id,
                        epoch,
                        &all_mail_ref,
                        status_info.validity,
                        status_info.messages,
                        status_info.uid_next,
                        status_info.highest_modseq,
                        rev,
                    );
                    if !idx.folder_needs_delta_sync(&acct_id, epoch, &all_mail_ref)? {
                        let _ = idx.touch_meta_updated_at(
                            &storage_ref,
                            &all_mail_ref,
                            status_info.validity,
                        );
                        return Ok(None);
                    }
                }
                let delta = search_index::sync_folder_delta(
                    &mut c.s,
                    &idx,
                    &storage_ref,
                    &all_mail_ref,
                    caps,
                )
                .await?;
                if delta.validity > 0 {
                    c.set_selected(all_mail_ref, delta.validity);
                } else {
                    c.clear_selected();
                }
                Ok(Some(delta))
            })
        })
        .await;

    match outcome {
        Ok(Some(delta)) => {
            if state
                .configured_account(account_id)
                .ok()
                .is_none_or(|a| a.receive_epoch != epoch)
            {
                return;
            }
            if delta.full_rebuild_needed {
                state.ensure_list_index(app, account_id, &all_mail, true);
                return;
            }
            emit_delta_outcome(app, &state, account_id, &all_mail, delta, true);
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("增量同步 Gmail 所有邮件失败（{account_id}）：{error:#}");
        }
    }
}

async fn verify_folder_freshness_once(
    app: &AppHandle,
    index: &Arc<search_index::SearchIndex>,
    account_id: &str,
    epoch: u64,
    folder: &str,
) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state
        .configured_account(account_id)
        .ok()
        .is_none_or(|a| a.receive_epoch != epoch)
    {
        return;
    }
    let storage = mail_ref::namespace(account_id, epoch);
    let idx = index.clone();
    let storage_ref = storage.clone();
    let folder_ref = folder.to_string();
    let acct_id = account_id.to_string();

    let outcome = state
        .with_bg(account_id, move |c, cur| {
            Box::pin(async move {
                anyhow::ensure!(cur.receive_epoch == epoch, "账号代际已变更");
                let caps = c.caps;
                let rev = idx.sidebar_status_revision(&acct_id, epoch, &folder_ref)?;
                if let Ok(status_info) =
                    imap::mailbox_status_info(&mut c.s, &folder_ref, caps).await
                {
                    let _ = idx.record_sidebar_status_full_if_current(
                        &acct_id,
                        epoch,
                        &folder_ref,
                        status_info.validity,
                        status_info.messages,
                        status_info.uid_next,
                        status_info.highest_modseq,
                        rev,
                    );
                    if !idx.folder_needs_delta_sync(&acct_id, epoch, &folder_ref)? {
                        let _ = idx.touch_meta_updated_at(
                            &storage_ref,
                            &folder_ref,
                            status_info.validity,
                        );
                        return Ok(None);
                    }
                }
                let delta = search_index::sync_folder_delta(
                    &mut c.s,
                    &idx,
                    &storage_ref,
                    &folder_ref,
                    caps,
                )
                .await?;
                if delta.validity > 0 {
                    c.set_selected(folder_ref, delta.validity);
                } else {
                    c.clear_selected();
                }
                Ok(Some(delta))
            })
        })
        .await;

    if let Ok(Some(delta)) = outcome {
        if state
            .configured_account(account_id)
            .ok()
            .is_none_or(|a| a.receive_epoch != epoch)
        {
            return;
        }
        if delta.full_rebuild_needed {
            state.ensure_list_index(app, account_id, folder, true);
            return;
        }
        emit_delta_outcome(app, &state, account_id, folder, delta, false);
    }
}

fn emit_delta_outcome(
    app: &AppHandle,
    state: &AppState,
    account_id: &str,
    folder: &str,
    delta: search_index::DeltaOutcome,
    is_gmail_all_mail: bool,
) {
    let changed_structure = delta.added > 0 || delta.removed > 0;
    let changed_flags = !delta.propagated.is_empty();
    if !changed_structure && !changed_flags {
        return;
    }

    let mut by_folder: HashMap<(String, u32), (u64, u32, Vec<imap::FlagState>)> = HashMap::new();
    for u in delta.propagated {
        let entry = by_folder
            .entry((u.folder, u.uid_validity))
            .or_insert_with(|| (u.flags_revision, u.uid, Vec::new()));
        entry.0 = entry.0.max(u.flags_revision);
        entry.1 = entry.1.min(u.uid);
        entry.2.push(imap::FlagState {
            uid: u.uid,
            seen: u.seen,
            flagged: u.flagged,
            gm_msgid: u.gm_msgid,
            gm_labels: u.gm_labels,
        });
    }

    for ((target_folder, uv), (rev, min_uid, items)) in by_folder {
        sync::emit(
            app,
            Event::Flags {
                account_id,
                folder: &target_folder,
                uid_validity: uv,
                flags_revision: Some(rev),
                min_uid,
                items,
                partial: true,
            },
        );
    }

    if changed_structure || is_gmail_all_mail {
        sync::emit(
            app,
            Event::ListIndex {
                account_id,
                folder,
                error: None,
            },
        );
        if is_gmail_all_mail {
            let projected_folders: Vec<String> = state
                .folders
                .lock()
                .unwrap()
                .get(account_id)
                .map(|list| {
                    list.iter()
                        .filter(|f| {
                            !imap::mailbox_eq(&f.path, folder)
                                && !f.path.eq_ignore_ascii_case("INBOX")
                                && !matches!(f.role.as_str(), "trash" | "junk" | "starred")
                        })
                        .map(|f| f.path.clone())
                        .collect()
                })
                .unwrap_or_default();
            for pf in projected_folders {
                sync::emit(
                    app,
                    Event::ListIndex {
                        account_id,
                        folder: &pf,
                        error: None,
                    },
                );
            }
        }
        sidebar_counts::schedule_refresh(
            app.clone(),
            account_id.to_string(),
            false,
            if is_gmail_all_mail {
                Vec::new()
            } else {
                vec![folder.to_string()]
            },
        );
    }
}

async fn pop3_list(
    state: &AppState,
    account_id: &str,
    before: Option<u32>,
) -> Result<Vec<Summary>> {
    let mut session = state.pop3_session(account_id).await?;
    let mut ids = session.ids();
    if let Some(before) = before {
        ids.retain(|id| *id < before);
    }
    let start = ids.len().saturating_sub(imap::PAGE);
    let mut result = session.summaries(&ids[start..]).await?;
    session.close().await;
    result.reverse();
    Ok(result)
}

/// POP3 的 id 在本进程内固定对应一个 UIDL，所以缓存的原文不会被
/// 删除后重新编号的另一封邮件冒用；每次仍确认邮件还在服务器上。
async fn pop3_raw(
    state: &AppState,
    account_id: &str,
    uid: u32,
    mark_read: bool,
) -> Result<(Arc<Vec<u8>>, i64)> {
    let mut session = state.pop3_session(account_id).await?;
    if !session.ids().contains(&uid) {
        session.close().await;
        bail!("POP3 邮件已从服务器删除，请刷新后重试");
    }
    if mark_read {
        session.set_read(&[uid], true);
    }
    let key = (account_id.to_string(), "INBOX".to_string(), 0, uid);
    let cached = { state.bodies.lock().unwrap().get(&key) };
    if let Some((raw, date)) = cached {
        session.close().await;
        return Ok((raw, date));
    }
    let raw = Arc::new(session.raw(uid).await?);
    session.close().await;
    let date = pop3::summary_from_raw(&raw, account_id, uid, 0)
        .map(|summary| summary.date)
        .unwrap_or(0);
    state.bodies.lock().unwrap().insert(key, raw.clone(), date);
    Ok((raw, date))
}

// ---------------------------------------------------------------------------
// 给界面调用的命令
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    accounts: Vec<Account>,
    live: HashMap<String, Live>,
    auto_downloads: HashMap<String, auto_download::Status>,
    bulk_downloads: HashMap<String, bulk_download::Status>,
    window_visible: bool,
}

#[tauri::command]
fn snapshot(state: State<'_, AppState>) -> Snapshot {
    Snapshot {
        accounts: state.store.lock().unwrap().accounts.clone(),
        live: state.live.lock().unwrap().clone(),
        auto_downloads: state.auto_downloads.lock().unwrap().clone(),
        bulk_downloads: state
            .bulk_downloads
            .lock()
            .unwrap()
            .iter()
            .map(|(id, task)| (id.clone(), task.status.clone()))
            .collect(),
        window_visible: state.main_window_visible.load(Ordering::Acquire),
    }
}

/// 显示原生目录选择器；取消时返回空值且不改变配置。
#[tauri::command]
async fn choose_download_directory(directory: Option<String>) -> CmdResult<Option<String>> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("选择邮件保存文件夹")
        .set_can_create_directories(true);
    if let Some(directory) = directory.filter(|d| !d.is_empty()) {
        dialog = dialog.set_directory(directory);
    }
    Ok(dialog
        .pick_folder()
        .await
        .map(|folder| folder.path().display().to_string()))
}

/// 开始一次全账号归档；可继承已保存关键词，保持自动下载设置及持久进度不变。
#[tauri::command]
async fn start_bulk_download(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    directory: String,
    inherit_filters: Option<bool>,
) -> CmdResult<bulk_download::Status> {
    let _gate = state.download_gate(&account_id).lock_owned().await;
    if state
        .bulk_downloads
        .lock()
        .unwrap()
        .get(&account_id)
        .is_some_and(|task| task.status.is_active())
    {
        return Err("此账号正在下载全部邮件，请等待完成或先停止".into());
    }
    let (account, secrets) = state.account(&account_id).map_err(err)?;
    if account.receive_protocol == config::ReceiveProtocol::Pop3 {
        return Err(
            "POP3 账号当前支持收件箱、搜索、阅读和导出；自动下载与全量归档需要 IMAP".into(),
        );
    }
    let inherit_filters = inherit_filters.unwrap_or(false);
    let filter = bulk_download::effective_filter(&account, inherit_filters).map_err(err)?;
    let copy = account.clone();
    let (parent, root) = tokio::task::spawn_blocking(move || -> Result<_> {
        let parent = auto_download::validate_directory(&directory)?;
        let root = bulk_download::account_directory(&parent, &copy)?;
        Ok((parent, root))
    })
    .await
    .map_err(|_| "无法准备邮件下载目录")?
    .map_err(err)?;
    let status = bulk_download::Status {
        state: "preparing".into(),
        detail: "正在连接邮箱并读取所有文件夹…".into(),
        directory: root.display().to_string(),
        inherit_filters,
        filter_mode: filter.filter_mode,
        keyword_scope: filter.keyword_scope,
        ..Default::default()
    };
    let control = Arc::new(bulk_download::Control::default());
    state.bulk_downloads.lock().unwrap().insert(
        account_id.clone(),
        bulk_download::Task {
            status: status.clone(),
            control: control.clone(),
        },
    );
    // 记下这个目录：下载下来的邮件以后直接当缓存读，重启后也记得
    let added = state
        .store
        .lock()
        .unwrap()
        .add_archive_dir(&account_id, &parent.display().to_string());
    match added {
        Ok(_) => state.refresh_archives(&account_id),
        Err(e) => eprintln!("记录全量下载目录失败：{e:#}"),
    }
    sync::emit(
        &app,
        Event::BulkDownload {
            account_id: &account_id,
            status: status.clone(),
        },
    );
    tauri::async_runtime::spawn(bulk_download::watch(
        app,
        account,
        secrets,
        parent,
        control,
        status.clone(),
    ));
    Ok(status)
}

/// 请求停止；后台确认网络读取和当前文件提交结束后发布最终状态。
#[tauri::command]
async fn cancel_bulk_download(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> CmdResult<bulk_download::Status> {
    let mut tasks = state.bulk_downloads.lock().unwrap();
    let task = tasks
        .get_mut(&account_id)
        .ok_or("此账号尚未开始下载全部邮件")?;
    if task.status.is_active() {
        task.control.cancel();
        task.status.state = "cancelling".into();
        task.status.detail = "正在停止，已保存的邮件将保留…".into();
        sync::emit(
            &app,
            Event::BulkDownload {
                account_id: &account_id,
                status: task.status.clone(),
            },
        );
    }
    Ok(task.status.clone())
}

/// 验证目录和收件边界后启用；关闭、路径和过滤规则变更与后台文件提交串行化。
#[tauri::command]
async fn save_auto_download(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    enabled: bool,
    directory: String,
    filter_mode: Option<auto_download::FilterMode>,
    keywords: Option<Vec<String>>,
    keyword_scope: Option<auto_download::KeywordScope>,
    field_keywords: Option<auto_download::FieldKeywords>,
) -> CmdResult<Account> {
    let _gate = state.download_gate(&account_id).lock_owned().await;
    let account = state
        .store
        .lock()
        .unwrap()
        .get(&account_id)
        .cloned()
        .ok_or("账号不存在")?;
    if account.receive_protocol == config::ReceiveProtocol::Pop3 && enabled {
        return Err("POP3 账号暂不支持自动下载，请改用 IMAP 接收协议".into());
    }
    let old = &account.auto_download;
    let mut settings = old.clone();
    settings.enabled = enabled;
    // 兼容旧调用者：省略新字段时保留现有规则，避免意外取消过滤。
    settings.filter_mode = filter_mode.unwrap_or(old.filter_mode);
    settings.keyword_scope = keyword_scope.unwrap_or(old.keyword_scope);
    settings.keywords = keywords.unwrap_or_else(|| old.keywords.clone());
    settings.field_keywords = field_keywords.unwrap_or_else(|| old.field_keywords.clone());
    settings.normalize_filter_rules().map_err(err)?;
    let mut new_boundary = false;
    if enabled {
        let canonical =
            tokio::task::spawn_blocking(move || auto_download::validate_directory(&directory))
                .await
                .map_err(|e| e.to_string())?
                .map_err(err)?;
        settings.directory = canonical.display().to_string();
        new_boundary = old.needs_new_baseline(&settings);
        if new_boundary {
            let (_, secrets) = state.account(&account_id).map_err(err)?;
            let mut session =
                imap::login_with_proxy(&account, &secrets.password, secrets.proxy_password())
                    .await
                    .map_err(err)?;
            let checkpoint = auto_download::baseline(&mut session).await.map_err(err)?;
            let _ = timeout(Duration::from_secs(3), session.logout()).await;
            settings.checkpoint = Some(checkpoint);
            settings.saved_count = 0;
            settings.last_path = None;
        }
    } else {
        settings.directory = directory;
    }
    // 相同设置保留进度与错误状态，不把已暂停的认证失败伪装成等待收件。
    if settings == *old {
        let _ = state.download_wake.send(account_id);
        return Ok(account);
    }
    settings.revision = old
        .revision
        .checked_add(1)
        .ok_or("设置版本已耗尽，请重新添加账号")?;
    // Inactive filter drafts can change revision without changing the download
    // boundary. Keep their already-moved originals available to the worker.
    if !enabled || new_boundary {
        settings.rule_generation = settings.revision;
        settings.rule_pending.clear();
    }
    let account = state
        .store
        .lock()
        .unwrap()
        .set_auto_download(&account_id, settings)
        .map_err(err)?;
    state.refresh_archives(&account_id);
    let status = auto_download::Status::from_settings(&account.auto_download);
    sync::emit(
        &app,
        Event::AutoDownload {
            account_id: &account_id,
            state: &status.state,
            detail: status.detail,
            last_path: status.last_path,
            saved_count: status.saved_count,
        },
    );
    let _ = state.download_wake.send(account_id);
    Ok(account)
}

/// 更新账号签名；授权码和服务器配置保持原值。
#[tauri::command]
fn save_signature(
    state: State<'_, AppState>,
    account_id: String,
    signature: String,
) -> CmdResult<Account> {
    state
        .store
        .lock()
        .unwrap()
        .set_signature(&account_id, signature)
        .map_err(err)
}

/// 更新账号展示别名（留空恢复默认显示）；授权码、发信人姓名和服务器配置保持原值。
#[tauri::command]
async fn set_account_alias(
    app: AppHandle,
    account_id: String,
    alias: String,
) -> CmdResult<Account> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state
            .store
            .lock()
            .unwrap()
            .set_account_alias(&account_id, alias)
            .map_err(err)
    })
    .await
    .map_err(|e| format!("保存邮箱别名任务中断：{e}"))?
}

/// 按前端指定顺序重排账号列表；不修改账号凭据或服务器连接状态。
#[tauri::command]
async fn reorder_accounts(app: AppHandle, account_ids: Vec<String>) -> CmdResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state
            .store
            .lock()
            .unwrap()
            .reorder_accounts(&account_ids)
            .map_err(err)
    })
    .await
    .map_err(|e| format!("保存账号顺序任务中断：{e}"))?
}

#[tauri::command]
async fn add_account(
    app: AppHandle,
    state: State<'_, AppState>,
    input: NewAccount,
) -> CmdResult<Account> {
    let id = format!("a{}", chrono::Utc::now().timestamp_millis());
    let (acct, secrets) = input.into_account(id).map_err(err)?;
    if state
        .store
        .lock()
        .unwrap()
        .accounts
        .iter()
        .any(|a| a.email.eq_ignore_ascii_case(&acct.email))
    {
        return Err("这个邮箱已经添加过了".into());
    }
    // 先试登录，填错了当场提示。POP3 只验证收信连接；SMTP 会在首次发信时验证。
    match acct.receive_protocol {
        config::ReceiveProtocol::Imap => {
            let mut s = imap::login_with_proxy(&acct, &secrets.password, secrets.proxy_password())
                .await
                .map_err(err)?;
            let _ = timeout(Duration::from_secs(5), s.logout()).await;
        }
        config::ReceiveProtocol::Pop3 => {
            let s =
                pop3::Pop3::login_with_proxy(&acct, &secrets.password, secrets.proxy_password())
                    .await
                    .map_err(err)?;
            let _ = s.quit().await;
        }
    }

    {
        let mut store = state.store.lock().unwrap();
        store
            .add_with_secrets(acct.clone(), &secrets, state.credentials().map_err(err)?)
            .map_err(err)?;
    }
    state
        .secrets
        .lock()
        .unwrap()
        .insert(acct.id.clone(), secrets.clone());
    state.start_watcher(&app, acct.clone(), secrets);
    state.start_cache_warm(&app, &acct.id, Duration::from_secs(60), false);
    Ok(acct)
}

#[tauri::command]
async fn remove_account(state: State<'_, AppState>, account_id: String) -> CmdResult<()> {
    let _account_gate = state.account_gate(&account_id).write_owned().await;
    let _gate = state.download_gate(&account_id).lock_owned().await;
    let receive_epoch = state
        .configured_account(&account_id)
        .map_err(err)?
        .receive_epoch;
    attachment_preview::cancel_account(&account_id);
    if let Some(scan) = state.mail_reminder_scans.lock().unwrap().get(&account_id) {
        scan.store(true, Ordering::Release);
    }
    let warnings = sending::retire_account(
        &account_id,
        receive_epoch,
        || {
            state
                .store
                .lock()
                .unwrap()
                .remove_with_password(&account_id, state.credentials()?)
        },
        &state.compose_recovery,
        state.send_records.as_ref().ok().map(Arc::as_ref),
    )
    .map_err(err)?;
    for warning in warnings {
        eprintln!("邮箱已移除，本地清理待重试：{warning}");
    }
    state.send_buffer_wake.notify_one();
    state.mail_reminders_wake.notify_one();
    let bulk_control = state
        .bulk_downloads
        .lock()
        .unwrap()
        .get(&account_id)
        .map(|task| task.control.clone());
    if let Some(control) = bulk_control {
        control.cancel();
        control.wait_for_writes().await;
    }
    state.checks.remove(&account_id);
    state.account_wakes.remove(&account_id);
    state
        .offline_wake_cooldown
        .lock()
        .unwrap()
        .remove(&account_id);
    state.cache_arrivals.stop(&account_id);
    state.pending_flag_flusher.stop(&account_id);
    state.server_caps.lock().unwrap().remove(&account_id);
    let old_key = mail_ref::namespace(&account_id, receive_epoch);
    let prefix = format!("{old_key}|");
    state.sidebar_count_jobs.lock().unwrap().remove(&old_key);
    state.gmail_delta_jobs.lock().unwrap().remove(&old_key);
    state
        .freshness_jobs
        .lock()
        .unwrap()
        .retain(|key, _| !key.starts_with(&prefix));
    if let Some(h) = state.watchers.lock().unwrap().remove(&account_id) {
        h.abort();
    }
    if let Some(h) = state.download_workers.lock().unwrap().remove(&account_id) {
        h.abort();
    }
    state.auto_downloads.lock().unwrap().remove(&account_id);
    state.bulk_downloads.lock().unwrap().remove(&account_id);
    state.lanes.remove_account(&account_id);
    if let Some(archives) = state.archives() {
        archives.remove_receive_account(&account_id);
    }
    if let Some(job) = state.cache_warm.lock().unwrap().remove(&account_id)
        && let Some(handle) = job.handle
    {
        handle.abort();
    }
    state.clear_cached_folders(&account_id);
    state.evict_sidebar_counts_cache(&account_id);
    state.live.lock().unwrap().remove(&account_id);
    state.secrets.lock().unwrap().remove(&account_id);
    let disk = {
        let mut bodies = state.bodies.lock().unwrap();
        bodies.remove_receive_account(&account_id);
        bodies.disk.clone()
    };
    if let Some(disk) = disk {
        let id = account_id.clone();
        // Wait for cache cleanup instead of leaving it detached after account removal.
        if let Err(error) = tauri::async_runtime::spawn_blocking(move || {
            disk.remove_receive_account(&id, receive_epoch)
        })
        .await
        {
            eprintln!("邮箱已移除，缓存清理任务失败：{error}");
        }
    }
    state.local_drafts.remove_account(&account_id);
    state.outbox.remove_account(&account_id);
    let dir = state.store.lock().unwrap().dir();
    let rule_dir = dir.clone();
    let rule_id = account_id.clone();
    // The account worker has stopped; finish its private handoff cleanup here
    // while the download gate still prevents a late registration or commit.
    match tokio::task::spawn_blocking(move || auto_download::cleanup_rule_mail(&rule_dir, &rule_id))
        .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("邮箱已移除，临时下载原文清理失败：{error:#}"),
        Err(error) => eprintln!("邮箱已移除，临时下载原文清理任务中断：{error}"),
    }
    let mailbox = state.pop3.lock().unwrap().remove(&account_id);
    let id = account_id.clone();
    // 先停止搜索和登录，等进行中的会话结束后删除状态文件。
    tauri::async_runtime::spawn(async move {
        match mailbox {
            Some(mailbox) => mailbox.forget(&dir, &id).await,
            None => pop3::remove_state(&dir, &id),
        }
    });
    state.no_preview.lock().unwrap().remove(&account_id);
    state.no_text_first.lock().unwrap().remove(&account_id);
    let job_prefix = format!("{account_id}|");
    let epoch_prefix = format!("{account_id}\u{1f}receive:");
    let belongs = |key: &String| key.starts_with(&job_prefix) || key.starts_with(&epoch_prefix);
    state
        .body_validity
        .lock()
        .unwrap()
        .retain(|key, _| !belongs(key));
    state
        .list_index_jobs
        .lock()
        .unwrap()
        .retain(|key, _| !belongs(key));
    state
        .search_jobs
        .lock()
        .unwrap()
        .retain(|key, _| !belongs(key));
    state
        .search_failures
        .lock()
        .unwrap()
        .retain(|key, _| !belongs(key));
    if let Ok(index) = state.search_index() {
        if let Err(e) = index.remove_account(&account_id) {
            eprintln!("清理账号搜索索引失败：{e:#}");
        }
    }
    let mut prefs = state.prefs.lock().unwrap();
    if prefs.forget_account(&account_id) {
        if let Ok(db) = state.db() {
            let _ = db.save_prefs(&prefs);
        }
    }
    state.rule_memory.lock().unwrap().remove(&account_id);
    let mut rules = state.rules.lock().unwrap();
    let before = rules.len();
    rules.retain(|r| r.account_id != account_id);
    if rules.len() != before {
        if let Ok(db) = state.db() {
            let _ = db.save_rules(&rules);
        }
    }
    Ok(())
}

#[tauri::command]
async fn list_folders(state: State<'_, AppState>, account_id: String) -> CmdResult<Vec<Folder>> {
    let mut folders = state.folders(&account_id).await.map_err(err)?;
    // 有本地草稿时才显示这个虚拟文件夹
    if state.local_drafts.count(&account_id).unwrap_or_default() > 0 {
        folders.push(Folder {
            path: drafts::LOCAL_DRAFTS.into(),
            name: "本地草稿".into(),
            role: "local-drafts".into(),
        });
    }
    if !pending_outbox(&state, Some(&account_id)).is_empty() {
        folders.push(Folder {
            path: outbox::OUTBOX.into(),
            name: "定时发送".into(),
            role: "outbox".into(),
        });
    }
    Ok(folders)
}

/// 在邮箱服务器创建文件夹并刷新本地文件夹列表。
#[tauri::command]
async fn create_folder(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> CmdResult<Folder> {
    if state.is_pop3(&account_id).map_err(err)? {
        return Err("POP3 只有收件箱，不支持创建文件夹".into());
    }
    // 即使 CREATE 后回读失败，也不能继续保留旧列表。
    state.clear_cached_folders(&account_id);
    let (folder, folders) = state
        .with_cmd(&account_id, |c, _| {
            Box::pin(async move { imap::create_folder(&mut c.s, &name).await })
        })
        .await
        .map_err(err)?;
    state.set_cached_folders(&account_id, folders);
    Ok(folder)
}

/// 列表一页。`complete` 表示这次返回的就是整个文件夹（来自本地索引），
/// 界面不用再显示「加载更早的邮件」。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MessagePage {
    items: Vec<Summary>,
    complete: bool,
    /// 后面还有更早的邮件（界面据此显示「加载更早」）；complete 时总为 false
    more: bool,
    /// SELECT 确认的代次，空远端页也要让界面及时丢弃旧代列表。
    #[serde(skip_serializing_if = "Option::is_none")]
    uid_validity: Option<u32>,
    /// 本页快照对应的单调文件夹标记代数，防止被动旧事件覆盖已确认已读/星标。
    #[serde(skip_serializing_if = "Option::is_none")]
    flags_revision: Option<u64>,
}

impl MessagePage {
    fn whole(items: Vec<Summary>) -> Self {
        Self::whole_with_revision(items, None)
    }

    fn whole_with_revision(items: Vec<Summary>, flags_revision: Option<u64>) -> Self {
        Self {
            items,
            complete: true,
            more: false,
            uid_validity: None,
            flags_revision,
        }
    }

    fn partial(items: Vec<Summary>, more: bool) -> Self {
        Self {
            items,
            complete: false,
            more,
            uid_validity: None,
            flags_revision: None,
        }
    }

    #[allow(dead_code)]
    fn remote(items: Vec<Summary>, more: bool, uid_validity: u32) -> Self {
        Self::remote_with_revision(items, more, uid_validity, None)
    }

    fn remote_with_revision(
        items: Vec<Summary>,
        more: bool,
        uid_validity: u32,
        flags_revision: Option<u64>,
    ) -> Self {
        Self {
            uid_validity: Some(uid_validity),
            flags_revision,
            ..Self::partial(items, more)
        }
    }
}

#[tauri::command]
async fn list_messages(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    folder: String,
    before: Option<u32>,
    flagged_only: Option<bool>,
    unread_only: Option<bool>,
    force_refresh: Option<bool>,
) -> CmdResult<MessagePage> {
    let (flagged_only, unread_only) = (flagged_only == Some(true), unread_only == Some(true));
    if folder == drafts::LOCAL_DRAFTS {
        if before.is_some() || flagged_only || unread_only {
            return Ok(MessagePage::whole(Vec::new()));
        }
        let acct = state.configured_account(&account_id).map_err(err)?;
        return state
            .local_drafts
            .list(&account_id, acct.receive_epoch)
            .map(MessagePage::whole)
            .map_err(err);
    }
    if folder == outbox::OUTBOX {
        if before.is_some() || flagged_only || unread_only {
            return Ok(MessagePage::whole(Vec::new()));
        }
        let acct = state.configured_account(&account_id).map_err(err)?;
        let sent = state.outbox_sent.lock().unwrap().clone();
        return Ok(MessagePage::whole(
            state
                .outbox
                .list(Some(&account_id))
                .map_err(err)?
                .iter()
                .filter(|i| !sent.contains(&(i.account_id.clone(), i.id)))
                .map(|i| i.summary(&acct.name, &acct.email, acct.receive_epoch))
                .collect(),
        ));
    }
    if state.is_pop3(&account_id).map_err(err)? {
        if flagged_only {
            return Ok(MessagePage::whole(Vec::new()));
        }
        let mut list = pop3_list(&state, &account_id, before).await.map_err(err)?;
        if unread_only {
            list.retain(|m| !m.seen);
        }
        let more = list.len() >= imap::PAGE;
        return Ok(MessagePage::partial(list, more));
    }
    let force_refresh = force_refresh == Some(true) && before.is_none();
    state.lanes.mark_folder_open(
        &account_id,
        &folder,
        before.is_none() && !flagged_only && !unread_only,
    );
    let storage = state.receive_namespace(&account_id).map_err(err)?;
    let cached = match state.search_index().cloned() {
        Ok(index) => {
            let storage_for_list = storage.clone();
            let folder_for_list = folder.clone();
            tokio::task::spawn_blocking(move || {
                index.list_request_snapshot_with_revision(
                    &storage_for_list,
                    &folder_for_list,
                    before,
                    force_refresh,
                )
            })
            .await
            .map_err(|e| anyhow!("读取列表索引线程异常：{e}"))
            .and_then(|r| r)
        }
        Err(e) => Err(e),
    };
    if force_refresh {
        if let Err(error) = &cached {
            eprintln!("主动刷新时失效本地索引失败：{error:#}");
        }
        state.ensure_list_index(&app, &account_id, &folder, true);
    }
    // 摘要已经完整索引到本地时直接读本地库：几千封的收件箱或「所有邮件」不用再一页一页
    // 从服务器取，列表一次就能全显示。非 INBOX 文件夹若超过新鲜度阈值会在后台做 1-RTT STATUS 校验。
    if before.is_none() && !force_refresh {
        if let Ok(Some((items, snapshot_rev))) = cached {
            if !(unread_only || flagged_only) {
                state.maybe_verify_folder_freshness(&app, &account_id, &folder);
                return Ok(MessagePage::whole_with_revision(items, Some(snapshot_rev)));
            }
            // 「所有未读 / 已标星」跟侧栏实时计数保持一致：先筛本地候选，在线时再对候选 UID 确认一次
            // 服务器标记（写回时经过 `update_flag_states_if_current` 严格保护尚未刷完的 `mail_pending_flags`）。
            let mut candidates: Vec<Summary> = items
                .into_iter()
                .filter(|m| if unread_only { !m.seen } else { m.flagged })
                .collect();
            let mut final_rev = snapshot_rev;
            let uids: Vec<u32> = candidates.iter().map(|m| m.uid).collect();
            if !uids.is_empty() {
                let target_folder = candidates[0].folder.clone();
                let index = state.search_index().ok().cloned();
                let expected = candidates[0].clone();
                let refreshed = state
                    .with_cmd(&account_id, |c, acct| {
                        Box::pin(async move {
                            let validity = c.ensure_selected(&target_folder).await?;
                            if acct.receive_epoch != expected.receive_epoch
                                || validity != expected.uid_validity
                            {
                                let fresh_validity = c.force_select(&target_folder).await?;
                                if acct.receive_epoch != expected.receive_epoch
                                    || fresh_validity != expected.uid_validity
                                {
                                    anyhow::bail!("原邮件所属邮箱已变化，请刷新列表");
                                }
                            }
                            let storage = mail_ref::namespace(&acct.id, acct.receive_epoch);
                            let revision = index
                                .as_ref()
                                .map(|index| index.flags_revision(&storage, &target_folder));
                            let check_caps = imap::ServerCaps {
                                condstore: false,
                                ..c.caps
                            };
                            let flags = imap::fetch_flags_with_caps(
                                &mut c.s,
                                &imap::uid_set(&uids),
                                check_caps,
                                None,
                            )
                            .await?;
                            if let (Some(index), Some(revision)) = (index.as_ref(), revision) {
                                index.update_flag_states_if_current(
                                    &storage,
                                    &target_folder,
                                    validity,
                                    revision,
                                    &flags,
                                )?;
                            }
                            Ok(())
                        })
                    })
                    .await;
                if refreshed.is_ok()
                    && let Ok(index) = state.search_index()
                    && let Ok(Some((reloaded, rev))) =
                        index.list_request_snapshot_with_revision(&storage, &folder, None, false)
                {
                    candidates = reloaded
                        .into_iter()
                        .filter(|m| if unread_only { !m.seen } else { m.flagged })
                        .collect();
                    final_rev = rev;
                }
            } else {
                state.maybe_verify_folder_freshness(&app, &account_id, &folder);
            }
            return Ok(MessagePage::whole_with_revision(
                candidates,
                Some(final_rev),
            ));
        }
    }
    // 这个文件夹还没建过摘要索引：后台补一份（只摘要），下次打开就能读本地
    if before.is_none() {
        state.ensure_list_index(&app, &account_id, &folder, false);
    }
    // 只看星标、只看未读都在服务器上搜索，不局限于已加载的一页
    let criteria = if flagged_only {
        "FLAGGED"
    } else if unread_only {
        "UNSEEN"
    } else {
        ""
    };
    // 走到这里说明本地索引还没法直接列出这个文件夹：第一页先只取 40 封，
    // 界面不用为了一整页摘要等十几秒；后台摘要索引建好后会自动换成完整列表。
    let page = if before.is_none() { 40 } else { imap::PAGE };
    let index = state.search_index().ok().cloned();
    state
        .with_cmd(&account_id, |c, acct| {
            Box::pin(async move {
                let storage = mail_ref::namespace(&acct.id, acct.receive_epoch);
                let was_selected = c
                    .selected
                    .as_ref()
                    .is_some_and(|sel| imap::mailbox_eq(&sel.folder, &folder));
                let validity = if force_refresh {
                    let v =
                        select_list_snapshot(&mut c.s, index.as_deref(), &storage, &folder).await?;
                    c.set_selected(folder.clone(), v);
                    v
                } else {
                    let v = c.ensure_selected(&folder).await?;
                    if was_selected {
                        // RFC 3501：复用已 SELECT 连接时先发一次轻量 NOOP 暴露新到达邮件
                        let _ = tokio::time::timeout(imap::OP_TIMEOUT, c.s.noop()).await;
                    }
                    if let Some(index) = index.as_deref() {
                        index.record_snapshot(&storage, &folder, v)?;
                    }
                    v
                };
                let pre_rev = index
                    .as_ref()
                    .map(|index| index.flags_revision(&storage, &folder));
                let (uids, more) =
                    imap::page_uids_matching_limited(&mut c.s, criteria, before, page).await?;
                if uids.is_empty() {
                    return Ok((Vec::new(), false, validity, pre_rev));
                }
                let mut items = imap::fetch_summaries_with_caps(
                    &mut c.s,
                    &imap::uid_set(&uids),
                    &acct.id,
                    &folder,
                    c.caps,
                )
                .await?;
                for m in &mut items {
                    m.receive_epoch = acct.receive_epoch;
                    m.uid_validity = validity;
                }
                let mut out_rev = pre_rev;
                if let Some(index) = index {
                    let _ = index.upsert_snapshot_summaries(
                        &storage, &folder, validity, pre_rev, &mut items,
                    );
                    out_rev = Some(index.flags_revision(&storage, &folder));
                }
                Ok((items, more, validity, out_rev))
            })
        })
        .await
        .map(|(items, more, validity, rev)| {
            MessagePage::remote_with_revision(items, more, validity, rev)
        })
        .map_err(err)
}

/// 搜索当前文件夹：IMAP 账号查本地搜索索引，POP3 账号走原有的整箱扫描。
///
/// 服务器 IMAP SEARCH 的文本条件不可靠：腾讯企业邮 / QQ 会忽略所有文本条件、
/// 直接返回整个文件夹（实测用不存在的关键词也能拿到全部 UID）；Coremail 虽支持
/// `CHARSET UTF-8`，但一次全文搜索要几十秒。所以文本搜索不再发给服务器，
/// 由后台任务把摘要和正文开头增量索引到本地，搜索时只查 local.db。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchResult {
    items: Vec<Summary>,
    /// 本地索引进度；POP3 不需要索引，返回 null
    indexing: Option<search_index::Progress>,
}

#[tauri::command]
async fn search_messages(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    folder: String,
    query: String,
) -> CmdResult<SearchResult> {
    let query = query.trim().to_string();
    if query.is_empty() {
        cancel_search(state.clone(), account_id.clone());
        return Ok(SearchResult {
            items: list_messages(
                state,
                app.clone(),
                account_id,
                folder,
                None,
                None,
                None,
                None,
            )
            .await?
            .items,
            indexing: None,
        });
    }
    if folder == outbox::OUTBOX {
        // 定时发送不在任何 IMAP 文件夹里，直接在本地这份列表上过滤
        let items = list_messages(
            state,
            app.clone(),
            account_id,
            folder,
            None,
            None,
            None,
            None,
        )
        .await?
        .items;
        let needle = query.to_lowercase();
        let items = items
            .into_iter()
            .filter(|m| {
                [&m.subject, &m.from_name, &m.from_addr, &m.to]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&needle))
            })
            .collect();
        return Ok(SearchResult {
            items,
            indexing: None,
        });
    }
    if state.is_pop3(&account_id).map_err(err)? {
        // 先领取代次再排队等锁：排队期间清空关键词也能取消这次搜索。
        let generation = state.pop3_mailbox(&account_id).begin_search();
        let session = state.pop3_session(&account_id).await.map_err(err)?;
        let mut result = session.search(&query, generation).await.map_err(err)?;
        result.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.uid.cmp(&a.uid)));
        return Ok(SearchResult {
            items: result,
            indexing: None,
        });
    }
    let indexing = state
        .ensure_search_index(&app, &account_id, &folder)
        .map_err(err)?;
    let mut items = state
        .search_index()
        .map_err(err)?
        .search(&account_id, &folder, &query)
        .map_err(err)?;
    if !items.is_empty() {
        // 索引里的已读/星标可能是旧的：结果通常不多，用服务器最新状态修正一次
        let uids: Vec<u32> = items.iter().map(|m| m.uid).collect();
        let flags = state
            .with_cmd(&account_id, |c, _| {
                Box::pin(async move {
                    c.select(&folder).await?;
                    imap::fetch_flags(&mut c.s, &imap::uid_set(&uids)).await
                })
            })
            .await;
        if let Ok(flags) = flags {
            let by_uid: HashMap<u32, imap::FlagState> =
                flags.into_iter().map(|f| (f.uid, f)).collect();
            for m in &mut items {
                if let Some(f) = by_uid.get(&m.uid) {
                    m.seen = f.seen;
                    m.flagged = f.flagged;
                }
            }
        }
    }
    Ok(SearchResult {
        items,
        indexing: Some(indexing),
    })
}

/// 停止该账号正在进行的 POP3 搜索（清空关键词或退出搜索时调用）。
/// 「收取」：让这个账号的收信连接立刻检查一次新邮件，返回收到几封。
/// 新邮件照常通过 "mail" 事件推给界面（和后台收到的一样提醒、执行收信规则）。
#[tauri::command]
async fn check_mail(state: State<'_, AppState>, account_id: String) -> CmdResult<usize> {
    // POP3 每次都要重新登录、IMAP 可能要等退出 IDLE，多给些时间
    state.checks.ask(&account_id, OP_TIMEOUT * 3).await
}

#[tauri::command]
fn cancel_search(state: State<'_, AppState>, account_id: String) {
    if let Some(mailbox) = state.pop3.lock().unwrap().get(&account_id) {
        mailbox.cancel_search();
    }
}

#[tauri::command]
async fn get_previews(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uids: Vec<u32>,
    receive_epoch: Option<u64>,
    uid_validity: Option<u32>,
) -> CmdResult<Vec<Preview>> {
    if uids.is_empty() || folder == outbox::OUTBOX {
        return Ok(Vec::new());
    }
    if state.is_pop3(&account_id).map_err(err)? {
        let mut session = state.pop3_session(&account_id).await.map_err(err)?;
        let result = session.previews(&uids).await.map_err(err)?;
        session.close().await;
        return Ok(result);
    }
    let acct = state.configured_account(&account_id).map_err(err)?;
    if receive_epoch.is_some_and(|expected| expected != acct.receive_epoch) {
        return Err("账户接收配置已更新，请刷新列表".into());
    }
    let storage = mail_ref::namespace(&account_id, acct.receive_epoch);
    let validity = state
        .preview_validity(&account_id, &storage, &folder, uid_validity)
        .map_err(err)?;
    let (mut cached, missing) = cached_list_previews(
        &state.bodies,
        &storage,
        &folder,
        validity.unwrap_or(0),
        &uids,
    )
    .await;
    if !state
        .configured_account(&account_id)
        .is_ok_and(|current| current.receive_epoch == acct.receive_epoch)
    {
        return Err("账户接收配置已更新，请刷新列表".into());
    }
    state
        .preview_validity(&account_id, &storage, &folder, validity)
        .map_err(err)?;
    // A disabled server preview capability must not hide already cached text.
    if missing.is_empty()
        || state.no_preview.lock().unwrap().contains(&account_id)
        || !state.lanes.is_folder_open(&account_id, &folder)
    {
        return Ok(cached);
    }
    let open_guard = state.lanes.active_folders_handle();
    let open_guard_acct = account_id.clone();
    let r = state
        .with_cmd_low(&account_id, move |c, current| {
            Box::pin(async move {
                anyhow::ensure!(
                    current.receive_epoch == acct.receive_epoch,
                    "账户接收配置已更新，请刷新列表"
                );
                if !open_guard.is_open(&open_guard_acct, &folder) {
                    return Ok(Vec::new());
                }
                let mut current_validity = c.ensure_selected(&folder).await?;
                if validity.is_some_and(|expected| expected != current_validity) {
                    current_validity = c.force_select(&folder).await?;
                }
                anyhow::ensure!(
                    validity.is_none_or(|expected| expected == current_validity),
                    "文件夹已发生变化，请刷新列表"
                );
                imap::fetch_previews(&mut c.s, &imap::uid_set(&missing)).await
            })
        })
        .await;
    match r {
        Ok(v) => {
            cached.extend(v);
            Ok(cached)
        }
        // 摘要只是锦上添花：服务器回包不合规范时关掉这个账号的摘要，列表照常显示
        Err(e) if format!("{e:#}").contains("during parsing") => {
            eprintln!("账号 {account_id} 的摘要回包无法解析，已停用摘要：{e:#}");
            state.no_preview.lock().unwrap().insert(account_id);
            Ok(cached)
        }
        Err(e) if !cached.is_empty() && download_protocol::connection_problem(&e) => Ok(cached),
        Err(e) => Err(err(e)),
    }
}

fn validate_preview_validity(
    expected: Option<u32>,
    indexed: Option<u32>,
    known: Option<u32>,
) -> Result<Option<u32>> {
    anyhow::ensure!(expected != Some(0), "邮件身份尚未确认，请刷新列表");
    // The persisted index is updated by the newest SELECT. An earlier body read
    // may still have an old in-memory generation, so only use it as a fallback.
    let current = indexed.or(known);
    if let (Some(expected), Some(current)) = (expected, current) {
        anyhow::ensure!(expected == current, "文件夹已发生变化，请刷新列表");
    }
    Ok(expected.or(current))
}

/// Read preview text from the exact cached mailbox generation without borrowing
/// a command connection. Uses 16 KiB `read_prefix` on disk/archive stores so
/// scrolling a folder never loads 32 MB `.eml` bodies or pollutes `BodyCache`.
async fn cached_list_previews(
    cache: &Mutex<BodyCache>,
    storage: &str,
    folder: &str,
    validity: u32,
    uids: &[u32],
) -> (Vec<Preview>, Vec<u32>) {
    if validity == 0 || uids.is_empty() {
        return (Vec::new(), uids.to_vec());
    }
    let parse_preview_text = |raw: &[u8]| -> Option<String> {
        let message = mime::parse(&raw[..raw.len().min(16384)]).ok()?;
        let preview = message.body_preview(400)?;
        Some(
            preview
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(140)
                .collect(),
        )
    };
    let mut found_prefixes: HashMap<u32, Vec<u8>> = HashMap::new();
    let (disk, archives, mut remaining) = {
        let guard = cache.lock().unwrap();
        let mut rem = Vec::new();
        for &uid in uids {
            let key = (storage.to_string(), folder.to_string(), validity, uid);
            if let Some((raw, _)) = guard.peek(&key) {
                found_prefixes.insert(uid, raw[..raw.len().min(16384)].to_vec());
            } else {
                rem.push(uid);
            }
        }
        (guard.disk.clone(), guard.archives.clone(), rem)
    };
    if !remaining.is_empty()
        && let Some(disk) = disk
    {
        let storage_owned = storage.to_string();
        let folder_owned = folder.to_string();
        let query_uids = remaining.clone();
        if let Ok(disk_hits) = tokio::task::spawn_blocking(move || {
            let mut hits = Vec::new();
            for uid in query_uids {
                if let Some(prefix) =
                    disk.read_prefix(&storage_owned, &folder_owned, validity, uid, 16384)
                {
                    hits.push((uid, prefix));
                }
            }
            hits
        })
        .await
        {
            for (uid, prefix) in disk_hits {
                found_prefixes.insert(uid, prefix);
            }
            remaining.retain(|uid| !found_prefixes.contains_key(uid));
        }
    }
    if !remaining.is_empty()
        && let Some(archives) = archives
    {
        let storage_owned = storage.to_string();
        let folder_owned = folder.to_string();
        let query_uids = remaining.clone();
        if let Some(archive_hits) = archives
            .within(&storage_owned.clone(), ARCHIVE_READ_TIMEOUT, move |a| {
                let started = Instant::now();
                let mut hits = Vec::new();
                for uid in query_uids {
                    if !hits.is_empty() && started.elapsed() >= Duration::from_millis(1500) {
                        break;
                    }
                    if let Some(prefix) =
                        a.read_prefix(&storage_owned, &folder_owned, validity, uid, 16384)
                    {
                        hits.push((uid, prefix));
                    }
                }
                Some(hits)
            })
            .await
        {
            for (uid, prefix) in archive_hits {
                found_prefixes.insert(uid, prefix);
            }
        }
    }
    let mut previews = Vec::new();
    let mut missing = Vec::new();
    for &uid in uids {
        if let Some(prefix) = found_prefixes.get(&uid)
            && let Some(text) = parse_preview_text(prefix)
        {
            previews.push(Preview { uid, text });
        } else {
            missing.push(uid);
        }
    }
    (previews, missing)
}

/// SELECT 文件夹并拿到它的 UIDVALIDITY。
async fn select_validity<T>(session: &mut async_imap::Session<T>, folder: &str) -> Result<u32>
where
    T: lanes::Stream,
{
    use download_protocol::{ArchiveData, checked_command, quoted_mailbox};
    let responses = timeout(
        OP_TIMEOUT,
        checked_command(session, &format!("SELECT {}", quoted_mailbox(folder)?)),
    )
    .await
    .context("打开文件夹超时")??;
    responses
        .into_iter()
        .filter_map(|response| match response {
            ArchiveData::Validity(value) if value > 0 => Some(value),
            _ => None,
        })
        .last()
        .ok_or_else(|| anyhow!("服务器未提供 UIDVALIDITY，无法确认邮件身份"))
}

/// Record the proven mailbox generation before UID enumeration: even an empty
/// page must retire cached rows belonging to a replaced mailbox.
async fn select_list_snapshot<T: lanes::Stream>(
    session: &mut async_imap::Session<T>,
    index: Option<&search_index::SearchIndex>,
    storage: &str,
    folder: &str,
) -> Result<u32> {
    let validity = select_validity(session, folder).await?;
    if let Some(index) = index {
        index.record_snapshot(storage, folder, validity)?;
    }
    Ok(validity)
}

/// 先查内存，再查磁盘（磁盘上的读出来放进内存）。
async fn cached_body(cache: &Mutex<BodyCache>, key: &MsgKey) -> Option<CachedBody> {
    cached_body_inner(cache, key, body_store::CacheOrigin::Interactive, true).await
}

async fn cached_body_with_origin(
    cache: &Mutex<BodyCache>,
    key: &MsgKey,
    origin: body_store::CacheOrigin,
) -> Option<CachedBody> {
    let touch = origin == body_store::CacheOrigin::Interactive;
    cached_body_inner(cache, key, origin, touch).await
}

async fn cached_body_inner(
    cache: &Mutex<BodyCache>,
    key: &MsgKey,
    origin: body_store::CacheOrigin,
    touch_access: bool,
) -> Option<CachedBody> {
    let (cached, disk) = {
        let mut cache = cache.lock().unwrap();
        (cache.get(key), cache.disk.clone())
    };
    if cached.is_some() {
        if origin == body_store::CacheOrigin::Background
            && disk
                .as_ref()
                .is_some_and(|disk| !disk.background_allowed(&key.0, cached.as_ref().unwrap().1))
        {
            return None;
        }
        if touch_access && let Some(disk) = disk {
            let (account, folder, validity, uid) = key.clone();
            tokio::task::spawn_blocking(move || {
                disk.touch_access(&account, &folder, validity, uid);
            });
        }
        return cached;
    }
    let ticket = body_write_ticket(disk.as_ref(), &key.0, origin);
    let check_disk = disk.clone();
    let (account, folder, validity, uid) = key.clone();
    let from_disk = tokio::task::spawn_blocking(move || {
        let disk = disk?;
        if touch_access {
            disk.get(&account, &folder, validity, uid)
        } else {
            disk.peek(&account, &folder, validity, uid)
        }
    })
    .await
    .ok()
    .flatten();
    // 磁盘缓存里没有：看看下载目录里有没有（只读；只放进内存缓存，不占磁盘缓存）
    let (raw, date) = match from_disk {
        Some(found) => found,
        None => {
            let archives = cache.lock().unwrap().archives.clone()?;
            let (account, folder, validity, uid) = key.clone();
            archives
                .within(&account.clone(), ARCHIVE_READ_TIMEOUT, move |a| {
                    a.read(&account, &folder, validity, uid)
                })
                .await?
        }
    };
    let raw = Arc::new(raw);
    let mut cache = cache.lock().unwrap();
    if check_disk
        .as_ref()
        .zip(ticket.as_ref())
        .is_none_or(|(disk, ticket)| disk.ticket_valid(ticket, date))
    {
        cache.insert(key.clone(), raw.clone(), date);
    }
    Some((raw, date))
}

async fn forget_corrupt_body(cache: &Mutex<BodyCache>, key: &MsgKey, damaged: Arc<Vec<u8>>) {
    let disk = {
        let mut cache = cache.lock().unwrap();
        cache
            .retain(|(stored_key, (raw, _))| stored_key != key || raw.as_ref() != damaged.as_ref());
        cache.disk.clone()
    };
    if let Some(disk) = disk {
        let (account, folder, validity, uid) = key.clone();
        let _ = tokio::task::spawn_blocking(move || {
            disk.remove_corrupt(&account, &folder, validity, uid, &damaged);
        })
        .await;
    }
}

/// 下载目录可能在移动硬盘或网盘上：读得太慢就当没有，去服务器取
const ARCHIVE_READ_TIMEOUT: Duration = Duration::from_secs(2);
/// 设置页列目录、手动添加目录时最多等多久
const ARCHIVE_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// 下载整封原文（已 SELECT 好文件夹），存进内存和磁盘缓存。
async fn download_body_report<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    key: MsgKey,
    peek: bool,
    on_resume: impl Fn(u64),
) -> Result<CachedBody>
where
    T: lanes::Stream,
{
    download_body_with_origin(
        session,
        cache,
        key,
        peek,
        on_resume,
        body_store::CacheOrigin::Interactive,
    )
    .await
}

async fn download_body_with_origin<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    key: MsgKey,
    peek: bool,
    on_resume: impl Fn(u64),
    origin: body_store::CacheOrigin,
) -> Result<CachedBody>
where
    T: lanes::Stream,
{
    download_body_inner(
        session,
        cache,
        key,
        peek,
        |prog| on_resume(prog.resumed),
        origin,
    )
    .await
    .map(|(body, _)| body)
}

async fn download_body_inner<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    key: MsgKey,
    peek: bool,
    mut on_progress: impl FnMut(body_download::FlightProgress),
    origin: body_store::CacheOrigin,
) -> Result<(CachedBody, bool)>
where
    T: lanes::Stream,
{
    let interactive = origin == body_store::CacheOrigin::Interactive;
    let (disk, search_index) = {
        let guard = cache.lock().unwrap();
        (guard.disk.clone(), guard.search_index.clone())
    };
    let ticket = body_write_ticket(disk.as_ref(), &key.0, origin);
    let mut leader_opt = None;
    if let Some(ref disk_ref) = disk {
        for _ in 0..2 {
            match disk_ref
                .singleflight()
                .acquire(&key.0, &key.1, key.2, key.3, interactive)
            {
                body_download::FlightRole::Follower(follower) => {
                    if let Ok((raw, date)) = follower.wait_with_progress(&mut on_progress).await {
                        let mut guard = cache.lock().unwrap();
                        if disk
                            .as_ref()
                            .zip(ticket.as_ref())
                            .is_none_or(|(d, t)| d.ticket_valid(t, date))
                        {
                            guard.insert(key, raw.clone(), date);
                        }
                        return Ok(((raw, date), true));
                    }
                }
                body_download::FlightRole::Leader(leader) => {
                    leader_opt = Some(leader);
                    break;
                }
            }
        }
    }
    if let Some(ref disk_ref) = disk {
        let disk_clone = disk_ref.clone();
        let (account, folder, validity, uid) = key.clone();
        if let Ok(Some((raw_vec, date))) =
            tokio::task::spawn_blocking(move || disk_clone.peek(&account, &folder, validity, uid))
                .await
            && offline::validate_cached_body(&raw_vec).is_ok()
        {
            let (raw, date) = match leader_opt.take() {
                Some(leader) => leader.finish(Ok((raw_vec, date)))?,
                None => (Arc::new(raw_vec), date),
            };
            let mut guard = cache.lock().unwrap();
            if disk
                .as_ref()
                .zip(ticket.as_ref())
                .is_none_or(|(d, t)| d.ticket_valid(t, date))
            {
                guard.insert(key, raw.clone(), date);
            }
            return Ok(((raw, date), true));
        }
    }
    let resume = if let Some(disk_clone) = disk.clone() {
        let (account, folder, validity, uid) = key.clone();
        tokio::task::spawn_blocking(move || {
            disk_clone.load_resume(&account, &folder, validity, uid)
        })
        .await?
    } else {
        None
    };
    let resumed_bytes = resume
        .as_ref()
        .map_or(0, |pending| pending.raw.len() as u64);
    let initial_total = resume.as_ref().map(|pending| pending.total);
    on_progress(body_download::FlightProgress {
        received: resumed_bytes,
        total: initial_total,
        resumed: resumed_bytes,
    });
    if let Some(ref leader) = leader_opt {
        leader.report_progress(resumed_bytes, initial_total, resumed_bytes);
    }
    let leader_ref = leader_opt.as_ref();
    let result = body_download::fetch_controlled(
        session,
        key.3,
        peek,
        resume,
        (origin == body_store::CacheOrigin::Background).then_some(body_store::MAX_FILE),
        |total, date, offset, bytes| {
            let next_received = (offset + bytes.len()) as u64;
            if let Some(leader) = leader_ref {
                leader.report_progress(next_received, Some(total), resumed_bytes);
            }
            let disk = disk.clone();
            let ticket = ticket.clone();
            let (_, folder, validity, uid) = key.clone();
            async move {
                if let (Some(disk), Some(ticket)) = (disk, ticket) {
                    let saved = tokio::task::spawn_blocking(move || {
                        disk.append_resume_with_ticket(
                            &ticket, &folder, validity, uid, total, date, offset, &bytes,
                        )
                    })
                    .await;
                    if origin == body_store::CacheOrigin::Background {
                        anyhow::ensure!(saved??, "缓存已清理，停止旧的后台下载");
                    } else if !matches!(saved, Ok(Ok(_))) {
                        eprintln!("未能保存邮件续传进度；当前下载仍继续");
                    }
                }
                Ok(())
            }
        },
    )
    .await;
    // A transport failure keeps the last confirmed checkpoint. Identity or
    // protocol mismatches must not be retried against those old bytes.
    if let Err(error) = &result {
        if !download_protocol::connection_problem(error)
            && let Some(disk) = disk.clone()
        {
            let ticket = ticket.clone();
            let (account, folder, validity, uid) = key.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(ticket) = ticket {
                    let _ = disk.commit_with_ticket(&ticket, i64::MAX, || {
                        disk.clear_resume(&account, &folder, validity, uid);
                        Ok(())
                    });
                }
            })
            .await;
        }
    }
    let (raw, date) = match leader_opt {
        Some(leader) => leader.finish(result)?,
        None => {
            let (raw_vec, date) = result?;
            (Arc::new(raw_vec), date)
        }
    };
    if let (Some(disk), Some(ticket)) = (disk.clone(), ticket.clone()) {
        let (account, folder, validity, uid) = key.clone();
        let raw = raw.clone();
        // 后台写盘，不让用户等（超上限时先按星标/未读权重淘汰低优缓存）
        tokio::task::spawn_blocking(move || {
            let needed = (raw.len() as u64).saturating_add(8);
            if disk.room(&account) < needed {
                let limit = disk.usage(&account).1.saturating_add(disk.room(&account));
                let flags = search_index
                    .as_ref()
                    .map(|idx| idx.important_flags_by_folder_hash(&account))
                    .unwrap_or_default();
                disk.prune_weighted(
                    &account,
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
            if disk
                .put_with_ticket(&ticket, &folder, validity, uid, &raw, date)
                .unwrap_or(false)
            {
                let _ = disk.clear_resume_with_ticket(&ticket, &folder, validity, uid);
            }
        });
    }
    let mut cache = cache.lock().unwrap();
    if disk
        .as_ref()
        .zip(ticket.as_ref())
        .is_none_or(|(disk, ticket)| disk.ticket_valid(ticket, date))
    {
        cache.insert(key, raw.clone(), date);
    }
    Ok(((raw, date), false))
}

/// 邮件大小（RFC822.SIZE）；服务器没给就是 None。
async fn message_size<T>(session: &mut async_imap::Session<T>, uid: u32) -> Result<Option<u32>>
where
    T: lanes::Stream,
{
    use download_protocol::{ArchiveData, checked_command};
    let responses = timeout(
        OP_TIMEOUT,
        checked_command(session, &format!("UID FETCH {uid} (UID RFC822.SIZE)")),
    )
    .await
    .context("查询邮件大小超时")??;
    Ok(responses.into_iter().find_map(|response| match response {
        ArchiveData::Message {
            uid: Some(found),
            size,
            ..
        } if found == uid => size,
        _ => None,
    }))
}

// 每次操作确认文件夹代际，再访问缓存；同一连接已选中同目录且代际一致时零 RTT 复用。
#[cfg(test)]
async fn read_raw<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    account_id: &str,
    folder: &str,
    uid: u32,
    peek: bool,
    expected_validity: Option<u32>,
) -> Result<(Arc<Vec<u8>>, i64, u32)>
where
    T: lanes::Stream,
{
    read_raw_selected(
        session,
        cache,
        account_id,
        folder,
        uid,
        peek,
        expected_validity,
        None,
    )
    .await
}

async fn read_raw_selected<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    account_id: &str,
    folder: &str,
    uid: u32,
    peek: bool,
    expected_validity: Option<u32>,
    cached_selected: Option<u32>,
) -> Result<(Arc<Vec<u8>>, i64, u32)>
where
    T: lanes::Stream,
{
    use download_protocol::checked_command;
    if uid == 0 {
        bail!("邮件位置无效，请刷新后重试");
    }
    let validity = match cached_selected {
        Some(v) if expected_validity.is_none_or(|e| e == v) => v,
        _ => select_validity(session, folder).await?,
    };
    if expected_validity.is_some_and(|expected| expected != validity) {
        bail!("原邮件文件夹已发生变化，请重新打开原邮件后重试");
    }
    let key = (account_id.to_string(), folder.to_string(), validity, uid);
    if let Some((raw, date)) = cached_body(cache, &key).await {
        // BODY[] normally marks a message as read. Once the body is cached we
        // must preserve that side effect explicitly without downloading the
        // MIME payload again.
        if !peek {
            timeout(
                OP_TIMEOUT,
                checked_command(session, &format!("UID STORE {uid} +FLAGS.SILENT (\\Seen)")),
            )
            .await
            .context("标记邮件已读超时")??;
        }
        return Ok((raw, date, validity));
    }
    let ((raw, date), joined_follower) = download_body_inner(
        session,
        cache,
        key,
        peek,
        |_| {},
        body_store::CacheOrigin::Interactive,
    )
    .await?;
    if !peek && joined_follower {
        timeout(
            OP_TIMEOUT,
            checked_command(session, &format!("UID STORE {uid} +FLAGS.SILENT (\\Seen)")),
        )
        .await
        .context("标记邮件已读超时")??;
    }
    Ok((raw, date, validity))
}

/// 多大的邮件才先出文字：小邮件整封下载也很快
const TEXT_FIRST_MIN: u32 = 256 * 1024;
/// 只有超过默认后台预下载上限的大邮件才要求用户手动下载图片和附件。
const DEFER_FULL_MIN: u32 = 5 * 1024 * 1024;

/// 打开邮件过程中要告诉界面的事
enum Opened {
    /// 整封邮件的大小（进度的总量）
    Size(u32),
    /// 大邮件先出的文字版
    Partial(Box<MessageView>),
    /// 本次下载之前已确认并保留的原文字节数。
    Resumed(u64),
}

/// 先出文字这一步失败了（服务器不支持、回包解析不了、超时）：这个账号以后不再先出文字
#[derive(Debug)]
struct TextFirstFailed;

impl std::fmt::Display for TextFirstFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("先出文字失败")
    }
}

impl std::error::Error for TextFirstFailed {}

/// 查邮件大小和结构；大邮件（多是内嵌大图）只取正文那一部分，拼成一封没有图片和附件的
/// 邮件先给界面显示。返回（大小，文字版）。已 SELECT 好文件夹。
async fn text_first_view<T>(
    session: &mut async_imap::Session<T>,
    uid: u32,
    validity: u32,
) -> Result<(Option<u32>, Option<MessageView>)>
where
    T: lanes::Stream,
{
    use async_imap::imap_proto::{AttributeValue, MessageSection, SectionPath};
    let fetches = timeout(
        OP_TIMEOUT,
        imap::checked_text_fetch(
            session,
            uid,
            "(UID RFC822.SIZE INTERNALDATE BODYSTRUCTURE)",
            |attributes| {
                let size = attributes.iter().find_map(|a| match a {
                    AttributeValue::Rfc822Size(size) => Some(*size),
                    _ => None,
                });
                let date = attributes
                    .iter()
                    .find_map(|a| match a {
                        AttributeValue::InternalDate(date) => {
                            chrono::DateTime::parse_from_str(date, "%d-%b-%Y %H:%M:%S %z").ok()
                        }
                        _ => None,
                    })
                    .map(|date| date.timestamp_millis())
                    .unwrap_or(0);
                let part = attributes.iter().find_map(|a| match a {
                    AttributeValue::BodyStructure(structure) => imap::text_part(structure),
                    _ => None,
                });
                (size, date, part)
            },
        ),
    )
    .await
    .context("查询邮件结构超时")??;
    let Some((size, date, part)) = fetches
        .into_iter()
        .find(|(size, _, part)| size.is_some() || part.is_some())
    else {
        bail!("服务器没有返回邮件结构");
    };
    let Some((path, octets)) = part else {
        return Ok((size, None));
    };
    // 小邮件整封也很快；正文本身就占了大半封的，单独取也省不了多少
    let total = size.unwrap_or(0);
    if total <= TEXT_FIRST_MIN || octets > total / 2 {
        return Ok((size, None));
    }
    let section = path
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".");
    // The reader stream enforces an idle timeout. A large text part may keep
    // arriving for longer than one ordinary command timeout on a slow link.
    let fetches = imap::checked_text_fetch(
        session,
        uid,
        &format!("(UID BODY.PEEK[HEADER] BODY.PEEK[{section}.MIME] BODY.PEEK[{section}])"),
        |attributes| {
            let find_section = |wanted: &SectionPath| {
                attributes.iter().find_map(|a| match a {
                    AttributeValue::BodySection {
                        section: Some(found),
                        index: None,
                        data: Some(data),
                    } if found == wanted => Some(data.as_ref().to_vec()),
                    _ => None,
                })
            };
            (
                find_section(&SectionPath::Full(MessageSection::Header)),
                find_section(&SectionPath::Part(path.clone(), Some(MessageSection::Mime))),
                find_section(&SectionPath::Part(path.clone(), None)),
            )
        },
    )
    .await
    .context("下载正文失败")?;
    let Some((Some(header), Some(mime), Some(body))) = fetches
        .into_iter()
        .find(|(header, mime, body)| header.is_some() && mime.is_some() && body.is_some())
    else {
        return Ok((size, None));
    };
    let raw = imap::assemble_text_message(&header, &mime, &body);
    let mut view = imap::parse_message(&raw, date)?;
    view.uid_validity = Some(validity);
    view.partial = true;
    view.size = size;
    Ok((size, Some(view)))
}

/// 已确认身份的打开结果；文字版不能作为完整原文缓存或转发来源。
enum OpenedBody {
    Complete(Arc<Vec<u8>>, i64, u32),
    Partial(Box<MessageView>),
}

/// 用户点开邮件时只读取信（PEEK）。完整缓存优先；大邮件默认只取正文，
/// 用户请求图片和附件时才继续下载整封。
#[cfg(test)]
async fn read_opened<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    key: (&str, &str, u32),
    text_first: bool,
    download_full: bool,
    expected_validity: Option<u32>,
    emit: impl Fn(Opened),
) -> Result<OpenedBody>
where
    T: lanes::Stream,
{
    read_opened_selected(
        session,
        cache,
        key,
        text_first,
        download_full,
        expected_validity,
        None,
        emit,
    )
    .await
}

async fn read_opened_selected<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    key: (&str, &str, u32),
    text_first: bool,
    download_full: bool,
    expected_validity: Option<u32>,
    cached_selected: Option<u32>,
    emit: impl Fn(Opened),
) -> Result<OpenedBody>
where
    T: lanes::Stream,
{
    let (account_id, folder, uid) = key;
    if uid == 0 {
        bail!("邮件位置无效，请刷新后重试");
    }
    let validity = match cached_selected {
        Some(v) if expected_validity.is_none_or(|e| e == v) => v,
        _ => select_validity(session, folder).await?,
    };
    if expected_validity.is_some_and(|expected| expected != validity) {
        bail!("原邮件文件夹已发生变化，请刷新后重新选择");
    }
    let key = (account_id.to_string(), folder.to_string(), validity, uid);
    if let Some((raw, date)) = cached_body(cache, &key).await {
        if offline::validate_cached_body(&raw).is_ok() {
            return Ok(OpenedBody::Complete(raw, date, validity));
        }
        forget_corrupt_body(cache, &key, raw).await;
    }
    if text_first {
        let (size, view) = text_first_view(session, uid, validity)
            .await
            .map_err(|e| e.context(TextFirstFailed))?;
        if let Some(size) = size {
            emit(Opened::Size(size));
        }
        if let Some(mut view) = view {
            if !download_full && size.is_some_and(|size| size > DEFER_FULL_MIN) {
                view.download_deferred = true;
                view.receipt_to = None;
                return Ok(OpenedBody::Partial(Box::new(view)));
            }
            emit(Opened::Partial(Box::new(view)));
        }
    } else if let Some(size) = message_size(session, uid).await? {
        emit(Opened::Size(size));
    }
    let (raw, date) = download_body_report(session, cache, key, true, |received| {
        if received > 0 {
            emit(Opened::Resumed(received));
        }
    })
    .await?;
    Ok(OpenedBody::Complete(raw, date, validity))
}

/// 预取：不大的邮件先下到缓存里（不标已读），返回这次有没有下载。
#[cfg(test)]
async fn prefetch_raw<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    account_id: &str,
    folder: &str,
    uid: u32,
    max_size: u32,
) -> Result<bool>
where
    T: lanes::Stream,
{
    prefetch_raw_selected(
        session, cache, account_id, folder, uid, max_size, None, None,
    )
    .await
    .map(|(done, _)| done)
}

async fn prefetch_raw_selected<T>(
    session: &mut async_imap::Session<T>,
    cache: &Mutex<BodyCache>,
    account_id: &str,
    folder: &str,
    uid: u32,
    max_size: u32,
    expected_validity: Option<u32>,
    cached_selected: Option<u32>,
) -> Result<(bool, u32)>
where
    T: lanes::Stream,
{
    if uid == 0 {
        return Ok((false, 0));
    }
    let validity = match cached_selected {
        Some(v) if expected_validity.is_none_or(|e| e == v) => v,
        _ => select_validity(session, folder).await?,
    };
    if expected_validity.is_some_and(|expected| expected != validity) {
        return Ok((false, validity));
    }
    let key = (account_id.to_string(), folder.to_string(), validity, uid);
    if cached_body_with_origin(cache, &key, body_store::CacheOrigin::Background)
        .await
        .is_some()
    {
        return Ok((false, validity));
    }
    let info = timeout(
        OP_TIMEOUT,
        download_protocol::checked_command(
            session,
            &format!("UID FETCH {uid} (UID RFC822.SIZE INTERNALDATE)"),
        ),
    )
    .await
    .context("查询邮件大小超时")??;
    let info = info.into_iter().find_map(|response| match response {
        download_protocol::ArchiveData::Message {
            uid: Some(found),
            size: Some(size),
            date,
            ..
        } if found == uid => Some((size, date)),
        _ => None,
    });
    let Some((size, date)) = info else {
        return Ok((false, validity));
    };
    let disk = cache.lock().unwrap().disk.clone();
    if size > max_size
        || disk
            .as_ref()
            .is_some_and(|disk| !disk.background_allowed(account_id, date))
    {
        return Ok((false, validity));
    }
    download_body_with_origin(
        session,
        cache,
        key,
        true,
        |_| {},
        body_store::CacheOrigin::Background,
    )
    .await?;
    Ok((true, validity))
}

/// 已经点开了别的邮件，排队中的这封不用再下
#[derive(Debug)]
struct Superseded;

impl std::fmt::Display for Superseded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("已打开别的邮件")
    }
}

impl std::error::Error for Superseded {}

/// 用户点开的这封邮件：打开序号，以及给界面推进度和文字版用的句柄
struct Opening {
    turn: u64,
    app: AppHandle,
    expected_validity: Option<u32>,
    download_full: bool,
    cache_ticket: Option<body_store::CacheWriteTicket>,
}

/// 在读信连接上取原文（引用、转发、附件用）。
async fn fetch_raw(
    state: &AppState,
    account_id: &str,
    folder: &str,
    uid: u32,
    peek: bool,
    expected_validity: Option<u32>,
) -> Result<(Arc<Vec<u8>>, i64, u32)> {
    let folder = folder.to_string();
    let cache = state.bodies.clone();
    let storage = state.receive_namespace(account_id)?;
    let ticket = body_write_ticket(
        state.body_store().as_ref(),
        &storage,
        body_store::CacheOrigin::Interactive,
    );
    CACHE_WRITE_TICKET
        .scope(
            ticket,
            state.with_reader(account_id, |c, acct| {
                Box::pin(async move {
                    let cached_selected = c
                        .selected
                        .as_ref()
                        .filter(|sel| imap::mailbox_eq(&sel.folder, &folder))
                        .map(|sel| sel.uid_validity);
                    c.clear_selected();
                    let result = read_raw_selected(
                        &mut c.s,
                        &cache,
                        &mail_ref::namespace(&acct.id, acct.receive_epoch),
                        &folder,
                        uid,
                        peek,
                        expected_validity,
                        cached_selected,
                    )
                    .await?;
                    c.set_selected(folder, result.2);
                    Ok(result)
                })
            }),
        )
        .await
}

/// 用户点开的邮件：在读信连接上取原文，推送下载进度和大邮件的文字版。
/// 排到时用户已经点了别的邮件就不下载（Superseded）。
async fn open_raw(
    state: &AppState,
    account_id: &str,
    folder: &str,
    uid: u32,
    open: &Opening,
    text_first: bool,
) -> Result<OpenedBody> {
    let folder = folder.to_string();
    let cache = state.bodies.clone();
    let turns = state.turns.clone();
    let (turn, app) = (open.turn, open.app.clone());
    let expected_validity = open.expected_validity;
    let download_full = open.download_full;
    if let Some(disk) = state.body_store()
        && let Ok(storage) = state.receive_namespace(account_id)
        && let Some(v) = expected_validity
            .or_else(|| state.known_body_validity(account_id, &folder))
            .filter(|&v| v > 0)
    {
        // 前景提权：若后台 cache_arrival 正在拉取同一封邮件，立即免除 wait_idle 全速下载；
        // 若预期代际已确认，直接在进入读信通道前合并在途下载并实时转发进度，杜绝双连接与 .partial 冲突。
        disk.singleflight().promote(&storage, &folder, v, uid);
        if expected_validity == Some(v)
            && let Some(follower) = disk
                .singleflight()
                .join_if_in_flight(&storage, &folder, v, uid, true)
        {
            let progress_app = app.clone();
            let progress_folder = folder.clone();
            let joined = tokio::select! {
                res = follower.wait_with_progress(|prog| {
                    sync::emit(
                        &progress_app,
                        Event::MessageProgress {
                            account_id,
                            folder: &progress_folder,
                            uid,
                            uid_validity: Some(v),
                            received: prog.received,
                            total: prog.total,
                            resumed: prog.resumed > 0,
                        },
                    );
                }) => Some(res),
                _ = turns.superseded(account_id, turn) => None,
            };
            match joined {
                None => return Err(Superseded.into()),
                Some(Ok((raw, date))) if offline::validate_cached_body(&raw).is_ok() => {
                    let key = (storage, folder, v, uid);
                    let mut guard = cache.lock().unwrap();
                    if open
                        .cache_ticket
                        .as_ref()
                        .is_none_or(|t| disk.ticket_valid(t, date))
                    {
                        guard.insert(key, raw.clone(), date);
                    }
                    return Ok(OpenedBody::Complete(raw, date, v));
                }
                Some(Ok(_)) | Some(Err(_)) => {}
            }
        }
    }
    CACHE_WRITE_TICKET
        .scope(
            open.cache_ticket.clone(),
            state.with_reader(account_id, |c, acct| {
                Box::pin(async move {
                    if !turns.is_current(&acct.id, turn) {
                        // 不报错：报错会丢掉这条连接
                        return Ok(None);
                    }
                    let cached_selected = c
                        .selected
                        .as_ref()
                        .filter(|sel| imap::mailbox_eq(&sel.folder, &folder))
                        .map(|sel| sel.uid_validity);
                    c.clear_selected();
                    let received = c.s.get_ref().received();
                    let total = Mutex::new(None);
                    let resumed = std::sync::atomic::AtomicU64::new(0);
                    let report = |current_received| {
                        let resumed_bytes = resumed.load(Ordering::Relaxed);
                        sync::emit(
                            &app,
                            Event::MessageProgress {
                                account_id: &acct.id,
                                folder: &folder,
                                uid,
                                uid_validity: expected_validity,
                                received: current_received + resumed_bytes,
                                total: *total.lock().unwrap(),
                                resumed: resumed_bytes > 0,
                            },
                        )
                    };
                    let emit_counter = received.clone();
                    let emit = |opened| match opened {
                        Opened::Size(size) => {
                            *total.lock().unwrap() = Some(size);
                            report(emit_counter.load(Ordering::Relaxed));
                        }
                        Opened::Resumed(bytes) => {
                            resumed.store(bytes, Ordering::Relaxed);
                            report(emit_counter.load(Ordering::Relaxed));
                        }
                        Opened::Partial(view) => sync::emit(
                            &app,
                            Event::MessagePartial {
                                account_id: &acct.id,
                                folder: &folder,
                                uid,
                                view: &view,
                            },
                        ),
                    };
                    let storage = mail_ref::namespace(&acct.id, acct.receive_epoch);
                    let read = read_opened_selected(
                        &mut c.s,
                        &cache,
                        (&storage, &folder, uid),
                        text_first,
                        download_full,
                        expected_validity,
                        cached_selected,
                        emit,
                    );
                    let result = tokio::select! {
                        result = lanes::with_progress(received, report, read) => result?,
                        _ = turns.superseded(&acct.id, turn) => {
                            // run() retires this connection asynchronously with a fast LOGOUT
                            // so the next mail never queues behind an unfinished literal.
                            return Err(lanes::RetireOnCancel(lanes::SupersededMarker).into());
                        }
                    };
                    let selected_validity = match &result {
                        OpenedBody::Complete(_, _, v) => Some(*v),
                        OpenedBody::Partial(view) => view.uid_validity,
                    };
                    if let Some(v) = selected_validity.filter(|&v| v > 0) {
                        c.set_selected(folder, v);
                    }
                    Ok(Some(result))
                })
            }),
        )
        .await?
        .ok_or_else(|| Superseded.into())
}

/// 保存账号的邮件缓存设置（总量、预热单封上限、是否预热），并按新设置重新预热。
#[tauri::command]
fn set_body_cache(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    settings: config::BodyCacheSettings,
) -> CmdResult<Account> {
    let acct = state
        .store
        .lock()
        .unwrap()
        .set_body_cache(&account_id, settings)
        .map_err(err)?;
    state.start_cache_warm(&app, &account_id, Duration::from_secs(3), false);
    state.cache_arrivals.stop(&account_id);
    state.cache_arrivals.start(&app, &account_id);
    state.cache_cleanup_wake.notify_one();
    Ok(acct)
}

/// 「立即更新缓存」：马上把收件箱里还没缓存的邮件补齐。
#[tauri::command]
async fn refresh_body_cache(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> CmdResult<cache_warm::Progress> {
    if state.is_pop3(&account_id).map_err(err)? {
        return Err("POP3 账号不缓存邮件原文".into());
    }
    state.start_cache_warm(&app, &account_id, Duration::ZERO, true);
    body_cache_status(state, account_id).await
}

/// 当缓存用的下载目录（设置页「邮件缓存」里列出来）
#[tauri::command]
async fn archive_status(
    state: State<'_, AppState>,
    account_id: String,
) -> CmdResult<Vec<archive_source::Location>> {
    let acct = state
        .store
        .lock()
        .unwrap()
        .get(&account_id)
        .cloned()
        .ok_or_else(|| "账号不存在".to_string())?;
    // 目录卡住（网盘、睡着的移动硬盘）时不等它：照样列出来，标成不在线
    let listed = acct.clone();
    match timeout(
        ARCHIVE_CHECK_TIMEOUT,
        tokio::task::spawn_blocking(move || archive_source::locations(&acct)),
    )
    .await
    {
        Ok(rows) => rows.map_err(|e| e.to_string()),
        Err(_) => Ok(archive_source::locations_offline(&listed)),
    }
}

/// 手动添加一个以前全量下载过的目录（只读使用）
#[tauri::command]
async fn add_archive_dir(
    state: State<'_, AppState>,
    account_id: String,
    directory: String,
) -> CmdResult<Vec<archive_source::Location>> {
    if state.is_pop3(&account_id).map_err(err)? {
        return Err("POP3 账号不使用已下载的邮件".into());
    }
    let id = account_id.clone();
    let parent = timeout(
        ARCHIVE_CHECK_TIMEOUT,
        tokio::task::spawn_blocking(move || archive_source::check_bulk_parent(&directory, &id)),
    )
    .await
    .map_err(|_| "读取这个目录太慢，请确认磁盘已连接后重试".to_string())?
    .map_err(|e| e.to_string())?
    .map_err(err)?;
    state
        .store
        .lock()
        .unwrap()
        .add_archive_dir(&account_id, &parent.display().to_string())
        .map_err(err)?;
    state.refresh_archives(&account_id);
    archive_status(state, account_id).await
}

/// 不再把这个目录当缓存用（不动里面的文件）
#[tauri::command]
async fn remove_archive_dir(
    state: State<'_, AppState>,
    account_id: String,
    path: String,
) -> CmdResult<Vec<archive_source::Location>> {
    state
        .store
        .lock()
        .unwrap()
        .remove_archive_dir(&account_id, &path)
        .map_err(err)?;
    state.refresh_archives(&account_id);
    archive_status(state, account_id).await
}

/// 缓存占用和预热进度（设置页打开时显示）
#[tauri::command]
async fn body_cache_status(
    state: State<'_, AppState>,
    account_id: String,
) -> CmdResult<cache_warm::Progress> {
    let acct = state
        .store
        .lock()
        .unwrap()
        .get(&account_id)
        .cloned()
        .ok_or_else(|| "账号不存在".to_string())?;
    let store = state
        .body_store()
        .ok_or_else(|| "邮件缓存不可用".to_string())?;
    let progress = state
        .cache_warm
        .lock()
        .unwrap()
        .get(&account_id)
        .map(|job| job.progress.clone())
        .unwrap_or_else(|| cache_warm::Progress {
            state: "off".into(),
            ..Default::default()
        });
    // 第一次要扫描缓存目录：放到阻塞线程里
    let limit = acct.body_cache.limit_bytes();
    tokio::task::spawn_blocking(move || {
        progress.with_usage(
            &store,
            &mail_ref::namespace(&account_id, acct.receive_epoch),
            limit,
        )
    })
    .await
    .map_err(|e| e.to_string())
}

/// 预取多大以内的邮件：读信连接一次只能下一封，太大的会挡住用户接着点开的邮件
const PREFETCH_MAX: u32 = 512 * 1024;

/// 用户看完一封后，把列表里的下一封先下到缓存里（不标已读）。
/// 用户已经点开了别的邮件，就不再预取。
#[tauri::command]
async fn prefetch_message(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
) -> CmdResult<bool> {
    if folder == drafts::LOCAL_DRAFTS
        || folder == outbox::OUTBOX
        || state.is_pop3(&account_id).map_err(err)?
    {
        return Ok(false);
    }
    if !state.lanes.reader_available(&account_id) || state.lanes.reader_busy(&account_id) {
        return Ok(false);
    }
    let max_bytes = state
        .configured_account(&account_id)
        .map(|a| a.body_cache.max_mail_bytes())
        .unwrap_or(PREFETCH_MAX);
    let turn = state.turns.current(&account_id);
    let cache = state.bodies.clone();
    let turns = state.turns.clone();
    let res = state
        .with_reader(&account_id, |c, acct| {
            Box::pin(async move {
                if !turns.is_current(&acct.id, turn) {
                    return Ok(false);
                }
                let cached_selected = c
                    .selected
                    .as_ref()
                    .filter(|sel| imap::mailbox_eq(&sel.folder, &folder))
                    .map(|sel| sel.uid_validity);
                c.clear_selected();
                let storage = mail_ref::namespace(&acct.id, acct.receive_epoch);
                let fut = prefetch_raw_selected(
                    &mut c.s,
                    &cache,
                    &storage,
                    &folder,
                    uid,
                    max_bytes,
                    None,
                    cached_selected,
                );
                let (done, validity) = tokio::select! {
                    r = fut => r?,
                    _ = turns.superseded(&acct.id, turn) => {
                        return Err(lanes::RetireOnCancel(lanes::SupersededMarker).into());
                    }
                };
                if validity > 0 {
                    c.set_selected(folder, validity);
                }
                Ok(done)
            })
        })
        .await;
    match res {
        Ok(done) => Ok(done),
        Err(e) if e.is::<lanes::RetireOnCancel<lanes::SupersededMarker>>() => Ok(false),
        Err(e) => Err(err(e)),
    }
}

/// 悬停或选中后预取整封邮件并预解析为 `MessageView`：
/// 1) 本地已缓存时免锁 <2ms 直接返回 `Some(MessageView)`（零 IMAP 请求）；
/// 2) 未缓存时仅在读信连接空闲时礼让预取，且一旦用户点击新邮件立即 0ms 中断让路。
#[tauri::command]
async fn prefetch_message_view(
    state: State<'_, AppState>,
    source: mail_ref::MessageRef,
) -> CmdResult<Option<MessageView>> {
    if source.validate().is_err()
        || source.folder == drafts::LOCAL_DRAFTS
        || source.folder == outbox::OUTBOX
    {
        return Ok(None);
    }
    let Ok(acct) = state.configured_account(&source.account_id) else {
        return Ok(None);
    };
    if acct.receive_protocol == config::ReceiveProtocol::Pop3
        || acct.receive_epoch != source.receive_epoch
    {
        return Ok(None);
    }
    let storage = mail_ref::namespace(&source.account_id, source.receive_epoch);
    let key = (
        storage.clone(),
        source.folder.clone(),
        source.uid_validity,
        source.uid,
    );
    if let Some(view) = state.bodies.lock().unwrap().get_view(&key) {
        let mut cloned = (*view).clone();
        cloned.uid_validity = Some(source.uid_validity);
        return Ok(Some(cloned));
    }
    if let Some((raw, date)) = cached_body_inner(
        &state.bodies,
        &key,
        body_store::CacheOrigin::Interactive,
        false,
    )
    .await
        && offline::validate_cached_body(&raw).is_ok()
    {
        return parse_or_cached_view_async(
            state.bodies.clone(),
            key,
            raw,
            date,
            source.uid_validity,
        )
        .await
        .map(Some)
        .map_err(err);
    }
    let turn = state.turns.current(&source.account_id);
    if let Some(disk) = state.body_store()
        && let Some(follower) = disk.singleflight().join_if_in_flight(
            &storage,
            &source.folder,
            source.uid_validity,
            source.uid,
            false,
        )
    {
        let joined = tokio::select! {
            res = follower.wait() => Some(res),
            _ = state.turns.superseded(&source.account_id, turn) => None,
        };
        if let Some(Ok((raw, date))) = joined
            && offline::validate_cached_body(&raw).is_ok()
        {
            state
                .bodies
                .lock()
                .unwrap()
                .insert(key.clone(), raw.clone(), date);
            return parse_or_cached_view_async(
                state.bodies.clone(),
                key,
                raw,
                date,
                source.uid_validity,
            )
            .await
            .map(Some)
            .map_err(err);
        }
        return Ok(None);
    }
    if !state.lanes.reader_available(&source.account_id)
        || state.lanes.reader_busy(&source.account_id)
    {
        return Ok(None);
    }
    let max_bytes = acct.body_cache.max_mail_bytes();
    let cache = state.bodies.clone();
    let turns = state.turns.clone();
    let folder = source.folder.clone();
    let uid = source.uid;
    let expected_validity = source.uid_validity;
    let fetched = state
        .with_reader(&source.account_id, |c, current_acct| {
            Box::pin(async move {
                if !turns.is_current(&current_acct.id, turn)
                    || current_acct.receive_epoch != source.receive_epoch
                {
                    return Ok(false);
                }
                let cached_selected = c
                    .selected
                    .as_ref()
                    .filter(|sel| imap::mailbox_eq(&sel.folder, &folder))
                    .map(|sel| sel.uid_validity);
                c.clear_selected();
                let storage = mail_ref::namespace(&current_acct.id, current_acct.receive_epoch);
                let fut = prefetch_raw_selected(
                    &mut c.s,
                    &cache,
                    &storage,
                    &folder,
                    uid,
                    max_bytes,
                    Some(expected_validity),
                    cached_selected,
                );
                let (done, validity) = tokio::select! {
                    r = fut => r?,
                    _ = turns.superseded(&current_acct.id, turn) => {
                        return Err(lanes::RetireOnCancel(lanes::SupersededMarker).into());
                    }
                };
                if validity > 0 {
                    c.set_selected(folder, validity);
                }
                Ok(done)
            })
        })
        .await;
    match fetched {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(e) if e.is::<lanes::RetireOnCancel<lanes::SupersededMarker>>() => return Ok(None),
        Err(_) => return Ok(None),
    }
    if let Some((raw, date)) = cached_body_inner(
        &state.bodies,
        &key,
        body_store::CacheOrigin::Interactive,
        false,
    )
    .await
        && offline::validate_cached_body(&raw).is_ok()
    {
        return parse_or_cached_view_async(
            state.bodies.clone(),
            key,
            raw,
            date,
            source.uid_validity,
        )
        .await
        .map(Some)
        .map_err(err);
    }
    Ok(None)
}

/// 前端监听到浏览器 online/offline 或网络切换事件时通知后端立即失效半开旧连接并唤醒收信与待发队列。
#[tauri::command]
fn notify_network_change(state: State<'_, AppState>, app: AppHandle) -> CmdResult<()> {
    system_proxy::invalidate_cache();
    state.lanes.bump_network_epoch();
    let pop3_handles: Vec<pop3::SharedMailbox> =
        state.pop3.lock().unwrap().values().cloned().collect();
    for pop3 in pop3_handles {
        tauri::async_runtime::spawn(async move {
            pop3.disconnect().await;
        });
    }
    let _ = state.wake.send(());
    let _ = state.outbox.reset_transient_backoff(None, now_ms());
    state.outbox_wake.notify_one();
    state.send_records_wake.notify_one();
    state.send_buffer_wake.notify_one();
    let imap_ids: Vec<String> = state
        .store
        .lock()
        .unwrap()
        .accounts
        .iter()
        .filter(|a| a.receive_protocol != config::ReceiveProtocol::Pop3)
        .map(|a| a.id.clone())
        .collect();
    for id in imap_ids {
        state.pending_flag_flusher.wake_network_recovered(&app, &id);
    }
    Ok(())
}

/// 只读探测当前目标邮箱可用的代理推荐（优先同源在线账号代理，其次本机系统代理 + 150ms 本地端口探活）。
#[tauri::command]
async fn detect_proxy_suggestion(
    state: State<'_, AppState>,
    target_host: Option<String>,
    kind: Option<String>,
    exclude_account_id: Option<String>,
) -> CmdResult<Option<system_proxy::ProxySuggestion>> {
    let accounts = state.store.lock().unwrap().accounts.clone();
    let online_ids: std::collections::HashSet<String> = state
        .live
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, l)| l.state == "online")
        .map(|(id, _)| id.clone())
        .collect();
    Ok(system_proxy::detect_suggestion(
        &accounts,
        &online_ids,
        target_host.as_deref(),
        kind.as_deref(),
        exclude_account_id.as_deref(),
    )
    .await)
}

/// 轻量唤醒当前处于 `offline` 状态的账号（每账号 3s 冷却防抖），绝不惊扰健康在线账号的 IMAP `IDLE` 连接。
#[tauri::command]
async fn wake_offline_accounts(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> CmdResult<usize> {
    Ok(state.wake_offline_accounts_with_app(&app, account_id.as_deref(), true))
}

/// 打开一封邮件（同时标记为已读）
#[tauri::command]
async fn get_message(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
) -> CmdResult<MessageView> {
    if folder == drafts::LOCAL_DRAFTS {
        let raw = state.local_drafts.read(&account_id, uid).map_err(err)?;
        return imap::parse_message(&raw, 0).map_err(err);
    }
    if folder == outbox::OUTBOX {
        let raw = state.outbox.draft_raw(&account_id, uid).map_err(err)?;
        let mut view = imap::parse_message(&raw, 0).map_err(err)?;
        // 自己的邮件，不显示「请求回执」提示
        view.receipt_to = None;
        return Ok(view);
    }
    if state.is_pop3(&account_id).map_err(err)? {
        let (raw, date) = pop3_raw(&state, &account_id, uid, true)
            .await
            .map_err(err)?;
        let view = pop3::parse_message(&raw, date).map_err(err)?;
        state.record_sender(&account_id, "INBOX", uid, &view.from.name, &view.from.addr);
        return Ok(view);
    }
    let storage = state.receive_namespace(&account_id).map_err(err)?;
    let cache_ticket = body_write_ticket(
        state.body_store().as_ref(),
        &storage,
        body_store::CacheOrigin::Interactive,
    );
    // 原文在读信连接上只读不标（PEEK）；已读标记现在就在命令连接上排队，
    // 之后用户点「标为未读」一定排在它后面，不会被还在下载的这封邮件改回已读。
    // 标记放到后台任务里，不用等它（它可能排在一批摘要后面）。
    {
        let (app, account_id, folder) = (app.clone(), account_id.clone(), folder.clone());
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            if let Err(e) =
                store_flag_low(&state, &account_id, folder, &[uid], "\\Seen", true).await
            {
                eprintln!("标记已读失败：{e:#}");
            }
        });
    }
    // 原文已经缓存在本地（看过或后台预热过）而且这次会话里确认过 UIDVALIDITY：
    // 直接读缓存出邮件，不再等读信连接的 SELECT/重连。校验放到后台，文件夹
    // 真的重建过时把这一代的旧缓存丢掉，下次打开自然重新下载。
    if let Some(validity) = state.known_body_validity(&account_id, &folder) {
        let cache = state.bodies.clone();
        let key = (storage.clone(), folder.clone(), validity, uid);
        if let Some((raw, date)) = CACHE_WRITE_TICKET
            .scope(cache_ticket.clone(), cached_body(&cache, &key))
            .await
        {
            let view = parse_or_cached_view_async(cache.clone(), key, raw, date, validity)
                .await
                .map_err(err)?;
            // 请求已读回执的邮件先不查服务器的 $MDNSent（那要再连一次）；用户
            // 点了「发送回执」也会再确认一次，不会因为缓存路径重复发送。
            state.record_sender(&account_id, &folder, uid, &view.from.name, &view.from.addr);
            let (app, account_id, folder, evict_storage) = (
                app.clone(),
                account_id.clone(),
                folder.clone(),
                storage.clone(),
            );
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                if state.lanes.reader_busy(&account_id) {
                    return;
                }
                let f = folder.clone();
                let current = state
                    .with_cmd_low(&account_id, |c, _| {
                        Box::pin(async move { c.ensure_selected(&f).await })
                    })
                    .await;
                let Ok(current) = current else { return };
                state.remember_body_validity(&account_id, &folder, current);
                if current != validity {
                    eprintln!("文件夹 {folder} 的 UIDVALIDITY 变了，清掉旧的本地原文缓存");
                    state.bodies.lock().unwrap().retain(|((a, f, v, _), _)| {
                        !(a == &evict_storage && f == &folder && *v == validity)
                    });
                    if let Some(disk) = state.body_store() {
                        tokio::task::spawn_blocking(move || {
                            disk.remove(&evict_storage, &folder, None)
                        });
                    }
                }
            });
            return Ok(view);
        }
    }
    let open = Opening {
        turn: state.turns.next(&account_id),
        app: app.clone(),
        expected_validity: None,
        download_full: true,
        cache_ticket,
    };
    let text_first = !state.no_text_first.lock().unwrap().contains(&account_id);
    let mut read = open_raw(&state, &account_id, &folder, uid, &open, text_first).await;
    // 先出文字只是锦上添花：失败了这次照常整封下载
    if let Err(e) = &read
        && e.downcast_ref::<TextFirstFailed>().is_some()
    {
        // 网络问题只是这一次没成，下次照样先出文字；服务器不支持、回包解析不了才不再试
        if !download_protocol::connection_problem(e) {
            eprintln!("账号 {account_id} 不再先出文字：{e:#}");
            state
                .no_text_first
                .lock()
                .unwrap()
                .insert(account_id.clone());
        }
        read = open_raw(&state, &account_id, &folder, uid, &open, false).await;
    }
    let OpenedBody::Complete(raw, date, validity) = read.map_err(err)? else {
        return Err("未返回完整邮件，请重试下载".into());
    };
    state.remember_body_validity(&account_id, &folder, validity);
    let view_key = (storage, folder.clone(), validity, uid);
    let mut view = parse_or_cached_view_async(state.bodies.clone(), view_key, raw, date, validity)
        .await
        .map_err(err)?;
    state.record_sender(&account_id, &folder, uid, &view.from.name, &view.from.addr);
    // 请求了已读回执的邮件：看看是不是已经回过（别的客户端也会打 $MDNSent 标记）
    if view.receipt_to.is_some() {
        let f = folder.clone();
        view.receipt_handled = state
            .with_reader(&account_id, |c, _| {
                Box::pin(async move {
                    c.select(&f).await?;
                    imap::has_keyword(&mut c.s, uid, imap::MDN_SENT).await
                })
            })
            .await
            .unwrap_or(false);
    }
    Ok(view)
}

// ---------------------------------------------------------------------------
// 定时发送
// ---------------------------------------------------------------------------

const MINUTE_MS: i64 = 60 * 1000;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn check_send_at(send_at: i64) -> Result<()> {
    let now = now_ms();
    if send_at < now + MINUTE_MS {
        bail!("定时发送的时间至少要在一分钟之后");
    }
    if send_at > now + 366 * 24 * 60 * MINUTE_MS {
        bail!("最多只能定在一年以内");
    }
    Ok(())
}

fn outbox_changed(app: &AppHandle, account_id: &str, id: u32, kind: &str, detail: &str) {
    let _ = app.emit(
        "outbox",
        serde_json::json!({ "accountId": account_id, "id": id, "state": kind, "detail": detail }),
    );
}

/// 定时发送：现在就把邮件组好存进「定时发送」，到点由后台发出。
#[tauri::command]
async fn schedule_mail(
    app: AppHandle,
    state: State<'_, AppState>,
    draft: smtp::Draft,
    draft_refs: Option<Vec<drafts::DraftRef>>,
    send_at: i64,
    compose_session_id: Option<String>,
    compose_revision: Option<u64>,
) -> CmdResult<outbox::Item> {
    check_send_at(send_at).map_err(err)?;
    let _publishing = state.compose_publish_gate.lock().await;
    if let Some(session) = compose_session_id.as_deref() {
        if state
            .sending()
            .map_err(err)?
            .owns_compose_session(session)
            .map_err(err)?
        {
            return Err("这份草稿已加入发送队列，请检查发送记录".into());
        }
        if let Some(item) = state
            .outbox
            .existing_compose_session(session, compose_revision.unwrap_or(0), &draft.account_id)
            .map_err(err)?
        {
            return Ok(item);
        }
    }
    let _account_access = state.account_gate(&draft.account_id).read_owned().await;
    let (acct, _) = state.account(&draft.account_id).map_err(err)?;
    let quote = quote_raw(&state, &draft).await?;
    let attachments = resolve_attachments(&state, &draft.attachments)
        .await
        .map_err(err)?;
    let composed = smtp::compose_send_and_draft_raw(
        &acct,
        &draft,
        quote.as_deref().map(Vec::as_slice),
        attachments,
    )
    .map_err(err)?;
    let to = [&draft.to, &draft.cc]
        .into_iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let item = outbox::Item {
        account_id: draft.account_id.clone(),
        send_at,
        compose_session_id,
        compose_revision,
        subject: draft.subject.clone(),
        to,
        recipients: composed.recipients.clone(),
        message_id: composed.message_id.clone(),
        ..Default::default()
    };
    let item = state
        .outbox
        .add(item, &composed.send_raw, composed.draft_raw())
        .map_err(err)?;
    let tokens: Vec<String> = draft
        .attachments
        .iter()
        .filter_map(|a| match a {
            smtp::AttachmentRef::File { token } => Some(token.clone()),
            smtp::AttachmentRef::Message { .. } => None,
        })
        .collect();
    state.attachments.forget(&tokens);
    // 邮件已经在「定时发送」里了，对应的草稿删掉
    let draft_refs = draft_refs.unwrap_or_default();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<AppState>();
        for draft in draft_refs {
            if let Err(e) = remove_draft(&state, &draft).await {
                eprintln!("已定时发送，但删除草稿失败：{e:#}");
            }
        }
    });
    state.outbox_wake.notify_one();
    outbox_changed(&app, &item.account_id, item.id, "scheduled", "");
    Ok(item)
}

#[tauri::command]
async fn outbox_list(app: AppHandle, account_id: Option<String>) -> CmdResult<Vec<outbox::Item>> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        Ok(pending_outbox(&state, account_id.as_deref()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 还没发出的定时邮件（发出但本地副本没删掉的不算）。
fn pending_outbox(state: &AppState, account_id: Option<&str>) -> Vec<outbox::Item> {
    let sent = state.outbox_sent.lock().unwrap().clone();
    state
        .outbox
        .list(account_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !sent.contains(&(i.account_id.clone(), i.id)))
        .collect()
}

#[tauri::command]
async fn outbox_send_now(app: AppHandle, account_id: String, id: u32) -> CmdResult<()> {
    send_scheduled(&app, &account_id, id, true)
        .await
        .map_err(err)
}

#[tauri::command]
async fn outbox_reschedule(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    id: u32,
    send_at: i64,
) -> CmdResult<outbox::Item> {
    check_send_at(send_at).map_err(err)?;
    let _sending = state.outbox_send.lock().await;
    let previous = state.outbox.get(&account_id, id).map_err(err)?;
    let store = state.send_records.as_ref().map_err(Clone::clone)?;
    sending::ensure_reschedulable(store, &previous).map_err(err)?;
    let item = state
        .outbox
        .modify(&account_id, id, |i| {
            i.send_at = send_at;
            i.attempts = 0;
            i.tries = 0;
            i.next_try = 0;
            i.last_error = None;
        })
        .map_err(err)?;
    state.outbox_wake.notify_one();
    outbox_changed(&app, &account_id, id, "scheduled", "");
    Ok(item)
}

/// 取消定时：邮件转成本地草稿，返回草稿编号。
#[tauri::command]
async fn outbox_cancel(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    id: u32,
) -> CmdResult<drafts::DraftRef> {
    // 正在发送时等它结束，免得一边发出一边又转成草稿
    let _sending = state.outbox_send.lock().await;
    let raw = state.outbox.draft_raw(&account_id, id).map_err(err)?;
    let draft = store_draft(&state, &account_id, raw).await.map_err(err)?;
    state.outbox.remove(&account_id, id).map_err(err)?;
    outbox_changed(&app, &account_id, id, "cancelled", "");
    Ok(draft)
}

/// 把一份草稿原文存起来：先存服务器的草稿箱，存不了（POP3、离线）再存本地草稿。
async fn store_draft(state: &AppState, account_id: &str, raw: Vec<u8>) -> Result<drafts::DraftRef> {
    let _account_access = state.account_gate(account_id).read_owned().await;
    let receive_epoch = state
        .store
        .lock()
        .unwrap()
        .get(account_id)
        .ok_or_else(|| anyhow!("账号不存在"))?
        .receive_epoch;
    let message_id = imap::parse_message(&raw, 0)
        .ok()
        .and_then(|v| v.message_id)
        .map(|id| format!("<{}>", id.trim_matches(['<', '>'])))
        .unwrap_or_default();
    let server_folder = if state.is_pop3(account_id)? {
        None
    } else {
        state
            .folder_by_role(account_id, "drafts")
            .await
            .ok()
            .flatten()
    };
    let raw = Arc::new(raw);
    if let Some(folder) = server_folder {
        let (r, f, m, a) = (
            raw.clone(),
            folder,
            message_id.clone(),
            account_id.to_string(),
        );
        let saved = state
            .with_cmd(account_id, |c, acct| {
                Box::pin(async move {
                    c.clear_selected();
                    let saved =
                        drafts::save_on_server(&mut c.s, &a, acct.receive_epoch, &f, &r, &m, None)
                            .await?;
                    if let Some(v) = saved.uid_validity.filter(|&v| v > 0) {
                        c.set_selected(f, v);
                    }
                    Ok(saved)
                })
            })
            .await;
        match saved {
            Ok(r) => return Ok(r),
            Err(e) => eprintln!("草稿未能存到服务器，改存本地：{e:#}"),
        }
    }
    let uid = state.local_drafts.save(account_id, &raw, None)?;
    Ok(drafts::DraftRef {
        account_id: account_id.to_string(),
        receive_epoch,
        folder: drafts::LOCAL_DRAFTS.into(),
        uid: Some(uid),
        uid_validity: None,
        message_id,
        superseded: Vec::new(),
    })
}

/// 发出一封定时邮件；提交后失败或结果未知时暂停，交由发送记录处理。
/// `force`（立即发送）不管计划时间；后台发送时要再确认一遍还到点了（可能刚改了时间）。
async fn send_scheduled(app: &AppHandle, account_id: &str, id: u32, force: bool) -> Result<()> {
    sending::send_scheduled(app, account_id, id, force).await
}

/// 后台：每 15 秒（或被叫醒时）发出到点的定时邮件。启动时补发关闭期间到点的。
async fn outbox_worker(app: AppHandle) {
    {
        let state = app.state::<AppState>();
        if let Ok(store) = state.send_records.as_ref() {
            let accounts = state.store.lock().unwrap().accounts.clone();
            match sending::recover_outbox(store, &state.outbox, &accounts) {
                Ok(accepted) => state.extend_outbox_sent(accepted),
                Err(e) => eprintln!("恢复定时发送记录失败：{e:#}"),
            }
        }
    }
    match app.state::<AppState>().outbox.recover_interrupted() {
        Ok(0) => {}
        Ok(n) => eprintln!("{n} 封定时邮件上次发送时被中断，等待用户确认"),
        Err(e) => eprintln!("检查定时邮件失败：{e:#}"),
    }
    let mut sys_wake = app.state::<AppState>().wake.subscribe();
    loop {
        let due = app
            .state::<AppState>()
            .outbox
            .due(now_ms())
            .unwrap_or_default();
        for item in due {
            let _ = send_scheduled(&app, &item.account_id, item.id, false).await;
        }
        let state = app.state::<AppState>();
        match state.outbox.next_wake_duration(now_ms()) {
            Some(wait) => {
                let bounded = if wait.is_zero() {
                    Duration::from_secs(5)
                } else {
                    wait.max(Duration::from_millis(100))
                };
                tokio::select! {
                    _ = tokio::time::sleep(bounded) => {}
                    _ = state.outbox_wake.notified() => {}
                    _ = sys_wake.recv() => {
                        let _ = state.outbox.reset_transient_backoff(None, now_ms());
                    }
                }
            }
            None => {
                tokio::select! {
                    _ = state.outbox_wake.notified() => {}
                    _ = sys_wake.recv() => {
                        let _ = state.outbox.reset_transient_backoff(None, now_ms());
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 已读回执
// ---------------------------------------------------------------------------

/// 用户点了「发送回执」：按 RFC 8098 发一封已读回执给对方。从不自动发送。
#[tauri::command]
async fn send_receipt(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    receive_epoch: Option<u64>,
    uid_validity: Option<u32>,
) -> CmdResult<()> {
    let _gate = state.account_gate(&account_id).read_owned().await;
    let epoch = receive_epoch.ok_or("邮件身份尚未确认，请重新打开邮件")?;
    let source = mail_ref::MessageRef {
        account_id: account_id.clone(),
        receive_epoch: epoch,
        folder: folder.clone(),
        uid_validity: uid_validity.unwrap_or(0),
        uid,
    };
    let (acct, secrets) = state.account(&account_id).map_err(err)?;
    if acct.receive_epoch != epoch {
        return Err("账户收信服务器已变化，请重新打开邮件".into());
    }
    let view = if state.is_pop3(&account_id).map_err(err)? {
        let (raw, date) = pop3_raw(&state, &account_id, uid, false)
            .await
            .map_err(err)?;
        pop3::parse_message(&raw, date).map_err(err)?
    } else {
        source.validate().map_err(err)?;
        let (raw, date, _) = fetch_raw(
            &state,
            &account_id,
            &folder,
            uid,
            true,
            Some(source.uid_validity),
        )
        .await
        .map_err(err)?;
        imap::parse_message(&raw, date).map_err(err)?
    };
    let (to, raw) = smtp::receipt(&acct, &view).map_err(err)?;
    smtp::send_raw_with_proxy(
        &acct,
        &secrets.password,
        secrets.proxy_password(),
        &[to],
        &raw,
    )
    .await
    .map_err(err)?;
    mark_receipt_handled(&state, &source).await;
    Ok(())
}

/// 用户选择不发回执：同样打上 $MDNSent，别的客户端也不会再问。
#[tauri::command]
async fn ignore_receipt(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    receive_epoch: Option<u64>,
    uid_validity: Option<u32>,
) -> CmdResult<()> {
    let _gate = state.account_gate(&account_id).read_owned().await;
    let epoch = receive_epoch.ok_or("邮件身份尚未确认，请重新打开邮件")?;
    let source = mail_ref::MessageRef {
        account_id: account_id.clone(),
        receive_epoch: epoch,
        folder: folder.clone(),
        uid_validity: uid_validity.unwrap_or(0),
        uid,
    };
    mark_receipt_handled(&state, &source).await;
    Ok(())
}

/// 尽力给邮件打上 $MDNSent；服务器不允许自定义标记时界面自己记住。
async fn mark_receipt_handled(state: &AppState, source: &mail_ref::MessageRef) {
    let account_id = &source.account_id;
    let folder = &source.folder;
    let uid = source.uid;
    if folder == drafts::LOCAL_DRAFTS || state.is_pop3(account_id).unwrap_or(true) {
        return;
    }
    let folder = folder.to_string();
    let source = source.clone();
    let marked = state
        .with_cmd(account_id, |c, acct| {
            Box::pin(async move {
                let mut validity = c.ensure_selected(&folder).await?;
                if validity != source.uid_validity {
                    validity = c.force_select(&folder).await?;
                }
                source.validate_current(acct.receive_epoch, validity)?;
                imap::add_keyword(&mut c.s, uid, imap::MDN_SENT).await
            })
        })
        .await;
    if let Err(e) = marked {
        eprintln!("没能给邮件打上 $MDNSent 标记：{e:#}");
    }
}

/// 下载整封邮件原文为 .eml，保留附件和邮件头且不更改未读状态。
#[tauri::command]
async fn save_message(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
) -> CmdResult<String> {
    let raw = raw_at(&state, &account_id, &folder, uid, None)
        .await
        .map_err(err)?;
    let dir = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|dir| dir.join("Downloads")))
        .ok_or("找不到下载文件夹")?;
    let path = export::save_eml(&dir, &raw, uid).map_err(err)?;
    if let Err(error) = app.opener().reveal_item_in_dir(&path) {
        eprintln!(
            "邮件已保存到 {}，但无法在访达中显示：{error}",
            path.display()
        );
    }
    Ok(path.display().to_string())
}

#[tauri::command]
async fn set_flag(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uids: Vec<u32>,
    flag: String,
    value: bool,
) -> CmdResult<()> {
    // 本地草稿没有服务器状态；它的编号也可能和 POP3 邮件的编号相同，不能落到下面的分支。
    if folder == drafts::LOCAL_DRAFTS || folder == outbox::OUTBOX {
        return Ok(());
    }
    if state.is_pop3(&account_id).map_err(err)? {
        if flag != "seen" {
            return Err("POP3 不支持星标".into());
        }
        // POP3 没有服务器端已读状态，只记在本地，供未读数和列表使用。
        state.pop3_mailbox(&account_id).set_read(&uids, value).await;
        return Ok(());
    }
    let flag = match flag.as_str() {
        "seen" => "\\Seen",
        "flagged" => "\\Flagged",
        _ => return Err("未知标记".into()),
    };
    store_flag(&state, &account_id, folder, &uids, flag, value)
        .await
        .map_err(err)
}

/// 在命令连接上改标记。同一账号的标记操作按请求先后执行。
async fn store_flag(
    state: &AppState,
    account_id: &str,
    folder: String,
    uids: &[u32],
    flag: &'static str,
    value: bool,
) -> Result<()> {
    store_flag_inner(state, account_id, folder, uids, flag, value, false).await
}

async fn store_flag_low(
    state: &AppState,
    account_id: &str,
    folder: String,
    uids: &[u32],
    flag: &'static str,
    value: bool,
) -> Result<()> {
    store_flag_inner(state, account_id, folder, uids, flag, value, true).await
}

async fn store_flag_inner(
    state: &AppState,
    account_id: &str,
    folder: String,
    uids: &[u32],
    flag: &'static str,
    value: bool,
    low_priority: bool,
) -> Result<()> {
    let path = folder.clone();
    let set = imap::uid_set(uids);
    if low_priority {
        state
            .with_cmd_low(account_id, |c, _| {
                Box::pin(async move {
                    c.ensure_selected(&path).await?;
                    let op = format!("{}FLAGS.SILENT ({flag})", if value { "+" } else { "-" });
                    timeout(
                        OP_TIMEOUT,
                        download_protocol::checked_command(
                            &mut c.s,
                            &format!("UID STORE {set} {op}"),
                        ),
                    )
                    .await??;
                    Ok(())
                })
            })
            .await?;
    } else {
        state
            .with_cmd(account_id, |c, _| {
                Box::pin(async move {
                    c.ensure_selected(&path).await?;
                    let op = format!("{}FLAGS.SILENT ({flag})", if value { "+" } else { "-" });
                    timeout(
                        OP_TIMEOUT,
                        download_protocol::checked_command(
                            &mut c.s,
                            &format!("UID STORE {set} {op}"),
                        ),
                    )
                    .await??;
                    Ok(())
                })
            })
            .await?;
    }
    // 列表和搜索结果直接读本地索引，标记变了要马上写回去
    state.index_set_flags(
        account_id,
        &folder,
        uids,
        (flag == "\\Seen").then_some(value),
        (flag == "\\Flagged").then_some(value),
    );
    Ok(())
}

fn resolve_move_target(
    folders: &[Folder],
    source: &str,
    role: &str,
    explicit: Option<&str>,
) -> Result<Option<String>> {
    if let Some(path) = explicit {
        let target = folders
            .iter()
            .find(|f| imap::mailbox_eq(&f.path, path))
            .ok_or_else(|| anyhow!("目标文件夹不存在或不可选择，请刷新文件夹列表"))?;
        if imap::mailbox_eq(&target.path, source) {
            bail!("邮件已经在这个文件夹中");
        }
        return Ok(Some(target.path.clone()));
    }
    let target = folders
        .iter()
        .find(|f| f.role == role)
        .or_else(|| {
            if role == "archive" {
                folders.iter().find(|f| f.role == "all")
            } else {
                None
            }
        })
        .ok_or_else(|| {
            anyhow!(match role {
                "archive" => "这个邮箱没有归档文件夹",
                "junk" => "这个邮箱没有垃圾邮件文件夹",
                "trash" => "这个邮箱没有可用的已删除文件夹，请在邮箱网页版设置后重试",
                _ => "找不到目标文件夹",
            })
        })?;
    if imap::mailbox_eq(&target.path, source) {
        if role == "trash" && target.role == "trash" {
            return Ok(None);
        }
        bail!("邮件已经在这个文件夹中");
    }
    Ok(Some(target.path.clone()))
}

fn remove_moved_inbox(live: &mut Live, uids: &[u32]) {
    let removed_unread = live
        .inbox
        .iter()
        .filter(|m| uids.contains(&m.uid) && !m.seen)
        .count();
    live.inbox.retain(|m| !uids.contains(&m.uid));
    live.unread = live.unread.saturating_sub(removed_unread);
}

/// 移动到某类文件夹或明确指定的可选文件夹；仅在已确认的已删除文件夹中允许彻底删除。
#[tauri::command]
async fn move_messages(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    folder: String,
    uids: Vec<u32>,
    role: String,
    target: Option<String>,
) -> CmdResult<()> {
    if uids.is_empty() || uids.contains(&0) {
        return Err("请选择有效的邮件".into());
    }
    if folder == drafts::LOCAL_DRAFTS {
        return Err("本地草稿只能继续编辑或删除".into());
    }
    if folder == outbox::OUTBOX {
        return Err("定时发送的邮件请用「取消定时」或「立即发送」".into());
    }
    if state.is_pop3(&account_id).map_err(err)? {
        return Err("POP3 只有收件箱，不支持移动或删除邮件".into());
    }
    // 优先使用已缓存的文件夹列表解析目标，减少每次移动多一次 LIST 往返；缓存缺失或未找到目标时再刷新。
    let cached_folders = state.folders.lock().unwrap().get(&account_id).cloned();
    let (target, used_cache) = match cached_folders
        .as_deref()
        .and_then(|f| resolve_move_target(f, &folder, &role, target.as_deref()).ok())
    {
        Some(resolved) => (resolved, true),
        None => {
            let folders = state
                .with_cmd(&account_id, |c, _| {
                    Box::pin(async move { imap::list_folders(&mut c.s).await })
                })
                .await
                .map_err(err)?;
            state.set_cached_folders(&account_id, folders.clone());
            (
                resolve_move_target(&folders, &folder, &role, target.as_deref()).map_err(err)?,
                false,
            )
        }
    };
    let source = folder.clone();
    let destination = target.clone();
    let set = imap::uid_set(&uids);
    let move_result = state
        .with_cmd(&account_id, |c, _| {
            Box::pin(async move {
                c.select(&source).await?;
                imap::move_uids(&mut c.s, &set, destination.as_deref()).await
            })
        })
        .await;
    if let Err(e) = move_result {
        if used_cache {
            state.clear_cached_folders(&account_id);
        }
        return Err(err(e));
    }
    // 本地索引里的列表立即去掉移走的邮件（目标文件夹不一定已经建过索引）
    state.index_remove(&account_id, &folder, &uids);

    let storage = state.receive_namespace(&account_id).map_err(err)?;
    let disk = {
        let mut bodies = state.bodies.lock().unwrap();
        bodies.retain(|((account, path, _, uid), _)| {
            account != &storage
                || !((imap::mailbox_eq(path, &folder) && uids.contains(uid))
                    || target.as_deref().is_some_and(|t| imap::mailbox_eq(path, t)))
        });
        bodies.disk.clone()
    };
    // 磁盘上按 UIDVALIDITY+UID 存，目标文件夹里原有的不会被新邮件冒用，只删移走的
    if let Some(disk) = disk {
        disk.remove(&storage, &folder, Some(&uids));
    }
    let source_inbox = folder.eq_ignore_ascii_case("INBOX");
    let target_inbox = target
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case("INBOX"));
    if source_inbox || target_inbox {
        {
            let mut live = state.live.lock().unwrap();
            let live = live.entry(account_id.clone()).or_default();
            if source_inbox {
                remove_moved_inbox(live, &uids);
            }
            if target_inbox {
                live.inbox.clear();
            }
        }
        // 移动已经成功；刷新出错不能让界面重试同一移动。
        refresh_live_inbox(&state, &account_id).await;
        if target_inbox {
            state.refresh_index_soon(&app, &account_id, "INBOX");
        }
    }
    Ok(())
}

/// 收件箱在命令连接上被改动后，重新读一遍首屏，供界面重新打开时使用。
async fn refresh_live_inbox(state: &AppState, account_id: &str) {
    {
        let refreshed = state
            .with_cmd(account_id, |c, acct| {
                Box::pin(async move {
                    let validity = c.force_select("INBOX").await?;
                    let uids = imap::page_uids(&mut c.s, None).await?;
                    let mut inbox = if uids.is_empty() {
                        Vec::new()
                    } else {
                        imap::fetch_summaries(&mut c.s, &imap::uid_set(&uids), &acct.id, "INBOX")
                            .await?
                    };
                    for m in &mut inbox {
                        m.receive_epoch = acct.receive_epoch;
                        m.uid_validity = validity;
                    }
                    let unread = imap::inbox_unseen_count(&mut c.s).await?;
                    Ok((inbox, unread, validity))
                })
            })
            .await;
        match refreshed {
            Ok((inbox, unread, validity)) => {
                // 首屏里可能有刚从别的文件夹移进来的邮件：一并写进本地索引，
                // 下次打开收件箱（列表读本地）就能看到
                state.index_upsert(account_id, "INBOX", validity, &inbox);
                let mut live = state.live.lock().unwrap();
                let live = live.entry(account_id.to_string()).or_default();
                live.inbox = inbox;
                live.unread = unread;
            }
            Err(error) => {
                eprintln!("移动成功后刷新收件箱失败：{error:#}");
                let _ = state.wake.send(());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 会话
// ---------------------------------------------------------------------------

/// 界面列表里已有的会话信息。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadHint {
    message_id: String,
    #[serde(default)]
    in_reply_to: String,
    #[serde(default)]
    references: Vec<String>,
}

/// 和这封邮件同一会话的所有邮件（当前文件夹、收件箱、已发送、归档），按时间从早到晚。
/// POP3 只有收件箱，返回空，由界面按已加载的列表分组。
#[tauri::command]
async fn thread_messages(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    hint: Option<ThreadHint>,
) -> CmdResult<Vec<Summary>> {
    let _gate = state.account_gate(&account_id).read_owned().await;
    if folder == drafts::LOCAL_DRAFTS
        || folder == outbox::OUTBOX
        || state.is_pop3(&account_id).map_err(err)?
        || state
            .no_thread_search
            .lock()
            .unwrap()
            .get(&account_id)
            .is_some_and(|at| at.elapsed() < Duration::from_secs(3600))
    {
        return Ok(Vec::new());
    }
    let known = state.folders(&account_id).await.map_err(err)?;
    let mut folders = vec![folder.clone(), "INBOX".to_string()];
    for role in ["sent", "archive"] {
        if let Some(f) = known.iter().find(|f| f.role == role) {
            folders.push(f.path.clone());
        }
    }
    let mut unique: Vec<String> = Vec::new();
    for f in folders {
        if !unique.iter().any(|u| imap::mailbox_eq(u, &f)) {
            unique.push(f);
        }
    }
    let hint = hint.filter(|h| !h.message_id.is_empty());
    let index = state.search_index().map_err(err)?.clone();
    let (mails, refused) = state
        .with_cmd_low(&account_id, |c, acct| {
            Box::pin(async move {
                // 界面已经有这封的会话信息时不用再读一遍
                let open = match hint {
                    Some(h) => Summary {
                        account_id: acct.id.clone(),
                        folder: folder.clone(),
                        uid,
                        message_id: h.message_id,
                        in_reply_to: h.in_reply_to,
                        references: h.references,
                        ..Default::default()
                    },
                    None => {
                        c.ensure_selected(&folder).await?;
                        imap::fetch_summaries(&mut c.s, &uid.to_string(), &acct.id, &folder)
                            .await?
                            .into_iter()
                            .find(|m| m.uid == uid)
                            .ok_or_else(|| anyhow!("邮件已不存在，请刷新后再试"))?
                    }
                };
                // collect 会 EXAMINE 别的文件夹
                c.clear_selected();
                let found = threads::collect_indexed(
                    &mut c.s,
                    &acct.id,
                    &unique,
                    &open,
                    acct.receive_epoch,
                    &index,
                )
                .await?;
                Ok((found.mails, found.search_refused))
            })
        })
        .await
        .map_err(err)?;
    if refused {
        // 也可能只是服务器一时忙；一小时后再试
        state
            .no_thread_search
            .lock()
            .unwrap()
            .insert(account_id, Instant::now());
    }
    Ok(mails)
}

// ---------------------------------------------------------------------------
// 邮件模板
// ---------------------------------------------------------------------------

#[tauri::command]
fn templates_list(state: State<'_, AppState>) -> CmdResult<Vec<templates::Template>> {
    state.db().map_err(err)?.load_templates().map_err(err)
}

/// 保存整套模板，返回规范化后的结果。
#[tauri::command]
fn templates_save(
    state: State<'_, AppState>,
    templates: Vec<templates::Template>,
) -> CmdResult<Vec<templates::Template>> {
    let list = templates::validated(templates).map_err(err)?;
    state
        .db()
        .map_err(err)?
        .save_templates(&list)
        .map_err(err)?;
    Ok(list)
}

// ---------------------------------------------------------------------------
// 收信规则
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_rules(state: State<'_, AppState>) -> Vec<rules::Rule> {
    state.rules.lock().unwrap().clone()
}

#[tauri::command]
fn save_rules(state: State<'_, AppState>, rules: Vec<rules::Rule>) -> CmdResult<Vec<rules::Rule>> {
    let rules = rules::validated(rules).map_err(err)?;
    let known: Vec<String> = state
        .store
        .lock()
        .unwrap()
        .accounts
        .iter()
        .map(|a| a.id.clone())
        .collect();
    if let Some(r) = rules.iter().find(|r| !known.contains(&r.account_id)) {
        return Err(format!("「{}」对应的邮箱账号已不存在", r.name));
    }
    if let Some(r) = rules
        .iter()
        .find(|r| state.is_pop3(&r.account_id).unwrap_or(false))
    {
        return Err(format!(
            "「{}」：POP3 账号只有收件箱，不支持收信规则",
            r.name
        ));
    }
    {
        let stored = state.rules.lock().unwrap().clone();
        let folders = state.folders.lock().unwrap();
        for r in rules::targets_to_check(&stored, &rules) {
            rules::check_target(r, folders.get(&r.account_id).map(Vec::as_slice)).map_err(err)?;
        }
    }
    state.db().map_err(err)?.save_rules(&rules).map_err(err)?;
    *state.rules.lock().unwrap() = rules.clone();
    Ok(rules)
}

/// 「立即执行」最多处理收件箱最近这么多封邮件。
const RUN_RULES_LIMIT: usize = 500;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RulesRun {
    /// 命中规则的邮件数
    matched: usize,
    moved: usize,
    errors: Vec<String>,
}

/// 对收件箱最近的邮件立即执行一遍收信规则。
#[tauri::command]
async fn run_rules(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
) -> CmdResult<RulesRun> {
    let _gate = state.account_gate(&account_id).read_owned().await;
    if state.is_pop3(&account_id).map_err(err)? {
        return Err("POP3 账号只有收件箱，不支持收信规则".into());
    }
    let rules = state.rules.lock().unwrap().clone();
    if !rules
        .iter()
        .any(|r| r.enabled && r.account_id == account_id)
    {
        return Err("这个账号还没有启用的规则".into());
    }
    let report = state
        .with_cmd(&account_id, |c, acct| {
            Box::pin(async move {
                let validity = c.force_select("INBOX").await?;
                let found = timeout(
                    OP_TIMEOUT * 2,
                    download_protocol::checked_command(&mut c.s, "UID SEARCH UNDELETED"),
                )
                .await
                .context("读取收件箱超时")??;
                let mut uids: Vec<u32> = found
                    .into_iter()
                    .flat_map(|r| match r {
                        download_protocol::ArchiveData::Uids(uids) => uids,
                        _ => Vec::new(),
                    })
                    .collect();
                uids.sort_unstable();
                let uids = uids.split_off(uids.len().saturating_sub(RUN_RULES_LIMIT));
                let mut mails = Vec::new();
                for chunk in uids.chunks(imap::PAGE) {
                    mails.extend(
                        imap::fetch_summaries(&mut c.s, &imap::uid_set(chunk), &acct.id, "INBOX")
                            .await?,
                    );
                }
                for mail in &mut mails {
                    mail.receive_epoch = acct.receive_epoch;
                    mail.uid_validity = validity;
                }
                let batches = rules::batches(&rules, &mails);
                let matched = batches.iter().map(|(_, uids)| uids.len()).sum();
                // Manual rules share the new-mail handoff, but admission still
                // excludes historical UIDs at or below the download boundary.
                auto_download::preserve_rule_mail(
                    &app,
                    acct,
                    &mut c.s,
                    validity,
                    &rules::moving_uids(&batches),
                )
                .await?;
                // Publish each confirmed move before a later batch can disconnect.
                // A cache refresh failure must never retry a successful server MOVE.
                let done = rules::execute_with_progress(&mut c.s, &batches, |actions, applied| {
                    if applied.moved.is_empty() {
                        return;
                    }
                    let state = app.state::<AppState>();
                    let moved: Vec<_> = mails
                        .iter()
                        .filter(|mail| applied.moved.contains(&mail.uid))
                        .cloned()
                        .collect();
                    state.rule_memory(&acct.id, |memory| memory.moved(&moved));
                    if let Err(error) = state.remove_rule_moves(acct, validity, &applied.moved) {
                        eprintln!("收信规则移动后清理本地索引失败：{error:#}");
                    }
                    if let Some(folder) = &actions.move_to {
                        if let Err(error) = state.folder_changed(&app, acct, folder) {
                            eprintln!("收信规则移动后刷新目标文件夹失败：{error:#}");
                            // Explicit UI refresh bypasses a stale complete cache
                            // even when invalidating that cache could not be saved.
                            sync::emit(
                                &app,
                                Event::FolderChanged {
                                    account_id: &acct.id,
                                    folder,
                                },
                            );
                        }
                    }
                })
                .await?;
                let moved: Vec<Summary> = mails
                    .into_iter()
                    .filter(|m| done.moved.contains(&m.uid))
                    .collect();
                Ok((
                    RulesRun {
                        matched,
                        moved: done.moved.len(),
                        errors: done.errors,
                    },
                    moved,
                    done.read,
                    done.flagged,
                ))
            })
        })
        .await
        .map_err(err)?;
    let (report, moved, read, flagged) = report;
    // Confirmed moves were already removed in their original mailbox generation.
    // Successful flag changes still need to be written back to the local index.
    state.index_set_flags(&account_id, "INBOX", &read, Some(true), None);
    state.index_set_flags(&account_id, "INBOX", &flagged, None, Some(true));
    if report.matched > 0 {
        let moved_uids: Vec<u32> = moved.iter().map(|m| m.uid).collect();
        if !moved_uids.is_empty()
            && let Ok(storage) = state.receive_namespace(&account_id)
        {
            let moved_set: std::collections::HashSet<u32> = moved_uids.iter().copied().collect();
            let disk = {
                let mut bodies = state.bodies.lock().unwrap();
                bodies.retain(|((account, folder, _, uid), _)| {
                    !(account == &storage
                        && imap::mailbox_eq(folder, "INBOX")
                        && moved_set.contains(uid))
                });
                bodies.disk.clone()
            };
            if let Some(disk) = disk {
                disk.remove(&storage, "INBOX", Some(&moved_uids));
            }
        }
        refresh_live_inbox(&state, &account_id).await;
    }
    Ok(report)
}

fn unique_path(dir: PathBuf, name: &str) -> PathBuf {
    let clean: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '\0') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = if clean.trim().is_empty() {
        "附件".to_string()
    } else {
        clean
    };
    let p = dir.join(&clean);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    (2..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .unwrap()
}

/// 附件缓存文件名：去掉路径分隔符和控制字符，限制长度。
fn safe_file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '\0') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return "附件".to_string();
    }
    // APFS 单个文件名上限 255 字节，超长时保留扩展名截断（中文按 UTF-8 字节算）
    fit_bytes(clean, 200)
}

/// 按 UTF-8 字节数截断文件名，尽量保留扩展名。
fn fit_bytes(name: &str, limit: usize) -> String {
    if name.len() <= limit {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 16 => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    let budget = limit.saturating_sub(ext.len());
    let mut out = String::new();
    for c in stem.chars() {
        if out.len() + c.len_utf8() > budget {
            break;
        }
        out.push(c);
    }
    out.push_str(&ext);
    out
}

/// 用系统默认方式打开文件；没有默认程序时让 macOS 弹出「未设定用来打开文稿…」的
/// 选择应用对话框（和 Finder 里双击同一个链路）。
#[cfg(target_os = "macos")]
fn open_with_system(path: &std::path::Path) -> Result<(), String> {
    use std::ffi::c_void;
    type CFTypeRef = *const c_void;

    #[repr(C, packed(2))]
    struct LSLaunchURLSpec {
        app_url: CFTypeRef,
        item_urls: CFTypeRef,
        pass_thru_params: CFTypeRef,
        launch_flags: u32,
        async_ref_con: CFTypeRef,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: CFTypeRef,
            buffer: *const u8,
            buf_len: isize,
            is_directory: u8,
        ) -> CFTypeRef;
        fn CFArrayCreate(
            allocator: CFTypeRef,
            values: *const CFTypeRef,
            num_values: isize,
            callbacks: CFTypeRef,
        ) -> CFTypeRef;
        fn CFRelease(cf: CFTypeRef);
    }
    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSOpenFromURLSpec(spec: *const LSLaunchURLSpec, launched: *mut CFTypeRef) -> i32;
    }

    // kLSApplicationNotFoundErr：已经弹过「选择应用程序」对话框，不需要再报错
    const LS_APPLICATION_NOT_FOUND: i32 = -10814;
    const K_LS_LAUNCH_DEFAULTS: u32 = 0x0000_0001;
    const K_LS_LAUNCH_AND_DISPLAY_ERRORS: u32 = 0x0000_0040;

    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            0,
        );
        if url.is_null() {
            return Err("无法生成附件路径".into());
        }
        let items = CFArrayCreate(std::ptr::null(), &url, 1, std::ptr::null());
        if items.is_null() {
            CFRelease(url);
            return Err("无法生成打开请求".into());
        }
        let spec = LSLaunchURLSpec {
            app_url: std::ptr::null(),
            item_urls: items,
            pass_thru_params: std::ptr::null(),
            launch_flags: K_LS_LAUNCH_DEFAULTS | K_LS_LAUNCH_AND_DISPLAY_ERRORS,
            async_ref_con: std::ptr::null(),
        };
        let mut launched: CFTypeRef = std::ptr::null();
        let status = LSOpenFromURLSpec(&spec, &mut launched);
        if !launched.is_null() {
            CFRelease(launched);
        }
        CFRelease(items);
        CFRelease(url);
        if status == 0 || status == LS_APPLICATION_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("系统无法打开这个文件（错误码 {status}）"))
        }
    }
}

/// 把附件写进本地缓存并返回路径：同一封邮件的同一个附件反复打开时不再重复下载、不堆文件。
async fn attachment_path(
    state: &AppState,
    account_id: &str,
    folder: &str,
    uid: u32,
    index: usize,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: Option<bool>,
) -> Result<PathBuf> {
    let source = mail_ref::MessageRef {
        account_id: account_id.into(),
        receive_epoch: receive_epoch.unwrap_or(1),
        folder: folder.into(),
        uid_validity: uid_validity.unwrap_or(0),
        uid,
    };
    let storage = mail_ref::namespace(account_id, source.receive_epoch);
    let disk = state.body_store().context("邮件缓存不可用")?;
    let ticket = disk.begin_write(&storage, body_store::CacheOrigin::Interactive);
    let raw = CACHE_WRITE_TICKET
        .scope(
            Some(ticket.clone()),
            raw_at_context(
                state,
                account_id,
                folder,
                uid,
                uid_validity,
                receive_epoch,
                local_only == Some(true),
            ),
        )
        .await?;
    let root = state.store.lock().unwrap().dir().to_path_buf();
    let date = attachment_received_date(state, &source);
    // MIME 解析和写盘都不占异步线程
    tokio::task::spawn_blocking(move || -> Result<PathBuf> {
        let (name, data) = imap::attachment_bytes(&raw, index)?;
        disk.commit_with_ticket(&ticket, date, || {
            cache_attachments::save(&root, &source, date, index, &name, &data)
        })?
        .context("缓存已清理，请再次打开附件")
    })
    .await
    .map_err(|e| anyhow!("写入附件失败：{e}"))?
}

fn attachment_received_date(state: &AppState, source: &mail_ref::MessageRef) -> i64 {
    let storage = mail_ref::namespace(&source.account_id, source.receive_epoch);
    let key = (
        storage.clone(),
        source.folder.clone(),
        source.uid_validity,
        source.uid,
    );
    let bodies = state.bodies.lock().unwrap();
    bodies
        .peek(&key)
        .map(|(_, date)| date)
        .or_else(|| {
            bodies.disk.as_ref()?.received_date(
                &storage,
                &source.folder,
                source.uid_validity,
                source.uid,
            )
        })
        .unwrap_or(0)
}

/// 用系统默认程序打开附件（附件会先缓存到本地）。
#[tauri::command]
async fn open_attachment(
    _app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    index: usize,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: Option<bool>,
) -> CmdResult<String> {
    let path = attachment_path(
        &state,
        &account_id,
        &folder,
        uid,
        index,
        uid_validity,
        receive_epoch,
        local_only,
    )
    .await
    .map_err(err)?;
    // macOS 走 LaunchServices：没有默认程序时由系统弹「选择应用程序」对话框
    #[cfg(target_os = "macos")]
    {
        let open_path = path.clone();
        tokio::task::spawn_blocking(move || open_with_system(&open_path))
            .await
            .map_err(|e| format!("打开附件失败：{e}"))??;
    }
    #[cfg(not(target_os = "macos"))]
    _app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| format!("打开附件失败：{e}"))?;
    Ok(path.display().to_string())
}

/// 「打开方式」列表：系统推荐优先，没有推荐时给已安装的 App 兜底。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenWithChoices {
    path: String,
    recommended: Vec<OpenWithApp>,
    installed: Vec<OpenWithApp>,
}

#[tauri::command]
async fn attachment_open_with(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    index: usize,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: Option<bool>,
) -> CmdResult<OpenWithChoices> {
    let path = attachment_path(
        &state,
        &account_id,
        &folder,
        uid,
        index,
        uid_validity,
        receive_epoch,
        local_only,
    )
    .await
    .map_err(err)?;
    // LaunchServices 查询可能要几十到几百毫秒，别占异步线程
    let probe = path.clone();
    let recommended = tokio::task::spawn_blocking(move || recommended_apps(&probe))
        .await
        .unwrap_or_default();
    // 系统有推荐应用时不用扫 /Applications；没有推荐（例如 .lic）才用兜底列表，
    // 兜底列表第一次算完会缓存在内存里
    let installed = if recommended.is_empty() {
        installed_apps_cached(&state).await
    } else {
        Vec::new()
    };
    Ok(OpenWithChoices {
        recommended,
        installed,
        path: path.display().to_string(),
    })
}

/// 本机安装的 App 列表（「打开方式」兜底）：第一次扫描后缓存在内存里。
async fn installed_apps_cached(state: &AppState) -> Vec<OpenWithApp> {
    if let Some(apps) = state.installed_apps.lock().unwrap().clone() {
        return apps;
    }
    let apps = tokio::task::spawn_blocking(installed_apps)
        .await
        .unwrap_or_default();
    *state.installed_apps.lock().unwrap() = Some(apps.clone());
    apps
}

/// 用指定的应用打开附件。
#[tauri::command]
async fn open_attachment_with_app(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    index: usize,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: Option<bool>,
    app: String,
) -> CmdResult<()> {
    let path = attachment_path(
        &state,
        &account_id,
        &folder,
        uid,
        index,
        uid_validity,
        receive_epoch,
        local_only,
    )
    .await
    .map_err(err)?;
    let file = path.display().to_string();
    let app_path = PathBuf::from(&app);
    if !is_mac_app(&app_path) {
        return Err(format!("选择的不是 macOS 应用：{app}"));
    }
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let opened = std::process::Command::new("/usr/bin/open")
            .arg("-a")
            .arg(&app)
            .arg("--")
            .arg(&file)
            .output()
            .map_err(|e| format!("打开附件失败：{e}"))?;
        if !opened.status.success() {
            let detail = String::from_utf8_lossy(&opened.stderr).trim().to_string();
            return Err(format!("打开附件失败：{detail}"));
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("打开附件失败：{e}"))??;
    Ok(())
}

/// Ask Windows for its native app chooser, without scanning or executing arbitrary apps.
#[tauri::command]
async fn choose_attachment_app(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    index: usize,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: Option<bool>,
) -> CmdResult<()> {
    let path = attachment_path(
        &state,
        &account_id,
        &folder,
        uid,
        index,
        uid_validity,
        receive_epoch,
        local_only,
    )
    .await
    .map_err(err)?;
    tokio::task::spawn_blocking(move || open_with::choose_system_app(&path))
        .await
        .map_err(|e| format!("打开方式选择失败：{e}"))?
        .map_err(err)
}

/// 在文件管理器里显示附件（附件会先缓存到本地）。/// 在文件管理器里显示附件（附件会先缓存到本地）。
#[tauri::command]
async fn reveal_attachment(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    index: usize,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: Option<bool>,
) -> CmdResult<String> {
    let path = attachment_path(
        &state,
        &account_id,
        &folder,
        uid,
        index,
        uid_validity,
        receive_epoch,
        local_only,
    )
    .await
    .map_err(err)?;
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| format!("在文件管理器中显示失败：{e}"))?;
    Ok(path.display().to_string())
}

/// 把附件写进「下载」：同名同内容的文件已经存在时直接复用，不再生成 (2)、(3)… 副本。
fn save_attachment_file(dir: PathBuf, name: &str, data: &[u8]) -> Result<PathBuf> {
    let name = safe_file_name(name);
    let existing = dir.join(&name);
    if let Ok(meta) = std::fs::metadata(&existing) {
        if meta.len() == data.len() as u64 && std::fs::read(&existing).is_ok_and(|old| old == data)
        {
            return Ok(existing);
        }
    }
    let path = unique_path(dir, &name);
    std::fs::write(&path, data).with_context(|| format!("保存失败：{}", path.display()))?;
    Ok(path)
}

/// 附件保存到「下载」并在访达中显示
#[tauri::command]
async fn save_attachment(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    index: usize,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: Option<bool>,
) -> CmdResult<String> {
    let raw = raw_at_context(
        &state,
        &account_id,
        &folder,
        uid,
        uid_validity,
        receive_epoch,
        local_only == Some(true),
    )
    .await
    .map_err(err)?;
    let (name, data) = imap::attachment_bytes(&raw, index).map_err(err)?;
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .ok_or("找不到下载文件夹")?;
    let path = save_attachment_file(dir, &name, &data).map_err(err)?;
    let _ = app.opener().reveal_item_in_dir(&path);
    Ok(path.display().to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchedMailImage {
    pub data_url: String,
    pub mime: String,
}

const INLINE_IMAGE_MAX_BYTES: usize = 20 * 1024 * 1024;

fn resolve_account_proxy(
    state: &AppState,
    account_id: Option<&str>,
) -> Result<Option<(config::ProxyConfig, Option<String>)>, String> {
    let Some(id) = account_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let acct = {
        let store = state.store.lock().unwrap();
        store.get(id).cloned()
    };
    let Some(acct) = acct else {
        return Ok(None);
    };
    if !acct.proxy.enabled {
        return Ok(None);
    }
    let proxy_pass = state
        .secrets
        .lock()
        .unwrap()
        .get(id)
        .and_then(|s| s.proxy_password().map(str::to_string));
    if acct.proxy.has_password && proxy_pass.is_none() {
        return Err("无法读取该邮箱的代理密码，请在设置中重新保存代理配置".into());
    }
    Ok(Some((acct.proxy, proxy_pass)))
}

/// 经后端按账号独立代理与 SSRF 校验拉取远程邮件图片，返回 dataUrl 与真实 MIME。
#[tauri::command]
async fn fetch_mail_image(
    state: State<'_, AppState>,
    account_id: Option<String>,
    url: String,
) -> CmdResult<FetchedMailImage> {
    use base64::Engine;
    let proxy_pair = resolve_account_proxy(&state, account_id.as_deref())?;
    let proxy_ref = proxy_pair
        .as_ref()
        .map(|(cfg, pass)| (cfg, pass.as_deref()));
    let fetched = remote_image::fetch_image(&url, INLINE_IMAGE_MAX_BYTES, proxy_ref).await?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&fetched.bytes);
    Ok(FetchedMailImage {
        data_url: format!("data:{};base64,{encoded}", fetched.mime),
        mime: fetched.mime,
    })
}

/// 打开正文图片：通过 `private_fs` 落到应用私有缓存目录 `inline-images/`（0700/0600、按 SHA-256 去重），再用系统默认程序打开。
#[tauri::command]
async fn open_inline_image(
    #[allow(unused_variables)] app: AppHandle,
    state: State<'_, AppState>,
    src: String,
    account_id: Option<String>,
) -> CmdResult<()> {
    let proxy_pair = resolve_account_proxy(&state, account_id.as_deref())?;
    let proxy_ref = proxy_pair
        .as_ref()
        .map(|(cfg, pass)| (cfg, pass.as_deref()));
    let (bytes, _mime, ext) = resolve_inline_image_payload(&src, proxy_ref).await?;
    let store_root = state.store.lock().unwrap().dir().to_path_buf();
    let path =
        tokio::task::spawn_blocking(move || materialize_inline_image(&store_root, &ext, &bytes))
            .await
            .map_err(|e| format!("打开图片失败：{e}"))??;
    #[cfg(target_os = "macos")]
    {
        let open_path = path.clone();
        tokio::task::spawn_blocking(move || open_with_system(&open_path))
            .await
            .map_err(|e| format!("打开图片失败：{e}"))??;
    }
    #[cfg(not(target_os = "macos"))]
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| format!("打开图片失败：{e}"))?;
    Ok(())
}

/// 将阅读器中的 `data:image/...` 或 `http(s)://...` 图片保存到系统「下载」目录（自动处理同名冲突如 `image (1).png`）。
#[tauri::command]
async fn save_inline_image(
    state: State<'_, AppState>,
    src: String,
    account_id: Option<String>,
    suggested_name: Option<String>,
) -> CmdResult<String> {
    let proxy_pair = resolve_account_proxy(&state, account_id.as_deref())?;
    let proxy_ref = proxy_pair
        .as_ref()
        .map(|(cfg, pass)| (cfg, pass.as_deref()));
    let (bytes, mime, ext) = resolve_inline_image_payload(&src, proxy_ref).await?;
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .ok_or_else(|| "找不到系统下载文件夹".to_string())?;
    let src_owned = src.clone();
    let saved = tokio::task::spawn_blocking(move || {
        save_inline_image_to_dir(
            &dir,
            suggested_name.as_deref(),
            &src_owned,
            &mime,
            &ext,
            &bytes,
        )
    })
    .await
    .map_err(|e| format!("保存图片失败：{e}"))??;
    Ok(saved.display().to_string())
}

fn materialize_inline_image(
    store_root: &std::path::Path,
    ext: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    if bytes.is_empty() {
        return Err("图片内容为空".into());
    }
    if bytes.len() > INLINE_IMAGE_MAX_BYTES {
        return Err("图片太大，无法打开".into());
    }
    cache_cleanup::materialize_private_inline_image(store_root, ext, bytes)
        .map_err(|e| format!("{e:#}"))
}

async fn resolve_inline_image_payload(
    src: &str,
    proxy: Option<(&config::ProxyConfig, Option<&str>)>,
) -> Result<(Vec<u8>, String, String), String> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return Err("不支持打开这种图片地址".into());
    }
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("data:") {
        let (content_type, data) =
            html_mail::decode_any_image_data_url(trimmed, INLINE_IMAGE_MAX_BYTES)
                .ok_or_else(|| "无法解析内嵌图片".to_string())?;
        let ext = image_ext_for(&content_type, trimmed, &data);
        return Ok((data, content_type, ext));
    }
    let fetched = remote_image::fetch_image(trimmed, INLINE_IMAGE_MAX_BYTES, proxy).await?;
    let ext = image_ext_for(&fetched.mime, trimmed, &fetched.bytes);
    Ok((fetched.bytes, fetched.mime, ext))
}

fn image_ext_for(content_type: &str, src: &str, bytes: &[u8]) -> String {
    let ct_opt = (!content_type.trim().is_empty()).then_some(content_type);
    remote_image::image_ext_for_mime_or_url(ct_opt, Some(src), bytes).to_string()
}

fn known_image_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "avif" | "svg"
    )
}

fn derive_image_base_name(suggested_name: Option<&str>, src: &str, ext: &str) -> String {
    let candidate = suggested_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if src.len() >= 5 && src[..5].eq_ignore_ascii_case("data:") {
                return None;
            }
            let normalized = remote_image::normalize_remote_url_input(src)?;
            let parsed = reqwest::Url::parse(&normalized).ok()?;
            let seg = parsed
                .path_segments()?
                .rev()
                .find(|s| !s.trim().is_empty())?;
            let cleaned = safe_file_name(seg);
            (cleaned != "附件" && !cleaned.is_empty()).then_some(cleaned)
        })
        .unwrap_or_else(|| "image".into());

    let mut clean = safe_file_name(&candidate);
    if clean.is_empty() || clean == "附件" {
        clean = "image".into();
    }
    let has_valid_ext = clean
        .rsplit_once('.')
        .is_some_and(|(stem, e)| !stem.is_empty() && known_image_ext(e));
    if has_valid_ext {
        clean
    } else {
        format!("{clean}.{ext}")
    }
}

fn save_inline_image_to_dir(
    dir: &std::path::Path,
    suggested_name: Option<&str>,
    src: &str,
    mime: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    use std::io::Write;
    if bytes.is_empty() {
        return Err("图片内容为空".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("创建下载目录失败：{e}"))?;
    let final_ext = if ext.trim().is_empty() {
        image_ext_for(mime, src, bytes)
    } else {
        ext.to_string()
    };
    let file_name = derive_image_base_name(suggested_name, src, &final_ext);
    let (stem, dot_ext) = match file_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (file_name.clone(), String::new()),
    };

    for attempt in 0..10_000u32 {
        let candidate_name = if attempt == 0 {
            file_name.clone()
        } else {
            format!("{stem} ({attempt}){dot_ext}")
        };
        let candidate_path = dir.join(&candidate_name);
        if std::fs::symlink_metadata(&candidate_path).is_ok() {
            continue;
        }
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate_path)
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(bytes) {
                    let _ = std::fs::remove_file(&candidate_path);
                    return Err(format!("写入图片文件失败：{err}"));
                }
                return Ok(candidate_path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("保存图片失败：{err}")),
        }
    }
    Err("下载目录同名图片过多，无法保存".into())
}

#[tauri::command]
fn open_link(app: AppHandle, url: String) -> CmdResult<()> {
    if !supported_link(&url) {
        return Err("不支持打开这种链接".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

fn supported_link(url: &str) -> bool {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Ok(u) = tauri::Url::parse(url) else {
        return false;
    };
    match u.scheme() {
        // tauri.localhost 是 Windows 上应用自己的页面，邮件里的相对链接会解析到这里
        "http" | "https" => u
            .host_str()
            .is_some_and(|h| h.trim_end_matches('.') != "tauri.localhost"),
        "mailto" => !u.path().is_empty() || u.query().is_some(),
        "tel" => u.path().chars().any(|c| c.is_ascii_digit()),
        _ => false,
    }
}

/// 读取任意位置的邮件原文（不改变已读状态）：本地草稿、POP3 或 IMAP。
/// 原文已经缓存在本地时直接读（附件、引用图片、下载 .eml 都不用先向服务器
/// 确认 UIDVALIDITY）。UI 传进来的、或这次会话里确认过的 UIDVALIDITY 为准。
async fn cached_raw(
    state: &AppState,
    account_id: &str,
    folder: &str,
    uid: u32,
    uid_validity: Option<u32>,
) -> Option<(Arc<Vec<u8>>, i64, u32)> {
    let validity = uid_validity
        .filter(|value| *value > 0)
        .or_else(|| state.known_body_validity(account_id, folder))?;
    let cache = state.bodies.clone();
    let key = (
        state.receive_namespace(account_id).ok()?,
        folder.to_string(),
        validity,
        uid,
    );
    let (raw, date) = cached_body(&cache, &key).await?;
    Some((raw, date, validity))
}

async fn raw_at_context(
    state: &AppState,
    account_id: &str,
    folder: &str,
    uid: u32,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    local_only: bool,
) -> Result<Arc<Vec<u8>>> {
    let acct = state.configured_account(account_id)?;
    if folder != drafts::LOCAL_DRAFTS && folder != outbox::OUTBOX {
        if receive_epoch.unwrap_or(1) != acct.receive_epoch {
            bail!("附件或引用来自旧收信服务器，请重新打开邮件");
        }
        if acct.receive_protocol == config::ReceiveProtocol::Imap
            && uid_validity.is_none_or(|v| v == 0)
        {
            bail!("无法确认原邮件身份，请重新打开邮件");
        }
    }
    let storage = mail_ref::namespace(account_id, acct.receive_epoch);
    let ticket = body_write_ticket(
        state.body_store().as_ref(),
        &storage,
        body_store::CacheOrigin::Interactive,
    );
    CACHE_WRITE_TICKET
        .scope(
            ticket,
            mail_ref::read_in_epoch(
                acct.receive_epoch,
                || {
                    state
                        .configured_account(account_id)
                        .map(|a| a.receive_epoch)
                },
                async {
                    if local_only {
                        let source = mail_ref::MessageRef {
                            account_id: account_id.into(),
                            receive_epoch: acct.receive_epoch,
                            folder: folder.into(),
                            uid_validity: uid_validity.unwrap_or(0),
                            uid,
                        };
                        state.search_index()?.snapshot_reference(&source)?;
                        return cached_raw(state, account_id, folder, uid, uid_validity)
                            .await
                            .map(|(raw, _, _)| raw)
                            .ok_or_else(|| anyhow!("该附件未保存在本机，请联网后重新打开邮件"));
                    }
                    raw_at(state, account_id, folder, uid, uid_validity).await
                },
            ),
        )
        .await
}

async fn raw_at(
    state: &AppState,
    account_id: &str,
    folder: &str,
    uid: u32,
    uid_validity: Option<u32>,
) -> Result<Arc<Vec<u8>>> {
    if folder == drafts::LOCAL_DRAFTS {
        return Ok(Arc::new(state.local_drafts.read(account_id, uid)?));
    }
    if folder == outbox::OUTBOX {
        return Ok(Arc::new(state.outbox.draft_raw(account_id, uid)?));
    }
    if state.is_pop3(account_id)? {
        return Ok(pop3_raw(state, account_id, uid, false).await?.0);
    }
    let storage = state.receive_namespace(account_id)?;
    let ticket = body_write_ticket(
        state.body_store().as_ref(),
        &storage,
        body_store::CacheOrigin::Interactive,
    );
    CACHE_WRITE_TICKET
        .scope(ticket, async {
            // Keep the same operation ticket across a slow cache/archive miss and
            // its subsequent network fallback, including explicit .eml exports.
            if let Some((raw, _, _)) =
                cached_raw(state, account_id, folder, uid, uid_validity).await
            {
                return Ok(raw);
            }
            Ok(
                fetch_raw(state, account_id, folder, uid, true, uid_validity)
                    .await?
                    .0,
            )
        })
        .await
}

/// 回复时引用的原邮件原文，用来复制引用中的内嵌图片。
async fn quote_raw(state: &AppState, draft: &smtp::Draft) -> CmdResult<Option<Arc<Vec<u8>>>> {
    if draft.html_body.is_none() || draft.quote_cids.is_empty() {
        return Ok(None);
    }
    let source = draft
        .quote_source
        .as_ref()
        .ok_or("缺少引用邮件，无法读取内嵌图片")?;
    if source.uid == 0 || source.folder.is_empty() {
        return Err("引用邮件的位置无效，请重新打开原邮件后回复".into());
    }
    // 引用来源与当前发件账号可以不同，但必须仍是已配置、可访问的账号。
    state.account(&source.account_id).map_err(err)?;
    // POP3 的 id 本身就固定对应一封邮件，不需要 UIDVALIDITY；IMAP 必须确认还是同一封。
    let validity = if state.is_pop3(&source.account_id).map_err(err)? {
        None
    } else {
        Some(
            source
                .uid_validity
                .filter(|value| *value > 0)
                .ok_or("无法确认引用邮件的身份，请重新打开原邮件后回复")?,
        )
    };
    raw_at_context(
        state,
        &source.account_id,
        &source.folder,
        source.uid,
        validity,
        Some(source.receive_epoch),
        false,
    )
    .await
    .map(Some)
    .map_err(|e| format!("读取引用邮件的内嵌图片失败：{e:#}"))
}

/// 读出草稿里引用的所有附件。同一封邮件的多个附件只下载一次。
async fn resolve_attachments(
    state: &AppState,
    refs: &[smtp::AttachmentRef],
) -> Result<Vec<smtp::OutgoingAttachment>> {
    let mut out = Vec::with_capacity(refs.len());
    let mut sources: HashMap<(String, u64, String, u32, Option<u32>), Arc<Vec<u8>>> =
        HashMap::new();
    let mut total = 0usize;
    for r in refs {
        let file = match r {
            smtp::AttachmentRef::File { token } => state.attachments.read(token)?,
            smtp::AttachmentRef::Message {
                account_id,
                folder,
                uid,
                uid_validity,
                receive_epoch,
                index,
            } => {
                state.account(account_id)?;
                let needs_validity =
                    folder != drafts::LOCAL_DRAFTS && !state.is_pop3(account_id)?;
                if needs_validity && uid_validity.is_none_or(|v| v == 0) {
                    bail!("无法确认附件所在邮件的身份，请重新打开原邮件");
                }
                let key = (
                    account_id.clone(),
                    *receive_epoch,
                    folder.clone(),
                    *uid,
                    *uid_validity,
                );
                let raw = match sources.get(&key) {
                    Some(raw) => raw.clone(),
                    None => {
                        let raw = raw_at_context(
                            state,
                            account_id,
                            folder,
                            *uid,
                            *uid_validity,
                            Some(*receive_epoch),
                            false,
                        )
                        .await?;
                        sources.insert(key, raw.clone());
                        raw
                    }
                };
                imap::attachment_part(&raw, *index)?
            }
        };
        total += file.data.len();
        if total > smtp::MAX_ATTACHMENT_BYTES {
            bail!(
                "附件总大小超过 {} MB 上限",
                smtp::MAX_ATTACHMENT_BYTES / 1024 / 1024
            );
        }
        out.push(file);
    }
    Ok(out)
}

/// 删除一份草稿。只能删本地草稿或该账号草稿箱里的邮件。
async fn remove_one_draft(state: &AppState, draft: &drafts::DraftRef) -> Result<()> {
    let _account_access = state.account_gate(&draft.account_id).read_owned().await;
    if draft.folder == drafts::LOCAL_DRAFTS {
        if let Some(uid) = draft.uid {
            state.local_drafts.delete(&draft.account_id, uid)?;
        }
        return Ok(());
    }
    let receive_epoch = state
        .store
        .lock()
        .unwrap()
        .get(&draft.account_id)
        .ok_or_else(|| anyhow!("账号不存在"))?
        .receive_epoch;
    draft.ensure_receive_epoch(receive_epoch)?;
    let drafts_folder = state.folder_by_role(&draft.account_id, "drafts").await?;
    if !drafts::draft_folder_allowed(&draft.folder, drafts_folder.as_deref()) {
        bail!("只能删除草稿箱里的草稿");
    }
    let target = draft.clone();
    state
        .with_cmd(&draft.account_id, |c, acct| {
            Box::pin(async move {
                c.clear_selected();
                drafts::delete_on_server(&mut c.s, &target, acct.receive_epoch).await?;
                Ok(())
            })
        })
        .await
}

/// 删除草稿（发送成功或用户放弃时），连同它记着的、还留在服务器上的旧版本。
async fn remove_draft(state: &AppState, draft: &drafts::DraftRef) -> Result<()> {
    let result = remove_one_draft(state, draft).await;
    for old in draft
        .superseded
        .iter()
        .flat_map(|r| drafts::server_versions_to_delete(Some(r)))
    {
        if let Err(e) = remove_one_draft(state, &old).await {
            eprintln!("删除草稿旧版本失败：{e:#}");
        }
    }
    result
}

/// 重新打开草稿时，把它的附件取出来暂存为令牌：之后的自动保存会替换掉这份草稿，
/// 附件不能再指向它。
#[tauri::command]
async fn draft_attachments(
    state: State<'_, AppState>,
    account_id: String,
    folder: String,
    uid: u32,
    uid_validity: Option<u32>,
    receive_epoch: Option<u64>,
    indices: Vec<usize>,
) -> CmdResult<Vec<drafts::PickedFile>> {
    let raw = raw_at_context(
        &state,
        &account_id,
        &folder,
        uid,
        uid_validity,
        receive_epoch,
        false,
    )
    .await
    .map_err(err)?;
    // indices 来自邮件视图列出的附件；被正文引用的内嵌图片不在其中。
    indices
        .into_iter()
        .map(|index| {
            let part = imap::attachment_part(&raw, index).map_err(err)?;
            Ok(state
                .attachments
                .register_bytes(part.name, part.content_type, part.data))
        })
        .collect()
}

/// 清理放进编辑器的 HTML，只保留常见排版。粘贴时保留远程图片（用户自己选择粘贴的）；
/// 重新打开草稿时 `block_remote`，避免一打开就加载追踪像素。
#[tauri::command]
async fn clean_html(html: String, block_remote: Option<bool>) -> CmdResult<String> {
    tokio::task::spawn_blocking(move || {
        if block_remote == Some(true) {
            html_mail::clean_blocking_remote(&html)
        } else {
            html_mail::clean(&html)
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// 选一张本地图片插入正文，返回 data URL；取消时为空。
#[tauri::command]
async fn pick_inline_image() -> CmdResult<Option<String>> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("插入图片")
        .add_filter(
            "图片",
            &["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic"],
        )
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let name = file.file_name();
    let path = file.path().to_path_buf();
    let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if size > html_mail::MAX_INLINE_IMAGE_BYTES as u64 {
        return Err(format!(
            "图片超过 {} MB，请作为附件发送",
            html_mail::MAX_INLINE_IMAGE_BYTES / 1024 / 1024
        ));
    }
    let data = std::fs::read(&path).map_err(|e| format!("无法读取图片：{e}"))?;
    html_mail::image_data_url(&name, &data)
        .map(Some)
        .map_err(err)
}

// ---------------------------------------------------------------------------
// 通讯录
// ---------------------------------------------------------------------------

#[tauri::command]
async fn contacts_suggest(app: AppHandle, query: String) -> CmdResult<Vec<contacts::Suggestion>> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state.db().map_err(err)?.suggest(&query, 8).map_err(err)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn contacts_list(
    state: State<'_, AppState>,
    query: Option<String>,
) -> CmdResult<Vec<contacts::Contact>> {
    state
        .db()
        .map_err(err)?
        .list_contacts(query.as_deref().unwrap_or(""))
        .map_err(err)
}

#[tauri::command]
fn contact_save(state: State<'_, AppState>, contact: contacts::ContactInput) -> CmdResult<i64> {
    state.db().map_err(err)?.save_contact(&contact).map_err(err)
}

#[tauri::command]
fn contact_delete(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.db().map_err(err)?.delete_contact(id).map_err(err)
}

/// 从联想里去掉一个最近联系人。
#[tauri::command]
fn contacts_forget(state: State<'_, AppState>, email: String) -> CmdResult<()> {
    state.db().map_err(err)?.forget_recent(&email).map_err(err)
}

#[tauri::command]
fn groups_list(state: State<'_, AppState>) -> CmdResult<Vec<contacts::Group>> {
    state.db().map_err(err)?.list_groups().map_err(err)
}

#[tauri::command]
fn group_save(state: State<'_, AppState>, id: Option<i64>, name: String) -> CmdResult<i64> {
    state.db().map_err(err)?.save_group(id, &name).map_err(err)
}

#[tauri::command]
fn group_delete(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.db().map_err(err)?.delete_group(id).map_err(err)
}

#[tauri::command]
fn group_members_set(state: State<'_, AppState>, id: i64, members: Vec<i64>) -> CmdResult<()> {
    state
        .db()
        .map_err(err)?
        .set_group_members(id, &members)
        .map_err(err)
}

/// 选择 vCard（.vcf）或 CSV 文件导入；取消时返回空。
#[tauri::command]
async fn contacts_import(state: State<'_, AppState>) -> CmdResult<Option<contacts::ImportResult>> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("导入通讯录")
        .add_filter("通讯录", &["vcf", "vcard", "csv"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let size = std::fs::metadata(file.path())
        .map_err(|e| format!("无法读取文件：{e}"))?
        .len();
    if size > 20 * 1024 * 1024 {
        return Err("文件太大（超过 20 MB），不像是通讯录".into());
    }
    let bytes = std::fs::read(file.path()).map_err(|e| format!("无法读取文件：{e}"))?;
    let name = file.file_name().to_ascii_lowercase();
    let text_start = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_uppercase();
    let parsed = if name.ends_with(".csv") && !text_start.contains("BEGIN:VCARD") {
        contacts::parse_csv(&bytes)
    } else {
        contacts::parse_vcard(&String::from_utf8_lossy(&bytes))
    };
    if parsed.is_empty() {
        return Err("文件里没有找到带邮箱的联系人".into());
    }
    state
        .db()
        .map_err(err)?
        .import(&parsed)
        .map(Some)
        .map_err(err)
}

/// 导出全部联系人为 vCard；取消时返回空，否则返回保存路径。
#[tauri::command]
async fn contacts_export(state: State<'_, AppState>) -> CmdResult<Option<String>> {
    let text = contacts::to_vcard(&state.db().map_err(err)?.export().map_err(err)?);
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("导出通讯录")
        .set_file_name("MailBeacon 通讯录.vcf")
        .save_file()
        .await
    else {
        return Ok(None);
    };
    std::fs::write(file.path(), text).map_err(|e| format!("保存失败：{e}"))?;
    Ok(Some(file.path().display().to_string()))
}

/// 写信窗口关闭时释放它登记的附件令牌。
#[tauri::command]
fn release_attachments(state: State<'_, AppState>, tokens: Vec<String>) {
    state.attachments.forget(&tokens);
}

/// 弹出文件选择框，登记选中的文件，返回令牌、文件名和大小。
#[tauri::command]
async fn pick_attachments(state: State<'_, AppState>) -> CmdResult<Vec<drafts::PickedFile>> {
    let Some(files) = rfd::AsyncFileDialog::new()
        .set_title("添加附件")
        .pick_files()
        .await
    else {
        return Ok(Vec::new());
    };
    files
        .iter()
        .map(|f| state.attachments.register(f.path()).map_err(err))
        .collect()
}

/// 保存草稿：IMAP 存进服务器草稿箱，POP3、没有草稿箱或保存失败（如离线）时存本地。
/// 返回新版本的位置；`previous` 是上一次保存的位置，新版本存好后删除它。
#[tauri::command]
async fn save_draft(
    state: State<'_, AppState>,
    draft: smtp::Draft,
    previous: Option<drafts::DraftRef>,
) -> CmdResult<drafts::DraftRef> {
    let account_access = state.account_gate(&draft.account_id).read_owned().await;
    let (acct, _) = state.account(&draft.account_id).map_err(err)?;
    let quote = quote_raw(&state, &draft).await?;
    let attachments = resolve_attachments(&state, &draft.attachments)
        .await
        .map_err(err)?;
    let (msg, message_id) = smtp::compose(
        &acct,
        &draft,
        quote.as_deref().map(Vec::as_slice),
        attachments,
        smtp::Purpose::Draft,
    )
    .map_err(err)?;
    let raw = Arc::new(msg.formatted());
    // 切换了发件账号：旧账号里的上一版在新版本存好后删掉。
    let (same_account, other_account) = match previous {
        Some(p) if p.account_id == acct.id => (Some(p), None),
        Some(p) => (None, Some(p)),
        None => (None, None),
    };
    let server_folder = if state.is_pop3(&acct.id).map_err(err)? {
        None
    } else {
        state
            .folder_by_role(&acct.id, "drafts")
            .await
            .ok()
            .flatten()
    };
    let mut saved = None;
    if let Some(folder) = server_folder {
        let (raw, folder, message_id, account_id) =
            (raw.clone(), folder, message_id.clone(), acct.id.clone());
        let previous = same_account.clone();
        match state
            .with_cmd(&acct.id, |c, current| {
                Box::pin(async move {
                    c.clear_selected();
                    let r = drafts::save_on_server(
                        &mut c.s,
                        &account_id,
                        current.receive_epoch,
                        &folder,
                        &raw,
                        &message_id,
                        previous.as_ref(),
                    )
                    .await?;
                    if let Some(v) = r.uid_validity.filter(|&v| v > 0) {
                        c.set_selected(folder, v);
                    }
                    Ok(r)
                })
            })
            .await
        {
            Ok(r) => saved = Some(r),
            Err(e) => eprintln!("草稿未能存到服务器，改存本地：{e:#}"),
        }
    }
    let saved = match saved {
        Some(r) => {
            // 之前存在本地的版本已经有了服务器副本
            if let Some(local) = same_account
                .as_ref()
                .filter(|p| p.folder == drafts::LOCAL_DRAFTS)
                .and_then(|p| p.uid)
            {
                let _ = state.local_drafts.delete(&acct.id, local);
            }
            r
        }
        None => {
            let replace = same_account
                .as_ref()
                .filter(|p| p.folder == drafts::LOCAL_DRAFTS)
                .and_then(|p| p.uid);
            let id = state
                .local_drafts
                .save(&acct.id, &raw, replace)
                .map_err(err)?;
            drafts::DraftRef {
                account_id: acct.id.clone(),
                receive_epoch: acct.receive_epoch,
                folder: drafts::LOCAL_DRAFTS.into(),
                uid: Some(id),
                uid_validity: None,
                message_id,
                // 服务器上的旧版本先留着，回到在线、成功存到服务器时再删
                superseded: drafts::superseded_by_local(same_account.as_ref()),
            }
        }
    };
    // 旧发件账户的清理自行加锁，不能在持本账户锁时跨账户等待。
    drop(account_access);
    if let Some(old) = other_account {
        if let Err(e) = remove_draft(&state, &old).await {
            eprintln!("删除原发件账号里的旧草稿失败：{e:#}");
        }
    }
    Ok(saved)
}

#[tauri::command]
async fn delete_draft(state: State<'_, AppState>, draft: drafts::DraftRef) -> CmdResult<()> {
    remove_draft(&state, &draft).await.map_err(err)
}

async fn save_to_sent(state: &AppState, id: &str, message_id: &str, raw: Vec<u8>) -> Result<()> {
    let Some(sent) = state.folder_by_role(id, "sent").await? else {
        bail!("没有已发送文件夹")
    };
    let raw = Arc::new(raw);
    let raw_for_cmd = raw.clone();
    let sent_for_cmd = sent.clone();
    let mid = message_id.to_string();
    let located = state
        .with_cmd(id, |c, acct| {
            Box::pin(async move {
                let selected_validity = c.ensure_selected(&sent_for_cmd).await?;
                let (_, uid_info) =
                    imap::ensure_saved_with_uid(&mut c.s, &sent_for_cmd, &mid, &raw_for_cmd)
                        .await?;
                let resolved = uid_info.map(|(v, uid)| {
                    (
                        mail_ref::namespace(&acct.id, acct.receive_epoch),
                        if v > 0 { v } else { selected_validity },
                        uid,
                    )
                });
                Ok(resolved)
            })
        })
        .await?;
    // 若拿到了 APPENDUID 或既有邮件 UID，立即预热本地内存与磁盘缓存，点击已发送免重复下载。
    if let Some((storage, validity, uid)) = located.filter(|(_, v, u)| *v > 0 && *u > 0) {
        let now = now_ms();
        let disk = state.body_store();
        let ticket = body_write_ticket(
            disk.as_ref(),
            &storage,
            body_store::CacheOrigin::Interactive,
        );
        if let (Some(disk), Some(ticket)) = (disk.clone(), ticket.clone()) {
            let folder = sent.clone();
            let raw_disk = raw.clone();
            tokio::task::spawn_blocking(move || {
                let _ = disk.put_with_ticket(&ticket, &folder, validity, uid, &raw_disk, now);
            });
        }
        let mut bodies = state.bodies.lock().unwrap();
        if disk
            .as_ref()
            .zip(ticket.as_ref())
            .is_none_or(|(disk, ticket)| disk.ticket_valid(ticket, now))
        {
            bodies.insert((storage, sent, validity, uid), raw, now);
        }
    }
    Ok(())
}

static LAST_BADGE: AtomicI64 = AtomicI64::new(-1);

fn badge_tooltip(count: i64) -> String {
    if count > 0 {
        format!("MailBeacon · {count} 封未读")
    } else {
        "MailBeacon".into()
    }
}

fn should_apply_badge(last: &AtomicI64, count: i64) -> bool {
    let normalized = count.max(0);
    last.swap(normalized, Ordering::AcqRel) != normalized
}

/// Dock 图标上的未读数，同时更新托盘图标的提示文字。
/// Dock 角标只在 macOS 上设置：Linux 上这个调用走 D-Bus，没有会话总线时会卡住主线程。
#[tauri::command]
fn set_badge(app: AppHandle, count: i64) {
    let normalized = count.max(0);
    if !should_apply_badge(&LAST_BADGE, normalized) {
        return;
    }
    #[cfg(target_os = "macos")]
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_badge_count((normalized > 0).then_some(normalized));
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(badge_tooltip(normalized)));
    }
}

// ---------------------------------------------------------------------------
// 偏好：通知、托盘、开机启动
// ---------------------------------------------------------------------------

const TRAY_ID: &str = "main";

#[tauri::command]
fn get_prefs(app: AppHandle, state: State<'_, AppState>) -> prefs::Prefs {
    use tauri_plugin_autostart::ManagerExt;
    let mut prefs = state.prefs.lock().unwrap().clone();
    // 用户可能在系统设置里删掉了登录项，以系统为准
    if let Ok(enabled) = app.autolaunch().is_enabled() {
        prefs.autostart = enabled;
    }
    prefs
}

#[tauri::command]
fn save_prefs(
    app: AppHandle,
    state: State<'_, AppState>,
    prefs: prefs::Prefs,
) -> CmdResult<prefs::Prefs> {
    use tauri_plugin_autostart::ManagerExt;
    let prefs = prefs.validated().map_err(err)?;
    let db = state.db().map_err(|e| format!("设置无法保存：{e:#}"))?;
    let launcher = app.autolaunch();
    let was_enabled = launcher.is_enabled().unwrap_or(!prefs.autostart);
    let toggle = |on: bool| {
        if on {
            launcher.enable()
        } else {
            launcher.disable()
        }
    };
    let had_tray = app.tray_by_id(TRAY_ID).is_some();
    // 先把系统里的状态改好，全部成功才保存，失败就恢复原样
    if was_enabled != prefs.autostart {
        toggle(prefs.autostart).map_err(|e| format!("无法更改开机启动：{e}"))?;
    }
    let saved = apply_tray(&app, prefs.tray)
        .map_err(|e| format!("托盘图标设置失败：{e:#}"))
        .and_then(|()| db.save_prefs(&prefs).map_err(err));
    if let Err(e) = saved {
        if was_enabled != prefs.autostart {
            let _ = toggle(was_enabled);
        }
        let _ = apply_tray(&app, had_tray);
        return Err(e);
    }
    *state.prefs.lock().unwrap() = prefs.clone();
    Ok(prefs)
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
struct MainWindowVisibilityPayload {
    visible: bool,
}

fn emit_main_window_visibility(app: &AppHandle, visible: bool) {
    let _ = app.emit_to(
        "main",
        "main-window-visibility",
        MainWindowVisibilityPayload { visible },
    );
}

fn set_main_window_visibility(flag: &AtomicBool, visible: bool) {
    flag.store(visible, Ordering::Release);
}

fn recover_main_window_visibility_on_focus(flag: &AtomicBool, label: &str, focused: bool) -> bool {
    focused && label == "main" && !flag.swap(true, Ordering::AcqRel)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn should_reopen_main_window(main_window_visible: bool, has_visible_windows: bool) -> bool {
    !main_window_visible || !has_visible_windows
}

fn hide_main_window(app: &AppHandle, window: &tauri::Window) {
    if let Some(state) = app.try_state::<AppState>() {
        set_main_window_visibility(&state.main_window_visible, false);
    }
    emit_main_window_visibility(app, false);
    // 仅调用 window.hide()（NSWindow::orderOut:），严禁调用 webview.hide() 以免 Cmd+H/Reopen 白屏。
    let _ = window.hide();
}

pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    if let Some(state) = app.try_state::<AppState>() {
        set_main_window_visibility(&state.main_window_visible, true);
    }
    emit_main_window_visibility(app, true);
}

/// 按设置显示或去掉托盘图标（macOS 上是菜单栏图标）。
///
/// Linux 上托盘靠 libayatana-appindicator，系统没装时加载库会直接 panic，
/// 这里兜住，当作「没有托盘」处理。
fn apply_tray(app: &AppHandle, enabled: bool) -> Result<()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_tray(app, enabled)))
        .map_err(|_| anyhow!("系统不支持托盘图标（Linux 需要安装 libayatana-appindicator）"))?
        .map_err(Into::into)
}

fn build_tray(app: &AppHandle, enabled: bool) -> tauri::Result<()> {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    if !enabled {
        app.remove_tray_by_id(TRAY_ID);
        return Ok(());
    }
    if app.tray_by_id(TRAY_ID).is_some() {
        return Ok(());
    }
    let menu = MenuBuilder::new(app)
        .text("tray-show", "打开 MailBeacon")
        .text("tray-compose", "写邮件")
        .separator()
        .text("tray-quit", "退出 MailBeacon")
        .build()?;
    let cached_badge = LAST_BADGE.load(Ordering::Acquire).max(0);
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(badge_tooltip(cached_badge))
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray-show" => show_main_window(app),
            "tray-compose" => {
                show_main_window(app);
                let _ = app.emit("tray-compose", ());
            }
            "tray-quit" => request_graceful_exit(app, 0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// 开机自动启动时带这个参数：只在后台收信，不弹出窗口。
const HIDDEN_FLAG: &str = "--hidden";

fn launched_hidden(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|a| a == HIDDEN_FLAG)
}

#[derive(Default)]
struct NotificationInbox(Mutex<notification_route::Pending>);

fn current_notification_target(
    app: &AppHandle,
    target: notification_route::Target,
) -> Option<notification_route::Target> {
    let state = app.try_state::<AppState>()?;
    let store = state.store.lock().unwrap();
    let account = store.get(&target.account_id)?;
    (account.receive_epoch == target.receive_epoch).then_some(target)
}

pub(crate) fn deliver_notification_target(app: &AppHandle, target: notification_route::Target) {
    let deliver = app
        .try_state::<NotificationInbox>()
        .map(|inbox| inbox.0.lock().unwrap().push(target.clone()))
        .unwrap_or(Some(target));
    if let Some(target) = deliver.and_then(|t| current_notification_target(app, t)) {
        let _ = app.emit("open-mail", target);
    }
}

/// 跨平台系统通知投递入口：macOS 使用单一事件驱动 delegate（零线程/零轮询），
/// 其他桌面平台继续使用 `tauri-plugin-notification`。
pub(crate) fn show_system_notification(
    app: &AppHandle,
    title: &str,
    body: &str,
    target: Option<notification_route::Target>,
) {
    #[cfg(target_os = "macos")]
    {
        macos_notify::show(app, title, body, target.as_ref());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut builder = app.notification().builder().title(title).body(body);
        if let Some(target) = target {
            builder = builder
                .extra("accountId", &target.account_id)
                .extra("folder", &target.folder)
                .extra("receiveEpoch", target.receive_epoch);
            if let Some(uid) = target.uid {
                builder = builder.extra("uid", uid);
            }
            if let Some(validity) = target.uid_validity {
                builder = builder.extra("uidValidity", validity);
            }
        }
        let _ = builder.show();
    }
}

/// Drain cold-start clicks only after the main webview has accounts and listeners.
#[tauri::command]
fn notification_ready(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> CmdResult<Option<notification_route::Target>> {
    if window.label() != "main" {
        return Err("只能由主窗口处理邮件通知".into());
    }
    let pending = app.state::<NotificationInbox>().0.lock().unwrap().ready();
    Ok(pending.and_then(|target| current_notification_target(&app, target)))
}

#[cfg(windows)]
fn notification_activation(app: &AppHandle, args: &[String], initial: bool) {
    let Ok(dir) = app.path().app_config_dir() else {
        return;
    };
    let tickets = notification_route::Tickets::new(dir);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for arg in args {
        match tickets.resolve(arg, now) {
            Ok(Some(target)) => {
                show_main_window(app);
                let inbox = app.state::<NotificationInbox>();
                let deliver = {
                    let mut inbox = inbox.0.lock().unwrap();
                    if initial {
                        inbox.initial(target);
                        None
                    } else {
                        inbox.push(target)
                    }
                };
                if let Some(target) =
                    deliver.and_then(|target| current_notification_target(app, target))
                {
                    let _ = app.emit("open-mail", target);
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("通知链接无法打开：{error:#}"),
        }
    }
}

fn platform_plugins(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_deep_link::init());
    #[cfg(not(target_os = "macos"))]
    let builder = builder.plugin(tauri_plugin_notification::init());
    builder
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        // 必须最先注册：再次打开 App（或开机启动后又手动打开）时只把已有窗口叫出来，
        // 不能出现两个实例同时收信、写同一个数据库。
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            #[cfg(windows)]
            notification_activation(app, &args, false);
            // 已经在运行时又被开机启动拉起：留在后台
            if !launched_hidden(args) {
                show_main_window(app);
            }
        }));
    platform_plugins(builder)
        .manage(NotificationInbox::default())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_FLAG]),
        ))
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            if let Err(error) = app_migration::prepare(&dir) {
                rfd::MessageDialog::new()
                .set_title("MailBeacon 数据迁移未完成")
                .set_description(format!(
                    "{error:#}\n\n旧数据已保留。本次没有启动收发信，请解决上述问题后重新打开应用。"
                ))
                .set_level(rfd::MessageLevel::Error)
                .show();
                return Err(error.into());
            }
            // 主窗口在这里创建，好接管新窗口请求：邮件正文 iframe 是不能跑脚本的沙箱，
            // WebKit 里外层挂的点击监听收不到事件，链接只能靠 <base target="_blank">
            // 发出新窗口请求；wry 默认直接丢弃这种请求，点了就没反应。
            let conf = app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "main")
                .cloned();
            let handle = app.handle().clone();
            tauri::WebviewWindowBuilder::from_config(
                app.handle(),
                &conf.context("缺少主窗口配置")?,
            )?
            .on_new_window(move |url, _| {
                if supported_link(url.as_str()) {
                    let _ = handle.opener().open_url(url.as_str(), None::<&str>);
                }
                tauri::webview::NewWindowResponse::Deny
            })
            .build()?;

            // 通知点击：亮起主窗口，并按 extras 定位到对应邮件（macOS delegate 在 AppState 就绪后注册）
            #[cfg(not(target_os = "macos"))]
            {
                let handle = app.handle().clone();
                let _ = app.notification().on_action(move |performed| {
                    if performed.action_id() != "tap" {
                        return;
                    }
                    show_main_window(&handle);
                    let extra = performed
                        .notification()
                        .map(|n| n.extra().clone())
                        .unwrap_or_default();
                    let account_id = extra
                        .get("accountId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let folder = extra
                        .get("folder")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if account_id.is_empty() || folder.is_empty() {
                        return;
                    }
                    let parse_u32 = |key: &str| {
                        extra.get(key).and_then(|v| {
                            v.as_u64()
                                .and_then(|n| u32::try_from(n).ok())
                                .or_else(|| v.as_i64().and_then(|n| u32::try_from(n).ok()))
                                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                        })
                    };
                    let uid = parse_u32("uid");
                    let receive_epoch = extra.get("receiveEpoch").and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    });
                    if let Some(receive_epoch) = receive_epoch.filter(|&e| e > 0) {
                        deliver_notification_target(
                            &handle,
                            notification_route::Target {
                                account_id,
                                folder,
                                uid,
                                receive_epoch,
                                uid_validity: parse_u32("uidValidity").filter(|&v| v > 0),
                            },
                        );
                        return;
                    }
                    let mut payload = serde_json::json!({
                        "accountId": account_id,
                        "folder": folder,
                    });
                    if let Some(uid) = uid {
                        payload["uid"] = serde_json::json!(uid);
                    }
                    let _ = handle.emit("open-mail", payload);
                });
            }

            app_menu::install(app)?;
            let mut store = Store::load(dir)?;
            // 存储损坏不能阻止打开客户端，也不能触发钥匙串回退或覆盖密钥。
            let credentials = credentials::Store::open(&store.dir())
                .and_then(|credentials| {
                    store.recover_account_updates(&credentials)?;
                    Ok(credentials)
                })
                .map_err(|e| format!("本地凭据存储不可用：{e:#}"));
            let drafts_dir = store.dir().join("drafts");
            let outbox_dir = store.dir().join("outbox");
            let bodies_dir = store.dir().join("bodies");
            // 每个账号的缓存上限要在第一次写入之前记上，不然会按默认上限删掉用户调大后存下的缓存
            let body_store = body_store::BodyStore::new(bodies_dir, body_store::DEFAULT_LIMIT);
            for a in &store.accounts {
                body_store.preset_limit(
                    &mail_ref::namespace(&a.id, a.receive_epoch),
                    a.body_cache.limit_bytes(),
                );
            }
            // 已下载的邮件（自动下载、全量下载）只读地当缓存用
            let archives = Arc::new(archive_source::ArchiveSource::default());
            for a in &store.accounts {
                archives.register(a);
            }
            let db = contacts::Db::open(&store.dir().join("local.db")).map_err(|e| {
                eprintln!("本地数据库打不开，通讯录暂不可用：{e:#}");
                format!("通讯录暂不可用：{e:#}")
            });
            let send_records = send_records::Store::open(&store.dir())
                .map(Arc::new)
                .map_err(|e| format!("发送记录存储不可用：{e:#}"));
            let search_index = search_index::SearchIndex::open(&store.dir().join("local.db"))
                .map(Arc::new)
                .map_err(|e| {
                    eprintln!("搜索索引打不开，搜索暂不可用：{e:#}");
                    format!("搜索索引暂不可用：{e:#}")
                });
            let mut prefs = db
                .as_ref()
                .ok()
                .and_then(|db| db.load_prefs().ok())
                .unwrap_or_default();
            if let Err(e) = apply_tray(app.handle(), prefs.tray) {
                eprintln!("托盘图标创建失败：{e:#}");
                // 本次运行按没有托盘处理（关闭窗口即退出），不改保存的设置
                prefs.tray = false;
            }
            let tray = prefs.tray;
            let saved_rules = match db.as_ref().map(|db| db.load_rules()) {
                Ok(Ok(rules)) => rules,
                Ok(Err(e)) => {
                    eprintln!("收信规则读取失败：{e:#}");
                    Vec::new()
                }
                Err(_) => Vec::new(),
            };
            let (wake, _) = broadcast::channel(4);
            let (download_wake, _) = broadcast::channel(64);
            let wake_handle = app.handle().clone();
            sync::spawn_wake_detector(wake.clone(), move || {
                system_proxy::invalidate_cache();
                if let Some(st) = wake_handle.try_state::<AppState>() {
                    st.lanes.bump_network_epoch();
                    let pop3_handles: Vec<pop3::SharedMailbox> =
                        st.pop3.lock().unwrap().values().cloned().collect();
                    for pop3 in pop3_handles {
                        tauri::async_runtime::spawn(async move {
                            pop3.disconnect().await;
                        });
                    }
                    let _ = st.outbox.reset_transient_backoff(None, now_ms());
                    st.outbox_wake.notify_one();
                    st.send_records_wake.notify_one();
                    st.send_buffer_wake.notify_one();
                    let imap_ids: Vec<String> = st
                        .store
                        .lock()
                        .unwrap()
                        .accounts
                        .iter()
                        .filter(|a| a.receive_protocol != config::ReceiveProtocol::Pop3)
                        .map(|a| a.id.clone())
                        .collect();
                    for id in imap_ids {
                        st.pending_flag_flusher
                            .wake_network_recovered(&wake_handle, &id);
                    }
                }
            });

            let mut account_secrets = HashMap::new();
            let mut live = HashMap::new();
            for a in &store.accounts {
                let loaded = credentials
                    .as_ref()
                    .map_err(|e| anyhow!("{e}"))
                    .and_then(|secrets| {
                        secrets
                            .load_or_migrate_secrets(&a.id, || config::load_legacy_password(&a.id))
                    });
                match loaded {
                    Ok(s) => {
                        account_secrets.insert(a.id.clone(), s);
                    }
                    Err(e) => {
                        live.insert(
                            a.id.clone(),
                            Live {
                                state: "error".into(),
                                detail: format!("{e:#}"),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            let accounts = store.accounts.clone();
            let auto_downloads = accounts
                .iter()
                .map(|account| {
                    (
                        account.id.clone(),
                        auto_download::Status::from_settings(&account.auto_download),
                    )
                })
                .collect();
            let operations =
                operations::Journal::open(&store.dir().join("operations.db")).map_err(err);
            let compose_recovery =
                compose_recovery::ComposeRecovery::new(store.dir().join("compose-recovery"));
            let cache_arrivals = cache_arrival::Manager::new(store.dir().join("cache-arrivals"));
            // 窗口创建时是隐藏的（tauri.conf.json），免得开机启动时闪一下。
            // 开机启动时留在后台；没有托盘又不是 macOS 时找不回窗口，照常显示。
            let stay_hidden = launched_hidden(std::env::args())
                && close_hides_window("main", tray, cfg!(target_os = "macos"));
            app.manage(AppState {
                compose_recovery,
                send_buffer_wake: tokio::sync::Notify::new(),
                mail_reminders_wake: tokio::sync::Notify::new(),
                compose_publish_gate: tokio::sync::Mutex::new(()),
                mail_reminder_scans: Mutex::default(),
                operations,
                store: Mutex::new(store),
                credentials,
                secrets: Mutex::new(account_secrets.clone()),
                account_gates: Mutex::default(),
                watchers: Mutex::default(),
                download_workers: Mutex::default(),
                download_gates: Mutex::default(),
                auto_downloads: Mutex::new(auto_downloads),
                bulk_downloads: Mutex::default(),
                download_wake,
                lanes: lanes::Lanes::default(),
                turns: Arc::default(),
                folders: Mutex::default(),
                catalog_revs: Mutex::default(),
                live: Mutex::new(live),
                no_preview: Mutex::default(),
                no_text_first: Mutex::default(),
                bodies: Arc::new(Mutex::new(BodyCache {
                    archives: Some(archives),
                    search_index: search_index.as_ref().ok().cloned(),
                    ..BodyCache::with_disk(Arc::new(body_store))
                })),
                pop3: Mutex::default(),
                attachments: drafts::AttachmentRegistry::default(),
                local_drafts: drafts::LocalDrafts::new(drafts_dir),
                outbox: outbox::Outbox::new(outbox_dir),
                send_records,
                send_records_wake: tokio::sync::Notify::new(),
                send_copy: tokio::sync::Mutex::new(()),
                outbox_wake: tokio::sync::Notify::new(),
                outbox_send: tokio::sync::Mutex::new(()),
                outbox_sent: Mutex::default(),
                outbox_sent_rev: AtomicU64::new(0),
                db,
                recorded_senders: Mutex::default(),
                prefs: Mutex::new(prefs),
                rules: Mutex::new(saved_rules),
                rule_memory: Mutex::default(),
                no_thread_search: Mutex::default(),
                search_index,
                search_jobs: Arc::default(),
                sidebar_count_jobs: Mutex::default(),
                sidebar_counts_cache: Mutex::default(),
                search_failures: Arc::default(),
                list_index_jobs: Mutex::default(),
                body_validity: Mutex::default(),
                installed_apps: Mutex::default(),
                list_index_running: Arc::default(),
                cache_warm: Arc::default(),
                cache_arrivals,
                cache_cleanup_wake: tokio::sync::Notify::new(),
                server_caps: Mutex::default(),
                pending_flag_flusher: mail_read_commands::PendingFlagFlusher::default(),
                gmail_delta_jobs: Mutex::default(),
                freshness_jobs: Mutex::default(),
                wake,
                account_wakes: sync::AccountWakes::default(),
                offline_wake_cooldown: Mutex::default(),
                checks: sync::CheckMail::default(),
                main_window_visible: AtomicBool::new(!stay_hidden),
            });
            #[cfg(target_os = "macos")]
            macos_notify::install(app.handle());
            #[cfg(windows)]
            notification_activation(app.handle(), &std::env::args().collect::<Vec<_>>(), true);
            if !stay_hidden && let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
            }
            // 仅 debug 构建：把 MAILPULSE_DEBUG_SCRIPT 指向的 JS 注入页面，用于本地自动化测试
            #[cfg(debug_assertions)]
            if let Ok(path) = std::env::var("MAILPULSE_DEBUG_SCRIPT") {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if let (Ok(js), Some(w)) = (
                        std::fs::read_to_string(&path),
                        handle.get_webview_window("main"),
                    ) {
                        let _ = w.eval(&js);
                    }
                });
            }
            tauri::async_runtime::spawn(sending::buffer_worker(app.handle().clone()));
            tauri::async_runtime::spawn(sending::reminder_worker(app.handle().clone()));
            tauri::async_runtime::spawn(outbox_worker(app.handle().clone()));
            tauri::async_runtime::spawn(cache_policy::worker(app.handle().clone()));
            tauri::async_runtime::spawn(sending::copy_worker(app.handle().clone()));
            // 「打开方式」的兜底应用列表：启动后后台扫一遍，右键附件不用等
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    if let Some(state) = handle.try_state::<AppState>() {
                        let _ = installed_apps_cached(&state).await;
                    }
                });
            }
            let state = app.state::<AppState>();
            let index_accounts: Vec<String> = accounts
                .iter()
                .filter(|a| a.receive_protocol == config::ReceiveProtocol::Imap)
                .map(|a| a.id.clone())
                .collect();
            for a in accounts {
                if let Some(s) = account_secrets.remove(&a.id) {
                    state.start_watcher(app.handle(), a, s);
                } else {
                    state.start_downloader(app.handle(), a.id);
                }
            }
            // 后台把收件箱的搜索索引慢慢建起来：腾讯服务器对每封邮件都有固定延迟
            // （摘要约 0.15 秒、正文约 0.7 秒），大邮箱首次要跑不少时间，启动后就
            // 分阶段跑，界面不用等它；之后每次只补新增邮件。
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                for id in index_accounts {
                    let Some(state) = handle.try_state::<AppState>() else {
                        return;
                    };
                    if let Err(e) = state.ensure_search_index(&handle, &id, "INBOX") {
                        eprintln!("启动搜索索引失败：{e:#}");
                    }
                    // 启动阶段同步、摘要、索引都在跑：缓存预热一分钟后再开始
                    state.start_cache_warm(&handle, &id, Duration::from_secs(60), false);
                }
            });
            // 其它文件夹的摘要索引也在后台慢慢建，第一次点开时就不用等服务器分页
            state.start_header_index_sweep(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            #[cfg(target_os = "macos")]
            translation::apple::apple_translation_available,
            #[cfg(target_os = "macos")]
            translation::apple::apple_translation_language,
            #[cfg(target_os = "macos")]
            translation::apple::apple_translate,
            #[cfg(target_os = "macos")]
            translation::apple::cancel_apple_translation,
            app_menu::set_native_menu_state,
            app_menu::popup_native_menu,
            app_menu::about_info,
            app_menu::open_project_link,
            operations::execute_mail_operation,
            operations::undo_mail_operation,
            operations::list_mail_operations,
            productivity_commands::list_saved_views,
            productivity_commands::save_saved_view,
            productivity_commands::delete_saved_view,
            productivity_commands::search_saved_view,
            productivity_commands::list_attachments,
            productivity_commands::index_message_attachments,
            productivity_commands::preview_attachment,
            productivity_commands::cancel_attachment_preview,
            productivity_commands::indexed_attachment_action,
            mail_read_commands::search_mail,
            mail_read_commands::list_saved_folders,
            mail_read_commands::list_saved_messages,
            mail_read_commands::get_message_ref,
            sidebar_counts::get_sidebar_counts,
            sidebar_counts::refresh_sidebar_counts,
            snapshot,
            add_account,
            account_repair::test_account_connection,
            account_repair::update_account_connection,
            account_repair::reconnect_account,
            remove_account,
            reorder_accounts,
            save_signature,
            set_account_alias,
            save_auto_download,
            choose_download_directory,
            archive_status,
            add_archive_dir,
            remove_archive_dir,
            start_bulk_download,
            cancel_bulk_download,
            list_folders,
            create_folder,
            list_messages,
            search_messages,
            cancel_search,
            check_mail,
            get_previews,
            get_message,
            prefetch_message,
            prefetch_message_view,
            notify_network_change,
            detect_proxy_suggestion,
            wake_offline_accounts,
            set_body_cache,
            cache_policy::preview_body_cache_cleanup,
            cache_policy::clear_body_cache,
            refresh_body_cache,
            body_cache_status,
            save_message,
            set_flag,
            move_messages,
            save_attachment,
            open_attachment,
            attachment_open_with,
            open_attachment_with_app,
            choose_attachment_app,
            notification_ready,
            reveal_attachment,
            open_link,
            fetch_mail_image,
            open_inline_image,
            save_inline_image,
            sending::enqueue_send,
            sending::cancel_buffered_send,
            sending::send_buffered_now,
            sending::restore_buffered_send,
            sending::verify_unknown_send,
            sending::check_mail_reminders,
            sending::cancel_mail_reminder_scan,
            sending::list_mail_reminders,
            sending::set_mail_snooze,
            sending::update_mail_reminder,
            sending::send_mail,
            sending::list_send_records,
            sending::list_active_sends,
            sending::read_send_record,
            sending::export_send_record,
            sending::retry_send_copy,
            sending::resend_record,
            compose_recovery::compose_recovery_save,
            compose_recovery::compose_recovery_list,
            compose_recovery::compose_recovery_restore,
            compose_recovery::compose_recovery_remove,
            save_draft,
            delete_draft,
            pick_attachments,
            draft_attachments,
            release_attachments,
            clean_html,
            pick_inline_image,
            contacts_suggest,
            contacts_forget,
            contacts_list,
            contact_save,
            contact_delete,
            groups_list,
            group_save,
            group_delete,
            group_members_set,
            contacts_import,
            contacts_export,
            set_badge,
            get_prefs,
            save_prefs,
            get_rules,
            save_rules,
            run_rules,
            thread_messages,
            templates_list,
            templates_save,
            send_receipt,
            ignore_receipt,
            schedule_mail,
            outbox_list,
            outbox_send_now,
            outbox_reschedule,
            outbox_cancel,
        ])
        .on_window_event(|window, event| {
            // 关闭窗口只隐藏、App 继续在后台收信：macOS 上从 Dock 找回，
            // 其他平台从托盘图标找回。⌘Q / 菜单「退出」/ 托盘「退出」才真正退出。
            // 没有托盘的 Windows/Linux 关闭即退出，免得进程在后台找不回来。
            match event {
                tauri::WindowEvent::Focused(focused) => {
                    let app = window.app_handle();
                    if let Some(state) = app.try_state::<AppState>()
                        && recover_main_window_visibility_on_focus(
                            &state.main_window_visible,
                            window.label(),
                            *focused,
                        )
                    {
                        emit_main_window_visibility(app, true);
                    }
                    app_menu::refresh_for_focus(app);
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    // 以托盘图标实际存在为准：创建失败时关闭窗口就退出，免得找不回来
                    let tray = window.app_handle().tray_by_id(TRAY_ID).is_some();
                    if close_hides_window(window.label(), tray, cfg!(target_os = "macos")) {
                        api.prevent_close();
                        hide_main_window(window.app_handle(), window);
                    }
                }
                // 拖进窗口的文件在这里登记成附件令牌，网页端拿不到路径。
                tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. })
                    if window.label() == "main" =>
                {
                    let state = window.state::<AppState>();
                    let picked: Vec<_> = paths
                        .iter()
                        .filter_map(|path| state.attachments.register(path).ok())
                        .collect();
                    if !picked.is_empty() {
                        let _ = window.emit("attachments-dropped", picked);
                    }
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("启动 MailBeacon 失败")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { api, code, .. } => {
                if !EXIT_FLUSHED.load(Ordering::Acquire)
                    && app
                        .try_state::<AppState>()
                        .is_some_and(|st| has_in_flight_or_due_sends(&st))
                {
                    api.prevent_exit();
                    request_graceful_exit(app, code.unwrap_or(0));
                }
            }
            // 退出前短超时回收搜索索引 WAL，避免残留大体积 -wal 文件。
            tauri::RunEvent::Exit => {
                if let Some(state) = app.try_state::<AppState>() {
                    if let Ok(index) = state.search_index() {
                        index.checkpoint_on_exit();
                    }
                }
            }
            // 点 Dock 图标时把隐藏的主窗口找回来（即使「关于」等子窗口仍可见）。
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } => {
                let visible = app
                    .try_state::<AppState>()
                    .is_none_or(|state| state.main_window_visible.load(Ordering::Acquire));
                if should_reopen_main_window(visible, has_visible_windows) {
                    show_main_window(app);
                }
            }
            _ => {}
        });
}

static EXIT_FLUSHING: AtomicBool = AtomicBool::new(false);
static EXIT_FLUSHED: AtomicBool = AtomicBool::new(false);

fn has_in_flight_or_due_sends(state: &AppState) -> bool {
    let now = now_ms();
    let store_busy = state.sending().ok().is_some_and(|store| {
        store
            .pending_buffers()
            .map(|rows| rows.iter().any(|r| r.deadline.unwrap_or(i64::MAX) <= now))
            .unwrap_or(false)
            || store
                .active_sends()
                .map(|rows| {
                    rows.iter()
                        .any(|r| r.status == send_records::Status::Submitting)
                })
                .unwrap_or(false)
    });
    store_busy
        || state
            .outbox
            .list(None)
            .map(|items| items.iter().any(|i| i.sending))
            .unwrap_or(false)
}

fn request_graceful_exit(app: &AppHandle, code: i32) {
    if EXIT_FLUSHED.load(Ordering::Acquire) {
        app.exit(code);
        return;
    }
    if EXIT_FLUSHING.swap(true, Ordering::AcqRel) {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(state) = handle.try_state::<AppState>() {
            sending::flush_due_sends_for_exit(&state, Duration::from_secs(3)).await;
        }
        EXIT_FLUSHED.store(true, Ordering::Release);
        handle.exit(code);
    });
}

/// 关闭主窗口时是否只隐藏：要有托盘图标或 Dock 图标能把窗口找回来。
fn close_hides_window(label: &str, tray: bool, dock: bool) -> bool {
    label == "main" && (tray || dock)
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

    #[test]
    fn supported_links_match_the_frontend_link_policy() {
        for url in [
            "https://example.com/report",
            "HTTP://example.com",
            "mailto:person@example.com",
            "mailto:?to=person@example.com&subject=hi",
            "tel:+8613812345678",
        ] {
            assert!(supported_link(url), "{url}");
        }
        for url in [
            "",
            "https://",
            "mailto:",
            "tel:",
            " https://example.com",
            "https://example.com\n",
            "javascript:alert(1)",
            "file:///tmp/private",
            "about:srcdoc#top",
            "tel:abc",
            "http://tauri.localhost/foo.html",
            "https://TAURI.localhost:443/#top",
            "http://tauri.localhost./",
            "http://a@tauri.localhost/",
        ] {
            assert!(!supported_link(url), "{url}");
        }
    }

    async fn scripted_session(
        replies: Vec<(String, Option<&'static str>)>,
    ) -> async_imap::Session<DuplexStream> {
        let (client, server) = tokio::io::duplex(8192);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut line = String::new();
            for (data, completion) in
                std::iter::once((String::new(), Some("OK login"))).chain(replies)
            {
                line.clear();
                if server.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                let tag = line.split_whitespace().next().unwrap().to_string();
                server.write_all(data.as_bytes()).await.unwrap();
                if let Some(completion) = completion {
                    server
                        .write_all(format!("{tag} {completion}\r\n").as_bytes())
                        .await
                        .unwrap();
                } else {
                    break;
                }
            }
        });
        async_imap::Client::new(client)
            .login("test", "pw")
            .await
            .unwrap()
    }

    fn selected(validity: u32) -> (String, Option<&'static str>) {
        (
            format!("* OK [UIDVALIDITY {validity}] valid\r\n"),
            Some("OK selected"),
        )
    }

    fn body_response(raw: &str) -> String {
        format!(
            "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n* 1 FETCH (UID 1 INTERNALDATE \"02-Jan-2025 03:04:05 +0000\" BODY[] {{{}}}\r\n{raw})\r\n",
            raw.len()
        )
    }

    #[tokio::test]
    async fn manual_download_cannot_reuse_previous_mailbox_generation() {
        let cache = Mutex::new(BodyCache::default());
        cache.lock().unwrap().insert(
            ("a".into(), "INBOX".into(), 7, 1),
            Arc::new(b"old mail".to_vec()),
            0,
        );
        let mut session = scripted_session(vec![
            selected(8),
            (body_response("new mail"), Some("OK fetched")),
        ])
        .await;
        let (raw, date, validity) = read_raw(&mut session, &cache, "a", "INBOX", 1, true, None)
            .await
            .unwrap();
        assert_eq!(raw.as_slice(), b"new mail");
        assert_eq!(validity, 8);
        assert_eq!(date, 1_735_787_045_000);
    }

    #[tokio::test]
    async fn quote_and_attachment_reject_changed_generation_even_with_cached_source() {
        let cache = Mutex::new(BodyCache::default());
        cache.lock().unwrap().insert(
            ("a".into(), "INBOX".into(), 7, 1),
            Arc::new(b"old mail".to_vec()),
            0,
        );
        let mut session = scripted_session(vec![selected(8)]).await;
        let error = read_raw(&mut session, &cache, "a", "INBOX", 1, true, Some(7))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("文件夹已发生变化"));
    }

    #[tokio::test]
    async fn validated_same_generation_can_reuse_cached_body() {
        let cache = Mutex::new(BodyCache::default());
        cache.lock().unwrap().insert(
            ("a".into(), "INBOX".into(), 7, 1),
            Arc::new(b"same mail".to_vec()),
            42,
        );
        let mut session = scripted_session(vec![selected(7)]).await;
        let (raw, date, _) = read_raw(&mut session, &cache, "a", "INBOX", 1, true, Some(7))
            .await
            .unwrap();
        assert_eq!(raw.as_slice(), b"same mail");
        assert_eq!(date, 42);
    }

    #[tokio::test]
    async fn opening_cached_message_reuses_body_and_marks_it_seen() {
        let cache = Mutex::new(BodyCache::default());
        cache.lock().unwrap().insert(
            ("a".into(), "INBOX".into(), 7, 1),
            Arc::new(b"same mail".to_vec()),
            42,
        );
        // A cached normal open must not issue UID FETCH BODY[] again. It still
        // marks the message seen, preserving get_message's existing behavior.
        let mut session =
            scripted_session(vec![selected(7), (String::new(), Some("OK seen"))]).await;
        let (raw, date, validity) = read_raw(&mut session, &cache, "a", "INBOX", 1, false, None)
            .await
            .unwrap();
        assert_eq!(raw.as_slice(), b"same mail");
        assert_eq!(date, 42);
        assert_eq!(validity, 7);
    }

    #[tokio::test]
    async fn mail_read_before_a_restart_opens_from_disk_and_is_still_marked_seen() {
        let dir = tempfile::tempdir().unwrap();
        let disk = || {
            Arc::new(body_store::BodyStore::new(
                dir.path().to_path_buf(),
                body_store::DEFAULT_LIMIT,
            ))
        };
        let cache = Mutex::new(BodyCache::with_disk(disk()));
        let mut session = scripted_session(vec![
            selected(7),
            (body_response("big mail"), Some("OK fetched")),
        ])
        .await;
        read_raw(&mut session, &cache, "a", "INBOX", 1, true, None)
            .await
            .unwrap();
        // 写盘在后台进行
        for _ in 0..200 {
            if disk().get("a", "INBOX", 7, 1).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // 重启：内存缓存是空的，磁盘上的还在。不能再 FETCH，但要补标已读
        let cache = Mutex::new(BodyCache::with_disk(disk()));
        let mut session =
            scripted_session(vec![selected(7), (String::new(), Some("OK seen"))]).await;
        let (raw, date, _) = read_raw(&mut session, &cache, "a", "INBOX", 1, false, None)
            .await
            .unwrap();
        assert_eq!(raw.as_slice(), b"big mail");
        assert_eq!(date, 1_735_787_045_000);
        assert!(
            cache
                .lock()
                .unwrap()
                .get(&("a".into(), "INBOX".into(), 7, 1))
                .is_some()
        );
        // 文件夹重建（UIDVALIDITY 变了）就不能再用
        let mut session = scripted_session(vec![
            selected(8),
            (body_response("other mail"), Some("OK fetched")),
        ])
        .await;
        let (raw, _, _) = read_raw(&mut session, &cache, "a", "INBOX", 1, true, None)
            .await
            .unwrap();
        assert_eq!(raw.as_slice(), b"other mail");
    }

    fn size_response(size: u32) -> (String, Option<&'static str>) {
        (
            format!("* 1 FETCH (UID 1 RFC822.SIZE {size})\r\n"),
            Some("OK sized"),
        )
    }

    #[tokio::test]
    async fn cleanup_revokes_interactive_request_waiting_before_body_download() {
        let root = tempfile::tempdir().unwrap();
        let disk = Arc::new(body_store::BodyStore::new(
            root.path().join("bodies"),
            1_000_000,
        ));
        let ticket = disk.begin_write("a", body_store::CacheOrigin::Interactive);
        let cache = Mutex::new(BodyCache::with_disk(disk.clone()));
        let mut first = scripted_session(vec![
            selected(7),
            (String::new(), Some("BAD unsupported structure")),
        ])
        .await;
        let first = CACHE_WRITE_TICKET
            .scope(
                Some(ticket.clone()),
                read_opened(
                    &mut first,
                    &cache,
                    ("a", "INBOX", 1),
                    true,
                    true,
                    Some(7),
                    |_| {},
                ),
            )
            .await;
        assert!(first.is_err_and(|error| error.downcast_ref::<TextFirstFailed>().is_some()));
        disk.cleanup_with("a", None, chrono::Utc::now().timestamp_millis(), |_| {
            Ok(Default::default())
        })
        .unwrap();
        let mut session = scripted_session(vec![
            selected(7),
            (body_response("body"), Some("OK fetched")),
        ])
        .await;
        let (raw, _, _) = CACHE_WRITE_TICKET
            .scope(
                Some(ticket),
                read_raw(&mut session, &cache, "a", "INBOX", 1, true, Some(7)),
            )
            .await
            .unwrap();
        assert_eq!(
            raw.as_slice(),
            b"body",
            "keep the in-flight reading result usable"
        );
        assert!(
            cache.lock().unwrap().entries.is_empty(),
            "old request cannot refill memory"
        );
        tokio::task::yield_now().await;
        assert!(
            disk.get("a", "INBOX", 7, 1).is_none(),
            "old request cannot refill disk"
        );
    }

    #[tokio::test]
    async fn next_mail_prefetch_honors_cleanup_floor_before_fetching_body() {
        let root = tempfile::tempdir().unwrap();
        let disk = Arc::new(body_store::BodyStore::new(
            root.path().join("bodies"),
            1_000_000,
        ));
        disk.cleanup_with("a", None, chrono::Utc::now().timestamp_millis(), |_| {
            Ok(Default::default())
        })
        .unwrap();
        let cache = Mutex::new(BodyCache::with_disk(disk));
        let metadata = (
            "* 1 FETCH (UID 1 RFC822.SIZE 8 INTERNALDATE \"02-Jan-2025 03:04:05 +0000\")\r\n"
                .into(),
            Some("OK sized"),
        );
        let mut session = scripted_session(vec![selected(7), metadata]).await;
        assert!(
            !prefetch_raw(&mut session, &cache, "a", "INBOX", 1, 1024)
                .await
                .unwrap()
        );
        assert!(cache.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn prefetch_downloads_small_mail_into_the_cache_without_marking_it_seen() {
        let cache = Mutex::new(BodyCache::default());
        let mut session = scripted_session(vec![
            selected(7),
            size_response(8),
            (body_response("next one"), Some("OK fetched")),
        ])
        .await;
        assert!(
            prefetch_raw(&mut session, &cache, "a", "INBOX", 1, 1024)
                .await
                .unwrap()
        );
        let (raw, _) = cache
            .lock()
            .unwrap()
            .get(&("a".into(), "INBOX".into(), 7, 1))
            .unwrap();
        assert_eq!(raw.as_slice(), b"next one");
        // 第二次：已经在缓存里，什么都不下
        let mut session = scripted_session(vec![selected(7)]).await;
        assert!(
            !prefetch_raw(&mut session, &cache, "a", "INBOX", 1, 1024)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn prefetch_skips_large_mail() {
        let cache = Mutex::new(BodyCache::default());
        // 只回 SELECT 和大小；再发 FETCH 原文就会断线报错
        let mut session = scripted_session(vec![selected(7), size_response(5_000_000)]).await;
        assert!(
            !prefetch_raw(&mut session, &cache, "a", "INBOX", 1, 1024)
                .await
                .unwrap()
        );
        assert!(cache.lock().unwrap().entries.is_empty());
    }

    /// 常见的带图通知邮件：正文 HTML + 文字版，后面跟着大图
    const RELATED: &str = r#"((("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "BASE64" 120 2 NIL NIL NIL)("TEXT" "HTML" ("CHARSET" "gbk") NIL NIL "BASE64" 2000 30 NIL NIL NIL) "ALTERNATIVE" ("BOUNDARY" "b2") NIL NIL)("IMAGE" "PNG" ("NAME" "a.png") "<a>" NIL "BASE64" 880000 NIL ("INLINE" ("FILENAME" "a.png")) NIL) "RELATED" ("BOUNDARY" "b1") NIL NIL)"#;

    async fn text_part_of(structure: &str) -> Option<(Vec<u32>, u32)> {
        use futures::TryStreamExt;
        let mut session = scripted_session(vec![(
            format!("* 1 FETCH (UID 1 BODYSTRUCTURE {structure})\r\n"),
            Some("OK fetched"),
        )])
        .await;
        let fetches: Vec<_> = session
            .uid_fetch("1", "(UID BODYSTRUCTURE)")
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
        imap::text_part(fetches[0].bodystructure().unwrap())
    }

    #[tokio::test]
    async fn the_html_body_part_is_found_inside_nested_multiparts() {
        assert_eq!(text_part_of(RELATED).await, Some((vec![1, 2], 2000)));
        // 带附件、只有纯文本
        let mixed = r#"(("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" 300 10 NIL NIL NIL)("APPLICATION" "PDF" ("NAME" "a.pdf") NIL NIL "BASE64" 900000 NIL ("ATTACHMENT" ("FILENAME" "a.pdf")) NIL) "MIXED" ("BOUNDARY" "m") NIL NIL)"#;
        assert_eq!(text_part_of(mixed).await, Some((vec![1], 300)));
        // 作为附件的 HTML 不算正文
        // 没有 Content-Disposition、只带文件名的 HTML 也是附件
        let named = r#"(("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" 300 10 NIL NIL NIL)("TEXT" "HTML" ("NAME" "report.html") NIL NIL "BASE64" 9000 10 NIL NIL NIL) "MIXED" ("BOUNDARY" "m") NIL NIL)"#;
        assert_eq!(text_part_of(named).await, Some((vec![1], 300)));
        let attached = r#"(("TEXT" "HTML" ("CHARSET" "utf-8") NIL NIL "7BIT" 300 10 NIL ("ATTACHMENT" ("FILENAME" "a.html")) NIL)("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" 50 2 NIL NIL NIL) "MIXED" ("BOUNDARY" "m") NIL NIL)"#;
        assert_eq!(text_part_of(attached).await, Some((vec![2], 50)));
        // 单部分邮件、只有附件：没有可单独取的正文
        let single =
            r#"("TEXT" "HTML" ("CHARSET" "utf-8") NIL NIL "BASE64" 900000 30 NIL NIL NIL)"#;
        assert_eq!(text_part_of(single).await, None);
        let only_files = r#"(("IMAGE" "PNG" NIL NIL NIL "BASE64" 900000 NIL NIL NIL) "MIXED" ("BOUNDARY" "m") NIL NIL)"#;
        assert_eq!(text_part_of(only_files).await, None);
    }

    fn structure_response(size: u32, structure: &str) -> (String, Option<&'static str>) {
        (
            format!(
                "* 1 FETCH (UID 1 RFC822.SIZE {size} INTERNALDATE \"02-Jan-2025 03:04:05 +0000\" BODYSTRUCTURE {structure})\r\n"
            ),
            Some("OK fetched"),
        )
    }

    /// 打开邮件，记下推给界面的东西：("size", 大小) 或 ("partial", 主题)
    async fn open_and_watch(
        replies: Vec<(String, Option<&'static str>)>,
        cache: &Mutex<BodyCache>,
        text_first: bool,
    ) -> (Result<(Arc<Vec<u8>>, i64, u32)>, Vec<String>) {
        let (result, events) = open_and_watch_mode(replies, cache, text_first, true).await;
        (
            result.and_then(|opened| match opened {
                OpenedBody::Complete(raw, date, validity) => Ok((raw, date, validity)),
                OpenedBody::Partial(_) => bail!("完整下载不应返回延迟正文"),
            }),
            events,
        )
    }

    async fn open_and_watch_mode(
        replies: Vec<(String, Option<&'static str>)>,
        cache: &Mutex<BodyCache>,
        text_first: bool,
        download_full: bool,
    ) -> (Result<OpenedBody>, Vec<String>) {
        let seen = Mutex::new(Vec::new());
        let mut session = scripted_session(replies).await;
        let r = read_opened(
            &mut session,
            cache,
            ("a", "INBOX", 1),
            text_first,
            download_full,
            None,
            |o| {
                seen.lock().unwrap().push(match o {
                    Opened::Size(n) => format!("size {n}"),
                    Opened::Resumed(n) => format!("resumed {n}"),
                    Opened::Partial(v) => {
                        assert!(v.partial);
                        assert_eq!(v.uid_validity, Some(7));
                        assert_eq!(v.date, 1_735_787_045_000);
                        format!(
                            "partial {} {:?} {}",
                            v.subject,
                            v.size,
                            v.html.unwrap().contains("正文")
                        )
                    }
                })
            },
        )
        .await;
        (r, seen.into_inner().unwrap())
    }

    fn readable_text_response() -> (String, Option<&'static str>) {
        let header = "From: sender@example.test\r\nSubject: talk\r\nDisposition-Notification-To: sender@example.test\r\n\r\n";
        let mime = "Content-Type: text/html; charset=utf-8\r\n\r\n";
        let body = "<p>正文<img src=\"cid:poster\"></p>";
        (
            format!(
                "* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n{header} BODY[1.2.MIME] {{{}}}\r\n{mime} BODY[1.2] {{{}}}\r\n{body})\r\n",
                header.len(),
                mime.len(),
                body.len()
            ),
            Some("OK fetched"),
        )
    }

    #[tokio::test]
    async fn deferred_large_mail_stops_after_text_without_full_cache_or_receipt() {
        let cache = Mutex::new(BodyCache::default());
        // The server closes after the text response: any accidental full FETCH fails.
        let (result, events) = open_and_watch_mode(
            vec![
                selected(7),
                structure_response(9_000_000, RELATED),
                readable_text_response(),
            ],
            &cache,
            true,
            false,
        )
        .await;
        let Ok(OpenedBody::Partial(view)) = result else {
            panic!("a readable large-mail body should complete without fetching attachments");
        };
        assert!(view.partial && view.download_deferred);
        assert!(view.html.as_deref().unwrap().contains("正文"));
        assert_eq!(view.uid_validity, Some(7));
        assert_eq!(view.size, Some(9_000_000));
        assert!(view.receipt_to.is_none());
        assert!(view.attachments.is_empty());
        assert_eq!(events, ["size 9000000"]);
        assert!(cache.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn deferred_open_uses_a_complete_cache_before_fetching_structure() {
        let cache = Mutex::new(BodyCache::default());
        let raw = Arc::new(b"Subject: cached\r\n\r\nComplete cached body".to_vec());
        cache
            .lock()
            .unwrap()
            .insert(("a".into(), "INBOX".into(), 7, 1), raw.clone(), 42);
        let (result, events) = open_and_watch_mode(vec![selected(7)], &cache, true, false).await;
        let Ok(OpenedBody::Complete(found, date, validity)) = result else {
            panic!("a complete cache must not become a deferred view");
        };
        assert_eq!(found.as_ref(), raw.as_ref());
        assert_eq!((date, validity), (42, 7));
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn deferred_open_ignores_unsolicited_flags_before_the_requested_text_fields() {
        let cache = Mutex::new(BodyCache::default());
        let mut structure = structure_response(9_000_000, RELATED);
        let mut text = readable_text_response();
        let flags = "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n";
        structure.0.insert_str(0, flags);
        text.0.insert_str(0, flags);
        let (result, events) =
            open_and_watch_mode(vec![selected(7), structure, text], &cache, true, false).await;
        let Ok(OpenedBody::Partial(view)) = result else {
            panic!("unsolicited flags must not hide the requested body structure or text");
        };
        assert!(view.download_deferred);
        assert!(view.html.as_deref().unwrap().contains("正文"));
        assert_eq!(events, ["size 9000000"]);
        assert!(cache.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn deferred_open_keeps_ordinary_sized_mail_loading_its_images_automatically() {
        let cache = Mutex::new(BodyCache::default());
        let raw = "Subject: ordinary\r\n\r\nComplete body";
        let (result, events) = open_and_watch_mode(
            vec![
                selected(7),
                structure_response(900_000, RELATED),
                readable_text_response(),
                (body_response(raw), Some("OK fetched")),
            ],
            &cache,
            true,
            false,
        )
        .await;
        let Ok(OpenedBody::Complete(found, _, _)) = result else {
            panic!("ordinary mail should keep loading its full content automatically");
        };
        assert_eq!(found.as_slice(), raw.as_bytes());
        assert_eq!(events, ["size 900000", "partial talk Some(900000) true"]);
    }

    #[tokio::test]
    async fn deferred_open_falls_back_to_full_when_no_text_part_is_available() {
        let cache = Mutex::new(BodyCache::default());
        let raw = "Subject: text-only\r\n\r\nComplete body";
        let structure =
            r#"("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" 900000 10 NIL NIL NIL)"#;
        let (result, events) = open_and_watch_mode(
            vec![
                selected(7),
                structure_response(900_000, structure),
                (body_response(raw), Some("OK fetched")),
            ],
            &cache,
            true,
            false,
        )
        .await;
        let Ok(OpenedBody::Complete(found, _, _)) = result else {
            panic!("unavailable partial bodies must retain the complete download fallback");
        };
        assert_eq!(found.as_slice(), raw.as_bytes());
        assert_eq!(events, ["size 900000"]);
    }

    #[tokio::test]
    async fn deferred_open_rejects_changed_generation_before_publishing_text() {
        let cache = Mutex::new(BodyCache::default());
        let mut session = scripted_session(vec![selected(8)]).await;
        let events = Mutex::new(0);
        let result = read_opened(
            &mut session,
            &cache,
            ("a", "INBOX", 1),
            true,
            false,
            Some(7),
            |_| {
                *events.lock().unwrap() += 1;
            },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(*events.lock().unwrap(), 0);
        assert!(cache.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn deferred_open_requires_server_confirmation_of_text_and_structure() {
        for completion in [Some("NO rejected"), Some("BAD rejected"), None] {
            for fail_structure in [true, false] {
                let cache = Mutex::new(BodyCache::default());
                let mut structure = structure_response(9_000_000, RELATED);
                let mut text = readable_text_response();
                let replies = if fail_structure {
                    structure.1 = completion;
                    vec![selected(7), structure]
                } else {
                    text.1 = completion;
                    vec![selected(7), structure, text]
                };
                let (result, events) = open_and_watch_mode(replies, &cache, true, false).await;
                assert!(
                    result.is_err(),
                    "unconfirmed partial data must not be published"
                );
                assert!(events.is_empty());
                assert!(cache.lock().unwrap().entries.is_empty());
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn deferred_text_transfer_can_exceed_the_ordinary_command_timeout() {
        let (client, server) = tokio::io::duplex(8192);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut line = String::new();
            for (index, (data, completion)) in [
                (String::new(), Some("OK login")),
                structure_response(900_000, RELATED),
                readable_text_response(),
            ]
            .into_iter()
            .enumerate()
            {
                line.clear();
                if server.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                let tag = line.split_whitespace().next().unwrap().to_string();
                let bytes = data.as_bytes();
                if index == 2 {
                    let middle = bytes.len() / 2;
                    server.write_all(&bytes[..middle]).await.unwrap();
                    tokio::time::sleep(OP_TIMEOUT + Duration::from_secs(1)).await;
                    server.write_all(&bytes[middle..]).await.unwrap();
                } else {
                    server.write_all(bytes).await.unwrap();
                }
                server
                    .write_all(format!("{tag} {}\r\n", completion.unwrap()).as_bytes())
                    .await
                    .unwrap();
            }
        });
        let mut session = async_imap::Client::new(lanes::Counting::new(client))
            .login("test", "pw")
            .await
            .unwrap();
        session.get_mut().set_download_timeout(true);
        let (_, view) = text_first_view(&mut session, 1, 7).await.unwrap();
        assert!(view.unwrap().html.as_deref().unwrap().contains("正文"));
    }

    #[tokio::test]
    async fn large_mail_shows_its_text_before_the_images_arrive() {
        let cache = Mutex::new(BodyCache::default());
        let header = "From: sender@example.com\r\nSubject: talk\r\nContent-Type: multipart/related; boundary=\"b1\"\r\n\r\n";
        let mime =
            "Content-Type: text/html; charset=gbk\r\nContent-Transfer-Encoding: base64\r\n\r\n";
        let body = "PHA+1f3OxDxpbWcgc3JjPSJjaWQ6YSI+PC9wPg==\r\n";
        let parts = format!(
            "* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n{header} BODY[1.2.MIME] {{{}}}\r\n{mime} BODY[1.2] {{{}}}\r\n{body})\r\n",
            header.len(),
            mime.len(),
            body.len()
        );
        let (r, seen) = open_and_watch(
            vec![
                selected(7),
                structure_response(9_000_000, RELATED),
                (parts, Some("OK fetched")),
                (body_response("whole mail"), Some("OK fetched")),
            ],
            &cache,
            true,
        )
        .await;
        assert_eq!(
            r.unwrap().0.as_slice(),
            b"whole mail",
            "文字版之后照常下整封"
        );
        assert_eq!(seen, ["size 9000000", "partial talk Some(9000000) true"]);
        assert!(
            cache
                .lock()
                .unwrap()
                .get(&("a".into(), "INBOX".into(), 7, 1))
                .is_some()
        );
    }

    #[tokio::test]
    async fn opening_corrupt_cached_body_redownloads_the_same_identity() {
        let cache = Mutex::new(BodyCache::default());
        let key = ("a".into(), "INBOX".into(), 7, 1);
        cache
            .lock()
            .unwrap()
            .insert(key.clone(), Arc::new(vec![0; 4]), 0);
        let healthy = "From: sender@example.test\r\nSubject: repaired\r\n\r\nComplete body";
        let (result, _) = open_and_watch(
            vec![
                selected(7),
                size_response(healthy.len() as u32),
                (body_response(healthy), Some("OK fetched")),
            ],
            &cache,
            false,
        )
        .await;
        assert_eq!(result.unwrap().0.as_slice(), healthy.as_bytes());
        assert_eq!(
            cache.lock().unwrap().get(&key).unwrap().0.as_slice(),
            healthy.as_bytes()
        );
    }

    #[tokio::test]
    async fn failed_redownload_does_not_leave_a_corrupt_disk_hit() {
        let dir = tempfile::tempdir().unwrap();
        let disk = Arc::new(body_store::BodyStore::new(
            dir.path().join("bodies"),
            body_store::DEFAULT_LIMIT,
        ));
        disk.put("a", "INBOX", 7, 1, &[0; 4], 0);
        disk.put(
            "a",
            "INBOX",
            8,
            1,
            b"Subject: other generation\r\n\r\nbody",
            1,
        );
        let cache = Mutex::new(BodyCache::with_disk(disk.clone()));
        let (result, _) = open_and_watch(
            vec![selected(7), (String::new(), Some("NO unavailable"))],
            &cache,
            false,
        )
        .await;
        assert!(result.is_err());
        assert!(
            cache
                .lock()
                .unwrap()
                .get(&("a".into(), "INBOX".into(), 7, 1))
                .is_none()
        );
        assert!(disk.get("a", "INBOX", 7, 1).is_none());
        assert!(disk.get("a", "INBOX", 8, 1).is_some());
    }

    #[tokio::test]
    async fn small_mail_only_reports_its_size_and_cached_mail_costs_one_select() {
        let cache = Mutex::new(BodyCache::default());
        let small = "Subject: small\r\n\r\nsmall";
        let (r, seen) = open_and_watch(
            vec![
                selected(7),
                structure_response(40_000, RELATED),
                (body_response(small), Some("OK fetched")),
            ],
            &cache,
            true,
        )
        .await;
        assert_eq!(r.unwrap().0.as_slice(), small.as_bytes());
        assert_eq!(seen, ["size 40000"]);
        // 已经下载过：只 SELECT 一次，什么都不推
        let (r, seen) = open_and_watch(vec![selected(7)], &cache, true).await;
        assert_eq!(r.unwrap().0.as_slice(), small.as_bytes());
        assert!(seen.is_empty());
    }

    #[tokio::test]
    async fn without_text_first_the_size_still_comes_first() {
        let cache = Mutex::new(BodyCache::default());
        let (r, seen) = open_and_watch(
            vec![
                selected(7),
                size_response(123),
                (body_response("plain"), Some("OK fetched")),
            ],
            &cache,
            false,
        )
        .await;
        assert_eq!(r.unwrap().0.as_slice(), b"plain");
        assert_eq!(seen, ["size 123"]);
    }

    #[tokio::test]
    async fn a_server_that_rejects_bodystructure_is_reported_as_a_text_first_failure() {
        let cache = Mutex::new(BodyCache::default());
        let (r, seen) = open_and_watch(
            vec![selected(7), (String::new(), Some("BAD unsupported"))],
            &cache,
            true,
        )
        .await;
        let e = r.unwrap_err();
        assert!(e.downcast_ref::<TextFirstFailed>().is_some(), "{e:#}");
        assert!(seen.is_empty());
    }

    #[tokio::test]
    async fn reader_requires_confirmed_select_and_fetch_before_caching() {
        for completion in [Some("NO rejected"), Some("BAD rejected"), None] {
            let cache = Mutex::new(BodyCache::default());
            let mut session = scripted_session(vec![(selected(7).0, completion)]).await;
            assert!(
                read_raw(&mut session, &cache, "a", "INBOX", 1, false, None)
                    .await
                    .is_err()
            );
            let mut session =
                scripted_session(vec![selected(7), (body_response("incomplete"), completion)])
                    .await;
            assert!(
                read_raw(&mut session, &cache, "a", "INBOX", 1, false, None)
                    .await
                    .is_err()
            );
            assert!(cache.lock().unwrap().entries.is_empty());
        }
    }

    #[test]
    fn cache_isolated_by_account_folder_and_generation_and_bounded_by_count() {
        let mut cache = BodyCache::default();
        cache.insert(("a".into(), "INBOX".into(), 7, 1), Arc::new(vec![1]), 0);
        for key in [
            ("b", "INBOX", 7, 1),
            ("a", "Sent", 7, 1),
            ("a", "INBOX", 8, 1),
        ] {
            assert!(
                cache
                    .get(&(key.0.into(), key.1.into(), key.2, key.3))
                    .is_none()
            );
        }
        for uid in 2..=31 {
            cache.insert(("a".into(), "INBOX".into(), 7, uid), Arc::new(vec![1]), 0);
        }
        assert_eq!(cache.entries.len(), 30);
        assert_eq!(cache.bytes, 30);
        assert!(cache.get(&("a".into(), "INBOX".into(), 7, 1)).is_none());
    }

    #[test]
    fn receiving_account_removal_blocks_late_memory_cache_inserts() {
        let mut cache = BodyCache::default();
        for epoch in 1..=3 {
            cache.insert(
                (mail_ref::namespace("a", epoch), "INBOX".into(), 7, 1),
                Arc::new(vec![1]),
                0,
            );
        }
        cache.insert(("ab".into(), "INBOX".into(), 7, 1), Arc::new(vec![2]), 0);
        cache.remove_receive_account("a");
        cache.insert(
            (mail_ref::namespace("a", 4), "INBOX".into(), 7, 2),
            Arc::new(vec![3]),
            0,
        );
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.entries[0].0.0, "ab");
        assert_eq!(cache.bytes, 1);
    }

    #[test]
    fn mail_cache_evicts_by_bytes_and_does_not_retain_oversize_mail() {
        let mut cache = BodyCache::default();
        let key = |uid| ("a".into(), "INBOX".into(), 7, uid);
        cache.insert(key(1), Arc::new(vec![0; 33 * 1024 * 1024]), 0);
        cache.insert(key(2), Arc::new(vec![0; 33 * 1024 * 1024]), 0);
        assert!(
            cache.get(&key(1)).is_none(),
            "cache must stay within 64 MiB"
        );
        cache.insert(key(3), Arc::new(vec![0; 65 * 1024 * 1024]), 0);
        assert!(
            cache.get(&key(3)).is_none(),
            "oversize mail must not be retained"
        );
        assert!(cache.get(&key(2)).is_some());
        assert_eq!(cache.bytes, 33 * 1024 * 1024);
        cache.remove_account("a");
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn body_cache_promotes_hits_as_true_lru_and_caches_parsed_views() {
        let cache = Mutex::new(BodyCache::default());
        let key = |uid: u32| ("a".to_string(), "INBOX".to_string(), 7, uid);
        let raw = Arc::new(
            b"From: Alice <alice@example.com>\r\nSubject: Hot View\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello instant view".to_vec(),
        );
        {
            let mut guard = cache.lock().unwrap();
            for uid in 1..=BODY_CACHE_MAX_ENTRIES as u32 {
                guard.insert(key(uid), raw.clone(), 12345);
            }
            // Touch uid 1 so it becomes MRU; inserting uid 31 must evict uid 2 instead of uid 1!
            assert!(guard.get(&key(1)).is_some());
            guard.insert(key(31), raw.clone(), 12345);
            assert!(
                guard.get(&key(1)).is_some(),
                "recently read uid 1 must stay in LRU"
            );
            assert!(
                guard.get(&key(2)).is_none(),
                "coldest uid 2 must be evicted instead"
            );
        }
        let first = parse_or_cached_view(&cache, &key(1), &raw, 12345, 7).unwrap();
        assert_eq!(first.subject, "Hot View");
        assert_eq!(first.uid_validity, Some(7));
        assert!(
            cache.lock().unwrap().get_view(&key(1)).is_some(),
            "parsed MessageView must be cached for <1ms second open"
        );
        // Evicting raw entry must synchronously evict its parsed view.
        cache.lock().unwrap().retain(|(k, _)| k.3 != 1);
        assert!(cache.lock().unwrap().get_view(&key(1)).is_none());
    }

    fn folder(path: &str, role: &str) -> Folder {
        Folder {
            path: path.into(),
            name: path.into(),
            role: role.into(),
        }
    }

    #[test]
    fn move_target_must_exist_and_permanent_delete_requires_confirmed_trash() {
        let folders = vec![
            folder("INBOX", "inbox"),
            folder("Trash", "trash"),
            folder("Work", "other"),
        ];
        assert_eq!(
            resolve_move_target(&folders, "INBOX", "", Some("Work")).unwrap(),
            Some("Work".into())
        );
        assert!(resolve_move_target(&folders, "INBOX", "", Some("missing")).is_err());
        assert!(resolve_move_target(&folders, "INBOX", "", Some("inbox")).is_err());
        assert!(resolve_move_target(&folders, "Trash", "trash", Some("Trash")).is_err());
        assert!(
            resolve_move_target(&folders, "Trash", "trash", None)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            resolve_move_target(&folders, "INBOX", "trash", None).unwrap(),
            Some("Trash".into())
        );
        assert!(resolve_move_target(&[folder("INBOX", "inbox")], "INBOX", "trash", None).is_err());
    }

    #[test]
    fn closing_hides_only_the_main_window_and_only_when_it_can_be_reopened() {
        assert!(
            close_hides_window("main", true, false),
            "有托盘图标时关闭只隐藏"
        );
        assert!(
            close_hides_window("main", false, true),
            "macOS 可以从 Dock 找回"
        );
        assert!(
            !close_hides_window("main", false, false),
            "没有托盘也没有 Dock 时直接退出"
        );
        assert!(!close_hides_window("other", true, true));
    }

    #[test]
    fn scheduled_send_time_must_be_soon_but_not_too_far() {
        let now = now_ms();
        assert!(check_send_at(now + 30 * 1000).is_err(), "不到一分钟");
        assert!(check_send_at(now + 2 * MINUTE_MS).is_ok());
        assert!(check_send_at(now + 400 * 24 * 60 * MINUTE_MS).is_err());
    }

    #[test]
    fn hidden_launch_flag_is_recognised() {
        assert!(launched_hidden(
            ["mailbeacon", "--hidden"].map(String::from)
        ));
        assert!(!launched_hidden(["mailbeacon"].map(String::from)));
    }

    #[test]
    fn main_window_visibility_transitions_reopen_and_snapshot_serialization() {
        // 1. Snapshot serializes window_visible as camelCase windowVisible
        let snap_hidden = Snapshot {
            accounts: vec![],
            live: HashMap::new(),
            auto_downloads: HashMap::new(),
            bulk_downloads: HashMap::new(),
            window_visible: false,
        };
        let v = serde_json::to_value(&snap_hidden).unwrap();
        assert_eq!(v["windowVisible"], serde_json::json!(false));
        let snap_visible = Snapshot {
            window_visible: true,
            ..snap_hidden
        };
        assert_eq!(
            serde_json::to_value(&snap_visible).unwrap()["windowVisible"],
            serde_json::json!(true)
        );

        // 2. Event payload serializes as { "visible": bool }
        assert_eq!(
            serde_json::to_value(MainWindowVisibilityPayload { visible: false }).unwrap(),
            serde_json::json!({ "visible": false })
        );
        assert_eq!(
            serde_json::to_value(MainWindowVisibilityPayload { visible: true }).unwrap(),
            serde_json::json!({ "visible": true })
        );

        // 3. AtomicBool visibility transitions & Focused(true) recovery (Cmd+H / Cmd+Tab)
        let visible = AtomicBool::new(true);
        set_main_window_visibility(&visible, false);
        assert!(!visible.load(Ordering::Acquire));

        assert!(
            !recover_main_window_visibility_on_focus(&visible, "main", false),
            "unfocus must not recover visibility"
        );
        assert!(!visible.load(Ordering::Acquire));

        assert!(
            !recover_main_window_visibility_on_focus(&visible, "about", true),
            "focusing about window must not mark main window visible"
        );
        assert!(!visible.load(Ordering::Acquire));

        assert!(
            recover_main_window_visibility_on_focus(&visible, "main", true),
            "focusing main while marked hidden must recover visibility and request emit"
        );
        assert!(visible.load(Ordering::Acquire));

        assert!(
            !recover_main_window_visibility_on_focus(&visible, "main", true),
            "focusing main while already visible must not re-emit"
        );

        // 4. Dock Reopen must restore main whenever main is hidden OR no windows are visible
        assert!(
            should_reopen_main_window(false, true),
            "Dock reopen must show main even when about window is visible"
        );
        assert!(should_reopen_main_window(false, false));
        assert!(
            should_reopen_main_window(true, false),
            "Dock reopen must restore main after Cmd+H"
        );
        assert!(!should_reopen_main_window(true, true));
    }

    #[test]
    fn successful_move_removes_live_inbox_entries_and_unread_count() {
        let make = |uid, seen| Summary {
            account_id: "a".into(),
            folder: "INBOX".into(),
            uid,
            from_name: String::new(),
            from_addr: String::new(),
            to: String::new(),
            subject: String::new(),
            date: 0,
            seen,
            flagged: false,
            attachment: false,
            recipients: Vec::new(),
            ..Default::default()
        };
        let mut live = Live {
            unread: 5,
            inbox: vec![make(1, false), make(2, true), make(3, false)],
            ..Default::default()
        };
        remove_moved_inbox(&mut live, &[1, 2]);
        assert_eq!(
            live.inbox.iter().map(|m| m.uid).collect::<Vec<_>>(),
            vec![3]
        );
        assert_eq!(live.unread, 4);
    }

    #[test]
    fn open_with_app_uses_bundle_name() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Demo Editor.app");
        std::fs::create_dir(&app).unwrap();
        let entry = open_with_app(&app).unwrap();
        assert_eq!(entry.name, "Demo Editor");
        assert!(entry.path.ends_with("Demo Editor.app"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn open_with_app_uses_display_name_instead_of_bundle_filename() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("internal_editor_mac.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), br#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.mailbeacon.display-name</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleDisplayName</key><string>Friendly Editor</string><key>CFBundleName</key><string>Internal</string></dict></plist>"#).unwrap();
        let entry = open_with_app(&app).unwrap();
        assert_eq!(entry.name, "Friendly Editor");
    }

    #[test]
    fn open_with_app_rejects_invalid_paths_and_exposes_optional_icon_metadata() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open_with_app(&dir.path().join("missing.app")).is_none());
        let app = dir.path().join("Fallback.app");
        std::fs::create_dir(&app).unwrap();
        let value = serde_json::to_value(open_with_app(&app).unwrap()).unwrap();
        assert!(value.get("icon").is_some());
        assert_eq!(value["isDefault"], false);
    }

    #[test]
    fn mac_app_choice_must_be_an_app_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Demo.app");
        std::fs::create_dir(&app).unwrap();
        assert!(is_mac_app(&app));
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, b"x").unwrap();
        assert!(!is_mac_app(&file), "普通文件不是应用");
        assert!(!is_mac_app(&dir.path().join("missing.app")));
    }

    #[test]
    fn saving_the_same_attachment_twice_does_not_create_copies() {
        let dir = tempfile::tempdir().unwrap();
        let first =
            save_attachment_file(dir.path().to_path_buf(), "手册.pdf", b"pdf-bytes").unwrap();
        let again =
            save_attachment_file(dir.path().to_path_buf(), "手册.pdf", b"pdf-bytes").unwrap();
        assert_eq!(first, again, "同名同内容直接复用，不再生成 (2)");
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(files.len(), 1);

        // 同名但内容不同的另一个附件不能被覆盖，也不能复用
        let other =
            save_attachment_file(dir.path().to_path_buf(), "手册.pdf", b"other-bytes").unwrap();
        assert_ne!(other, first);
        assert!(other.to_string_lossy().contains("(2)"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn attachment_cache_file_names_are_safe() {
        // 正常附件名原样保留，不能加 uid 之类的后缀/前缀
        assert_eq!(
            safe_file_name("优维科技员工手册UW-HR-2024-005-A5.0.pdf"),
            "优维科技员工手册UW-HR-2024-005-A5.0.pdf"
        );
        assert_eq!(safe_file_name("../x/y:z.pdf"), ".._x_y_z.pdf");
        assert_eq!(safe_file_name("   "), "附件");

        // 超长名字按字节截断，扩展名要留着
        let long = format!("{}.pdf", "很长的名字".repeat(40));
        let fitted = safe_file_name(&long);
        assert!(fitted.len() <= 200, "{}", fitted.len());
        assert!(fitted.ends_with(".pdf"));
    }

    #[test]
    fn inline_data_image_lands_in_private_deduped_store_and_cleans_up() {
        let root = tempfile::tempdir().unwrap();
        let bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        let path1 =
            materialize_inline_image(root.path(), "png", bytes).expect("write private image");
        let path2 =
            materialize_inline_image(root.path(), "png", bytes).expect("dedup private image");
        assert_eq!(path1, path2, "SHA-256 content-addressed deduplication");
        assert!(path1.starts_with(root.path().join("inline-images")));
        assert!(path1.extension().is_some_and(|e| e == "png"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(root.path().join("inline-images"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = std::fs::metadata(&path1).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
        let report = cache_cleanup::cleanup_inline_images(root.path(), None);
        assert_eq!(report.removed_count, 1);
        assert!(!path1.exists());
    }

    #[tokio::test]
    async fn inline_image_payload_and_save_handle_collisions_extensions_and_bad_schemes() {
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "",
            "http://127.0.0.1/a.png",
        ] {
            assert!(
                resolve_inline_image_payload(bad, None).await.is_err(),
                "must reject {bad}"
            );
        }
        assert_eq!(
            image_ext_for(
                "image/jpeg; charset=utf-8",
                "https://example.com/img",
                b"raw"
            ),
            "jpg"
        );
        assert_eq!(
            image_ext_for(
                "application/octet-stream",
                "https://mmbiz.qpic.cn/mmbiz/x/640?wx_fmt=webp",
                b"raw"
            ),
            "webp"
        );
        assert_eq!(
            image_ext_for("image/avif", "https://example.com/a", b"raw"),
            "avif"
        );
        assert_eq!(
            image_ext_for(
                "image/svg+xml; charset=utf-8",
                "https://example.com/a",
                b"<svg></svg>"
            ),
            "svg"
        );

        let dl = tempfile::tempdir().unwrap();
        let png = b"\x89PNG\r\n\x1a\n";
        let first = save_inline_image_to_dir(
            dl.path(),
            None,
            "data:image/png;base64,iVBORw0KGgo=",
            "image/png",
            "png",
            png,
        )
        .unwrap();
        let second = save_inline_image_to_dir(
            dl.path(),
            None,
            "data:image/png;base64,iVBORw0KGgo=",
            "image/png",
            "png",
            png,
        )
        .unwrap();
        let third = save_inline_image_to_dir(
            dl.path(),
            Some("发票二维码"),
            "https://example.com/qr",
            "image/png",
            "png",
            png,
        )
        .unwrap();
        assert_eq!(first.file_name().unwrap().to_str(), Some("image.png"));
        assert_eq!(second.file_name().unwrap().to_str(), Some("image (1).png"));
        assert_eq!(third.file_name().unwrap().to_str(), Some("发票二维码.png"));

        let dto = FetchedMailImage {
            data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
            mime: "image/png".into(),
        };
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["dataUrl"], "data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(json["mime"], "image/png");
    }

    /// 下载目录里存着 UID 1、2 的缓存（内存和磁盘缓存都是空的）
    fn with_downloads(dir: &std::path::Path) -> (Mutex<BodyCache>, Arc<body_store::BodyStore>) {
        let auto = dir.join("downloads");
        std::fs::create_dir(&auto).unwrap();
        for uid in [1, 2] {
            let cp = auto_download::Checkpoint {
                uid_validity: 7,
                last_uid: uid,
            };
            let raw = format!("Subject: Saved {uid}\r\nFrom: a@example.com\r\n\r\nsaved");
            auto_download::save_atomic(&auto, "a", cp, uid, raw.as_bytes()).unwrap();
        }
        let archives = Arc::new(archive_source::ArchiveSource::default());
        archives.set_dirs("a", Some(auto), vec![]);
        let disk = Arc::new(body_store::BodyStore::new(
            dir.join("bodies"),
            body_store::DEFAULT_LIMIT,
        ));
        let mut cache = BodyCache::with_disk(disk.clone());
        cache.archives = Some(archives);
        (Mutex::new(cache), disk)
    }

    #[tokio::test]
    async fn cached_body_falls_back_to_downloaded_mail() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, disk) = with_downloads(dir.path());
        let key = |uid| ("a".to_string(), "INBOX".to_string(), 7, uid);
        // 不连服务器（秒开、附件、引用的快路径都只调这个）
        let (raw, date) = cached_body(&cache, &key(1)).await.unwrap();
        assert!(raw.starts_with(b"Subject: Saved 1"));
        assert!(date > 0);
        // 磁盘缓存里有同一封时用缓存的
        disk.put("a", "INBOX", 7, 2, b"Subject: cached\r\n\r\nx", 5);
        assert_eq!(
            cached_body(&cache, &key(2)).await.unwrap().0.as_slice(),
            b"Subject: cached\r\n\r\nx"
        );
        assert!(cached_body(&cache, &key(3)).await.is_none());
        let other = ("a".to_string(), "INBOX".to_string(), 8, 1);
        assert!(cached_body(&cache, &other).await.is_none());
    }

    #[tokio::test]
    async fn corrupt_cache_eviction_keeps_the_user_downloaded_original() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, disk) = with_downloads(dir.path());
        let key = ("a".to_string(), "INBOX".to_string(), 7, 1);
        let archived = cached_body(&cache, &key).await.unwrap().0;
        let damaged = Arc::new(vec![0; 4]);
        disk.put("a", "INBOX", 7, 1, &damaged, 0);
        cache
            .lock()
            .unwrap()
            .insert(key.clone(), damaged.clone(), 0);
        forget_corrupt_body(&cache, &key, damaged).await;
        assert!(disk.get("a", "INBOX", 7, 1).is_none());
        assert_eq!(
            cached_body(&cache, &key).await.unwrap().0.as_slice(),
            archived.as_slice()
        );
    }

    #[tokio::test]
    async fn opening_a_downloaded_mail_needs_only_select() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _disk) = with_downloads(dir.path());
        // 只回 SELECT：再问大小或下载原文就会断线报错
        let (r, seen) = open_and_watch(vec![selected(7)], &cache, true).await;
        let (raw, _, validity) = r.unwrap();
        assert!(raw.starts_with(b"Subject: Saved 1"));
        assert_eq!(validity, 7);
        assert!(seen.is_empty());
    }

    #[tokio::test]
    async fn downloaded_mail_goes_to_memory_cache_only() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, disk) = with_downloads(dir.path());
        let key = ("a".to_string(), "INBOX".to_string(), 7, 1);
        cached_body(&cache, &key).await.unwrap();
        assert!(cache.lock().unwrap().get(&key).is_some());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(disk.get("a", "INBOX", 7, 1).is_none());
        assert_eq!(disk.usage("a"), (0, 0));
    }

    #[tokio::test]
    async fn quote_and_attachment_paths_use_downloaded_mail() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _disk) = with_downloads(dir.path());
        let mut session = scripted_session(vec![selected(7)]).await;
        let (raw, _, _) = read_raw(&mut session, &cache, "a", "INBOX", 2, true, Some(7))
            .await
            .unwrap();
        assert!(raw.starts_with(b"Subject: Saved 2"));
    }

    #[tokio::test]
    async fn prefetch_skips_downloaded_mail() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _disk) = with_downloads(dir.path());
        let mut session = scripted_session(vec![selected(7)]).await;
        assert!(
            !prefetch_raw(&mut session, &cache, "a", "INBOX", 1, 1024)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn opening_a_downloaded_mail_still_marks_it_seen() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _disk) = with_downloads(dir.path());
        let mut session =
            scripted_session(vec![selected(7), (String::new(), Some("OK stored"))]).await;
        let (raw, _, _) = read_raw(&mut session, &cache, "a", "INBOX", 1, false, None)
            .await
            .unwrap();
        assert!(raw.starts_with(b"Subject: Saved 1"));
        // 脚本只有 SELECT 和一条「OK stored」：没发 STORE 的话，下面这条 NOOP 会拿到那条回应而成功
        assert!(session.noop().await.is_err(), "命中下载的邮件也要补标已读");
    }
}

#[cfg(test)]
#[path = "offline_tests.rs"]
mod offline_tests;

#[cfg(test)]
mod qq_login_diagnostic;

#[cfg(test)]
mod list_index_refresh_tests {
    use super::*;

    #[tokio::test]
    async fn an_empty_remote_page_still_retires_the_previous_mailbox_generation() {
        let index = search_index::SearchIndex::in_memory().unwrap();
        index.record_snapshot("a", "INBOX", 7).unwrap();
        index
            .upsert_summaries(
                "a",
                "INBOX",
                7,
                &[Summary {
                    account_id: "a".into(),
                    folder: "INBOX".into(),
                    uid: 42,
                    uid_validity: 7,
                    ..Default::default()
                }],
            )
            .unwrap();
        let server = test_imap::state("IMAP4rev1 UIDPLUS", &[("INBOX", 8)]);
        let mut session = test_imap::session(server).await;
        assert_eq!(
            select_list_snapshot(&mut session, Some(&index), "a", "INBOX")
                .await
                .unwrap(),
            8
        );
        let (uids, more) = imap::page_uids_matching_limited(&mut session, "", None, 40)
            .await
            .unwrap();
        assert!(uids.is_empty());
        assert!(!more);
        assert_eq!(index.folder_validity("a", "INBOX").unwrap(), Some(8));
        assert_eq!(index.progress("a", "INBOX").unwrap().indexed, 0);
        let page = serde_json::to_value(MessagePage::remote(Vec::new(), false, 8)).unwrap();
        assert_eq!(page["uidValidity"], 8);
        assert_eq!(page["items"], serde_json::json!([]));
        assert!(
            serde_json::to_value(MessagePage::whole(Vec::new()))
                .unwrap()
                .get("uidValidity")
                .is_none()
        );
    }

    #[test]
    fn persisted_incomplete_or_inconsistent_headers_require_rebuilding() {
        for (indexed, total) in [(2720, 0), (100, 2720), (2720, 2719)] {
            assert!(!list_headers_ready(&search_index::Progress {
                indexed,
                total,
                ..Default::default()
            }));
        }
        assert!(list_headers_ready(&search_index::Progress {
            indexed: 2720,
            total: 2720,
            complete: false,
            ..Default::default()
        }));
    }

    #[test]
    fn header_rebuild_failure_is_reported_without_changing_success_events() {
        let failed = serde_json::to_value(Event::ListIndex {
            account_id: "a",
            folder: "INBOX",
            error: Some("连接超时"),
        })
        .unwrap();
        assert_eq!(failed["type"], "listIndex");
        assert_eq!(failed["error"], "连接超时");
        let ready = serde_json::to_value(Event::ListIndex {
            account_id: "a",
            folder: "INBOX",
            error: None,
        })
        .unwrap();
        assert!(ready.get("error").is_none());
    }

    #[test]
    fn ordinary_incomplete_folder_waits_for_the_shared_header_worker() {
        let running = AtomicBool::new(false);
        let mut jobs = HashMap::new();
        assert!(claim_list_index(
            &mut jobs,
            &running,
            "a|Archive",
            "a",
            "Archive",
            false
        ));
        assert!(!claim_list_index(
            &mut jobs, &running, "a|INBOX", "a", "INBOX", false
        ));
        assert!(
            jobs.get("a|INBOX").is_some_and(|job| job.refresh_pending),
            "an incomplete inbox must remain queued instead of losing its recovery request"
        );
    }

    #[test]
    fn repeated_ordinary_inbox_loads_do_not_queue_a_duplicate_active_pass() {
        let running = AtomicBool::new(false);
        let mut jobs = HashMap::new();
        assert!(claim_list_index(
            &mut jobs, &running, "a|INBOX", "a", "INBOX", false
        ));
        assert!(!claim_list_index(
            &mut jobs, &running, "a|INBOX", "a", "INBOX", false
        ));
        assert!(!jobs["a|INBOX"].refresh_pending);
    }

    #[test]
    fn a_failed_inbox_rebuild_can_retry_without_the_success_cooldown() {
        let running = AtomicBool::new(false);
        let mut jobs = HashMap::new();
        assert!(claim_list_index(
            &mut jobs, &running, "a|INBOX", "a", "INBOX", false
        ));
        finish_list_index(&mut jobs, &running, "a|INBOX", false);
        assert!(!running.load(Ordering::SeqCst));
        assert!(!claim_list_index(
            &mut jobs, &running, "a|INBOX", "a", "INBOX", false
        ));
        jobs.get_mut("a|INBOX").unwrap().started = Some(Instant::now() - Duration::from_secs(31));
        assert!(claim_list_index(
            &mut jobs, &running, "a|INBOX", "a", "INBOX", false
        ));
        finish_list_index(&mut jobs, &running, "a|INBOX", true);
        jobs.get_mut("a|INBOX").unwrap().started = Some(Instant::now() - Duration::from_secs(31));
        assert!(!claim_list_index(
            &mut jobs, &running, "a|INBOX", "a", "INBOX", false
        ));
        assert!(!running.load(Ordering::SeqCst));
    }

    #[test]
    fn explicit_refresh_waits_for_another_folder_and_ignores_recent_attempt_cooldown() {
        let running = AtomicBool::new(false);
        let mut jobs = HashMap::new();
        assert!(claim_list_index(
            &mut jobs,
            &running,
            "a|Archive",
            "a",
            "Archive",
            false
        ));
        assert!(!claim_list_index(
            &mut jobs, &running, "a|Trash", "a", "Trash", true
        ));
        assert!(jobs["a|Trash"].refresh_pending);
        running.store(false, Ordering::SeqCst);
        assert!(claim_list_index(
            &mut jobs, &running, "a|Trash", "a", "Trash", true
        ));
        assert!(!jobs["a|Trash"].refresh_pending);
        // Refreshing the same folder while it is running queues one follow-up.
        assert!(!claim_list_index(
            &mut jobs, &running, "a|Trash", "a", "Trash", true
        ));
        assert!(!claim_list_index(
            &mut jobs, &running, "a|Trash", "a", "Trash", true
        ));
        assert_eq!(jobs.values().filter(|job| job.refresh_pending).count(), 1);
        running.store(false, Ordering::SeqCst);
        assert!(claim_list_index(
            &mut jobs, &running, "a|Trash", "a", "Trash", true
        ));
        running.store(false, Ordering::SeqCst);
        assert!(!claim_list_index(
            &mut jobs, &running, "a|Trash", "a", "Trash", false
        ));
        assert!(!running.load(Ordering::SeqCst));
    }
}

#[cfg(test)]
mod local_preview_tests {
    use super::*;

    #[test]
    fn stale_preview_requests_are_rejected_against_known_mailbox_identity() {
        assert!(validate_preview_validity(Some(7), Some(8), Some(8)).is_err());
        assert!(validate_preview_validity(Some(7), Some(8), Some(7)).is_err());
        assert!(validate_preview_validity(Some(0), Some(7), Some(7)).is_err());
        assert_eq!(
            validate_preview_validity(Some(8), Some(8), Some(7)).unwrap(),
            Some(8)
        );
        assert_eq!(
            validate_preview_validity(Some(7), Some(7), Some(7)).unwrap(),
            Some(7)
        );
        assert_eq!(
            validate_preview_validity(None, Some(7), None).unwrap(),
            Some(7)
        );
        assert_eq!(validate_preview_validity(None, None, None).unwrap(), None);
    }

    #[tokio::test]
    async fn cached_previews_preserve_text_and_only_request_missing_uids() {
        let cache = Mutex::new(BodyCache::default());
        cache.lock().unwrap().insert(
            ("a".into(), "INBOX".into(), 7, 42),
            Arc::new(b"Subject: Saved\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello Cached Mail\r\nNext line".to_vec()),
            0,
        );
        let (found, missing) = cached_list_previews(&cache, "a", "INBOX", 7, &[42, 43]).await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].uid, 42);
        assert_eq!(found[0].text, "Hello Cached Mail Next line");
        assert_eq!(missing, vec![43]);
    }

    #[tokio::test]
    async fn preview_cache_never_reuses_another_mailbox_or_receive_generation() {
        let cache = Mutex::new(BodyCache::default());
        cache.lock().unwrap().insert(
            ("a".into(), "INBOX".into(), 7, 42),
            Arc::new(b"Subject: Old\r\n\r\nOld generation".to_vec()),
            0,
        );
        for (storage, folder, validity) in [
            ("a".to_owned(), "INBOX", 8),
            (mail_ref::namespace("a", 2), "INBOX", 7),
            ("a".to_owned(), "Archive", 7),
        ] {
            let (found, missing) =
                cached_list_previews(&cache, &storage, folder, validity, &[42]).await;
            assert!(found.is_empty());
            assert_eq!(missing, vec![42]);
        }
    }

    #[tokio::test]
    async fn cross_slice_prefix_previews_weighted_lru_and_singleflight_join() {
        let dir = tempfile::tempdir().unwrap();
        let disk = Arc::new(body_store::BodyStore::new(
            dir.path().join("bodies"),
            10 * 1024 * 1024,
        ));
        let index = Arc::new(search_index::SearchIndex::in_memory().unwrap());
        let storage = mail_ref::namespace("acct1", 1);

        // 1. 16 KiB read_prefix extracts preview from large disk body without polluting memory BodyCache
        let mut big_eml =
            b"Subject: Large Prefix\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nFast prefix summary\r\n"
                .to_vec();
        big_eml.extend(std::iter::repeat_n(b'X', 256 * 1024));
        disk.put(&storage, "INBOX", 9, 101, &big_eml, 1_700_000_000_000);

        let cache = Mutex::new(BodyCache {
            search_index: Some(index.clone()),
            ..BodyCache::with_disk(disk.clone())
        });
        let (previews, missing) =
            cached_list_previews(&cache, &storage, "INBOX", 9, &[101, 102]).await;
        assert_eq!(previews.len(), 1);
        assert_eq!(previews[0].uid, 101);
        assert!(previews[0].text.starts_with("Fast prefix summary"));
        assert_eq!(missing, vec![102]);
        assert!(
            cache.lock().unwrap().entries.is_empty(),
            "list preview prefix read must not load full bodies into memory BodyCache"
        );

        // 2. SearchIndex::important_flags_by_folder_hash + BodyStore::prune_weighted protects starred & unread
        let mk_summary = |uid: u32, seen: bool, flagged: bool| Summary {
            account_id: "acct1".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid,
            uid_validity: 9,
            subject: format!("M{uid}"),
            from_name: "Alice".into(),
            from_addr: "alice@example.com".into(),
            to: "bob@example.com".into(),
            recipients: vec!["bob@example.com".into()],
            date: 1_700_000_000_000,
            seen,
            flagged,
            attachment: false,
            message_id: format!("<m{uid}@example.com>"),
            in_reply_to: String::new(),
            references: Vec::new(),
            ..Default::default()
        };
        index.record_snapshot(&storage, "INBOX", 9).unwrap();
        index
            .upsert_summaries(
                &storage,
                "INBOX",
                9,
                &[
                    mk_summary(1, false, true),  // Starred (oldest mtime) -> must survive
                    mk_summary(2, true, false),  // Read -> evicted first
                    mk_summary(3, false, false), // Unread -> protected above read
                ],
            )
            .unwrap();
        let payload = vec![b'A'; 4096];
        disk.put_aged(&storage, "INBOX", 9, 1, &payload, 1_000);
        disk.put_aged(&storage, "INBOX", 9, 2, &payload, 2_000);
        disk.put_aged(&storage, "INBOX", 9, 3, &payload, 1_500);
        let flags_map = index.important_flags_by_folder_hash(&storage);
        disk.prune_weighted(&storage, None, 9_000, |fh, v, u| {
            flags_map
                .get(&(fh.to_string(), v, u))
                .copied()
                .unwrap_or((true, false))
        });
        assert!(disk.contains(&storage, "INBOX", 9, 1), "starred preserved");
        assert!(disk.contains(&storage, "INBOX", 9, 3), "unread preserved");
        assert!(
            !disk.contains(&storage, "INBOX", 9, 2),
            "read evicted first"
        );

        // 3. BodySingleflight::join_if_in_flight promotes background leader and streams resumed progress
        assert!(
            disk.singleflight()
                .join_if_in_flight(&storage, "INBOX", 9, 777, true)
                .is_none()
        );
        let body_download::FlightRole::Leader(leader) = disk
            .singleflight()
            .acquire(&storage, "INBOX", 9, 777, false)
        else {
            panic!("expected leader");
        };
        assert!(!leader.is_promoted());
        leader.report_progress(65_536, Some(131_072), 65_536);
        let follower = disk
            .singleflight()
            .join_if_in_flight(&storage, "INBOX", 9, 777, true)
            .expect("join active flight");
        assert!(
            leader.is_promoted(),
            "interactive join promotes background flight"
        );
        let finish_handle = tokio::spawn(async move {
            tokio::task::yield_now().await;
            leader
                .finish(Ok((b"Subject: Joined\r\n\r\nJoined body".to_vec(), 42_000)))
                .unwrap()
        });
        let mut observed_resumed = 0;
        let (joined_raw, joined_date) = follower
            .wait_with_progress(|p| observed_resumed = p.resumed)
            .await
            .unwrap();
        let _ = finish_handle.await.unwrap();
        assert_eq!(observed_resumed, 65_536);
        assert_eq!(joined_date, 42_000);
        assert!(joined_raw.starts_with(b"Subject: Joined"));
    }

    #[test]
    fn set_badge_deduplicates_unchanged_counts_and_formats_tooltip() {
        let last = AtomicI64::new(-1);
        assert!(should_apply_badge(&last, 0));
        assert!(!should_apply_badge(&last, 0));
        assert!(!should_apply_badge(&last, -5));
        assert!(should_apply_badge(&last, 3));
        assert!(!should_apply_badge(&last, 3));
        assert!(should_apply_badge(&last, 0));
        assert_eq!(badge_tooltip(0), "MailBeacon");
        assert_eq!(badge_tooltip(-1), "MailBeacon");
        assert_eq!(badge_tooltip(7), "MailBeacon · 7 封未读");
    }

    #[test]
    fn record_live_event_caps_inbox_and_updates_flags_in_linear_time() {
        let mut live: HashMap<String, Live> = HashMap::new();
        let make_msg = |uid: u32, gm: Option<&str>| Summary {
            account_id: "a1".into(),
            folder: "INBOX".into(),
            uid,
            gm_msgid: gm.map(str::to_string),
            ..Summary::default()
        };

        let initial: Vec<Summary> = (1..=150).rev().map(|u| make_msg(u, None)).collect();
        record_live_event(
            &mut live,
            &Event::Inbox {
                account_id: "a1",
                messages: initial,
                flags_revision: Some(1),
            },
        );
        assert_eq!(live["a1"].inbox.len(), 150);

        // Prepending 100 new messages (including overlapping UID 150) deduplicates and caps at 200.
        let arrivals: Vec<Summary> = (150..=249)
            .rev()
            .map(|u| make_msg(u, (u == 249).then_some("gm-249")))
            .collect();
        record_live_event(
            &mut live,
            &Event::NewMail {
                account_id: "a1",
                messages: arrivals,
                flags_revision: Some(2),
            },
        );
        assert_eq!(live["a1"].inbox.len(), LIVE_INBOX_CAP);
        assert_eq!(live["a1"].inbox[0].uid, 249);
        assert_eq!(
            live["a1"].inbox.iter().filter(|m| m.uid == 150).count(),
            1,
            "overlapping UID must not duplicate"
        );

        // Non-partial INBOX flags expunge missing UIDs >= min_uid and update matching UIDs.
        record_live_event(
            &mut live,
            &Event::Flags {
                account_id: "a1",
                folder: "INBOX",
                uid_validity: 7,
                flags_revision: Some(3),
                min_uid: 248,
                items: vec![imap::FlagState {
                    uid: 249,
                    seen: true,
                    flagged: true,
                    gm_msgid: Some("gm-249".into()),
                    gm_labels: Some(vec!["\\Inbox".into(), "\\Starred".into()]),
                }],
                partial: false,
            },
        );
        assert!(live["a1"].inbox.iter().all(|m| m.uid != 248));
        let top = &live["a1"].inbox[0];
        assert_eq!(top.uid, 249);
        assert!(top.seen && top.flagged);
        assert_eq!(top.gm_labels, vec!["\\Inbox", "\\Starred"]);

        // Non-INBOX partial sibling flags update matching gm_msgid without expunging INBOX rows.
        let count_before = live["a1"].inbox.len();
        record_live_event(
            &mut live,
            &Event::Flags {
                account_id: "a1",
                folder: "[Gmail]/All Mail",
                uid_validity: 9,
                flags_revision: Some(4),
                min_uid: 999,
                items: vec![imap::FlagState {
                    uid: 999,
                    seen: false,
                    flagged: false,
                    gm_msgid: Some("gm-249".into()),
                    gm_labels: Some(vec!["\\Inbox".into()]),
                }],
                partial: true,
            },
        );
        assert_eq!(live["a1"].inbox.len(), count_before);
        let top = &live["a1"].inbox[0];
        assert!(!top.seen && !top.flagged);
        assert_eq!(top.gm_labels, vec!["\\Inbox"]);
    }
}
