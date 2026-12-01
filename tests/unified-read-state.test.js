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

const tick = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

function createDomElement(selector = '') {
  return {
    id: selector.startsWith('#') ? selector.slice(1) : '',
    hidden: false,
    innerHTML: '',
    textContent: '',
    scrollTop: 0,
    clientHeight: 600,
    scrollHeight: 2400,
    dataset: {},
    style: {},
    isConnected: true,
    classList: {
      add() {},
      remove() {},
      toggle() {},
      contains() { return false; },
    },
    setAttribute() {},
    getAttribute() { return null; },
    focus() {},
    scrollIntoView() {},
    insertAdjacentHTML(_pos, html) { this.innerHTML += html; },
    querySelector(sub) {
      if (sub === '.rows') return this._rows || (this._rows = createDomElement('.rows'));
      return null;
    },
    querySelectorAll() { return []; },
    closest() { return null; },
  };
}

function createHarness(invokeHandler = async () => ({ items: [], complete: true })) {
  const calls = [];
  const menus = [];
  const notices = [];
  const elements = {
    '#sidebar': createDomElement('#sidebar'),
    '#list': createDomElement('#list'),
    '#reader': createDomElement('#reader'),
    '#overlay': createDomElement('#overlay'),
    '#toast': createDomElement('#toast'),
  };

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
      querySelector: (sel, root) => (root && root !== context.document ? root.querySelector?.(sel) || null : elements[sel] || null),
      querySelectorAll: () => [],
      addEventListener() {},
      createElement: (tag) => createDomElement(tag),
    },
    localStorage: {
      getItem: () => null,
      setItem() {},
      removeItem() {},
    },
    console,
    setTimeout,
    clearTimeout,
    structuredClone,
  });

  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  vm.runInContext(
    `${source.slice(0, source.indexOf('(async function boot()'))}
    renderReader = updateBadge = loadPreviews = syncNativeMenu = function () {};
    toast = (...args) => { globalThis.__notices.push(args); };
    showMenu = (_anchor, items) => { globalThis.__menus.push(items); };
    globalThis.__notices = [];
    globalThis.__menus = [];
    globalThis.api = {
      S,
      go: goNow,
      loadList,
      loadFolders,
      loadSavedPage,
      openMessage: openMessageNow,
      fetchMessage,
      setFlag,
      runMailOperation,
      onMailEvent,
      renderSidebar,
      renderList,
      rowHtml,
      showMoveMenu,
      currentList,
      currentListRaw,
      internMessage,
      applyEntityPatch,
      dropEntity,
      mergeConfirmedFlags,
      invalidateInboxGeneration,
      moveCurrent,
      adoptRepairedAccount,
      purgeAccountEntities,
      setAttachmentCenter(inst) { attachmentCenter = inst; },
    };`,
    context,
  );

  Object.defineProperty(menus, 'captured', { get: () => context.__menus });
  Object.defineProperty(notices, 'captured', { get: () => context.__notices });

  return {
    ...context.api,
    calls,
    elements,
    getMenus: () => context.__menus,
    getNotices: () => context.__notices,
  };
}

const GMAIL_FOLDERS = [
  { path: 'INBOX', name: '收件箱', role: 'inbox' },
  { path: '[Gmail]/Starred', name: '已加星标', role: 'starred' },
  { path: '[Gmail]/Important', name: '重要邮件', role: 'important' },
  { path: '[Gmail]/Sent Mail', name: '已发送邮件', role: 'sent' },
  { path: '[Gmail]/Drafts', name: '草稿', role: 'drafts' },
  { path: '[Gmail]/All Mail', name: '所有邮件', role: 'all' },
  { path: '[Gmail]/Spam', name: '垃圾邮件', role: 'junk' },
  { path: '[Gmail]/Trash', name: '已删除邮件', role: 'trash' },
  { path: 'Work', name: '工作项目', role: 'other' },
];

function makeMail(overrides = {}) {
  const uid = overrides.uid ?? 1;
  return {
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    uid,
    fromName: 'Cloudflare',
    fromAddr: 'noreply@cloudflare.com',
    to: 'jarvisli1305@gmail.com',
    recipients: ['jarvisli1305@gmail.com'],
    subject: `Mail #${uid}`,
    date: 1764580000000 + uid * 1000,
    seen: false,
    flagged: false,
    attachment: false,
    messageId: `<m-${uid}@cloudflare.com>`,
    ...overrides,
  };
}

test('Scenario 1: Bug #1 regression — reading emails in Inbox then switching Inbox -> All Mail -> Inbox never bounces back to unread (unversioned & versioned)', async (t) => {
  const GM_1 = '1817492038471928374';
  const GM_2 = '1817492038471928375';

  await t.test('1a: legacy/unversioned list_messages & list_saved_messages after initial Event::Inbox(flagsRevision: 0)', async () => {
    const serverState = new Map([
      [101, makeMail({ uid: 101, subject: 'Can we get your honest feedback?', seen: false, gmMsgid: GM_1, gmLabels: ['\\Inbox'] })],
      [102, makeMail({ uid: 102, subject: '[需要操作] 恢复 jarvisli.ipv64.net 的名称服务器', seen: false, gmMsgid: GM_2, gmLabels: ['\\Inbox'] })],
    ]);
    const allMailState = [
      makeMail({ folder: '[Gmail]/All Mail', uid: 901, subject: 'Can we get your honest feedback?', seen: false, gmMsgid: GM_1, gmLabels: ['\\Inbox'] }),
      makeMail({ folder: '[Gmail]/All Mail', uid: 902, subject: '[需要操作] 恢复 jarvisli.ipv64.net 的名称服务器', seen: false, gmMsgid: GM_2, gmLabels: ['\\Inbox'] }),
    ];

    const h = createHarness(async (cmd, args) => {
      if (cmd === 'list_folders' || cmd === 'list_saved_folders') return GMAIL_FOLDERS;
      if (cmd === 'get_message_ref') {
        const msg = serverState.get(args.source.uid);
        if (!args.localOnly && msg) {
          msg.seen = true;
          const sib = allMailState.find((x) => x.gmMsgid === msg.gmMsgid);
          if (sib) sib.seen = true;
        }
        return {
          source: args.source,
          localOnly: !!args.localOnly,
          readMarked: !args.localOnly,
          message: { subject: msg.subject, text: 'Body', attachments: [], uidValidity: 700 },
          // Deliberately omit flagsRevision to test legacy/unversioned fallback!
        };
      }
      if (cmd === 'list_saved_messages') {
        const items = args.folder === 'INBOX' ? [...serverState.values()].map((m) => ({ ...m })) : allMailState.map((m) => ({ ...m }));
        return { items, hasMore: false, nextCursor: null, headersComplete: true, coverage: [{ folder: args.folder, uidValidity: 700 }] };
      }
      if (cmd === 'list_messages') {
        const items = args.folder === 'INBOX' ? [...serverState.values()].map((m) => ({ ...m })) : allMailState.map((m) => ({ ...m }));
        return { items, complete: true, more: false, uidValidity: 700 };
      }
      return null;
    });

    h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvisli1305@gmail.com', name: 'Jarvis', receiveEpoch: 1, receiveProtocol: 'imap' }];
    h.S.acct = 'a1';
    h.S.folders.a1 = GMAIL_FOLDERS;
    h.S.live.a1 = { state: 'online', detail: '', unread: 474, receiveEpoch: 1 };

    // Boot push records flagsRevision: 0 with seen: false ("observed")
    h.onMailEvent({
      type: 'inbox',
      accountId: 'a1',
      receiveEpoch: 1,
      flagsRevision: 0,
      messages: [...serverState.values()].map((m) => ({ ...m })),
    });
    assert.equal(h.S.lists.get('a1|INBOX').every((m) => m.seen === false), true);

    // User reads both Cloudflare emails in INBOX
    await h.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 102 });
    await h.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 101 });
    assert.equal(h.S.lists.get('a1|INBOX').find((m) => m.uid === 101).seen, true);
    assert.equal(h.S.lists.get('a1|INBOX').find((m) => m.uid === 102).seen, true);
    assert.equal(h.S.live.a1.unread, 472);

    // Switch to All Mail, then switch back to Inbox
    h.go('[Gmail]/All Mail', 'a1');
    await tick(10);
    assert.equal(h.S.lists.get('a1|[Gmail]/All Mail').every((m) => m.seen === true), true);

    h.go('INBOX', 'a1');
    await tick(10);
    const inboxAfter = h.S.lists.get('a1|INBOX');
    assert.equal(inboxAfter.find((m) => m.uid === 101).seen, true, 'Cloudflare email #1 must NOT bounce back to unread');
    assert.equal(inboxAfter.find((m) => m.uid === 102).seen, true, 'Cloudflare email #2 must NOT bounce back to unread');
    const html101 = h.rowHtml({ latest: inboxAfter[0], items: [inboxAfter[0]], count: 1, unread: inboxAfter[0].seen ? 0 : 1, flagged: false, attachment: false, participants: ['Cloudflare'] }, false, false);
    assert.equal(html101.includes('unread-dot'), false, 'read row must not render blue unread dot');
  });

  await t.test('1b: versioned SnapshotPage & MessagePage fence out stale pre-read snapshots and accept post-read snapshots', async () => {
    let staleAllMailRead = true;
    const h = createHarness(async (cmd, args) => {
      if (cmd === 'get_message_ref') {
        return {
          source: args.source,
          localOnly: !!args.localOnly,
          readMarked: !args.localOnly,
          flagsRevision: 5,
          gmMsgid: GM_1,
          message: { subject: 'Cloudflare', text: 'Body', attachments: [], uidValidity: 700 },
        };
      }
      if (cmd === 'list_saved_messages') {
        // Simulate stale pre-mutation snapshot captured at revision 4 with seen: false
        return {
          items: [makeMail({ folder: args.folder, uid: args.folder === 'INBOX' ? 101 : 901, seen: false, gmMsgid: GM_1 })],
          flagsRevision: 4,
          hasMore: false,
          nextCursor: null,
          headersComplete: true,
          coverage: [{ folder: args.folder, uidValidity: 700, flagsRevision: 4 }],
        };
      }
      if (cmd === 'list_messages') {
        if (args.folder === 'INBOX') {
          // Even if an in-flight list_messages captured revision 4 (seen: false), revision 4 < 5 is fenced!
          return {
            items: [makeMail({ folder: 'INBOX', uid: 101, seen: false, gmMsgid: GM_1 })],
            complete: true,
            more: false,
            uidValidity: 700,
            flagsRevision: 4,
          };
        }
        const rev = staleAllMailRead ? 2 : 3;
        return {
          items: [makeMail({ folder: '[Gmail]/All Mail', uid: 901, seen: !staleAllMailRead, gmMsgid: GM_1 })],
          complete: true,
          more: false,
          uidValidity: 700,
          flagsRevision: rev,
        };
      }
      return null;
    });

    h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvisli1305@gmail.com', name: 'Jarvis', receiveEpoch: 1, receiveProtocol: 'imap' }];
    h.S.acct = 'a1';
    h.S.folders.a1 = GMAIL_FOLDERS;
    h.S.live.a1 = { state: 'online', detail: '', unread: 10, receiveEpoch: 1 };

    h.onMailEvent({
      type: 'inbox',
      accountId: 'a1',
      receiveEpoch: 1,
      flagsRevision: 4,
      messages: [makeMail({ uid: 101, seen: false, gmMsgid: GM_1 })],
    });
    await h.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 101 });
    assert.equal(h.S.lists.get('a1|INBOX')[0].seen, true);
    assert.equal(h.S.live.a1.unread, 9);
    assert.equal(h.S.live.a1.unreadRevision, 5);

    // Switch to All Mail and back to INBOX while server snapshot is still at revision 4
    h.go('[Gmail]/All Mail', 'a1');
    await tick(10);
    assert.equal(h.S.lists.get('a1|[Gmail]/All Mail')[0].seen, true, 'All Mail sibling inherits confirmed read state');

    staleAllMailRead = false;
    h.go('INBOX', 'a1');
    await tick(10);
    assert.equal(h.S.lists.get('a1|INBOX')[0].seen, true, 'revision 4 list_messages cannot overwrite revision 5 auto-read');
  });
});

test('Scenario 2: auto-read flagsRevision monotonic fence blocks stale Event::Flags & Event::Unread but accepts newer remote changes', async () => {
  const h = createHarness(async (cmd, args) => {
    if (cmd === 'get_message_ref') {
      return {
        source: args.source,
        localOnly: !!args.localOnly,
        readMarked: !args.localOnly,
        flagsRevision: 15,
        message: { subject: 'Read Fence', text: 'Hello', attachments: [], uidValidity: 700 },
      };
    }
    return null;
  });

  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.live.a1 = { state: 'online', detail: '', unread: 474, receiveEpoch: 1 };
  h.onMailEvent({
    type: 'inbox',
    accountId: 'a1',
    receiveEpoch: 1,
    flagsRevision: 12,
    messages: [makeMail({ uid: 55, seen: false })],
  });

  await h.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 55 });
  assert.equal(h.S.lists.get('a1|INBOX')[0].seen, true);
  assert.equal(h.S.live.a1.unread, 473);
  assert.equal(h.S.live.a1.unreadRevision, 15);

  // Stale Event::Flags & Event::Unread from revision 14 (before auto-read STORE)
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    flagsRevision: 14,
    minUid: 1,
    items: [{ uid: 55, seen: false, flagged: false }],
  });
  h.onMailEvent({
    type: 'unread',
    accountId: 'a1',
    receiveEpoch: 1,
    flagsRevision: 14,
    count: 474,
  });
  assert.equal(h.S.lists.get('a1|INBOX')[0].seen, true, 'stale Event::Flags(14) blocked by auto-read revision 15');
  assert.equal(h.S.live.a1.unread, 473, 'stale Event::Unread(14) blocked by unreadRevision 15');

  // Newer Event::Flags & Event::Unread at revision 16 (another client marked unread)
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 700,
    flagsRevision: 16,
    minUid: 1,
    items: [{ uid: 55, seen: false, flagged: true }],
  });
  h.onMailEvent({
    type: 'unread',
    accountId: 'a1',
    receiveEpoch: 1,
    flagsRevision: 16,
    count: 474,
  });
  assert.equal(h.S.lists.get('a1|INBOX')[0].seen, false, 'newer Event::Flags(16) updates seen to false');
  assert.equal(h.S.lists.get('a1|INBOX')[0].flagged, true);
  assert.equal(h.S.live.a1.unread, 474);
});

test('Scenario 3: canonical entity store & 64-bit string gmMsgid precision across INBOX, All Mail, Important, __unread, __starred, and __search', async () => {
  // Both 64-bit integers exceed Number.MAX_SAFE_INTEGER and collide if coerced with Number(...)!
  const GM_TARGET = '1817492038471928374';
  const GM_NEIGHBOR = '1817492038471928375';
  assert.equal(Number(GM_TARGET), Number(GM_NEIGHBOR), 'sanity check: IEEE-754 Number() would lose precision');

  const h = createHarness(async (cmd, args) => {
    if (cmd === 'execute_mail_operation') {
      return {
        operationId: args.request.operationId,
        items: args.request.items.map((source) => ({
          source,
          status: 'succeeded',
          flagsRevision: 20,
          affectedFolders: ['INBOX', '[Gmail]/All Mail', '[Gmail]/Important'],
          folderRevisions: { INBOX: 8, '[Gmail]/All Mail': 20, '[Gmail]/Important': 4 },
        })),
      };
    }
    if (cmd === 'list_saved_messages') return { items: [] };
    if (cmd === 'list_messages') return { items: [], complete: true };
    return null;
  });

  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = GMAIL_FOLDERS;
  h.S.live.a1 = { state: 'online', detail: '', unread: 5, receiveEpoch: 1 };

  // Test canonical reference sharing across INBOX, __unread, and __starred on newMail (no {...m} clone)
  h.S.lists.set('a1|__unread', []);
  h.S.lists.set('a1|__starred', []);
  h.onMailEvent({
    type: 'newMail',
    accountId: 'a1',
    receiveEpoch: 1,
    flagsRevision: 7,
    messages: [
      makeMail({ folder: 'INBOX', uid: 101, seen: false, flagged: false, gmMsgid: GM_TARGET, gmLabels: ['\\Inbox', '\\Important'] }),
      makeMail({ folder: 'INBOX', uid: 102, seen: false, flagged: false, gmMsgid: GM_NEIGHBOR, gmLabels: ['\\Inbox'] }),
    ],
  });
  const inboxTarget = h.S.lists.get('a1|INBOX').find((m) => m.uid === 101);
  const unreadTarget = h.S.lists.get('a1|__unread').find((m) => m.uid === 101);
  assert.equal(inboxTarget, unreadTarget, 'INBOX and __unread hold the exact same canonical Summary reference');

  const allMailTarget = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 901, seen: false, flagged: false, gmMsgid: GM_TARGET, gmLabels: ['\\Inbox', '\\Important'] }), 19);
  const allMailNeighbor = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 902, seen: false, flagged: false, gmMsgid: GM_NEIGHBOR, gmLabels: ['\\Inbox'] }), 19);
  const archivedOnly = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 903, seen: false, flagged: false, gmMsgid: '1817492038471929999', gmLabels: [] }), 19);
  const importantTarget = h.internMessage(makeMail({ folder: '[Gmail]/Important', uid: 301, seen: false, flagged: false, gmMsgid: GM_TARGET, gmLabels: ['\\Inbox', '\\Important'] }), 3);

  h.S.lists.set('a1|[Gmail]/All Mail', [allMailTarget, allMailNeighbor, archivedOnly]);
  h.S.lists.set('a1|[Gmail]/Important', [importantTarget]);
  h.S.results.set('__search', { query: 'Cloudflare', requestKey: 'k', items: [inboxTarget, allMailTarget] });

  // Mark seen: true on the [Gmail]/All Mail copy — must propagate to INBOX & Important,
  // leave GM_NEIGHBOR untouched, prune __unread, and decrement live.unread ONCE!
  h.S.folder = '[Gmail]/All Mail';
  await h.setFlag(allMailTarget, 'seen', true);

  assert.equal(allMailTarget.seen, true);
  assert.equal(inboxTarget.seen, true, 'INBOX sibling updated atomically');
  assert.equal(importantTarget.seen, true, 'Important sibling updated atomically');
  assert.equal(allMailNeighbor.seen, false, '64-bit string neighbor gmMsgid (+1) must NOT collide');
  assert.equal(h.S.lists.get('a1|INBOX').find((m) => m.uid === 102).seen, false);
  assert.equal(h.S.lists.get('a1|__unread').some((m) => m.gmMsgid === GM_TARGET), false, 'pruned from __unread');
  assert.equal(h.S.live.a1.unread, 4, 'INBOX unread count decremented exactly ONCE across 3 folder copies');
  assert.equal(h.S.live.a1.unreadRevision, 8, 'INBOX unreadRevision updated from folderRevisions.INBOX');

  // Reading an archived-only message in All Mail (not in INBOX, no \Inbox label) must NOT decrement live.unread!
  await h.setFlag(archivedOnly, 'seen', true);
  assert.equal(archivedOnly.seen, true);
  assert.equal(h.S.live.a1.unread, 4, 'archived All Mail message does not change INBOX unread count');

  // Star from Important -> updates All Mail, INBOX, gmLabels (\Starred), and inserts into __starred without duplicates
  h.S.folder = '[Gmail]/Important';
  await h.setFlag(importantTarget, 'flagged', true);
  assert.equal(inboxTarget.flagged, true);
  assert.equal(allMailTarget.flagged, true);
  assert.equal(allMailTarget.gmLabels.includes('\\Starred'), true);
  assert.equal(h.S.lists.get('a1|__starred').length, 1, 'inserted once into __starred');
  assert.equal(h.S.lists.get('a1|__starred')[0].folder, '[Gmail]/All Mail', 'prefers All Mail source for Gmail __starred');
});

test('Scenario 4: Gmail archive drops only INBOX copy while trash drops all gmMsgid siblings & prunes attachmentCenter (with viewFolder sent)', async () => {
  const GM_ARCH = '1817492038471928111';
  const GM_TRASH = '1817492038471928222';
  const requests = [];

  const h = createHarness(async (cmd, args) => {
    if (cmd === 'execute_mail_operation') {
      requests.push(args.request);
      return {
        operationId: args.request.operationId,
        items: args.request.items.map((source) => ({ source, status: 'succeeded' })),
      };
    }
    if (cmd === 'list_saved_messages') return { items: [] };
    if (cmd === 'list_messages') return { items: [], complete: true };
    return null;
  });

  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = GMAIL_FOLDERS;
  h.S.live.a1 = { state: 'online', detail: '', unread: 2, receiveEpoch: 1 };

  const archInbox = h.internMessage(makeMail({ folder: 'INBOX', uid: 11, seen: false, flagged: true, gmMsgid: GM_ARCH, gmLabels: ['\\Inbox', '\\Starred'] }), 1);
  const archAll = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 811, seen: false, flagged: true, gmMsgid: GM_ARCH, gmLabels: ['\\Inbox', '\\Starred'] }), 1);

  const trashInbox = h.internMessage(makeMail({ folder: 'INBOX', uid: 12, seen: false, attachment: true, gmMsgid: GM_TRASH, gmLabels: ['\\Inbox', '\\Important'] }), 1);
  const trashAll = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 812, seen: false, attachment: true, gmMsgid: GM_TRASH, gmLabels: ['\\Inbox', '\\Important'] }), 1);
  const trashImp = h.internMessage(makeMail({ folder: '[Gmail]/Important', uid: 312, seen: false, attachment: true, gmMsgid: GM_TRASH, gmLabels: ['\\Inbox', '\\Important'] }), 1);

  h.S.lists.set('a1|INBOX', [archInbox, trashInbox]);
  h.S.lists.set('a1|[Gmail]/All Mail', [archAll, trashAll]);
  h.S.lists.set('a1|[Gmail]/Important', [trashImp]);
  h.S.lists.set('a1|__unread', [archInbox, trashInbox]);
  h.S.lists.set('a1|__starred', [archAll]);
  h.S.results.set('__search', { query: 'Cloudflare', requestKey: 'q', items: [archAll, trashAll] });

  const droppedAttachments = [];
  h.setAttachmentCenter({
    dropSource(pred) {
      for (const candidate of [archAll, trashInbox, trashAll]) {
        if (pred(selectionModule.source(candidate))) droppedAttachments.push(candidate.uid);
      }
    },
    scheduleRefresh() {},
  });

  // 1) Archive from INBOX: removes INBOX & __unread copy, strips \Inbox label, keeps All Mail & __starred!
  h.S.folder = 'INBOX';
  await h.runMailOperation('archive', [archInbox]);
  assert.equal(requests[0].viewFolder, 'INBOX', 'viewFolder included in execute_mail_operation request');
  assert.equal(h.S.lists.get('a1|INBOX').some((m) => m.gmMsgid === GM_ARCH), false, 'removed from INBOX');
  assert.equal((h.S.lists.get('a1|__unread') || []).some((m) => m.gmMsgid === GM_ARCH), false, 'removed from __unread');
  assert.equal(h.S.lists.get('a1|[Gmail]/All Mail').some((m) => m.gmMsgid === GM_ARCH), true, 'retained in [Gmail]/All Mail');
  assert.equal(h.S.lists.get('a1|__starred').some((m) => m.gmMsgid === GM_ARCH), true, 'retained in __starred');
  assert.equal(archAll.gmLabels.includes('\\Inbox'), false, '\\Inbox stripped from remaining All Mail copy');
  assert.equal(h.S.live.a1.unread, 1, 'archiving unread INBOX mail decrements INBOX unread count');

  // 2) Trash from [Gmail]/All Mail: drops ALL gmMsgid siblings across every folder, virtual view, search, and attachment center!
  h.S.folder = '[Gmail]/All Mail';
  await h.runMailOperation('trash', [trashAll]);
  assert.equal(requests[1].viewFolder, '[Gmail]/All Mail');
  assert.equal(h.S.lists.get('a1|INBOX').some((m) => m.gmMsgid === GM_TRASH), false, 'trashed sibling dropped from INBOX');
  assert.equal(h.S.lists.get('a1|[Gmail]/All Mail').some((m) => m.gmMsgid === GM_TRASH), false, 'trashed mail dropped from All Mail');
  assert.equal(h.S.lists.get('a1|[Gmail]/Important').some((m) => m.gmMsgid === GM_TRASH), false, 'trashed sibling dropped from Important');
  assert.equal((h.S.lists.get('a1|__unread') || []).some((m) => m.gmMsgid === GM_TRASH), false, 'trashed sibling dropped from __unread');
  assert.equal(h.S.results.get('__search').items.some((m) => m.gmMsgid === GM_TRASH), false, 'trashed sibling dropped from __search');
  assert.deepEqual(droppedAttachments.sort((a, b) => a - b), [12, 812], 'attachmentCenter rows pruned for all dropped siblings');
  assert.equal(h.S.live.a1.unread, 0);
});

test('Scenario 5: non-Gmail standard IMAP isolates folders even when RFC Message-ID is identical', async () => {
  const h = createHarness(async (cmd, args) => {
    if (cmd === 'execute_mail_operation') {
      return {
        operationId: args.request.operationId,
        items: args.request.items.map((source) => ({ source, status: 'succeeded', flagsRevision: 3 })),
      };
    }
    if (cmd === 'list_saved_messages') return { items: [] };
    if (cmd === 'list_messages') return { items: [], complete: true };
    return null;
  });

  h.S.accounts = [{ id: 'std', kind: 'exmail', email: 'user@company.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'std';
  h.S.folders.std = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Archive', name: '归档', role: 'archive' },
    { path: 'Trash', name: '已删除', role: 'trash' },
  ];
  h.S.live.std = { state: 'online', detail: '', unread: 1, receiveEpoch: 1 };

  const inboxCopy = h.internMessage(makeMail({ accountId: 'std', folder: 'INBOX', uid: 10, seen: false, flagged: false, messageId: '<shared@company.com>', gmMsgid: undefined }), 1);
  const archiveCopy = h.internMessage(makeMail({ accountId: 'std', folder: 'Archive', uid: 88, seen: false, flagged: false, messageId: '<shared@company.com>', gmMsgid: undefined }), 1);
  h.S.lists.set('std|INBOX', [inboxCopy]);
  h.S.lists.set('std|Archive', [archiveCopy]);

  await h.setFlag(inboxCopy, 'seen', true);
  await h.setFlag(inboxCopy, 'flagged', true);
  assert.equal(inboxCopy.seen, true);
  assert.equal(inboxCopy.flagged, true);
  assert.equal(archiveCopy.seen, false, 'standard IMAP must NEVER propagate seen across RFC Message-ID');
  assert.equal(archiveCopy.flagged, false, 'standard IMAP must NEVER propagate flagged across RFC Message-ID');

  await h.runMailOperation('trash', [inboxCopy]);
  assert.equal(h.S.lists.get('std|INBOX').length, 0);
  assert.equal(h.S.lists.get('std|Archive').length, 1, 'trashing INBOX copy on standard IMAP keeps Archive copy intact');
});

test('Scenario 6: Event::Flags honors target folder, never prunes unlisted UIDs when partial: true, and gates unreadRevision to INBOX', async () => {
  const GM_SYNC = '1817492038471928555';
  const h = createHarness();
  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = GMAIL_FOLDERS;
  h.S.live.a1 = { state: 'online', detail: '', unread: 10, unreadRevision: 5, receiveEpoch: 1 };

  const inboxMsg = h.internMessage(makeMail({ folder: 'INBOX', uid: 50, seen: false, flagged: false, gmMsgid: GM_SYNC }), 5);
  const all1 = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 501, seen: false, flagged: false, gmMsgid: '1817492038471928551' }), 10);
  const all2 = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 502, seen: false, flagged: false, gmMsgid: GM_SYNC }), 10);
  const all3 = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 503, seen: false, flagged: false, gmMsgid: '1817492038471928553' }), 10);

  h.S.lists.set('a1|INBOX', [inboxMsg]);
  h.S.lists.set('a1|[Gmail]/All Mail', [all3, all2, all1]);

  // Partial flags event on [Gmail]/All Mail with high per-folder flagsRevision (999) and minUid: 1
  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: '[Gmail]/All Mail',
    uidValidity: 700,
    flagsRevision: 999,
    minUid: 1,
    partial: true,
    items: [{ uid: 502, seen: true, flagged: true, gmMsgid: GM_SYNC, gmLabels: ['\\Inbox', '\\Starred'] }],
  });

  // Unlisted UIDs >= minUid (501 and 503) MUST remain in [Gmail]/All Mail!
  assert.deepEqual([...h.S.lists.get('a1|[Gmail]/All Mail')].map((m) => m.uid), [503, 502, 501], 'partial Event::Flags must NEVER prune unlisted UIDs');
  assert.equal(all2.seen, true);
  assert.equal(all2.flagged, true);
  assert.equal(inboxMsg.seen, true, 'partial Event::Flags on All Mail propagates to INBOX sibling via gmMsgid');
  assert.equal(inboxMsg.flagged, true);

  // CRITICAL: All Mail's flagsRevision (999) must NOT overwrite INBOX's live.unreadRevision (5)!
  assert.equal(h.S.live.a1.unreadRevision, 5, 'non-INBOX Event::Flags must not pollute live.unreadRevision');
  h.onMailEvent({ type: 'unread', accountId: 'a1', receiveEpoch: 1, flagsRevision: 6, count: 9 });
  assert.equal(h.S.live.a1.unread, 9, 'subsequent INBOX Event::Unread(6) is still accepted');
});

test('Scenario 7: Gmail sidebar deduplicates 已加星标, renders 重要邮件 with icon, and routes __starred to [Gmail]/All Mail', () => {
  // 1) views.sources contract
  assert.deepEqual(
    viewsModule.sources('__starred', GMAIL_FOLDERS),
    [{ folder: '[Gmail]/All Mail', flaggedOnly: true }],
    'Gmail __starred queries [Gmail]/All Mail so archived starred mail is included',
  );
  const standardFolders = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Archive', name: '归档', role: 'archive' },
  ];
  assert.deepEqual(
    viewsModule.sources('__starred', standardFolders),
    [{ folder: 'INBOX', flaggedOnly: true }],
    'non-Gmail IMAP preserves INBOX fallback',
  );

  // 2) Sidebar DOM assertions
  const h = createHarness();
  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvisli1305@gmail.com', name: 'Jarvis', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folder = 'INBOX';
  h.S.folders.a1 = GMAIL_FOLDERS;
  h.S.live.a1 = { state: 'online', detail: '', unread: 474, receiveEpoch: 1 };

  h.renderSidebar();
  const html = h.elements['#sidebar'].innerHTML;

  const starredMatches = html.match(/已加星标/g) || [];
  assert.equal(starredMatches.length, 1, '已加星标 must appear strictly ONCE in Gmail sidebar');
  assert.match(html, /data-go="__starred"/);
  assert.doesNotMatch(html, /data-go="\[Gmail\]\/Starred"/, 'raw [Gmail]/Starred folder must not render under 文件夹');

  const importantMatches = html.match(/data-go="\[Gmail\]\/Important"/g) || [];
  assert.equal(importantMatches.length, 1, '重要邮件 rendered once under 文件夹');
  assert.match(html, /重要邮件/);
  assert.match(html, /工作项目/);

  // Move menu also omits [Gmail]/Starred
  const m = h.internMessage(makeMail({ uid: 1 }), 1);
  h.S.lists.set('a1|INBOX', [m]);
  h.showMoveMenu(null, { accountId: 'a1', folder: 'INBOX', uid: 1 });
  const moveLabels = h.getMenus()[0].filter((x) => typeof x === 'object').map((x) => x.label);
  assert.equal(moveLabels.includes('已加星标'), false, 'move menu excludes role=starred');
  assert.equal(moveLabels.includes('重要邮件'), true);
});

test('Scenario 8: live Event::ListIndex merges today\'s new emails into open All Mail preserving selection & scroll, search deduplicates gmMsgid, and account reset purges store', async () => {
  let freshnessDone = false;
  const old1 = makeMail({ folder: '[Gmail]/All Mail', uid: 500, date: 1764500000000, subject: 'Yesterday #1', seen: true, gmMsgid: '1817492038471928001' });
  const old2 = makeMail({ folder: '[Gmail]/All Mail', uid: 499, date: 1764490000000, subject: 'Yesterday #2', seen: true, gmMsgid: '1817492038471928000' });
  const today1 = makeMail({ folder: '[Gmail]/All Mail', uid: 502, date: 1764581880000, subject: 'Can we get your honest feedback?', seen: true, gmMsgid: '1817492038471928374' });
  const today2 = makeMail({ folder: '[Gmail]/All Mail', uid: 501, date: 1764581400000, subject: '[需要操作] 恢复 jarvisli.ipv64.net 的名称服务器', seen: true, gmMsgid: '1817492038471928375' });

  const h = createHarness(async (cmd, args) => {
    if (cmd === 'list_saved_messages') {
      return {
        items: [old1, old2],
        hasMore: true,
        nextCursor: '499',
        headersComplete: false,
        coverage: [{ folder: args.folder, uidValidity: 700, flagsRevision: 1 }],
      };
    }
    if (cmd === 'list_messages') {
      const items = freshnessDone ? [today1, today2, old1, old2] : [old1, old2];
      return { items, complete: false, more: true, uidValidity: 700, flagsRevision: freshnessDone ? 2 : 1 };
    }
    return null;
  });

  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvisli1305@gmail.com', name: 'Jarvis', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = GMAIL_FOLDERS;
  h.S.live.a1 = { state: 'online', detail: '', unread: 0, receiveEpoch: 1 };

  h.go('[Gmail]/All Mail', 'a1');
  await tick(10);
  assert.deepEqual([...h.currentList()].map((m) => m.uid), [500, 499]);

  // Select uid 500 and set scroll position before background freshness finishes
  h.S.sel = { accountId: 'a1', receiveEpoch: 1, folder: '[Gmail]/All Mail', uidValidity: 700, uid: 500 };
  h.renderList();
  const rowsEl = h.elements['#list'].querySelector('.rows');
  rowsEl.scrollTop = 66;

  // Freshness sync finishes -> emits Event::ListIndex on [Gmail]/All Mail
  freshnessDone = true;
  h.onMailEvent({ type: 'listIndex', accountId: 'a1', receiveEpoch: 1, folder: '[Gmail]/All Mail' });
  await tick(10);

  // ReaderMotion holds non-receive updates only if gesture active; here gesture is false so list updates cleanly!
  assert.deepEqual([...h.currentList()].map((m) => m.uid), [502, 501, 500, 499], 'today\'s emails merged at top of All Mail');
  assert.equal(h.S.sel.uid, 500, 'selected message preserved across ListIndex reload');
  assert.equal(h.getNotices().length, 0, 'no error toast flashed');

  // Cross-folder search deduplication: same gmMsgid across INBOX & All Mail renders once, preferring INBOX
  const inboxDup = h.internMessage(makeMail({ folder: 'INBOX', uid: 102, date: today1.date, subject: today1.subject, seen: true, gmMsgid: today1.gmMsgid }), 2);
  const allDup = h.internMessage(today1, 2);
  h.S.searching = true;
  h.S.query = 'honest feedback';
  h.S.results.set('__search', { query: 'honest feedback', requestKey: 'r1', items: [allDup, inboxDup] });
  const searchVisible = h.currentListRaw();
  assert.equal(searchVisible.length, 1, 'duplicate gmMsgid across INBOX and All Mail deduplicated in search');
  assert.equal(searchVisible[0].folder, 'INBOX', 'INBOX copy preferred as primary representative');

  // Account repair epoch bump cleans S.messages and S.byLogicalId
  assert.ok(h.S.messages.size > 0);
  assert.ok(h.S.byLogicalId.size > 0);
  h.adoptRepairedAccount({ ...h.S.accounts[0], receiveEpoch: 2 });
  assert.equal(h.S.messages.size, 0, 'S.messages purged on receiveEpoch bump');
  assert.equal(h.S.byLogicalId.size, 0, 'S.byLogicalId purged on receiveEpoch bump');
  assert.equal(h.S.logicalFlags.size, 0, 'S.logicalFlags purged on receiveEpoch bump');
});

test('Scenario 9: cross-folder Gmail S.logicalFlags revision fences protect against pre-mutation sibling snapshots and delayed unloaded-folder pushes', async (t) => {
  const GM_FENCE = '1817492038471928777';

  await t.test('9a: pre-mutation observed sibling revision (19) cannot clobber auto-read when get_message_ref only returns INBOX flagsRevision', async () => {
    const h = createHarness(async (cmd, args) => {
      if (cmd === 'get_message_ref') {
        return {
          source: args.source,
          localOnly: !!args.localOnly,
          readMarked: !args.localOnly,
          flagsRevision: 5,
          gmMsgid: GM_FENCE,
          message: { subject: 'Sibling Fence', text: 'Body', attachments: [], uidValidity: 700 },
        };
      }
      return null;
    });
    h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
    h.S.acct = 'a1';
    h.S.folders.a1 = GMAIL_FOLDERS;
    h.S.live.a1 = { state: 'online', detail: '', unread: 3, receiveEpoch: 1 };

    const inboxRow = h.internMessage(makeMail({ folder: 'INBOX', uid: 101, seen: false, gmMsgid: GM_FENCE, gmLabels: ['\\Inbox'] }), 4);
    const allMailRow = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 901, seen: false, gmMsgid: GM_FENCE, gmLabels: ['\\Inbox'] }), 19);
    h.S.lists.set('a1|INBOX', [inboxRow]);
    h.S.lists.set('a1|[Gmail]/All Mail', [allMailRow]);

    // Auto-read on INBOX (returns flagsRevision: 5 for INBOX, no folderRevisions for All Mail)
    await h.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 101 });
    assert.equal(inboxRow.seen, true);
    assert.equal(allMailRow.seen, true);

    // Delayed pre-mutation All Mail Event::Flags at revision 19 (seen: false) MUST be fenced!
    h.onMailEvent({
      type: 'flags',
      accountId: 'a1',
      receiveEpoch: 1,
      folder: '[Gmail]/All Mail',
      uidValidity: 700,
      flagsRevision: 19,
      minUid: 1,
      partial: true,
      items: [{ uid: 901, seen: false, flagged: false, gmMsgid: GM_FENCE }],
    });
    assert.equal(allMailRow.seen, true, 'pre-mutation All Mail revision 19 must NOT clobber sibling');
    assert.equal(inboxRow.seen, true, 'pre-mutation All Mail revision 19 must NOT clobber INBOX');

    // Post-mutation All Mail Event::Flags at revision 20 (another client marked unread) applies!
    h.onMailEvent({
      type: 'flags',
      accountId: 'a1',
      receiveEpoch: 1,
      folder: '[Gmail]/All Mail',
      uidValidity: 700,
      flagsRevision: 20,
      minUid: 1,
      partial: true,
      items: [{ uid: 901, seen: false, flagged: false, gmMsgid: GM_FENCE }],
    });
    assert.equal(allMailRow.seen, false, 'post-mutation revision 20 applies');
    assert.equal(inboxRow.seen, false, 'post-mutation revision 20 propagates to INBOX');
  });

  await t.test('9b: unloaded All Mail with integer flagsRevision inherits prior INBOX mutation, then accepts newer revision', async () => {
    let allMailRev = 2;
    let allMailSeen = false;
    const h = createHarness(async (cmd, args) => {
      if (cmd === 'get_message_ref') {
        return {
          source: args.source,
          localOnly: !!args.localOnly,
          readMarked: !args.localOnly,
          flagsRevision: 5,
          gmMsgid: GM_FENCE,
          message: { subject: 'Unloaded All Mail', text: 'Body', attachments: [], uidValidity: 700 },
        };
      }
      if (cmd === 'list_saved_messages') return { items: [] };
      if (cmd === 'list_messages' && args.folder === '[Gmail]/All Mail') {
        return {
          items: [makeMail({ folder: '[Gmail]/All Mail', uid: 901, seen: allMailSeen, gmMsgid: GM_FENCE, gmLabels: ['\\Inbox'] })],
          complete: true,
          more: false,
          uidValidity: 700,
          flagsRevision: allMailRev,
        };
      }
      return { items: [], complete: true };
    });
    h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
    h.S.acct = 'a1';
    h.S.folders.a1 = GMAIL_FOLDERS;
    h.S.live.a1 = { state: 'online', detail: '', unread: 1, receiveEpoch: 1 };

    const inboxRow = h.internMessage(makeMail({ folder: 'INBOX', uid: 101, seen: false, gmMsgid: GM_FENCE, gmLabels: ['\\Inbox'] }), 4);
    h.S.lists.set('a1|INBOX', [inboxRow]);
    await h.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 101 });

    // First load of [Gmail]/All Mail returns pre-flush seen: false at flagsRevision: 2
    await h.loadList('a1', '[Gmail]/All Mail', { force: true });
    assert.equal(h.S.lists.get('a1|[Gmail]/All Mail')[0].seen, true, 'All Mail inherits INBOX read mutation despite integer flagsRevision: 2');

    // Subsequent server change on [Gmail]/All Mail at flagsRevision: 3 (seen: false) applies
    allMailRev = 3;
    allMailSeen = false;
    await h.loadList('a1', '[Gmail]/All Mail', { force: true });
    assert.equal(h.S.lists.get('a1|[Gmail]/All Mail')[0].seen, false, 'calibrated flagsRevision: 3 (>= 3) applies');
  });

  await t.test('9c: delayed partial Event::Flags from unloaded All Mail cannot undo explicit unread mutation on INBOX', async () => {
    const h = createHarness(async (cmd, args) => {
      if (cmd === 'execute_mail_operation') {
        return {
          operationId: args.request.operationId,
          items: args.request.items.map((source) => ({ source, status: 'succeeded', flagsRevision: 10 })),
        };
      }
      if (cmd === 'list_saved_messages') return { items: [] };
      if (cmd === 'list_messages') return { items: [], complete: true };
      return null;
    });
    h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
    h.S.acct = 'a1';
    h.S.folders.a1 = GMAIL_FOLDERS;
    h.S.live.a1 = { state: 'online', detail: '', unread: 0, receiveEpoch: 1 };

    const inboxRow = h.internMessage(makeMail({ folder: 'INBOX', uid: 101, seen: true, gmMsgid: GM_FENCE, gmLabels: ['\\Inbox'] }), 9);
    h.S.lists.set('a1|INBOX', [inboxRow]);

    // Explicitly mark unread on INBOX (All Mail is NOT loaded in S.lists)
    await h.setFlag(inboxRow, 'seen', false);
    assert.equal(inboxRow.seen, false);
    assert.equal(h.S.live.a1.unread, 1);

    // Delayed partial Event::Flags from [Gmail]/All Mail with stale seen: true at uncalibrated rev 20
    h.onMailEvent({
      type: 'flags',
      accountId: 'a1',
      receiveEpoch: 1,
      folder: '[Gmail]/All Mail',
      uidValidity: 700,
      flagsRevision: 20,
      minUid: 1,
      partial: true,
      items: [{ uid: 901, seen: true, flagged: false, gmMsgid: GM_FENCE }],
    });
    assert.equal(inboxRow.seen, false, 'uncalibrated delayed All Mail push must NOT overwrite explicit INBOX unread');

    // Newer push on [Gmail]/All Mail at rev 21 (>= calibrated 21) applies cleanly
    h.onMailEvent({
      type: 'flags',
      accountId: 'a1',
      receiveEpoch: 1,
      folder: '[Gmail]/All Mail',
      uidValidity: 700,
      flagsRevision: 21,
      minUid: 1,
      partial: true,
      items: [{ uid: 901, seen: true, flagged: false, gmMsgid: GM_FENCE }],
    });
    assert.equal(inboxRow.seen, true, 'subsequent calibrated push (rev 21) applies');
  });
});

test('Scenario 10: Tauri event-before-invoke-reply race keeps S.live[acct].unread exact without missed or double deltas', async () => {
  const GM_RACE1 = '1817492038471928801';
  const GM_RACE2 = '1817492038471928802';
  const GM_RACE3 = '1817492038471928803';
  let harnessRef = null;

  const h = createHarness(async (cmd, args) => {
    if (cmd === 'execute_mail_operation') {
      // Simulate backend emitting Event::Flags BEFORE invoke("execute_mail_operation") resolves!
      harnessRef.onMailEvent({
        type: 'flags',
        accountId: 'a1',
        receiveEpoch: 1,
        folder: 'INBOX',
        uidValidity: 700,
        flagsRevision: 8,
        minUid: 1,
        partial: true,
        items: [{ uid: args.request.items[0].uid, seen: args.request.value, flagged: false, gmMsgid: args.request.items[0].uid === 101 ? GM_RACE1 : GM_RACE3 }],
      });
      return {
        operationId: args.request.operationId,
        items: args.request.items.map((source) => ({
          source,
          status: 'succeeded',
          flagsRevision: 8,
          folderRevisions: { INBOX: 8, '[Gmail]/All Mail': 12 },
        })),
      };
    }
    if (cmd === 'get_message_ref' && !args.localOnly) {
      // Simulate backend emitting Event::Flags AND Event::Unread(15, count=9) BEFORE get_message_ref resolves!
      harnessRef.onMailEvent({
        type: 'flags',
        accountId: 'a1',
        receiveEpoch: 1,
        folder: 'INBOX',
        uidValidity: 700,
        flagsRevision: 15,
        minUid: 1,
        partial: true,
        items: [{ uid: 102, seen: true, flagged: false, gmMsgid: GM_RACE2 }],
      });
      harnessRef.onMailEvent({
        type: 'unread',
        accountId: 'a1',
        receiveEpoch: 1,
        flagsRevision: 15,
        count: 8,
      });
      return {
        source: args.source,
        localOnly: false,
        readMarked: true,
        flagsRevision: 15,
        gmMsgid: GM_RACE2,
        message: { subject: 'Race #2', text: 'Body', attachments: [], uidValidity: 700 },
      };
    }
    if (cmd === 'list_saved_messages') return { items: [] };
    if (cmd === 'list_messages') return { items: [], complete: true };
    return null;
  });
  harnessRef = h;

  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = GMAIL_FOLDERS;
  h.S.live.a1 = { state: 'online', detail: '', unread: 10, receiveEpoch: 1 };

  const m1 = h.internMessage(makeMail({ folder: 'INBOX', uid: 101, seen: false, gmMsgid: GM_RACE1, gmLabels: ['\\Inbox'] }), 7);
  const m2 = h.internMessage(makeMail({ folder: 'INBOX', uid: 102, seen: false, gmMsgid: GM_RACE2, gmLabels: ['\\Inbox'] }), 7);
  const m3Inbox = h.internMessage(makeMail({ folder: 'INBOX', uid: 103, seen: true, gmMsgid: GM_RACE3, gmLabels: ['\\Inbox', 'Work'] }), 7);
  const m3StaleWork = { ...makeMail({ folder: 'Work', uid: 403, seen: false, gmMsgid: GM_RACE3, gmLabels: ['\\Inbox', 'Work'] }) };
  h.S.lists.set('a1|INBOX', [m1, m2, m3Inbox]);
  h.S.lists.set('a1|Work', [m3StaleWork]);

  // 10a: Event::Flags mutates m1.seen = true BEFORE execute_mail_operation resolves -> live.unread still decrements 10 -> 9!
  await h.setFlag(m1, 'seen', true);
  assert.equal(m1.seen, true);
  assert.equal(h.S.live.a1.unread, 9, 'live.unread decrements even when Event::Flags arrived before invoke reply');

  // 10b: Event::Unread(15, count=8) arrives BEFORE get_message_ref(flagsRevision=15) resolves -> NO double-decrement to 7!
  await h.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 102 });
  assert.equal(m2.seen, true);
  assert.equal(h.S.live.a1.unread, 8, 'live.unread is NOT double-decremented when Event::Unread already applied rev 15');

  // 10c: m3Inbox is ALREADY seen: true while stale Work sibling had seen: false -> marking seen: true must NOT decrement live.unread!
  await h.setFlag(m3Inbox, 'seen', true);
  assert.equal(h.S.live.a1.unread, 8, 'INBOX entity .seen takes precedence over stale sibling when computing unread delta');
});

test('Scenario 11: Gmail Phase 2 projected All Mail rows in Work / Important handle move, archive, trash-move, showMoveMenu, and refreshOperationSources', async () => {
  const GM_PROJ1 = '1817492038471928901';
  const GM_PROJ2 = '1817492038471928902';
  const GM_PROJ3 = '1817492038471928903';
  const foldersWithProjects = [...GMAIL_FOLDERS, { path: 'Projects', name: '重点归档', role: 'other' }];

  let allMailBackendRows = [];
  const h = createHarness(async (cmd, args) => {
    if (cmd === 'execute_mail_operation') {
      return {
        operationId: args.request.operationId,
        items: args.request.items.map((source) => ({ source, status: 'succeeded' })),
      };
    }
    if (cmd === 'list_saved_messages') return { items: [] };
    if (cmd === 'list_messages') {
      return { items: args.folder === '[Gmail]/All Mail' ? allMailBackendRows : [], complete: true };
    }
    return null;
  });

  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';
  h.S.folders.a1 = foldersWithProjects;
  h.S.live.a1 = { state: 'online', detail: '', unread: 2, receiveEpoch: 1 };

  // Projected rows from [Gmail]/All Mail shown inside Work & [Gmail]/Important
  const projWork = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 951, seen: true, flagged: true, gmMsgid: GM_PROJ1, gmLabels: ['Work', '\\Starred'] }), 1);
  const projImp = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 952, seen: false, flagged: false, gmMsgid: GM_PROJ2, gmLabels: ['\\Inbox', '\\Important'] }), 1);
  const realInbox2 = h.internMessage(makeMail({ folder: 'INBOX', uid: 152, seen: false, flagged: false, gmMsgid: GM_PROJ2, gmLabels: ['\\Inbox', '\\Important'] }), 1);
  const projTrashViaMove = h.internMessage(makeMail({ folder: '[Gmail]/All Mail', uid: 953, seen: false, flagged: false, gmMsgid: GM_PROJ3, gmLabels: ['\\Inbox', 'Work'] }), 1);
  const realInbox3 = h.internMessage(makeMail({ folder: 'INBOX', uid: 153, seen: false, flagged: false, gmMsgid: GM_PROJ3, gmLabels: ['\\Inbox', 'Work'] }), 1);

  allMailBackendRows = [projWork, projImp, projTrashViaMove];
  h.S.lists.set('a1|[Gmail]/All Mail', [projWork, projImp, projTrashViaMove]);
  h.S.lists.set('a1|__starred', [projWork]);
  h.S.lists.set('a1|Work', [projWork, projTrashViaMove]);
  h.S.lists.set('a1|[Gmail]/Important', [projImp]);
  h.S.lists.set('a1|INBOX', [realInbox2, realInbox3]);

  // 11a: showMoveMenu on projected row in "Work" excludes "Work", "[Gmail]/All Mail", and "[Gmail]/Starred"
  h.S.folder = 'Work';
  h.showMoveMenu(null, projWork);
  const moveLabels = h.getMenus().at(-1).filter((x) => typeof x === 'object').map((x) => x.label);
  assert.equal(moveLabels.includes('工作项目'), false, 'active projected viewFolder Work excluded from Move menu');
  assert.equal(moveLabels.includes('所有邮件'), false, 'All Mail excluded for projected All Mail row');
  assert.equal(moveLabels.includes('已加星标'), false, 'Starred excluded from Move menu');
  assert.equal(moveLabels.includes('重点归档'), true, 'Projects offered in Move menu');

  // Move projected row from "Work" -> "Projects": keeps All Mail & __starred & S.messages intact!
  h.calls.length = 0;
  await h.runMailOperation('move', [projWork], { target: 'Projects' });
  await tick(5);
  assert.equal(h.S.messages.has(selectionModule.key(projWork)), true, 'projected entity kept in S.messages');
  assert.equal(h.S.removed.has('a1|[Gmail]/All Mail|951'), false, 'All Mail source NOT added to S.removed');
  assert.equal(h.S.lists.get('a1|[Gmail]/All Mail').some((m) => m.uid === 951), true, 'kept in [Gmail]/All Mail');
  assert.equal(h.S.lists.get('a1|__starred').some((m) => m.uid === 951), true, 'kept in __starred');
  assert.equal(projWork.gmLabels.includes('Work'), false, 'Work label removed');
  assert.equal(projWork.gmLabels.includes('Projects'), true, 'Projects label added');
  const refreshedFolders = h.calls.filter((c) => c.cmd === 'list_messages').map((c) => c.args.folder);
  assert.equal(refreshedFolders.includes('Work'), true, 'viewFolder Work refreshed by refreshOperationSources');

  // 11b: Archive projected row while viewing "[Gmail]/Important": strips \Inbox (NOT \Important!), keeps in Important & All Mail!
  h.S.lists.set('a1|[Gmail]/Important', [projImp]);
  allMailBackendRows = [projWork, projImp, projTrashViaMove];
  h.S.lists.set('a1|[Gmail]/All Mail', [projWork, projImp, projTrashViaMove]);
  h.S.folder = '[Gmail]/Important';
  h.S.sel = selectionModule.source(projImp);
  await h.runMailOperation('archive', [projImp]);
  assert.equal(projImp.gmLabels.includes('\\Inbox'), false, 'archive strips \\Inbox');
  assert.equal(projImp.gmLabels.includes('\\Important'), true, 'archive preserves \\Important');
  assert.equal(h.S.lists.get('a1|INBOX').some((m) => m.gmMsgid === GM_PROJ2), false, 'real INBOX sibling dropped');
  assert.equal(h.S.lists.get('a1|[Gmail]/Important').some((m) => m.gmMsgid === GM_PROJ2), true, 'kept in [Gmail]/Important');
  assert.equal(h.S.sel?.uid, 952, 'selection preserved when archived row stays visible in Important');
  assert.equal(h.S.live.a1.unread, 1);

  // 11c: Moving to [Gmail]/Trash via action="move" drops ALL gmMsgid siblings!
  allMailBackendRows = [projWork, projImp];
  h.S.lists.set('a1|Work', [projTrashViaMove]);
  h.S.folder = 'Work';
  await h.runMailOperation('move', [projTrashViaMove], { target: '[Gmail]/Trash' });
  assert.equal(h.S.lists.get('a1|INBOX').some((m) => m.gmMsgid === GM_PROJ3), false, 'INBOX sibling dropped on move to Trash');
  assert.equal(h.S.lists.get('a1|[Gmail]/All Mail').some((m) => m.gmMsgid === GM_PROJ3), false, 'All Mail copy dropped on move to Trash');
  assert.equal(h.S.live.a1.unread, 0);
});

test('Scenario 12: invalidateInboxGeneration predicate purges confirmedFlags/seenIntents/flagOperations and non-partial flags prune cleans byLogicalId', () => {
  const GM_CLEAN = '1817492038471928999';
  const h = createHarness();
  h.S.accounts = [{ id: 'a1', kind: 'gmail', email: 'jarvis@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  h.S.acct = 'a1';

  const inboxOld = h.internMessage(makeMail({ folder: 'INBOX', uid: 10, uidValidity: 700, seen: true, gmMsgid: GM_CLEAN }), 3, { acknowledgement: true });
  const keepOtherFolder = h.internMessage(makeMail({ folder: 'Work', uid: 20, uidValidity: 800, seen: true }), 2, { acknowledgement: true });
  const oldSk = selectionModule.key(inboxOld);
  const keepSk = selectionModule.key(keepOtherFolder);
  h.S.seenIntents.set(oldSk, 'op-old');
  h.S.flagOperations.set(oldSk, { action: 'seen', value: true, operationId: 'op-old' });
  h.S.seenIntents.set(keepSk, 'op-keep');
  h.S.lists.set('a1|INBOX', [inboxOld]);
  h.S.lists.set('a1|Work', [keepOtherFolder]);

  // 1) UIDVALIDITY change on INBOX (700 -> 701) purges INBOX's confirmedFlags, seenIntents, flagOperations, messages, and byLogicalId
  const inboxNew = makeMail({ folder: 'INBOX', uid: 1, uidValidity: 701, seen: false });
  h.invalidateInboxGeneration('a1', [inboxNew], 'INBOX', null, 701);
  assert.equal(h.S.confirmedFlags.has(oldSk), false, 'obsolete confirmedFlags purged on UIDVALIDITY change');
  assert.equal(h.S.seenIntents.has(oldSk), false, 'obsolete seenIntents purged on UIDVALIDITY change');
  assert.equal(h.S.flagOperations.has(oldSk), false, 'obsolete flagOperations purged on UIDVALIDITY change');
  assert.equal(h.S.messages.has(oldSk), false, 'obsolete S.messages entry purged');
  assert.equal(h.S.byLogicalId.has(`a1|1|gm:${GM_CLEAN}`), false, 'empty S.byLogicalId set purged');
  assert.equal(h.S.confirmedFlags.has(keepSk), true, 'unrelated folder confirmedFlags preserved');
  assert.equal(h.S.seenIntents.has(keepSk), true, 'unrelated folder seenIntents preserved');

  // 2) Full (non-partial) Event::Flags pruning a deleted UID cleans BOTH S.messages AND S.byLogicalId
  const prunedMsg = h.internMessage(makeMail({ folder: 'INBOX', uid: 55, uidValidity: 701, seen: true, gmMsgid: GM_CLEAN }), 1);
  const prunedSk = selectionModule.key(prunedMsg);
  h.S.lists.set('a1|INBOX', [prunedMsg]);
  assert.equal(h.S.byLogicalId.get(`a1|1|gm:${GM_CLEAN}`)?.has(prunedSk), true);

  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    folder: 'INBOX',
    uidValidity: 701,
    flagsRevision: 5,
    minUid: 1,
    items: [],
  });
  assert.equal(h.S.messages.has(prunedSk), false, 'pruned message removed from S.messages');
  assert.equal(h.S.byLogicalId.has(`a1|1|gm:${GM_CLEAN}`), false, 'pruned message removed from S.byLogicalId');
});
