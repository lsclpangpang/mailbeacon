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
    MailBeaconReaderMotion: require('../ui/reader-motion.js'),
    MailBeaconRecipients: require('../ui/recipients.js'),
    MailBeaconQuote: require('../ui/compose-quote.js'),
    MailBeaconNativeMenu: require('../ui/native-menu.js'),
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
      onKey, clampListWidth, fitMailFrame, syncSettingsNavActive, requestOverlayClose,
      nativeMenuStates, runNativeMenuAction, renderRecipientFieldFeedback,
      setShowMenu(fn) { showMenu = fn; },
      setAttachmentCenter(c, scope) { attachmentCenter = c; attachmentCenterScope = scope; },
      getAttachmentCenter() { return { center: attachmentCenter, scope: attachmentCenterScope }; },
    };
  `, context);

  return {
    ...context.api,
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
  assert.match(composeCss, /#compose-host\s+\.compose-sheet\s*>\s*\.compose-body,\s*[\r\n]+#compose-host\s+\.compose-sheet\s+\.compose-editor\s*\{[^}]*max-height:\s*210px;/);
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
