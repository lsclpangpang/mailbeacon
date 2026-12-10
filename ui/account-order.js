(function () {
  "use strict";

  function sameOrder(a, b) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
    return true;
  }

  function reorder(accounts, orderedIds) {
    if (!Array.isArray(accounts) || !Array.isArray(orderedIds) || accounts.length !== orderedIds.length) {
      return null;
    }
    const byId = new Map();
    for (const item of accounts) {
      if (!item || typeof item.id !== "string" || !item.id || byId.has(item.id)) return null;
      byId.set(item.id, item);
    }
    const seen = new Set();
    const next = [];
    let changed = false;
    for (let i = 0; i < orderedIds.length; i++) {
      const id = orderedIds[i];
      if (typeof id !== "string" || seen.has(id) || !byId.has(id)) return null;
      seen.add(id);
      const item = byId.get(id);
      if (accounts[i] !== item) changed = true;
      next.push(item);
    }
    return { changed, accounts: next, ids: next.map((a) => a.id) };
  }

  /**
   * 将参考顺序（如后端最近确认的顺序）投影到当前存活的账号集合上：
   * 保留仍存在账号的相对顺序，不复活已删除账号，并将新账号保留在末尾。
   */
  function projectOrder(accounts, preferredIds) {
    if (!Array.isArray(accounts) || !Array.isArray(preferredIds)) return null;
    const byId = new Map();
    for (const item of accounts) {
      if (!item || typeof item.id !== "string" || !item.id || byId.has(item.id)) return null;
      byId.set(item.id, item);
    }
    const used = new Set();
    const next = [];
    for (const id of preferredIds) {
      if (typeof id !== "string" || used.has(id) || !byId.has(id)) continue;
      used.add(id);
      next.push(byId.get(id));
    }
    for (const item of accounts) {
      if (!used.has(item.id)) {
        used.add(item.id);
        next.push(item);
      }
    }
    let changed = false;
    for (let i = 0; i < next.length; i++) {
      if (accounts[i] !== next[i]) { changed = true; break; }
    }
    return { changed, accounts: next, ids: next.map((a) => a.id) };
  }

  function moveTo(accounts, accountId, targetIndex) {
    if (!Array.isArray(accounts) || accounts.length < 2) {
      return { changed: false, index: -1, ids: (accounts || []).map((a) => a.id), accounts: [...(accounts || [])] };
    }
    const from = accounts.findIndex((a) => a.id === accountId);
    if (from < 0) {
      return { changed: false, index: -1, ids: accounts.map((a) => a.id), accounts: [...accounts] };
    }
    const to = Math.max(0, Math.min(accounts.length - 1, targetIndex));
    if (to === from) {
      return { changed: false, index: from, ids: accounts.map((a) => a.id), accounts: [...accounts] };
    }
    const next = [...accounts];
    const [moved] = next.splice(from, 1);
    next.splice(to, 0, moved);
    return { changed: true, index: to, ids: next.map((a) => a.id), accounts: next };
  }

  /**
   * 根据指针 Y 坐标与各项的垂直边界计算目标槽位。
   * 仅越过非拖动项的中点才换位，不同高度（含已展开项）时也无来回抖动。
   */
  function targetIndexForPointer(pointerY, rects, draggedIndex) {
    if (!Array.isArray(rects) || rects.length === 0) return 0;
    let target = 0;
    for (let i = 0; i < rects.length; i++) {
      if (i === draggedIndex) continue;
      const r = rects[i];
      const mid = r.top + r.height / 2;
      if (pointerY > mid) target++;
    }
    return target;
  }

  function edgeVelocity(y, top, bottom, zone = 48, max = 14) {
    if (y < top + zone) return -Math.ceil(Math.min(1, (top + zone - y) / zone) * max);
    if (y > bottom - zone) return Math.ceil(Math.min(1, (y - (bottom - zone)) / zone) * max);
    return 0;
  }

  function accountSetKey(accounts, withRevision = false) {
    return JSON.stringify(
      [...(accounts || [])]
        .sort((a, b) => String(a?.id || "").localeCompare(String(b?.id || "")))
        .map((a) => (withRevision
          ? [a.id, a.receiveEpoch ?? 1, a.connectionRevision ?? 1]
          : [a.id, a.receiveEpoch ?? 1]))
    );
  }

  const api = {
    sameOrder,
    reorder,
    projectOrder,
    moveTo,
    targetIndexForPointer,
    edgeVelocity,
    accountSetKey,
  };

  if (typeof window !== "undefined") window.MailBeaconAccountOrder = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})();
