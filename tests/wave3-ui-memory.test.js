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
const accountRepairModule = require('../ui/account-repair.js');
const sendRecordsModule = require('../ui/send-records.js');

const appSource = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
const bootStartIdx = appSource.indexOf('(async function boot()');
const afterBootIdx = appSource.indexOf('// 第一次添加账号后');
const appCoreSource = appSource.slice(0, bootStartIdx);
const bootSource = appSource.slice(bootStartIdx, afterBootIdx);
const attachmentCenterSource = fs.readFileSync(require.resolve('../ui/attachment-center.js'), 'utf8');

const tick = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};

function createFakeClock(startNow = 1765000000000) {
  let now = startNow;
  let nextId = 0;
  const timers = new Map();
  return {
    get now() { return now; },
    setNow(ts) { now = ts; },
    Date: class FakeDate extends Date {
      constructor(...args) { super(...(args.length ? args : [now])); }
      static now() { return now; }
    },
    setTimeout(fn, delay = 0) {
      const id = ++nextId;
      timers.set(id, { fn, runAt: now + Math.max(0, Number(delay) || 0) });
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
    async advance(ms) {
      await Promise.resolve();
      await Promise.resolve();
      const target = now + ms;
      while (true) {
        let earliest = null;
        for (const [id, task] of timers) {
          if (task.runAt <= target && (!earliest || task.runAt < earliest.task.runAt)) {
            earliest = { id, task };
          }
        }
        if (!earliest) break;
        timers.delete(earliest.id);
        now = earliest.task.runAt;
        await earliest.task.fn();
        await Promise.resolve();
      }
      now = target;
    },
    get pendingCount() { return timers.size; },
  };
}

function createDomElement(selector = '') {
  const attrs = new Map();
  const classes = new Set();
  const children = [];
  const listeners = new Map();
  const el = {
    id: selector.startsWith('#') ? selector.slice(1) : '',
    tagName: selector.startsWith('#') ? 'DIV' : selector.toUpperCase(),
    hidden: false,
    disabled: false,
    textContent: '',
    scrollTop: 0,
    clientHeight: 600,
    scrollHeight: 2400,
    dataset: {},
    style: { setProperty() {}, removeProperty() {} },
    isConnected: true,
    childElementCount: 0,
    children,
    _html: '',
    innerHTMLWrites: 0,
    get innerHTML() { return this._html; },
    set innerHTML(val) { this._html = String(val); this.innerHTMLWrites++; },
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
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    removeEventListener() {},
    dispatchEvent(type, ev) {
      for (const fn of listeners.get(type) || []) fn(ev);
    },
    append(...nodes) {
      for (const n of nodes) {
        children.push(n);
        if (n && typeof n === 'object') { n.parentNode = el; n.isConnected = true; }
      }
      this.childElementCount = children.length;
    },
    remove() { this.isConnected = false; },
    replaceChildren(...nodes) { children.length = 0; this.append(...nodes); },
    insertAdjacentHTML(_pos, html) { this._html += html; },
    querySelector(sub) {
      if (sub === '.rows') return this._rows || (this._rows = createDomElement('.rows'));
      return null;
    },
    querySelectorAll() { return []; },
    closest() { return null; },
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

function createHarness({ invokeHandler = async () => ({ items: [], complete: true }), clock = null, storage = null } = {}) {
  const calls = [];
  const notices = [];
  const store = storage || new Map();
  const elements = {
    '#sidebar': createDomElement('#sidebar'),
    '#list': createDomElement('#list'),
    '#reader': createDomElement('#reader'),
    '#overlay': createDomElement('#overlay'),
    '#toast': createDomElement('#toast'),
    '#app': createDomElement('#app'),
    '#compose-host': createDomElement('#compose-host'),
    '#rail-expand': createDomElement('#rail-expand'),
    '#list-splitter': createDomElement('#list-splitter'),
    '#side-hotzone': createDomElement('#side-hotzone'),
  };
  elements['#compose-host'].hidden = true;
  const docBody = createDomElement('body');
  const eventListeners = new Map();

  const context = vm.createContext({
    window: {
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
      MailBeaconAccountRepair: accountRepairModule,
      MailBeaconSendRecords: sendRecordsModule,
      addEventListener() {},
      matchMedia: () => ({ matches: false }),
      __TAURI__: {
        core: {
          invoke: async (cmd, args = {}) => {
            calls.push({ cmd, args });
            return invokeHandler(cmd, args);
          },
        },
        event: {
          listen: async (name, cb) => {
            eventListeners.set(name, cb);
            return () => eventListeners.delete(name);
          },
        },
      },
    },
    document: {
      activeElement: null,
      documentElement: { dataset: {}, style: { setProperty() {}, removeProperty() {} } },
      body: docBody,
      querySelector: (sel, root) => (root && root !== context.document ? root.querySelector?.(sel) || null : elements[sel] || null),
      querySelectorAll: () => [],
      addEventListener() {},
      createElement: (tag) => createDomElement(tag),
    },
    localStorage: {
      getItem: (k) => (store.has(k) ? store.get(k) : null),
      setItem: (k, v) => { store.set(k, String(v)); },
      removeItem: (k) => { store.delete(k); },
    },
    console,
    Date: clock ? clock.Date : Date,
    setTimeout: clock ? clock.setTimeout : setTimeout,
    clearTimeout: clock ? clock.clearTimeout : clearTimeout,
    structuredClone,
  });

  vm.runInContext(
    `${appCoreSource}
    let __mockComposeSheet = null;
    activeCompose = () => __mockComposeSheet;
    let __renderCount = 0;
    const __origRender = render;
    render = () => { __renderCount++; };
    renderSidebar = renderList = updateBadge = loadPreviews = syncNativeMenu = scheduleSidebarCounts = function () {};
    toast = (...args) => { globalThis.__notices.push(args); };
    globalThis.__notices = [];
    globalThis.api = {
      S,
      folderLru,
      confirmedObservedKeys,
      attachmentMetadataVisited,
      internMessage,
      mergeConfirmedFlags,
      olderFlagsSnapshot,
      recordLogicalFlagMutation,
      deleteCanonicalEntity,
      isEntityInboxUnread,
      applyEntityPatch,
      dropEntity,
      findMsg,
      goNow,
      loadList,
      openMessage: openMessageNow,
      setFlag,
      runMailOperation,
      onMailEvent,
      adoptRepairedAccount,
      invalidateInboxGeneration,
      setSeenIntent,
      addShowImagesMessageKey,
      setRemoteImageState,
      addReceiptHandled,
      loadReceiptPrefs,
      saveReceiptPrefs,
      markAttachmentMetadataVisited,
      collectAttachmentMetadata,
      onSendRecord,
      pruneBufferRecords,
      upsertReminder,
      refreshProductivity,
      refreshMailReminders,
      pruneMailReminders,
      renderReader,
      renderProductivityList,
      evictInactiveFoldersLru,
      runHiddenIdleTrim,
      shouldSkipIndexCompleteReload,
      setActiveComposeSheet(sheet) { __mockComposeSheet = sheet; },
      get renderCount() { return __renderCount; },
      resetRenderCount() { __renderCount = 0; },
      restoreRender() { render = () => { __renderCount++; __origRender(); }; },
    };`,
    context,
  );

  return {
    ...context.api,
    calls,
    elements,
    store,
    eventListeners,
    context,
    getNotices: () => context.__notices,
    runBoot: () => vm.runInContext(bootSource, context),
  };
}

// ---------------------------------------------------------------------------
// 1. S.confirmedFlags _observedRev optimization & guarded paths
// ---------------------------------------------------------------------------
test('S.confirmedFlags _observedRev skips observed map writes for interned messages while preserving Scenarios 1a, 9a, 12, un-interned flag-feedback, and deleteCanonicalEntity cleanup', async () => {
  const h = createHarness();
  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'me@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: '[Gmail]/All Mail', name: '所有邮件', role: 'all' },
  ];
  h.S.live.a1 = { state: 'online', detail: '', unread: 1000, receiveEpoch: 1 };

  // 1a) Intern 1,000 messages with integer flagsRevision -> 0 S.confirmedFlags entries, scalar _observedRev stored
  const inbox = [];
  for (let i = 1; i <= 1000; i++) {
    inbox.push(h.internMessage(makeMail({ uid: i, seen: false, flagged: false }), 10));
  }
  h.S.lists.set('a1|INBOX', inbox);
  assert.equal(h.S.messages.size, 1000);
  assert.equal(h.S.confirmedFlags.size, 0, 'interned observed rows must NOT populate S.confirmedFlags');
  assert.equal(inbox[0]._observedRev, 10);

  // Stale snapshot (rev 9 < _observedRev 10) is still fenced by mergeConfirmedFlags and olderFlagsSnapshot
  assert.equal(h.olderFlagsSnapshot(inbox[0], 9, { serverPush: true }), true, 'olderFlagsSnapshot falls back to _observedRev');
  assert.equal(h.olderFlagsSnapshot(inbox[0], 10, { serverPush: true }), false);
  const staleRes = h.mergeConfirmedFlags(inbox[0], { seen: true, flagged: true }, 9, false, { serverPush: true });
  assert.equal(staleRes.seen, false, 'stale rev 9 cannot overwrite canonical observed seen: false at rev 10');
  assert.equal(staleRes.flagged, false);
  assert.equal(h.S.confirmedFlags.size, 0, 'blocked stale snapshot must still leave S.confirmedFlags empty');

  // No-op flags poll with integer revision stays on fast path and advances _observedRev with 0 confirmedFlags writes
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    flagsRevision: 11,
    minUid: 1,
    partial: true,
    items: [{ uid: 1, seen: false, flagged: false }],
  });
  assert.equal(inbox[0]._observedRev, 11);
  assert.equal(h.S.confirmedFlags.size, 0);

  // 1b) Scenario 1a parity: interned at rev 0 -> unversioned ack sets revision = 0 + 1 = 1 ("mutation")
  const m0 = h.internMessage(makeMail({ uid: 2001, seen: false, flagged: false }), 0);
  const sk0 = selectionModule.key(m0);
  assert.equal(m0._observedRev, 0);
  assert.equal(h.S.confirmedFlags.has(sk0), false);
  h.mergeConfirmedFlags(m0, { seen: true }, undefined, true);
  assert.deepEqual({ ...h.S.confirmedFlags.get(sk0).seen }, { revision: 1, value: true, origin: 'mutation' });
  const staleUnversioned = h.mergeConfirmedFlags(m0, { seen: false }, undefined, false);
  assert.equal(staleUnversioned.seen, true, 'mutation revision 1 fences unversioned snapshot');
  const staleRev0 = h.mergeConfirmedFlags(m0, { seen: false }, 0, false);
  assert.equal(staleRev0.seen, true, 'mutation revision 1 fences rev 0 snapshot');

  // 1c) Scenario 9a parity: recordLogicalFlagMutation falls back to All Mail sibling._observedRev (19) -> minRev = 20
  const gmId = '1817492038471928888';
  const inRow = h.internMessage(makeMail({ folder: 'INBOX', uid: 3001, seen: false, gmMsgid: gmId, gmLabels: ['\\Inbox'] }), 4);
  const allRow = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 9001, seen: false, gmMsgid: gmId, gmLabels: ['\\Inbox'] }), 19);
  h.S.lists.set('a1|INBOX', [inRow]);
  h.S.lists.set('a1|[Gmail]/All Mail', [allRow]);
  assert.equal(h.S.confirmedFlags.has(selectionModule.key(allRow)), false);

  h.applyEntityPatch(inRow, { seen: true }, { source: selectionModule.source(inRow), flagsRevision: 5, acknowledgement: true });
  const lk = `a1|1|gm:${gmId}`;
  assert.equal(h.S.logicalFlags.get(lk).seen.minFolderRevisions['[Gmail]/All Mail'], 20, 'sibling _observedRev 19 yields minRev 20');
  assert.equal(h.S.confirmedFlags.get(selectionModule.key(allRow)).seen.revision, 20, 'unversioned sibling ack derives rev 19+1=20');

  // Delayed rev 19 push fenced; rev 20 applies
  h.onMailEvent({
    type: 'flags', accountId: 'a1', receiveEpoch: 1, folder: '[Gmail]/All Mail', uidValidity: 700,
    flagsRevision: 19, minUid: 1, partial: true, items: [{ uid: 9001, seen: false, flagged: false, gmMsgid: gmId }],
  });
  assert.equal(allRow.seen, true, 'rev 19 fenced');
  h.onMailEvent({
    type: 'flags', accountId: 'a1', receiveEpoch: 1, folder: '[Gmail]/All Mail', uidValidity: 700,
    flagsRevision: 20, minUid: 1, partial: true, items: [{ uid: 9001, seen: false, flagged: false, gmMsgid: gmId }],
  });
  assert.equal(allRow.seen, false, 'rev 20 applies');
  assert.equal(inRow.seen, false, 'rev 20 propagates to INBOX');

  // 1d) Un-interned observed entries keep flag-feedback-review behavior AND cap at LRU 500
  const unInternedRow = makeMail({ folder: 'Projects', uid: 42, seen: false, flagged: false });
  const unSk = selectionModule.key(unInternedRow);
  h.S.flagOperations.set(unSk, { action: 'flagged', value: true, operationId: 'op-1' });
  h.mergeConfirmedFlags(unInternedRow, { flagged: false }, 9, false);
  assert.equal(h.S.confirmedFlags.get(unSk).flagged.origin, 'observed');
  const acked = h.mergeConfirmedFlags(unInternedRow, { flagged: true }, 9, true);
  assert.equal(acked.flagged, false, 'delayed equal-rev ack superseded by in-flight observed entry');
  h.S.flagOperations.delete(unSk);

  // Flood 600 un-interned observed entries -> capped at 500 observed-only while preserving mutation entries (sk0)
  for (let i = 1; i <= 600; i++) {
    const raw = makeMail({ folder: 'Scratch', uid: i, seen: false, flagged: false });
    h.mergeConfirmedFlags(raw, { seen: false, flagged: false }, 5, false);
  }
  assert.ok(h.confirmedObservedKeys.size <= 500, `observed-only confirmedFlags capped at 500 (got ${h.confirmedObservedKeys.size})`);
  assert.equal(h.S.confirmedFlags.has(sk0), true, 'mutation entry sk0 must NEVER be evicted by observed LRU');

  // 1e) deleteCanonicalEntity deletes observed-only S.confirmedFlags and S.seenIntents, keeps mutation confirmedFlags
  const obsOnly = h.internMessage(makeMail({ folder: 'INBOX', uid: 7001, seen: false, flagged: false }), 2);
  const obsSk = selectionModule.key(obsOnly);
  h.S.flagOperations.set(obsSk, { action: 'seen', value: true, operationId: 'op-obs' });
  h.mergeConfirmedFlags(obsOnly, { seen: false }, 3, false); // writes observed entry due to flagOperations
  h.S.flagOperations.delete(obsSk);
  h.setSeenIntent(obsSk, 'intent-obs');
  assert.equal(h.S.confirmedFlags.has(obsSk), true);
  assert.equal(h.S.seenIntents.has(obsSk), true);
  h.deleteCanonicalEntity(obsOnly, obsSk);
  assert.equal(h.S.confirmedFlags.has(obsSk), false, 'deleteCanonicalEntity removes observed-only confirmedFlags');
  assert.equal(h.S.seenIntents.has(obsSk), false, 'deleteCanonicalEntity removes seenIntents');

  // Mutation-bearing entry stays in S.confirmedFlags across deleteCanonicalEntity
  h.setSeenIntent(sk0, 'intent-mut');
  h.deleteCanonicalEntity(m0, sk0);
  assert.equal(h.S.confirmedFlags.has(sk0), true, 'deleteCanonicalEntity retains mutation confirmedFlags');
  assert.equal(h.S.seenIntents.has(sk0), false, 'deleteCanonicalEntity cleans seenIntents');

  // 1f) Re-intern after mutation retention -> observed supersession -> >500 LRU eviction -> stale snapshot still fenced via _observedRev
  const evictedMsg = h.internMessage(makeMail({ folder: 'Archive', uid: 8001, seen: false, flagged: false }), 10);
  const evictedSk = selectionModule.key(evictedMsg);
  h.mergeConfirmedFlags(evictedMsg, { seen: true }, 12, true); // mutation at rev 12
  h.deleteCanonicalEntity(evictedMsg, evictedSk); // folder LRU eviction drops canonical, retains mutation
  assert.equal(h.S.messages.has(evictedSk), false);
  assert.equal(h.S.confirmedFlags.has(evictedSk), true);
  // Re-intern at newer server rev 15 -> transitions confirmedFlags to observed-only AND stamps _observedRev = 15 on new canonical
  const reinterned = h.internMessage(makeMail({ folder: 'Archive', uid: 8001, seen: false, flagged: false }), 15);
  assert.equal(reinterned._observedRev, 15, 're-interned canonical retains _observedRev when superseding retained mutation');
  // Flood 550 un-interned observed entries so evictedSk is evicted from S.confirmedFlags
  for (let i = 1; i <= 550; i++) {
    h.mergeConfirmedFlags(makeMail({ folder: 'Flood', uid: i, seen: false, flagged: false }), { seen: false, flagged: false }, 2, false);
  }
  assert.equal(h.S.confirmedFlags.has(evictedSk), false, 'observed-only entry evicted past 500 cap');
  assert.equal(reinterned._observedRev, 15, 'canonical._observedRev preserved across observed-map eviction');
  assert.equal(h.olderFlagsSnapshot(reinterned, 14, { serverPush: true }), true, 'stale rev 14 still fenced after observed-map eviction');
  const staleAfterEvict = h.mergeConfirmedFlags(reinterned, { seen: true, flagged: true }, 14, false, { serverPush: true });
  assert.equal(staleAfterEvict.seen, false, 'stale rev 14 cannot overwrite rev 15 canonical seen');
});

// ---------------------------------------------------------------------------
// 2. Always-on inactive folder LRU (cap 6 non-INBOX) + entity GC
// ---------------------------------------------------------------------------
test('inactive folder LRU caps non-INBOX folders at 6, respects recency and protected folders, and GCs unreferenced entities', async () => {
  const folderPayloads = new Map();
  const h = createHarness({
    invokeHandler: async (cmd, args) => {
      if (cmd === 'list_saved_messages') return { items: [], hasMore: false, nextCursor: null };
      if (cmd === 'list_messages') {
        return { items: folderPayloads.get(`${args.accountId}|${args.folder}`) || [], complete: true, more: false, uidValidity: 700, flagsRevision: 1 };
      }
      if (cmd === 'list_folders' || cmd === 'list_saved_folders') return h.S.folders[args.accountId] || [];
      return null;
    },
  });

  h.S.accounts = [
    { id: 'a1', email: 'a1@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' },
    { id: 'a2', email: 'a2@example.com', receiveEpoch: 1, receiveProtocol: 'imap' },
  ];
  h.S.acct = 'a1';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    ...Array.from({ length: 10 }, (_, i) => ({ path: `F${i + 1}`, name: `F${i + 1}`, role: 'other' })),
  ];
  h.S.folders.a2 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];

  // Both accounts' INBOX + shared Gmail message between a1|INBOX and a1|F1
  const sharedInbox = h.internMessage(makeMail({ accountId: 'a1', folder: 'INBOX', uid: 1, gmMsgid: 'gm-keep' }), 1);
  const a2Inbox = h.internMessage(makeMail({ accountId: 'a2', folder: 'INBOX', uid: 2 }), 1);
  h.S.lists.set('a1|INBOX', [sharedInbox]);
  h.S.lists.set('a2|INBOX', [a2Inbox]);

  folderPayloads.set('a1|F1', [
    makeMail({ accountId: 'a1', folder: 'F1', uid: 101, gmMsgid: 'gm-keep' }),
    makeMail({ accountId: 'a1', folder: 'F1', uid: 102, gmMsgid: 'gm-f1-only' }),
  ]);
  for (let i = 2; i <= 10; i++) {
    folderPayloads.set(`a1|F${i}`, [makeMail({ accountId: 'a1', folder: `F${i}`, uid: i * 100 + 1 })]);
  }

  // Visit F1..F6 -> 6 non-INBOX folders retained
  for (let i = 1; i <= 6; i++) {
    h.goNow(`F${i}`, 'a1');
    await tick(5);
  }
  assert.equal([...h.S.lists.keys()].filter((k) => !k.endsWith('|INBOX')).length, 6);
  assert.equal(h.S.lists.has('a1|F1'), true);
  assert.equal(h.S.exhausted.has('a1|F1'), true);

  // Protect F2 via S.sel and F3 via active compose target; refresh F1 so F4 becomes oldest evictable!
  h.goNow('F1', 'a1');
  await tick(5);
  h.setActiveComposeSheet({ _replySource: { accountId: 'a1', folder: 'F3', uid: 301 } });

  // Visit F7 and F8 (setting S.sel to F2 before background loadList of F8 so S.sel protection is exercised!)
  h.S.morePages.set('a1|F4', true);
  h.S.listErrors.set('a1|F4', 'old error');
  const f4SeqBefore = h.S.listSeq.get('a1|F4') || 0;

  // Set S.sel to F2 (which is currently oldest in LRU!), then load F7 and F8 -> F2 (S.sel) & F3 (compose) must be skipped, evicting F4 and F5!
  h.S.sel = { accountId: 'a1', folder: 'F2', uid: 201 };
  h.S.folder = 'F7';
  await h.loadList('a1', 'F7');
  await h.loadList('a1', 'F8');

  const nonInbox = [...h.S.lists.keys()].filter((k) => !k.endsWith('|INBOX'));
  assert.equal(nonInbox.length, 6, `non-INBOX folders capped at 6 (got ${nonInbox.join(', ')})`);
  assert.equal(h.S.lists.has('a1|INBOX'), true, 'a1 INBOX retained');
  assert.equal(h.S.lists.has('a2|INBOX'), true, 'a2 INBOX retained');
  assert.equal(h.S.lists.has('a1|F1'), true, 'recently revisited F1 retained');
  assert.equal(h.S.lists.has('a1|F2'), true, 'S.sel folder F2 retained');
  assert.equal(h.S.lists.has('a1|F3'), true, 'compose target folder F3 retained');
  assert.equal(h.S.lists.has('a1|F7'), true, 'current folder F7 retained');
  assert.equal(h.S.lists.has('a1|F8'), true, 'just-loaded folder F8 retained');
  assert.equal(h.S.lists.has('a1|F4'), false, 'oldest unprotected F4 evicted');
  assert.equal(h.S.lists.has('a1|F5'), false, 'second oldest unprotected F5 evicted');

  // Verify evicted folder metadata + entity GC
  assert.equal(h.S.exhausted.has('a1|F4'), false);
  assert.equal(h.S.listCompleteMeta.has('a1|F4'), false);
  assert.equal(h.S.morePages.has('a1|F4'), false);
  assert.equal(h.S.listErrors.has('a1|F4'), false);
  assert.ok((h.S.listSeq.get('a1|F4') || 0) > f4SeqBefore, 'evicted folder bumps listSeq');
  assert.equal(h.findMsg({ accountId: 'a1', folder: 'F4', uid: 401 }), null, 'F4 entity GCd from S.messages/S.byLocation');
  assert.equal(h.findMsg({ accountId: 'a1', folder: 'F5', uid: 501 }), null, 'F5 entity GCd');

  // Now visit F9, F10 so F1 gets evicted (F2 is cleared by goNow, so clear compose & visit F9, F10)
  // Pin an in-flight flagOperation on a message in F1 -> verify gcUnreferencedEntities preserves that entity while in-flight!
  const pinnedF1 = h.findMsg({ accountId: 'a1', folder: 'F1', uid: 102 });
  const pinnedF1Sk = selectionModule.key(pinnedF1);
  h.S.flagOperations.set(pinnedF1Sk, { action: 'flagged', value: true, operationId: 'op-f1' });
  h.goNow('F9', 'a1');
  await tick(5);
  h.goNow('F10', 'a1');
  await tick(5);
  h.goNow('F4', 'a1');
  await tick(5);
  assert.equal(h.S.lists.has('a1|F1'), false, 'F1 evicted once 6 newer folders supersede it');
  assert.equal(h.S.messages.has(pinnedF1Sk), true, 'entity with active in-flight flagOperation preserved during GC');
  h.S.flagOperations.delete(pinnedF1Sk);
  // Once flagOperation finishes, next GC cleans the unreferenced F1-only entity and its logicalId
  h.goNow('F5', 'a1');
  await tick(5);
  assert.equal(h.S.messages.has(pinnedF1Sk), false, 'unreferenced F1 entity GCd once flagOperation settles');
  assert.equal(h.S.byLogicalId.has('a1|1|gm:gm-f1-only'), false, 'F1-only logicalId pruned on GC');
  assert.equal(h.S.byLogicalId.get('a1|1|gm:gm-keep')?.size, 1, 'shared logicalId keeps INBOX sk and drops evicted F1 sk');
});

// ---------------------------------------------------------------------------
// 3. Ancillary collection bounds
// ---------------------------------------------------------------------------
test('S.listArrivals prunes version <= arrivalSeq on loadList settle while retaining concurrent newer arrivals', async () => {
  const inflight = deferred();
  const h = createHarness({
    invokeHandler: async (cmd) => {
      if (cmd === 'list_saved_messages') return { items: [], hasMore: false, nextCursor: null };
      if (cmd === 'list_messages') return inflight.promise;
      return null;
    },
  });
  h.S.accounts = [
    { id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' },
    { id: 'a2', email: 'a2@example.com', receiveEpoch: 1, receiveProtocol: 'imap' },
  ];
  h.S.acct = 'all';

  // Two arrivals before loadList starts (versions 1, 2) + one for account a2 (version 3)
  h.onMailEvent({ type: 'newMail', accountId: 'a1', receiveEpoch: 1, messages: [makeMail({ uid: 10 }), makeMail({ uid: 11 })] });
  h.onMailEvent({ type: 'newMail', accountId: 'a2', receiveEpoch: 1, messages: [makeMail({ accountId: 'a2', uid: 20 })] });
  assert.equal(h.S.listArrivals.size, 3);

  const loading = h.loadList('a1', 'INBOX');
  await tick(5);
  // Concurrent arrival during loadList (version 4 > arrivalSeq 3)
  h.onMailEvent({ type: 'newMail', accountId: 'a1', receiveEpoch: 1, messages: [makeMail({ uid: 12 })] });
  assert.equal(h.S.listArrivals.size, 4);

  inflight.resolve({ items: [makeMail({ uid: 11 }), makeMail({ uid: 10 })], complete: true, more: false, uidValidity: 700, flagsRevision: 5 });
  await loading;

  // Versions <= 3 for a1|INBOX pruned; concurrent version 4 AND a2's arrival preserved!
  assert.equal(h.S.listArrivals.has(selectionModule.key(makeMail({ uid: 10 }))), false, 'old arrival uid 10 pruned');
  assert.equal(h.S.listArrivals.has(selectionModule.key(makeMail({ uid: 11 }))), false, 'old arrival uid 11 pruned');
  assert.equal(h.S.listArrivals.has(selectionModule.key(makeMail({ uid: 12 }))), true, 'concurrent arrival uid 12 preserved');
  assert.equal(h.S.listArrivals.has(selectionModule.key(makeMail({ accountId: 'a2', uid: 20 }))), true, 'other account arrival preserved');
  assert.deepEqual([...h.S.lists.get('a1|INBOX')].map((m) => m.uid), [12, 11, 10]);
});

test('S.seenIntents (500), S.showImages (200 per-msg, never evicting from:), S.remoteImageStates (100 + adoptRepairedAccount), S.receiptsHandled (500), S.ruleErrors (10min sweep), attachmentMetadataVisited (2000)', async () => {
  const clock = createFakeClock(1765000000000);
  const h = createHarness({ clock });
  h.S.accounts = [
    { id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' },
    { id: 'a2', email: 'a2@example.com', receiveEpoch: 1, receiveProtocol: 'imap' },
  ];
  h.S.acct = 'a1';

  // 1) S.seenIntents LRU cap 500
  h.setSeenIntent('k-pinned', 'op-pinned');
  h.S.flagOperations.set('k-pinned', { action: 'seen', value: true, operationId: 'op-pinned' });
  for (let i = 1; i <= 550; i++) h.setSeenIntent(`k-${i}`, `op-${i}`);
  assert.equal(h.S.seenIntents.size, 500, 'S.seenIntents capped at 500');
  assert.equal(h.S.seenIntents.has('k-pinned'), true, 'in-flight flagOperation intent preserved');
  assert.equal(h.S.seenIntents.has('k-1'), false, 'oldest intent evicted');
  assert.equal(h.S.seenIntents.has('k-550'), true, 'newest intent kept');
  h.S.flagOperations.delete('k-pinned');

  // 2) S.showImages: cap per-message keys at 200, NEVER evicting from: trusted senders
  for (let i = 1; i <= 30; i++) h.S.showImages.add(`from:trusted${i}@example.com`);
  for (let i = 1; i <= 250; i++) h.addShowImagesMessageKey(`a1|INBOX|${i}`);
  const trustedKeys = [...h.S.showImages].filter((k) => k.startsWith('from:'));
  const msgKeys = [...h.S.showImages].filter((k) => !k.startsWith('from:'));
  assert.equal(trustedKeys.length, 30, 'ALL 30 from: trusted-sender keys preserved');
  assert.equal(msgKeys.length, 200, 'per-message S.showImages keys capped at 200');
  assert.equal(h.S.showImages.has('a1|INBOX|1'), false, 'oldest per-message key evicted');
  assert.equal(h.S.showImages.has('a1|INBOX|250'), true, 'newest per-message key retained');

  // Verify renderReader sig still changes when S.showImages is full at 200 and message #251 enables remote images!
  const msg251 = h.internMessage(makeMail({ uid: 251 }), 1);
  h.S.lists.set('a1|INBOX', [msg251]);
  h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 251 };
  h.S.msg = { subject: 'Remote', html: '<img src="https://example.com/a.png">', hasRemote: true, from: { addr: 'stranger@example.com' }, to: [], cc: [], attachments: [] };
  h.renderReader();
  const sigBefore = h.elements['#reader'].dataset.sig;
  h.addShowImagesMessageKey('a1|INBOX|251'); // size stays 230 (30 trusted + 200 msgs)
  assert.equal(h.S.showImages.size, 230);
  h.renderReader();
  assert.notEqual(h.elements['#reader'].dataset.sig, sigBefore, 'renderReader sig must invalidate at full S.showImages cap');

  // 3) S.remoteImageStates: LRU cap 100 + cleared per account on adoptRepairedAccount
  for (let i = 1; i <= 120; i++) {
    h.setRemoteImageState(`${i <= 60 ? 'a1' : 'a2'}|INBOX|${i}`, { state: 'error', failed: 1, pending: 0 });
  }
  assert.equal(h.S.remoteImageStates.size, 100, 'S.remoteImageStates capped at 100');
  assert.equal(h.S.remoteImageStates.has('a1|INBOX|1'), false, 'oldest remoteImageState evicted');
  assert.equal(h.S.remoteImageStates.has('a1|INBOX|60'), true);
  assert.equal(h.S.remoteImageStates.has('a2|INBOX|120'), true);
  h.adoptRepairedAccount({ ...h.S.accounts[0], receiveEpoch: 2 });
  assert.equal([...h.S.remoteImageStates.keys()].some((k) => k.startsWith('a1|')), false, 'adoptRepairedAccount clears a1 remoteImageStates');
  assert.equal(h.S.remoteImageStates.has('a2|INBOX|120'), true, 'adoptRepairedAccount preserves a2 remoteImageStates');

  // 4) S.receiptsHandled: in-memory Set capped at 500
  const seed = Array.from({ length: 600 }, (_, i) => `a1|INBOX|${i + 1}|<m${i}>`);
  h.store.set('mb.receipts', JSON.stringify(seed));
  h.loadReceiptPrefs();
  assert.equal(h.S.receiptsHandled.size, 500, 'loadReceiptPrefs caps in-memory receiptsHandled at 500');
  assert.equal(h.S.receiptsHandled.has(seed[0]), false);
  assert.equal(h.S.receiptsHandled.has(seed[599]), true);
  h.addReceiptHandled('a1|INBOX|999|<new>');
  assert.equal(h.S.receiptsHandled.size, 500);
  assert.equal(h.S.receiptsHandled.has('a1|INBOX|999|<new>'), true);

  // 5) S.ruleErrors: sweep expired (>10 min) entries on write
  h.onMailEvent({ type: 'ruleError', accountId: 'a2', detail: 'Missing Folder A' });
  h.onMailEvent({ type: 'ruleError', accountId: 'a2', detail: 'Missing Folder B' });
  assert.equal(h.S.ruleErrors.size, 2);
  await clock.advance(5 * 60 * 1000); // +5 min
  h.onMailEvent({ type: 'ruleError', accountId: 'a2', detail: 'Missing Folder C' });
  assert.equal(h.S.ruleErrors.size, 3, 'unexpired entries (<10m) kept');
  await clock.advance(6 * 60 * 1000); // total +11 min for A & B, +6 min for C
  h.onMailEvent({ type: 'ruleError', accountId: 'a2', detail: 'Missing Folder D' });
  assert.equal(h.S.ruleErrors.has('a2@example.com：Missing Folder A'), false, 'expired A (>10m) swept on write');
  assert.equal(h.S.ruleErrors.has('a2@example.com：Missing Folder B'), false, 'expired B (>10m) swept on write');
  assert.equal(h.S.ruleErrors.has('a2@example.com：Missing Folder C'), true, 'unexpired C (6m) retained');
  assert.equal(h.S.ruleErrors.has('a2@example.com：Missing Folder D'), true, 'new D recorded');

  // 6) attachmentMetadataVisited: LRU cap 2000
  for (let i = 1; i <= 2100; i++) h.markAttachmentMetadataVisited(`key-${i}`);
  assert.equal(h.attachmentMetadataVisited.size, 2000, 'attachmentMetadataVisited capped at 2000');
  assert.equal(h.attachmentMetadataVisited.has('key-1'), false);
  assert.equal(h.attachmentMetadataVisited.has('key-2100'), true);
});

test('S.bufferRecords prunes terminal records older than 5 min & caps at 50 without ever dropping active/pending buffers', async () => {
  const clock = createFakeClock(1765000000000);
  const h = createHarness({ clock });
  h.S.accounts = [{ id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];

  // Add 3 active/pending + 1 old terminal (>5 min) + 60 recent terminal records
  h.onSendRecord({ id: 'act-1', accountId: 'a1', version: 1, status: 'buffered', deadline: clock.now + 30000 });
  h.onSendRecord({ id: 'act-2', accountId: 'a1', version: 1, status: 'paused' });
  h.onSendRecord({ id: 'act-3', accountId: 'a1', version: 1, status: 'submitting' });
  h.onSendRecord({ id: 'term-old', accountId: 'a1', version: 2, status: 'accepted', updatedAt: clock.now - 6 * 60 * 1000 });
  assert.equal(h.S.bufferRecords.some((r) => r.id === 'term-old'), false, 'terminal record >5 min pruned immediately');

  for (let i = 1; i <= 60; i++) {
    h.onSendRecord({ id: `term-${i}`, accountId: 'a1', version: 2, status: 'accepted', updatedAt: clock.now + i });
  }
  assert.equal(h.S.bufferRecords.length, 50, 'S.bufferRecords capped at 50');
  for (const id of ['act-1', 'act-2', 'act-3']) {
    assert.equal(h.S.bufferRecords.some((r) => r.id === id), true, `active buffer ${id} NEVER dropped`);
  }
  assert.equal(h.S.bufferRecords.some((r) => r.id === 'term-1'), false, 'oldest terminal records pruned past cap');
  assert.equal(h.S.bufferRecords.some((r) => r.id === 'term-60'), true, 'newest terminal records kept');

  // After 6 minutes, all terminal records expire while active buffers remain untouched
  await clock.advance(6 * 60 * 1000);
  h.pruneBufferRecords();
  assert.deepEqual([...h.S.bufferRecords].map((r) => r.id).sort(), ['act-1', 'act-2', 'act-3']);

  // Even >50 active buffers are NEVER dropped
  for (let i = 4; i <= 55; i++) {
    h.onSendRecord({ id: `act-${i}`, accountId: 'a1', version: 1, status: 'buffered', deadline: clock.now + 30000 });
  }
  assert.equal(h.S.bufferRecords.length, 55, 'active/pending buffers are never dropped even above 50');
});

test('S.mailReminders prunes completed/cancelled records while keeping active __snoozed/__reminders views and in-flight X07 tombstones intact', async () => {
  const remindersReply = deferred();
  const h = createHarness({
    invokeHandler: async (cmd) => {
      if (cmd === 'list_saved_views') return [];
      if (cmd === 'list_active_sends') return [];
      if (cmd === 'list_mail_reminders') return remindersReply.promise;
      return [];
    },
  });
  h.S.accounts = [{ id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';

  // 1) In-flight refreshProductivity: live completed tombstone overrides stale scheduled snapshot (X07)
  //    while backend-only historical completed/cancelled rows are pruned!
  const refreshing = h.refreshProductivity();
  h.upsertReminder({ id: 'live-done', accountId: 'a1', kind: 'followup', state: 'completed', version: 4, dueAt: Date.now() + 1000 });
  remindersReply.resolve([
    { id: 'live-done', accountId: 'a1', kind: 'followup', state: 'scheduled', version: 1, dueAt: Date.now() + 1000 },
    { id: 'hist-completed', accountId: 'a1', kind: 'snooze', state: 'completed', version: 2, dueAt: Date.now() - 1000 },
    { id: 'hist-cancelled', accountId: 'a1', kind: 'followup', state: 'cancelled', version: 2, dueAt: Date.now() - 1000 },
    { id: 'active-snooze', accountId: 'a1', kind: 'snooze', state: 'scheduled', version: 1, dueAt: Date.now() + 60000 },
    { id: 'active-followup', accountId: 'a1', kind: 'followup', state: 'due', version: 1, dueAt: Date.now() - 1000 },
    { id: 'active-orphaned', accountId: 'a1', kind: 'snooze', state: 'orphaned', version: 1, dueAt: Date.now() + 60000 },
  ]);
  await refreshing;

  assert.equal(h.S.mailReminders.find((r) => r.id === 'live-done')?.state, 'completed', 'in-flight X07 tombstone kept');
  assert.equal(h.S.mailReminders.some((r) => r.id === 'hist-completed'), false, 'historical completed row pruned');
  assert.equal(h.S.mailReminders.some((r) => r.id === 'hist-cancelled'), false, 'historical cancelled row pruned');
  assert.equal(h.S.mailReminders.some((r) => r.id === 'active-snooze'), true);
  assert.equal(h.S.mailReminders.some((r) => r.id === 'active-followup'), true);
  assert.equal(h.S.mailReminders.some((r) => r.id === 'active-orphaned'), true);

  // 2) Steady-state upsertReminder (no refresh in flight) prunes completed/cancelled immediately & blocks stale rollback
  h.upsertReminder({ id: 'active-followup', accountId: 'a1', kind: 'followup', state: 'completed', version: 2, dueAt: Date.now() });
  assert.equal(h.S.mailReminders.some((r) => r.id === 'active-followup'), false, 'completed reminder removed from S.mailReminders');
  h.upsertReminder({ id: 'active-followup', accountId: 'a1', kind: 'followup', state: 'due', version: 1, dueAt: Date.now() });
  assert.equal(h.S.mailReminders.some((r) => r.id === 'active-followup'), false, 'stale lower version cannot resurrect completed reminder');

  // 3) Active __snoozed and __reminders views render cleanly with zero breakage
  h.S.folder = '__snoozed';
  assert.equal(h.renderProductivityList(), true);
  assert.match(h.elements['#list'].innerHTML, /data-reminder-id="active-snooze"/);
  h.S.folder = '__reminders';
  assert.equal(h.renderProductivityList(), true);
  assert.match(h.elements['#list'].innerHTML, /data-reminder-id="active-orphaned"/);
});

test('visibleListSnapshot.displayed stays bounded within the same scope while preserving current list, pending arrivals, and recent flicker protection', () => {
  const snap = readerMotionModule.createListSnapshot((x) => x.id);

  // Start with 10 items, then churn through 800 distinct messages in the same scope
  let active = Array.from({ length: 10 }, (_, i) => ({ id: `init-${i}` }));
  snap.update(active, { scope: 'inbox' });
  for (let round = 1; round <= 80; round++) {
    active = Array.from({ length: 10 }, (_, i) => ({ id: `r${round}-${i}` }));
    snap.update(active, { scope: 'inbox', reading: true });
  }
  // Current 10 + at most 200 recently departed tail = 210 (instead of 810 unbounded!)
  assert.ok(snap.displayedSize <= 210, `displayed must stay bounded (got ${snap.displayedSize})`);
  assert.ok(snap.displayedSize >= 10, 'current list keys retained');

  // Pending arrival + current list items are NEVER lost to pruning
  snap.markNew([{ id: 'arrival-live' }]);
  const withArrival = [{ id: 'arrival-live' }, ...active];
  const res = snap.update(withArrival, { scope: 'inbox', reading: true });
  assert.equal(res.pending, 1);
  // Duplicate markNew on a current item stays 0
  snap.markNew([active[0]]);
  assert.equal(snap.update(withArrival, { scope: 'inbox', reading: true }).pending, 1);
});

test('attachment-center.js clears previewItems and previewOptions on closePreview and nativeClosed while preserving action=source', async () => {
  const invoked = [];
  const sourceClicks = [];
  const docBody = createDomElement('body');
  const closeBtn = createDomElement('button');
  const prevBtn = createDomElement('button');
  const nextBtn = createDomElement('button');
  const titleEl = createDomElement('strong');
  const contentEl = createDomElement('div');
  let activeLayer = null;

  const fakeCrypto = { randomUUID: (() => { let n = 0; return () => `req-${++n}`; })() };
  const context = vm.createContext({
    window: { MailBeaconPlatform: { current: 'macos' }, crypto: fakeCrypto },
    crypto: fakeCrypto,
    document: {
      activeElement: null,
      body: {
        append(node) { activeLayer = node; node.isConnected = true; },
      },
      addEventListener() {},
      createElement() {
        const layer = createDomElement('div');
        layer.querySelector = (sel) => {
          if (sel === '[data-preview-action="close"]') return closeBtn;
          if (sel === '[data-preview-action="previous"]') return prevBtn;
          if (sel === '[data-preview-action="next"]') return nextBtn;
          if (sel === '#attachment-preview-title') return titleEl;
          if (sel === '.attachment-preview-content') return contentEl;
          return null;
        };
        return layer;
      },
    },
    console, setTimeout, clearTimeout,
  });
  vm.runInContext(attachmentCenterSource, context);
  const api = context.window.MailBeaconAttachments;

  const items = [
    { source: { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 1 }, partId: 0, rawHash: 'h1', parserVersion: 1, filename: 'doc.pdf', mime: 'application/pdf' },
    { source: { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 2 }, partId: 0, rawHash: 'h2', parserVersion: 1, filename: 'img.png', mime: 'image/png' },
  ];
  const opts = {
    invoke: async (cmd, args) => { invoked.push({ cmd, args }); return { kind: 'nativePdf' }; },
    onSource: (src) => sourceClicks.push(src),
    onFileAction: async () => {},
  };

  // 1) showPreview -> closePreview clears previewItems & previewOptions
  api.showPreview(items, 0, opts, closeBtn);
  await tick(5);
  assert.deepEqual({ ...api._previewState() }, { items: 2, hasOptions: true, index: 0 });
  await api.closePreview();
  assert.deepEqual({ ...api._previewState() }, { items: 0, hasOptions: false, index: 0 }, 'closePreview clears previewItems and previewOptions');
  assert.equal(api.previewActive(), false);

  // 2) showPreview -> nativeClosed clears previewItems & previewOptions
  api.showPreview(items, 1, opts, closeBtn);
  await tick(5);
  assert.deepEqual({ ...api._previewState() }, { items: 2, hasOptions: true, index: 1 });
  const reqId = invoked.filter((c) => c.cmd === 'preview_attachment').at(-1).args.requestId;
  api.nativeClosed({ requestId: reqId });
  assert.deepEqual({ ...api._previewState() }, { items: 0, hasOptions: false, index: 0 }, 'nativeClosed clears previewItems and previewOptions');

  // 3) Clicking action="source" closes preview cleanly AND still invokes opts.onSource(item.source)!
  api.showPreview(items, 0, opts, closeBtn);
  await tick(5);
  const sourceBtn = {
    dataset: { previewAction: 'source' },
    closest: (sel) => (sel === '[data-preview-action]' ? sourceBtn : null),
  };
  let prevented = false;
  let stopped = false;
  activeLayer.dispatchEvent('click', {
    target: sourceBtn,
    preventDefault() { prevented = true; },
    stopPropagation() { stopped = true; },
  });
  await tick(5);
  assert.equal(prevented, true);
  assert.equal(stopped, true);
  assert.deepEqual({ ...api._previewState() }, { items: 0, hasOptions: false, index: 0 }, 'source action clears preview state');
  assert.equal(sourceClicks.length, 1, 'onSource callback invoked cleanly despite previewOptions being cleared on close');
  assert.equal(sourceClicks[0].uid, 1);
});

// ---------------------------------------------------------------------------
// 4. Launch spike reduction (boot fromBoot + indexComplete no-op skip) & O(1) lookups
// ---------------------------------------------------------------------------
test('boot() skips redundant list_saved_messages when list_messages resolves locally, and falls back after 80ms when network blocks', async () => {
  // 4a) Warm boot: list_messages resolves locally immediately -> 0 list_saved_messages calls, 0 double-render
  const warmClock = createFakeClock();
  const warm = createHarness({
    clock: warmClock,
    invokeHandler: async (cmd, args) => {
      if (cmd === 'snapshot') {
        return {
          windowVisible: true,
          accounts: [{ id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }],
          live: { a1: { state: 'online', detail: '', unread: 1, inbox: [makeMail({ uid: 1 })], flagsRevision: 5 } },
        };
      }
      if (cmd === 'list_messages') {
        return { items: [makeMail({ uid: 2 }), makeMail({ uid: 1 })], complete: true, more: false, uidValidity: 700, flagsRevision: 5 };
      }
      if (cmd === 'list_folders' || cmd === 'list_saved_folders') return [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
      if (cmd === 'outbox_list' || cmd === 'compose_recovery_list' || cmd === 'list_saved_views' || cmd === 'list_mail_reminders' || cmd === 'list_active_sends') return [];
      if (cmd === 'get_prefs') return {};
      return null;
    },
  });
  await warm.runBoot();
  await tick(5);
  await warmClock.advance(100);
  assert.equal(warm.calls.filter((c) => c.cmd === 'list_saved_messages').length, 0, 'warm boot skips list_saved_messages when list_messages resolves locally');
  assert.equal(warm.calls.filter((c) => c.cmd === 'list_messages').length, 1);
  assert.deepEqual([...warm.S.lists.get('a1|INBOX')].map((m) => m.uid), [2, 1]);
  assert.equal(warm.S.exhausted.has('a1|INBOX'), true);

  // 4b) Slow network boot: list_messages blocks >80ms -> fallback invokes list_saved_messages without clobbering late resolution
  const slowClock = createFakeClock();
  const networkList = deferred();
  const slow = createHarness({
    clock: slowClock,
    invokeHandler: async (cmd) => {
      if (cmd === 'list_saved_messages') {
        return { items: [makeMail({ uid: 10 })], hasMore: true, nextCursor: 'c1', coverage: [{ folder: 'INBOX', uidValidity: 700 }] };
      }
      if (cmd === 'list_messages') return networkList.promise;
      return null;
    },
  });
  slow.S.accounts = [{ id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  slow.S.acct = 'a1';
  const loading = slow.loadList('a1', 'INBOX', { fromBoot: true });
  assert.equal(slow.calls.filter((c) => c.cmd === 'list_saved_messages').length, 0, 'before 80ms, no saved prefetch yet');
  await slowClock.advance(80);
  await tick(5);
  assert.equal(slow.calls.filter((c) => c.cmd === 'list_saved_messages').length, 1, 'after 80ms stall, falls back to list_saved_messages');
  assert.deepEqual([...slow.S.lists.get('a1|INBOX')].map((m) => m.uid), [10]);
  networkList.resolve({ items: [makeMail({ uid: 11 }), makeMail({ uid: 10 })], complete: true, more: false, uidValidity: 700, flagsRevision: 2 });
  await loading;
  assert.deepEqual([...slow.S.lists.get('a1|INBOX')].map((m) => m.uid), [11, 10]);
  assert.equal(slow.S.exhausted.has('a1|INBOX'), true);
  // 4c) Concurrent fromBoot fallback: list_saved_messages resolves AFTER list_messages settles with a newer generation/dropped UID
  //     -> late saved page MUST bail out BEFORE internMessage so obsolete rows never enter S.messages/S.byLocation/S.byLogicalId!
  const raceClock = createFakeClock();
  const lateSaved = deferred();
  const raceNetwork = deferred();
  const race = createHarness({
    clock: raceClock,
    invokeHandler: async (cmd) => {
      if (cmd === 'list_saved_messages') return lateSaved.promise;
      if (cmd === 'list_messages') return raceNetwork.promise;
      return null;
    },
  });
  race.S.accounts = [{ id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  race.S.acct = 'a1';
  const raceLoad = race.loadList('a1', 'INBOX', { fromBoot: true });
  await raceClock.advance(80); // fires bootSavedTimer -> list_saved_messages now in-flight concurrently
  assert.equal(race.calls.filter((c) => c.cmd === 'list_saved_messages').length, 1);
  // list_messages settles FIRST with newer uidValidity 701 and only uid 50 (uid 999 was expunged/obsolete)
  raceNetwork.resolve({ items: [makeMail({ uid: 50, uidValidity: 701 })], complete: true, more: false, uidValidity: 701, flagsRevision: 3 });
  await raceLoad;
  // Now late list_saved_messages resolves with obsolete uidValidity 700 / expunged uid 999
  lateSaved.resolve({
    items: [makeMail({ uid: 999, uidValidity: 700, gmMsgid: 'gm-obsolete-saved' })],
    hasMore: false,
    nextCursor: null,
    coverage: [{ folder: 'INBOX', uidValidity: 700 }],
  });
  await tick(5);
  assert.equal(race.findMsg({ accountId: 'a1', folder: 'INBOX', uid: 999 }), null, 'late list_saved_messages must NOT intern obsolete row into S.messages/S.byLocation');
  assert.equal(race.S.byLogicalId.has('a1|1|gm:gm-obsolete-saved'), false, 'late list_saved_messages must NOT pollute S.byLogicalId');
  assert.deepEqual([...race.S.lists.get('a1|INBOX')].map((m) => [m.uid, m.uidValidity]), [[50, 701]]);
});

test('listIndex/searchIndex skip redundant indexComplete reload ONLY when S.exhausted holds complete list at matching (uidValidity, flagsRevision)', async () => {
  let listCalls = 0;
  let serverItems = [makeMail({ uid: 2 }), makeMail({ uid: 1 })];
  let serverUv = 700;
  let serverRev = 12;
  const h = createHarness({
    invokeHandler: async (cmd) => {
      if (cmd === 'list_saved_messages') return { items: [], hasMore: false };
      if (cmd === 'list_messages') {
        listCalls++;
        return { items: serverItems, complete: true, more: false, uidValidity: serverUv, flagsRevision: serverRev };
      }
      return null;
    },
  });
  h.S.accounts = [{ id: 'a1', email: 'a1@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';

  await h.loadList('a1', 'INBOX');
  assert.equal(listCalls, 1);
  assert.equal(h.S.exhausted.has('a1|INBOX'), true);
  assert.deepEqual({ ...h.S.listCompleteMeta.get('a1|INBOX') }, { uidValidity: 700, flagsRevision: 12, count: 2 });

  // 1) listIndex with exact matching (uidValidity, flagsRevision) -> SKIPPED
  h.onMailEvent({ type: 'listIndex', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 700, flagsRevision: 12 });
  await tick(5);
  assert.equal(listCalls, 1, 'matching (uidValidity, flagsRevision) listIndex skips redundant loadList');

  // 2) searchIndex with exact matching (uidValidity, flagsRevision) -> SKIPPED
  h.onMailEvent({
    type: 'searchIndex', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX',
    uidValidity: 700, flagsRevision: 12,
    indexing: { running: false, complete: true, indexed: 2, total: 2, bodyIndexed: 2, bodyTotal: 2 },
  });
  await tick(5);
  assert.equal(listCalls, 1, 'matching (uidValidity, flagsRevision) searchIndex skips redundant loadList');

  // 3) listIndex with NEWER flagsRevision (13) -> RELOADED
  serverRev = 13;
  h.onMailEvent({ type: 'listIndex', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 700, flagsRevision: 13 });
  await tick(5);
  assert.equal(listCalls, 2, 'newer flagsRevision triggers reload');

  // 4) listIndex with NEW uidValidity (701) -> RELOADED
  serverUv = 701;
  serverItems = [makeMail({ uid: 1, uidValidity: 701 })];
  h.onMailEvent({ type: 'listIndex', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 701, flagsRevision: 13 });
  await tick(5);
  assert.equal(listCalls, 3, 'different uidValidity triggers reload');

  // 5) Unversioned listIndex (e.g. backend freshness delta) -> RELOADED (no stale-list regression!)
  h.onMailEvent({ type: 'listIndex', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX' });
  await tick(5);
  assert.equal(listCalls, 4, 'unversioned listIndex still reloads to avoid stale freshness');

  // 6) Unversioned searchIndex (even with equal total) -> RELOADED so full-folder flag/encoding updates never go stale!
  h.S.indexing.delete('a1|INBOX');
  h.onMailEvent({
    type: 'searchIndex', accountId: 'a1', receiveEpoch: 1, folder: 'INBOX',
    indexing: { running: false, complete: true, indexed: 1, total: 1 },
  });
  await tick(5);
  assert.equal(listCalls, 5, 'unversioned searchIndex reloads to prevent stale flags/encoding/UIDs');
});

test('isEntityInboxUnread, applyEntityPatch, and dropEntity use O(1) S.byLocation/S.byLogicalId with 0 allLists() and 0 S.messages full scans, while keeping un-interned thread/search fixtures safe', () => {
  const h = createHarness();
  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'me@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: '[Gmail]/All Mail', name: '所有邮件', role: 'all' },
    { path: 'Work', name: 'Work', role: 'other' },
  ];
  h.S.live.a1 = { state: 'online', detail: '', unread: 500, receiveEpoch: 1 };

  const inboxList = [];
  const allMailList = [];
  for (let i = 1; i <= 500; i++) {
    const gmMsgid = `181749203847190${String(i).padStart(4, '0')}`;
    inboxList.push(h.internMessage(makeMail({ folder: 'INBOX', uid: i, seen: false, gmMsgid, gmLabels: ['\\Inbox'] }), 1));
    allMailList.push(h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 10000 + i, seen: false, gmMsgid, gmLabels: ['\\Inbox'] }), 1));
  }
  h.S.lists.set('a1|INBOX', inboxList);
  h.S.lists.set('a1|[Gmail]/All Mail', allMailList);

  // Instrument S.lists.values, S.messages.values, and S.messages[Symbol.iterator] to catch any linear scans!
  let listValuesScans = 0;
  let messageFullScans = 0;
  const origListsValues = h.S.lists.values.bind(h.S.lists);
  h.S.lists.values = () => { listValuesScans++; return origListsValues(); };
  const origMessagesValues = h.S.messages.values.bind(h.S.messages);
  h.S.messages.values = () => { messageFullScans++; return origMessagesValues(); };
  const origMessagesIter = h.S.messages[Symbol.iterator].bind(h.S.messages);
  h.S.messages[Symbol.iterator] = () => { messageFullScans++; return origMessagesIter(); };

  // Also put an un-interned copy in S.thread.items to verify safe targeted fixture handling
  const unInternedThreadRow = { ...inboxList[10] };
  h.S.thread = { key: 't1', items: [unInternedThreadRow] };

  // 1) isEntityInboxUnread -> O(1), 0 full scans
  assert.equal(h.isEntityInboxUnread(allMailList[10]), true);
  assert.equal(listValuesScans, 0, 'isEntityInboxUnread must not scan allLists()');
  assert.equal(messageFullScans, 0, 'isEntityInboxUnread must not scan S.messages');

  // 2) applyEntityPatch -> O(1) across primary, Gmail sibling, and un-interned S.thread copy
  h.applyEntityPatch(allMailList[10], { seen: true, flagged: true }, { flagsRevision: 2, acknowledgement: true, updateUnreadCount: true });
  assert.equal(listValuesScans, 0, 'applyEntityPatch must not scan allLists()');
  assert.equal(messageFullScans, 0, 'applyEntityPatch must not scan S.messages');
  assert.equal(allMailList[10].seen, true);
  assert.equal(inboxList[10].seen, true, 'INBOX sibling patched via S.byLogicalId');
  assert.equal(inboxList[10].flagged, true);
  assert.equal(unInternedThreadRow.seen, true, 'un-interned S.thread copy patched safely');
  assert.equal(h.S.live.a1.unread, 499);

  // 3) dropEntity -> O(1) lookup + O(1) S.messages removal via S.byLocation (0 allLists / 0 S.messages scans)
  const dropped = h.dropEntity(allMailList[10], { action: 'trash' });
  assert.equal(listValuesScans, 0, 'dropEntity must not scan allLists()');
  assert.equal(messageFullScans, 0, 'dropEntity must not scan S.messages');
  assert.equal(dropped.length, 2, 'drops both All Mail and INBOX siblings');
  assert.equal(h.findMsg({ accountId: 'a1', folder: 'INBOX', uid: 11 }), null);
  assert.equal(h.findMsg({ accountId: 'a1', folder: '[Gmail]/All Mail', uid: 10011 }), null);
  assert.equal(h.S.thread.items.length, 0, 'un-interned S.thread row removed');
  assert.equal(h.S.lists.get('a1|INBOX').length, 499);
  assert.equal(h.S.lists.get('a1|[Gmail]/All Mail').length, 499);
});
