/* In-app image lightbox for mail body and quote images (isolated from #overlay). */
(function (root) {
  "use strict";

  const ROOT_ID = "image-lightbox-root";
  const MIN_SCALE = 0.2;
  const MAX_SCALE = 8;
  const ZOOM_STEP = 1.25;
  const WHEEL_STEP = 1.15;

  const SVG = {
    zoomOut: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7.5"/><path d="M8 11h6M20.5 20.5l-4-4"/></svg>',
    zoomIn: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7.5"/><path d="M11 8v6M8 11h6M20.5 20.5l-4-4"/></svg>',
    fit: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9V5a1 1 0 0 1 1-1h4M15 4h4a1 1 0 0 1 1 1v4M20 15v4a1 1 0 0 1-1 1h-4M9 20H5a1 1 0 0 1-1-1v-4"/></svg>',
    copy: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>',
    save: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4"/></svg>',
    open: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/></svg>',
    close: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>',
    prev: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="m15 18-6-6 6-6"/></svg>',
    next: '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="m9 18 6-6-6-6"/></svg>',
  };

  let state = null;
  let sessionSeq = 0;

  const clamp = (value, min, max) => Math.min(max, Math.max(min, value));

  function docOf() {
    return root.document || (typeof document !== "undefined" ? document : null);
  }

  function defaultNameFromSrc(src, index = 0) {
    const raw = String(src || "").trim();
    if (/^data:image\//i.test(raw)) {
      const match = /^data:image\/([a-z0-9.+-]+)/i.exec(raw);
      const sub = (match?.[1] || "png").toLowerCase();
      const ext = sub === "jpeg" ? "jpg" : sub.includes("icon") ? "ico" : sub.replace(/^x-/, "");
      return `图片-${index + 1}.${ext}`;
    }
    try {
      const parsed = new URL(raw.startsWith("//") ? "https:" + raw : raw);
      const seg = decodeURIComponent(parsed.pathname.split("/").pop() || "").trim();
      if (seg && seg.length <= 120 && !/[\\/:*?"<>|]/.test(seg)) return seg;
    } catch {}
    return `图片-${index + 1}`;
  }

  function cleanLabel(item, index) {
    const candidate = String(item?.name || item?.alt || "").replace(/[\r\n\t]+/g, " ").trim();
    return candidate || defaultNameFromSrc(item?.src, index);
  }

  function shortPath(savedPath) {
    const parts = String(savedPath || "").split(/[\\/]/).filter(Boolean);
    return parts.length >= 2 ? parts.slice(-2).join("/") : String(savedPath || "");
  }

  function dataUrlToBlob(dataUrl) {
    const match = /^data:(image\/[a-z0-9.+-]+)(?:;[a-z0-9._=-]+)*;base64,([a-z0-9+/=\s]+)$/i.exec(String(dataUrl || "").trim());
    if (!match) return null;
    const mime = match[1].toLowerCase();
    const cleanBase64 = match[2].replace(/\s+/g, "");
    let bytes;
    if (typeof root.atob === "function") {
      const bin = root.atob(cleanBase64);
      bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    } else if (typeof Buffer !== "undefined") {
      bytes = new Uint8Array(Buffer.from(cleanBase64, "base64"));
    } else {
      return null;
    }
    return new Blob([bytes], { type: mime });
  }

  async function rasterizeToPngBlob(dataUrl) {
    const doc = docOf();
    if (!doc?.createElement || typeof Image !== "function") return null;
    const img = new Image();
    await new Promise((resolve, reject) => {
      img.onload = resolve;
      img.onerror = () => reject(new Error("图片解码失败"));
      img.src = dataUrl;
    });
    const canvas = doc.createElement("canvas");
    canvas.width = img.naturalWidth || img.width || 1;
    canvas.height = img.naturalHeight || img.height || 1;
    const ctx = canvas.getContext?.("2d");
    if (!ctx || typeof canvas.toBlob !== "function") return null;
    ctx.drawImage(img, 0, 0);
    return new Promise((resolve) => canvas.toBlob((b) => resolve(b), "image/png"));
  }

  async function copyCurrentImage() {
    if (!state) return;
    const item = state.items[state.index];
    if (!item) return;
    const notify = state.toast;
    try {
      const clipboard = root.navigator?.clipboard;
      const ClipboardItemCtor = root.ClipboardItem || globalThis.ClipboardItem;
      if (!clipboard?.write || typeof ClipboardItemCtor !== "function") {
        throw new Error("当前环境不支持写入剪贴板图片");
      }
      let sourceUrl = item.resolvedDataUrl || item.src;
      if (!/^data:image\//i.test(sourceUrl) && /^https?:\/\//i.test(sourceUrl) && typeof state.invoke === "function") {
        const fetched = await state.invoke("fetch_mail_image", { accountId: state.accountId, url: sourceUrl });
        if (fetched?.dataUrl) {
          item.resolvedDataUrl = fetched.dataUrl;
          sourceUrl = fetched.dataUrl;
        }
      }
      let blob = /^data:image\//i.test(sourceUrl) ? dataUrlToBlob(sourceUrl) : null;
      if (!blob && typeof root.fetch === "function") {
        const res = await root.fetch(sourceUrl);
        if (res.ok) blob = await res.blob();
      }
      if (!blob) throw new Error("无法读取图片数据");
      if (blob.type !== "image/png" && /^data:image\//i.test(sourceUrl)) {
        const converted = await rasterizeToPngBlob(sourceUrl).catch(() => null);
        if (converted) blob = converted;
      }
      const mime = blob.type || "image/png";
      await clipboard.write([new ClipboardItemCtor({ [mime]: blob })]);
      notify?.("已复制图片");
    } catch (err) {
      notify?.(`复制图片失败：${err?.message || err}`, true);
    }
  }

  async function saveCurrentImage() {
    if (!state) return;
    const item = state.items[state.index];
    if (!item || typeof state.invoke !== "function") return;
    const suggestedName = cleanLabel(item, state.index);
    try {
      const saved = await state.invoke("save_inline_image", {
        src: item.src,
        accountId: state.accountId,
        suggestedName,
      });
      state.toast?.(saved ? `已保存到 ${shortPath(saved)}` : "图片已保存到「下载」");
    } catch (err) {
      state.toast?.(String(err?.message || err), true);
    }
  }

  async function openExternalImage() {
    if (!state) return;
    const item = state.items[state.index];
    if (!item || typeof state.invoke !== "function") return;
    try {
      await state.invoke("open_inline_image", {
        src: item.src,
        accountId: state.accountId,
      });
    } catch (err) {
      state.toast?.(String(err?.message || err), true);
    }
  }

  function applyTransform() {
    if (!state?.host) return;
    const img = state.host.querySelector(".image-lightbox-img");
    const zoomLabel = state.host.querySelector(".image-lightbox-zoom");
    const stage = state.host.querySelector(".image-lightbox-stage");
    if (!img || !zoomLabel) return;
    const isActual = state.mode === "actual";
    img.classList.toggle("is-actual", isActual);
    img.style.maxWidth = isActual ? "none" : "100%";
    img.style.maxHeight = isActual ? "none" : "100%";
    img.style.transform = `translate(${Math.round(state.tx)}px, ${Math.round(state.ty)}px) scale(${state.scale})`;
    if (stage) stage.classList.toggle("is-zoomed", state.scale > 1 || isActual);
    zoomLabel.textContent = state.mode === "fit" && state.scale === 1
      ? "适应窗口"
      : `${Math.round(state.scale * 100)}%`;
  }

  function setZoomMode(mode) {
    if (!state) return;
    state.mode = mode;
    state.scale = 1;
    state.tx = 0;
    state.ty = 0;
    applyTransform();
  }

  function zoomBy(factor) {
    if (!state) return;
    const next = clamp(Math.round(state.scale * factor * 100) / 100, MIN_SCALE, MAX_SCALE);
    if (state.mode === "fit" && next !== 1) state.mode = "custom";
    state.scale = next;
    if (next <= 1 && state.mode !== "actual") {
      state.tx = 0;
      state.ty = 0;
    }
    applyTransform();
  }

  function renderCurrentImage() {
    if (!state?.host) return;
    const { items, index, seq } = state;
    const item = items[index];
    const titleEl = state.host.querySelector(".image-lightbox-title");
    const img = state.host.querySelector(".image-lightbox-img");
    const prevBtn = state.host.querySelector('[data-lightbox-action="prev"]');
    const nextBtn = state.host.querySelector('[data-lightbox-action="next"]');
    const label = cleanLabel(item, index);
    if (titleEl) {
      titleEl.textContent = items.length > 1 ? `${index + 1} / ${items.length} · ${label}` : label;
      titleEl.title = label;
    }
    if (prevBtn) {
      prevBtn.hidden = items.length <= 1;
      prevBtn.disabled = index <= 0;
    }
    if (nextBtn) {
      nextBtn.hidden = items.length <= 1;
      nextBtn.disabled = index >= items.length - 1;
    }
    state.mode = "fit";
    state.scale = 1;
    state.tx = 0;
    state.ty = 0;
    if (img) {
      img.alt = item.alt || label;
      img.dataset.fallbackTried = "";
      img.onerror = () => {
        if (!state || state.seq !== seq || state.index !== index) return;
        if (img.dataset.fallbackTried === "true") return;
        if (/^https?:\/\//i.test(item.src) && typeof state.invoke === "function") {
          img.dataset.fallbackTried = "true";
          Promise.resolve(state.invoke("fetch_mail_image", { accountId: state.accountId, url: item.src }))
            .then((res) => {
              if (!state || state.seq !== seq || state.index !== index || !res?.dataUrl) return;
              item.resolvedDataUrl = res.dataUrl;
              img.src = res.dataUrl;
            })
            .catch(() => {});
        }
      };
      img.src = item.resolvedDataUrl || item.src;
    }
    applyTransform();
  }

  function stepImage(delta) {
    if (!state) return;
    const next = state.index + delta;
    if (next < 0 || next >= state.items.length) return;
    state.index = next;
    renderCurrentImage();
  }

  function stopEvent(event) {
    event.preventDefault?.();
    event.stopPropagation?.();
    event.stopImmediatePropagation?.();
  }

  function onCaptureKeyDown(event) {
    if (!isOpen()) return;
    if (event.isComposing || event.keyCode === 229) return;
    const key = event.key;
    if (key === "Escape") {
      stopEvent(event);
      close();
      return;
    }
    if (!event.altKey && (key === "ArrowLeft" || key === "ArrowRight") && !event.metaKey && !event.ctrlKey) {
      stopEvent(event);
      stepImage(key === "ArrowLeft" ? -1 : 1);
      return;
    }
    if (!event.altKey && (key === "+" || key === "=")) {
      stopEvent(event);
      zoomBy(ZOOM_STEP);
      return;
    }
    if (!event.altKey && (key === "-" || key === "_")) {
      stopEvent(event);
      zoomBy(1 / ZOOM_STEP);
      return;
    }
    if (!event.altKey && key === "0") {
      stopEvent(event);
      setZoomMode("fit");
      return;
    }
    if (!event.altKey && !event.metaKey && !event.ctrlKey && key === "1") {
      stopEvent(event);
      setZoomMode("actual");
      return;
    }
    if (key === "Tab") {
      const buttons = [...state.host.querySelectorAll("button:not(:disabled)")].filter((b) => !b.hidden);
      if (buttons.length) {
        stopEvent(event);
        const doc = docOf();
        const at = buttons.indexOf(doc?.activeElement);
        const next = (at + (event.shiftKey ? buttons.length - 1 : 1)) % buttons.length;
        buttons[next]?.focus?.({ preventScroll: true });
      }
      return;
    }
    if (
      [" ", "j", "k", "r", "a", "f", "e", "s", "u", "Delete", "Backspace", "#", "?", "/"].includes(key) ||
      ((event.metaKey || event.ctrlKey) && key === "Enter")
    ) {
      if ((key === " " || key === "Enter") && event.target?.closest?.("button")) return;
      stopEvent(event);
    }
  }

  function isOpen() {
    return !!(state?.host && state.host.isConnected !== false);
  }

  function close() {
    if (!state) return false;
    const { host, returnFocusEl, onStateChange } = state;
    state = null;
    ++sessionSeq;
    root.removeEventListener?.("keydown", onCaptureKeyDown, true);
    host?.remove?.();
    onStateChange?.(false);
    if (returnFocusEl && returnFocusEl.isConnected !== false && typeof returnFocusEl.focus === "function") {
      try {
        returnFocusEl.focus({ preventScroll: true });
      } catch {}
    }
    return true;
  }

  function open(options = {}) {
    const doc = docOf();
    if (!doc?.body) return false;
    const normalized = (Array.isArray(options.images) ? options.images : [])
      .map((img) => ({
        src: String(img?.src || "").trim(),
        alt: String(img?.alt || ""),
        name: String(img?.name || ""),
        resolvedDataUrl: null,
      }))
      .filter((img) => img.src.length > 0);
    if (!normalized.length) return false;

    const previousFocus = options.returnFocusEl !== undefined ? options.returnFocusEl : doc.activeElement || null;
    if (state) {
      root.removeEventListener?.("keydown", onCaptureKeyDown, true);
      state.host?.remove?.();
      state = null;
    }
    doc.getElementById?.(ROOT_ID)?.remove?.();

    const host = doc.createElement("div");
    host.id = ROOT_ID;
    host.innerHTML = `<div class="image-lightbox" role="dialog" aria-modal="true" aria-label="图片预览">
      <div class="image-lightbox-toolbar">
        <span class="image-lightbox-title"></span>
        <span class="image-lightbox-zoom" aria-live="polite">适应窗口</span>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="zoom-out" title="缩小 (-)" aria-label="缩小">${SVG.zoomOut}</button>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="zoom-in" title="放大 (+)" aria-label="放大">${SVG.zoomIn}</button>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="fit" title="适应窗口 (0)" aria-label="适应窗口">${SVG.fit}<span>适应窗口</span></button>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="actual" title="实际大小 (1)" aria-label="1:1"><span>1:1</span></button>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="copy" title="复制图片" aria-label="复制图片">${SVG.copy}<span>复制</span></button>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="save" title="保存到下载" aria-label="保存到下载">${SVG.save}<span>保存</span></button>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="open" title="默认应用打开" aria-label="默认应用打开">${SVG.open}<span>打开</span></button>
        <button type="button" class="image-lightbox-btn" data-lightbox-action="close" title="关闭 (Esc)" aria-label="关闭图片预览">${SVG.close}</button>
      </div>
      <div class="image-lightbox-stage">
        <button type="button" class="image-lightbox-nav prev" data-lightbox-action="prev" title="上一张 (←)" aria-label="上一张">${SVG.prev}</button>
        <img class="image-lightbox-img" alt="" draggable="false">
        <button type="button" class="image-lightbox-nav next" data-lightbox-action="next" title="下一张 (→)" aria-label="下一张">${SVG.next}</button>
      </div>
    </div>`;

    const index = clamp(Number.isInteger(options.index) ? options.index : 0, 0, normalized.length - 1);
    state = {
      seq: ++sessionSeq,
      host,
      items: normalized,
      index,
      accountId: options.accountId ?? null,
      invoke: options.invoke || null,
      toast: options.toast || null,
      onStateChange: typeof options.onStateChange === "function" ? options.onStateChange : null,
      returnFocusEl: previousFocus,
      mode: "fit",
      scale: 1,
      tx: 0,
      ty: 0,
      pan: null,
      suppressBackdropClick: false,
    };

    const dialog = host.querySelector(".image-lightbox");
    const stage = host.querySelector(".image-lightbox-stage");

    host.addEventListener("click", (event) => {
      const actionBtn = event.target?.closest?.("[data-lightbox-action]");
      if (actionBtn) {
        event.preventDefault?.();
        event.stopPropagation?.();
        if (actionBtn.disabled) return;
        const action = actionBtn.dataset.lightboxAction;
        if (action === "close") close();
        else if (action === "zoom-in") zoomBy(ZOOM_STEP);
        else if (action === "zoom-out") zoomBy(1 / ZOOM_STEP);
        else if (action === "fit") setZoomMode("fit");
        else if (action === "actual") setZoomMode("actual");
        else if (action === "prev") stepImage(-1);
        else if (action === "next") stepImage(1);
        else if (action === "copy") void copyCurrentImage();
        else if (action === "save") void saveCurrentImage();
        else if (action === "open") void openExternalImage();
        return;
      }
      if (state?.suppressBackdropClick) {
        state.suppressBackdropClick = false;
        return;
      }
      if (event.target === stage || event.target === dialog || event.target === host) {
        event.preventDefault?.();
        event.stopPropagation?.();
        close();
      }
    });

    stage?.addEventListener(
      "wheel",
      (event) => {
        if (!state) return;
        event.preventDefault?.();
        event.stopPropagation?.();
        if (event.deltaY === 0) return;
        zoomBy(event.deltaY < 0 ? WHEEL_STEP : 1 / WHEEL_STEP);
      },
      { passive: false }
    );

    stage?.addEventListener("pointerdown", (event) => {
      if (!state || (event.button != null && event.button !== 0)) return;
      if (event.target?.closest?.("button")) return;
      if (state.scale <= 1 && state.mode !== "actual") return;
      state.pan = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        baseTx: state.tx,
        baseTy: state.ty,
        moved: false,
      };
      stage.setPointerCapture?.(event.pointerId);
    });

    stage?.addEventListener("pointermove", (event) => {
      if (!state?.pan || (state.pan.pointerId != null && event.pointerId !== state.pan.pointerId)) return;
      const dx = event.clientX - state.pan.startX;
      const dy = event.clientY - state.pan.startY;
      if (!state.pan.moved && Math.hypot(dx, dy) < 3) return;
      state.pan.moved = true;
      stage.classList.add("is-panning");
      state.tx = state.pan.baseTx + dx;
      state.ty = state.pan.baseTy + dy;
      event.preventDefault?.();
      applyTransform();
    });

    const endPan = (event) => {
      if (!state?.pan || (state.pan.pointerId != null && event?.pointerId != null && event.pointerId !== state.pan.pointerId)) return;
      const moved = state.pan.moved;
      const pid = state.pan.pointerId;
      state.pan = null;
      stage?.classList.remove("is-panning");
      if (moved) state.suppressBackdropClick = true;
      try {
        if (pid != null) stage?.releasePointerCapture?.(pid);
      } catch {}
    };
    stage?.addEventListener("pointerup", endPan);
    stage?.addEventListener("pointercancel", endPan);

    doc.body.appendChild(host);
    root.addEventListener?.("keydown", onCaptureKeyDown, true);
    state.onStateChange?.(true);
    renderCurrentImage();
    host.querySelector('[data-lightbox-action="close"]')?.focus?.({ preventScroll: true });
    return true;
  }

  const api = { open, close, isOpen };
  if (typeof module === "object" && module.exports) module.exports = api;
  root.MailImageLightbox = api;
})(typeof window !== "undefined" ? window : globalThis);
