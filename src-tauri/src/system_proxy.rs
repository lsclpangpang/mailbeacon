//! 只读本机代理探测与同源在线账号代理推荐：
//! - 严禁改变存量 `accounts.json` 的 `ProxyConfig` 存储结构；
//! - 国内预设、`.cn` / `.edu.cn`、环回、短主机名及内网 IP 一律不推荐代理；
//! - 系统代理严格按 `SOCKS5 > HTTPSProxy > HTTPProxy` 排序并执行 `ExceptionsList` / `NO_PROXY` 过滤（零前置 DNS 解析）；
//! - 所有候选端口必须通过 150ms 本地 TCP 探活后才向前端返回。

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use serde::Serialize;
use tokio::{net::TcpStream, time::timeout};

use crate::config::{Account, ProxyKind, ReceiveProtocol, normalize_proxy_host};

const PROBE_TIMEOUT: Duration = Duration::from_millis(150);
const SYSTEM_PROXY_CACHE_TTL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProxySuggestion {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
    pub source: String,
    pub source_email: Option<String>,
    pub match_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemProxyCandidate {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawSystemProxy {
    pub socks: Option<(String, u16)>,
    pub https: Option<(String, u16)>,
    pub http: Option<(String, u16)>,
    pub exceptions: Vec<String>,
    pub exclude_simple_hostnames: bool,
}

static SYSTEM_PROXY_CACHE: OnceLock<Mutex<Option<(Instant, RawSystemProxy)>>> = OnceLock::new();

fn proxy_cache() -> &'static Mutex<Option<(Instant, RawSystemProxy)>> {
    SYSTEM_PROXY_CACHE.get_or_init(|| Mutex::new(None))
}

/// 网络切换或系统睡眠唤醒时主动失效 5s 系统代理缓存。
pub fn invalidate_cache() {
    if let Ok(mut guard) = proxy_cache().lock() {
        *guard = None;
    }
}

/// 剥离首尾空白、`@` 前缀、IPv6 方括号、可选端口及末尾 `.`，统一转小写主机名。
pub fn clean_target_host(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(after_at) = s.rsplit_once('@').map(|(_, r)| r) {
        s = after_at.trim();
    }
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((inner, tail)) = rest.split_once(']') {
            if tail.is_empty() || tail.starts_with(':') {
                return inner.trim().trim_end_matches('.').to_ascii_lowercase();
            }
        }
    }
    // 非 IPv6 字面量的 `host:port`（仅含单个 `:`）剥离端口
    if s.matches(':').count() == 1 {
        if let Some((h, p)) = s.rsplit_once(':') {
            if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
                s = h;
            }
        }
    }
    s.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn preset_default_host(kind: &str) -> Option<&'static str> {
    match kind {
        "gmail" => Some("imap.gmail.com"),
        "qq" => Some("imap.qq.com"),
        "exmail" => Some("imap.exmail.qq.com"),
        "163" => Some("imap.163.com"),
        "126" => Some("imap.126.com"),
        _ => None,
    }
}

fn domain_matches_suffix(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

const DOMESTIC_MAIL_DOMAINS: &[&str] = &[
    "qq.com",
    "foxmail.com",
    "exmail.qq.com",
    "163.com",
    "126.com",
    "yeah.net",
    "188.com",
    "vip.163.com",
    "vip.126.com",
    "sina.com",
    "sina.cn",
    "sohu.com",
    "aliyun.com",
    "139.com",
    "189.cn",
    "wo.cn",
    "263.net",
    "coremail.cn",
    "feishu.cn",
    "dingtalk.com",
];

/// 判断目标邮箱类型或服务器主机是否属于国内预设、`.cn`/`.edu.cn`、环回、短主机名或私网 IP。
/// 命中时直接返回 `true`（绝不推荐代理）。
pub fn should_skip_proxy_for_target(kind: Option<&str>, target_host: Option<&str>) -> bool {
    let kind_norm = kind.map(str::trim).unwrap_or("").to_ascii_lowercase();
    if matches!(kind_norm.as_str(), "qq" | "exmail" | "163" | "126") {
        return true;
    }
    let cleaned_input = target_host.map(clean_target_host).unwrap_or_default();
    let host = if !cleaned_input.is_empty() {
        cleaned_input
    } else if let Some(preset) = preset_default_host(&kind_norm) {
        preset.to_string()
    } else {
        return false;
    };

    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return crate::remote_image::is_forbidden_ip(ip);
    }
    // 不含 `.` 的短主机名（如内网 `mail`、`exchange01`）一律直连
    if !host.contains('.') {
        return true;
    }
    // `.cn` 覆盖 `.cn` / `.com.cn` / `.edu.cn`（如北航 `buaa.edu.cn`、企业 `powerchina.cn`）
    if host.ends_with(".cn") {
        return true;
    }
    DOMESTIC_MAIL_DOMAINS
        .iter()
        .any(|d| domain_matches_suffix(&host, d))
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        other => other,
    }
}

fn ip_matches_cidr(target: IpAddr, cidr: &str) -> bool {
    let Some((net_str, prefix_str)) = cidr.split_once('/') else {
        return false;
    };
    let Ok(prefix) = prefix_str.trim().parse::<u32>() else {
        return false;
    };
    let net_clean = crate::proxy::strip_ipv6_brackets(net_str.trim());
    let Ok(net_ip) = net_clean.parse::<IpAddr>() else {
        return false;
    };
    match (normalize_ip(target), normalize_ip(net_ip)) {
        (IpAddr::V4(t), IpAddr::V4(n)) if prefix <= 32 => {
            if prefix == 0 {
                return true;
            }
            let mask = u32::MAX << (32 - prefix);
            (u32::from(t) & mask) == (u32::from(n) & mask)
        }
        (IpAddr::V6(t), IpAddr::V6(n)) if prefix <= 128 => {
            if prefix == 0 {
                return true;
            }
            let mask = u128::MAX << (128 - prefix);
            (u128::from(t) & mask) == (u128::from(n) & mask)
        }
        _ => false,
    }
}

/// 线性时间无回溯 `*` 通配匹配（大小写已由调用方统一转小写）。
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn is_loopback_or_link_local(ip: IpAddr) -> bool {
    match normalize_ip(ip) {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.is_unicast_link_local(),
    }
}

/// 严格按 macOS `ExceptionsList` / Windows `ProxyOverride` / `NO_PROXY` 规则判断目标主机是否应绕过系统代理。
/// 绝不执行本地 DNS 解析，避免大陆网络下境外域名触发 GFW DNS 污染或阻塞。
pub fn should_bypass_proxy(
    target_host: &str,
    exceptions: &[String],
    exclude_simple_hostnames: bool,
) -> bool {
    let bare = clean_target_host(target_host);
    if bare.is_empty() {
        return false;
    }
    if bare == "localhost" || bare.ends_with(".localhost") {
        return true;
    }
    let parsed_ip = bare.parse::<IpAddr>().ok().map(normalize_ip);
    if let Some(ip) = parsed_ip {
        if is_loopback_or_link_local(ip) {
            return true;
        }
    } else if !bare.contains('.') {
        if exclude_simple_hostnames
            || exceptions
                .iter()
                .any(|e| e.trim().eq_ignore_ascii_case("<local>"))
        {
            return true;
        }
    }

    for raw_entry in exceptions {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }
        if entry == "*" {
            return true;
        }
        if entry.eq_ignore_ascii_case("<local>") {
            if parsed_ip.is_none() && !bare.contains('.') {
                return true;
            }
            continue;
        }
        if entry.contains('/') {
            if let Some(ip) = parsed_ip {
                if ip_matches_cidr(ip, entry) {
                    return true;
                }
            }
            continue;
        }
        let pat = clean_target_host(entry);
        if pat.is_empty() {
            continue;
        }
        if let (Some(target_ip), Ok(pat_ip)) = (parsed_ip, pat.parse::<IpAddr>()) {
            if target_ip == normalize_ip(pat_ip) {
                return true;
            }
            continue;
        }
        if let Some(suffix) = pat.strip_prefix("*.") {
            if !suffix.is_empty() && domain_matches_suffix(&bare, suffix) && bare != suffix {
                return true;
            }
            continue;
        }
        if let Some(suffix) = pat.strip_prefix('.') {
            if !suffix.is_empty() && domain_matches_suffix(&bare, suffix) {
                return true;
            }
            continue;
        }
        if pat.contains('*') {
            if wildcard_match(&pat, &bare) {
                return true;
            }
            continue;
        }
        if domain_matches_suffix(&bare, &pat) {
            return true;
        }
    }
    false
}

/// 解析 macOS `/usr/sbin/scutil --proxy` 输出的字典文本。
#[cfg(any(target_os = "macos", test))]
pub fn parse_macos_scutil_proxy(output: &str) -> RawSystemProxy {
    let mut raw = RawSystemProxy::default();
    let mut in_exceptions = false;
    let mut socks_enable = false;
    let mut socks_host = String::new();
    let mut socks_port: u16 = 0;
    let mut https_enable = false;
    let mut https_host = String::new();
    let mut https_port: u16 = 0;
    let mut http_enable = false;
    let mut http_host = String::new();
    let mut http_port: u16 = 0;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "<dictionary> {" {
            continue;
        }
        if in_exceptions {
            if trimmed == "}" {
                in_exceptions = false;
                continue;
            }
            if let Some((_, val)) = trimmed.split_once(':') {
                let item = val.trim();
                if !item.is_empty() {
                    raw.exceptions.push(item.to_string());
                }
            }
            continue;
        }
        if trimmed == "}" {
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key == "ExceptionsList" && val.starts_with("<array>") {
            in_exceptions = !val.ends_with('}');
            continue;
        }
        match key {
            "ExcludeSimpleHostnames" => raw.exclude_simple_hostnames = val == "1",
            "SOCKSEnable" => socks_enable = val == "1",
            "SOCKSProxy" => socks_host = val.to_string(),
            "SOCKSPort" => socks_port = val.parse().unwrap_or(0),
            "HTTPSEnable" => https_enable = val == "1",
            "HTTPSProxy" => https_host = val.to_string(),
            "HTTPSPort" => https_port = val.parse().unwrap_or(0),
            "HTTPEnable" => http_enable = val == "1",
            "HTTPProxy" => http_host = val.to_string(),
            "HTTPPort" => http_port = val.parse().unwrap_or(0),
            _ => {}
        }
    }

    if socks_enable && socks_port > 0 {
        if let Ok(h) = normalize_proxy_host(&socks_host, true) {
            raw.socks = Some((h, socks_port));
        }
    }
    if https_enable && https_port > 0 {
        if let Ok(h) = normalize_proxy_host(&https_host, true) {
            raw.https = Some((h, https_port));
        }
    }
    if http_enable && http_port > 0 {
        if let Ok(h) = normalize_proxy_host(&http_host, true) {
            raw.http = Some((h, http_port));
        }
    }
    if raw
        .exceptions
        .iter()
        .any(|e| e.trim().eq_ignore_ascii_case("<local>"))
    {
        raw.exclude_simple_hostnames = true;
    }
    raw
}

#[cfg(any(windows, test))]
fn parse_host_port_endpoint(raw: &str) -> Option<(Option<&str>, String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        let parsed = reqwest::Url::parse(trimmed).ok()?;
        let host = normalize_proxy_host(parsed.host_str()?, true).ok()?;
        let port = parsed.port_or_known_default()?;
        if port == 0 {
            return None;
        }
        let scheme = match parsed.scheme() {
            "socks5" | "socks5h" | "socks" => Some("socks"),
            "https" => Some("https"),
            "http" => Some("http"),
            _ => None,
        };
        return Some((scheme, host, port));
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (h, p_str) = rest.split_once("]:")?;
        let host = normalize_proxy_host(h, true).ok()?;
        let port: u16 = p_str.trim().parse().ok()?;
        return (port > 0).then_some((None, host, port));
    }
    let (h, p_str) = trimmed.rsplit_once(':')?;
    let host = normalize_proxy_host(h, true).ok()?;
    let port: u16 = p_str.trim().parse().ok()?;
    (port > 0).then_some((None, host, port))
}

/// 解析 Windows `Internet Settings` 注册表的 `ProxyEnable`、`ProxyServer` 与 `ProxyOverride`。
#[cfg(any(windows, test))]
pub fn parse_windows_proxy_settings(
    proxy_enable: bool,
    proxy_server: &str,
    proxy_override: &str,
) -> RawSystemProxy {
    let mut raw = RawSystemProxy::default();
    if !proxy_enable || proxy_server.trim().is_empty() {
        return raw;
    }
    for item in proxy_override.split(';') {
        let t = item.trim();
        if !t.is_empty() {
            if t.eq_ignore_ascii_case("<local>") {
                raw.exclude_simple_hostnames = true;
            }
            raw.exceptions.push(t.to_string());
        }
    }
    let server = proxy_server.trim();
    if server.contains('=') {
        for part in server.split(';') {
            let Some((proto, val)) = part.split_once('=') else {
                continue;
            };
            let Some((_, host, port)) = parse_host_port_endpoint(val) else {
                continue;
            };
            match proto.trim().to_ascii_lowercase().as_str() {
                "socks" | "socks5" => raw.socks = Some((host, port)),
                "https" => raw.https = Some((host, port)),
                "http" => raw.http = Some((host, port)),
                _ => {}
            }
        }
    } else if let Some((scheme, host, port)) = parse_host_port_endpoint(server) {
        match scheme {
            Some("socks") => raw.socks = Some((host, port)),
            _ => {
                raw.https = Some((host.clone(), port));
                raw.http = Some((host, port));
            }
        }
    }
    raw
}

#[cfg(any(windows, test))]
pub fn parse_windows_reg_query(output: &str) -> RawSystemProxy {
    let mut enable = false;
    let mut server = String::new();
    let mut override_list = String::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let name = tokens[0];
        let reg_type = tokens[1];
        if !reg_type.starts_with("REG_") {
            continue;
        }
        let value = trimmed
            .find(reg_type)
            .map(|idx| trimmed[idx + reg_type.len()..].trim())
            .unwrap_or("");
        match name {
            "ProxyEnable" => {
                enable = value == "0x1" || value == "1" || value.eq_ignore_ascii_case("0x00000001");
            }
            "ProxyServer" => server = value.to_string(),
            "ProxyOverride" => override_list = value.to_string(),
            _ => {}
        }
    }
    parse_windows_proxy_settings(enable, &server, &override_list)
}

fn parse_env_proxy_url(raw: &str) -> Option<SystemProxyCandidate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = reqwest::Url::parse(&with_scheme).ok()?;
    let kind = match parsed.scheme().to_ascii_lowercase().as_str() {
        "socks5" | "socks5h" | "socks" => ProxyKind::Socks5,
        "http" | "https" => ProxyKind::Http,
        _ => return None,
    };
    let host = normalize_proxy_host(parsed.host_str()?, true).ok()?;
    let port = parsed.port_or_known_default()?;
    if port == 0 {
        return None;
    }
    let username = parsed.username().trim().to_string();
    let has_password = parsed.password().is_some_and(|p| !p.is_empty());
    Some(SystemProxyCandidate {
        kind,
        host,
        port,
        username,
        has_password,
    })
}

/// 解析环境变量 `ALL_PROXY` / `HTTPS_PROXY` / `HTTP_PROXY` 及 `NO_PROXY`，按 `SOCKS5 > HTTP` 排序并应用 `NO_PROXY` 过滤。
pub fn candidates_from_env(
    target_host: Option<&str>,
    get_var: impl Fn(&str) -> Option<String>,
) -> Vec<SystemProxyCandidate> {
    let read_var = |upper: &str, lower: &str| {
        get_var(upper)
            .filter(|v| !v.trim().is_empty())
            .or_else(|| get_var(lower).filter(|v| !v.trim().is_empty()))
    };
    let no_proxy_raw = read_var("NO_PROXY", "no_proxy").unwrap_or_default();
    let exceptions: Vec<String> = no_proxy_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let exclude_simple = exceptions.iter().any(|e| e.eq_ignore_ascii_case("<local>"));
    if let Some(host) = target_host.filter(|h| !h.trim().is_empty()) {
        if should_bypass_proxy(host, &exceptions, exclude_simple) {
            return Vec::new();
        }
    } else if exceptions.iter().any(|e| e == "*") {
        return Vec::new();
    }

    let mut raw_candidates = Vec::new();
    for (u, l) in [
        ("ALL_PROXY", "all_proxy"),
        ("HTTPS_PROXY", "https_proxy"),
        ("HTTP_PROXY", "http_proxy"),
    ] {
        if let Some(val) = read_var(u, l) {
            if let Some(c) = parse_env_proxy_url(&val) {
                raw_candidates.push(c);
            }
        }
    }
    // 严格保证 SOCKS5 排在 HTTP CONNECT 之前
    raw_candidates.sort_by_key(|c| match c.kind {
        ProxyKind::Socks5 => 0u8,
        ProxyKind::Http => 1u8,
    });
    let mut seen = HashSet::new();
    raw_candidates
        .into_iter()
        .filter(|c| seen.insert((c.kind, c.host.to_ascii_lowercase(), c.port)))
        .collect()
}

/// 将系统代理字典按 `SOCKS5 > HTTPSProxy > HTTPProxy` 转换为有序候选列表，并严格执行 `ExceptionsList` 过滤。
pub fn candidates_from_raw(
    raw: &RawSystemProxy,
    target_host: Option<&str>,
) -> Vec<SystemProxyCandidate> {
    if let Some(host) = target_host.filter(|h| !h.trim().is_empty()) {
        if should_bypass_proxy(host, &raw.exceptions, raw.exclude_simple_hostnames) {
            return Vec::new();
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (kind, entry) in [
        (ProxyKind::Socks5, &raw.socks),
        (ProxyKind::Http, &raw.https),
        (ProxyKind::Http, &raw.http),
    ] {
        if let Some((host, port)) = entry {
            if seen.insert((kind, host.to_ascii_lowercase(), *port)) {
                out.push(SystemProxyCandidate {
                    kind,
                    host: host.clone(),
                    port: *port,
                    username: String::new(),
                    has_password: false,
                });
            }
        }
    }
    out
}

async fn load_os_system_proxy() -> Option<RawSystemProxy> {
    if let Ok(guard) = proxy_cache().lock() {
        if let Some((ts, cached)) = guard.as_ref() {
            if ts.elapsed() < SYSTEM_PROXY_CACHE_TTL {
                return Some(cached.clone());
            }
        }
    }

    #[cfg(target_os = "macos")]
    let loaded: Option<RawSystemProxy> = {
        timeout(
            Duration::from_millis(500),
            tokio::process::Command::new("/usr/sbin/scutil")
                .arg("--proxy")
                .output(),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|o| o.status.success())
        .map(|o| parse_macos_scutil_proxy(&String::from_utf8_lossy(&o.stdout)))
    };

    #[cfg(windows)]
    let loaded: Option<RawSystemProxy> = {
        #[allow(unused_mut)]
        let mut cmd = tokio::process::Command::new("reg");
        cmd.args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        ]);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        timeout(Duration::from_millis(500), cmd.output())
            .await
            .ok()
            .and_then(Result::ok)
            .filter(|o| o.status.success())
            .map(|o| parse_windows_reg_query(&String::from_utf8_lossy(&o.stdout)))
    };

    #[cfg(not(any(target_os = "macos", windows)))]
    let loaded: Option<RawSystemProxy> = None;

    if let Some(ref raw) = loaded {
        if let Ok(mut guard) = proxy_cache().lock() {
            *guard = Some((Instant::now(), raw.clone()));
        }
    }
    loaded
}

/// 150ms 本地/代理端口 TCP 探活，确认该代理端口此刻真实在线监听。
pub async fn probe_proxy_reachable(host: &str, port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let dial_host = crate::proxy::strip_ipv6_brackets(host.trim());
    if dial_host.is_empty() {
        return false;
    }
    if let Ok(v4) = dial_host.parse::<Ipv4Addr>() {
        return timeout(PROBE_TIMEOUT, TcpStream::connect((v4, port)))
            .await
            .is_ok_and(|r| r.is_ok());
    }
    if let Ok(v6) = dial_host.parse::<Ipv6Addr>() {
        return timeout(PROBE_TIMEOUT, TcpStream::connect((v6, port)))
            .await
            .is_ok_and(|r| r.is_ok());
    }
    timeout(PROBE_TIMEOUT, TcpStream::connect((dial_host, port)))
        .await
        .is_ok_and(|r| r.is_ok())
}

fn account_receive_host(acct: &Account) -> &str {
    match acct.receive_protocol {
        ReceiveProtocol::Imap => acct.imap_host.as_str(),
        ReceiveProtocol::Pop3 => acct.pop3_host.as_str(),
    }
}

fn registrable_tail(host: &str) -> &str {
    let parts: Vec<&str> = host.split('.').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        let tail_len = parts[parts.len() - 2].len() + 1 + parts[parts.len() - 1].len();
        &host[host.len().saturating_sub(tail_len)..]
    } else {
        host
    }
}

fn account_matches_target(acct: &Account, req_kind: &str, req_host: &str) -> bool {
    if !req_kind.is_empty() && req_kind != "custom" && acct.kind.eq_ignore_ascii_case(req_kind) {
        return true;
    }
    if req_host.is_empty() {
        return false;
    }
    let acct_host = clean_target_host(account_receive_host(acct));
    if acct_host.is_empty() {
        return false;
    }
    if acct_host == req_host {
        return true;
    }
    let t1 = registrable_tail(&acct_host);
    let t2 = registrable_tail(req_host);
    t1.contains('.') && t1 == t2
}

/// 从当前在线且启用代理的已有账号中按优先级排序生成候选列表（纯函数，便于单测）。
pub fn rank_online_account_proxies(
    accounts: &[Account],
    online_ids: &HashSet<String>,
    target_host: Option<&str>,
    kind: Option<&str>,
    exclude_account_id: Option<&str>,
) -> Vec<ProxySuggestion> {
    let req_kind = kind.map(str::trim).unwrap_or("").to_ascii_lowercase();
    let cleaned_host = target_host.map(clean_target_host).unwrap_or_default();
    let effective_host = if !cleaned_host.is_empty() {
        cleaned_host
    } else {
        preset_default_host(&req_kind).unwrap_or("").to_string()
    };
    let exclude = exclude_account_id.map(str::trim).filter(|s| !s.is_empty());

    let eligible: Vec<&Account> = accounts
        .iter()
        .filter(|a| {
            exclude != Some(a.id.as_str())
                && a.proxy.enabled
                && !a.proxy.host.trim().is_empty()
                && a.proxy.port > 0
                && online_ids.contains(&a.id)
        })
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }

    let mut endpoint_counts: HashMap<(ProxyKind, String, u16), usize> = HashMap::new();
    for a in &eligible {
        let h = normalize_proxy_host(&a.proxy.host, false)
            .unwrap_or_else(|_| a.proxy.host.trim().to_string())
            .to_ascii_lowercase();
        *endpoint_counts
            .entry((a.proxy.kind, h, a.proxy.port))
            .or_default() += 1;
    }

    let mut ranked: Vec<(u8, usize, usize, ProxySuggestion)> = Vec::new();
    for (idx, a) in eligible.iter().enumerate() {
        let Ok(norm_host) = normalize_proxy_host(&a.proxy.host, true) else {
            continue;
        };
        let key = (a.proxy.kind, norm_host.to_ascii_lowercase(), a.proxy.port);
        let match_count = endpoint_counts.get(&key).copied().unwrap_or(1);
        let same_target = account_matches_target(a, &req_kind, &effective_host);
        let tier = match (!a.proxy.has_password, same_target) {
            (true, true) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 3,
        };
        ranked.push((
            tier,
            match_count,
            idx,
            ProxySuggestion {
                kind: a.proxy.kind,
                host: norm_host,
                port: a.proxy.port,
                username: a.proxy.username.trim().to_string(),
                has_password: a.proxy.has_password,
                source: "account".into(),
                source_email: Some(a.email.clone()),
                match_count,
            },
        ));
    }

    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut seen = HashSet::new();
    ranked
        .into_iter()
        .filter_map(|(_, _, _, s)| {
            let dedup = (
                s.kind,
                s.host.to_ascii_lowercase(),
                s.port,
                s.username.clone(),
                s.has_password,
            );
            seen.insert(dedup).then_some(s)
        })
        .collect()
}

pub async fn detect_suggestion(
    accounts: &[Account],
    online_ids: &HashSet<String>,
    target_host: Option<&str>,
    kind: Option<&str>,
    exclude_account_id: Option<&str>,
) -> Option<ProxySuggestion> {
    if should_skip_proxy_for_target(kind, target_host) {
        return None;
    }

    let req_kind = kind.map(str::trim).unwrap_or("").to_ascii_lowercase();
    let cleaned_host = target_host.map(clean_target_host).unwrap_or_default();
    let effective_host = if !cleaned_host.is_empty() {
        Some(cleaned_host)
    } else {
        preset_default_host(&req_kind).map(str::to_string)
    };

    let mut probed: HashMap<(String, u16), bool> = HashMap::new();

    for candidate in rank_online_account_proxies(
        accounts,
        online_ids,
        effective_host.as_deref(),
        kind,
        exclude_account_id,
    ) {
        let probe_key = (candidate.host.to_ascii_lowercase(), candidate.port);
        let ok = match probed.get(&probe_key).copied() {
            Some(cached) => cached,
            None => {
                let alive = probe_proxy_reachable(&candidate.host, candidate.port).await;
                probed.insert(probe_key, alive);
                alive
            }
        };
        if ok {
            return Some(candidate);
        }
    }

    let mut sys_candidates = Vec::new();
    if let Some(raw) = load_os_system_proxy().await {
        sys_candidates.extend(candidates_from_raw(&raw, effective_host.as_deref()));
    }
    if sys_candidates.is_empty() {
        sys_candidates.extend(candidates_from_env(effective_host.as_deref(), |k| {
            std::env::var(k).ok()
        }));
    }

    for sys in sys_candidates {
        let probe_key = (sys.host.to_ascii_lowercase(), sys.port);
        let ok = match probed.get(&probe_key).copied() {
            Some(cached) => cached,
            None => {
                let alive = probe_proxy_reachable(&sys.host, sys.port).await;
                probed.insert(probe_key, alive);
                alive
            }
        };
        if ok {
            return Some(ProxySuggestion {
                kind: sys.kind,
                host: sys.host,
                port: sys.port,
                username: sys.username,
                has_password: sys.has_password,
                source: "system".into(),
                source_email: None,
                match_count: 0,
            });
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProxyConfig;
    use tokio::net::TcpListener;

    const SAMPLE_MACOS_SCUTIL_CLASH: &str = "<dictionary> {\n\
  ExceptionsList : <array> {\n\
    0 : 127.0.0.1\n\
    1 : 192.168.0.0/16\n\
    2 : 10.0.0.0/8\n\
    3 : 172.16.0.0/12\n\
    4 : localhost\n\
    5 : *.local\n\
    6 : *.crashlytics.com\n\
    7 : <local>\n\
    8 : powerchina.cn\n\
    9 : *.powerchina.cn\n\
    10 : *.easyops.local\n\
    11 : localhost.sangfor.com.cn\n\
  }\n\
  HTTPEnable : 1\n\
  HTTPPort : 7897\n\
  HTTPProxy : 127.0.0.1\n\
  HTTPSEnable : 1\n\
  HTTPSPort : 7897\n\
  HTTPSProxy : 127.0.0.1\n\
  ProxyAutoConfigEnable : 0\n\
  SOCKSEnable : 1\n\
  SOCKSPort : 7897\n\
  SOCKSProxy : 127.0.0.1\n\
}";

    fn sample_account(
        id: &str,
        kind: &str,
        email: &str,
        imap_host: &str,
        proxy: ProxyConfig,
    ) -> Account {
        Account {
            id: id.into(),
            receive_epoch: 1,
            connection_revision: 1,
            previous_archive_dirs: Vec::new(),
            kind: kind.into(),
            email: email.into(),
            name: id.into(),
            alias: String::new(),
            signature: String::new(),
            auto_download: Default::default(),
            body_cache: Default::default(),
            archive_dirs: Vec::new(),
            receive_protocol: ReceiveProtocol::Imap,
            pop3_host: String::new(),
            pop3_port: 995,
            pop3_tls: true,
            imap_host: imap_host.into(),
            imap_port: 993,
            smtp_host: "smtp.example.com".into(),
            smtp_port: 465,
            proxy,
        }
    }

    #[test]
    fn domestic_presets_cn_edu_loopback_and_private_targets_never_recommend_proxy() {
        assert!(should_skip_proxy_for_target(
            Some("qq"),
            Some("imap.qq.com")
        ));
        assert!(should_skip_proxy_for_target(Some("exmail"), None));
        assert!(should_skip_proxy_for_target(Some("163"), None));
        assert!(should_skip_proxy_for_target(Some("126"), None));
        assert!(should_skip_proxy_for_target(
            Some("custom"),
            Some("mail.buaa.edu.cn")
        ));
        assert!(should_skip_proxy_for_target(
            Some("custom"),
            Some("imap.powerchina.cn")
        ));
        assert!(should_skip_proxy_for_target(
            Some("custom"),
            Some("imap.foxmail.com")
        ));
        assert!(should_skip_proxy_for_target(
            Some("custom"),
            Some("intranet-mail")
        ));
        assert!(should_skip_proxy_for_target(
            Some("custom"),
            Some("10.158.16.82")
        ));
        assert!(should_skip_proxy_for_target(
            Some("custom"),
            Some("127.0.0.1")
        ));
        assert!(should_skip_proxy_for_target(
            Some("custom"),
            Some("[::1]:993")
        ));

        assert!(!should_skip_proxy_for_target(
            Some("gmail"),
            Some("imap.gmail.com")
        ));
        assert!(!should_skip_proxy_for_target(Some("gmail"), None));
        assert!(!should_skip_proxy_for_target(
            Some("custom"),
            Some("outlook.office365.com")
        ));
        assert!(!should_skip_proxy_for_target(
            Some("custom"),
            Some("imap.mail.me.com")
        ));
    }

    #[test]
    fn macos_scutil_parser_prefers_socks5_and_enforces_exceptions_list() {
        let raw = parse_macos_scutil_proxy(SAMPLE_MACOS_SCUTIL_CLASH);
        assert_eq!(raw.socks, Some(("127.0.0.1".into(), 7897)));
        assert_eq!(raw.https, Some(("127.0.0.1".into(), 7897)));
        assert_eq!(raw.http, Some(("127.0.0.1".into(), 7897)));
        assert!(raw.exclude_simple_hostnames);

        let gmail = candidates_from_raw(&raw, Some("imap.gmail.com"));
        assert_eq!(gmail.len(), 2);
        assert_eq!(gmail[0].kind, ProxyKind::Socks5);
        assert_eq!(gmail[0].host, "127.0.0.1");
        assert_eq!(gmail[0].port, 7897);
        assert_eq!(gmail[1].kind, ProxyKind::Http);

        for bypassed in [
            "10.9.31.133",
            "172.16.5.4",
            "192.168.1.1",
            "127.0.0.1",
            "localhost",
            "mail.easyops.local",
            "imap.powerchina.cn",
            "powerchina.cn",
            "mailhub",
            "localhost.sangfor.com.cn",
        ] {
            assert!(
                candidates_from_raw(&raw, Some(bypassed)).is_empty(),
                "{bypassed} should bypass system proxy"
            );
        }

        let https_only = SAMPLE_MACOS_SCUTIL_CLASH.replace("SOCKSEnable : 1", "SOCKSEnable : 0");
        let raw_https = parse_macos_scutil_proxy(&https_only);
        let cands = candidates_from_raw(&raw_https, Some("imap.gmail.com"));
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].kind, ProxyKind::Http);
        assert_eq!(cands[0].port, 7897);
    }

    #[test]
    fn windows_reg_and_env_proxy_parsers_handle_split_protocols_and_overrides() {
        let reg_out = "\
HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings
    ProxyEnable    REG_DWORD    0x1
    ProxyServer    REG_SZ    http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7897
    ProxyOverride    REG_SZ    localhost;10.*;*.corp.internal;<local>
";
        let raw = parse_windows_reg_query(reg_out);
        assert_eq!(raw.socks, Some(("127.0.0.1".into(), 7897)));
        assert_eq!(raw.https, Some(("127.0.0.1".into(), 7891)));
        assert_eq!(raw.http, Some(("127.0.0.1".into(), 7890)));
        assert!(candidates_from_raw(&raw, Some("mail.corp.internal")).is_empty());
        assert!(candidates_from_raw(&raw, Some("10.158.1.9")).is_empty());
        assert!(candidates_from_raw(&raw, Some("intranet")).is_empty());
        let outlook = candidates_from_raw(&raw, Some("outlook.office365.com"));
        assert_eq!(outlook[0].kind, ProxyKind::Socks5);
        assert_eq!(outlook[0].port, 7897);
        assert_eq!(outlook[1].kind, ProxyKind::Http);
        assert_eq!(outlook[1].port, 7891);

        let env_map = HashMap::from([
            ("HTTP_PROXY", "http://127.0.0.1:8080".to_string()),
            ("ALL_PROXY", "socks5h://u:secret@127.0.0.1:1080".to_string()),
            ("NO_PROXY", ".internal.net,10.0.0.0/8".to_string()),
        ]);
        assert!(
            candidates_from_env(Some("api.internal.net"), |k| env_map.get(k).cloned()).is_empty()
        );
        let env_cands = candidates_from_env(Some("imap.gmail.com"), |k| env_map.get(k).cloned());
        assert_eq!(env_cands[0].kind, ProxyKind::Socks5);
        assert_eq!(env_cands[0].port, 1080);
        assert_eq!(env_cands[0].username, "u");
        assert!(env_cands[0].has_password);
    }

    #[tokio::test]
    async fn detect_suggestion_ranks_online_peer_accounts_and_verifies_150ms_liveness() {
        let live_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_port = live_listener.local_addr().unwrap().port();

        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);

        let clash_cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: live_port,
            username: String::new(),
            has_password: false,
        };
        let dead_cfg = ProxyConfig {
            port: dead_port,
            ..clash_cfg.clone()
        };

        let accounts = vec![
            sample_account(
                "g1",
                "gmail",
                "one@gmail.com",
                "imap.gmail.com",
                clash_cfg.clone(),
            ),
            sample_account(
                "g2",
                "gmail",
                "two@gmail.com",
                "imap.gmail.com",
                clash_cfg.clone(),
            ),
            sample_account(
                "g3",
                "gmail",
                "three@gmail.com",
                "imap.gmail.com",
                clash_cfg,
            ),
            sample_account(
                "g_dead",
                "gmail",
                "dead@gmail.com",
                "imap.gmail.com",
                dead_cfg.clone(),
            ),
            sample_account(
                "g_broken",
                "gmail",
                "li42584450@gmail.com",
                "imap.gmail.com",
                ProxyConfig::default(),
            ),
        ];
        let online_ids = HashSet::from(["g1".to_string(), "g2".to_string(), "g3".to_string()]);

        let got = detect_suggestion(
            &accounts,
            &online_ids,
            Some("imap.gmail.com"),
            Some("gmail"),
            Some("g_broken"),
        )
        .await
        .expect("should suggest active peer proxy");
        assert_eq!(got.kind, ProxyKind::Socks5);
        assert_eq!(got.host, "127.0.0.1");
        assert_eq!(got.port, live_port);
        assert_eq!(got.source, "account");
        assert_eq!(got.source_email.as_deref(), Some("one@gmail.com"));
        assert_eq!(got.match_count, 3);

        assert!(
            detect_suggestion(
                &accounts,
                &online_ids,
                Some("imap.qq.com"),
                Some("qq"),
                None,
            )
            .await
            .is_none()
        );

        let dead_only = vec![sample_account(
            "g_dead",
            "gmail",
            "dead@gmail.com",
            "imap.gmail.com",
            dead_cfg,
        )];
        let dead_online = HashSet::from(["g_dead".to_string()]);
        assert!(!probe_proxy_reachable("127.0.0.1", dead_port).await);
        if let Some(fallback) = detect_suggestion(
            &dead_only,
            &dead_online,
            Some("imap.gmail.com"),
            Some("gmail"),
            None,
        )
        .await
        {
            assert_ne!(fallback.port, dead_port);
        }
    }
}
