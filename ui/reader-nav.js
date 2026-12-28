/* Pure navigation and scroll decisions shared by the reader's Space shortcut. */
(function (root) {
  "use strict";

  const BOTTOM_TOLERANCE = 1;

  /** Entries represent visible list rows, including whole conversations. */
  function nextMailTarget(entries, currentIndex, { preferUnread = true } = {}) {
    if (!Array.isArray(entries) || !Number.isInteger(currentIndex) || currentIndex < 0 || currentIndex >= entries.length - 1) return null;
    const following = entries.slice(currentIndex + 1);
    const next = (preferUnread && following.find((entry) => entry.unread)) || following[0];
    const { accountId, folder, uid } = next.target;
    return { accountId, folder, uid };
  }

  function scrollRemaining(metrics) {
    if (!metrics) return 0;
    const { scrollTop, clientHeight, scrollHeight } = metrics;
    if (![scrollTop, clientHeight, scrollHeight].every(Number.isFinite)) return 0;
    return Math.max(0, scrollHeight - clientHeight - Math.max(0, scrollTop));
  }

  function shouldSpaceScrollFirst(metrics) {
    return scrollRemaining(metrics) > BOTTOM_TOLERANCE;
  }

  /** `top` is a signed scroll delta, not an absolute scroll position. */
  function spaceScrollPlan({ outer, inner, frameTop, frameBottom, viewportTop, viewportBottom }) {
    const outerRemaining = scrollRemaining(outer);
    const innerRemaining = scrollRemaining(inner);
    const hasViewport = Number.isFinite(viewportTop) && Number.isFinite(viewportBottom) && viewportBottom > viewportTop;
    const outerH = Number.isFinite(outer?.clientHeight) ? outer.clientHeight : 0;
    const height = hasViewport ? Math.min(outerH || Infinity, viewportBottom - viewportTop) : outerH;
    const page = Math.max(1, height * 0.9);

    if (innerRemaining > BOTTOM_TOLERANCE) {
      const hasGeometry = [frameTop, frameBottom, viewportTop, viewportBottom].every(Number.isFinite);
      if (hasGeometry && frameBottom <= viewportTop) {
        // A wheel/trackpad may have moved beyond the iframe. Reveal it again
        // before advancing any text hidden above the reading viewport.
        const outerTop = Number.isFinite(outer?.scrollTop) ? Math.max(0, outer.scrollTop) : 0;
        return { target: "outer", top: Math.max(-outerTop, frameBottom - viewportBottom) };
      }
      // First reveal the iframe's visible end. Crossing it would skip body
      // content still hidden inside the iframe before reaching the footer.
      const untilFrameEnd = Number.isFinite(frameBottom) && Number.isFinite(viewportBottom)
        ? frameBottom - viewportBottom
        : outerRemaining;
      if (untilFrameEnd > BOTTOM_TOLERANCE && outerRemaining > BOTTOM_TOLERANCE) {
        return { target: "outer", top: Math.min(page, outerRemaining, untilFrameEnd) };
      }
      // A wheel/trackpad may also leave only part of the iframe on screen.
      // Page by that visible intersection so no unseen lines are skipped.
      const visibleHeight = hasGeometry
        ? Math.max(0, Math.min(frameBottom, viewportBottom) - Math.max(frameTop, viewportTop))
        : height;
      if (hasGeometry && visibleHeight === 0) return { target: "outer", top: 0 };
      return { target: "inner", top: Math.min(Math.max(1, visibleHeight * 0.9), innerRemaining) };
    }

    return outerRemaining > BOTTOM_TOLERANCE
      ? { target: "outer", top: Math.min(page, outerRemaining) }
      : null;
  }

  function spaceBackwardPlan({ outer, inner, frameTop, frameBottom, viewportTop, viewportBottom }) {
    const outerTop = Number.isFinite(outer?.scrollTop) ? Math.max(0, outer.scrollTop) : 0;
    const innerTop = Number.isFinite(inner?.scrollTop) ? Math.max(0, inner.scrollTop) : 0;
    const hasViewport = Number.isFinite(viewportTop) && Number.isFinite(viewportBottom) && viewportBottom > viewportTop;
    const outerH = Number.isFinite(outer?.clientHeight) ? outer.clientHeight : 0;
    const height = hasViewport ? Math.min(outerH || Infinity, viewportBottom - viewportTop) : outerH;
    const page = Math.max(1, height * 0.9);

    if (innerTop > BOTTOM_TOLERANCE) {
      const hasGeometry = [frameTop, frameBottom, viewportTop, viewportBottom].every(Number.isFinite);
      if (hasGeometry && viewportBottom - frameBottom > BOTTOM_TOLERANCE && outerTop > BOTTOM_TOLERANCE) {
        return { target: "outer", top: -Math.min(page, outerTop, viewportBottom - frameBottom) };
      }
      const visibleHeight = hasGeometry
        ? Math.max(0, Math.min(frameBottom, viewportBottom) - Math.max(frameTop, viewportTop))
        : height;
      if (hasGeometry && visibleHeight === 0) {
        return outerTop > BOTTOM_TOLERANCE ? { target: "outer", top: -Math.min(page, outerTop) } : null;
      }
      return { target: "inner", top: -Math.min(Math.max(1, visibleHeight * 0.9), innerTop) };
    }

    return outerTop > BOTTOM_TOLERANCE
      ? { target: "outer", top: -Math.min(page, outerTop) }
      : null;
  }

  function readerHintLabels({ canArchive, canReply }) {
    return [
      { key: "Space", label: "滚动 / 下一封", disabled: false },
      ...(canArchive ? [{ key: "E", label: "归档", disabled: false }] : []),
      { key: "S", label: "星标", disabled: false },
      ...(canReply ? [{ key: "R", label: "回复", disabled: false }] : []),
    ];
  }

  const TWO_LEVEL_SUFFIXES = new Set([
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "net.uk",
    "com.cn", "net.cn", "org.cn", "gov.cn", "edu.cn", "ac.cn",
    "com.hk", "org.hk", "edu.hk", "gov.hk", "net.hk",
    "com.tw", "org.tw", "edu.tw", "gov.tw", "net.tw",
    "co.jp", "ne.jp", "or.jp", "ac.jp", "go.jp",
    "com.au", "net.au", "org.au", "edu.au", "gov.au",
    "co.kr", "or.kr", "go.kr", "ac.kr",
    "com.sg", "edu.sg", "gov.sg", "org.sg",
    "co.nz", "org.nz", "govt.nz",
    "com.br", "org.br", "gov.br",
    "co.in", "org.in", "gov.in", "ac.in",
    "co.za", "org.za", "gov.za",
  ]);

  const FILE_EXTENSIONS = new Set([
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "csv", "txt", "rtf", "md",
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "dmg", "exe", "msi", "apk", "ipa",
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif", "svg", "heic",
    "mp3", "wav", "m4a", "mp4", "mov", "avi", "mkv", "eml", "ics", "vcf", "json", "xml",
  ]);

  const HIDDEN_CHARS = /[\u0000-\u001f\u007f\u200b-\u200f\u202a-\u202e\u2060\u2066-\u2069\ufeff]/g;

  function emptyLinkInfo() {
    return { show: false, href: "", protocol: "", domain: "", pathPreview: "", displayUrl: "", suspicious: false, warning: "" };
  }

  function safeDecode(value) {
    const raw = String(value || "");
    try {
      return decodeURIComponent(raw).replace(HIDDEN_CHARS, "");
    } catch {
      return raw.replace(/%[0-9a-fA-F]{2}/g, (m) => {
        try { return decodeURIComponent(m); } catch { return m; }
      }).replace(HIDDEN_CHARS, "");
    }
  }

  function isIpv4(host) {
    if (!/^\d{1,3}(?:\.\d{1,3}){3}$/.test(host)) return false;
    return host.split(".").every((part) => Number(part) <= 255);
  }

  function isIpLiteral(host) {
    const clean = String(host || "").trim().toLowerCase();
    if (!clean) return false;
    if (clean.startsWith("[") && clean.endsWith("]")) return true;
    if (clean.includes(":")) return true;
    return isIpv4(clean);
  }

  function hasPunycodeLabel(host) {
    return String(host || "")
      .toLowerCase()
      .split(".")
      .some((label) => label.startsWith("xn--"));
  }

  function registrableDomain(host) {
    const clean = String(host || "").trim().toLowerCase().replace(/\.$/, "");
    if (!clean || isIpLiteral(clean)) return clean;
    const labels = clean.split(".").filter(Boolean);
    if (labels.length <= 2) return labels.join(".");
    const tail2 = labels.slice(-2).join(".");
    if (TWO_LEVEL_SUFFIXES.has(tail2) && labels.length >= 3) {
      return labels.slice(-3).join(".");
    }
    return tail2;
  }

  function extractClaimedHost(visibleText) {
    const compact = String(visibleText || "").replace(HIDDEN_CHARS, "").trim();
    if (!compact || /\s/.test(compact)) return null;
    if (/^https?:\/\//i.test(compact) || /^\/\/[^/\\?#\s]/.test(compact)) {
      try {
        const parsed = new URL(compact.startsWith("//") ? "https:" + compact : compact);
        return parsed.hostname.toLowerCase().replace(/\.$/, "") || null;
      } catch {
        return null;
      }
    }
    if (compact.includes("@")) return null;
    const slash = compact.indexOf("/");
    const hostCandidate = (slash >= 0 ? compact.slice(0, slash) : compact).replace(/:\d+$/, "").replace(/\.$/, "");
    if (!hostCandidate) return null;
    if (isIpv4(hostCandidate)) return hostCandidate;
    const labels = hostCandidate.split(".");
    if (labels.length < 2) return null;
    if (!labels.every((l) => l.length > 0 && l.length <= 63 && /^[a-z0-9\u0080-\uffff-]+$/i.test(l) && !l.startsWith("-") && !l.endsWith("-"))) {
      return null;
    }
    const tld = labels[labels.length - 1].toLowerCase();
    if (!/^(?:[a-z]{2,24}|xn--[a-z0-9-]{2,59})$/i.test(tld)) return null;
    if (slash < 0 && !/^www\./i.test(hostCandidate) && FILE_EXTENSIONS.has(tld)) return null;
    try {
      return new URL("https://" + hostCandidate).hostname.toLowerCase().replace(/\.$/, "");
    } catch {
      return hostCandidate.toLowerCase();
    }
  }

  function truncateMiddle(text, maxLen = 72) {
    const str = String(text || "");
    if (str.length <= maxLen) return str;
    const head = Math.ceil((maxLen - 1) * 0.6);
    const tail = Math.max(8, maxLen - 1 - head);
    return `${str.slice(0, head)}…${str.slice(-tail)}`;
  }

  function inspectMailLink(href, visibleText = "") {
    const raw = String(href || "").replace(HIDDEN_CHARS, "").trim();
    if (!raw || raw.startsWith("#")) return emptyLinkInfo();
    if (/^(?:cid|javascript|vbscript|data|about|blob|file):/i.test(raw)) return emptyLinkInfo();

    if (/^mailto:/i.test(raw)) {
      const rest = raw.slice(7);
      const qIdx = rest.indexOf("?");
      const addr = safeDecode(qIdx >= 0 ? rest.slice(0, qIdx) : rest).trim();
      if (!addr) return emptyLinkInfo();
      const atIdx = addr.lastIndexOf("@");
      const domain = atIdx >= 0 ? addr.slice(atIdx + 1).toLowerCase() : addr;
      const textTrimmed = String(visibleText || "").replace(HIDDEN_CHARS, "").trim();
      const looksLikeOtherEmail = /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/.test(textTrimmed) && textTrimmed.toLowerCase() !== addr.toLowerCase();
      return {
        show: true,
        href: raw,
        protocol: "mailto:",
        domain,
        pathPreview: "",
        displayUrl: `mailto:${addr}`,
        suspicious: looksLikeOtherEmail,
        warning: looksLikeOtherEmail ? `实际发送至 ${addr}` : "",
      };
    }

    if (/^tel:/i.test(raw)) {
      const num = safeDecode(raw.slice(4)).trim();
      if (!num) return emptyLinkInfo();
      return {
        show: true,
        href: raw,
        protocol: "tel:",
        domain: num,
        pathPreview: "",
        displayUrl: `tel:${num}`,
        suspicious: false,
        warning: "",
      };
    }

    const normalized = /^\/\/[^/\\?#\s]/.test(raw) ? `https:${raw}` : raw;
    if (!/^https?:\/\//i.test(normalized)) return emptyLinkInfo();

    let parsed;
    try {
      parsed = new URL(normalized);
    } catch {
      return emptyLinkInfo();
    }
    const protocol = parsed.protocol.toLowerCase();
    const hostname = parsed.hostname.toLowerCase().replace(/\.$/, "");
    if (!hostname) return emptyLinkInfo();
    const defaultPort = (protocol === "https:" && parsed.port === "443") || (protocol === "http:" && parsed.port === "80");
    const domain = parsed.port && !defaultPort ? `${hostname}:${parsed.port}` : hostname;
    const rawRest = `${parsed.pathname || ""}${parsed.search || ""}${parsed.hash || ""}`;
    const decodedRest = rawRest === "/" ? "" : safeDecode(rawRest);
    const pathPreview = truncateMiddle(decodedRest, 72);
    const displayUrl = `${protocol}//${domain}${pathPreview}`;

    const ipHost = isIpLiteral(hostname);
    const punycode = hasPunycodeLabel(hostname);
    const claimedHost = extractClaimedHost(visibleText);
    const domainMismatch = !!claimedHost && registrableDomain(claimedHost) !== registrableDomain(hostname);
    const suspicious = ipHost || punycode || domainMismatch;
    const warning = suspicious ? `实际跳转至 ${domain}` : "";

    return {
      show: true,
      href: normalized,
      protocol,
      domain,
      pathPreview,
      displayUrl,
      suspicious,
      warning,
    };
  }

  const api = { nextMailTarget, shouldSpaceScrollFirst, spaceScrollPlan, spaceBackwardPlan, readerHintLabels, inspectMailLink };
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.MailBeaconReaderNav = api;
})(typeof window !== "undefined" ? window : globalThis);
