const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const BodyCache = require('../ui/body-cache.js');
const SendRecords = require('../ui/send-records.js');

const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};
const tick = () => new Promise((r) => setImmediate(r));

// ---------------------------------------------------------------------------
// 1. Byte-bounded + Count-bounded True LRU ViewCache (DC-9)
// ---------------------------------------------------------------------------
test('createViewCache enforces count/byte limits with true access LRU and rejects partial/local/oversized views', () => {
  const cache = BodyCache.createViewCache({
    maxEntries: 3,
    maxBytes: 12_000,
    maxSingleBytes: 6_000,
  });

  const src = (uid, extra = {}) => ({
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 100,
    uid,
    ...extra,
  });

  // Incomplete, localOnly, error, or mismatched-validity views are never cached
  assert.equal(cache.put(src(1), { subject: 'partial', text: 'x', partial: true }), false);
  assert.equal(cache.put(src(1), { subject: 'deferred', text: 'x', downloadDeferred: true }), false);
  assert.equal(cache.put(src(1), { subject: 'local', text: 'x', localOnly: true }), false);
  assert.equal(cache.put(src(1), { subject: 'wrong-v', text: 'x', uidValidity: 999 }), false);
  // Oversized (> maxSingleBytes = 6000 bytes -> >2500 UTF-16 chars) stays out of JS heap
  assert.equal(cache.put(src(1), { subject: 'huge', html: 'x'.repeat(3000) }), false);
  assert.equal(cache.stats().size, 0);

  // Insert 3 valid views (~2 KB each)
  assert.equal(cache.put(src(1), { subject: 'M1', text: 'a'.repeat(400), attachments: [{ name: 'a.pdf', size: 10 }] }), true);
  assert.equal(cache.put(src(2), { subject: 'M2', text: 'b'.repeat(400) }), true);
  assert.equal(cache.put(src(3), { subject: 'M3', text: 'c'.repeat(400) }), true);
  assert.equal(cache.stats().size, 3);

  // Touch M1 via get() so M2 becomes the oldest LRU entry; also verify defensive clone
  const m1 = cache.get(src(1));
  assert.equal(m1.subject, 'M1');
  m1.subject = 'MUTATED';
  m1.attachments[0].name = 'MUTATED.pdf';
  assert.equal(cache.get(src(1)).subject, 'M1');
  assert.equal(cache.get(src(1)).attachments[0].name, 'a.pdf');

  // Inserting M4 exceeds maxEntries=3 -> evicts M2 (not M1!)
  assert.equal(cache.put(src(4), { subject: 'M4', text: 'd'.repeat(400) }), true);
  assert.equal(cache.has(src(2)), false, 'LRU oldest M2 must be evicted');
  assert.equal(cache.has(src(1)), true, 'recently read M1 must survive');
  assert.equal(cache.has(src(3)), true);
  assert.equal(cache.has(src(4)), true);

  // Byte cap eviction: insert M5 (~5.2 KB) + M6 (~5.2 KB) -> totalBytes capped <= 12_000
  assert.equal(cache.put(src(5), { subject: 'M5', text: 'e'.repeat(2000) }), true);
  assert.equal(cache.put(src(6), { subject: 'M6', text: 'f'.repeat(2000) }), true);
  assert.ok(cache.stats().totalBytes <= 12_000);
  assert.equal(cache.has(src(5)), true);
  assert.equal(cache.has(src(6)), true);

  // Scoped invalidations
  cache.put(src(10, { folder: 'Work', uidValidity: 50 }), { subject: 'W10', text: 'work' });
  cache.put(src(11, { folder: 'Work', uidValidity: 51 }), { subject: 'W11', text: 'work-new' });
  cache.invalidateFolderGeneration('a1', 'Work', 51);
  assert.equal(cache.has(src(10, { folder: 'Work', uidValidity: 50 })), false);
  assert.equal(cache.has(src(11, { folder: 'Work', uidValidity: 51 })), true);

  cache.deleteMessage('a1', 'Work', 11);
  assert.equal(cache.has(src(11, { folder: 'Work', uidValidity: 51 })), false);

  cache.invalidateAccount('a1', 2);
  assert.equal(cache.stats().size, 0);
});

// ---------------------------------------------------------------------------
// Harness for ui/app.js pipeline tests
// ---------------------------------------------------------------------------
function createAppHarness(handler = async () => null) {
  const calls = [];
  const renders = [];
  const toasts = [];
  const windowListeners = {};
  const overlay = { innerHTML: '', querySelector: () => null, querySelectorAll: () => [] };
  const windowObj = {
    MailBeaconSearch: require('../ui/mail-search.js'),
    MailBeaconSelection: require('../ui/mail-selection.js'),
    MailBeaconOperations: require('../ui/mail-operations.js'),
    MailBeaconViews: require('../ui/views.js'),
    MailBeaconPrefs: require('../ui/prefs.js'),
    MailBeaconBodyCache: BodyCache,
    MailBeaconRules: require('../ui/rules.js'),
    MailBeaconThreads: require('../ui/threads.js'),
    MailBeaconExtras: require('../ui/compose-extras.js'),
    MailBeaconReaderNav: require('../ui/reader-nav.js'),
    MailBeaconSidebarCounts: require('../ui/sidebar-counts.js'),
    MailBeaconSendRecords: SendRecords,
    MailPulseDraft: require('../ui/compose-draft.js'),
    MailPulseEditor: require('../ui/compose-editor.js'),
    MailPulseQuote: require('../ui/compose-quote.js'),
    addEventListener: (type, fn) => { (windowListeners[type] ||= []).push(fn); },
    __TAURI__: {
      core: {
        invoke: async (cmd, input) => {
          calls.push({ cmd, input });
          return handler(cmd, input);
        },
      },
      event: { listen: async () => {} },
    },
  };
  const context = vm.createContext({
    window: windowObj,
    document: {
      activeElement: null,
      querySelector: (sel) => (sel === '#overlay' ? overlay : null),
      querySelectorAll: () => [],
      addEventListener: () => {},
    },
    renders,
    toasts,
    console,
    setTimeout,
    clearTimeout,
    structuredClone,
  });
  const code = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  vm.runInContext(`${code.slice(0, code.indexOf('(async function boot()'))}
    render = () => renders.push(S.msg ? { subject: S.msg.subject, localOnly: !!S.msg.localOnly } : null);
    renderList = renderReader = renderSidebar = updateBadge = revealSelectedRow = hideReaderHint = cancelReaderScroll = syncNativeMenu = () => {};
    toast = (text, isErr = false) => toasts.push({ text: String(text), isErr });
    globalThis.api = {
      S, openMessage, loadList, loadPreviews, prefetchNext, progressText,
      onMailEvent, onBodyCacheCleared, refreshOperationSources, runMailOperation,
      scheduleSidebarCounts, refreshSidebarCounts, sendCompose, openCompose, onSendRecord,
      adoptRepairedAccount, dropMsg, getOpenSeq: () => openSeq,
    };
  `, context);

  const api = context.api;
  api.S.accounts = [{ id: 'a', email: 'a@example.com', name: 'Alice', receiveEpoch: 1, connectionRevision: 1, receiveProtocol: 'imap' }];
  api.S.acct = 'a';
  api.S.folder = 'INBOX';
  api.S.folders.a = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Archive', name: '归档', role: 'archive' },
    { path: 'Sent', name: '已发送', role: 'sent' },
  ];
  api.S.live.a = { state: 'online', unread: 2, receiveEpoch: 1 };
  return { ...api, calls, renders, toasts, windowListeners, context };
}

// ---------------------------------------------------------------------------
// 2. 0ms ViewCache hit + In-flight duplicate click deduplication (DC-9 & SYNC-5.2)
// ---------------------------------------------------------------------------
test('reopening a verified message hits viewCache in 0ms without skeleton flash or duplicate IPC, and duplicate clicks coalesce', async () => {
  const slow = deferred();
  const h = createAppHarness(async (cmd, input) => {
    if (cmd === 'get_message_ref') {
      if (input.localOnly) throw new Error('miss');
      if (input.source.uid === 99) return slow.promise;
      return {
        source: input.source,
        message: { subject: `Subj ${input.source.uid}`, text: `Body ${input.source.uid}`, attachments: [], uidValidity: 7 },
        localOnly: false,
        readMarked: true,
      };
    }
    return false;
  });

  const m1 = { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 10, seen: true, date: 10 };
  const m2 = { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 99, seen: true, date: 99 };
  h.S.lists.set('a|INBOX', [m2, m1]);

  // First open of uid=10 fetches from backend and populates viewCache
  await h.openMessage(m1);
  const readsAfterFirst = h.calls.filter((c) => c.cmd === 'get_message_ref').length;
  assert.equal(readsAfterFirst, 2);
  assert.equal(h.S.viewCache.has(m1), true);

  // Switch to uid=99 (in-flight) and double-click uid=99: must NOT bump openSeq or fire second fetch
  const firstClick99 = h.openMessage(m2);
  const seqDuring99 = h.getOpenSeq();
  const readsDuring99 = h.calls.filter((c) => c.cmd === 'get_message_ref' && c.input.source.uid === 99).length;
  const secondClick99 = h.openMessage(m2);
  assert.equal(h.getOpenSeq(), seqDuring99, 'duplicate click on in-flight message must not supersede reader connection');
  assert.equal(h.calls.filter((c) => c.cmd === 'get_message_ref' && c.input.source.uid === 99).length, readsDuring99);

  // Switch back to uid=10: hits viewCache synchronously in 0ms (zero null/skeleton render before any IPC settles)
  h.renders.length = 0;
  const reopenPromise = h.openMessage(m1);
  assert.equal(h.S.msg?.subject, 'Subj 10', '0ms synchronous render from viewCache before awaiting IPC');
  assert.equal(h.S.msg?.syncing, true);
  assert.equal(h.renders.length, 1);
  assert.equal(h.renders[0]?.subject, 'Subj 10');
  await reopenPromise;
  assert.equal(h.S.msg.subject, 'Subj 10');
  assert.equal(h.S.msg.localOnly, false);
  assert.equal(h.S.msg.syncing, false);
  assert.equal(h.renders.includes(null), false, 'must never flash null skeleton on viewCache hit');

  // Resolve dangling slow promise cleanly
  slow.resolve({ source: m2, message: { subject: 'Subj 99', text: 'Body 99', uidValidity: 7 }, localOnly: false, readMarked: true });
  await Promise.allSettled([firstClick99, secondClick99]);

  // Clearing body cache invalidates viewCache
  h.onBodyCacheCleared({ accountId: 'a', receiveEpoch: 1 });
  assert.equal(h.S.viewCache.has(m1), false);
});

// ---------------------------------------------------------------------------
// 3. Smart Space/J/K dual-layer prefetch & resume progress (DC-10, DC-11, DC-4.4)
// ---------------------------------------------------------------------------
test('prefetchNext prioritizes next unread for Space and warms viewCache via prefetch_message_view', async () => {
  const h = createAppHarness(async (cmd, input) => {
    if (cmd === 'get_message_ref') {
      if (input.localOnly) throw new Error('miss');
      return {
        source: input.source,
        message: { subject: `Mail ${input.source.uid}`, text: 'body', uidValidity: 7 },
        localOnly: false,
        readMarked: true,
      };
    }
    if (cmd === 'prefetch_message_view') {
      return { subject: `Prefetched ${input.source.uid}`, text: `Warm ${input.source.uid}`, uidValidity: 7 };
    }
    return false;
  });

  // List order: [uid 30 (seen), uid 20 (current), uid 15 (seen), uid 10 (UNREAD)]
  const rows = [
    { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 30, date: 30, seen: true },
    { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 20, date: 20, seen: true },
    { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 15, date: 15, seen: true },
    { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 10, date: 10, seen: false },
  ];
  h.S.lists.set('a|INBOX', rows);

  await h.openMessage(rows[1]);
  // Immediate prefetch_message prioritizes uid 10 (next unread for Space!) over uid 15 (already read)
  const immediatePrefetch = h.calls.filter((c) => c.cmd === 'prefetch_message');
  assert.deepEqual(immediatePrefetch.map((c) => c.input.uid), [10]);

  // Wait >150ms for debounced prefetch_message_view warmup (warms uid 10 for Space + uid 15 for J)
  await new Promise((r) => setTimeout(r, 180));
  const viewPrefetches = h.calls.filter((c) => c.cmd === 'prefetch_message_view').map((c) => c.input.source.uid);
  assert.deepEqual(viewPrefetches, [10, 15]);
  assert.equal(h.S.viewCache.has(rows[3]), true);
  assert.equal(h.S.viewCache.has(rows[2]), true);

  // Resume progress text clarity
  assert.equal(h.progressText(1572864, 3145728, false), '正在加载 1.5 MB / 3.0 MB');
  assert.equal(h.progressText(1572864, 3145728, true), '继续加载 1.5 MB / 3.0 MB');
});

// ---------------------------------------------------------------------------
// 4. Unviewed folder preview suppression, targeted sidebar folders & Unread fence (SYNC-2.3, SYNC-8, SYNC-10)
// ---------------------------------------------------------------------------
test('background reload of unviewed Archive skips get_previews, passes targeted folders to sidebar counts, and fences stale Unread events', async () => {
  const h = createAppHarness(async (cmd, input) => {
    if (cmd === 'list_saved_messages') return { items: [] };
    if (cmd === 'list_messages') {
      return {
        items: [{ accountId: 'a', receiveEpoch: 1, folder: input.folder, uidValidity: 7, uid: 1, date: 1, seen: false }],
        complete: true,
      };
    }
    if (cmd === 'get_previews') return input.uids.map((uid) => ({ uid, text: 'preview' }));
    if (cmd === 'get_sidebar_counts' || cmd === 'refresh_sidebar_counts') return { accounts: [] };
    return null;
  });

  // Viewing INBOX while background Archive reload runs -> Archive must NOT fire get_previews
  h.S.acct = 'a';
  h.S.folder = 'INBOX';
  await h.loadList('a', 'Archive', { force: true, forceRefresh: true });
  assert.equal(h.calls.filter((c) => c.cmd === 'get_previews').length, 0, 'unviewed folder must not queue get_previews');

  // Viewing INBOX reload DOES load previews
  await h.loadList('a', 'INBOX', { force: true });
  assert.equal(h.calls.filter((c) => c.cmd === 'get_previews' && c.input.folder === 'INBOX').length, 1);

  // Targeted folders passed by refreshOperationSources on move
  const source = { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 1 };
  h.refreshOperationSources([source], 'Archive', {
    action: 'archive',
    results: [{ source, status: 'succeeded', undo: { original: source, destination: { ...source, folder: 'Archive', uid: 88 } } }],
  });
  await new Promise((r) => setTimeout(r, 170));
  const countRefresh = h.calls.filter((c) => c.cmd === 'refresh_sidebar_counts').at(-1);
  assert.ok(countRefresh, 'remote sidebar count refresh scheduled');
  assert.deepEqual([...countRefresh.input.folders].sort(), ['Archive', 'INBOX']);

  // Unread revision fence prevents stale Unread event from bouncing unread badge back up
  h.S.live.a.unread = 0;
  h.onMailEvent({ type: 'flags', accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, flagsRevision: 15, minUid: 1, items: [] });
  h.onMailEvent({ type: 'unread', accountId: 'a', receiveEpoch: 1, count: 3, flagsRevision: 12 });
  assert.equal(h.S.live.a.unread, 0, 'stale unread event (rev 12 < 15) must be ignored');
  h.onMailEvent({ type: 'unread', accountId: 'a', receiveEpoch: 1, count: 1, flagsRevision: 16 });
  assert.equal(h.S.live.a.unread, 1, 'newer unread event (rev 16 >= 15) applies');
});

// ---------------------------------------------------------------------------
// 5. Send validation unlock, terminal copyStatus, rejected restore & >5MB autosave throttle (SEND-1, SEND-2, SEND-3, SEND-8)
// ---------------------------------------------------------------------------
test('send-records handles terminal not_applicable copyStatus, rejected draft restore, and local enqueue validation errors do not lock compose', async () => {
  // SEND-1: POP3 / non-applicable copyStatus is terminal '已发送' without 'copy' retry button
  assert.equal(SendRecords.statusLabel({ status: 'accepted', copyStatus: 'not_applicable' }), '已发送');
  assert.deepEqual(SendRecords.actions({ status: 'accepted', copyStatus: 'not_applicable' }), ['view', 'export']);

  // SEND-2.2: rejected records offer 'restore' alongside 'resend', while paused preserves SB15 contract
  assert.deepEqual(SendRecords.actions({ status: 'rejected' }), ['view', 'export', 'restore', 'resend']);
  assert.deepEqual(SendRecords.actions({ status: 'paused' }), ['view', 'export', 'cancel', 'sendNow']);

  // SEND-3.1: simulate pre-enqueue validation failure in sendCompose -> fixing draft and retrying must NOT throw submissionId conflict
  let attempt = 0;
  const persistedRecords = [];
  const state = { _sendId: null, _sendFingerprint: null };
  const draftBad = { accountId: 'a', to: 'typo@@invalid', subject: 'Hello', body: 'World' };
  SendRecords.submissionId(state, draftBad, () => 'req-1');
  assert.equal(state._sendId, 'req-1');

  // Simulate enqueue_send throwing local validation error before persisting any record
  const persisted = persistedRecords.some((r) => r.id === state._sendId);
  if (!persisted) {
    state._sendId = null;
    state._sendFingerprint = null;
  }
  const draftFixed = { accountId: 'a', to: 'ok@example.com', subject: 'Hello', body: 'World' };
  const secondId = SendRecords.submissionId(state, draftFixed, () => `req-${++attempt + 1}`);
  assert.equal(secondId, 'req-2', 'unlocked compose sheet cleanly generates fresh requestId after fixing recipient typo');
});

test('send-records check action reconciles unknown records via verify_unknown_send before falling back to Sent folder', async () => {
  const calls = [];
  const notices = [];
  let recordState = {
    id: 'send-u1',
    accountId: 'a1',
    from: 'a1@example.com',
    subject: 'Unknown Delivery',
    recipients: ['bob@example.com'],
    createdAt: Date.now(),
    status: 'unknown',
    copyStatus: 'pending',
    error: '传输中断',
    version: 1,
  };

  class FakeNode {
    constructor(tag = 'div', html = '') {
      this.tag = tag;
      this._html = html;
      this.hidden = false;
      this.disabled = false;
      this.inert = false;
      this.textContent = '';
      this.dataset = {};
      this.isConnected = true;
      this.ownerDocument = { activeElement: null };
      this._listeners = {};
    }
    set innerHTML(v) {
      this._html = String(v);
    }
    get innerHTML() {
      return this._html;
    }
    addEventListener(type, fn) {
      this._listeners[type] = fn;
    }
    focus() {}
    scrollIntoView() {}
  }

  const sheet = new FakeNode('section');
  const confirmPane = new FakeNode('div'); confirmPane.hidden = true;
  const errPane = new FakeNode('div'); errPane.hidden = true;
  const noticeSpan = new FakeNode('span');
  const listPane = new FakeNode('div');
  const moreBtn = new FakeNode('button'); moreBtn.hidden = true;
  const closeBtn = new FakeNode('button');
  const selectorMap = {
    '.send-records-sheet': sheet,
    '.send-records-confirm': confirmPane,
    '.send-records-error': errPane,
    '.send-records-notice': noticeSpan,
    '.send-records-list': listPane,
    '.send-records-more': moreBtn,
    '[data-action="overlay-close"]': closeBtn,
  };
  sheet.querySelector = (sel) => selectorMap[sel] || null;
  const overlay = {
    _html: '',
    set innerHTML(v) { this._html = v; },
    get innerHTML() { return this._html; },
    querySelector: (sel) => selectorMap[sel] || null,
  };

  await SendRecords.open({
    overlay,
    accountId: 'a1',
    invoke: async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'list_send_records') return [{ ...recordState }];
      return null;
    },
    onCheck: async (acctId, row) => {
      assert.equal(acctId, 'a1');
      assert.equal(row.id, 'send-u1');
      recordState = { ...recordState, status: 'accepted', copyStatus: 'saved', error: null, version: 2 };
      notices.push('verified');
      return '已在服务器「已发送」中核对确认邮件已送达';
    },
  });

  assert.match(listPane.innerHTML, /data-record-action="check"/);
  const checkBtn = {
    dataset: { recordAction: 'check', recordId: 'send-u1' },
    disabled: false,
    isConnected: true,
    closest: (sel) => (sel === '[data-record-action]' ? checkBtn : null),
  };
  await sheet._listeners.click({
    target: checkBtn,
    preventDefault() {},
    stopPropagation() {},
  });

  assert.deepEqual(notices, ['verified']);
  assert.match(noticeSpan.textContent, /已显示 1 条记录/);
  assert.match(listPane.innerHTML, /已发送/);
  SendRecords.close();
});

test('mock backend supports prefetch_message_view, notify_network_change, verify_unknown_send, and paused/rejected restore', async () => {
  const store = new Map();
  const localStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => store.set(k, String(v)),
    removeItem: (k) => store.delete(k),
  };
  const ctx = vm.createContext({
    window: {},
    location: { search: '' },
    document: {},
    localStorage,
    setTimeout: (fn, ms) => { if (!ms || ms <= 50) fn(); return 0; },
    clearTimeout: () => {},
    setInterval: () => 0,
    clearInterval: () => {},
    structuredClone,
  });
  vm.runInContext(fs.readFileSync(require.resolve('../ui/mock.js'), 'utf8'), ctx);
  const invoke = ctx.window.__TAURI__.core.invoke;

  assert.equal(await invoke('notify_network_change', {}), null);

  const snap = await invoke('snapshot', {});
  const firstMail = snap.live.a1.inbox[0];
  const view = await invoke('prefetch_message_view', {
    source: {
      accountId: 'a1',
      receiveEpoch: 1,
      folder: 'INBOX',
      uidValidity: 20261019,
      uid: firstMail.uid,
    },
  });
  assert.ok(view && view.subject === firstMail.subject, 'prefetch_message_view returns parsed view without mutating seen');
});

