//! Local sidebar snapshots and an explicitly requested, throttled STATUS refresh.
use super::*;
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Count {
    pub value: Option<u64>,
    pub exact: bool,
    pub snapshot_at: Option<i64>,
}
impl Count {
    pub fn unknown() -> Self {
        Self {
            value: None,
            exact: false,
            snapshot_at: None,
        }
    }
    pub fn exact(value: u64, at: Option<i64>) -> Self {
        Self {
            value: Some(value),
            exact: true,
            snapshot_at: at,
        }
    }
    pub fn partial(value: u64, at: Option<i64>) -> Self {
        Self {
            value: (value > 0).then_some(value),
            exact: false,
            snapshot_at: at,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderCounts {
    pub folder: String,
    pub uid_validity: Option<u32>,
    #[serde(rename = "count")]
    pub total: Count,
    pub starred: Count,
    pub attachments: Count,
}
impl FolderCounts {
    pub fn unknown(folder: &str) -> Self {
        Self {
            folder: folder.into(),
            uid_validity: None,
            total: Count::unknown(),
            starred: Count::unknown(),
            attachments: Count::unknown(),
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountCounts {
    pub account_id: String,
    pub receive_epoch: u64,
    pub folders: Vec<FolderCounts>,
    pub starred: Count,
    pub attachments: Count,
    pub send_records: Count,
    pub local_drafts: Count,
    pub outbox: Count,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Snapshot {
    pub accounts: Vec<AccountCounts>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AccountCountKey {
    pub(crate) receive_epoch: u64,
    pub(crate) index_rev: u64,
    pub(crate) catalog_rev: u64,
    pub(crate) send_records_rev: u64,
    pub(crate) local_drafts_rev: u64,
    pub(crate) outbox_rev: u64,
    pub(crate) outbox_sent_rev: u64,
    pub(crate) index_ok: bool,
    pub(crate) sending_ok: bool,
}

#[derive(Default)]
pub struct Refresh {
    pub last_full: Option<Instant>,
    pub running: bool,
    pub dirty_full: bool,
    pub dirty_folders: std::collections::HashSet<String>,
    pub trailing_scheduled: bool,
    pub last_emitted: Option<AccountCounts>,
}

fn combine<'a>(counts: impl Iterator<Item = &'a Count>, complete: bool) -> Count {
    let rows: Vec<_> = counts.collect();
    let value = rows.iter().filter_map(|c| c.value).sum();
    let exact = complete && rows.iter().all(|c| c.exact && c.value.is_some());
    let at = rows.iter().filter_map(|c| c.snapshot_at).min();
    if exact {
        Count::exact(value, at)
    } else {
        Count::partial(value, at)
    }
}

fn account_count_key(state: &AppState, account_id: &str, receive_epoch: u64) -> AccountCountKey {
    let index = state.search_index().ok();
    let sending = state.sending().ok();
    AccountCountKey {
        receive_epoch,
        index_rev: index
            .map(|i| i.sidebar_account_revision(account_id, receive_epoch))
            .unwrap_or(0),
        catalog_rev: state.catalog_revision(account_id),
        send_records_rev: sending.map(|s| s.account_revision(account_id)).unwrap_or(0),
        local_drafts_rev: state.local_drafts.account_revision(account_id),
        outbox_rev: state.outbox.account_revision(account_id),
        outbox_sent_rev: state.outbox_sent_revision(),
        index_ok: index.is_some(),
        sending_ok: sending.is_some(),
    }
}

fn should_emit_sidebar_counts(
    job: Option<&mut Refresh>,
    counts: Option<&AccountCounts>,
    force: bool,
    expected_epoch: u64,
) -> bool {
    let Some(counts) = counts else {
        return false;
    };
    let epoch_changed = counts.receive_epoch != expected_epoch;
    let Some(job) = job else {
        return epoch_changed;
    };
    let changed = force || epoch_changed || job.last_emitted.as_ref() != Some(counts);
    if changed {
        if epoch_changed {
            job.last_emitted = None;
        } else {
            job.last_emitted = Some(counts.clone());
        }
    }
    changed
}

fn snapshot_for(state: &AppState, selected: Option<&str>) -> Result<Snapshot> {
    let accounts: Vec<(String, u64)> = state
        .store
        .lock()
        .unwrap()
        .accounts
        .iter()
        .filter(|a| selected.is_none_or(|id| a.id == id))
        .map(|a| (a.id.clone(), a.receive_epoch))
        .collect();
    let mut results = Vec::with_capacity(accounts.len());
    for (account_id, receive_epoch) in accounts {
        // Capture revision key BEFORE reading SQLite/disk so concurrent mutations
        // can never poison the cache with an older snapshot under a newer key.
        let key = account_count_key(state, &account_id, receive_epoch);
        if let Some((cached_key, cached_counts)) =
            state.sidebar_counts_cache.lock().unwrap().get(&account_id)
            && *cached_key == key
        {
            results.push(cached_counts.clone());
            continue;
        }

        let mut cacheable = true;
        let index = state.search_index().ok();
        let cached_catalog = state.folders.lock().unwrap().get(&account_id).cloned();
        let (catalog, catalog_complete, mut folders, gmail_totals) = match index {
            Some(i) => match i.sidebar_account_counts_with_catalog(
                &account_id,
                receive_epoch,
                cached_catalog.as_deref(),
            ) {
                Ok(sql) => (
                    sql.catalog,
                    sql.catalog_complete,
                    sql.folders,
                    sql.gmail_totals,
                ),
                Err(_) => {
                    // Transient SQLite read error on an open SearchIndex must never poison the cache.
                    cacheable = false;
                    let catalog = cached_catalog.unwrap_or_default();
                    let folders = catalog
                        .iter()
                        .filter(|f| !f.path.starts_with("__"))
                        .map(|f| FolderCounts::unknown(&f.path))
                        .collect();
                    (catalog, false, folders, None)
                }
            },
            None => {
                let catalog = cached_catalog.unwrap_or_default();
                let folders = catalog
                    .iter()
                    .filter(|f| !f.path.starts_with("__"))
                    .map(|f| FolderCounts::unknown(&f.path))
                    .collect();
                (catalog, false, folders, None)
            }
        };
        let (starred, attachments) = if let Some((gm_starred, gm_attachments)) = gmail_totals {
            (gm_starred, gm_attachments)
        } else {
            let starred = folders
                .iter()
                .find(|f| f.folder.eq_ignore_ascii_case("INBOX"))
                .map(|f| f.starred.clone())
                .unwrap_or_else(Count::unknown);
            let attachments = combine(
                folders
                    .iter()
                    .filter(|f| {
                        catalog.iter().any(|c| {
                            c.path == f.folder
                                && !matches!(c.role.as_str(), "junk" | "trash" | "drafts")
                        })
                    })
                    .map(|f| &f.attachments),
                catalog_complete,
            );
            (starred, attachments)
        };
        let send_records = match state.sending() {
            Ok(s) => match s.count(&account_id) {
                Ok(v) => Count::exact(v, None),
                Err(_) => {
                    cacheable = false;
                    Count::unknown()
                }
            },
            Err(_) => Count::unknown(),
        };
        let local_drafts = match state.local_drafts.count(&account_id) {
            Ok(v) => Count::exact(v, None),
            Err(_) => {
                cacheable = false;
                Count::unknown()
            }
        };
        let sent = state.outbox_sent.lock().unwrap().clone();
        let outbox = match state.outbox.list(Some(&account_id)) {
            Ok(items) => Count::exact(
                items
                    .iter()
                    .filter(|i| !sent.contains(&(i.account_id.clone(), i.id)))
                    .count() as u64,
                None,
            ),
            Err(_) => {
                cacheable = false;
                Count::unknown()
            }
        };
        folders.push(FolderCounts {
            folder: drafts::LOCAL_DRAFTS.into(),
            total: local_drafts.clone(),
            ..FolderCounts::unknown(drafts::LOCAL_DRAFTS)
        });
        folders.push(FolderCounts {
            folder: outbox::OUTBOX.into(),
            total: outbox.clone(),
            ..FolderCounts::unknown(outbox::OUTBOX)
        });
        let counts = AccountCounts {
            account_id: account_id.clone(),
            receive_epoch,
            folders,
            starred,
            attachments,
            send_records,
            local_drafts,
            outbox,
        };
        if cacheable {
            let still_current = state
                .store
                .lock()
                .unwrap()
                .get(&account_id)
                .is_some_and(|a| a.receive_epoch == receive_epoch);
            if still_current && account_count_key(state, &account_id, receive_epoch) == key {
                state
                    .sidebar_counts_cache
                    .lock()
                    .unwrap()
                    .insert(account_id, (key, counts.clone()));
            }
        }
        results.push(counts);
    }
    Ok(Snapshot { accounts: results })
}

async fn snapshot_for_blocking(app: &AppHandle, selected: Option<String>) -> CmdResult<Snapshot> {
    let handle = app.clone();
    tokio::task::spawn_blocking(move || {
        let state = handle.state::<AppState>();
        snapshot_for(&state, selected.as_deref()).map_err(err)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_sidebar_counts(app: AppHandle, account_id: Option<String>) -> CmdResult<Snapshot> {
    snapshot_for_blocking(&app, account_id).await
}

#[allow(dead_code)]
pub(crate) async fn status<T>(
    session: &mut async_imap::Session<T>,
    folder: &str,
) -> Result<(u32, u32)>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    use crate::download_protocol::{ArchiveData, checked_command, quoted_mailbox};
    let command = format!("STATUS {} (MESSAGES UIDVALIDITY)", quoted_mailbox(folder)?);
    let rows = timeout(OP_TIMEOUT, checked_command(session, &command))
        .await
        .context("读取邮件数量超时")??;
    rows.into_iter()
        .find_map(|row| match row {
            ArchiveData::MailboxStatus {
                folder: name,
                messages: Some(count),
                validity: Some(validity),
                ..
            } if imap::mailbox_eq(&name, folder) && validity > 0 => Some((validity, count)),
            _ => None,
        })
        .ok_or_else(|| anyhow!("服务器未返回完整的文件夹数量和代际"))
}

static COUNT_NETWORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const FULL_REFRESH_COOLDOWN: Duration = Duration::from_secs(30);

pub(crate) fn schedule_refresh(
    app: AppHandle,
    account_id: String,
    force: bool,
    folders: Vec<String>,
) {
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let folders_opt = (!folders.is_empty()).then_some(folders);
        let _ =
            refresh_sidebar_counts_inner(&state, &app, account_id, Some(force), folders_opt).await;
    });
}

fn spawn_trailing_refresh(app: AppHandle, account_id: String, key: String, delay: Duration) {
    tauri::async_runtime::spawn(async move {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let action = {
            let mut jobs = state.sidebar_count_jobs.lock().unwrap();
            let Some(job) = jobs.get_mut(&key) else {
                return;
            };
            job.trailing_scheduled = false;
            if job.running {
                return;
            }
            if job.dirty_full {
                job.dirty_full = false;
                job.dirty_folders.clear();
                Some(None)
            } else if !job.dirty_folders.is_empty() {
                let subset: Vec<String> = job.dirty_folders.drain().collect();
                Some(Some(subset))
            } else {
                None
            }
        };
        if let Some(folders_opt) = action {
            let _ =
                refresh_sidebar_counts_inner(&state, &app, account_id, Some(false), folders_opt)
                    .await;
        }
    });
}

#[tauri::command]
pub async fn refresh_sidebar_counts(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    force: Option<bool>,
    folders: Option<Vec<String>>,
) -> CmdResult<Snapshot> {
    refresh_sidebar_counts_inner(&state, &app, account_id, force, folders).await
}

async fn refresh_sidebar_counts_inner(
    state: &AppState,
    app: &AppHandle,
    account_id: String,
    force: Option<bool>,
    folders: Option<Vec<String>>,
) -> CmdResult<Snapshot> {
    let forced = force == Some(true);
    if forced {
        state.evict_sidebar_counts_cache(&account_id);
    }
    let account = state.configured_account(&account_id).map_err(err)?;
    if account.receive_protocol == config::ReceiveProtocol::Pop3 {
        return snapshot_for_blocking(app, Some(account_id)).await;
    }
    let requested_folders: Option<Vec<String>> = folders
        .map(|list| {
            let mut deduped: Vec<String> = Vec::new();
            for raw in list {
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.starts_with("__") {
                    continue;
                }
                if !deduped.iter().any(|old| imap::mailbox_eq(old, trimmed)) {
                    deduped.push(trimmed.to_string());
                }
            }
            deduped
        })
        .filter(|list| !list.is_empty());
    let is_partial = requested_folders.is_some();
    let key = mail_ref::namespace(&account.id, account.receive_epoch);
    let deferred = {
        let mut jobs = state.sidebar_count_jobs.lock().unwrap();
        let entry = jobs.entry(key.clone()).or_default();
        let cooldown_remaining = (!is_partial && force != Some(true))
            .then(|| {
                entry.last_full.and_then(|at| {
                    let elapsed = at.elapsed();
                    (elapsed < FULL_REFRESH_COOLDOWN).then(|| FULL_REFRESH_COOLDOWN - elapsed)
                })
            })
            .flatten();
        if entry.running || cooldown_remaining.is_some() {
            if let Some(subset) = &requested_folders {
                for f in subset {
                    entry.dirty_folders.insert(f.clone());
                }
            } else {
                entry.dirty_full = true;
            }
            if !entry.running && !entry.trailing_scheduled {
                entry.trailing_scheduled = true;
                let delay = cooldown_remaining
                    .unwrap_or(Duration::from_millis(50))
                    .max(Duration::from_millis(50));
                spawn_trailing_refresh(app.clone(), account_id.clone(), key.clone(), delay);
            }
            true
        } else {
            entry.running = true;
            false
        }
    };
    if deferred {
        return snapshot_for_blocking(app, Some(account_id)).await;
    }
    let mut completed_full = false;
    let outcome = async {
        let _permit = COUNT_NETWORK.acquire().await?;
        let (current, _) = state.account(&account_id)?;
        anyhow::ensure!(
            current.receive_epoch == account.receive_epoch,
            "收信服务器已更改，请重新读取数量"
        );
        let index = state.search_index()?.clone();
        let cached_catalog = state
            .folders
            .lock()
            .unwrap()
            .get(&account.id)
            .cloned()
            .or_else(|| {
                index
                    .catalog_folders(&account.id, account.receive_epoch)
                    .ok()
            })
            .unwrap_or_default();

        // Fast path: partial refresh on already-cataloged folders skips `LIST` completely.
        if let Some(subset) = requested_folders
            .as_ref()
            .filter(|_| !cached_catalog.is_empty())
        {
            let targets: Vec<String> = subset
                .iter()
                .map(|want| {
                    cached_catalog
                        .iter()
                        .find(|f| imap::mailbox_eq(&f.path, want))
                        .map(|f| f.path.clone())
                        .unwrap_or_else(|| want.clone())
                })
                .collect();
            let account_id_ref = account.id.clone();
            let epoch = account.receive_epoch;
            let index_for_lane = index.clone();
            let statuses = state
                .with_bg(&account_id, move |c, acct| {
                    Box::pin(async move {
                        anyhow::ensure!(
                            acct.receive_epoch == epoch,
                            "收信服务器已更改，请重新读取数量"
                        );
                        let caps = c.caps;
                        let mut out = Vec::with_capacity(targets.len());
                        let mut first_error = None;
                        for path in targets {
                            let rev = index_for_lane.sidebar_status_revision(
                                &account_id_ref,
                                epoch,
                                &path,
                            )?;
                            match imap::mailbox_status_info(&mut c.s, &path, caps).await {
                                Ok(info) => out.push((info, rev)),
                                Err(error) => {
                                    let disconnected =
                                        download_protocol::connection_problem(&error);
                                    if first_error.is_none() {
                                        first_error = Some(error);
                                    }
                                    if disconnected {
                                        return Err(first_error.unwrap());
                                    }
                                }
                            }
                        }
                        Ok((out, first_error))
                    })
                })
                .await?;
            let (rows, first_error) = statuses;
            let mut check_all_mail: Option<String> = None;
            {
                let _gate = state.account_gate(&account_id).read_owned().await;
                anyhow::ensure!(
                    state.configured_account(&account_id)?.receive_epoch == account.receive_epoch,
                    "收信服务器已更改，请重新读取数量"
                );
                for (info, revision) in rows {
                    index.record_sidebar_status_full_if_current(
                        &account.id,
                        account.receive_epoch,
                        &info.folder,
                        info.validity,
                        info.messages,
                        info.uid_next,
                        info.highest_modseq,
                        revision,
                    )?;
                    if cached_catalog
                        .iter()
                        .any(|f| f.role == "all" && imap::mailbox_eq(&f.path, &info.folder))
                    {
                        check_all_mail = Some(info.folder);
                    }
                }
            }
            if let Some(all_mail_path) = check_all_mail
                && state.server_caps(&account.id).is_some_and(|c| c.gmail_ext)
                && index
                    .folder_needs_delta_sync(&account.id, account.receive_epoch, &all_mail_path)
                    .unwrap_or(false)
            {
                state.schedule_gmail_all_mail_delta(app, &account);
            }
            if let Some(error) = first_error {
                return Err(error);
            }
            return Ok(());
        }

        // Full refresh (or uncataloged account): reuse `with_bg` and `LIST-STATUS` (1 RTT when supported).
        let mut pre_revisions = HashMap::new();
        for f in cached_catalog.iter().chain(
            index
                .saved_folders(&account.id, account.receive_epoch)
                .unwrap_or_default()
                .iter(),
        ) {
            if !pre_revisions.contains_key(&f.path)
                && let Ok(rev) =
                    index.sidebar_status_revision(&account.id, account.receive_epoch, &f.path)
            {
                pre_revisions.insert(f.path.clone(), rev);
            }
        }
        let account_id_ref = account.id.clone();
        let epoch = account.receive_epoch;
        let index_for_lane = index.clone();
        let subset_filter = requested_folders.clone();
        let (listed_folders, collected_statuses, first_error) = state
            .with_bg(&account_id, move |c, acct| {
                Box::pin(async move {
                    anyhow::ensure!(
                        acct.receive_epoch == epoch,
                        "收信服务器已更改，请重新读取数量"
                    );
                    let caps = c.caps;
                    let (folders, inline_statuses) =
                        imap::list_folders_with_status_info(&mut c.s, Some(caps)).await?;
                    let targets: Vec<String> = match &subset_filter {
                        Some(subset) => folders
                            .iter()
                            .filter(|f| subset.iter().any(|w| imap::mailbox_eq(&f.path, w)))
                            .map(|f| f.path.clone())
                            .collect(),
                        None => folders.iter().map(|f| f.path.clone()).collect(),
                    };
                    let mut rows = Vec::with_capacity(targets.len());
                    let mut first_error = None;
                    for path in targets {
                        if let Some(inline) = inline_statuses
                            .iter()
                            .find(|s| imap::mailbox_eq(&s.folder, &path))
                        {
                            let rev = match pre_revisions.get(&path).copied() {
                                Some(r) => r,
                                None => index_for_lane.sidebar_status_revision(
                                    &account_id_ref,
                                    epoch,
                                    &path,
                                )?,
                            };
                            rows.push((
                                imap::MailboxStatusInfo {
                                    folder: path,
                                    ..inline.clone()
                                },
                                rev,
                            ));
                            continue;
                        }
                        let rev = index_for_lane.sidebar_status_revision(
                            &account_id_ref,
                            epoch,
                            &path,
                        )?;
                        match imap::mailbox_status_info(&mut c.s, &path, caps).await {
                            Ok(info) => rows.push((info, rev)),
                            Err(error) => {
                                let disconnected = download_protocol::connection_problem(&error);
                                if first_error.is_none() {
                                    first_error = Some(error);
                                }
                                if disconnected {
                                    return Err(first_error.unwrap());
                                }
                            }
                        }
                    }
                    Ok((folders, rows, first_error))
                })
            })
            .await?;

        let all_mail_path = listed_folders
            .iter()
            .find(|f| f.role == "all")
            .map(|f| f.path.clone());
        {
            let _gate = state.account_gate(&account_id).read_owned().await;
            anyhow::ensure!(
                state.configured_account(&account_id)?.receive_epoch == account.receive_epoch,
                "收信服务器已更改，请重新读取数量"
            );
            index.save_folders(&account.id, account.receive_epoch, &listed_folders)?;
            state.set_cached_folders(&account.id, listed_folders);
            for (info, revision) in collected_statuses {
                index.record_sidebar_status_full_if_current(
                    &account.id,
                    account.receive_epoch,
                    &info.folder,
                    info.validity,
                    info.messages,
                    info.uid_next,
                    info.highest_modseq,
                    revision,
                )?;
            }
        }
        if let Some(all_mail) = all_mail_path
            && state.server_caps(&account.id).is_some_and(|c| c.gmail_ext)
            && index
                .folder_needs_delta_sync(&account.id, account.receive_epoch, &all_mail)
                .unwrap_or(false)
        {
            state.schedule_gmail_all_mail_delta(app, &account);
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        completed_full = !is_partial;
        Ok(())
    }
    .await;
    let trailing_delay = {
        let mut jobs = state.sidebar_count_jobs.lock().unwrap();
        if let Some(job) = jobs.get_mut(&key) {
            job.running = false;
            if completed_full {
                job.last_full = Some(Instant::now());
            }
            if (job.dirty_full || !job.dirty_folders.is_empty()) && !job.trailing_scheduled {
                job.trailing_scheduled = true;
                let delay = if job.dirty_full {
                    job.last_full
                        .and_then(|at| {
                            let elapsed = at.elapsed();
                            (elapsed < FULL_REFRESH_COOLDOWN)
                                .then(|| FULL_REFRESH_COOLDOWN - elapsed)
                        })
                        .unwrap_or(Duration::from_millis(50))
                } else {
                    Duration::from_millis(50)
                };
                Some(delay)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(delay) = trailing_delay {
        spawn_trailing_refresh(app.clone(), account_id.clone(), key.clone(), delay);
    }
    if forced {
        state.evict_sidebar_counts_cache(&account_id);
    }
    // Aggregate once for the whole round, including folders fetched before a later failure.
    // This avoids repeatedly scanning every folder and reading local draft MIME for each STATUS.
    let snapshot = snapshot_for_blocking(app, Some(account_id)).await?;
    let should_emit = {
        let mut jobs = state.sidebar_count_jobs.lock().unwrap();
        should_emit_sidebar_counts(
            jobs.get_mut(&key),
            snapshot.accounts.first(),
            forced,
            account.receive_epoch,
        )
    };
    if should_emit {
        let _ = app.emit("sidebarCounts", snapshot.clone());
    }
    outcome.map_err(err)?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    async fn response(
        data: &str,
        completion: Option<&str>,
    ) -> async_imap::Session<tokio::io::DuplexStream> {
        let (client, server) = tokio::io::duplex(4096);
        let (data, completion) = (data.to_string(), completion.map(str::to_string));
        tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut reader = BufReader::new(read);
            write.write_all(b"* OK test\r\n").await.unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap();
            write
                .write_all(format!("{tag} OK login\r\n").as_bytes())
                .await
                .unwrap();
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.contains("STATUS \"Archive\" (MESSAGES UIDVALIDITY)"));
            write.write_all(data.as_bytes()).await.unwrap();
            if let Some(done) = completion {
                let tag = line.split_whitespace().next().unwrap();
                write
                    .write_all(format!("{tag} {done}\r\n").as_bytes())
                    .await
                    .unwrap();
            }
        });
        let mut client = async_imap::Client::new(client);
        client.read_response().await.unwrap();
        client
            .login("test", "pw")
            .await
            .map_err(|(e, _)| e)
            .unwrap()
    }

    #[tokio::test]
    async fn sidebar_status_requires_messages_validity_and_tagged_success() {
        let mut good = response(
            "* STATUS Archive (MESSAGES 450 UIDVALIDITY 7)\r\n",
            Some("OK status"),
        )
        .await;
        assert_eq!(status(&mut good, "Archive").await.unwrap(), (7, 450));
        for (data, done) in [
            ("* STATUS Archive (UIDVALIDITY 7)\r\n", Some("OK status")),
            (
                "* STATUS Archive (MESSAGES 450 UIDVALIDITY 7)\r\n",
                Some("NO denied"),
            ),
            ("* STATUS Archive (MESSAGES 450 UIDVALIDITY 7)\r\n", None),
            (
                "* STATUS Other (MESSAGES 0 UIDVALIDITY 7)\r\n",
                Some("OK status"),
            ),
        ] {
            let mut session = response(data, done).await;
            assert!(status(&mut session, "Archive").await.is_err());
        }
    }

    #[test]
    fn sidebar_unknown_scope_never_becomes_an_exact_zero() {
        assert_eq!(combine(std::iter::empty(), false), Count::unknown());
        let counts = [Count::exact(4, None), Count::unknown()];
        assert_eq!(combine(counts.iter(), true), Count::partial(4, None));
        let counts = [Count::exact(0, None), Count::exact(3, None)];
        assert_eq!(combine(counts.iter(), true), Count::exact(3, None));
    }

    fn test_app_state(dir: &std::path::Path, accounts: &[(&str, u64)]) -> AppState {
        let mut store = config::Store::load(dir.to_path_buf()).unwrap();
        for &(id, epoch) in accounts {
            let mut acct: Account = serde_json::from_value(serde_json::json!({
                "id": id,
                "kind": "gmail",
                "email": format!("{id}@example.test"),
                "name": id,
                "imapHost": "imap.example.test",
                "imapPort": 993,
                "smtpHost": "smtp.example.test",
                "smtpPort": 465,
                "receiveEpoch": epoch
            }))
            .unwrap();
            acct.receive_epoch = epoch;
            store.accounts.push(acct);
        }
        let db = contacts::Db::open(&dir.join("local.db")).map_err(err);
        let search_index = search_index::SearchIndex::open(&dir.join("local.db"))
            .map(Arc::new)
            .map_err(err);
        let send_records = send_records::Store::open(dir).map(Arc::new).map_err(err);
        let credentials = credentials::Store::open(dir).map_err(err);
        let operations = operations::Journal::open(&dir.join("operations.db")).map_err(err);
        let (wake, _) = tokio::sync::broadcast::channel(4);
        let (download_wake, _) = tokio::sync::broadcast::channel(8);
        AppState {
            compose_recovery: compose_recovery::ComposeRecovery::new(dir.join("compose-recovery")),
            send_buffer_wake: tokio::sync::Notify::new(),
            mail_reminders_wake: tokio::sync::Notify::new(),
            compose_publish_gate: tokio::sync::Mutex::new(()),
            mail_reminder_scans: Mutex::default(),
            operations,
            store: Mutex::new(store),
            credentials,
            secrets: Mutex::default(),
            account_gates: Mutex::default(),
            watchers: Mutex::default(),
            download_workers: Mutex::default(),
            download_gates: Mutex::default(),
            auto_downloads: Mutex::default(),
            bulk_downloads: Mutex::default(),
            download_wake,
            lanes: lanes::Lanes::default(),
            turns: Arc::default(),
            folders: Mutex::default(),
            catalog_revs: Mutex::default(),
            live: Mutex::default(),
            no_preview: Mutex::default(),
            no_text_first: Mutex::default(),
            bodies: Arc::new(Mutex::new(BodyCache::default())),
            pop3: Mutex::default(),
            attachments: drafts::AttachmentRegistry::default(),
            local_drafts: drafts::LocalDrafts::new(dir.join("drafts")),
            outbox: outbox::Outbox::new(dir.join("outbox")),
            send_records,
            send_records_wake: tokio::sync::Notify::new(),
            send_copy: tokio::sync::Mutex::new(()),
            outbox_wake: tokio::sync::Notify::new(),
            outbox_send: tokio::sync::Mutex::new(()),
            outbox_sent: Mutex::default(),
            outbox_sent_rev: AtomicU64::new(0),
            db,
            recorded_senders: Mutex::default(),
            prefs: Mutex::default(),
            rules: Mutex::default(),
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
            cache_arrivals: cache_arrival::Manager::new(dir.join("cache-arrivals")),
            cache_cleanup_wake: tokio::sync::Notify::new(),
            server_caps: Mutex::default(),
            pending_flag_flusher: mail_read_commands::PendingFlagFlusher::default(),
            gmail_delta_jobs: Mutex::default(),
            freshness_jobs: Mutex::default(),
            wake,
            account_wakes: sync::AccountWakes::default(),
            offline_wake_cooldown: Mutex::default(),
            checks: sync::CheckMail::default(),
            main_window_visible: AtomicBool::new(true),
        }
    }

    fn test_summary(account: &str, epoch: u64, folder: &str, uv: u32, uid: u32) -> Summary {
        Summary {
            account_id: account.into(),
            receive_epoch: epoch,
            folder: folder.into(),
            uid_validity: uv,
            uid,
            from_name: "Test".into(),
            from_addr: "t@example.test".into(),
            to: "me@example.test".into(),
            subject: format!("mail {uid}"),
            date: 1_700_000_000_000 + i64::from(uid),
            message_id: format!("<{uid}@example.test>"),
            ..Default::default()
        }
    }

    #[test]
    fn sidebar_counts_cache_hits_on_seen_only_and_misses_on_every_mutation_site() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_app_state(dir.path(), &[("a", 1), ("b", 1)]);
        let index = state.search_index().unwrap().clone();
        let sends = state.sending().unwrap();
        let a_key = mail_ref::namespace("a", 1);
        let b_key = mail_ref::namespace("b", 1);

        let folders_a = vec![
            Folder {
                path: "INBOX".into(),
                name: "收件箱".into(),
                role: "inbox".into(),
            },
            Folder {
                path: "[Gmail]/All Mail".into(),
                name: "所有邮件".into(),
                role: "all".into(),
            },
            Folder {
                path: "Work".into(),
                name: "Work".into(),
                role: "other".into(),
            },
        ];
        index.save_folders("a", 1, &folders_a).unwrap();
        state.set_cached_folders("a", folders_a.clone());
        index.record_snapshot(&a_key, "INBOX", 7).unwrap();
        let mut m1 = test_summary("a", 1, "INBOX", 7, 1);
        m1.gm_msgid = Some("gm-100".into());
        m1.gm_labels = vec!["\\Inbox".into()];
        index
            .upsert_summaries(&a_key, "INBOX", 7, &[m1.clone()])
            .unwrap();
        index
            .record_snapshot(&a_key, "[Gmail]/All Mail", 9)
            .unwrap();
        let mut m1_all = test_summary("a", 1, "[Gmail]/All Mail", 9, 101);
        m1_all.gm_msgid = Some("gm-100".into());
        m1_all.gm_labels = vec!["\\Inbox".into()];
        index
            .upsert_summaries(&a_key, "[Gmail]/All Mail", 9, &[m1_all.clone()])
            .unwrap();
        index.save_meta(&a_key, "INBOX", 7, true, 1, 1, 1).unwrap();
        index
            .save_meta(&a_key, "[Gmail]/All Mail", 9, true, 1, 1, 1)
            .unwrap();

        // Warm cache for both accounts
        let snap1 = snapshot_for(&state, None).unwrap();
        assert_eq!(snap1.accounts.len(), 2);
        assert_eq!(snap1.accounts[0].starred.value, Some(0));

        // Stamp a sentinel inside account "a"'s cached AccountCounts to prove genuine cache HITs!
        let sentinel = Count::exact(999_999, Some(42));
        state
            .sidebar_counts_cache
            .lock()
            .unwrap()
            .get_mut("a")
            .unwrap()
            .1
            .send_records = sentinel.clone();

        // 1. seen-only flag mutations on account "a" MUST HIT cache
        let src1 = m1.message_ref().unwrap();
        index.confirm_source_flags(&src1, Some(true), None).unwrap();
        index.mark_auto_read_local(&src1).unwrap();
        let frev = index.flags_revision(&a_key, "INBOX");
        index
            .update_flag_states_if_current(
                &a_key,
                "INBOX",
                7,
                frev,
                &[imap::FlagState {
                    uid: 1,
                    seen: false,
                    flagged: false,
                    gm_msgid: Some("gm-100".into()),
                    gm_labels: Some(vec!["\\Inbox".into()]),
                }],
            )
            .unwrap();
        let hit_after_seen = snapshot_for(&state, Some("a")).unwrap();
        assert_eq!(
            hit_after_seen.accounts[0].send_records, sentinel,
            "seen-only mutations must hit account cache"
        );

        // 2. Unrelated account "b" mutation MUST NOT evict account "a"
        index.record_sidebar_status("b", 1, "INBOX", 3, 7).unwrap();
        index.record_snapshot(&b_key, "INBOX", 3).unwrap();
        state
            .local_drafts
            .save("b", b"Subject: b\r\n\r\nhi", None)
            .unwrap();
        let hit_after_b = snapshot_for(&state, None).unwrap();
        assert_eq!(
            hit_after_b.accounts[0].send_records, sentinel,
            "mutating unrelated account b must keep account a cache HIT"
        );
        assert_eq!(hit_after_b.accounts[1].local_drafts.value, Some(1));

        // 3. flagged change MUST MISS cache and reflect starred = 1
        index.confirm_source_flags(&src1, None, Some(true)).unwrap();
        let after_star = snapshot_for(&state, Some("a")).unwrap();
        assert_eq!(after_star.accounts[0].send_records.value, Some(0));
        assert_eq!(after_star.accounts[0].starred.value, Some(1));

        // 4. gm_labels change MUST MISS cache and project into "Work"
        index
            .update_gm_labels_for_source(&src1, &["Work".into()], &[])
            .unwrap();
        let after_label = snapshot_for(&state, Some("a")).unwrap();
        let work_cnt = after_label.accounts[0]
            .folders
            .iter()
            .find(|f| f.folder == "Work")
            .unwrap();
        assert_eq!(work_cnt.total.value, Some(1));

        // 5. upsert_summaries (new mail) MUST MISS cache
        let m2 = test_summary("a", 1, "INBOX", 7, 2);
        index
            .upsert_summaries(&a_key, "INBOX", 7, &[m2.clone()])
            .unwrap();
        let after_new = snapshot_for(&state, Some("a")).unwrap();
        let inbox_cnt = after_new.accounts[0]
            .folders
            .iter()
            .find(|f| f.folder == "INBOX")
            .unwrap();
        assert_eq!(inbox_cnt.total.value, Some(2));

        // 6. remove_confirmed / remove_uids MUST MISS cache
        index.remove_confirmed(&a_key, "INBOX", 7, 2).unwrap();
        let after_rm = snapshot_for(&state, Some("a")).unwrap();
        let inbox_cnt2 = after_rm.accounts[0]
            .folders
            .iter()
            .find(|f| f.folder == "INBOX")
            .unwrap();
        assert_eq!(inbox_cnt2.total.value, Some(1));

        // 7. index_full_body with attachment MUST MISS cache; repeated identical hash MUST HIT cache
        let raw_att = b"From: s@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhi\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n%PDF\r\n--x--\r\n";
        index.index_full_body(&src1, raw_att).unwrap();
        let after_att = snapshot_for(&state, Some("a")).unwrap();
        assert_eq!(after_att.accounts[0].attachments.value, Some(1));
        state
            .sidebar_counts_cache
            .lock()
            .unwrap()
            .get_mut("a")
            .unwrap()
            .1
            .send_records = sentinel.clone();
        index.index_full_body(&src1, raw_att).unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0].send_records,
            sentinel,
            "unchanged attachment hash in index_full_body must HIT cache"
        );

        // 8. write_sidebar_status MUST MISS cache
        index
            .record_sidebar_status_full("a", 1, "INBOX", 7, 15, Some(16), Some(50))
            .unwrap();
        let after_status = snapshot_for(&state, Some("a")).unwrap();
        assert_eq!(after_status.accounts[0].send_records.value, Some(0));
        assert_eq!(
            after_status.accounts[0]
                .folders
                .iter()
                .find(|f| f.folder == "INBOX")
                .unwrap()
                .total
                .value,
            Some(15)
        );

        // 9. set_cached_folders / clear_cached_folders MUST MISS cache
        let mut expanded = folders_a.clone();
        expanded.push(Folder {
            path: "Archive".into(),
            name: "Archive".into(),
            role: "archive".into(),
        });
        state.set_cached_folders("a", expanded);
        let after_cat = snapshot_for(&state, Some("a")).unwrap();
        assert!(
            after_cat.accounts[0]
                .folders
                .iter()
                .any(|f| f.folder == "Archive")
        );
        state.clear_cached_folders("a");
        let after_clear_cat = snapshot_for(&state, Some("a")).unwrap();
        assert!(
            !after_clear_cat.accounts[0]
                .folders
                .iter()
                .any(|f| f.folder == "Archive")
        );

        // 10. send_records (prepare, import_unknown, enqueue_buffer, prepare_resend) MUST MISS cache
        let mk_rec = |id: &str| send_records::NewRecord {
            id: id.into(),
            account_id: "a".into(),
            from: "a@example.test".into(),
            subject: "s".into(),
            recipients: vec!["r@example.test".into()],
            message_id: format!("<{id}@example.test>"),
            endpoint: "smtp".into(),
            scheduled_id: None,
            previous_id: None,
        };
        sends.prepare(mk_rec("s1"), b"raw1").unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .send_records
                .value,
            Some(1)
        );
        sends
            .import_unknown(mk_rec("s2"), b"raw2", "unknown".into())
            .unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .send_records
                .value,
            Some(2)
        );
        sends
            .enqueue_buffer(
                mk_rec("s3"),
                b"raw3",
                b"draft3",
                send_records::buffer::BufferInput {
                    request_id: "req-s3".into(),
                    payload_hash: "ph-s3".into(),
                    compose_session_id: "cs-s3".into(),
                    compose_revision: 1,
                    deadline: 9_999_999_999_999,
                    sender_fingerprint: "fp".into(),
                    receive_epoch: 1,
                    followup_seconds: None,
                    request_receipt: false,
                },
            )
            .unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .send_records
                .value,
            Some(3)
        );
        sends
            .prepare_resend("s1", mk_rec("s4"), b"raw4", "fp", 1)
            .unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .send_records
                .value,
            Some(4)
        );

        // 11. local_drafts (save, restore_once, delete) MUST MISS cache
        let d1 = state
            .local_drafts
            .save("a", b"Subject: d1\r\n\r\nbody", None)
            .unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .local_drafts
                .value,
            Some(1)
        );
        let d2 = state
            .local_drafts
            .restore_once("a", "restore-key-1", b"Subject: d2\r\n\r\nbody")
            .unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .local_drafts
                .value,
            Some(2)
        );
        state.local_drafts.delete("a", d1).unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .local_drafts
                .value,
            Some(1)
        );
        state.local_drafts.delete("a", d2).unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .local_drafts
                .value,
            Some(0)
        );

        // 12. outbox (add, remove) + outbox_sent (mark_outbox_sent, extend_outbox_sent) MUST MISS cache
        let o1 = state
            .outbox
            .add(
                outbox::Item {
                    account_id: "a".into(),
                    send_at: 9_999_999_999_999,
                    recipients: vec!["r@example.test".into()],
                    ..Default::default()
                },
                b"send1",
                b"draft1",
            )
            .unwrap();
        let o2 = state
            .outbox
            .add(
                outbox::Item {
                    account_id: "a".into(),
                    send_at: 9_999_999_999_999,
                    recipients: vec!["r@example.test".into()],
                    ..Default::default()
                },
                b"send2",
                b"draft2",
            )
            .unwrap();
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .outbox
                .value,
            Some(2)
        );
        state.mark_outbox_sent("a".into(), o1.id);
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .outbox
                .value,
            Some(1)
        );
        state.extend_outbox_sent(vec![("a".into(), o2.id)]);
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .outbox
                .value,
            Some(0)
        );
        state.outbox.remove("a", o1.id).unwrap();
        state.outbox.remove("a", o2.id).unwrap();

        // 13. receive_epoch bump + invalidate_receive_identity MUST MISS & evict cache
        state.store.lock().unwrap().accounts[0].receive_epoch = 2;
        state.invalidate_receive_identity("a", 1, 2);
        let after_epoch = snapshot_for(&state, Some("a")).unwrap();
        assert_eq!(after_epoch.accounts[0].receive_epoch, 2);
        assert_eq!(after_epoch.accounts[0].starred.value, None);

        // 14. force=true eviction recovers external disk edits in drafts/
        let ext_dir = dir.path().join("drafts").join("a");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(ext_dir.join("77.eml"), b"Subject: ext\r\n\r\nbody").unwrap();
        // Before eviction, cache still returns 0
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .local_drafts
                .value,
            Some(0)
        );
        // force=true evicts account cache -> picks up external file immediately!
        state.evict_sidebar_counts_cache("a");
        assert_eq!(
            snapshot_for(&state, Some("a")).unwrap().accounts[0]
                .local_drafts
                .value,
            Some(1)
        );
    }

    #[test]
    fn sidebar_counts_emit_dedup_respects_change_force_and_epoch() {
        let mut job = Refresh::default();
        let make = |epoch, starred| AccountCounts {
            account_id: "a".into(),
            receive_epoch: epoch,
            folders: vec![],
            starred: Count::exact(starred, Some(100)),
            attachments: Count::exact(0, Some(100)),
            send_records: Count::exact(0, None),
            local_drafts: Count::exact(0, None),
            outbox: Count::exact(0, None),
        };
        let c1 = make(1, 3);
        assert!(
            should_emit_sidebar_counts(Some(&mut job), Some(&c1), false, 1),
            "first snapshot must emit"
        );
        assert!(
            !should_emit_sidebar_counts(Some(&mut job), Some(&c1), false, 1),
            "identical snapshot must suppress emit"
        );
        assert!(
            should_emit_sidebar_counts(Some(&mut job), Some(&c1), true, 1),
            "force=true must always emit even when unchanged"
        );
        let c2 = make(1, 4);
        assert!(
            should_emit_sidebar_counts(Some(&mut job), Some(&c2), false, 1),
            "changed count must emit"
        );
        assert!(
            !should_emit_sidebar_counts(Some(&mut job), Some(&c2), false, 1),
            "repeated c2 must suppress emit"
        );
        let c_new_epoch = make(2, 4);
        assert!(
            should_emit_sidebar_counts(Some(&mut job), Some(&c_new_epoch), false, 1),
            "epoch change must always emit"
        );
        assert!(
            job.last_emitted.is_none(),
            "epoch change must clear stale last_emitted on old job"
        );
        // Removed account (empty snapshot): NEVER emit even on force=true
        assert!(
            !should_emit_sidebar_counts(Some(&mut job), None, true, 1),
            "removed account empty snapshot must never emit even with force=true"
        );
        assert!(
            !should_emit_sidebar_counts(None, None, true, 1),
            "removed job with empty snapshot must never emit"
        );
        // Job removed during invalidate_receive_identity: emit new epoch without resurrecting old job
        assert!(
            should_emit_sidebar_counts(None, Some(&c_new_epoch), false, 1),
            "invalidated job with new epoch counts must still emit"
        );
        assert!(
            !should_emit_sidebar_counts(None, Some(&c1), false, 1),
            "removed job at old epoch must not emit"
        );
    }

    #[test]
    fn sidebar_counts_transient_read_error_never_poisons_cache() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_app_state(dir.path(), &[("a", 1)]);
        // Replace drafts/a with a regular file so local_drafts.count("a") returns a transient I/O Err
        let drafts_root = dir.path().join("drafts");
        std::fs::create_dir_all(&drafts_root).unwrap();
        let blocked_path = drafts_root.join("a");
        std::fs::write(&blocked_path, b"not-a-directory").unwrap();

        let degraded = snapshot_for(&state, Some("a")).unwrap();
        assert_eq!(degraded.accounts[0].local_drafts, Count::unknown());
        assert!(
            !state.sidebar_counts_cache.lock().unwrap().contains_key("a"),
            "transient read error must not populate sidebar_counts_cache"
        );

        // Once the transient I/O condition clears (even without any revision bump), the next read recovers!
        std::fs::remove_file(&blocked_path).unwrap();
        std::fs::create_dir_all(&blocked_path).unwrap();
        std::fs::write(blocked_path.join("1.eml"), b"Subject: ok\r\n\r\nbody").unwrap();

        let recovered = snapshot_for(&state, Some("a")).unwrap();
        assert_eq!(recovered.accounts[0].local_drafts, Count::exact(1, None));
        assert!(
            state.sidebar_counts_cache.lock().unwrap().contains_key("a"),
            "healthy read after recovery must populate sidebar_counts_cache"
        );
    }

    #[tokio::test]
    async fn wake_offline_accounts_only_wakes_offline_targets_enforces_cooldown_and_spares_online()
    {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_app_state(
            tmp.path(),
            &[("online_a", 1), ("offline_b", 1), ("err_c", 1)],
        );
        let mut global_rx = state.wake.subscribe();
        let mut rx_a = state.account_wakes.register("online_a").subscribe();
        let mut rx_b = state.account_wakes.register("offline_b").subscribe();
        let mut rx_c = state.account_wakes.register("err_c").subscribe();

        {
            let mut live = state.live.lock().unwrap();
            live.insert(
                "online_a".into(),
                crate::Live {
                    state: "online".into(),
                    detail: String::new(),
                    ..Default::default()
                },
            );
            live.insert(
                "offline_b".into(),
                crate::Live {
                    state: "offline".into(),
                    detail: "直连 imap.gmail.com:993 超时（未启用代理）".into(),
                    ..Default::default()
                },
            );
            live.insert(
                "err_c".into(),
                crate::Live {
                    state: "error".into(),
                    detail: "登录失败".into(),
                    ..Default::default()
                },
            );
        }

        let epoch_before = state.lanes.network_epoch();
        let mut imap_woken = Vec::new();
        let woken = state.wake_offline_accounts_core(None, true, |id| {
            imap_woken.push(id.to_string());
        });
        assert_eq!(woken, 1, "only offline_b should be woken");
        assert_eq!(imap_woken, vec!["offline_b".to_string()]);
        assert_eq!(
            state.lanes.network_epoch(),
            epoch_before,
            "must NOT bump global network_epoch"
        );
        assert!(
            rx_b.try_recv().is_ok(),
            "offline_b receiver must receive wake"
        );
        assert!(rx_a.try_recv().is_err(), "online_a must NOT be disturbed");
        assert!(rx_c.try_recv().is_err(), "error account must NOT be woken");
        assert!(
            global_rx.try_recv().is_err(),
            "global state.wake must NOT fire"
        );

        // 3s 冷却期内重复自动唤醒返回 0（防切窗刷屏风暴）
        assert_eq!(state.wake_offline_accounts_core(None, true, |_| {}), 0);
        assert!(rx_b.try_recv().is_err());

        // 用户显式点重连（enforce_cooldown = false）可立即绕过冷却
        assert_eq!(
            state.wake_offline_accounts_core(Some("offline_b"), false, |_| {}),
            1
        );
        assert!(rx_b.try_recv().is_ok());
    }
}
