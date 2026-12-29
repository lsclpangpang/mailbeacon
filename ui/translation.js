// Only the main reader owns translated text. The MIME view, search index,
// reply quote and attachment handlers always keep the original message.
(function (root) {
  "use strict";

  const excluded = "style,script,noscript,template,code,pre,kbd,samp,textarea,[hidden],[aria-hidden=true],[translate=no]";
  const protectedText = /((?:https?:\/\/|mailto:|tel:|www\.)[^\s<>]+|[\w.+-]{1,64}@[\w.-]+\.\w+|\r?\n+)/iu;
  const tooLong = "邮件过长，无法整封翻译。";
  const encoder = new TextEncoder();

  // Preserve exact whitespace and visible link addresses. Split very long
  // runs at a sentence or word boundary without splitting surrogate pairs.
  function parts(text, visit) {
    const chunks = text.split(protectedText);
    return chunks.map((chunk, index) => {
      if (index % 2 || !/\p{L}/u.test(chunk)) return chunk;
      let result = "";
      while (chunk.length > 1800) {
        const prefix = chunk.slice(0, 1800);
        const cut = Math.max(prefix.lastIndexOf(". "), prefix.lastIndexOf("。"), prefix.lastIndexOf(" "));
        const end = cut > 900 ? cut + 1 : /[\uD800-\uDBFF]$/.test(prefix) ? 1799 : 1800;
        result += visitChunk(chunk.slice(0, end));
        chunk = chunk.slice(end);
      }
      return result + visitChunk(chunk);
    }).join("");

    function visitChunk(chunk) {
      const value = chunk.trim();
      if (!/\p{L}/u.test(value)) return chunk;
      const start = chunk.indexOf(value);
      return chunk.slice(0, start) + visit(value) + chunk.slice(start + value.length);
    }
  }

  function walk(container, visit) {
    const doc = container.ownerDocument;
    const walker = doc.createTreeWalker(container, 4); // SHOW_TEXT
    const visibility = new Map();
    const visible = element => {
      const path = [];
      let ancestor = element;
      while (ancestor && !visibility.has(ancestor)) {
        path.push(ancestor);
        ancestor = ancestor === container ? null : ancestor.parentElement;
      }
      let shown = !ancestor || visibility.get(ancestor).shown;
      for (const parent of path.reverse()) {
        const style = doc.defaultView.getComputedStyle(parent);
        shown = shown && style.display !== "none" && style.opacity !== "0";
        // Newsletter tables often use a zero font-size on an outer cell
        // and restore the size inside the visible paragraph.
        const readable = shown && style.visibility !== "hidden" && style.visibility !== "collapse"
          && style.fontSize !== "0px";
        visibility.set(parent, { shown, readable });
      }
      return visibility.get(element).readable;
    };
    let node;
    while ((node = walker.nextNode())) {
      if (!node.data.trim() || node.parentElement.closest(excluded)) continue;
      if (visible(node.parentElement)) visit(node);
    }
  }

  function collect(containers) {
    const unique = new Set();
    let bytes = 0;
    for (const container of containers) {
      walk(container, node => {
        if (node.data.length > 512 * 1024) throw new Error(tooLong);
        parts(node.data, value => {
          if (!unique.has(value)) {
            unique.add(value);
            bytes += encoder.encode(value).length;
            if (unique.size > 1024 || bytes > 512 * 1024) throw new Error(tooLong);
          }
          return value;
        });
      });
    }
    return [...unique];
  }

  function showTranslations(container, dictionary, bilingual) {
    const replacements = [];
    walk(container, node => {
      const text = parts(node.data, value => dictionary.get(value) ?? value);
      if (text !== node.data) replacements.push({ node, text });
    });
    // Only replace text nodes, never innerHTML, src, href or event handlers.
    // Wrappers keep the original nodes restorable even after search highlighting.
    for (const item of replacements) {
      const doc = container.ownerDocument;
      const span = doc.createElement("span");
      span.style.setProperty("display", "contents", "important");
      if (bilingual) span.append(item.node.data, doc.createElement("br"));
      span.append(item.text);
      item.node.replaceWith(span);
      item.span = span;
    }
    return () => {
      for (const { node, span } of replacements) span.replaceWith(node);
    };
  }

  function languageName(code) {
    if (!code || code === "und") return "外语";
    try { return new Intl.DisplayNames(["zh-Hans"], { type: "language" }).of(code) || code; }
    catch { return code; }
  }

  function create({ invoke, highlight, fit, icon, isCurrent }) {
    let current = null;
    let nextId = Date.now();
    // Session-only, bounded by both message count and UTF-16 storage.
    const cache = new Map();
    function remember(key, values) {
      cache.delete(key);
      cache.set(key, values);
      if (cache.size > 12) cache.delete(cache.keys().next().value);
      let size = 0;
      for (const [k, v] of [...cache].reverse()) {
        size += k.length + v.reduce((n, text) => n + text.length, 0);
        if (size > 1024 * 1024) cache.delete(k);
      }
    }
    const live = job => current === job && isCurrent(job.seq) && job.reader.isConnected;
    function cancel(job) {
      if (!job.request) return;
      const requestId = job.request;
      job.request = null;
      invoke("cancel_apple_translation", { requestId }).catch(() => {});
    }
    function close() {
      if (!current) return;
      clearTimeout(current.timer);
      cancel(current);
      current.bar?.remove();
      current.undo?.();
      current = null;
    }

    function containers(job) {
      const title = job.reader.querySelector(".subject-line h2");
      const frame = job.reader.querySelector("#mail-frame");
      const body = frame ? frame.contentDocument?.body : job.reader.querySelector(".mail-body .plain");
      if (!title || !body || (frame && frame._fitDoc !== body.ownerDocument)) return null;
      return { title, body, frame };
    }

    function paint(job) {
      const nodes = containers(job);
      if (!nodes) return;
      const { title, body, frame } = nodes;
      if (job.title === title && job.body === body && job.painted === job.mode) return;
      highlight(title, "");
      highlight(body, "");
      job.undo?.();
      job.undo = null;
      if (job.mode !== "original") {
        const restore = [title, body].map(node => showTranslations(node, job.dictionary, job.mode === "both"));
        job.undo = () => restore.forEach(fn => fn());
      }
      job.title = title;
      job.body = body;
      job.painted = job.mode;
      highlight(title);
      highlight(body);
      if (frame) fit(frame, body.ownerDocument);
    }

    function refresh() {
      const job = current;
      if (!job || !live(job) || !job.visible) return;
      const mailBody = job.reader.querySelector(".mail-card .mail-body");
      if (!mailBody) return;
      if (!job.bar?.isConnected) {
        const bar = document.createElement("div");
        bar.className = "img-bar translation-bar";
        bar.setAttribute("role", "region");
        bar.setAttribute("aria-label", "Apple 系统翻译");
        bar.innerHTML = '<span class="img-bar-text">' + icon("translate") +
          '<span role="status"></span></span><span class="img-bar-actions"></span>';
        mailBody.before(bar);
        job.bar = bar;
      }
      const bar = job.bar;
      const state = JSON.stringify([job.source, job.request, job.error, job.mode]);
      if (bar.dataset.state === state) {
        if (job.dictionary) paint(job);
        return;
      }
      bar.dataset.state = state;
      const status = bar.querySelector('[role="status"]');
      const actions = bar.querySelector(".img-bar-actions");
      const focus = actions.contains(document.activeElement);
      const button = (label, action, selected) => {
        const b = document.createElement("button");
        b.type = "button";
        b.textContent = label;
        if (selected !== undefined) b.setAttribute("aria-pressed", String(selected));
        b.onclick = () => { if (live(job)) action(); };
        actions.append(b);
      };
      actions.replaceChildren();
      bar.classList.toggle("is-error", !!job.error);
      status.textContent = job.error || (job.request ? "正在使用 Apple 翻译…" :
        job.dictionary ? languageName(job.source) + " → 简体中文" : "检测到" + languageName(job.source));
      bar.title = "在本机使用 Apple 翻译，首次使用可能需要下载语言包";
      if (job.request) {
        button("取消", () => { cancel(job); refresh(); });
      } else if (job.dictionary) {
        for (const [mode, label] of [["original", "原文"], ["translated", "译文"], ["both", "双语"]]) {
          button(label, () => { job.mode = mode; refresh(); }, job.mode === mode);
        }
        paint(job);
      } else {
        button(job.error ? "重试" : "翻译成简体中文", () => translate(job));
      }
      if (focus) (actions.querySelector('[aria-pressed="true"]') || actions.firstChild)?.focus({ preventScroll: true });
    }

    async function translate(job) {
      if (!live(job) || job.request) return;
      clearTimeout(job.timer);
      job.visible = true;
      job.error = "";
      const id = ++nextId;
      job.request = id;
      try {
        const nodes = containers(job);
        if (!nodes) throw new Error("正文正在加载，请稍后重试。");
        const { title, body } = nodes;
        highlight(title, "");
        highlight(body, "");
        let texts;
        try { texts = collect([title, body]); }
        finally { highlight(title); highlight(body); }
        if (!texts.length) throw new Error("这封邮件没有可翻译的文字。");
        const source = job.source || "und";
        const cacheKey = JSON.stringify([job.key, source, texts]);
        refresh();
        const values = cache.get(cacheKey) || await invoke("apple_translate", { requestId: id, source, texts });
        if (!live(job) || job.request !== id) return;
        if (!Array.isArray(values) || values.length !== texts.length || values.some(v => typeof v !== "string" || !v.trim())) {
          throw new Error("系统返回的译文不完整，请重试。");
        }
        remember(cacheKey, values);
        job.dictionary = new Map(texts.map((text, i) => [text, values[i]]));
        job.mode = "translated";
      } catch (error) {
        if (live(job) && job.request === id) job.error = String(error?.message || error);
      } finally {
        if (live(job) && job.request === id) {
          job.request = null;
          refresh();
        }
      }
    }

    function open(reader, key, seq, view) {
      if (current && current.key === key && current.seq === seq &&
          current.html === view.html && current.text === view.text && current.subject === view.subject) {
        refresh();
        return;
      }
      close();
      const job = current = { reader, key, seq, subject: view.subject, html: view.html, text: view.text, mode: "original" };
      // Debounce quick J/K navigation. Only language recognition runs on open.
      job.timer = setTimeout(async () => {
        if (!live(job)) return;
        const body = (job.html && containers(job)?.body.innerText) || job.text || "";
        const sample = (body.slice(0, 3000) + " " + (job.subject || "").slice(0, 500))
          .replace(/(?:https?:\/\/|www\.)\S+|\S+@\S+|\0/g, " ").trim();
        if (!/\p{L}/u.test(sample)) return;
        let source;
        try { source = await invoke("apple_translation_language", { sample }); }
        catch { return; }
        if (!live(job) || job.visible || !source || /^zh\b/i.test(source)) return;
        job.source = source;
        job.visible = true;
        refresh();
      }, 180);
    }

    function menu() {
      const job = current;
      if (!job || !live(job) || job.visible) return [];
      return [{ label: "翻译成简体中文", icon: "translate", run: () => translate(job) }];
    }
    return { open, close, refresh, menu, clearCache: () => cache.clear() };
  }

  const api = { create, parts, collect };
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.MailBeaconTranslation = api;
})(typeof window !== "undefined" ? window : globalThis);
