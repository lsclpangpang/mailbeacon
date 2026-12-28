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

function loadAppContext({ innerWidth = 390 } = {}) {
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
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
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
    MailBeaconReaderNav: require('../ui/reader-nav.js'),
    __TAURI__: { core: { invoke: async () => [] }, event: { listen: async () => {} } },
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
      S, accountShortLabel, setDrawerOpen, isDrawerOpen, applyLayout,
      renderWelcome, leaveWelcome, renderProductivityList, showMessageMenu,
      onKey,
      setShowMenu(fn) { showMenu = fn; },
    };
  `, context);

  return {
    ...context.api,
    window: windowObj,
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
  assert.equal(ctx.drawerTrigger.focused, 1, 'closing drawer via Escape restores focus to trigger');

  // Resizing back to desktop clears drawer-open and un-inerts sidebar.
  ctx.setDrawerOpen(true);
  ctx.window.innerWidth = 1280;
  ctx.applyLayout();
  assert.equal(ctx.isDrawerOpen(), false);
  assert.equal(ctx.sidebar.inert, false);
  assert.equal(ctx.sideToggle.getAttribute('aria-label'), '收起侧栏');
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
