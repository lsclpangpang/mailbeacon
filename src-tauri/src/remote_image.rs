//! Bounded HTTP(S) remote mail image fetcher with per-account proxy routing,
//! strict SSRF protection, magic-byte MIME sniffing, and an in-process LRU cache.

use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

use crate::config::ProxyConfig;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;
const MAX_BRIDGE_HEADER_BYTES: usize = 32 * 1024;

const CACHE_MAX_ENTRIES: usize = 64;
const CACHE_MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const CACHE_MAX_ITEM_BYTES: usize = 8 * 1024 * 1024;

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
const IMAGE_ACCEPT: &str = "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8";
const SEC_FETCH_DEST_IMAGE: &str = "image";
const SEC_FETCH_MODE_NO_CORS: &str = "no-cors";
const SEC_FETCH_SITE_CROSS_SITE: &str = "cross-site";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedImage {
    pub bytes: Vec<u8>,
    pub mime: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    proxy_scope: String,
    url: String,
}

struct CacheEntry {
    key: CacheKey,
    value: Arc<FetchedImage>,
}

#[derive(Default)]
struct ImageCache {
    entries: VecDeque<CacheEntry>,
    total_bytes: usize,
}

impl ImageCache {
    fn get(&mut self, key: &CacheKey, max_bytes: usize) -> Option<Arc<FetchedImage>> {
        let idx = self.entries.iter().position(|e| &e.key == key)?;
        let entry = self.entries.remove(idx)?;
        let value = entry.value.clone();
        self.entries.push_back(entry);
        (value.bytes.len() <= max_bytes).then_some(value)
    }

    fn insert(&mut self, key: CacheKey, value: Arc<FetchedImage>) {
        let size = value.bytes.len();
        if size == 0 || size > CACHE_MAX_ITEM_BYTES || size > CACHE_MAX_TOTAL_BYTES {
            return;
        }
        if let Some(idx) = self.entries.iter().position(|e| e.key == key) {
            if let Some(removed) = self.entries.remove(idx) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.value.bytes.len());
            }
        }
        while self.entries.len() >= CACHE_MAX_ENTRIES
            || self.total_bytes.saturating_add(size) > CACHE_MAX_TOTAL_BYTES
        {
            let Some(oldest) = self.entries.pop_front() else {
                self.total_bytes = 0;
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(oldest.value.bytes.len());
        }
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.entries.push_back(CacheEntry { key, value });
    }
}

fn image_cache() -> &'static Mutex<ImageCache> {
    static CACHE: OnceLock<Mutex<ImageCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ImageCache::default()))
}

fn proxy_cache_scope(proxy: Option<(&ProxyConfig, Option<&str>)>) -> String {
    match proxy.filter(|(cfg, _)| cfg.enabled) {
        Some((cfg, _)) => format!(
            "proxy:{:?}:{}:{}:{}",
            cfg.kind,
            cfg.host.trim().to_ascii_lowercase(),
            cfg.port,
            cfg.username.trim()
        ),
        None => "direct".into(),
    }
}

/// Normalize protocol-relative `//host/...` and raw spaces in remote image URLs.
pub fn normalize_remote_url_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    let with_scheme = if trimmed.starts_with("//") && !trimmed.starts_with("///") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    };
    if reqwest::Url::parse(&with_scheme).is_ok() {
        return Some(with_scheme);
    }
    let encoded_spaces = with_scheme.replace(' ', "%20");
    reqwest::Url::parse(&encoded_spaces)
        .ok()
        .map(|_| encoded_spaces)
}

pub fn is_forbidden_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || octets[0] == 0
        || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 0b0100_0000) // 100.64.0.0/10 CGNAT
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)) // 198.18.0.0/15 benchmark
}

pub fn is_forbidden_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_forbidden_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unicast_link_local()
        || (seg0 & 0xfe00) == 0xfc00 // fc00::/7 Unique Local
}

pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

fn is_forbidden_hostname(host: &str, enforce_ssrf: bool) -> bool {
    let bare = crate::proxy::strip_ipv6_brackets(host)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if bare.is_empty() || bare == "tauri.localhost" || bare.ends_with(".tauri.localhost") {
        return true;
    }
    if !enforce_ssrf {
        return false;
    }
    if bare == "localhost" || bare.ends_with(".localhost") {
        return true;
    }
    if let Ok(v4) = bare.parse::<Ipv4Addr>() {
        return is_forbidden_ipv4(v4);
    }
    if let Ok(v6) = bare.parse::<Ipv6Addr>() {
        return is_forbidden_ipv6(v6);
    }
    false
}

fn validate_url(url: &reqwest::Url, enforce_ssrf: bool) -> Result<(), &'static str> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("不支持打开这种图片地址");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("不支持包含账号口令的图片地址");
    }
    let Some(host) = url.host_str() else {
        return Err("不支持打开这种图片地址");
    };
    if is_forbidden_hostname(host, enforce_ssrf) {
        return Err("已拦截对本机或内网地址的图片请求");
    }
    if url.port_or_known_default().unwrap_or(0) == 0 {
        return Err("图片地址端口无效");
    }
    Ok(())
}

/// Sniff raster or SVG image MIME from file header magic bytes.
pub fn sniff_magic_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 14 && bytes.starts_with(b"BM") {
        return Some("image/bmp");
    }
    if bytes.len() >= 4
        && (bytes.starts_with(&[0x00, 0x00, 0x01, 0x00])
            || bytes.starts_with(&[0x00, 0x00, 0x02, 0x00]))
    {
        return Some("image/x-icon");
    }
    if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && matches!(&bytes[8..12], b"avif" | b"avis" | b"mif1" | b"heic")
    {
        return Some("image/avif");
    }
    if looks_like_svg(bytes) {
        return Some("image/svg+xml");
    }
    None
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head_len = bytes.len().min(2048);
    let Ok(head) = std::str::from_utf8(&bytes[..head_len]) else {
        return false;
    };
    let mut s = head.trim_start_matches('\u{feff}').trim_start();
    let lower_initial = s.to_ascii_lowercase();
    if lower_initial.starts_with("<!doctype html") || lower_initial.starts_with("<html") {
        return false;
    }
    loop {
        s = s.trim_start();
        if s.starts_with("<?xml") {
            let Some(end) = s.find("?>") else {
                return false;
            };
            s = &s[end + 2..];
        } else if s.starts_with("<!--") {
            let Some(end) = s.find("-->") else {
                return false;
            };
            s = &s[end + 3..];
        } else if s.len() >= 9 && s[..9].eq_ignore_ascii_case("<!doctype") {
            let Some(end) = s.find('>') else {
                return false;
            };
            let doctype = s[..=end].to_ascii_lowercase();
            if doctype.contains("html") {
                return false;
            }
            s = &s[end + 1..];
        } else {
            break;
        }
    }
    s.len() >= 4
        && s[..4].eq_ignore_ascii_case("<svg")
        && s[4..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/')
}

fn looks_like_non_image_document(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"%PDF-") {
        return true;
    }
    let head_len = bytes.len().min(512);
    let Ok(head) = std::str::from_utf8(&bytes[..head_len]) else {
        return false;
    };
    let lower = head
        .trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_lowercase();
    lower.starts_with("<!doctype html")
        || lower.starts_with("<html")
        || lower.starts_with("<head")
        || lower.starts_with("<body")
        || lower.starts_with("<script")
}

/// Normalize a `Content-Type` header value (stripping `; charset=...` etc.) to a canonical image MIME.
pub fn normalize_declared_image_mime(content_type: &str, allow_svg: bool) -> Option<&'static str> {
    let media = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match media.as_str() {
        "image/png" | "image/x-png" | "image/apng" => Some("image/png"),
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        "image/bmp" | "image/x-bmp" | "image/x-ms-bmp" => Some("image/bmp"),
        "image/x-icon" | "image/vnd.microsoft.icon" | "image/ico" | "image/icon" => {
            Some("image/x-icon")
        }
        "image/avif" => Some("image/avif"),
        "image/svg+xml" if allow_svg => Some("image/svg+xml"),
        _ => None,
    }
}

/// Infer canonical image MIME from URL `wx_fmt` query parameter or path extension.
pub fn mime_from_url_or_name(url_or_name: &str, allow_svg: bool) -> Option<&'static str> {
    if let Ok(parsed) = reqwest::Url::parse(url_or_name) {
        for (k, v) in parsed.query_pairs() {
            if k.eq_ignore_ascii_case("wx_fmt") || k.eq_ignore_ascii_case("format") {
                if let Some(mime) = mime_from_token(&v, allow_svg) {
                    return Some(mime);
                }
            }
        }
        if let Some(mime) = mime_from_path_ext(parsed.path(), allow_svg) {
            return Some(mime);
        }
        return None;
    }
    let before_fragment = url_or_name.split('#').next().unwrap_or(url_or_name);
    if let Some((_, query)) = before_fragment.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k.eq_ignore_ascii_case("wx_fmt") || k.eq_ignore_ascii_case("format") {
                    if let Some(mime) = mime_from_token(v, allow_svg) {
                        return Some(mime);
                    }
                }
            }
        }
    }
    let path = before_fragment.split('?').next().unwrap_or(before_fragment);
    mime_from_path_ext(path, allow_svg)
}

fn mime_from_path_ext(path: &str, allow_svg: bool) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?;
    if ext.len() == path.len() {
        return None;
    }
    mime_from_token(ext, allow_svg)
}

fn mime_from_token(token: &str, allow_svg: bool) -> Option<&'static str> {
    match token
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "png" | "apng" => Some("image/png"),
        "jpg" | "jpeg" | "jpe" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "ico" | "cur" => Some("image/x-icon"),
        "avif" => Some("image/avif"),
        "svg" | "svgz" if allow_svg => Some("image/svg+xml"),
        _ => None,
    }
}

/// Map canonical or raw image MIME / URL / bytes to a safe file extension.
pub fn image_ext_for_mime_or_url(
    content_type: Option<&str>,
    url_or_name: Option<&str>,
    bytes: &[u8],
) -> &'static str {
    let detected = detect_image_mime(content_type, url_or_name, bytes, true);
    match detected.as_deref() {
        Some("image/png") => "png",
        Some("image/jpeg") => "jpg",
        Some("image/gif") => "gif",
        Some("image/webp") => "webp",
        Some("image/bmp") => "bmp",
        Some("image/x-icon") => "ico",
        Some("image/avif") => "avif",
        Some("image/svg+xml") => "svg",
        _ => "png",
    }
}

/// Magic-byte-first image MIME detector with `Content-Type` and URL/filename fallbacks.
pub fn detect_image_mime(
    content_type: Option<&str>,
    url_or_name: Option<&str>,
    bytes: &[u8],
    allow_svg: bool,
) -> Option<String> {
    if let Some(magic) = sniff_magic_mime(bytes) {
        if magic == "image/svg+xml" && !allow_svg {
            return None;
        }
        return Some(magic.to_string());
    }
    if looks_like_non_image_document(bytes) {
        return None;
    }
    let raw_media = content_type
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if let Some(declared) = content_type.and_then(|ct| normalize_declared_image_mime(ct, allow_svg))
    {
        return Some(declared.to_string());
    }
    let ambiguous_ct = raw_media.is_empty()
        || matches!(
            raw_media.as_str(),
            "application/octet-stream"
                | "binary/octet-stream"
                | "image/*"
                | "image/other"
                | "text/xml"
                | "application/xml"
        );
    if ambiguous_ct {
        if let Some(inferred) = url_or_name.and_then(|u| mime_from_url_or_name(u, allow_svg)) {
            if inferred == "image/svg+xml" && !looks_like_svg(bytes) {
                return None;
            }
            return Some(inferred.to_string());
        }
    }
    None
}

async fn dial_upstream(
    proxy: Option<(&ProxyConfig, Option<&str>)>,
    target_host: &str,
    target_port: u16,
    enforce_ssrf: bool,
) -> Result<TcpStream, String> {
    let dial_host = crate::proxy::strip_ipv6_brackets(target_host);
    if is_forbidden_hostname(dial_host, enforce_ssrf) {
        return Err("已拦截对本机或内网地址的图片请求".into());
    }
    if let Some((cfg, pass)) = proxy.filter(|(c, _)| c.enabled) {
        return crate::proxy::connect_tcp(Some(cfg), pass, dial_host, target_port, CONNECT_TIMEOUT)
            .await
            .map_err(|e| format!("{e:#}"));
    }

    let resolved: Vec<SocketAddr> = timeout(
        CONNECT_TIMEOUT,
        tokio::net::lookup_host((dial_host, target_port)),
    )
    .await
    .map_err(|_| "解析图片服务器地址超时".to_string())?
    .map_err(|e| format!("无法解析图片服务器 {dial_host}：{e}"))?
    .collect();

    if resolved.is_empty() {
        return Err(format!("无法解析图片服务器 {dial_host}"));
    }
    if enforce_ssrf && resolved.iter().any(|addr| is_forbidden_ip(addr.ip())) {
        return Err("已拦截对本机或内网地址的图片请求".into());
    }

    match timeout(
        CONNECT_TIMEOUT,
        crate::proxy::connect_happy_eyeballs_addrs(resolved),
    )
    .await
    {
        Ok(Ok(stream)) => {
            let _ = stream.set_nodelay(true);
            Ok(stream)
        }
        Ok(Err(e)) => Err(format!("无法连接图片服务器 {dial_host}：{e}")),
        Err(_) => Err(format!("无法连接图片服务器 {dial_host}：连接超时")),
    }
}

fn parse_connect_authority(authority: &str) -> Result<(String, u16), String> {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, port_part) = rest
            .split_once("]:")
            .ok_or_else(|| "代理 CONNECT 目标无效".to_string())?;
        let port: u16 = port_part
            .parse()
            .map_err(|_| "代理 CONNECT 端口无效".to_string())?;
        if port == 0 {
            return Err("代理 CONNECT 端口无效".into());
        }
        return Ok((host.to_string(), port));
    }
    let (host, port_part) = trimmed
        .rsplit_once(':')
        .ok_or_else(|| "代理 CONNECT 目标无效".to_string())?;
    let port: u16 = port_part
        .parse()
        .map_err(|_| "代理 CONNECT 端口无效".to_string())?;
    if host.is_empty() || port == 0 {
        return Err("代理 CONNECT 目标无效".into());
    }
    Ok((host.to_string(), port))
}

async fn read_http_header_block(stream: &mut TcpStream) -> Result<(String, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head_end = pos + 4;
            let leftover = buf[head_end..].to_vec();
            let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
            return Ok((head, leftover));
        }
        if buf.len() >= MAX_BRIDGE_HEADER_BYTES {
            return Err("请求头过大".into());
        }
        let n = timeout(CONNECT_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| "读取本地代理桥请求超时".to_string())?
            .map_err(|e| format!("读取本地代理桥请求失败：{e}"))?;
        if n == 0 {
            return Err("本地代理桥连接意外关闭".into());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

struct BridgeGuard {
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for BridgeGuard {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

type BridgeErrors = Arc<Mutex<std::collections::HashMap<String, (Instant, String)>>>;

async fn spawn_local_bridge(
    proxy: Option<(ProxyConfig, Option<String>)>,
    enforce_ssrf: bool,
) -> Result<(SocketAddr, BridgeErrors, BridgeGuard), String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("初始化图片网络通道失败：{e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("初始化图片网络通道失败：{e}"))?;
    let bridge_errs: BridgeErrors = Arc::new(Mutex::new(std::collections::HashMap::new()));
    let err_map = bridge_errs.clone();

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                break;
            };
            let proxy_clone = proxy.clone();
            let err_map = err_map.clone();
            tokio::spawn(async move {
                let mut err_key: Option<String> = None;
                let outcome: Result<(), String> = async {
                    let (head, leftover) = read_http_header_block(&mut client).await?;
                    let mut lines = head.split("\r\n");
                    let request_line = lines.next().ok_or_else(|| "空请求行".to_string())?;
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let target = parts.next().unwrap_or("");
                    let proxy_ref = proxy_clone
                        .as_ref()
                        .map(|(cfg, pass)| (cfg, pass.as_deref()));

                    if method.eq_ignore_ascii_case("CONNECT") {
                        let (host, port) = parse_connect_authority(target)?;
                        err_key = Some(format!("{}:{}", host.to_ascii_lowercase(), port));
                        let mut upstream =
                            dial_upstream(proxy_ref, &host, port, enforce_ssrf).await?;
                        client
                            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                            .await
                            .map_err(|e| e.to_string())?;
                        if !leftover.is_empty() {
                            upstream
                                .write_all(&leftover)
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                        return Ok(());
                    }

                    let parsed = reqwest::Url::parse(target)
                        .map_err(|_| "不支持打开这种图片地址".to_string())?;
                    validate_url(&parsed, enforce_ssrf).map_err(str::to_string)?;
                    let host = parsed
                        .host_str()
                        .ok_or_else(|| "不支持打开这种图片地址".to_string())?;
                    let port = parsed.port_or_known_default().unwrap_or(80);
                    let mut upstream = dial_upstream(proxy_ref, host, port, enforce_ssrf).await?;

                    let mut origin_path = if parsed.path().is_empty() {
                        "/".to_string()
                    } else {
                        parsed.path().to_string()
                    };
                    if let Some(q) = parsed.query() {
                        origin_path.push('?');
                        origin_path.push_str(q);
                    }

                    let mut forwarded = format!("{method} {origin_path} HTTP/1.1\r\n");
                    for line in lines {
                        let lower = line.to_ascii_lowercase();
                        if lower.starts_with("proxy-authorization:")
                            || lower.starts_with("proxy-connection:")
                            || lower.starts_with("connection:")
                        {
                            continue;
                        }
                        if !line.is_empty() {
                            forwarded.push_str(line);
                            forwarded.push_str("\r\n");
                        }
                    }
                    forwarded.push_str("Connection: close\r\n\r\n");
                    upstream
                        .write_all(forwarded.as_bytes())
                        .await
                        .map_err(|e| e.to_string())?;
                    if !leftover.is_empty() {
                        upstream
                            .write_all(&leftover)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    let _ = tokio::io::copy(&mut upstream, &mut client).await;
                    Ok(())
                }
                .await;

                if let Err(err) = outcome {
                    if let Some(key) = err_key {
                        let mut guard = err_map.lock().unwrap();
                        guard.retain(|_, (ts, _)| ts.elapsed() < Duration::from_secs(5));
                        guard.insert(key, (Instant::now(), err.clone()));
                    }
                    use base64::Engine as _;
                    let encoded = base64::engine::general_purpose::STANDARD.encode(err.as_bytes());
                    let resp = format!(
                        "HTTP/1.1 502 Bad Gateway\r\nX-Bridge-Error: {encoded}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = client.write_all(resp.as_bytes()).await;
                }
            });
        }
    });

    Ok((addr, bridge_errs, BridgeGuard { handle }))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ImageClientKey {
    runtime_id: tokio::runtime::Id,
    proxy_scope: String,
    proxy_password_hash: Option<[u8; 32]>,
    enforce_ssrf: bool,
}

struct PooledImageClient {
    client: reqwest::Client,
    bridge_errs: BridgeErrors,
    guard: Arc<BridgeGuard>,
    last_used: Instant,
}

fn hash_proxy_password(pass: Option<&str>) -> Option<[u8; 32]> {
    pass.map(|p| {
        let digest = ring::digest::digest(&ring::digest::SHA256, p.as_bytes());
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_ref());
        out
    })
}

fn image_client_pool()
-> &'static tokio::sync::Mutex<std::collections::HashMap<ImageClientKey, PooledImageClient>> {
    static POOL: OnceLock<
        tokio::sync::Mutex<std::collections::HashMap<ImageClientKey, PooledImageClient>>,
    > = OnceLock::new();
    POOL.get_or_init(|| tokio::sync::Mutex::new(std::collections::HashMap::new()))
}

fn cached_extra_ca_certs() -> Vec<reqwest::Certificate> {
    static CERTS: OnceLock<Vec<reqwest::Certificate>> = OnceLock::new();
    CERTS
        .get_or_init(|| {
            let Some(pem) = crate::imap::extra_ca_pem() else {
                return Vec::new();
            };
            if let Ok(certs) = reqwest::Certificate::from_pem_bundle(&pem) {
                certs
            } else if let Ok(cert) = reqwest::Certificate::from_pem(&pem) {
                vec![cert]
            } else {
                Vec::new()
            }
        })
        .clone()
}

async fn get_or_build_image_client(
    proxy_scope: &str,
    owned_proxy: Option<(ProxyConfig, Option<String>)>,
    enforce_ssrf: bool,
) -> Result<(reqwest::Client, BridgeErrors, Arc<BridgeGuard>), String> {
    let key = ImageClientKey {
        runtime_id: tokio::runtime::Handle::current().id(),
        proxy_scope: proxy_scope.to_string(),
        proxy_password_hash: hash_proxy_password(
            owned_proxy.as_ref().and_then(|(_, p)| p.as_deref()),
        ),
        enforce_ssrf,
    };
    let mut pool = image_client_pool().lock().await;
    if let Some(existing) = pool.get_mut(&key) {
        if !existing.guard.handle.is_finished() {
            existing.last_used = Instant::now();
            return Ok((
                existing.client.clone(),
                existing.bridge_errs.clone(),
                existing.guard.clone(),
            ));
        }
        pool.remove(&key);
    }
    let (bridge_addr, bridge_errs, guard) = spawn_local_bridge(owned_proxy, enforce_ssrf).await?;
    let guard = Arc::new(guard);
    let mut builder = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(BROWSER_USER_AGENT)
        .referer(false)
        .no_proxy()
        .proxy(
            reqwest::Proxy::all(format!("http://{bridge_addr}"))
                .map_err(|e| format!("配置图片网络通道失败：{e}"))?,
        )
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error("图片跳转次数过多");
            }
            if let Err(reason) = validate_url(attempt.url(), enforce_ssrf) {
                return attempt.error(reason);
            }
            attempt.follow()
        }));
    for cert in cached_extra_ca_certs() {
        builder = builder.add_root_certificate(cert);
    }
    let client = builder.build().map_err(|e| format!("下载图片失败：{e}"))?;
    if pool.len() >= 16 {
        if let Some(oldest_key) = pool
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(k, _)| k.clone())
        {
            pool.remove(&oldest_key);
        }
    }
    pool.insert(
        key,
        PooledImageClient {
            client: client.clone(),
            bridge_errs: bridge_errs.clone(),
            guard: guard.clone(),
            last_used: Instant::now(),
        },
    );
    Ok((client, bridge_errs, guard))
}

async fn fetch_image_inner(
    raw_url: &str,
    max_bytes: usize,
    proxy: Option<(&ProxyConfig, Option<&str>)>,
    allow_private_direct_for_test: bool,
    use_cache: bool,
) -> Result<FetchedImage, String> {
    let normalized =
        normalize_remote_url_input(raw_url).ok_or_else(|| "不支持打开这种图片地址".to_string())?;
    let parsed =
        reqwest::Url::parse(&normalized).map_err(|_| "不支持打开这种图片地址".to_string())?;
    // 无论是否启用账号代理（桌面端通常为本地 127.0.0.1:7897 Clash），始终执行 URL 字面量与重定向 SSRF 拦截，
    // 阻断恶意邮件借本机代理反射访问 127.0.0.1 端口或内网 VPN 地址。
    let enforce_ssrf = !allow_private_direct_for_test;
    validate_url(&parsed, enforce_ssrf).map_err(str::to_string)?;

    let cache_key = CacheKey {
        proxy_scope: proxy_cache_scope(proxy),
        url: parsed.as_str().to_string(),
    };
    if use_cache {
        if let Some(cached) = image_cache().lock().unwrap().get(&cache_key, max_bytes) {
            return Ok((*cached).clone());
        }
    }

    let owned_proxy = proxy
        .filter(|(cfg, _)| cfg.enabled)
        .map(|(cfg, pass)| (cfg.clone(), pass.map(str::to_string)));
    let (client, bridge_errs, _bridge_guard) =
        get_or_build_image_client(&cache_key.proxy_scope, owned_proxy, enforce_ssrf).await?;
    let host_key = parsed.host_str().map(|h| {
        format!(
            "{}:{}",
            h.trim_matches(|c| c == '[' || c == ']')
                .to_ascii_lowercase(),
            parsed.port_or_known_default().unwrap_or(80)
        )
    });
    let take_bridge_err = || {
        let key = host_key.as_deref()?;
        let mut guard = bridge_errs.lock().unwrap();
        guard
            .remove(key)
            .filter(|(ts, _)| ts.elapsed() < Duration::from_secs(5))
            .map(|(_, msg)| msg)
    };

    let response = client
        .get(parsed.clone())
        .header(reqwest::header::ACCEPT, IMAGE_ACCEPT)
        .header("Sec-Fetch-Dest", SEC_FETCH_DEST_IMAGE)
        .header("Sec-Fetch-Mode", SEC_FETCH_MODE_NO_CORS)
        .header("Sec-Fetch-Site", SEC_FETCH_SITE_CROSS_SITE)
        .send()
        .await
        .map_err(|e| take_bridge_err().unwrap_or_else(|| format!("下载图片失败：{e}")))?;

    if !response.status().is_success() {
        if response.status() == reqwest::StatusCode::BAD_GATEWAY {
            if let Some(val) = response
                .headers()
                .get("x-bridge-error")
                .and_then(|v| v.to_str().ok())
            {
                use base64::Engine as _;
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(val) {
                    if let Ok(msg) = String::from_utf8(bytes) {
                        if !msg.is_empty() {
                            return Err(msg);
                        }
                    }
                }
            }
            if let Some(err) = take_bridge_err() {
                return Err(err);
            }
        }
        return Err(format!("下载图片失败：HTTP {}", response.status()));
    }

    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err("图片太大，无法打开".into());
    }

    let final_url = response.url().as_str().to_string();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let mut bytes = Vec::new();
    let mut response = response;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("下载图片失败：{e}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err("图片太大，无法打开".into());
        }
        bytes.extend_from_slice(&chunk);
    }

    if bytes.is_empty() {
        return Err("下载图片失败：内容为空".into());
    }

    let mime = detect_image_mime(content_type.as_deref(), Some(&final_url), &bytes, true)
        .or_else(|| detect_image_mime(content_type.as_deref(), Some(parsed.as_str()), &bytes, true))
        .ok_or_else(|| "服务器返回的不是有效图片".to_string())?;

    let fetched = FetchedImage { bytes, mime };
    if use_cache {
        image_cache()
            .lock()
            .unwrap()
            .insert(cache_key, Arc::new(fetched.clone()));
    }
    Ok(fetched)
}

/// Async remote image download with optional per-account proxy, SSRF guard, MIME sniffing, and LRU cache.
pub async fn fetch_image(
    url: &str,
    max_bytes: usize,
    proxy: Option<(&ProxyConfig, Option<&str>)>,
) -> Result<FetchedImage, String> {
    fetch_image_inner(url, max_bytes, proxy, false, true).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProxyKind;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

    async fn spawn_http_mock(
        responses: Vec<Vec<u8>>,
    ) -> (SocketAddr, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let hits_task = hits.clone();
        let requests_task = requests.clone();

        tokio::spawn(async move {
            let mut idx = 0usize;
            while let Ok((mut stream, _)) = listener.accept().await {
                let n = hits_task.fetch_add(1, Ordering::SeqCst);
                let payload = responses
                    .get(idx)
                    .or_else(|| responses.last())
                    .cloned()
                    .unwrap_or_default();
                idx = idx.saturating_add(1);
                let req_store = requests_task.clone();
                let _ = n;
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    if let Ok(read_n) = stream.read(&mut buf).await {
                        req_store
                            .lock()
                            .unwrap()
                            .push(String::from_utf8_lossy(&buf[..read_n]).into_owned());
                    }
                    let _ = stream.write_all(&payload).await;
                });
            }
        });
        (addr, hits, requests)
    }

    #[tokio::test]
    async fn downloads_valid_images_sends_browser_headers_without_referer_and_caches() {
        let body = [
            b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 16\r\n\r\n"
                .as_slice(),
            TINY_PNG,
        ]
        .concat();
        let (addr, hits, requests) = spawn_http_mock(vec![body]).await;
        let url = format!("http://{addr}/wechat/img?wx_fmt=jpeg");

        let first = fetch_image_inner(&url, 1024, None, true, true)
            .await
            .unwrap();
        assert_eq!(first.bytes, TINY_PNG);
        assert_eq!(
            first.mime, "image/png",
            "magic bytes take precedence over octet-stream and wx_fmt"
        );

        let second = fetch_image_inner(&url, 1024, None, true, true)
            .await
            .unwrap();
        assert_eq!(second, first);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "second fetch should hit in-memory LRU cache"
        );

        let raw_req = requests.lock().unwrap()[0].to_ascii_lowercase();
        assert!(raw_req.contains("user-agent: mozilla/5.0"), "{raw_req}");
        assert!(
            raw_req.contains("accept: image/avif,image/webp"),
            "{raw_req}"
        );
        assert!(
            raw_req.contains("sec-fetch-dest: image\r\n"),
            "must include Sec-Fetch-Dest: image: {raw_req}"
        );
        assert!(
            raw_req.contains("sec-fetch-mode: no-cors\r\n"),
            "must include Sec-Fetch-Mode: no-cors: {raw_req}"
        );
        assert!(
            raw_req.contains("sec-fetch-site: cross-site\r\n"),
            "must include Sec-Fetch-Site: cross-site: {raw_req}"
        );
        assert!(
            !raw_req.contains("\r\nreferer:"),
            "must not leak Referer: {raw_req}"
        );
    }

    fn parse_client_hello_alpn(record: &[u8]) -> Vec<String> {
        if record.len() < 9 || record[0] != 0x16 || record[5] != 0x01 {
            return Vec::new();
        }
        let hs_len =
            ((record[6] as usize) << 16) | ((record[7] as usize) << 8) | (record[8] as usize);
        let Some(body) = record.get(9..9 + hs_len) else {
            return Vec::new();
        };
        if body.len() < 35 {
            return Vec::new();
        }
        let mut idx = 34;
        let sid_len = *body.get(idx).unwrap_or(&0) as usize;
        idx += 1 + sid_len;
        let Some(cs_bytes) = body.get(idx..idx + 2) else {
            return Vec::new();
        };
        idx += 2 + u16::from_be_bytes([cs_bytes[0], cs_bytes[1]]) as usize;
        let Some(&comp_len) = body.get(idx) else {
            return Vec::new();
        };
        idx += 1 + comp_len as usize;
        let Some(ext_total_bytes) = body.get(idx..idx + 2) else {
            return Vec::new();
        };
        let ext_total = u16::from_be_bytes([ext_total_bytes[0], ext_total_bytes[1]]) as usize;
        idx += 2;
        let Some(mut exts) = body.get(idx..idx + ext_total) else {
            return Vec::new();
        };
        while exts.len() >= 4 {
            let ext_type = u16::from_be_bytes([exts[0], exts[1]]);
            let ext_len = u16::from_be_bytes([exts[2], exts[3]]) as usize;
            let Some(ext_data) = exts.get(4..4 + ext_len) else {
                break;
            };
            exts = &exts[4 + ext_len..];
            if ext_type == 0x0010 && ext_data.len() >= 2 {
                let list_len = u16::from_be_bytes([ext_data[0], ext_data[1]]) as usize;
                let Some(mut list) = ext_data.get(2..2 + list_len) else {
                    break;
                };
                let mut protos = Vec::new();
                while let Some(&plen) = list.first() {
                    let plen = plen as usize;
                    let Some(pbytes) = list.get(1..1 + plen) else {
                        break;
                    };
                    protos.push(String::from_utf8_lossy(pbytes).into_owned());
                    list = &list[1 + plen..];
                }
                return protos;
            }
        }
        Vec::new()
    }

    #[tokio::test]
    async fn https_requests_advertise_h2_alpn_in_tls_client_hello() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured_alpn: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = captured_alpn.clone();

        let server = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut head = [0u8; 5];
                if stream.read_exact(&mut head).await.is_ok() && head[0] == 0x16 {
                    let rec_len = u16::from_be_bytes([head[3], head[4]]) as usize;
                    let mut record = Vec::with_capacity(5 + rec_len);
                    record.extend_from_slice(&head);
                    let mut rest = vec![0u8; rec_len];
                    if stream.read_exact(&mut rest).await.is_ok() {
                        record.extend_from_slice(&rest);
                        *captured_clone.lock().unwrap() = parse_client_hello_alpn(&record);
                    }
                }
            }
        });

        let url = format!("https://{addr}/assets/img/logo.png");
        let _ = fetch_image_inner(&url, 1024, None, true, false).await;
        let _ = server.await;

        let alpn = captured_alpn.lock().unwrap().clone();
        assert!(
            alpn.iter().any(|p| p == "h2"),
            "HTTPS image requests must advertise h2 ALPN to avoid CDN HTTP/1.1 bot blocks, got {alpn:?}"
        );
        assert!(
            alpn.iter().any(|p| p == "http/1.1"),
            "HTTPS image requests must keep http/1.1 ALPN fallback, got {alpn:?}"
        );
    }

    #[tokio::test]
    async fn caps_response_size_and_rejects_html_or_error_responses() {
        for header in ["Content-Length: 16\r\n", "Connection: close\r\n"] {
            let payload = [
                format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n{header}\r\n").as_bytes(),
                TINY_PNG,
            ]
            .concat();
            let (addr, _, _) = spawn_http_mock(vec![payload]).await;
            let url = format!("http://{addr}/too-big.png");
            assert!(
                fetch_image_inner(&url, 8, None, true, false).await.is_err(),
                "must enforce max_bytes"
            );
        }

        let html_200 = b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 29\r\n\r\n<!doctype html><p>blocked</p>".to_vec();
        let (addr, _, _) = spawn_http_mock(vec![html_200]).await;
        assert!(
            fetch_image_inner(&format!("http://{addr}/logo.png"), 1024, None, true, false)
                .await
                .is_err(),
            "HTML error page disguised as .png must be rejected"
        );
    }

    #[tokio::test]
    async fn direct_mode_blocks_ssrf_private_loopback_metadata_and_redirect_targets() {
        for forbidden in [
            "http://localhost/a.png",
            "http://sub.localhost/a.png",
            "http://tauri.localhost/a.png",
            "http://127.0.0.1/a.png",
            "http://127.0.0.99:8080/a.png",
            "http://0.0.0.0/a.png",
            "http://10.0.0.1/a.png",
            "http://172.16.0.1/a.png",
            "http://172.31.255.254/a.png",
            "http://192.168.1.1/a.png",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/a.png",
            "http://[::1]/a.png",
            "http://[fe80::1]/a.png",
            "http://[fc00::1]/a.png",
            "http://[::ffff:127.0.0.1]/a.png",
            "file:///etc/passwd",
            "ftp://example.com/a.png",
            "https://user:pass@example.com/a.png",
        ] {
            let res = fetch_image(forbidden, 1024, None).await;
            assert!(res.is_err(), "direct fetch must block {forbidden}: {res:?}");
        }

        // Hop-by-hop redirect check: public-allowed initial mock redirecting to 169.254.169.254 / 127.0.0.1
        for redirect_target in [
            "http://169.254.169.254/latest/meta-data",
            "http://127.0.0.1:9999/internal.png",
            "http://localhost/internal.png",
            "http://tauri.localhost/app.js",
        ] {
            let redirect_resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: {redirect_target}\r\nContent-Length: 0\r\n\r\n"
            )
            .into_bytes();
            let (addr, _, _) = spawn_http_mock(vec![redirect_resp]).await;
            let start_url = format!("http://{addr}/start.png");
            // Even if initial hop is reached via a proxy, tauri.localhost is blocked;
            // and when enforce_ssrf is active, validate_url rejects private redirect targets.
            assert!(
                validate_url(&reqwest::Url::parse(redirect_target).unwrap(), true).is_err(),
                "redirect target {redirect_target} must fail SSRF check"
            );
            if redirect_target.contains("tauri.localhost") {
                assert!(
                    fetch_image_inner(&start_url, 1024, None, true, false)
                        .await
                        .is_err()
                );
            }
        }
    }

    #[tokio::test]
    async fn routes_remote_images_through_account_socks5_proxy_with_auth() {
        let origin_resp = [
            b"HTTP/1.1 200 OK\r\nContent-Type: image/webp; charset=binary\r\nContent-Length: 12\r\n\r\nRIFF\x04\x00\x00\x00WEBP"
                .as_slice(),
        ]
        .concat();
        let (origin_addr, origin_hits, _) = spawn_http_mock(vec![origin_resp]).await;

        // Minimal SOCKS5 server with RFC 1929 username/password authentication
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_addr = socks_listener.local_addr().unwrap();
        let socks_hits = Arc::new(AtomicUsize::new(0));
        let socks_hits_task = socks_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut client, _)) = socks_listener.accept().await {
                socks_hits_task.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut greet = [0u8; 4];
                    let n = client.read(&mut greet).await.unwrap();
                    assert!(n >= 3 && greet[0] == 0x05);
                    client.write_all(&[0x05, 0x02]).await.unwrap(); // select user/pass

                    let mut auth_ver = [0u8; 2];
                    client.read_exact(&mut auth_ver).await.unwrap();
                    assert_eq!(auth_ver[0], 0x01);
                    let ulen = auth_ver[1] as usize;
                    let mut user = vec![0u8; ulen];
                    client.read_exact(&mut user).await.unwrap();
                    let mut plen_b = [0u8; 1];
                    client.read_exact(&mut plen_b).await.unwrap();
                    let mut pass = vec![0u8; plen_b[0] as usize];
                    client.read_exact(&mut pass).await.unwrap();
                    if user != b"alice" || pass != b"secret" {
                        let _ = client.write_all(&[0x01, 0x01]).await;
                        return;
                    }
                    client.write_all(&[0x01, 0x00]).await.unwrap();

                    let mut req_head = [0u8; 4];
                    client.read_exact(&mut req_head).await.unwrap();
                    assert_eq!(&req_head[..2], &[0x05, 0x01]);
                    match req_head[3] {
                        0x03 => {
                            let mut dlen = [0u8; 1];
                            client.read_exact(&mut dlen).await.unwrap();
                            let mut domain = vec![0u8; dlen[0] as usize + 2];
                            client.read_exact(&mut domain).await.unwrap();
                        }
                        0x01 => {
                            let mut v4 = [0u8; 6];
                            client.read_exact(&mut v4).await.unwrap();
                        }
                        _ => return,
                    }
                    let mut upstream = TcpStream::connect(origin_addr).await.unwrap();
                    client
                        .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                        .await
                        .unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
            }
        });

        let cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: socks_addr.port(),
            username: "alice".into(),
            has_password: true,
        };

        // Wrong password fails cleanly with proxy auth error
        let bad = fetch_image(
            "http://cdn.example.invalid/banner",
            1024,
            Some((&cfg, Some("wrong"))),
        )
        .await;
        assert!(bad.is_err());

        assert_eq!(
            normalize_remote_url_input("//cdn.example.invalid/banner").as_deref(),
            Some("https://cdn.example.invalid/banner")
        );

        // Correct proxy credentials tunnel to origin and sniff WebP
        let ok = fetch_image(
            "http://cdn.example.invalid/banner",
            1024,
            Some((&cfg, Some("secret"))),
        )
        .await
        .unwrap();
        assert_eq!(ok.mime, "image/webp");
        assert_eq!(socks_hits.load(Ordering::SeqCst), 2);
        assert_eq!(origin_hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn sniffs_all_supported_formats_and_strips_content_type_params() {
        let avif = b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00avifmif1";
        assert_eq!(sniff_magic_mime(avif), Some("image/avif"));
        assert_eq!(image_ext_for_mime_or_url(None, None, avif), "avif");

        let ico = b"\x00\x00\x01\x00\x01\x00\x10\x10";
        assert_eq!(sniff_magic_mime(ico), Some("image/x-icon"));
        assert_eq!(image_ext_for_mime_or_url(None, None, ico), "ico");

        let bmp = b"BM\x36\x00\x00\x00\x00\x00\x00\x00\x36\x00\x00\x00";
        assert_eq!(sniff_magic_mime(bmp), Some("image/bmp"));
        assert_eq!(image_ext_for_mime_or_url(None, None, bmp), "bmp");

        let svg = b"<?xml version=\"1.0\"?><!-- comment --><svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        assert_eq!(sniff_magic_mime(svg), Some("image/svg+xml"));
        assert_eq!(image_ext_for_mime_or_url(None, None, svg), "svg");

        assert_eq!(
            detect_image_mime(
                Some("image/jpeg; charset=utf-8"),
                Some("https://mmbiz.qpic.cn/mmbiz/abc/0"),
                b"rawbytes",
                true
            )
            .as_deref(),
            Some("image/jpeg")
        );
        assert_eq!(
            detect_image_mime(
                Some("application/octet-stream"),
                Some("https://mmbiz.qpic.cn/mmbiz/abc/640?wx_fmt=webp&tp=webp"),
                b"rawbytes",
                true
            )
            .as_deref(),
            Some("image/webp")
        );
    }

    #[tokio::test]
    async fn proxied_mode_still_blocks_ssrf_loopback_private_and_redirect_targets() {
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_addr = socks_listener.local_addr().unwrap();
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = proxy_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = socks_listener.accept().await {
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 64];
                let _ = client.read(&mut buf).await;
            }
        });

        let cfg = ProxyConfig {
            enabled: true,
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: socks_addr.port(),
            username: String::new(),
            has_password: false,
        };

        for forbidden in [
            "http://127.0.0.1:8080/admin.png",
            "http://localhost:3000/secret.png",
            "http://10.158.16.82/intranet.png",
            "http://192.168.1.1/router.png",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]:8080/loop.png",
        ] {
            let res = fetch_image(forbidden, 1024, Some((&cfg, None))).await;
            assert!(
                res.is_err(),
                "proxied fetch must still block SSRF URL {forbidden}: {res:?}"
            );
        }
        assert_eq!(
            proxy_hits.load(Ordering::SeqCst),
            0,
            "SSRF URLs must be rejected before dialing local proxy"
        );
    }
}
