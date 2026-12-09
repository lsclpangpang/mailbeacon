const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const viewsModule = require('../ui/views.js');
const searchModule = require('../ui/mail-search.js');
const selectionModule = require('../ui/mail-selection.js');
const operationsModule = require('../ui/mail-operations.js');
const productivityModule = require('../ui/productivity-panels.js');
const readerMotionModule = require('../ui/reader-motion.js');
const sidebarCountsModule = require('../ui/sidebar-counts.js');
const bodyCacheModule = require('../ui/body-cache.js');
const threadsModule = require('../ui/threads.js');
const rulesModule = require('../ui/rules.js');
const prefsModule = require('../ui/prefs.js');
const extrasModule = require('../ui/compose-extras.js');
const nativeMenuModule = require('../ui/native-menu.js');
const notificationOpenModule = require('../ui/notification-open.js');
const accountRepairModule = require('../ui/account-repair.js');
const readerNavModule = require('../ui/reader-nav.js');
const editorModule = require('../ui/compose-editor.js');
const quoteModule = require('../ui/compose-quote.js');

const appSource = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
const bootStartIdx = appSource.indexOf('(async function boot()');
const appCoreSource = appSource.slice(0, bootStartIdx);
const bootBodySource = appSource.slice(bootStartIdx, appSource.indexOf('// 第一次添加账号后从欢迎页切到三栏'));

function createFakeClock(initialNow = 100000) {
  let now = initialNow;
  let nextId = 1;
  const timers = new Map();
  class FakeDate extends Date {
    constructor(...args) {
      super(...(args.length ? args : [now]));
    }
    static now() { return now; }
  }
  return {
    FakeDate,
    get now() { return now; },
    get size() { return timers.size; },
    list() { return [...timers.values()]; },
    setTimeout(fn, delay = 0) {
      const id = nextId++;
      const entry = { id, fn, delay, due: now + Math.max(0, Number(delay) || 0) };
      timers.set(id, entry);
      const handle = { id, unref() {} };
      timers.set(handle, entry);
      timers.delete(id);
      return handle;
    },
    clearTimeout(handle) {
      if (handle != null) timers.delete(handle);
    },
    async advance(ms) {
      const target = now + ms;
      while (true) {
        let earliestKey = null;
        let earliest = null;
        for (const [k, entry] of timers.entries()) {
          if (entry.due <= target && (!earliest || entry.due < earliest.due || (entry.due === earliest.due && entry.id < earliest.id))) {
            earliestKey = k;
            earliest = entry;
          }
        }
        if (!earliest) break;
        timers.delete(earliestKey);
        now = earliest.due;
        await earliest.fn();
      }
      now = target;
    },
    async flushAll() {
      let guard = 0;
      while (timers.size && guard++ < 500) {
        let earliestKey = null;
        let earliest = null;
        for (const [k, entry] of timers.entries()) {
          if (!earliest || entry.due < earliest.due || (entry.due === earliest.due && entry.id < earliest.id)) {
            earliestKey = k;
            earliest = entry;
          }
        }
        timers.delete(earliestKey);
        now = Math.max(now, earliest.due);
        await earliest.fn();
      }
    },
  };
}

function createDomElement(selector = '') {
  const attrs = new Map();
  const classes = new Set();
  const listeners = new Map();
  let html = '';
  let text = '';
  const el = {
    id: selector.startsWith('#') ? selector.slice(1) : '',
    hidden: false,
    scrollTop: 0,
    clientHeight: 600,
    scrollHeight: 2400,
    offsetHeight: 260,
    dataset: {},
    style: {
      props: new Map(),
      setProperty(k, v) { this.props.set(k, v); },
      removeProperty(k) { this.props.delete(k); },
    },
    isConnected: true,
    childElementCount: 0,
    innerHTMLWrites: 0,
    scrollListenerAdds: 0,
    rectReads: 0,
    get innerHTML() { return html; },
    set innerHTML(v) {
      el.innerHTMLWrites++;
      html = String(v ?? '');
      el.childElementCount = html.trim() ? 1 : 0;
      el._rows = null;
    },
    get textContent() { return text; },
    set textContent(v) { text = String(v ?? ''); },
    getBoundingClientRect() {
      el.rectReads++;
      return { top: 0, left: 0, bottom: 260, right: 600, width: 600, height: 260 };
    },
    classList: {
      add(c) { classes.add(c); },
      remove(c) { classes.delete(c); },
      toggle(c, force) {
        const next = force === undefined ? !classes.has(c) : !!force;
        if (next) classes.add(c); else classes.delete(c);
        return next;
      },
      contains(c) { return classes.has(c); },
    },
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.has(k) ? attrs.get(k) : null; },
    removeAttribute(k) { attrs.delete(k); },
    focus() {},
    scrollIntoView() {},
    addEventListener(name, fn) {
      if (name === 'scroll') el.scrollListenerAdds++;
      const arr = listeners.get(name) || [];
      arr.push(fn);
      listeners.set(name, arr);
    },
    removeEventListener() {},
    append(child) {
      el._children ||= [];
      el._children.push(child);
      el.childElementCount = el._children.length;
    },
    appendChild(child) {
      el.append(child);
      return child;
    },
    insertAdjacentHTML(_pos, chunk) { html += chunk; },
    querySelector(sub) {
      if (sub === '.rows') {
        if (!el._rows) {
          el._rows = createDomElement('.rows');
          el._rows._win = createDomElement('.rows-window');
          el._rows._top = createDomElement('.rows-top');
          el._rows._bottom = createDomElement('.rows-bottom');
          const origQ = el._rows.querySelector;
          el._rows.querySelector = (s) => {
            if (s === '.rows-window') return el._rows._win;
            if (s === '.rows-top') return el._rows._top;
            if (s === '.rows-bottom') return el._rows._bottom;
            return origQ(s);
          };
        }
        return el._rows;
      }
      if (sub === '.buffer-state') {
        el._bufState ||= createDomElement('.buffer-state');
        return el._bufState;
      }
      if (sub === '[data-action="archive"]') return el._archiveBtn || null;
      return null;
    },
    querySelectorAll(sub) {
      if (sub === '[data-buffer-id]') return el._bufferNodes || [];
      return [];
    },
    closest() { return null; },
    remove() {},
  };
  return el;
}

function makeMail(overrides = {}) {
  const uid = overrides.uid ?? 1;
  return {
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    uid,
    fromName: 'Alice',
    fromAddr: 'alice@example.com',
    to: 'me@example.com',
    recipients: ['me@example.com'],
    subject: `Subject #${uid}`,
    date: 1764580000000 + uid * 1000,
    seen: false,
    flagged: false,
    attachment: false,
    messageId: `<m-${uid}@example.com>`,
    ...overrides,
  };
}

function createHarness({
  invokeHandler = async (cmd) => (cmd === 'get_previews' ? [] : null),
  withRaf = false,
  initialHidden = undefined,
  clock = createFakeClock(),
  withTauriInternals = false,
} = {}) {
  const calls = [];
  const tauriListeners = new Map();
  const docListeners = new Map();
  const rafQueue = new Map();
  let nextRafId = 1;

  const elements = {
    '#sidebar': createDomElement('#sidebar'),
    '#list': createDomElement('#list'),
    '#reader': createDomElement('#reader'),
    '#overlay': createDomElement('#overlay'),
    '#toast': createDomElement('#toast'),
    '#app': createDomElement('#app'),
    '#compose-host': createDomElement('#compose-host'),
    '#compose-dock': createDomElement('#compose-dock'),
    '#rail-expand': createDomElement('#rail-expand'),
  };
  elements['#compose-host'].hidden = true;
  let sendBufferStack = null;
  let activeComposeSheet = null;

  const doc = {
    activeElement: null,
    body: createDomElement('body'),
    documentElement: createDomElement('html'),
    querySelector(sel, root) {
      if (root && root !== doc) return root.querySelector?.(sel) || null;
      if (sel === '#send-buffer-stack') return sendBufferStack;
      if (sel === '.compose-sheet') return activeComposeSheet;
      if (sel === '#c-body') return activeComposeSheet ? activeComposeSheet._body : null;
      if (sel === '.sheet') return activeComposeSheet;
      if (sel === '#list .rows' || sel === '.rows') return elements['#list'].querySelector('.rows');
      return elements[sel] || null;
    },
    querySelectorAll(sel) {
      if (sel === '#list .rows .row[data-open]') return [];
      return [];
    },
    addEventListener(name, fn) {
      const list = docListeners.get(name) || [];
      list.push(fn);
      docListeners.set(name, list);
    },
    createElement(tag) {
      const node = createDomElement(tag);
      return node;
    },
  };
  if (initialHidden !== undefined) doc.hidden = initialHidden;
  const origBodyAppend = doc.body.append;
  doc.body.append = (node) => {
    if (node?.id === 'send-buffer-stack') sendBufferStack = node;
    return origBodyAppend(node);
  };

  const extraGlobals = {
    Date: clock.FakeDate,
    setTimeout: clock.setTimeout.bind(clock),
    clearTimeout: clock.clearTimeout.bind(clock),
    MutationObserver: class { observe() {} disconnect() {} },
  };
  if (withRaf) {
    extraGlobals.requestAnimationFrame = (fn) => {
      const id = nextRafId++;
      rafQueue.set(id, fn);
      return id;
    };
    extraGlobals.cancelAnimationFrame = (id) => {
      rafQueue.delete(id);
    };
  }

  const win = {
    MailBeaconViews: viewsModule,
    MailBeaconSearch: searchModule,
    MailBeaconSelection: selectionModule,
    MailBeaconOperations: operationsModule,
    MailBeaconProductivity: productivityModule,
    MailBeaconReaderMotion: readerMotionModule,
    MailBeaconSidebarCounts: sidebarCountsModule,
    MailBeaconBodyCache: bodyCacheModule,
    MailBeaconThreads: threadsModule,
    MailBeaconRules: rulesModule,
    MailBeaconPrefs: prefsModule,
    MailBeaconExtras: extrasModule,
    MailBeaconNativeMenu: nativeMenuModule,
    MailBeaconNotificationOpen: notificationOpenModule,
    MailBeaconAccountRepair: accountRepairModule,
    MailBeaconReaderNav: readerNavModule,
    MailPulseEditor: editorModule,
    MailPulseQuote: quoteModule,
    addEventListener() {},
    __TAURI__: {
      core: {
        invoke: async (cmd, args = {}) => {
          calls.push({ cmd, args });
          return invokeHandler(cmd, args);
        },
      },
      event: {
        listen: async (name, handler) => {
          const list = tauriListeners.get(name) || [];
          list.push(handler);
          tauriListeners.set(name, list);
          return () => {};
        },
      },
    },
  };
  if (withTauriInternals) win.__TAURI_INTERNALS__ = {};

  const context = vm.createContext({
    window: win,
    document: doc,
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    console,
    structuredClone,
    ...extraGlobals,
  });

  vm.runInContext(
    `${appCoreSource}
    globalThis.__spies = {
      renderCalls: 0,
      loadWindowPreviewsCalls: 0,
      linkifyCalls: 0,
      recipientChipsCalls: 0,
      syncDockedCalls: 0,
    };
    const __origRender = render;
    const __origLoadWindowPreviews = loadWindowPreviews;
    const __origLinkify = linkify;
    const __origRecipientChips = recipientChips;
    const __origSyncDocked = syncDockedComposeLayout;
    globalThis.api = {
      S,
      viewCache,
      suspendDirty,
      activeImagePollers,
      isWindowSuspended,
      scheduleRender,
      onBackendWindowVisibility,
      onDocumentVisibilityChange,
      onTrayCompose,
      runHiddenIdleTrim,
      onMailEvent,
      onSidebarCountsEvent,
      internMessage,
      findMsg,
      updateBadge,
      render: (...a) => render(...a),
      renderSidebar,
      renderList,
      renderReader,
      renderWelcome,
      renderSendBuffer,
      onSendRecord,
      scheduleSidebarCounts,
      refreshSidebarCounts,
      scheduleSearchRefresh,
      refreshChangedFolder,
      loadPreviews,
      loadWindowPreviews,
      paintPreviews,
      updateListWindow,
      openFromNotification,
      initNativeMenu,
      syncNativeMenu,
      paintBatchSelection,
      clearBatch,
      sizeMailImages,
      hydrateRemoteImages,
      createFrameAbortController,
      setAttachmentCenter(mock) { attachmentCenter = mock; },
      getListWindow() { return listWindow; },
      instrumentRenderSpy() {
        render = (...a) => { globalThis.__spies.renderCalls++; return __origRender(...a); };
      },
      instrumentLoadWindowPreviewsSpy() {
        loadWindowPreviews = (...a) => { globalThis.__spies.loadWindowPreviewsCalls++; return __origLoadWindowPreviews(...a); };
      },
      instrumentReaderBuildersSpy() {
        linkify = (...a) => { globalThis.__spies.linkifyCalls++; return __origLinkify(...a); };
        recipientChips = (...a) => { globalThis.__spies.recipientChipsCalls++; return __origRecipientChips(...a); };
        syncDockedComposeLayout = (...a) => { globalThis.__spies.syncDockedCalls++; return __origSyncDocked(...a); };
      },
      spies: globalThis.__spies,
    };`,
    context,
  );

  return {
    ...context.api,
    calls,
    elements,
    doc,
    win,
    clock,
    rafQueue,
    tauriListeners,
    setActiveComposeSheet(sheet) { activeComposeSheet = sheet; },
    getSendBufferStack() { return sendBufferStack; },
    emitDocumentVisibility(hidden) {
      doc.hidden = hidden;
      for (const fn of docListeners.get('visibilitychange') || []) fn();
    },
    async emitTauri(name, payload) {
      for (const fn of tauriListeners.get(name) || []) await fn({ payload });
    },
    flushRaf() {
      const pending = [...rafQueue.entries()];
      rafQueue.clear();
      for (const [, fn] of pending) fn();
    },
    startBoot() {
      return vm.runInContext(bootBodySource, context);
    },
  };
}

test('default visibility in Node VM is not suspended; boot with snap.windowVisible=false suspends UI while keeping Dock badge live', async () => {
  const clock = createFakeClock();
  const h = createHarness({
    clock,
    invokeHandler: async (cmd) => {
      if (cmd === 'snapshot') {
        return {
          windowVisible: false,
          accounts: [{ id: 'a1', name: 'Me', email: 'me@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }],
          live: { a1: { state: 'online', detail: '', unread: 4, inbox: [makeMail({ uid: 1 })], flagsRevision: 1 } },
        };
      }
      if (cmd === 'list_folders') return [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
      if (cmd === 'list_messages') return { items: [makeMail({ uid: 1 })], complete: true };
      if (cmd === 'get_sidebar_counts') return { accounts: [] };
      if (cmd === 'get_previews') return [{ uid: 1, text: 'hello' }];
      return [];
    },
  });

  // Before boot: undefined document.hidden + default backendWindowVisible=true => NOT suspended
  assert.equal(h.isWindowSuspended(), false);

  await h.startBoot();

  assert.equal(h.isWindowSuspended(), true, 'boot with snap.windowVisible=false enters suspended state');
  assert.equal(h.doc.documentElement.dataset.windowHidden, 'true');
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 1, 'Dock badge still updates when booted hidden');
  assert.equal(h.calls.find((c) => c.cmd === 'set_badge').args.count, 4);
  assert.equal(h.calls.filter((c) => c.cmd === 'get_sidebar_counts').length, 0, 'sidebar counts IPC deferred while hidden');
  assert.equal(h.calls.filter((c) => c.cmd === 'get_previews').length, 0, 'preview IPC deferred while hidden');
  assert.equal(h.elements['#list'].innerHTMLWrites, 0, 'list DOM untouched while hidden');

  // Show window via Tauri event -> flushes deferred render, sidebar counts, and previews
  await h.emitTauri('main-window-visibility', { visible: true });
  await clock.advance(200);

  assert.equal(h.isWindowSuspended(), false);
  assert.equal(h.doc.documentElement.dataset.windowHidden, 'false');
  assert.ok(h.elements['#list'].innerHTMLWrites >= 1, 'deferred render flushed on wake');
  assert.equal(h.calls.filter((c) => c.cmd === 'get_sidebar_counts').length, 1, 'deferred sidebar counts flushed once');
  assert.equal(h.calls.filter((c) => c.cmd === 'get_previews').length, 1, 'deferred previews flushed on wake');
});

test('boot() does not let stale snapshot.windowVisible=false overwrite a fresher main-window-visibility visible=true event', async () => {
  const clock = createFakeClock();
  let resolveSnapshot = null;
  const h = createHarness({
    clock,
    invokeHandler: async (cmd) => {
      if (cmd === 'snapshot') {
        return new Promise((resolve) => { resolveSnapshot = resolve; });
      }
      if (cmd === 'list_folders') return [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
      if (cmd === 'list_messages') return { items: [makeMail({ uid: 1 })], complete: true };
      if (cmd === 'get_sidebar_counts') return { accounts: [] };
      if (cmd === 'get_previews') return [];
      return [];
    },
  });

  const bootPromise = h.startBoot();
  // Let listeners register and snapshot invoke begin
  await new Promise((r) => setImmediate(r));
  assert.equal(typeof resolveSnapshot, 'function');

  // Fresh visibility event arrives while snapshot() is still in flight
  await h.emitTauri('main-window-visibility', { visible: true });

  // Stale snapshot resolves with windowVisible: false -> must NOT re-suspend
  resolveSnapshot({
    windowVisible: false,
    accounts: [{ id: 'a1', name: 'Me', email: 'me@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }],
    live: { a1: { state: 'online', detail: '', unread: 1, inbox: [makeMail({ uid: 1 })], flagsRevision: 1 } },
  });
  await bootPromise;

  assert.equal(h.isWindowSuspended(), false, 'fresher main-window-visibility event wins over stale snapshot');
  assert.equal(h.doc.documentElement.dataset.windowHidden, 'false');
});

test('dual-signal suspension defers render/menu/sidebarCounts/previews/search/attachments/folders/sendBuffer/imagePolls while keeping S.live + badge live, and flushes once on resume', async () => {
  const clock = createFakeClock();
  const h = createHarness({
    clock,
    withTauriInternals: true,
    initialHidden: false,
    invokeHandler: async (cmd) => {
      if (cmd === 'get_sidebar_counts') return { accounts: [{ accountId: 'a1', receiveEpoch: 1, folders: [], starred: { value: 2, exact: true }, attachments: { value: 0, exact: true }, sendRecords: { value: 0, exact: true }, localDrafts: { value: 0, exact: true }, outbox: { value: 0, exact: true } }] };
      if (cmd === 'get_previews') return [{ uid: 1, text: 'preview text' }];
      if (cmd === 'list_messages') return { items: [makeMail({ uid: 1, seen: true }), makeMail({ uid: 2 })], complete: true };
      if (cmd === 'search_mail') return { items: [makeMail({ uid: 1 })], coverage: [] };
      if (cmd === 'fetch_mail_image') throw new Error('offline');
      return null;
    },
  });
  h.instrumentRenderSpy();

  h.S.accounts = [
    { id: 'a1', name: 'A1', email: 'a1@example.com', receiveEpoch: 1, connectionRevision: 1, receiveProtocol: 'imap' },
    { id: 'a2', name: 'A2', email: 'a2@example.com', receiveEpoch: 1, connectionRevision: 1, receiveProtocol: 'imap' },
  ];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';
  h.S.folders.a1 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
  h.S.live.a1 = { state: 'online', detail: '', unread: 1, receiveEpoch: 1 };
  const m1 = h.internMessage(makeMail({ uid: 1, seen: false }), 1);
  h.S.lists.set('a1|INBOX', [m1]);
  await h.initNativeMenu();
  await Promise.resolve();

  let attachmentRefreshes = 0;
  h.setAttachmentCenter({ scheduleRefresh() { attachmentRefreshes++; }, dropSource() {}, dispose() {} });

  // Active send buffer countdown + active stalled sizeMailImages & hydrateRemoteImages polls before hiding
  h.S.bufferRecords = [{ id: 'buf1', accountId: 'a1', status: 'buffered', version: 1, deadline: clock.now + 10000, subject: 'Hi' }];
  h.renderSendBuffer();
  const stalledImg = { tagName: 'IMG', complete: false, naturalWidth: 0, loadedAttr: false, toggleAttribute(_k, v) { this.loadedAttr = v; } };
  const fakeDoc = { readyState: 'complete', documentElement: {}, addEventListener() {}, querySelectorAll: () => [stalledImg] };
  const imgAbort = h.createFrameAbortController();
  let fitCount = 0;
  h.sizeMailImages(fakeDoc, () => { fitCount++; }, imgAbort.signal);

  const lateRemoteImg = {
    tagName: 'IMG',
    src: 'https://example.com/hero.png',
    complete: false,
    naturalWidth: 0,
    dataset: {},
    getAttribute: (n) => (n === 'src' ? 'https://example.com/hero.png' : ''),
    hasAttribute: () => false,
    removeAttribute() {},
    addEventListener() {},
    removeEventListener() {},
  };
  let hydrateStatus = null;
  const hydrateAbort = h.createFrameAbortController();
  await h.hydrateRemoteImages({ querySelectorAll: () => [lateRemoteImg] }, null, hydrateAbort.signal, {
    forceRetry: true,
    onStatus: (st) => { hydrateStatus = st; },
  });
  assert.equal(hydrateStatus?.state, 'error');

  // Reset counters right before hiding
  h.calls.length = 0;
  h.spies.renderCalls = 0;
  h.elements['#list'].innerHTMLWrites = 0;

  // 1) Suspend via backend event (even though document.hidden === false)
  h.onBackendWindowVisibility({ visible: false });
  assert.equal(h.isWindowSuspended(), true);
  assert.equal(h.doc.documentElement.dataset.windowHidden, 'true');

  // Advance 5 seconds while hidden: sendBuffer 250ms tick & 80ms/100ms image polls must stay paused
  const fitBeforeHidden = fitCount;
  await clock.advance(5000);
  assert.equal(fitCount, fitBeforeHidden, 'image polling paused while hidden');
  // Only the 90s hidden idle trim timer should exist
  assert.equal(clock.list().every((t) => t.delay === 90000), true, 'no 250ms/80ms/100ms/150ms timers firing while hidden');

  // Trigger background activity while hidden
  h.onMailEvent({ type: 'unread', accountId: 'a1', count: 5, flagsRevision: 3 });
  h.onMailEvent({ type: 'flags', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 700, flagsRevision: 4, minUid: 1, items: [{ uid: 1, seen: true, flagged: true }] });
  h.onMailEvent({ type: 'newMail', accountId: 'a1', receiveEpoch: 1, connectionRevision: 1, messages: [makeMail({ uid: 2, seen: false })] });
  h.onMailEvent({ type: 'localIndex' });
  h.onMailEvent({ type: 'folderChanged', accountId: 'a1', receiveEpoch: 1, connectionRevision: 1, folder: 'INBOX' });
  h.S.query = 'hello';
  h.S.searching = true;
  h.scheduleSearchRefresh();
  h.syncNativeMenu();
  await new Promise((r) => setImmediate(r));

  // Lightweight state & Dock badge MUST stay live
  assert.equal(h.S.live.a1.unread, 5, 'S.live stays updated while hidden');
  assert.equal(m1.seen, true, 'in-memory message flags stay updated while hidden');
  assert.equal(h.S.lists.get('a1|INBOX').some((m) => m.uid === 2), true, 'newMail added to S.lists while hidden');
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 1, 'updateBadge stays active while hidden');
  assert.equal(h.calls.find((c) => c.cmd === 'set_badge').args.count, 5);

  // Heavy UI/IPC work MUST be deferred while hidden
  assert.equal(h.elements['#list'].innerHTMLWrites, 0, 'renderList deferred while hidden');
  assert.equal(h.calls.filter((c) => c.cmd === 'set_native_menu_state').length, 0, 'syncNativeMenu deferred while hidden');
  assert.equal(h.calls.filter((c) => c.cmd === 'get_sidebar_counts').length, 0, 'get_sidebar_counts deferred while hidden');
  assert.equal(h.calls.filter((c) => c.cmd === 'get_previews').length, 0, 'loadPreviews deferred while hidden');
  assert.equal(h.calls.filter((c) => c.cmd === 'list_messages').length, 0, 'refreshChangedFolder deferred while hidden');
  assert.equal(h.calls.filter((c) => c.cmd === 'search_mail').length, 0, 'search refresh deferred while hidden');
  assert.equal(attachmentRefreshes, 0, 'attachmentCenter.scheduleRefresh deferred while hidden');

  // Images finish loading while hidden -> picked up on wake re-check
  stalledImg.complete = true;
  stalledImg.naturalWidth = 100;
  lateRemoteImg.complete = true;
  lateRemoteImg.naturalWidth = 240;

  // Resume via backend visible: true -> single coalesced flush
  h.onBackendWindowVisibility({ visible: true });
  await new Promise((r) => setImmediate(r));
  assert.equal(h.isWindowSuspended(), false);
  assert.equal(h.doc.documentElement.dataset.windowHidden, 'false');
  assert.equal(attachmentRefreshes, 1, 'attachmentCenter flushed once on wake');
  assert.ok(fitCount > fitBeforeHidden, 'sizeMailImages poller re-checked completed image on wake');
  assert.equal(stalledImg.loadedAttr, true);
  assert.equal(hydrateStatus?.state, 'loaded', 'hydrateRemoteImages poller re-checked late-loaded image on wake');

  // Flush debounced resume timers (150ms sidebar/search, 250ms sendBuffer)
  await clock.advance(400);
  await new Promise((r) => setImmediate(r));
  assert.equal(h.calls.filter((c) => c.cmd === 'list_messages').length, 1, 'deferred folder refresh ran once on wake');
  assert.equal(h.calls.filter((c) => c.cmd === 'search_mail').length, 1, 'deferred search refresh ran once on wake');
  assert.equal(h.calls.filter((c) => c.cmd === 'get_sidebar_counts').length, 1, 'deferred sidebarCounts flushed once');
  assert.ok(h.calls.filter((c) => c.cmd === 'set_native_menu_state').length >= 1, 'deferred native menu flushed on wake');
  assert.ok(h.calls.filter((c) => c.cmd === 'get_previews').length >= 1, 'deferred previews flushed on wake');
  assert.ok(clock.list().some((t) => t.delay === 250), 'sendBuffer 250ms countdown resumed immediately on wake');

  // Single-account sidebarCounts accumulation while hidden preserves accountId scope on wake
  h.calls.length = 0;
  h.emitDocumentVisibility(true);
  assert.equal(h.isWindowSuspended(), true, 'document.hidden=true suspends even when backendWindowVisible=true');
  assert.equal(h.doc.documentElement.dataset.windowHidden, 'true');
  h.scheduleSidebarCounts({ accountId: 'a1' });
  h.scheduleSidebarCounts({ accountId: 'a1' });
  assert.equal(h.calls.filter((c) => c.cmd === 'get_sidebar_counts').length, 0);
  h.emitDocumentVisibility(false);
  assert.equal(h.isWindowSuspended(), false);
  assert.equal(h.doc.documentElement.dataset.windowHidden, 'false');
  await clock.advance(200);
  const scopedCalls = h.calls.filter((c) => c.cmd === 'get_sidebar_counts');
  assert.equal(scopedCalls.length, 1, 'accumulated single-account sidebarCounts fires once on wake');
  assert.equal(scopedCalls[0].args.accountId, 'a1', 'single-account scope preserved across suspension');
  imgAbort.abort();
  hydrateAbort.abort();
});

test('foreground wake race (#9 Point 2.2): main-window-visibility visible=true + open-mail or tray-compose executes immediately even while document.hidden is still true', async () => {
  const clock = createFakeClock();
  const h = createHarness({
    clock,
    initialHidden: true,
    invokeHandler: async (cmd, args) => {
      if (cmd === 'get_message_ref') {
        return {
          source: args.source,
          message: { subject: 'Urgent Alert', from: { name: 'Ops', addr: 'ops@example.com' }, to: [], cc: [], text: 'Action needed', uidValidity: 700, attachments: [] },
          localOnly: false,
        };
      }
      if (cmd === 'list_messages') return { items: [makeMail({ uid: 42, folder: 'Alerts' })], complete: true };
      if (cmd === 'get_previews') return [];
      return null;
    },
  });

  h.S.accounts = [{ id: 'a1', name: 'Me', email: 'me@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Alerts', name: 'Alerts', role: 'other' },
  ];
  const alertMail = h.internMessage(makeMail({ uid: 42, folder: 'Alerts', subject: 'Urgent Alert' }), 1);
  h.S.lists.set('a1|Alerts', [alertMail]);

  // Enter hidden state (both backend=false and document.hidden=true)
  h.onBackendWindowVisibility({ visible: false });
  assert.equal(h.isWindowSuspended(), true);

  // 1) Backend shows window + emits open-mail BEFORE WKWebView flips document.hidden to false
  h.onBackendWindowVisibility({ visible: true });
  assert.equal(h.doc.hidden, true, 'document.hidden is still true during wake race');
  assert.equal(h.isWindowSuspended(), false, 'wakingFromBackend keeps window unsuspended');

  await h.openFromNotification({ accountId: 'a1', folder: 'Alerts', uid: 42, receiveEpoch: 1, uidValidity: 700 });
  assert.equal(h.S.folder, 'Alerts');
  assert.equal(h.S.sel?.uid, 42);
  assert.equal(h.calls.some((c) => c.cmd === 'get_message_ref'), true, 'openFromNotification fetched message immediately');
  assert.match(h.elements['#reader'].innerHTML, /Urgent Alert/, 'reader rendered immediately despite document.hidden === true');

  // Now WKWebView fires visibilitychange(hidden=false) 1-2 frames later -> clears wakingFromBackend
  h.emitDocumentVisibility(false);
  assert.equal(h.isWindowSuspended(), false);

  // 2) Re-hide, then trigger tray-compose directly while document.hidden === true
  h.emitDocumentVisibility(true);
  h.onBackendWindowVisibility({ visible: false });
  assert.equal(h.isWindowSuspended(), true);

  await h.onTrayCompose();
  assert.equal(h.isWindowSuspended(), false, 'onTrayCompose wakes immediately');
  assert.match(h.elements['#overlay'].innerHTML, /compose-sheet/, 'compose sheet opened immediately without being swallowed');

  // 3) If document.hidden stays true after 500ms fallback, wakingFromBackend expires and re-suspends
  await clock.advance(500);
  assert.equal(h.isWindowSuspended(), true, 're-suspends after 500ms fallback when document.hidden remains true');

  // 4) Rapid visible=true then visible=false cancels wakingFromBackend immediately
  h.onBackendWindowVisibility({ visible: true });
  assert.equal(h.isWindowSuspended(), false);
  h.onBackendWindowVisibility({ visible: false });
  assert.equal(h.isWindowSuspended(), true, 'visible=false immediately clears wakingFromBackend');
});

test('hidden idle trim (90s): clears viewCache, evicts non-active folders + unreferenced entities, trims S.results when not searching, while preserving INBOX, active folder, S.sel, compose targets, and undo-send buffer', async () => {
  const clock = createFakeClock();
  const h = createHarness({ clock, initialHidden: false });

  h.S.accounts = [
    { id: 'a1', name: 'A1', email: 'a1@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' },
    { id: 'a2', name: 'A2', email: 'a2@example.com', receiveEpoch: 1, receiveProtocol: 'imap' },
  ];
  h.S.acct = 'a1';
  h.S.folder = 'Work';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Work', name: 'Work', role: 'other' },
    { path: 'Sent', name: 'Sent', role: 'sent' },
    { path: '[Gmail]/All Mail', name: 'All Mail', role: 'all' },
    { path: 'PinnedSel', name: 'PinnedSel', role: 'other' },
    { path: 'ComposeSrc', name: 'ComposeSrc', role: 'other' },
  ];

  // Shared Gmail logical message in INBOX and [Gmail]/All Mail
  const inbox1 = h.internMessage(makeMail({ accountId: 'a1', folder: 'INBOX', uid: 1, gmMsgid: 'gm-shared' }), 1);
  const allMailShared = h.internMessage(makeMail({ accountId: 'a1', folder: '[Gmail]/All Mail', uid: 101, gmMsgid: 'gm-shared' }), 1);
  const allMailOnly = h.internMessage(makeMail({ accountId: 'a1', folder: '[Gmail]/All Mail', uid: 102, gmMsgid: 'gm-only' }), 1);
  const inbox2 = h.internMessage(makeMail({ accountId: 'a2', folder: 'INBOX', uid: 2 }), 1);
  const workMsg = h.internMessage(makeMail({ accountId: 'a1', folder: 'Work', uid: 3 }), 1);
  const sentMsg = h.internMessage(makeMail({ accountId: 'a1', folder: 'Sent', uid: 4 }), 1);
  const selMsg = h.internMessage(makeMail({ accountId: 'a1', folder: 'PinnedSel', uid: 5 }), 1);
  const composeMsg = h.internMessage(makeMail({ accountId: 'a1', folder: 'ComposeSrc', uid: 6 }), 1);

  h.S.lists.set('a1|INBOX', [inbox1]);
  h.S.lists.set('a2|INBOX', [inbox2]);
  h.S.lists.set('a1|Work', [workMsg]);
  h.S.lists.set('a1|Sent', [sentMsg]);
  h.S.lists.set('a1|[Gmail]/All Mail', [allMailShared, allMailOnly]);
  h.S.lists.set('a1|PinnedSel', [selMsg]);
  h.S.lists.set('a1|ComposeSrc', [composeMsg]);
  h.S.exhausted.add('a1|Sent');
  h.S.morePages.set('a1|[Gmail]/All Mail', true);
  h.S.results.set('__search', { query: 'old', items: [sentMsg] });
  h.S.sel = { accountId: 'a1', folder: 'PinnedSel', uid: 5 };
  h.S.bufferRecords = [{ id: 'send-1', accountId: 'a1', status: 'buffered', version: 1, deadline: clock.now + 30000 }];
  h.S.bufferDrafts = [{ subject: 'Undo draft', draftRef: { accountId: 'a1', folder: '__local_drafts', uid: 99 } }];
  const composeSheet = { dataset: { mode: 'expanded' }, _replySource: { accountId: 'a1', folder: 'ComposeSrc', uid: 6 } };
  h.setActiveComposeSheet(composeSheet);

  h.viewCache.put({ accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 700, uid: 1 }, { html: '<p>big body</p>', text: 'big body' });
  assert.equal(h.viewCache.stats().size, 1);

  // Hiding for 60s then resuming MUST cancel trim timer
  h.onBackendWindowVisibility({ visible: false });
  await clock.advance(60000);
  h.onBackendWindowVisibility({ visible: true });
  await clock.advance(60000);
  assert.equal(h.viewCache.stats().size, 1, 'resuming before 90s cancels idle trim');
  assert.equal(h.S.lists.has('a1|Sent'), true);

  // Continuously hidden for 90s fires idle trim
  h.onBackendWindowVisibility({ visible: false });
  await clock.advance(90000);

  assert.equal(h.viewCache.stats().size, 0, 'viewCache cleared after 90s hidden');
  assert.equal(h.S.lists.has('a1|INBOX'), true, 'a1 INBOX retained');
  assert.equal(h.S.lists.has('a2|INBOX'), true, 'a2 INBOX retained');
  assert.equal(h.S.lists.has('a1|Work'), true, 'current S.folder retained');
  assert.equal(h.S.lists.has('a1|PinnedSel'), true, 'folder containing S.sel retained');
  assert.equal(h.S.lists.has('a1|ComposeSrc'), true, 'folder containing active compose target retained');

  assert.equal(h.S.lists.has('a1|Sent'), false, 'inactive Sent folder evicted');
  assert.equal(h.S.lists.has('a1|[Gmail]/All Mail'), false, 'inactive All Mail folder evicted');
  assert.equal(h.S.exhausted.has('a1|Sent'), false, 'evicted folder exhausted flag cleared');
  assert.equal(h.S.morePages.has('a1|[Gmail]/All Mail'), false, 'evicted folder morePages cleared');
  assert.equal(h.S.results.size, 0, 'S.results trimmed when !searchActive()');

  // Unreferenced entities GC'd from S.messages / S.byLocation / S.byLogicalId
  assert.equal(h.findMsg({ accountId: 'a1', folder: 'Sent', uid: 4 }), null, 'evicted Sent entity GCd');
  assert.equal(h.findMsg({ accountId: 'a1', folder: '[Gmail]/All Mail', uid: 102 }), null, 'evicted All Mail entity GCd');
  assert.equal(h.S.byLogicalId.has('a1|1|gm:gm-only'), false, 'evicted-only logicalId pruned');
  assert.equal(h.S.byLogicalId.get('a1|1|gm:gm-shared')?.size, 1, 'shared Gmail logicalId keeps INBOX sk and drops evicted All Mail sk');
  assert.ok(h.findMsg({ accountId: 'a1', folder: 'INBOX', uid: 1 }), 'INBOX entity still indexed');
  assert.ok(h.findMsg({ accountId: 'a1', folder: 'PinnedSel', uid: 5 }), 'S.sel entity still indexed');
  assert.ok(h.findMsg({ accountId: 'a1', folder: 'ComposeSrc', uid: 6 }), 'compose target entity still indexed');

  // Undo-send buffer and compose drafts completely untouched
  assert.equal(h.S.bufferRecords.length, 1);
  assert.equal(h.S.bufferDrafts.length, 1);

  // When searchActive() is true, S.results and its referenced entities are preserved across idle trim
  const searchOnlyMsg = h.internMessage(makeMail({ accountId: 'a1', folder: 'Archive', uid: 77 }), 1);
  h.S.searching = true;
  h.S.query = 'invoice';
  h.S.results.set('__search', { query: 'invoice', items: [searchOnlyMsg] });
  h.runHiddenIdleTrim();
  assert.equal(h.S.results.has('__search'), true, 'active search results preserved during hidden idle trim');
  assert.ok(h.findMsg({ accountId: 'a1', folder: 'Archive', uid: 77 }), 'entity referenced by active search results retained');
});

test('scheduleRender() coalesces bursts via requestAnimationFrame and falls back synchronously when rAF is unavailable', () => {
  // 1) With requestAnimationFrame
  const hRaf = createHarness({ withRaf: true });
  hRaf.instrumentRenderSpy();
  hRaf.S.accounts = [{ id: 'a1', name: 'A1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  hRaf.S.acct = 'a1';
  hRaf.S.folders.a1 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
  hRaf.S.live.a1 = { state: 'connecting', detail: '', unread: 0, receiveEpoch: 1 };
  const m = hRaf.internMessage(makeMail({ uid: 1, seen: false }), 1);
  hRaf.S.lists.set('a1|INBOX', [m]);

  // Burst of 4 background events in one tick
  hRaf.onMailEvent({ type: 'status', accountId: 'a1', state: 'online', detail: '' });
  hRaf.onMailEvent({ type: 'unread', accountId: 'a1', count: 3, flagsRevision: 2 });
  hRaf.onMailEvent({ type: 'flags', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 700, flagsRevision: 3, minUid: 1, items: [{ uid: 1, seen: true, flagged: false }] });
  hRaf.onMailEvent({ type: 'newMail', accountId: 'a1', receiveEpoch: 1, messages: [makeMail({ uid: 2 })] });

  assert.equal(hRaf.spies.renderCalls, 0, 'background burst does not synchronously render when rAF is present');
  assert.equal(hRaf.rafQueue.size, 1, 'multiple events coalesce into a single rAF');

  hRaf.flushRaf();
  assert.equal(hRaf.spies.renderCalls, 1, 'single render executes on animation frame');

  // Direct synchronous render() cancels a pending rAF so it does not double-render
  hRaf.scheduleRender();
  assert.equal(hRaf.rafQueue.size, 1);
  hRaf.render();
  assert.equal(hRaf.spies.renderCalls, 2);
  assert.equal(hRaf.rafQueue.size, 0, 'direct render cancels pending rAF');
  hRaf.flushRaf();
  assert.equal(hRaf.spies.renderCalls, 2, 'no duplicate render on next frame');

  // 2) Without requestAnimationFrame (Node VM fallback)
  const hSync = createHarness({ withRaf: false });
  hSync.instrumentRenderSpy();
  hSync.S.accounts = [{ id: 'a1', name: 'A1', email: 'a1@example.com', receiveEpoch: 1 }];
  hSync.S.acct = 'a1';
  hSync.S.folders.a1 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
  hSync.S.live.a1 = { state: 'connecting', detail: '', unread: 0, receiveEpoch: 1 };
  hSync.onMailEvent({ type: 'unread', accountId: 'a1', count: 2, flagsRevision: 1 });
  assert.equal(hSync.spies.renderCalls, 1, 'synchronous fallback renders immediately when rAF is unavailable');
});

test('renderList() visible-window signature guard skips redundant DOM teardown & loadWindowPreviews and accurately invalidates on visible changes', () => {
  const h = createHarness();
  h.instrumentLoadWindowPreviewsSpy();
  h.S.accounts = [{ id: 'a1', name: 'Me', email: 'me@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';
  h.S.folders.a1 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];

  // Create 200 messages (> VIRTUAL_MIN = 120) so virtual window + loadWindowPreviews are exercised
  const items = Array.from({ length: 200 }, (_, i) => h.internMessage(makeMail({ uid: 200 - i, date: 1764580000000 + (200 - i) * 1000 }), 1));
  h.S.lists.set('a1|INBOX', items);

  // First render writes DOM and loads window previews
  h.renderList();
  assert.equal(h.elements['#list'].innerHTMLWrites, 1);
  assert.equal(h.spies.loadWindowPreviewsCalls, 1);

  // Identical second render skips innerHTML teardown, scroll binding, and loadWindowPreviews completely
  h.renderList();
  assert.equal(h.elements['#list'].innerHTMLWrites, 1, 'identical renderList skips innerHTML teardown');
  assert.equal(h.spies.loadWindowPreviewsCalls, 1, 'identical renderList skips loadWindowPreviews');

  // Scroll via updateListWindow() keeps signature synced so subsequent no-op renderList still skips teardown
  const w = h.getListWindow();
  w.rowsEl.scrollTop = 50 * 66;
  h.updateListWindow();
  assert.equal(h.spies.loadWindowPreviewsCalls, 2, 'scroll loads newly visible window previews');
  h.renderList();
  assert.equal(h.elements['#list'].innerHTMLWrites, 1, 'post-scroll no-op renderList still skips full list rebuild');

  // Scroll back to top so row 0 (uid 200) is visible again
  w.rowsEl.scrollTop = 0;
  h.updateListWindow();

  // Visible mutations MUST invalidate signature and re-render
  const assertInvalidates = (label, mutate) => {
    const before = h.elements['#list'].innerHTMLWrites;
    mutate();
    h.renderList();
    assert.equal(h.elements['#list'].innerHTMLWrites, before + 1, `${label} must invalidate list signature`);
  };

  assertInvalidates('seen flag change', () => { items[0].seen = true; });
  assertInvalidates('flagged change', () => { items[0].flagged = true; });
  assertInvalidates('preview update', () => { h.S.previews.set('a1|INBOX|200|1|700', 'Fresh preview snippet'); });
  assertInvalidates('selection change', () => { h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 200 }; });
  assertInvalidates('moving spinner', () => { h.S.moving.add('a1|INBOX|200'); });
  assertInvalidates('pendingFlag spinner', () => { h.S.flagOperations.set(selectionModule.key(items[0]), { action: 'flagged', value: false }); });
  assertInvalidates('batchMode toggle', () => { h.S.batchMode = true; });
  assertInvalidates('filter change', () => { h.S.batchMode = false; h.S.filter = 'unread'; });
  assertInvalidates('threads toggle', () => { h.S.filter = 'all'; h.S.threads = true; });

  // Returning from productivity list (__snoozed) clears _renderSig and listWindow, and re-renders normal list
  h.S.threads = false;
  h.S.folder = '__snoozed';
  h.renderList();
  assert.equal(h.elements['#list']._renderSig, '');
  assert.equal(h.getListWindow(), null, 'productivity view clears stale listWindow');
  const writesBeforeReturn = h.elements['#list'].innerHTMLWrites;
  h.S.folder = 'INBOX';
  h.renderList();
  assert.equal(h.elements['#list'].innerHTMLWrites, writesBeforeReturn + 1, 'returning from productivity view rebuilds normal list');

  // Critical #1 regression: paintBatchSelection() mutates DOM directly and MUST invalidate list._renderSig
  // so clearing batch back to empty rebuilds #list instead of hitting the pre-drag empty signature.
  h.S.batchMode = true;
  h.S.batch.clear();
  h.renderList();
  const writesAfterEmptyBatch = h.elements['#list'].innerHTMLWrites;
  h.S.batch.add(selectionModule.key(items[0]));
  h.paintBatchSelection();
  assert.equal(h.elements['#list']._renderSig, '', 'paintBatchSelection invalidates list._renderSig');
  h.clearBatch({ exit: false });
  h.renderList();
  assert.equal(h.elements['#list'].innerHTMLWrites, writesAfterEmptyBatch + 1, 'clearing dragged batch selection must re-render #list instead of skipping');
});

test('review regressions: idle trim clears loading/localLoading, stale listWindow never fetches previews on productivity wake, activeImagePollers never leaks without signal, and mid-flight hide defers remote sidebar refresh', async () => {
  const clock = createFakeClock();
  let releaseSidebarLocal = null;
  const h = createHarness({
    clock,
    initialHidden: false,
    invokeHandler: async (cmd) => {
      if (cmd === 'get_sidebar_counts') {
        await new Promise((r) => { releaseSidebarLocal = r; });
        return { accounts: [] };
      }
      if (cmd === 'refresh_sidebar_counts') return { accounts: [] };
      if (cmd === 'fetch_mail_image') throw new Error('network failed');
      if (cmd === 'get_previews') return [];
      return null;
    },
  });
  h.S.accounts = [{ id: 'a1', name: 'A1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Sent', name: 'Sent', role: 'sent' },
  ];

  // 1) Important #2: idle trim clears S.loading, S.localLoading, and bumps S.localPageSeq for evicted folders
  const sentMail = h.internMessage(makeMail({ folder: 'Sent', uid: 10 }), 1);
  h.S.lists.set('a1|Sent', [sentMail]);
  h.S.loading.add('a1|Sent');
  h.S.localLoading.add('a1|Sent');
  h.S.localPageSeq.set('a1|Sent', 3);
  h.onBackendWindowVisibility({ visible: false });
  await clock.advance(90000);
  assert.equal(h.S.lists.has('a1|Sent'), false);
  assert.equal(h.S.loading.has('a1|Sent'), false, 'evicted folder cleared from S.loading');
  assert.equal(h.S.localLoading.has('a1|Sent'), false, 'evicted folder cleared from S.localLoading');
  assert.equal(h.S.localPageSeq.get('a1|Sent'), 4, 'evicted folder localPageSeq bumped');

  // Minor #3: redundant hidden event after 90s trim already fired must not re-arm another 90s timer
  h.onBackendWindowVisibility({ visible: false });
  assert.equal(clock.list().some((t) => t.delay === 90000), false, 'redundant hidden event does not re-arm idle trim');
  h.onBackendWindowVisibility({ visible: true });

  // 2) Important #3: waking while on productivity folder (__snoozed) or after renderWelcome() must not fetch previews for old listWindow
  const bigList = Array.from({ length: 140 }, (_, i) => h.internMessage(makeMail({ uid: 500 - i }), 1));
  h.S.lists.set('a1|INBOX', bigList);
  h.renderList();
  assert.ok(h.getListWindow(), 'virtual list populated listWindow');
  h.S.folder = '__snoozed';
  h.renderList();
  assert.equal(h.getListWindow(), null, 'switching to __snoozed clears listWindow');
  h.calls.length = 0;
  h.onBackendWindowVisibility({ visible: false });
  h.suspendDirty.previews = true;
  h.onBackendWindowVisibility({ visible: true });
  assert.equal(h.calls.filter((c) => c.cmd === 'get_previews').length, 0, 'waking on productivity view must not invoke get_previews');
  // renderWelcome also clears listWindow
  h.S.folder = 'INBOX';
  h.renderList();
  assert.ok(h.getListWindow());
  h.renderWelcome();
  assert.equal(h.getListWindow(), null, 'renderWelcome clears stale listWindow');

  // 3) Important #4: activeImagePollers cleans up on completion and on 150-tick cap even with signal = null
  const stalledImg = { tagName: 'IMG', complete: false, naturalWidth: 0, toggleAttribute() {} };
  h.sizeMailImages({ readyState: 'complete', documentElement: {}, addEventListener() {}, querySelectorAll: () => [stalledImg] }, () => {}, null);
  assert.equal(h.activeImagePollers.size, 1);
  await clock.advance(20000);
  assert.equal(h.activeImagePollers.size, 0, 'sizeMailImages poller removed after cap without signal');

  const brokenImg = {
    tagName: 'IMG',
    src: 'https://example.com/x.png',
    complete: false,
    naturalWidth: 0,
    dataset: {},
    getAttribute: (n) => (n === 'src' ? 'https://example.com/x.png' : ''),
    hasAttribute: () => false,
    removeAttribute() {},
    addEventListener() {},
    removeEventListener() {},
  };
  await h.hydrateRemoteImages({ querySelectorAll: () => [brokenImg] }, null, null, { forceRetry: true });
  assert.equal(h.activeImagePollers.size, 1);
  await clock.advance(20000);
  assert.equal(h.activeImagePollers.size, 0, 'hydrateRemoteImages poller removed after cap without signal');

  // Already-aborted signal must not register in activeImagePollers
  const abortedCtrl = h.createFrameAbortController();
  abortedCtrl.abort();
  h.sizeMailImages({ readyState: 'complete', documentElement: {}, addEventListener() {}, querySelectorAll: () => [stalledImg] }, () => {}, abortedCtrl.signal);
  assert.equal(h.activeImagePollers.size, 0, 'aborted signal never registers poller');

  // 4) Minor #5: hiding mid-flight during get_sidebar_counts defers remote refresh_sidebar_counts until wake
  h.calls.length = 0;
  h.scheduleSidebarCounts({ accountId: 'a1', remote: true, force: true, folders: ['INBOX'] });
  const refreshPromise = clock.advance(150);
  await new Promise((r) => setImmediate(r));
  assert.equal(typeof releaseSidebarLocal, 'function');
  // Window hides while get_sidebar_counts is in flight
  h.onBackendWindowVisibility({ visible: false });
  releaseSidebarLocal();
  await refreshPromise;
  await new Promise((r) => setImmediate(r));
  assert.equal(h.calls.filter((c) => c.cmd === 'refresh_sidebar_counts').length, 0, 'remote sidebar refresh deferred when suspended mid-flight');

  // Wake -> deferred remote refresh runs cleanly
  releaseSidebarLocal = null;
  h.onBackendWindowVisibility({ visible: true });
  const wakePromise = clock.advance(150);
  await new Promise((r) => setImmediate(r));
  releaseSidebarLocal?.();
  await wakePromise;
  await new Promise((r) => setImmediate(r));
  assert.equal(h.calls.filter((c) => c.cmd === 'refresh_sidebar_counts').length, 1, 'deferred remote sidebar refresh runs on wake');
});

test('renderReader() computes sig before building HTML strings and avoids redundant syncDockedComposeLayout reads on unchanged sig', () => {
  const h = createHarness();
  h.instrumentReaderBuildersSpy();
  h.S.accounts = [{ id: 'a1', name: 'Me', email: 'me@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Archive', name: '归档', role: 'archive' },
  ];
  const m = h.internMessage(makeMail({ uid: 1, subject: 'Hello Reader' }), 1);
  h.S.lists.set('a1|INBOX', [m]);
  h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 1 };
  h.S.msg = {
    subject: 'Hello Reader',
    from: { name: 'Alice', addr: 'alice@example.com' },
    to: [{ name: 'Me', addr: 'me@example.com' }],
    cc: [],
    text: 'Check https://example.com for details',
    attachments: [],
    uidValidity: 700,
  };

  // First render builds toolbar + card + calls syncDockedComposeLayout
  h.renderReader();
  assert.equal(h.spies.linkifyCalls, 1);
  assert.equal(h.spies.recipientChipsCalls, 1);
  assert.equal(h.spies.syncDockedCalls, 1);
  assert.equal(h.elements['#reader'].innerHTMLWrites, 1);

  // Repeated renderReader() with unchanged sig must NOT rebuild card/toolbar HTML or call syncDockedComposeLayout
  h.renderReader();
  h.renderReader();
  assert.equal(h.spies.linkifyCalls, 1, 'unchanged sig skips building body HTML');
  assert.equal(h.spies.recipientChipsCalls, 1, 'unchanged sig skips building recipient chips HTML');
  assert.equal(h.spies.syncDockedCalls, 1, 'unchanged sig skips redundant syncDockedComposeLayout');
  assert.equal(h.elements['#reader'].innerHTMLWrites, 1);

  // Changing compose state triggers syncDockedComposeLayout even while reader sig is unchanged
  const sheet = createDomElement('.compose-sheet');
  sheet.dataset.mode = 'inline';
  h.elements['#compose-host'].hidden = false;
  h.setActiveComposeSheet(sheet);
  h.renderReader();
  assert.equal(h.spies.linkifyCalls, 1, 'reader HTML still skipped');
  assert.equal(h.spies.syncDockedCalls, 2, 'compose state change triggers syncDockedComposeLayout');
  const rectsAfterFirst = h.elements['#compose-host'].rectReads;
  assert.ok(rectsAfterFirst >= 1);

  // Another unchanged render with same inline compose skips layout read again
  h.renderReader();
  assert.equal(h.spies.syncDockedCalls, 2, 'steady inline compose skips redundant syncDockedComposeLayout');
  assert.equal(h.elements['#compose-host'].rectReads, rectsAfterFirst);

  // Unselected repeated renderReader() skips empty HTML rebuild & layout reads
  h.S.sel = null;
  h.S.msg = null;
  h.renderReader();
  const emptyWrites = h.elements['#reader'].innerHTMLWrites;
  const dockedAfterEmpty = h.spies.syncDockedCalls;
  h.renderReader();
  assert.equal(h.elements['#reader'].innerHTMLWrites, emptyWrites, 'repeated empty reader skips innerHTML rebuild');
  assert.equal(h.spies.syncDockedCalls, dockedAfterEmpty, 'repeated empty reader skips syncDockedComposeLayout');
});
