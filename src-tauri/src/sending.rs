//! 普通发送、定时发送和副本恢复共用持久记录，恢复任务从不重发 SMTP。
use super::*;
use crate::send_records::{CopyStatus, NewRecord, Record, SendError, Status};

#[allow(dead_code)]
pub(crate) type SendRecord = Record;

static ACCOUNT_COPY_LOCKS: std::sync::LazyLock<
    Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

fn account_copy_lock(account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut map = ACCOUNT_COPY_LOCKS.lock().unwrap();
    map.entry(account_id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

impl AppState {
    pub(crate) fn sending(&self) -> Result<&send_records::Store> {
        self.send_records
            .as_ref()
            .map(|s| s.as_ref())
            .map_err(|e| anyhow!("{e}"))
    }
}
fn endpoint(acct: &Account) -> String {
    format!(
        "{:?}|{}|{}|{}|{}",
        acct.receive_protocol,
        acct.imap_host.trim().to_ascii_lowercase(),
        acct.imap_port,
        acct.email.trim().to_lowercase(),
        acct.receive_epoch
    )
}

fn changed(app: &AppHandle, record: &Record) {
    let _ = app.emit("send-record-changed", record);
    if record.status == Status::Accepted {
        let state = app.state::<AppState>();
        if let Ok(store) = state.sending()
            && let Ok(Some(reminder)) = store.get_reminder(&format!("followup-{}", record.id))
        {
            let _ = app.emit("mail-reminder-changed", &reminder);
            state.mail_reminders_wake.notify_one();
        }
    }
}
fn scheduled_key(account_id: &str, id: u32) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, account_id.as_bytes());
    let account: String = digest
        .as_ref()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("scheduled-{account}-{id}")
}

fn scheduled_attempt_key(account_id: &str, id: u32, attempt_no: u32) -> String {
    format!("{}-t{attempt_no}", scheduled_key(account_id, id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureClass {
    Rejected,
    Transient,
    Unknown,
}

fn classify_smtp_error(e: &anyhow::Error) -> (FailureClass, SendError) {
    if smtp::rejected(e) {
        (
            FailureClass::Rejected,
            SendError::Rejected(format!("{e:#}")),
        )
    } else if smtp::transient(e) {
        (
            FailureClass::Transient,
            SendError::Transient(format!("{e:#}")),
        )
    } else if smtp::not_accepted(e) {
        (
            FailureClass::Rejected,
            SendError::Rejected(format!("{e:#}")),
        )
    } else {
        (FailureClass::Unknown, SendError::Unknown(format!("{e:#}")))
    }
}

async fn resolve_shared_attachments(
    state: &AppState,
    refs: &[smtp::AttachmentRef],
) -> Result<Vec<smtp::SharedAttachment>> {
    let mut out = Vec::with_capacity(refs.len());
    let mut sources: HashMap<(String, u64, String, u32, Option<u32>), Arc<Vec<u8>>> =
        HashMap::new();
    let mut total = 0usize;
    for r in refs {
        let file = match r {
            smtp::AttachmentRef::File { token } => state.attachments.read_shared(token)?,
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
                imap::attachment_part(&raw, *index)?.into()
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

async fn submit_classified(
    app: Option<&AppHandle>,
    state: &AppState,
    acct: &Account,
    secrets: &crate::credentials::AccountSecrets,
    id: &str,
) -> (Result<Record>, Option<FailureClass>) {
    let store = match state.sending() {
        Ok(s) => s,
        Err(e) => return (Err(e), None),
    };
    let existing = match store.get(id) {
        Ok(Some(r)) => r,
        Ok(None) => return (Err(anyhow!("发送记录不存在")), None),
        Err(e) => return (Err(e), None),
    };
    let recipients = existing.recipients.clone();
    let failure_class = Arc::new(Mutex::new(None));
    let failure_slot = failure_class.clone();
    let result = send_records::execute(store, id, |raw| async move {
        smtp::send_raw_with_proxy(
            acct,
            &secrets.password,
            secrets.proxy_password(),
            &recipients,
            &raw,
        )
        .await
        .map_err(|e| {
            let (kind, err) = classify_smtp_error(&e);
            *failure_slot.lock().unwrap() = Some(kind);
            err
        })
    })
    .await;
    match &result {
        Ok(record) => {
            if let Some(app) = app {
                changed(app, record);
            }
            if record.status == Status::Accepted {
                let recipients = record
                    .recipients
                    .iter()
                    .map(|r| (String::new(), r.clone()))
                    .collect::<Vec<_>>();
                let _ = state.db().and_then(|db| db.record_sent(&recipients));
                state.send_records_wake.notify_one();
            }
        }
        Err(_) => {
            if let Some(app) = app {
                if let Ok(Some(record)) = store.get(id) {
                    changed(app, &record);
                }
            }
        }
    }
    let kind = *failure_class.lock().unwrap();
    (result, kind)
}

async fn submit(
    app: &AppHandle,
    state: &AppState,
    acct: &Account,
    secrets: &crate::credentials::AccountSecrets,
    id: &str,
) -> Result<Record> {
    submit_classified(Some(app), state, acct, secrets, id)
        .await
        .0
}

#[tauri::command]
pub(crate) async fn send_mail(
    app: AppHandle,
    state: State<'_, AppState>,
    draft: smtp::Draft,
    draft_refs: Option<Vec<drafts::DraftRef>>,
    send_id: Option<String>,
) -> CmdResult<Record> {
    let _sending = state.outbox_send.lock().await;
    let _account_access = state.account_gate(&draft.account_id).read_owned().await;
    let id = send_id
        .map(Ok)
        .unwrap_or_else(send_records::new_id)
        .map_err(err)?;
    let store = state.sending().map_err(err)?;
    // 重复 IPC 不再解析已释放的附件令牌，也不重新组装 Message-ID。
    if let Some(existing) = store.get(&id).map_err(err)? {
        if existing.account_id != draft.account_id {
            return Err("发送记录不属于此邮箱".into());
        }
        return Ok(existing);
    }
    let (acct, secrets) = state.account(&draft.account_id).map_err(err)?;
    let quote = quote_raw(&state, &draft).await?;
    let attachments = resolve_shared_attachments(&state, &draft.attachments)
        .await
        .map_err(err)?;
    let outgoing = attachments
        .into_iter()
        .map(smtp::SharedAttachment::into_outgoing)
        .collect();
    let (msg, message_id) = smtp::compose(
        &acct,
        &draft,
        quote.as_deref().map(Vec::as_slice),
        outgoing,
        smtp::Purpose::Send,
    )
    .map_err(err)?;
    let recipients = msg
        .envelope()
        .to()
        .iter()
        .map(ToString::to_string)
        .collect();
    let formatted = msg.formatted();
    drop(msg);
    store
        .prepare(
            NewRecord {
                id: id.clone(),
                account_id: acct.id.clone(),
                from: acct.email.clone(),
                subject: draft.subject,
                recipients,
                message_id,
                endpoint: endpoint(&acct),
                scheduled_id: None,
                previous_id: None,
            },
            &formatted,
        )
        .map_err(err)?;
    if let Some(refs) = draft_refs.filter(|r| !r.is_empty()) {
        store.attach_draft_refs(&id, refs).map_err(err)?;
    }
    let record = submit(&app, &state, &acct, &secrets, &id)
        .await
        .map_err(err)?;
    // 提交结果已持久化；草稿清理由后台 copy_worker 锁外幂等执行，不阻塞发信返回。
    drop(_account_access);
    drop(_sending);
    if record.status == Status::Accepted {
        let tokens = draft
            .attachments
            .iter()
            .filter_map(|a| match a {
                smtp::AttachmentRef::File { token } => Some(token.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        state.attachments.forget(&tokens);
    }
    Ok(record)
}

fn legacy_uncertain(item: &outbox::Item) -> bool {
    item.sending
        || item
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("可能已经发出"))
}

pub(crate) fn ensure_reschedulable(store: &send_records::Store, item: &outbox::Item) -> Result<()> {
    let key = scheduled_key(&item.account_id, item.id);
    let records = store.scheduled_records(&item.account_id, item.id, &key)?;
    let locked = records.iter().any(|r| {
        matches!(
            r.status,
            Status::Accepted | Status::Submitting | Status::Unknown
        )
    });
    if locked || (records.is_empty() && legacy_uncertain(item)) {
        bail!("这封邮件已有提交记录或结果未确认，不能通过改时间再次发送；请查看发送记录");
    }
    Ok(())
}

/// 兼容旧版发送中的定时任务，不能通过改时间或立即发送重新激活未知结果；仅瞬态/明确未投递记录保留定时重试能力。
pub(crate) fn recover_outbox(
    store: &send_records::Store,
    outbox: &outbox::Outbox,
    accounts: &[Account],
) -> Result<Vec<(String, u32)>> {
    let mut accepted = Vec::new();
    for item in outbox.list(None)? {
        let key = scheduled_key(&item.account_id, item.id);
        let mut records = store.scheduled_records(&item.account_id, item.id, &key)?;
        if records.is_empty() && legacy_uncertain(&item) {
            let Some(acct) = accounts.iter().find(|a| a.id == item.account_id) else {
                continue;
            };
            records.push(store.import_unknown(
                NewRecord {
                    id: key.clone(),
                    account_id: item.account_id.clone(),
                    from: acct.email.clone(),
                    subject: item.subject.clone(),
                    recipients: item.recipients.clone(),
                    message_id: item.message_id.clone(),
                    endpoint: endpoint(acct),
                    scheduled_id: Some(item.id),
                    previous_id: None,
                },
                &outbox.raw(&item.account_id, item.id)?,
                "旧版定时提交曾被中断，邮件可能已经发出；不会自动重发。".into(),
            )?);
        }
        if records.iter().any(|r| r.status == Status::Accepted) {
            let _ = outbox.remove(&item.account_id, item.id);
            accepted.push((item.account_id, item.id));
        } else if records
            .iter()
            .any(|r| matches!(r.status, Status::Unknown | Status::Submitting))
        {
            outbox.modify(&item.account_id, item.id, |i| {
                i.sending = false;
                i.attempts = outbox::MAX_ATTEMPTS;
                i.last_error =
                    Some("提交已有待确认持久记录，请在发送记录中确认；已停止自动重试".into());
            })?;
        }
    }
    Ok(accepted)
}

pub(crate) async fn send_scheduled(
    app: &AppHandle,
    account_id: &str,
    id: u32,
    force: bool,
) -> Result<()> {
    let state = app.state::<AppState>();
    let _sending = state.outbox_send.lock().await;
    let _account_access = state.account_gate(account_id).read_owned().await;
    let Ok(item) = state.outbox.get(account_id, id) else {
        return Ok(());
    };
    if !force && !item.due(now_ms()) {
        return Ok(());
    }
    let store = state.sending()?;
    let base_key = scheduled_key(account_id, id);
    let existing = store.scheduled_records(account_id, id, &base_key)?;
    if existing.iter().any(|r| r.status == Status::Accepted) {
        let _ = state.outbox.remove(account_id, id);
        state.mark_outbox_sent(account_id.into(), id);
        outbox_changed(app, account_id, id, "sent", &item.subject);
        return Ok(());
    }
    if existing
        .iter()
        .any(|r| matches!(r.status, Status::Unknown | Status::Submitting))
        || (existing.is_empty() && legacy_uncertain(&item))
    {
        bail!("这封邮件上次发送结果未确认，请检查已发送或发送记录");
    }
    let (acct, secrets) = match state.account(account_id) {
        Ok(v) => v,
        Err(e) => {
            let detail = format!("{e:#}");
            state.outbox.modify(account_id, id, |i| {
                i.sending = false;
                i.attempts = outbox::MAX_ATTEMPTS;
                i.last_error = Some(format!("{detail}；请检查账号状态后再试"));
            })?;
            outbox_changed(app, account_id, id, "failed", &detail);
            return Err(e);
        }
    };
    let attempt_no = (existing.len() as u32).max(item.tries).saturating_add(1);
    let key = scheduled_attempt_key(account_id, id, attempt_no);
    let raw = smtp::with_date(&state.outbox.raw(account_id, id)?, &chrono::Local::now());
    store.prepare(
        NewRecord {
            id: key.clone(),
            account_id: account_id.into(),
            from: acct.email.clone(),
            subject: item.subject.clone(),
            recipients: item.recipients.clone(),
            message_id: item.message_id.clone(),
            endpoint: endpoint(&acct),
            scheduled_id: Some(id),
            previous_id: None,
        },
        &raw,
    )?;
    state.outbox.modify(account_id, id, |i| i.sending = true)?;
    let (result, failure_class) = submit_classified(Some(app), &state, &acct, &secrets, &key).await;
    match result {
        Ok(record) if record.status == Status::Accepted => {
            // 发送记录已持久确认，再删除待发入口；删除失败也绝不会再走 SMTP。
            if let Err(e) = state.outbox.remove(account_id, id) {
                eprintln!("已发送，但清理定时入口失败：{e:#}");
            }
            state.mark_outbox_sent(account_id.into(), id);
            outbox_changed(app, account_id, id, "sent", &item.subject);
            Ok(())
        }
        other => {
            let status_after = other.as_ref().ok().map(|r| r.status);
            let detail = match other {
                Ok(r) => r
                    .error
                    .unwrap_or_else(|| "发送结果需要确认，请查看发送记录".into()),
                Err(e) => format!("{e:#}"),
            };
            let now = now_ms();
            match (status_after, failure_class) {
                (Some(Status::Rejected), Some(FailureClass::Transient)) => {
                    state.outbox.modify(account_id, id, |i| {
                        i.failed_transient_with_wake_grace(&detail, now);
                    })?;
                    state.outbox_wake.notify_one();
                }
                (Some(Status::Rejected), _) => {
                    state.outbox.modify(account_id, id, |i| {
                        i.sending = false;
                        i.tries = i.tries.saturating_add(1);
                        i.attempts = outbox::MAX_ATTEMPTS;
                        i.last_error = Some(format!("{detail}；已停止自动重试"));
                    })?;
                }
                _ => {
                    state.outbox.modify(account_id, id, |i| {
                        i.sending = false;
                        i.attempts = outbox::MAX_ATTEMPTS;
                        i.last_error = Some(format!(
                            "{detail}；结果待确认，已停止自动重试，请查看发送记录"
                        ));
                    })?;
                }
            }
            outbox_changed(app, account_id, id, "failed", &detail);
            bail!("{detail}")
        }
    }
}

fn is_permanent_draft_cleanup_skip(
    state: &AppState,
    draft: &drafts::DraftRef,
    err: &anyhow::Error,
) -> bool {
    let Ok(acct) = state.configured_account(&draft.account_id) else {
        return true;
    };
    if acct.receive_epoch != draft.receive_epoch
        || acct.receive_protocol == config::ReceiveProtocol::Pop3
    {
        return true;
    }
    let msg = format!("{err:#}");
    msg.contains("只能删除草稿箱里的草稿") || msg.contains("属于更改前的收信服务器")
}

/// 仅补存服务器已确认接受的记录，并幂等清理关联远程/本地旧草稿。按账户独立互斥避免慢账号阻塞全局。
async fn copy_one(app: &AppHandle, id: &str) -> Result<Record> {
    let state = app.state::<AppState>();
    let _ = &state.send_copy;
    let store = state.sending()?;
    let initial = store.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
    if initial.status != Status::Accepted {
        bail!("发送结果尚未确认，不能自动补存为已发送");
    }
    let account_lock = account_copy_lock(&initial.account_id);
    let _copy = account_lock.lock().await;
    let mut record = store.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
    if record.status != Status::Accepted {
        bail!("发送结果尚未确认，不能自动补存为已发送");
    }
    let before_version = record.version;

    // 1. 延迟幂等清理发送关联的草稿（缓冲入队时不提前删远程草稿，仅在 Accepted 后执行）。
    let mut draft_clean_failed = false;
    if !record.drafts_cleaned {
        if record.draft_refs.is_empty() {
            record = store.mark_drafts_cleaned(id)?;
        } else {
            let mut all_done = true;
            for draft in &record.draft_refs {
                if let Err(e) = remove_draft(&state, draft).await {
                    if !is_permanent_draft_cleanup_skip(&state, draft, &e) {
                        eprintln!("已发送邮件关联草稿清理暂未完成，将自动重试：{e:#}");
                        all_done = false;
                    }
                }
            }
            if all_done {
                record = store.mark_drafts_cleaned(id)?;
            } else {
                draft_clean_failed = true;
            }
        }
    }

    // 2. 补存已发送副本：区分永久无需补存（NotApplicable）与临时故障指数退避（Failed）。
    if !matches!(
        record.copy_status,
        CopyStatus::Saved | CopyStatus::NotApplicable
    ) {
        let _account_access = state.account_gate(&record.account_id).read_owned().await;
        let acct_opt = state.store.lock().unwrap().get(&record.account_id).cloned();
        match acct_opt {
            None => {
                record = store
                    .copy_not_applicable(id, Some("原邮箱已移除；本地原文仍保留，可导出".into()))?;
            }
            Some(acct)
                if endpoint(&acct) != record.endpoint.to_lowercase()
                    && !endpoint(&acct).eq_ignore_ascii_case(&record.endpoint) =>
            {
                record = store.copy_not_applicable(
                    id,
                    Some("收信服务器或身份已改变，旧邮件副本未写入新服务器；本地原文仍保留".into()),
                )?;
            }
            Some(acct) if acct.receive_protocol == config::ReceiveProtocol::Pop3 => {
                record = store.copy_not_applicable(id, None)?;
            }
            Some(_) => {
                // 本地原文读取失败也要记入副本退避，避免每 200 毫秒重读损坏的大文件。
                let res = match store.raw(id) {
                    Ok(raw) => {
                        save_to_sent(&state, &record.account_id, &record.message_id, raw).await
                    }
                    Err(error) => Err(error),
                };
                record = store.copy_result_at(id, res.map_err(|e| format!("{e:#}")), now_ms())?;
            }
        }
    } else if draft_clean_failed {
        let at = now_ms();
        record = store.update(id, |r| {
            r.copy_attempts = r.copy_attempts.saturating_add(1);
            r.next_copy_at = at + send_records::copy_backoff_ms(r.copy_attempts);
            Ok(())
        })?;
    }

    if record.version != before_version {
        changed(app, &record);
    }
    Ok(record)
}

pub(crate) async fn copy_worker(app: AppHandle) {
    loop {
        let state = app.state::<AppState>();
        let mut next_sleep = None;
        if let Ok(store) = state.sending() {
            match store.due_copies(now_ms()) {
                Ok(records) => {
                    let mut by_account: HashMap<String, Vec<Record>> = HashMap::new();
                    for record in records {
                        if let Some(id) = record.scheduled_id {
                            let _ = state.outbox.remove(&record.account_id, id);
                        }
                        by_account
                            .entry(record.account_id.clone())
                            .or_default()
                            .push(record);
                    }
                    let tasks = by_account.into_values().map(|acct_records| {
                        let app = app.clone();
                        async move {
                            for record in acct_records {
                                if let Err(e) = copy_one(&app, &record.id).await {
                                    eprintln!("已发送副本恢复失败：{e:#}");
                                }
                            }
                        }
                    });
                    futures::future::join_all(tasks).await;
                }
                Err(e) => eprintln!("读取待补存记录失败：{e:#}"),
            }
            next_sleep = store.next_copy_wake_duration(now_ms()).ok().flatten();
        }
        match next_sleep {
            Some(wait) => {
                let bounded = wait
                    .max(Duration::from_millis(200))
                    .min(Duration::from_secs(60));
                tokio::select! {
                    _ = tokio::time::sleep(bounded) => {}
                    _ = state.send_records_wake.notified() => {}
                }
            }
            None => {
                state.send_records_wake.notified().await;
            }
        }
    }
}

#[tauri::command]
pub(crate) fn list_send_records(
    state: State<'_, AppState>,
    account_id: Option<String>,
    offset: Option<usize>,
) -> CmdResult<Vec<Record>> {
    state
        .sending()
        .map_err(err)?
        .list_page(account_id.as_deref(), offset.unwrap_or(0), 100)
        .map_err(err)
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReadRecord {
    record: Record,
    text: String,
    raw: String,
    truncated: bool,
}
#[tauri::command]
pub(crate) async fn read_send_record(app: AppHandle, send_id: String) -> CmdResult<ReadRecord> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let store = state.sending().map_err(err)?;
        let record = store.get(&send_id).map_err(err)?.ok_or("发送记录不存在")?;
        let raw = store.raw(&send_id).map_err(err)?;
        let fixed = crate::mime::fix_headers(&raw);
        let text = crate::mime::parse(&fixed)
            .ok()
            .and_then(|m| m.body_text(0).map(|s| s.into_owned()))
            .unwrap_or_default();
        // 预览有界，完整字节始终可导出。
        let decoded = String::from_utf8_lossy(&raw);
        let truncated = decoded.chars().take(200_001).count() > 200_000
            || text.chars().take(200_001).count() > 200_000;
        Ok(ReadRecord {
            record,
            text: text.chars().take(200_000).collect(),
            raw: decoded.chars().take(200_000).collect(),
            truncated,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub(crate) async fn export_send_record(
    app: AppHandle,
    state: State<'_, AppState>,
    send_id: String,
) -> CmdResult<String> {
    let raw = state.sending().map_err(err)?.raw(&send_id).map_err(err)?;
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .ok_or("找不到下载文件夹")?;
    let path = export::save_eml(&dir, &raw, 0).map_err(err)?;
    let _ = app.opener().reveal_item_in_dir(&path);
    Ok(path.display().to_string())
}
#[tauri::command]
pub(crate) async fn retry_send_copy(app: AppHandle, send_id: String) -> CmdResult<Record> {
    copy_one(&app, &send_id).await.map_err(err)
}
#[tauri::command]
pub(crate) async fn resend_record(
    app: AppHandle,
    state: State<'_, AppState>,
    send_id: String,
    confirmed: bool,
) -> CmdResult<Record> {
    if !confirmed {
        return Err("重新发送需要明确确认；原邮件可能已经发出".into());
    }
    let _sending = state.outbox_send.lock().await;
    let store = state.sending().map_err(err)?;
    let previous = store.get(&send_id).map_err(err)?.ok_or("发送记录不存在")?;
    let _account_access = state.account_gate(&previous.account_id).read_owned().await;
    if !matches!(
        previous.status,
        Status::Prepared | Status::Rejected | Status::Unknown
    ) {
        return Err("已发送或正在发送的记录不能重复发送".into());
    }
    // 重复点击同一原记录只能产生一个新提交（直接命中 previous_id 唯一索引，避免全表扫描）。
    if let Some(existing) = store.find_by_previous_id(&send_id).map_err(err)? {
        return Ok(existing);
    }
    let (acct, secrets) = state.account(&previous.account_id).map_err(err)?;
    if acct.email != previous.from {
        return Err("发件身份已改变，请导出后重新编辑".into());
    }
    let id = send_records::new_id().map_err(err)?;
    let message_id = format!("<{id}@mailbeacon.local>");
    let raw = smtp::with_message_id(
        &smtp::with_date(&store.raw(&send_id).map_err(err)?, &chrono::Local::now()),
        &message_id,
    );
    store
        .prepare_resend(
            &send_id,
            NewRecord {
                id: id.clone(),
                account_id: acct.id.clone(),
                from: acct.email.clone(),
                subject: previous.subject,
                recipients: previous.recipients,
                message_id,
                endpoint: endpoint(&acct),
                scheduled_id: None,
                previous_id: Some(send_id.clone()),
            },
            &raw,
            &smtp_fingerprint(&acct),
            acct.receive_epoch,
        )
        .map_err(err)?;
    let record = submit(&app, &state, &acct, &secrets, &id)
        .await
        .map_err(err)?;
    if let Some(scheduled_id) = record.scheduled_id {
        if record.status == Status::Accepted {
            let _ = state.outbox.remove(&record.account_id, scheduled_id);
            state.mark_outbox_sent(record.account_id.clone(), scheduled_id);
            outbox_changed(
                &app,
                &record.account_id,
                scheduled_id,
                "sent",
                &record.subject,
            );
        } else if record.status == Status::Unknown {
            let detail = "手动重发结果待确认，已停止定时重试，请查看发送记录";
            if state
                .outbox
                .modify(&record.account_id, scheduled_id, |item| {
                    item.sending = false;
                    item.attempts = outbox::MAX_ATTEMPTS;
                    item.last_error = Some(detail.into());
                })
                .is_ok()
            {
                outbox_changed(&app, &record.account_id, scheduled_id, "failed", detail);
            }
        }
    }
    Ok(record)
}

// Durable short sending buffer and local reminders.
use crate::send_records::{buffer, reminders};

fn smtp_fingerprint(acct: &Account) -> String {
    format!(
        "{}|{}|{}",
        acct.email.to_ascii_lowercase(),
        acct.smtp_host.to_ascii_lowercase(),
        acct.smtp_port
    )
}
/// A logical request hash is checked before touching released attachment tokens.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn enqueue_send(
    app: AppHandle,
    state: State<'_, AppState>,
    draft: serde_json::Value,
    draft_refs: Option<Vec<drafts::DraftRef>>,
    request_id: String,
    compose_session_id: String,
    compose_revision: u64,
    undo_seconds: Option<u64>,
    followup_seconds: Option<u64>,
) -> CmdResult<Record> {
    let seconds = undo_seconds.unwrap_or(10);
    if ![0, 5, 10, 20, 30].contains(&seconds) {
        return Err("缓冲时间须为关闭、5、10、20或30秒".into());
    }
    let payload=serde_json::to_vec(&serde_json::json!({"draft":draft,"session":compose_session_id,"revision":compose_revision,"undo":seconds,"followup":followup_seconds})).map_err(|e|e.to_string())?;
    let payload_hash = ring::digest::digest(&ring::digest::SHA256, &payload)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let draft: smtp::Draft = serde_json::from_value(draft).map_err(|e| e.to_string())?;
    let _publish = state.compose_publish_gate.lock().await;
    if state
        .outbox
        .owns_compose_session(&compose_session_id)
        .map_err(err)?
    {
        return Err("此会话已定时发送，请先检查定时发送列表".into());
    }
    let _gate = state.account_gate(&draft.account_id).read_owned().await;
    let store = state.sending().map_err(err)?;
    if let Some(record) = store
        .buffered_request(&draft.account_id, &request_id, &payload_hash)
        .map_err(err)?
    {
        return Ok(record);
    }
    let (acct, _) = state.account(&draft.account_id).map_err(err)?;
    if followup_seconds.is_some() && acct.receive_protocol != config::ReceiveProtocol::Imap {
        return Err("POP3暂不支持可靠的未回复跟进".into());
    }
    let quote = quote_raw(&state, &draft).await?;
    let attachments = resolve_shared_attachments(&state, &draft.attachments)
        .await
        .map_err(err)?;
    let composed = smtp::compose_send_and_draft_shared(
        &acct,
        &draft,
        quote.as_deref().map(Vec::as_slice),
        attachments,
    )
    .map_err(err)?;
    let identity = format!("{}\0{}", acct.id, request_id);
    let id = format!(
        "buffer-{}",
        ring::digest::digest(&ring::digest::SHA256, identity.as_bytes())
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let record = store
        .enqueue_buffer_with_drafts(
            NewRecord {
                id,
                account_id: acct.id.clone(),
                from: acct.email.clone(),
                subject: draft.subject.clone(),
                recipients: composed.recipients.clone(),
                message_id: composed.message_id.clone(),
                endpoint: endpoint(&acct),
                scheduled_id: None,
                previous_id: None,
            },
            &composed.send_raw,
            composed.draft_raw(),
            buffer::BufferInput {
                request_id,
                payload_hash,
                compose_session_id,
                compose_revision,
                deadline: now_ms() + seconds as i64 * 1000,
                sender_fingerprint: smtp_fingerprint(&acct),
                receive_epoch: acct.receive_epoch,
                followup_seconds,
                request_receipt: draft.request_receipt,
            },
            draft_refs.unwrap_or_default(),
        )
        .map_err(err)?;
    let tokens = draft
        .attachments
        .iter()
        .filter_map(|a| match a {
            smtp::AttachmentRef::File { token } => Some(token.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    state.attachments.forget(&tokens);
    // 缓冲期间不提前删除服务器草稿；待 SMTP 确认接受后由 copy_worker 持久幂等清理。
    drop(_gate);
    changed(&app, &record);
    state.send_buffer_wake.notify_one();
    Ok(record)
}
#[tauri::command]
pub(crate) fn cancel_buffered_send(
    app: AppHandle,
    state: State<'_, AppState>,
    send_id: String,
) -> CmdResult<Record> {
    let record = state
        .sending()
        .map_err(err)?
        .cancel_buffered(&send_id)
        .map_err(err)?;
    changed(&app, &record);
    state.send_buffer_wake.notify_one();
    Ok(record)
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoredSend {
    record: Record,
    message: imap::MessageView,
    attachments: Vec<drafts::PickedFile>,
    draft_ref: drafts::DraftRef,
    request_receipt: bool,
    followup_seconds: Option<u64>,
}
fn load_restorable_draft_bytes(store: &send_records::Store, id: &str) -> Result<Vec<u8>> {
    if store.buffer_metadata(id)?.is_some() {
        return store.buffer_draft(id);
    }
    store.raw(id)
}

fn parse_header_only_view(raw: &[u8], created_at: i64) -> Result<imap::MessageView> {
    let head_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map_or(raw.len(), |p| p + 4);
    imap::parse_message(&raw[..head_end], created_at)
}

async fn restore_local_buffer(
    app: Option<&AppHandle>,
    state: &AppState,
    id: &str,
) -> Result<(Record, drafts::DraftRef, Vec<u8>)> {
    let store = state.sending()?;
    let mut record = store.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
    if record.status == Status::Paused {
        record = store.cancel_buffered(id)?;
        if let Some(app) = app {
            changed(app, &record);
        }
    }
    if !matches!(record.status, Status::Cancelled | Status::Rejected) {
        bail!("请先撤销发送或确认未发送后，再恢复草稿");
    }
    let _gate = state.account_gate(&record.account_id).read_owned().await;
    let account = state.configured_account(&record.account_id)?;
    let raw = load_restorable_draft_bytes(store, id)?;
    let uid = state
        .local_drafts
        .restore_once(&record.account_id, id, &raw)?;
    let _ = store.clear_restore_requested(id);
    let header_view = parse_header_only_view(&raw, record.created_at)?;
    let draft_ref = drafts::DraftRef {
        account_id: record.account_id.clone(),
        receive_epoch: account.receive_epoch,
        folder: drafts::LOCAL_DRAFTS.into(),
        uid: Some(uid),
        uid_validity: None,
        message_id: header_view.message_id.unwrap_or_default(),
        superseded: vec![],
    };
    Ok((record, draft_ref, raw))
}

#[tauri::command]
pub(crate) async fn restore_buffered_send(
    app: AppHandle,
    state: State<'_, AppState>,
    send_id: String,
    include_attachments: Option<bool>,
) -> CmdResult<RestoredSend> {
    let (record, draft_ref, raw) = restore_local_buffer(Some(&app), &state, &send_id)
        .await
        .map_err(err)?;
    let store = state.sending().map_err(err)?;
    let meta = store.buffer_metadata(&send_id).map_err(err)?;
    let (message, attachments) = if include_attachments.unwrap_or(true) {
        let message = imap::parse_message(&raw, record.created_at).map_err(err)?;
        let mut attachments = Vec::with_capacity(message.attachments.len());
        for attachment in &message.attachments {
            let part = imap::attachment_part(&raw, attachment.index).map_err(err)?;
            attachments.push(state.attachments.register_bytes(
                part.name,
                part.content_type,
                part.data,
            ));
        }
        (message, attachments)
    } else {
        // 轻量恢复（includeAttachments = false）：仅解析轻量头部（<4KB），免除数十 MB 附件二次磁盘读取与三重 Base64 解码。
        let message = parse_header_only_view(&raw, record.created_at).map_err(err)?;
        (message, Vec::new())
    };
    let request_receipt = meta
        .as_ref()
        .map(|m| m.input.request_receipt)
        .unwrap_or_else(|| message.receipt_to.is_some());
    let followup_seconds = meta.and_then(|m| m.input.followup_seconds);
    Ok(RestoredSend {
        record,
        message,
        attachments,
        draft_ref,
        request_receipt,
        followup_seconds,
    })
}

async fn submit_buffer_with_app(
    app: Option<&AppHandle>,
    state: &AppState,
    id: &str,
    force: bool,
    version: Option<u64>,
) -> Result<Record> {
    let store = state.sending()?;
    let before = store.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"))?;
    let _gate = state.account_gate(&before.account_id).read_owned().await;
    let (acct, secrets) = match state.account(&before.account_id) {
        Ok(v) => v,
        Err(e) => {
            if before.status == Status::Buffered {
                let paused = store.update(id, |r| {
                    if r.status == Status::Buffered {
                        r.status = Status::Paused;
                        r.error = Some(format!("发送已暂停：{e:#}"));
                    }
                    Ok(())
                })?;
                if let Some(app) = app {
                    changed(app, &paused);
                }
            }
            return Err(e);
        }
    };
    let Some(claim) = store
        .claim_buffered(id, now_ms(), force, &smtp_fingerprint(&acct), version)
        .map_err(|e| {
            if let Some(app) = app {
                if let Ok(Some(record)) = store.get(id) {
                    changed(app, &record);
                }
            }
            e
        })?
    else {
        return store.get(id)?.ok_or_else(|| anyhow!("发送记录不存在"));
    };
    if let Some(app) = app {
        changed(app, &claim.record);
    }
    let recipients = claim.record.recipients.clone();
    let result = buffer::execute_claimed(store, claim, now_ms, |raw| async move {
        smtp::send_raw_with_proxy(
            &acct,
            &secrets.password,
            secrets.proxy_password(),
            &recipients,
            &raw,
        )
        .await
        .map_err(|e| classify_smtp_error(&e).1)
    })
    .await;
    if let Ok(Some(record)) = store.get(id) {
        if let Some(app) = app {
            changed(app, &record);
        }
        if record.status == Status::Accepted {
            let recipients = record
                .recipients
                .iter()
                .map(|r| (String::new(), r.clone()))
                .collect::<Vec<_>>();
            let _ = state.db().and_then(|db| db.record_sent(&recipients));
            state.send_records_wake.notify_one();
        }
    }
    result
}

async fn submit_buffer(
    app: &AppHandle,
    id: &str,
    force: bool,
    version: Option<u64>,
) -> Result<Record> {
    let state = app.state::<AppState>();
    submit_buffer_with_app(Some(app), &state, id, force, version).await
}

/// 应用退出前的优雅排空：冲刷已到期（含 0 秒缓冲）的待发任务，并等待正在进行的 SMTP 提交收尾以避免截断成 Unknown。
pub(crate) async fn flush_due_sends_for_exit(state: &AppState, timeout: Duration) {
    let _ = tokio::time::timeout(timeout, async {
        if let Ok(store) = state.sending() {
            if let Ok(pending) = store.pending_buffers() {
                let now = now_ms();
                for record in pending {
                    if record.deadline.unwrap_or(i64::MAX) <= now {
                        let _ = submit_buffer_with_app(None, state, &record.id, false, None).await;
                    }
                }
            }
            loop {
                let in_flight = store
                    .active_sends()
                    .map(|rows| rows.iter().any(|r| r.status == Status::Submitting))
                    .unwrap_or(false)
                    || state
                        .outbox
                        .list(None)
                        .map(|items| items.iter().any(|i| i.sending))
                        .unwrap_or(false);
                if !in_flight {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    })
    .await;
}

fn valid_search_message_id(message_id: &str) -> bool {
    message_id.len() > 2
        && message_id.starts_with('<')
        && message_id.ends_with('>')
        && !message_id
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\')
}

/// 在 IMAP 已发送文件夹按 Message-ID 核对 `Status::Unknown` 记录；确已存在则原子晋升为 `Accepted + Saved`。
pub(crate) async fn verify_unknown_send_record(
    state: &AppState,
    send_id: &str,
) -> std::result::Result<Record, String> {
    let store = state.sending().map_err(err)?;
    let record = store
        .get(send_id)
        .map_err(err)?
        .ok_or_else(|| "发送记录不存在".to_string())?;
    if record.status == Status::Accepted {
        return Ok(record);
    }
    if record.status != Status::Unknown {
        return Err("仅待确认状态的发送记录支持服务端核对".into());
    }
    if !valid_search_message_id(&record.message_id) {
        return Err("发送记录缺少有效 Message-ID，请前往已发送文件夹人工核对".into());
    }
    let _gate = state.account_gate(&record.account_id).read_owned().await;
    let acct = state.configured_account(&record.account_id).map_err(err)?;
    if endpoint(&acct) != record.endpoint.to_lowercase()
        && !endpoint(&acct).eq_ignore_ascii_case(&record.endpoint)
    {
        return Err("收信服务器或身份已变更，无法在当前服务器自动核对旧发送记录".into());
    }
    if acct.receive_protocol != config::ReceiveProtocol::Imap {
        return Err("POP3 协议没有已发送文件夹，请登录网页版邮箱核对".into());
    }
    let sent_folder = state
        .folder_by_role(&record.account_id, "sent")
        .await
        .map_err(err)?
        .ok_or_else(|| "此邮箱没有已发送文件夹，请登录网页版邮箱核对".to_string())?;
    let mid = record.message_id.clone();
    let found = state
        .with_cmd(&record.account_id, |c, _| {
            Box::pin(async move {
                c.select(&sent_folder).await?;
                let responses = tokio::time::timeout(
                    imap::OP_TIMEOUT,
                    download_protocol::checked_command(
                        &mut c.s,
                        &format!(
                            "UID SEARCH HEADER Message-ID {}",
                            download_protocol::quoted_mailbox(&mid)?
                        ),
                    ),
                )
                .await
                .context("查询已发送邮件超时")??;
                let mut reported = false;
                let mut hit = false;
                for resp in responses {
                    if let download_protocol::ArchiveData::Uids(uids) = resp {
                        reported = true;
                        hit |= !uids.is_empty();
                    }
                }
                if !reported {
                    bail!("服务器未返回查询结果");
                }
                Ok(hit)
            })
        })
        .await
        .map_err(err)?;
    if !found {
        return Ok(record);
    }
    let updated = store
        .confirm_unknown_as_accepted(send_id, now_ms())
        .map_err(err)?;
    let recipients = updated
        .recipients
        .iter()
        .map(|r| (String::new(), r.clone()))
        .collect::<Vec<_>>();
    let _ = state.db().and_then(|db| db.record_sent(&recipients));
    if let Some(scheduled_id) = updated.scheduled_id {
        let _ = state.outbox.remove(&updated.account_id, scheduled_id);
        state.mark_outbox_sent(updated.account_id.clone(), scheduled_id);
    }
    state.send_records_wake.notify_one();
    Ok(updated)
}

#[tauri::command]
pub(crate) async fn verify_unknown_send(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Option<String>,
    send_id: Option<String>,
) -> CmdResult<Record> {
    let target = id
        .or(send_id)
        .ok_or_else(|| "缺少发送记录标识".to_string())?;
    let record = verify_unknown_send_record(&state, &target).await?;
    if record.status == Status::Accepted {
        changed(&app, &record);
        if let Some(scheduled_id) = record.scheduled_id {
            outbox_changed(
                &app,
                &record.account_id,
                scheduled_id,
                "sent",
                &record.subject,
            );
        }
    }
    Ok(record)
}

#[tauri::command]
pub(crate) async fn send_buffered_now(
    app: AppHandle,
    send_id: String,
    expected_version: u64,
) -> CmdResult<Record> {
    submit_buffer(&app, &send_id, true, Some(expected_version))
        .await
        .map_err(err)
}
/// Deadline-driven worker. SMTP runs independently so one slow message cannot block cancellation.
pub(crate) async fn buffer_worker(app: AppHandle) {
    loop {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let store = state.send_records.as_ref().ok().cloned();
        let mut next_delay: Option<Duration> = None;
        let bump_retry = |next: &mut Option<Duration>| {
            let retry = Duration::from_secs(30);
            *next = Some(next.map_or(retry, |old| old.min(retry)));
        };
        if let Some(store) = store {
            let fetched = tokio::task::spawn_blocking(move || {
                let reconcile = store.reconcile_buffer_candidates();
                let pending = store.pending_buffers();
                (store, reconcile, pending)
            })
            .await;
            match fetched {
                Ok((store, reconcile, pending)) => {
                    match reconcile {
                        Ok(records) => {
                            for mut record in records {
                                if matches!(record.status, Status::Buffered | Status::Paused)
                                    && state.configured_account(&record.account_id).is_err()
                                {
                                    let s = store.clone();
                                    let id = record.id.clone();
                                    match tokio::task::spawn_blocking(move || {
                                        s.cancel_buffered(&id)
                                    })
                                    .await
                                    {
                                        Ok(Ok(cancelled)) => {
                                            changed(&app, &cancelled);
                                            record = cancelled;
                                        }
                                        Ok(Err(e)) => {
                                            eprintln!("取消已移除账号的缓冲发送失败：{e:#}");
                                            bump_retry(&mut next_delay);
                                        }
                                        Err(e) => {
                                            eprintln!("取消已移除账号的缓冲发送任务中断：{e}");
                                            bump_retry(&mut next_delay);
                                        }
                                    }
                                }
                                if record.status == Status::Cancelled {
                                    if state.configured_account(&record.account_id).is_err() {
                                        let s = store.clone();
                                        let id = record.id.clone();
                                        match tokio::task::spawn_blocking(move || {
                                            s.clear_restore_requested(&id)
                                        })
                                        .await
                                        {
                                            Ok(Ok(_)) => {}
                                            Ok(Err(e)) => {
                                                eprintln!(
                                                    "清理已移除账号的草稿恢复标记失败：{e:#}"
                                                );
                                                bump_retry(&mut next_delay);
                                            }
                                            Err(e) => {
                                                eprintln!("清理草稿恢复标记任务中断：{e}");
                                                bump_retry(&mut next_delay);
                                            }
                                        }
                                    } else if restore_local_buffer(Some(&app), &state, &record.id)
                                        .await
                                        .is_err()
                                    {
                                        bump_retry(&mut next_delay);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("读取待对账缓冲队列失败：{e:#}");
                            bump_retry(&mut next_delay);
                        }
                    }
                    match pending {
                        Ok(records) => {
                            for record in records {
                                if state.configured_account(&record.account_id).is_err() {
                                    continue;
                                }
                                let wait =
                                    record.deadline.unwrap_or(i64::MAX).saturating_sub(now_ms());
                                if wait <= 0 {
                                    let app = app.clone();
                                    tauri::async_runtime::spawn(async move {
                                        if let Err(e) =
                                            submit_buffer(&app, &record.id, false, None).await
                                        {
                                            eprintln!("缓冲发送未完成：{e:#}");
                                        }
                                    });
                                    let d = Duration::from_millis(100);
                                    next_delay = Some(next_delay.map_or(d, |old| old.min(d)));
                                } else {
                                    let d = Duration::from_millis(wait as u64)
                                        .min(Duration::from_secs(30));
                                    next_delay = Some(next_delay.map_or(d, |old| old.min(d)));
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("读取待发送队列失败：{e:#}");
                            bump_retry(&mut next_delay);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("读取待发送任务中断：{e}");
                    bump_retry(&mut next_delay);
                }
            }
        }
        match next_delay {
            Some(delay) => {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = state.send_buffer_wake.notified() => {}
                }
            }
            None => {
                state.send_buffer_wake.notified().await;
            }
        }
    }
}
#[tauri::command]
pub(crate) fn list_mail_reminders(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> CmdResult<Vec<reminders::Reminder>> {
    state
        .sending()
        .map_err(err)?
        .list_reminders(account_id.as_deref())
        .map_err(err)
}
#[tauri::command]
pub(crate) async fn set_mail_snooze(
    app: AppHandle,
    state: State<'_, AppState>,
    source: mail_ref::MessageRef,
    due_at: i64,
    id: Option<String>,
    expected_version: Option<u64>,
    anchors: Option<Vec<String>>,
) -> CmdResult<reminders::Reminder> {
    let _gate = state.account_gate(&source.account_id).read_owned().await;
    let account = state.configured_account(&source.account_id).map_err(err)?;
    source
        .validate_current(account.receive_epoch, source.uid_validity)
        .map_err(err)?;
    if account.receive_protocol != config::ReceiveProtocol::Imap || source.folder.starts_with("__")
    {
        return Err("此邮件不支持持久稍后处理".into());
    }
    if let Ok(folders) = state
        .search_index()
        .and_then(|s| s.saved_folders(&account.id, account.receive_epoch))
    {
        if folders.iter().any(|f| {
            f.path == source.folder
                && matches!(f.role.as_str(), "sent" | "drafts" | "junk" | "trash")
        }) {
            return Err("此文件夹不支持稍后处理".into());
        }
    }
    let summary = state
        .search_index()
        .map_err(err)?
        .snapshot_summary(&source)
        .map_err(err)?;
    // Caller hints cannot bind a snooze to an unrelated thread. Use the exact persisted source.
    let _ = anchors;
    let anchors = if summary.message_id.trim().is_empty() {
        vec![]
    } else {
        vec![summary.message_id]
    };
    let r = state
        .sending()
        .map_err(err)?
        .set_snooze(
            source,
            due_at,
            id.as_deref(),
            expected_version,
            now_ms(),
            anchors,
        )
        .map_err(err)?;
    let _ = app.emit("mail-reminder-changed", &r);
    state.mail_reminders_wake.notify_one();
    Ok(r)
}
#[tauri::command]
pub(crate) fn update_mail_reminder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    expected_version: u64,
    action: String,
    due_at: Option<i64>,
) -> CmdResult<reminders::Reminder> {
    let r = state
        .sending()
        .map_err(err)?
        .change_reminder(&id, expected_version, &action, due_at, now_ms())
        .map_err(err)?;
    let _ = app.emit("mail-reminder-changed", &r);
    state.mail_reminders_wake.notify_one();
    Ok(r)
}

async fn check_reminder_account(app: &AppHandle, account_id: &str) -> Result<()> {
    use std::sync::atomic::Ordering;
    let state = app.state::<AppState>();
    let flag = Arc::new(AtomicBool::new(false));
    {
        let mut scans = state.mail_reminder_scans.lock().unwrap();
        if scans.contains_key(account_id) {
            return Ok(());
        }
        scans.insert(account_id.into(), flag.clone());
    }
    let result = async {
        let store = state.sending()?;
        let tasks = store
            .list_reminders(Some(account_id))?
            .into_iter()
            .filter(|r| r.active())
            .collect::<Vec<_>>();
        if tasks.is_empty() {
            return Ok(());
        }
        let (account, secrets) = state.account(account_id)?;
        if account.receive_protocol != config::ReceiveProtocol::Imap {
            bail!("POP3暂不支持持久回复核对");
        }
        let own = state
            .store
            .lock()
            .unwrap()
            .accounts
            .iter()
            .map(|a| a.email.to_ascii_lowercase())
            .collect::<Vec<_>>();
        let started = now_ms();
        let _ = app.emit("mail-reminder-scan", serde_json::json!({"accountId":account_id,"state":"checking","processedHeaders":0}));
        // 使用独立连接并纳入 long_tasks + connections 预算，避免长时全目录扫描锁死 with_bg 快速通道或在取消时误毁健康复用连接。
        let budget = state.lanes.bg_budget(account_id);
        let _long_permit = budget.long_tasks.acquire().await?;
        let _conn_permit = budget.connections.acquire().await?;
        let mut processed = 0u64;
        let mut session =
            imap::login_with_proxy(&account, &secrets.password, secrets.proxy_password()).await?;
        let round = reminders::scan_reply_round(
            &mut session,
            account_id,
            account.receive_epoch,
            || flag.load(Ordering::SeqCst) || !state.connection_is_current(&account),
            |folder, validity| {
                store.indexed_reply_uids(account_id, account.receive_epoch, folder, validity)
            },
            |folder, validity, uids| {
                for r in store.reconcile_snooze_sources(
                    account_id,
                    account.receive_epoch,
                    folder,
                    validity,
                    uids,
                )? {
                    let _ = app.emit("mail-reminder-changed", &r);
                }
                Ok(())
            },
            |e| {
                processed += 1;
                if processed == 1 || processed % 100 == 0 {
                    let _ = app.emit(
                        "mail-reminder-scan",
                        serde_json::json!({"accountId":account_id,"state":"checking","processedHeaders":processed,"folder":e.source.folder}),
                    );
                }
                let changed = store.observe_reply(&e, &own)?;
                for r in changed {
                    let _ = app.emit("mail-reminder-changed", &r);
                }
                Ok(())
            },
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(5), session.logout()).await;
        let round = round?;
        if flag.load(Ordering::SeqCst) || !state.connection_is_current(&account) {
            bail!("核对已取消或邮箱身份已变化");
        }
        for original in tasks {
            if let Some(source)=original.source.as_ref().filter(|s|!round.roster.contains(&s.folder)) {
                for r in store.reconcile_snooze_sources(account_id,account.receive_epoch,&source.folder,0,&[])? {let _=app.emit("mail-reminder-changed",&r);}
            }
            let Some(current) = store.get_reminder(&original.id)? else {
                continue;
            };
            if current.kind == reminders::ReminderKind::Followup
                && current.active()
                && current.due_at <= started
                && current.receive_epoch == account.receive_epoch
            {
                match store.finish_reminder_round(
                    &current.id,
                    current.version,
                    started,
                    account.receive_epoch,
                    round.roster.clone(),
                    round.coverage.clone(),
                    now_ms(),
                ) {
                    Ok(r) => {
                        let _ = app.emit("mail-reminder-changed", &r);
                        state.mail_reminders_wake.notify_one();
                    }
                    Err(e) => {
                        eprintln!("提醒核对结果未写回：{e:#}");
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    state.mail_reminder_scans.lock().unwrap().remove(account_id);
    let _=app.emit("mail-reminder-scan",serde_json::json!({"accountId":account_id,"state":if result.is_ok(){"complete"}else{"incomplete"}}));
    if let Err(ref error) = result {
        if let Ok(store) = state.sending() {
            if let Ok(tasks) = store.list_reminders(Some(account_id)) {
                for task in tasks.into_iter().filter(|r| r.active()) {
                    let _ = store.reminder_check_error(
                        &task.id,
                        task.version,
                        &format!("{error:#}"),
                        now_ms(),
                    );
                    if let Ok(Some(updated)) = store.get_reminder(&task.id) {
                        let _ = app.emit("mail-reminder-changed", &updated);
                    }
                }
            }
        }
    }
    result
}
#[tauri::command]
pub(crate) async fn check_mail_reminders(
    app: AppHandle,
    account_id: Option<String>,
) -> CmdResult<Vec<reminders::Reminder>> {
    let accounts = match &account_id {
        Some(id) => vec![id.clone()],
        None => app
            .state::<AppState>()
            .store
            .lock()
            .unwrap()
            .accounts
            .iter()
            .map(|a| a.id.clone())
            .collect(),
    };
    // Per-account errors are persisted and remain visible alongside successful accounts.
    for id in accounts {
        if let Err(e) = check_reminder_account(&app, &id).await {
            eprintln!("跟进核对未完成：{e:#}");
        }
    }
    app.state::<AppState>()
        .sending()
        .map_err(err)?
        .list_reminders(account_id.as_deref())
        .map_err(err)
}
#[tauri::command]
pub(crate) fn cancel_mail_reminder_scan(state: State<'_, AppState>, account_id: String) {
    if let Some(flag) = state.mail_reminder_scans.lock().unwrap().get(&account_id) {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
fn compute_reminder_sleep(
    reminders: &[reminders::Reminder],
    now: i64,
    next_scan: i64,
) -> Option<Duration> {
    let mut has_active = false;
    let mut earliest_due: Option<i64> = None;
    for r in reminders {
        if !r.active() {
            continue;
        }
        has_active = true;
        let needs_tick = r.state == reminders::ReminderState::Scheduled
            || (r.state == reminders::ReminderState::Due && r.notified_at.is_none());
        if needs_tick {
            earliest_due = Some(earliest_due.map_or(r.due_at, |old| old.min(r.due_at)));
        }
    }
    if !has_active {
        return None;
    }
    let scan_wait = next_scan.saturating_sub(now).max(1_000);
    let wait_ms = match earliest_due {
        Some(due) => due.saturating_sub(now).max(100).min(scan_wait),
        None => scan_wait,
    };
    Some(Duration::from_millis(wait_ms as u64))
}

/// The durable list is authoritative; aggregate system delivery is deliberately best effort.
pub(crate) async fn reminder_worker(app: AppHandle) {
    let mut next_scan = 0i64;
    loop {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let store = state.send_records.as_ref().ok().cloned();
        let mut sleep_for: Option<Duration> = None;
        if let Some(store) = store {
            let app_for_blocking = app.clone();
            let now = now_ms();
            let step =
                tokio::task::spawn_blocking(move || {
                    let tasks = store.list_reminders(None)?;
                    let has_any_active = tasks.iter().any(|r| r.active());
                    if !has_any_active {
                        return Ok::<
                            (Vec<reminders::Reminder>, Vec<reminders::Reminder>),
                            anyhow::Error,
                        >((Vec::new(), Vec::new()));
                    }
                    // Snapshot configured account epochs *after* reading reminders so a newly
                    // added account or upgraded epoch created concurrently can never be falsely
                    // treated as missing/stale and tombstoned in `mail_reminder_invalid_epochs`.
                    let Some(state) = app_for_blocking.try_state::<AppState>() else {
                        return Ok((Vec::new(), Vec::new()));
                    };
                    let configured_epochs: HashMap<String, u64> = state
                        .store
                        .lock()
                        .unwrap()
                        .accounts
                        .iter()
                        .map(|a| (a.id.clone(), a.receive_epoch))
                        .collect();
                    for task in tasks.into_iter().filter(|r| r.active()) {
                        match configured_epochs.get(&task.account_id).copied() {
                            Some(epoch) if epoch != task.receive_epoch => {
                                let _ = store.invalidate_reminders(
                                    &task.account_id,
                                    task.receive_epoch,
                                    false,
                                );
                            }
                            None => {
                                let _ = store.invalidate_reminders(
                                    &task.account_id,
                                    task.receive_epoch,
                                    true,
                                );
                            }
                            _ => {}
                        }
                    }
                    let notified = store.tick_reminders(now)?;
                    let after = store.list_reminders(None)?;
                    Ok((notified, after))
                })
                .await;

            match step {
                Ok(Ok((records, after))) => {
                    for r in &records {
                        let _ = app.emit("mail-reminder-changed", r);
                    }
                    if !records.is_empty() {
                        let body = format!("{} 项邮件提醒已到期，请打开待跟进查看", records.len());
                        crate::show_system_notification(&app, "MailBeacon 待跟进", &body, None);
                    }
                    let active_accounts: std::collections::HashSet<String> = after
                        .iter()
                        .filter(|r| r.active())
                        .map(|r| r.account_id.clone())
                        .collect();
                    if active_accounts.is_empty() {
                        next_scan = 0;
                    } else {
                        let now_after = now_ms();
                        if now_after >= next_scan {
                            next_scan = now_after + 120_000;
                            for account_id in active_accounts {
                                let app = app.clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Err(e) = check_reminder_account(&app, &account_id).await
                                    {
                                        eprintln!("后台跟进核对未完成：{e:#}");
                                    }
                                });
                            }
                        }
                        sleep_for = compute_reminder_sleep(&after, now_after, next_scan);
                    }
                }
                Ok(Err(e)) => {
                    eprintln!("提醒调度失败：{e:#}");
                    sleep_for = Some(Duration::from_secs(15));
                }
                Err(e) => {
                    eprintln!("提醒调度任务中断：{e}");
                    sleep_for = Some(Duration::from_secs(15));
                }
            }
        }
        match sleep_for {
            Some(delay) => {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = state.mail_reminders_wake.notified() => {}
                }
            }
            None => {
                state.mail_reminders_wake.notified().await;
            }
        }
    }
}

#[tauri::command]
pub(crate) fn list_active_sends(state: State<'_, AppState>) -> CmdResult<Vec<Record>> {
    state.sending().map_err(err)?.active_sends().map_err(err)
}

/// Run local account retirement together with its authoritative configuration commit.
pub(crate) fn retire_account(
    account: &str,
    epoch: u64,
    commit: impl FnOnce() -> Result<()>,
    recovery: &crate::compose_recovery::ComposeRecovery,
    sends: Option<&send_records::Store>,
) -> Result<Vec<String>> {
    // A failed authoritative commit must leave recovery data and reminder identity live.
    commit()?;
    let mut warnings = Vec::new();
    let mut attempt = |label: &str, result: Result<()>| {
        if let Err(error) = result {
            warnings.push(format!("{label}：{error:#}"));
        }
    };
    attempt("结束恢复草稿失败", recovery.remove_account(account));
    if let Some(sends) = sends {
        attempt("取消未提交发送失败", sends.cancel_account_buffers(account));
        attempt(
            "取消邮箱提醒失败",
            sends.invalidate_reminders(account, epoch, true),
        );
    }
    Ok(warnings)
}
#[cfg(test)]
#[path = "sending_account_removal_tests.rs"]
mod account_removal_tests;

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[tokio::test]
    async fn missing_smtp_ack_finishes_as_unknown_and_never_resubmits_after_restart() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::time::{advance, pause, resume, timeout};
        for disconnect in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let acct: Account = serde_json::from_value(serde_json::json!({
                "id":"a","kind":"custom","email":"me@example.test","name":"Me",
                "imapHost":"127.0.0.1","imapPort":993,
                "smtpHost":"127.0.0.1","smtpPort":listener.local_addr().unwrap().port()
            }))
            .unwrap();
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(send_records::Store::open(dir.path()).unwrap());
            let raw = b"Subject: test\r\n\r\nbody\r\n";
            let recipients = vec!["you@example.test".to_string()];
            store
                .prepare(
                    NewRecord {
                        id: "ack".into(),
                        account_id: acct.id.clone(),
                        from: acct.email.clone(),
                        recipients: recipients.clone(),
                        subject: "test".into(),
                        message_id: "<ack@example.test>".into(),
                        endpoint: endpoint(&acct),
                        scheduled_id: None,
                        previous_id: None,
                    },
                    raw,
                )
                .unwrap();
            let worker = tokio::spawn(async move {
                send_records::execute(&store, "ack", |bytes| async move {
                    smtp::send_raw(&acct, "", &recipients, &bytes)
                        .await
                        .map_err(|e| classify_smtp_error(&e).1)
                })
                .await
                .unwrap()
            });
            // Both servers receive the final dot. One drops the connection, the
            // other keeps it open forever without answering DATA or QUIT.
            let server = timeout(Duration::from_secs(5), async {
                let (tcp, _) = listener.accept().await.unwrap();
                let tls = crate::proxy::test_tls::acceptor()
                    .accept(tcp)
                    .await
                    .unwrap();
                let mut io = BufReader::new(tls);
                io.get_mut()
                    .write_all(b"220 localhost ready\r\n")
                    .await
                    .unwrap();
                let mut line = String::new();
                for command in ["EHLO ", "MAIL FROM:", "RCPT TO:", "DATA"] {
                    line.clear();
                    io.read_line(&mut line).await.unwrap();
                    assert!(line.starts_with(command), "{line}");
                    let reply: &[u8] = if command == "DATA" {
                        b"354 send\r\n"
                    } else {
                        b"250 OK\r\n"
                    };
                    io.get_mut().write_all(reply).await.unwrap();
                }
                loop {
                    line.clear();
                    assert_ne!(io.read_line(&mut line).await.unwrap(), 0);
                    if line == ".\r\n" {
                        break;
                    }
                }
                io
            })
            .await
            .unwrap();
            if disconnect {
                drop(server);
            } else {
                pause();
                advance(smtp::transfer_timeout(raw.len()) + Duration::from_secs(1)).await;
                resume();
            }
            let record = timeout(Duration::from_secs(2), worker)
                .await
                .expect("超时后不能继续等待 SMTP 服务器回应 QUIT")
                .unwrap();
            assert_eq!(record.status, Status::Unknown);
            let reopened = send_records::Store::open(dir.path()).unwrap();
            assert_eq!(
                reopened.get("ack").unwrap().unwrap().status,
                Status::Unknown
            );
            assert!(!reopened.begin("ack").unwrap());
        }
    }

    #[test]
    fn endpoint_normalizes_host_and_email_casing() {
        let a: Account = serde_json::from_value(serde_json::json!({
            "id": "a1", "kind": "custom", "email": "Alice@Example.COM",
            "name": "Alice", "imapHost": "IMAP.Example.COM", "imapPort": 993,
            "smtpHost": "smtp.example.com", "smtpPort": 465
        }))
        .unwrap();
        let b: Account = serde_json::from_value(serde_json::json!({
            "id": "a1", "kind": "custom", "email": "alice@example.com",
            "name": "Alice", "imapHost": "imap.example.com", "imapPort": 993,
            "smtpHost": "smtp.example.com", "smtpPort": 465
        }))
        .unwrap();
        assert_eq!(endpoint(&a), endpoint(&b));
    }

    #[test]
    fn lightweight_restore_handles_paused_rejected_and_header_only_parsing() {
        let dir = tempfile::tempdir().unwrap();
        let store = send_records::Store::open(dir.path()).unwrap();
        let send_raw = b"From: me@example.com\r\nTo: you@example.com\r\nSubject: Hi\r\nMessage-ID: <m1@example.com>\r\n\r\nbody";
        let draft_raw = b"From: me@example.com\r\nTo: you@example.com\r\nBcc: secret@example.com\r\nDisposition-Notification-To: <me@example.com>\r\nSubject: Hi\r\nMessage-ID: <m1@example.com>\r\n\r\nbody";
        store
            .enqueue_buffer(
                NewRecord {
                    id: "b-paused".into(),
                    account_id: "a1".into(),
                    from: "me@example.com".into(),
                    subject: "Hi".into(),
                    recipients: vec!["you@example.com".into()],
                    message_id: "<m1@example.com>".into(),
                    endpoint: "ep".into(),
                    scheduled_id: None,
                    previous_id: None,
                },
                send_raw,
                draft_raw,
                buffer::BufferInput {
                    request_id: "req1".into(),
                    payload_hash: "ph".into(),
                    compose_session_id: "sess1".into(),
                    compose_revision: 1,
                    deadline: 5_000,
                    sender_fingerprint: "fp".into(),
                    receive_epoch: 1,
                    followup_seconds: Some(3600),
                    request_receipt: true,
                },
            )
            .unwrap();
        drop(store);
        let store = send_records::Store::open(dir.path()).unwrap();
        assert_eq!(
            store.get("b-paused").unwrap().unwrap().status,
            Status::Paused
        );
        // Paused 可原子转 Cancelled 并取出含 Bcc 的 .draft 原文，轻量解析仅读头部
        let cancelled = store.cancel_buffered("b-paused").unwrap();
        assert_eq!(cancelled.status, Status::Cancelled);
        let loaded = load_restorable_draft_bytes(&store, "b-paused").unwrap();
        let header_view = parse_header_only_view(&loaded, cancelled.created_at).unwrap();
        assert_eq!(header_view.bcc.len(), 1);
        assert_eq!(header_view.bcc[0].addr, "secret@example.com");
        assert_eq!(header_view.receipt_to.as_deref(), Some("me@example.com"));

        // 非缓冲直发记录（无 .draft）在 Rejected 状态下同样可回退读取 .eml 恢复
        store
            .prepare(
                NewRecord {
                    id: "direct-rejected".into(),
                    account_id: "a1".into(),
                    from: "me@example.com".into(),
                    subject: "Direct".into(),
                    recipients: vec!["bad@example.com".into()],
                    message_id: "<m2@example.com>".into(),
                    endpoint: "ep".into(),
                    scheduled_id: None,
                    previous_id: None,
                },
                send_raw,
            )
            .unwrap();
        assert!(store.begin("direct-rejected").unwrap());
        store
            .finish_submission(
                "direct-rejected",
                Err(SendError::Rejected("550 user unknown".into())),
                2_000,
            )
            .unwrap();
        assert_eq!(
            load_restorable_draft_bytes(&store, "direct-rejected").unwrap(),
            send_raw
        );

        assert!(valid_search_message_id("<ok.123@example.com>"));
        assert!(!valid_search_message_id(""));
        assert!(!valid_search_message_id("<>"));
        assert!(!valid_search_message_id("no-angles@example.com"));
        assert!(!valid_search_message_id("<bad space@example.com>"));
        assert!(!valid_search_message_id("<bad\"quote@example.com>"));
    }

    #[test]
    fn compute_reminder_sleep_parks_when_idle_and_honors_deadlines_without_spinning() {
        let make = |kind: reminders::ReminderKind,
                    state: reminders::ReminderState,
                    due_at: i64,
                    notified_at: Option<i64>| reminders::Reminder {
            id: "r1".into(),
            kind,
            account_id: "a1".into(),
            receive_epoch: 1,
            source: None,
            send_record_id: None,
            anchor_message_id: String::new(),
            thread_root_message_id: String::new(),
            anchors: vec![],
            accepted_at: None,
            due_at,
            state,
            version: 1,
            created_at: 0,
            notified_at,
            last_verified_at: None,
            scope: vec![],
            coverage: vec![],
            error: None,
        };

        // Empty or only inactive reminders -> park indefinitely on Notify.
        assert_eq!(compute_reminder_sleep(&[], 10_000, 130_000), None);
        assert_eq!(
            compute_reminder_sleep(
                &[make(
                    reminders::ReminderKind::Snooze,
                    reminders::ReminderState::Completed,
                    5_000,
                    Some(5_000)
                )],
                10_000,
                130_000
            ),
            None
        );

        // Scheduled reminder due in 8s (< 120s scan) wakes in 8s.
        assert_eq!(
            compute_reminder_sleep(
                &[make(
                    reminders::ReminderKind::Snooze,
                    reminders::ReminderState::Scheduled,
                    18_000,
                    None
                )],
                10_000,
                130_000
            ),
            Some(Duration::from_secs(8))
        );

        // Checking followup past due_at does NOT spin at 100ms; sleeps until next_scan.
        assert_eq!(
            compute_reminder_sleep(
                &[make(
                    reminders::ReminderKind::Followup,
                    reminders::ReminderState::Checking,
                    5_000,
                    None
                )],
                10_000,
                130_000
            ),
            Some(Duration::from_secs(120))
        );

        // Un-notified Due followup wakes promptly (100ms) so OS notification fires right away.
        assert_eq!(
            compute_reminder_sleep(
                &[make(
                    reminders::ReminderKind::Followup,
                    reminders::ReminderState::Due,
                    5_000,
                    None
                )],
                10_000,
                130_000
            ),
            Some(Duration::from_millis(100))
        );

        // Already-notified Due reminder sleeps until next_scan (120s), not 100ms.
        assert_eq!(
            compute_reminder_sleep(
                &[make(
                    reminders::ReminderKind::Followup,
                    reminders::ReminderState::Due,
                    5_000,
                    Some(5_000)
                )],
                10_000,
                130_000
            ),
            Some(Duration::from_secs(120))
        );
    }
}
