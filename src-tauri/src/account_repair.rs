//! 原账户连接修复：明确账户身份、配置版本和持久化恢复边界。

use crate::{
    config::{Account, ProxyInput, ReceiveProtocol},
    credentials::AccountSecrets,
};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Update {
    pub expected_revision: Option<u64>,
    pub name: Option<String>,
    password: Option<String>,
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub pop3_host: Option<String>,
    pub pop3_port: Option<u16>,
    pub pop3_tls: Option<bool>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub proxy: Option<ProxyInput>,
}

impl Update {
    pub fn password_for(&self, kind: &str) -> Option<String> {
        self.password
            .as_deref()
            .map(|raw| crate::config::normalize_password(kind, raw))
            .filter(|s| !s.is_empty())
    }

    pub fn apply(&self, old: &Account) -> Result<Account> {
        if self
            .expected_revision
            .is_some_and(|r| r != old.connection_revision)
        {
            bail!("账户设置已更新，请重新打开连接设置后重试");
        }
        let mut next = old.clone();
        if let Some(name) = &self.name {
            next.name = name.trim().to_string();
        }
        for (input, field) in [
            (&self.imap_host, &mut next.imap_host),
            (&self.pop3_host, &mut next.pop3_host),
            (&self.smtp_host, &mut next.smtp_host),
        ] {
            if let Some(host) = input {
                *field = crate::config::normalize_server_host(host)?;
            }
        }
        for (input, field) in [
            (self.imap_port, &mut next.imap_port),
            (self.pop3_port, &mut next.pop3_port),
            (self.smtp_port, &mut next.smtp_port),
        ] {
            if let Some(port) = input {
                if port == 0 {
                    bail!("端口请填写 1～65535");
                }
                *field = port;
            }
        }
        if let Some(tls) = self.pop3_tls {
            next.pop3_tls = tls;
        }
        next.proxy = crate::config::preview_proxy_update(self.proxy.as_ref(), &old.proxy)?;
        next.connection_revision = old
            .connection_revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("连接配置版本已耗尽"))?;
        let changed = match old.receive_protocol {
            ReceiveProtocol::Imap => {
                !old.imap_host.eq_ignore_ascii_case(&next.imap_host)
                    || old.imap_port != next.imap_port
            }
            ReceiveProtocol::Pop3 => {
                !old.pop3_host.eq_ignore_ascii_case(&next.pop3_host)
                    || old.pop3_port != next.pop3_port
                    || old.pop3_tls != next.pop3_tls
            }
        };
        if changed {
            next.receive_epoch = old
                .receive_epoch
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("接收身份版本已耗尽"))?;
            for path in old
                .archive_dirs
                .iter()
                .chain(std::iter::once(&old.auto_download.directory))
            {
                if !path.is_empty() && !next.previous_archive_dirs.contains(path) {
                    next.previous_archive_dirs.push(path.clone());
                }
            }
            next.archive_dirs.clear();
            next.auto_download.enabled = false;
            next.auto_download.directory.clear();
            next.auto_download.checkpoint = None;
            next.auto_download.last_path = None;
            next.auto_download.saved_count = 0;
            next.auto_download.revision = next
                .auto_download
                .revision
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("下载配置版本已耗尽"))?;
            next.auto_download.rule_generation = next.auto_download.revision;
            next.auto_download.rule_pending.clear();
        }
        Ok(next)
    }

    pub fn resolve_secrets(
        &self,
        old: &Account,
        existing: Option<&AccountSecrets>,
    ) -> Result<(Account, AccountSecrets)> {
        let mut next = self.apply(old)?;
        let password = match self.password_for(&old.kind) {
            Some(p) => p,
            None => existing
                .map(|s| s.password.clone())
                .filter(|p| !p.is_empty())
                .ok_or_else(|| anyhow::anyhow!("请填写新授权码"))?,
        };
        let (proxy, proxy_password) = crate::config::resolve_proxy(
            self.proxy.as_ref(),
            Some(&old.proxy),
            existing.and_then(|s| s.proxy_password()),
        )?;
        next.proxy = proxy;
        Ok((next, AccountSecrets::new(password, proxy_password)))
    }
}

/// 恢复只提交连接字段；中断之后单独保存的签名、通知等配置不能倒退。
pub(crate) fn recover_configuration(current: &Account, pending: &Account) -> Result<Account> {
    if current.connection_revision == pending.connection_revision {
        let matches = current.name == pending.name
            && current.imap_host == pending.imap_host
            && current.imap_port == pending.imap_port
            && current.pop3_host == pending.pop3_host
            && current.pop3_port == pending.pop3_port
            && current.pop3_tls == pending.pop3_tls
            && current.smtp_host == pending.smtp_host
            && current.smtp_port == pending.smtp_port
            && current.proxy == pending.proxy
            && current.receive_epoch == pending.receive_epoch;
        anyhow::ensure!(matches, "账户更新恢复配置不匹配；保留原记录等待修复");
        return Ok(current.clone());
    }
    anyhow::ensure!(
        current.connection_revision.checked_add(1) == Some(pending.connection_revision),
        "账户更新恢复版本不匹配；未覆盖较新设置"
    );
    let input = Update {
        name: Some(pending.name.clone()),
        imap_host: Some(pending.imap_host.clone()),
        imap_port: Some(pending.imap_port),
        pop3_host: Some(pending.pop3_host.clone()),
        pop3_port: Some(pending.pop3_port),
        pop3_tls: Some(pending.pop3_tls),
        smtp_host: Some(pending.smtp_host.clone()),
        smtp_port: Some(pending.smtp_port),
        ..Update::default()
    };
    let mut input = input;
    // 未使用的接收协议字段在旧账户中可以为空。
    match current.receive_protocol {
        ReceiveProtocol::Imap => {
            input.pop3_host = None;
            input.pop3_port = None;
            input.pop3_tls = None;
        }
        ReceiveProtocol::Pop3 => {
            input.imap_host = None;
            input.imap_port = None;
        }
    }
    let mut next = input.apply(current)?;
    if pending.proxy.enabled {
        crate::config::normalize_proxy_host(&pending.proxy.host, true)?;
        anyhow::ensure!(pending.proxy.port > 0, "账户更新恢复代理端口无效");
    }
    next.proxy = pending.proxy.clone();
    anyhow::ensure!(
        next.receive_epoch == pending.receive_epoch,
        "账户更新恢复接收身份不匹配"
    );
    Ok(next)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub ok: bool,
    pub category: &'static str,
    pub detail: String,
}
impl Probe {
    pub fn from_result(result: Result<()>) -> Self {
        match result {
            Ok(()) => Self {
                ok: true,
                category: "ok",
                detail: "连接及认证成功".into(),
            },
            Err(e) => {
                let proxy = e
                    .chain()
                    .find_map(|error| error.downcast_ref::<crate::proxy::ProxyError>());
                let smtp = e
                    .chain()
                    .find_map(|error| error.downcast_ref::<lettre::transport::smtp::Error>());
                let category = if matches!(proxy, Some(crate::proxy::ProxyError::AuthFailed(_)))
                    || e.is::<crate::imap::AuthFailed>()
                    || e.is::<crate::pop3::AuthFailed>()
                    || smtp.and_then(|error| error.status()).is_some_and(|code| {
                        matches!(code.to_string().as_str(), "530" | "534" | "535" | "538")
                    }) {
                    "authorization"
                } else if matches!(proxy, Some(crate::proxy::ProxyError::Config(_)))
                    || e.chain()
                        .any(|error| error.is::<rustls_pki_types::InvalidDnsNameError>())
                {
                    "configuration"
                } else if smtp.is_some_and(|error| error.is_tls())
                    || e.chain()
                        .any(|error| error.is::<tokio_rustls::rustls::Error>())
                {
                    "tls"
                } else if matches!(
                    proxy,
                    Some(
                        crate::proxy::ProxyError::Unreachable(_)
                            | crate::proxy::ProxyError::ConnectFailed(_)
                    )
                ) || smtp.is_some_and(|error| error.is_timeout())
                    || e.chain().any(|error| {
                        error.is::<std::io::Error>() || error.is::<tokio::time::error::Elapsed>()
                    })
                {
                    "network"
                } else {
                    "unknown"
                };
                Self {
                    ok: false,
                    category,
                    detail: format!("{e:#}"),
                }
            }
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    pub receive: Probe,
    pub send: Probe,
}

pub async fn test(account: &Account, secrets: &AccountSecrets) -> ConnectionTest {
    let receive = async {
        match account.receive_protocol {
            ReceiveProtocol::Imap => {
                let mut session = crate::imap::login_with_proxy(
                    account,
                    &secrets.password,
                    secrets.proxy_password(),
                )
                .await?;
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(5), session.logout()).await;
            }
            ReceiveProtocol::Pop3 => {
                let session = crate::pop3::Pop3::login_with_proxy(
                    account,
                    &secrets.password,
                    secrets.proxy_password(),
                )
                .await?;
                let _ = session.quit().await;
            }
        }
        Ok(())
    };
    let (receive, send) = tokio::join!(
        receive,
        crate::smtp::test_connection_with_proxy(
            account,
            &secrets.password,
            secrets.proxy_password(),
        )
    );
    ConnectionTest {
        receive: Probe::from_result(receive),
        send: Probe::from_result(send),
    }
}

impl crate::AppState {
    async fn stop_account_connections(&self, id: &str) {
        self.checks.remove(id);
        self.account_wakes.remove(id);
        self.offline_wake_cooldown.lock().unwrap().remove(id);
        self.cache_arrivals.stop(id);
        let handles = [
            self.watchers.lock().unwrap().remove(id),
            self.download_workers.lock().unwrap().remove(id),
        ];
        for handle in handles.into_iter().flatten() {
            handle.abort();
            let _ = handle.await;
        }
        let control = self
            .bulk_downloads
            .lock()
            .unwrap()
            .get(id)
            .map(|task| task.control.clone());
        if let Some(control) = control {
            control.cancel();
            control.wait_for_writes().await;
        }
        let warm = self
            .cache_warm
            .lock()
            .unwrap()
            .remove(id)
            .and_then(|job| job.handle);
        if let Some(handle) = warm {
            handle.abort();
            let _ = handle.await;
        }
        self.lanes.remove_account(id);
        // POP3 的本机编号仅存在 Handle 中。普通重连保留映射，避免旧列表串到另一封。
        // 真正改变接收端点时，提交后的 invalidate_receive_identity 会隔离旧 Handle。
        let pop3 = self.pop3.lock().unwrap().get(id).cloned();
        if let Some(pop3) = pop3 {
            pop3.disconnect().await;
        }
    }
}

#[tauri::command]
pub(crate) async fn test_account_connection(
    state: tauri::State<'_, crate::AppState>,
    account_id: String,
    input: Update,
) -> crate::CmdResult<ConnectionTest> {
    let _gate = state.account_gate(&account_id).read_owned().await;
    let old = state
        .store
        .lock()
        .unwrap()
        .get(&account_id)
        .cloned()
        .ok_or("账号不存在")?;
    let needs_existing_email_pass = input.password_for(&old.kind).is_none();
    let needs_existing_proxy_pass = match &input.proxy {
        None => old.proxy.has_password,
        Some(p) => {
            old.proxy.has_password
                && !p.clear_password
                && !p.username.trim().is_empty()
                && p.password.as_deref().is_none_or(str::is_empty)
        }
    };
    let existing = if needs_existing_email_pass || needs_existing_proxy_pass {
        state
            .credentials()
            .map_err(crate::err)?
            .load_secrets(&account_id)
            .map_err(crate::err)?
    } else {
        None
    };
    let (candidate, secrets) = input
        .resolve_secrets(&old, existing.as_ref())
        .map_err(crate::err)?;
    Ok(test(&candidate, &secrets).await)
}

#[tauri::command]
pub(crate) async fn update_account_connection(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    account_id: String,
    input: Update,
) -> crate::CmdResult<Account> {
    let _gate = state.account_gate(&account_id).write_owned().await;
    let _downloads = state.download_gate(&account_id).lock_owned().await;
    let old = state
        .store
        .lock()
        .unwrap()
        .get(&account_id)
        .cloned()
        .ok_or("账号不存在")?;
    input.apply(&old).map_err(crate::err)?;
    let credentials = state.credentials().map_err(crate::err)?;
    state.stop_account_connections(&account_id).await;
    // 即使提交完成后的读取失败，也不能把新配置与旧内存凭据拼在一起。
    state.secrets.lock().unwrap().remove(&account_id);
    let saved = {
        let mut store = state.store.lock().unwrap();
        store
            .recover_account_update(&account_id, credentials)
            .and_then(|()| {
                let current = store
                    .get(&account_id)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("账号不存在"))?;
                let existing = credentials.load_secrets(&account_id)?;
                let (next, secrets) = input.resolve_secrets(&current, existing.as_ref())?;
                store.update_connection_with_secrets(next.clone(), &secrets, credentials)?;
                Ok(next)
            })
    };
    // 恢复记录可能先于本次请求完成；失败分支也要撤销旧接收身份。
    let current = state.store.lock().unwrap().get(&account_id).cloned();
    if let Some(current) = &current {
        if current.receive_epoch != old.receive_epoch {
            state.invalidate_receive_identity(
                &account_id,
                old.receive_epoch,
                current.receive_epoch,
            );
            state.auto_downloads.lock().unwrap().insert(
                account_id.clone(),
                crate::auto_download::Status::from_settings(&current.auto_download),
            );
            state.bulk_downloads.lock().unwrap().remove(&account_id);
            state.refresh_archives(&account_id);
        }
    }
    let account = match saved {
        Ok(account) => account,
        Err(error) => {
            // 未完成的提交不能混用新配置和旧凭据。只在没有恢复记录时恢复旧连接。
            let pending = credentials
                .pending_account_updates()
                .map(|pending| pending.iter().any(|(id, _)| id == &account_id))
                .unwrap_or(true);
            if !pending {
                let current = state.store.lock().unwrap().get(&account_id).cloned();
                if let (Some(current), Ok(Some(secrets))) =
                    (current, credentials.load_secrets(&account_id))
                {
                    state
                        .secrets
                        .lock()
                        .unwrap()
                        .insert(account_id.clone(), secrets.clone());
                    state.start_watcher(&app, current, secrets);
                    state.start_cache_warm(
                        &app,
                        &account_id,
                        std::time::Duration::from_secs(10),
                        false,
                    );
                }
            } else {
                state.secrets.lock().unwrap().remove(&account_id);
            }
            return Err(crate::err(error));
        }
    };
    let secrets = credentials
        .load_secrets(&account_id)
        .map_err(crate::err)?
        .ok_or("设置已保存，但无法读取新授权码；请重试连接")?;
    state
        .secrets
        .lock()
        .unwrap()
        .insert(account_id.clone(), secrets.clone());
    state.start_watcher(&app, account.clone(), secrets);
    state.start_cache_warm(&app, &account_id, std::time::Duration::from_secs(10), false);
    Ok(account)
}

#[tauri::command]
pub(crate) async fn reconnect_account(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    account_id: String,
) -> crate::CmdResult<Account> {
    // 当配置未变且后台 watcher 仍存活并处于 offline 退避/重连态时，优先走无落盘轻量唤醒，
    // 避免无谓递增 connection_revision 写盘及打断正在进行的全量归档下载。
    let fast_candidate = {
        let acct = state.store.lock().unwrap().get(&account_id).cloned();
        let is_offline = state
            .live
            .lock()
            .unwrap()
            .get(&account_id)
            .is_some_and(|l| l.state == "offline");
        let has_secrets = state.secrets.lock().unwrap().contains_key(&account_id);
        let watcher_alive = state.watchers.lock().unwrap().contains_key(&account_id)
            && state.account_wakes.is_listening(&account_id);
        let has_pending_recovery = state
            .credentials()
            .ok()
            .and_then(|c| c.pending_account_updates().ok())
            .is_some_and(|rows| rows.iter().any(|(id, _)| id == &account_id));
        match acct {
            Some(a) if is_offline && has_secrets && watcher_alive && !has_pending_recovery => {
                Some(a)
            }
            _ => None,
        }
    };
    if let Some(account) = fast_candidate
        && state.wake_offline_accounts_with_app(&app, Some(&account_id), false) > 0
    {
        return Ok(account);
    }
    update_account_connection(app, state, account_id, Update::default()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config, credentials};

    fn original() -> config::Account {
        serde_json::from_value(serde_json::json!({
            "id":"a", "kind":"custom", "email":"demo@example.test", "name":"Demo",
            "alias":"工作主力",
            "imapHost":"imap.example.test", "imapPort":993,
            "smtpHost":"smtp.example.test", "smtpPort":465,
            "signature":"Keep signature", "archiveDirs":["/old-export"]
        }))
        .unwrap()
    }

    #[test]
    fn probe_does_not_mislabel_network_tls_or_unknown_errors_as_bad_password() {
        assert_eq!(
            Probe::from_result(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "offline"
            )
            .into()))
            .category,
            "network"
        );
        assert_eq!(
            Probe::from_result(Err(tokio_rustls::rustls::Error::General(
                "bad certificate".into()
            )
            .into()))
            .category,
            "tls"
        );
        assert_eq!(
            Probe::from_result(Err(anyhow::anyhow!("unknown auth processing error"))).category,
            "unknown"
        );
    }

    #[test]
    fn password_or_smtp_update_keeps_receive_identity_and_user_data() {
        let mut old = original();
        old.auto_download.rule_generation = 4;
        old.auto_download.rule_pending.insert(101, false);
        old.auto_download.rule_pending.insert(102, true);
        let input: Update =
            serde_json::from_value(serde_json::json!({"password":"new-secret", "smtpPort":587}))
                .unwrap();
        let new = input.apply(&old).unwrap();
        assert_eq!(new.id, old.id);
        assert_eq!(new.receive_epoch, 1);
        assert_eq!(new.connection_revision, 2);
        assert_eq!(new.alias, old.alias);
        assert_eq!(new.signature, old.signature);
        assert_eq!(new.archive_dirs, old.archive_dirs);
        assert_eq!(new.smtp_port, 587);
        assert_eq!(new.auto_download.rule_generation, 4);
        assert_eq!(
            new.auto_download.rule_pending,
            old.auto_download.rule_pending
        );
    }

    #[test]
    fn receiving_endpoint_change_isolates_archive_identity_without_deleting_files() {
        let mut old = original();
        old.auto_download.enabled = true;
        old.auto_download.directory = "/auto-export".into();
        old.auto_download.rule_pending.insert(101, false);
        let input: Update =
            serde_json::from_value(serde_json::json!({"imapHost":"other.example.test"})).unwrap();
        let new = input.apply(&old).unwrap();
        assert_eq!(new.receive_epoch, 2);
        assert!(new.archive_dirs.is_empty());
        assert!(!new.auto_download.enabled);
        assert!(new.auto_download.directory.is_empty());
        assert!(new.auto_download.rule_pending.is_empty());
        assert_eq!(
            new.auto_download.rule_generation,
            new.auto_download.revision
        );
        assert!(new.previous_archive_dirs.contains(&"/old-export".into()));
        assert!(new.previous_archive_dirs.contains(&"/auto-export".into()));
        assert_eq!(new.alias, old.alias);
        assert_eq!(new.signature, old.signature);
    }

    #[test]
    fn invalid_parameters_and_identity_replacement_are_rejected() {
        assert!(
            serde_json::from_value::<Update>(serde_json::json!({"email":"other@example.test"}))
                .is_err()
        );
        for value in [
            serde_json::json!({"imapPort":0}),
            serde_json::json!({"imapHost":"bad host"}),
        ] {
            let input: Update = serde_json::from_value(value).unwrap();
            assert!(input.apply(&original()).is_err());
        }
    }

    #[test]
    fn update_persists_existing_id_and_blank_password_keeps_secret() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "old-secret", &secrets)
            .unwrap();
        let input: Update =
            serde_json::from_value(serde_json::json!({"name":"Changed", "password":""})).unwrap();
        let next = input.apply(store.get("a").unwrap()).unwrap();
        store
            .update_connection(next, input.password_for("custom").as_deref(), &secrets)
            .unwrap();
        assert_eq!(secrets.load("a").unwrap().as_deref(), Some("old-secret"));
        assert_eq!(
            config::Store::load(dir.path().into())
                .unwrap()
                .get("a")
                .unwrap()
                .name,
            "Changed"
        );
    }

    #[test]
    fn json_write_failure_preserves_old_configuration_and_secret() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "old-secret", &secrets)
            .unwrap();
        std::fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        let input: Update =
            serde_json::from_value(serde_json::json!({"password":"new-secret", "smtpPort":587}))
                .unwrap();
        assert!(
            store
                .update_connection(
                    input.apply(store.get("a").unwrap()).unwrap(),
                    input.password_for("custom").as_deref(),
                    &secrets
                )
                .is_err()
        );
        assert_eq!(store.get("a").unwrap().smtp_port, 465);
        assert_eq!(secrets.load("a").unwrap().as_deref(), Some("old-secret"));
        assert!(secrets.pending_account_updates().unwrap().is_empty());
    }

    #[test]
    fn credential_publish_failure_retains_recovery_record_until_restart() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "old-secret", &secrets)
            .unwrap();
        let db = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
        db.execute_batch("CREATE TRIGGER reject_publish BEFORE UPDATE ON account_credentials BEGIN SELECT RAISE(ABORT, 'simulated publish failure'); END;").unwrap();
        let input: Update =
            serde_json::from_value(serde_json::json!({"password":"new-secret", "smtpPort":587}))
                .unwrap();
        assert!(
            store
                .update_connection(
                    input.apply(store.get("a").unwrap()).unwrap(),
                    input.password_for("custom").as_deref(),
                    &secrets
                )
                .is_err()
        );
        assert!(secrets.load("a").is_err(), "待恢复时不能读旧密码");
        assert_eq!(secrets.pending_account_updates().unwrap().len(), 1);
        db.execute_batch("DROP TRIGGER reject_publish").unwrap();
        let mut restarted = config::Store::load(dir.path().into()).unwrap();
        restarted.recover_account_updates(&secrets).unwrap();
        assert_eq!(restarted.get("a").unwrap().smtp_port, 587);
        assert_eq!(secrets.load("a").unwrap().as_deref(), Some("new-secret"));
        assert!(secrets.pending_account_updates().unwrap().is_empty());
    }

    #[test]
    fn repair_one_account_does_not_publish_another_accounts_pending_update() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "old-secret", &secrets)
            .unwrap();
        let mut other = original();
        other.id = "b".into();
        other.email = "b@example.test".into();
        store
            .add_with_password(other.clone(), "b-old", &secrets)
            .unwrap();
        let b_update: Update =
            serde_json::from_value(serde_json::json!({"password":"b-new", "smtpPort":587}))
                .unwrap();
        secrets
            .stage_account_update(
                "b",
                &serde_json::to_string(&b_update.apply(&other).unwrap()).unwrap(),
                b_update.password_for("custom").as_deref(),
            )
            .unwrap();
        let next = Update::default().apply(store.get("a").unwrap()).unwrap();
        store.update_connection(next, None, &secrets).unwrap();
        assert_eq!(store.get("b").unwrap().smtp_port, 465);
        assert!(secrets.load("b").is_err(), "B 的待恢复记录必须隔离");
        assert_eq!(secrets.pending_account_updates().unwrap().len(), 1);
    }

    #[test]
    fn recovery_keeps_unrelated_settings_changed_after_an_interrupted_update() {
        for config_was_published in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let secrets = credentials::Store::open(dir.path()).unwrap();
            let mut store = config::Store::load(dir.path().into()).unwrap();
            store
                .add_with_password(original(), "old-secret", &secrets)
                .unwrap();
            let input: Update = serde_json::from_value(
                serde_json::json!({"password":"new-secret", "smtpPort":587}),
            )
            .unwrap();
            let next = input.apply(store.get("a").unwrap()).unwrap();
            if config_was_published {
                let db = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
                db.execute_batch("CREATE TRIGGER reject_publish BEFORE UPDATE ON account_credentials BEGIN SELECT RAISE(ABORT, 'simulated publish failure'); END;").unwrap();
                assert!(
                    store
                        .update_connection(next, input.password_for("custom").as_deref(), &secrets)
                        .is_err()
                );
                db.execute_batch("DROP TRIGGER reject_publish").unwrap();
            } else {
                secrets
                    .stage_account_update(
                        "a",
                        &serde_json::to_string(&next).unwrap(),
                        input.password_for("custom").as_deref(),
                    )
                    .unwrap();
            }
            store
                .set_signature("a", "Updated separately".into())
                .unwrap();
            store.set_account_alias("a", "单独更新别名".into()).unwrap();
            store.recover_account_updates(&secrets).unwrap();
            assert_eq!(store.get("a").unwrap().signature, "Updated separately");
            assert_eq!(store.get("a").unwrap().alias, "单独更新别名");
            assert_eq!(store.get("a").unwrap().smtp_port, 587);
            assert_eq!(secrets.load("a").unwrap().as_deref(), Some("new-secret"));
        }
    }

    #[test]
    fn staging_failure_does_not_change_config_or_active_secret() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "old-secret", &secrets)
            .unwrap();
        let db = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
        db.execute_batch("CREATE TRIGGER reject_stage BEFORE INSERT ON pending_account_updates BEGIN SELECT RAISE(ABORT, 'simulated stage failure'); END;").unwrap();
        let input: Update =
            serde_json::from_value(serde_json::json!({"password":"new-secret", "smtpPort":587}))
                .unwrap();
        assert!(
            store
                .update_connection(
                    input.apply(store.get("a").unwrap()).unwrap(),
                    input.password_for("custom").as_deref(),
                    &secrets
                )
                .is_err()
        );
        assert_eq!(
            config::Store::load(dir.path().into())
                .unwrap()
                .get("a")
                .unwrap()
                .smtp_port,
            465
        );
        assert_eq!(secrets.load("a").unwrap().as_deref(), Some("old-secret"));
    }

    #[test]
    fn interrupted_update_recovers_matching_configuration_and_encrypted_secret() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "old-secret", &secrets)
            .unwrap();
        let input: Update =
            serde_json::from_value(serde_json::json!({"password":"new-secret", "smtpPort":587}))
                .unwrap();
        let next = input.apply(store.get("a").unwrap()).unwrap();
        secrets
            .stage_account_update(
                "a",
                &serde_json::to_string(&next).unwrap(),
                input.password_for("custom").as_deref(),
            )
            .unwrap();
        assert!(secrets.load("a").is_err(), "提交未完成时不加载旧密码");
        drop(store);
        let mut reloaded = config::Store::load(dir.path().into()).unwrap();
        reloaded.recover_account_updates(&secrets).unwrap();
        assert_eq!(reloaded.get("a").unwrap().smtp_port, 587);
        assert_eq!(secrets.load("a").unwrap().as_deref(), Some("new-secret"));
        assert!(secrets.pending_account_updates().unwrap().is_empty());
        let db = std::fs::read(dir.path().join("local.db")).unwrap();
        assert!(!db.windows(10).any(|w| w == b"new-secret"));
    }
    #[test]
    fn orphaned_pending_update_does_not_disable_the_other_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "a-old", &secrets)
            .unwrap();
        let mut b = original();
        b.id = "b".into();
        b.email = "b@example.test".into();
        store.add_with_password(b, "b-old", &secrets).unwrap();
        let next = Update::default().apply(store.get("a").unwrap()).unwrap();
        secrets
            .stage_account_update("a", &serde_json::to_string(&next).unwrap(), Some("a-new"))
            .unwrap();
        // 移除的 JSON 已提交，但在删除 SQLite 凭据与 pending 前退出。
        store.accounts.retain(|a| a.id != "a");
        store.save().unwrap();
        let mut restarted = config::Store::load(dir.path().into()).unwrap();
        restarted.recover_account_updates(&secrets).unwrap();
        assert!(secrets.pending_account_updates().unwrap().is_empty());
        assert_eq!(secrets.load("b").unwrap().as_deref(), Some("b-old"));
        assert!(restarted.get("a").is_none());
    }

    #[test]
    fn broken_pending_update_isolated_and_never_falls_back_to_old_password() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = credentials::Store::open(dir.path()).unwrap();
        let mut store = config::Store::load(dir.path().into()).unwrap();
        store
            .add_with_password(original(), "a-old", &secrets)
            .unwrap();
        let mut b = original();
        b.id = "b".into();
        b.email = "b@example.test".into();
        store.add_with_password(b, "b-old", &secrets).unwrap();
        for id in ["a", "b"] {
            let input: Update =
                serde_json::from_value(serde_json::json!({"smtpPort":587})).unwrap();
            let next = input.apply(store.get(id).unwrap()).unwrap();
            secrets
                .stage_account_update(
                    id,
                    &serde_json::to_string(&next).unwrap(),
                    Some("new-secret"),
                )
                .unwrap();
        }
        let db = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
        db.execute(
            "UPDATE pending_account_updates SET account_json='{' WHERE account_id='a'",
            [],
        )
        .unwrap();
        store.recover_account_updates(&secrets).unwrap();
        assert!(
            secrets.load("a").is_err(),
            "未完成恢复的账户不能读取旧授权码"
        );
        assert!(store.recover_account_update("a", &secrets).is_err());
        assert_eq!(store.get("b").unwrap().smtp_port, 587);
        assert_eq!(secrets.load("b").unwrap().as_deref(), Some("new-secret"));
        assert_eq!(secrets.pending_account_updates().unwrap().len(), 1);
    }

    #[test]
    fn probe_classifies_proxy_errors_accurately() {
        use crate::proxy::ProxyError;
        assert_eq!(
            Probe::from_result(Err(ProxyError::AuthFailed("bad auth".into()).into())).category,
            "authorization"
        );
        assert_eq!(
            Probe::from_result(Err(ProxyError::Unreachable("timeout".into()).into())).category,
            "network"
        );
        assert_eq!(
            Probe::from_result(Err(ProxyError::ConnectFailed("refused".into()).into())).category,
            "network"
        );
        assert_eq!(
            Probe::from_result(Err(ProxyError::Config("bad port".into()).into())).category,
            "configuration"
        );
    }

    #[test]
    fn repair_normalizes_gmail_password_and_preserves_non_gmail_internal_spaces() {
        let mut gmail = original();
        gmail.kind = "gmail".into();
        let existing = AccountSecrets::password_only("old");
        let input: Update = serde_json::from_value(serde_json::json!({
            "password": " abcd efgh\tijkl\u{3000}mnop "
        }))
        .unwrap();
        let (_, resolved) = input.resolve_secrets(&gmail, Some(&existing)).unwrap();
        assert_eq!(resolved.password, "abcdefghijklmnop");

        let custom = original();
        let input: Update = serde_json::from_value(serde_json::json!({
            "password": " keep inner space "
        }))
        .unwrap();
        let (_, resolved) = input.resolve_secrets(&custom, Some(&existing)).unwrap();
        assert_eq!(resolved.password, "keep inner space");
    }

    #[test]
    fn proxy_update_keeps_receive_epoch_and_honors_password_retention_and_clear_semantics() {
        let old = original();
        let base_secrets = AccountSecrets::password_only("mail-pw");

        // 1. 启用带密码的 SOCKS5 代理：递增 connection_revision，不递增 receive_epoch
        let enable: Update = serde_json::from_value(serde_json::json!({
            "proxy": {
                "enabled": true,
                "kind": "socks5",
                "host": "127.0.0.1",
                "port": 7897,
                "username": "alice",
                "password": "proxy-pw-1"
            }
        }))
        .unwrap();
        let (acct1, sec1) = enable.resolve_secrets(&old, Some(&base_secrets)).unwrap();
        assert_eq!(acct1.connection_revision, 2);
        assert_eq!(acct1.receive_epoch, 1);
        assert_eq!(acct1.archive_dirs, old.archive_dirs);
        assert_eq!(acct1.alias, old.alias);
        assert_eq!(acct1.signature, old.signature);
        assert!(acct1.proxy.enabled);
        assert!(acct1.proxy.has_password);
        assert_eq!(sec1.proxy_password.as_deref(), Some("proxy-pw-1"));

        // 2. 省略 proxy 字段（如 reconnect_account）：保持原代理配置与密码不变
        let omit = Update::default();
        let (acct2, sec2) = omit.resolve_secrets(&acct1, Some(&sec1)).unwrap();
        assert_eq!(acct2.proxy, acct1.proxy);
        assert_eq!(sec2, sec1);

        // 3. proxy.password 为空且 clearPassword=false：保留原代理密码
        let keep_pw: Update = serde_json::from_value(serde_json::json!({
            "proxy": {
                "enabled": true,
                "kind": "http",
                "host": "127.0.0.1",
                "port": 7890,
                "username": "alice",
                "password": "",
                "clearPassword": false
            }
        }))
        .unwrap();
        let (acct3, sec3) = keep_pw.resolve_secrets(&acct2, Some(&sec2)).unwrap();
        assert_eq!(acct3.proxy.kind, config::ProxyKind::Http);
        assert_eq!(acct3.proxy.port, 7890);
        assert!(acct3.proxy.has_password);
        assert_eq!(sec3.proxy_password.as_deref(), Some("proxy-pw-1"));

        // 4. clearPassword=true：清除代理密码
        let clear_pw: Update = serde_json::from_value(serde_json::json!({
            "proxy": {
                "enabled": true,
                "kind": "http",
                "host": "127.0.0.1",
                "port": 7890,
                "username": "alice",
                "password": "",
                "clearPassword": true
            }
        }))
        .unwrap();
        let (acct4, sec4) = clear_pw.resolve_secrets(&acct3, Some(&sec3)).unwrap();
        assert!(!acct4.proxy.has_password);
        assert_eq!(sec4.proxy_password, None);

        // 5. 清空 username：同步清除已保存代理密码
        let clear_user: Update = serde_json::from_value(serde_json::json!({
            "proxy": {
                "enabled": true,
                "kind": "socks5",
                "host": "127.0.0.1",
                "port": 7897,
                "username": "",
                "password": ""
            }
        }))
        .unwrap();
        let (acct5, sec5) = clear_user.resolve_secrets(&acct1, Some(&sec1)).unwrap();
        assert!(!acct5.proxy.has_password);
        assert_eq!(sec5.proxy_password, None);
    }

    #[test]
    fn interrupted_proxy_update_recovers_proxy_config_and_secret_atomically() {
        for config_was_published in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let cred_store = credentials::Store::open(dir.path()).unwrap();
            let mut store = config::Store::load(dir.path().into()).unwrap();
            store
                .add_with_password(original(), "old-secret", &cred_store)
                .unwrap();

            let input: Update = serde_json::from_value(serde_json::json!({
                "proxy": {
                    "enabled": true,
                    "kind": "socks5",
                    "host": "127.0.0.1",
                    "port": 7897,
                    "username": "proxy-u",
                    "password": "proxy-p-recovery"
                }
            }))
            .unwrap();
            let existing = cred_store.load_secrets("a").unwrap();
            let (next, next_secrets) = input
                .resolve_secrets(store.get("a").unwrap(), existing.as_ref())
                .unwrap();

            if config_was_published {
                let db = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
                db.execute_batch("CREATE TRIGGER reject_publish BEFORE UPDATE ON account_credentials BEGIN SELECT RAISE(ABORT, 'simulated publish failure'); END;").unwrap();
                assert!(
                    store
                        .update_connection_with_secrets(next, &next_secrets, &cred_store)
                        .is_err()
                );
                db.execute_batch("DROP TRIGGER reject_publish").unwrap();
            } else {
                cred_store
                    .stage_account_update_secrets(
                        "a",
                        &serde_json::to_string(&next).unwrap(),
                        &next_secrets,
                    )
                    .unwrap();
            }

            // 中断后单独修改签名与别名，恢复时不能覆盖，且必须完整恢复 proxy 与代理密码
            store
                .set_signature("a", "Separate signature".into())
                .unwrap();
            store
                .set_account_alias("a", "恢复后保留别名".into())
                .unwrap();
            store.recover_account_updates(&cred_store).unwrap();
            let recovered = store.get("a").unwrap();
            assert_eq!(recovered.signature, "Separate signature");
            assert_eq!(recovered.alias, "恢复后保留别名");
            assert_eq!(recovered.receive_epoch, 1);
            assert!(recovered.proxy.enabled);
            assert_eq!(recovered.proxy.kind, config::ProxyKind::Socks5);
            assert_eq!(recovered.proxy.host, "127.0.0.1");
            assert_eq!(recovered.proxy.port, 7897);
            assert_eq!(recovered.proxy.username, "proxy-u");
            assert!(recovered.proxy.has_password);
            assert_eq!(cred_store.load_secrets("a").unwrap(), Some(next_secrets));
            assert!(cred_store.pending_account_updates().unwrap().is_empty());
        }
    }
}
