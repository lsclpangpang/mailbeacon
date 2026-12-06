//! 每个账号受预算管控的按需 IMAP 连接通道：
//! - 命令连接（`cmd`）：双优先级队列（`Interactive` 抢占 `Low`），界面翻页与增删改标记优先于摘要拉取和后台回写；
//! - 读信连接（`reader`）：下载邮件原文，大邮件不挡住翻页，换信时异步快超时 `LOGOUT` 释放服务端槽位；
//! - 后台连接（`bg`）：侧栏计数、辅助同步等共享复用，空闲 30s 自动 `LOGOUT` 释放，配合单账号后台预算信号量防止 10+ 并发连接触发风控。

use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{self, Poll},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, anyhow};
use async_imap::Session;
use futures::future::BoxFuture;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{OwnedMutexGuard, OwnedSemaphorePermit, Semaphore, oneshot},
    time::timeout,
};

use crate::{
    download_protocol::{self, ArchiveData},
    imap,
};

/// IMAP 连接底下的字节流
pub trait Stream: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send> Stream for T {}

/// 服务器拒绝再开一条连接（连接数超限等）以后，这么久内读信都走命令连接
const READER_RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// 网络问题导致读信连接没开出来：过一会儿就再试
const READER_RETRY_AFTER_NETWORK: Duration = Duration::from_secs(60);
/// 墙上时钟空闲超过这么久先发 3 秒 NOOP 探活（macOS 休眠期间 Instant 停走，必须用 SystemTime）
const PROBE_IDLE_AFTER: Duration = Duration::from_secs(45);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// 共享后台连接空闲这么久自动 LOGOUT 释放服务端连接槽位
pub const BG_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// 丢弃旧连接或空闲后台连接时尽力发送 LOGOUT 的快速超时
const FAST_LOGOUT_TIMEOUT: Duration = Duration::from_millis(1500);
/// 单账号后台并发连接预算（1 条共享 bg 槽 + 1 条长周期索引槽，避免多任务叠加突破邮箱限制）
const ACCOUNT_BG_CONCURRENCY: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedMailbox {
    pub folder: String,
    pub uid_validity: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmdPriority {
    /// 用户显式触发的列表加载、文件夹创建、标记/移动/删除等高优交互
    Interactive,
    /// 列表正文摘要（get_previews）、读信后异步标已读、会话聚合、后台目录扫描等低优任务
    Low,
}

pub struct Conn<T: Stream> {
    pub s: Session<T>,
    pub caps: imap::ServerCaps,
    pub selected: Option<SelectedMailbox>,
    pub last_wall: SystemTime,
    pub network_epoch: u64,
    /// 由后台预算池借出的连接许可，连接关闭时自动归还
    bg_permit: Option<OwnedSemaphorePermit>,
}

impl<T: Stream> Conn<T> {
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn new(s: Session<T>) -> Self {
        Self::new_with_epoch(s, 1)
    }

    #[allow(dead_code)]
    pub fn new_with_epoch(s: Session<T>, network_epoch: u64) -> Self {
        Self::new_with_epoch_and_caps(s, network_epoch, imap::ServerCaps::default())
    }

    pub fn new_with_epoch_and_caps(
        s: Session<T>,
        network_epoch: u64,
        caps: imap::ServerCaps,
    ) -> Self {
        Self {
            s,
            caps,
            selected: None,
            last_wall: SystemTime::now(),
            network_epoch,
            bg_permit: None,
        }
    }

    pub fn clear_selected(&mut self) {
        self.selected = None;
    }

    pub fn set_selected(&mut self, folder: impl Into<String>, uid_validity: u32) {
        let folder = folder.into();
        self.selected = Some(SelectedMailbox {
            folder,
            uid_validity,
        });
    }

    /// 选中指定文件夹；同一连接已选中该文件夹时直接复用，不重复发送 SELECT。
    pub async fn select(&mut self, folder: &str) -> Result<()> {
        if self
            .selected
            .as_ref()
            .is_some_and(|sel| imap::mailbox_eq(&sel.folder, folder))
        {
            return Ok(());
        }
        self.selected = None;
        let responses = timeout(
            imap::OP_TIMEOUT,
            download_protocol::checked_command(
                &mut self.s,
                &format!("SELECT {}", download_protocol::quoted_mailbox(folder)?),
            ),
        )
        .await
        .context("打开文件夹超时")?
        .with_context(|| format!("打开文件夹 {} 失败", imap::decode_mutf7(folder)))?;
        let validity = responses
            .into_iter()
            .filter_map(|r| match r {
                ArchiveData::Validity(v) if v > 0 => Some(v),
                _ => None,
            })
            .last()
            .unwrap_or(0);
        self.selected = Some(SelectedMailbox {
            folder: folder.to_string(),
            uid_validity: validity,
        });
        Ok(())
    }

    /// 确保已选中指定文件夹并返回服务器确认过的非零 `UIDVALIDITY`。
    /// 同一连接已持有该文件夹的有效 `UIDVALIDITY` 时零网络往返直接返回。
    pub async fn ensure_selected(&mut self, folder: &str) -> Result<u32> {
        if let Some(sel) = &self.selected
            && imap::mailbox_eq(&sel.folder, folder)
            && sel.uid_validity > 0
        {
            return Ok(sel.uid_validity);
        }
        self.force_select(folder).await
    }

    /// 强制重新向服务器发送 `SELECT` 并返回确认的 `UIDVALIDITY`（用于显式刷新或跨文件夹校验）。
    pub async fn force_select(&mut self, folder: &str) -> Result<u32> {
        self.selected = None;
        let responses = timeout(
            imap::OP_TIMEOUT,
            download_protocol::checked_command(
                &mut self.s,
                &format!("SELECT {}", download_protocol::quoted_mailbox(folder)?),
            ),
        )
        .await
        .context("打开文件夹超时")?
        .with_context(|| format!("打开文件夹 {} 失败", imap::decode_mutf7(folder)))?;
        let validity = responses
            .into_iter()
            .filter_map(|r| match r {
                ArchiveData::Validity(v) if v > 0 => Some(v),
                _ => None,
            })
            .last()
            .ok_or_else(|| anyhow!("服务器未提供 UIDVALIDITY，无法确认邮件身份"))?;
        self.selected = Some(SelectedMailbox {
            folder: folder.to_string(),
            uid_validity: validity,
        });
        Ok(validity)
    }
}

/// 异步尽力发送 LOGOUT 关闭会话，不阻塞前景调用方。
pub fn retire_session<T: Stream + 'static>(mut s: Session<T>) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            let _ = timeout(FAST_LOGOUT_TIMEOUT, s.logout()).await;
        });
    }
}

type Slot<T> = Arc<tokio::sync::Mutex<Option<Conn<T>>>>;

#[derive(Default)]
struct PriorityQueueState {
    busy: bool,
    high: VecDeque<oneshot::Sender<()>>,
    low: VecDeque<oneshot::Sender<()>>,
}

struct PrioritySlot<T: Stream> {
    queue: Mutex<PriorityQueueState>,
    conn: Slot<T>,
}

impl<T: Stream> Default for PrioritySlot<T> {
    fn default() -> Self {
        Self {
            queue: Mutex::default(),
            conn: Arc::default(),
        }
    }
}

struct PriorityTurn<'a, T: Stream> {
    slot: &'a PrioritySlot<T>,
}

impl<T: Stream> Drop for PriorityTurn<'_, T> {
    fn drop(&mut self) {
        let mut q = self.queue_lock();
        while let Some(next) = q.high.pop_front().or_else(|| q.low.pop_front()) {
            // 若等待方已被取消丢弃，send 会返回 Err，继续唤醒队列中的下一个有效请求。
            if next.send(()).is_ok() {
                return;
            }
        }
        q.busy = false;
    }
}

impl<T: Stream> PriorityTurn<'_, T> {
    fn queue_lock(&self) -> std::sync::MutexGuard<'_, PriorityQueueState> {
        self.slot.queue.lock().unwrap()
    }
}

impl<T: Stream> PrioritySlot<T> {
    async fn acquire(&self, priority: CmdPriority) -> OwnedMutexGuard<Option<Conn<T>>> {
        let rx = {
            let mut q = self.queue.lock().unwrap();
            if !q.busy {
                q.busy = true;
                None
            } else {
                let (tx, rx) = oneshot::channel();
                match priority {
                    CmdPriority::Interactive => q.high.push_back(tx),
                    CmdPriority::Low => q.low.push_back(tx),
                }
                Some(rx)
            }
        };
        if let Some(rx) = rx {
            let _ = rx.await;
        }
        // 已拿到队首令牌，此时底层 Mutex 无竞争；返回前需搭配外层 PriorityTurn 保障异常/取消时唤醒后继。
        self.conn.clone().lock_owned().await
    }

    fn is_busy(&self) -> bool {
        self.queue.lock().unwrap().busy
    }
}

/// 读信换信主动取消时携带此标记，触发旧会话异步快超时 LOGOUT 释放服务器连接槽。
#[derive(Debug)]
pub struct RetireOnCancel<E>(pub E);

impl<E: std::fmt::Display> std::fmt::Display for RetireOnCancel<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<E: std::error::Error + 'static> std::error::Error for RetireOnCancel<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

pub struct AccountBgBudget {
    /// 控制该账号允许同时持有的后台 IMAP 连接总数
    pub connections: Arc<Semaphore>,
    /// 限制长时后台任务（索引、预热）最多占用 1 个连接许可，永远为侧栏计数/freshness/delta 保留 1 个快速通道
    pub long_tasks: Arc<Semaphore>,
    /// 串行化该账号的全文索引与列表摘要补建索引，防止双索引任务同时开两条连接
    pub index_serial: Arc<tokio::sync::Mutex<()>>,
}

impl Default for AccountBgBudget {
    fn default() -> Self {
        Self {
            connections: Arc::new(Semaphore::new(ACCOUNT_BG_CONCURRENCY)),
            long_tasks: Arc::new(Semaphore::new(1)),
            index_serial: Arc::default(),
        }
    }
}

#[derive(Clone, Default)]
pub struct ActiveFolders(Arc<Mutex<HashMap<String, HashSet<String>>>>);

impl ActiveFolders {
    pub fn is_open(&self, id: &str, folder: &str) -> bool {
        let map = self.0.lock().unwrap();
        let Some(set) = map.get(id) else {
            return true;
        };
        if set.is_empty() {
            return true;
        }
        set.iter().any(|open| imap::mailbox_eq(open, folder))
    }
}

pub struct Lanes<T: Stream> {
    cmd: Mutex<HashMap<String, Arc<PrioritySlot<T>>>>,
    reader: Mutex<HashMap<String, Slot<T>>>,
    bg: Mutex<HashMap<String, Slot<T>>>,
    bg_budgets: Mutex<HashMap<String, Arc<AccountBgBudget>>>,
    /// 读信连接开不出来的账号：到这个时间之前读信都走命令连接
    no_reader: Mutex<HashMap<String, Instant>>,
    /// 每个账号当前在前端打开的真实文件夹集合（用于拦截切走目录后积压的旧 get_previews）
    active_folders: ActiveFolders,
    /// 网络/睡眠恢复纪元：递增后旧纪元连接在下次借用时零等待丢弃重连
    network_epoch: AtomicU64,
}

impl<T: Stream> Default for Lanes<T> {
    fn default() -> Self {
        Self {
            cmd: Mutex::default(),
            reader: Mutex::default(),
            bg: Mutex::default(),
            bg_budgets: Mutex::default(),
            no_reader: Mutex::default(),
            active_folders: ActiveFolders::default(),
            network_epoch: AtomicU64::new(1),
        }
    }
}

fn slot<T: Stream>(map: &Mutex<HashMap<String, Slot<T>>>, id: &str) -> Slot<T> {
    map.lock()
        .unwrap()
        .entry(id.to_string())
        .or_default()
        .clone()
}

fn cmd_slot<T: Stream>(
    map: &Mutex<HashMap<String, Arc<PrioritySlot<T>>>>,
    id: &str,
) -> Arc<PrioritySlot<T>> {
    map.lock()
        .unwrap()
        .entry(id.to_string())
        .or_default()
        .clone()
}

fn needs_probe(conn_wall: SystemTime, conn_epoch: u64, current_epoch: u64) -> (bool, bool) {
    if conn_epoch != current_epoch {
        return (true, true);
    }
    let stale = SystemTime::now()
        .duration_since(conn_wall)
        .map_or(true, |elapsed| elapsed > PROBE_IDLE_AFTER);
    (stale, false)
}

async fn ensure_guard_connected<T, C, Fut>(
    guard: &mut OwnedMutexGuard<Option<Conn<T>>>,
    current_epoch: u64,
    connect: &C,
    bg_semaphore: Option<Arc<Semaphore>>,
) -> Result<()>
where
    T: Stream,
    C: Fn() -> Fut,
    Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
{
    if let Some(c) = guard.as_mut() {
        let (stale, epoch_changed) = needs_probe(c.last_wall, c.network_epoch, current_epoch);
        if epoch_changed {
            // 系统刚从睡眠唤醒或切换了网络：旧套接字大概率已成半开僵尸连接，直接丢弃重连。
            **guard = None;
        } else if stale && !matches!(timeout(PROBE_TIMEOUT, c.s.noop()).await, Ok(Ok(_))) {
            **guard = None;
        }
    }
    if guard.is_none() {
        let permit = match bg_semaphore {
            Some(sem) => Some(
                sem.acquire_owned()
                    .await
                    .map_err(|_| anyhow!("后台连接池已关闭"))?,
            ),
            None => None,
        };
        let (session, caps) = connect().await?;
        let mut conn = Conn::new_with_epoch_and_caps(session, current_epoch, caps);
        conn.bg_permit = permit;
        **guard = Some(conn);
    }
    Ok(())
}

/// 拿到连接的独占使用权；没有连接、网络纪元变更或空闲太久已失效时重新登录。
async fn connected<T, C, Fut>(
    slot: Slot<T>,
    current_epoch: u64,
    connect: &C,
) -> Result<OwnedMutexGuard<Option<Conn<T>>>>
where
    T: Stream,
    C: Fn() -> Fut,
    Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
{
    let mut guard = slot.lock_owned().await;
    ensure_guard_connected(&mut guard, current_epoch, connect, None).await?;
    Ok(guard)
}

/// 在拿到的连接上执行；出错就丢弃连接，下次重新登录。
async fn run<T, X, R, F>(mut guard: OwnedMutexGuard<Option<Conn<T>>>, ctx: &X, f: F) -> Result<R>
where
    T: Stream,
    X: ?Sized,
    F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
{
    let c = guard.as_mut().expect("connected() 保证有连接");
    let r = f(c, ctx).await;
    match &r {
        Ok(_) => c.last_wall = SystemTime::now(),
        Err(_) => *guard = None,
    }
    r
}

/// 读信/后台连接专用的执行包装：当换信主动取消（携带 `RetireOnCancel`）时异步快超时发送 `LOGOUT`。
async fn run_retiring<T, X, R, F>(
    mut guard: OwnedMutexGuard<Option<Conn<T>>>,
    ctx: &X,
    f: F,
) -> Result<R>
where
    T: Stream + 'static,
    X: ?Sized,
    F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
{
    let c = guard.as_mut().expect("connected() 保证有连接");
    let r = f(c, ctx).await;
    match &r {
        Ok(_) => c.last_wall = SystemTime::now(),
        Err(err) => {
            let should_logout = err
                .chain()
                .any(|cause| cause.is::<RetireOnCancel<SupersededMarker>>());
            if let Some(old) = guard.take()
                && should_logout
            {
                retire_session(old.s);
            }
        }
    }
    r
}

#[derive(Debug)]
pub struct SupersededMarker;

impl std::fmt::Display for SupersededMarker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("已打开别的邮件")
    }
}

impl std::error::Error for SupersededMarker {}

impl<T: Stream> Lanes<T> {
    pub fn network_epoch(&self) -> u64 {
        self.network_epoch.load(Ordering::Acquire)
    }

    /// 系统睡眠唤醒或前端检测到网络恢复时递增纪元，下次命令/读信/后台操作自动换新连接。
    pub fn bump_network_epoch(&self) -> u64 {
        self.no_reader.lock().unwrap().clear();
        self.network_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// 记录账号当前活跃浏览的真实文件夹：`exclusive = true` 表示单文件夹切换，淘汰旧文件夹摘要批次；
    /// `exclusive = false` 表示聚合视图分页/多源并发读取，累加活跃集合。
    pub fn mark_folder_open(&self, id: &str, folder: &str, exclusive: bool) {
        if folder.starts_with("__") {
            return;
        }
        let mut map = self.active_folders.0.lock().unwrap();
        let set = map.entry(id.to_string()).or_default();
        if exclusive {
            set.clear();
        }
        if folder.eq_ignore_ascii_case("INBOX") {
            set.insert("INBOX".to_string());
        } else {
            set.insert(folder.to_string());
        }
    }

    /// 判断文件夹是否仍属于该账号当前打开的视图；尚未登记过任何视图时默认放行。
    pub fn is_folder_open(&self, id: &str, folder: &str) -> bool {
        self.active_folders.is_open(id, folder)
    }

    pub fn active_folders_handle(&self) -> ActiveFolders {
        self.active_folders.clone()
    }

    pub fn bg_budget(&self, id: &str) -> Arc<AccountBgBudget> {
        self.bg_budgets
            .lock()
            .unwrap()
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    /// 在该账号的命令连接上以高优先级（`Interactive`）执行一组操作。
    #[allow(dead_code)]
    pub async fn with_cmd<X, R, C, Fut, F>(&self, id: &str, ctx: &X, connect: C, f: F) -> Result<R>
    where
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<Session<T>>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_cmd_caps(
            id,
            ctx,
            || async { Ok((connect().await?, imap::ServerCaps::default())) },
            f,
        )
        .await
    }

    pub async fn with_cmd_caps<X, R, C, Fut, F>(
        &self,
        id: &str,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_cmd_priority_caps(id, CmdPriority::Interactive, ctx, connect, f)
            .await
    }

    /// 在该账号的命令连接上以低优先级（`Low`）执行操作；排队中的高优交互会插队先行。
    #[allow(dead_code)]
    pub async fn with_cmd_low<X, R, C, Fut, F>(
        &self,
        id: &str,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<Session<T>>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_cmd_low_caps(
            id,
            ctx,
            || async { Ok((connect().await?, imap::ServerCaps::default())) },
            f,
        )
        .await
    }

    pub async fn with_cmd_low_caps<X, R, C, Fut, F>(
        &self,
        id: &str,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_cmd_priority_caps(id, CmdPriority::Low, ctx, connect, f)
            .await
    }

    #[allow(dead_code)]
    pub async fn with_cmd_priority<X, R, C, Fut, F>(
        &self,
        id: &str,
        priority: CmdPriority,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<Session<T>>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_cmd_priority_caps(
            id,
            priority,
            ctx,
            || async { Ok((connect().await?, imap::ServerCaps::default())) },
            f,
        )
        .await
    }

    pub async fn with_cmd_priority_caps<X, R, C, Fut, F>(
        &self,
        id: &str,
        priority: CmdPriority,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        let pslot = cmd_slot(&self.cmd, id);
        let mut guard = pslot.acquire(priority).await;
        let _turn = PriorityTurn { slot: &pslot };
        ensure_guard_connected(&mut guard, self.network_epoch(), &connect, None).await?;
        run(guard, ctx, f).await
    }

    /// 在该账号的读信连接上执行；读信连接开不出来时退回命令连接。
    #[allow(dead_code)]
    pub async fn with_reader<X, R, C, Fut, F>(
        &self,
        id: &str,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        T: 'static,
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<Session<T>>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_reader_caps(
            id,
            ctx,
            || async { Ok((connect().await?, imap::ServerCaps::default())) },
            f,
        )
        .await
    }

    pub async fn with_reader_caps<X, R, C, Fut, F>(
        &self,
        id: &str,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        T: 'static,
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        if !self.reader_available(id) {
            return self.with_cmd_caps(id, ctx, connect, f).await;
        }
        let refused = match connected(slot(&self.reader, id), self.network_epoch(), &connect).await
        {
            Ok(guard) => {
                self.no_reader.lock().unwrap().remove(id);
                return run_retiring(guard, ctx, f).await;
            }
            Err(e) => e,
        };
        // 登录时被拒（很多服务器连接数超限也回 NO，看起来和密码错一样）：
        // 命令连接能用，说明只是不让多开，先退回去；命令连接也不行就照常报错。
        let r = self.with_cmd_caps(id, ctx, connect, f).await;
        if r.is_ok() {
            eprintln!("账号 {id} 的读信连接打不开，暂时改用命令连接：{refused:#}");
            let wait = if download_protocol::connection_problem(&refused) {
                READER_RETRY_AFTER_NETWORK
            } else {
                READER_RETRY_AFTER
            };
            self.no_reader
                .lock()
                .unwrap()
                .insert(id.to_string(), Instant::now() + wait);
        }
        r
    }

    /// 在该账号的共享后台连接上执行辅助任务（如侧栏计数等），受单账号后台预算限制，
    /// 空闲 `BG_IDLE_TIMEOUT`（30 秒）后自动发送 `LOGOUT` 释放连接槽位。
    #[allow(dead_code)]
    pub async fn with_bg<X, R, C, Fut, F>(&self, id: &str, ctx: &X, connect: C, f: F) -> Result<R>
    where
        T: 'static,
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<Session<T>>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_bg_caps(
            id,
            ctx,
            || async { Ok((connect().await?, imap::ServerCaps::default())) },
            f,
        )
        .await
    }

    pub async fn with_bg_caps<X, R, C, Fut, F>(
        &self,
        id: &str,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        T: 'static,
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_bg_idle_caps(id, BG_IDLE_TIMEOUT, ctx, connect, f)
            .await
    }

    #[allow(dead_code)]
    pub async fn with_bg_idle<X, R, C, Fut, F>(
        &self,
        id: &str,
        idle_timeout: Duration,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        T: 'static,
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<Session<T>>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        self.with_bg_idle_caps(
            id,
            idle_timeout,
            ctx,
            || async { Ok((connect().await?, imap::ServerCaps::default())) },
            f,
        )
        .await
    }

    pub async fn with_bg_idle_caps<X, R, C, Fut, F>(
        &self,
        id: &str,
        idle_timeout: Duration,
        ctx: &X,
        connect: C,
        f: F,
    ) -> Result<R>
    where
        T: 'static,
        X: ?Sized,
        C: Fn() -> Fut,
        Fut: Future<Output = Result<(Session<T>, imap::ServerCaps)>>,
        F: for<'c> FnOnce(&'c mut Conn<T>, &'c X) -> BoxFuture<'c, Result<R>>,
    {
        let bg_slot = slot(&self.bg, id);
        let budget = self.bg_budget(id);
        let mut guard = bg_slot.clone().lock_owned().await;
        ensure_guard_connected(
            &mut guard,
            self.network_epoch(),
            &connect,
            Some(budget.connections.clone()),
        )
        .await?;
        let result = run(guard, ctx, f).await;
        if result.is_ok()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let reaper_slot = bg_slot;
            handle.spawn(async move {
                tokio::time::sleep(idle_timeout).await;
                let retired = {
                    let Ok(mut guard) = reaper_slot.try_lock() else {
                        return;
                    };
                    let expired = guard.as_ref().is_some_and(|c| {
                        SystemTime::now()
                            .duration_since(c.last_wall)
                            .map_or(true, |d| d >= idle_timeout)
                    });
                    if expired { guard.take() } else { None }
                };
                if let Some(mut conn) = retired {
                    // 先释放后台连接预算许可，再在锁外发 LOGOUT
                    drop(conn.bg_permit.take());
                    let _ = timeout(FAST_LOGOUT_TIMEOUT, conn.s.logout()).await;
                }
            });
        }
        result
    }

    /// 读信连接现在能不能用（开不出来时读信退回命令连接）
    pub fn reader_available(&self, id: &str) -> bool {
        !self
            .no_reader
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|until| Instant::now() < *until)
    }

    /// Background downloads yield while a foreground read or command owns a
    /// lane, including the first fallback before no_reader has been recorded.
    pub fn reader_busy(&self, id: &str) -> bool {
        if let Some(reader_slot) = self.reader.lock().unwrap().get(id).cloned()
            && reader_slot.try_lock().is_err()
        {
            return true;
        }
        if let Some(pslot) = self.cmd.lock().unwrap().get(id).cloned()
            && (pslot.is_busy() || pslot.conn.try_lock().is_err())
        {
            return true;
        }
        false
    }

    /// 删除账号：丢掉它的连接（进行中的操作结束后连接随之关闭）。
    pub fn remove_account(&self, id: &str) {
        self.cmd.lock().unwrap().remove(id);
        self.reader.lock().unwrap().remove(id);
        self.bg.lock().unwrap().remove(id);
        self.bg_budgets.lock().unwrap().remove(id);
        self.no_reader.lock().unwrap().remove(id);
        self.active_folders.0.lock().unwrap().remove(id);
    }
}

/// 每个账号「打开邮件」的序号。换信时取消旧下载并弃用其连接；已确认的分段可续传。
#[derive(Default)]
pub struct Turns(
    Mutex<HashMap<String, u64>>,
    Mutex<HashMap<String, Instant>>,
    tokio::sync::Notify,
);

impl Turns {
    /// 用户打开了一封邮件：领一个新序号
    pub fn next(&self, id: &str) -> u64 {
        self.1
            .lock()
            .unwrap()
            .insert(id.to_string(), Instant::now());
        let mut map = self.0.lock().unwrap();
        let n = map.entry(id.to_string()).or_default();
        *n += 1;
        let turn = *n;
        drop(map);
        self.2.notify_waiters();
        turn
    }

    /// 用户多久没在这个账号打开邮件了（从没打开过就是很久）
    pub fn idle_for(&self, id: &str) -> Duration {
        self.1
            .lock()
            .unwrap()
            .get(id)
            .map_or(Duration::MAX, Instant::elapsed)
    }

    /// 当前序号（预取用：不算用户操作）
    pub fn current(&self, id: &str) -> u64 {
        self.0.lock().unwrap().get(id).copied().unwrap_or(0)
    }

    pub fn is_current(&self, id: &str, turn: u64) -> bool {
        self.current(id) == turn
    }

    pub async fn superseded(&self, id: &str, turn: u64) {
        loop {
            let changed = self.2.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self.is_current(id, turn) {
                return;
            }
            changed.await;
        }
    }
}

/// 数着收到了多少字节的连接，下载大邮件时给界面报进度
#[derive(Debug)]
pub struct Counting<S> {
    inner: S,
    received: Arc<AtomicU64>,
    idle: Option<Pin<Box<tokio::time::Sleep>>>,
    download_timeout: bool,
}

/// A slow download may take minutes; only a read with no new bytes expires.
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

impl<S> Counting<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            received: Arc::default(),
            idle: None,
            download_timeout: false,
        }
    }

    /// 这条连接到目前为止收到的字节数（一直累加）
    pub fn received(&self) -> Arc<AtomicU64> {
        self.received.clone()
    }

    /// Only interactive downloads opt in. IDLE may legitimately be silent for minutes.
    pub fn set_download_timeout(&mut self, enabled: bool) {
        self.download_timeout = enabled;
        self.idle = None;
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Counting<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        let got = buf.filled().len() - before;
        self.received.fetch_add(got as u64, Ordering::Relaxed);
        if r.is_ready() || got > 0 || !self.download_timeout {
            self.idle = None;
            return r;
        }
        let idle = self
            .idle
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(DOWNLOAD_IDLE_TIMEOUT)));
        if idle.as_mut().poll(cx).is_ready() {
            self.idle = None;
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "下载连接连续 60 秒没有收到数据，请重试继续下载",
            )));
        }
        Poll::Pending
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Counting<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut task::Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// 下载进度多久报一次
pub const PROGRESS_EVERY: Duration = Duration::from_millis(300);

/// 执行 `work` 的同时，每隔一会儿报一次这期间连接收到了多少字节。
/// 很快就完成的（比如命中缓存）一次都不报。
pub async fn with_progress<R>(
    received: Arc<AtomicU64>,
    report: impl Fn(u64),
    work: impl Future<Output = R>,
) -> R {
    let start = received.load(Ordering::Relaxed);
    tokio::pin!(work);
    let mut tick =
        tokio::time::interval_at(tokio::time::Instant::now() + PROGRESS_EVERY, PROGRESS_EVERY);
    loop {
        tokio::select! {
            r = &mut work => return r,
            _ = tick.tick() => report(received.load(Ordering::Relaxed) - start),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_imap;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::DuplexStream;

    fn server() -> test_imap::Shared {
        let s = test_imap::state("IMAP4rev1", &[("INBOX", 7), ("Archive", 9)]);
        s.lock()
            .unwrap()
            .add("INBOX", "Subject: a\r\n\r\nbody\r\n", &[]);
        s
    }

    #[tokio::test]
    async fn background_can_observe_reader_and_fallback_lane_occupancy() {
        let lanes = Lanes::<tokio::io::DuplexStream>::default();
        assert!(!lanes.reader_busy("a"));
        let reader = slot(&lanes.reader, "a");
        let held = reader.lock().await;
        assert!(lanes.reader_busy("a"));
        assert!(!lanes.reader_busy("b"));
        drop(held);
        let command = cmd_slot(&lanes.cmd, "a");
        let held = command.conn.lock().await;
        assert!(lanes.reader_busy("a"));
        drop(held);
        assert!(!lanes.reader_busy("a"));
    }

    #[tokio::test]
    async fn ensure_selected_reuses_cached_mailbox_validity_without_extra_select_rtt() {
        let lanes: Lanes<DuplexStream> = Lanes::default();
        let srv = server();
        let connect = || {
            let srv = srv.clone();
            async move { Ok(test_imap::session(srv).await) }
        };
        let v1 = lanes
            .with_cmd("a", &(), connect, |c, _| {
                Box::pin(c.ensure_selected("INBOX"))
            })
            .await
            .unwrap();
        let v2 = lanes
            .with_cmd("a", &(), connect, |c, _| {
                Box::pin(c.ensure_selected("inbox"))
            })
            .await
            .unwrap();
        assert_eq!((v1, v2), (7, 7));
        let selects = srv
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|c| c.starts_with("SELECT"))
            .count();
        assert_eq!(selects, 1, "同一文件夹大小写等价时也只发一次 SELECT");

        let v3 = lanes
            .with_cmd("a", &(), connect, |c, _| {
                Box::pin(c.ensure_selected("Archive"))
            })
            .await
            .unwrap();
        assert_eq!(v3, 9);
        let selects = srv
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|c| c.starts_with("SELECT"))
            .count();
        assert_eq!(selects, 2, "切换不同文件夹时发送新的 SELECT");
    }

    #[tokio::test]
    async fn interactive_commands_preempt_queued_low_priority_commands() {
        let lanes: Arc<Lanes<DuplexStream>> = Arc::default();
        let srv = server();
        let order: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();

        let holder = {
            let (lanes, srv, order) = (lanes.clone(), srv.clone(), order.clone());
            tokio::spawn(async move {
                let connect = || {
                    let srv = srv.clone();
                    async move { Ok(test_imap::session(srv).await) }
                };
                lanes
                    .with_cmd_low("a", &(), connect, |_, _| {
                        Box::pin(async move {
                            started_tx.send(()).unwrap();
                            release_rx.await.unwrap();
                            order.lock().unwrap().push("holder");
                            Ok(())
                        })
                    })
                    .await
                    .unwrap();
            })
        };
        started_rx.await.unwrap();

        let low_waiter = {
            let (lanes, srv, order) = (lanes.clone(), srv.clone(), order.clone());
            tokio::spawn(async move {
                let connect = || {
                    let srv = srv.clone();
                    async move { Ok(test_imap::session(srv).await) }
                };
                lanes
                    .with_cmd_low("a", &(), connect, |_, _| {
                        Box::pin(async move {
                            order.lock().unwrap().push("low");
                            Ok(())
                        })
                    })
                    .await
                    .unwrap();
            })
        };
        // 确保 low_waiter 已进入排队
        while cmd_slot(&lanes.cmd, "a").queue.lock().unwrap().low.len() < 1 {
            tokio::task::yield_now().await;
        }

        let high_waiter = {
            let (lanes, srv, order) = (lanes.clone(), srv.clone(), order.clone());
            tokio::spawn(async move {
                let connect = || {
                    let srv = srv.clone();
                    async move { Ok(test_imap::session(srv).await) }
                };
                lanes
                    .with_cmd("a", &(), connect, |_, _| {
                        Box::pin(async move {
                            order.lock().unwrap().push("interactive");
                            Ok(())
                        })
                    })
                    .await
                    .unwrap();
            })
        };
        while cmd_slot(&lanes.cmd, "a").queue.lock().unwrap().high.len() < 1 {
            tokio::task::yield_now().await;
        }

        release_tx.send(()).unwrap();
        holder.await.unwrap();
        high_waiter.await.unwrap();
        low_waiter.await.unwrap();
        assert_eq!(
            *order.lock().unwrap(),
            vec!["holder", "interactive", "low"],
            "高优交互请求必须插队在低优摘要之前执行"
        );
    }

    #[tokio::test]
    async fn network_epoch_bump_replaces_stale_connections_immediately() {
        let lanes: Lanes<DuplexStream> = Lanes::default();
        let srv = server();
        let logins = Arc::new(AtomicUsize::new(0));
        let connect = || {
            let n = logins.clone();
            let srv = srv.clone();
            async move {
                n.fetch_add(1, Ordering::SeqCst);
                Ok(test_imap::session(srv).await)
            }
        };
        lanes
            .with_cmd("a", &(), connect, |c, _| {
                Box::pin(c.ensure_selected("INBOX"))
            })
            .await
            .unwrap();
        assert_eq!(logins.load(Ordering::SeqCst), 1);

        lanes.bump_network_epoch();
        lanes
            .with_cmd("a", &(), connect, |c, _| {
                Box::pin(c.ensure_selected("INBOX"))
            })
            .await
            .unwrap();
        assert_eq!(
            logins.load(Ordering::SeqCst),
            2,
            "睡眠唤醒/网络切换递增纪元后应立即丢弃旧连接重连"
        );
    }

    #[tokio::test]
    async fn shared_bg_lane_logs_out_after_idle_and_releases_budget() {
        let lanes: Lanes<DuplexStream> = Lanes::default();
        let srv = server();
        let connect = || {
            let srv = srv.clone();
            async move { Ok(test_imap::session(srv).await) }
        };
        lanes
            .with_bg_idle("a", Duration::from_millis(30), &(), connect, |c, _| {
                Box::pin(c.ensure_selected("INBOX"))
            })
            .await
            .unwrap();
        assert_eq!(
            lanes.bg_budget("a").connections.available_permits(),
            ACCOUNT_BG_CONCURRENCY - 1
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            lanes.bg_budget("a").connections.available_permits(),
            ACCOUNT_BG_CONCURRENCY,
            "空闲超时后归还连接预算槽位"
        );
        assert!(
            srv.lock().unwrap().commands.iter().any(|c| c == "LOGOUT"),
            "空闲后台连接应主动发送 LOGOUT"
        );
    }

    #[test]
    fn active_folder_tracking_cancels_previous_folder_but_keeps_virtual_sources() {
        let lanes: Lanes<DuplexStream> = Lanes::default();
        assert!(lanes.is_folder_open("a", "INBOX"));
        lanes.mark_folder_open("a", "INBOX", true);
        assert!(lanes.is_folder_open("a", "inbox"));
        lanes.mark_folder_open("a", "Archive", true);
        assert!(!lanes.is_folder_open("a", "INBOX"));
        assert!(lanes.is_folder_open("a", "Archive"));
        lanes.mark_folder_open("a", "Sent", false);
        assert!(lanes.is_folder_open("a", "Archive"));
        assert!(lanes.is_folder_open("a", "Sent"));
    }

    #[tokio::test]
    async fn reading_does_not_wait_for_a_busy_command_connection() {
        let lanes: Arc<Lanes<DuplexStream>> = Arc::default();
        let srv = server();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        // 命令连接被一批慢摘要占着
        let busy = {
            let (lanes, srv) = (lanes.clone(), srv.clone());
            tokio::spawn(async move {
                let connect = || test_imap::session(srv.clone());
                let connect = || async { Ok(connect().await) };
                lanes
                    .with_cmd("a", &(), connect, |_, _| {
                        Box::pin(async move {
                            started_tx.send(()).unwrap();
                            release_rx.await.unwrap();
                            Ok(())
                        })
                    })
                    .await
            })
        };
        started_rx.await.unwrap();
        let connect = || async { Ok(test_imap::session(srv.clone()).await) };
        let read = lanes.with_reader("a", &(), connect, |c, _| {
            Box::pin(async move { c.select("INBOX").await })
        });
        timeout(Duration::from_secs(2), read)
            .await
            .expect("读信不应等命令连接")
            .unwrap();
        release_tx.send(()).unwrap();
        busy.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn reader_falls_back_to_the_command_connection_when_it_cannot_log_in() {
        let lanes: Lanes<DuplexStream> = Lanes::default();
        let srv = server();
        let logins = AtomicUsize::new(0);
        // 第二条连接登录时被拒（连接数超限：服务器回 NO，login() 报成 AuthFailed），之后的都成功
        let connect = || {
            let n = logins.fetch_add(1, Ordering::SeqCst);
            let srv = srv.clone();
            async move {
                if n == 1 {
                    return Err(imap::AuthFailed("Too many simultaneous connections".into()).into());
                }
                Ok(test_imap::session(srv).await)
            }
        };
        lanes
            .with_cmd("a", &(), connect, |c, _| Box::pin(c.select("INBOX")))
            .await
            .unwrap();
        lanes
            .with_reader("a", &(), connect, |c, _| Box::pin(c.select("INBOX")))
            .await
            .expect("退回命令连接照样读信");
        assert_eq!(logins.load(Ordering::SeqCst), 2, "复用已有的命令连接");
        assert!(!lanes.reader_available("a"));
        assert!(lanes.reader_available("b"));
        // 一段时间内不再反复尝试读信连接
        lanes
            .with_reader("a", &(), connect, |c, _| Box::pin(c.select("INBOX")))
            .await
            .unwrap();
        assert_eq!(logins.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn wrong_password_is_reported_and_the_reader_is_tried_again_next_time() {
        let lanes: Lanes<DuplexStream> = Lanes::default();
        let logins = AtomicUsize::new(0);
        let connect = || {
            logins.fetch_add(1, Ordering::SeqCst);
            async {
                Err::<Session<DuplexStream>, _>(imap::AuthFailed("密码错误".into()).into())
            }
        };
        for round in 1..=2 {
            let r = lanes
                .with_reader("a", &(), connect, |c, _| Box::pin(c.select("INBOX")))
                .await;
            assert!(r.unwrap_err().downcast_ref::<imap::AuthFailed>().is_some());
            // 读信连接和命令连接都试过；两条都不行不算「不让多开」，下次照样先试读信连接
            assert_eq!(logins.load(Ordering::SeqCst), round * 2);
        }
    }

    #[test]
    fn a_newer_open_supersedes_older_ones_per_account() {
        let turns = Turns::default();
        let first = turns.next("a");
        assert!(turns.is_current("a", first));
        let other = turns.next("b");
        assert!(turns.is_current("a", first), "别的账号不影响");
        let second = turns.next("a");
        assert!(!turns.is_current("a", first));
        assert!(turns.is_current("a", second));
        assert!(turns.is_current("b", other));
        assert_eq!(turns.current("c"), 0);
        assert!(turns.idle_for("a") < Duration::from_secs(1));
        assert_eq!(turns.idle_for("c"), Duration::MAX, "没打开过就算空闲");
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_new_open_in_the_same_account_interrupts_a_download() {
        let turns = Turns::default();
        let first = turns.next("a");
        turns.next("b");
        assert!(
            tokio::time::timeout(Duration::from_secs(1), turns.superseded("a", first))
                .await
                .is_err()
        );
        turns.next("a");
        // Also covers a notification sent before the waiter was registered.
        tokio::time::timeout(Duration::from_millis(1), turns.superseded("a", first))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn counting_stream_counts_what_the_server_sent() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (a, mut b) = tokio::io::duplex(1024);
        let mut a = Counting::new(a);
        let received = a.received();
        b.write_all(b"hello world").await.unwrap();
        let mut buf = [0; 5];
        a.read_exact(&mut buf).await.unwrap();
        a.write_all(b"sent bytes are not counted").await.unwrap();
        assert_eq!(received.load(Ordering::Relaxed), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn download_timeout_tracks_silence_not_total_elapsed_time() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (client, mut server) = tokio::io::duplex(64);
        let mut reader = Counting::new(client);
        reader.set_download_timeout(true);
        let task = tokio::spawn(async move {
            let mut buf = [0; 3];
            reader.read_exact(&mut buf).await.unwrap();
            buf
        });
        for byte in [b'a', b'b', b'c'] {
            tokio::time::sleep(Duration::from_secs(40)).await;
            server.write_all(&[byte]).await.unwrap();
        }
        assert_eq!(task.await.unwrap(), *b"abc");
    }

    #[tokio::test(start_paused = true)]
    async fn silent_download_expires_but_idle_listener_does_not() {
        use tokio::io::AsyncReadExt;
        let (client, _server) = tokio::io::duplex(64);
        let mut reader = Counting::new(client);
        reader.set_download_timeout(true);
        let error = reader.read_u8().await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        reader.set_download_timeout(false);
        assert!(
            tokio::time::timeout(Duration::from_secs(120), reader.read_u8())
                .await
                .is_err()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn progress_is_reported_while_a_download_runs_but_not_for_quick_ones() {
        let received = Arc::new(AtomicU64::new(1000));
        let reports = Mutex::new(Vec::new());
        let r = with_progress(
            received.clone(),
            |n| reports.lock().unwrap().push(n),
            async { "cached" },
        )
        .await;
        assert_eq!(r, "cached");
        assert!(reports.lock().unwrap().is_empty());

        let counter = received.clone();
        with_progress(
            received.clone(),
            |n| reports.lock().unwrap().push(n),
            async move {
                for _ in 0..3 {
                    counter.fetch_add(100, Ordering::Relaxed);
                    tokio::time::sleep(PROGRESS_EVERY).await;
                }
            },
        )
        .await;
        let got = reports.lock().unwrap().clone();
        assert!(!got.is_empty());
        assert!(got.windows(2).all(|w| w[0] <= w[1]), "{got:?}");
        assert!(got.iter().all(|n| *n <= 300), "只算这次下载的：{got:?}");
    }
}
