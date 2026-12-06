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

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Serialize)]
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
#[derive(Clone, Serialize)]
pub struct Snapshot {
    pub accounts: Vec<AccountCounts>,
}
#[derive(Default)]
pub struct Refresh {
    pub last_full: Option<Instant>,
    pub running: bool,
    pub dirty_full: bool,
    pub dirty_folders: std::collections::HashSet<String>,
    pub trailing_scheduled: bool,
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

fn snapshot_for(state: &AppState, selected: Option<&str>) -> Result<Snapshot> {
    let accounts: Vec<_> = state
        .store
        .lock()
        .unwrap()
        .accounts
        .iter()
        .filter(|a| selected.is_none_or(|id| a.id == id))
        .cloned()
        .collect();
    let mut results = Vec::new();
    for account in accounts {
        let index = state.search_index().ok();
        let catalog = state
            .folders
            .lock()
            .unwrap()
            .get(&account.id)
            .cloned()
            .or_else(|| {
                index.and_then(|i| i.catalog_folders(&account.id, account.receive_epoch).ok())
            })
            .unwrap_or_default();
        let catalog_complete = index.is_some_and(|i| {
            i.has_folder_catalog(&account.id, account.receive_epoch)
                .unwrap_or(false)
        });
        let mut folders = Vec::new();
        for folder in &catalog {
            if folder.path.starts_with("__") {
                continue;
            }
            folders.push(
                index
                    .and_then(|i| {
                        i.sidebar_folder_counts(&account.id, account.receive_epoch, &folder.path)
                            .ok()
                    })
                    .unwrap_or_else(|| FolderCounts::unknown(&folder.path)),
            );
        }
        let (starred, attachments) = if let Some((gm_starred, gm_attachments)) =
            index.and_then(|i| {
                i.sidebar_gmail_starred_and_attachment_totals(&account.id, account.receive_epoch)
                    .ok()
                    .flatten()
            }) {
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
        let send_records = state
            .sending()
            .and_then(|s| s.count(&account.id))
            .map(|v| Count::exact(v, None))
            .unwrap_or_else(|_| Count::unknown());
        let local_drafts = state
            .local_drafts
            .count(&account.id)
            .map(|v| Count::exact(v, None))
            .unwrap_or_else(|_| Count::unknown());
        let sent = state.outbox_sent.lock().unwrap().clone();
        let outbox = state
            .outbox
            .list(Some(&account.id))
            .map(|items| {
                Count::exact(
                    items
                        .iter()
                        .filter(|i| !sent.contains(&(i.account_id.clone(), i.id)))
                        .count() as u64,
                    None,
                )
            })
            .unwrap_or_else(|_| Count::unknown());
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
        results.push(AccountCounts {
            account_id: account.id,
            receive_epoch: account.receive_epoch,
            folders,
            starred,
            attachments,
            send_records,
            local_drafts,
            outbox,
        });
    }
    Ok(Snapshot { accounts: results })
}

#[tauri::command]
pub async fn get_sidebar_counts(app: AppHandle, account_id: Option<String>) -> CmdResult<Snapshot> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        snapshot_for(&state, account_id.as_deref()).map_err(err)
    })
    .await
    .map_err(|e| e.to_string())?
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
    let account = state.configured_account(&account_id).map_err(err)?;
    if account.receive_protocol == config::ReceiveProtocol::Pop3 {
        return snapshot_for(state, Some(&account_id)).map_err(err);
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
    {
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
                spawn_trailing_refresh(app.clone(), account_id.clone(), key, delay);
            }
            return snapshot_for(state, Some(&account_id)).map_err(err);
        }
        entry.running = true;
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
            state
                .folders
                .lock()
                .unwrap()
                .insert(account.id.clone(), listed_folders);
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
        spawn_trailing_refresh(app.clone(), account_id.clone(), key, delay);
    }
    // Aggregate once for the whole round, including folders fetched before a later failure.
    // This avoids repeatedly scanning every folder and reading local draft MIME for each STATUS.
    let snapshot = snapshot_for(state, Some(&account_id)).map_err(err)?;
    let _ = app.emit("sidebarCounts", snapshot.clone());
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
}
