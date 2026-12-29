/* Keep the original message out of the reply editor, and send a safe HTML quote. */
(function (root) {
  "use strict";
  const SCOPE = ".mailpulse-original";
  // Mail is untrusted input. Keep recursive CSS handling comfortably below the
  // JS stack limit and bound the synchronous work done when opening a reply.
  const MAX_CSS_DEPTH = 32;
  const MAX_CSS_LENGTH = 1024 * 1024;
  const normalize = (value) => String(value || "").replace(/\r\n?/g, "\n");
  const escapeHtml = (value) => String(value || "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  const textHtml = (text) => escapeHtml(normalize(text)).replace(/\n/g, "<br>");

  function parseRemoteHttpUrl(raw) {
    const s = String(raw || "").trim();
    if (!s) return null;
    let candidate = "";
    if (s.startsWith("//")) {
      if (s.startsWith("///") || s.length <= 2) return null;
      candidate = "https:" + s;
    } else if (/^https?:\/\//i.test(s)) {
      candidate = s;
    } else {
      return null;
    }
    if (/[\u0000-\u001f\u007f]/.test(candidate)) return null;
    const authMatch = /^https?:\/\/([^/?#\\]*)/i.exec(candidate);
    const authority = authMatch ? authMatch[1] : "";
    if (!authority) return null;
    const atIdx = authority.lastIndexOf("@");
    const hostPort = atIdx >= 0 ? authority.slice(atIdx + 1) : authority;
    if (!hostPort || /[{}<>\\"\s]|%7[bd]/i.test(hostPort)) return null;
    const rawHost = hostPort.startsWith("[")
      ? (hostPort.indexOf("]") > 1 ? hostPort.slice(0, hostPort.indexOf("]") + 1) : "")
      : hostPort.split(":")[0];
    if (!rawHost) return null;

    const encoded = candidate.replace(/ /g, "%20");
    if (typeof URL === "function") {
      try {
        const parsed = new URL(encoded);
        if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
        const host = String(parsed.hostname || "").toLowerCase();
        if (!host || /[{}]|%7[bd]/i.test(host)) return null;
        return {
          url: candidate,
          host,
          path: String(parsed.pathname || "/").toLowerCase(),
          query: String(parsed.search || "").replace(/^\?/, "").toLowerCase(),
        };
      } catch {
        return null;
      }
    }
    const m = /^https?:\/\/(?:[^/?#@\\]*@)?(\[[^\]]+\]|[^/?#:[\]{}\s\\]+)(?::\d+)?(?=[/?#]|$)(\/[^?#]*)?(?:\?([^#]*))?/i.exec(encoded);
    if (!m) return null;
    const host = m[1].toLowerCase();
    if (!host || /[{}]|%7[bd]/i.test(host)) return null;
    return {
      url: candidate,
      host,
      path: (m[2] || "/").toLowerCase(),
      query: (m[3] || "").toLowerCase(),
    };
  }

  function normalizeRemoteImageUrl(raw) {
    const parsed = parseRemoteHttpUrl(raw);
    return parsed ? parsed.url : "";
  }

  function hostMatches(host, domain) {
    return host === domain || host.endsWith("." + domain);
  }

  function isKnownOpenTrackerUrl(raw) {
    const parsed = parseRemoteHttpUrl(raw);
    if (!parsed) return false;
    const { host, path, query } = parsed;
    if (
      hostMatches(host, "emltrk.com")
      || hostMatches(host, "eoapxl.com")
      || hostMatches(host, "awstrack.me")
      || hostMatches(host, "mmstat.com")
      || host.includes(".open.kit-mail")
    ) {
      return true;
    }
    if ((hostMatches(host, "suredeliverses.com") || hostMatches(host, "qcloudmail.com")) && path.includes("/api/webhook")) {
      return true;
    }
    if (
      path.includes("/wf/open")
      || path.includes("/track/open")
      || path.includes("/notifications/beacon/")
      || path.includes("/email_open_log_pic")
      || path.includes("/registeremailopened")
      || path.includes("/trace/v1/report")
    ) {
      return true;
    }
    // Corpus-verified tracker endpoints (parity with src-tauri/src/html_mail.rs).
    if (hostMatches(host, "mail.qq.com") && path === "/info/report") return true;
    if (hostMatches(host, "mail.qq.com") && path === "/cgi-bin/do" && (query.includes("kv=") || query.includes("action="))) return true;
    if (hostMatches(host, "mail.qq.com") && path === "/cgi-bin/get_buss_card" && query.includes("kvstring=")) return true;
    if (hostMatches(host, "rl.mail.qq.com") && path === "/cgi-bin/getinvestigate") return true;
    if (host === "work.weixin.qq.com" && path === "/wework_admin/report") return true;
    if ((host === "outsideapple.apple.com" || host === "c.apple.com") && path.startsWith("/img/apple_email_link/spacer")) return true;
    if (host === "xp.apple.com" && path.startsWith("/report/")) return true;
    if (host === "notifications.google.com" && (path.startsWith("/g/img/") || path.startsWith("/g/proof/img/"))) return true;
    if (host === "notifications.googleapis.com" && path.startsWith("/email/t/")) return true;
    if (host === "rover.ebay.com" && path.startsWith("/roveropen/")) return true;
    if (hostMatches(host, "emarsys.net") && path.startsWith("/img/") && path.endsWith(".gif")) return true;
    if (host === "track.smtp2go.net" && path.startsWith("/open/")) return true;
    if (path === "/pub/as" && query.includes("_ei_=") && query.includes("_ri_=")) return true;
    if (hostMatches(host, "cgbchina.com.cn") && path === "/s.html") return true;
    if (host === "kcart.alipay.com" && path === "/web/bi.do") return true;
    if (host === "t.myvisualiq.net" && path.startsWith("/impression_pixel")) return true;
    if (host === "tapestry.tapad.com" && path.startsWith("/tapestry/")) return true;
    if (host === "ping.mm.taou.com" && path.startsWith("/maimai/recall/")) return true;
    return false;
  }

  function stripCssImportant(raw) {
    return String(raw ?? "").trim().toLowerCase().replace(/!\s*important\s*$/i, "").trim();
  }

  function parseHtmlDim(raw) {
    const s = String(raw ?? "").trim().toLowerCase();
    if (!s || s === "auto") return null;
    if (s.endsWith("%")) {
      const n = Number(s.slice(0, -1).trim());
      if (!Number.isFinite(n)) return null;
      return n <= 0 ? { bound: 0, px: 0 } : { bound: 2, px: null };
    }
    const n = Number(s.endsWith("px") ? s.slice(0, -2).trim() : s);
    if (!Number.isFinite(n)) return null;
    if (n <= 0) return { bound: 0, px: 0 };
    return n <= 1 ? { bound: 1, px: n } : { bound: 2, px: n };
  }

  function parseCssDim(raw) {
    const s = stripCssImportant(raw);
    if (!s || /^(?:auto|none|initial|inherit|unset)$/.test(s)) return null;
    const m = /^([+-]?(?:\d+\.?\d*|\.\d+))\s*(px|pt|pc|cm|mm|in|rem|em|vw|vh|%)?$/.exec(s);
    if (!m) return null;
    const val = Number(m[1]), unit = m[2] || "";
    if (!Number.isFinite(val)) return null;
    if (val <= 0) return { bound: 0, px: 0 };
    if (!unit || unit === "px") return val <= 1 ? { bound: 1, px: val } : { bound: 2, px: val };
    return { bound: 2, px: null };
  }

  function parseCssOffsetPx(raw) {
    const s = stripCssImportant(raw);
    if (!s) return null;
    const m = /^([+-]?(?:\d+\.?\d*|\.\d+))\s*(px)?$/.exec(s);
    if (!m) return null;
    const val = Number(m[1]);
    return Number.isFinite(val) ? val : null;
  }

  function isClipRectZero(val) {
    const m = /^rect\(([^)]*)\)$/i.exec(val);
    if (!m) return false;
    const parts = m[1].split(/[\s,]+/).filter(Boolean);
    if (parts.length !== 4) return false;
    return parts.every((part) => {
      const num = part.endsWith("px") ? part.slice(0, -2) : part;
      const n = Number(num);
      return num !== "" && Number.isFinite(n) && n === 0;
    });
  }

  function isClipPathHidden(val) {
    const m = /^inset\(([^)]*)\)$/i.exec(val);
    if (!m) return false;
    const insetPart = m[1].split(/\bround\b/i)[0].trim();
    const tokens = insetPart.split(/\s+/).filter(Boolean);
    if (!tokens.length || tokens.length > 4) return false;
    const pct = (tok) => {
      if (!tok.endsWith("%")) return null;
      const n = Number(tok.slice(0, -1).trim());
      return Number.isFinite(n) ? n : null;
    };
    const pairHidden = (a, b) => {
      const pa = pct(a), pb = pct(b);
      if (pa != null && pb != null) return pa + pb >= 100;
      if (pa != null) return pa >= 100;
      if (pb != null) return pb >= 100;
      return false;
    };
    if (tokens.length === 1) { const a = pct(tokens[0]); return a != null && a >= 50; }
    if (tokens.length === 2) {
      const tb = pct(tokens[0]), lr = pct(tokens[1]);
      return (tb != null && tb >= 50) || (lr != null && lr >= 50);
    }
    if (tokens.length === 3) {
      const lr = pct(tokens[1]);
      return pairHidden(tokens[0], tokens[2]) || (lr != null && lr >= 50);
    }
    return pairHidden(tokens[0], tokens[2]) || pairHidden(tokens[1], tokens[3]);
  }

  function resolveAxisDim(raw, min, max) {
    let eff = raw || null;
    if (max) {
      if (max.bound === 0) eff = max;
      else if (max.bound === 1) {
        if (eff?.bound !== 0) eff = max;
      } else if (eff && max.px != null && eff.px != null && max.px < eff.px) {
        eff = { bound: eff.bound, px: max.px };
      }
    }
    if (min && min.bound === 2) {
      if (eff && min.px != null && eff.px != null && eff.px >= min.px) {
        eff = { bound: 2, px: eff.px };
      } else {
        eff = min;
      }
    }
    return eff;
  }

  function inspectInlineStyle(styleStr) {
    const stripped = String(styleStr || "").replace(/\/\*[\s\S]*?\*\//g, "");
    let rawW = null, maxW = null, minW = null;
    let rawH = null, maxH = null, minH = null;
    let display = "", visibility = "", opacity = null;
    let position = "";
    const offsets = { left: null, top: null, right: null, bottom: null };
    let marginLeft = null, marginTop = null, textIndent = null;
    let clipHidden = false, clipPathHidden = false;
    let overflowX = "", overflowY = "";

    for (const decl of splitTopLevel(stripped, ";")) {
      const idx = decl.indexOf(":");
      if (idx < 1) continue;
      const prop = decl.slice(0, idx).trim().toLowerCase();
      const rawVal = decl.slice(idx + 1);
      const val = stripCssImportant(rawVal);
      if (prop === "width") { const d = parseCssDim(rawVal); if (d) rawW = d; }
      else if (prop === "height") { const d = parseCssDim(rawVal); if (d) rawH = d; }
      else if (prop === "max-width") { const d = parseCssDim(rawVal); if (d) maxW = d; }
      else if (prop === "max-height") { const d = parseCssDim(rawVal); if (d) maxH = d; }
      else if (prop === "min-width") { const d = parseCssDim(rawVal); if (d) minW = d; }
      else if (prop === "min-height") { const d = parseCssDim(rawVal); if (d) minH = d; }
      else if (prop === "display") display = val;
      else if (prop === "visibility") visibility = val;
      else if (prop === "opacity" && val !== "") {
        const op = val.endsWith("%") ? Number(val.slice(0, -1).trim()) : Number(val);
        if (Number.isFinite(op)) opacity = op;
      } else if (prop === "position") position = val;
      else if (prop === "left" || prop === "top" || prop === "right" || prop === "bottom") {
        offsets[prop] = parseCssOffsetPx(rawVal);
      } else if (prop === "margin-left") marginLeft = parseCssOffsetPx(rawVal);
      else if (prop === "margin-top") marginTop = parseCssOffsetPx(rawVal);
      else if (prop === "text-indent") textIndent = parseCssOffsetPx(rawVal);
      else if (prop === "clip") clipHidden = isClipRectZero(val);
      else if (prop === "clip-path") clipPathHidden = isClipPathHidden(val);
      else if (prop === "overflow") {
        const parts = val.split(/\s+/).filter(Boolean);
        if (parts.length) { overflowX = parts[0]; overflowY = parts[1] || parts[0]; }
      } else if (prop === "overflow-x") overflowX = val;
      else if (prop === "overflow-y") overflowY = val;
    }

    const hidden = display === "none"
      || visibility === "hidden"
      || visibility === "collapse"
      || (opacity != null && opacity <= 0);
    const posOffscreen = (position === "absolute" || position === "fixed")
      && Object.values(offsets).some((n) => n != null && (n <= -500 || n >= 5000));
    const negFlowOffscreen = (marginLeft != null && marginLeft <= -500)
      || (marginTop != null && marginTop <= -500)
      || (textIndent != null && textIndent <= -500);
    const hasClipOverflow = overflowX === "hidden" || overflowX === "clip" || overflowY === "hidden" || overflowY === "clip";

    return {
      rawW, maxW, minW, rawH, maxH, minH,
      hidden,
      offscreen: posOffscreen || negFlowOffscreen || clipHidden || clipPathHidden,
      hasClipOverflow,
    };
  }

  function collectRemoteCandidateUrls(getAttr) {
    const candidates = [];
    for (const name of ["src", "data-mp-remote-src", "data-src", "data-original"]) {
      const parsed = parseRemoteHttpUrl(getAttr(name));
      if (parsed) candidates.push(parsed);
    }
    const srcset = String(getAttr("srcset") || "");
    if (srcset) {
      for (const part of srcset.split(",")) {
        const token = part.trim().split(/\s+/)[0] || "";
        const parsed = parseRemoteHttpUrl(token);
        if (parsed) candidates.push(parsed);
      }
    }
    return candidates;
  }

  function countDescendantImgs(el) {
    if (!el) return 0;
    if (typeof el.querySelectorAll === "function") return el.querySelectorAll("img").length;
    if (!Array.isArray(el.children)) return 2;
    let count = 0;
    const stack = [...el.children];
    while (stack.length) {
      const node = stack.pop();
      if (!node) continue;
      if (String(node.localName || node.tagName || "").toLowerCase() === "img") count++;
      if (Array.isArray(node.children)) for (const c of node.children) stack.push(c);
    }
    return count;
  }

  function inspectElementAncestors(img) {
    let insideLink = false;
    let offscreenAncestor = false;
    let unhookedHiddenSingleImgAncestor = false;
    let cur = img?.parentElement || img?.parentNode || null;
    let depth = 0;
    while (cur && depth < 64) {
      depth++;
      const tag = String(cur.localName || cur.tagName || "").toLowerCase();
      if (!tag || tag === "#document" || tag === "#document-fragment" || tag === "body" || tag === "html" || tag === "mailpulse-body") {
        break;
      }
      if (tag === "a") insideLink = true;
      const getAncAttr = (name) => (typeof cur.getAttribute === "function" ? (cur.getAttribute(name) || "") : (cur.attributes?.[name] || ""));
      const styleAttr = getAncAttr("style");
      if (styleAttr) {
        const st = inspectInlineStyle(styleAttr);
        const ancEffW = resolveAxisDim(st.rawW, st.minW, st.maxW);
        const ancEffH = resolveAxisDim(st.rawH, st.minH, st.maxH);
        const ancCollapsed = st.hasClipOverflow && (ancEffW?.bound === 0 || ancEffH?.bound === 0);
        if (st.offscreen) offscreenAncestor = true;
        if (!unhookedHiddenSingleImgAncestor && (st.hidden || ancCollapsed)) {
          const ancHasHook = Boolean(String(getAncAttr("class") || cur.className || "").trim() || String(getAncAttr("id") || cur.id || "").trim());
          if (!ancHasHook) {
            const hasText = Boolean(String(cur.textContent || "").trim());
            if (!hasText && countDescendantImgs(cur) === 1) {
              unhookedHiddenSingleImgAncestor = true;
            }
          }
        }
      }
      cur = cur.parentElement || cur.parentNode || null;
    }
    return { insideLink, offscreenAncestor, unhookedHiddenSingleImgAncestor };
  }

  function isRemoteTrackingPixelByAttrs(getAttr, hasAttr, ctx = null) {
    const candidates = collectRemoteCandidateUrls(getAttr);
    if (!candidates.length) return false;
    if (hasAttr("data-tracking") || candidates.some((c) => isKnownOpenTrackerUrl(c.url))) return true;

    const st = inspectInlineStyle(getAttr("style"));
    const effWDim = resolveAxisDim(st.rawW || parseHtmlDim(getAttr("width")), st.minW, st.maxW);
    const effHDim = resolveAxisDim(st.rawH || parseHtmlDim(getAttr("height")), st.minH, st.maxH);
    const effW = effWDim ? effWDim.bound : null;
    const effH = effHDim ? effHDim.bound : null;
    const hasLarge = effW === 2 || effH === 2;
    const hasHook = Boolean(String(getAttr("class") || "").trim() || String(getAttr("id") || "").trim());
    const hasAlt = Boolean(String(getAttr("alt") || "").trim());
    const insideLink = Boolean(ctx?.insideLink);

    if ((effW === 0 || effW === 1) && (effH === 0 || effH === 1)) return true;

    // Off-screen positioning: strip even with class/id (e.g. QQ Mail countKv),
    // while protecting explicit large images, alt-labeled images, and linked images.
    if (st.offscreen && !hasLarge && !hasAlt && !insideLink) return true;

    // Existing cssHidden || zeroAxis guardrail (preserves dark-mode & responsive swaps).
    if ((st.hidden || effW === 0 || effH === 0) && !hasLarge && !hasHook && !hasAlt) return true;

    // Single-axis 1px with unset other axis (preserves 1x45 / 700x1 spacers).
    if (((effW === 1 && effH === null) || (effH === 1 && effW === null)) && !hasHook && !hasAlt && !insideLink) return true;

    // Webpower / Dmartech /x/p or /x/p/ beacons (<= 5x5 or unset, non-empty query).
    const isWebpower = candidates.some((c) => (c.path === "/x/p" || c.path === "/x/p/") && c.query.trim().length > 0);
    const dimsUnsetOrLe5 = (!effWDim || (effWDim.px != null && effWDim.px <= 5))
      && (!effHDim || (effHDim.px != null && effHDim.px <= 5));
    if (isWebpower && dimsUnsetOrLe5 && !hasAlt && !insideLink) return true;

    // Non-image .html/.htm endpoint on <img> (preserves .aspx/.do/.jsp dynamic images).
    const primaryPath = candidates[0].path;
    if ((primaryPath.endsWith(".html") || primaryPath.endsWith(".htm")) && !hasLarge && !hasHook && !hasAlt && !insideLink) return true;

    // Ancestor heuristics (when DOM context is provided).
    if (ctx?.offscreenAncestor && !hasLarge && !hasAlt && !insideLink) return true;
    if (ctx?.unhookedHiddenSingleImgAncestor && !hasHook && !hasAlt && !insideLink) {
      const isTiny3x1 = effWDim?.px != null && effHDim?.px != null
        && effWDim.px <= 3 && effHDim.px <= 3
        && (effWDim.px <= 1 || effHDim.px <= 1);
      if (!hasLarge || isTiny3x1) return true;
    }

    return false;
  }

  function isRemoteTrackingPixelImg(img) {
    if (!img) return false;
    const getAttr = (name) => {
      if (typeof img.getAttribute === "function") {
        const v = img.getAttribute(name);
        if (v != null && v !== "") return v;
      }
      if (name === "src") return img.src || "";
      if (name === "srcset") return img.srcset || "";
      if (name === "data-mp-remote-src") return img.dataset?.mpRemoteSrc || "";
      if (name === "data-src") return img.dataset?.src || "";
      if (name === "data-original") return img.dataset?.original || "";
      if (name === "alt") return img.alt || "";
      if (name === "class") return img.className || "";
      if (name === "id") return img.id || "";
      return "";
    };
    const hasAttr = (name) => typeof img.hasAttribute === "function"
      ? img.hasAttribute(name)
      : (name === "data-tracking" && img.dataset?.tracking !== undefined);
    return isRemoteTrackingPixelByAttrs(getAttr, hasAttr, inspectElementAncestors(img));
  }

  function decodeHtmlEntities(str) {
    return String(str || "").replace(/&(?:#x([0-9a-f]+)|#(\d+)|(amp|quot|apos|lt|gt));/gi, (m, hex, dec, named) => {
      if (hex) {
        const cp = parseInt(hex, 16);
        return cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : m;
      }
      if (dec) {
        const cp = parseInt(dec, 10);
        return cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : m;
      }
      switch (named.toLowerCase()) {
        case "amp": return "&";
        case "quot": return '"';
        case "apos": return "'";
        case "lt": return "<";
        case "gt": return ">";
        default: return m;
      }
    });
  }

  function rewriteCssUrls(source, { normalizeProtocolRelative = false } = {}) {
    const input = String(source || "");
    if (!input || !/url|\\75|\\55|\\72|\\52|\\6c|\\4c/i.test(input)) return input;
    let out = "";
    let quote = "";
    let i = 0;
    while (i < input.length) {
      const ch = input[i];
      if (!quote && ch === "/" && input[i + 1] === "*") {
        const end = input.indexOf("*/", i + 2);
        const next = end >= 0 ? end + 2 : input.length;
        out += input.slice(i, next);
        i = next;
        continue;
      }
      if (quote) {
        if (ch === "\\" && i + 1 < input.length) {
          out += input.slice(i, i + 2);
          i += 2;
          continue;
        }
        if (ch === quote) quote = "";
        out += ch;
        i++;
        continue;
      }
      if (ch === '"' || ch === "'") {
        quote = ch;
        out += ch;
        i++;
        continue;
      }
      if (!i || !/[a-z0-9_-]/i.test(input[i - 1])) {
        const fnMatch = /^((?:[a-z_-]|\\[0-9a-f]{1,6}(?:\r\n|[\t\n\r\f ])?|\\[^\r\n\f])+)\s*\(/i.exec(input.slice(i));
        if (fnMatch && decodeCss(fnMatch[1]).toLowerCase() === "url") {
          const rest = input.slice(i + fnMatch[0].length);
          const argMatch = /^\s*(?:"((?:\\.|[^"\\\r\n])*)"|'((?:\\.|[^'\\\r\n])*)'|([^)'"\s]*))\s*\)/.exec(rest);
          if (argMatch) {
            const rawDq = argMatch[1];
            const rawSq = argMatch[2];
            const rawBare = argMatch[3];
            const decodedInner = decodeCss(rawDq ?? rawSq ?? rawBare ?? "").trim();
            const fullLen = fnMatch[0].length + argMatch[0].length;
            if (isKnownOpenTrackerUrl(decodedInner)) {
              out += "none";
            } else if (normalizeProtocolRelative && decodedInner.startsWith("//") && !decodedInner.startsWith("///") && decodedInner.length > 2) {
              if (rawDq !== undefined) out += `url("https:${rawDq.trim()}")`;
              else if (rawSq !== undefined) out += `url('https:${rawSq.trim()}')`;
              else out += `url(https:${rawBare.trim()})`;
            } else {
              out += input.slice(i, i + fullLen);
            }
            i += fullLen;
            continue;
          }
        }
      }
      out += ch;
      i++;
    }
    return out;
  }

  function stripRemoteTrackingPixelsHtml(html) {
    const source = String(html || "");
    if (!source || (!/<img\b/i.test(source) && !/<style\b/i.test(source))) return source;
    let anchorDepth = 0;
    return source.replace(
      /<!--[\s\S]*?(?:-->|$)|(<style\b(?:[^>"']|"[^"]*"|'[^']*')*>)([\s\S]*?)(<\/style\s*>)|<(\/?)a(?=[\s/>])(?:[^>"']|"[^"]*"|'[^']*')*>|<img\b(?:[^>"']|"[^"]*"|'[^']*')*>/gi,
      (match, styleOpen, styleBody, styleClose, aClose) => {
        if (match.startsWith("<!--")) return match;
        if (styleOpen) return styleOpen + rewriteCssUrls(styleBody) + styleClose;
        if (aClose !== undefined) {
          if (aClose === "/") anchorDepth = Math.max(0, anchorDepth - 1);
          else if (!match.endsWith("/>")) anchorDepth++;
          return match;
        }
        const attrs = new Map();
        const present = new Set();
        const re = /([a-zA-Z_:][\w:.-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
        let m;
        let first = true;
        while ((m = re.exec(match)) !== null) {
          if (first) { first = false; continue; }
          const key = m[1].toLowerCase();
          present.add(key);
          const val = decodeHtmlEntities(m[2] ?? m[3] ?? m[4] ?? "");
          if (!attrs.has(key)) attrs.set(key, val);
        }
        return isRemoteTrackingPixelByAttrs((k) => attrs.get(k) || "", (k) => present.has(k), { insideLink: anchorDepth > 0 }) ? "" : match;
      }
    );
  }

  function normalizeUrl(value) {
    const url = String(value || "").trim();
    if (/^\/\/[^/\\?#\s\u0000-\u0020\u007f<>"']/.test(url)) return "https:" + url;
    return url;
  }

  function safeUrl(value, image) {
    const url = String(value || "").trim();
    // Reject controls instead of letting a browser normalize an obfuscated scheme.
    if (!url || /[\u0000-\u0020\u007f<>"'\\]/.test(url)) return false;
    if (/^(?:https?:)?\/\//i.test(url)) return Boolean(parseRemoteHttpUrl(url));
    if (image) {
      return /^cid:[^<>"']+$/i.test(url) || /^data:image\/(?:png|jpe?g|gif|webp|bmp|x-bmp|x-ms-bmp|ico|x-icon|vnd\.microsoft\.icon|avif)(?:;[a-z0-9._=-]+)*;base64,[a-z0-9+/=]+$/i.test(url);
    }
    return /^(?:mailto:|tel:|#)/i.test(url);
  }

  function decodeCss(value) {
    return value.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\\([0-9a-f]{1,6})(?:\r\n|[\t\n\r\f ])?|\\([^\r\n\f])/gi, (_, hex, char) => {
      const point = hex ? parseInt(hex, 16) : 0;
      return hex ? (point > 0 && point <= 0x10ffff ? String.fromCodePoint(point) : "\ufffd") : char;
    });
  }

  // CSS separators inside strings, selectors or functions are not separators.
  function splitTopLevel(source, delimiter) {
    const parts = [];
    let start = 0, quote = "", round = 0, square = 0, braces = 0;
    for (let i = 0; i < source.length; i++) {
      const c = source[i];
      if (c === "\\") { i++; continue; }
      if (quote) { if (c === quote) quote = ""; continue; }
      if (c === '"' || c === "'") { quote = c; continue; }
      if (c === "(") round++;
      else if (c === ")") round--;
      else if (c === "[") square++;
      else if (c === "]") square--;
      else if (c === "{") braces++;
      else if (c === "}") braces--;
      else if (c === delimiter && !round && !square && !braces) { parts.push(source.slice(start, i)); start = i + 1; }
    }
    parts.push(source.slice(start));
    return parts;
  }

  function safeCssValue(value) {
    const decoded = decodeCss(value);
    if (/[<>\u0000]|(?:expression|javascript|vbscript)\s*[:(]|@import|@charset/i.test(decoded)) return false;
    // URL parsing is deliberately conservative; exotic/escaped quoted URLs can
    // lose a background, but must never turn into a new executable URL.
    const urls = [...decoded.matchAll(/url\s*\(\s*(?:"([^"\r\n]*)"|'([^'\r\n]*)'|([^)'"\s]*))\s*\)/gi)];
    if ((decoded.match(/url\s*\(/gi) || []).length !== urls.length) return false;
    return urls.every((match) => safeUrl(match[1] ?? match[2] ?? match[3], true));
  }

  function sanitizeDeclarations(source) {
    return splitTopLevel(source, ";").filter((part) => {
      const colon = part.indexOf(":");
      if (colon < 1) return false;
      const property = decodeCss(part.slice(0, colon)).trim().toLowerCase();
      return /^-?[a-z][a-z-]*$/.test(property) && !/^(?:behavior|-moz-binding)$/.test(property) && safeCssValue(part.slice(colon + 1));
    }).map((part) => {
      const colon = part.indexOf(":");
      return part.slice(0, colon + 1) + rewriteCssUrls(part.slice(colon + 1), { normalizeProtocolRelative: true });
    }).join(";");
  }

  function scopedSelector(selector) {
    const value = selector.trim();
    if (!value || /[<>@\\]/.test(value)) return "";
    // The quote wrapper carries the original body's class/style attributes.
    // Collapse document roots to that wrapper; all other selectors stay inside it.
    const roots = value.replace(/^(?:html\s*(?:>\s*)?)?(?:body|:root)(?=[\s.#[:>+~]|$)/i, SCOPE)
      .replace(/^html(?=[\s.#[:>+~]|$)/i, SCOPE);
    return roots.startsWith(SCOPE) ? roots : SCOPE + " " + value;
  }

  function sanitizeCss(source, inline = false, nesting = 0) {
    const input = String(source || "");
    if (input.length > MAX_CSS_LENGTH || nesting >= MAX_CSS_DEPTH) return "";
    const css = input.replace(/\/\*[\s\S]*?\*\//g, "");
    if (inline) return sanitizeDeclarations(css);
    let out = "", start = 0, quote = "", depth = 0, open = -1, round = 0;
    for (let i = 0; i < css.length; i++) {
      const c = css[i];
      if (c === "\\") { i++; continue; }
      if (quote) { if (c === quote) quote = ""; continue; }
      if (c === '"' || c === "'") { quote = c; continue; }
      if (c === "(") round++;
      else if (c === ")") round--;
      if (round) continue;
      if (c === ";" && !depth) { start = i + 1; continue; } // No @import or other external rules.
      if (c === "{") { if (!depth) open = i; depth++; }
      if (c !== "}" || !depth || --depth) continue;
      const selector = css.slice(start, open).trim(), body = css.slice(open + 1, i);
      if (/^@(media|supports)\b/i.test(selector) && !/[<>\\]/.test(selector)) {
        let outSelector = selector;
        if (/^@media\b/i.test(selector)) {
          const filtered = filterDarkMediaQueryList(selector.slice(6));
          if (filtered.kind === "drop") { start = i + 1; continue; }
          if (filtered.kind === "filtered") outSelector = "@media " + filtered.value;
        }
        const nested = sanitizeCss(body, false, nesting + 1);
        if (nested) out += outSelector + " { " + nested + " }";
      } else if (!selector.startsWith("@")) {
        const selectors = splitTopLevel(selector, ",").map(scopedSelector).filter(Boolean);
        const declarations = sanitizeDeclarations(body);
        if (selectors.length && declarations.trim()) out += selectors.join(", ") + " {" + declarations + "}";
      }
      start = i + 1;
    }
    return out;
  }

  // A media restriction belongs to the whole stylesheet. Losing it during
  // attribute cleanup would apply conditional rules to every recipient.
  function sanitizeStyleBlock(source, media) {
    const raw = String(media || "");
    if (raw.length > MAX_CSS_LENGTH || /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(raw)) return null;
    const filtered = filterDarkMediaQueryList(raw);
    if (filtered.kind === "drop") return null;
    const css = sanitizeCss(source);
    if (!css) return null;
    return { css, media: (filtered.value ?? raw).trim().replace(/\s+/g, " ") };
  }

  function cidFromUrl(value) {
    if (!/^cid:/i.test(value) || !safeUrl(value, true)) return null;
    try { return decodeURIComponent(value.slice(4)); } catch (_) { return value.slice(4); }
  }

  function cssCids(css) {
    const cids = [];
    const source = String(css || "").replace(/\/\*[\s\S]*?\*\//g, "");
    let quote = "";
    for (let i = 0; i < source.length; i++) {
      const char = source[i];
      // Preserve escapes while finding string boundaries; decoding \" first
      // would make ordinary quoted content look like an actual URL function.
      if (quote) {
        if (char === "\\") i++;
        else if (char === quote) quote = "";
        continue;
      }
      if (char === '"' || char === "'") { quote = char; continue; }
      if (i && /[a-z0-9_-]/i.test(source[i - 1])) continue;
      const functionName = source.slice(i).match(/^((?:[a-z_-]|\\[0-9a-f]{1,6}(?:\r\n|[\t\n\r\f ])?|\\[^\r\n\f])+)\s*\(/i);
      if (!functionName || decodeCss(functionName[1]).toLowerCase() !== "url") continue;
      const args = source.slice(i + functionName[0].length).match(/^\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|([^)'"\s]*))\s*\)/);
      if (!args) continue;
      const cid = cidFromUrl(decodeCss(args[1] ?? args[2] ?? args[3]));
      if (cid) cids.push(cid);
      i += functionName[0].length + args[0].length - 1;
    }
    return cids;
  }

  function inertSource(source) {
    // A template fragment ignores the real <body> tag and its attributes. Keep
    // them on an inert marker instead, without touching CSS/text/quoted values.
    let rawTag = "";
    return source.replace(/<!--[\s\S]*?(?:-->|$)|<(\/?)([a-zA-Z][\w:-]*)(?=[\s/>])(?:[^>"']|"[^"]*"|'[^']*')*>/g, (tag, closing, name) => {
      if (!name) return tag;
      const lower = name.toLowerCase();
      if (rawTag) { if (closing && lower === rawTag) rawTag = ""; return tag; }
      if (!closing && /^(?:script|style|textarea|title|xmp|iframe|noembed|noframes|plaintext)$/.test(lower)) rawTag = lower;
      return lower === "body" ? tag.replace(/^(<\/?)body/i, "$1mailpulse-body") : tag;
    });
  }

  function sanitizeHtml(source) {
    if (typeof root.DOMParser !== "function") return null;
    // Parsing real mail directly with DOMParser may fetch img/iframe URLs.
    // Template contents belong to an inert document and never enter the app DOM.
    const emptyDoc = new root.DOMParser().parseFromString("", "text/html");
    const template = emptyDoc.createElement("template");
    template.innerHTML = inertSource(source);
    const fragment = template.content;
    const doc = fragment.ownerDocument;
    // Conditional comments can contain alternate HTML in older mail clients.
    // Remove them rather than forwarding markup that never reached sanitization.
    const comments = [], walker = doc.createTreeWalker(fragment, 128);
    while (walker.nextNode()) comments.push(walker.currentNode);
    for (const comment of comments) comment.remove();
    const allowed = new Set("a abbr address article aside b bdi bdo blockquote br caption center cite code col colgroup dd del details div dl dt em figcaption figure font footer h1 h2 h3 h4 h5 h6 header hr i img ins kbd label li main mark nav ol p pre q rp rt ruby s samp section small span strike strong sub summary sup table tbody td tfoot th thead time tr tt u ul var wbr style".split(" "));
    const remove = new Set("title script noscript iframe frame frameset object embed applet form input button textarea select option optgroup link meta base svg math canvas audio video source track template".split(" "));
    const attrs = new Set("class id style title lang dir align valign width height bgcolor color face size border cellpadding cellspacing colspan rowspan background alt src href name start type reversed value datetime cite".split(" "));
    const cids = new Set();
    // Avoid passing every child as a function argument: a large flat message
    // can exceed the engine's argument/stack limit even without deep nesting.
    const unwrap = (element) => {
      const children = doc.createDocumentFragment();
      while (element.firstChild) children.appendChild(element.firstChild);
      element.replaceWith(children);
    };
    const sanitizeElement = (element) => {
      for (const attr of [...element.attributes]) {
        const key = attr.name.toLowerCase();
        if (!attrs.has(key)) { element.removeAttribute(attr.name); continue; }
        if (key === "style") {
          const style = sanitizeCss(attr.value, true);
          if (style) element.setAttribute("style", style); else element.removeAttribute("style");
        } else if (key === "src" || key === "background") {
          if ((key === "src" && element.localName !== "img") || !safeUrl(attr.value, true)) element.removeAttribute(attr.name);
          else if (key === "background" && isKnownOpenTrackerUrl(attr.value)) element.removeAttribute(attr.name);
          else element.setAttribute(attr.name, normalizeUrl(attr.value));
        } else if ((key === "href" || key === "cite") && !safeUrl(attr.value, false)) {
          element.removeAttribute(attr.name);
        } else if (key === "href" || key === "cite") {
          element.setAttribute(attr.name, normalizeUrl(attr.value));
        }
      }
      if (element.localName === "a" && element.hasAttribute("href")) {
        element.setAttribute("target", "_blank");
        element.setAttribute("rel", "noopener noreferrer");
      }
    };
    const pixelsToRemove = [];
    for (const element of [...fragment.querySelectorAll("*")]) {
      if (!fragment.contains(element)) continue;
      if (remove.has(element.localName) || element.namespaceURI !== "http://www.w3.org/1999/xhtml") { element.remove(); continue; }
      if (element.localName === "img" && isRemoteTrackingPixelImg(element)) { pixelsToRemove.push(element); continue; }
      if (!allowed.has(element.localName) && element.localName !== "mailpulse-body") { unwrap(element); continue; }
      if (element.localName === "style") {
        const block = sanitizeStyleBlock(element.textContent, element.getAttribute("media"));
        if (!block) { element.remove(); continue; }
        // Match the reader: only media is needed on a sanitized stylesheet.
        for (const attr of [...element.attributes]) element.removeAttribute(attr.name);
        if (block.media) element.setAttribute("media", block.media);
        element.textContent = block.css;
      } else {
        sanitizeElement(element);
      }
    }
    for (const pixel of pixelsToRemove) pixel.remove();
    const originalBody = fragment.querySelector("mailpulse-body");
    const wrapper = doc.createElement("div");
    for (const attr of [...(originalBody?.attributes || [])]) wrapper.setAttribute(attr.name, attr.value);
    wrapper.classList.add("mailpulse-original");
    // Legacy body backgrounds otherwise stop rendering when body becomes a div.
    const background = wrapper.getAttribute("background");
    if (background && !wrapper.style.backgroundImage) wrapper.style.backgroundImage = `url("${background}")`;
    const bgcolor = wrapper.getAttribute("bgcolor");
    if (bgcolor && !wrapper.style.backgroundColor && safeCssValue(bgcolor)) wrapper.style.backgroundColor = bgcolor;
    wrapper.appendChild(fragment);
    for (const body of wrapper.querySelectorAll("mailpulse-body")) unwrap(body);
    for (const element of [wrapper, ...wrapper.querySelectorAll("*")]) {
      for (const attr of ["src", "background"]) {
        const cid = cidFromUrl(element.getAttribute(attr) || "");
        if (cid) cids.add(cid);
      }
      for (const cid of cssCids(element.getAttribute("style") || "")) cids.add(cid);
      if (element.localName === "style") for (const cid of cssCids(element.textContent)) cids.add(cid);
    }
    // Text is used only if the message did not supply a text/plain alternative.
    const plain = wrapper.cloneNode(true);
    for (const style of plain.querySelectorAll("style")) style.remove();
    for (const br of plain.querySelectorAll("br")) br.replaceWith("\n");
    for (const block of plain.querySelectorAll("p,div,tr,li,blockquote,h1,h2,h3,h4,h5,h6")) block.append("\n");
    return { html: wrapper.outerHTML, text: normalize(plain.textContent).trim(), cids: [...cids] };
  }

  function createQuote({ html = "", text = "", header = "" } = {}) {
    let clean = null, notice = "";
    if (html) {
      try { clean = sanitizeHtml(String(html)); }
      catch (_) { notice = text ? "原邮件格式无法保留，已改为纯文本引用。" : "原邮件格式无法保留，未附加原文；请检查后再发送。"; }
    }
    const plain = normalize(text || clean?.text || "");
    return {
      html: clean?.html || `<div class="mailpulse-original" style="white-space:normal">${textHtml(plain)}</div>`,
      text: plain,
      header: normalize(header),
      rich: !!clean,
      cids: clean?.cids || [],
      notice,
    };
  }

  /**
   * Outgoing text and HTML bodies. `replyHtml` is the rich editor's content;
   * without it the typed text is escaped into HTML (only when the quote is rich).
   */
  function composeBody(reply, quote, replyHtml) {
    const body = normalize(reply);
    const font = "font:14px/1.6 -apple-system,'PingFang SC','Segoe UI','Microsoft YaHei',Arial,sans-serif";
    const doc = (inner) => `<!doctype html><html><head><meta charset="utf-8"></head><body>${inner}</body></html>`;
    const typed = replyHtml != null ? replyHtml : textHtml(body);
    if (!quote) {
      return { body, htmlBody: replyHtml != null ? doc(`<div style="${font}">${typed}</div>`) : null };
    }
    const quoted = normalize(quote.text).split("\n").map((line) => "> " + line).join("\n");
    const result = { body: body + "\n\n" + normalize(quote.header) + "\n" + quoted, htmlBody: null };
    if (quote.rich || replyHtml != null) {
      const original = quote.rich ? quote.html : `<div style="white-space:pre-wrap">${textHtml(quote.text)}</div>`;
      result.htmlBody = doc(
        `<div style="${font};white-space:normal">${typed}</div>` +
        `<div style="margin-top:20px;${font}">${textHtml(quote.header)}</div>` +
        `<blockquote style="margin:8px 0 0;padding-left:12px;border-left:2px solid #ddd">${original}</blockquote>`);
    }
    return result;
  }

  const MAX_MEDIA_EVAL_DEPTH = 16;

  function stripCssComments(source) {
    const s = String(source || "");
    let out = "", i = 0, quote = "";
    while (i < s.length) {
      const c = s[i];
      if (c === "\\" && i + 1 < s.length) { out += s.slice(i, i + 2); i += 2; continue; }
      if (quote) {
        out += c;
        if (c === quote) quote = "";
        i++;
        continue;
      }
      if (c === '"' || c === "'") { quote = c; out += c; i++; continue; }
      if (c === "/" && s[i + 1] === "*") {
        const end = s.indexOf("*/", i + 2);
        if (end < 0) break;
        out += " ";
        i = end + 2;
        continue;
      }
      out += c;
      i++;
    }
    return out;
  }

  function splitMediaCommas(source) {
    const s = String(source || "");
    const parts = [];
    let start = 0, depth = 0, quote = "";
    for (let i = 0; i < s.length; i++) {
      const c = s[i];
      if (c === "\\" && i + 1 < s.length) { i++; continue; }
      if (quote) { if (c === quote) quote = ""; continue; }
      if (c === '"' || c === "'") { quote = c; continue; }
      if (c === "(") depth++;
      else if (c === ")") depth = Math.max(0, depth - 1);
      else if (c === "," && depth === 0) {
        parts.push(s.slice(start, i));
        start = i + 1;
      }
    }
    parts.push(s.slice(start));
    return parts;
  }

  function tokenizeMediaTopLevel(input) {
    const s = String(input || "");
    const tokens = [];
    let i = 0;
    while (i < s.length) {
      while (i < s.length && /\s/.test(s[i])) i++;
      if (i >= s.length) break;
      if (s[i] === "(") {
        const open = i++;
        let depth = 1, quote = "";
        while (i < s.length && depth > 0) {
          const c = s[i];
          if (c === "\\" && i + 1 < s.length) { i += 2; continue; }
          if (quote) { if (c === quote) quote = ""; i++; continue; }
          if (c === '"' || c === "'") { quote = c; i++; continue; }
          if (c === "(") depth++;
          else if (c === ")") depth--;
          i++;
        }
        if (depth !== 0) return null;
        tokens.push({ type: "paren", inner: s.slice(open + 1, i - 1), start: open, end: i });
      } else if (s[i] === ")") {
        return null;
      } else {
        const start = i;
        let quote = "";
        while (i < s.length) {
          const c = s[i];
          if (c === "\\" && i + 1 < s.length) { i += 2; continue; }
          if (quote) { if (c === quote) quote = ""; i++; continue; }
          if (c === '"' || c === "'") { quote = c; i++; continue; }
          if (/\s/.test(c) || c === "(" || c === ")") break;
          i++;
        }
        tokens.push({ type: "word", value: s.slice(start, i), start, end: i });
      }
    }
    return tokens;
  }

  function isSingleBalancedParens(s) {
    const t = String(s || "").trim();
    if (!t.startsWith("(") || !t.endsWith(")")) return false;
    const toks = tokenizeMediaTopLevel(t);
    return !!toks && toks.length === 1 && toks[0].type === "paren";
  }

  function isDarkColorSchemeFeature(inner) {
    const t = String(inner || "").trim();
    if (t.includes("(") || t.includes(")")) return false;
    const colon = t.indexOf(":");
    if (colon < 0) return false;
    return t.slice(0, colon).trim().toLowerCase() === "prefers-color-scheme"
      && t.slice(colon + 1).trim().toLowerCase() === "dark";
  }

  function evalMediaParen(inner, depth) {
    if (depth > MAX_MEDIA_EVAL_DEPTH) return { kind: "unchanged" };
    if (isDarkColorSchemeFeature(inner)) return { kind: "false" };
    if (!inner.includes("(")) return { kind: "unchanged" };
    const sub = evalMediaCondition(inner, depth + 1);
    if (sub.kind === "simplified") {
      return { kind: "simplified", value: isSingleBalancedParens(sub.value) ? sub.value : `(${sub.value})` };
    }
    return sub;
  }

  function evalMediaCondition(raw, depth = 0) {
    if (depth > MAX_MEDIA_EVAL_DEPTH) return { kind: "unchanged" };
    const trimmed = String(raw || "").trim();
    if (!trimmed) return { kind: "unchanged" };
    const tokens = tokenizeMediaTopLevel(trimmed);
    if (!tokens || !tokens.length) return { kind: "unchanged" };

    if (tokens[0].type === "word" && tokens[0].value.toLowerCase() === "not") {
      const rest = trimmed.slice(tokens[0].end).trim();
      if (!rest) return { kind: "unchanged" };
      const sub = evalMediaCondition(rest, depth + 1);
      if (sub.kind === "false") return { kind: "true" };
      if (sub.kind === "true") return { kind: "false" };
      if (sub.kind === "simplified") return { kind: "simplified", value: `not ${sub.value}` };
      return { kind: "unchanged" };
    }

    const segments = [];
    let combinator = null; // true = and, false = or
    let segStart = -1, segEnd = 0;
    for (const tok of tokens) {
      if (tok.type === "word") {
        const lower = tok.value.toLowerCase();
        const isAnd = lower === "and";
        const isOr = lower === "or";
        if (isAnd || isOr) {
          if (combinator !== null && combinator !== isAnd) return { kind: "unchanged" };
          combinator = isAnd;
          if (segStart < 0) return { kind: "unchanged" };
          segments.push(trimmed.slice(segStart, segEnd).trim());
          segStart = -1;
          continue;
        }
      }
      if (segStart < 0) segStart = tok.start;
      segEnd = tok.end;
    }
    if (segStart < 0) return { kind: "unchanged" };
    segments.push(trimmed.slice(segStart, segEnd).trim());

    if (segments.length === 1) {
      if (tokens.length === 1 && tokens[0].type === "paren") return evalMediaParen(tokens[0].inner, depth + 1);
      return { kind: "unchanged" };
    }

    const isAnd = combinator !== false;
    if (isAnd) {
      const rebuilt = [];
      let simplified = false, allTrue = true;
      for (const seg of segments) {
        const res = evalMediaCondition(seg, depth + 1);
        if (res.kind === "false") return { kind: "false" };
        if (res.kind === "true") rebuilt.push(seg);
        else if (res.kind === "simplified") { allTrue = false; simplified = true; rebuilt.push(res.value); }
        else { allTrue = false; rebuilt.push(seg); }
      }
      if (simplified) return { kind: "simplified", value: rebuilt.join(" and ") };
      return allTrue ? { kind: "true" } : { kind: "unchanged" };
    }

    const kept = [];
    let changed = false, anyTrue = false;
    for (const seg of segments) {
      const res = evalMediaCondition(seg, depth + 1);
      if (res.kind === "false") { changed = true; continue; }
      if (res.kind === "true") { anyTrue = true; kept.push(seg); }
      else if (res.kind === "simplified") { changed = true; kept.push(res.value); }
      else kept.push(seg);
    }
    if (!kept.length) return { kind: "false" };
    if (changed) return { kind: "simplified", value: kept.join(" or ") };
    return anyTrue ? { kind: "true" } : { kind: "unchanged" };
  }

  function filterDarkMediaQueryList(raw) {
    const stripped = stripCssComments(raw);
    if (!/prefers-color-scheme/i.test(stripped)) return { kind: "unchanged" };
    const branches = splitMediaCommas(stripped);
    const kept = [];
    let changed = false;
    for (const branch of branches) {
      const trimmed = branch.trim();
      if (!trimmed) continue;
      const res = evalMediaCondition(trimmed, 0);
      if (res.kind === "false") { changed = true; continue; }
      if (res.kind === "simplified") { changed = true; kept.push(res.value); }
      else kept.push(trimmed);
    }
    if (!changed) return { kind: "unchanged" };
    if (!kept.length) return { kind: "drop" };
    return { kind: "filtered", value: kept.join(", ") };
  }

  function isCssIdentChar(c) {
    return /[A-Za-z0-9_-]/.test(c) || c.charCodeAt(0) >= 0x80;
  }

  function findMatchingBraceEnd(css, openBrace) {
    let i = openBrace, depth = 0, quote = "";
    while (i < css.length) {
      const c = css[i];
      if (c === "\\" && i + 1 < css.length) { i += 2; continue; }
      if (quote) { if (c === quote) quote = ""; i++; continue; }
      if (c === '"' || c === "'") { quote = c; i++; continue; }
      if (c === "/" && css[i + 1] === "*") {
        const end = css.indexOf("*/", i + 2);
        if (end < 0) return css.length;
        i = end + 2;
        continue;
      }
      if (c === "{") depth++;
      else if (c === "}") {
        depth = Math.max(0, depth - 1);
        if (depth === 0) return i + 1;
      }
      i++;
    }
    return css.length;
  }

  function stripDarkColorSchemeMediaCss(source) {
    const css = String(source || "");
    if (!/prefers-color-scheme/i.test(css)) return css;
    let out = "", copied = 0, i = 0, quote = "";
    while (i < css.length) {
      const c = css[i];
      if (c === "\\" && i + 1 < css.length) { i += 2; continue; }
      if (quote) { if (c === quote) quote = ""; i++; continue; }
      if (c === '"' || c === "'") { quote = c; i++; continue; }
      if (c === "/" && css[i + 1] === "*") {
        const end = css.indexOf("*/", i + 2);
        if (end < 0) break;
        i = end + 2;
        continue;
      }
      if (c === "@" && css.slice(i, i + 6).toLowerCase() === "@media"
        && (i + 6 === css.length || !isCssIdentChar(css[i + 6]))) {
        const preludeStart = i + 6;
        let j = preludeStart, pDepth = 0, pQuote = "", openBrace = -1;
        while (j < css.length) {
          const pc = css[j];
          if (pc === "\\" && j + 1 < css.length) { j += 2; continue; }
          if (pQuote) { if (pc === pQuote) pQuote = ""; j++; continue; }
          if (pc === '"' || pc === "'") { pQuote = pc; j++; continue; }
          if (pc === "/" && css[j + 1] === "*") {
            const end = css.indexOf("*/", j + 2);
            if (end < 0) { j = css.length; break; }
            j = end + 2;
            continue;
          }
          if (pc === "(") pDepth++;
          else if (pc === ")") pDepth = Math.max(0, pDepth - 1);
          else if (pc === "{" && pDepth === 0) { openBrace = j; break; }
          else if ((pc === ";" || pc === "}") && pDepth === 0) break;
          j++;
        }
        if (openBrace >= 0) {
          const filtered = filterDarkMediaQueryList(css.slice(preludeStart, openBrace));
          if (filtered.kind === "drop") {
            out += css.slice(copied, i);
            const blockEnd = findMatchingBraceEnd(css, openBrace);
            copied = blockEnd;
            i = blockEnd;
            continue;
          }
          if (filtered.kind === "filtered") {
            out += css.slice(copied, i) + "@media " + filtered.value + " {";
            copied = openBrace + 1;
            i = openBrace + 1;
            continue;
          }
          i = openBrace + 1;
          continue;
        }
        // Malformed/unclosed @media prelude: advance past j in O(N) linear time.
        i = j < css.length ? j + 1 : j;
        continue;
      }
      i++;
    }
    out += css.slice(copied);
    return out;
  }

  function decodeBasicHtmlAttr(s) {
    return String(s || "").replace(/&(amp|lt|gt|quot|#34|#39|apos);/gi, (m, k) => ({
      amp: "&", lt: "<", gt: ">", quot: '"', "#34": '"', "#39": "'", apos: "'",
    })[k.toLowerCase()] || m);
  }

  function escapeHtmlAttr(s) {
    return String(s || "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  }

  function neutralizeDarkColorSchemeMedia(html) {
    const input = String(html || "");
    if (!/prefers-color-scheme/i.test(input)) return input;
    return input.replace(/(<style\b([^>]*)>)([\s\S]*?)(<\/style>)/gi, (_m, openTag, attrs, css, closeTag) => {
      let nextOpen = openTag;
      if (attrs && /\bmedia\b/i.test(attrs)) {
        let dropStyle = false;
        const nextAttrs = attrs.replace(/(\bmedia\s*=\s*)(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))/i, (full, prefix, dq, sq, uq) => {
          const rawMedia = decodeBasicHtmlAttr(dq ?? sq ?? uq ?? "");
          const filtered = filterDarkMediaQueryList(rawMedia);
          if (filtered.kind === "drop") { dropStyle = true; return ""; }
          if (filtered.kind === "filtered") return `${prefix}"${escapeHtmlAttr(filtered.value)}"`;
          return full;
        });
        if (dropStyle) return "";
        nextOpen = `<style${nextAttrs}>`;
      }
      return nextOpen + stripDarkColorSchemeMediaCss(css) + closeTag;
    });
  }

  function previewDocument(quote, { allowRemoteImages = false } = {}) {
    const remote = allowRemoteImages ? " https: http:" : "";
    const csp = `default-src 'none'; script-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'; font-src data:; img-src data: cid:${remote}`;
    const safeHtml = neutralizeDarkColorSchemeMedia(quote.html);
    // Keep table columns wide enough for whole words, just as in the reader.
    return `<!doctype html><html><head><meta charset="utf-8"><meta name="color-scheme" content="light only"><meta http-equiv="Content-Security-Policy" content="${csp}"><style>:root{color-scheme:light only}html,body{margin:0;background:#fafafc;color:#1d1d1f}@media (prefers-color-scheme: dark){html,body{background:#fafaf9}}body{box-sizing:border-box;padding:12px 14px;font:14px/1.6 -apple-system,"PingFang SC","Hiragino Sans GB","Segoe UI","Microsoft YaHei",Arial,sans-serif;overflow-wrap:break-word}img{max-width:100%}img:where([data-mailbeacon-loaded]){height:auto}pre{white-space:pre-wrap}::-webkit-scrollbar{width:8px;height:8px}::-webkit-scrollbar-thumb{background:rgba(128,128,128,.28);border-radius:8px;border:2px solid transparent;background-clip:content-box}::-webkit-scrollbar-thumb:hover{background:rgba(128,128,128,.48)}::-webkit-scrollbar-track{background:transparent}</style></head><body>${safeHtml}</body></html>`;
  }

  const api = {
    createQuote,
    composeBody,
    previewDocument,
    sanitizeHtml,
    sanitizeCss,
    sanitizeStyleBlock,
    safeUrl,
    normalizeUrl,
    cssCids,
    inertSource,
    normalizeRemoteImageUrl,
    isKnownOpenTrackerUrl,
    isRemoteTrackingPixelByAttrs,
    isRemoteTrackingPixelImg,
    stripRemoteTrackingPixelsHtml,
    filterDarkMediaQueryList,
    stripDarkColorSchemeMediaCss,
    neutralizeDarkColorSchemeMedia,
  };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else {
    root.MailBeaconQuote = api;
    // 兼容旧版调试脚本和已打开的草稿页面。
    root.MailPulseQuote = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : this);
