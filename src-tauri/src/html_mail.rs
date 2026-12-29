//! 邮件 HTML 净化、内联资源（CID / Content-Location / Data URL）解析与写信清洗：
//! - `sanitize_reader_html`：阅读器 HTML 安全白名单净化（保留 `<style>` 与排版，剥离脚本/事件/危险协议与危险 CSS，规范化 `//` 外链）；
//! - `detect_has_remote_resources`：精确识别外链图片、懒加载图与 CSS 背景图；
//! - `clean` / `clean_blocking_remote` / `restore_blocked_remote_images`：写信粘贴清洗与草稿外链安全占位还原；
//! - `extract_data_images`：发信前还原草稿外链占位并将 `data:image/...` 转为 `cid:` 内嵌部件；
//! - `try_embed_inline_part` / `embed_cid_in_html` / `sniff_inline_image_mime`：统一 CID 与 `Content-Location` 内联图片解析。

use std::ops::Range;

use base64::Engine;
use dom_query::{Document, NodeRef};
use mailbeacon_parser::MimeHeaders;

/// 写信编辑器：整个元素连同内容删除
const DROP: &[&str] = &[
    "script", "style", "iframe", "frame", "frameset", "object", "embed", "applet", "form", "input",
    "button", "select", "textarea", "option", "meta", "link", "base", "title", "head", "svg",
    "math", "noscript", "template", "xml", "video", "audio", "canvas",
];

/// 写信编辑器保留的元素；其他元素去掉标签、保留内容（如 Word 的 o:p、section）
const KEEP: &[&str] = &[
    "p",
    "div",
    "span",
    "br",
    "b",
    "strong",
    "i",
    "em",
    "u",
    "s",
    "strike",
    "del",
    "ins",
    "sub",
    "sup",
    "small",
    "big",
    "font",
    "ul",
    "ol",
    "li",
    "a",
    "img",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "caption",
    "colgroup",
    "col",
    "blockquote",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "pre",
    "code",
];

/// 阅读器：整个元素连同内容删除
const READER_DROP: &[&str] = &[
    "script", "iframe", "frame", "frameset", "object", "embed", "applet", "form", "input",
    "button", "select", "textarea", "option", "meta", "link", "base", "title", "svg", "math",
    "noscript", "template", "xml", "video", "audio", "canvas",
];

/// 阅读器保留的元素（其余未知标签剥壳保留内部文本/子元素）
const READER_KEEP: &[&str] = &[
    "style",
    "p",
    "div",
    "span",
    "br",
    "hr",
    "b",
    "strong",
    "i",
    "em",
    "u",
    "s",
    "strike",
    "del",
    "ins",
    "sub",
    "sup",
    "small",
    "big",
    "font",
    "center",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "a",
    "img",
    "picture",
    "source",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "caption",
    "colgroup",
    "col",
    "blockquote",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "code",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "aside",
    "nav",
    "figure",
    "figcaption",
    "details",
    "summary",
    "mark",
    "time",
    "abbr",
    "cite",
    "q",
    "kbd",
    "samp",
    "var",
    "wbr",
    "bdi",
    "bdo",
    "ruby",
    "rt",
    "rp",
    "tt",
    "address",
];

const STYLE_PROPS: &[&str] = &[
    "color",
    "background-color",
    "font-size",
    "font-family",
    "font-weight",
    "font-style",
    "text-decoration",
    "text-align",
    "text-indent",
    "vertical-align",
    "line-height",
    "white-space",
    "width",
    "height",
    "max-width",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-color",
    "border-style",
    "border-width",
    "border-collapse",
    "border-spacing",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "list-style-type",
];

/// 嵌套太深的内容直接丢弃，避免递归过深
const MAX_DEPTH: usize = 200;

/// 插入正文的单张图片上限（太大的图应作为附件发送）
pub const MAX_INLINE_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// 阅读器内嵌图片的宽松上限（匹配本地缓存单封上限 32 MB）
pub(crate) const MAX_READER_DATA_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// 草稿重编时阻断外链追踪像素所用的透明 1x1 GIF 占位符与保存原地址的属性名
pub const BLOCKED_REMOTE_PLACEHOLDER_SRC: &str =
    "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
pub const BLOCKED_REMOTE_ATTR: &str = "data-mp-remote-src";

fn attrs_for(tag: &str) -> &'static [&'static str] {
    match tag {
        "a" => &["href", "style"],
        "img" => &["src", "alt", "width", "height", "style"],
        "td" | "th" => &["colspan", "rowspan", "align", "valign", "width", "style"],
        "table" => &[
            "border",
            "cellpadding",
            "cellspacing",
            "width",
            "align",
            "style",
        ],
        "col" | "colgroup" => &["span", "width", "style"],
        "font" => &["color", "face", "size", "style"],
        "ol" => &["start", "type", "style"],
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => &["align", "style"],
        _ => &["style"],
    }
}

fn normalize_protocol_relative(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.starts_with("//") && !trimmed.starts_with("///") && trimmed.len() > 2 {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn compact_scheme_probe(url: &str) -> String {
    url.chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase()
}

fn parse_remote_http_url(raw: &str) -> Option<reqwest::Url> {
    let normalized = normalize_protocol_relative(raw);
    if normalized.is_empty() || normalized.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = normalized.to_ascii_lowercase();
    let scheme_len = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else {
        return None;
    };
    let after_scheme = &normalized[scheme_len..];
    let auth_end = after_scheme
        .find(['/', '?', '#', '\\'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..auth_end];
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty()
        || host_port.contains('{')
        || host_port.contains('}')
        || host_port.contains(' ')
    {
        return None;
    }
    let encoded = if normalized.contains(' ') {
        normalized.replace(' ', "%20")
    } else {
        normalized
    };
    let parsed = reqwest::Url::parse(&encoded).ok()?;
    let host = parsed.host_str()?;
    let host_lower = host.to_ascii_lowercase();
    if host_lower.is_empty()
        || host_lower.contains('{')
        || host_lower.contains('}')
        || host_lower.contains("%7b")
        || host_lower.contains("%7d")
    {
        return None;
    }
    Some(parsed)
}

fn safe_remote_http_url(url: &str) -> Option<String> {
    let normalized = normalize_protocol_relative(url);
    parse_remote_http_url(&normalized)?;
    Some(normalized)
}

fn safe_href(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    let probe = compact_scheme_probe(trimmed);
    ["http://", "https://", "mailto:", "tel:"]
        .iter()
        .any(|scheme| probe.starts_with(scheme))
}

fn safe_reader_href(url: &str) -> Option<String> {
    let normalized = normalize_protocol_relative(url);
    if normalized.is_empty() || normalized.chars().any(|c| c.is_control()) {
        return None;
    }
    if normalized.starts_with('#') {
        return Some(normalized);
    }
    let probe = compact_scheme_probe(&normalized);
    if ["http://", "https://", "mailto:", "tel:"]
        .iter()
        .any(|scheme| probe.starts_with(scheme))
    {
        return Some(normalized);
    }
    None
}

fn safe_src(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("cid:") {
        return true;
    }
    if lower.starts_with("data:") {
        return decode_data_url(trimmed).is_some();
    }
    false
}

fn safe_reader_resource_url(url: &str, allow_svg_data: bool) -> Option<String> {
    let normalized = normalize_protocol_relative(url);
    if normalized.is_empty() || normalized.chars().any(|c| c.is_control()) {
        return None;
    }
    let probe = compact_scheme_probe(&normalized);
    if probe.starts_with("javascript:")
        || probe.starts_with("vbscript:")
        || probe.starts_with("file:")
        || probe.starts_with("data:text/")
        || probe.starts_with("data:application/")
    {
        return None;
    }
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        parse_remote_http_url(&normalized)?;
        return Some(normalized);
    }
    if lower.starts_with("cid:") {
        return Some(normalized);
    }
    if lower.starts_with("data:") {
        if decode_data_url_bounded(&normalized, allow_svg_data, MAX_READER_DATA_IMAGE_BYTES)
            .is_some()
        {
            return Some(normalized);
        }
        return None;
    }
    None
}

/// 只保留白名单里的 CSS 属性，丢掉 mso-*、url()、expression 等（写信编辑器用）。
fn clean_style(style: &str) -> String {
    style
        .split(';')
        .filter_map(|decl| {
            let (prop, value) = decl.split_once(':')?;
            let prop = prop.trim().to_ascii_lowercase();
            let value = value.trim();
            let lower = value.to_ascii_lowercase();
            let unsafe_value = [
                "url(",
                "expression",
                "javascript",
                "vbscript",
                "@import",
                "\\",
                "<",
                ">",
            ]
            .iter()
            .any(|bad| lower.contains(bad));
            (STYLE_PROPS.contains(&prop.as_str()) && !value.is_empty() && !unsafe_value)
                .then(|| format!("{prop}:{value}"))
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn clean_attrs(node: &NodeRef, tag: &str, block_remote: bool) {
    let allowed = attrs_for(tag);
    for attr in node.attrs() {
        let name = attr.name.local.to_string().to_ascii_lowercase();
        let value = attr.value.to_string();
        if block_remote && tag == "img" && name == BLOCKED_REMOTE_ATTR {
            if let Some(remote) = safe_remote_http_url(&value) {
                node.set_attr(BLOCKED_REMOTE_ATTR, &remote);
            } else {
                node.remove_attr(&attr.name.local);
            }
            continue;
        }
        let normalized_val = if tag == "img" && name == "src" && !block_remote {
            normalize_protocol_relative(&value)
        } else {
            value.clone()
        };
        let keep = allowed.contains(&name.as_str())
            && match name.as_str() {
                "href" => safe_href(&normalized_val),
                "src" => safe_src(&normalized_val),
                _ => true,
            };
        if !keep {
            node.remove_attr(&attr.name.local);
        } else if name == "style" {
            let style = clean_style(&value);
            if style.is_empty() {
                node.remove_attr("style");
            } else {
                node.set_attr("style", &style);
            }
        } else if normalized_val != value {
            node.set_attr(&name, &normalized_val);
        }
    }
}

fn walk(node: &NodeRef, depth: usize, block_remote: bool) {
    for child in node.children() {
        if child.is_comment() || child.is_doctype() {
            child.remove_from_parent();
            continue;
        }
        if !child.is_element() {
            continue;
        }
        if depth >= MAX_DEPTH {
            child.remove_from_parent();
            continue;
        }
        let tag = child
            .node_name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        if DROP.contains(&tag.as_str()) {
            child.remove_from_parent();
            continue;
        }
        // 远程图片会在打开草稿时向外发请求（追踪像素）：存入 data-mp-remote-src 并替换为本地透明占位图，
        // 发信或重存 MIME 时再由 restore_blocked_remote_images 自动还原真实外链地址。
        if block_remote && tag == "img" {
            let existing_remote = child
                .attr(BLOCKED_REMOTE_ATTR)
                .and_then(|v| safe_remote_http_url(&v));
            let remote_from_src = child.attr("src").and_then(|v| safe_remote_http_url(&v));
            if let Some(remote_url) = remote_from_src.or(existing_remote) {
                child.set_attr(BLOCKED_REMOTE_ATTR, &remote_url);
                child.set_attr("src", BLOCKED_REMOTE_PLACEHOLDER_SRC);
            }
        }
        walk(&child, depth + 1, block_remote);
        if KEEP.contains(&tag.as_str()) {
            clean_attrs(&child, &tag, block_remote);
        } else {
            // 去掉标签、保留内容（dom_query 的 unwrap_node 去掉的是父元素，不能用）
            for grandchild in child.children() {
                child.insert_before(&grandchild);
            }
            child.remove_from_parent();
        }
    }
}

fn clean_with(html: &str, block_remote: bool) -> String {
    // 片段文档的内容挂在一个 <html> 元素下面
    let doc = Document::fragment(html);
    let root = doc.html_root();
    walk(&root, 0, block_remote);
    root.inner_html().to_string()
}

/// 清理粘贴进编辑器的 HTML 片段。
pub fn clean(html: &str) -> String {
    clean_with(html, false)
}

/// 清理并保护草稿中的远程图片：不发起外链请求，同时保留 `data-mp-remote-src` 以便发信时无损还原。
pub fn clean_blocking_remote(html: &str) -> String {
    clean_with(html, true)
}

// ---------------------------------------------------------------------------
// 阅读器 HTML 安全净化与远程资源检测（IMG-2 & IMG-5）
// ---------------------------------------------------------------------------

#[inline]
fn next_after_css_escape(s: &str, backslash_pos: usize) -> usize {
    let next = backslash_pos + 1;
    if next >= s.len() {
        return s.len();
    }
    next + s[next..].chars().next().map_or(0, char::len_utf8)
}

fn strip_css_comments(css: &str) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut copied = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = next_after_css_escape(css, i);
            continue;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            out.push_str(&css[copied..i]);
            out.push(' ');
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            copied = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&css[copied..]);
    out
}

fn has_dangerous_css_token(text: &str) -> bool {
    // Decode CSS backslash escapes lightly by stripping `\` and whitespace/controls before keyword probe
    let normalized: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control() && *c != '\\')
        .collect::<String>()
        .to_ascii_lowercase();
    normalized.contains("expression(")
        || normalized.contains("-moz-binding")
        || normalized.contains("behavior:")
        || normalized.contains("javascript:")
        || normalized.contains("vbscript:")
        || normalized.contains("data:text/")
        || normalized.contains("</style")
        || normalized.contains("<script")
}

/// Find `url(...)` spans in comment-stripped CSS, returning `(full_span, inner_value)` pairs.
fn scan_css_urls(css: &str) -> Vec<(Range<usize>, String)> {
    let bytes = css.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    let mut outer_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = outer_quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                outer_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            outer_quote = Some(b);
            i += 1;
            continue;
        }
        if i + 4 <= bytes.len() && bytes[i..i + 4].eq_ignore_ascii_case(b"url(") {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'-'
                    || bytes[i - 1] == b'_');
            if prev_ok {
                let start = i;
                let mut j = i + 4;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let inner_quote = if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let q = bytes[j];
                    j += 1;
                    Some(q)
                } else {
                    None
                };
                let val_start = j;
                let mut val_end = j;
                let mut closed_at = None;
                if let Some(q) = inner_quote {
                    while j < bytes.len() {
                        if bytes[j] == b'\\' && j + 1 < bytes.len() {
                            j += 2;
                            continue;
                        }
                        if bytes[j] == q {
                            val_end = j;
                            j += 1;
                            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                                j += 1;
                            }
                            if j < bytes.len() && bytes[j] == b')' {
                                closed_at = Some(j + 1);
                            }
                            break;
                        }
                        j += 1;
                    }
                } else {
                    while j < bytes.len() {
                        if bytes[j] == b')' {
                            val_end = j;
                            closed_at = Some(j + 1);
                            break;
                        }
                        j += 1;
                    }
                }
                if let Some(end) = closed_at {
                    let raw_inner = css[val_start..val_end].trim().to_string();
                    found.push((start..end, raw_inner));
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    found
}

#[derive(Debug, PartialEq, Eq)]
enum MediaQueryFilter {
    Unchanged,
    Filtered(String),
    DropAll,
}

#[derive(Debug, PartialEq, Eq)]
enum MediaExprEval {
    AlwaysFalse,
    AlwaysTrue,
    Unchanged,
    Simplified(String),
}

enum MediaToken<'a> {
    Word(&'a str),
    Paren(&'a str),
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let bytes = input.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut paren_depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = next_after_css_escape(input, i);
            continue;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b',' if paren_depth == 0 => {
                parts.push(&input[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&input[start..]);
    parts
}

fn tokenize_media_top_level(input: &str) -> Option<Vec<(MediaToken<'_>, Range<usize>)>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'(' {
            let open = i;
            let mut depth = 1usize;
            let mut quote: Option<u8> = None;
            i += 1;
            while i < bytes.len() && depth > 0 {
                let b = bytes[i];
                if b == b'\\' {
                    i = next_after_css_escape(input, i);
                    continue;
                }
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                    i += 1;
                    continue;
                }
                match b {
                    b'"' | b'\'' => quote = Some(b),
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            if depth != 0 {
                return None;
            }
            let close = i - 1;
            tokens.push((MediaToken::Paren(&input[open + 1..close]), open..i));
        } else if bytes[i] == b')' {
            return None;
        } else {
            let start = i;
            let mut quote: Option<u8> = None;
            while i < bytes.len() {
                let b = bytes[i];
                if b == b'\\' {
                    i = next_after_css_escape(input, i);
                    continue;
                }
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                    i += 1;
                    continue;
                }
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                    i += 1;
                    continue;
                }
                if b.is_ascii_whitespace() || b == b'(' || b == b')' {
                    break;
                }
                i += 1;
            }
            tokens.push((MediaToken::Word(&input[start..i]), start..i));
        }
    }
    Some(tokens)
}

fn is_single_balanced_parens(s: &str) -> bool {
    let trimmed = s.trim();
    if !trimmed.starts_with('(') || !trimmed.ends_with(')') {
        return false;
    }
    matches!(
        tokenize_media_top_level(trimmed),
        Some(tokens) if tokens.len() == 1 && matches!(tokens[0].0, MediaToken::Paren(_))
    )
}

fn is_dark_color_scheme_feature(inner: &str) -> bool {
    let trimmed = inner.trim();
    if trimmed.contains('(') || trimmed.contains(')') {
        return false;
    }
    let Some((name, value)) = trimmed.split_once(':') else {
        return false;
    };
    name.trim().eq_ignore_ascii_case("prefers-color-scheme")
        && value.trim().eq_ignore_ascii_case("dark")
}

fn eval_media_paren(inner: &str, depth: usize) -> MediaExprEval {
    if depth > 16 {
        return MediaExprEval::Unchanged;
    }
    if is_dark_color_scheme_feature(inner) {
        return MediaExprEval::AlwaysFalse;
    }
    if !inner.contains('(') {
        return MediaExprEval::Unchanged;
    }
    match eval_media_condition(inner, depth + 1) {
        MediaExprEval::AlwaysFalse => MediaExprEval::AlwaysFalse,
        MediaExprEval::AlwaysTrue => MediaExprEval::AlwaysTrue,
        MediaExprEval::Unchanged => MediaExprEval::Unchanged,
        MediaExprEval::Simplified(s) => {
            if is_single_balanced_parens(&s) {
                MediaExprEval::Simplified(s)
            } else {
                MediaExprEval::Simplified(format!("({s})"))
            }
        }
    }
}

fn eval_media_condition(raw: &str, depth: usize) -> MediaExprEval {
    if depth > 16 {
        return MediaExprEval::Unchanged;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return MediaExprEval::Unchanged;
    }
    let Some(tokens) = tokenize_media_top_level(trimmed) else {
        return MediaExprEval::Unchanged;
    };
    if tokens.is_empty() {
        return MediaExprEval::Unchanged;
    }

    if let (MediaToken::Word(first), span) = &tokens[0] {
        if first.eq_ignore_ascii_case("not") {
            let rest = trimmed[span.end..].trim();
            if rest.is_empty() {
                return MediaExprEval::Unchanged;
            }
            return match eval_media_condition(rest, depth + 1) {
                MediaExprEval::AlwaysFalse => MediaExprEval::AlwaysTrue,
                MediaExprEval::AlwaysTrue => MediaExprEval::AlwaysFalse,
                MediaExprEval::Unchanged => MediaExprEval::Unchanged,
                MediaExprEval::Simplified(s) => MediaExprEval::Simplified(format!("not {s}")),
            };
        }
    }

    let mut segments: Vec<&str> = Vec::new();
    let mut combinator: Option<bool> = None; // Some(true) = and, Some(false) = or
    let mut seg_start: Option<usize> = None;
    let mut seg_end = 0usize;

    for (tok, span) in &tokens {
        if let MediaToken::Word(w) = tok {
            let is_and = w.eq_ignore_ascii_case("and");
            let is_or = w.eq_ignore_ascii_case("or");
            if is_and || is_or {
                if let Some(prev) = combinator {
                    if prev != is_and {
                        return MediaExprEval::Unchanged;
                    }
                } else {
                    combinator = Some(is_and);
                }
                if let Some(st) = seg_start.take() {
                    segments.push(trimmed[st..seg_end].trim());
                } else {
                    return MediaExprEval::Unchanged;
                }
                continue;
            }
        }
        if seg_start.is_none() {
            seg_start = Some(span.start);
        }
        seg_end = span.end;
    }
    if let Some(st) = seg_start {
        segments.push(trimmed[st..seg_end].trim());
    } else {
        return MediaExprEval::Unchanged;
    }

    if segments.len() == 1 {
        if tokens.len() == 1 {
            if let MediaToken::Paren(inner) = tokens[0].0 {
                return eval_media_paren(inner, depth + 1);
            }
        }
        return MediaExprEval::Unchanged;
    }

    let is_and = combinator.unwrap_or(true);
    if is_and {
        let mut rebuilt: Vec<String> = Vec::with_capacity(segments.len());
        let mut simplified = false;
        let mut all_true = true;
        for seg in segments {
            match eval_media_condition(seg, depth + 1) {
                MediaExprEval::AlwaysFalse => return MediaExprEval::AlwaysFalse,
                MediaExprEval::AlwaysTrue => {
                    rebuilt.push(seg.to_string());
                }
                MediaExprEval::Unchanged => {
                    all_true = false;
                    rebuilt.push(seg.to_string());
                }
                MediaExprEval::Simplified(s) => {
                    all_true = false;
                    simplified = true;
                    rebuilt.push(s);
                }
            }
        }
        if simplified {
            MediaExprEval::Simplified(rebuilt.join(" and "))
        } else if all_true {
            MediaExprEval::AlwaysTrue
        } else {
            MediaExprEval::Unchanged
        }
    } else {
        let mut kept: Vec<String> = Vec::with_capacity(segments.len());
        let mut changed = false;
        let mut any_true = false;
        for seg in segments {
            match eval_media_condition(seg, depth + 1) {
                MediaExprEval::AlwaysFalse => {
                    changed = true;
                }
                MediaExprEval::AlwaysTrue => {
                    any_true = true;
                    kept.push(seg.to_string());
                }
                MediaExprEval::Unchanged => {
                    kept.push(seg.to_string());
                }
                MediaExprEval::Simplified(s) => {
                    changed = true;
                    kept.push(s);
                }
            }
        }
        if kept.is_empty() {
            MediaExprEval::AlwaysFalse
        } else if changed {
            MediaExprEval::Simplified(kept.join(" or "))
        } else if any_true {
            MediaExprEval::AlwaysTrue
        } else {
            MediaExprEval::Unchanged
        }
    }
}

/// Filter a CSS media query list (from `@media` or a `media="..."` attribute) to neutralize
/// `prefers-color-scheme: dark` branches on the reader's forced-light paper canvas while
/// preserving `prefers-color-scheme: light`, responsive, print, and other non-dark queries.
fn filter_dark_media_query_list(raw: &str) -> MediaQueryFilter {
    let stripped = strip_css_comments(raw);
    if !stripped
        .to_ascii_lowercase()
        .contains("prefers-color-scheme")
    {
        return MediaQueryFilter::Unchanged;
    }
    let branches = split_top_level_commas(&stripped);
    let mut kept: Vec<String> = Vec::with_capacity(branches.len());
    let mut changed = false;
    for branch in branches {
        let trimmed = branch.trim();
        if trimmed.is_empty() {
            continue;
        }
        match eval_media_condition(trimmed, 0) {
            MediaExprEval::AlwaysFalse => {
                changed = true;
            }
            MediaExprEval::AlwaysTrue | MediaExprEval::Unchanged => {
                kept.push(trimmed.to_string());
            }
            MediaExprEval::Simplified(s) => {
                changed = true;
                kept.push(s);
            }
        }
    }
    if !changed {
        MediaQueryFilter::Unchanged
    } else if kept.is_empty() {
        MediaQueryFilter::DropAll
    } else {
        MediaQueryFilter::Filtered(kept.join(", "))
    }
}

fn is_css_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80
}

fn find_matching_brace_end(css: &str, open_brace: usize) -> usize {
    let bytes = css.as_bytes();
    let mut i = open_brace;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = next_after_css_escape(css, i);
            continue;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

fn strip_dark_color_scheme_media_blocks(css: &str) -> String {
    if !css.to_ascii_lowercase().contains("prefers-color-scheme") {
        return css.to_string();
    }
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut copied = 0usize;
    let mut i = 0usize;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = next_after_css_escape(css, i);
            continue;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'@'
            && i + 6 <= bytes.len()
            && bytes[i..i + 6].eq_ignore_ascii_case(b"@media")
            && (i + 6 == bytes.len() || !is_css_ident_char(bytes[i + 6]))
        {
            let prelude_start = i + 6;
            let mut j = prelude_start;
            let mut p_depth = 0usize;
            let mut p_quote: Option<u8> = None;
            let mut open_brace = None;
            while j < bytes.len() {
                let pb = bytes[j];
                if pb == b'\\' {
                    j = next_after_css_escape(css, j);
                    continue;
                }
                if let Some(q) = p_quote {
                    if pb == q {
                        p_quote = None;
                    }
                    j += 1;
                    continue;
                }
                match pb {
                    b'"' | b'\'' => p_quote = Some(pb),
                    b'(' => p_depth += 1,
                    b')' => p_depth = p_depth.saturating_sub(1),
                    b'{' if p_depth == 0 => {
                        open_brace = Some(j);
                        break;
                    }
                    b';' | b'}' if p_depth == 0 => break,
                    _ => {}
                }
                j += 1;
            }
            if let Some(brace_pos) = open_brace {
                let prelude = &css[prelude_start..brace_pos];
                match filter_dark_media_query_list(prelude) {
                    MediaQueryFilter::DropAll => {
                        out.push_str(&css[copied..i]);
                        let block_end = find_matching_brace_end(css, brace_pos);
                        copied = block_end;
                        i = block_end;
                        continue;
                    }
                    MediaQueryFilter::Filtered(kept) => {
                        out.push_str(&css[copied..i]);
                        out.push_str("@media ");
                        out.push_str(&kept);
                        out.push_str(" {");
                        copied = brace_pos + 1;
                        i = brace_pos + 1;
                        continue;
                    }
                    MediaQueryFilter::Unchanged => {
                        i = brace_pos + 1;
                        continue;
                    }
                }
            } else {
                // Advance past the entire scanned prelude (and terminating `;`/`}` if present)
                // so malformed/unclosed `@media` sequences remain strictly O(N).
                i = if j < bytes.len() { j + 1 } else { j };
                continue;
            }
        }
        i += 1;
    }

    out.push_str(&css[copied..]);
    out
}

fn normalize_safe_media_attr(raw: &str) -> Option<String> {
    if raw
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return None;
    }
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

fn rewrite_css_urls_and_at_rules(css: &str, strip_dark_media: bool) -> String {
    let no_comments = strip_css_comments(css);
    // Strip @import and @charset statements
    let mut cleaned = String::with_capacity(no_comments.len());
    let bytes = no_comments.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            let end = next_after_css_escape(&no_comments, i);
            cleaned.push_str(&no_comments[i..end]);
            i = end;
            continue;
        }
        if let Some(q) = quote {
            let ch = no_comments[i..].chars().next().unwrap();
            cleaned.push(ch);
            if b == q {
                quote = None;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            cleaned.push(b as char);
            i += 1;
            continue;
        }
        if b == b'@' {
            let is_import =
                i + 7 <= bytes.len() && bytes[i..i + 7].eq_ignore_ascii_case(b"@import");
            let is_charset =
                i + 8 <= bytes.len() && bytes[i..i + 8].eq_ignore_ascii_case(b"@charset");
            if is_import || is_charset {
                let mut depth = 0usize;
                while i < bytes.len() {
                    match bytes[i] {
                        b'{' => depth += 1,
                        b'}' if depth > 0 => {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        b';' if depth == 0 => {
                            i += 1;
                            break;
                        }
                        _ => {}
                    }
                    i += 1;
                }
                continue;
            }
        }
        let ch = no_comments[i..].chars().next().unwrap();
        cleaned.push(ch);
        i += ch.len_utf8();
    }

    let cleaned = if strip_dark_media {
        strip_dark_color_scheme_media_blocks(&cleaned)
    } else {
        cleaned
    };

    let urls = scan_css_urls(&cleaned);
    let mut out = String::with_capacity(cleaned.len());
    let mut copied = 0;
    for (span, inner) in urls {
        out.push_str(&cleaned[copied..span.start]);
        if is_known_open_tracker_url(&inner) {
            out.push_str("none");
        } else if let Some(safe) = safe_reader_resource_url(&inner, false) {
            let escaped = safe.replace('"', "%22").replace(')', "%29");
            out.push_str(&format!("url(\"{escaped}\")"));
        } else {
            out.push_str("none");
        }
        copied = span.end;
    }
    out.push_str(&cleaned[copied..]);
    out
}

fn sanitize_css_declarations(style: &str) -> String {
    let rewritten = rewrite_css_urls_and_at_rules(style, false);
    rewritten
        .split(';')
        .filter_map(|decl| {
            let (prop, value) = decl.split_once(':')?;
            let prop = prop.trim();
            let value = value.trim();
            if prop.is_empty() || value.is_empty() {
                return None;
            }
            let prop_lower = prop.to_ascii_lowercase();
            if prop_lower == "behavior"
                || prop_lower == "-moz-binding"
                || prop_lower == "color-scheme"
                || prop_lower == "supported-color-schemes"
                || has_dangerous_css_token(decl)
            {
                return None;
            }
            Some(format!("{prop}: {value}"))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn sanitize_css_stylesheet(css: &str) -> String {
    let rewritten = rewrite_css_urls_and_at_rules(css, true);
    // Filter out individual declarations inside `{ ... }` blocks if they contain expression()/behavior/etc.
    let mut out = String::with_capacity(rewritten.len());
    let mut pos = 0;
    while let Some(open_rel) = rewritten[pos..].find('{') {
        let open = pos + open_rel;
        out.push_str(&rewritten[pos..=open]);
        pos = open + 1;
        // Find matching non-nested `}` or next `{` (for @media outer blocks)
        let next_open = rewritten[pos..].find('{').map(|o| pos + o);
        let next_close = rewritten[pos..].find('}').map(|c| pos + c);
        match (next_open, next_close) {
            (Some(no), Some(nc)) if no < nc => {
                // @media / @supports outer block: keep selector header up to `{`
                out.push_str(&rewritten[pos..no]);
                pos = no;
            }
            (_, Some(nc)) => {
                let block = &rewritten[pos..nc];
                let safe_block = sanitize_css_declarations(block);
                out.push_str(&safe_block);
                out.push('}');
                pos = nc + 1;
            }
            (_, None) => {
                let safe_tail = sanitize_css_declarations(&rewritten[pos..]);
                out.push_str(&safe_tail);
                pos = rewritten.len();
                break;
            }
        }
    }
    if pos < rewritten.len() {
        let tail = &rewritten[pos..];
        if !has_dangerous_css_token(tail) {
            out.push_str(tail);
        }
    }
    out.trim().to_string()
}

fn sanitize_srcset_value(raw: &str) -> String {
    raw.split(',')
        .filter_map(|candidate| {
            let trimmed = candidate.trim();
            if trimmed.is_empty() {
                return None;
            }
            let mut parts = trimmed.split_whitespace();
            let url = parts.next()?;
            let safe = safe_reader_resource_url(url, true)?;
            let descriptor: Vec<&str> = parts.collect();
            if descriptor.is_empty() {
                Some(safe)
            } else {
                Some(format!("{safe} {}", descriptor.join(" ")))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

const READER_SAFE_GLOBAL_ATTRS: &[&str] = &[
    "class",
    "id",
    "style",
    "title",
    "alt",
    "dir",
    "lang",
    "align",
    "valign",
    "width",
    "height",
    "bgcolor",
    "color",
    "face",
    "size",
    "border",
    "cellpadding",
    "cellspacing",
    "colspan",
    "rowspan",
    "span",
    "start",
    "type",
    "open",
    "nowrap",
    "role",
    "aria-label",
    "aria-hidden",
    "hidden",
    "translate",
    "sizes",
    "media",
];

fn clean_reader_attrs(node: &NodeRef, tag: &str, has_remote: &mut bool) {
    for attr in node.attrs() {
        let raw_name = attr.name.local.to_string();
        let name = raw_name.to_ascii_lowercase();
        let value = attr.value.to_string();

        if name.starts_with("on")
            || matches!(
                name.as_str(),
                "srcdoc" | "formaction" | "xlink:href" | "http-equiv"
            )
        {
            node.remove_attr(&raw_name);
            continue;
        }

        match name.as_str() {
            "href" if tag == "a" => {
                if let Some(safe) = safe_reader_href(&value) {
                    if safe != value {
                        node.set_attr("href", &safe);
                    }
                } else {
                    node.remove_attr(&raw_name);
                }
            }
            "src" if tag == "img" => {
                if let Some(safe) = safe_reader_resource_url(&value, true) {
                    if is_remote_http_candidate(&safe) {
                        *has_remote = true;
                    }
                    if safe != value {
                        node.set_attr("src", &safe);
                    }
                } else {
                    node.remove_attr(&raw_name);
                }
            }
            "data-src" | "data-original" if tag == "img" => {
                if let Some(safe) = safe_remote_http_url(&value) {
                    *has_remote = true;
                    if safe != value {
                        node.set_attr(&name, &safe);
                    }
                } else {
                    node.remove_attr(&raw_name);
                }
            }
            "srcset" if matches!(tag, "img" | "source") => {
                let sanitized = sanitize_srcset_value(&value);
                if sanitized.is_empty() {
                    node.remove_attr(&raw_name);
                } else {
                    if sanitized.split(',').any(|part| {
                        part.split_whitespace()
                            .next()
                            .is_some_and(is_remote_http_candidate)
                    }) {
                        *has_remote = true;
                    }
                    if sanitized != value {
                        node.set_attr("srcset", &sanitized);
                    }
                }
            }
            "background"
                if matches!(
                    tag,
                    "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "div"
                ) =>
            {
                if let Some(safe) = safe_reader_resource_url(&value, false) {
                    if is_remote_http_candidate(&safe) {
                        *has_remote = true;
                    }
                    if safe != value {
                        node.set_attr("background", &safe);
                    }
                } else {
                    node.remove_attr(&raw_name);
                }
            }
            "style" => {
                let cleaned = sanitize_css_declarations(&value);
                if cleaned.is_empty() {
                    node.remove_attr(&raw_name);
                } else {
                    if !*has_remote && css_contains_remote_url(&cleaned) {
                        *has_remote = true;
                    }
                    node.set_attr("style", &cleaned);
                }
            }
            "id" | "class" => {
                if value.chars().any(|c| c.is_control()) {
                    node.remove_attr(&raw_name);
                }
            }
            _ if READER_SAFE_GLOBAL_ATTRS.contains(&name.as_str()) => {
                if value.chars().any(|c| c.is_control()) {
                    node.remove_attr(&raw_name);
                }
            }
            _ => {
                node.remove_attr(&raw_name);
            }
        }
    }
}

fn translation_disabled(node: &NodeRef) -> bool {
    node.attr("translate")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("no"))
}

fn walk_reader<'a>(
    node: &NodeRef<'a>,
    depth: usize,
    has_remote: &mut bool,
    pixels_to_remove: &mut Vec<NodeRef<'a>>,
) {
    for child in node.children() {
        if child.is_comment() || child.is_doctype() {
            child.remove_from_parent();
            continue;
        }
        if !child.is_element() {
            continue;
        }
        if depth >= MAX_DEPTH {
            child.remove_from_parent();
            continue;
        }
        let tag = child
            .node_name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        if READER_DROP.contains(&tag.as_str()) {
            child.remove_from_parent();
            continue;
        }
        if tag == "style" {
            let normalized_media = match child.attr("media") {
                Some(raw) => match filter_dark_media_query_list(&raw) {
                    MediaQueryFilter::DropAll => {
                        child.remove_from_parent();
                        continue;
                    }
                    MediaQueryFilter::Filtered(kept) => normalize_safe_media_attr(&kept),
                    MediaQueryFilter::Unchanged => normalize_safe_media_attr(&raw),
                },
                None => None,
            };
            let css = sanitize_css_stylesheet(&child.text());
            if css.is_empty() {
                child.remove_from_parent();
            } else {
                if !*has_remote && css_contains_remote_url(&css) {
                    *has_remote = true;
                }
                for sub in child.children() {
                    sub.remove_from_parent();
                }
                child.set_text(css);
                for attr in child.attrs() {
                    let n = attr.name.local.to_string();
                    if !n.eq_ignore_ascii_case("media") {
                        child.remove_attr(&n);
                    }
                }
                if let Some(safe_media) = normalized_media {
                    child.set_attr("media", &safe_media);
                } else {
                    child.remove_attr("media");
                }
            }
            continue;
        }
        if tag == "source" {
            if let Some(raw_media) = child.attr("media") {
                let normalized = match filter_dark_media_query_list(&raw_media) {
                    MediaQueryFilter::DropAll => {
                        child.remove_from_parent();
                        continue;
                    }
                    MediaQueryFilter::Filtered(kept) => normalize_safe_media_attr(&kept),
                    MediaQueryFilter::Unchanged => normalize_safe_media_attr(&raw_media),
                };
                if let Some(safe_media) = normalized {
                    child.set_attr("media", &safe_media);
                } else {
                    child.remove_attr("media");
                }
            }
        }
        if tag == "img" && is_remote_tracking_pixel(&child) {
            pixels_to_remove.push(child);
            continue;
        }
        walk_reader(&child, depth + 1, has_remote, pixels_to_remove);
        if READER_KEEP.contains(&tag.as_str()) {
            clean_reader_attrs(&child, &tag, has_remote);
        } else if child.has_attr("hidden") || translation_disabled(&child) {
            // Unwrapping would turn hidden text into visible reader content
            // or lose an explicit opt-out on a custom mail element.
            child.rename("span");
            clean_reader_attrs(&child, "span", has_remote);
        } else {
            for grandchild in child.children() {
                child.insert_before(&grandchild);
            }
            child.remove_from_parent();
        }
    }
}

fn escape_html_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 单遍 DOM 解析同时完成阅读器 HTML 安全净化与外链图片/背景检测，避免在内联多 MB `data:` 前后重复解析两遍 HTML。
pub fn sanitize_and_detect_remote_reader_html(html: &str) -> (String, bool) {
    let doc = Document::from(html);
    let mut has_remote = false;
    let mut head_styles = Vec::new();
    if let Some(head) = doc.head() {
        for style_node in head.children().into_iter().filter(|n| {
            n.node_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("style"))
        }) {
            let media_attr = match style_node.attr("media") {
                Some(raw) => match filter_dark_media_query_list(&raw) {
                    MediaQueryFilter::DropAll => continue,
                    MediaQueryFilter::Filtered(kept) => normalize_safe_media_attr(&kept),
                    MediaQueryFilter::Unchanged => normalize_safe_media_attr(&raw),
                },
                None => None,
            };
            let sanitized = sanitize_css_stylesheet(&style_node.text());
            if !sanitized.is_empty() {
                if !has_remote && css_contains_remote_url(&sanitized) {
                    has_remote = true;
                }
                if let Some(media) = media_attr {
                    head_styles.push(format!(
                        "<style media=\"{}\">{sanitized}</style>",
                        escape_html_attr(&media)
                    ));
                } else {
                    head_styles.push(format!("<style>{sanitized}</style>"));
                }
            }
        }
    }

    let Some(body) = doc.body() else {
        return (head_styles.join("\n"), has_remote);
    };

    let body_bgcolor = body
        .attr("bgcolor")
        .map(|s| s.trim().to_string())
        .filter(|s| {
            !s.is_empty()
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, ';' | '"' | '<' | '>'))
        });
    let body_background = body
        .attr("background")
        .and_then(|s| safe_reader_resource_url(&s, false));
    if body_background
        .as_deref()
        .is_some_and(is_remote_http_candidate)
    {
        has_remote = true;
    }
    let body_text_color = body.attr("text").map(|s| s.trim().to_string()).filter(|s| {
        !s.is_empty()
            && !s
                .chars()
                .any(|c| c.is_control() || matches!(c, ';' | '"' | '<' | '>'))
    });
    let body_class = body
        .attr("class")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control()));
    let body_dir = body
        .attr("dir")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control()));
    let mut body_style = body
        .attr("style")
        .map(|s| sanitize_css_declarations(&s))
        .unwrap_or_default();
    if !has_remote && !body_style.is_empty() && css_contains_remote_url(&body_style) {
        has_remote = true;
    }

    if let Some(bg) = &body_bgcolor {
        if !body_style.to_ascii_lowercase().contains("background-color") {
            if !body_style.is_empty() {
                body_style.push_str("; ");
            }
            body_style.push_str(&format!("background-color: {bg}"));
        }
    }
    if let Some(fg) = &body_text_color {
        if !body_style.to_ascii_lowercase().contains("color") {
            if !body_style.is_empty() {
                body_style.push_str("; ");
            }
            body_style.push_str(&format!("color: {fg}"));
        }
    }

    let mut pixels_to_remove = Vec::new();
    walk_reader(&body, 0, &mut has_remote, &mut pixels_to_remove);
    for pixel in pixels_to_remove {
        pixel.remove_from_parent();
    }
    let inner = body.inner_html().to_string();

    // The reader renders only the body's children, not the original html/body.
    let html_node = body.parent();
    let hidden =
        body.has_attr("hidden") || html_node.as_ref().is_some_and(|n| n.has_attr("hidden"));
    let no_translation =
        translation_disabled(&body) || html_node.as_ref().is_some_and(translation_disabled);
    let needs_body_wrapper = hidden
        || no_translation
        || body_bgcolor.is_some()
        || body_background.is_some()
        || !body_style.is_empty()
        || body_class.is_some()
        || body_dir.is_some();

    let mut out = String::with_capacity(inner.len() + 128);
    for st in &head_styles {
        out.push_str(st);
    }
    if needs_body_wrapper {
        out.push_str("<div");
        if hidden {
            out.push_str(" hidden");
        }
        if no_translation {
            out.push_str(" translate=\"no\"");
        }
        if let Some(cls) = &body_class {
            out.push_str(&format!(" class=\"{}\"", escape_html_attr(cls)));
        }
        if let Some(dir) = &body_dir {
            out.push_str(&format!(" dir=\"{}\"", escape_html_attr(dir)));
        }
        if let Some(bg) = &body_bgcolor {
            out.push_str(&format!(" bgcolor=\"{}\"", escape_html_attr(bg)));
        }
        if let Some(bg_url) = &body_background {
            out.push_str(&format!(" background=\"{}\"", escape_html_attr(bg_url)));
        }
        if !body_style.is_empty() {
            out.push_str(&format!(" style=\"{}\"", escape_html_attr(&body_style)));
        }
        out.push('>');
        out.push_str(&inner);
        out.push_str("</div>");
    } else {
        out.push_str(&inner);
    }
    (out, has_remote)
}

/// 净化阅读器中展示的不可信邮件 HTML：保留 `<style>` 与丰富排版，剥离脚本、内联事件、危险协议与危险 CSS，并将协议相对外链 `//` 规范化为 `https://`。
#[cfg(test)]
pub fn sanitize_reader_html(html: &str) -> String {
    sanitize_and_detect_remote_reader_html(html).0
}

fn is_remote_http_candidate(url: &str) -> bool {
    parse_remote_http_url(url).is_some()
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelBound {
    Zero,
    One,
    Larger,
}

#[derive(Clone, Copy)]
struct ParsedDim {
    bound: PixelBound,
    px: Option<f64>,
}

fn strip_css_important(raw: &str) -> &str {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 10 && bytes[bytes.len() - 9..].eq_ignore_ascii_case(b"important") {
        let before = trimmed[..bytes.len() - 9].trim_end();
        if let Some(without_bang) = before.strip_suffix('!') {
            return without_bang.trim();
        }
    }
    trimmed
}

fn parse_html_dim(raw: &str) -> Option<ParsedDim> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || s == "auto" {
        return None;
    }
    if let Some(pct) = s.strip_suffix('%') {
        let val: f64 = pct.trim().parse().ok()?;
        if !val.is_finite() {
            return None;
        }
        return if val <= 0.0 {
            Some(ParsedDim {
                bound: PixelBound::Zero,
                px: Some(0.0),
            })
        } else {
            Some(ParsedDim {
                bound: PixelBound::Larger,
                px: None,
            })
        };
    }
    let num_part = s.strip_suffix("px").unwrap_or(&s).trim();
    let val: f64 = num_part.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    if val <= 0.0 {
        Some(ParsedDim {
            bound: PixelBound::Zero,
            px: Some(0.0),
        })
    } else if val <= 1.0 {
        Some(ParsedDim {
            bound: PixelBound::One,
            px: Some(val),
        })
    } else {
        Some(ParsedDim {
            bound: PixelBound::Larger,
            px: Some(val),
        })
    }
}

fn parse_css_dim(raw: &str) -> Option<ParsedDim> {
    let s = strip_css_important(raw).to_ascii_lowercase();
    if s.is_empty()
        || matches!(
            s.as_str(),
            "auto" | "none" | "initial" | "inherit" | "unset"
        )
    {
        return None;
    }
    for unit in [
        "px", "pt", "pc", "cm", "mm", "in", "rem", "em", "vw", "vh", "%",
    ] {
        if let Some(num) = s.strip_suffix(unit) {
            let val: f64 = num.trim().parse().ok()?;
            if !val.is_finite() {
                return None;
            }
            if val <= 0.0 {
                return Some(ParsedDim {
                    bound: PixelBound::Zero,
                    px: Some(0.0),
                });
            }
            if unit == "px" {
                return Some(ParsedDim {
                    bound: if val <= 1.0 {
                        PixelBound::One
                    } else {
                        PixelBound::Larger
                    },
                    px: Some(val),
                });
            }
            return Some(ParsedDim {
                bound: PixelBound::Larger,
                px: None,
            });
        }
    }
    let val: f64 = s.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    if val <= 0.0 {
        Some(ParsedDim {
            bound: PixelBound::Zero,
            px: Some(0.0),
        })
    } else if val <= 1.0 {
        Some(ParsedDim {
            bound: PixelBound::One,
            px: Some(val),
        })
    } else {
        Some(ParsedDim {
            bound: PixelBound::Larger,
            px: Some(val),
        })
    }
}

fn resolve_axis_dim(
    raw: Option<ParsedDim>,
    min: Option<ParsedDim>,
    max: Option<ParsedDim>,
) -> Option<ParsedDim> {
    let mut eff = raw;
    if let Some(mx) = max {
        match mx.bound {
            PixelBound::Zero => eff = Some(mx),
            PixelBound::One => {
                if !matches!(eff.map(|d| d.bound), Some(PixelBound::Zero)) {
                    eff = Some(mx);
                }
            }
            PixelBound::Larger => {
                if let (Some(cur), Some(mx_px)) = (eff, mx.px) {
                    if let Some(cur_px) = cur.px {
                        if mx_px < cur_px {
                            eff = Some(ParsedDim {
                                bound: cur.bound,
                                px: Some(mx_px),
                            });
                        }
                    }
                }
            }
        }
    }
    if let Some(mn) = min {
        if mn.bound == PixelBound::Larger {
            eff = Some(match (eff, mn.px) {
                (Some(cur), Some(mn_px)) => match cur.px {
                    Some(cur_px) if cur_px >= mn_px => ParsedDim {
                        bound: PixelBound::Larger,
                        px: Some(cur_px),
                    },
                    _ => mn,
                },
                _ => mn,
            });
        }
    }
    eff
}

fn parse_css_opacity(v: &str) -> Option<f64> {
    let val: f64 = if let Some(pct) = v.strip_suffix('%') {
        pct.trim().parse().ok()?
    } else {
        v.parse().ok()?
    };
    val.is_finite().then_some(val)
}

fn parse_css_px_length(raw: &str) -> Option<f64> {
    let v = strip_css_important(raw).to_ascii_lowercase();
    if v.is_empty() {
        return None;
    }
    let num_str = v.strip_suffix("px").unwrap_or(&v).trim();
    let val: f64 = num_str.parse().ok()?;
    val.is_finite().then_some(val)
}

fn is_css_clip_zero(raw: &str) -> bool {
    let v = strip_css_important(raw).to_ascii_lowercase();
    let Some(inner) = v.strip_prefix("rect(").and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        let num = part.strip_suffix("px").unwrap_or(part);
        num.parse::<f64>().is_ok_and(|n| n.is_finite() && n == 0.0)
    })
}

fn is_css_clip_path_hidden(raw: &str) -> bool {
    let v = strip_css_important(raw).to_ascii_lowercase();
    let Some(inner) = v.strip_prefix("inset(").and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    let inset_part = inner.split("round").next().unwrap_or(inner).trim();
    let tokens: Vec<&str> = inset_part.split_whitespace().collect();
    if tokens.is_empty() || tokens.len() > 4 {
        return false;
    }
    let pct = |tok: &str| -> Option<f64> {
        let num = tok.strip_suffix('%')?;
        let val: f64 = num.trim().parse().ok()?;
        val.is_finite().then_some(val)
    };
    match tokens.len() {
        1 => pct(tokens[0]).is_some_and(|a| a >= 50.0),
        2 => {
            pct(tokens[0]).is_some_and(|tb| tb >= 50.0)
                || pct(tokens[1]).is_some_and(|lr| lr >= 50.0)
        }
        3 => {
            let tb_hidden = match (pct(tokens[0]), pct(tokens[2])) {
                (Some(t), Some(b)) => t + b >= 100.0,
                (Some(t), None) => t >= 100.0,
                (None, Some(b)) => b >= 100.0,
                (None, None) => false,
            };
            tb_hidden || pct(tokens[1]).is_some_and(|lr| lr >= 50.0)
        }
        4 => {
            let tb_hidden = match (pct(tokens[0]), pct(tokens[2])) {
                (Some(t), Some(b)) => t + b >= 100.0,
                (Some(t), None) => t >= 100.0,
                (None, Some(b)) => b >= 100.0,
                (None, None) => false,
            };
            let lr_hidden = match (pct(tokens[1]), pct(tokens[3])) {
                (Some(r), Some(l)) => r + l >= 100.0,
                (Some(r), None) => r >= 100.0,
                (None, Some(l)) => l >= 100.0,
                (None, None) => false,
            };
            tb_hidden || lr_hidden
        }
        _ => false,
    }
}

#[derive(Default)]
struct InlineStyleState {
    raw_w: Option<ParsedDim>,
    min_w: Option<ParsedDim>,
    max_w: Option<ParsedDim>,
    raw_h: Option<ParsedDim>,
    min_h: Option<ParsedDim>,
    max_h: Option<ParsedDim>,
    display_none: bool,
    visibility_hidden: bool,
    opacity_zero: bool,
    overflow_x_clips: bool,
    overflow_y_clips: bool,
    position_abs_or_fixed: bool,
    inset_left: Option<f64>,
    inset_top: Option<f64>,
    inset_right: Option<f64>,
    inset_bottom: Option<f64>,
    margin_left: Option<f64>,
    margin_top: Option<f64>,
    text_indent: Option<f64>,
    clip_zero: bool,
    clip_path_hidden: bool,
}

impl InlineStyleState {
    fn is_css_hidden(&self) -> bool {
        self.display_none || self.visibility_hidden || self.opacity_zero
    }

    fn is_offscreen(&self) -> bool {
        let inset_offscreen = self.position_abs_or_fixed
            && [
                self.inset_left,
                self.inset_top,
                self.inset_right,
                self.inset_bottom,
            ]
            .into_iter()
            .flatten()
            .any(|v| v <= -500.0 || v >= 5000.0);
        let margin_offscreen = [self.margin_left, self.margin_top, self.text_indent]
            .into_iter()
            .flatten()
            .any(|v| v <= -500.0);
        inset_offscreen || margin_offscreen || self.clip_zero || self.clip_path_hidden
    }

    fn is_overflow_zero_collapsed(&self) -> bool {
        if !(self.overflow_x_clips || self.overflow_y_clips) {
            return false;
        }
        let eff_w = resolve_axis_dim(self.raw_w, self.min_w, self.max_w);
        let eff_h = resolve_axis_dim(self.raw_h, self.min_h, self.max_h);
        matches!(eff_w.map(|d| d.bound), Some(PixelBound::Zero))
            || matches!(eff_h.map(|d| d.bound), Some(PixelBound::Zero))
    }
}

fn parse_inline_style(style: &str) -> InlineStyleState {
    let mut state = InlineStyleState::default();
    let stripped = strip_css_comments(style);
    for decl in stripped.split(';') {
        let Some((prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let p = prop.trim().to_ascii_lowercase();
        let v = strip_css_important(raw_val).to_ascii_lowercase();
        match p.as_str() {
            "width" => {
                if let Some(d) = parse_css_dim(raw_val) {
                    state.raw_w = Some(d);
                }
            }
            "height" => {
                if let Some(d) = parse_css_dim(raw_val) {
                    state.raw_h = Some(d);
                }
            }
            "max-width" => {
                if let Some(d) = parse_css_dim(raw_val) {
                    state.max_w = Some(d);
                }
            }
            "max-height" => {
                if let Some(d) = parse_css_dim(raw_val) {
                    state.max_h = Some(d);
                }
            }
            "min-width" => {
                if let Some(d) = parse_css_dim(raw_val) {
                    state.min_w = Some(d);
                }
            }
            "min-height" => {
                if let Some(d) = parse_css_dim(raw_val) {
                    state.min_h = Some(d);
                }
            }
            "display" => {
                state.display_none = v == "none";
            }
            "visibility" => {
                state.visibility_hidden = matches!(v.as_str(), "hidden" | "collapse");
            }
            "opacity" => {
                if let Some(op) = parse_css_opacity(&v) {
                    state.opacity_zero = op <= 0.0;
                }
            }
            "overflow" => {
                let mut toks = v.split_whitespace();
                if let Some(first) = toks.next() {
                    let first_clips = matches!(first, "hidden" | "clip");
                    if let Some(second) = toks.next() {
                        state.overflow_x_clips = first_clips;
                        state.overflow_y_clips = matches!(second, "hidden" | "clip");
                    } else {
                        state.overflow_x_clips = first_clips;
                        state.overflow_y_clips = first_clips;
                    }
                }
            }
            "overflow-x" => {
                state.overflow_x_clips = matches!(v.as_str(), "hidden" | "clip");
            }
            "overflow-y" => {
                state.overflow_y_clips = matches!(v.as_str(), "hidden" | "clip");
            }
            "position" => {
                state.position_abs_or_fixed = matches!(v.as_str(), "absolute" | "fixed");
            }
            "left" => {
                state.inset_left = parse_css_px_length(raw_val);
            }
            "top" => {
                state.inset_top = parse_css_px_length(raw_val);
            }
            "right" => {
                state.inset_right = parse_css_px_length(raw_val);
            }
            "bottom" => {
                state.inset_bottom = parse_css_px_length(raw_val);
            }
            "margin-left" => {
                state.margin_left = parse_css_px_length(raw_val);
            }
            "margin-top" => {
                state.margin_top = parse_css_px_length(raw_val);
            }
            "text-indent" => {
                state.text_indent = parse_css_px_length(raw_val);
            }
            "clip" => {
                state.clip_zero = is_css_clip_zero(raw_val);
            }
            "clip-path" => {
                state.clip_path_hidden = is_css_clip_path_hidden(raw_val);
            }
            _ => {}
        }
    }
    state
}

fn is_known_open_tracker_url(raw: &str) -> bool {
    let Some(parsed) = parse_remote_http_url(raw) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    let query = parsed.query().unwrap_or("").to_ascii_lowercase();
    if host_matches(&host, "emltrk.com")
        || host_matches(&host, "eoapxl.com")
        || host_matches(&host, "awstrack.me")
        || host_matches(&host, "mmstat.com")
        || host.contains(".open.kit-mail")
    {
        return true;
    }
    if (host_matches(&host, "suredeliverses.com") || host_matches(&host, "qcloudmail.com"))
        && path.contains("/api/webhook")
    {
        return true;
    }
    // QQ / Tencent / WeCom
    if host_matches(&host, "mail.qq.com") && path == "/info/report" {
        return true;
    }
    if host_matches(&host, "mail.qq.com")
        && path == "/cgi-bin/do"
        && (query.contains("kv=") || query.contains("action="))
    {
        return true;
    }
    if host_matches(&host, "mail.qq.com")
        && path == "/cgi-bin/get_buss_card"
        && query.contains("kvstring=")
    {
        return true;
    }
    if host_matches(&host, "rl.mail.qq.com") && path == "/cgi-bin/getinvestigate" {
        return true;
    }
    if host == "work.weixin.qq.com" && path == "/wework_admin/report" {
        return true;
    }
    // Apple
    if (host == "outsideapple.apple.com" || host == "c.apple.com")
        && path.starts_with("/img/apple_email_link/spacer")
    {
        return true;
    }
    if host == "xp.apple.com" && path.starts_with("/report/") {
        return true;
    }
    // Google
    if host == "notifications.google.com"
        && (path.starts_with("/g/img/") || path.starts_with("/g/proof/img/"))
    {
        return true;
    }
    if host == "notifications.googleapis.com" && path.starts_with("/email/t/") {
        return true;
    }
    // eBay, Emarsys, SMTP2GO, Oracle Responsys
    if host == "rover.ebay.com" && path.starts_with("/roveropen/") {
        return true;
    }
    if host_matches(&host, "emarsys.net") && path.starts_with("/img/") && path.ends_with(".gif") {
        return true;
    }
    if host == "track.smtp2go.net" && path.starts_with("/open/") {
        return true;
    }
    if path == "/pub/as" && query.contains("_ei_=") && query.contains("_ri_=") {
        return true;
    }
    // Other corpus-verified open beacons
    if host_matches(&host, "cgbchina.com.cn") && path == "/s.html" {
        return true;
    }
    if host == "kcart.alipay.com" && path == "/web/bi.do" {
        return true;
    }
    if host == "t.myvisualiq.net" && path.starts_with("/impression_pixel") {
        return true;
    }
    if host == "tapestry.tapad.com" && path.starts_with("/tapestry/") {
        return true;
    }
    if host == "ping.mm.taou.com" && path.starts_with("/maimai/recall/") {
        return true;
    }
    path.contains("/wf/open")
        || path.contains("/track/open")
        || path.contains("/notifications/beacon/")
        || path.contains("/email_open_log_pic")
        || path.contains("/registeremailopened")
        || path.contains("/trace/v1/report")
}

fn is_webpower_open_beacon_url(raw: &str) -> bool {
    let Some(parsed) = parse_remote_http_url(raw) else {
        return false;
    };
    let path = parsed.path().to_ascii_lowercase();
    matches!(path.as_str(), "/x/p" | "/x/p/")
        && parsed.query().is_some_and(|q| !q.trim().is_empty())
}

fn is_html_doc_endpoint_url(raw: &str) -> bool {
    let Some(parsed) = parse_remote_http_url(raw) else {
        return false;
    };
    let path = parsed.path().to_ascii_lowercase();
    path.ends_with(".html") || path.ends_with(".htm")
}

fn has_non_empty_selector_hook(node: &NodeRef) -> bool {
    node.attr("class").is_some_and(|c| !c.trim().is_empty())
        || node.attr("id").is_some_and(|i| !i.trim().is_empty())
}

fn is_inside_link(node: &NodeRef) -> bool {
    let mut cur = node.parent();
    while let Some(parent) = cur {
        if parent.is_element() {
            let tag = parent
                .node_name()
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default();
            if tag == "a" {
                return true;
            }
            if matches!(tag.as_str(), "body" | "html") {
                break;
            }
        }
        cur = parent.parent();
    }
    false
}

fn count_img_descendants(ancestor: &NodeRef) -> usize {
    let mut count = 0usize;
    let mut stack = ancestor.children();
    while let Some(child) = stack.pop() {
        if child.is_element() {
            if child
                .node_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("img"))
            {
                count += 1;
                if count > 1 {
                    return count;
                }
            }
            stack.extend(child.children());
        }
    }
    count
}

fn has_tracking_hidden_ancestor(
    node: &NodeRef,
    has_explicit_large_dim: bool,
    is_micro_dim_3x1: bool,
    has_selector_hook: bool,
    has_alt_text: bool,
    inside_link: bool,
) -> bool {
    if has_alt_text || inside_link {
        return false;
    }
    let mut cur = node.parent();
    while let Some(ancestor) = cur {
        if ancestor.is_element() {
            let tag = ancestor
                .node_name()
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(tag.as_str(), "body" | "html") {
                break;
            }
            if let Some(style) = ancestor.attr("style") {
                let anc_style = parse_inline_style(&style);
                if anc_style.is_offscreen() && !has_explicit_large_dim {
                    return true;
                }
                if (anc_style.is_css_hidden() || anc_style.is_overflow_zero_collapsed())
                    && !has_selector_hook
                    && (!has_explicit_large_dim || is_micro_dim_3x1)
                    && !has_non_empty_selector_hook(&ancestor)
                    && ancestor.text().trim().is_empty()
                    && count_img_descendants(&ancestor) == 1
                {
                    return true;
                }
            }
        }
        cur = ancestor.parent();
    }
    false
}

/// 识别外链已读回执追踪像素（1x1 / 0x0 隐形探针、离屏定位、无选择器的隐藏外链图/隐藏单图容器或已知打开统计端点），
/// 在阅读器渲染前直接剥离，既避免请求泄露已读状态，也避免非图片回包触发「图片加载失败」。
fn is_remote_tracking_pixel(node: &NodeRef) -> bool {
    let mut remote_urls: Vec<String> = Vec::new();
    let mut src_url: Option<String> = None;
    let mut mp_remote_url: Option<String> = None;
    let mut data_src_url: Option<String> = None;
    let mut data_orig_url: Option<String> = None;
    let mut srcset_first_url: Option<String> = None;
    let mut has_data_tracking = false;
    for attr in node.attrs() {
        let name = attr.name.local.to_string().to_ascii_lowercase();
        let val = attr.value.to_string();
        if name == "data-tracking" {
            has_data_tracking = true;
        }
        match name.as_str() {
            "src" | "data-src" | "data-original" | "data-mp-remote-src" => {
                if is_remote_http_candidate(&val) {
                    match name.as_str() {
                        "src" if src_url.is_none() => src_url = Some(val.clone()),
                        "data-mp-remote-src" if mp_remote_url.is_none() => {
                            mp_remote_url = Some(val.clone())
                        }
                        "data-src" if data_src_url.is_none() => data_src_url = Some(val.clone()),
                        "data-original" if data_orig_url.is_none() => {
                            data_orig_url = Some(val.clone())
                        }
                        _ => {}
                    }
                    remote_urls.push(val);
                }
            }
            "srcset" => {
                for part in val.split(',') {
                    if let Some(u) = part.split_whitespace().next() {
                        if is_remote_http_candidate(u) {
                            let owned = u.to_string();
                            if srcset_first_url.is_none() {
                                srcset_first_url = Some(owned.clone());
                            }
                            remote_urls.push(owned);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if remote_urls.is_empty() {
        return false;
    }
    if has_data_tracking {
        return true;
    }
    if remote_urls.iter().any(|u| is_known_open_tracker_url(u)) {
        return true;
    }

    let html_w = node.attr("width").and_then(|v| parse_html_dim(&v));
    let html_h = node.attr("height").and_then(|v| parse_html_dim(&v));
    let style_state = node
        .attr("style")
        .map(|s| parse_inline_style(&s))
        .unwrap_or_default();

    let eff_w = resolve_axis_dim(
        style_state.raw_w.or(html_w),
        style_state.min_w,
        style_state.max_w,
    );
    let eff_h = resolve_axis_dim(
        style_state.raw_h.or(html_h),
        style_state.min_h,
        style_state.max_h,
    );
    let bound_w = eff_w.map(|d| d.bound);
    let bound_h = eff_h.map(|d| d.bound);

    if matches!(bound_w, Some(PixelBound::Zero | PixelBound::One))
        && matches!(bound_h, Some(PixelBound::Zero | PixelBound::One))
    {
        return true;
    }

    let has_explicit_large_dim =
        matches!(bound_w, Some(PixelBound::Larger)) || matches!(bound_h, Some(PixelBound::Larger));
    let has_selector_hook = has_non_empty_selector_hook(node);
    let has_alt_text = node.attr("alt").is_some_and(|a| !a.trim().is_empty());
    let inside_link = is_inside_link(node);

    // Off-screen positioning strips even with class/id hook (e.g. QQ Mail class="countKv")
    if style_state.is_offscreen() && !has_explicit_large_dim && !has_alt_text && !inside_link {
        return true;
    }

    let css_hidden = style_state.is_css_hidden();
    let zero_axis =
        matches!(bound_w, Some(PixelBound::Zero)) || matches!(bound_h, Some(PixelBound::Zero));
    if (css_hidden || zero_axis) && !has_explicit_large_dim && !has_selector_hook && !has_alt_text {
        return true;
    }

    // Single-axis 1px with unset other axis (preserves 1x45 / 700x1 / 20x1 spacers)
    let single_axis_one = (matches!(bound_w, Some(PixelBound::One)) && bound_h.is_none())
        || (matches!(bound_h, Some(PixelBound::One)) && bound_w.is_none());
    if single_axis_one && !has_selector_hook && !has_alt_text && !inside_link {
        return true;
    }

    // Webpower / Dmartech /x/p or /x/p/ with non-empty query and unset or <= 5px dims
    let dims_unset_or_le_5 = eff_w.is_none_or(|d| d.px.is_some_and(|v| v <= 5.0))
        && eff_h.is_none_or(|d| d.px.is_some_and(|v| v <= 5.0));
    if !has_alt_text
        && !inside_link
        && dims_unset_or_le_5
        && remote_urls.iter().any(|u| is_webpower_open_beacon_url(u))
    {
        return true;
    }

    // Non-image .html / .htm endpoint in <img>
    let primary_remote_url = src_url
        .or(mp_remote_url)
        .or(data_src_url)
        .or(data_orig_url)
        .or(srcset_first_url);
    if !has_explicit_large_dim
        && !has_selector_hook
        && !has_alt_text
        && !inside_link
        && primary_remote_url
            .as_deref()
            .is_some_and(is_html_doc_endpoint_url)
    {
        return true;
    }

    // Unhooked hidden-ancestor single-image wrapper (or off-screen ancestor)
    let is_micro_dim_3x1 = match (eff_w.and_then(|d| d.px), eff_h.and_then(|d| d.px)) {
        (Some(w), Some(h)) => w <= 3.0 && h <= 3.0 && (w <= 1.0 || h <= 1.0),
        _ => false,
    };
    if has_tracking_hidden_ancestor(
        node,
        has_explicit_large_dim,
        is_micro_dim_3x1,
        has_selector_hook,
        has_alt_text,
        inside_link,
    ) {
        return true;
    }

    false
}

fn css_contains_remote_url(css: &str) -> bool {
    let stripped = strip_css_comments(css);
    scan_css_urls(&stripped)
        .into_iter()
        .any(|(_, inner)| is_remote_http_candidate(&inner) && !is_known_open_tracker_url(&inner))
}

/// 精确检测邮件 HTML 是否包含远程图片、懒加载图或 CSS 远程背景图（排除 `<a href>` 普通超链接与隐形追踪像素）。
#[cfg(test)]
pub fn detect_has_remote_resources(html: &str) -> bool {
    let doc = Document::from(html);
    let mut stack = vec![doc.root()];
    while let Some(node) = stack.pop() {
        if node.is_element() {
            let tag = node
                .node_name()
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default();
            if READER_DROP.contains(&tag.as_str()) {
                continue;
            }
            if tag == "img" && is_remote_tracking_pixel(&node) {
                continue;
            }
            if tag == "style" {
                if node.attr("media").is_some_and(|raw| {
                    filter_dark_media_query_list(&raw) == MediaQueryFilter::DropAll
                }) {
                    continue;
                }
                let sanitized = sanitize_css_stylesheet(&node.text());
                if css_contains_remote_url(&sanitized) {
                    return true;
                }
                continue;
            }
            if tag == "source"
                && node.attr("media").is_some_and(|raw| {
                    filter_dark_media_query_list(&raw) == MediaQueryFilter::DropAll
                })
            {
                continue;
            }
            for attr in node.attrs() {
                let name = attr.name.local.to_string().to_ascii_lowercase();
                let value = attr.value.to_string();
                match name.as_str() {
                    "src" | "data-src" | "data-original" if tag == "img" => {
                        if is_remote_http_candidate(&value) {
                            return true;
                        }
                    }
                    "background"
                        if matches!(
                            tag.as_str(),
                            "body"
                                | "table"
                                | "thead"
                                | "tbody"
                                | "tfoot"
                                | "tr"
                                | "td"
                                | "th"
                                | "div"
                        ) =>
                    {
                        if is_remote_http_candidate(&value) {
                            return true;
                        }
                    }
                    "srcset" if matches!(tag.as_str(), "img" | "source") => {
                        if value.split(',').any(|part| {
                            part.split_whitespace()
                                .next()
                                .is_some_and(is_remote_http_candidate)
                        }) {
                            return true;
                        }
                    }
                    "style" => {
                        let cleaned = sanitize_css_declarations(&value);
                        if css_contains_remote_url(&cleaned) {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
        for child in node.children() {
            stack.push(child);
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 统一内联资源（CID / Content-Location / 多段 HTML / 魔数 MIME）解析（IMG-3 & IMG-4）
// ---------------------------------------------------------------------------

fn percent_decode_str(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 规范化 CID 标识：解码 `&amp;` 与 `%XX`，剥离尖括号 `<>` 与首尾空白。
pub fn normalize_cid(raw: &str) -> String {
    let unescaped = raw
        .trim()
        .trim_matches(|c: char| c.is_ascii_whitespace() || c == '<' || c == '>')
        .replace("&amp;", "&");
    let decoded = percent_decode_str(&unescaped);
    decoded
        .trim()
        .trim_matches(|c: char| c.is_ascii_whitespace() || c == '<' || c == '>')
        .to_string()
}

/// 判断 MIME 部件的 `Content-ID` 与引用的 `cid` 是否匹配（大小写不敏感、兼容 `%40` 与 `<>`）。
pub fn cid_matches(part_cid: &str, reference_cid: &str) -> bool {
    let a = normalize_cid(part_cid);
    let b = normalize_cid(reference_cid);
    !a.is_empty() && (a == b || a.eq_ignore_ascii_case(&b))
}

/// 按完整 URL token 边界在 HTML 中替换匹配的 `cid:...` 引用（不误伤前缀如 `cid:img10`）。
pub fn embed_cid_in_html(html: &str, target_cid: &str, data_url: &str) -> (String, bool) {
    let target = normalize_cid(target_cid);
    if target.is_empty() {
        return (html.to_string(), false);
    }
    let bytes = html.as_bytes();
    let mut output = String::with_capacity(html.len());
    let mut copied = 0;
    let mut at = 0;
    let mut replaced = false;

    while at + 4 <= bytes.len() {
        if !bytes[at..at + 4].eq_ignore_ascii_case(b"cid:") {
            at += 1;
            continue;
        }
        if at > 0 && bytes[at - 1].is_ascii_alphanumeric() {
            at += 1;
            continue;
        }
        let start = at;
        at += 4;
        let value_start = at;
        while at < bytes.len()
            && !bytes[at].is_ascii_whitespace()
            && !b"<>\"')\\".contains(&bytes[at])
        {
            if html[at..].starts_with("&quot;") || html[at..].starts_with("&#39;") {
                break;
            }
            at += 1;
        }
        let candidate = normalize_cid(&html[value_start..at]);
        if !candidate.is_empty() && (candidate == target || candidate.eq_ignore_ascii_case(&target))
        {
            output.push_str(&html[copied..start]);
            output.push_str(data_url);
            copied = at;
            replaced = true;
        }
    }
    output.push_str(&html[copied..]);
    (output, replaced)
}

fn normalize_content_location(raw: &str) -> String {
    let unescaped = raw
        .trim()
        .trim_matches(|c: char| c.is_ascii_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
        .replace("&amp;", "&");
    let stripped = unescaped.strip_prefix("./").unwrap_or(&unescaped);
    stripped.to_string()
}

/// 按 `Content-Location` 回退替换 HTML 中的图片属性或 CSS `url(...)` 引用。
pub fn embed_content_location_in_html(
    html: &str,
    content_location: &str,
    data_url: &str,
) -> (String, bool) {
    let target = normalize_content_location(content_location);
    if target.is_empty()
        || target == "/"
        || target.to_ascii_lowercase().starts_with("cid:")
        || target.to_ascii_lowercase().starts_with("data:")
    {
        return (html.to_string(), false);
    }

    let mut replaced = false;
    // 1. Replace matching `src` / `background` / `poster` attributes on HTML tags
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut pos = 0;
    while let Some(lt_rel) = lower[pos..].find('<') {
        let tag_start = pos + lt_rel;
        let Some(t_end) = tag_end(html, tag_start) else {
            break;
        };
        pos = t_end;
        let tag_slice = &html[tag_start..t_end];
        if tag_slice.starts_with("</") || tag_slice.starts_with("<!") || tag_slice.starts_with("<?")
        {
            continue;
        }
        for attr in scan_tag_attrs(tag_slice) {
            if matches!(attr.name.as_str(), "src" | "background" | "poster") {
                if let Some(val_span) = attr.value_span {
                    let cand = normalize_content_location(&tag_slice[val_span.clone()]);
                    if cand == target {
                        let abs_start = tag_start + val_span.start;
                        let abs_end = tag_start + val_span.end;
                        if abs_start >= copied {
                            out.push_str(&html[copied..abs_start]);
                            if attr.quote.is_some() {
                                out.push_str(data_url);
                            } else {
                                out.push('"');
                                out.push_str(data_url);
                                out.push('"');
                            }
                            copied = abs_end;
                            replaced = true;
                        }
                    }
                }
            }
        }
    }
    out.push_str(&html[copied..]);

    // 2. Also replace matching CSS `url(...)` tokens
    let css_urls = scan_css_urls(&out);
    if css_urls.is_empty() {
        return (out, replaced);
    }
    let mut final_out = String::with_capacity(out.len());
    let mut css_copied = 0;
    for (span, inner) in css_urls {
        let cand = normalize_content_location(&inner);
        if cand == target {
            final_out.push_str(&out[css_copied..span.start]);
            final_out.push_str(&format!("url(\"{data_url}\")"));
            css_copied = span.end;
            replaced = true;
        }
    }
    final_out.push_str(&out[css_copied..]);
    (final_out, replaced)
}

/// 魔数优先识别 MIME 部件的真实图片类型（修复 `application/octet-stream` 内联截图裂图；非图片返回 `None`）。
pub fn sniff_inline_image_mime(
    part: &mailbeacon_parser::MessagePart<'_>,
    allow_svg: bool,
) -> Option<String> {
    let declared = part
        .content_type()
        .map(|ct| format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("octet-stream")));
    let name = part.attachment_name().or_else(|| part.content_location());
    crate::remote_image::detect_image_mime(declared.as_deref(), name, part.contents(), allow_svg)
}

/// 合并多段 HTML 正文（如 Apple Mail `[text/html, image/png, text/html]` 交错邮件）；纯文本邮件仍返回 `None`。
pub fn extract_merged_html_body(msg: &mailbeacon_parser::Message<'_>) -> Option<String> {
    let count = msg.html_body_count();
    let has_real_html =
        (0..count).any(|i| msg.html_part(i as u32).is_some_and(|p| p.is_text_html()));
    if !has_real_html {
        return None;
    }
    if count == 1 {
        return msg.body_html(0).map(|h| h.into_owned());
    }
    let segments: Vec<String> = (0..count)
        .filter_map(|i| msg.body_html(i).map(|h| h.into_owned()))
        .filter(|s| !s.is_empty())
        .collect();
    (!segments.is_empty()).then(|| segments.join("\n"))
}

/// 尝试将邮件部件作为内联图片（优先 `Content-ID`，其次可选 `Content-Location` 占位或直连）嵌入阅读器 HTML。
/// 仅当该部件确实是有效图片且在 HTML 中被引用时返回 `true`（非图片部件始终保留在附件列表中）。
#[cfg(test)]
pub fn try_embed_inline_part(html: &mut String, part: &mailbeacon_parser::MessagePart<'_>) -> bool {
    try_embed_inline_part_with_placeholder(html, part, None)
}

pub(crate) fn try_embed_inline_part_with_placeholder(
    html: &mut String,
    part: &mailbeacon_parser::MessagePart<'_>,
    placeholder_cid: Option<&str>,
) -> bool {
    let has_cid = part.content_id().is_some_and(|s| !s.trim().is_empty());
    let has_loc = part
        .content_location()
        .is_some_and(|s| !s.trim().is_empty());
    if !has_cid && !has_loc && placeholder_cid.is_none() {
        return false;
    }
    if part.contents().len() > MAX_READER_DATA_IMAGE_BYTES {
        return false;
    }
    if placeholder_cid.is_none()
        && !has_loc
        && !html
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"cid:"))
    {
        return false;
    }
    let Some(mime) = sniff_inline_image_mime(part, true) else {
        return false;
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(part.contents());
    let data_url = format!("data:{mime};base64,{encoded}");

    let mut embedded = false;
    if let Some(cid) = part.content_id() {
        let (next, matched) = embed_cid_in_html(html, cid, &data_url);
        if matched {
            *html = next;
            embedded = true;
        }
    }
    if let Some(placeholder) = placeholder_cid {
        let (next, matched) = embed_cid_in_html(html, placeholder, &data_url);
        if matched {
            *html = next;
            embedded = true;
        }
    } else if !embedded && let Some(loc) = part.content_location() {
        let (next, matched) = embed_content_location_in_html(html, loc, &data_url);
        if matched {
            *html = next;
            embedded = true;
        }
    }
    embedded
}

// ---------------------------------------------------------------------------
// 写信本地图片编码、Data URL 提取与草稿外链占位还原（IMG-7 & BUG-12）
// ---------------------------------------------------------------------------

/// 把选中的本地图片转成编辑器能直接显示的 data URL。只接受常见位图格式（含 PNG/JPEG/GIF/WebP/BMP/ICO/AVIF）。
pub fn image_data_url(name: &str, data: &[u8]) -> anyhow::Result<String> {
    if data.len() > MAX_INLINE_IMAGE_BYTES {
        anyhow::bail!(
            "图片超过 {} MB，请作为附件发送",
            MAX_INLINE_IMAGE_BYTES / 1024 / 1024
        );
    }
    let declared = crate::smtp::content_type_for(name);
    let Some(content_type) =
        crate::remote_image::detect_image_mime(Some(declared), Some(name), data, false)
    else {
        anyhow::bail!("只能插入 PNG、JPEG、GIF、WebP、BMP、ICO、AVIF 等位图图片");
    };
    Ok(format!(
        "data:{content_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(data)
    ))
}

/// 编辑器里的 data: 图片，发信时作为内嵌部件附上。
pub struct InlineImage {
    pub cid: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

fn decode_data_url_bounded(
    url: &str,
    allow_svg: bool,
    max_bytes: usize,
) -> Option<(String, Vec<u8>)> {
    let trimmed = url.trim();
    let rest = trimmed.strip_prefix("data:").or_else(|| {
        trimmed
            .get(..5)
            .filter(|p| p.eq_ignore_ascii_case("data:"))
            .map(|_| &trimmed[5..])
    })?;
    let (meta, payload) = rest.split_once(',')?;
    let meta = meta.to_ascii_lowercase();
    let mut params = meta.split(';').map(str::trim);
    // 只保留规范化后的图片 MIME，charset、name 之类的参数不带进邮件头
    let raw_ct = params.next()?;
    if !params.any(|p| p == "base64") {
        return None;
    }
    let content_type = crate::remote_image::normalize_declared_image_mime(raw_ct, allow_svg)?;
    let max_b64_chars = (max_bytes / 3 + 2).saturating_mul(4);
    let mut cleaned = String::with_capacity(payload.len().min(max_b64_chars + 1));
    for ch in payload.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if cleaned.len() >= max_b64_chars {
            return None;
        }
        cleaned.push(ch);
    }
    if cleaned.is_empty() {
        return None;
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .ok()?;
    if data.len() > max_bytes {
        return None;
    }
    Some((content_type.to_string(), data))
}

pub(crate) fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    decode_data_url_bounded(url, false, MAX_INLINE_IMAGE_BYTES)
}

/// 解码阅读器或预览/保存操作中的 `data:image/...;base64,...`（含位图与 SVG，受 `max_bytes` 限制）。
pub(crate) fn decode_any_image_data_url(url: &str, max_bytes: usize) -> Option<(String, Vec<u8>)> {
    decode_data_url_bounded(url, true, max_bytes)
}

/// 标签结束位置（`>` 之后）；引号里的 `>` 不算。
fn tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (i, c) in html[start..].char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(start + i + 1),
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone)]
struct ParsedAttr {
    name: String,
    full_span: Range<usize>,
    value_span: Option<Range<usize>>,
    quote: Option<char>,
}

fn scan_tag_attrs(tag: &str) -> Vec<ParsedAttr> {
    let bytes = tag.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 1; // skip `<`
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    while i < bytes.len() {
        let ws_start = i;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len()
            || bytes[i] == b'>'
            || (bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'>')
        {
            break;
        }
        if bytes[i] == b'/' {
            i += 1;
            continue;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'>' | b'/' | b'"' | b'\'')
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = tag[name_start..i].to_ascii_lowercase();
        let mut after_name = i;
        while after_name < bytes.len() && bytes[after_name].is_ascii_whitespace() {
            after_name += 1;
        }
        if after_name < bytes.len() && bytes[after_name] == b'=' {
            i = after_name + 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                let q_char = q as char;
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let val_end = i;
                if i < bytes.len() && bytes[i] == q {
                    i += 1;
                }
                attrs.push(ParsedAttr {
                    name,
                    full_span: ws_start..i,
                    value_span: Some(val_start..val_end),
                    quote: Some(q_char),
                });
            } else {
                let val_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b'>' | b'/')
                {
                    i += 1;
                }
                let val_end = i;
                attrs.push(ParsedAttr {
                    name,
                    full_span: ws_start..i,
                    value_span: Some(val_start..val_end),
                    quote: None,
                });
            }
        } else {
            attrs.push(ParsedAttr {
                name,
                full_span: ws_start..i,
                value_span: None,
                quote: None,
            });
        }
    }
    attrs
}

fn is_img_tag_at(lower: &str, tag_start: usize) -> bool {
    lower[tag_start..].starts_with("<img")
        && lower
            .as_bytes()
            .get(tag_start + 4)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
}

/// 将 `clean_blocking_remote` 写入的 `data-mp-remote-src` 安全占位还原为真实远程 `src`（不重序列化文档其余部分）。
pub fn restore_blocked_remote_images(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if !lower.contains(BLOCKED_REMOTE_ATTR) {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find("<img") {
        let tag_start = search + found;
        if !is_img_tag_at(&lower, tag_start) {
            search = tag_start + 4;
            continue;
        }
        let Some(t_end) = tag_end(html, tag_start) else {
            break;
        };
        search = t_end;
        let tag = &html[tag_start..t_end];
        let attrs = scan_tag_attrs(tag);
        let Some(remote_attr) = attrs
            .iter()
            .find(|a| a.name == BLOCKED_REMOTE_ATTR)
            .cloned()
        else {
            continue;
        };
        let remote_url = remote_attr
            .value_span
            .as_ref()
            .map(|sp| tag[sp.clone()].replace("&amp;", "&"))
            .and_then(|v| safe_remote_http_url(&v));

        out.push_str(&html[copied..tag_start]);
        let src_attr = attrs.iter().find(|a| a.name == "src").cloned();

        let should_restore_src = match (&remote_url, &src_attr) {
            (Some(_), None) => true,
            (Some(_), Some(sa)) => sa
                .value_span
                .as_ref()
                .map(|sp| {
                    let cur = tag[sp.clone()].trim();
                    cur.is_empty() || cur == BLOCKED_REMOTE_PLACEHOLDER_SRC
                })
                .unwrap_or(true),
            (None, _) => false,
        };

        let mut tag_out = String::with_capacity(tag.len());
        let mut t_copied = 0;
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        edits.push((remote_attr.full_span.clone(), String::new()));
        if should_restore_src {
            if let Some(url) = &remote_url {
                let escaped = escape_html_attr(url);
                if let Some(sa) = &src_attr {
                    if let Some(sp) = &sa.value_span {
                        if sa.quote.is_some() {
                            edits.push((sp.clone(), escaped));
                        } else {
                            edits.push((sp.clone(), format!("\"{escaped}\"")));
                        }
                    } else {
                        edits.push((sa.full_span.clone(), format!(" src=\"{escaped}\"")));
                    }
                } else {
                    // Insert ` src="..."` right after `<img`
                    edits.push((4..4, format!(" src=\"{escaped}\"")));
                }
            }
        }
        edits.sort_by_key(|(r, _)| r.start);
        for (range, replacement) in edits {
            if range.start >= t_copied {
                tag_out.push_str(&tag[t_copied..range.start]);
                tag_out.push_str(&replacement);
                t_copied = range.end;
            }
        }
        tag_out.push_str(&tag[t_copied..]);
        out.push_str(&tag_out);
        copied = t_end;
    }
    out.push_str(&html[copied..]);
    out
}

/// 把 `<img src="data:image/...">` 换成 `cid:` 引用，返回新 HTML 和要附上的图片。
/// 先还原 `data-mp-remote-src` 草稿外链占位，再只替换图片地址本身，其余内容逐字保留。
/// 兼容任意空白/换行与单双引号属性；无效或超限的 data 图片整个去掉。
pub fn extract_data_images(html: &str) -> (String, Vec<InlineImage>) {
    let html_cow = restore_blocked_remote_images(html);
    let html = html_cow.as_str();
    let lower = html.to_ascii_lowercase();
    if !lower.contains("data:") {
        return (html_cow, Vec::new());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut images: Vec<InlineImage> = Vec::new();
    let mut by_url: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find("<img") {
        let tag_start = search + found;
        if !is_img_tag_at(&lower, tag_start) {
            search = tag_start + 4;
            continue;
        }
        let Some(t_end) = tag_end(html, tag_start) else {
            break;
        };
        search = t_end;
        let tag = &html[tag_start..t_end];
        let attrs = scan_tag_attrs(tag);
        let Some(src_attr) = attrs.into_iter().find(|a| a.name == "src") else {
            continue;
        };
        let Some(val_rel) = src_attr.value_span else {
            continue;
        };
        let raw_url = &tag[val_rel.clone()];
        let trimmed_url = raw_url.trim();
        if !trimmed_url
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
        {
            continue;
        }
        let value_start = tag_start + val_rel.start;
        let value_end = tag_start + val_rel.end;
        let cid = match by_url.get(trimmed_url) {
            Some(cid) => Some(cid.clone()),
            None => decode_data_url(trimmed_url).map(|(content_type, data)| {
                let cid = format!("img{}.{nanos:x}@mailbeacon", images.len() + 1);
                by_url.insert(trimmed_url.to_string(), cid.clone());
                images.push(InlineImage {
                    cid: cid.clone(),
                    content_type,
                    data,
                });
                cid
            }),
        };
        match cid {
            Some(cid) => {
                out.push_str(&html[copied..value_start]);
                if src_attr.quote.is_some() {
                    out.push_str("cid:");
                    out.push_str(&cid);
                } else {
                    out.push_str("\"cid:");
                    out.push_str(&cid);
                    out.push('"');
                }
                copied = value_end;
            }
            None => {
                out.push_str(&html[copied..tag_start]);
                copied = t_end;
            }
        }
    }
    out.push_str(&html[copied..]);
    (out, images)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_removes_scripts_handlers_and_unsafe_urls() {
        let out = clean(
            r#"<p onclick="evil()">你好<script>alert(1)</script><style>p{color:red}</style></p>
               <a href="javascript:alert(1)">坏链接</a><a href="https://example.com" target="_blank">好链接</a>
               <a href="mailto:person@example.com">邮件</a><a href="tel:+8613812345678">电话</a>
               <img src="https://example.com/x.png" onerror="evil()"><iframe src="https://x"></iframe>
               <form><input value="x"></form>"#,
        );
        assert!(out.contains("你好"));
        for bad in [
            "script",
            "alert",
            "onclick",
            "onerror",
            "<style",
            "iframe",
            "<form",
            "<input",
            "javascript:",
        ] {
            assert!(!out.contains(bad), "{bad} 应被清除：{out}");
        }
        assert!(out.contains(r#"href="https://example.com""#));
        assert!(out.contains(r#"href="mailto:person@example.com""#));
        assert!(out.contains(r#"href="tel:+8613812345678""#));
        assert!(out.contains("坏链接"), "去掉危险链接但保留文字");
        assert!(out.contains(r#"src="https://example.com/x.png""#));
    }

    #[test]
    fn clean_keeps_formatting_tables_and_safe_styles() {
        let out = clean(
            r#"<div style="text-align:center;color:#c00;position:fixed;background:url(https://x/t.png)">
               <b>粗</b><i>斜</i><u>下划线</u><span style="font-size:18px;font-family:'宋体'">字</span>
               <ul><li>一</li></ul><table border="1"><tr><td colspan="2">格</td></tr></table></div>"#,
        );
        for good in [
            "<b>粗</b>",
            "<i>斜</i>",
            "<u>下划线</u>",
            "<ul>",
            "<li>一</li>",
            "<table",
            r#"colspan="2""#,
            "text-align:center",
            "color:#c00",
            "font-size:18px",
        ] {
            assert!(out.contains(good), "{good} 应保留：{out}");
        }
        assert!(!out.contains("position"), "{out}");
        assert!(!out.contains("url("), "{out}");
    }

    #[test]
    fn clean_unwraps_word_markup_and_drops_comments() {
        let out = clean(
            r#"<!--[if gte mso 9]><xml><o:OfficeDocumentSettings/></xml><![endif]-->
               <p class="MsoNormal" style="mso-margin-top-alt:auto;margin:0"><o:p>段落</o:p></p>"#,
        );
        assert!(out.contains("段落"));
        assert!(
            !out.contains("o:p")
                && !out.contains("mso-")
                && !out.contains("MsoNormal")
                && !out.contains("<!--"),
            "{out}"
        );
    }

    #[test]
    fn reopened_drafts_block_live_remote_src_and_restore_on_send() {
        let html = r#"<p>正文<img src="https://tracker.example/p.gif" alt="t"><img src="//cdn.example/y.png"><img src="data:image/png;base64,iVBORw=="><img src="cid:a@b"></p>"#;
        let kept = clean(html);
        assert!(
            kept.contains(r#"src="https://tracker.example/p.gif""#),
            "粘贴时保留远程图片"
        );
        assert!(kept.contains(r#"src="https://cdn.example/y.png""#));

        let blocked = clean_blocking_remote(html);
        assert!(
            !blocked.contains(r#" src="https://tracker.example"#)
                && !blocked.contains(r#" src="//cdn.example"#)
                && !blocked.contains(r#" src="https://cdn.example"#),
            "草稿打开时绝不直接将外链放入 src：{blocked}"
        );
        assert!(blocked.contains(r#"data-mp-remote-src="https://tracker.example/p.gif""#));
        assert!(blocked.contains(r#"data-mp-remote-src="https://cdn.example/y.png""#));
        assert!(
            blocked.contains("data:image/png")
                && blocked.contains("cid:a@b")
                && blocked.contains("正文")
        );

        // 重编草稿再次发信时自动还原真实外链，且不会把 1x1 占位符当作 CID 附件发出
        let (outgoing, inline_imgs) = extract_data_images(&blocked);
        assert_eq!(
            inline_imgs.len(),
            1,
            "仅真实内嵌 PNG 转为 CID，占位 GIF 不转 CID"
        );
        assert!(
            outgoing.contains(r#"src="https://tracker.example/p.gif""#),
            "{outgoing}"
        );
        assert!(
            outgoing.contains(r#"src="https://cdn.example/y.png""#),
            "{outgoing}"
        );
        assert!(!outgoing.contains(BLOCKED_REMOTE_ATTR), "{outgoing}");
    }

    #[test]
    fn data_urls_with_uppercase_parameters_single_quotes_or_newlines_are_embedded() {
        let html = "<p><img\n  alt='a'\n  src = 'data:image/PNG;BASE64,iVBORw=='><img src=\"data:image/jpeg;name=a.jpg;charset=utf-8;base64,/9g=\"><img src='data:image/avif;base64,AAAAIGZ0eXBhdmlm'></p>";
        let (out, images) = extract_data_images(html);
        assert_eq!(images.len(), 3, "{out}");
        assert_eq!(images[0].content_type, "image/png");
        assert_eq!(images[1].content_type, "image/jpeg");
        assert_eq!(images[2].content_type, "image/avif");
        assert!(!out.contains("data:image"), "{out}");
    }

    #[test]
    fn extracting_images_does_not_reserialize_the_rest_of_the_document() {
        let html = "<!doctype html><html><head><style>.q p{margin:0}</style></head><body><p><div>x</div></p><img src=\"data:image/png;base64,iVBORw==\"></body></html>";
        let (out, images) = extract_data_images(html);
        assert_eq!(images.len(), 1);
        let expected = html.replace(
            "data:image/png;base64,iVBORw==",
            &format!("cid:{}", images[0].cid),
        );
        assert_eq!(out, expected, "除了图片地址，其余内容逐字不变");
    }

    #[test]
    fn a_raw_angle_bracket_in_an_earlier_attribute_does_not_break_the_tag_scan() {
        let html = r#"<p><img alt="a > b" src="data:image/png;base64,iVBORw=="><img alt="c > d" src="data:image/png;base64,!!!">尾</p>"#;
        let (out, images) = extract_data_images(html);
        assert_eq!(images.len(), 1);
        assert!(
            out.contains(&format!(r#"alt="a > b" src="cid:{}""#, images[0].cid)),
            "{out}"
        );
        assert!(
            !out.contains("data:") && !out.contains("d\">"),
            "无效图片整个去掉，不留残片：{out}"
        );
        assert!(out.ends_with("尾</p>"));
    }

    #[test]
    fn picked_images_and_safe_src_enforce_raster_whitelist_and_10mb_limit() {
        let url = image_data_url("照片.PNG", b"\x89PNG").unwrap();
        assert_eq!(url, "data:image/png;base64,iVBORw==");
        assert!(
            image_data_url("icon.ico", b"\x00\x00\x01\x00\x01\x00").is_ok(),
            "ICO 应支持"
        );
        assert!(
            image_data_url("banner.avif", b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00").is_ok(),
            "AVIF 应支持"
        );
        assert!(
            image_data_url("logo.svg", b"<svg/>").is_err(),
            "SVG 可以带脚本，不允许作为写信位图插入"
        );
        assert!(image_data_url("a.pdf", b"%PDF").is_err());
        let oversized = vec![0u8; MAX_INLINE_IMAGE_BYTES + 1];
        assert!(image_data_url("big.jpg", &oversized).is_err());

        let oversized_b64 = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&oversized)
        );
        assert!(
            !safe_src(&oversized_b64),
            "safe_src must reject >10MB data URL"
        );
        assert!(decode_data_url(&oversized_b64).is_none());
    }

    #[test]
    fn data_images_become_cid_parts_and_duplicates_share_one() {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aB9sAAAAASUVORK5CYII=";
        let html = format!(
            r#"<p>图<img src="data:image/png;base64,{png}" alt="a"><img src="data:image/png;base64,{png}"></p><img src="cid:keep@x"><img src="data:image/png;base64,!!!">"#
        );
        let (out, images) = extract_data_images(&html);
        assert_eq!(images.len(), 1, "相同图片只附一份");
        assert_eq!(images[0].content_type, "image/png");
        assert!(images[0].data.starts_with(b"\x89PNG"));
        assert_eq!(out.matches(&format!("cid:{}", images[0].cid)).count(), 2);
        assert!(out.contains("cid:keep@x"), "已有的 cid 引用保持不变");
        assert!(
            !out.contains("data:image"),
            "无效的 data URL 也不能原样发出：{out}"
        );
    }

    #[test]
    fn sanitize_reader_html_keeps_styles_and_layout_while_stripping_xss_vectors() {
        let dirty = r##"<!doctype html><html>
            <head>
              <meta http-equiv="refresh" content="0;url=https://evil.example">
              <style>
                @import url("https://tracker.example/evil.css");
                .card { background: url(//cdn.example.com/bg.png); width: ex/*x*/pression(alert(1)); color: #222; }
                .bad { background-image: url("javascript:alert(2)"); }
              </style>
            </head>
            <body bgcolor="#f7f7f7" background="//cdn.example.com/body-bg.jpg">
              <script>window.pwn = 1;</script>
              <div class="card" onmouseover="steal()" style="padding:12px;background:url(vbscript:msgbox(1))">
                <a href="&#106;avascript:alert(3)">恶意链接</a>
                <a href="//example.com/bill">账单详情</a>
                <a href="#section-2">锚点</a>
                <img src="//cdn.example.com/hero.webp" data-src="//mmbiz.qpic.cn/1?wx_fmt=png" onerror="alert(4)">
                <img src="data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==">
                <object data="https://evil.example/x.swf"></object>
                <embed src="https://evil.example/y.swf">
                <iframe src="https://evil.example/frame"></iframe>
                <form action="https://evil.example/post"><input name="pw"></form>
              </div>
            </body></html>"##;

        let safe = sanitize_reader_html(dirty);
        for forbidden in [
            "<script",
            "window.pwn",
            "http-equiv",
            "@import",
            "expression",
            "javascript:",
            "vbscript:",
            "onmouseover",
            "onerror",
            "data:text/html",
            "<object",
            "<embed",
            "<iframe",
            "<form",
            "<input",
        ] {
            assert!(
                !safe.to_ascii_lowercase().contains(forbidden),
                "must strip {forbidden}: {safe}"
            );
        }
        assert!(
            safe.contains("<style>"),
            "reader must preserve safe <style>: {safe}"
        );
        assert!(safe.contains("https://cdn.example.com/bg.png"), "{safe}");
        assert!(
            safe.contains("https://cdn.example.com/body-bg.jpg"),
            "{safe}"
        );
        assert!(safe.contains("https://cdn.example.com/hero.webp"), "{safe}");
        assert!(
            safe.contains(r#"data-src="https://mmbiz.qpic.cn/1?wx_fmt=png""#),
            "{safe}"
        );
        assert!(
            safe.contains(r#"href="https://example.com/bill""#),
            "{safe}"
        );
        assert!(safe.contains(r##"href="#section-2""##), "{safe}");
        assert!(
            safe.contains("恶意链接") && !safe.contains("alert(3)"),
            "{safe}"
        );
        assert!(detect_has_remote_resources(&safe));
    }

    #[test]
    fn cid_and_remote_detection_cover_boundaries_percent_encoding_and_lazy_attrs() {
        let html = r#"<img src="cid:img1"><img src="cid:img10"><img src="CID:Logo%40Example.com&amp;v=1">"#;
        let (step1, hit1) = embed_cid_in_html(html, "<img1>", "data:image/png;base64,AAA=");
        assert!(hit1);
        assert!(step1.contains(r#"src="data:image/png;base64,AAA=""#));
        assert!(
            step1.contains(r#"src="cid:img10""#),
            "must not corrupt prefix cid:img10: {step1}"
        );

        let (step2, hit2) = embed_cid_in_html(
            &step1,
            "<logo@example.com&v=1>",
            "data:image/png;base64,BBB=",
        );
        assert!(hit2);
        assert!(step2.contains("data:image/png;base64,BBB="), "{step2}");

        assert!(!detect_has_remote_resources(
            r#"<a href="https://example.com">仅链接不算远程图片</a>"#
        ));
        assert!(detect_has_remote_resources(
            r#"<picture><source srcset="//cdn.example.com/a.avif 2x"></picture>"#
        ));
        assert!(detect_has_remote_resources(
            r#"<img data-original="https://mmbiz.qpic.cn/x">"#
        ));
        assert!(detect_has_remote_resources(
            r#"<style>.hero{background-image:url('https://cdn.example.com/h.jpg')}</style>"#
        ));
    }

    #[test]
    fn single_pass_sanitize_and_detect_matches_two_pass_across_stripped_and_kept_elements() {
        for sample in [
            r#"<p>纯文本 + <a href="https://example.com">普通链接</a> + <img src="cid:logo@1"></p>"#,
            r#"<div><iframe src="https://evil.example.com/frame"></iframe><style>@import url("https://tracker.example.com/a.css");</style><p>安全</p></div>"#,
            r#"<div><img src="//cdn.example.com/banner.png"></div>"#,
            r#"<picture><source srcset="https://cdn.example.com/hd.webp 2x"></picture>"#,
            r#"<div style="background-image: url('https://cdn.example.com/bg.png')">hi</div>"#,
            r#"<head><style>.box { background: url(https://cdn.example.com/h.jpg); }</style></head><body><div class="box">x</div></body>"#,
            r#"<img data-src="https://mmbiz.qpic.cn/lazy.png">"#,
        ] {
            let expected_html = sanitize_reader_html(sample);
            let expected_remote = detect_has_remote_resources(&expected_html);
            let (actual_html, actual_remote) = sanitize_and_detect_remote_reader_html(sample);
            assert_eq!(actual_html, expected_html, "HTML mismatch on {sample}");
            assert_eq!(
                actual_remote, expected_remote,
                "remote flag mismatch on {sample}"
            );
        }
    }

    #[test]
    fn sanitize_reader_html_strips_open_tracking_pixels_without_flagging_remote_or_losing_real_images()
     {
        // Mail containing only inline/text content + spy pixels must strip every spy pixel and report has_remote = false.
        let spy_only = r#"<body>
            <p>Dear Trader, Important Notice</p>
            <img src="cid:logo@bybit" width="1" height="1">
            <img src="https://1308011998-sg.callback.suredeliverses.com/api/webhook?upn=16XDTs" alt="" height="1" width="1" border="0" style="height:1px !important;width:1px !important;">
            <img src="https://click.discord.com/wf/open?upn=abc" width="1" height="1" alt="">
            <img src="https://0128b587.open.kit-mail3.com/68ukelw0k8i8" alt="" style="display:block;height:auto;max-width:100%">
            <img src="https://email-marriott.com/O/v7000" style="display:none; max-height: 0px; overflow: hidden">
            <img src="https://marketing.example/i/abc" width="0" height="0" alt="" data-tracking>
        </body>"#;
        let (clean_only, has_remote_only) = sanitize_and_detect_remote_reader_html(spy_only);
        assert!(
            !has_remote_only,
            "spy pixels alone must not mark mail as having remote images: {clean_only}"
        );
        assert!(
            !clean_only.contains("suredeliverses.com")
                && !clean_only.contains("wf/open")
                && !clean_only.contains("kit-mail3.com")
                && !clean_only.contains("email-marriott.com")
                && !clean_only.contains("marketing.example"),
            "all remote open-tracking pixels must be stripped before rendering: {clean_only}"
        );
        assert!(
            clean_only.contains("cid:logo@bybit"),
            "local cid: images must never be stripped: {clean_only}"
        );

        // Mixed mail must preserve real icons, dark-mode logos, and >1px layout spacers while stripping spy pixels.
        let mixed = r#"<body>
            <img src="https://s3.ap-southeast-1.amazonaws.com/pigeon/bybit-logo.png" width="105">
            <img src="https://s3.ap-southeast-1.amazonaws.com/pigeon/social-x.png" width="18">
            <img src="https://assets.claude.ai/dark-logo.png" alt="Anthropic" class="dark-logo" width="201" style="display: none; width: 201px;">
            <img src="https://email.images.apple.com/spacer.gif" class="gap-45" width="1" height="45">
            <img src="https://cdn.shopify.com/spacer.png" class="spacer" height="1" style="min-width: 600px; height: 0;">
            <img src="https://1308011998-sg.callback.suredeliverses.com/api/webhook?upn=16XDTs" alt="" height="1" width="1" style="height:1px !important;width:1px !important;">
        </body>"#;
        let (clean_mixed, has_remote_mixed) = sanitize_and_detect_remote_reader_html(mixed);
        assert!(has_remote_mixed);
        assert!(clean_mixed.contains("bybit-logo.png"));
        assert!(clean_mixed.contains("social-x.png"));
        assert!(clean_mixed.contains("dark-logo.png"));
        assert!(clean_mixed.contains("email.images.apple.com/spacer.gif"));
        assert!(clean_mixed.contains("cdn.shopify.com/spacer.png"));
        assert!(!clean_mixed.contains("suredeliverses.com"));
    }

    #[test]
    fn qq_mail_countkv_offscreen_beacon_is_stripped_while_bottom_erweima_is_preserved() {
        let beacon_only = r#"<body>
            <p>QQ 邮箱通知</p>
            <img class="countKv" src="https://wx.mail.qq.com/info/report?func=1&amp;items={{xmuin}}" style="position:absolute; left:-10000px; top:-10000px;">
        </body>"#;
        let (clean_beacon_only, has_remote_beacon_only) =
            sanitize_and_detect_remote_reader_html(beacon_only);
        assert!(
            !has_remote_beacon_only,
            "QQ countKv beacon alone must not mark mail as having remote images: {clean_beacon_only}"
        );
        assert!(!clean_beacon_only.contains("wx.mail.qq.com"));
        assert!(!detect_has_remote_resources(beacon_only));

        let with_real_imgs = r#"<body>
            <img src="https://rescdn.qqmail.com/qqmail/images/header.png" width="600">
            <img class="bottomErweima" src="https://rescdn.qqmail.com/qqmail/images/emailDownloadErweima.png" style="width:100%; display:none;" alt="">
            <img class="countKv" src="https://wx.mail.qq.com/info/report?func=1&amp;items={{xmuin}}" style="position:absolute; left:-10000px; top:-10000px;">
        </body>"#;
        let (clean_mixed, has_remote_mixed) =
            sanitize_and_detect_remote_reader_html(with_real_imgs);
        assert!(has_remote_mixed);
        assert!(clean_mixed.contains("header.png"));
        assert!(
            clean_mixed.contains("emailDownloadErweima.png"),
            "hooked dark/responsive bottomErweima must be preserved: {clean_mixed}"
        );
        assert!(
            !clean_mixed.contains("wx.mail.qq.com"),
            "QQ countKv beacon must be stripped: {clean_mixed}"
        );
    }

    #[test]
    fn offscreen_css_variants_important_whitespace_and_min_max_order_work_accurately() {
        // Off-screen positioning strips even with class/id hook when no large dim / alt / link.
        let offscreen_only = r#"<body>
            <img class="countKv" src="https://unknown.example/b1" style="position:absolute; left:-10000px; top:-10000px;">
            <img id="px2" src="https://unknown.example/b2" style="left: 5000px ! important; position: fixed ! important;">
            <img class="m" src="https://unknown.example/b3" style="margin-left: -9999px;">
            <img class="t" src="https://unknown.example/b4" style="text-indent: -9999px;">
            <img class="c" src="https://unknown.example/b5" style="clip: rect(0px, 0, 0px, 0);">
            <img class="cp" src="https://unknown.example/b6" style="clip-path: inset(50%);">
            <img src="https://unknown.example/b7" style="width: 1px ! important; height: 1px ! important;">
            <img src="https://unknown.example/b8" style="visibility: collapse ! important;">
            <img src="https://unknown.example/b9" style="opacity: 0% ! important;">
        </body>"#;
        let (clean, has_remote) = sanitize_and_detect_remote_reader_html(offscreen_only);
        assert!(!has_remote, "offscreen/hidden beacons only: {clean}");
        assert!(!clean.contains("unknown.example"), "{clean}");
        assert!(!detect_has_remote_resources(offscreen_only));

        // Guardrails: min-width beats width regardless of order; off-screen with alt/link/large dim is preserved.
        let guarded = r#"<body>
            <img src="https://cdn.example.com/min-first.png" style="min-width:100px; width:1px; height:1px;">
            <img src="https://cdn.example.com/width-first.png" style="width:1px; min-width:100px; height:1px;">
            <img src="https://cdn.example.com/off-alt.png" alt="Logo" style="position:absolute; left:-10000px;">
            <a href="https://example.com"><img src="https://cdn.example.com/off-link.png" style="position:absolute; left:-10000px;"></a>
            <img src="https://cdn.example.com/off-large.png" width="200" style="position:absolute; left:-10000px;">
            <img src="https://cdn.example.com/subtle-neg.png" style="position:absolute; left:-120px;">
        </body>"#;
        let (clean_guarded, has_remote_guarded) = sanitize_and_detect_remote_reader_html(guarded);
        assert!(has_remote_guarded);
        for kept in [
            "min-first.png",
            "width-first.png",
            "off-alt.png",
            "off-link.png",
            "off-large.png",
            "subtle-neg.png",
        ] {
            assert!(
                clean_guarded.contains(kept),
                "must preserve {kept}: {clean_guarded}"
            );
        }
    }

    #[test]
    fn known_tracker_urls_multi_attr_srcset_and_css_style_beacons_are_stripped() {
        let trackers_only = r#"<head>
            <style>
                @media print { #_t { background-image: url('https://abc123.emltrk.com/v2/xyz?f=1&i=2'); } }
                .apex { background: url(https://emltrk.com/v2/apex); }
            </style>
        </head>
        <body>
            <div style="background-image: url('https://id.eoapxl.com/open')">hi</div>
            <img src="https://cdn.example.com/safe.png" data-src="https://awstrack.me/I0/token">
            <img src="https://cdn.example.com/safe2.png" srcset="https://cdn.example.com/safe2.png 1x, https://track.smtp2go.net/open/abc/1.gif 2x">
            <img src="https://mail.qq.com/cgi-bin/do?ACTION=count&amp;check=1&amp;kv=123">
            <img src="https://wx.mail.qq.com/info/report?func=1&amp;items=hello world">
            <img src="https://mail.qq.com/cgi-bin/get_buss_card?kvstring=abc">
            <img src="https://rl.mail.qq.com/cgi-bin/getinvestigate?kvclick=1">
            <img src="https://work.weixin.qq.com/wework_admin/report?q=1&amp;type=2">
            <img src="https://outsideapple.apple.com/img/APPLE_EMAIL_LINK/spacer4.gif?a=1&amp;v=2">
            <img src="https://c.apple.com/img/APPLE_EMAIL_LINK/spacer2.gif?a=1">
            <img src="https://xp.apple.com/report/2/xp_amp_email?x=1">
            <img src="https://notifications.google.com/g/img/TOKEN.gif" width="3" height="1" alt="">
            <img src="https://notifications.google.com/g/proof/img/TOKEN.gif" width="3" height="1" alt="">
            <img src="https://notifications.googleapis.com/email/t/TOKEN">
            <img src="https://rover.ebay.com/roveropen/0/12345/abc">
            <img src="https://suite4-cn.emarsys.net/img/TOKEN.gif" width="2" height="2">
            <img src="https://email.ambushdesign.com/pub/as?_ei_=abc&amp;_ri_=def">
            <img src="https://kbas1.cgbchina.com.cn/s.html?email=1">
            <img src="https://kcart.alipay.com/web/bi.do?BIProfile=1">
            <img src="https://t.myvisualiq.net/impression_pixel?r=1">
            <img src="https://tapestry.tapad.com/tapestry/1?x=1">
            <img src="https://ping.mm.taou.com/maimai/recall/email.jpg?m=1">
            <img src="https://mmstat.com/beacon.gif">
            <img src="https://qcloudmail.com/api/webhook?id=1">
        </body>"#;
        let (clean, has_remote) = sanitize_and_detect_remote_reader_html(trackers_only);
        assert!(
            !has_remote,
            "known tracker URLs + Litmus CSS beacons must yield has_remote=false: {clean}"
        );
        assert!(!clean.contains("emltrk.com"), "{clean}");
        assert!(!clean.contains("eoapxl.com"), "{clean}");
        assert!(!clean.contains("<img"), "{clean}");
        assert!(!detect_has_remote_resources(trackers_only));

        // Legitimate lookalike endpoints must be preserved.
        let legit = r#"<body>
            <img src="https://mail.qq.com/cgi-bin/getqqicon?uin=1">
            <img src="https://mail.qq.com/cgi-bin/do?foo=bar">
            <img src="https://appleseedcdn.apple.com/sp/assets/open/notices/banner.png">
            <img src="https://suite4-cn.emarsys.net/img/hero.png">
            <img src="https://rescdn.qqmail.com/bizmail/zh_CN/images/mo/EMOJI/061.png">
        </body>"#;
        let (clean_legit, has_remote_legit) = sanitize_and_detect_remote_reader_html(legit);
        assert!(has_remote_legit);
        for kept in [
            "getqqicon",
            "foo=bar",
            "notices/banner.png",
            "hero.png",
            "EMOJI/061.png",
        ] {
            assert!(
                clean_legit.contains(kept),
                "must preserve {kept}: {clean_legit}"
            );
        }
    }

    #[test]
    fn hidden_ancestor_wrappers_respect_responsive_and_non_hiding_css_guardrails() {
        // Unhooked hidden ancestors wrapping a single unhooked tracker image are stripped.
        let hidden_trackers = r#"<body>
            <div style="visibility:hidden"><img src="https://unknown.example/a"></div>
            <table style="display:none"><tr><td height="1" style="font-size:1px"><img src="https://unknown.example/b"></td></tr></table>
            <div style="width:auto;line-height:0;font-size:0;height:0;overflow:hidden"><img src="https://unknown.example/c" width="3" height="1" alt=""></div>
            <div class="wrap" style="position:absolute;left:-10000px"><img class="px" src="https://unknown.example/d"></div>
        </body>"#;
        let (clean, has_remote) = sanitize_and_detect_remote_reader_html(hidden_trackers);
        assert!(
            !has_remote,
            "unhooked hidden-ancestor trackers only: {clean}"
        );
        assert!(!clean.contains("unknown.example"), "{clean}");
        assert!(!detect_has_remote_resources(hidden_trackers));

        // Guardrails: hooked responsive container, font-size:0, bare td height:0, max-width:0 without overflow,
        // ancestor with text, ancestor with 2 images, linked image, and large dim image are preserved.
        let preserved = r#"<body>
            <div class="m-container" style="display:none"><img src="https://gnv.apple.com/mobile.jpg"></div>
            <td style="font-size:0; line-height:0;"><img src="https://cdn.example.com/font-zero.png"></td>
            <table><tr><td style="height:0"><img src="https://cdn.example.com/td-height-zero.png"></td></tr></table>
            <div style="max-width:0; max-height:0;"><img src="https://cdn.example.com/no-overflow.png"></div>
            <div style="display:none">Preheader text<img src="https://cdn.example.com/with-text.png"></div>
            <div style="display:none"><img src="https://cdn.example.com/multi-1.png"><img src="https://cdn.example.com/multi-2.png"></div>
            <div style="display:none"><a href="https://example.com"><img src="https://cdn.example.com/linked.png"></a></div>
            <div style="overflow:hidden;height:0"><img src="https://cdn.example.com/large.png" width="200" height="100"></div>
        </body>"#;
        let (clean_preserved, has_remote_preserved) =
            sanitize_and_detect_remote_reader_html(preserved);
        assert!(has_remote_preserved);
        for kept in [
            "mobile.jpg",
            "font-zero.png",
            "td-height-zero.png",
            "no-overflow.png",
            "with-text.png",
            "multi-1.png",
            "multi-2.png",
            "linked.png",
            "large.png",
        ] {
            assert!(
                clean_preserved.contains(kept),
                "must preserve {kept}: {clean_preserved}"
            );
        }
    }

    #[test]
    fn webpower_single_axis_one_html_endpoint_and_url_host_sanity_rules() {
        let stripped_cases = r#"<body>
            <img src="http://edm.nike.com.cn/x/p/?opaqueToken123" width="5" height="5" alt="">
            <img src="https://other.example/x/p?k=1">
            <img src="https://tracker.example/single-h" style="border:0; height:1;" alt="">
            <img src="https://tracker.example/single-w" width="1">
            <img src="https://bank.example/beacon.html?uid=1">
            <img src="https://bank.example/beacon.htm?uid=2">
            <img src="https://">
            <img src="http://">
            <img src="///invalid/path.png">
            <img src="https://{{domain}}/template.png">
            <div poster="https://cdn.example.com/video-poster.jpg">text</div>
        </body>"#;
        let (clean, has_remote) = sanitize_and_detect_remote_reader_html(stripped_cases);
        assert!(
            !has_remote,
            "trackers, malformed hosts, and non-video poster must not set has_remote: {clean}"
        );
        for gone in [
            "edm.nike.com.cn",
            "other.example",
            "tracker.example",
            "bank.example",
            "{{domain}}",
            "video-poster.jpg",
        ] {
            assert!(!clean.contains(gone), "must strip {gone}: {clean}");
        }
        assert!(!detect_has_remote_resources(stripped_cases));

        // Guardrails: 5x5 legit corner icon, 1x45 & 700x1 spacers, dynamic .aspx/.do images,
        // and legitimate URL with raw space in path must be preserved.
        let kept_cases = r#"<body>
            <img src="https://cdn.example.com/corner.png" width="5" height="5" alt="">
            <img src="https://edm.nike.com.cn/x/p/?tok=1" width="100" height="5">
            <img src="https://cdn.example.com/spacer-v.gif" width="1" height="45">
            <img src="https://cdn.example.com/divider.png" width="700" height="1">
            <img src="https://cdn.example.com/spacer-h.png" width="20" height="1">
            <img src="https://ris.res-x.com/image.aspx?id=42">
            <img src="https://nnfp.jss.com.cn/allow/service/getEwmImg.do?id=1">
            <img src="https://jdsports.example/products/air max 90.jpg" width="300">
        </body>"#;
        let (clean_kept, has_remote_kept) = sanitize_and_detect_remote_reader_html(kept_cases);
        assert!(has_remote_kept);
        for kept in [
            "corner.png",
            "edm.nike.com.cn/x/p/?tok=1",
            "spacer-v.gif",
            "divider.png",
            "spacer-h.png",
            "image.aspx",
            "getEwmImg.do",
            "air max 90.jpg",
        ] {
            assert!(
                clean_kept.contains(kept),
                "must preserve {kept}: {clean_kept}"
            );
        }
    }

    #[test]
    fn sanitize_reader_html_neutralizes_dark_color_scheme_media_while_keeping_light_and_layout() {
        let html = r##"<!doctype html><html>
            <head>
              <style>
                :root { color-scheme: light dark; supported-color-schemes: light dark; --ink: #18181b; }
                body { color: #24292f; background: transparent; }
                @media (prefers-color-scheme: dark) {
                  body, p { color: #f0f6fc !important; }
                  .card { background-image: url("https://cdn.example.com/dark-only-bg.png"); }
                  .quote::after { content: "}"; color: #ffffff; }
                }
                @media(prefers-color-scheme:dark){.minified-dark{color:#fefefe}}
                @media screen and (PREFERS-COLOR-SCHEME : DARK) and (max-width: 600px) {
                  .mobile-dark { color: #fafafa; }
                }
                @media (prefers-color-scheme: dark), screen and (max-width: 600px) {
                  .responsive-box { width: 100%; }
                }
                @media (prefers-color-scheme: light) {
                  .light-only { color: #111111; }
                }
                @media only screen and (max-width: 640px) {
                  .container { padding: 8px; }
                }
                @supports (display: grid) {
                  @media (prefers-color-scheme: dark) {
                    .nested-dark { color: #eeeeee; }
                  }
                  .grid-keep { display: grid; }
                }
                @media not all and (prefers-color-scheme: dark) {
                  .not-dark-light { color: #222222; }
                }
                @media ((prefers-color-scheme: dark) or (min-width: 480px)) {
                  .mq4-or-keep { font-size: 16px; }
                }
              </style>
              <style media="(prefers-color-scheme: dark)">
                .head-media-dark { color: #fdfdfd; background-image: url("https://cdn.example.com/head-dark.png"); }
              </style>
              <style media="(prefers-color-scheme: light)">
                .head-media-light { color: #121212; }
              </style>
            </head>
            <body style="color-scheme: dark; color: #1f2328">
              <style media="only screen and (prefers-color-scheme: dark)">
                .body-media-dark { color: #fcfcfc; }
              </style>
              <style media="(prefers-color-scheme: dark), (max-width: 520px)">
                .body-media-mixed { width: 100%; }
              </style>
              <picture>
                <source media="(prefers-color-scheme: dark)" srcset="https://cdn.example.com/dark-logo-white.png">
                <source media="(max-width: 600px)" srcset="cid:mobile-light@1">
                <img src="cid:desktop-light@1" alt="Logo">
              </picture>
              <p style="color-scheme: dark; color: #24292f;">Hello light paper</p>
            </body></html>"##;

        let (clean, has_remote) = sanitize_and_detect_remote_reader_html(html);
        assert!(
            !has_remote,
            "remote URLs inside stripped dark-only CSS/<source> must not trigger has_remote: {clean}"
        );
        assert_eq!(
            detect_has_remote_resources(html),
            has_remote,
            "single-pass and two-pass remote detection must agree on dark-only resources"
        );
        assert_eq!(
            detect_has_remote_resources(&clean),
            has_remote,
            "re-scanning sanitized HTML must agree on remote flag"
        );

        for stripped in [
            "#f0f6fc",
            "dark-only-bg.png",
            "#ffffff",
            ".mobile-dark",
            "#fafafa",
            ".nested-dark",
            "#eeeeee",
            ".head-media-dark",
            "head-dark.png",
            ".body-media-dark",
            ".minified-dark",
            "#fefefe",
            "dark-logo-white.png",
            "color-scheme: light dark",
            "supported-color-schemes",
            "style=\"color-scheme",
        ] {
            assert!(
                !clean.contains(stripped),
                "dark-mode rule/asset `{stripped}` must be neutralized: {clean}"
            );
        }

        for kept in [
            "--ink: #18181b",
            "color: #24292f",
            "@media screen and (max-width: 600px)",
            ".responsive-box",
            "@media (prefers-color-scheme: light)",
            ".light-only",
            "@media only screen and (max-width: 640px)",
            ".container",
            ".grid-keep",
            "not all and (prefers-color-scheme: dark)",
            ".not-dark-light",
            "@media (min-width: 480px)",
            ".mq4-or-keep",
            ".head-media-light",
            "media=\"(max-width: 520px)\"",
            ".body-media-mixed",
            "cid:mobile-light@1",
            "cid:desktop-light@1",
            "style=\"color: #1f2328\"",
            "<p style=\"color: #24292f\">Hello light paper</p>",
        ] {
            assert!(
                clean.contains(kept),
                "non-dark rule/content `{kept}` must survive: {clean}"
            );
        }

        // Pure dark-only <style> block collapses completely without leaving empty <style></style>.
        let dark_only = r#"<head><style>@media (prefers-color-scheme: dark) { p { color: #fff; } }</style></head><body><p>Hi</p></body>"#;
        let (clean_dark_only, remote_dark_only) = sanitize_and_detect_remote_reader_html(dark_only);
        assert!(!remote_dark_only);
        assert!(!clean_dark_only.contains("<style"), "{clean_dark_only}");
        assert!(clean_dark_only.contains("<p>Hi</p>"), "{clean_dark_only}");
    }

    #[test]
    fn dark_media_stripping_handles_unquoted_css_escapes_malformed_preludes_and_multiline_media_attrs()
     {
        // 1. Unquoted Tailwind/React-Email backslash escapes (`\"`, `\{`, `\}`, `\中`) before
        //    and inside dark `@media` blocks must never desynchronize quote or brace tracking.
        let escaped_css = r##"<head><style>
            .after\:content-\[\"a\"\] { color: #111111; }
            @media (prefers-color-scheme: dark) {
              .dark-after-escaped-quote { color: #f0f6fc; }
              .inside\:content-\[\"b\"\] { color: #fafafa; }
              .inside-brace-\[\{\] { color: #fbfbfb; }
              .inside-close-\[\}\] { color: #fcfcfc; }
              .inside-quoted::after { content: "escaped\\"; color: #fdfdfd; }
              .inside-utf8-\中 { color: #fefefe; }
            }
            .survives-after-dark { color: #222222; }
        </style></head><body><p>ok</p></body>"##;
        let (clean_escaped, has_remote_escaped) =
            sanitize_and_detect_remote_reader_html(escaped_css);
        assert!(!has_remote_escaped);
        for stripped in [
            ".dark-after-escaped-quote",
            "#f0f6fc",
            ".inside\\:content-",
            "#fafafa",
            ".inside-brace-",
            "#fbfbfb",
            ".inside-close-",
            "#fcfcfc",
            ".inside-quoted",
            "#fdfdfd",
            ".inside-utf8-",
            "#fefefe",
        ] {
            assert!(
                !clean_escaped.contains(stripped),
                "escaped dark-mode rule `{stripped}` must be stripped: {clean_escaped}"
            );
        }
        for kept in [
            r#".after\:content-\[\"a\"\]"#,
            "#111111",
            ".survives-after-dark",
            "#222222",
        ] {
            assert!(
                clean_escaped.contains(kept),
                "surrounding light rule `{kept}` must survive: {clean_escaped}"
            );
        }

        // 2. Malformed/unclosed `@media (` and `@media ;` sequences must stay strictly O(N)
        //    and still strip subsequent dark blocks after `;`.
        let unclosed_many = format!(
            "{}.x {{ content: 'prefers-color-scheme'; }}",
            "@media (".repeat(15_000)
        );
        let t0 = std::time::Instant::now();
        let unclosed_out = sanitize_css_stylesheet(&unclosed_many);
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(2),
            "unclosed `@media (` scan must be linear time, took {:?}",
            t0.elapsed()
        );
        assert!(unclosed_out.contains("prefers-color-scheme"));

        let semicolon_many = format!(
            "{}@media (prefers-color-scheme: dark) {{ .dark-after-semi {{ color: #ffffff; }} }} .keep-after-semi {{ color: #333333; }}",
            "@media ; ".repeat(15_000)
        );
        let t1 = std::time::Instant::now();
        let semi_out = sanitize_css_stylesheet(&semicolon_many);
        assert!(
            t1.elapsed() < std::time::Duration::from_secs(2),
            "`@media ;` scan must be linear time, took {:?}",
            t1.elapsed()
        );
        assert!(!semi_out.contains(".dark-after-semi"));
        assert!(!semi_out.contains("#ffffff"));
        assert!(semi_out.contains(".keep-after-semi"));
        assert!(semi_out.contains("#333333"));

        // 3. Multi-line HTML whitespace (`\n`/`\t`) in `<style media>` & `<source media>` is
        //    collapsed cleanly while non-whitespace control characters strip the attribute.
        let multiline = "<head>\
            <style media=\"screen and\n\t(max-width: 600px)\">.head-ml { width: 100%; }</style>\
            <style media=\"screen\x07and (max-width: 600px)\">.head-ctrl { color: #444; }</style>\
            </head><body>\
            <style media=\"\n\t(prefers-color-scheme: dark),\n\t(max-width: 500px)\t\">.body-ml { padding: 4px; }</style>\
            <picture>\
              <source media=\"screen and\n\t(max-width: 600px)\" srcset=\"cid:mob@1\">\
              <img src=\"cid:desk@1\">\
            </picture></body>";
        let (clean_ml, has_remote_ml) = sanitize_and_detect_remote_reader_html(multiline);
        assert!(!has_remote_ml);
        assert!(
            clean_ml.contains(r#"<style media="screen and (max-width: 600px)">.head-ml"#),
            "multiline head style media must collapse cleanly: {clean_ml}"
        );
        assert!(
            clean_ml.contains("<style>.head-ctrl"),
            "control char in media attr must drop unsafe media attr: {clean_ml}"
        );
        assert!(
            clean_ml.contains(r#"<style media="(max-width: 500px)">.body-ml"#),
            "multiline body style media must keep non-dark branch cleanly: {clean_ml}"
        );
        assert!(
            clean_ml
                .contains(r#"<source media="screen and (max-width: 600px)" srcset="cid:mob@1">"#),
            "multiline source media must collapse cleanly: {clean_ml}"
        );
    }
}
