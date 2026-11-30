/* Recipient field helpers: quote-aware tokens, suggestion insertion, de-duplication. */
(function (root) {
  "use strict";

  const SEPARATORS = new Set([",", ";", "，", "；", "\n"]);

  /** Separator positions outside quoted names (same rules as the Rust side). */
  function separators(value) {
    const out = [];
    let quoted = false, escaped = false;
    for (let i = 0; i < value.length; i++) {
      const c = value[i];
      if (escaped) { escaped = false; continue; }
      if (c === "\\" && quoted) { escaped = true; continue; }
      if (c === '"') { quoted = !quoted; continue; }
      if (!quoted && SEPARATORS.has(c)) out.push(i);
    }
    return out;
  }

  function tokens(value) {
    const text = String(value || "");
    const cuts = separators(text);
    const out = [];
    let start = 0;
    for (const cut of [...cuts, text.length]) {
      const raw = text.slice(start, cut);
      if (raw.trim()) out.push(raw.trim());
      start = cut + 1;
    }
    return out;
  }

  /** The recipient being typed at `caret`: raw [start, end) and its trimmed text. */
  function currentToken(value, caret) {
    const text = String(value || "");
    let start = 0, end = text.length;
    for (const cut of separators(text)) {
      if (cut < caret) start = cut + 1;
      else { end = cut; break; }
    }
    return { start, end, text: text.slice(start, end).trim() };
  }

  function formatAddress(name, email) {
    const n = String(name || "").trim();
    if (!n) return email;
    if (/[,;<>@"():\\]/.test(n)) return `"${n.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}" <${email}>`;
    return `${n} <${email}>`;
  }

  const suggestionText = (s) => s.kind === "group" ? (s.members || []).join(", ") : formatAddress(s.name, s.email);

  /** Replace the token under the caret with `insertion`, followed by a separator. */
  function applySuggestion(value, caret, insertion) {
    const text = String(value || "");
    const token = currentToken(text, caret);
    let before = text.slice(0, token.start);
    const after = text.slice(token.end);
    if (before && !/\s$/.test(before)) before += " ";
    const hasNext = after.trim().length > 0;
    const next = before + insertion + (hasNext ? after : ", ");
    return { value: next, caret: before.length + insertion.length + (hasNext ? 0 : 2) };
  }

  function emailOf(token) {
    const match = /<([^<>]+)>\s*$/.exec(token);
    return (match ? match[1] : token).trim();
  }

  /** Append addresses that are not already in the field (compared by email, case-insensitive). */
  function addRecipients(value, addresses) {
    const list = tokens(value);
    const seen = new Set(list.map((t) => emailOf(t).toLowerCase()));
    for (const address of addresses) {
      const key = emailOf(address).toLowerCase();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      list.push(address.trim());
    }
    return list.join(", ");
  }

  /** Drop repeated addresses; keep a trailing separator so the user can keep typing. */
  function dedupe(value) {
    const text = String(value || "");
    const trailing = SEPARATORS.has(text.trimEnd().slice(-1));
    const result = addRecipients("", tokens(text));
    return result && trailing ? result + ", " : result;
  }

  function validateAngleStructure(raw) {
    let quoted = false, escaped = false, openCount = 0, closeCount = 0, lastClose = -1, firstOpen = -1;
    for (let i = 0; i < raw.length; i++) {
      const c = raw[i];
      if (escaped) { escaped = false; continue; }
      if (c === "\\" && quoted) { escaped = true; continue; }
      if (c === '"') { quoted = !quoted; continue; }
      if (!quoted) {
        if (c === "<") { openCount++; if (firstOpen < 0) firstOpen = i; }
        else if (c === ">") { closeCount++; lastClose = i; }
      }
    }
    if (quoted) return { ok: false, hasAngles: false, openIdx: -1, closeIdx: -1 };
    if (openCount === 0 && closeCount === 0) return { ok: true, hasAngles: false, openIdx: -1, closeIdx: -1 };
    if (openCount !== 1 || closeCount !== 1 || firstOpen > lastClose || lastClose !== raw.length - 1) {
      return { ok: false, hasAngles: true, openIdx: firstOpen, closeIdx: lastClose };
    }
    return { ok: true, hasAngles: true, openIdx: firstOpen, closeIdx: lastClose };
  }

  function isValidDomainLiteral(domain) {
    if (!domain.startsWith("[") || !domain.endsWith("]")) return false;
    const inner = domain.slice(1, -1).trim();
    if (!inner) return false;
    if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(inner)) {
      return inner.split(".").every((n) => Number(n) <= 255);
    }
    const v6 = inner.replace(/^IPv6:/i, "");
    if (!v6 || !v6.includes(":") || /:::/.test(v6) || !/^[0-9a-fA-F:.]+$/.test(v6)) return false;
    const doubleColon = v6.split("::");
    if (doubleColon.length > 2) return false;
    const parts = v6.split(":").filter((p) => p.length > 0);
    if (parts.length === 0 && v6 !== "::") return false;
    return parts.every((part) => /^[0-9a-fA-F]{1,4}$/.test(part) || (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(part) && part.split(".").every((n) => Number(n) <= 255)));
  }

  function isValidEmail(tokenOrAddr) {
    const raw = String(tokenOrAddr || "").trim();
    if (!raw || /[\u0000-\u001f\u007f]/.test(raw)) return false;
    const structure = validateAngleStructure(raw);
    if (!structure.ok) return false;

    const addr = structure.hasAngles
      ? raw.slice(structure.openIdx + 1, structure.closeIdx).trim()
      : emailOf(raw);
    if (!addr || /[\s\u0000-\u001f\u007f]/.test(addr)) return false;

    let local = "", domain = "";
    if (addr.startsWith('"')) {
      const m = /^("(?:\\.|[^"\\\r\n])+")@(.+)$/.exec(addr);
      if (!m) return false;
      local = m[1];
      domain = m[2];
    } else {
      const at = addr.indexOf("@");
      if (at <= 0 || at !== addr.lastIndexOf("@")) return false;
      local = addr.slice(0, at);
      domain = addr.slice(at + 1);
      if (local.startsWith(".") || local.endsWith(".") || local.includes("..")) return false;
      if (!/^[A-Za-z0-9!#$%&'*+/=?^_`{|}~\u0080-\uffff.-]+$/.test(local)) return false;
    }

    if (!local || local.length > 64 || !domain || domain.length > 253) return false;
    if (domain.startsWith("[")) return isValidDomainLiteral(domain);
    if (domain.startsWith(".") || domain.endsWith(".") || domain.includes("..")) return false;
    const labels = domain.split(".");
    if (labels.length < 2) return false;
    for (const label of labels) {
      if (!label || label.length > 63) return false;
      if (!/^[A-Za-z0-9\u0080-\uffff](?:[A-Za-z0-9\u0080-\uffff-]*[A-Za-z0-9\u0080-\uffff])?$/.test(label)) return false;
    }
    const tld = labels[labels.length - 1];
    if (tld.length < 2 || /^\d+$/.test(tld)) return false;
    return true;
  }

  function splitPasteChunk(chunk) {
    const out = [];
    let rest = chunk.trim();
    while (rest) {
      const leadingEmail = /^([^\s"<>,;，；]+@[^\s"<>,;，；]+)\s+([\s\S]+)$/.exec(rest);
      if (leadingEmail) {
        out.push(leadingEmail[1].trim());
        rest = leadingEmail[2].trim();
        continue;
      }
      if (!/["<>]/.test(rest) && /\s/.test(rest)) {
        const parts = rest.split(/\s+/).filter(Boolean);
        if (parts.length > 1 && parts.some((p) => p.includes("@"))) {
          out.push(...parts);
          break;
        }
      }
      out.push(rest);
      break;
    }
    return out;
  }

  function splitPastedRecipients(rawText) {
    const text = String(rawText || "");
    const PASTE_DELIMS = new Set([",", ";", "，", "；", "\r", "\n", "\t"]);
    const chunks = [];
    let start = 0, quoted = false, escaped = false, angleDepth = 0;
    for (let i = 0; i < text.length; i++) {
      const c = text[i];
      if (escaped) { escaped = false; continue; }
      if (c === "\\" && quoted) { escaped = true; continue; }
      if (c === '"') { quoted = !quoted; continue; }
      if (!quoted) {
        if (c === "<") { angleDepth++; continue; }
        if (c === ">" && angleDepth > 0) {
          angleDepth--;
          if (angleDepth === 0) {
            const piece = text.slice(start, i + 1).trim();
            if (piece) chunks.push(piece);
            start = i + 1;
          }
          continue;
        }
        if (angleDepth === 0 && PASTE_DELIMS.has(c)) {
          const piece = text.slice(start, i).trim();
          if (piece) chunks.push(piece);
          start = i + 1;
        }
      }
    }
    const tail = text.slice(start).trim();
    if (tail) chunks.push(tail);

    const expanded = chunks.flatMap(splitPasteChunk).map((item) => item.trim()).filter(Boolean);
    const seen = new Set();
    const deduped = [];
    for (const item of expanded) {
      const key = emailOf(item).toLowerCase();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      deduped.push(item);
    }
    return deduped;
  }

  function unquoteDisplayName(rawName) {
    const trimmed = String(rawName || "").trim();
    if (trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
      return trimmed.slice(1, -1).replace(/\\(["\\])/g, "$1").trim();
    }
    return trimmed;
  }

  function parseRecipientChips(value) {
    const list = Array.isArray(value)
      ? value.map((v) => String(v || "").trim()).filter(Boolean)
      : tokens(value);
    return list.map((raw) => {
      const structure = validateAngleStructure(raw);
      let name = "", email = "";
      if (structure.ok && structure.hasAngles) {
        name = unquoteDisplayName(raw.slice(0, structure.openIdx));
        email = raw.slice(structure.openIdx + 1, structure.closeIdx).trim();
      } else {
        email = emailOf(raw);
      }
      const valid = isValidEmail(raw);
      const display = name || email || raw;
      return { raw, display, name, email, valid };
    });
  }

  const api = {
    tokens, dedupe, currentToken, formatAddress, suggestionText, applySuggestion,
    emailOf, addRecipients, isValidEmail, splitPastedRecipients, parseRecipientChips,
  };
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.MailBeaconRecipients = api;
})(typeof window !== "undefined" ? window : globalThis);
