const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const uiDir = path.join(__dirname, '..', 'ui');
const readUi = (file) => fs.readFileSync(path.join(uiDir, file), 'utf8');

function makeClassList(initial = []) {
  const set = new Set(initial);
  return {
    add: (...names) => names.forEach((n) => set.add(n)),
    remove: (...names) => names.forEach((n) => set.delete(n)),
    contains: (name) => set.has(name),
    toggle: (name, force) => {
      const next = force === undefined ? !set.has(name) : !!force;
      if (next) set.add(name);
      else set.delete(name);
      return next;
    },
  };
}

function makeNode(extra = {}) {
  const attrs = new Map();
  return {
    innerHTML: '',
    hidden: false,
    inert: false,
    style: { setProperty() {}, gridTemplateColumns: '', gridColumn: '' },
    dataset: {},
    classList: makeClassList(extra.classes || []),
    focused: 0,
    focus() { this.focused++; },
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.get(k) ?? null; },
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener() {},
    ...extra,
  };
}

function loadAppContext({ innerWidth = 390, invoke = async () => [] } = {}) {
  const app = makeNode({ classes: ['app'] });
  const sideToggle = makeNode();
  const drawerTrigger = makeNode();
  const sidebar = makeNode({
    querySelector: (sel) => (sel === '[data-action="toggle-sidebar"]' ? sideToggle : null),
  });
  const list = makeNode();
  const reader = makeNode();
  const overlay = makeNode();
  const body = makeNode();
  const documentElement = { style: { setProperty() {}, removeProperty() {} }, dataset: {} };
  const bySelector = {
    '.app': app,
    '#app': app,
    '#sidebar': sidebar,
    '#list': list,
    '#reader': reader,
    '#overlay': overlay,
    '#sidebar [data-action="toggle-sidebar"]': sideToggle,
    '[data-action="toggle-drawer"]': drawerTrigger,
  };

  const listeners = new Map();
  const document = {
    body,
    documentElement,
    activeElement: null,
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    querySelector(sel) { return bySelector[sel] || null; },
    querySelectorAll(sel) {
      if (sel === '[data-action="toggle-drawer"]') return [drawerTrigger];
      return [];
    },
    createElement: () => makeNode(),
  };

  const windowObj = {
    innerWidth,
    localStorage: (() => {
      const store = new Map();
      return {
        getItem: (k) => (store.has(k) ? store.get(k) : null),
        setItem: (k, v) => { store.set(String(k), String(v)); },
        removeItem: (k) => { store.delete(String(k)); },
        _store: store,
      };
    })(),
    MailBeaconSearch: require('../ui/mail-search.js'),
    MailBeaconSelection: require('../ui/mail-selection.js'),
    MailBeaconOperations: require('../ui/mail-operations.js'),
    MailBeaconViews: require('../ui/views.js'),
    MailBeaconPrefs: require('../ui/prefs.js'),
    MailBeaconBodyCache: require('../ui/body-cache.js'),
    MailBeaconRules: require('../ui/rules.js'),
    MailBeaconThreads: require('../ui/threads.js'),
    MailBeaconExtras: require('../ui/compose-extras.js'),
    MailBeaconProductivity: require('../ui/productivity-panels.js'),
    MailBeaconSidebarCounts: require('../ui/sidebar-counts.js'),
    MailBeaconSidebarTree: require('../ui/sidebar-tree.js'),
    MailBeaconReaderNav: require('../ui/reader-nav.js'),
    MailBeaconReaderMotion: require('../ui/reader-motion.js'),
    MailBeaconRecipients: require('../ui/recipients.js'),
    MailBeaconQuote: require('../ui/compose-quote.js'),
    MailBeaconNativeMenu: require('../ui/native-menu.js'),
    __TAURI__: { core: { invoke: (...args) => invoke(...args) }, event: { listen: async () => {} } },
  };
  const context = vm.createContext({
    window: windowObj,
    document,
    console,
    setTimeout,
    clearTimeout,
    localStorage: windowObj.localStorage,
  });
  const source = readUi('app.js');
  vm.runInContext(source.slice(0, source.indexOf('(async function boot()')) + `
    globalThis.api = {
      S, accountShortLabel, accountAlias, accountDisplayName, accountOptionLabel, accountNavTitle,
      accountMenu, openSettings, hasDirtySettingsForms, saveAccountAlias, updateAliasFormPreviewAndDirty,
      syncOpenAccountSelectors, accountAliasForm, setDrawerOpen, isDrawerOpen, applyLayout,
      renderWelcome, leaveWelcome, renderProductivityList, showMessageMenu,
      onKey, clampListWidth, fitMailFrame, syncSettingsNavActive, requestOverlayClose,
      nativeMenuStates, runNativeMenuAction, renderRecipientFieldFeedback,
      renderSidebar, buildSidebarHtml, loadUiPrefs, saveUiPrefs,
      toggleSideSection, toggleFolderNode, revealActiveNav, goNow, openSmartView,
      setFlag, renderReader,
      setShowMenu(fn) { showMenu = fn; },
      stubSidebarNavOnly() { renderList = renderReader = updateBadge = loadPreviews = requestServerSearch = loadList = loadFolders = function () {}; },
      setRunMailOperation(fn) { runMailOperation = fn; },
      getPendingStarPopKey() { return pendingStarPopKey; },
      setAttachmentCenter(c, scope) { attachmentCenter = c; attachmentCenterScope = scope; },
      getAttachmentCenter() { return { center: attachmentCenter, scope: attachmentCenterScope }; },
      renderList, openMessage, openMessageNow,
      setRevealSelectedRow(fn) { revealSelectedRow = fn; },
    };
  `, context);

  return {
    ...context.api,
    setInvoke(fn) { invoke = fn; },
    listeners,
    window: windowObj,
    document,
    app,
    sidebar,
    list,
    reader,
    overlay,
    body,
    sideToggle,
    drawerTrigger,
  };
}

test('accountShortLabel uses truthful provider labels and disambiguates duplicate providers', () => {
  const ctx = loadAppContext();
  ctx.S.accounts = [
    { id: 'a1', kind: 'gmail', name: 'Jarvis Li', email: 'jarvis@gmail.com' },
    { id: 'a2', kind: 'exmail', name: '李嘉文', email: 'li@company.com' },
  ];
  assert.equal(ctx.accountShortLabel(ctx.S.accounts[0]), 'Gmail');
  assert.equal(ctx.accountShortLabel(ctx.S.accounts[1]), '企业邮');

  ctx.S.accounts.push({ id: 'a3', kind: 'gmail', name: '工作邮箱', email: 'work@gmail.com' });
  assert.equal(ctx.accountShortLabel(ctx.S.accounts[0]), 'Jarvis');
  assert.equal(ctx.accountShortLabel(ctx.S.accounts[2]), '工作邮');
});

test('responsive drawer manages inert state, aria-expanded, focus restoration, Escape precedence, and desktop resize cleanup', () => {
  const ctx = loadAppContext({ innerWidth: 390 });
  ctx.applyLayout();
  assert.equal(ctx.sidebar.inert, true, 'closed drawer must set sidebar inert on narrow viewport');
  assert.equal(ctx.drawerTrigger.getAttribute('aria-expanded'), 'false');

  ctx.setDrawerOpen(true);
  assert.equal(ctx.isDrawerOpen(), true);
  assert.equal(ctx.sidebar.inert, false);
  assert.equal(ctx.list.inert, true);
  assert.equal(ctx.reader.inert, true);
  assert.equal(ctx.drawerTrigger.getAttribute('aria-expanded'), 'true');
  assert.equal(ctx.sideToggle.getAttribute('aria-label'), '关闭导航菜单');
  assert.equal(ctx.sideToggle.focused, 1, 'opening drawer moves focus into drawer');

  // Escape must close an overlay above the drawer BEFORE closing the drawer underneath.
  ctx.overlay.innerHTML = '<div class="menu"></div>';
  let prevented = false;
  ctx.onKey({ key: 'Escape', target: { closest: () => null }, preventDefault() { prevented = true; } });
  assert.equal(ctx.isDrawerOpen(), true, 'Escape with active overlay must not close drawer underneath');

  // Second Escape (no overlay) closes the drawer and restores focus to its trigger.
  ctx.overlay.innerHTML = '';
  ctx.onKey({ key: 'Escape', target: { closest: () => null }, preventDefault() { prevented = true; } });
  assert.equal(prevented, true);
  assert.equal(ctx.isDrawerOpen(), false);
  assert.equal(ctx.sidebar.inert, true);
  assert.equal(ctx.list.inert, false);
  assert.equal(ctx.reader.inert, false);
  assert.equal(ctx.drawerTrigger.focused, 1, 'closing drawer via Escape restores focus to trigger');

  // Resizing back to desktop clears drawer-open and un-inerts sidebar.
  ctx.setDrawerOpen(true);
  ctx.window.innerWidth = 1280;
  ctx.applyLayout();
  assert.equal(ctx.isDrawerOpen(), false);
  assert.equal(ctx.sidebar.inert, false);
  assert.equal(ctx.list.inert, false);
  assert.equal(ctx.reader.inert, false);
  assert.equal(ctx.sideToggle.getAttribute('aria-label'), '收起侧栏');
});

test('drawer blocks mail shortcuts and native actions until closed', async () => {
  const ctx = loadAppContext({ innerWidth: 800 });
  const m = { accountId: 'a', folder: 'INBOX', uid: 9, receiveEpoch: 1, uidValidity: 7 };
  ctx.S.accounts = [{ id: 'a', email: 'a@example.test' }];
  ctx.S.acct = 'a';
  ctx.S.folders.a = [{ path: 'INBOX', role: 'inbox' }, { path: 'Trash', role: 'trash' }];
  ctx.S.lists.set('a|INBOX', [m]);
  ctx.S.sel = { ...m };
  const ops = [];
  ctx.setRunMailOperation(action => ops.push(action));
  const trashEnabled = () => ctx.nativeMenuStates().find(item => item.id === 'trash').enabled;
  assert.equal(trashEnabled(), true);
  ctx.setDrawerOpen(true);
  for (const key of ['s', 'u', 'Delete', 'e']) {
    ctx.onKey({ key, target: ctx.sideToggle, preventDefault() {} });
  }
  await ctx.runNativeMenuAction('trash');
  assert.deepEqual(ops, []);
  assert.equal(trashEnabled(), false);
  ctx.setDrawerOpen(false);
  assert.equal(trashEnabled(), true);
  ctx.onKey({ key: 's', target: ctx.drawerTrigger, preventDefault() {} });
  assert.deepEqual(ops, ['flagged']);
});

test('welcome screen toggles is-welcome guard, clears drawer, and CSS preserves mobile reader visibility', () => {
  const ctx = loadAppContext({ innerWidth: 390 });
  ctx.setDrawerOpen(true);
  ctx.renderWelcome();
  assert.equal(ctx.isDrawerOpen(), false);
  assert.equal(ctx.app.classList.contains('is-welcome'), true);

  ctx.leaveWelcome();
  assert.equal(ctx.app.classList.contains('is-welcome'), false);

  const styleCss = readUi('style.css');
  assert.match(styleCss, /\.app:not\(\.has-selection\):not\(\.is-welcome\):not\(:has\(\.welcome\)\)\s+\.reader\s*\{\s*display:\s*none;/);
});

test('productivity views and attachment center include mobile drawer trigger button', () => {
  const ctx = loadAppContext({ innerWidth: 768 });
  ctx.S.folder = '__snoozed';
  ctx.S.accounts = [{ id: 'a1', email: 'a@example.test', kind: 'gmail' }];
  ctx.renderProductivityList();
  assert.match(ctx.list.innerHTML, /class="icon-btn mobile-menu-btn"[^>]*data-action="toggle-drawer"/);

  const attSrc = readUi('attachment-center.js');
  assert.match(attSrc, /class="icon-btn mobile-menu-btn"[^>]*data-action="toggle-drawer"/);
});

test('message menu exposes spam/not-spam fallback action for mobile reader', () => {
  const ctx = loadAppContext({ innerWidth: 390 });
  const captured = [];
  ctx.setShowMenu((_anchor, entries) => captured.push(entries));
  ctx.S.accounts = [{ id: 'a1', email: 'a@example.test', kind: 'gmail' }];
  ctx.S.folders = { a1: [{ path: 'INBOX', name: '收件箱', role: 'inbox' }, { path: 'Junk', name: '垃圾邮件', role: 'junk' }] };
  const msg = { accountId: 'a1', folder: 'INBOX', uid: 1, seen: true, flagged: false, fromAddr: 'x@example.test', subject: 'Hi', date: Date.now() };
  ctx.S.lists.set('a1|INBOX', [msg]);
  ctx.S.messages.set('a1|1|INBOX|1', msg);
  ctx.S.byLocation.set('a1|INBOX|1', new Set([msg]));

  ctx.showMessageMenu({}, { accountId: 'a1', folder: 'INBOX', uid: 1 });
  assert.ok(captured[0].some((entry) => entry && entry.label === '标为垃圾邮件'));
});

test('docked compose responsive media query aligns with 840px tablet drawer breakpoint', () => {
  const composeCss = readUi('compose-session.css');
  assert.match(composeCss, /@media\s*\(max-width:\s*840px\)/);
  assert.match(composeCss, /@media\s*\(max-width:\s*640px\)/);
});

test('reader surface spans full fluid width on wide monitors while plain prose keeps ergonomic measure', () => {
  const styleCss = readUi('style.css');
  const composeCss = readUi('compose-session.css');
  assert.doesNotMatch(styleCss, /\.mail-card[^{]*\{[^}]*max-width:/);
  assert.doesNotMatch(composeCss, /max-width:\s*820px/);
  assert.match(styleCss, /\.mail-body\s+\.plain\s*\{[^}]*max-width:\s*86ch/);
});

test('virtualized mail list disables CSS scroll anchoring to prevent wheel runaway loop', () => {
  const styleCss = readUi('style.css');
  assert.match(styleCss, /\.rows\s*\{[^}]*overflow-anchor:\s*none;/);
});

test('dark-mode HTML mail and quote iframes isolate color-scheme: light, slim scrollbars, and neutralize dark media queries', () => {
  const styleCss = readUi('style.css');
  assert.match(styleCss, /\.mail-body\s+iframe\s*\{[^}]*color-scheme:\s*light;/);
  assert.match(styleCss, /#compose-quote-frame\s*\{[^}]*color-scheme:\s*light;/);

  const quoteMod = require('../ui/compose-quote.js');
  const cleanedCss = quoteMod.sanitizeCss('@media (prefers-color-scheme: dark) { p { color: #fff; } } @media (max-width: 600px) { p { font-size: 14px; } }');
  assert.doesNotMatch(cleanedCss, /prefers-color-scheme\s*:\s*dark/i);
  assert.match(cleanedCss, /max-width:\s*600px/);

  const preview = quoteMod.previewDocument({ html: '<style>@media (prefers-color-scheme: dark){p{color:#fff}}</style><p>Hello</p>' });
  assert.match(preview, /<meta name="color-scheme" content="light only">/);
  assert.match(preview, /:root\{color-scheme:light only\}/);
  assert.match(preview, /padding:12px 14px/);
  assert.match(preview, /::-webkit-scrollbar/);
  assert.doesNotMatch(preview, /\(prefers-color-scheme:\s*dark\)\{p\{color:#fff\}\}/i);

  const appJs = readUi('app.js');
  assert.match(appJs, /<meta name="color-scheme" content="light only">/);
  assert.match(appJs, /:root\{color-scheme:light only\}/);
});

test('toast lifts above lightboxes/previews and avoids compose-dock and send-buffer-stack collisions', () => {
  const styleCss = readUi('style.css');
  const prodCss = readUi('productivity.css');
  assert.match(styleCss, /\.toast\s*\{[^}]*z-index:\s*1400;/);
  assert.match(styleCss, /body:has\(\.compose-dock:not\(\[hidden\]\)\)\s+\.toast/);
  assert.match(styleCss, /body:has\(#send-buffer-stack:not\(:empty\)\)\s+\.toast/);
  assert.match(prodCss, /@media\s*\(max-width:\s*1040px\)[\s\S]*body\.rail-collapsed:has\(>\s*#compose-host\.is-docked:not\(\[hidden\]\)\)\s+\.send-buffer-stack/);
  assert.match(prodCss, /\.send-buffer-item\s*\{[^}]*flex-wrap:\s*wrap;/);
});

test('settings-nav uses static flow without negative margins and responsive insets protect macOS/Windows chrome', () => {
  const styleCss = readUi('style.css');
  const navBlock = styleCss.match(/\.settings-nav\s*\{([^}]*)\}/);
  assert.ok(navBlock);
  assert.match(navBlock[1], /flex:\s*none;/);
  assert.match(navBlock[1], /position:\s*static;/);
  assert.match(navBlock[1], /margin:\s*0;/);
  assert.doesNotMatch(navBlock[1], /-\d+px/);

  assert.match(styleCss, /\.toolbar\s*\{[^}]*overflow-x:\s*auto;\s*scrollbar-width:\s*none;/);
  assert.match(styleCss, /\.toolbar::-webkit-scrollbar\s*\{\s*display:\s*none;\s*\}/);
  assert.match(styleCss, /\.tb-btn\s*\{[^}]*flex:\s*none;/);
  assert.match(styleCss, /@media\s*\(max-width:\s*840px\)[\s\S]*\.list-head,\s*body\.rail-collapsed\s+\.list-head\s*\{\s*padding-left:\s*calc\(var\(--window-controls-inset\)\s*\+\s*var\(--app-menu-inset\)\s*\+\s*12px\);/);
  assert.match(styleCss, /@media\s*\(max-width:\s*640px\)[\s\S]*\.toolbar\s*\{\s*padding:\s*0\s+12px\s+0\s+calc\(var\(--window-controls-inset\)\s*\+\s*var\(--app-menu-inset\)\s*\+\s*12px\);/);
  assert.match(styleCss, /\.app\.is-welcome\s+\.list-splitter/);
  assert.doesNotMatch(styleCss, /\.row:focus-within\s+\.row-actions/);
  assert.match(styleCss, /--danger-text:\s*#b91c1c;/);
  assert.match(styleCss, /--danger-text:\s*#f87171;/);
});

test('docked quick-reply expands height when headers/picker/confirm open and scopes 210px cap away from nested compose-body', () => {
  const composeCss = readUi('compose-session.css');
  assert.match(composeCss, /#compose-host\s+\.compose-content\s*>\s*\.compose-body,\s*[\r\n]+#compose-host\s+\.compose-sheet\s+\.compose-editor\s*\{[^}]*max-height:\s*210px;/);
  assert.match(composeCss, /#compose-host\s+\.compose-sheet\s+\.compose-editor\s+\.compose-body\s*\{[^}]*max-height:\s*none;/);
  assert.match(composeCss, /\.inline-headers-open[\s\S]*max-height:\s*min\(74vh,\s*calc\(100vh\s*-\s*80px\)\)/);
});

test('clampListWidth reserves sidebar + 460px reader space and caps at 600px', () => {
  const ctx = loadAppContext({ innerWidth: 1366 });
  ctx.S.ui = { listWidth: 900, collapsed: false };
  assert.equal(ctx.clampListWidth(900), 600);
  ctx.window.innerWidth = 1093;
  assert.equal(ctx.clampListWidth(900), 381);
  ctx.window.innerWidth = 960;
  assert.equal(ctx.clampListWidth(900), 280);
  ctx.S.ui.collapsed = true;
  assert.equal(ctx.clampListWidth(900), 500);
});

test('renderProductivityList yields to S.searching and disposes mounted attachmentCenter for clean remount', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  let disposed = 0;
  ctx.S.folder = '__attachments';
  ctx.S.searching = true;
  ctx.setAttachmentCenter({ dispose() { disposed++; } }, '["all",[]]');
  assert.equal(ctx.renderProductivityList(), false);
  assert.equal(disposed, 1);
  assert.equal(ctx.getAttachmentCenter().center, null);
  assert.equal(ctx.getAttachmentCenter().scope, '');
});

test('fitMailFrame shrinks when body reflows shorter and latches overflowY=auto when scrollH + hbar > 8000', () => {
  const ctx = loadAppContext({ innerWidth: 1440 });
  const de = { style: { overflowY: '' }, scrollHeight: 2600, clientHeight: 2600, scrollWidth: 600, clientWidth: 600 };
  const body = { scrollHeight: 2600, offsetHeight: 2600 };
  const frame = { style: { height: '200px' }, clientWidth: 600, clientHeight: 2600 };
  const doc = { documentElement: de, body, defaultView: { innerHeight: 2600 } };
  ctx.fitMailFrame(frame, doc);
  assert.equal(frame.style.height, '2600px');

  frame.clientWidth = 1000;
  body.scrollHeight = 1200;
  body.offsetHeight = 1200;
  ctx.fitMailFrame(frame, doc);
  assert.equal(frame.style.height, '1200px');
  assert.equal(de.style.overflowY, 'hidden');

  frame.clientWidth = 700;
  de.scrollWidth = 1200;
  de.clientWidth = 700;
  de.clientHeight = 7983;
  doc.defaultView.innerHeight = 8000;
  body.scrollHeight = 7992;
  body.offsetHeight = 7992;
  de.scrollHeight = 7992;
  ctx.fitMailFrame(frame, doc);
  assert.equal(de.style.overflowY, 'auto');
  assert.equal(frame.style.height, '8000px');
});

test('spaceScrollPlan clamps page size to docked compose top and spaceBackwardPlan pages up stopping at top', () => {
  const nav = require('../ui/reader-nav.js');
  const fwd = nav.spaceScrollPlan({
    outer: { scrollTop: 0, clientHeight: 800, scrollHeight: 2400 },
    inner: null,
    viewportTop: 52,
    viewportBottom: 452,
  });
  assert.deepEqual(fwd, { target: 'outer', top: 360 });

  const backInner = nav.spaceBackwardPlan({
    outer: { scrollTop: 100, clientHeight: 600, scrollHeight: 8200 },
    inner: { scrollTop: 500, clientHeight: 8000, scrollHeight: 12000 },
    frameTop: 52,
    frameBottom: 652,
    viewportTop: 52,
    viewportBottom: 652,
  });
  assert.deepEqual(backInner, { target: 'inner', top: -500 });

  const atTop = nav.spaceBackwardPlan({
    outer: { scrollTop: 0, clientHeight: 600, scrollHeight: 1200 },
    inner: { scrollTop: 0, clientHeight: 800, scrollHeight: 800 },
    viewportTop: 52,
    viewportBottom: 652,
  });
  assert.equal(atTop, null);
});

test('syncSettingsNavActive toggles active + aria-current and requestOverlayClose hides unsaved confirm on 2nd press without discarding', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  const b1 = makeNode({ dataset: { settingsJump: 'settings-sec-general' }, removeAttribute(k) { this.setAttribute(k, ''); } });
  const b2 = makeNode({ dataset: { settingsJump: 'settings-sec-notify' }, removeAttribute(k) { this.setAttribute(k, ''); } });
  const stayBtn = makeNode();
  const confirmBox = makeNode({ hidden: true, querySelector: (sel) => (sel === '[data-action="settings-stay"]' ? stayBtn : null) });
  ctx.overlay.innerHTML = '<div class="sheet">settings</div>';
  ctx.overlay.querySelector = (sel) => {
    if (sel === '.settings-unsaved-confirm') return confirmBox;
    if (sel === '[data-dirty="true"]') return makeNode();
    return null;
  };
  ctx.overlay.querySelectorAll = (sel) => {
    if (sel === '.settings-nav-btn[data-settings-jump]') return [b1, b2];
    if (sel.includes('.signature-form')) return [makeNode({ dataset: { dirty: 'true' } })];
    return [];
  };

  ctx.syncSettingsNavActive(ctx.overlay, 'settings-sec-notify');
  assert.equal(b1.classList.contains('active'), false);
  assert.equal(b2.classList.contains('active'), true);
  assert.equal(b2.getAttribute('aria-current'), 'true');

  ctx.requestOverlayClose();
  assert.equal(confirmBox.hidden, false);
  assert.equal(stayBtn.focused, 1);
  assert.notEqual(ctx.overlay.innerHTML, '');

  ctx.requestOverlayClose();
  assert.equal(confirmBox.hidden, true);
  assert.notEqual(ctx.overlay.innerHTML, '', '2nd Escape/scrim must not silently discard unsaved settings');
});

test('nativeMenuStates disables actions while MailImageLightbox or AttachmentPreview is open', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  ctx.S.accounts = [{ id: 'a1', email: 'a@example.test', kind: 'gmail' }];
  ctx.window.MailImageLightbox = { isOpen: () => true };
  assert.equal(ctx.nativeMenuStates().find((s) => s.id === 'compose')?.enabled, false);

  ctx.window.MailImageLightbox = { isOpen: () => false };
  ctx.window.MailBeaconAttachments = { previewActive: () => true };
  assert.equal(ctx.nativeMenuStates().find((s) => s.id === 'compose')?.enabled, false);
});

test('recipient feedback handles Chinese semicolons and quoted commas without bogus invalid chips while focused', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  const box = makeNode({ hidden: true });
  const input = makeNode({ id: 'c-to', value: 'alice@example.com；bob', removeAttribute() {} });
  const sheet = makeNode({
    querySelector: (sel) => (sel === '[data-recipient-chips="c-to"]' ? box : null),
  });
  ctx.S.accounts = [{ id: 'a1', email: 'me@example.test' }];
  ctx.document.activeElement = input;
  ctx.renderRecipientFieldFeedback(sheet, input, { forceComplete: false });
  assert.match(box.innerHTML, /alice@example\.com/);
  assert.doesNotMatch(box.innerHTML, /is-invalid/);

  const input2 = makeNode({ id: 'c-to', value: '"Smith, John" <j@x.com>', removeAttribute() {} });
  ctx.document.activeElement = input2;
  ctx.renderRecipientFieldFeedback(sheet, input2, { forceComplete: false });
  assert.equal(box.innerHTML, '', 'focused quoted-comma address must not split into bogus invalid chip');
});

test('dark-mode media filter preserves not-dark/light/mixed branches, handles <style media>, CSS escapes, and linear-time malformed @media', () => {
  const quoteMod = require('../ui/compose-quote.js');

  // 1. Preserves negated dark queries (`not all and (prefers-color-scheme: dark)` / `not (prefers-color-scheme: dark)`)
  const notAll = quoteMod.sanitizeCss('@media not all and (prefers-color-scheme: dark) { p { color: #111; } }');
  assert.match(notAll, /@media not all and \(prefers-color-scheme: dark\)/i);
  assert.match(notAll, /color:\s*#111/);

  // 2. Narrows mixed comma list and MQ4 `or` branches instead of dropping non-dark rules
  const mixedComma = quoteMod.sanitizeCss('@media (prefers-color-scheme: dark), (max-width: 600px) { p { font-size: 14px; } }');
  assert.doesNotMatch(mixedComma, /prefers-color-scheme/i);
  assert.match(mixedComma, /@media \(max-width: 600px\)/);
  assert.match(mixedComma, /font-size:\s*14px/);

  const mixedOr = quoteMod.sanitizeCss('@media ((prefers-color-scheme: dark) or (max-width: 480px)) { p { margin: 0; } }');
  assert.doesNotMatch(mixedOr, /prefers-color-scheme/i);
  assert.match(mixedOr, /@media \(max-width: 480px\)/);

  // 3. Handles <style media="..."> attributes in HTML neutralization
  const html = [
    '<style media="(prefers-color-scheme: dark)">p{color:#fff}</style>',
    '<style media="(prefers-color-scheme: dark), (max-width: 600px)">p{line-height:1.4}</style>',
    '<style media="not all and (prefers-color-scheme: dark)">p{color:#222}</style>',
    '<style>.x-\\[\\"a\\"\\]{color:red}@media (prefers-color-scheme: dark){.y-\\[\\{\\] p{color:#fff}}.keep{color:#333}</style>',
  ].join('');
  const neutralized = quoteMod.neutralizeDarkColorSchemeMedia(html);
  assert.doesNotMatch(neutralized, /color:#fff/);
  assert.match(neutralized, /<style media="\(max-width: 600px\)">p\{line-height:1\.4\}<\/style>/);
  assert.match(neutralized, /<style media="not all and \(prefers-color-scheme: dark\)">p\{color:#222\}<\/style>/);
  assert.match(neutralized, /\.keep\{color:#333\}/);

  // 4. Linear-time safety on malformed unclosed @media preludes
  const pathological = '@media ('.repeat(10000) + ' @media (prefers-color-scheme: dark){p{color:#fff}}';
  const t0 = Date.now();
  quoteMod.stripDarkColorSchemeMediaCss(pathological);
  assert.ok(Date.now() - t0 < 500, 'malformed unclosed @media preludes must finish in linear time');
});

test('all error text rules use --danger-text (zero unmigrated dark-mode low-contrast color: var(--danger)) and lightbox zoom stays nowrap', () => {
  const styleCss = readUi('style.css');
  for (const selector of [
    /\.acct-row\s+\.meta\s+\.s\.err\s*\{\s*color:\s*var\(--danger-text\);/,
    /\.account-bulk-summary\.err\s*\{\s*color:\s*var\(--danger-text\);/,
    /\.prefs-status\.err\s*\{\s*color:\s*var\(--danger-text\);/,
    /\.account-notify\s+\.hint\.err\s*\{\s*color:\s*var\(--danger-text\);/,
    /\.bulk-actions\s+\[data-action="bulk-trash"\]:hover:not\(:disabled\)\s*\{[^}]*color:\s*var\(--danger-text\);/,
    /\.image-lightbox-zoom\s*\{[^}]*white-space:\s*nowrap;/,
  ]) {
    assert.match(styleCss, selector);
  }
});

test('requestOverlayClose 2nd Escape restores focus inside Settings sheet instead of dropping to body', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  const stayBtn = makeNode();
  const dirtyInput = makeNode();
  const dirtyForm = makeNode({
    dataset: { dirty: 'true' },
    querySelector: (sel) => (sel.includes('textarea') ? dirtyInput : null),
  });
  const confirmBox = makeNode({
    hidden: true,
    querySelector: (sel) => (sel === '[data-action="settings-stay"]' ? stayBtn : null),
  });
  ctx.overlay.innerHTML = '<div class="sheet">settings</div>';
  ctx.overlay.querySelector = (sel) => (sel === '.settings-unsaved-confirm' ? confirmBox : null);
  ctx.overlay.querySelectorAll = (sel) => (sel.includes('.signature-form') ? [dirtyForm] : []);

  ctx.requestOverlayClose();
  assert.equal(confirmBox.hidden, false);
  ctx.requestOverlayClose();
  assert.equal(confirmBox.hidden, true);
  assert.equal(dirtyInput.focused, 1, '2nd Escape restores focus into the dirty Settings control');
});



test('sidebar peer hierarchy removes .is-sub completely and renders .side-sub-sep only for single-account secondary mailboxes', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  ctx.S.accounts = [
    { id: 'a1', kind: 'gmail', name: 'Work', email: 'work@gmail.com', receiveProtocol: 'imap' },
  ];
  ctx.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Drafts', name: '草稿', role: 'drafts' },
    { path: 'Sent', name: '已发送', role: 'sent' },
    { path: '[Gmail]/All Mail', name: '所有邮件', role: 'all' },
    { path: 'Trash', name: '已删除', role: 'trash' },
  ];

  // All-Accounts mode: zero .is-sub, zero .side-sub-sep, omits orphaned empty folders section
  ctx.S.acct = 'all';
  ctx.S.folder = 'INBOX';
  ctx.renderSidebar();
  const allHtml = ctx.sidebar.innerHTML;
  assert.doesNotMatch(allHtml, /\bis-sub\b/);
  assert.doesNotMatch(allHtml, /side-sub-sep/);
  assert.match(allHtml, /data-side-section="accounts"/);
  assert.doesNotMatch(allHtml, /data-side-section="folders"/);

  // Single-Account mode with secondary system folders: zero .is-sub, folders section present, one .side-sub-sep between primary & secondary
  ctx.S.acct = 'a1';
  ctx.renderSidebar();
  const singleHtml = ctx.sidebar.innerHTML;
  assert.doesNotMatch(singleHtml, /\bis-sub\b/);
  assert.match(singleHtml, /data-side-section="folders"/);
  const sepMatches = singleHtml.match(/class="side-sub-sep"/g) || [];
  assert.equal(sepMatches.length, 1);
  assert.ok(singleHtml.indexOf('data-go="Sent"') < singleHtml.indexOf('side-sub-sep'));
  assert.ok(singleHtml.indexOf('side-sub-sep') < singleHtml.indexOf('data-go="[Gmail]/All Mail"'));

  // Single-Account mode WITHOUT secondary system folders: no stray .side-sub-sep
  ctx.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Drafts', name: '草稿', role: 'drafts' },
    { path: 'Sent', name: '已发送', role: 'sent' },
  ];
  ctx.renderSidebar();
  assert.doesNotMatch(ctx.sidebar.innerHTML, /side-sub-sep/);
});


test('loadUiPrefs & saveUiPrefs sanitize collapsedSections and collapsedFolders and default all expanded', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  const plain = (v) => JSON.parse(JSON.stringify(v));
  const fresh = ctx.loadUiPrefs();
  assert.deepEqual(plain(fresh.collapsedSections), {});
  assert.deepEqual(plain(fresh.collapsedFolders), {});

  ctx.window.localStorage.setItem('mp.ui', JSON.stringify({
    listWidth: 420,
    collapsed: false,
    collapsedSections: { mail: true, productivity: 1, bogus: true, folders: false },
    collapsedFolders: {
      a1: { '工作': true, 'group:归档': 1, constructor: true, empty: false },
      prototype: { y: true },
      a2: { onlyFalse: false },
    },
  }));
  const loaded = ctx.loadUiPrefs();
  assert.equal(loaded.listWidth, 420);
  assert.deepEqual(plain(loaded.collapsedSections), { mail: true, productivity: true });
  assert.deepEqual(plain(loaded.collapsedFolders), { a1: { '工作': true, 'group:归档': true } });
  assert.equal(Object.prototype.hasOwnProperty.call(loaded.collapsedFolders, '__proto__'), false);
  assert.equal(Object.prototype.hasOwnProperty.call(loaded.collapsedFolders, 'prototype'), false);

  ctx.S.ui = {
    listWidth: 440,
    collapsed: false,
    collapsedSections: { saved: true, invalid: true },
    collapsedFolders: { a1: { 'group:工作': true, constructor: true } },
  };
  ctx.saveUiPrefs();
  const persisted = JSON.parse(ctx.window.localStorage.getItem('mp.ui'));
  assert.deepEqual(persisted.collapsedSections, { saved: true });
  assert.deepEqual(persisted.collapsedFolders, { a1: { 'group:工作': true } });
});

test('collapsed sidebar sections show active badge, saved view takes precedence over folder, and navigation auto-expands section + ancestors', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  ctx.stubSidebarNavOnly();
  ctx.S.accounts = [{ id: 'a1', kind: 'gmail', name: 'Work', email: 'work@gmail.com', receiveProtocol: 'imap' }];
  ctx.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: '工作', name: '工作', role: 'other' },
    { path: '工作/项目A/预算', name: '预算', role: 'other' },
  ];
  ctx.S.savedViews = [{ id: 'sv1', name: '重要合同', spec: { query: '合同', scope: 'all' } }];
  ctx.S.acct = 'a1';
  ctx.S.folder = 'INBOX';
  ctx.S.ui = {
    listWidth: 400,
    collapsed: false,
    collapsedSections: { mail: true, saved: true, folders: true },
    collapsedFolders: { a1: { '工作': true, 'group:工作/项目A': true } },
  };

  // Collapsed mail section while on INBOX marks .has-active + active label + aria-label
  ctx.renderSidebar();
  const mailHtml = ctx.sidebar.innerHTML;
  assert.match(mailHtml, /class="side-section is-first is-collapsed has-active" data-side-section="mail"/);
  assert.match(mailHtml, /title="展开「邮件」（当前：收件箱）"/);
  assert.match(mailHtml, /<span class="side-section-active-name">收件箱<\/span>/);

  // Active saved view takes precedence: saved section gets .has-active, mail section does NOT
  ctx.S.activeSavedView = 'sv1';
  ctx.renderSidebar();
  const savedActiveHtml = ctx.sidebar.innerHTML;
  assert.match(savedActiveHtml, /class="side-section is-first is-collapsed" data-side-section="mail"/);
  assert.match(savedActiveHtml, /class="side-section is-collapsed has-active" data-side-section="saved"/);
  assert.match(savedActiveHtml, /展开「智能文件夹」（当前：重要合同）/);

  // openSmartView auto-expands collapsed saved section
  ctx.S.activeSavedView = null;
  ctx.S.ui.collapsedSections.saved = true;
  ctx.openSmartView('sv1');
  assert.equal(ctx.S.ui.collapsedSections.saved, undefined);

  // goNow to deeply nested custom folder auto-expands folders section AND all ancestor folder nodes
  ctx.S.ui.collapsedSections.folders = true;
  ctx.S.ui.collapsedFolders.a1 = { '工作': true, 'group:工作/项目A': true };
  ctx.goNow('工作/项目A/预算', 'a1');
  assert.equal(ctx.S.ui.collapsedSections.folders, undefined);
  assert.equal(ctx.S.ui.collapsedFolders.a1, undefined);
});

test('motion CSS contracts define macOS tokens, reduced-motion zeroing, window-hidden pause, preserved .row-actions translateY(-50%), and clean virtual .row geometry', () => {
  const styleCss = readUi('style.css');
  assert.doesNotMatch(styleCss, /\.nav-item\.is-sub\b/, '.nav-item.is-sub must be removed');
  assert.match(styleCss, /:root\[data-platform="macos"\]\s*\{[^}]*--dur-med:\s*210ms[^}]*--press-scale:\s*0\.985/);
  assert.match(styleCss, /\.side-section-body,\s*\.folder-children\s*\{[^}]*grid-template-rows:\s*1fr/);
  assert.match(styleCss, /\.side-section\.is-collapsed\s*>\s*\.side-section-body,[\s\S]*?grid-template-rows:\s*0fr/);
  assert.match(styleCss, /\.row-actions\s*\{[^}]*transform:\s*translateY\(-50%\)\s*translateX\(4px\)/);
  assert.match(styleCss, /\.mail-row:hover\s+\.row-actions\s*\{[^}]*transform:\s*translateY\(-50%\)\s*translateX\(0\)/);
  assert.match(styleCss, /@keyframes\s+star-pop/);
  assert.match(styleCss, /@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{[\s\S]*?--dur-med:\s*0ms;[\s\S]*?--press-scale:\s*1;[\s\S]*?\.side-section-body/);
  assert.match(styleCss, /html\[data-window-hidden="true"\]\s*\*[\s\S]*?transition-duration:\s*0ms\s*!important/);

  const rowBlock = styleCss.match(/(?:^|\n)\.row\s*\{([^}]*)\}/);
  assert.ok(rowBlock);
  assert.match(rowBlock[1], /height:\s*66px/);
  assert.match(rowBlock[1], /box-sizing:\s*border-box/);
  assert.doesNotMatch(rowBlock[1], /animation:|transform:/);
});


test('collapsedFolders uses null-prototype maps + hasOwn so folders named toString/constructor/__proto__ never lock collapsed, and missing MailBeaconSidebarTree falls back cleanly', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  ctx.stubSidebarNavOnly();
  ctx.S.accounts = [{ id: 'a1', kind: 'gmail', name: 'Work', email: 'work@gmail.com', receiveProtocol: 'imap' }];
  ctx.S.acct = 'a1';
  ctx.S.folder = 'INBOX';
  ctx.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Work', name: 'Work', role: 'other' },
    { path: 'Work/Sub', name: 'Sub', role: 'other' },
    { path: 'toString', name: 'toString', role: 'other' },
    { path: 'toString/Child', name: 'Child', role: 'other' },
    { path: 'constructor', name: 'constructor', role: 'other' },
    { path: 'constructor/Child', name: 'Child', role: 'other' },
    { path: '__proto__', name: '__proto__', role: 'other' },
    { path: '__proto__/Child', name: 'Child', role: 'other' },
    { path: 'valueOf', name: 'valueOf', role: 'other' },
    { path: 'valueOf/Child', name: 'Child', role: 'other' },
  ];

  // Even if a plain {} (inheriting Object.prototype) is injected into S.ui.collapsedFolders:
  ctx.S.ui = { listWidth: 400, collapsed: false, collapsedSections: {}, collapsedFolders: { a1: { Work: true } } };
  ctx.renderSidebar();
  const html = ctx.sidebar.innerHTML;
  assert.match(html, /class="folder-tree-node is-collapsed" data-folder-node="Work"/);
  for (const protoName of ['toString', 'constructor', '__proto__', 'valueOf']) {
    assert.match(html, new RegExp(`class="folder-tree-node" data-folder-node="${protoName}"`), `${protoName} must NOT inherit collapsed state from Object.prototype`);
  }

  // Real folder named toString can be collapsed, expanded, and auto-expanded via revealActiveNav
  ctx.toggleFolderNode('toString');
  assert.equal(ctx.S.ui.collapsedFolders.a1.toString, true);
  ctx.revealActiveNav({ acct: 'a1', folder: 'toString/Child', savedViewId: null });
  assert.equal(Object.prototype.hasOwnProperty.call(ctx.S.ui.collapsedFolders.a1, 'toString'), false);

  // Sanitized maps from loadUiPrefs have null prototypes
  const prefs = ctx.loadUiPrefs();
  assert.equal(Object.getPrototypeOf(prefs.collapsedSections), null);
  assert.equal(Object.getPrototypeOf(prefs.collapsedFolders), null);

  // Missing window.MailBeaconSidebarTree falls back cleanly to flat .nav-item list without throwing
  const savedTreeMod = ctx.window.MailBeaconSidebarTree;
  try {
    ctx.window.MailBeaconSidebarTree = undefined;
    ctx.renderSidebar();
    assert.match(ctx.sidebar.innerHTML, /data-go="Work"/);
    assert.doesNotMatch(ctx.sidebar.innerHTML, /folder-tree-node/);
  } finally {
    ctx.window.MailBeaconSidebarTree = savedTreeMod;
  }
});

test('pendingStarPopKey is strictly one-shot and clears unconditionally on error, un-star, or non-selected message', async () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  ctx.S.accounts = [{ id: 'a1', kind: 'gmail', name: 'Work', email: 'work@gmail.com', receiveProtocol: 'imap' }];
  const m1 = { accountId: 'a1', folder: 'INBOX', uid: 101, fromName: 'Alice', fromAddr: 'a@x.com', subject: 'Hello', date: 1000, seen: true, flagged: false };
  const m2 = { accountId: 'a1', folder: 'INBOX', uid: 102, fromName: 'Bob', fromAddr: 'b@x.com', subject: 'World', date: 1001, seen: true, flagged: false };
  ctx.S.acct = 'a1';
  ctx.S.folder = 'INBOX';
  ctx.S.lists.set('a1|INBOX', [m1, m2]);
  ctx.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 101 };
  ctx.S.msg = { uid: 101, subject: 'Hello', from: { name: 'Alice', addr: 'a@x.com' }, to: [], cc: [], date: 1000, text: 'body', attachments: [] };

  let starBtn = makeNode();
  const origQuery = ctx.reader.querySelector;
  ctx.reader.querySelector = (sel) => (sel === '.star-btn' ? starBtn : origQuery(sel));

  // 1. Starring a non-selected message never arms pendingStarPopKey
  ctx.setRunMailOperation(async () => {
    assert.equal(ctx.getPendingStarPopKey(), null);
    m2.flagged = true;
    return true;
  });
  await ctx.setFlag(m2, 'flagged', true);
  assert.equal(ctx.getPendingStarPopKey(), null);

  // 2. Starring the selected message arms pendingStarPopKey and renderReader consumes it once
  ctx.setRunMailOperation(async () => {
    assert.equal(ctx.getPendingStarPopKey(), 'a1|INBOX|101');
    m1.flagged = true;
    ctx.renderReader();
    return true;
  });
  await ctx.setFlag(m1, 'flagged', true);
  assert.equal(starBtn.classList.contains('is-popping'), true, 'star-pop fires on star ON');
  assert.equal(ctx.getPendingStarPopKey(), null, 'pendingStarPopKey consumed once');

  // Re-rendering does NOT replay star-pop
  starBtn = makeNode();
  ctx.S.msg = { ...ctx.S.msg, text: 'updated' };
  ctx.renderReader();
  assert.equal(starBtn.classList.contains('is-popping'), false, 'subsequent renderReader must not replay star-pop');

  // 3. Un-starring never arms pendingStarPopKey
  ctx.setRunMailOperation(async () => {
    assert.equal(ctx.getPendingStarPopKey(), null);
    m1.flagged = false;
    return true;
  });
  await ctx.setFlag(m1, 'flagged', false);
  assert.equal(ctx.getPendingStarPopKey(), null);

  // 4. Error/throw during runMailOperation or skipped render unconditionally clears pendingStarPopKey in finally
  ctx.setRunMailOperation(async () => {
    assert.equal(ctx.getPendingStarPopKey(), 'a1|INBOX|101');
    throw new Error('network error');
  });
  await assert.rejects(() => ctx.setFlag(m1, 'flagged', true), /network error/);
  assert.equal(ctx.getPendingStarPopKey(), null, 'pendingStarPopKey must not leak after rejection');
});

function createMiniDomElement(tagName = 'div', attrs = {}, ownerDoc = null) {
  const decode = (s) => String(s).replace(/&(amp|lt|gt|quot|#39);/g, (_, e) => ({ amp: '&', lt: '<', gt: '>', quot: '"', '#39': "'" })[e]);
  const attrMap = new Map(Object.entries(attrs).map(([k, v]) => [k, String(v)]));
  const classSet = new Set((attrMap.get('class') || '').split(/\s+/).filter(Boolean));
  const dataset = {};
  for (const [k, v] of attrMap.entries()) {
    if (k.startsWith('data-')) dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = v;
  }
  const el = {
    nodeType: 1,
    tagName: String(tagName).toUpperCase(),
    id: attrMap.get('id') || '',
    ownerDocument: ownerDoc,
    parentElement: null,
    children: [],
    dataset,
    disabled: attrMap.has('disabled'),
    hidden: attrMap.has('hidden'),
    scrollTop: 0,
    clientHeight: 600,
    style: { setProperty() {}, removeProperty() {} },
    innerHTMLWrites: 0,
    focused: 0,
    focus() { this.focused++; },
    addEventListener() {},
    classList: {
      add: (...ns) => ns.forEach((n) => n && classSet.add(n)),
      remove: (...ns) => ns.forEach((n) => classSet.delete(n)),
      contains: (n) => classSet.has(n),
      toggle: (n, force) => {
        const next = force === undefined ? !classSet.has(n) : !!force;
        if (next) classSet.add(n);
        else classSet.delete(n);
        return next;
      },
    },
    get className() { return [...classSet].join(' '); },
    set className(v) {
      classSet.clear();
      for (const n of String(v || '').split(/\s+/).filter(Boolean)) classSet.add(n);
      attrMap.set('class', this.className);
    },
    get firstChild() { return this.children[0] || null; },
    get firstElementChild() { return this.children.find((c) => c.nodeType === 1) || null; },
    get childElementCount() { return this.children.filter((c) => c.nodeType === 1).length; },
    getAttribute(k) {
      if (k === 'class') return this.className;
      if (k.startsWith('data-')) {
        const prop = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        return prop in this.dataset ? this.dataset[prop] : null;
      }
      return attrMap.has(k) ? attrMap.get(k) : null;
    },
    setAttribute(k, v) {
      const sv = String(v);
      attrMap.set(k, sv);
      if (k === 'class') this.className = sv;
      if (k === 'id') this.id = sv;
      if (k.startsWith('data-')) this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = sv;
    },
    removeAttribute(k) {
      attrMap.delete(k);
      if (k.startsWith('data-')) delete this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())];
    },
    appendChild(child) {
      if (child.parentElement) child.remove();
      child.parentElement = this;
      this.children.push(child);
      return child;
    },
    insertBefore(child, ref) {
      if (child.parentElement) child.remove();
      child.parentElement = this;
      const idx = ref ? this.children.indexOf(ref) : -1;
      if (idx >= 0) this.children.splice(idx, 0, child);
      else this.children.push(child);
      return child;
    },
    remove() {
      if (!this.parentElement) return;
      this.parentElement.children = this.parentElement.children.filter((c) => c !== this);
      this.parentElement = null;
    },
    matches(sel) {
      return sel.split(',').some((raw) => {
        const part = raw.trim();
        if (!part) return false;
        const chunks = part.split(/\s+/);
        const leaf = chunks[chunks.length - 1];
        const okLeaf = (node, s) => {
          const tokens = s.match(/(:not\([^)]+\)|:[\w-]+|#[\w-]+|\.[\w-]+|\[[^\]]+\]|[a-zA-Z][\w-]*)/g) || [];
          return tokens.every((tok) => {
            if (tok.startsWith(':not(') && tok.endsWith(')')) return !okLeaf(node, tok.slice(5, -1));
            if (tok === ':disabled') return !!node.disabled;
            if (tok.startsWith('#')) return node.id === tok.slice(1);
            if (tok.startsWith('.')) return node.classList.contains(tok.slice(1));
            if (tok.startsWith('[')) {
              const m = tok.match(/^\[([\w-]+)(?:=["']([^"']*)["'])?\]$/);
              if (!m) return false;
              const val = node.getAttribute(m[1]);
              return m[2] === undefined ? val !== null : val === m[2];
            }
            return node.tagName === tok.toUpperCase();
          });
        };
        if (!okLeaf(this, leaf)) return false;
        let cur = this.parentElement;
        for (let i = chunks.length - 2; i >= 0; i--) {
          while (cur && !okLeaf(cur, chunks[i])) cur = cur.parentElement;
          if (!cur) return false;
          cur = cur.parentElement;
        }
        return true;
      });
    },
    closest(sel) {
      let cur = this;
      while (cur) {
        if (cur.nodeType === 1 && cur.matches(sel)) return cur;
        cur = cur.parentElement;
      }
      return null;
    },
    querySelectorAll(sel) {
      const out = [];
      const walk = (node) => {
        for (const c of node.children) {
          if (c.nodeType !== 1) continue;
          if (c.matches(sel)) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    },
    querySelector(sel) { return this.querySelectorAll(sel)[0] || null; },
    insertAdjacentHTML(pos, html) {
      const tmp = createMiniDomElement('div', {}, this.ownerDocument);
      tmp.innerHTML = html;
      if (pos === 'beforeend') {
        for (const c of [...tmp.children]) this.appendChild(c);
      }
    },
    _text: undefined,
    _html: '',
    get textContent() {
      if (this._text !== undefined) return this._text;
      return this.children.map((c) => (c.nodeType === 3 ? c.textContent : c.textContent)).join('');
    },
    set textContent(v) {
      this._text = String(v ?? '');
      this.children = [];
    },
    get innerHTML() { return this._html; },
    set innerHTML(html) {
      this.innerHTMLWrites++;
      const str = String(html ?? '');
      this._html = str;
      this._text = undefined;
      this.children = [];
      const stack = [this];
      const voids = new Set(['input', 'img', 'br', 'hr', 'meta', 'link', 'path', 'circle', 'line', 'polyline', 'rect', 'polygon']);
      for (const m of str.matchAll(/<\/?([a-zA-Z][\w-]*)([^>]*)>|([^<]+)/g)) {
        if (m[3]) {
          stack[stack.length - 1].children.push({ nodeType: 3, textContent: decode(m[3]), parentElement: stack[stack.length - 1], remove() {} });
        } else if (m[0].startsWith('</')) {
          if (stack.length > 1) stack.pop();
        } else {
          const tag = m[1].toLowerCase();
          const a = {};
          for (const am of m[2].matchAll(/([\w:-]+)(?:="([^"]*)")?/g)) a[am[1]] = decode(am[2] ?? '');
          const child = createMiniDomElement(tag, a, this.ownerDocument);
          stack[stack.length - 1].appendChild(child);
          if (!m[0].endsWith('/>') && !voids.has(tag)) stack.push(child);
        }
      }
    },
  };
  return el;
}

test('renderList patches selection, unread/unreadMeta, in-flight flags, and checking state in place without destroying .rows or .row nodes', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  const liveList = createMiniDomElement('section', { id: 'list' }, ctx.document);
  const origQuery = ctx.document.querySelector.bind(ctx.document);
  ctx.document.querySelector = (sel) => (sel === '#list' ? liveList : origQuery(sel));
  ctx.document.createElement = (tag) => createMiniDomElement(tag, {}, ctx.document);

  ctx.S.accounts = [{ id: 'a1', kind: 'gmail', name: 'Work', email: 'work@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  ctx.S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Archive', name: '归档', role: 'archive' },
    { path: 'Trash', name: '已删除', role: 'trash' },
  ];
  ctx.S.acct = 'a1';
  ctx.S.folder = 'INBOX';
  ctx.S.live.a1 = { state: 'online', unread: 2 };
  const m1 = { accountId: 'a1', receiveEpoch: 1, uidValidity: 1, folder: 'INBOX', uid: 101, fromName: 'Alice', fromAddr: 'a@x.com', subject: 'Unread One', date: 1764580000000, seen: false, flagged: false, attachment: false };
  const m2 = { accountId: 'a1', receiveEpoch: 1, uidValidity: 1, folder: 'INBOX', uid: 102, fromName: 'Bob', fromAddr: 'b@x.com', subject: 'Unread Two', date: 1764570000000, seen: false, flagged: false, attachment: false };
  ctx.S.lists.set('a1|INBOX', [m1, m2]);

  // Initial full render
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  const rowsEl = liveList.querySelector('.rows');
  const mailRow0 = liveList.querySelectorAll('.mail-row')[0];
  const rowBtn0 = mailRow0.querySelector('.row[data-open]');
  const actions0 = rowBtn0.querySelector('.row-actions');
  const seenBtn0 = actions0.querySelector('[data-row-action="toggle-seen"]');
  const flagBtn0 = actions0.querySelector('[data-row-action="toggle-flagged"]');
  const rowBtn1 = liveList.querySelectorAll('.mail-row')[1].querySelector('.row[data-open]');
  assert.equal(liveList.querySelector('.list-unread-meta')?.textContent, '2 未读');
  assert.equal(rowBtn0.classList.contains('unread'), true);
  assert.ok(rowBtn0.querySelector('.unread-dot'));

  // 1. Selection change keeps exact same .rows, .mail-row, .row, and .row-actions nodes
  ctx.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 101 };
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1, 'selection change must not rebuild #list');
  assert.equal(liveList.querySelector('.rows'), rowsEl);
  assert.equal(liveList.querySelectorAll('.mail-row')[0], mailRow0);
  assert.equal(liveList.querySelectorAll('.mail-row')[0].querySelector('.row[data-open]'), rowBtn0);
  assert.equal(rowBtn0.querySelector('.row-actions'), actions0);
  assert.equal(rowBtn0.classList.contains('sel'), true);
  assert.equal(rowBtn1.classList.contains('sel'), false);

  // 2. Unread -> read transition + unreadMeta decrement patches in place
  m1.seen = true;
  ctx.S.live.a1.unread = 1;
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1, 'seen + unreadMeta update must patch in place');
  assert.equal(liveList.querySelector('.rows'), rowsEl);
  assert.equal(rowBtn0.querySelector('.row-actions'), actions0);
  assert.equal(actions0.querySelector('[data-row-action="toggle-seen"]'), seenBtn0);
  assert.equal(rowBtn0.classList.contains('unread'), false);
  assert.equal(rowBtn0.querySelector('.unread-dot'), null);
  assert.equal(seenBtn0.dataset.rowTargetSeen, '0');
  assert.equal(seenBtn0.getAttribute('title'), '标为未读');
  assert.equal(liveList.querySelector('.list-unread-meta')?.textContent, '1 未读');

  // Last unread cleared removes .list-unread-meta cleanly in place
  m2.seen = true;
  ctx.S.live.a1.unread = 0;
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  assert.equal(liveList.querySelector('.list-unread-meta'), null);

  // Re-marking unread re-inserts .unread-dot and .list-unread-meta in place
  m1.seen = false;
  ctx.S.live.a1.unread = 1;
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  assert.equal(rowBtn0.classList.contains('unread'), true);
  assert.ok(rowBtn0.querySelector('.unread-dot'));
  assert.equal(liveList.querySelector('.list-unread-meta')?.textContent, '1 未读');

  // 3. In-flight flag toggle keeps .row-actions alive (no .is-moving hover drop) & sets aria-disabled
  const sk1 = ctx.window.MailBeaconSelection.key(m1);
  ctx.S.moving.add('a1|INBOX|101');
  ctx.S.flagOperations.set(sk1, { action: 'flagged', value: true, operationId: 'op-1' });
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1, 'in-flight flag toggle must patch in place');
  assert.equal(mailRow0.classList.contains('is-moving'), false, 'flag op must not dim row or drop pointer-events via .is-moving');
  assert.equal(rowBtn0.querySelector('.row-actions'), actions0);
  assert.equal(actions0.querySelector('[data-row-action="toggle-flagged"]'), flagBtn0);
  assert.equal(flagBtn0.classList.contains('on'), true);
  assert.equal(flagBtn0.getAttribute('aria-disabled'), 'true');
  assert.equal(flagBtn0.dataset.rowTargetFlagged, '0');
  assert.ok(rowBtn0.querySelector('.date .flag-saving'));

  // Confirmed flag completion clears aria-disabled & spinner in place
  ctx.S.moving.delete('a1|INBOX|101');
  ctx.S.flagOperations.delete(sk1);
  m1.flagged = true;
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  assert.equal(flagBtn0.getAttribute('aria-disabled'), null);
  assert.equal(flagBtn0.classList.contains('on'), true);
  assert.equal(rowBtn0.querySelector('.date .flag-saving'), null);
  assert.ok(rowBtn0.querySelector('.date .star'));

  // 4. Background loading & checking toggles patch buttons in place without tearing down .rows
  ctx.S.checking = true;
  ctx.S.loading.add('a1|INBOX');
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  const checkBtn = liveList.querySelector('[data-action="check-mail"]');
  assert.equal(checkBtn.classList.contains('spin'), true);
  assert.equal(checkBtn.disabled, true);
  ctx.S.checking = false;
  ctx.S.loading.delete('a1|INBOX');
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  assert.equal(checkBtn.classList.contains('spin'), false);
  assert.equal(checkBtn.disabled, false);

  // 4b. Transient cached-body online validation keeps archive/trash buttons in place (no 4->2->4 width jump)
  const archiveBtn0 = actions0.querySelector('[data-row-action="archive"]');
  ctx.S.msg = { uid: 101, localOnly: true, syncing: true };
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  assert.equal(actions0.querySelector('[data-row-action="archive"]'), archiveBtn0, 'transient syncing keeps archive button node');
  assert.equal(actions0.querySelector('[data-row-action="toggle-seen"]'), seenBtn0, 'transient syncing keeps toggle-seen node');
  assert.equal(archiveBtn0.getAttribute('aria-disabled'), 'true');
  assert.equal(archiveBtn0.dataset.rowSyncing, '1');
  ctx.S.msg = { uid: 101, localOnly: false, syncing: false };
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  assert.equal(actions0.querySelector('[data-row-action="archive"]'), archiveBtn0);
  assert.equal(archiveBtn0.getAttribute('aria-disabled'), null);
  assert.equal(archiveBtn0.dataset.rowSyncing, undefined);

  // 5. CSS .thread-count reserves transparent border so .row.sel causes 0px size shift
  const styleCss = readUi('style.css');
  assert.match(styleCss, /\.thread-count\s*\{[^}]*border:\s*1px solid transparent/);
  assert.match(styleCss, /\.row\.sel\s+\.thread-count\s*\{[^}]*border-color:/);
});

test('mouse clicking a list row opens message with reveal: false while direct/keyboard openMessage defaults to reveal: true', async () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  const liveList = createMiniDomElement('section', { id: 'list' }, ctx.document);
  const liveReader = createMiniDomElement('main', { id: 'reader' }, ctx.document);
  const origQuery = ctx.document.querySelector.bind(ctx.document);
  ctx.document.querySelector = (sel) => (sel === '#list' ? liveList : sel === '#reader' ? liveReader : origQuery(sel));
  ctx.document.createElement = (tag) => createMiniDomElement(tag, {}, ctx.document);
  ctx.S.accounts = [{ id: 'a1', kind: 'gmail', name: 'Work', email: 'work@gmail.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  ctx.S.acct = 'a1';
  ctx.S.folder = 'INBOX';
  const m1 = { accountId: 'a1', receiveEpoch: 1, uidValidity: 1, folder: 'INBOX', uid: 201, fromName: 'Alice', fromAddr: 'a@x.com', subject: 'One', date: 1764580000000, seen: true, flagged: false };
  const m2 = { accountId: 'a1', receiveEpoch: 1, uidValidity: 1, folder: 'INBOX', uid: 202, fromName: 'Bob', fromAddr: 'b@x.com', subject: 'Two', date: 1764570000000, seen: true, flagged: false };
  ctx.S.lists.set('a1|INBOX', [m1, m2]);

  let revealCalls = 0;
  ctx.setRevealSelectedRow(() => { revealCalls++; });

  // Direct / keyboard openMessage defaults to reveal: true
  await ctx.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 201 });
  assert.equal(revealCalls, 1, 'direct/keyboard openMessage must call revealSelectedRow by default');

  // Mouse click handler on [data-open] passes { reveal: false }
  const openRow = createMiniDomElement('button', { class: 'row', 'data-open': 'a1|202|INBOX' }, ctx.document);
  const clickListeners = ctx.listeners.get('click') || [];
  assert.ok(clickListeners.length > 0);
  await Promise.all(clickListeners.map((fn) => fn({
    target: openRow,
    button: 0,
    detail: 1,
    metaKey: false,
    ctrlKey: false,
    shiftKey: false,
    preventDefault() {},
    stopPropagation() {},
  })));
  assert.equal(ctx.S.sel?.uid, 202, 'click handler selected clicked row');
  assert.equal(revealCalls, 1, 'mouse click on list row must NOT call revealSelectedRow');

  // Explicit reveal: false on direct openMessageNow also suppresses revealSelectedRow
  await ctx.openMessage({ accountId: 'a1', folder: 'INBOX', uid: 201 }, { reveal: false });
  assert.equal(revealCalls, 1);
});

test('accountShortLabel and account display helpers prioritize alias, escape HTML, and fall back cleanly when empty', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  ctx.S.accounts = [
    { id: 'a1', kind: 'gmail', name: 'Jarvis Li', email: 'jarvis@gmail.com', alias: '' },
    { id: 'a2', kind: 'gmail', name: 'Work Mail', email: 'work@gmail.com', alias: '  北航\t\n研究生  ' },
    { id: 'a3', kind: 'exmail', name: '李嘉文', email: 'li@company.com', alias: '   ' },
  ];

  // Empty / whitespace alias falls back 100% identically to automatic logic
  assert.equal(ctx.accountAlias(ctx.S.accounts[0]), '');
  assert.equal(ctx.accountShortLabel(ctx.S.accounts[0]), 'Jarvis');
  assert.equal(ctx.accountDisplayName(ctx.S.accounts[0]), 'Jarvis Li');
  assert.equal(ctx.accountOptionLabel(ctx.S.accounts[0]), 'jarvis@gmail.com');
  assert.equal(ctx.accountShortLabel(ctx.S.accounts[2]), '企业邮');

  // Non-empty alias takes priority directly without mutating a.name
  assert.equal(ctx.accountAlias(ctx.S.accounts[1]), '北航 研究生');
  assert.equal(ctx.accountShortLabel(ctx.S.accounts[1]), '北航 研究生');
  assert.equal(ctx.accountDisplayName(ctx.S.accounts[1]), '北航 研究生');
  assert.equal(ctx.accountOptionLabel(ctx.S.accounts[1]), '北航 研究生 · work@gmail.com');
  assert.equal(ctx.accountNavTitle(ctx.S.accounts[1]), '北航 研究生 · work@gmail.com');
  assert.equal(ctx.S.accounts[1].name, 'Work Mail');

  // Sidebar renders alias in .account-nav (all) and .account-card .name (single), keeping email intact
  ctx.S.acct = 'all';
  ctx.S.folder = 'INBOX';
  const allSidebar = ctx.buildSidebarHtml();
  assert.match(allSidebar, /data-switch="a2"[^>]*title="北航 研究生 · work@gmail\.com"[\s\S]*?<span class="label">北航 研究生<\/span>/);
  assert.match(allSidebar, /data-switch="a1"[^>]*title="jarvis@gmail\.com"[\s\S]*?<span class="label">jarvis@gmail\.com<\/span>/);

  ctx.S.acct = 'a2';
  const singleSidebar = ctx.buildSidebarHtml();
  assert.match(singleSidebar, /<div class="name">北航 研究生<\/div><div class="mail">work@gmail\.com<\/div>/);

  // Account Switcher menu provides alias + email sublabel ONLY when alias is non-empty
  let capturedMenu = null;
  ctx.setShowMenu((_anchor, entries) => { capturedMenu = entries; });
  ctx.accountMenu({});
  const e1 = capturedMenu.find((e) => e.account?.id === 'a1');
  const e2 = capturedMenu.find((e) => e.account?.id === 'a2');
  assert.equal(e1.label, 'jarvis@gmail.com');
  assert.equal(e1.sublabel, '');
  assert.equal(e2.label, '北航 研究生');
  assert.equal(e2.sublabel, 'work@gmail.com');

  // HTML escaping safety for alias
  ctx.S.accounts[1].alias = '<b>测试</b>';
  const escapedSidebar = ctx.buildSidebarHtml();
  assert.match(escapedSidebar, /&lt;b&gt;测试&lt;\/b&gt;/);
  assert.doesNotMatch(escapedSidebar, /<b>测试<\/b>/);
});

test('All-Accounts list updates .acct-tag pills in place when account alias changes without rebuilding #list', () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  const liveList = createMiniDomElement('section', { id: 'list' }, ctx.document);
  const origQuery = ctx.document.querySelector.bind(ctx.document);
  ctx.document.querySelector = (sel) => (sel === '#list' ? liveList : origQuery(sel));
  ctx.document.createElement = (tag) => createMiniDomElement(tag, {}, ctx.document);

  ctx.S.accounts = [
    { id: 'a1', kind: 'gmail', name: 'Jarvis Li', email: 'jarvis@gmail.com', alias: '', receiveEpoch: 1, receiveProtocol: 'imap' },
    { id: 'a2', kind: 'exmail', name: '李嘉文', email: 'li@company.com', alias: '', receiveEpoch: 1, receiveProtocol: 'imap' },
  ];
  ctx.S.acct = 'all';
  ctx.S.folder = 'INBOX';
  ctx.S.folders.a1 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
  ctx.S.folders.a2 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
  ctx.S.lists.set('a1|INBOX', [
    { accountId: 'a1', receiveEpoch: 1, uidValidity: 1, folder: 'INBOX', uid: 301, fromName: 'Alice', fromAddr: 'a@x.com', subject: 'From Gmail', date: 1764580000000, seen: false, flagged: false },
  ]);
  ctx.S.lists.set('a2|INBOX', [
    { accountId: 'a2', receiveEpoch: 1, uidValidity: 1, folder: 'INBOX', uid: 302, fromName: 'Bob', fromAddr: 'b@x.com', subject: 'From Exmail', date: 1764570000000, seen: true, flagged: false },
  ]);

  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  const rowsBefore = liveList.querySelector('.rows');
  const row0 = liveList.querySelectorAll('.mail-row')[0];
  const row1 = liveList.querySelectorAll('.mail-row')[1];
  assert.equal(row0.querySelector('.acct-tag-text')?.textContent, 'Gmail');
  assert.equal(row0.querySelector('.acct-tag')?.getAttribute('title'), 'jarvis@gmail.com');
  assert.equal(row1.querySelector('.acct-tag-text')?.textContent, '企业邮');

  // Set alias on a1 -> .acct-tag updates in place with zero #list teardown
  ctx.S.accounts[0].alias = '个人Gmail';
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1, 'alias change must patch All-Accounts .acct-tag in place');
  assert.equal(liveList.querySelector('.rows'), rowsBefore);
  assert.equal(liveList.querySelectorAll('.mail-row')[0], row0);
  assert.equal(row0.querySelector('.acct-tag-text')?.textContent, '个人Gmail');
  assert.equal(row0.querySelector('.acct-tag')?.getAttribute('title'), '个人Gmail · jarvis@gmail.com');
  assert.equal(row1.querySelector('.acct-tag-text')?.textContent, '企业邮');

  // Clear alias back to empty -> reverts cleanly in place
  ctx.S.accounts[0].alias = '';
  ctx.renderList();
  assert.equal(liveList.innerHTMLWrites, 1);
  assert.equal(row0.querySelector('.acct-tag-text')?.textContent, 'Gmail');
  assert.equal(row0.querySelector('.acct-tag')?.getAttribute('title'), 'jarvis@gmail.com');
});

test('Settings .alias-form tracks dirty state, integrates with hasDirtySettingsForms/requestOverlayClose, and saves cleanly', async () => {
  const ctx = loadAppContext({ innerWidth: 1280 });
  ctx.S.accounts = [
    { id: 'a1', kind: 'gmail', name: 'Jarvis Li', email: 'jarvis@gmail.com', alias: '', receiveEpoch: 1, receiveProtocol: 'imap' },
  ];
  ctx.S.live = { a1: { state: 'online', detail: '已连接' } };

  // Markup checks: .alias-form comes first inside .settings-account-details
  const formHtml = ctx.accountAliasForm(ctx.S.accounts[0]);
  assert.match(formHtml, /class="alias-form"[^>]*data-alias-account="a1"[^>]*data-saved-alias=""/);
  assert.match(formHtml, /maxlength="24"/);
  assert.match(formHtml, /class="acct-tag alias-preview"/);
  assert.match(formHtml, /<span class="acct-tag-text">Gmail<\/span>/);
  assert.match(formHtml, /class="unsaved-badge" hidden/);

  // Wire a mini-DOM .alias-form inside #overlay to test input dirty tracking + close guard + saveAccountAlias
  const liveOverlay = createMiniDomElement('div', { id: 'overlay' }, ctx.document);
  const origQuery = ctx.document.querySelector.bind(ctx.document);
  ctx.document.querySelector = (sel) => (sel === '#overlay' ? liveOverlay : origQuery(sel));
  ctx.document.createElement = (tag) => createMiniDomElement(tag, {}, ctx.document);
  liveOverlay.innerHTML = `<div class="sheet"><div class="settings-unsaved-confirm" hidden><button data-action="settings-stay">留在设置</button></div>${formHtml}</div>`;

  const aliasForm = liveOverlay.querySelector('.alias-form');
  const aliasInput = aliasForm.querySelector('input[name="alias"]');
  const previewText = aliasForm.querySelector('.alias-preview .acct-tag-text');
  const badge = aliasForm.querySelector('.unsaved-badge');
  const statusEl = aliasForm.querySelector('.alias-status');
  const confirmBox = liveOverlay.querySelector('.settings-unsaved-confirm');

  assert.equal(ctx.hasDirtySettingsForms(), false);
  assert.equal(badge.hidden, true);

  // Typing a new alias updates live preview + marks dirty
  aliasInput.value = '北航';
  ctx.updateAliasFormPreviewAndDirty(aliasForm);
  assert.equal(previewText.textContent, '北航');
  assert.equal(aliasForm.dataset.dirty, 'true');
  assert.equal(badge.hidden, false);
  assert.equal(ctx.hasDirtySettingsForms(), true);

  // 1st requestOverlayClose opens confirm box; 2nd restores focus to alias input
  ctx.requestOverlayClose();
  assert.equal(confirmBox.hidden, false);
  let inputFocused = 0;
  aliasInput.focus = () => { inputFocused++; };
  ctx.requestOverlayClose();
  assert.equal(confirmBox.hidden, true);
  assert.equal(inputFocused, 1);

  // Clearing back to saved value clears dirty state and restores default preview
  aliasInput.value = '   ';
  ctx.updateAliasFormPreviewAndDirty(aliasForm);
  assert.equal(previewText.textContent, 'Gmail');
  assert.equal(aliasForm.dataset.dirty, 'false');
  assert.equal(badge.hidden, true);
  assert.equal(ctx.hasDirtySettingsForms(), false);

  // Submitting invokes set_account_alias, updates S.accounts without mutating name, and clears dirty state
  const calls = [];
  ctx.setInvoke(async (cmd, args) => {
    calls.push([cmd, args]);
    return { ...ctx.S.accounts[0], alias: '北航研究生' };
  });
  ctx.stubSidebarNavOnly();
  aliasInput.value = '  北航研究生  ';
  ctx.updateAliasFormPreviewAndDirty(aliasForm);
  await ctx.saveAccountAlias(aliasForm);
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [['set_account_alias', { accountId: 'a1', alias: '  北航研究生  ' }]]);
  assert.equal(ctx.S.accounts[0].alias, '北航研究生');
  assert.equal(ctx.S.accounts[0].name, 'Jarvis Li');
  assert.equal(aliasForm.dataset.savedAlias, '北航研究生');
  assert.equal(aliasInput.value, '北航研究生');
  assert.equal(aliasForm.dataset.dirty, 'false');
  assert.equal(badge.hidden, true);
  assert.equal(statusEl.hidden, false);
  assert.equal(statusEl.textContent, '别名已保存');

  // CSS contract: .acct-tag max-width bumped to 88px while .row stays 66px
  const styleCss = readUi('style.css');
  assert.match(styleCss, /\.acct-tag,\s*\.row\s+\.acct-tag\s*\{[^}]*max-width:\s*88px/);
  assert.match(styleCss, /\.alias-form[\s\S]*?\.alias-input-row/);
});

test('mock.js set_account_alias normalizes whitespace/control chars, enforces 24-code-point cap, and clears cleanly', async () => {
  const mockCtx = vm.createContext({
    window: {},
    location: { search: '' },
    document: {},
    setTimeout: (fn) => { fn(); },
    structuredClone,
  });
  vm.runInContext(readUi('mock.js'), mockCtx);
  const invoke = mockCtx.window.__TAURI__.core.invoke;

  // Normalization: \r\n\t -> space, control chars stripped, whitespace collapsed & trimmed
  const saved = await invoke('set_account_alias', { accountId: 'a1', alias: '  北航\t\r\n\u0007研究生   邮箱  ' });
  assert.equal(saved.alias, '北航 研究生 邮箱');
  assert.equal(saved.name, 'Jarvis Li', 'set_account_alias must never mutate outgoing SMTP From name');
  // Returned account must be a copy
  saved.alias = 'mutated-copy';
  const snap = await invoke('snapshot');
  assert.equal(snap.accounts.find((a) => a.id === 'a1').alias, '北航 研究生 邮箱');

  // Exact 24 Unicode code points (including astral emoji) succeeds
  const twentyFourEmoji = '😀'.repeat(24);
  const emojiSaved = await invoke('set_account_alias', { accountId: 'a1', alias: twentyFourEmoji });
  assert.equal(emojiSaved.alias, twentyFourEmoji);

  // > 24 code points rejected with exact message
  await assert.rejects(
    () => invoke('set_account_alias', { accountId: 'a1', alias: 'a'.repeat(25) }),
    /邮箱别名最多 24 个字符/,
  );
  await assert.rejects(
    () => invoke('set_account_alias', { accountId: 'a1', alias: '😀'.repeat(25) }),
    /邮箱别名最多 24 个字符/,
  );

  // Clearing with whitespace / empty resets to ""
  const cleared = await invoke('set_account_alias', { accountId: 'a1', alias: '  \t\n  ' });
  assert.equal(cleared.alias, '');
  assert.equal((await invoke('snapshot')).accounts.find((a) => a.id === 'a1').alias, '');

  // Unknown account rejected
  await assert.rejects(() => invoke('set_account_alias', { accountId: 'missing', alias: '测试' }));
});
