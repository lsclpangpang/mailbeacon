//! 统一 TCP 代理连接层：支持直连回退、SOCKS5（RFC 1928 / RFC 1929）与 HTTP CONNECT（RFC 9110）。

use std::{
    net::{Ipv4Addr, Ipv6Addr},
    time::Duration,
};

use anyhow::{Context, Result};
use base64::Engine as _;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

use crate::config::{ProxyConfig, ProxyKind, normalize_proxy_host};

/// HTTP CONNECT 响应头读取上限（16 KiB）。
const MAX_HTTP_CONNECT_HEADER: usize = 16 * 1024;

#[derive(Debug)]
pub enum ProxyError {
    /// 无法连接代理服务器或代理握手超时
    Unreachable(String),
    /// 代理服务器要求认证或用户名/密码错误
    AuthFailed(String),
    /// 代理服务器拒绝连接目标主机或返回异常协议数据
    ConnectFailed(String),
    /// 代理配置或目标参数无效
    Config(String),
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(msg)
            | Self::AuthFailed(msg)
            | Self::ConnectFailed(msg)
            | Self::Config(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ProxyError {}

/// 错误链中是否包含代理认证失败（用于停止无意义的死循环重试）。
pub fn is_auth_failed(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<ProxyError>(),
            Some(ProxyError::AuthFailed(_))
        )
    })
}

/// 错误链中是否包含不可自动重试的本地确定性认证失败或配置错误
/// （IMAP/POP3 认证失败、代理认证失败、代理/服务器地址端口配置非法、TLS 主机名格式非法）。
/// 注意：严禁将网络侧 `tokio_rustls::rustls::Error` 归入此类，防止校园网/门户劫持恢复后无法自愈重连。
pub fn is_non_retryable_auth_or_config(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.is::<crate::imap::AuthFailed>()
            || cause.is::<crate::pop3::AuthFailed>()
            || cause.is::<rustls_pki_types::InvalidDnsNameError>()
            || matches!(
                cause.downcast_ref::<ProxyError>(),
                Some(ProxyError::AuthFailed(_) | ProxyError::Config(_))
            )
    })
}

pub(crate) fn strip_ipv6_brackets(host: &str) -> &str {
    let host = host.trim();
    if host.starts_with('[') && host.ends_with(']') && host.len() >= 2 {
        &host[1..host.len() - 1]
    } else {
        host
    }
}

fn format_host_port(host: &str, port: u16) -> String {
    let bare = strip_ipv6_brackets(host);
    if bare.parse::<Ipv6Addr>().is_ok() {
        format!("[{bare}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn has_header_forbidden_char(value: &str) -> bool {
    value
        .chars()
        .any(|c| c == '\r' || c == '\n' || c.is_control())
}

fn validate_connect_inputs(
    proxy: &ProxyConfig,
    proxy_password: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> std::result::Result<String, ProxyError> {
    let proxy_host =
        normalize_proxy_host(&proxy.host, true).map_err(|e| ProxyError::Config(e.to_string()))?;
    if proxy.port == 0 {
        return Err(ProxyError::Config("代理端口请填写 1～65535".into()));
    }
    if target_host.is_empty()
        || target_host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@'))
    {
        return Err(ProxyError::Config("目标服务器地址无效".into()));
    }
    if target_port == 0 {
        return Err(ProxyError::Config("目标服务器端口无效".into()));
    }
    let user = proxy.username.trim();
    if has_header_forbidden_char(user) {
        return Err(ProxyError::Config(
            "代理用户名不能包含换行或控制字符".into(),
        ));
    }
    let pass = proxy_password.filter(|p| !p.is_empty());
    if let Some(p) = pass {
        if has_header_forbidden_char(p) {
            return Err(ProxyError::Config("代理密码不能包含换行或控制字符".into()));
        }
        if user.is_empty() {
            return Err(ProxyError::Config(
                "填写代理密码时请同时填写代理用户名".into(),
            ));
        }
    }
    if proxy.kind == ProxyKind::Socks5 {
        if user.len() > 255 {
            return Err(ProxyError::Config(
                "SOCKS5 代理用户名不能超过 255 字节".into(),
            ));
        }
        if pass.is_some_and(|p| p.len() > 255) {
            return Err(ProxyError::Config(
                "SOCKS5 代理密码不能超过 255 字节".into(),
            ));
        }
        let bare = strip_ipv6_brackets(target_host);
        let is_ip = target_host.parse::<Ipv4Addr>().is_ok() || bare.parse::<Ipv6Addr>().is_ok();
        if !is_ip && target_host.len() > 255 {
            return Err(ProxyError::Config(
                "目标域名过长，无法通过 SOCKS5 代理连接".into(),
            ));
        }
    }
    Ok(proxy_host)
}

/// 建立到目标主机的 TCP 连接：未启用代理时直连，启用代理时经 SOCKS5 或 HTTP CONNECT 建立隧道。
/// RFC 8305 Happy Eyeballs：并发交错竞速 IPv6 与 IPv4 候选地址（间隔 250ms），
/// 避免 IPv6 黑洞网络下每次直连白等 20 秒超时。
async fn connect_happy_eyeballs(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let resolved: Vec<std::net::SocketAddr> =
        tokio::net::lookup_host((host, port)).await?.collect();
    connect_happy_eyeballs_addrs(resolved).await
}

pub(crate) async fn connect_happy_eyeballs_addrs(
    resolved: Vec<std::net::SocketAddr>,
) -> std::io::Result<TcpStream> {
    if resolved.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "DNS 未返回可用地址",
        ));
    }
    if resolved.len() == 1 {
        return TcpStream::connect(resolved[0]).await;
    }
    let mut v6 = Vec::new();
    let mut v4 = Vec::new();
    for addr in resolved {
        if addr.is_ipv6() {
            v6.push(addr);
        } else {
            v4.push(addr);
        }
    }
    let mut ordered = Vec::with_capacity(v6.len() + v4.len());
    let (mut i6, mut i4) = (0, 0);
    while i6 < v6.len() || i4 < v4.len() {
        if i6 < v6.len() {
            ordered.push(v6[i6]);
            i6 += 1;
        }
        if i4 < v4.len() {
            ordered.push(v4[i4]);
            i4 += 1;
        }
    }

    let mut set = tokio::task::JoinSet::new();
    let mut next_idx = 0usize;
    let mut last_err: Option<std::io::Error> = None;

    set.spawn(TcpStream::connect(ordered[next_idx]));
    next_idx += 1;
    let mut next_attempt_at = tokio::time::Instant::now() + Duration::from_millis(250);

    while !set.is_empty() {
        if next_idx < ordered.len() {
            tokio::select! {
                res = set.join_next() => {
                    match res {
                        Some(Ok(Ok(stream))) => return Ok(stream),
                        Some(Ok(Err(e))) => {
                            last_err = Some(e);
                            if set.is_empty() && next_idx < ordered.len() {
                                set.spawn(TcpStream::connect(ordered[next_idx]));
                                next_idx += 1;
                                next_attempt_at = tokio::time::Instant::now() + Duration::from_millis(250);
                            }
                        }
                        Some(Err(e)) => {
                            last_err = Some(std::io::Error::other(e.to_string()));
                            if set.is_empty() && next_idx < ordered.len() {
                                set.spawn(TcpStream::connect(ordered[next_idx]));
                                next_idx += 1;
                                next_attempt_at = tokio::time::Instant::now() + Duration::from_millis(250);
                            }
                        }
                        None => {}
                    }
                }
                _ = tokio::time::sleep_until(next_attempt_at) => {
                    set.spawn(TcpStream::connect(ordered[next_idx]));
                    next_idx += 1;
                    next_attempt_at = tokio::time::Instant::now() + Duration::from_millis(250);
                }
            }
        } else {
            match set.join_next().await {
                Some(Ok(Ok(stream))) => return Ok(stream),
                Some(Ok(Err(e))) => last_err = Some(e),
                Some(Err(e)) => last_err = Some(std::io::Error::other(e.to_string())),
                None => break,
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "无法连接目标服务器")
    }))
}

pub async fn connect_tcp(
    proxy: Option<&ProxyConfig>,
    proxy_password: Option<&str>,
    target_host: &str,
    target_port: u16,
    op_timeout: Duration,
) -> Result<TcpStream> {
    let target_host = target_host.trim();
    let Some(proxy) = proxy.filter(|p| p.enabled) else {
        let dial_host = strip_ipv6_brackets(target_host);
        if dial_host.is_empty()
            || dial_host.chars().any(|c| {
                c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '[' | ']')
            })
        {
            return Err(ProxyError::Config("目标服务器地址无效".into()).into());
        }
        if target_port == 0 {
            return Err(ProxyError::Config("目标服务器端口无效".into()).into());
        }
        let target_label = format_host_port(dial_host, target_port);
        let tcp = timeout(op_timeout, connect_happy_eyeballs(dial_host, target_port))
            .await
            .map_err(|_| anyhow::anyhow!("直连 {target_label} 超时（未启用代理）"))?
            .with_context(|| format!("无法连接 {target_label}"))?;
        return Ok(tcp);
    };

    let proxy_host = validate_connect_inputs(proxy, proxy_password, target_host, target_port)?;
    let proxy_addr_label = format_host_port(&proxy_host, proxy.port);
    let target_label = format_host_port(target_host, target_port);

    // 阶段 1：TCP 连接代理服务器本身（失败或超时均归为 ProxyError::Unreachable）。
    let mut stream = timeout(
        op_timeout,
        TcpStream::connect((proxy_host.as_str(), proxy.port)),
    )
    .await
    .map_err(|_| {
        anyhow::Error::from(ProxyError::Unreachable(format!(
            "无法连接本地代理 {proxy_addr_label}（请确认代理软件已启动）"
        )))
    })?
    .map_err(|e| {
        anyhow::Error::from(ProxyError::Unreachable(format!(
            "无法连接本地代理 {proxy_addr_label}（请确认代理软件已启动）：{e}"
        )))
    })?;
    let _ = stream.set_nodelay(true);

    // 阶段 2：代理握手与 CONNECT 远端目标主机（超时归为 ProxyError::ConnectFailed，避免把节点故障误报为本地代理未启动）。
    timeout(op_timeout, async {
        match proxy.kind {
            ProxyKind::Socks5 => {
                socks5_handshake(
                    &mut stream,
                    proxy.username.trim(),
                    proxy_password.filter(|p| !p.is_empty()),
                    target_host,
                    target_port,
                )
                .await?;
            }
            ProxyKind::Http => {
                http_connect_handshake(
                    &mut stream,
                    proxy.username.trim(),
                    proxy_password.filter(|p| !p.is_empty()),
                    target_host,
                    target_port,
                )
                .await?;
            }
        }
        Ok::<(), anyhow::Error>(())
    })
    .await
    .map_err(|_| {
        anyhow::Error::from(ProxyError::ConnectFailed(format!(
            "通过代理 {proxy_addr_label} 连接 {target_label} 超时（请检查代理节点或规则）"
        )))
    })??;

    Ok(stream)
}

async fn socks5_handshake(
    stream: &mut TcpStream,
    username: &str,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> std::result::Result<(), ProxyError> {
    let has_user = !username.is_empty();
    let greeting: &[u8] = if has_user {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream
        .write_all(greeting)
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("发送 SOCKS5 握手失败：{e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("发送 SOCKS5 握手失败：{e}")))?;

    let mut method_resp = [0u8; 2];
    stream
        .read_exact(&mut method_resp)
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("读取 SOCKS5 握手响应失败：{e}")))?;
    if method_resp[0] != 0x05 {
        return Err(ProxyError::ConnectFailed(format!(
            "SOCKS5 代理协议版本无效（0x{:02x}）",
            method_resp[0]
        )));
    }
    match method_resp[1] {
        0x00 => {}
        0x02 => {
            if !has_user {
                return Err(ProxyError::AuthFailed(
                    "代理服务器要求身份认证，请填写代理用户名和密码".into(),
                ));
            }
            let pass_bytes = password.unwrap_or("").as_bytes();
            let user_bytes = username.as_bytes();
            let mut auth = Vec::with_capacity(3 + user_bytes.len() + pass_bytes.len());
            auth.push(0x01);
            auth.push(user_bytes.len() as u8);
            auth.extend_from_slice(user_bytes);
            auth.push(pass_bytes.len() as u8);
            auth.extend_from_slice(pass_bytes);
            stream
                .write_all(&auth)
                .await
                .map_err(|e| ProxyError::ConnectFailed(format!("发送 SOCKS5 认证失败：{e}")))?;
            stream
                .flush()
                .await
                .map_err(|e| ProxyError::ConnectFailed(format!("发送 SOCKS5 认证失败：{e}")))?;
            let mut auth_resp = [0u8; 2];
            stream
                .read_exact(&mut auth_resp)
                .await
                .map_err(|e| ProxyError::ConnectFailed(format!("读取 SOCKS5 认证响应失败：{e}")))?;
            if auth_resp[0] != 0x01 {
                return Err(ProxyError::ConnectFailed(format!(
                    "SOCKS5 代理认证响应版本无效（0x{:02x}）",
                    auth_resp[0]
                )));
            }
            if auth_resp[1] != 0x00 {
                return Err(ProxyError::AuthFailed(
                    "代理认证失败，请检查代理用户名和密码".into(),
                ));
            }
        }
        0xFF => {
            if !has_user {
                return Err(ProxyError::AuthFailed(
                    "代理服务器要求身份认证，请填写代理用户名和密码".into(),
                ));
            }
            return Err(ProxyError::AuthFailed(
                "代理服务器不支持当前身份认证方式，请检查代理配置".into(),
            ));
        }
        method => {
            return Err(ProxyError::ConnectFailed(format!(
                "SOCKS5 代理返回了不支持的认证方式（0x{method:02x}）"
            )));
        }
    }

    // CONNECT 请求：域名强制使用 ATYP=0x03，交由代理远端解析，防止本地 DNS 污染。
    let mut req = Vec::with_capacity(7 + target_host.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00]);
    let bare = strip_ipv6_brackets(target_host);
    if let Ok(v4) = target_host.parse::<Ipv4Addr>() {
        req.push(0x01);
        req.extend_from_slice(&v4.octets());
    } else if let Ok(v6) = bare.parse::<Ipv6Addr>() {
        req.push(0x04);
        req.extend_from_slice(&v6.octets());
    } else {
        req.push(0x03);
        req.push(target_host.len() as u8);
        req.extend_from_slice(target_host.as_bytes());
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("发送 SOCKS5 连接请求失败：{e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("发送 SOCKS5 连接请求失败：{e}")))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("读取 SOCKS5 连接响应失败：{e}")))?;
    if head[0] != 0x05 {
        return Err(ProxyError::ConnectFailed(format!(
            "SOCKS5 代理响应版本无效（0x{:02x}）",
            head[0]
        )));
    }
    if head[1] != 0x00 {
        let reason = match head[1] {
            0x01 => "SOCKS5 代理服务器常规故障",
            0x02 => "代理规则拒绝连接目标服务器",
            0x03 => "代理报告目标网络不可达",
            0x04 => "代理报告目标主机不可达",
            0x05 => "代理报告目标服务器拒绝连接",
            0x06 => "代理连接目标超时（TTL 过期）",
            0x07 => "SOCKS5 代理不支持 CONNECT 命令",
            0x08 => "SOCKS5 代理不支持该目标地址类型",
            code => {
                return Err(ProxyError::ConnectFailed(format!(
                    "SOCKS5 代理连接目标失败（错误码 0x{code:02x}）"
                )));
            }
        };
        return Err(ProxyError::ConnectFailed(reason.into()));
    }

    // 严格按 ATYP 读完 BND.ADDR + BND.PORT，避免残留字节污染后续 TLS/邮件协议流。
    match head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| ProxyError::ConnectFailed(format!("读取 SOCKS5 绑定地址失败：{e}")))?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| ProxyError::ConnectFailed(format!("读取 SOCKS5 绑定地址失败：{e}")))?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.map_err(|e| {
                ProxyError::ConnectFailed(format!("读取 SOCKS5 绑定域名长度失败：{e}"))
            })?;
            let mut rest = vec![0u8; usize::from(len[0]) + 2];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| ProxyError::ConnectFailed(format!("读取 SOCKS5 绑定域名失败：{e}")))?;
        }
        atyp => {
            return Err(ProxyError::ConnectFailed(format!(
                "SOCKS5 代理返回了未知地址类型（0x{atyp:02x}）"
            )));
        }
    }
    Ok(())
}

async fn http_connect_handshake(
    stream: &mut TcpStream,
    username: &str,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> std::result::Result<(), ProxyError> {
    let authority = format_host_port(target_host, target_port);
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if !username.is_empty() {
        let credentials = format!("{username}:{}", password.unwrap_or(""));
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes());
        request.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("发送 HTTP CONNECT 请求失败：{e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| ProxyError::ConnectFailed(format!("发送 HTTP CONNECT 请求失败：{e}")))?;

    // 严禁使用会预读缓冲的 BufReader：逐字节读到 \r\n\r\n 为止，确保零吞字节。
    let mut header = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= MAX_HTTP_CONNECT_HEADER {
            return Err(ProxyError::ConnectFailed(
                "HTTP 代理响应头超过 16 KiB 上限".into(),
            ));
        }
        stream
            .read_exact(&mut byte)
            .await
            .map_err(|e| ProxyError::ConnectFailed(format!("读取 HTTP 代理响应失败：{e}")))?;
        header.push(byte[0]);
    }

    let first_line_end = header
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(header.len());
    let status_line = String::from_utf8_lossy(&header[..first_line_end]);
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let code_str = parts.next().unwrap_or("");
    let reason = parts.next().unwrap_or("").trim();
    if !version.starts_with("HTTP/1.") || code_str.len() != 3 {
        return Err(ProxyError::ConnectFailed(format!(
            "HTTP 代理返回了无效状态行：{status_line}"
        )));
    }
    let code: u16 = code_str.parse().map_err(|_| {
        ProxyError::ConnectFailed(format!("HTTP 代理返回了无效状态码：{status_line}"))
    })?;
    if (200..=299).contains(&code) {
        return Ok(());
    }
    if code == 407 {
        if username.is_empty() {
            return Err(ProxyError::AuthFailed(
                "代理服务器要求身份认证（HTTP 407），请填写代理用户名和密码".into(),
            ));
        }
        return Err(ProxyError::AuthFailed(
            "代理认证失败（HTTP 407），请检查代理用户名和密码".into(),
        ));
    }
    let suffix = if reason.is_empty() {
        format!("HTTP {code}")
    } else {
        format!("HTTP {code} {reason}")
    };
    Err(ProxyError::ConnectFailed(format!(
        "HTTP 代理连接目标失败（{suffix}）"
    )))
}

#[cfg(test)]
pub(crate) mod test_tls {
    use std::sync::Arc;

    use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    use tokio_rustls::{TlsAcceptor, rustls};

    /// 仅供单元测试信任的本地测试根 CA（有效期 2020–2120，签发 localhost / 127.0.0.1）。
    pub const CERT_PEM: &str = "-----BEGIN CERTIFICATE-----\n\
MIIBbTCCAROgAwIBAgIBATAKBggqhkjOPQQDAjAdMRswGQYDVQQDDBJNYWlsQmVh\n\
Y29uIFRlc3QgQ0EwIBcNMjAwMTAxMDAwMDAwWhgPMjEyMDAxMDEwMDAwMDBaMB0x\n\
GzAZBgNVBAMMEk1haWxCZWFjb24gVGVzdCBDQTBZMBMGByqGSM49AgEGCCqGSM49\n\
AwEHA0IABP74IAS8GLLaweTg/QBQPTAD6Em+k1a+rx/3g2Du4UelwdWy9pPnqOWs\n\
h7pqurrjEhm0CT/g5NI8D1gCVJkpfdijQjBAMA8GA1UdEwEB/wQFMAMBAf8wDgYD\n\
VR0PAQH/BAQDAgEGMB0GA1UdDgQWBBQpC41uzUrlYToNtRvtQ00mfBThuzAKBggq\n\
hkjOPQQDAgNIADBFAiEAp53pInLlg+FcIaP5sRX/xwQRgAoMPe/QMvxvkB+CPj0C\n\
ID/Rq8cYpkIwztBIJtec5E7d6IoaJpnfWPNYYfiXcAsy\n\
-----END CERTIFICATE-----\n";

    const LEAF_CERT_PEM: &str = "-----BEGIN CERTIFICATE-----\n\
MIIBcjCCARmgAwIBAgIBAjAKBggqhkjOPQQDAjAdMRswGQYDVQQDDBJNYWlsQmVh\n\
Y29uIFRlc3QgQ0EwIBcNMjAwMTAxMDAwMDAwWhgPMjEyMDAxMDEwMDAwMDBaMBQx\n\
EjAQBgNVBAMMCWxvY2FsaG9zdDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABHg7\n\
2VZAv7/0Dwv/rphCl8TIUn2IJwUM+ehZCultPDDoR3sb+teHqbdpe0eraXpD3OcE\n\
QbQYCyr5iKr20LhenbqjUTBPMAwGA1UdEwEB/wQCMAAwDgYDVR0PAQH/BAQDAgeA\n\
MBMGA1UdJQQMMAoGCCsGAQUFBwMBMBoGA1UdEQQTMBGCCWxvY2FsaG9zdIcEfwAA\n\
ATAKBggqhkjOPQQDAgNHADBEAiBE8TeyTwfvC9GuDwTRcKG+rS/BEpVZPQZOEmTt\n\
IAPFqAIgf3Fi+w7bpUPofh7heB3jsBfjD6/4nj2uQes4D111BlA=\n\
-----END CERTIFICATE-----\n";

    const LEAF_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg78DJiUijRVBR2pEO\n\
Q6TQ1+yolbGkfg0/qhqPVUEol1ShRANCAAR4O9lWQL+/9A8L/66YQpfEyFJ9iCcF\n\
DPnoWQrpbTww6Ed7G/rXh6m3aXtHq2l6Q9znBEG0GAsq+Yiq9tC4Xp26\n\
-----END PRIVATE KEY-----\n";

    pub fn acceptor() -> TlsAcceptor {
        let certs: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(LEAF_CERT_PEM.as_bytes())
                .map(|c| c.expect("test leaf cert"))
                .collect();
        let key = PrivateKeyDer::from_pem_slice(LEAF_KEY_PEM.as_bytes()).expect("test leaf key");
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("test server TLS versions")
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .expect("test server TLS config");
        TlsAcceptor::from(Arc::new(config))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{
        net::SocketAddr,
        sync::{Arc, Mutex},
    };

    use tokio::{
        io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader},
        net::TcpListener,
    };

    use crate::config::{Account, ReceiveProtocol};

    #[derive(Debug, Clone)]
    struct ObservedSocks5 {
        methods: Vec<u8>,
        auth: Option<(String, String)>,
        atyp: u8,
        target_host: String,
        target_port: u16,
    }

    #[derive(Clone, Default)]
    struct MockSocks5Opts {
        expected_auth: Option<(String, String)>,
        override_target: Option<SocketAddr>,
        fail_rep: Option<u8>,
        reply_domain_bnd: bool,
    }

    async fn spawn_mock_socks5(
        opts: MockSocks5Opts,
    ) -> (SocketAddr, Arc<Mutex<Vec<ObservedSocks5>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let observed_task = observed.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    break;
                };
                let opts = opts.clone();
                let observed = observed_task.clone();
                tokio::spawn(async move {
                    let mut ver_n = [0u8; 2];
                    if client.read_exact(&mut ver_n).await.is_err() || ver_n[0] != 0x05 {
                        return;
                    }
                    let mut methods = vec![0u8; usize::from(ver_n[1])];
                    if client.read_exact(&mut methods).await.is_err() {
                        return;
                    }

                    let mut auth_seen = None;
                    if let Some((exp_u, exp_p)) = &opts.expected_auth {
                        if !methods.contains(&0x02) {
                            let _ = client.write_all(&[0x05, 0xFF]).await;
                            observed.lock().unwrap().push(ObservedSocks5 {
                                methods,
                                auth: None,
                                atyp: 0,
                                target_host: String::new(),
                                target_port: 0,
                            });
                            return;
                        }
                        if client.write_all(&[0x05, 0x02]).await.is_err() {
                            return;
                        }
                        let mut hdr = [0u8; 2];
                        if client.read_exact(&mut hdr).await.is_err() || hdr[0] != 0x01 {
                            return;
                        }
                        let mut u = vec![0u8; usize::from(hdr[1])];
                        if client.read_exact(&mut u).await.is_err() {
                            return;
                        }
                        let mut plen = [0u8; 1];
                        if client.read_exact(&mut plen).await.is_err() {
                            return;
                        }
                        let mut p = vec![0u8; usize::from(plen[0])];
                        if client.read_exact(&mut p).await.is_err() {
                            return;
                        }
                        let u_str = String::from_utf8_lossy(&u).into_owned();
                        let p_str = String::from_utf8_lossy(&p).into_owned();
                        let ok = &u_str == exp_u && &p_str == exp_p;
                        auth_seen = Some((u_str, p_str));
                        let _ = client
                            .write_all(&[0x01, if ok { 0x00 } else { 0x01 }])
                            .await;
                        if !ok {
                            observed.lock().unwrap().push(ObservedSocks5 {
                                methods,
                                auth: auth_seen,
                                atyp: 0,
                                target_host: String::new(),
                                target_port: 0,
                            });
                            return;
                        }
                    } else {
                        if client.write_all(&[0x05, 0x00]).await.is_err() {
                            return;
                        }
                    }

                    let mut req_head = [0u8; 4];
                    if client.read_exact(&mut req_head).await.is_err()
                        || req_head[0] != 0x05
                        || req_head[1] != 0x01
                    {
                        return;
                    }
                    let atyp = req_head[3];
                    let target_host = match atyp {
                        0x01 => {
                            let mut b = [0u8; 4];
                            if client.read_exact(&mut b).await.is_err() {
                                return;
                            }
                            Ipv4Addr::from(b).to_string()
                        }
                        0x03 => {
                            let mut len = [0u8; 1];
                            if client.read_exact(&mut len).await.is_err() {
                                return;
                            }
                            let mut b = vec![0u8; usize::from(len[0])];
                            if client.read_exact(&mut b).await.is_err() {
                                return;
                            }
                            String::from_utf8_lossy(&b).into_owned()
                        }
                        0x04 => {
                            let mut b = [0u8; 16];
                            if client.read_exact(&mut b).await.is_err() {
                                return;
                            }
                            Ipv6Addr::from(b).to_string()
                        }
                        _ => return,
                    };
                    let mut port_bytes = [0u8; 2];
                    if client.read_exact(&mut port_bytes).await.is_err() {
                        return;
                    }
                    let target_port = u16::from_be_bytes(port_bytes);

                    observed.lock().unwrap().push(ObservedSocks5 {
                        methods,
                        auth: auth_seen,
                        atyp,
                        target_host: target_host.clone(),
                        target_port,
                    });

                    if let Some(rep) = opts.fail_rep {
                        let _ = client
                            .write_all(&[0x05, rep, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                            .await;
                        return;
                    }

                    let upstream = if let Some(target) = opts.override_target {
                        TcpStream::connect(target).await
                    } else {
                        TcpStream::connect((target_host.as_str(), target_port)).await
                    };
                    let Ok(mut upstream) = upstream else {
                        let _ = client
                            .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                            .await;
                        return;
                    };

                    if opts.reply_domain_bnd {
                        let bnd = b"proxy.local";
                        let mut resp = vec![0x05, 0x00, 0x00, 0x03, bnd.len() as u8];
                        resp.extend_from_slice(bnd);
                        resp.extend_from_slice(&1080u16.to_be_bytes());
                        if client.write_all(&resp).await.is_err() {
                            return;
                        }
                    } else if client
                        .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
            }
        });
        (addr, observed)
    }

    #[derive(Debug, Clone)]
    struct ObservedHttp {
        request_line: String,
        headers: Vec<String>,
    }

    #[derive(Clone, Default)]
    struct MockHttpOpts {
        expected_auth: Option<(String, String)>,
        override_target: Option<SocketAddr>,
        status_override: Option<String>,
        coalesced_payload: Option<Vec<u8>>,
        oversized_header: bool,
    }

    async fn spawn_mock_http_proxy(
        opts: MockHttpOpts,
    ) -> (SocketAddr, Arc<Mutex<Vec<ObservedHttp>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let observed_task = observed.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    break;
                };
                let opts = opts.clone();
                let observed = observed_task.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut b = [0u8; 1];
                    while !raw.ends_with(b"\r\n\r\n") && raw.len() < 32 * 1024 {
                        if client.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        raw.push(b[0]);
                    }
                    let text = String::from_utf8_lossy(&raw);
                    let mut lines = text.split("\r\n").filter(|l| !l.is_empty());
                    let request_line = lines.next().unwrap_or("").to_string();
                    let headers: Vec<String> = lines.map(str::to_string).collect();
                    observed.lock().unwrap().push(ObservedHttp {
                        request_line: request_line.clone(),
                        headers: headers.clone(),
                    });

                    if opts.oversized_header {
                        let big = format!(
                            "HTTP/1.1 200 Connection Established\r\nX-Pad: {}\r\n\r\n",
                            "A".repeat(MAX_HTTP_CONNECT_HEADER + 64)
                        );
                        let _ = client.write_all(big.as_bytes()).await;
                        return;
                    }

                    if let Some((exp_u, exp_p)) = &opts.expected_auth {
                        let expected = format!(
                            "Basic {}",
                            base64::engine::general_purpose::STANDARD
                                .encode(format!("{exp_u}:{exp_p}").as_bytes())
                        );
                        let matched = headers.iter().any(|h| {
                            h.split_once(':').is_some_and(|(k, v)| {
                                k.eq_ignore_ascii_case("proxy-authorization")
                                    && v.trim() == expected
                            })
                        });
                        if !matched {
                            let _ = client
                                .write_all(
                                    b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"test\"\r\n\r\n",
                                )
                                .await;
                            return;
                        }
                    }

                    if let Some(status) = &opts.status_override {
                        let _ = client
                            .write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes())
                            .await;
                        return;
                    }

                    if let Some(payload) = &opts.coalesced_payload {
                        // 在同一次 write_all 中把响应头与业务首字节粘连发出，检验零预读吞字节。
                        let mut combined =
                            b"HTTP/1.1 200 Connection Established\r\nProxy-Agent: mock\r\n\r\n"
                                .to_vec();
                        combined.extend_from_slice(payload);
                        let _ = client.write_all(&combined).await;
                        let _ = client.flush().await;
                        // 等待对端读完关闭
                        let mut drain = [0u8; 16];
                        let _ = client.read(&mut drain).await;
                        return;
                    }

                    let authority = request_line.split_whitespace().nth(1).unwrap_or("");
                    let upstream = if let Some(target) = opts.override_target {
                        TcpStream::connect(target).await
                    } else {
                        TcpStream::connect(authority).await
                    };
                    let Ok(mut upstream) = upstream else {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                        return;
                    };
                    if client
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
            }
        });
        (addr, observed)
    }

    async fn spawn_echo_server(banner: &'static [u8]) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    if !banner.is_empty() && s.write_all(banner).await.is_err() {
                        return;
                    }
                    let mut buf = [0u8; 256];
                    if let Ok(n) = s.read(&mut buf).await
                        && n > 0
                    {
                        let _ = s.write_all(&buf[..n]).await;
                    }
                });
            }
        });
        addr
    }

    fn test_account(proxy: ProxyConfig) -> Account {
        Account {
            id: "proxy-test".into(),
            receive_epoch: 1,
            connection_revision: 1,
            previous_archive_dirs: Vec::new(),
            kind: "custom".into(),
            email: "alice@example.test".into(),
            name: "Alice".into(),
            alias: String::new(),
            signature: String::new(),
            auto_download: Default::default(),
            body_cache: Default::default(),
            archive_dirs: Vec::new(),
            receive_protocol: ReceiveProtocol::Imap,
            pop3_host: "localhost".into(),
            pop3_port: 995,
            pop3_tls: true,
            imap_host: "localhost".into(),
            imap_port: 993,
            smtp_host: "localhost".into(),
            smtp_port: 465,
            proxy,
        }
    }

    #[tokio::test]
    async fn direct_fallback_connects_without_proxy() {
        let echo = spawn_echo_server(b"HELLO\r\n").await;
        for proxy in [None, Some(ProxyConfig::default())] {
            let mut stream = connect_tcp(
                proxy.as_ref(),
                None,
                "127.0.0.1",
                echo.port(),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
            let mut banner = [0u8; 7];
            stream.read_exact(&mut banner).await.unwrap();
            assert_eq!(&banner, b"HELLO\r\n");
            stream.write_all(b"PING").await.unwrap();
            let mut reply = [0u8; 4];
            stream.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, b"PING");
        }
    }

    #[tokio::test]
    async fn socks5_no_auth_domain_atyp03_and_domain_bnd_reply() {
        let echo = spawn_echo_server(b"* OK TUNNELED\r\n").await;
        let (proxy_addr, observed) = spawn_mock_socks5(MockSocks5Opts {
            expected_auth: None,
            override_target: Some(echo),
            fail_rep: None,
            reply_domain_bnd: true,
        })
        .await;
        let cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: proxy_addr.port(),
            username: String::new(),
            has_password: false,
        };
        // 使用本地不可解析的域名，确保客户端用 ATYP=0x03 交代理远端解析
        let mut stream = connect_tcp(
            Some(&cfg),
            None,
            "imap.remote-only.invalid",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let mut banner = [0u8; 15];
        stream.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"* OK TUNNELED\r\n");

        let obs = observed.lock().unwrap();
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].methods, vec![0x00]);
        assert_eq!(obs[0].atyp, 0x03);
        assert_eq!(obs[0].target_host, "imap.remote-only.invalid");
        assert_eq!(obs[0].target_port, 993);
    }

    #[tokio::test]
    async fn socks5_rfc1929_auth_success_failure_and_errors() {
        let echo = spawn_echo_server(b"OK").await;
        let (proxy_addr, observed) = spawn_mock_socks5(MockSocks5Opts {
            expected_auth: Some(("socks-user".into(), "socks-pass".into())),
            override_target: Some(echo),
            fail_rep: None,
            reply_domain_bnd: false,
        })
        .await;

        // 1. 认证成功
        let ok_cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: proxy_addr.port(),
            username: "socks-user".into(),
            has_password: true,
        };
        let mut stream = connect_tcp(
            Some(&ok_cfg),
            Some("socks-pass"),
            "imap.gmail.com",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let mut b = [0u8; 2];
        stream.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"OK");

        // 2. 密码错误 → ProxyError::AuthFailed
        let err = connect_tcp(
            Some(&ok_cfg),
            Some("wrong-pass"),
            "imap.gmail.com",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(is_auth_failed(&err), "expected AuthFailed, got {err:#}");

        // 3. 未填用户名但代理要求认证（回 0xFF）→ ProxyError::AuthFailed
        let no_user_cfg = ProxyConfig {
            username: String::new(),
            has_password: false,
            ..ok_cfg.clone()
        };
        let err = connect_tcp(
            Some(&no_user_cfg),
            None,
            "imap.gmail.com",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(is_auth_failed(&err), "expected AuthFailed, got {err:#}");

        let obs = observed.lock().unwrap();
        assert_eq!(obs[0].methods, vec![0x00, 0x02]);
        assert_eq!(
            obs[0].auth,
            Some(("socks-user".into(), "socks-pass".into()))
        );
        assert_eq!(obs[0].atyp, 0x03);
        assert_eq!(obs[0].target_host, "imap.gmail.com");

        // 4. 非 0 REP 映射为 ProxyError::ConnectFailed
        let (fail_addr, _) = spawn_mock_socks5(MockSocks5Opts {
            fail_rep: Some(0x05),
            ..Default::default()
        })
        .await;
        let fail_cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: fail_addr.port(),
            username: String::new(),
            has_password: false,
        };
        let err = connect_tcp(
            Some(&fail_cfg),
            None,
            "imap.gmail.com",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ProxyError>(),
            Some(ProxyError::ConnectFailed(_))
        ));

        // 5. 代理不可达 → ProxyError::Unreachable
        let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = unused.local_addr().unwrap().port();
        drop(unused);
        let dead_cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: closed_port,
            username: String::new(),
            has_password: false,
        };
        let err = connect_tcp(
            Some(&dead_cfg),
            None,
            "imap.gmail.com",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ProxyError>(),
            Some(ProxyError::Unreachable(_))
        ));
    }

    #[tokio::test]
    async fn http_connect_200_basic_auth_407_and_preserves_coalesced_first_bytes() {
        // 1. 200 + 紧跟响应头的业务首字节不丢失（零 BufReader 预读吞字节）
        let first_bytes = b"* OK IMMEDIATE IMAP GREETING 0123456789\r\n";
        let (coalesced_addr, observed) = spawn_mock_http_proxy(MockHttpOpts {
            coalesced_payload: Some(first_bytes.to_vec()),
            ..Default::default()
        })
        .await;
        let cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: coalesced_addr.port(),
            username: String::new(),
            has_password: false,
        };
        let mut stream = connect_tcp(
            Some(&cfg),
            None,
            "imap.gmail.com",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let mut got = vec![0u8; first_bytes.len()];
        stream.read_exact(&mut got).await.unwrap();
        assert_eq!(got.as_slice(), first_bytes);
        assert_eq!(
            observed.lock().unwrap()[0].request_line,
            "CONNECT imap.gmail.com:993 HTTP/1.1"
        );
        assert!(
            observed.lock().unwrap()[0]
                .headers
                .iter()
                .any(|h| h == "Host: imap.gmail.com:993")
        );

        // 2. Basic 认证成功与 407 失败
        let echo = spawn_echo_server(b"HTTP-OK").await;
        let (auth_addr, _) = spawn_mock_http_proxy(MockHttpOpts {
            expected_auth: Some(("http-u".into(), "http-p".into())),
            override_target: Some(echo),
            ..Default::default()
        })
        .await;
        let auth_cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: auth_addr.port(),
            username: "http-u".into(),
            has_password: true,
        };
        let mut stream = connect_tcp(
            Some(&auth_cfg),
            Some("http-p"),
            "smtp.gmail.com",
            465,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let mut reply = [0u8; 7];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"HTTP-OK");

        let err = connect_tcp(
            Some(&auth_cfg),
            Some("wrong"),
            "smtp.gmail.com",
            465,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(is_auth_failed(&err), "expected 407 AuthFailed, got {err:#}");

        // 3. 502 → ConnectFailed
        let (err502_addr, _) = spawn_mock_http_proxy(MockHttpOpts {
            status_override: Some("502 Bad Gateway".into()),
            ..Default::default()
        })
        .await;
        let err = connect_tcp(
            Some(&ProxyConfig {
                port: err502_addr.port(),
                ..cfg.clone()
            }),
            None,
            "smtp.gmail.com",
            465,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ProxyError>(),
            Some(ProxyError::ConnectFailed(_))
        ));

        // 4. CRLF 注入防护 → ProxyError::Config
        let err = connect_tcp(
            Some(&cfg),
            None,
            "imap.gmail.com\r\nX-Evil: 1",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ProxyError>(),
            Some(ProxyError::Config(_))
        ));

        // 5. 超过 16 KiB 的响应头被拒绝 → ConnectFailed
        let (big_addr, _) = spawn_mock_http_proxy(MockHttpOpts {
            oversized_header: true,
            ..Default::default()
        })
        .await;
        let err = connect_tcp(
            Some(&ProxyConfig {
                port: big_addr.port(),
                ..cfg
            }),
            None,
            "imap.gmail.com",
            993,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ProxyError>(),
            Some(ProxyError::ConnectFailed(_))
        ));
    }

    async fn spawn_mock_tls_imap(
        expected_login: &'static str,
    ) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = test_tls::acceptor();
        let cmds = Arc::new(Mutex::new(Vec::new()));
        let cmds_task = cmds.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                let cmds = cmds_task.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut reader = BufReader::new(tls);
                    if reader
                        .get_mut()
                        .write_all(b"* OK [CAPABILITY IMAP4rev1] Mock TLS IMAP\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let mut line = String::new();
                    loop {
                        line.clear();
                        let Ok(n) = reader.read_line(&mut line).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        let trimmed = line.trim().to_string();
                        cmds.lock().unwrap().push(trimmed.clone());
                        let mut parts = trimmed.splitn(2, ' ');
                        let tag = parts.next().unwrap_or("A0");
                        let rest = parts.next().unwrap_or("");
                        let upper = rest.to_ascii_uppercase();
                        let reply = if upper.starts_with("LOGIN ") {
                            if rest == expected_login {
                                format!("{tag} OK LOGIN completed\r\n")
                            } else {
                                format!("{tag} NO invalid credentials\r\n")
                            }
                        } else if upper.starts_with("CAPABILITY") {
                            format!(
                                "* CAPABILITY IMAP4rev1 IDLE\r\n{tag} OK CAPABILITY completed\r\n"
                            )
                        } else if upper.starts_with("LOGOUT") {
                            let _ = reader
                                .get_mut()
                                .write_all(format!("* BYE\r\n{tag} OK LOGOUT\r\n").as_bytes())
                                .await;
                            break;
                        } else {
                            format!("{tag} OK\r\n")
                        };
                        if reader.get_mut().write_all(reply.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        (addr, cmds)
    }

    async fn run_smtp_session<S: AsyncRead + AsyncWrite + Unpin>(
        stream: S,
        expected_plain_b64: String,
        received: Arc<Mutex<Vec<String>>>,
    ) {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            line.clear();
            let Ok(n) = reader.read_line(&mut line).await else {
                break;
            };
            if n == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
            let upper = trimmed.to_ascii_uppercase();
            if upper.starts_with("EHLO ") || upper.starts_with("HELO ") {
                let _ = reader
                    .get_mut()
                    .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                    .await;
            } else if upper.starts_with("AUTH PLAIN") {
                let token = trimmed.split_whitespace().nth(2).unwrap_or("");
                let actual = if token.is_empty() {
                    let _ = reader.get_mut().write_all(b"334 \r\n").await;
                    line.clear();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    line.trim().to_string()
                } else {
                    token.to_string()
                };
                if actual == expected_plain_b64 {
                    let _ = reader
                        .get_mut()
                        .write_all(b"235 2.7.0 Authentication successful\r\n")
                        .await;
                } else {
                    let _ = reader
                        .get_mut()
                        .write_all(b"535 5.7.8 Authentication credentials invalid\r\n")
                        .await;
                }
            } else if upper == "NOOP" {
                let _ = reader.get_mut().write_all(b"250 2.0.0 OK\r\n").await;
            } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                let _ = reader.get_mut().write_all(b"250 2.1.0 OK\r\n").await;
            } else if upper == "DATA" {
                let _ = reader
                    .get_mut()
                    .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                    .await;
                let mut body = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    if line == ".\r\n" || line == ".\n" {
                        break;
                    }
                    body.push_str(&line);
                }
                received.lock().unwrap().push(body);
                let _ = reader.get_mut().write_all(b"250 2.0.0 Queued\r\n").await;
            } else if upper == "QUIT" {
                let _ = reader.get_mut().write_all(b"221 2.0.0 Bye\r\n").await;
                break;
            } else {
                let _ = reader.get_mut().write_all(b"250 OK\r\n").await;
            }
        }
    }

    async fn spawn_mock_smtp(
        starttls: bool,
        expected_user: &str,
        expected_pass: &str,
    ) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = test_tls::acceptor();
        let received = Arc::new(Mutex::new(Vec::new()));
        let received_task = received.clone();
        let expected_plain = base64::engine::general_purpose::STANDARD
            .encode(format!("\0{expected_user}\0{expected_pass}").as_bytes());
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                let received = received_task.clone();
                let expected_plain = expected_plain.clone();
                tokio::spawn(async move {
                    if !starttls {
                        let Ok(mut tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        if tls.write_all(b"220 localhost ESMTP\r\n").await.is_err() {
                            return;
                        }
                        run_smtp_session(tls, expected_plain, received).await;
                    } else {
                        let mut reader = BufReader::new(tcp);
                        if reader
                            .get_mut()
                            .write_all(b"220 localhost ESMTP\r\n")
                            .await
                            .is_err()
                        {
                            return;
                        }
                        let mut line = String::new();
                        loop {
                            line.clear();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                                return;
                            }
                            let upper = line.trim().to_ascii_uppercase();
                            if upper.starts_with("EHLO ") {
                                let _ = reader
                                    .get_mut()
                                    .write_all(b"250-localhost\r\n250 STARTTLS\r\n")
                                    .await;
                            } else if upper == "STARTTLS" {
                                let _ = reader
                                    .get_mut()
                                    .write_all(b"220 2.0.0 Ready to start TLS\r\n")
                                    .await;
                                let _ = reader.get_mut().flush().await;
                                let raw_tcp = reader.into_inner();
                                let Ok(tls) = acceptor.accept(raw_tcp).await else {
                                    return;
                                };
                                run_smtp_session(tls, expected_plain, received).await;
                                return;
                            } else {
                                let _ = reader
                                    .get_mut()
                                    .write_all(b"500 Expected STARTTLS\r\n")
                                    .await;
                                return;
                            }
                        }
                    }
                });
            }
        });
        (addr, received)
    }

    async fn spawn_mock_pop3(
        tls: bool,
        expected_user: &'static str,
        expected_pass: &'static str,
    ) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = test_tls::acceptor();
        tokio::spawn(async move {
            async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
                stream: S,
                expected_user: &str,
                expected_pass: &str,
            ) {
                let mut reader = BufReader::new(stream);
                if reader
                    .get_mut()
                    .write_all(b"+OK Mock POP3\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let mut user_ok = false;
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    let trimmed = line.trim();
                    let reply = if let Some(u) = trimmed.strip_prefix("USER ") {
                        user_ok = u == expected_user;
                        "+OK\r\n"
                    } else if let Some(p) = trimmed.strip_prefix("PASS ") {
                        if user_ok && p == expected_pass {
                            "+OK logged in\r\n"
                        } else {
                            "-ERR [AUTH] bad password\r\n"
                        }
                    } else if trimmed == "UIDL" {
                        "+OK\r\n1 uidl-proxied-1\r\n.\r\n"
                    } else if trimmed == "LIST" {
                        "+OK\r\n1 128\r\n.\r\n"
                    } else if trimmed == "QUIT" {
                        let _ = reader.get_mut().write_all(b"+OK bye\r\n").await;
                        break;
                    } else {
                        "-ERR unknown\r\n"
                    };
                    if reader.get_mut().write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            }

            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if tls {
                        if let Ok(tls_stream) = acceptor.accept(tcp).await {
                            serve(tls_stream, expected_user, expected_pass).await;
                        }
                    } else {
                        serve(tcp, expected_user, expected_pass).await;
                    }
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn tls_imap_end_to_end_over_authenticated_socks5_proxy() {
        let (imap_addr, cmds) =
            spawn_mock_tls_imap("LOGIN \"alice@example.test\" \"app-pw\"").await;
        let (proxy_addr, observed) = spawn_mock_socks5(MockSocks5Opts {
            expected_auth: Some(("puser".into(), "ppass".into())),
            override_target: Some(imap_addr),
            ..Default::default()
        })
        .await;
        let acct = test_account(ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: proxy_addr.port(),
            username: "puser".into(),
            has_password: true,
        });
        let mut session = crate::imap::login_with_proxy(&acct, "app-pw", Some("ppass"))
            .await
            .expect("TLS IMAP over SOCKS5 should succeed");
        assert!(
            crate::imap::has_capability(&mut session, "IDLE")
                .await
                .unwrap()
        );
        session.logout().await.unwrap();

        let obs = observed.lock().unwrap();
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].atyp, 0x03);
        assert_eq!(obs[0].target_host, "localhost");
        assert_eq!(obs[0].target_port, 993);
        assert!(cmds.lock().unwrap().iter().any(|c| c.contains("LOGIN")));
    }

    #[tokio::test]
    async fn implicit_tls_smtp_end_to_end_over_http_connect_proxy() {
        let (smtp_addr, received) = spawn_mock_smtp(false, "alice@example.test", "smtp-pw").await;
        let (proxy_addr, observed) = spawn_mock_http_proxy(MockHttpOpts {
            expected_auth: Some(("hu".into(), "hp".into())),
            override_target: Some(smtp_addr),
            ..Default::default()
        })
        .await;
        let acct = test_account(ProxyConfig {
            enabled: true,
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: proxy_addr.port(),
            username: "hu".into(),
            has_password: true,
        });

        crate::smtp::test_connection_with_proxy(&acct, "smtp-pw", Some("hp"))
            .await
            .expect("implicit TLS SMTP test_connection over HTTP CONNECT");

        let raw = b"From: alice@example.test\r\nTo: bob@example.test\r\nSubject: Proxy465\r\n\r\nBody via HTTP proxy\r\n";
        crate::smtp::send_raw_with_proxy(
            &acct,
            "smtp-pw",
            Some("hp"),
            &["bob@example.test".into()],
            raw,
        )
        .await
        .expect("implicit TLS SMTP send_raw over HTTP CONNECT");

        assert_eq!(observed.lock().unwrap().len(), 2);
        assert_eq!(
            observed.lock().unwrap()[0].request_line,
            "CONNECT localhost:465 HTTP/1.1"
        );
        let mails = received.lock().unwrap();
        assert_eq!(mails.len(), 1);
        assert!(mails[0].contains("Body via HTTP proxy"));

        // 代理认证失败发生在 conn.send 之前，必须归类为 not_accepted（绝不卡 Unknown）
        let err = crate::smtp::send_raw_with_proxy(
            &acct,
            "smtp-pw",
            Some("wrong-proxy-pw"),
            &["bob@example.test".into()],
            raw,
        )
        .await
        .unwrap_err();
        assert!(
            crate::smtp::not_accepted(&err),
            "pre-send proxy failure must be not_accepted: {err:#}"
        );

        // SMTP 535 认证失败同样归类为 rejected / not_accepted
        let err = crate::smtp::send_raw_with_proxy(
            &acct,
            "wrong-smtp-pw",
            Some("hp"),
            &["bob@example.test".into()],
            raw,
        )
        .await
        .unwrap_err();
        assert!(
            crate::smtp::rejected(&err),
            "SMTP 535 must be rejected: {err:#}"
        );
        assert!(crate::smtp::not_accepted(&err));
    }

    #[tokio::test]
    async fn starttls_smtp_end_to_end_over_socks5_proxy() {
        let (smtp_addr, received) = spawn_mock_smtp(true, "alice@example.test", "smtp-pw").await;
        let (proxy_addr, observed) = spawn_mock_socks5(MockSocks5Opts {
            expected_auth: Some(("su".into(), "sp".into())),
            override_target: Some(smtp_addr),
            ..Default::default()
        })
        .await;
        let mut acct = test_account(ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: proxy_addr.port(),
            username: "su".into(),
            has_password: true,
        });
        // 587 触发 STARTTLS 路径；代理将 localhost:587 路由到本地 Mock STARTTLS 服务
        acct.smtp_port = 587;

        crate::smtp::test_connection_with_proxy(&acct, "smtp-pw", Some("sp"))
            .await
            .expect("STARTTLS SMTP test_connection over SOCKS5");

        let raw = b"From: alice@example.test\r\nTo: bob@example.test\r\nSubject: Proxy587\r\n\r\nBody via STARTTLS SOCKS5\r\n";
        crate::smtp::send_raw_with_proxy(
            &acct,
            "smtp-pw",
            Some("sp"),
            &["bob@example.test".into()],
            raw,
        )
        .await
        .expect("STARTTLS SMTP send_raw over SOCKS5");

        let obs = observed.lock().unwrap();
        assert_eq!(obs.len(), 2);
        assert_eq!(obs[0].atyp, 0x03);
        assert_eq!(obs[0].target_host, "localhost");
        assert_eq!(obs[0].target_port, 587);
        let mails = received.lock().unwrap();
        assert_eq!(mails.len(), 1);
        assert!(mails[0].contains("Body via STARTTLS SOCKS5"));
    }

    #[tokio::test]
    async fn pop3_tls_and_session_end_to_end_over_proxy() {
        let pop_addr = spawn_mock_pop3(true, "alice@example.test", "pop-pw").await;
        let (proxy_addr, observed) = spawn_mock_http_proxy(MockHttpOpts {
            expected_auth: Some(("pu".into(), "pp".into())),
            override_target: Some(pop_addr),
            ..Default::default()
        })
        .await;
        let mut acct = test_account(ProxyConfig {
            enabled: true,
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: proxy_addr.port(),
            username: "pu".into(),
            has_password: true,
        });
        acct.receive_protocol = ReceiveProtocol::Pop3;
        acct.pop3_tls = true;
        acct.pop3_port = 995;

        let mut pop = crate::pop3::Pop3::login_with_proxy(&acct, "pop-pw", Some("pp"))
            .await
            .expect("TLS POP3 login over HTTP CONNECT");
        let uidls = pop.uidls().await.unwrap();
        assert_eq!(uidls.get(&1).map(String::as_str), Some("uidl-proxied-1"));
        pop.quit().await.unwrap();

        let dir = tempfile::tempdir().unwrap();
        let handle = Arc::new(crate::pop3::Handle::load(dir.path(), "pop-proxy-test"));
        let session =
            crate::pop3::Session::open_with_proxy(handle, &acct, "pop-pw", Some("pp"), true)
                .await
                .expect("POP3 Session::open_with_proxy over HTTP CONNECT");
        assert_eq!(session.ids().len(), 1);
        assert_eq!(session.uidl(session.ids()[0]), Some("uidl-proxied-1"));
        session.close().await;

        assert_eq!(observed.lock().unwrap().len(), 2);
        assert_eq!(
            observed.lock().unwrap()[0].request_line,
            "CONNECT localhost:995 HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn proxy_handshake_stall_reports_connect_failed_not_unreachable() {
        let stalled_proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = stalled_proxy.local_addr().unwrap();
        let _accept_hold = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = stalled_proxy.accept().await {
                held.push(sock);
            }
        });

        for kind in [ProxyKind::Socks5, ProxyKind::Http] {
            let cfg = ProxyConfig {
                enabled: true,
                kind,
                host: "127.0.0.1".into(),
                port: addr.port(),
                username: String::new(),
                has_password: false,
            };
            let err = connect_tcp(
                Some(&cfg),
                None,
                "imap.gmail.com",
                993,
                Duration::from_millis(60),
            )
            .await
            .unwrap_err();
            let msg = format!("{err:#}");
            assert!(
                matches!(
                    err.downcast_ref::<ProxyError>(),
                    Some(ProxyError::ConnectFailed(_))
                ),
                "stalled upstream CONNECT must be ConnectFailed, got: {err:?}"
            );
            assert!(
                msg.contains("imap.gmail.com:993") && msg.contains("超时"),
                "{msg}"
            );
        }
    }

    #[tokio::test]
    async fn direct_invalid_inputs_and_non_retryable_classification_exclude_rustls_errors() {
        for (host, port) in [("", 993u16), ("bad host", 993), ("imap.gmail.com", 0)] {
            let err = connect_tcp(None, None, host, port, Duration::from_secs(1))
                .await
                .unwrap_err();
            assert!(
                is_non_retryable_auth_or_config(&err),
                "expected non-retryable for {host}:{port}"
            );
        }

        let pop_auth = crate::pop3::AuthFailed::for_test("-ERR [AUTH] bad password");
        assert!(is_non_retryable_auth_or_config(&pop_auth.into()));

        let bad_dns = rustls_pki_types::ServerName::try_from("bad..host..invalid/path".to_string())
            .unwrap_err();
        assert!(is_non_retryable_auth_or_config(&anyhow::Error::new(
            bad_dns
        )));

        let tls_err = anyhow::Error::new(tokio_rustls::rustls::Error::General(
            "captive portal self-signed cert".into(),
        ));
        assert!(!is_non_retryable_auth_or_config(&tls_err));
    }
}
