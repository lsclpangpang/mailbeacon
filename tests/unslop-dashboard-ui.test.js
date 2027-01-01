const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const appSrc = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
const prodMod = require('../ui/productivity-panels.js');
const attMod = require('../ui/attachment-center.js');
const bodyCacheMod = require('../ui/body-cache.js');

function makeClassList(initial = []) {
  const set = new Set(initial);
  return {
    add(...cls) { cls.forEach((c) => set.add(c)); },
    remove(...cls) { cls.forEach((c) => set.delete(c)); },
    toggle(c, force) {
      if (force === undefined) { if (set.has(c)) { set.delete(c); return false; } set.add(c); return true; }
      if (force) set.add(c); else set.delete(c);
      return !!force;
    },
    contains(c) { return set.has(c); },
    toString() { return [...set].join(' '); },
  };
}

function makeNode(overrides = {}) {
  const attrs = new Map();
  return {
    innerHTML: '',
    textContent: '',
    hidden: false,
    disabled: false,
    className: '',
    dataset: {},
    style: { setProperty(k, v) { this[k] = v; }, removeProperty(k) { delete this[k]; } },
    classList: makeClassList(),
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.has(k) ? attrs.get(k) : null; },
    removeAttribute(k) { attrs.delete(k); },
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener: () => {},
    ...overrides,
  };
}

function loadApp(invokeImpl = async () => null) {
  const calls = [], listeners = {};
  const sidebar = makeNode();
  const list = makeNode();
  const reader = makeNode();
  const overlay = makeNode();
  const toastEl = makeNode();
  const map = { '#sidebar': sidebar, '#list': list, '#reader': reader, '#overlay': overlay, '#toast': toastEl };
  const doc = {
    activeElement: null,
    documentElement: makeNode(),
    body: makeNode(),
    createElement: () => makeNode(),
    querySelector: (sel) => map[sel] || null,
    querySelectorAll: () => [],
    addEventListener: (ev, fn) => { listeners[ev] = fn; },
  };
  const win = {
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    matchMedia: () => ({ matches: false, addEventListener: () => {} }),
    MailBeaconSelection: require('../ui/mail-selection.js'),
    MailBeaconSearch: require('../ui/mail-search.js'),
    MailBeaconOperations: require('../ui/mail-operations.js'),
    MailBeaconViews: require('../ui/views.js'),
    MailBeaconPrefs: require('../ui/prefs.js'),
    MailBeaconRules: require('../ui/rules.js'),
    MailBeaconThreads: require('../ui/threads.js'),
    MailBeaconExtras: require('../ui/compose-extras.js'),
    MailBeaconBodyCache: bodyCacheMod,
    MailBeaconProductivity: prodMod,
    MailBeaconAttachments: attMod,
    MailBeaconSidebarCounts: require('../ui/sidebar-counts.js'),
    MailBeaconAccountOrder: require('../ui/account-order.js'),
    MailBeaconSidebarTree: require('../ui/sidebar-tree.js'),
    __TAURI__: {
      core: { invoke: async (cmd, args) => { calls.push({ cmd, args }); return invokeImpl(cmd, args); } },
      event: { listen: async () => {} },
    },
  };
  const ctx = vm.createContext({
    window: win,
    document: doc,
    console,
    setTimeout,
    clearTimeout,
    requestAnimationFrame: (fn) => setTimeout(fn, 0),
    cancelAnimationFrame: clearTimeout,
    navigator: { platform: 'MacIntel' },
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    structuredClone,
  });
  const beforeBoot = appSrc.slice(0, appSrc.indexOf('(async function boot()'));
  vm.runInContext(`${beforeBoot}
    globalThis.__api = {
      S, buildSidebarHtml, renderSidebar, renderReader, searchControls, searchNotice,
      openSettings, renderBodyCacheStatus, renderBulkDownloadStatus, renderArchiveDirs,
      accountOperationalKpiGrid, computeAccountKpiData, previewAttachmentCenterMailNow,
      sameAttachmentPreviewItem, saveBodyCache, renderAccountOperationalKpis,
      autoDownloadForm, updateAutoDownloadKeywordControls, saveAutoDownload,
      renderSettingsAccounts, findSettingsSectionById,
      setAttachmentCenter(c) { attachmentCenter = c; },
    };
  `, ctx);
  return { ...ctx.__api, sidebar, list, reader, overlay, calls, listeners, win };
}

test('sidebar caps .nav-tile at 4 across dark/orange/blue/green, keeps .account-badge, omits empty folders in All-Accounts, and unifies .side-bottom', () => {
  const app = loadApp();
  app.S.accounts = [
    { id: 'a1', kind: 'gmail', name: 'Personal', email: 'me@gmail.com', receiveProtocol: 'imap' },
    { id: 'a2', kind: 'qq', name: 'Work', email: 'work@qq.com', receiveProtocol: 'imap' },
  ];
  app.S.acct = 'all';
  app.S.folder = 'INBOX';
  app.S.live = { a1: { state: 'online', unread: 3 }, a2: { state: 'online', unread: 1 } };
  app.S.savedViews = [
    { id: 'sv1', name: '最近合同', spec: {} },
    { id: 'sv2', name: '待报销发票', spec: {} },
    { id: 'sv3', name: '重要项目', spec: {} },
  ];
  const html = app.buildSidebarHtml();
  const tiles = html.match(/nav-tile--[a-z]+/g) || [];
  assert.deepEqual(tiles, ['nav-tile--dark', 'nav-tile--orange', 'nav-tile--blue', 'nav-tile--green']);
  assert.ok(tiles.length <= 4, 'sidebar color tile cap <= 4');
  assert.match(html, /class="account-badge /);
  assert.doesNotMatch(html, /data-side-section="folders"/);
  assert.doesNotMatch(html, /side-utility/);
  const bottomIdx = html.indexOf('<div class="side-bottom">');
  assert.ok(bottomIdx > 0);
  assert.ok(html.indexOf('class="side-footer-links"') > bottomIdx);
  assert.ok(html.indexOf('data-action="contacts"') > bottomIdx);
  assert.ok(html.indexOf('data-action="rules"') > bottomIdx);
  assert.ok(html.indexOf('data-action="settings"') > bottomIdx);
  assert.ok(html.indexOf('class="side-foot"') > bottomIdx);

  // Single-account mode restores folders section and keeps tile cap <= 4
  app.S.acct = 'a1';
  const singleHtml = app.buildSidebarHtml();
  assert.match(singleHtml, /data-side-section="folders"/);
  assert.equal((singleHtml.match(/nav-tile--[a-z]+/g) || []).length, 4);
});

test('online attachment-center preview renders .attachment-source-bar instead of .offline-bar while keeping localOnly: true; genuine offline keeps .offline-bar', async () => {
  const source = { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 9, uid: 101 };
  const app = loadApp(async (cmd) => {
    if (cmd === 'get_message_ref') {
      return {
        source,
        snapshotAt: 1000,
        localOnly: true,
        message: {
          subject: '季度报告',
          from: { name: '张经理', addr: 'boss@co.com' },
          to: [{ name: '我', addr: 'me@gmail.com' }],
          cc: [],
          text: '请查收附件正文',
          attachments: [
            { index: 0, name: 'q4.pdf', size: 204800 },
            { index: 1, name: 'budget.xlsx', size: 51200 },
          ],
          uidValidity: 9,
        },
      };
    }
    return null;
  });
  app.S.accounts = [{ id: 'a1', kind: 'gmail', name: 'Me', email: 'me@gmail.com', receiveProtocol: 'imap', receiveEpoch: 1 }];
  app.S.acct = 'a1';
  app.S.folder = '__attachments';
  app.S.live = { a1: { state: 'online', detail: 'Ready' } };
  const row = { source, partId: 0, rawHash: 'h1', filename: 'q4.pdf', size: 204800, sender: 'boss@co.com', messageDate: 2000 };

  await app.previewAttachmentCenterMailNow(row, source);
  const getRefCall = app.calls.find((c) => c.cmd === 'get_message_ref');
  assert.equal(getRefCall.args.localOnly, true, 'attachment preview keeps localOnly: true');
  assert.match(app.reader.innerHTML, /class="attachment-source-bar"/);
  assert.match(app.reader.innerHTML, /来自附件中心预览（未改变已读状态）/);
  assert.match(app.reader.innerHTML, /data-action="open-attachment-source-mail"/);
  assert.doesNotMatch(app.reader.innerHTML, /offline-bar|邮件状态未同步/);
  // Unified quick-reply dock & unboxed att-save-all
  assert.match(app.reader.innerHTML, /class="quick-reply-dock"/);
  assert.doesNotMatch(app.reader.innerHTML, /class="reply-bar"/);
  assert.match(app.reader.innerHTML, /class="att-save-all"/);

  // If the account goes offline, genuine offline warning MUST still show
  app.S.live.a1 = { state: 'offline', detail: '网络断开' };
  app.renderReader();
  assert.match(app.reader.innerHTML, /offline-bar/);
  assert.match(app.reader.innerHTML, /邮件状态未同步/);
  assert.match(app.reader.innerHTML, /data-action="repair-account"/);
  assert.doesNotMatch(app.reader.innerHTML, /class="attachment-source-bar"/);
});

test('search controls collapse save-search into .search-controls when no saved view is active and render 1-line coverage', () => {
  const app = loadApp();
  app.S.accounts = [{ id: 'a1', email: 'me@gmail.com', receiveProtocol: 'imap' }];
  app.S.acct = 'a1';
  app.S.folder = 'INBOX';
  app.S.searching = true;
  app.S.query = '发票';
  app.S.activeSavedView = null;
  const ctrlHtml = app.searchControls();
  assert.match(ctrlHtml, /class="search-controls"[\s\S]*data-action="save-search"[\s\S]*<\/div>/);
  assert.doesNotMatch(ctrlHtml, /class="saved-search-name"/);

  app.S.savedViews = [{ id: 'sv1', name: '发票归档' }];
  app.S.activeSavedView = 'sv1';
  const savedCtrlHtml = app.searchControls();
  assert.match(savedCtrlHtml, /class="saved-search-name"[\s\S]*发票归档[\s\S]*编辑保存的条件/);

  app.S.searchPage = {
    coverage: [{ accountId: 'a1', folder: 'INBOX', indexedMessages: 120, totalMessages: 120, snapshotAt: Date.now() }],
    catalogIncomplete: [],
  };
  const noticeHtml = app.searchNotice();
  assert.match(noticeHtml, /class="list-note search-coverage"/);
  assert.doesNotMatch(noticeHtml, /<br>/);
  assert.match(noticeHtml, / · /);
});

test('Settings Strategy A renders .settings-sheet + .settings-layout + real-data .unslop-kpi-grid while keeping .alias-form first child', () => {
  const MB = 1024 * 1024;
  const app = loadApp();
  app.S.accounts = [
    { id: 'a1', kind: 'gmail', name: 'Work', email: 'work@gmail.com', receiveProtocol: 'imap', receiveEpoch: 1, bodyCache: { enabled: true, limitMb: 2048, maxMailMb: 5, autoCleanupDays: 0 } },
    { id: 'a2', kind: '163', name: 'Legacy POP', email: 'old@163.com', receiveProtocol: 'pop3', receiveEpoch: 1 },
  ];
  app.S.acct = 'a1';
  app.S.bodyCache.a1 = { state: 'done', cachedBytes: 512 * MB, limitBytes: 2048 * MB, cachedCount: 412, archived: 88 };
  app.S.bulkDownloads.a1 = { state: 'complete', processedCount: 640, totalCount: 640, foldersDone: 6, folderCount: 6 };
  app.openSettings(false);

  const html = app.overlay.innerHTML;
  assert.match(html, /class="sheet settings-sheet"/);
  assert.match(html, /class="settings-layout"/);
  assert.match(html, /class="settings-nav"/);
  assert.match(html, /settings-rail-group">通用/);
  assert.match(html, /settings-rail-group">邮箱账户/);
  assert.match(html, /data-settings-jump="settings-sec-account-a1"/);
  assert.match(html, /data-settings-jump="settings-sec-add"/);
  // First child of .settings-account-details MUST remain .alias-form!
  const detailsMatch = html.match(/id="settings-account-details-a1"[^>]*>\s*<([a-z]+)\s+class="([^"]+)"/);
  assert.ok(detailsMatch, 'settings-account-details-a1 found');
  assert.equal(detailsMatch[1], 'form');
  assert.match(detailsMatch[2], /\balias-form\b/);

  // Real-data KPI cards for IMAP account a1
  assert.match(html, /data-account-kpi-grid="a1"/);
  assert.match(html, /本机缓存占用[\s\S]*512 MB[\s\S]*上限 2\.0 GB · 25%/);
  assert.match(html, /aria-valuenow="25"/);
  assert.match(html, /已缓存邮件[\s\S]*已同步[\s\S]*412 封[\s\S]*其中 88 封直接复用已下载/);
  assert.match(html, /全量 \.eml 备份[\s\S]*100%[\s\S]*已处理 640 \/ 640 封 · 文件夹 6\/6/);
  assert.match(html, /class="unslop-table-head"/);
  assert.match(html, /class="archive-list unslop-table"/);

  // POP3 account omits IMAP body-cache KPI grid
  assert.doesNotMatch(html, /data-account-kpi-grid="a2"/);

  // Idle / 0% progress bars carry .is-empty cleanly
  const idleKpi = app.computeAccountKpiData('a2');
  assert.equal(idleKpi.cacheEmpty, true);
  assert.equal(idleKpi.bulkEmpty, true);
});

test('Attachment Center emits semantic .attachment-type--* tiles and updates compact count badge', async () => {
  const elements = new Map();
  const container = {
    innerHTML: '',
    ownerDocument: { activeElement: null },
    addEventListener() {},
    querySelector(sel) {
      if (!elements.has(sel)) elements.set(sel, { value: sel === '[data-center-filter="kind"]' ? 'all' : '', textContent: '', innerHTML: '', hidden: false, scrollTop: 0 });
      return elements.get(sel);
    },
    querySelectorAll: () => [],
    contains: () => false,
  };
  const items = [
    { source: { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 1, uid: 1 }, partId: 0, rawHash: '1', parserVersion: 1, filename: 'report.pdf', mime: 'application/pdf', sender: 'a@x.com', messageDate: 1, size: 100 },
    { source: { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 1, uid: 2 }, partId: 0, rawHash: '2', parserVersion: 1, filename: 'budget.xlsx', mime: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet', sender: 'b@x.com', messageDate: 2, size: 200 },
    { source: { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 1, uid: 3 }, partId: 0, rawHash: '3', parserVersion: 1, filename: 'photo.png', mime: 'image/png', sender: 'c@x.com', messageDate: 3, size: 300 },
    { source: { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 1, uid: 4 }, partId: 0, rawHash: '4', parserVersion: 1, filename: 'notes.docx', mime: 'application/msword', sender: 'd@x.com', messageDate: 4, size: 400 },
    { source: { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 1, uid: 5 }, partId: 0, rawHash: '5', parserVersion: 1, filename: 'archive.zip', mime: 'application/zip', sender: 'e@x.com', messageDate: 5, size: 500 },
  ];
  const center = attMod.mount({
    container,
    targets: [{ accountId: 'a', receiveEpoch: 1, folder: 'INBOX' }],
    accounts: [{ id: 'a', email: 'a@example.test', receiveProtocol: 'imap' }],
    invoke: async () => ({ items, coverage: [{ indexedMessages: 5, parsedMessages: 5, attachmentCount: 5 }], hasMore: false, nextCursor: null, catalogIncomplete: [] }),
    formatDate: String,
    formatSize: (n) => `${n} B`,
    accountName: () => 'Work',
  });
  await new Promise((r) => setImmediate(r));
  center.dispose();
  assert.match(container.innerHTML, /<h1>附件<\/h1>/);
  assert.equal(elements.get('[data-center-count]').textContent, '5 个');
  const rowsHtml = elements.get('.attachment-items').innerHTML;
  assert.match(rowsHtml, /attachment-type--pdf/);
  assert.match(rowsHtml, /attachment-type--xlsx/);
  assert.match(rowsHtml, /attachment-type--img/);
  assert.match(rowsHtml, /attachment-type--doc/);
  assert.match(rowsHtml, /attachment-type--other/);
  assert.match(rowsHtml, /class="attachment-size"/);
});

test('renderArchiveDirs renders 44px hairline table rows with online/offline status pills while preserving actions', () => {
  const app = loadApp();
  app.S.accounts = [{ id: 'a1', email: 'work@gmail.com', receiveProtocol: 'imap' }];
  app.S.archives.a1 = [
    { path: '/Users/me/MailAuto', kind: 'auto', online: true, removable: false },
    { path: '/Volumes/Backup/mail', kind: 'bulk', online: false, removable: true },
  ];
  const ul = makeNode();
  const fakeForm = makeNode({
    dataset: { bodyCacheAccount: 'a1' },
    querySelector: (sel) => (sel === '.archive-list' ? ul : null),
  });
  app.overlay.querySelectorAll = (sel) => (sel === '.body-cache-form' ? [fakeForm] : []);
  app.renderArchiveDirs('a1');
  assert.match(ul.innerHTML, /class="archive-kind">自动下载（收件箱）/);
  assert.match(ul.innerHTML, /status-pill status-pill--ok is-ok">在线/);
  assert.match(ul.innerHTML, /class="archive-op-muted">自动管理/);
  assert.match(ul.innerHTML, /status-pill status-pill--bad is-bad archive-note">不在线/);
  assert.match(ul.innerHTML, /data-action="remove-archive-dir" data-path="\/Volumes\/Backup\/mail"/);
});

test('attachment-preview-open matches full 8-tuple identity and falls back cleanly when item is filtered out', async () => {
  const app = loadApp();
  const opened = [];
  app.win.MailBeaconAttachments = {
    ...app.win.MailBeaconAttachments,
    showPreview: (list, idx) => opened.push({ list, idx }),
  };
  const target = {
    source: { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 9, uid: 101 },
    partId: 0, rawHash: 'h1', parserVersion: 1, filename: 'target.pdf',
  };
  const sameUidOtherAcct = {
    source: { accountId: 'a2', receiveEpoch: 1, folder: 'INBOX', uidValidity: 9, uid: 101 },
    partId: 0, rawHash: 'h1', parserVersion: 1, filename: 'other-account.pdf',
  };
  const unrelated = {
    source: { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 9, uid: 202 },
    partId: 0, rawHash: 'h2', parserVersion: 1, filename: 'other.pdf',
  };
  app.S.attachmentPreviewItem = target;

  // Filtered out (only another account's same-uid item + unrelated item in center): MUST fall back to [target], idx 0!
  app.setAttachmentCenter({ items: [sameUidOtherAcct, unrelated] });
  const btn = {
    dataset: { action: 'attachment-preview-open' },
    classList: makeClassList(),
    closest: (sel) => (sel === '[data-action]' ? btn : null),
  };
  await app.listeners.click({ target: btn, preventDefault() {} });
  assert.equal(opened.length, 1);
  assert.equal(opened[0].list.length, 1);
  assert.equal(opened[0].list[0].filename, 'target.pdf');
  assert.equal(opened[0].idx, 0);

  // Present at index 1 alongside another account's colliding uid at index 0: opens full list at idx 1!
  app.setAttachmentCenter({ items: [sameUidOtherAcct, target] });
  await app.listeners.click({ target: btn, preventDefault() {} });
  assert.equal(opened.length, 2);
  assert.equal(opened[1].list.length, 2);
  assert.equal(opened[1].idx, 1);
});

test('auto-download .keyword-chips has valid ARIA list semantics and updates live on edit/mode switch/save', async () => {
  const app = loadApp(async (cmd, args) => {
    if (cmd === 'save_auto_download') {
      return {
        id: args.accountId,
        autoDownload: {
          enabled: args.enabled,
          directory: args.directory,
          filterMode: args.filterMode,
          keywords: args.keywords,
          keywordScope: args.keywordScope,
          fieldKeywords: args.fieldKeywords,
        },
      };
    }
    return null;
  });
  app.S.accounts = [{ id: 'a1', email: 'me@co.com', autoDownload: { enabled: true, directory: '/tmp', filterMode: 'whitelist', keywords: ['发票', '合同'], keywordScope: 'any', fieldKeywords: { subject: [], sender: [], recipient: [], body: [] } } }];
  const html = app.autoDownloadForm(app.S.accounts[0]);
  assert.match(html, /class="keyword-chips" role="list" aria-label="已生效关键词"/);
  assert.match(html, /role="listitem">发票<\/span>/);
  assert.match(html, /role="listitem">合同<\/span>/);

  // Live sync when editing keywords and toggling filterMode to none
  const chipsEl = makeNode();
  const modeEl = makeNode({ value: 'whitelist' });
  const scopeEl = makeNode({ value: 'any' });
  const kwEl = makeNode({ value: '合同\n路线图\n合同' });
  const fieldEls = Object.fromEntries(['subject', 'sender', 'recipient', 'body'].map((f) => [`[name="${f}Keywords"]`, makeNode({ value: '' })]));
  const nodes = {
    '.keyword-chips': chipsEl,
    '[name="enabled"]': makeNode({ checked: true }),
    '[name="directory"]': makeNode({ value: '/tmp' }),
    '[name="filterMode"]': modeEl,
    '[name="keywordScope"]': scopeEl,
    '[name="keywords"]': kwEl,
    ...fieldEls,
    '.auto-download-any-keywords': makeNode(),
    '.auto-download-field-keywords': makeNode(),
    '.auto-download-filter-hint': makeNode(),
    '.auto-download-status': makeNode(),
    'button[type="submit"]': makeNode({ textContent: '保存设置' }),
  };
  const fakeForm = makeNode({
    dataset: { autoDownloadAccount: 'a1' },
    querySelector: (s) => nodes[s] || null,
    querySelectorAll: () => [],
  });
  app.updateAutoDownloadKeywordControls(fakeForm);
  assert.equal(chipsEl.hidden, false);
  assert.match(chipsEl.innerHTML, /role="listitem">合同<\/span>/);
  assert.match(chipsEl.innerHTML, /role="listitem">路线图<\/span>/);
  assert.doesNotMatch(chipsEl.innerHTML, /发票/);

  modeEl.value = 'none';
  app.updateAutoDownloadKeywordControls(fakeForm);
  assert.equal(chipsEl.hidden, true);
  assert.equal(chipsEl.innerHTML, '');
});

test('saveBodyCache refreshes KPI cards immediately, supports off wording, and Settings rail handles special accountId + close button a11y', async () => {
  const MB = 1024 * 1024;
  const app = loadApp(async (cmd, args) => {
    if (cmd === 'set_body_cache') return { id: args.accountId, bodyCache: args.settings };
    return null;
  });
  const specialId = 'acct.1"quote';
  app.S.accounts = [
    { id: specialId, kind: 'gmail', name: 'Special', email: 's@gmail.com', receiveProtocol: 'imap', receiveEpoch: 1, bodyCache: { enabled: true, limitMb: 2048, maxMailMb: 5, autoCleanupDays: 0 } },
  ];
  app.S.bodyCache[specialId] = { state: 'done', cachedBytes: 512 * MB, limitBytes: 2048 * MB, cachedCount: 0, archived: 0 };
  app.openSettings(false);
  assert.match(app.overlay.innerHTML, /<button class="icon-btn" type="button" data-action="overlay-close" aria-label="关闭设置"/);

  // Safe selector lookup when accountId contains `.` and `"`
  const targetSection = makeNode();
  let queried = [];
  const fakeOverlay = makeNode({
    querySelector: (sel) => {
      queried.push(sel);
      if (sel.includes('\\.')) return targetSection;
      return null;
    },
  });
  assert.equal(app.findSettingsSectionById(fakeOverlay, `settings-sec-account-${specialId}`), targetSection);
  assert.ok(queried[0].includes('\\.'), 'escaped dot before querying');

  // renderSettingsAccounts does not throw on quotes in accountId
  const railLabel = makeNode({ textContent: 'Old' });
  const railBtn = makeNode({ dataset: { settingsJumpAccount: specialId }, querySelector: (s) => (s === '.label' ? railLabel : null) });
  const acctSec = makeNode({
    dataset: { settingsAccount: specialId },
    querySelector: (s) => ({
      '.settings-account-toggle': makeNode(),
      '.settings-account-details': makeNode(),
      '.acct-row .meta .n': makeNode(),
      '.acct-row .meta .s': makeNode(),
      '.account-proxy-summary': makeNode(),
      '.account-bulk-summary': makeNode(),
    })[s] || null,
  });
  app.overlay.querySelectorAll = (s) => (s === '.settings-account' ? [acctSec] : s === '.settings-nav-account' ? [railBtn] : []);
  app.S.accounts[0].alias = '新别名';
  app.renderSettingsAccounts(specialId);
  assert.equal(railLabel.textContent, '新别名');

  // saveBodyCache updates limitMb to 1024 and disables enabled -> KPI updates immediately to 50% + off copy!
  const kpiUsageSub = makeNode();
  const kpiCountSub = makeNode();
  const kpiCountPill = makeNode();
  const kpiBarFill = makeNode();
  const kpiBar = makeNode({ querySelector: () => kpiBarFill });
  const kpiGrid = makeNode({
    dataset: { accountKpiGrid: specialId },
    querySelector: (s) => {
      if (s === '[data-kpi="cache-usage"]') return makeNode({ querySelector: (k) => (k === '[data-kpi-sub]' ? kpiUsageSub : k === '[data-kpi-bar]' ? kpiBar : makeNode()) });
      if (s === '[data-kpi="cache-count"]') return makeNode({ querySelector: (k) => (k === '[data-kpi-sub]' ? kpiCountSub : k === '[data-kpi-pill]' ? kpiCountPill : makeNode()) });
      return null;
    },
  });
  app.overlay.querySelectorAll = (s) => (s === '[data-account-kpi-grid]' ? [kpiGrid] : []);
  const fakeCacheForm = makeNode({
    dataset: { bodyCacheAccount: specialId },
    elements: {
      enabled: { checked: false },
      limitMb: { value: '1024' },
      maxMailMb: { value: '5' },
      autoCleanupPeriod: { value: '0' },
      autoCleanupCustomDays: { value: '30' },
    },
    querySelector: () => makeNode(),
  });
  await app.saveBodyCache(fakeCacheForm);
  assert.match(kpiUsageSub.textContent, /上限 1\.0 GB · 50%/);
  assert.equal(kpiBar.getAttribute('aria-valuenow'), '50');
  assert.equal(kpiCountPill.textContent, '已关闭');
  assert.equal(kpiCountSub.textContent, '后台缓存已关闭');
});
