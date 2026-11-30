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

fn safe_remote_http_url(url: &str) -> Option<String> {
    let normalized = normalize_protocol_relative(url);
    if normalized.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = normalized.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some(normalized)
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
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("cid:") {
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

fn strip_css_comments(css: &str) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut copied = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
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

fn rewrite_css_urls_and_at_rules(css: &str) -> String {
    let no_comments = strip_css_comments(css);
    // Strip @import and @charset statements
    let mut cleaned = String::with_capacity(no_comments.len());
    let bytes = no_comments.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            cleaned.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                cleaned.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            cleaned.push(b as char);
            i += 1;
            continue;
        }
        if b == b'@' {
            let rest_lower = no_comments[i..].to_ascii_lowercase();
            if rest_lower.starts_with("@import") || rest_lower.starts_with("@charset") {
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

    let urls = scan_css_urls(&cleaned);
    let mut out = String::with_capacity(cleaned.len());
    let mut copied = 0;
    for (span, inner) in urls {
        out.push_str(&cleaned[copied..span.start]);
        if let Some(safe) = safe_reader_resource_url(&inner, false) {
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
    let rewritten = rewrite_css_urls_and_at_rules(style);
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
    let rewritten = rewrite_css_urls_and_at_rules(css);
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
            "poster" => {
                if let Some(safe) = safe_reader_resource_url(&value, false) {
                    if is_remote_http_candidate(&safe) {
                        *has_remote = true;
                    }
                    if safe != value {
                        node.set_attr("poster", &safe);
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

fn walk_reader(node: &NodeRef, depth: usize, has_remote: &mut bool) {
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
            }
            continue;
        }
        if tag == "img" && is_remote_tracking_pixel(&child) {
            child.remove_from_parent();
            continue;
        }
        walk_reader(&child, depth + 1, has_remote);
        if READER_KEEP.contains(&tag.as_str()) {
            clean_reader_attrs(&child, &tag, has_remote);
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
            let sanitized = sanitize_css_stylesheet(&style_node.text());
            if !sanitized.is_empty() {
                if !has_remote && css_contains_remote_url(&sanitized) {
                    has_remote = true;
                }
                head_styles.push(format!("<style>{sanitized}</style>"));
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

    walk_reader(&body, 0, &mut has_remote);
    let inner = body.inner_html().to_string();

    let needs_body_wrapper = body_bgcolor.is_some()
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
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || (trimmed.starts_with("//") && !trimmed.starts_with("///") && trimmed.len() > 2)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelBound {
    Zero,
    One,
    Larger,
}

fn parse_html_dim(raw: &str) -> Option<PixelBound> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || s == "auto" {
        return None;
    }
    if let Some(pct) = s.strip_suffix('%') {
        let val: f64 = pct.trim().parse().ok()?;
        return if val <= 0.0 {
            Some(PixelBound::Zero)
        } else {
            Some(PixelBound::Larger)
        };
    }
    let num_part = s.strip_suffix("px").unwrap_or(&s).trim();
    let val: f64 = num_part.parse().ok()?;
    if val <= 0.0 {
        Some(PixelBound::Zero)
    } else if val <= 1.0 {
        Some(PixelBound::One)
    } else {
        Some(PixelBound::Larger)
    }
}

fn parse_css_dim(raw: &str) -> Option<PixelBound> {
    let mut s = raw.trim().to_ascii_lowercase();
    if let Some(stripped) = s.strip_suffix("!important") {
        s = stripped.trim().to_string();
    }
    if s.is_empty()
        || matches!(
            s.as_str(),
            "auto" | "none" | "initial" | "inherit" | "unset"
        )
    {
        return None;
    }
    for unit in [
        "px", "pt", "pc", "cm", "mm", "in", "em", "rem", "vw", "vh", "%",
    ] {
        if let Some(num) = s.strip_suffix(unit) {
            let val: f64 = num.trim().parse().ok()?;
            if val <= 0.0 {
                return Some(PixelBound::Zero);
            }
            if unit == "px" && val <= 1.0 {
                return Some(PixelBound::One);
            }
            return Some(PixelBound::Larger);
        }
    }
    let val: f64 = s.parse().ok()?;
    if val <= 0.0 {
        Some(PixelBound::Zero)
    } else if val <= 1.0 {
        Some(PixelBound::One)
    } else {
        Some(PixelBound::Larger)
    }
}

fn is_known_open_tracker_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let with_scheme = if trimmed.starts_with("//") && !trimmed.starts_with("///") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    };
    let Ok(parsed) = reqwest::Url::parse(&with_scheme) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    if host.ends_with(".emltrk.com")
        || host.ends_with(".eoapxl.com")
        || host.ends_with(".awstrack.me")
        || host == "ac.mmstat.com"
        || host.ends_with(".mmstat.com")
        || host.contains(".open.kit-mail")
    {
        return true;
    }
    if (host.ends_with(".suredeliverses.com") || host.ends_with(".qcloudmail.com"))
        && path.contains("/api/webhook")
    {
        return true;
    }
    path.contains("/wf/open")
        || path.contains("/track/open")
        || path.contains("/notifications/beacon/")
        || path.contains("/email_open_log_pic")
        || path.contains("/registeremailopened")
        || path.contains("/trace/v1/report")
}

/// 识别外链已读回执追踪像素（1x1 / 0x0 隐形探针、无选择器的隐藏外链图或已知打开统计端点），
/// 在阅读器渲染前直接剥离，既避免请求泄露已读状态，也避免非图片回包触发「图片加载失败」。
fn is_remote_tracking_pixel(node: &NodeRef) -> bool {
    let mut primary_remote_url: Option<String> = None;
    let mut has_remote_candidate = false;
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
                    has_remote_candidate = true;
                    if primary_remote_url.is_none() {
                        primary_remote_url = Some(val);
                    }
                }
            }
            "srcset" => {
                for part in val.split(',') {
                    if let Some(u) = part.split_whitespace().next() {
                        if is_remote_http_candidate(u) {
                            has_remote_candidate = true;
                            if primary_remote_url.is_none() {
                                primary_remote_url = Some(u.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if !has_remote_candidate {
        return false;
    }
    if has_data_tracking {
        return true;
    }
    if primary_remote_url
        .as_deref()
        .is_some_and(is_known_open_tracker_url)
    {
        return true;
    }

    let mut eff_w = node.attr("width").and_then(|v| parse_html_dim(&v));
    let mut eff_h = node.attr("height").and_then(|v| parse_html_dim(&v));
    let mut css_hidden = false;

    if let Some(style) = node.attr("style") {
        let stripped = strip_css_comments(&style);
        for decl in stripped.split(';') {
            let Some((prop, raw_val)) = decl.split_once(':') else {
                continue;
            };
            let p = prop.trim().to_ascii_lowercase();
            let mut v = raw_val.trim().to_ascii_lowercase();
            if let Some(no_imp) = v.strip_suffix("!important") {
                v = no_imp.trim().to_string();
            }
            match p.as_str() {
                "width" => {
                    if let Some(d) = parse_css_dim(raw_val) {
                        eff_w = Some(d);
                    }
                }
                "height" => {
                    if let Some(d) = parse_css_dim(raw_val) {
                        eff_h = Some(d);
                    }
                }
                "max-width" => {
                    if let Some(d @ (PixelBound::Zero | PixelBound::One)) = parse_css_dim(raw_val) {
                        if !matches!(eff_w, Some(PixelBound::Zero)) {
                            eff_w = Some(d);
                        }
                    }
                }
                "max-height" => {
                    if let Some(d @ (PixelBound::Zero | PixelBound::One)) = parse_css_dim(raw_val) {
                        if !matches!(eff_h, Some(PixelBound::Zero)) {
                            eff_h = Some(d);
                        }
                    }
                }
                "min-width" => {
                    if matches!(parse_css_dim(raw_val), Some(PixelBound::Larger)) {
                        eff_w = Some(PixelBound::Larger);
                    }
                }
                "min-height" => {
                    if matches!(parse_css_dim(raw_val), Some(PixelBound::Larger)) {
                        eff_h = Some(PixelBound::Larger);
                    }
                }
                "display" if v == "none" => css_hidden = true,
                "visibility" if v == "hidden" => css_hidden = true,
                "opacity" => {
                    if v.parse::<f64>().is_ok_and(|op| op <= 0.0) {
                        css_hidden = true;
                    }
                }
                _ => {}
            }
        }
    }

    if matches!(eff_w, Some(PixelBound::Zero | PixelBound::One))
        && matches!(eff_h, Some(PixelBound::Zero | PixelBound::One))
    {
        return true;
    }

    let zero_axis =
        matches!(eff_w, Some(PixelBound::Zero)) || matches!(eff_h, Some(PixelBound::Zero));
    if css_hidden || zero_axis {
        let has_explicit_large_dim =
            matches!(eff_w, Some(PixelBound::Larger)) || matches!(eff_h, Some(PixelBound::Larger));
        let has_selector_hook = node.attr("class").is_some_and(|c| !c.trim().is_empty())
            || node.attr("id").is_some_and(|i| !i.trim().is_empty());
        let has_alt_text = node.attr("alt").is_some_and(|a| !a.trim().is_empty());
        if !has_explicit_large_dim && !has_selector_hook && !has_alt_text {
            return true;
        }
    }

    false
}

fn css_contains_remote_url(css: &str) -> bool {
    let stripped = strip_css_comments(css);
    scan_css_urls(&stripped)
        .into_iter()
        .any(|(_, inner)| is_remote_http_candidate(&inner))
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
            if tag == "img" && is_remote_tracking_pixel(&node) {
                continue;
            }
            if tag == "style" && css_contains_remote_url(&node.text()) {
                return true;
            }
            for attr in node.attrs() {
                let name = attr.name.local.to_string().to_ascii_lowercase();
                let value = attr.value.to_string();
                match name.as_str() {
                    "src" | "background" | "poster" | "data-src" | "data-original" => {
                        if is_remote_http_candidate(&value) {
                            return true;
                        }
                    }
                    "srcset" => {
                        if value.split(',').any(|part| {
                            part.split_whitespace()
                                .next()
                                .is_some_and(is_remote_http_candidate)
                        }) {
                            return true;
                        }
                    }
                    "style" => {
                        if css_contains_remote_url(&value) {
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
}
