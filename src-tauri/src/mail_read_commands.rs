//! Search scope and snapshot entry points. Local reads never borrow a connection lane.
use super::*;
use crate::{
    mail_ref::MessageRef,
    search_index::{SearchRequest, SearchTarget},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchInput {
    pub scope: String,
    pub account_id: Option<String>,
    pub folder: String,
    pub include_excluded: bool,
    pub query: String,
    pub unread_only: bool,
    pub flagged_only: bool,
    pub attachment_only: bool,
    pub sender: String,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub cursor: Option<String>,
}
impl Default for SearchInput {
    fn default() -> Self {
        Self {
            scope: "folder".into(),
            account_id: None,
            folder: "INBOX".into(),
            include_excluded: false,
            query: String::new(),
            unread_only: false,
            flagged_only: false,
            attachment_only: false,
            sender: String::new(),
            after: None,
            before: None,
            cursor: None,
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    #[serde(flatten)]
    page: search_index::SearchPage,
    catalog_incomplete: Vec<String>,
}

fn scoped_folders(
    scope: &str,
    folder: &str,
    include_excluded: bool,
    folders: &[Folder],
) -> Result<Vec<String>> {
    match scope {
        "folder" => {
            if folder == "__unread" {
                return Ok(vec!["INBOX".into()]);
            }
            if folder == "__starred" {
                if let Some(all_mail) = folders.iter().find(|f| f.role == "all") {
                    return Ok(vec![all_mail.path.clone()]);
                }
                if let Some(starred) = folders.iter().find(|f| f.role == "starred") {
                    return Ok(vec![starred.path.clone()]);
                }
                return Ok(vec!["INBOX".into()]);
            }
            if matches!(folder, "__sent" | "__drafts") {
                let role = if folder == "__sent" { "sent" } else { "drafts" };
                return Ok(folders
                    .iter()
                    .filter(|f| f.role == role)
                    .map(|f| f.path.clone())
                    .collect());
            }
            if folder.is_empty() || folder.starts_with("__") {
                bail!("请选择一个真实文件夹，或改为搜索全部邮箱");
            }
            Ok(vec![folder.into()])
        }
        "account" | "all" => Ok(folders
            .iter()
            .filter(|f| include_excluded || !matches!(f.role.as_str(), "junk" | "trash"))
            .map(|f| f.path.clone())
            .collect()),
        _ => bail!("搜索范围无效"),
    }
}

#[tauri::command]
pub async fn search_mail(app: AppHandle, input: SearchInput) -> CmdResult<SearchResponse> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let index = state.search_index().map_err(err)?;
        if input.scope == "account" && input.account_id.is_none() {
            return Err("请先选择一个邮箱账户".into());
        }
        let accounts: Vec<_> = state
            .store
            .lock()
            .unwrap()
            .accounts
            .iter()
            .filter(|a| {
                input.scope == "all" || input.account_id.as_ref().is_none_or(|id| id == &a.id)
            })
            .cloned()
            .collect();
        let mut targets = Vec::new();
        let mut incomplete = Vec::new();
        for acct in accounts {
            if acct.receive_protocol == config::ReceiveProtocol::Pop3 {
                incomplete.push(format!("{}：POP3 请在收件箱单独搜索", acct.email));
                continue;
            }
            let cached_folders = state.folders.lock().unwrap().get(&acct.id).cloned();
            let folders = match cached_folders {
                Some(f) => f,
                None => index
                    .saved_folders(&acct.id, acct.receive_epoch)
                    .map_err(err)?,
            };
            if (input.scope != "folder" || matches!(input.folder.as_str(), "__sent" | "__drafts"))
                && !index
                    .has_folder_catalog(&acct.id, acct.receive_epoch)
                    .map_err(err)?
            {
                incomplete.push(format!("{}：文件夹列表尚未完整同步", acct.email));
            }
            if input.scope == "folder" && input.folder == "__drafts" {
                incomplete.push(format!(
                    "{}：仅搜索服务器草稿；本地草稿可在草稿列表查看",
                    acct.email
                ));
            }
            for folder in scoped_folders(
                &input.scope,
                &input.folder,
                input.include_excluded,
                &folders,
            )
            .map_err(err)?
            {
                targets.push(SearchTarget {
                    account_id: acct.id.clone(),
                    receive_epoch: acct.receive_epoch,
                    folder,
                });
            }
        }
        let request = SearchRequest {
            query: input.query,
            targets: targets.clone(),
            unread_only: input.unread_only,
            flagged_only: input.flagged_only,
            attachment_only: input.attachment_only,
            sender: input.sender,
            after: input.after,
            before: input.before,
            cursor: input.cursor,
            page_size: 100,
            sort: "dateDesc".into(),
        };
        let mut page = index.search_page(&request).map_err(err)?;
        // Return the local page immediately. Network jobs only update coverage after completion.
        for target in &targets {
            if let Err(error) = state.ensure_search_index(&app, &target.account_id, &target.folder)
            {
                if let Some(c) = page
                    .coverage
                    .iter_mut()
                    .find(|c| c.account_id == target.account_id && c.folder == target.folder)
                {
                    c.error = Some(error.to_string());
                }
            }
        }
        enrich_local_bodies(&state, &app, targets);
        Ok(SearchResponse {
            page,
            catalog_incomplete: incomplete,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

static LOCAL_INDEX: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

fn enrich_local_bodies(state: &AppState, app: &AppHandle, targets: Vec<SearchTarget>) {
    let Ok(index) = state.search_index().cloned() else {
        return;
    };
    let cache = state.bodies.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(_permit) = LOCAL_INDEX.try_acquire() else {
            return;
        };
        let per_folder = (80 / targets.len().max(1)).max(1);
        let mut updated = false;
        for target in targets {
            let idx = index.clone();
            let tgt = target.clone();
            let Ok(Ok(sources)) =
                tokio::task::spawn_blocking(move || idx.incomplete_references(&tgt, per_folder))
                    .await
            else {
                continue;
            };
            for source in sources {
                let Some(state) = app.try_state::<AppState>() else {
                    return;
                };
                if state
                    .configured_account(&source.account_id)
                    .is_ok_and(|a| a.receive_epoch != source.receive_epoch)
                {
                    break;
                }
                // Reader work wins over the optional local index pass.
                if state.turns.idle_for(&source.account_id) < Duration::from_secs(2) {
                    break;
                }
                let key = (
                    mail_ref::namespace(&source.account_id, source.receive_epoch),
                    source.folder.clone(),
                    source.uid_validity,
                    source.uid,
                );
                if let Some((raw, _)) = cached_body(&cache, &key).await {
                    let idx = index.clone();
                    let src = source.clone();
                    if let Ok(ok) = tokio::task::spawn_blocking(move || {
                        let ok = idx.index_full_body(&src, &raw).is_ok();
                        let _ = idx.mark_local_checked(&src);
                        ok
                    })
                    .await
                    {
                        updated |= ok;
                    }
                }
            }
        }
        if updated {
            let _ = app.emit("mail", serde_json::json!({"type":"localIndex"}));
        }
    });
}

#[tauri::command]
pub async fn list_saved_folders(app: AppHandle, account_id: String) -> CmdResult<Vec<Folder>> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let acct = state.configured_account(&account_id).map_err(err)?;
        if acct.receive_protocol == config::ReceiveProtocol::Pop3 {
            return Ok(Vec::new());
        }
        state
            .search_index()
            .and_then(|i| i.saved_folders(&account_id, acct.receive_epoch))
            .map_err(err)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_saved_messages(
    app: AppHandle,
    account_id: String,
    folder: String,
    cursor: Option<String>,
) -> CmdResult<search_index::SnapshotPage> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let acct = state.configured_account(&account_id).map_err(err)?;
        if acct.receive_protocol == config::ReceiveProtocol::Pop3 {
            return Err("POP3 邮件暂不支持跨重启离线列表".into());
        }
        state
            .search_index()
            .and_then(|index| {
                index.snapshot_page(
                    &SearchTarget {
                        account_id,
                        receive_epoch: acct.receive_epoch,
                        folder,
                    },
                    cursor,
                    100,
                )
            })
            .map_err(err)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_message_ref(
    state: State<'_, AppState>,
    app: AppHandle,
    source: MessageRef,
    local_only: bool,
    download_full: Option<bool>,
) -> CmdResult<offline::SnapshotMessage> {
    let _gate = state.account_gate(&source.account_id).read_owned().await;
    source.validate().map_err(err)?;
    let acct = state.configured_account(&source.account_id).map_err(err)?;
    source
        .validate_current(acct.receive_epoch, source.uid_validity)
        .map_err(err)?;
    if acct.receive_protocol == config::ReceiveProtocol::Pop3 {
        return Err("此离线邮件路径只适用于 IMAP".into());
    }
    if local_only {
        return offline::read_snapshot(
            state.search_index().map_err(err)?,
            &state.bodies,
            &source,
            acct.receive_epoch,
        )
        .await
        .map_err(err);
    }
    let namespace = mail_ref::namespace(&source.account_id, source.receive_epoch);
    let flag_index = state.search_index().ok().cloned();
    let read_revision = flag_index
        .as_ref()
        .map(|index| index.flags_revision(&namespace, &source.folder));
    let existing_summary = flag_index
        .as_ref()
        .and_then(|index| index.snapshot_summary(&source).ok());
    let already_seen = existing_summary
        .as_ref()
        .is_some_and(|summary| summary.seen);
    let known_gm_msgid = existing_summary
        .and_then(|summary| summary.gm_msgid)
        .filter(|s| !s.is_empty());
    let already_full = flag_index
        .as_ref()
        .and_then(|index| index.snapshot_reference(&source).ok())
        .is_some_and(|(_, full)| full);
    let cache_ticket = state
        .body_store()
        .map(|disk| disk.begin_write(&namespace, body_store::CacheOrigin::Interactive));

    // 免锁快路径：本地内存/磁盘/归档（含同一 Gmail gm_msgid 的跨文件夹副本）已命中完整原文时
    // 直接返回已解析视图，绝不排队等待 `with_reader` 或 `with_cmd`；本地已读立即落盘并通过后台合并队列同步。
    let local_key = (
        namespace.clone(),
        source.folder.clone(),
        source.uid_validity,
        source.uid,
    );
    let mut local_hit = None;
    let has_cached_view = state.bodies.lock().unwrap().get_view(&local_key).is_some();
    if let Some((raw, date)) = CACHE_WRITE_TICKET
        .scope(cache_ticket.clone(), cached_body(&state.bodies, &local_key))
        .await
    {
        if has_cached_view || offline::validate_cached_body(&raw).is_ok() {
            local_hit = Some((raw, date));
        } else {
            forget_corrupt_body(&state.bodies, &local_key, raw).await;
        }
    }
    if local_hit.is_none()
        && let Some(index) = &flag_index
        && let Ok(siblings) = index.sibling_sources_by_gm_msgid(&source)
    {
        for sib in siblings {
            let sib_key = (namespace.clone(), sib.folder, sib.uid_validity, sib.uid);
            if let Some((raw, date)) = CACHE_WRITE_TICKET
                .scope(cache_ticket.clone(), cached_body(&state.bodies, &sib_key))
                .await
                && offline::validate_cached_body(&raw).is_ok()
            {
                local_hit = Some((raw, date));
                break;
            }
        }
    }
    if let Some((raw, date)) = local_hit {
        source
            .validate_current(
                state
                    .configured_account(&source.account_id)
                    .map_err(err)?
                    .receive_epoch,
                source.uid_validity,
            )
            .map_err(err)?;
        state.remember_body_validity(&source.account_id, &source.folder, source.uid_validity);
        let message = crate::parse_or_cached_view_async(
            state.bodies.clone(),
            local_key.clone(),
            raw.clone(),
            date,
            source.uid_validity,
        )
        .await
        .map_err(err)?;
        let (marked, rev, gm_msgid) = commit_post_read(
            &state,
            &app,
            flag_index,
            &source,
            raw,
            read_revision,
            already_seen,
            already_full,
            known_gm_msgid,
        );
        return Ok(completed_read_with_meta(
            message,
            source,
            Ok(marked),
            rev,
            gm_msgid,
        ));
    }

    let open = Opening {
        turn: state.turns.next(&source.account_id),
        app: app.clone(),
        expected_validity: Some(source.uid_validity),
        download_full: download_full.unwrap_or(false),
        cache_ticket,
    };
    let text_first = !state
        .no_text_first
        .lock()
        .unwrap()
        .contains(&source.account_id);
    let mut raw = open_raw(
        &state,
        &source.account_id,
        &source.folder,
        source.uid,
        &open,
        text_first,
    )
    .await;
    if raw
        .as_ref()
        .is_err_and(|e| e.downcast_ref::<TextFirstFailed>().is_some())
    {
        raw = open_raw(
            &state,
            &source.account_id,
            &source.folder,
            source.uid,
            &open,
            false,
        )
        .await;
    }
    let (raw, date, validity) = match raw {
        Ok(OpenedBody::Complete(raw, date, validity)) => (raw, date, validity),
        Ok(OpenedBody::Partial(message)) => {
            source
                .validate_current(
                    state
                        .configured_account(&source.account_id)
                        .map_err(err)?
                        .receive_epoch,
                    message.uid_validity.unwrap_or(0),
                )
                .map_err(err)?;
            state.remember_body_validity(&source.account_id, &source.folder, source.uid_validity);
            return Ok(deferred_read(*message, source));
        }
        Err(e) if download_protocol::connection_problem(&e) => {
            return offline::read_snapshot(
                state.search_index().map_err(err)?,
                &state.bodies,
                &source,
                acct.receive_epoch,
            )
            .await
            .map(|mut snapshot| {
                snapshot.sync_error = Some(format!("连接失败：{e:#}"));
                snapshot
            })
            .map_err(|local| format!("连接失败：{e:#}；{local:#}"));
        }
        Err(e) => return Err(err(e)),
    };
    source
        .validate_current(
            state
                .configured_account(&source.account_id)
                .map_err(err)?
                .receive_epoch,
            validity,
        )
        .map_err(err)?;
    state.remember_body_validity(&source.account_id, &source.folder, validity);
    let view_key = (namespace, source.folder.clone(), validity, source.uid);
    let message =
        crate::parse_or_cached_view(&state.bodies, &view_key, &raw, date, validity).map_err(err)?;
    let (marked, rev, gm_msgid) = commit_post_read(
        &state,
        &app,
        flag_index,
        &source,
        raw,
        read_revision,
        already_seen,
        already_full,
        known_gm_msgid,
    );
    Ok(completed_read_with_meta(
        message,
        source,
        Ok(marked),
        rev,
        gm_msgid,
    ))
}

const PENDING_RETRY_BACKOFF_MS: [i64; 4] = [5_000, 15_000, 60_000, 300_000];
const MAX_PENDING_FLAG_ATTEMPTS: u32 = 10;
const MAX_PENDING_STORE_CHUNK: usize = 250;

#[allow(clippy::too_many_arguments)]
fn commit_post_read(
    state: &AppState,
    app: &AppHandle,
    flag_index: Option<Arc<search_index::SearchIndex>>,
    source: &MessageRef,
    raw: Arc<Vec<u8>>,
    read_revision: Option<u64>,
    already_seen: bool,
    already_full: bool,
    known_gm_msgid: Option<String>,
) -> (bool, Option<u64>, Option<String>) {
    if !already_full && let Some(index) = flag_index.clone() {
        let src = source.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let _ = index.index_full_body(&src, &raw);
        });
    }
    if already_seen {
        return (false, None, known_gm_msgid);
    }
    let Some(index) = flag_index else {
        spawn_legacy_auto_read(app, source.clone(), read_revision);
        return (true, None, known_gm_msgid);
    };
    match index.mark_auto_read_local(source) {
        Ok((rev, updates)) => {
            let did_mark = !updates.is_empty() || read_revision.is_none_or(|prev| rev > prev);
            if !did_mark {
                return (false, None, known_gm_msgid);
            }
            let gm_msgid = updates
                .iter()
                .find_map(|u| u.gm_msgid.clone())
                .or(known_gm_msgid);
            emit_propagated_auto_read(
                state,
                app,
                &source.account_id,
                &source.folder,
                source.uid,
                rev,
                gm_msgid.as_deref(),
                &updates,
            );
            state.pending_flag_flusher.wake(app, &source.account_id);
            (true, Some(rev), gm_msgid)
        }
        Err(error) => {
            eprintln!("本地记录自动已读失败：{error:#}");
            spawn_legacy_auto_read(app, source.clone(), read_revision);
            (true, None, known_gm_msgid)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_propagated_auto_read(
    state: &AppState,
    app: &AppHandle,
    account_id: &str,
    primary_folder: &str,
    primary_uid: u32,
    primary_rev: u64,
    primary_gm_msgid: Option<&str>,
    updates: &[search_index::PropagatedFlagUpdate],
) {
    let mut by_sibling_folder: std::collections::HashMap<
        (String, u32),
        (u64, u32, Vec<imap::FlagState>),
    > = std::collections::HashMap::new();
    let mut inbox_update: Option<(u32, Option<String>, u64)> = None;

    for u in updates {
        if u.folder.eq_ignore_ascii_case("INBOX") {
            inbox_update = Some((u.uid, u.gm_msgid.clone(), u.flags_revision));
        }
        if u.folder != primary_folder {
            let entry = by_sibling_folder
                .entry((u.folder.clone(), u.uid_validity))
                .or_insert_with(|| (u.flags_revision, u.uid, Vec::new()));
            entry.0 = entry.0.max(u.flags_revision);
            entry.1 = entry.1.min(u.uid);
            entry.2.push(imap::FlagState {
                uid: u.uid,
                seen: u.seen,
                flagged: u.flagged,
                gm_msgid: u.gm_msgid.clone(),
                gm_labels: u.gm_labels.clone(),
            });
        }
    }
    if inbox_update.is_none() && primary_folder.eq_ignore_ascii_case("INBOX") {
        inbox_update = Some((
            primary_uid,
            primary_gm_msgid.map(str::to_string),
            primary_rev,
        ));
    }

    for ((sib_folder, sib_validity), (sib_rev, min_uid, items)) in by_sibling_folder {
        sync::emit(
            app,
            sync::Event::Flags {
                account_id,
                folder: &sib_folder,
                uid_validity: sib_validity,
                flags_revision: Some(sib_rev),
                min_uid,
                items,
                partial: true,
            },
        );
    }

    if let Some((inbox_uid, gm_msgid, inbox_rev)) = inbox_update {
        let new_unread = {
            let mut live_map = state.live.lock().unwrap();
            if let Some(live) = live_map.get_mut(account_id) {
                for m in &mut live.inbox {
                    if m.uid == inbox_uid || (gm_msgid.is_some() && m.gm_msgid == gm_msgid) {
                        m.seen = true;
                    }
                }
                live.unread = live.unread.saturating_sub(1);
                Some(live.unread)
            } else {
                None
            }
        };
        if let Some(count) = new_unread {
            sync::emit(
                app,
                sync::Event::Unread {
                    account_id,
                    count,
                    flags_revision: Some(inbox_rev),
                },
            );
        }
    }
}

fn spawn_legacy_auto_read(app: &AppHandle, source: MessageRef, read_revision: Option<u64>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let account_id = source.account_id.clone();
        let _ = state
            .with_cmd_low(&account_id, move |c, acct| {
                Box::pin(async move {
                    let cached_selected = c
                        .selected
                        .as_ref()
                        .filter(|sel| imap::mailbox_eq(&sel.folder, &source.folder))
                        .map(|sel| sel.uid_validity);
                    let (marked, selected_validity) = automatic_read_selected(
                        &mut c.s,
                        None,
                        &source,
                        acct.receive_epoch,
                        read_revision,
                        cached_selected,
                    )
                    .await?;
                    if let Some(v) = selected_validity {
                        c.set_selected(source.folder.clone(), v);
                    } else {
                        c.clear_selected();
                    }
                    Ok(marked)
                })
            })
            .await;
    });
}

/// 单账号合并后台标已读刷新器：把连续点击邮件产生的 `mail_pending_flags` 合并为批量 `UID STORE`，
/// 彻底消除 `flags_revision` 互相取消、断网丢失与每封邮件单独派生后台任务的竞态。
type FlusherSlot = (
    Arc<tokio::sync::Notify>,
    Arc<std::sync::atomic::AtomicBool>,
);

#[derive(Clone, Default)]
pub(crate) struct PendingFlagFlusher(Arc<Mutex<std::collections::HashMap<String, FlusherSlot>>>);

impl PendingFlagFlusher {
    pub(crate) fn wake(&self, app: &AppHandle, account_id: &str) {
        self.wake_inner(app, account_id, false);
    }

    /// 网络恢复、睡眠唤醒或 IMAP 重连成功时唤醒，并跳过之前的瞬态失败退避时间戳立即重试。
    pub(crate) fn wake_network_recovered(&self, app: &AppHandle, account_id: &str) {
        self.wake_inner(app, account_id, true);
    }

    fn wake_inner(&self, app: &AppHandle, account_id: &str, reset_backoff: bool) {
        let (notify, reset_flag) = {
            let mut map = self.0.lock().unwrap();
            if let Some((existing_notify, existing_flag)) = map.get(account_id) {
                if reset_backoff {
                    existing_flag.store(true, std::sync::atomic::Ordering::Release);
                }
                existing_notify.notify_one();
                return;
            }
            let notify = Arc::new(tokio::sync::Notify::new());
            let flag = Arc::new(std::sync::atomic::AtomicBool::new(reset_backoff));
            notify.notify_one();
            map.insert(account_id.to_string(), (notify.clone(), flag.clone()));
            (notify, flag)
        };
        let flusher = self.clone();
        let app = app.clone();
        let account_id = account_id.to_string();
        tauri::async_runtime::spawn(async move {
            run_pending_flag_worker(flusher, app, account_id, notify, reset_flag).await;
        });
    }

    pub(crate) fn stop(&self, account_id: &str) {
        if let Some((notify, _)) = self.0.lock().unwrap().remove(account_id) {
            notify.notify_waiters();
        }
    }
}

async fn run_pending_flag_worker(
    flusher: PendingFlagFlusher,
    app: AppHandle,
    account_id: String,
    notify: Arc<tokio::sync::Notify>,
    reset_backoff: Arc<std::sync::atomic::AtomicBool>,
) {
    loop {
        let is_active = flusher
            .0
            .lock()
            .unwrap()
            .get(&account_id)
            .is_some_and(|(cur, _)| Arc::ptr_eq(cur, &notify));
        if !is_active {
            return;
        }
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let Ok(acct) = state.configured_account(&account_id) else {
            flusher.stop(&account_id);
            return;
        };
        if acct.receive_protocol == config::ReceiveProtocol::Pop3 {
            flusher.stop(&account_id);
            return;
        }
        let Ok(index) = state.search_index().cloned() else {
            flusher.stop(&account_id);
            return;
        };

        // 短暂让出以合并连续点击产生的多条待写记录（单批即可发完）
        tokio::time::sleep(Duration::from_millis(15)).await;

        let now_ms = chrono::Utc::now().timestamp_millis();
        if reset_backoff.swap(false, std::sync::atomic::Ordering::AcqRel) {
            let _ = index.reset_pending_flag_backoff(&account_id, acct.receive_epoch, now_ms);
        }
        let due = index
            .due_pending_flags(&account_id, acct.receive_epoch, now_ms)
            .unwrap_or_default();
        if !due.is_empty() {
            flush_due_pending_flags(&state, &index, &account_id, acct.receive_epoch, due).await;
            continue;
        }

        let next_at = index
            .next_pending_flag_retry_at(&account_id, acct.receive_epoch)
            .ok()
            .flatten();
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Some(ts) = next_at {
            let delay = Duration::from_millis((ts - now_ms).max(20) as u64);
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(delay) => {}
            }
        } else {
            notify.notified().await;
        }
    }
}

async fn flush_due_pending_flags(
    state: &AppState,
    index: &Arc<search_index::SearchIndex>,
    account_id: &str,
    epoch: u64,
    due: Vec<search_index::PendingFlagRow>,
) {
    let mut group_order: Vec<(String, u32)> = Vec::new();
    let mut groups: std::collections::HashMap<(String, u32), Vec<search_index::PendingFlagRow>> =
        std::collections::HashMap::new();
    for row in due {
        let key = (row.folder.clone(), row.uid_validity);
        if !groups.contains_key(&key) {
            group_order.push(key.clone());
        }
        groups.entry(key).or_default().push(row);
    }

    for (folder, uid_validity) in group_order {
        let Some(fallback_rows) = groups.remove(&(folder.clone(), uid_validity)) else {
            continue;
        };
        let idx = index.clone();
        let folder_for_lane = folder.clone();
        let acct_id = account_id.to_string();
        let res = state
            .with_cmd_low(account_id, move |c, acct| {
                Box::pin(async move {
                    if acct.receive_epoch != epoch {
                        return Ok(0usize);
                    }
                    // 在持有 cmd 锁内重新读取最新到期项：若高优显式操作（如“标为未读”）
                    // 在等待队列期间已经执行并清理了 pending，则此处不会向服务器补发旧已读。
                    let now_ms = chrono::Utc::now().timestamp_millis();
                    let live_rows: Vec<_> = idx
                        .due_pending_flags(&acct_id, epoch, now_ms)?
                        .into_iter()
                        .filter(|r| r.folder == folder_for_lane && r.uid_validity == uid_validity)
                        .collect();
                    if live_rows.is_empty() {
                        return Ok(0usize);
                    }
                    let cached_selected = c
                        .selected
                        .as_ref()
                        .filter(|sel| imap::mailbox_eq(&sel.folder, &folder_for_lane))
                        .map(|sel| sel.uid_validity);
                    let (flushed, selected_after) = flush_pending_group_with_session(
                        &mut c.s,
                        &idx,
                        &acct_id,
                        epoch,
                        &folder_for_lane,
                        uid_validity,
                        &live_rows,
                        cached_selected,
                    )
                    .await?;
                    if let Some(v) = selected_after {
                        c.set_selected(folder_for_lane, v);
                    } else {
                        c.clear_selected();
                    }
                    Ok(flushed)
                })
            })
            .await;

        if let Err(error) = res {
            let max_attempts = fallback_rows.iter().map(|r| r.attempts).max().unwrap_or(0) as usize;
            let backoff =
                PENDING_RETRY_BACKOFF_MS[max_attempts.min(PENDING_RETRY_BACKOFF_MS.len() - 1)];
            let uids: Vec<u32> = fallback_rows.iter().map(|r| r.uid).collect();
            if max_attempts + 1 >= MAX_PENDING_FLAG_ATTEMPTS as usize {
                eprintln!(
                    "同步待写标记已达最大重试次数，放弃该批（{account_id}/{folder}）：{error:#}"
                );
            }
            let _ = index.defer_pending_flags(
                account_id,
                epoch,
                &folder,
                uid_validity,
                &uids,
                backoff,
                MAX_PENDING_FLAG_ATTEMPTS,
            );
        }
    }
}

pub(crate) async fn flush_pending_group_with_session<T: crate::lanes::Stream>(
    session: &mut async_imap::Session<T>,
    index: &search_index::SearchIndex,
    account_id: &str,
    epoch: u64,
    folder: &str,
    uid_validity: u32,
    rows: &[search_index::PendingFlagRow],
    cached_selected_validity: Option<u32>,
) -> Result<(usize, Option<u32>)> {
    if rows.is_empty() {
        return Ok((0, cached_selected_validity));
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let current_due = index.due_pending_flags(account_id, epoch, now_ms)?;
    let active_rows: Vec<&search_index::PendingFlagRow> = rows
        .iter()
        .filter(|r| {
            current_due.iter().any(|cur| {
                cur.folder == r.folder
                    && cur.uid_validity == r.uid_validity
                    && cur.uid == r.uid
                    && cur.intent_seq == r.intent_seq
            })
        })
        .collect();
    if active_rows.is_empty() {
        return Ok((0, cached_selected_validity));
    }

    let actual_validity = match cached_selected_validity {
        Some(v) if v == uid_validity => v,
        _ => select_validity(session, folder).await?,
    };
    if actual_validity != uid_validity {
        let _ = index.drop_stale_validity_pending_flags(account_id, epoch, folder, actual_validity);
        return Ok((0, Some(actual_validity)));
    }

    let seen_true: Vec<(u32, u64)> = active_rows
        .iter()
        .filter(|r| r.seen == Some(true))
        .map(|r| (r.uid, r.intent_seq))
        .collect();
    let seen_false: Vec<(u32, u64)> = active_rows
        .iter()
        .filter(|r| r.seen == Some(false))
        .map(|r| (r.uid, r.intent_seq))
        .collect();
    let flagged_true: Vec<(u32, u64)> = active_rows
        .iter()
        .filter(|r| r.flagged == Some(true))
        .map(|r| (r.uid, r.intent_seq))
        .collect();
    let flagged_false: Vec<(u32, u64)> = active_rows
        .iter()
        .filter(|r| r.flagged == Some(false))
        .map(|r| (r.uid, r.intent_seq))
        .collect();

    let mut total_completed = 0usize;
    for (pairs, store_spec, clear_seen, clear_flagged) in [
        (&seen_true[..], "+FLAGS.SILENT (\\Seen)", true, false),
        (&seen_false[..], "-FLAGS.SILENT (\\Seen)", true, false),
        (&flagged_true[..], "+FLAGS.SILENT (\\Flagged)", false, true),
        (&flagged_false[..], "-FLAGS.SILENT (\\Flagged)", false, true),
    ] {
        for chunk in pairs.chunks(MAX_PENDING_STORE_CHUNK) {
            let uids: Vec<u32> = chunk.iter().map(|&(u, _)| u).collect();
            let set = imap::uid_set(&uids);
            timeout(
                OP_TIMEOUT,
                download_protocol::checked_command(
                    session,
                    &format!("UID STORE {set} {store_spec}"),
                ),
            )
            .await??;
            total_completed += index.complete_pending_flags(
                account_id,
                epoch,
                folder,
                uid_validity,
                chunk,
                clear_seen,
                clear_flagged,
            )?;
        }
    }

    Ok((total_completed, Some(actual_validity)))
}

/// A deferred body is readable, but has neither a complete cache nor a read receipt.
fn deferred_read(mut message: MessageView, source: MessageRef) -> offline::SnapshotMessage {
    message.partial = true;
    message.download_deferred = true;
    message.receipt_to = None;
    offline::SnapshotMessage {
        message,
        source,
        local_only: false,
        read_marked: false,
        snapshot_at: None,
        sync_error: None,
        flags_revision: None,
        gm_msgid: None,
    }
}

#[cfg(test)]
async fn automatic_read<T: crate::lanes::Stream>(
    session: &mut async_imap::Session<T>,
    index: Option<&search_index::SearchIndex>,
    source: &MessageRef,
    epoch: u64,
    revision: Option<u64>,
) -> Result<bool> {
    automatic_read_selected(session, index, source, epoch, revision, None)
        .await
        .map(|(marked, _)| marked)
}

async fn automatic_read_selected<T: crate::lanes::Stream>(
    session: &mut async_imap::Session<T>,
    index: Option<&search_index::SearchIndex>,
    source: &MessageRef,
    epoch: u64,
    revision: Option<u64>,
    cached_selected_validity: Option<u32>,
) -> Result<(bool, Option<u32>)> {
    // Called while the command lane is locked: a user mutation cannot pass this
    // check and then race the STORE or the corresponding index confirmation.
    // Conservatively skip if any operation mutated flags during the read.
    if let Some(index) = index {
        let current = index.flags_revision(
            &mail_ref::namespace(&source.account_id, source.receive_epoch),
            &source.folder,
        );
        if revision != Some(current) {
            return Ok((false, cached_selected_validity));
        }
    }
    let validity = match cached_selected_validity {
        Some(v) if v == source.uid_validity => v,
        _ => select_validity(session, &source.folder).await?,
    };
    source.validate_current(epoch, validity)?;
    let flags = imap::fetch_flags(session, &source.uid.to_string()).await?;
    let Some(found) = flags.iter().find(|m| m.uid == source.uid) else {
        bail!("原邮件已删除，未标记其他邮件");
    };
    // 服务器上已经是 \Seen 时跳过冗余 UID STORE 与索引版本递增。
    if found.seen {
        return Ok((false, Some(validity)));
    }
    timeout(
        OP_TIMEOUT,
        download_protocol::checked_command(
            session,
            &format!("UID STORE {} +FLAGS.SILENT (\\Seen)", source.uid),
        ),
    )
    .await??;
    if let Some(index) = index {
        if let Err(error) = index.confirm_source_flags(source, Some(true), None) {
            eprintln!("更新自动已读索引失败：{error:#}");
        }
    }
    Ok((true, Some(validity)))
}

#[cfg(test)]
fn completed_read(
    message: MessageView,
    source: MessageRef,
    seen: Result<bool>,
) -> offline::SnapshotMessage {
    completed_read_with_meta(message, source, seen, None, None)
}

fn completed_read_with_meta(
    mut message: MessageView,
    source: MessageRef,
    seen: Result<bool>,
    flags_revision: Option<u64>,
    gm_msgid: Option<String>,
) -> offline::SnapshotMessage {
    let read_marked = matches!(seen, Ok(true));
    let sync_error = seen.err().map(|error| format!("{error:#}"));
    if !read_marked {
        // A skipped auto-read remains a live body; a validation failure becomes
        // read-only below. Neither is a confirmed read receipt.
        message.receipt_to = None;
    }
    offline::SnapshotMessage {
        message,
        source,
        local_only: sync_error.is_some(),
        read_marked,
        snapshot_at: None,
        sync_error,
        flags_revision: read_marked.then_some(flags_revision).flatten(),
        gm_msgid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_read_is_live_but_never_a_complete_body_or_read_confirmation() {
        let mut message = imap::parse_message(
            b"Subject: partial\r\nDisposition-Notification-To: sender@example.test\r\n\r\nReadable text",
            0,
        ).unwrap();
        message.uid_validity = Some(7);
        let source = MessageRef {
            account_id: "a".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 42,
        };
        let result = deferred_read(message, source.clone());
        assert!(result.message.partial && result.message.download_deferred);
        assert!(!result.local_only && !result.read_marked);
        assert!(result.message.receipt_to.is_none());
        assert!(result.snapshot_at.is_none() && result.sync_error.is_none());
        assert_eq!(result.source, source);
        let json = serde_json::to_value(result).unwrap();
        assert_eq!(json["message"]["downloadDeferred"], true);
    }

    #[tokio::test]
    async fn late_automatic_read_does_not_undo_an_explicit_unread_mutation() {
        let index = search_index::SearchIndex::in_memory().unwrap();
        let source = MessageRef {
            account_id: "a".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 1,
        };
        let account = mail_ref::namespace(&source.account_id, source.receive_epoch);
        let server = crate::test_imap::state("IMAP4rev1", &[("INBOX", 7)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: original\r\n\r\nbody", &[]);
        let read_revision = index.flags_revision(&account, "INBOX");
        index
            .confirm_source_flags(&source, Some(false), None)
            .unwrap();
        let mut session = crate::test_imap::session(server.clone()).await;
        let marked = automatic_read(&mut session, Some(&index), &source, 1, Some(read_revision))
            .await
            .unwrap();
        assert!(
            !marked,
            "a body read started before U must not mark its message read later"
        );
        assert!(
            !server.lock().unwrap().mailbox("INBOX").messages[0]
                .flags
                .iter()
                .any(|flag| flag == "\\Seen")
        );
    }

    #[tokio::test]
    async fn current_automatic_read_marks_seen_and_confirms_index_before_releasing_command_lane() {
        let index = search_index::SearchIndex::in_memory().unwrap();
        let source = MessageRef {
            account_id: "a".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 1,
        };
        let account = mail_ref::namespace(&source.account_id, source.receive_epoch);
        let server = crate::test_imap::state("IMAP4rev1", &[("INBOX", 7)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: original\r\n\r\nbody", &[]);
        let revision = index.flags_revision(&account, "INBOX");
        let mut session = crate::test_imap::session(server.clone()).await;
        assert!(
            automatic_read(&mut session, Some(&index), &source, 1, Some(revision))
                .await
                .unwrap()
        );
        assert!(
            server.lock().unwrap().mailbox("INBOX").messages[0]
                .flags
                .iter()
                .any(|flag| flag == "\\Seen")
        );
        assert_eq!(index.flags_revision(&account, "INBOX"), revision + 1);
        // A skipped auto-read is still a validated live body, but is not a read receipt.
        let message = imap::parse_message(b"From: sender@example.test\r\nSubject: saved\r\nDisposition-Notification-To: sender@example.test\r\n\r\nSaved body", 0).unwrap();
        let completed = completed_read(message, source, Ok(false));
        assert!(!completed.local_only);
        assert!(!completed.read_marked);
        assert!(completed.sync_error.is_none());
        assert!(completed.message.receipt_to.is_none());
    }

    #[test]
    fn failed_live_validation_keeps_the_visible_body_read_only() {
        for detail in [
            "原邮件已删除，未标记其他邮件",
            "原邮件文件夹已发生变化，请刷新后重新选择",
            "标记邮件已读超时",
        ] {
            let message = imap::parse_message(
                b"From: sender@example.test\r\nSubject: saved\r\nDisposition-Notification-To: sender@example.test\r\n\r\nSaved body",
                0,
            ).unwrap();
            let source = MessageRef {
                account_id: "a".into(),
                receive_epoch: 1,
                folder: "INBOX".into(),
                uid_validity: 7,
                uid: 42,
            };
            let result = completed_read(message, source, Err(anyhow!(detail)));
            assert!(
                result.local_only,
                "failed validation must not unlock actions: {detail}"
            );
            assert!(!result.read_marked);
            assert!(result.message.receipt_to.is_none());
            assert!(result.message.text.contains("Saved body"));
            assert_eq!(result.sync_error.as_deref(), Some(detail));
        }
    }

    #[test]
    fn successful_live_validation_enables_actions_and_reports_read_confirmation() {
        let message = imap::parse_message(
            b"From: sender@example.test\r\nSubject: saved\r\nDisposition-Notification-To: sender@example.test\r\n\r\nSaved body",
            0,
        ).unwrap();
        let source = MessageRef {
            account_id: "a".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 42,
        };
        let result = completed_read(message, source, Ok(true));
        assert!(!result.local_only);
        assert!(result.read_marked);
        assert!(result.message.receipt_to.is_some());
        assert!(result.sync_error.is_none());
    }
    #[test]
    fn direct_trash_scope_is_allowed_but_cross_folder_excludes_it() {
        let folders = vec![
            Folder {
                path: "INBOX".into(),
                name: "收件箱".into(),
                role: "inbox".into(),
            },
            Folder {
                path: "Trash".into(),
                name: "垃圾篓".into(),
                role: "trash".into(),
            },
        ];
        assert_eq!(
            scoped_folders("folder", "Trash", false, &folders).unwrap(),
            vec!["Trash"]
        );
        assert_eq!(
            scoped_folders("all", "INBOX", false, &folders).unwrap(),
            vec!["INBOX"]
        );
        assert_eq!(
            scoped_folders("account", "INBOX", true, &folders)
                .unwrap()
                .len(),
            2
        );
        assert!(scoped_folders("folder", "__all", false, &folders).is_err());
    }
    #[test]
    fn virtual_search_uses_the_same_inbox_or_role_folders_as_the_visible_view() {
        let folders = vec![
            Folder {
                path: "INBOX".into(),
                name: "Inbox".into(),
                role: "inbox".into(),
            },
            Folder {
                path: "Out".into(),
                name: "Sent".into(),
                role: "sent".into(),
            },
            Folder {
                path: "Work".into(),
                name: "Drafts".into(),
                role: "drafts".into(),
            },
        ];
        assert_eq!(
            scoped_folders("folder", "__unread", false, &folders).unwrap(),
            vec!["INBOX"]
        );
        assert_eq!(
            scoped_folders("folder", "__sent", false, &folders).unwrap(),
            vec!["Out"]
        );
        assert_eq!(
            scoped_folders("folder", "__drafts", false, &folders).unwrap(),
            vec!["Work"]
        );
    }

    #[tokio::test]
    async fn already_seen_message_skips_redundant_uid_store_and_reuses_selected_mailbox() {
        let index = search_index::SearchIndex::in_memory().unwrap();
        let source = MessageRef {
            account_id: "a".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 1,
        };
        let account = mail_ref::namespace(&source.account_id, source.receive_epoch);
        let server = crate::test_imap::state("IMAP4rev1", &[("INBOX", 7)]);
        server
            .lock()
            .unwrap()
            .add("INBOX", "Subject: already read\r\n\r\nbody", &["\\Seen"]);
        let mut session = crate::test_imap::session(server.clone()).await;
        session.select("INBOX").await.unwrap();
        server.lock().unwrap().commands.clear();

        let revision = index.flags_revision(&account, "INBOX");
        let (marked, sel) = automatic_read_selected(
            &mut session,
            Some(&index),
            &source,
            1,
            Some(revision),
            Some(7),
        )
        .await
        .unwrap();
        assert!(!marked);
        assert_eq!(sel, Some(7));
        assert_eq!(index.flags_revision(&account, "INBOX"), revision);
        let commands = server.lock().unwrap().commands.clone();
        assert!(
            !commands
                .iter()
                .any(|c| c.starts_with("SELECT") || c.starts_with("UID STORE")),
            "already-selected + already-seen message must take 1 FETCH and 0 SELECT/STORE: {commands:?}"
        );
    }
}
