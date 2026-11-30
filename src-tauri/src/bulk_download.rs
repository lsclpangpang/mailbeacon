//! 用户主动发起的全账号归档，可复用已保存的过滤规则，不修改自动下载设置或进度。

use crate::{
    AppState,
    auto_download::{self, Checkpoint, FilterDecision, FilterMode, KeywordScope, Settings},
    body_store::BodyStore,
    config::Account,
    download_protocol::{
        LARGE_MESSAGE_THRESHOLD, checked_boundary, checked_folders, checked_message_probes,
        checked_raw_batch, checked_raw_message_sized, checked_search,
    },
    imap::{self, Folder},
    sync::{self, Event},
};
#[cfg(test)]
use crate::{download_protocol::checked_command, imap::Imap};
use anyhow::{Context, Result, bail};
use async_imap::Session;
use serde::Serialize;
use std::{
    fs,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Mutex, Notify},
};

fn connection_reusable(error: &anyhow::Error) -> bool {
    !error.chain().any(|cause| {
        cause.is::<std::io::Error>()
            || cause.is::<tokio::time::error::Elapsed>()
            || matches!(
                cause.downcast_ref::<crate::proxy::ProxyError>(),
                Some(
                    crate::proxy::ProxyError::Unreachable(_)
                        | crate::proxy::ProxyError::ConnectFailed(_)
                        | crate::proxy::ProxyError::AuthFailed(_)
                        | crate::proxy::ProxyError::Config(_)
                )
            )
            || cause
                .downcast_ref::<async_imap::error::Error>()
                .is_some_and(|error| {
                    !matches!(
                        error,
                        async_imap::error::Error::No(_)
                            | async_imap::error::Error::Bad(_)
                            | async_imap::error::Error::Validate(_)
                    )
                })
    })
}

// SEARCH 返回实际存在的 UID；UIDNEXT 或 UID 区间长度都不能作为邮件封数。
// 固定上界后一次枚举，避免删除产生的大量 UID 空洞让统计变成逐窗口扫描。
async fn planned_uids<T>(
    session: &mut Session<T>,
    last_uid: u32,
    control: &Control,
) -> Result<Option<Vec<u32>>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    if control.is_cancelled() {
        return Ok(None);
    }
    if last_uid == 0 {
        return Ok(Some(Vec::new()));
    }
    tokio::select! {
        biased;
        _ = control.cancelled() => Ok(None),
        result = checked_search(session, 1, last_uid) => result.map(Some),
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: String,
    pub detail: String,
    pub directory: String,
    pub current_folder: Option<String>,
    pub total_count: Option<u64>,
    pub processed_count: u64,
    pub vanished_count: u64,
    pub saved_count: u64,
    pub existing_count: u64,
    pub skipped_count: u64,
    pub failed_count: u64,
    pub inherit_filters: bool,
    pub filter_mode: FilterMode,
    pub keyword_scope: KeywordScope,
    pub folders_done: u64,
    pub folders_scanned: u64,
    pub folder_count: u64,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            detail: "尚未下载".into(),
            directory: String::new(),
            current_folder: None,
            total_count: None,
            processed_count: 0,
            vanished_count: 0,
            saved_count: 0,
            existing_count: 0,
            skipped_count: 0,
            failed_count: 0,
            inherit_filters: false,
            filter_mode: FilterMode::None,
            keyword_scope: KeywordScope::Any,
            folders_done: 0,
            folders_scanned: 0,
            folder_count: 0,
        }
    }
}

impl Status {
    pub fn is_active(&self) -> bool {
        matches!(
            self.state.as_str(),
            "preparing" | "scanning" | "downloading" | "cancelling"
        )
    }
}

/// 取消可以中断网络等待；文件提交屏障用于账号移除和取消完成确认。
#[derive(Default)]
pub struct Control {
    cancelled: AtomicBool,
    notify: Notify,
    write_gate: Arc<Mutex<()>>,
}

impl Control {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }

    pub async fn wait_for_writes(&self) {
        let _gate = self.write_gate.lock().await;
    }
}

pub struct Task {
    pub status: Status,
    pub control: Arc<Control>,
}

// 固定双摘要只用于短目录名；目录内完整身份文件再次核验，摘要冲突绝不混写。
fn stable_id(value: &str) -> String {
    fn hash(value: &[u8], seed: u64) -> u64 {
        value
            .iter()
            .fold(seed, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3))
    }
    format!(
        "{:016x}{:016x}",
        hash(value.as_bytes(), 0xcbf29ce484222325),
        hash(value.as_bytes(), 0x84222325cbf29ce4)
    )
}

fn safe_label(value: &str) -> String {
    let mut name = String::new();
    for ch in value.chars() {
        if name.len() + ch.len_utf8() > 72 {
            break;
        }
        name.push(if ch.is_control() || "/\\:*?\"<>|".contains(ch) {
            '_'
        } else {
            ch
        });
    }
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() {
        "邮箱".into()
    } else {
        name.into()
    }
}

fn real_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).context("无法访问邮件保存文件夹")?;
    if crate::private_fs::is_link(&metadata)
        || !metadata.is_dir()
        || fs::canonicalize(path)? != path
    {
        bail!("邮件保存目录已被替换或包含符号链接：{}", path.display());
    }
    Ok(())
}

fn identified_directory(parent: &Path, name: &str, identity: &str) -> Result<PathBuf> {
    real_directory(parent)?;
    let path = parent.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).context("无法创建邮件保存文件夹"),
    }
    real_directory(&path)?;
    let marker = path.join(".mailpulse-identity");
    if !marker.try_exists()? {
        // 不覆盖已有身份；并发首次运行只会有一个身份文件被原子发布。
        let mut temporary = tempfile::NamedTempFile::new_in(&path)?;
        temporary.write_all(identity.as_bytes())?;
        temporary.as_file().sync_all()?;
        match temporary.persist_noclobber(&marker) {
            Ok(_) => {}
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.error).context("保存目录身份失败"),
        }
    }
    let metadata = fs::symlink_metadata(&marker)?;
    if crate::private_fs::is_link(&metadata)
        || !metadata.is_file()
        || fs::read(&marker)? != identity.as_bytes()
    {
        bail!(
            "保存目录属于不同邮箱或文件夹，已停止写入：{}",
            path.display()
        );
    }
    Ok(path)
}

/// 父目录必须是现有目录；返回稳定的账号输出目录。
pub(crate) fn account_directory(parent: &Path, account: &Account) -> Result<PathBuf> {
    let parent = auto_download::validate_directory(&parent.to_string_lossy())?;
    identified_directory(
        &parent,
        &format!("{}-{}", safe_label(&account.email), stable_id(&account.id)),
        &format!("account:{}", account.id),
    )
}

/// 只读：这个目录的身份标记是不是 `identity`（目录和标记都不能是符号链接）
fn has_identity(path: &Path, identity: &str) -> bool {
    let plain = |p: &Path, dir: bool| {
        fs::symlink_metadata(p).is_ok_and(|m| {
            !crate::private_fs::is_link(&m) && if dir { m.is_dir() } else { m.is_file() }
        })
    };
    let marker = path.join(".mailpulse-identity");
    plain(path, true)
        && plain(&marker, false)
        && fs::read(&marker).is_ok_and(|bytes| bytes == identity.as_bytes())
}

/// 只读：在 `parent` 下找身份为 `identity` 的子目录。先看名字以 `-<stable_id>` 结尾的
/// （按规则建出来的），找不到再逐个比对标记（用户改过目录名）。不创建任何东西。
fn find_identified(parent: &Path, id: &str, identity: &str) -> Option<PathBuf> {
    let suffix = format!("-{}", stable_id(id));
    let mut entries: Vec<PathBuf> = fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort_by_key(|path| {
        !path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(&suffix))
    });
    entries
        .into_iter()
        .find(|path| has_identity(path, identity))
}

/// 只读：父目录下这个账号的全量下载目录
/// 父目录先规范化（和建目录时一样），经过符号链接的路径（如 macOS 的 /var）也得到同一个结果
pub(crate) fn find_account_directory(parent: &Path, account_id: &str) -> Option<PathBuf> {
    let parent = fs::canonicalize(parent).ok()?;
    find_identified(&parent, account_id, &format!("account:{account_id}"))
}

/// 只读：账号目录下这个 IMAP 文件夹的子目录
pub(crate) fn find_folder_directory(account_dir: &Path, folder_path: &str) -> Option<PathBuf> {
    find_identified(account_dir, folder_path, &format!("folder:{folder_path}"))
}

/// 原始 IMAP 路径决定身份；显示名仅用于可读前缀，嵌套与同名文件夹不会混写。
pub(crate) fn stable_folder_directory(root: &Path, folder: &Folder) -> Result<PathBuf> {
    identified_directory(
        root,
        &format!("{}-{}", safe_label(&folder.name), stable_id(&folder.path)),
        &format!("folder:{}", folder.path),
    )
}

/// 返回是否已存在完全相同的原文；不同内容或非普通文件视为错误。
fn save_message_opts(
    root: &Path,
    folder: &Folder,
    account_id: &str,
    checkpoint: Checkpoint,
    uid: u32,
    raw: &[u8],
    sync_dirs: bool,
) -> Result<(PathBuf, bool)> {
    let directory = stable_folder_directory(root, folder)?;
    let (_, existing) = auto_download::save_atomic_with_options(
        &directory, account_id, checkpoint, uid, raw, sync_dirs,
    )?;
    Ok((directory, existing))
}

#[cfg(test)]
fn save_message(
    root: &Path,
    folder: &Folder,
    account_id: &str,
    checkpoint: Checkpoint,
    uid: u32,
    raw: &[u8],
) -> Result<bool> {
    save_message_opts(root, folder, account_id, checkpoint, uid, raw, true)
        .map(|(_, existing)| existing)
}

/// 固定本次下载使用的已保存规则；自动下载开关、目录及检查点不参与全量下载。
pub(crate) fn effective_filter(account: &Account, inherit_filters: bool) -> Result<Settings> {
    if inherit_filters {
        account.auto_download.active_filter()
    } else {
        Ok(Settings::default())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SaveOutcome {
    Saved,
    Existing,
    Skipped,
    Vanished,
}

fn record_outcome(status: &mut Status, outcome: SaveOutcome) {
    status.processed_count += 1;
    match outcome {
        SaveOutcome::Saved => status.saved_count += 1,
        SaveOutcome::Existing => status.existing_count += 1,
        SaveOutcome::Skipped => status.skipped_count += 1,
        SaveOutcome::Vanished => status.vanished_count += 1,
    }
}

#[allow(clippy::too_many_arguments)]
fn save_filtered_message_opts(
    root: &Path,
    folder: &Folder,
    account_id: &str,
    checkpoint: Checkpoint,
    uid: u32,
    raw: &[u8],
    filter: &Settings,
    sync_dirs: bool,
) -> Result<(SaveOutcome, Option<PathBuf>)> {
    // 必须先过滤再检查本地文件；规则排除的已有文件保持原样，不计入本次下载。
    if !filter.should_save(raw)? {
        return Ok((SaveOutcome::Skipped, None));
    }
    let (dir, existing) =
        save_message_opts(root, folder, account_id, checkpoint, uid, raw, sync_dirs)?;
    Ok((
        if existing {
            SaveOutcome::Existing
        } else {
            SaveOutcome::Saved
        },
        Some(dir),
    ))
}

#[cfg(test)]
fn save_filtered_message(
    root: &Path,
    folder: &Folder,
    account_id: &str,
    checkpoint: Checkpoint,
    uid: u32,
    raw: &[u8],
    filter: &Settings,
) -> Result<SaveOutcome> {
    save_filtered_message_opts(root, folder, account_id, checkpoint, uid, raw, filter, true)
        .map(|(outcome, _)| outcome)
}

fn failure(status: &mut Status, error: impl std::fmt::Display) {
    status.failed_count += 1;
    // 保留第一个失败原因，后续连接错误不会淹没真正原因。
    if status.failed_count == 1 {
        status.detail = error.to_string();
    }
}

fn message_failure(status: &mut Status, error: impl std::fmt::Display) {
    status.processed_count += 1;
    failure(status, error);
}

fn finish(status: &mut Status, control: &Control) {
    status.current_folder = None;
    if control.is_cancelled() {
        status.state = "cancelled".into();
        status.detail = "已停止；已保存的邮件保留，再次开始会核对并跳过相同邮件".into();
    } else if status.failed_count > 0 || status.total_count != Some(status.processed_count) {
        if status.failed_count == 0 {
            failure(status, "邮件统计或处理尚未完成，请重新下载");
        }
        status.state = "error".into();
        status.detail = format!("部分邮件未能保存；已保存内容保留。{}", status.detail);
    } else {
        status.state = "complete".into();
        status.detail = if status.filter_mode == FilterMode::None {
            "全部文件夹已处理；完整邮件与附件已保存为 EML".into()
        } else {
            "全部文件夹已处理；符合规则的邮件与附件已保存为 EML".into()
        };
    }
}

const PROBE_CHUNK: usize = 200;
const FETCH_BATCH_MAILS: usize = 20;
const FETCH_BATCH_BYTES: u64 = 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const MAX_RECONNECTS: u32 = 5;

/// 独立于 Tauri 的实际下载循环，便于用隔离服务器验证完整邮件与未读标记。
/// parent 是用户选择的父目录。取消时保留已提交文件，再次运行可核对复用。
#[cfg(test)]
pub(crate) async fn run_session<F>(
    session: &mut Imap,
    account: &Account,
    parent: &Path,
    inherit_filters: bool,
    control: Arc<Control>,
    progress: F,
) -> Status
where
    F: FnMut(Status) + Send,
{
    session.get_mut().set_download_timeout(true);
    run_session_resilient(
        session,
        account,
        parent,
        inherit_filters,
        None,
        0,
        control,
        || async { bail!("重连不可用") },
        progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_session_resilient<T, F, R, RFut>(
    session: &mut Session<T>,
    account: &Account,
    parent: &Path,
    inherit_filters: bool,
    body_store: Option<Arc<BodyStore>>,
    max_reconnects: u32,
    control: Arc<Control>,
    mut reconnect: R,
    mut progress: F,
) -> Status
where
    T: crate::lanes::Stream,
    F: FnMut(Status) + Send,
    R: FnMut() -> RFut,
    RFut: Future<Output = Result<Session<T>>>,
{
    let mut status = Status {
        state: "preparing".into(),
        detail: "正在读取所有邮件文件夹…".into(),
        inherit_filters,
        filter_mode: if inherit_filters {
            account.auto_download.filter_mode
        } else {
            FilterMode::None
        },
        keyword_scope: if inherit_filters && account.auto_download.filter_mode != FilterMode::None {
            account.auto_download.keyword_scope
        } else {
            KeywordScope::Any
        },
        ..Default::default()
    };
    if control.is_cancelled() {
        finish(&mut status, &control);
        progress(status.clone());
        return status;
    }
    let filter = match effective_filter(account, inherit_filters) {
        Ok(filter) => filter,
        Err(error) => {
            failure(&mut status, format!("下载过滤规则无效：{error:#}"));
            finish(&mut status, &control);
            progress(status.clone());
            return status;
        }
    };
    let root = match account_directory(parent, account) {
        Ok(root) => root,
        Err(error) => {
            failure(&mut status, format!("{error:#}"));
            finish(&mut status, &control);
            progress(status.clone());
            return status;
        }
    };
    status.directory = root.display().to_string();
    progress(status.clone());
    let result = tokio::select! {
        biased;
        _ = control.cancelled() => None,
        result = checked_folders(session) => Some(result),
    };
    let folders = match result {
        None => {
            finish(&mut status, &control);
            progress(status.clone());
            return status;
        }
        Some(Err(error)) => {
            failure(&mut status, format!("读取文件夹失败：{error:#}"));
            finish(&mut status, &control);
            progress(status.clone());
            return status;
        }
        Some(Ok(folders)) => folders,
    };
    status.folder_count = folders.len() as u64;
    status.state = "scanning".into();
    status.detail = "正在确认文件夹范围并统计邮件总数…".into();
    let mut plans = Vec::new();
    let mut reconnect_attempts = 0u32;
    // 单遍 EXAMINE + UID SEARCH 同时固定各文件夹边界并枚举有效 UID，省去重复 SELECT 往返。
    for folder in folders {
        if control.is_cancelled() {
            break;
        }
        status.current_folder = Some(folder.name.clone());
        progress(status.clone());
        if control.is_cancelled() {
            break;
        }
        let scanned = loop {
            let attempt = tokio::select! {
                biased;
                _ = control.cancelled() => break Ok(None),
                result = async {
                    let checkpoint = checked_boundary(session, &folder.path).await?;
                    let uids = planned_uids(session, checkpoint.last_uid, &control).await?;
                    Ok::<_, anyhow::Error>(uids.map(|uids| (checkpoint, uids)))
                } => result,
            };
            match attempt {
                Err(error)
                    if !connection_reusable(&error)
                        && reconnect_attempts < max_reconnects
                        && !control.is_cancelled() =>
                {
                    reconnect_attempts += 1;
                    let delay = Duration::from_secs(1u64 << (reconnect_attempts - 1));
                    tokio::select! {
                        biased;
                        _ = control.cancelled() => break Ok(None),
                        _ = tokio::time::sleep(delay) => {}
                    }
                    match reconnect().await {
                        Ok(next_session) => {
                            *session = next_session;
                            continue;
                        }
                        Err(re_err) => break Err(re_err),
                    }
                }
                other => break other,
            }
        };
        match scanned {
            Ok(Some((checkpoint, uids))) => {
                plans.push((folder, checkpoint, uids));
                status.folders_scanned += 1;
            }
            Ok(None) => break,
            Err(error) => {
                failure(
                    &mut status,
                    format!("统计 {} 的邮件失败：{error:#}", folder.name),
                );
                status.folders_done += 1;
                if !connection_reusable(&error) {
                    finish(&mut status, &control);
                    progress(status.clone());
                    return status;
                }
            }
        }
        progress(status.clone());
    }
    if !control.is_cancelled()
        && status.failed_count == 0
        && status.folders_scanned == status.folder_count
    {
        status.total_count = Some(plans.iter().map(|(_, _, uids)| uids.len() as u64).sum());
        progress(status.clone());
    }
    for (folder, checkpoint, uids) in plans {
        if control.is_cancelled() {
            break;
        }
        status.state = "downloading".into();
        if status.failed_count == 0 {
            status.detail = "正在保存完整邮件…".into();
        }
        status.current_folder = Some(folder.name.clone());
        progress(status.clone());
        let mut cursor = 0usize;
        let folder_result = loop {
            match download_folder(
                session,
                account,
                &root,
                &folder,
                checkpoint,
                &uids,
                &mut cursor,
                &filter,
                body_store.as_ref(),
                &control,
                &mut status,
                &mut progress,
            )
            .await
            {
                Ok(()) => break Ok(()),
                Err(error)
                    if !connection_reusable(&error)
                        && reconnect_attempts < max_reconnects
                        && !control.is_cancelled() =>
                {
                    reconnect_attempts += 1;
                    let delay = Duration::from_secs(1u64 << (reconnect_attempts - 1));
                    status.detail = format!(
                        "连接中断，正在第 {} 次重连并继续下载 {}…",
                        reconnect_attempts, folder.name
                    );
                    progress(status.clone());
                    tokio::select! {
                        biased;
                        _ = control.cancelled() => break Ok(()),
                        _ = tokio::time::sleep(delay) => {}
                    }
                    match reconnect().await {
                        Ok(next_session) => {
                            *session = next_session;
                            if status.failed_count == 0 {
                                status.detail = "正在保存完整邮件…".into();
                            }
                            continue;
                        }
                        Err(re_err) => break Err(re_err),
                    }
                }
                Err(error) => break Err(error),
            }
        };
        if let Err(error) = folder_result {
            failure(&mut status, format!("{}：{error:#}", folder.name));
            if !connection_reusable(&error) {
                status.folders_done += 1;
                break;
            }
        }
        if control.is_cancelled() {
            break;
        }
        status.folders_done += 1;
        progress(status.clone());
    }
    finish(&mut status, &control);
    progress(status.clone());
    status
}

#[allow(clippy::too_many_arguments)]
async fn download_folder<T, F>(
    session: &mut Session<T>,
    account: &Account,
    root: &Path,
    folder: &Folder,
    checkpoint: Checkpoint,
    uids: &[u32],
    cursor: &mut usize,
    filter: &Settings,
    body_store: Option<&Arc<BodyStore>>,
    control: &Arc<Control>,
    status: &mut Status,
    progress: &mut F,
) -> Result<()>
where
    T: crate::lanes::Stream,
    F: FnMut(Status) + Send,
{
    if *cursor >= uids.len() {
        return Ok(());
    }
    let mut mailbox_selected = false;
    let mut last_emit = Instant::now() - PROGRESS_INTERVAL;
    let namespace = crate::mail_ref::namespace(&account.id, account.receive_epoch);
    let mut emit_item = |status: &Status, progress: &mut F, force: bool| {
        if force || status.processed_count <= 5 || last_emit.elapsed() >= PROGRESS_INTERVAL {
            progress(status.clone());
            last_emit = Instant::now();
        }
    };

    while *cursor < uids.len() {
        if control.is_cancelled() {
            return Ok(());
        }
        let end = (*cursor + PROBE_CHUNK).min(uids.len());
        let chunk = &uids[*cursor..end];

        // 第一阶段：本地已登记归档零网络核验 + BodyStore 本地完整缓存复用
        let local_outcomes = {
            let gate = control.write_gate.clone().lock_owned().await;
            let control_clone = control.clone();
            let root_buf = root.to_path_buf();
            let folder_clone = folder.clone();
            let account_id = account.id.clone();
            let ns = namespace.clone();
            let filter_clone = filter.clone();
            let store_clone = body_store.cloned();
            let chunk_vec = chunk.to_vec();
            tokio::task::spawn_blocking(
                move || -> Result<Vec<(u32, Option<Result<SaveOutcome>>)>> {
                    let _gate = gate;
                    let existing_dir = find_folder_directory(&root_buf, &folder_clone.path);
                    let mut touched_dir: Option<PathBuf> = None;
                    let mut results = Vec::with_capacity(chunk_vec.len());
                    for uid in chunk_vec {
                        if control_clone.is_cancelled() {
                            break;
                        }
                        if let Some(ref dir) = existing_dir {
                            match auto_download::verify_archived_local(
                                dir,
                                &account_id,
                                checkpoint,
                                uid,
                                &filter_clone,
                            ) {
                                Ok(Some(true)) => {
                                    results.push((uid, Some(Ok(SaveOutcome::Existing))));
                                    continue;
                                }
                                Ok(Some(false)) => {
                                    results.push((uid, Some(Ok(SaveOutcome::Skipped))));
                                    continue;
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    results.push((uid, Some(Err(err))));
                                    continue;
                                }
                            }
                        }
                        if let Some(ref disk) = store_clone
                            && let Some(raw) = auto_download::cached_verified_raw(
                                disk,
                                &ns,
                                &folder_clone.path,
                                checkpoint.uid_validity,
                                uid,
                                None,
                            )
                        {
                            match save_filtered_message_opts(
                                &root_buf,
                                &folder_clone,
                                &account_id,
                                checkpoint,
                                uid,
                                &raw,
                                &filter_clone,
                                false,
                            ) {
                                Ok((outcome, saved_dir)) => {
                                    if saved_dir.is_some() {
                                        touched_dir = saved_dir;
                                    }
                                    results.push((uid, Some(Ok(outcome))));
                                }
                                Err(err) => results.push((uid, Some(Err(err)))),
                            }
                            continue;
                        }
                        results.push((uid, None));
                    }
                    if let Some(dir) = touched_dir {
                        auto_download::sync_archive_directories(&dir)?;
                    }
                    Ok(results)
                },
            )
            .await
            .context("本地归档核验任务中断")??
        };

        let mut unresolved = Vec::new();
        for (idx, (uid, local_res)) in local_outcomes.into_iter().enumerate() {
            match local_res {
                Some(Ok(outcome)) => {
                    record_outcome(status, outcome);
                    emit_item(status, progress, false);
                    if unresolved.is_empty() {
                        *cursor += 1;
                    }
                    if control.is_cancelled() {
                        return Ok(());
                    }
                }
                Some(Err(err)) => {
                    message_failure(status, format!("{} / UID {}：{err:#}", folder.name, uid));
                    emit_item(status, progress, true);
                    if unresolved.is_empty() {
                        *cursor += 1;
                    }
                    if control.is_cancelled() {
                        return Ok(());
                    }
                }
                None => unresolved.push((idx, uid)),
            }
        }
        if unresolved.is_empty() {
            *cursor = end;
            continue;
        }

        // 需要走网络拉取剩余 UID 时再确认 EXAMINE 选中当前文件夹（若整夹全部本地命中则零 EXAMINE）
        if !mailbox_selected {
            let mailbox = tokio::select! {
                biased;
                _ = control.cancelled() => return Ok(()),
                result = checked_boundary(session, &folder.path) => result?,
            };
            if mailbox.uid_validity != checkpoint.uid_validity {
                bail!("文件夹已被服务器重建，请重新开始下载");
            }
            mailbox_selected = true;
        }

        let probe_uids: Vec<u32> = unresolved.iter().map(|&(_, uid)| uid).collect();
        let probes = tokio::select! {
            biased;
            _ = control.cancelled() => return Ok(()),
            result = checked_message_probes(session, &probe_uids, filter.filter_mode != FilterMode::None) => result?,
        };

        let mut to_download: Vec<(u32, Option<u32>)> = Vec::new();
        for (_, uid) in unresolved {
            if control.is_cancelled() {
                return Ok(());
            }
            let Some(probe) = probes.get(&uid) else {
                let still_exists = tokio::select! {
                    biased;
                    _ = control.cancelled() => return Ok(()),
                    result = checked_search(session, uid, uid) => result?,
                };
                if still_exists.contains(&uid) {
                    bail!("邮件仍存在，但服务器没有返回元数据，请重新下载");
                }
                record_outcome(status, SaveOutcome::Vanished);
                emit_item(status, progress, false);
                continue;
            };
            if filter.filter_mode != FilterMode::None
                && let Some(header) = probe.header.as_deref()
            {
                match filter.decide_from_headers(header) {
                    Ok(FilterDecision::Skip) => {
                        record_outcome(status, SaveOutcome::Skipped);
                        emit_item(status, progress, false);
                        continue;
                    }
                    Ok(FilterDecision::Save | FilterDecision::NeedBody) => {}
                    Err(error) => {
                        message_failure(
                            status,
                            format!("{} / UID {}：{error:#}", folder.name, uid),
                        );
                        emit_item(status, progress, true);
                        continue;
                    }
                }
            }
            to_download.push((uid, probe.size));
        }

        let mut dl_idx = 0usize;
        while dl_idx < to_download.len() {
            if control.is_cancelled() {
                return Ok(());
            }
            let (first_uid, first_size) = to_download[dl_idx];
            if first_size.is_some_and(|sz| sz > LARGE_MESSAGE_THRESHOLD) {
                dl_idx += 1;
                let raw = tokio::select! {
                    biased;
                    _ = control.cancelled() => return Ok(()),
                    result = checked_raw_message_sized(session, first_uid, first_size) => result,
                };
                let raw = match raw {
                    Ok(Some(raw)) => raw,
                    Ok(None) => {
                        record_outcome(status, SaveOutcome::Vanished);
                        emit_item(status, progress, false);
                        continue;
                    }
                    Err(error) if connection_reusable(&error) => {
                        message_failure(
                            status,
                            format!("{} / UID {}：{error:#}", folder.name, first_uid),
                        );
                        emit_item(status, progress, true);
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let gate = control.write_gate.clone().lock_owned().await;
                let control_clone = control.clone();
                let root_buf = root.to_path_buf();
                let save_folder = folder.clone();
                let id = account.id.clone();
                let filter_clone = filter.clone();
                let saved = tokio::task::spawn_blocking(move || {
                    let _gate = gate;
                    if control_clone.is_cancelled() {
                        return Ok(None);
                    }
                    save_filtered_message_opts(
                        &root_buf,
                        &save_folder,
                        &id,
                        checkpoint,
                        first_uid,
                        &raw,
                        &filter_clone,
                        true,
                    )
                    .map(|(outcome, _)| Some(outcome))
                })
                .await
                .context("邮件保存任务中断")?;
                match saved {
                    Ok(Some(outcome)) => {
                        record_outcome(status, outcome);
                        emit_item(status, progress, false);
                    }
                    Ok(None) => return Ok(()),
                    Err(error) => {
                        message_failure(
                            status,
                            format!("{} / UID {}：{error:#}", folder.name, first_uid),
                        );
                        emit_item(status, progress, true);
                    }
                }
                continue;
            }

            // 聚合小邮件批次（<= 20 封 && <= 1 MiB）
            let mut batch_uids = Vec::with_capacity(FETCH_BATCH_MAILS);
            let mut batch_bytes = 0u64;
            while dl_idx < to_download.len() && batch_uids.len() < FETCH_BATCH_MAILS {
                let (uid, sz_opt) = to_download[dl_idx];
                if sz_opt.is_some_and(|sz| sz > LARGE_MESSAGE_THRESHOLD) {
                    break;
                }
                let est = u64::from(sz_opt.unwrap_or(16 * 1024));
                if !batch_uids.is_empty() && batch_bytes + est > FETCH_BATCH_BYTES {
                    break;
                }
                batch_uids.push(uid);
                batch_bytes += est;
                dl_idx += 1;
            }

            let fetched_batch = tokio::select! {
                biased;
                _ = control.cancelled() => return Ok(()),
                result = checked_raw_batch(session, &batch_uids) => result,
            };
            let mut raw_map = match fetched_batch {
                Ok(map) => map,
                Err(error) if connection_reusable(&error) && batch_uids.len() == 1 => {
                    message_failure(
                        status,
                        format!("{} / UID {}：{error:#}", folder.name, batch_uids[0]),
                    );
                    emit_item(status, progress, true);
                    continue;
                }
                Err(error) => return Err(error),
            };

            let mut sync_dir_path: Option<PathBuf> = None;
            let mut cancelled_mid_batch = false;
            for uid in batch_uids {
                if control.is_cancelled() {
                    cancelled_mid_batch = true;
                    break;
                }
                let Some(raw) = raw_map.remove(&uid) else {
                    let still_exists = tokio::select! {
                        biased;
                        _ = control.cancelled() => {
                            cancelled_mid_batch = true;
                            break;
                        }
                        result = checked_search(session, uid, uid) => result?,
                    };
                    if still_exists.contains(&uid) {
                        bail!("邮件仍存在，但服务器没有返回原文，请重新下载");
                    }
                    record_outcome(status, SaveOutcome::Vanished);
                    emit_item(status, progress, false);
                    continue;
                };
                let gate = control.write_gate.clone().lock_owned().await;
                let control_clone = control.clone();
                let root_buf = root.to_path_buf();
                let save_folder = folder.clone();
                let id = account.id.clone();
                let filter_clone = filter.clone();
                let saved = tokio::task::spawn_blocking(move || {
                    let _gate = gate;
                    if control_clone.is_cancelled() {
                        return Ok(None);
                    }
                    save_filtered_message_opts(
                        &root_buf,
                        &save_folder,
                        &id,
                        checkpoint,
                        uid,
                        &raw,
                        &filter_clone,
                        false,
                    )
                    .map(Some)
                })
                .await
                .context("邮件保存任务中断")?;
                match saved {
                    Ok(Some((outcome, dir_opt))) => {
                        if dir_opt.is_some() {
                            sync_dir_path = dir_opt;
                        }
                        record_outcome(status, outcome);
                        emit_item(status, progress, false);
                    }
                    Ok(None) => {
                        cancelled_mid_batch = true;
                        break;
                    }
                    Err(error) => {
                        message_failure(
                            status,
                            format!("{} / UID {}：{error:#}", folder.name, uid),
                        );
                        emit_item(status, progress, true);
                    }
                }
            }
            if let Some(dir) = sync_dir_path {
                let gate = control.write_gate.clone().lock_owned().await;
                tokio::task::spawn_blocking(move || {
                    let _gate = gate;
                    auto_download::sync_archive_directories(&dir)
                })
                .await
                .context("同步邮件目录中断")??;
            }
            if cancelled_mid_batch {
                return Ok(());
            }
        }
        *cursor = end;
    }
    Ok(())
}

/// 只发布仍属于当前任务的状态；移除账号或新任务开始后，旧任务不能覆盖界面。
fn publish(app: &AppHandle, account_id: &str, control: &Arc<Control>, mut status: Status) {
    let state = app.state::<AppState>();
    let mut tasks = state.bulk_downloads.lock().unwrap();
    let Some(task) = tasks.get_mut(account_id) else {
        return;
    };
    if !Arc::ptr_eq(&task.control, control) {
        return;
    }
    if control.is_cancelled() && status.is_active() {
        status.state = "cancelling".into();
    }
    task.status = status.clone();
    sync::emit(app, Event::BulkDownload { account_id, status });
}

/// 每个任务独立登录，与常驻同步和按需命令连接互不占用。
pub async fn watch(
    app: AppHandle,
    account: Account,
    secrets: crate::credentials::AccountSecrets,
    parent: PathBuf,
    control: Arc<Control>,
    mut status: Status,
) {
    let body_store = app.state::<AppState>().body_store();
    let login = tokio::select! {
        biased;
        _ = control.cancelled() => None,
        result = imap::login_with_proxy(&account, &secrets.password, secrets.proxy_password()) => Some(result),
    };
    match login {
        Some(Ok(mut session)) => {
            session.get_mut().set_download_timeout(true);
            let reconnect_acct = account.clone();
            let reconnect_secrets = secrets.clone();
            run_session_resilient(
                &mut session,
                &account,
                &parent,
                status.inherit_filters,
                body_store,
                MAX_RECONNECTS,
                control.clone(),
                || {
                    let acct = reconnect_acct.clone();
                    let sec = reconnect_secrets.clone();
                    async move {
                        let mut next =
                            imap::login_with_proxy(&acct, &sec.password, sec.proxy_password())
                                .await?;
                        next.get_mut().set_download_timeout(true);
                        Ok(next)
                    }
                },
                |status| publish(&app, &account.id, &control, status),
            )
            .await;
            // Drop 关闭专属连接；取消不等待 LOGOUT 的网络往返。
        }
        Some(Err(error)) => {
            failure(&mut status, format!("连接邮箱失败：{error:#}"));
            finish(&mut status, &control);
            publish(&app, &account.id, &control, status);
        }
        None => {
            finish(&mut status, &control);
            publish(&app, &account.id, &control, status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
    use tokio::time::timeout;

    #[test]
    fn bulk_status_exposes_filter_defaults() {
        let status = serde_json::to_value(Status::default()).unwrap();
        assert_eq!(status["inheritFilters"], false);
        assert_eq!(status["filterMode"], "none");
        assert_eq!(status["keywordScope"], "any");
        assert_eq!(status["skippedCount"], 0);
    }

    #[test]
    fn bulk_progress_starts_unknown_and_scanning_is_active() {
        let status = serde_json::to_value(Status::default()).unwrap();
        assert_eq!(status.get("totalCount"), Some(&serde_json::Value::Null));
        assert_eq!(status["processedCount"], 0);
        assert_eq!(status["vanishedCount"], 0);
        assert_eq!(status["foldersScanned"], 0);
        assert!(
            Status {
                state: "scanning".into(),
                ..Default::default()
            }
            .is_active()
        );
    }

    async fn response_session(
        response: &str,
        completion: Option<&str>,
    ) -> async_imap::Session<DuplexStream> {
        let (client, server) = tokio::io::duplex(8192);
        let response = response.to_string();
        let completion = completion.map(str::to_string);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(format!("{tag} OK login complete\r\n").as_bytes())
                .await
                .unwrap();
            line.clear();
            server.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap().to_string();
            server
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
            if let Some(completion) = completion {
                server
                    .get_mut()
                    .write_all(format!("{tag} {completion}\r\n").as_bytes())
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
    async fn bulk_plan_counts_actual_uids_with_gaps_and_ignores_duplicates_and_new_mail() {
        let mut session =
            response_session("* SEARCH 1002 1001 1 501 2 1 0\r\n", Some("OK done")).await;
        let planned = planned_uids(&mut session, 1001, &Control::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(planned, [1, 2, 501, 1001]);
        assert_eq!(
            planned.len(),
            4,
            "UID upper bound must not be treated as total count"
        );

        let mut empty = response_session("* SEARCH\r\n", Some("OK done")).await;
        assert_eq!(
            planned_uids(&mut empty, 18, &Control::default())
                .await
                .unwrap(),
            Some(vec![])
        );
        let mut never_sent = response_session("", None).await;
        assert_eq!(
            planned_uids(&mut never_sent, 0, &Control::default())
                .await
                .unwrap(),
            Some(vec![])
        );
    }

    #[tokio::test]
    async fn bulk_incomplete_scan_never_supplies_a_partial_plan() {
        for completion in [Some("NO denied"), Some("BAD failed"), None] {
            let mut session = response_session("* SEARCH 1 4\r\n", completion).await;
            assert!(
                planned_uids(&mut session, 4, &Control::default())
                    .await
                    .is_err()
            );
        }
        let mut missing_search = response_session("* 2 EXISTS\r\n", Some("OK done")).await;
        assert!(
            planned_uids(&mut missing_search, 4, &Control::default())
                .await
                .is_err()
        );
        let control = Control::default();
        control.cancel();
        let mut cancelled = response_session("* SEARCH 1 4\r\n", Some("OK done")).await;
        assert_eq!(
            planned_uids(&mut cancelled, 4, &control).await.unwrap(),
            None
        );
    }

    #[test]
    fn bulk_progress_counts_terminal_mail_outcomes_but_not_folder_failures() {
        let mut status = Status {
            total_count: Some(5),
            ..Default::default()
        };
        record_outcome(&mut status, SaveOutcome::Saved);
        record_outcome(&mut status, SaveOutcome::Existing);
        record_outcome(&mut status, SaveOutcome::Skipped);
        record_outcome(&mut status, SaveOutcome::Vanished);
        message_failure(&mut status, "mail parse failed");
        assert_eq!(status.processed_count, 5);
        assert_eq!(status.saved_count, 1);
        assert_eq!(status.existing_count, 1);
        assert_eq!(status.skipped_count, 1);
        assert_eq!(status.vanished_count, 1);
        assert_eq!(status.failed_count, 1);
        failure(&mut status, "folder inaccessible");
        assert_eq!(status.processed_count, 5);
        assert_eq!(status.failed_count, 2);
        finish(&mut status, &Control::default());
        assert_eq!(status.state, "error");
        assert_eq!(status.total_count, Some(5));
    }

    #[test]
    fn bulk_completion_requires_known_total_and_all_planned_mail_processed() {
        for total_count in [None, Some(1)] {
            let mut incomplete = Status {
                total_count,
                ..Default::default()
            };
            finish(&mut incomplete, &Control::default());
            assert_eq!(incomplete.state, "error");
            assert_eq!(incomplete.processed_count, 0);
        }
        let mut empty = Status {
            total_count: Some(0),
            ..Default::default()
        };
        finish(&mut empty, &Control::default());
        assert_eq!(empty.state, "complete");
        let mut vanished = Status {
            total_count: Some(1),
            ..Default::default()
        };
        record_outcome(&mut vanished, SaveOutcome::Vanished);
        finish(&mut vanished, &Control::default());
        assert_eq!(vanished.state, "complete");
        assert_eq!(vanished.skipped_count, 0);
    }

    #[tokio::test]
    async fn bulk_rejects_tagged_no_bad_and_incomplete_command_results() {
        for (command, partial) in [
            ("LIST \"\" \"*\"", "* LIST () \"/\" \"INBOX\"\r\n"),
            ("UID SEARCH ALL", "* SEARCH 1 2 3\r\n"),
            (
                "UID FETCH 1 (UID BODY.PEEK[])",
                "* 1 FETCH (UID 1 BODY[] {4}\r\nmail)\r\n",
            ),
            (
                "EXAMINE \"INBOX\"",
                "* OK [UIDVALIDITY 1] valid\r\n* OK [UIDNEXT 2] next\r\n",
            ),
        ] {
            for completion in [Some("NO denied"), Some("BAD failed"), None] {
                let mut session = response_session(partial, completion).await;
                assert!(
                    checked_command(&mut session, command).await.is_err(),
                    "accepted {command} / {completion:?}"
                );
            }
            let mut session = response_session(partial, Some("OK done")).await;
            assert!(
                !checked_command(&mut session, command)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[tokio::test]
    async fn bulk_transport_errors_must_not_reuse_the_connection() {
        assert!(!connection_reusable(
            &std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into()
        ));
        assert!(!connection_reusable(
            &async_imap::error::Error::ConnectionLost.into()
        ));
        let elapsed = timeout(Duration::ZERO, tokio::time::sleep(Duration::from_secs(1)))
            .await
            .unwrap_err();
        assert!(!connection_reusable(&elapsed.into()));
        for proxy_err in [
            crate::proxy::ProxyError::Unreachable("down".into()),
            crate::proxy::ProxyError::ConnectFailed("502".into()),
            crate::proxy::ProxyError::AuthFailed("407".into()),
            crate::proxy::ProxyError::Config("bad".into()),
        ] {
            assert!(!connection_reusable(&anyhow::Error::from(proxy_err)));
        }
        assert!(connection_reusable(
            &async_imap::error::Error::No("no access".into()).into()
        ));
    }

    fn account(id: &str) -> Account {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind":"custom", "email":"test@example.test", "name":"Test",
            "imapHost":"localhost", "imapPort":3993, "smtpHost":"localhost", "smtpPort":3465
        }))
        .unwrap()
    }

    #[test]
    fn bulk_filters_are_opt_in_and_snapshot_saved_rules_without_auto_enabled() {
        let mut acct = account("filter-snapshot");
        acct.auto_download.filter_mode = FilterMode::Blacklist;
        acct.auto_download.keywords = vec![" invoice ".into()];
        assert!(!acct.auto_download.enabled);
        let saved = acct.auto_download.clone();
        let raw = b"From: sender@example.test\r\nSubject: Invoice ready\r\n\r\nPayment attached";
        let off = effective_filter(&acct, false).unwrap();
        assert_eq!(off.filter_mode, FilterMode::None);
        assert!(off.should_save(raw).unwrap());
        let blacklist = effective_filter(&acct, true).unwrap();
        assert_eq!(blacklist.filter_mode, FilterMode::Blacklist);
        assert!(!blacklist.should_save(raw).unwrap());
        assert_eq!(acct.auto_download, saved);

        acct.auto_download.filter_mode = FilterMode::Whitelist;
        let whitelist = effective_filter(&acct, true).unwrap();
        assert!(whitelist.should_save(raw).unwrap());
        acct.auto_download.keywords = vec!["missing".into()];
        assert!(whitelist.should_save(raw).unwrap(), "run snapshot changed");
        assert!(
            !effective_filter(&acct, true)
                .unwrap()
                .should_save(raw)
                .unwrap()
        );

        acct.auto_download.filter_mode = FilterMode::None;
        let none = effective_filter(&acct, true).unwrap();
        assert_eq!(none.filter_mode, FilterMode::None);
        assert!(none.should_save(b"unparseable").unwrap());
    }

    #[test]
    fn bulk_invalid_inherited_rules_fail_but_unselected_rules_are_ignored() {
        let mut acct = account("invalid-rules");
        acct.auto_download.filter_mode = FilterMode::Whitelist;
        for keywords in [vec![], vec!["   ".into()], vec!["中".repeat(201)]] {
            acct.auto_download.keywords = keywords;
            assert!(effective_filter(&acct, true).is_err());
            assert!(effective_filter(&acct, false).is_ok());
        }
        acct.auto_download.filter_mode = FilterMode::None;
        assert!(effective_filter(&acct, true).is_ok());
    }

    #[test]
    fn bulk_field_snapshot_keeps_active_scope_and_never_inherits_inactive_drafts() {
        let mut acct = account("field-snapshot");
        acct.auto_download = serde_json::from_value(serde_json::json!({
            "keywordScope":"fields", "filterMode":"blacklist", "keywords":["inactive"],
            "fieldKeywords":{"subject":["notice"], "recipient":[" Target@Example.test "]}
        }))
        .unwrap();
        let raw = b"Subject: ordinary\r\nTo: target@example.test\r\n\r\nbody";
        let snapshot = effective_filter(&acct, true).unwrap();
        assert_eq!(snapshot.keyword_scope, KeywordScope::Fields);
        assert!(snapshot.keywords.is_empty());
        assert!(!snapshot.should_save(raw).unwrap());
        acct.auto_download.field_keywords.recipient = vec!["unrelated".into()];
        assert!(!snapshot.should_save(raw).unwrap());
        assert!(
            effective_filter(&acct, true)
                .unwrap()
                .should_save(raw)
                .unwrap()
        );
        let unfiltered = effective_filter(&acct, false).unwrap();
        assert_eq!(unfiltered.filter_mode, FilterMode::None);
        assert_eq!(unfiltered.keyword_scope, KeywordScope::Any);
        assert!(unfiltered.should_save(b"invalid MIME").unwrap());
        acct.auto_download.field_keywords = Default::default();
        assert!(effective_filter(&acct, true).is_err());
        acct.auto_download.filter_mode = FilterMode::None;
        assert_eq!(
            effective_filter(&acct, true).unwrap().keyword_scope,
            KeywordScope::Any
        );
        // Invalid inactive drafts do not affect a run that uses the other valid mode.
        acct.auto_download.filter_mode = FilterMode::Whitelist;
        acct.auto_download.keyword_scope = KeywordScope::Any;
        acct.auto_download.field_keywords.body = vec!["x".repeat(201)];
        assert!(effective_filter(&acct, true).is_ok());
    }

    #[test]
    fn bulk_filtering_precedes_file_creation_and_preserves_excluded_existing_files() {
        let parent = tempfile::tempdir().unwrap();
        let mut acct = account("filter-files");
        acct.auto_download.filter_mode = FilterMode::Blacklist;
        acct.auto_download.keywords = vec!["invoice".into()];
        let blacklist = effective_filter(&acct, true).unwrap();
        acct.auto_download.filter_mode = FilterMode::Whitelist;
        let whitelist = effective_filter(&acct, true).unwrap();
        let root = account_directory(parent.path(), &acct).unwrap();
        let folder = folder("INBOX");
        let checkpoint = Checkpoint {
            uid_validity: 51,
            last_uid: 2,
        };
        let raw = b"Subject: Invoice ready\r\n\r\nPayment attached";

        assert_eq!(
            save_filtered_message(&root, &folder, &acct.id, checkpoint, 1, raw, &blacklist)
                .unwrap(),
            SaveOutcome::Skipped
        );
        assert_eq!(
            fs::read_dir(&root).unwrap().count(),
            1,
            "filter must not create a folder or mail file"
        );
        assert_eq!(
            save_filtered_message(&root, &folder, &acct.id, checkpoint, 1, raw, &whitelist)
                .unwrap(),
            SaveOutcome::Saved
        );
        assert_eq!(
            save_filtered_message(&root, &folder, &acct.id, checkpoint, 1, raw, &whitelist)
                .unwrap(),
            SaveOutcome::Existing
        );
        let dir = stable_folder_directory(&root, &folder).unwrap();
        let path = dir.join("Invoice ready.eml");
        fs::write(&path, b"previous local content").unwrap();
        assert_eq!(
            save_filtered_message(&root, &folder, &acct.id, checkpoint, 1, raw, &blacklist)
                .unwrap(),
            SaveOutcome::Skipped
        );
        assert_eq!(fs::read(&path).unwrap(), b"previous local content");
        assert!(
            save_filtered_message(&root, &folder, &acct.id, checkpoint, 1, raw, &whitelist)
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"previous local content");
    }

    #[test]
    fn bulk_filter_parse_errors_are_failures_and_keep_status_rule_metadata() {
        let parent = tempfile::tempdir().unwrap();
        let mut acct = account("decode-error");
        acct.auto_download.filter_mode = FilterMode::Blacklist;
        acct.auto_download.keywords = vec!["invoice".into()];
        let filter = effective_filter(&acct, true).unwrap();
        let root = account_directory(parent.path(), &acct).unwrap();
        let invalid = b"Subject: broken\r\nContent-Type: text/plain\r\nContent-Transfer-Encoding: base64\r\n\r\n%%%%";
        let error = save_filtered_message(
            &root,
            &folder("INBOX"),
            &acct.id,
            Checkpoint {
                uid_validity: 52,
                last_uid: 1,
            },
            1,
            invalid,
            &filter,
        )
        .unwrap_err();
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let mut status = Status {
            inherit_filters: true,
            filter_mode: filter.filter_mode,
            skipped_count: 2,
            ..Default::default()
        };
        failure(&mut status, error);
        finish(&mut status, &Control::default());
        assert_eq!(status.state, "error");
        assert_eq!(status.failed_count, 1);
        assert_eq!(status.skipped_count, 2);
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["inheritFilters"], true);
        assert_eq!(value["filterMode"], "blacklist");
        assert_eq!(value["skippedCount"], 2);
        let control = Control::default();
        control.cancel();
        finish(&mut status, &control);
        assert_eq!(status.state, "cancelled");
        assert!(status.inherit_filters);
        assert_eq!(status.filter_mode, FilterMode::Blacklist);
    }

    fn folder(path: &str) -> Folder {
        Folder {
            path: path.into(),
            name: "项目资料".into(),
            role: "other".into(),
        }
    }

    #[test]
    fn bulk_paths_are_readable_stable_and_isolated() {
        let parent = tempfile::tempdir().unwrap();
        let one = account_directory(parent.path(), &account("one")).unwrap();
        let two = account_directory(parent.path(), &account("two")).unwrap();
        assert_ne!(one, two);
        assert_eq!(
            one,
            account_directory(parent.path(), &account("one")).unwrap()
        );
        let a = stable_folder_directory(&one, &folder("../escape")).unwrap();
        let b = stable_folder_directory(&one, &folder("..\\escape")).unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with(&one));
        assert_eq!(a.parent(), Some(one.as_path()));
        assert!(
            a.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("项目资料")
        );
    }

    #[test]
    fn bulk_retries_reuse_exact_original_without_overwriting_conflicts() {
        let parent = tempfile::tempdir().unwrap();
        let acct = account("one");
        let root = account_directory(parent.path(), &acct).unwrap();
        let raw = b"Subject: Test\r\n\r\nwhole email\0binary attachment";
        let checkpoint = Checkpoint {
            uid_validity: 23,
            last_uid: 1,
        };
        assert!(!save_message(&root, &folder("INBOX"), &acct.id, checkpoint, 1, raw).unwrap());
        assert!(save_message(&root, &folder("INBOX"), &acct.id, checkpoint, 1, raw).unwrap());
        assert!(
            save_message(&root, &folder("INBOX"), &acct.id, checkpoint, 1, b"changed").is_err()
        );
        assert!(!save_message(&root, &folder("Sent"), &acct.id, checkpoint, 1, raw).unwrap());
        assert!(
            !save_message(
                &root,
                &folder("INBOX"),
                &acct.id,
                Checkpoint {
                    uid_validity: 24,
                    last_uid: 1
                },
                1,
                raw
            )
            .unwrap()
        );
        let dir = stable_folder_directory(&root, &folder("INBOX")).unwrap();
        let path = dir.join("Test.eml");
        assert_eq!(fs::read(path).unwrap(), raw);
    }

    #[cfg(unix)]
    #[test]
    fn bulk_rejects_symlinked_account_and_folder_directories() {
        use std::os::unix::fs::symlink;
        let parent = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let acct = account("one");
        let root = account_directory(parent.path(), &acct).unwrap();
        let dir = stable_folder_directory(&root, &folder("INBOX")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        symlink(outside.path(), &dir).unwrap();
        assert!(stable_folder_directory(&root, &folder("INBOX")).is_err());
        fs::remove_file(&dir).unwrap();
        fs::remove_dir_all(&root).unwrap();
        symlink(outside.path(), &root).unwrap();
        assert!(account_directory(parent.path(), &acct).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn bulk_cancel_wakes_waiters_and_blocks_future_file_commits() {
        let control = Arc::new(Control::default());
        let waiting = control.clone();
        let task = tokio::spawn(async move { waiting.cancelled().await });
        control.cancel();
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(control.is_cancelled());
        control.cancelled().await;
    }

    /// macOS 覆盖 /var → /private/var；Windows 保留相同身份查找用例并使用真实路径。
    fn linked_tempdir() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
        let real = tempfile::tempdir().unwrap();
        let links = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let link = links.path().join("tmp");
        #[cfg(unix)]
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        #[cfg(not(unix))]
        let link = real.path().to_path_buf();
        (real, links, link)
    }

    #[test]
    fn finds_account_and_folder_directories_by_identity() {
        let (_real, _links, parent) = linked_tempdir();
        let root = account_directory(&parent, &account("one")).unwrap();
        let inbox = stable_folder_directory(&root, &folder("INBOX")).unwrap();
        let other = stable_folder_directory(&root, &folder("Archive/2024")).unwrap();
        assert_eq!(find_account_directory(&parent, "one"), Some(root.clone()));
        assert_eq!(find_folder_directory(&root, "INBOX"), Some(inbox));
        assert_eq!(find_folder_directory(&root, "Archive/2024"), Some(other));
        assert_eq!(find_folder_directory(&root, "Sent"), None);
    }

    #[test]
    fn finds_folder_and_account_after_directories_were_renamed() {
        let (_real, _links, parent) = linked_tempdir();
        let root = account_directory(&parent, &account("one")).unwrap();
        let inbox = stable_folder_directory(&root, &folder("INBOX")).unwrap();
        let renamed = root.join("收件箱");
        fs::rename(&inbox, &renamed).unwrap();
        assert_eq!(find_folder_directory(&root, "INBOX"), Some(renamed));
        let moved = parent.join("mail");
        fs::rename(&root, &moved).unwrap();
        // 返回的是真实路径（不经过符号链接）
        assert_eq!(
            find_account_directory(&parent, "one"),
            Some(fs::canonicalize(moved).unwrap())
        );
    }

    #[test]
    fn does_not_mix_accounts() {
        let (_real, _links, parent) = linked_tempdir();
        account_directory(&parent, &account("one")).unwrap();
        let two = account_directory(&parent, &account("two")).unwrap();
        assert_eq!(find_account_directory(&parent, "two"), Some(two));
        assert_eq!(find_account_directory(&parent, "three"), None);
    }

    #[test]
    fn lookup_creates_nothing() {
        let parent = tempfile::tempdir().unwrap();
        let missing = parent.path().join("missing");
        assert_eq!(find_account_directory(&missing, "one"), None);
        assert!(!missing.exists());
        assert_eq!(find_account_directory(parent.path(), "one"), None);
        assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn lookup_ignores_symlinks() {
        use std::os::unix::fs::symlink;
        let parent = tempfile::tempdir().unwrap();

        // 链接到别处的账号目录不算
        let elsewhere = tempfile::tempdir().unwrap();
        let real = account_directory(elsewhere.path(), &account("one")).unwrap();
        symlink(&real, parent.path().join("link")).unwrap();
        assert_eq!(find_account_directory(parent.path(), "one"), None);

        // 标记文件是符号链接也不算
        let other = tempfile::tempdir().unwrap();
        let dir = other.path().join("x");
        fs::create_dir(&dir).unwrap();
        symlink(
            real.join(".mailpulse-identity"),
            dir.join(".mailpulse-identity"),
        )
        .unwrap();
        assert_eq!(find_account_directory(other.path(), "one"), None);
    }

    #[cfg(windows)]
    #[test]
    fn bulk_lookup_and_writes_reject_junction_directories() {
        let parent = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let account = account("one");
        let root = account_directory(parent.path(), &account).unwrap();
        let inbox = stable_folder_directory(&root, &folder("INBOX")).unwrap();
        fs::remove_dir_all(&inbox).unwrap();
        crate::private_fs::test_junction(outside.path(), &inbox);
        assert!(stable_folder_directory(&root, &folder("INBOX")).is_err());
        assert!(find_folder_directory(&root, "INBOX").is_none());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    async fn scripted_bulk_session(
        mails: Vec<(u32, String)>,
        disconnect_first_fetch: Option<Arc<AtomicBool>>,
        observed: Arc<std::sync::Mutex<Vec<String>>>,
    ) -> async_imap::Session<DuplexStream> {
        let (client, server) = tokio::io::duplex(65536);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut line = String::new();
            while server.read_line(&mut line).await.unwrap_or(0) > 0 {
                let trimmed = line.trim_end().to_string();
                let mut parts = trimmed.splitn(2, ' ');
                let tag = parts.next().unwrap().to_string();
                let cmd = parts.next().unwrap_or("").to_string();
                observed.lock().unwrap().push(cmd.clone());
                let upper = cmd.to_ascii_uppercase();
                let mut body = String::new();
                if upper.starts_with("LOGIN ") {
                    // immediate OK
                } else if upper == "LIST \"\" \"*\"" {
                    body.push_str("* LIST () \"/\" \"INBOX\"\r\n");
                } else if upper.starts_with("EXAMINE ") {
                    let next_uid = mails.iter().map(|(u, _)| *u).max().unwrap_or(0) + 1;
                    body.push_str(&format!(
                        "* OK [UIDVALIDITY 7] valid\r\n* OK [UIDNEXT {next_uid}] next\r\n"
                    ));
                } else if upper.starts_with("UID SEARCH UID ") {
                    let uids: Vec<String> = mails.iter().map(|(u, _)| u.to_string()).collect();
                    if uids.is_empty() {
                        body.push_str("* SEARCH\r\n");
                    } else {
                        body.push_str(&format!("* SEARCH {}\r\n", uids.join(" ")));
                    }
                } else if upper.starts_with("UID FETCH ") {
                    if let Some(ref flag) = disconnect_first_fetch
                        && flag.swap(false, Ordering::SeqCst)
                    {
                        break; // Simulate sudden TCP drop
                    }
                    let set_str = cmd
                        .strip_prefix("UID FETCH ")
                        .unwrap()
                        .split_whitespace()
                        .next()
                        .unwrap();
                    let matches_uid = |u: u32| -> bool {
                        set_str.split(',').any(|part| {
                            if let Some((a, b)) = part.split_once(':') {
                                let lo: u32 = a.parse().unwrap();
                                let hi: u32 = b.parse().unwrap();
                                u >= lo && u <= hi
                            } else {
                                part.parse::<u32>().unwrap() == u
                            }
                        })
                    };
                    for (idx, (uid, raw)) in mails.iter().enumerate() {
                        if !matches_uid(*uid) {
                            continue;
                        }
                        let seq = idx + 1;
                        if upper.contains("BODY.PEEK[HEADER]") {
                            let hdr_end = raw.find("\r\n\r\n").map(|i| i + 4).unwrap_or(raw.len());
                            let hdr = &raw[..hdr_end];
                            body.push_str(&format!(
                                "* {seq} FETCH (UID {uid} RFC822.SIZE {} INTERNALDATE \"02-Jan-2025 03:04:05 +0000\" BODY[HEADER] {{{}}}\r\n{hdr})\r\n",
                                raw.len(),
                                hdr.len()
                            ));
                        } else if upper.contains("BODY.PEEK[]") {
                            body.push_str(&format!(
                                "* {seq} FETCH (UID {uid} BODY[] {{{}}}\r\n{raw})\r\n",
                                raw.len()
                            ));
                        } else {
                            body.push_str(&format!(
                                "* {seq} FETCH (UID {uid} RFC822.SIZE {} INTERNALDATE \"02-Jan-2025 03:04:05 +0000\")\r\n",
                                raw.len()
                            ));
                        }
                    }
                }
                if server
                    .get_mut()
                    .write_all(format!("{body}{tag} OK done\r\n").as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
                line.clear();
            }
        });
        async_imap::Client::new(client)
            .login("test", "pw")
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn bulk_reuses_body_store_short_circuits_headers_and_verifies_existing_with_zero_fetch() {
        let parent = tempfile::tempdir().unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        let disk = Arc::new(BodyStore::new(store_dir.path().join("bodies"), 10_000_000));
        let mut acct = account("fast-bulk");
        acct.auto_download.filter_mode = FilterMode::Blacklist;
        acct.auto_download.keyword_scope = KeywordScope::Fields;
        acct.auto_download.field_keywords.subject = vec!["spam-drop".into()];

        let raw1 = "From: a@test\r\nSubject: Cached Mail 1\r\n\r\ncached body".to_string();
        let raw2 =
            "From: a@test\r\nSubject: SPAM-DROP huge\r\n\r\nshould never fetch body".to_string();
        let raw3 = "From: a@test\r\nSubject: Fresh Mail 3\r\n\r\nfresh body".to_string();
        let raw4 = "From: a@test\r\nSubject: Fresh Mail 4\r\n\r\nfresh body 4".to_string();
        let mails = vec![
            (1, raw1.clone()),
            (2, raw2.clone()),
            (3, raw3.clone()),
            (4, raw4.clone()),
        ];

        // Pre-populate UID 1 in BodyStore
        let ns = crate::mail_ref::namespace(&acct.id, acct.receive_epoch);
        disk.put(&ns, "INBOX", 7, 1, raw1.as_bytes(), 100);

        let cmds1 = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut s1 = scripted_bulk_session(mails.clone(), None, cmds1.clone()).await;
        let first = run_session_resilient(
            &mut s1,
            &acct,
            parent.path(),
            true,
            Some(disk.clone()),
            0,
            Arc::default(),
            || async { bail!("no reconnect") },
            |_| {},
        )
        .await;
        assert_eq!(first.state, "complete", "{}", first.detail);
        assert_eq!(
            (first.saved_count, first.skipped_count, first.existing_count),
            (3, 1, 0)
        );
        let body_fetches: Vec<_> = cmds1
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.contains("BODY.PEEK[]"))
            .cloned()
            .collect();
        assert_eq!(
            body_fetches,
            ["UID FETCH 3,4 (UID BODY.PEEK[])"],
            "UID 1 (BodyStore) and UID 2 (header-skipped) must not fetch BODY.PEEK[]; UID 3..4 batched!"
        );

        // Save remaining mail #2 with inherit_filters = false, then verify 3rd run issues ZERO UID FETCH!
        let cmds2 = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut s2 = scripted_bulk_session(mails.clone(), None, cmds2).await;
        let full = run_session_resilient(
            &mut s2,
            &acct,
            parent.path(),
            false,
            None,
            0,
            Arc::default(),
            || async { bail!("no reconnect") },
            |_| {},
        )
        .await;
        assert_eq!(full.state, "complete");
        assert_eq!((full.saved_count, full.existing_count), (1, 3));

        let cmds3 = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut s3 = scripted_bulk_session(mails, None, cmds3.clone()).await;
        let verified = run_session_resilient(
            &mut s3,
            &acct,
            parent.path(),
            false,
            None,
            0,
            Arc::default(),
            || async { bail!("no reconnect") },
            |_| {},
        )
        .await;
        assert_eq!(verified.state, "complete");
        assert_eq!((verified.saved_count, verified.existing_count), (0, 4));
        let observed3 = cmds3.lock().unwrap().clone();
        assert!(
            observed3.iter().all(|c| !c.contains("UID FETCH")),
            "second-run verification must issue ZERO UID FETCH commands, got: {observed3:?}"
        );
    }

    #[tokio::test]
    async fn bulk_reconnects_after_transient_disconnect_and_completes() {
        let parent = tempfile::tempdir().unwrap();
        let acct = account("reconnect-bulk");
        let mails = vec![
            (1, "From: a@test\r\nSubject: One\r\n\r\n1".to_string()),
            (2, "From: a@test\r\nSubject: Two\r\n\r\n2".to_string()),
        ];
        let drop_once = Arc::new(AtomicBool::new(true));
        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut initial =
            scripted_bulk_session(mails.clone(), Some(drop_once.clone()), observed.clone()).await;
        let reconnects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reconnects_clone = reconnects.clone();
        let status = run_session_resilient(
            &mut initial,
            &acct,
            parent.path(),
            false,
            None,
            3,
            Arc::default(),
            move || {
                reconnects_clone.fetch_add(1, Ordering::SeqCst);
                let m = mails.clone();
                let obs = observed.clone();
                async move { Ok(scripted_bulk_session(m, None, obs).await) }
            },
            |_| {},
        )
        .await;
        assert_eq!(status.state, "complete", "{}", status.detail);
        assert_eq!(status.saved_count, 2);
        assert_eq!(reconnects.load(Ordering::SeqCst), 1);
    }
}
