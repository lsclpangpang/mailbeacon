//! 账号配置：服务器信息存成 JSON，授权码加密存入本地数据库；钥匙串只用于旧版迁移。

use std::{fs, io::Write, path::PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

const KEYCHAIN_SERVICE: &str = "MailPulse";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReceiveProtocol {
    #[default]
    Imap,
    Pop3,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    #[default]
    Socks5,
    Http,
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// 持久化在 accounts.json 并暴露给前端的代理设置；绝不包含明文代理密码。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ProxyConfig {
    pub enabled: bool,
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
}

/// 前端提交的代理配置输入（添加账号与连接修复共用）。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProxyInput {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub enabled: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub kind: ProxyKind,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub host: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub port: u16,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub clear_password: bool,
}

/// 规范化账号授权码/应用专用密码：
/// 仅 Gmail 去除所有空白字符（便于直接粘贴带空格的 16 位应用专用密码），其他邮箱仅去首尾空白。
pub(crate) fn normalize_password(kind: &str, raw: &str) -> String {
    if kind.eq_ignore_ascii_case("gmail") {
        raw.chars().filter(|c| !c.is_whitespace()).collect()
    } else {
        raw.trim().to_string()
    }
}

pub(crate) fn normalize_proxy_host(raw: &str, strict: bool) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        if strict {
            bail!("请填写代理服务器地址");
        }
        return Ok(String::new());
    }
    let normalized = if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1];
        if inner.parse::<std::net::Ipv6Addr>().is_ok() {
            inner
        } else if strict {
            bail!("代理服务器地址请填写有效主机名或 IP，不含协议或路径");
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    if strict
        && (normalized.is_empty()
            || normalized.chars().any(|c| {
                c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '[' | ']')
            })
            || (normalized.contains(':') && normalized.parse::<std::net::Ipv6Addr>().is_err()))
    {
        bail!("代理服务器地址请填写有效主机名或 IP，不含协议或路径");
    }
    Ok(normalized.to_string())
}

pub(crate) fn normalize_server_host(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let normalized = if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1];
        if inner.parse::<std::net::Ipv6Addr>().is_ok() {
            inner
        } else {
            bail!("服务器地址请填写有效主机名，不含协议或路径");
        }
    } else {
        trimmed
    };
    if normalized.is_empty()
        || normalized.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '[' | ']')
        })
        || (normalized.contains(':') && normalized.parse::<std::net::Ipv6Addr>().is_err())
    {
        bail!("服务器地址请填写有效主机名，不含协议或路径");
    }
    Ok(normalized.to_string())
}

/// 校验并归并代理配置与代理密码（支持保留、覆盖与清除语义）。
pub(crate) fn resolve_proxy(
    input: Option<&ProxyInput>,
    existing: Option<&ProxyConfig>,
    existing_proxy_password: Option<&str>,
) -> Result<(ProxyConfig, Option<String>)> {
    let Some(input) = input else {
        return Ok((
            existing.cloned().unwrap_or_default(),
            existing_proxy_password
                .filter(|p| !p.is_empty())
                .map(str::to_string),
        ));
    };
    let host = normalize_proxy_host(&input.host, input.enabled)?;
    if input.enabled && input.port == 0 {
        bail!("代理端口请填写 1～65535");
    }
    let username = input.username.trim().to_string();
    if username
        .chars()
        .any(|c| c == '\r' || c == '\n' || c.is_control())
    {
        bail!("代理用户名不能包含换行或控制字符");
    }
    let raw_new_password = input.password.as_deref().filter(|p| !p.is_empty());
    if let Some(password) = raw_new_password {
        if password
            .chars()
            .any(|c| c == '\r' || c == '\n' || c.is_control())
        {
            bail!("代理密码不能包含换行或控制字符");
        }
        if !input.clear_password && username.is_empty() {
            bail!("填写代理密码时请同时填写代理用户名");
        }
    }
    let final_password = if input.clear_password {
        None
    } else if let Some(password) = raw_new_password {
        Some(password.to_string())
    } else if username.is_empty() {
        None
    } else {
        existing_proxy_password
            .filter(|p| !p.is_empty())
            .map(str::to_string)
    };
    if let Some(password) = &final_password {
        if password
            .chars()
            .any(|c| c == '\r' || c == '\n' || c.is_control())
        {
            bail!("代理密码不能包含换行或控制字符");
        }
    }
    if input.kind == ProxyKind::Socks5 {
        if username.len() > 255 {
            bail!("SOCKS5 代理用户名不能超过 255 字节");
        }
        if final_password.as_ref().is_some_and(|p| p.len() > 255) {
            bail!("SOCKS5 代理密码不能超过 255 字节");
        }
    }
    let config = ProxyConfig {
        enabled: input.enabled,
        kind: input.kind,
        host,
        port: input.port,
        username,
        has_password: final_password.is_some(),
    };
    Ok((config, final_password))
}

/// 在仅持有旧配置的纯配置校验/应用阶段计算新的 `ProxyConfig`。
pub(crate) fn preview_proxy_update(
    input: Option<&ProxyInput>,
    existing: &ProxyConfig,
) -> Result<ProxyConfig> {
    let sentinel = if existing.has_password {
        Some("x")
    } else {
        None
    };
    let (config, _) = resolve_proxy(input, Some(existing), sentinel)?;
    Ok(config)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    #[serde(default = "initial_revision")]
    pub receive_epoch: u64,
    #[serde(default = "initial_revision")]
    pub connection_revision: u64,
    #[serde(default)]
    pub previous_archive_dirs: Vec<String>,
    /// exmail | qq | 163 | gmail | custom
    pub kind: String,
    pub email: String,
    /// 发信时显示的名字
    pub name: String,
    /// 用户自定义的展示别名（仅用于列表标签与侧栏展示，不影响发信人姓名）。
    #[serde(default)]
    pub alias: String,
    /// 新邮件、回复和转发时由编辑器插入的可编辑纯文本签名。
    #[serde(default)]
    pub signature: String,
    /// 每个账号独立的自动下载设置和已确认进度。
    #[serde(default)]
    pub auto_download: crate::auto_download::Settings,
    /// 邮件原文本地缓存：总量、后台预先下载的单封大小上限
    #[serde(default)]
    pub body_cache: BodyCacheSettings,
    /// 做过全量下载的父目录：里面已下载的邮件直接当缓存读（只读，不改不删）
    #[serde(default)]
    pub archive_dirs: Vec<String>,
    /// 收信协议；旧配置缺省为 IMAP。
    #[serde(default)]
    pub receive_protocol: ReceiveProtocol,
    /// POP3 接收服务器。仅 receiveProtocol=pop3 时使用。
    #[serde(default)]
    pub pop3_host: String,
    #[serde(default = "default_pop3_port")]
    pub pop3_port: u16,
    #[serde(default = "default_pop3_tls")]
    pub pop3_tls: bool,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// 网络代理设置；旧配置缺省为不启用代理。
    #[serde(default)]
    pub proxy: ProxyConfig,
}

pub(crate) fn initial_revision() -> u64 {
    1
}

/// 账号自定义别名的最大 Unicode 字符数。
pub const MAX_ACCOUNT_ALIAS_CHARS: usize = 24;

/// 规范化账号别名：将 `\r`/`\n`/`\t` 转为空格，移除其余控制字符，折叠连续空白并裁剪首尾；
/// 允许空字符串（表示恢复默认显示），最多 24 个字符。
pub fn normalize_account_alias(raw: &str) -> Result<String> {
    let mut normalized = String::with_capacity(raw.len());
    let mut pending_space = false;
    for c in raw.chars() {
        if matches!(c, '\r' | '\n' | '\t') {
            if !normalized.is_empty() {
                pending_space = true;
            }
        } else if c.is_control() {
            continue;
        } else if c.is_whitespace() {
            if !normalized.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                normalized.push(' ');
                pending_space = false;
            }
            normalized.push(c);
        }
    }
    if normalized.chars().count() > MAX_ACCOUNT_ALIAS_CHARS {
        bail!("邮箱别名最多 24 个字符");
    }
    Ok(normalized)
}

/// 目录路径比较用：去掉首尾空白和末尾的分隔符（根目录除外）
fn normalize_dir(path: &str) -> String {
    let path = path.trim();
    let trimmed = path.trim_end_matches(['/', '\\']);
    // 根目录和盘符根（C:\）去掉分隔符就变了意思
    if trimmed.is_empty() || trimmed.ends_with(':') {
        path[..(trimmed.len() + 1).min(path.len())].to_string()
    } else {
        trimmed.to_string()
    }
}

/// 邮件原文本地缓存的设置（每个账号一份）
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BodyCacheSettings {
    /// 后台预先把收件箱的邮件下到本地
    pub enabled: bool,
    /// 这个账号的缓存总量上限（MB）
    pub limit_mb: u32,
    /// 历史邮件预热的单封上限；新到邮件使用本地存储的 32 MB 上限
    pub max_mail_mb: u32,
    /// 自动清理超过这些天的本机缓存；0 为关闭
    pub auto_cleanup_days: u32,
}

impl Default for BodyCacheSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            limit_mb: 2048,
            max_mail_mb: 5,
            auto_cleanup_days: 0,
        }
    }
}

impl BodyCacheSettings {
    /// 总量 64 MB～100 GB；单封 1～32 MB（更大的邮件不落盘），且不超过总量
    pub fn check(&self) -> Result<()> {
        if !(64..=102_400).contains(&self.limit_mb) {
            bail!("缓存总量请填 64～102400 MB");
        }
        if !(1..=32).contains(&self.max_mail_mb) {
            bail!("单封大小上限请填 1～32 MB");
        }
        if self.max_mail_mb > self.limit_mb {
            bail!("单封大小上限不能超过缓存总量");
        }
        if self.auto_cleanup_days > 36_500 {
            bail!("自动清理期限请填 1～36500 天，或关闭自动清理");
        }
        Ok(())
    }

    pub fn limit_bytes(&self) -> u64 {
        u64::from(self.limit_mb) * 1024 * 1024
    }

    pub fn max_mail_bytes(&self) -> u32 {
        self.max_mail_mb * 1024 * 1024
    }
}

/// 「添加邮箱」表单
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAccount {
    pub kind: String,
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub alias: Option<String>,
    pub receive_protocol: Option<ReceiveProtocol>,
    pub pop3_host: Option<String>,
    pub pop3_port: Option<u16>,
    pub pop3_tls: Option<bool>,
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    #[serde(default)]
    pub proxy: Option<ProxyInput>,
}

fn default_pop3_port() -> u16 {
    995
}
fn default_pop3_tls() -> bool {
    true
}

/// 常见邮箱的服务器地址：(IMAP, SMTP)，端口统一 993 / 465。
fn preset(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "exmail" => Some(("imap.exmail.qq.com", "smtp.exmail.qq.com")),
        "qq" => Some(("imap.qq.com", "smtp.qq.com")),
        "163" => Some(("imap.163.com", "smtp.163.com")),
        "126" => Some(("imap.126.com", "smtp.126.com")),
        "gmail" => Some(("imap.gmail.com", "smtp.gmail.com")),
        _ => None,
    }
}

fn pop3_preset(kind: &str) -> Option<&'static str> {
    match kind {
        "exmail" => Some("pop.exmail.qq.com"),
        "qq" => Some("pop.qq.com"),
        "163" => Some("pop.163.com"),
        "126" => Some("pop.126.com"),
        "gmail" => Some("pop.gmail.com"),
        _ => None,
    }
}

impl NewAccount {
    pub fn into_account(self, id: String) -> Result<(Account, crate::credentials::AccountSecrets)> {
        let email = self.email.trim().to_string();
        if !email.contains('@') {
            bail!("邮箱地址格式不对");
        }
        let password = normalize_password(&self.kind, &self.password);
        if password.is_empty() {
            bail!("请填写授权码");
        }
        let (proxy, proxy_password) = resolve_proxy(self.proxy.as_ref(), None, None)?;
        let receive_protocol = self.receive_protocol.unwrap_or_default();
        let (imap_host, smtp_host) = match preset(&self.kind) {
            Some((i, s)) => (i.to_string(), s.to_string()),
            None => {
                let imap_host = match self.imap_host.filter(|h| !h.trim().is_empty()) {
                    Some(host) => normalize_server_host(&host)?,
                    None if receive_protocol == ReceiveProtocol::Pop3 => String::new(),
                    None => return Err(anyhow!("请填写 IMAP 服务器")),
                };
                let smtp_host = self
                    .smtp_host
                    .filter(|h| !h.trim().is_empty())
                    .ok_or_else(|| anyhow!("请填写 SMTP 服务器"))?;
                (imap_host, normalize_server_host(&smtp_host)?)
            }
        };
        let pop3_host = match self
            .pop3_host
            .filter(|h| !h.trim().is_empty())
            .or_else(|| pop3_preset(&self.kind).map(str::to_string))
        {
            Some(host) => normalize_server_host(&host)?,
            None => String::new(),
        };
        if receive_protocol == ReceiveProtocol::Pop3 && pop3_host.is_empty() {
            bail!("请填写 POP3 服务器");
        }
        let pop3_port = self.pop3_port.unwrap_or(995);
        let imap_port = self.imap_port.unwrap_or(993);
        let smtp_port = self.smtp_port.unwrap_or(465);
        if pop3_port == 0 || imap_port == 0 || smtp_port == 0 {
            bail!("端口请填写 1～65535");
        }
        let name = match self.name.trim() {
            "" => email.split('@').next().unwrap_or(&email).to_string(),
            n => n.to_string(),
        };
        let alias = match self.alias.as_deref() {
            Some(raw) => normalize_account_alias(raw)?,
            None => String::new(),
        };
        let acct = Account {
            id,
            receive_epoch: 1,
            connection_revision: 1,
            previous_archive_dirs: Vec::new(),
            kind: self.kind,
            email,
            name,
            alias,
            signature: String::new(),
            auto_download: Default::default(),
            body_cache: Default::default(),
            archive_dirs: Vec::new(),
            receive_protocol,
            pop3_host,
            pop3_port,
            pop3_tls: self.pop3_tls.unwrap_or(true),
            imap_host,
            imap_port,
            smtp_host,
            smtp_port,
            proxy,
        };
        Ok((
            acct,
            crate::credentials::AccountSecrets::new(password, proxy_password),
        ))
    }
}

pub struct Store {
    path: PathBuf,
    pub accounts: Vec<Account>,
}

impl Store {
    pub fn load(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        let path = dir.join("accounts.json");
        let accounts = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("{} 格式错误", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, accounts })
    }

    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(&self.accounts)?)?;
        file.sync_all()?;
        fs::rename(&tmp, &self.path)?;
        #[cfg(unix)]
        if let Some(parent) = self.path.parent() {
            // rename 已提交，之后的目录耐久性错误不能让调用方回滚成旧内存配置。
            if let Err(error) = fs::File::open(parent).and_then(|dir| dir.sync_all()) {
                eprintln!("账号配置已保存，但目录同步失败：{error}");
            }
        }
        Ok(())
    }

    /// 配置目录，其他本地状态（如 POP3 已读记录）也放在这里。
    pub fn dir(&self) -> PathBuf {
        self.path.parent().map(PathBuf::from).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// 保存新账号及本地授权码；失败时恢复内存并尽力清理本次新增的凭据。
    /// JSON 和 SQLite 分别持久化，不承诺两者在断电时构成同一个原子事务。
    #[allow(dead_code)]
    pub fn add_with_password(
        &mut self,
        account: Account,
        password: &str,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        self.add_with_secrets(
            account,
            &crate::credentials::AccountSecrets::password_only(password),
            credentials,
        )
    }

    /// 保存新账号及完整本地凭据（含可选代理密码）；失败时恢复内存并尽力清理本次新增的凭据。
    pub fn add_with_secrets(
        &mut self,
        account: Account,
        secrets: &crate::credentials::AccountSecrets,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        if self.accounts.iter().any(|a| a.id == account.id) {
            bail!("账号标识已存在，请重试添加");
        }
        if self
            .accounts
            .iter()
            .any(|a| a.email.eq_ignore_ascii_case(&account.email))
        {
            bail!("这个邮箱已经添加过了");
        }
        // 即使 JSON 中没有账号，也不能覆盖之前保存但尚未关联的授权码。
        if credentials.load_secrets(&account.id)?.is_some() {
            bail!("账号标识已有本地授权码，请重试添加");
        }
        let id = account.id.clone();
        let previous_len = self.accounts.len();
        let normalized = crate::credentials::AccountSecrets::new(
            secrets.password.clone(),
            secrets.proxy_password.clone(),
        );
        let result = (|| {
            credentials.save_secrets(&id, &normalized)?;
            if credentials.load_secrets(&id)?.as_ref() != Some(&normalized) {
                bail!("本地授权码保存后校验失败");
            }
            self.accounts.push(account);
            self.save().context("保存账号配置失败")
        })();
        if let Err(error) = result {
            self.accounts.truncate(previous_len);
            if let Err(cleanup) = credentials.remove(&id) {
                return Err(error.context(format!(
                    "添加账号失败，且无法清理本次保存的授权码：{cleanup:#}"
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    /// 移除账号及本地授权码；凭据删除失败时尝试恢复原账号配置。
    /// 调用方应在成功后停止后台任务和清理缓存，避免失败时留下半删除的运行状态。
    pub fn remove_with_password(
        &mut self,
        id: &str,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        if self.get(id).is_none() {
            bail!("账号不存在");
        }
        let previous = self.accounts.clone();
        self.accounts.retain(|a| a.id != id);
        if let Err(error) = self.save() {
            self.accounts = previous;
            return Err(error.context("保存移除后的账号配置失败"));
        }
        if let Err(error) = credentials.remove(id) {
            self.accounts = previous;
            if let Err(rollback) = self.save() {
                return Err(error.context(format!(
                    "删除本地授权码失败，恢复账号配置也失败：{rollback:#}"
                )));
            }
            return Err(error.context("删除本地授权码失败，已恢复账号配置"));
        }
        Ok(())
    }

    /// 更新同一账户；恢复记录只含配置和独立加密密文，从不存明文授权码。
    #[allow(dead_code)]
    pub fn update_connection(
        &mut self,
        next: Account,
        password: Option<&str>,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        self.recover_account_update(&next.id, credentials)?;
        let existing = credentials.load_secrets(&next.id)?;
        let secrets = match password {
            Some(p) => crate::credentials::AccountSecrets::new(
                p.to_string(),
                existing.and_then(|s| s.proxy_password),
            ),
            None => existing.ok_or_else(|| anyhow!("没有已保存的授权码，请填写新授权码"))?,
        };
        self.update_connection_with_secrets(next, &secrets, credentials)
    }

    /// 更新同一账户及其完整凭据（含可选代理密码）；通过 pending_account_updates 保障崩溃可原子恢复。
    pub fn update_connection_with_secrets(
        &mut self,
        next: Account,
        secrets: &crate::credentials::AccountSecrets,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        self.recover_account_update(&next.id, credentials)?;
        let index = self
            .accounts
            .iter()
            .position(|a| a.id == next.id)
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let old = self.accounts[index].clone();
        if next.email != old.email || next.receive_protocol != old.receive_protocol {
            bail!("不能在修复时更换邮箱身份或协议");
        }
        if next.connection_revision
            != old
                .connection_revision
                .checked_add(1)
                .ok_or_else(|| anyhow!("配置版本已耗尽"))?
        {
            bail!("账户设置已更新，请重新打开后重试");
        }
        credentials.stage_account_update_secrets(
            &next.id,
            &serde_json::to_string(&next)?,
            secrets,
        )?;
        self.accounts[index] = next.clone();
        if let Err(error) = self.save() {
            self.accounts[index] = old;
            credentials
                .cancel_account_update(&next.id)
                .context("保存失败，取消恢复记录也失败；请重启完成恢复")?;
            return Err(error.context("保存失败，仍保留原设置"));
        }
        credentials
            .finish_account_update(&next.id)
            .context("设置已写入，授权码提交尚未完成；请重试或重启恢复")
    }

    /// 启动时先完成中断的提交，再加载任何网络连接的凭据。
    pub fn recover_account_updates(
        &mut self,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        self.recover_account_updates_matching(None, credentials)
    }

    /// 运行时只恢复持有账户门禁的这一项，不能替另一个连接发布凭据。
    pub fn recover_account_update(
        &mut self,
        id: &str,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        self.recover_account_updates_matching(Some(id), credentials)
    }

    fn recover_account_updates_matching(
        &mut self,
        only: Option<&str>,
        credentials: &crate::credentials::Store,
    ) -> Result<()> {
        for (id, json) in credentials.pending_account_updates()? {
            if only.is_some_and(|requested| requested != id) {
                continue;
            }
            let restored = (|| -> Result<()> {
                let Some(index) = self.accounts.iter().position(|a| a.id == id) else {
                    // 账号移除的 JSON 已提交，但清理凭据前退出；不能让孤儿日志禁用其他邮箱。
                    credentials.cancel_account_update(&id)?;
                    return Ok(());
                };
                let next: Account = serde_json::from_str(&json).context("账户更新恢复记录损坏")?;
                if next.id != id
                    || next.email != self.accounts[index].email
                    || next.receive_protocol != self.accounts[index].receive_protocol
                {
                    bail!("账户更新恢复身份不匹配");
                }
                let recovered =
                    crate::account_repair::recover_configuration(&self.accounts[index], &next)?;
                let old = std::mem::replace(&mut self.accounts[index], recovered);
                if let Err(error) = self.save() {
                    self.accounts[index] = old;
                    return Err(error.context("无法恢复账户配置"));
                }
                credentials.finish_account_update(&id)?;
                Ok(())
            })();
            if let Err(error) = restored {
                if only.is_some() {
                    return Err(error);
                }
                // 启动恢复按账户隔离。未完成项仍保留；credentials.load 拒绝读它的旧密码。
                eprintln!("账号 {id} 的连接更新未恢复，已暂停此邮箱：{error:#}");
            }
        }
        Ok(())
    }

    /// 原子保存自动下载配置和进度；写盘失败时恢复内存状态。
    pub fn set_auto_download(
        &mut self,
        id: &str,
        settings: crate::auto_download::Settings,
    ) -> Result<Account> {
        let index = self
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let previous = std::mem::replace(&mut self.accounts[index].auto_download, settings);
        if let Err(error) = self.save() {
            self.accounts[index].auto_download = previous;
            return Err(error.context("保存自动下载设置或进度失败"));
        }
        Ok(self.accounts[index].clone())
    }

    /// 保存指定账号的邮件缓存设置；不合理的值直接拒绝，落盘失败时恢复原来的内存值。
    pub fn set_body_cache(&mut self, id: &str, settings: BodyCacheSettings) -> Result<Account> {
        settings.check()?;
        let index = self
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let previous = std::mem::replace(&mut self.accounts[index].body_cache, settings);
        if let Err(error) = self.save() {
            self.accounts[index].body_cache = previous;
            return Err(error.context("保存缓存设置失败"));
        }
        Ok(self.accounts[index].clone())
    }

    /// 记下一个全量下载目录（已有就不重复）；落盘失败时恢复原来的内存值。
    /// 返回这次是否新加了。
    pub fn add_archive_dir(&mut self, id: &str, path: &str) -> Result<bool> {
        let path = normalize_dir(path);
        if path.is_empty() {
            bail!("目录不能为空");
        }
        let index = self
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let dirs = &mut self.accounts[index].archive_dirs;
        if dirs.iter().any(|d| normalize_dir(d) == path) {
            return Ok(false);
        }
        dirs.push(path);
        if let Err(error) = self.save() {
            self.accounts[index].archive_dirs.pop();
            return Err(error.context("保存下载目录失败"));
        }
        Ok(true)
    }

    /// 不再把这个目录当缓存用；只删记录，不碰磁盘上的文件。
    pub fn remove_archive_dir(&mut self, id: &str, path: &str) -> Result<Account> {
        let path = normalize_dir(path);
        let index = self
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let previous = self.accounts[index].archive_dirs.clone();
        self.accounts[index]
            .archive_dirs
            .retain(|d| normalize_dir(d) != path);
        if let Err(error) = self.save() {
            self.accounts[index].archive_dirs = previous;
            return Err(error.context("保存下载目录失败"));
        }
        Ok(self.accounts[index].clone())
    }

    /// 保存指定账号的签名；落盘失败时恢复原来的内存值。
    pub fn set_signature(&mut self, id: &str, signature: String) -> Result<Account> {
        let index = self
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let previous = std::mem::replace(&mut self.accounts[index].signature, signature);
        if let Err(error) = self.save() {
            self.accounts[index].signature = previous;
            return Err(error.context("保存签名失败"));
        }
        Ok(self.accounts[index].clone())
    }

    /// 保存指定账号的展示别名；空值表示恢复默认显示，落盘失败时恢复原来的内存值。
    pub fn set_account_alias(&mut self, id: &str, alias: String) -> Result<Account> {
        let alias = normalize_account_alias(&alias)?;
        let index = self
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| anyhow!("账号不存在"))?;
        let previous = std::mem::replace(&mut self.accounts[index].alias, alias);
        if let Err(error) = self.save() {
            self.accounts[index].alias = previous;
            return Err(error.context("保存邮箱别名失败"));
        }
        Ok(self.accounts[index].clone())
    }

    /// 按指定 ID 顺序重排账号列表；落盘失败时恢复原内存顺序。
    pub fn reorder_accounts(&mut self, account_ids: &[String]) -> Result<Vec<String>> {
        if account_ids.len() != self.accounts.len() {
            bail!("账号列表已变化，请刷新后重试");
        }
        let mut seen = std::collections::HashSet::with_capacity(account_ids.len());
        let mut positions = Vec::with_capacity(account_ids.len());
        for id in account_ids {
            if !seen.insert(id.as_str()) {
                bail!("账号顺序包含重复项");
            }
            let Some(pos) = self.accounts.iter().position(|a| a.id == *id) else {
                bail!("账号列表已变化，请刷新后重试");
            };
            positions.push(pos);
        }
        if positions.iter().enumerate().all(|(i, &pos)| i == pos) {
            return Ok(self.accounts.iter().map(|a| a.id.clone()).collect());
        }
        let previous = self.accounts.clone();
        self.accounts = positions
            .into_iter()
            .map(|pos| previous[pos].clone())
            .collect();
        if let Err(error) = self.save() {
            self.accounts = previous;
            return Err(error.context("保存账号顺序失败"));
        }
        Ok(self.accounts.iter().map(|a| a.id.clone()).collect())
    }
}

/// 只在旧账号尚无本地凭据时读取旧钥匙串；保留原条目供旧版回退使用。
pub fn load_legacy_password(id: &str) -> Result<String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, id)?
        .get_password()
        .context("从旧版钥匙串迁移授权码失败，可重启后重试")
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD_ACCOUNT: &str = r#"{"id":"test","kind":"qq","email":"test@example.com","name":"测试","imapHost":"imap.example.com","imapPort":993,"smtpHost":"smtp.example.com","smtpPort":465}"#;

    fn test_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "mailpulse-config-{label}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ))
    }

    fn credential_account(id: &str, email: &str) -> Account {
        let mut account: Account = serde_json::from_str(OLD_ACCOUNT).unwrap();
        account.id = id.into();
        account.email = email.into();
        account
    }

    fn block_credential_deletion(dir: &std::path::Path) {
        let conn = rusqlite::Connection::open(dir.join("local.db")).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER refuse_credentials_delete BEFORE DELETE ON account_credentials
             BEGIN SELECT RAISE(ABORT, 'credential deletion blocked'); END;",
        )
        .unwrap();
    }

    #[test]
    fn account_credentials_add_and_remove_persist_together() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store
            .add_with_password(
                credential_account("new", "new@example.test"),
                "account-test-secret",
                &credentials,
            )
            .unwrap();
        assert!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .get("new")
                .is_some()
        );
        assert_eq!(
            credentials.load("new").unwrap().as_deref(),
            Some("account-test-secret")
        );
        let json = fs::read_to_string(dir.path().join("accounts.json")).unwrap();
        assert!(!json.contains("account-test-secret"));

        store.remove_with_password("new", &credentials).unwrap();
        assert!(store.accounts.is_empty());
        assert!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .accounts
                .is_empty()
        );
        assert!(credentials.load("new").unwrap().is_none());
    }

    #[test]
    fn account_credentials_add_json_failure_restores_memory_and_removes_new_secret() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.save().unwrap();
        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        assert!(
            store
                .add_with_password(
                    credential_account("new", "new@example.test"),
                    "secret",
                    &credentials
                )
                .is_err()
        );
        assert!(store.accounts.is_empty());
        assert!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .accounts
                .is_empty()
        );
        assert!(credentials.load("new").unwrap().is_none());
    }

    #[test]
    fn account_credentials_add_cleanup_failure_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.save().unwrap();
        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        block_credential_deletion(dir.path());
        let error = store
            .add_with_password(
                credential_account("new", "new@example.test"),
                "secret",
                &credentials,
            )
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("credential deletion blocked"),
            "{error:#}"
        );
        assert!(store.accounts.is_empty());
        assert!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .accounts
                .is_empty()
        );
        assert_eq!(credentials.load("new").unwrap().as_deref(), Some("secret"));
    }

    #[test]
    fn account_credentials_add_database_failure_does_not_publish_account() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.save().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER refuse_credentials_insert BEFORE INSERT ON account_credentials
             BEGIN SELECT RAISE(ABORT, 'credential insert blocked'); END;",
        )
        .unwrap();
        assert!(
            store
                .add_with_password(
                    credential_account("new", "new@example.test"),
                    "secret",
                    &credentials,
                )
                .is_err()
        );
        assert!(store.accounts.is_empty());
        assert!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .accounts
                .is_empty()
        );
        assert!(credentials.load("new").unwrap().is_none());
    }

    #[test]
    fn account_credentials_remove_database_failure_restores_account_json_and_memory() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store
            .add_with_password(
                credential_account("kept", "kept@example.test"),
                "secret",
                &credentials,
            )
            .unwrap();
        block_credential_deletion(dir.path());
        assert!(store.remove_with_password("kept", &credentials).is_err());
        assert!(store.get("kept").is_some());
        assert!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .get("kept")
                .is_some()
        );
        assert_eq!(credentials.load("kept").unwrap().as_deref(), Some("secret"));
    }

    #[test]
    fn account_credentials_remove_json_failure_keeps_secret_and_account() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store
            .add_with_password(
                credential_account("kept", "kept@example.test"),
                "secret",
                &credentials,
            )
            .unwrap();
        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        assert!(store.remove_with_password("kept", &credentials).is_err());
        assert!(store.get("kept").is_some());
        assert!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .get("kept")
                .is_some()
        );
        assert_eq!(credentials.load("kept").unwrap().as_deref(), Some("secret"));
    }

    #[test]
    fn account_credentials_add_rejects_duplicate_ids_emails_and_orphan_secret() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store
            .add_with_password(
                credential_account("kept", "kept@example.test"),
                "original",
                &credentials,
            )
            .unwrap();
        for account in [
            credential_account("kept", "different@example.test"),
            credential_account("different", "KEPT@EXAMPLE.TEST"),
        ] {
            assert!(
                store
                    .add_with_password(account, "replacement", &credentials)
                    .is_err()
            );
        }
        credentials.save("orphan", "orphan-secret").unwrap();
        assert!(
            store
                .add_with_password(
                    credential_account("orphan", "orphan@example.test"),
                    "replacement",
                    &credentials
                )
                .is_err()
        );
        assert_eq!(store.accounts.len(), 1);
        assert_eq!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .accounts
                .len(),
            1
        );
        assert_eq!(
            credentials.load("kept").unwrap().as_deref(),
            Some("original")
        );
        assert_eq!(
            credentials.load("orphan").unwrap().as_deref(),
            Some("orphan-secret")
        );
        assert!(credentials.load("different").unwrap().is_none());
    }

    #[test]
    fn automatic_download_defaults_off_and_persists_checkpoint() {
        let dir = test_dir("auto-download");
        let mut store = Store::load(dir.clone()).unwrap();
        store
            .accounts
            .push(serde_json::from_str(OLD_ACCOUNT).unwrap());
        assert!(!store.get("test").unwrap().auto_download.enabled);
        let settings = crate::auto_download::Settings {
            filter_mode: crate::auto_download::FilterMode::None,
            keywords: Vec::new(),
            enabled: true,
            directory: dir.display().to_string(),
            revision: 1,
            checkpoint: Some(crate::auto_download::Checkpoint {
                uid_validity: 42,
                last_uid: 100,
            }),
            saved_count: 0,
            last_path: None,
            ..Default::default()
        };
        store.set_auto_download("test", settings.clone()).unwrap();
        let loaded = Store::load(dir.clone()).unwrap();
        assert_eq!(loaded.get("test").unwrap().auto_download, settings);
        fs::create_dir(dir.join("accounts.json.tmp")).unwrap();
        assert!(store.set_auto_download("test", Default::default()).is_err());
        assert_eq!(store.get("test").unwrap().auto_download, settings);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mail_cache_defaults_on_and_rejects_nonsense_sizes() {
        let dir = test_dir("body-cache");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("accounts.json"), format!("[{OLD_ACCOUNT}]")).unwrap();
        let mut store = Store::load(dir.clone()).unwrap();
        let cache = store.get("test").unwrap().body_cache;
        assert_eq!(
            cache,
            BodyCacheSettings {
                enabled: true,
                limit_mb: 2048,
                max_mail_mb: 5,
                auto_cleanup_days: 0,
            },
            "老配置默认开启：总量 2048 MB，单封 5 MB"
        );
        let wanted = BodyCacheSettings {
            enabled: false,
            limit_mb: 4096,
            max_mail_mb: 10,
            auto_cleanup_days: 30,
        };
        store.set_body_cache("test", wanted).unwrap();
        assert_eq!(
            Store::load(dir.clone())
                .unwrap()
                .get("test")
                .unwrap()
                .body_cache,
            wanted
        );
        for bad in [
            BodyCacheSettings {
                auto_cleanup_days: 36_501,
                ..wanted
            },
            BodyCacheSettings {
                limit_mb: 10,
                ..wanted
            },
            BodyCacheSettings {
                max_mail_mb: 0,
                ..wanted
            },
            BodyCacheSettings {
                max_mail_mb: 33,
                ..wanted
            },
            BodyCacheSettings {
                limit_mb: 100,
                max_mail_mb: 200,
                ..wanted
            },
        ] {
            assert!(store.set_body_cache("test", bad).is_err(), "{bad:?}");
        }
        assert_eq!(store.get("test").unwrap().body_cache, wanted, "出错时不改");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_accounts_load_with_empty_signature_and_persist_changes() {
        let dir = test_dir("migration");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("accounts.json"), format!("[{OLD_ACCOUNT}]")).unwrap();
        let mut store = Store::load(dir.clone()).unwrap();
        assert_eq!(store.get("test").unwrap().signature, "");
        let updated = store
            .set_signature("test", "张三\n产品团队".into())
            .unwrap();
        assert_eq!(updated.email, "test@example.com");
        assert_eq!(updated.imap_host, "imap.example.com");
        assert_eq!(
            Store::load(dir.clone())
                .unwrap()
                .get("test")
                .unwrap()
                .signature,
            "张三\n产品团队"
        );
        store.set_signature("test", String::new()).unwrap();
        assert_eq!(
            Store::load(dir.clone())
                .unwrap()
                .get("test")
                .unwrap()
                .signature,
            ""
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn field_keyword_drafts_roundtrip_without_losing_legacy_rules_or_progress() {
        use crate::auto_download::{Checkpoint, KeywordScope, Settings};
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store
            .accounts
            .push(serde_json::from_str(OLD_ACCOUNT).unwrap());
        let mut settings: Settings = serde_json::from_value(serde_json::json!({
            "filterMode":"blacklist", "keywords":["legacy"], "keywordScope":"fields",
            "fieldKeywords":{"subject":["主题"],"sender":["Sender"],"recipient":["To"],"body":["正文"]},
            "checkpoint":{"uidValidity":7,"lastUid":200}, "savedCount":42
        })).unwrap();
        settings.normalize_filter_rules().unwrap();
        store.set_auto_download("test", settings.clone()).unwrap();
        let loaded = Store::load(dir.path().to_path_buf()).unwrap();
        let saved = &loaded.get("test").unwrap().auto_download;
        assert_eq!(saved, &settings);
        assert_eq!(saved.keyword_scope, KeywordScope::Fields);
        assert_eq!(saved.keywords, ["legacy"]);
        assert_eq!(
            saved.checkpoint,
            Some(Checkpoint {
                uid_validity: 7,
                last_uid: 200
            })
        );
        assert_eq!(saved.saved_count, 42);
    }

    #[test]
    fn failed_signature_write_restores_memory() {
        let dir = test_dir("rollback");
        let mut store = Store::load(dir.clone()).unwrap();
        store
            .accounts
            .push(serde_json::from_str(OLD_ACCOUNT).unwrap());
        fs::create_dir(dir.join("accounts.json.tmp")).unwrap();
        assert!(store.set_signature("test", "不能保存".into()).is_err());
        assert_eq!(store.get("test").unwrap().signature, "");
        assert!(store.set_signature("missing", "签名".into()).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archive_dirs_default_empty_and_persist_without_duplicates() {
        let dir = test_dir("archive-dirs");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("accounts.json"), format!("[{OLD_ACCOUNT}]")).unwrap();
        let mut store = Store::load(dir.clone()).unwrap();
        assert!(store.get("test").unwrap().archive_dirs.is_empty());
        assert!(store.add_archive_dir("test", "/data/mail").unwrap());
        assert!(!store.add_archive_dir("test", "/data/mail/").unwrap());
        assert!(store.add_archive_dir("test", "/data/other").unwrap());
        assert!(store.add_archive_dir("missing", "/data/mail").is_err());
        assert!(store.add_archive_dir("test", "  ").is_err());
        let loaded = Store::load(dir.clone()).unwrap();
        assert_eq!(
            loaded.get("test").unwrap().archive_dirs,
            vec!["/data/mail".to_string(), "/data/other".to_string()]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archive_dir_changes_roll_back_on_save_failure() {
        let dir = test_dir("archive-rollback");
        let mut store = Store::load(dir.clone()).unwrap();
        store
            .accounts
            .push(serde_json::from_str(OLD_ACCOUNT).unwrap());
        store.add_archive_dir("test", "/data/mail").unwrap();
        fs::create_dir(dir.join("accounts.json.tmp")).unwrap();
        assert!(store.add_archive_dir("test", "/data/other").is_err());
        assert!(store.remove_archive_dir("test", "/data/mail").is_err());
        assert_eq!(
            store.get("test").unwrap().archive_dirs,
            vec!["/data/mail".to_string()]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn removing_an_archive_dir_only_forgets_it() {
        let dir = test_dir("archive-remove");
        let mail = dir.join("mail");
        fs::create_dir_all(&mail).unwrap();
        fs::write(mail.join("a.eml"), b"x").unwrap();
        let mut store = Store::load(dir.clone()).unwrap();
        store
            .accounts
            .push(serde_json::from_str(OLD_ACCOUNT).unwrap());
        let path = mail.display().to_string();
        store.add_archive_dir("test", &path).unwrap();
        let acct = store
            .remove_archive_dir("test", &format!("{path}/"))
            .unwrap();
        assert!(acct.archive_dirs.is_empty());
        assert!(mail.join("a.eml").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn directory_paths_keep_roots_and_drive_roots() {
        assert_eq!(normalize_dir("/data/mail/"), "/data/mail");
        assert_eq!(normalize_dir("/"), "/");
        assert_eq!(normalize_dir("C:\\"), "C:\\");
        assert_eq!(normalize_dir("C:\\Mail\\"), "C:\\Mail");
    }

    #[test]
    fn normalize_password_strips_all_whitespace_only_for_gmail() {
        assert_eq!(
            normalize_password("gmail", "  abcd efgh\tijkl\u{3000}mnop\r\n "),
            "abcdefghijklmnop"
        );
        assert_eq!(normalize_password("GMAIL", "ab cd\u{00a0}ef"), "abcdef");
        for kind in ["qq", "163", "126", "exmail", "custom"] {
            assert_eq!(
                normalize_password(kind, "  keep inner\tspace  "),
                "keep inner\tspace",
                "non-Gmail kind={kind} must keep internal whitespace"
            );
        }

        let gmail_input: NewAccount = serde_json::from_value(serde_json::json!({
            "kind": "gmail",
            "email": "user@gmail.com",
            "password": " abcd efgh\tijkl\u{3000}mnop "
        }))
        .unwrap();
        let (acct, secrets) = gmail_input.into_account("g1".into()).unwrap();
        assert_eq!(acct.kind, "gmail");
        assert_eq!(secrets.password, "abcdefghijklmnop");
        assert_eq!(secrets.proxy_password, None);

        let custom_input: NewAccount = serde_json::from_value(serde_json::json!({
            "kind": "custom",
            "email": "user@example.test",
            "password": " pass with space ",
            "imapHost": "imap.example.test",
            "smtpHost": "smtp.example.test"
        }))
        .unwrap();
        let (_, secrets) = custom_input.into_account("c1".into()).unwrap();
        assert_eq!(secrets.password, "pass with space");
    }

    #[test]
    fn legacy_accounts_json_without_proxy_defaults_disabled() {
        let acct: Account = serde_json::from_str(OLD_ACCOUNT).unwrap();
        assert_eq!(
            acct.proxy,
            ProxyConfig {
                enabled: false,
                kind: ProxyKind::Socks5,
                host: String::new(),
                port: 0,
                username: String::new(),
                has_password: false,
            }
        );
    }

    #[test]
    fn proxy_validation_and_storage_never_write_plaintext_proxy_password() {
        // IPv6 括号归一化 + 明文代理密码不落盘到 accounts.json
        let input: NewAccount = serde_json::from_value(serde_json::json!({
            "kind": "gmail",
            "email": "proxy@gmail.com",
            "password": "aaaa bbbb cccc dddd",
            "proxy": {
                "enabled": true,
                "kind": "socks5",
                "host": " [::1] ",
                "port": 7897,
                "username": " proxy-user ",
                "password": "proxy-secret-value"
            }
        }))
        .unwrap();
        let (acct, secrets) = input.into_account("p1".into()).unwrap();
        assert!(acct.proxy.enabled);
        assert_eq!(acct.proxy.kind, ProxyKind::Socks5);
        assert_eq!(acct.proxy.host, "::1");
        assert_eq!(acct.proxy.port, 7897);
        assert_eq!(acct.proxy.username, "proxy-user");
        assert!(acct.proxy.has_password);
        assert_eq!(secrets.password, "aaaabbbbccccdddd");
        assert_eq!(
            secrets.proxy_password.as_deref(),
            Some("proxy-secret-value")
        );

        let dir = tempfile::tempdir().unwrap();
        let cred_store = crate::credentials::Store::open(dir.path()).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.add_with_secrets(acct, &secrets, &cred_store).unwrap();
        let raw_json = fs::read_to_string(dir.path().join("accounts.json")).unwrap();
        assert!(!raw_json.contains("proxy-secret-value"));
        assert!(!raw_json.contains("aaaabbbbccccdddd"));
        assert!(raw_json.contains("\"hasPassword\": true"));
        assert_eq!(cred_store.load_secrets("p1").unwrap(), Some(secrets));

        // 停用代理时保留用户填写的字段且不强制 host/port 非空，支持 port: null
        let disabled: ProxyInput = serde_json::from_value(serde_json::json!({
            "enabled": false,
            "kind": "http",
            "host": "",
            "port": null,
            "username": "kept-user"
        }))
        .unwrap();
        let (cfg, pw) = resolve_proxy(Some(&disabled), None, None).unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.kind, ProxyKind::Http);
        assert_eq!(cfg.port, 0);
        assert_eq!(cfg.username, "kept-user");
        assert!(!cfg.has_password);
        assert_eq!(pw, None);

        // 校验非法参数
        for bad in [
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "", "port": 7897}),
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "127.0.0.1", "port": 0}),
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "http://127.0.0.1", "port": 7897}),
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "127.0.0.1:7897", "port": 7897}),
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "bad host", "port": 7897}),
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "127.0.0.1", "port": 7897, "username": "", "password": "pw"}),
            serde_json::json!({"enabled": true, "kind": "http", "host": "127.0.0.1", "port": 7890, "username": "u\r\nbad", "password": "pw"}),
            serde_json::json!({"enabled": true, "kind": "http", "host": "127.0.0.1", "port": 7890, "username": "u", "password": "p\nw"}),
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "127.0.0.1", "port": 7897, "username": "u".repeat(256)}),
            serde_json::json!({"enabled": true, "kind": "socks5", "host": "127.0.0.1", "port": 7897, "username": "u", "password": "p".repeat(256)}),
        ] {
            let input: ProxyInput = serde_json::from_value(bad.clone()).unwrap();
            assert!(
                resolve_proxy(Some(&input), None, None).is_err(),
                "expected proxy validation error for {bad}"
            );
        }

        // 拒绝未知字段
        assert!(
            serde_json::from_value::<ProxyInput>(serde_json::json!({
                "enabled": true,
                "host": "127.0.0.1",
                "port": 7897,
                "unknownField": true
            }))
            .is_err()
        );
    }

    #[test]
    fn new_account_validates_hosts_ports_and_strips_ipv6_brackets() {
        let ipv6_input: NewAccount = serde_json::from_value(serde_json::json!({
            "kind": "custom",
            "email": "user@example.com",
            "password": "secret",
            "imapHost": "[::1]",
            "imapPort": 1993,
            "smtpHost": "[::1]",
            "smtpPort": 1465,
            "pop3Host": "[::1]",
            "pop3Port": 1995
        }))
        .unwrap();
        let (acct, _) = ipv6_input.into_account("v6".into()).unwrap();
        assert_eq!(acct.imap_host, "::1");
        assert_eq!(acct.smtp_host, "::1");
        assert_eq!(acct.pop3_host, "::1");

        for bad in [
            serde_json::json!({
                "kind": "custom", "email": "u@example.com", "password": "pw",
                "imapHost": "https://imap.example.com", "smtpHost": "smtp.example.com"
            }),
            serde_json::json!({
                "kind": "custom", "email": "u@example.com", "password": "pw",
                "imapHost": "imap.example.com:993", "smtpHost": "smtp.example.com"
            }),
            serde_json::json!({
                "kind": "custom", "email": "u@example.com", "password": "pw",
                "imapHost": "imap.example.com", "smtpHost": "smtp.example.com", "imapPort": 0
            }),
            serde_json::json!({
                "kind": "custom", "email": "u@example.com", "password": "pw",
                "imapHost": "imap.example.com", "smtpHost": "smtp.example.com", "smtpPort": 0
            }),
        ] {
            let input: NewAccount = serde_json::from_value(bad.clone()).unwrap();
            assert!(
                input.into_account("bad".into()).is_err(),
                "expected NewAccount validation failure for {bad}"
            );
        }
    }

    #[test]
    fn reorder_accounts_persists_new_order_and_skips_noop_save() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();

        // 空列表和单账号重排属于无操作，不触发写盘。
        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        assert_eq!(store.reorder_accounts(&[]).unwrap(), Vec::<String>::new());
        fs::remove_dir(dir.path().join("accounts.json.tmp")).unwrap();

        let mut a1 = credential_account("a1", "one@example.test");
        a1.alias = "主力邮箱".into();
        a1.signature = "签名一".into();
        a1.connection_revision = 4;
        a1.receive_epoch = 2;
        a1.proxy = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: 7897,
            username: String::new(),
            has_password: false,
        };
        store.accounts = vec![a1.clone()];
        store.save().unwrap();
        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        assert_eq!(
            store.reorder_accounts(&["a1".to_string()]).unwrap(),
            vec!["a1".to_string()]
        );
        fs::remove_dir(dir.path().join("accounts.json.tmp")).unwrap();

        store
            .accounts
            .push(credential_account("a2", "two@example.test"));
        store
            .accounts
            .push(credential_account("a3", "three@example.test"));
        store.save().unwrap();

        let order = vec!["a3".to_string(), "a1".to_string(), "a2".to_string()];
        let saved = store.reorder_accounts(&order).unwrap();
        assert_eq!(saved, order);
        assert_eq!(
            store
                .accounts
                .iter()
                .map(|a| a.email.as_str())
                .collect::<Vec<_>>(),
            vec!["three@example.test", "one@example.test", "two@example.test"]
        );

        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(
            reloaded
                .accounts
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a3", "a1", "a2"]
        );
        // 重排不得篡改任何账号字段（别名、签名、修订号、代次、代理等）。
        assert_eq!(reloaded.accounts[1].alias, a1.alias);
        assert_eq!(reloaded.accounts[1].signature, a1.signature);
        assert_eq!(
            reloaded.accounts[1].connection_revision,
            a1.connection_revision
        );
        assert_eq!(reloaded.accounts[1].receive_epoch, a1.receive_epoch);
        assert_eq!(reloaded.accounts[1].proxy, a1.proxy);

        // 顺序未变时不触发落盘，即使 tmp 路径被阻塞也不报错。
        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        let noop = store.reorder_accounts(&order).unwrap();
        assert_eq!(noop, order);
    }

    #[test]
    fn reorder_accounts_rejects_mismatched_or_duplicate_ids_without_modifying_store() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.accounts = vec![
            credential_account("a1", "one@example.test"),
            credential_account("a2", "two@example.test"),
        ];
        store.save().unwrap();

        for (bad, expected_msg) in [
            (vec![], "账号列表已变化"),
            (vec!["a1".to_string()], "账号列表已变化"),
            (vec!["a1".to_string(), "a1".to_string()], "重复项"),
            (
                vec!["a1".to_string(), "unknown".to_string()],
                "账号列表已变化",
            ),
            (
                vec!["a1".to_string(), "a2".to_string(), "a3".to_string()],
                "账号列表已变化",
            ),
        ] {
            let err = store.reorder_accounts(&bad).unwrap_err();
            assert!(
                format!("{err:#}").contains(expected_msg),
                "expected error containing {expected_msg:?} for {bad:?}, got {err:#}"
            );
        }
        assert_eq!(
            store
                .accounts
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a1", "a2"]
        );
    }

    #[test]
    fn reorder_accounts_rolls_back_in_memory_on_save_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.accounts = vec![
            credential_account("a1", "one@example.test"),
            credential_account("a2", "two@example.test"),
        ];
        store.save().unwrap();

        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        let err = store
            .reorder_accounts(&["a2".to_string(), "a1".to_string()])
            .unwrap_err();
        assert!(format!("{err:#}").contains("保存账号顺序失败"));
        assert_eq!(
            store
                .accounts
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a1", "a2"]
        );
        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(
            reloaded
                .accounts
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a1", "a2"]
        );
    }

    #[test]
    fn normalize_account_alias_strips_controls_collapses_whitespace_and_enforces_limit() {
        assert_eq!(normalize_account_alias("").unwrap(), "");
        assert_eq!(
            normalize_account_alias("  \r\n\t\u{3000}\u{00A0}  ").unwrap(),
            ""
        );
        assert_eq!(
            normalize_account_alias("\u{0000}\u{0007}\u{001B}\u{007F}\u{0085}").unwrap(),
            ""
        );
        assert_eq!(
            normalize_account_alias("  北航\t\r\n研究生\u{3000}\u{00A0}邮箱  ").unwrap(),
            "北航 研究生 邮箱"
        );
        assert_eq!(
            normalize_account_alias("Work\u{0000}\u{0007}Mail\u{001B}  Box").unwrap(),
            "WorkMail Box"
        );

        let exact_ascii = "a".repeat(24);
        assert_eq!(
            normalize_account_alias(&format!("  {exact_ascii}\t\n")).unwrap(),
            exact_ascii
        );
        let exact_cjk = "北".repeat(24);
        assert_eq!(normalize_account_alias(&exact_cjk).unwrap(), exact_cjk);

        let too_long_ascii = "a".repeat(25);
        let err_ascii = normalize_account_alias(&too_long_ascii).unwrap_err();
        assert!(format!("{err_ascii:#}").contains("邮箱别名最多 24 个字符"));

        let too_long_cjk = "北".repeat(25);
        let err_cjk = normalize_account_alias(&too_long_cjk).unwrap_err();
        assert!(format!("{err_cjk:#}").contains("邮箱别名最多 24 个字符"));
    }

    #[test]
    fn old_accounts_load_with_empty_alias_and_persist_normalized_changes() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("accounts.json"), format!("[{OLD_ACCOUNT}]")).unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.get("test").unwrap().alias, "");

        let updated = store
            .set_account_alias("test", "  北航\t\n研究生  ".into())
            .unwrap();
        assert_eq!(updated.alias, "北航 研究生");
        assert_eq!(updated.name, "测试");
        assert_eq!(updated.email, "test@example.com");
        assert_eq!(updated.imap_host, "imap.example.com");
        let saved_json = fs::read_to_string(dir.path().join("accounts.json")).unwrap();
        assert!(
            saved_json.contains(r#""alias":"北航 研究生""#)
                || saved_json.contains(r#""alias": "北航 研究生""#)
        );
        assert_eq!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .get("test")
                .unwrap()
                .alias,
            "北航 研究生"
        );

        let ascii = store
            .set_account_alias("test", "  Work\u{0000}  Gmail  ".into())
            .unwrap();
        assert_eq!(ascii.alias, "Work Gmail");

        // 超长（ASCII 与中文）均报错且不修改内存与磁盘上已有别名
        for too_long in ["x".repeat(25), "邮".repeat(25)] {
            let err = store.set_account_alias("test", too_long).err().unwrap();
            assert!(format!("{err:#}").contains("邮箱别名最多 24 个字符"));
        }
        assert_eq!(store.get("test").unwrap().alias, "Work Gmail");
        assert_eq!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .get("test")
                .unwrap()
                .alias,
            "Work Gmail"
        );

        // 传空字符串或纯空白恢复默认空别名
        let cleared = store.set_account_alias("test", String::new()).unwrap();
        assert_eq!(cleared.alias, "");
        store.set_account_alias("test", "临时".into()).unwrap();
        let cleared_ws = store
            .set_account_alias("test", "  \t\r\n  ".into())
            .unwrap();
        assert_eq!(cleared_ws.alias, "");
        assert_eq!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .get("test")
                .unwrap()
                .alias,
            ""
        );

        // 账号不存在
        let missing = store
            .set_account_alias("missing", "新别名".into())
            .err()
            .unwrap();
        assert!(format!("{missing:#}").contains("账号不存在"));
    }

    #[test]
    fn failed_account_alias_write_restores_memory() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store
            .accounts
            .push(serde_json::from_str(OLD_ACCOUNT).unwrap());
        store.set_account_alias("test", "原别名".into()).unwrap();

        fs::create_dir(dir.path().join("accounts.json.tmp")).unwrap();
        let err = store
            .set_account_alias("test", "不能保存".into())
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("保存邮箱别名失败"));
        assert_eq!(store.get("test").unwrap().alias, "原别名");
        assert_eq!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .get("test")
                .unwrap()
                .alias,
            "原别名"
        );
        let missing = store
            .set_account_alias("missing", "别名".into())
            .err()
            .unwrap();
        assert!(format!("{missing:#}").contains("账号不存在"));
    }

    #[test]
    fn new_account_alias_is_optional_and_normalized() {
        let legacy: NewAccount = serde_json::from_value(serde_json::json!({
            "kind": "qq",
            "email": "legacy@qq.com",
            "password": "secret"
        }))
        .unwrap();
        let (acct, _) = legacy.into_account("a-legacy".into()).unwrap();
        assert_eq!(acct.alias, "");

        let with_alias: NewAccount = serde_json::from_value(serde_json::json!({
            "kind": "qq",
            "email": "aliased@qq.com",
            "password": "secret",
            "alias": "  公司\t主号  "
        }))
        .unwrap();
        let (acct, _) = with_alias.into_account("a-aliased".into()).unwrap();
        assert_eq!(acct.alias, "公司 主号");

        let too_long: NewAccount = serde_json::from_value(serde_json::json!({
            "kind": "qq",
            "email": "long@qq.com",
            "password": "secret",
            "alias": "长".repeat(25)
        }))
        .unwrap();
        let err = too_long.into_account("a-long".into()).err().unwrap();
        assert!(format!("{err:#}").contains("邮箱别名最多 24 个字符"));
    }
}
