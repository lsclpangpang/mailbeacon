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

const appSource = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
const appCoreSource = appSource.slice(0, appSource.indexOf('(async function boot()'));
const dropdownSource = fs.readFileSync(require.resolve('../ui/dropdown.js'), 'utf8');

function createDomElement(selector = '') {
  const attrs = new Map();
  const classes = new Set();
  return {
    id: selector.startsWith('#') ? selector.slice(1) : '',
    hidden: false,
    innerHTML: '',
    textContent: '',
    scrollTop: 0,
    clientHeight: 600,
    scrollHeight: 2400,
    dataset: {},
    style: { setProperty() {}, removeProperty() {} },
    isConnected: true,
    childElementCount: 0,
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
    addEventListener() {},
    removeEventListener() {},
    append() {},
    insertAdjacentHTML(_pos, html) { this.innerHTML += html; },
    querySelector(sub) {
      if (sub === '.rows') return this._rows || (this._rows = createDomElement('.rows'));
      return null;
    },
    querySelectorAll() { return []; },
    closest() { return null; },
  };
}

function makeMail(overrides = {}) {
  const uid = overrides.uid ?? 1;
  return {
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    uid,
    fromName: 'Sender',
    fromAddr: 'sender@example.com',
    to: 'me@gmail.com',
    recipients: ['me@gmail.com'],
    subject: `Mail #${uid}`,
    date: 1764580000000 + uid * 1000,
    seen: false,
    flagged: false,
    attachment: false,
    messageId: `<m-${uid}@example.com>`,
    ...overrides,
  };
}

function createAppHarness({
  invokeHandler = async () => null,
  extraGlobals = {},
  customThreads = threadsModule,
  customSelection = selectionModule,
} = {}) {
  const calls = [];
  const elements = {
    '#sidebar': createDomElement('#sidebar'),
    '#list': createDomElement('#list'),
    '#reader': createDomElement('#reader'),
    '#overlay': createDomElement('#overlay'),
    '#toast': createDomElement('#toast'),
    '#app': createDomElement('#app'),
    '#compose-host': createDomElement('#compose-host'),
  };
  elements['#compose-host'].hidden = true;

  const context = vm.createContext({
    window: {
      MailBeaconViews: viewsModule,
      MailBeaconSearch: searchModule,
      MailBeaconSelection: customSelection,
      MailBeaconOperations: operationsModule,
      MailBeaconProductivity: productivityModule,
      MailBeaconReaderMotion: readerMotionModule,
      MailBeaconSidebarCounts: sidebarCountsModule,
      MailBeaconBodyCache: bodyCacheModule,
      MailBeaconThreads: customThreads,
      MailBeaconRules: rulesModule,
      MailBeaconPrefs: prefsModule,
      MailBeaconExtras: extrasModule,
      MailBeaconNativeMenu: nativeMenuModule,
      __TAURI__: {
        core: {
          invoke: async (cmd, args = {}) => {
            calls.push({ cmd, args });
            return invokeHandler(cmd, args);
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: {
      activeElement: null,
      body: createDomElement('body'),
      documentElement: createDomElement('html'),
      querySelector: (sel, root) => (root && root !== context.document ? root.querySelector?.(sel) || null : elements[sel] || null),
      querySelectorAll: () => [],
      addEventListener() {},
      createElement: (tag) => createDomElement(tag),
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    console,
    setTimeout,
    clearTimeout,
    Date,
    structuredClone,
    ...extraGlobals,
  });

  vm.runInContext(
    `${appCoreSource}
    globalThis.__counts = { render: 0, listValuesScans: 0, scheduleSidebarCounts: 0, syncVirtual: 0, currentListRaw: 0 };
    globalThis.__scheduleSidebarArgs = [];
    const __origRender = render;
    const __origScheduleSidebar = scheduleSidebarCounts;
    const __origSyncVirtual = syncVirtualListsForAccount;
    const __origCurrentListRaw = currentListRaw;
    const __origListsValues = S.lists.values.bind(S.lists);
    globalThis.api = {
      S,
      onMailEvent,
      internMessage,
      updateBadge,
      render: (...a) => __origRender(...a),
      renderList,
      renderReader,
      renderSidebar,
      applySidebarCounts,
      onSidebarCountsEvent,
      updateSidebarCountBadges,
      scheduleSidebarCounts: (...a) => __origScheduleSidebar(...a),
      refreshSidebarCounts,
      sizeMailImages,
      hydrateRemoteImages,
      createFrameAbortController,
      counts: globalThis.__counts,
      scheduleSidebarArgs: globalThis.__scheduleSidebarArgs,
      instrumentForFlags() {
        render = () => { globalThis.__counts.render++; };
        S.lists.values = () => { globalThis.__counts.listValuesScans++; return __origListsValues(); };
        scheduleSidebarCounts = (arg) => { globalThis.__counts.scheduleSidebarCounts++; globalThis.__scheduleSidebarArgs.push(arg); };
        syncVirtualListsForAccount = (...a) => { globalThis.__counts.syncVirtual++; return __origSyncVirtual(...a); };
      },
      instrumentForUnread() {
        render = () => { globalThis.__counts.render++; };
      },
      instrumentForRenderPass() {
        currentListRaw = () => { globalThis.__counts.currentListRaw++; return __origCurrentListRaw(); };
      },
    };`,
    context,
  );

  return { ...context.api, calls, elements, context };
}

test('flags: no-op poll over 1,200 Gmail messages triggers 0 allLists scans, 0 sidebar count refreshes, 0 virtual re-sorts, and 0 renders; 1-row change syncs Gmail sibling via S.byLogicalId', () => {
  const h = createAppHarness();
  h.instrumentForFlags();
  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'me@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: '[Gmail]/All Mail', name: '所有邮件', role: 'all' },
  ];
  h.S.live.a1 = { state: 'online', detail: '', unread: 1200, receiveEpoch: 1 };

  const inboxList = [];
  const allMailList = [];
  const evItems = [];
  for (let i = 1; i <= 1200; i++) {
    const gmMsgid = String(1817492038471900000n + BigInt(i));
    const inboxMsg = h.internMessage(
      makeMail({ folder: 'INBOX', uid: i, seen: false, flagged: false, gmMsgid, gmLabels: ['\\Inbox'] }),
      10,
    );
    const allMailMsg = h.internMessage(
      makeMail({ folder: '[Gmail]/All Mail', uid: 10000 + i, seen: false, flagged: false, gmMsgid, gmLabels: ['\\Inbox'] }),
      10,
    );
    inboxList.push(inboxMsg);
    allMailList.push(allMailMsg);
    evItems.push({ uid: i, seen: false, flagged: false, gmMsgid, gmLabels: ['\\Inbox'] });
  }
  h.S.lists.set('a1|INBOX', inboxList);
  h.S.lists.set('a1|[Gmail]/All Mail', allMailList);
  h.S.lists.set('a1|__unread', inboxList.slice());
  h.S.lists.set('a1|__starred', []);

  // 1) No-op poll with matching gmLabels
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    flagsRevision: 11,
    minUid: 1,
    items: evItems,
  });
  assert.equal(h.counts.listValuesScans, 0, 'no-op flags must never scan allLists() / S.lists.values()');
  assert.equal(h.counts.scheduleSidebarCounts, 0, 'no-op flags must not schedule sidebar counts');
  assert.equal(h.counts.syncVirtual, 0, 'no-op flags must not re-sort virtual lists');
  assert.equal(h.counts.render, 0, 'no-op flags must not trigger render()');
  assert.equal(h.S.lists.get('a1|INBOX'), inboxList, 'no-op flags keeps same list array reference');
  assert.equal(inboxList[0]._observedRev, 11, 'fast-path updates _observedRev');

  // 2) No-op poll with omitted gmLabels (undefined, per #9 Point 2.4)
  const omittedLabelItems = evItems.map(({ uid, seen, flagged, gmMsgid }) => ({ uid, seen, flagged, gmMsgid }));
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    flagsRevision: 12,
    minUid: 1,
    items: omittedLabelItems,
  });
  assert.equal(h.counts.listValuesScans, 0);
  assert.equal(h.counts.scheduleSidebarCounts, 0);
  assert.equal(h.counts.syncVirtual, 0);
  assert.equal(h.counts.render, 0);
  assert.equal(inboxList[0]._observedRev, 12);

  // 3) 1-row flag mutation updates ONLY its Gmail sibling via S.byLogicalId (still 0 allLists() scans)
  const mutatedItems = evItems.slice();
  mutatedItems[41] = { ...evItems[41], seen: true, flagged: true, gmLabels: ['\\Inbox', '\\Starred'] };
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    flagsRevision: 13,
    minUid: 1,
    items: mutatedItems,
  });
  assert.equal(h.counts.listValuesScans, 0, 'real flag change uses S.byLogicalId O(1) lookup, never allLists()');
  assert.equal(h.counts.scheduleSidebarCounts, 1);
  assert.equal(h.scheduleSidebarArgs[0].accountId, 'a1');
  assert.equal(h.counts.syncVirtual, 1);
  assert.equal(h.counts.render, 1);
  assert.equal(inboxList[41].seen, true);
  assert.equal(inboxList[41].flagged, true);
  assert.equal(allMailList[41].seen, true, 'All Mail sibling seen synced via S.byLogicalId');
  assert.equal(allMailList[41].flagged, true, 'All Mail sibling flagged synced via S.byLogicalId');
  assert.equal(allMailList[41].gmLabels.includes('\\Starred'), true);
  assert.equal(allMailList[40].seen, false, 'neighboring message untouched');
  assert.equal(h.S.lists.get('a1|__unread').some((m) => m.uid === 42), false, 'read item pruned from __unread');
  assert.equal(h.S.lists.get('a1|__starred').some((m) => m.gmMsgid === inboxList[41].gmMsgid && m.uid === 10042), true, 'starred item added to __starred using Gmail All Mail entity');

  // 3b) Poll where raw.gmLabels omits \Starred on an already-starred row must NOT trigger spurious render after syncGmailStarredLabel
  const starredWithoutLabelItems = mutatedItems.slice();
  starredWithoutLabelItems[41] = { ...mutatedItems[41], gmLabels: ['\\Inbox'] };
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    flagsRevision: 13,
    minUid: 1,
    items: starredWithoutLabelItems,
  });
  assert.equal(h.counts.scheduleSidebarCounts, 1, 'effective-unchanged gmLabels after syncGmailStarredLabel skips sidebarCounts');
  assert.equal(h.counts.render, 1, 'effective-unchanged gmLabels after syncGmailStarredLabel skips render');
  assert.equal(inboxList[41].gmLabels.includes('\\Starred'), true);

  // 4) Unloaded folder partial flags: no-op skips render/counts; real change syncs INBOX sibling via S.byLogicalId
  h.S.lists.delete('a1|[Gmail]/All Mail');
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: '[Gmail]/All Mail',
    uidValidity: 700,
    flagsRevision: 14,
    minUid: 1,
    partial: true,
    items: [{ uid: 10042, seen: true, flagged: true, gmMsgid: inboxList[41].gmMsgid }],
  });
  assert.equal(h.counts.listValuesScans, 0);
  assert.equal(h.counts.scheduleSidebarCounts, 1, 'unloaded no-op partial push skips sidebarCounts');
  assert.equal(h.counts.render, 1, 'unloaded no-op partial push skips render');

  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: '[Gmail]/All Mail',
    uidValidity: 700,
    flagsRevision: 15,
    minUid: 1,
    partial: true,
    items: [{ uid: 10042, seen: false, flagged: false, gmMsgid: inboxList[41].gmMsgid }],
  });
  assert.equal(h.counts.listValuesScans, 0);
  assert.equal(inboxList[41].seen, false, 'unloaded partial push updates INBOX sibling');
  assert.equal(inboxList[41].flagged, false);
  assert.equal(h.counts.scheduleSidebarCounts, 2);
  assert.equal(h.counts.render, 2);
});

test('sidebarCounts: event payload applies directly without get_sidebar_counts, local refresh scopes single account, and no-op badge update preserves sidebar._lastHtml', async () => {
  const tasks = new Map();
  let timerId = 0;
  const row = (id, value, epoch = 1) => ({
    accountId: id,
    receiveEpoch: epoch,
    folders: [],
    starred: { value, exact: true },
    attachments: { value: 0, exact: true },
    sendRecords: { value: 0, exact: true },
    localDrafts: { value: 0, exact: true },
    outbox: { value: 0, exact: true },
  });
  let holdNextSidebarCount = false;
  let releaseInFlight = null;
  const h = createAppHarness({
    invokeHandler: async (cmd, args) => {
      if (cmd === 'get_sidebar_counts') {
        if (holdNextSidebarCount) {
          holdNextSidebarCount = false;
          await new Promise((r) => { releaseInFlight = r; });
          return { accounts: [row(args.accountId, 11)] };
        }
        const list = args.accountId ? [row(args.accountId, 9)] : [row('a', 9), row('b', 4)];
        return { accounts: list };
      }
      return null;
    },
    extraGlobals: {
      setTimeout(fn) { tasks.set(++timerId, fn); return timerId; },
      clearTimeout(id) { tasks.delete(id); },
    },
  });
  h.S.accounts = [
    { id: 'a', email: 'a@test.com', name: 'A', receiveEpoch: 1, connectionRevision: 1 },
    { id: 'b', email: 'b@test.com', name: 'B', receiveEpoch: 1, connectionRevision: 1 },
  ];
  h.S.acct = 'a';

  // Seed account b, then receive single-account sidebarCounts payload for account a
  h.applySidebarCounts({ accounts: [row('b', 4)] });
  h.onSidebarCountsEvent({ accounts: [row('a', 7)] });
  assert.equal(h.calls.length, 0, 'payload event must NOT trigger get_sidebar_counts IPC');
  assert.equal(tasks.size, 0, 'payload event must NOT schedule a debounce timer');
  assert.equal(h.S.sidebarCounts.get('a')?.starred?.value, 7);
  assert.equal(h.S.sidebarCounts.get('b')?.starred?.value, 4, 'other account count preserved');

  // Single-account local schedule scopes get_sidebar_counts to that accountId
  h.scheduleSidebarCounts({ accountId: 'a' });
  for (const [id, fn] of [...tasks]) if (tasks.delete(id)) await fn();
  assert.equal(h.calls[0].cmd, 'get_sidebar_counts');
  assert.equal(h.calls[0].args.accountId, 'a');

  // Multi-account local schedule passes accountId: null
  h.calls.length = 0;
  h.scheduleSidebarCounts({ accountId: 'a' });
  h.scheduleSidebarCounts({ accountId: 'b' });
  for (const [id, fn] of [...tasks]) if (tasks.delete(id)) await fn();
  assert.equal(h.calls[0].cmd, 'get_sidebar_counts');
  assert.equal(h.calls[0].args.accountId, null);

  // Overlapping in-flight single-account refresh cancelled by another account must widen next refresh to null (not drop account 'a')
  holdNextSidebarCount = true;
  releaseInFlight = null;
  h.calls.length = 0;
  h.scheduleSidebarCounts({ accountId: 'a' });
  const [[firstTaskId, firstTaskFn]] = [...tasks];
  tasks.delete(firstTaskId);
  const inFlightPromise = firstTaskFn();
  // While 'a' is in flight, 'b' schedules a refresh -> cancels 'a' result and must widen next fetch to null
  h.scheduleSidebarCounts({ accountId: 'b' });
  assert.equal(typeof releaseInFlight, 'function');
  releaseInFlight();
  await inFlightPromise;
  for (const [id, fn] of [...tasks]) if (tasks.delete(id)) await fn();
  assert.equal(h.calls[0].args.accountId, 'a');
  assert.equal(h.calls[1].args.accountId, null, 'widens to null so cancelled account a is not dropped');

  // Fallback when sidebarCounts event carries no payload
  h.calls.length = 0;
  h.onSidebarCountsEvent(null);
  assert.equal(tasks.size, 1);
  for (const [id, fn] of [...tasks]) if (tasks.delete(id)) await fn();
  assert.equal(h.calls[0].cmd, 'get_sidebar_counts');
  assert.equal(h.calls[0].args.accountId, null);

  // No-op updateSidebarCountBadges() preserves sidebar._lastHtml and avoids DOM writes
  let writes = 0;
  const badgeClasses = new Set();
  const badgeAttrs = new Map();
  let badgeText = '';
  const badge = {
    get textContent() { return badgeText; },
    set textContent(v) { writes++; badgeText = v; },
    classList: {
      contains: (c) => badgeClasses.has(c),
      toggle: (c, f) => { writes++; if (f) badgeClasses.add(c); else badgeClasses.delete(c); },
    },
    getAttribute: (k) => badgeAttrs.has(k) ? badgeAttrs.get(k) : null,
    setAttribute: (k, v) => { writes++; badgeAttrs.set(k, String(v)); },
  };
  const button = { dataset: { go: '__starred' }, querySelector: () => badge };
  h.elements['#sidebar'].querySelectorAll = () => [button];
  h.elements['#sidebar']._lastHtml = '<cached-sidebar>';

  // First update applies value 9 -> writes DOM and clears _lastHtml
  h.updateSidebarCountBadges();
  assert.ok(writes > 0);
  assert.equal(h.elements['#sidebar']._lastHtml, '');

  // Re-establish cached html, then run identical update -> 0 DOM writes & _lastHtml preserved
  h.elements['#sidebar']._lastHtml = '<cached-sidebar>';
  writes = 0;
  h.updateSidebarCountBadges();
  assert.equal(writes, 0, 'identical badge values must make 0 DOM mutations');
  assert.equal(h.elements['#sidebar']._lastHtml, '<cached-sidebar>', 'no-op badge update must preserve sidebar._lastHtml');
});

test('unread & updateBadge: deduplicates identical badge totals, retries after rejection, and no-op/stale unread events skip set_badge & render()', async () => {
  let failNextBadge = false;
  const h = createAppHarness({
    invokeHandler: async (cmd) => {
      if (cmd === 'set_badge' && failNextBadge) {
        failNextBadge = false;
        throw new Error('transient');
      }
      return null;
    },
  });
  h.instrumentForUnread();
  h.S.accounts = [{ id: 'a1', email: 'a1@test.com', receiveEpoch: 1 }];
  h.S.live.a1 = { state: 'online', detail: '', unread: null, receiveEpoch: 1 };

  // First unread event: null -> 5
  h.onMailEvent({ type: 'unread', accountId: 'a1', count: 5, flagsRevision: 10 });
  assert.equal(h.S.live.a1.unread, 5);
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 1);
  assert.equal(h.calls[0].args.count, 5);
  assert.equal(h.counts.render, 1);

  // Identical unread event at newer revision: 5 === 5 -> skip set_badge and render
  h.onMailEvent({ type: 'unread', accountId: 'a1', count: 5, flagsRevision: 11 });
  assert.equal(h.S.live.a1.unreadRevision, 11);
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 1);
  assert.equal(h.counts.render, 1);

  // Stale unread event (rev 9 < 11): skip set_badge and render
  h.onMailEvent({ type: 'unread', accountId: 'a1', count: 2, flagsRevision: 9 });
  assert.equal(h.S.live.a1.unread, 5);
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 1);
  assert.equal(h.counts.render, 1);

  // Direct updateBadge() dedup + retry after rejection
  h.updateBadge();
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 1);
  failNextBadge = true;
  h.S.live.a1.unread = 7;
  h.updateBadge();
  await new Promise((r) => setImmediate(r));
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 2);
  h.updateBadge();
  assert.equal(h.calls.filter((c) => c.cmd === 'set_badge').length, 3, 'retries set_badge after rejection');
});

test('render(): caches currentList() & groupThreads() to 1x per pass and short-circuits empty S.batch', () => {
  let groupCalls = 0, retainCalls = 0, itemsCalls = 0;
  const wrappedThreads = {
    ...threadsModule,
    groupThreads(...args) { groupCalls++; return threadsModule.groupThreads(...args); },
  };
  const wrappedSelection = {
    ...selectionModule,
    retain(...args) { retainCalls++; return selectionModule.retain(...args); },
    items(...args) { itemsCalls++; return selectionModule.items(...args); },
  };
  const h = createAppHarness({ customThreads: wrappedThreads, customSelection: wrappedSelection });
  h.instrumentForRenderPass();
  h.S.accounts = [{ id: 'a1', email: 'me@gmail.com', name: 'Me', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';
  h.S.threads = true;
  h.S.folders.a1 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
  h.S.live.a1 = { state: 'online', detail: '', unread: 20, receiveEpoch: 1 };

  const msgs = Array.from({ length: 50 }, (_, i) => h.internMessage(makeMail({ uid: i + 1 }), 1));
  h.S.lists.set('a1|INBOX', msgs);
  h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 1 };
  h.S.thread = { key: 'a1|INBOX|1', items: [msgs[0]], at: Date.now(), stale: false };
  h.S.msg = { subject: 'Mail #1', from: { name: 'Sender', addr: 'sender@example.com' }, text: 'Hello', attachments: [], uidValidity: 700 };

  h.render();
  assert.equal(h.counts.currentListRaw, 1, 'currentListRaw computed once per render() pass');
  assert.equal(groupCalls, 1, 'groupThreads computed once per render() pass (shared by list, reader, threadStrip)');
  assert.equal(retainCalls, 0, 'MS().retain skipped when S.batch is empty');
  assert.equal(itemsCalls, 0, 'MS().items skipped when S.batch is empty');

  // Second render must recompute fresh (no leaked cache across passes)
  h.render();
  assert.equal(h.counts.currentListRaw, 2);
  assert.equal(groupCalls, 2);
});

test('image polling caps: sizeMailImages and hydrateRemoteImages stop after 150 ticks even when images never complete', async () => {
  let fakeNow = 1000;
  let nextId = 1;
  const scheduled = new Map();
  class FakeDate extends Date {
    static now() { return fakeNow; }
  }
  const h = createAppHarness({
    invokeHandler: async (cmd) => {
      if (cmd === 'fetch_mail_image') throw new Error('network failed');
      return null;
    },
    extraGlobals: {
      Date: FakeDate,
      setTimeout(fn, ms = 0) {
        const id = nextId++;
        scheduled.set(id, { fn, ms });
        return id;
      },
      clearTimeout(id) { scheduled.delete(id); },
      MutationObserver: class { observe() {} disconnect() {} },
    },
  });

  // 1) sizeMailImages with a stalled img (complete stays false forever)
  const stalledImg = {
    tagName: 'IMG',
    complete: false,
    naturalWidth: 0,
    toggleAttribute() {},
  };
  const fakeDoc = {
    readyState: 'complete',
    documentElement: {},
    addEventListener() {},
    querySelectorAll: () => [stalledImg],
  };
  const abort1 = h.createFrameAbortController();
  h.sizeMailImages(fakeDoc, () => {}, abort1.signal);
  let sizeTicks = 0;
  while (scheduled.size && sizeTicks < 300) {
    const [id, entry] = scheduled.entries().next().value;
    scheduled.delete(id);
    fakeNow += entry.ms;
    sizeTicks++;
    entry.fn();
  }
  assert.equal(scheduled.size, 0, 'sizeMailImages polling must terminate with 0 pending timers');
  assert.equal(sizeTicks, 150, 'sizeMailImages polling stops at the 150-tick cap');

  // 2) hydrateRemoteImages late-load polling after backend fetch failure
  fakeNow = 1000;
  const brokenRemoteImg = {
    tagName: 'IMG',
    src: 'https://example.com/slow.png',
    complete: false,
    naturalWidth: 0,
    dataset: {},
    getAttribute: (n) => (n === 'src' ? 'https://example.com/slow.png' : ''),
    hasAttribute: () => false,
    removeAttribute() {},
    addEventListener() {},
    removeEventListener() {},
  };
  const hydrateDoc = {
    querySelectorAll: () => [brokenRemoteImg],
  };
  const abort2 = h.createFrameAbortController();
  // Trigger forceRetry so it goes directly to fetchViaBackend -> recordBackendFailure -> ensureDirectPoll
  await h.hydrateRemoteImages(hydrateDoc, null, abort2.signal, { forceRetry: true });
  let directTicks = 0;
  while (scheduled.size && directTicks < 300) {
    const [id, entry] = scheduled.entries().next().value;
    scheduled.delete(id);
    fakeNow += entry.ms;
    directTicks++;
    entry.fn();
  }
  assert.equal(scheduled.size, 0, 'hydrateRemoteImages late-load polling must terminate with 0 pending timers');
  assert.equal(directTicks, 150, 'hydrateRemoteImages late-load polling stops at the 150-tick cap');
});

test('dropdown.js: MutationObserver ignores #list .rows / #sidebar / #reader .read-scroll / .mail-row while enhancing <select> in #overlay, .search-controls, and #reader .welcome', () => {
  let observerCallback = null;
  function makeNode({ tag = 'DIV', id = '', classes = [], parent = null, children = [] } = {}) {
    const classSet = new Set(classes);
    const attrs = new Map();
    const node = {
      nodeType: 1,
      tagName: tag.toUpperCase(),
      id,
      className: classes.join(' '),
      dataset: {},
      style: {},
      isConnected: true,
      tabIndex: 0,
      disabled: false,
      multiple: false,
      size: 0,
      options: tag.toUpperCase() === 'SELECT' ? [{ label: 'Opt 1', selected: true, disabled: false, hidden: false, dataset: {} }] : [],
      selectedIndex: 0,
      labels: [],
      title: '',
      parentElement: parent,
      children,
      qsaCalls: 0,
      classList: {
        add(c) { classSet.add(c); node.className = [...classSet].join(' '); },
        remove(c) { classSet.delete(c); node.className = [...classSet].join(' '); },
        contains(c) { return classSet.has(c); },
      },
      setAttribute(k, v) { attrs.set(k, String(v)); },
      getAttribute(k) { return attrs.has(k) ? attrs.get(k) : null; },
      hasAttribute(k) { return attrs.has(k); },
      removeAttribute(k) { attrs.delete(k); },
      addEventListener() {},
      before() {},
      append(...nodes) {
        for (const c of nodes) {
          if (c && typeof c === 'object') { c.parentElement = node; node.children.push(c); }
        }
      },
      replaceChildren(...nodes) { node.children = []; node.append(...nodes); },
      insertAdjacentHTML() {},
      matches(selector) {
        return selector.split(',').map((s) => s.trim()).some((part) => {
          if (part.includes(' ')) {
            const [anc, desc] = part.split(/\s+/);
            return node.matches(desc) && !!node.parentElement?.closest(anc);
          }
          if (part.startsWith('#')) return node.id === part.slice(1);
          if (part.startsWith('.')) return classSet.has(part.slice(1));
          if (part === ':disabled') return !!node.disabled;
          return node.tagName.toLowerCase() === part.toLowerCase();
        });
      },
      closest(selector) {
        let cur = node;
        while (cur) {
          if (cur.matches(selector)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      querySelectorAll(selector) {
        node.qsaCalls++;
        const out = [];
        const walk = (el) => {
          for (const child of el.children || []) {
            if (child.matches?.(selector)) out.push(child);
            walk(child);
          }
        };
        walk(node);
        return out;
      },
    };
    for (const c of children) c.parentElement = node;
    return node;
  }

  const body = makeNode({ tag: 'BODY' });
  const sidebar = makeNode({ id: 'sidebar', parent: body });
  const list = makeNode({ id: 'list', parent: body });
  const rows = makeNode({ classes: ['rows'], parent: list });
  const reader = makeNode({ id: 'reader', parent: body });
  const readScroll = makeNode({ classes: ['read-scroll'], parent: reader });
  const overlay = makeNode({ id: 'overlay', parent: body });
  const toast = makeNode({ id: 'toast', parent: body });

  const sandbox = vm.createContext({
    window: {},
    document: {
      body,
      addEventListener() {},
      createElement: (tag) => makeNode({ tag }),
      querySelectorAll: () => [],
    },
    MutationObserver: class {
      constructor(cb) { observerCallback = cb; }
      observe() {}
    },
    queueMicrotask,
  });
  sandbox.window.addEventListener = () => {};
  vm.runInContext(dropdownSource, sandbox);
  assert.equal(typeof observerCallback, 'function');

  // 1) Ignored high-churn targets & added nodes must do 0 querySelectorAll('select') work
  const mailRow = makeNode({ classes: ['mail-row'], parent: rows });
  const listHead = makeNode({ classes: ['list-head'], parent: list });
  const filterBar = makeNode({ classes: ['filter-bar'], parent: list });
  const newRows = makeNode({ classes: ['rows'], parent: list });
  const mailCard = makeNode({ classes: ['mail-card'], parent: readScroll });
  const badgeNode = makeNode({ classes: ['count'], parent: sidebar });
  const toastSpan = makeNode({ tag: 'SPAN', parent: toast });

  observerCallback([
    { type: 'childList', target: rows, addedNodes: [mailRow] },
    { type: 'childList', target: list, addedNodes: [listHead, filterBar, newRows] },
    { type: 'childList', target: readScroll, addedNodes: [mailCard] },
    { type: 'attributes', target: badgeNode, addedNodes: [] },
    { type: 'childList', target: toast, addedNodes: [toastSpan] },
  ]);
  for (const el of [mailRow, listHead, filterBar, newRows, mailCard, badgeNode, toastSpan]) {
    assert.equal(el.qsaCalls, 0, `ignored node (${el.className || el.tagName}) must not call querySelectorAll('select')`);
  }

  // 2) Active <select> subtrees (#overlay, #list .search-controls, #reader .welcome) MUST still be enhanced
  const overlaySelect = makeNode({ tag: 'SELECT', id: 'rule-account' });
  const overlaySheet = makeNode({ classes: ['sheet'], parent: overlay, children: [overlaySelect] });
  const searchSelect = makeNode({ tag: 'SELECT', id: 'search-scope' });
  const searchControls = makeNode({ classes: ['search-controls'], parent: list, children: [searchSelect] });
  const welcomeSelect = makeNode({ tag: 'SELECT', id: 'receive-protocol' });
  const welcomeCard = makeNode({ classes: ['welcome'], parent: reader, children: [welcomeSelect] });

  observerCallback([
    { type: 'childList', target: overlay, addedNodes: [overlaySheet] },
    { type: 'childList', target: list, addedNodes: [searchControls] },
    { type: 'childList', target: reader, addedNodes: [welcomeCard] },
  ]);

  assert.equal(overlaySelect.classList.contains('select-native'), true, '#overlay select enhanced');
  assert.equal(searchSelect.classList.contains('select-native'), true, '#list .search-controls select enhanced');
  assert.equal(welcomeSelect.classList.contains('select-native'), true, '#reader .welcome select enhanced');
});
