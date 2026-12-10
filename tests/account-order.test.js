const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const AO = require('../ui/account-order.js');

function makeClassList(initial = []) {
  const set = new Set(initial);
  return {
    add: (...cls) => cls.forEach((c) => set.add(c)),
    remove: (...cls) => cls.forEach((c) => set.delete(c)),
    contains: (c) => set.has(c),
    toggle: (c, force) => (force === undefined ? (set.has(c) ? (set.delete(c), false) : (set.add(c), true)) : (force ? set.add(c) : set.delete(c), !!force)),
    get value() { return [...set].join(' '); },
  };
}

function makeFakeAccountDom(accounts, heights = {}) {
  const list = {
    isConnected: true,
    children: [],
    classList: makeClassList(['settings-account-list']),
    captured: [],
    released: [],
    setPointerCapture(id) { this.captured.push(id); },
    releasePointerCapture(id) { this.released.push(id); },
    querySelectorAll(sel) {
      if (sel === '.settings-account') return [...this.children];
      if (sel === '.account-drag-handle') return this.children.map((c) => c.handle).filter(Boolean);
      return [];
    },
    insertBefore(node, ref) {
      const existing = this.children.indexOf(node);
      if (existing >= 0) this.children.splice(existing, 1);
      if (!ref) {
        this.children.push(node);
        return node;
      }
      const idx = this.children.indexOf(ref);
      if (idx < 0) this.children.push(node);
      else this.children.splice(idx, 0, node);
      return node;
    },
    closest(sel) {
      if (sel === '.settings-account-list') return this;
      if (sel === '.settings-body') return scrollBox;
      return null;
    },
  };
  const scrollBox = {
    scrollTop: 0,
    scrollHeight: 1200,
    clientHeight: 300,
    getBoundingClientRect: () => ({ top: 100, bottom: 400, left: 40, width: 520, height: 300 }),
  };

  const computeRect = (section) => {
    let top = 120 - scrollBox.scrollTop;
    for (const child of list.children) {
      const h = child.classList.contains('is-drag-placeholder') ? 60 : (heights[child.dataset.settingsAccount] || 60);
      if (child === section) return { top, bottom: top + h, left: 60, width: 480, height: h };
      top += h;
    }
    return { top: 0, bottom: 60, left: 60, width: 480, height: 60 };
  };

  for (const acct of accounts) {
    const dummyEl = () => ({ hidden: false, textContent: '', setAttribute() {}, classList: makeClassList() });
    const section = {
      isConnected: true,
      dataset: { settingsAccount: acct.id },
      classList: makeClassList(['settings-account']),
      unsavedDraftMarker: `draft-${acct.id}`,
      querySelector(sel) { return sel === '.account-drag-handle' ? handle : dummyEl(); },
      getBoundingClientRect() { return computeRect(section); },
      closest(sel) {
        if (sel === '.settings-account') return section;
        if (sel === '.settings-account-list') return list;
        return null;
      },
    };
    const row = {
      classList: makeClassList(['acct-row', 'is-draggable']),
      getBoundingClientRect() {
        const r = computeRect(section);
        return { top: r.top, bottom: r.top + 60, left: r.left, width: r.width, height: 60 };
      },
      cloneNode() {
        return {
          querySelectorAll: () => [],
        };
      },
      closest(sel) {
        if (sel === '.acct-row') return row;
        if (sel === '.settings-account') return section;
        if (sel === '.settings-account-list') return list;
        return null;
      },
    };
    const handle = {
      dataset: { accountDrag: acct.id },
      classList: makeClassList(['account-drag-handle']),
      attrs: {},
      focused: false,
      scrolled: false,
      setAttribute(k, v) { this.attrs[k] = v; },
      focus() { this.focused = true; documentRef.activeElement = this; },
      scrollIntoView() { this.scrolled = true; },
      closest(sel) {
        if (sel === '.account-drag-handle') return handle;
        if (sel === '.acct-row') return row;
        if (sel === '.settings-account') return section;
        if (sel === '.settings-account-list') return list;
        return null;
      },
    };
    const toggle = {
      dataset: { action: 'toggle-settings-account' },
      closest(sel) {
        if (sel === '.settings-account-toggle') return toggle;
        if (sel === '.acct-row') return row;
        if (sel === '.settings-account') return section;
        if (sel === '.settings-account-list') return list;
        return null;
      },
    };
    const removeBtn = {
      dataset: { remove: acct.id },
      closest(sel) {
        if (sel.includes('[data-remove]')) return removeBtn;
        if (sel === '.acct-row') return row;
        if (sel === '.settings-account') return section;
        if (sel === '.settings-account-list') return list;
        return null;
      },
    };
    section.row = row;
    section.handle = handle;
    section.toggle = toggle;
    section.removeBtn = removeBtn;
    list.children.push(section);
  }

  let documentRef = { activeElement: null };
  return { list, scrollBox, bindDocument(doc) { documentRef = doc; } };
}

function createHarness(accountsInput, { invokeImpl, heights } = {}) {
  const eventLists = {}, winEventLists = {}, calls = [], menus = [], fails = [], rafs = new Map();
  let rafId = 0, sidebarRenders = 0, dropdownRefreshes = 0;
  const ghosts = [];
  const liveRegion = { textContent: '' };
  const storage = new Map();
  const overlay = {
    innerHTML: '',
    querySelector(sel) {
      if (sel === '.settings-account-list') return dom.list;
      if (sel === '.account-order-live') return liveRegion;
      return null;
    },
    querySelectorAll(sel) {
      if (sel === '.settings-account') return [...dom.list.children];
      return [];
    },
  };
  const composeFrom = {
    value: accountsInput[1]?.id || accountsInput[0]?.id || '',
    innerHTML: '',
  };
  const attachFilter = {
    value: '',
    innerHTML: '',
  };
  let attachOpen = false;
  const composeSheet = {
    isConnected: true,
    querySelector(sel) { return sel === '#c-from' ? composeFrom : null; },
  };
  let activeComposeRef = null;
  const dom = makeFakeAccountDom(accountsInput, heights);

  const document = {
    activeElement: null,
    body: {
      append(node) { ghosts.push(node); },
    },
    createElement(tag) {
      return {
        tagName: tag.toUpperCase(),
        className: '',
        style: {},
        offsetHeight: 60,
        attrs: {},
        children: [],
        setAttribute(k, v) { this.attrs[k] = v; },
        append(child) { this.children.push(child); },
        remove() {
          const i = ghosts.indexOf(this);
          if (i >= 0) ghosts.splice(i, 1);
        },
      };
    },
    addEventListener(name, fn) { (eventLists[name] ||= []).push(fn); },
    querySelector(sel) {
      if (sel === '#overlay') return overlay;
      if (sel === '#overlay .settings-account-list') return dom.list;
      if (sel === '#overlay .account-order-live') return liveRegion;
      if (sel === '#list [data-center-filter="account"]') return attachOpen ? attachFilter : null;
      return null;
    },
    querySelectorAll() { return []; },
  };
  dom.bindDocument(document);

  const localStorage = {
    getItem(k) { return storage.has(k) ? storage.get(k) : null; },
    setItem(k, v) { storage.set(k, String(v)); },
  };

  const mods = {
    MailBeaconAccountOrder: AO,
    MailBeaconDropdown: { refresh() { dropdownRefreshes++; }, close() {} },
    MailBeaconSelection: require('../ui/mail-selection.js'),
    MailBeaconNativeMenu: require('../ui/native-menu.js'),
    MailBeaconSearch: require('../ui/mail-search.js'),
    MailBeaconOperations: require('../ui/mail-operations.js'),
    MailBeaconViews: require('../ui/views.js'),
    MailBeaconPrefs: require('../ui/prefs.js'),
    MailBeaconBodyCache: require('../ui/body-cache.js'),
    MailBeaconRules: require('../ui/rules.js'),
    MailBeaconThreads: require('../ui/threads.js'),
    MailBeaconExtras: require('../ui/compose-extras.js'),
  };

  const invoke = invokeImpl || (async (cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === 'reorder_accounts') return [...args.accountIds];
    return null;
  });

  const context = vm.createContext({
    window: {
      ...mods,
      innerHeight: 900,
      addEventListener(name, fn) { (winEventLists[name] ||= []).push(fn); },
      __TAURI__: { core: { invoke }, event: { listen: async () => {} } },
    },
    document,
    localStorage,
    console,
    setTimeout,
    clearTimeout,
    requestAnimationFrame(fn) { rafs.set(++rafId, fn); return rafId; },
    cancelAnimationFrame(id) { rafs.delete(id); },
    captureMenu: (entries) => menus.push(entries),
    captureFail: (err) => fails.push(String(err)),
    captureSidebar: () => { sidebarRenders++; },
    getCompose: () => activeComposeRef,
  });

  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  vm.runInContext(
    source.slice(0, source.indexOf('(async function boot()')) + `
    renderSidebar = () => captureSidebar();
    render = renderList = renderReader = updateBadge = loadPreviews = function () {};
    toast = (msg, isErr) => { if (isErr) captureFail(msg); };
    showMenu = (_anchor, entries) => captureMenu(entries);
    activeCompose = () => getCompose();
    globalThis.api = {
      S,
      openSettings,
      accountMenu,
      accountColor,
      sidebarAccountScope,
      startAccountDrag,
      moveAccountDrag,
      finishAccountDrag,
      commitAccountOrder,
      moveAccountByKeyboard,
      onKey,
      closeOverlay,
      getAccountDrag: () => accountDrag,
    };
  `,
    context
  );

  context.api.S.accounts = accountsInput.map((a) => ({ ...a }));
  context.api.S.accountOrderCommitted = accountsInput.map((a) => a.id);
  context.api.S.acct = 'all';
  for (const a of context.api.S.accounts) {
    context.api.S.live[a.id] = { state: 'online', detail: '实时推送', unread: 0 };
  }

  const events = new Proxy({}, {
    get: (_t, name) => (ev) => {
      let last;
      for (const fn of eventLists[name] || []) last = fn(ev);
      return last;
    },
  });
  const winEvents = new Proxy({}, {
    get: (_t, name) => (ev) => {
      let last;
      for (const fn of winEventLists[name] || []) last = fn(ev);
      return last;
    },
  });
  return {
    ...context.api,
    dom,
    document,
    overlay,
    events,
    winEvents,
    calls,
    menus,
    fails,
    ghosts,
    liveRegion,
    rafs,
    composeFrom,
    attachFilter,
    setComposeOpen(open) { activeComposeRef = open ? composeSheet : null; },
    setAttachOpen(open) { attachOpen = !!open; },
    get sidebarRenders() { return sidebarRenders; },
    get dropdownRefreshes() { return dropdownRefreshes; },
  };
}

// ---------------------------------------------------------------------------
// 1. Pure module unit tests (ui/account-order.js)
// ---------------------------------------------------------------------------
test('account-order pure helpers validate permutations, clamp moves, and keep order-invariant scope keys', () => {
  const a = { id: 'a1', email: '1@test', receiveEpoch: 1, connectionRevision: 2 };
  const b = { id: 'a2', email: '2@test', receiveEpoch: 2, connectionRevision: 1 };
  const c = { id: 'a3', email: '3@test', receiveEpoch: 1, connectionRevision: 1 };
  const list = [a, b, c];

  const same = AO.reorder(list, ['a1', 'a2', 'a3']);
  assert.equal(same.changed, false);
  assert.deepEqual(same.ids, ['a1', 'a2', 'a3']);

  const reordered = AO.reorder(list, ['a3', 'a1', 'a2']);
  assert.equal(reordered.changed, true);
  assert.deepEqual(reordered.accounts, [c, a, b]);
  assert.equal(reordered.accounts[0], c); // 保持原对象引用

  assert.equal(AO.reorder(list, ['a1', 'a2']), null);
  assert.equal(AO.reorder(list, ['a1', 'a1', 'a2']), null);
  assert.equal(AO.reorder(list, ['a1', 'a2', 'x']), null);

  assert.deepEqual(AO.moveTo(list, 'a2', 0).ids, ['a2', 'a1', 'a3']);
  assert.deepEqual(AO.moveTo(list, 'a2', 2).ids, ['a1', 'a3', 'a2']);
  assert.equal(AO.moveTo(list, 'a1', -1).changed, false);
  assert.equal(AO.moveTo(list, 'a3', 99).changed, false);
  assert.deepEqual(AO.moveTo(list, 'a3', 0).ids, ['a3', 'a1', 'a2']);
  assert.deepEqual(AO.moveTo(list, 'a1', 99).ids, ['a2', 'a3', 'a1']);

  // projectOrder: 保留存活账号的后端相对顺序，不复活已删账号，新账号置尾
  const d = { id: 'a4', email: '4@test', receiveEpoch: 1, connectionRevision: 1 };
  const projected = AO.projectOrder([c, b, d], ['a2', 'a1', 'a3']);
  assert.equal(projected.changed, true);
  assert.deepEqual(projected.ids, ['a2', 'a3', 'a4']);

  assert.equal(AO.accountSetKey([a, b, c], true), AO.accountSetKey([c, a, b], true));
  assert.equal(AO.accountSetKey([a, b, c], false), AO.accountSetKey([b, c, a], false));
  assert.notEqual(
    AO.accountSetKey([a, b], true),
    AO.accountSetKey([a, { ...b, connectionRevision: 3 }], true)
  );
});

test('targetIndexForPointer stays oscillation-free across variable-height (expanded) account cards', () => {
  // 场景：[A(60px), B_expanded(400px), C(60px)]，向下拖动 A
  const beforeDown = [
    { top: 0, height: 60 },
    { top: 60, height: 400 },   // mid = 260
    { top: 460, height: 60 },   // mid = 490
  ];
  assert.equal(AO.targetIndexForPointer(259, beforeDown, 0), 0);
  assert.equal(AO.targetIndexForPointer(261, beforeDown, 0), 1);
  // 换位后：[B(0..400, mid=200), A(400..460), C(460..520, mid=490)]，同一指针位置 261 不回弹
  const afterDown = [
    { top: 0, height: 400 },
    { top: 400, height: 60 },
    { top: 460, height: 60 },
  ];
  assert.equal(AO.targetIndexForPointer(261, afterDown, 1), 1);

  // 再向上拖回：越过 B 的中点 200 后回到 0，换位后在 199 不回弹
  assert.equal(AO.targetIndexForPointer(199, afterDown, 1), 0);
  assert.equal(AO.targetIndexForPointer(199, beforeDown, 0), 0);
});

// ---------------------------------------------------------------------------
// 2. index.html & mock.js wiring contract tests
// ---------------------------------------------------------------------------
test('index.html loads account-order.js before app.js and mock.js implements reorder_accounts', async () => {
  const html = fs.readFileSync(path.join(__dirname, '../ui/index.html'), 'utf8');
  const orderAt = html.indexOf('src="account-order.js"');
  const appAt = html.indexOf('src="app.js"');
  assert.ok(orderAt >= 0, 'index.html must load account-order.js');
  assert.ok(appAt > orderAt, 'account-order.js must load before app.js');

  const mockSrc = fs.readFileSync(path.join(__dirname, '../ui/mock.js'), 'utf8');
  const storage = new Map();
  const win = {
    location: { search: '' },
    document: { documentElement: { style: {} }, querySelector: () => null, querySelectorAll: () => [] },
    localStorage: { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, String(v)) },
    setTimeout,
    clearTimeout,
    structuredClone,
  };
  win.window = win;
  vm.runInNewContext(mockSrc, win);

  const snap1 = await win.__TAURI__.core.invoke('snapshot');
  assert.deepEqual(snap1.accounts.map((a) => a.id), ['a1', 'a2']);

  const saved = await win.__TAURI__.core.invoke('reorder_accounts', { accountIds: ['a2', 'a1'] });
  assert.deepEqual(saved, ['a2', 'a1']);

  const snap2 = await win.__TAURI__.core.invoke('snapshot');
  assert.deepEqual(snap2.accounts.map((a) => a.id), ['a2', 'a1']);

  await assert.rejects(
    () => win.__TAURI__.core.invoke('reorder_accounts', { accountIds: ['a1', 'a1'] }),
    /重复/
  );
  await assert.rejects(
    () => win.__TAURI__.core.invoke('reorder_accounts', { accountIds: ['a1'] }),
    /已变化/
  );
  await assert.rejects(
    () => win.__TAURI__.core.invoke('reorder_accounts', { accountIds: ['a1', 123] }),
    /文本/
  );
});

// ---------------------------------------------------------------------------
// 3. app.js integration tests: drag, switcher sync, colors, rollback, keyboard
// ---------------------------------------------------------------------------
test('openSettings hides drag affordances for 1 account and renders them for multiple accounts', () => {
  const single = createHarness([{ id: 'a1', kind: 'qq', email: 'one@qq.com', name: 'One', receiveEpoch: 1 }]);
  single.openSettings(false);
  assert.doesNotMatch(single.overlay.innerHTML, /account-drag-handle/);
  assert.doesNotMatch(single.overlay.innerHTML, /settings-accounts-hint/);

  const multi = createHarness([
    { id: 'a1', kind: 'qq', email: 'one@qq.com', name: 'One', receiveEpoch: 1 },
    { id: 'a2', kind: 'gmail', email: 'two@gmail.com', name: 'Two', receiveEpoch: 1 },
  ]);
  multi.openSettings(false);
  assert.match(multi.overlay.innerHTML, /data-settings-account-list/);
  assert.match(multi.overlay.innerHTML, /data-account-drag="a1"/);
  assert.match(multi.overlay.innerHTML, /data-account-drag="a2"/);
  assert.match(multi.overlay.innerHTML, /拖动调整顺序/);
});

test('pointer drag reorders in place, updates accountMenu & sidebar & compose, preserves colors and scope key', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1, connectionRevision: 1 },
    { id: 'a2', kind: 'exmail', email: 'second@easyops.cn', name: 'Second', receiveEpoch: 1, connectionRevision: 1 },
    { id: 'a3', kind: 'gmail', email: 'third@gmail.com', name: 'Third', receiveEpoch: 1, connectionRevision: 1 },
  ];
  const h = createHarness(accounts);
  h.setComposeOpen(true);
  const colorsBefore = Object.fromEntries(h.S.accounts.map((a) => [a.id, h.accountColor(a)]));
  const scopeBefore = h.sidebarAccountScope();
  const originalFirstSection = h.dom.list.children[0];

  // 小于 5px 移动不启动拖拽，保证普通点击仍可展开/折叠
  h.events.pointerdown({ target: originalFirstSection.toggle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 1, clientX: 100, clientY: 140 });
  h.events.pointermove({ pointerId: 1, clientX: 101, clientY: 142, preventDefault() {} });
  assert.equal(h.getAccountDrag().dragging, false);
  h.events.pointerup({ pointerId: 1, clientX: 101, clientY: 142, preventDefault() {} });
  assert.equal(h.calls.length, 0);

  // 将第 1 个账号拖到最后（第 3 个账号中点 270 以下）
  h.events.pointerdown({ target: originalFirstSection.toggle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 2, clientX: 100, clientY: 140 });
  h.events.pointermove({ pointerId: 2, clientX: 100, clientY: 280, preventDefault() {} });
  assert.equal(h.getAccountDrag().dragging, true);
  assert.equal(h.dom.list.classList.contains('is-reordering'), true);
  assert.equal(originalFirstSection.classList.contains('is-drag-placeholder'), true);
  assert.equal(h.ghosts.length, 1);

  h.events.pointerup({ pointerId: 2, clientX: 100, clientY: 280, preventDefault() {} });
  await h.S.accountOrderQueue;

  assert.equal(h.ghosts.length, 0);
  assert.equal(h.dom.list.classList.contains('is-reordering'), false);
  assert.equal(originalFirstSection.classList.contains('is-drag-placeholder'), false);
  // 原地移动节点，保留未保存表单标记
  assert.equal(h.dom.list.children[2], originalFirstSection);
  assert.equal(h.dom.list.children[2].unsavedDraftMarker, 'draft-a1');
  // 内存状态、后端调用、侧栏、第二张图（accountMenu）、写信发件人下拉框全部同步
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a3', 'a1']);
  assert.deepEqual(h.calls.map(([cmd, args]) => [cmd, { accountIds: Array.from(args.accountIds) }]), [['reorder_accounts', { accountIds: ['a2', 'a3', 'a1'] }]]);
  assert.ok(h.sidebarRenders >= 1);
  assert.equal(h.composeFrom.value, 'a2'); // 保留当前选中发件人
  assert.ok(h.composeFrom.innerHTML.indexOf('a2') < h.composeFrom.innerHTML.indexOf('a3'));
  assert.ok(h.composeFrom.innerHTML.indexOf('a3') < h.composeFrom.innerHTML.indexOf('a1'));
  assert.ok(h.dropdownRefreshes >= 1);

  h.accountMenu({});
  const menuEmails = Array.from(h.menus.at(-1).filter((e) => e.account).map((e) => e.account.email));
  assert.deepEqual(menuEmails, ['second@easyops.cn', 'third@gmail.com', 'first@qq.com']);

  // 每个邮箱色点保持不变，侧栏 scope 不因排序而失效
  const colorsAfter = Object.fromEntries(h.S.accounts.map((a) => [a.id, h.accountColor(a)]));
  assert.deepEqual(colorsAfter, colorsBefore);
  assert.equal(h.sidebarAccountScope(), scopeBefore);

  // 拖拽结束后的尾随 click 不误触展开/折叠
  let prevented = false, stopped = false;
  await h.events.click({
    target: originalFirstSection.toggle,
    detail: 1,
    preventDefault() { prevented = true; },
    stopPropagation() { stopped = true; },
  });
  assert.equal(prevented, true);
  assert.equal(stopped, true);
});

test('remove button and touch on row body do not start drag, while Escape/cancel restores original order', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'gmail', email: 'second@gmail.com', name: 'Second', receiveEpoch: 1 },
  ];
  const h = createHarness(accounts);
  const first = h.dom.list.children[0];

  // 点击移除按钮不启动拖拽
  h.events.pointerdown({ target: first.removeBtn, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 1, clientX: 480, clientY: 140 });
  assert.equal(h.getAccountDrag(), null);

  // 触屏按在整行主体上不抢占滚动，按在拖拽把手上才允许拖
  h.events.pointerdown({ target: first.toggle, button: 0, isPrimary: true, pointerType: 'touch', pointerId: 2, clientX: 100, clientY: 140 });
  assert.equal(h.getAccountDrag(), null);
  h.events.pointerdown({ target: first.handle, button: 0, isPrimary: true, pointerType: 'touch', pointerId: 3, clientX: 70, clientY: 140 });
  assert.ok(h.getAccountDrag());
  h.events.pointermove({ pointerId: 3, clientX: 70, clientY: 220, preventDefault() {} });
  assert.deepEqual(h.dom.list.children.map((c) => c.dataset.settingsAccount), ['a2', 'a1']);

  // 按 Escape 取消拖拽并恢复原 DOM 顺序，不调用后端
  let escPrevented = false;
  h.onKey({ key: 'Escape', target: first.handle, preventDefault() { escPrevented = true; } });
  assert.equal(escPrevented, true);
  assert.equal(h.getAccountDrag(), null);
  assert.deepEqual(h.dom.list.children.map((c) => c.dataset.settingsAccount), ['a1', 'a2']);
  assert.equal(h.calls.length, 0);
});

test('keyboard arrows and Home/End reorder accounts and preserve handle focus', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'exmail', email: 'second@easyops.cn', name: 'Second', receiveEpoch: 1 },
    { id: 'a3', kind: 'gmail', email: 'third@gmail.com', name: 'Third', receiveEpoch: 1 },
  ];
  const h = createHarness(accounts);
  const firstHandle = h.dom.list.children[0].handle;
  firstHandle.focus();

  h.onKey({ key: 'ArrowDown', target: firstHandle, preventDefault() {} });
  await h.S.accountOrderQueue;
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a1', 'a3']);
  assert.equal(h.document.activeElement, firstHandle);
  assert.match(h.liveRegion.textContent, /first@qq\.com.*第 2 位/);

  h.onKey({ key: 'End', target: firstHandle, preventDefault() {} });
  await h.S.accountOrderQueue;
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a3', 'a1']);

  h.onKey({ key: 'Home', target: firstHandle, preventDefault() {} });
  await h.S.accountOrderQueue;
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a1', 'a2', 'a3']);
  assert.deepEqual(h.calls.map((c) => Array.from(c[1].accountIds)), [
    ['a2', 'a1', 'a3'],
    ['a2', 'a3', 'a1'],
    ['a1', 'a2', 'a3'],
  ]);
});

test('failed reorder_accounts rolls back to last backend-committed order without losing concurrent changes', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'exmail', email: 'second@easyops.cn', name: 'Second', receiveEpoch: 1 },
    { id: 'a3', kind: 'gmail', email: 'third@gmail.com', name: 'Third', receiveEpoch: 1 },
  ];
  let attempt = 0;
  const h = createHarness(accounts, {
    invokeImpl: async (cmd, args) => {
      if (cmd !== 'reorder_accounts') return null;
      attempt++;
      if (attempt === 1) return [...args.accountIds]; // 第一次成功
      throw '保存账号顺序失败：磁盘只读';               // 第二次失败
    },
  });

  // 第一次成功落盘为 [a2, a1, a3]
  const ok1 = await h.commitAccountOrder(['a2', 'a1', 'a3']);
  assert.equal(ok1, true);
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a1', 'a3']);

  // 第二次落盘失败：应回滚到最近一次成功顺序 [a2, a1, a3]，而非最初顺序 [a1, a2, a3]
  const ok2 = await h.commitAccountOrder(['a3', 'a2', 'a1']);
  assert.equal(ok2, false);
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a1', 'a3']);
  assert.deepEqual(h.dom.list.children.map((c) => c.dataset.settingsAccount), ['a2', 'a1', 'a3']);
  assert.equal(h.fails.length, 1);
  assert.match(h.fails[0], /保存账号顺序失败/);

  h.accountMenu({});
  assert.deepEqual(
    Array.from(h.menus.at(-1).filter((e) => e.account).map((e) => e.account.id)),
    ['a2', 'a1', 'a3']
  );
});

test('rapid consecutive reorders serialize and concurrent removal prevents resurrecting removed account', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'exmail', email: 'second@easyops.cn', name: 'Second', receiveEpoch: 1 },
    { id: 'a3', kind: 'gmail', email: 'third@gmail.com', name: 'Third', receiveEpoch: 1 },
  ];
  const pending = [];
  const sent = [];
  const h = createHarness(accounts, {
    invokeImpl: (cmd, args) => {
      if (cmd !== 'reorder_accounts') return Promise.resolve(null);
      sent.push([...args.accountIds]);
      return new Promise((resolve, reject) => pending.push({ ids: [...args.accountIds], resolve, reject }));
    },
  });

  // 连续触发两次排序，第二次必须排队等第一次结束后再发送
  const p1 = h.commitAccountOrder(['a2', 'a1', 'a3']);
  const p2 = h.commitAccountOrder(['a3', 'a2', 'a1']);
  await Promise.resolve();
  assert.equal(sent.length, 1);
  assert.deepEqual(sent[0], ['a2', 'a1', 'a3']);

  pending.shift().resolve(['a2', 'a1', 'a3']);
  assert.equal(await p1, true);
  assert.equal(sent.length, 2);
  assert.deepEqual(sent[1], ['a3', 'a2', 'a1']);

  // 模拟第二次落盘期间 a1 被移除，第二次后端返回失败
  h.S.accounts = h.S.accounts.filter((a) => a.id !== 'a1');
  pending.shift().reject('账号列表已变化，请刷新后重试');
  const r2 = await p2;
  assert.equal(r2, false);
  // 绝不能把已删除的 a1 复活回来，同时存活账号应恢复后端最近确认的相对顺序 [a2, a3]
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a3']);
  assert.match(h.liveRegion.textContent, /恢复原顺序/);
});

test('pointercancel, lostpointercapture, blur, and closeOverlay cancel active drag and restore DOM', () => {
  for (const reason of ['pointercancel', 'lostpointercapture', 'blur', 'closeOverlay']) {
    const h = createHarness([
      { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
      { id: 'a2', kind: 'gmail', email: 'second@gmail.com', name: 'Second', receiveEpoch: 1 },
    ]);
    const first = h.dom.list.children[0];
    h.events.pointerdown({ target: first.handle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 9, clientX: 70, clientY: 140 });
    h.events.pointermove({ pointerId: 9, clientX: 70, clientY: 220, preventDefault() {} });
    assert.deepEqual(h.dom.list.children.map((c) => c.dataset.settingsAccount), ['a2', 'a1']);
    assert.equal(h.ghosts.length, 1);

    if (reason === 'blur') h.winEvents.blur();
    else if (reason === 'closeOverlay') h.closeOverlay();
    else h.events[reason]({ pointerId: 9 });

    assert.equal(h.getAccountDrag(), null, reason);
    assert.equal(h.ghosts.length, 0, reason);
    assert.deepEqual(h.dom.list.children.map((c) => c.dataset.settingsAccount), ['a1', 'a2'], reason);
    assert.equal(h.calls.length, 0, reason);
  }
});

test('edge auto-scroll scrolls settings body during pointer drag', () => {
  const accounts = Array.from({ length: 8 }, (_, i) => ({
    id: `a${i + 1}`,
    kind: 'qq',
    email: `u${i + 1}@qq.com`,
    name: `U${i + 1}`,
    receiveEpoch: 1,
  }));
  const h = createHarness(accounts);
  const first = h.dom.list.children[0];
  h.events.pointerdown({ target: first.handle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 4, clientX: 70, clientY: 140 });
  // 拖到 scrollBox 底部边缘（bottom = 400）触发向下自动滚动
  h.events.pointermove({ pointerId: 4, clientX: 70, clientY: 392, preventDefault() {} });
  assert.equal(h.dom.scrollBox.scrollTop, 0);
  for (let i = 0; i < 4; i++) {
    const entry = h.rafs.entries().next().value;
    if (!entry) break;
    h.rafs.delete(entry[0]);
    entry[1]();
  }
  assert.ok(h.dom.scrollBox.scrollTop > 0, 'settings body should auto-scroll near bottom edge');
  h.finishAccountDrag(true);
});

test('pointerup >= 5px without prior move and throwing setPointerCapture never strand ghost or drag state', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'gmail', email: 'second@gmail.com', name: 'Second', receiveEpoch: 1 },
  ];
  const h = createHarness(accounts);
  h.dom.list.setPointerCapture = () => { throw new Error('NotFoundError: No active pointer'); };
  const first = h.dom.list.children[0];

  // 快速轻扫松手（未经 pointermove 达到阈值）：不应在 pointerup 里启动拖拽或抛异常
  h.events.pointerdown({ target: first.toggle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 21, clientX: 100, clientY: 140 });
  h.events.pointerup({ pointerId: 21, clientX: 100, clientY: 240, preventDefault() {} });
  assert.equal(h.getAccountDrag(), null);
  assert.equal(h.ghosts.length, 0);
  assert.equal(h.calls.length, 0);

  // 正常 pointermove 触发拖拽，即使 setPointerCapture 抛异常也必须完成重排并正常清理
  h.events.pointerdown({ target: first.toggle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 22, clientX: 100, clientY: 140 });
  h.events.pointermove({ pointerId: 22, clientX: 100, clientY: 220, preventDefault() {} });
  assert.equal(h.getAccountDrag().dragging, true);
  assert.equal(h.ghosts.length, 1);
  h.events.pointerup({ pointerId: 22, clientX: 100, clientY: 220, preventDefault() {} });
  await h.S.accountOrderQueue;
  assert.equal(h.getAccountDrag(), null);
  assert.equal(h.ghosts.length, 0);
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a1']);
});

test('touch lostpointercapture bubbling from drag handle does not abort drag, while list loss cancels it', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'gmail', email: 'second@gmail.com', name: 'Second', receiveEpoch: 1 },
  ];
  const h = createHarness(accounts);
  const first = h.dom.list.children[0];

  h.events.pointerdown({ target: first.handle, button: 0, isPrimary: true, pointerType: 'touch', pointerId: 31, clientX: 70, clientY: 140 });
  h.events.pointermove({ pointerId: 31, clientX: 70, clientY: 220, preventDefault() {} });
  assert.equal(h.getAccountDrag().dragging, true);

  // 触屏把隐式捕获从 handle 转移到 list 时，handle 冒泡的 lostpointercapture 不得中止拖动
  h.events.lostpointercapture({ pointerId: 31, target: first.handle });
  assert.ok(h.getAccountDrag()?.dragging, 'bubbled lostpointercapture from handle must be ignored');

  // 容器自身 lostpointercapture 才中止拖动并恢复 DOM
  h.events.lostpointercapture({ pointerId: 31, target: h.dom.list });
  assert.equal(h.getAccountDrag(), null);
  assert.deepEqual(h.dom.list.children.map((c) => c.dataset.settingsAccount), ['a1', 'a2']);
});

test('dropping outside sheet suppresses trailing scrim click and does not close settings', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'gmail', email: 'second@gmail.com', name: 'Second', receiveEpoch: 1 },
  ];
  const h = createHarness(accounts);
  h.overlay.innerHTML = '<div class="scrim"></div>';
  const first = h.dom.list.children[0];

  h.events.pointerdown({ target: first.toggle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 41, clientX: 100, clientY: 140 });
  h.events.pointermove({ pointerId: 41, clientX: 10, clientY: 220, preventDefault() {} });
  h.events.pointerup({ pointerId: 41, clientX: 10, clientY: 220, preventDefault() {} });
  await h.S.accountOrderQueue;

  let prevented = false, stopped = false;
  const scrimTarget = {
    classList: makeClassList(['scrim']),
    closest: () => null,
    querySelector: () => null,
  };
  await h.events.click({
    target: scrimTarget,
    detail: 1,
    preventDefault() { prevented = true; },
    stopPropagation() { stopped = true; },
  });
  assert.equal(prevented, true);
  assert.equal(stopped, true);
  assert.notEqual(h.overlay.innerHTML, '', 'scrim drop click must not close settings overlay');
});

test('syncOpenAccountSelectors scopes attachment filter to S.acct and avoids redundant render on save confirm', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1, receiveProtocol: 'imap' },
    { id: 'a2', kind: 'gmail', email: 'second@gmail.com', name: 'Second', receiveEpoch: 1, receiveProtocol: 'imap' },
  ];
  const h = createHarness(accounts);
  h.setAttachOpen(true);
  h.S.acct = 'a1';
  h.attachFilter.value = 'a1';

  const rendersBefore = h.sidebarRenders;
  await h.commitAccountOrder(['a2', 'a1']);
  // 单账户模式下不得把其他账户注入附件中心筛选下拉框
  assert.match(h.attachFilter.innerHTML, /value="a1"/);
  assert.doesNotMatch(h.attachFilter.innerHTML, /value="a2"/);
  assert.equal(h.attachFilter.value, 'a1');
  // 后端返回与乐观顺序一致时，不应触发第二次多余的 renderSidebar
  assert.equal(h.sidebarRenders, rendersBefore + 1);

  // 所有账户模式下应按新顺序列出全部 IMAP 账号
  h.S.acct = 'all';
  await h.commitAccountOrder(['a1', 'a2']);
  assert.ok(h.attachFilter.innerHTML.indexOf('value="a1"') < h.attachFilter.innerHTML.indexOf('value="a2"'));
});

test('mutating lock blocks drag/keyboard reorder, keyboard cancels active drag, and aria-label + repeated live announcements update', async () => {
  const accounts = [
    { id: 'a1', kind: 'qq', email: 'first@qq.com', name: 'First', receiveEpoch: 1 },
    { id: 'a2', kind: 'gmail', email: 'second@gmail.com', name: 'Second', receiveEpoch: 1 },
  ];
  const h = createHarness(accounts);
  const first = h.dom.list.children[0];

  // 新增/移除进行中禁止启动拖拽、键盘排序和提交重排
  h.S.accountListMutating = 1;
  h.events.pointerdown({ target: first.handle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 51, clientX: 70, clientY: 140 });
  assert.equal(h.getAccountDrag(), null);
  assert.equal(h.moveAccountByKeyboard(first.handle, 'ArrowDown'), false);
  assert.equal(await h.commitAccountOrder(['a2', 'a1']), false);
  h.S.accountListMutating = 0;

  // 拖拽中按键盘方向键：先取消活动拖拽并清理浮层，再按键盘方向键完成移动
  h.events.pointerdown({ target: first.handle, button: 0, isPrimary: true, pointerType: 'mouse', pointerId: 52, clientX: 70, clientY: 140 });
  h.events.pointermove({ pointerId: 52, clientX: 70, clientY: 220, preventDefault() {} });
  assert.equal(h.ghosts.length, 1);
  h.onKey({ key: 'ArrowDown', target: first.handle, preventDefault() {} });
  await h.S.accountOrderQueue;
  assert.equal(h.getAccountDrag(), null);
  assert.equal(h.ghosts.length, 0);
  assert.deepEqual(Array.from(h.S.accounts, (a) => a.id), ['a2', 'a1']);
  assert.match(first.handle.attrs['aria-label'], /当前第 2 \/ 2 位/);

  // 重复触发相同失败回滚文案时，live region 文本产生变化以促使读屏重播
  const failH = createHarness(accounts, {
    invokeImpl: async () => { throw '磁盘错误'; },
  });
  await failH.commitAccountOrder(['a2', 'a1']);
  const firstAnnouncement = failH.liveRegion.textContent;
  assert.match(firstAnnouncement, /恢复原顺序/);
  await failH.commitAccountOrder(['a2', 'a1']);
  const secondAnnouncement = failH.liveRegion.textContent;
  assert.match(secondAnnouncement, /恢复原顺序/);
  assert.notEqual(secondAnnouncement, firstAnnouncement);
});
