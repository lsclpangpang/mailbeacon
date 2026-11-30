const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function clock() {
  let now = 10000, id = 0;
  const timers = new Map();
  return {
    Date: class extends Date { static now() { return now; } },
    setTimeout(fn, delay = 0) { const token = ++id; timers.set(token, { fn, at: now + delay }); return token; },
    clearTimeout(token) { timers.delete(token); },
    advance(ms) {
      const until = now + ms;
      for (;;) {
        const next = [...timers].filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at)[0];
        if (!next) break;
        now = next[1].at;
        timers.delete(next[0]);
        next[1].fn();
      }
      now = until;
    },
    callbacks: () => [...timers.values()].map(timer => timer.fn),
    now: () => now,
  };
}

const decode = text => text.replace(/&(amp|lt|gt|quot|#39);/g,
  (_, entity) => ({ amp: '&', lt: '<', gt: '>', quot: '"', '#39': "'" })[entity]);

// Small DOM fixture for the real reader render/event paths. It models ownership,
// replacement and button disabled state, while leaving layout to browser checks.
function setup(invoke = async () => fullMessage(), { reducedMotion = false, cachedMessage = null } = {}) {
  const time = clock(), listeners = {}, calls = [], notices = [], highlights = [];
  const document = { activeElement: null, addEventListener: (name, fn) => { listeners[name] = fn; } };
  class Element {
    constructor(tagName, attributes = {}) {
      this.tagName = tagName.toUpperCase();
      this.attributes = { ...attributes };
      this.dataset = {};
      this.children = [];
      this.parentElement = null;
      this.scrollTop = 0;
      this.srcdocWrites = 0;
      this.style = {};
      this.id = attributes.id || '';
      this.disabled = 'disabled' in attributes;
      this.hidden = 'hidden' in attributes;
      this.className = attributes.class || '';
      this.classList = {
        contains: name => this.className.split(/\s+/).includes(name),
        add: (...names) => { this.className = [...new Set([...this.className.split(/\s+/).filter(Boolean), ...names])].join(' '); },
        remove: (...names) => { this.className = this.className.split(/\s+/).filter(name => !names.includes(name)).join(' '); },
        toggle: (name, force) => { const add = force ?? !this.classList.contains(name); this.classList[add ? 'add' : 'remove'](name); return add; },
      };
      for (const [name, value] of Object.entries(attributes)) if (name.startsWith('data-')) this.dataset[this.dataName(name)] = value;
    }
    dataName(name) { return name.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase()); }
    get parentNode() { return this.parentElement; }
    get childNodes() { return this.children; }
    get srcdoc() { return this._srcdoc; }
    set srcdoc(value) { this._srcdoc = value; this.srcdocWrites++; }
    get isConnected() { return this === root || !!this.parentElement?.isConnected; }
    get textContent() { return this._text ?? this.children.map(child => child.textContent).join(''); }
    set textContent(value) { this._text = String(value); this.children = []; }
    get innerHTML() { return this._html || ''; }
    set innerHTML(html) {
      this._html = String(html);
      this._text = undefined;
      for (const child of this.children) child.parentElement = null;
      this.children = [];
      const stack = [this];
      for (const match of this._html.matchAll(/<\/?([\w-]+)([^>]*)>|([^<]+)/g)) {
        if (match[3]) {
          const text = new Element('#text');
          text.textContent = decode(match[3]);
          stack.at(-1).appendChild(text);
        } else if (match[0].startsWith('</')) {
          if (stack.length > 1) stack.pop();
        } else {
          const attrs = {};
          for (const attr of match[2].matchAll(/([\w-]+)(?:="([^"]*)"|'([^']*)')?/g)) attrs[attr[1]] = decode(attr[2] ?? attr[3] ?? '');
          const element = new Element(match[1], attrs);
          stack.at(-1).appendChild(element);
          if (!['input', 'img', 'br', 'hr', 'meta', 'link'].includes(match[1]) && !match[0].endsWith('/>')) stack.push(element);
        }
      }
    }
    matches(selector) {
      return selector.split(',').some(part => {
        part = part.trim();
        const attrs = [...part.matchAll(/\[([\w-]+)(?:=["']?([^\]"']*)["']?)?\]/g)];
        part = part.replace(/\[[^\]]+\]/g, '');
        const tag = part.match(/^[\w-]+/)?.[0];
        if (tag && this.tagName !== tag.toUpperCase()) return false;
        if ([...part.matchAll(/#([\w-]+)/g)].some(match => match[1] !== this.id)) return false;
        if ([...part.matchAll(/\.([\w-]+)/g)].some(match => !this.classList.contains(match[1]))) return false;
        return attrs.every(([, name, value]) => {
          const actual = name.startsWith('data-') ? this.dataset[this.dataName(name)] : this.attributes[name];
          return actual !== undefined && (value === undefined || actual === value);
        });
      });
    }
    closest(selector) { return this.matches(selector) ? this : this.parentElement?.closest(selector) || null; }
    querySelectorAll(selector) {
      const alternatives = selector.split(',').map(part => part.trim().split(/\s+(?![^\[]*\])/).filter(part => part !== '>'));
      const found = [];
      const visit = parent => {
        for (const child of parent.children) {
          if (alternatives.some(parts => child.matches(parts.at(-1)) && (parts.length === 1 || child.parentElement?.closest(parts.slice(0, -1).join(' '))))) found.push(child);
          visit(child);
        }
      };
      visit(this);
      return found;
    }
    querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
    appendChild(child) { child.remove(); child.parentElement = this; this.children.push(child); return child; }
    removeChild(child) {
      if (child.parentElement !== this) throw new Error('Node is not a child of this parent');
      child.remove();
      return child;
    }
    insertBefore(child, before) {
      if (child === before) return child;
      if (before != null && before.parentElement !== this) throw new Error('Reference node is not a child');
      child.remove();
      const index = before == null ? this.children.length : this.children.indexOf(before);
      child.parentElement = this;
      this.children.splice(index, 0, child);
      return child;
    }
    append(...children) { children.forEach(child => this.appendChild(child)); }
    remove() { if (this.parentElement) this.parentElement.children = this.parentElement.children.filter(child => child !== this); this.parentElement = null; }
    contains(element) { return this === element || this.children.some(child => child.contains(element)); }
    setAttribute(name, value) { this.attributes[name] = String(value); if (name === 'class') this.className = String(value); if (name.startsWith('data-')) this.dataset[this.dataName(name)] = String(value); }
    getAttribute(name) { return this.attributes[name] ?? null; }
    focus() { document.activeElement = this; }
    click() { if (!this.disabled) return listeners.click({ target: this, preventDefault() {} }); }
  }
  const root = new Element('body');
  root.innerHTML = '<div id="app" class="app"><aside id="sidebar"></aside><section id="list"></section><main id="reader" class="reader"></main></div><div id="overlay"></div><div id="toast"></div>';
  document.body = root;
  document.querySelector = selector => root.querySelector(selector);
  document.querySelectorAll = selector => root.querySelectorAll(selector);
  document.createElement = tag => new Element(tag);
  const context = vm.createContext({
    window: {
      MailBeaconSearch: require('../ui/mail-search.js'), MailBeaconSelection: require('../ui/mail-selection.js'), MailBeaconOperations: require('../ui/mail-operations.js'), MailBeaconViews: require('../ui/views.js'), MailBeaconPrefs: require('../ui/prefs.js'),
      MailBeaconBodyCache: require('../ui/body-cache.js'), MailBeaconRules: require('../ui/rules.js'),
      MailBeaconThreads: require('../ui/threads.js'), MailBeaconExtras: require('../ui/compose-extras.js'),
      MailBeaconReaderNav: require('../ui/reader-nav.js'),
      MailBeaconNotificationOpen: require('../ui/notification-open.js'),
      matchMedia: () => ({ matches: reducedMotion }),
      __TAURI__: { core: { invoke: async (cmd, input) => { if (cmd === 'get_message_ref') { if (input.localOnly) { if (!cachedMessage) throw new Error('No local body in this fixture'); return { message: cachedMessage, source: input.source, localOnly: true, readMarked: false, snapshotAt: 1 }; } calls.push({ cmd: 'get_message', input: input.source }); const message = await invoke('get_message', input.source); return { message, source: input.source, localOnly: false, readMarked: false }; } calls.push({ cmd, input }); return invoke(cmd, input); } }, event: { listen: async () => {} } },
    },
    document, console, Date: time.Date, setTimeout: time.setTimeout, clearTimeout: time.clearTimeout,
    notice: text => notices.push(text),
  });
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  context.window.MailBeaconSearch = { ...context.window.MailBeaconSearch, highlight: (root, query) => highlights.push({ root, query }) };
  vm.runInContext(`${source.slice(0, source.indexOf('(async function boot()'))}
    renderSidebar = renderList = updateBadge = revealSelectedRow = function () {};
    loadList = async function () {};
    toast = notice;
    globalThis.api = { S, openMessage, openFromNotification, renderReader, renderReaderHint, showReaderHint, hideReaderHint, onKey, onMailEvent, go, localReadOnly, renderWelcome, leaveWelcome, updateSearchQuery, rowHtml };
  `, context);
  const api = context.api;
  Object.assign(api.S, { accounts: [{ id: 'a', email: 'a@example.test' }], acct: 'a', folder: 'INBOX' });
  api.S.folders.a = [{ path: 'INBOX', role: 'inbox' }, { path: 'Archive', role: 'archive' }];
  api.S.lists.set('a|INBOX', [3, 2, 1].map(uid => ({ ...selection(uid), date: uid, subject: `Mail ${uid}`, fromAddr: 'sender@example.test', fromName: 'Sender', seen: true, flagged: false })));
  const $ = selector => document.querySelector(selector);
  return { ...api, $, document, time, calls, notices, highlights, hints: () => document.querySelectorAll('.reader-hint'),
    key: (key, extra = {}) => api.onKey({ key, target: $('#reader'), preventDefault() {}, ...extra }),
  };
}

const selection = (uid = 3) => ({ accountId: 'a', folder: 'INBOX', uid, receiveEpoch: 1, uidValidity: 1 });
const fullMessage = () => ({ subject: 'Full message', from: { name: 'Sender', addr: 'sender@example.test' }, to: [], cc: [], attachments: [], text: 'Body', date: 1 });
function deferred() { let resolve, reject; const promise = new Promise((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
async function settle() { for (let i = 0; i < 10; i++) await Promise.resolve(); }

test('query edits update plain-text highlights without rebuilding the reader or losing scroll', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  const reader = mail.$('#reader'), body = mail.$('.mail-body .plain'), scroll = mail.$('.read-scroll');
  const bodyView = reader._bodyView;
  scroll.scrollTop = 145;
  mail.highlights.length = 0;
  mail.updateSearchQuery({ value: 'Body' });
  assert.ok(mail.highlights.some(call => call.root === body && call.query === 'Body'));
  assert.equal(mail.$('.mail-body .plain'), body);
  assert.equal(reader._bodyView, bodyView);
  assert.equal(scroll.scrollTop, 145);
  mail.updateSearchQuery({ value: '' });
  assert.ok(mail.highlights.some(call => call.root === body && call.query === ''));
  assert.equal(mail.$('.read-scroll'), scroll);
});

test('query edits update the existing HTML document without reloading its frame', async () => {
  const mail = setup(async () => ({ ...fullMessage(), html: '<p>Body text</p>' }));
  await mail.openMessage(selection());
  const frame = mail.$('#mail-frame'), body = {};
  frame.contentDocument = { body };
  const writes = frame.srcdocWrites;
  mail.updateSearchQuery({ value: 'Body' });
  assert.ok(mail.highlights.some(call => call.root === body && call.query === 'Body'));
  mail.updateSearchQuery({ value: '' });
  assert.equal(mail.$('#mail-frame'), frame);
  assert.equal(frame.srcdocWrites, writes);
  assert.ok(mail.highlights.some(call => call.root === body && call.query === ''));
});

test('an unchanged reader signature still refreshes and clears search highlighting', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  const reader = mail.$('#reader'), body = mail.$('.mail-body .plain'), signature = reader.dataset.sig;
  mail.S.query = 'Body';
  mail.S.results.set('__search', { query: 'Body', items: mail.S.lists.get('a|INBOX') });
  mail.highlights.length = 0;
  mail.renderReader();
  assert.equal(reader.dataset.sig, signature, 'the same rendered mail takes the early-return path');
  assert.ok(mail.highlights.some(call => call.root === body && call.query === 'Body'));
  mail.S.query = '';
  mail.renderReader();
  assert.equal(mail.$('.mail-body .plain'), body);
  assert.ok(mail.highlights.some(call => call.root === body && call.query === ''));
});

test('list rows highlight sender, subject and preview while escaping mail text', () => {
  const mail = setup();
  const m = { ...mail.S.lists.get('a|INBOX')[0], fromName: 'GitHub', subject: 'GITHUB <notice>' };
  mail.S.query = 'github';
  mail.S.previews.set('a|INBOX|3|1|1', 'github update');
  const html = mail.rowHtml({ latest: m, items: [m], count: 1, unread: 0 }, false, false);
  for (const text of ['GitHub', 'GITHUB', 'github']) assert.ok(html.includes(`data-mailbeacon-search-hit>${text}</mark>`));
  assert.ok(html.includes('&lt;notice&gt;'));
});

test('empty-account welcome occupies the explicit grid and leaving restores the reader column', () => {
  const mail = setup();
  mail.S.accounts = [];
  mail.renderWelcome();
  assert.equal(mail.$('#app').style.gridTemplateColumns, '1fr');
  assert.equal(mail.$('#reader').style.gridColumn, '1 / -1', 'welcome must not remain in the reader third column after its preceding columns disappear');
  assert.equal(mail.$('#sidebar').hidden, true);
  assert.equal(mail.$('#list').hidden, true);
  assert.ok(mail.$('#acct-form'), 'the empty-account state must expose account setup');
  const welcome = mail.$('.welcome');
  mail.renderWelcome();
  assert.equal(mail.$('.welcome'), welcome, 'refreshing the empty state preserves form contents');
  mail.leaveWelcome();
  assert.equal(mail.$('#app').style.gridTemplateColumns, '');
  assert.equal(mail.$('#reader').style.gridColumn, '', 'ordinary mail uses the existing stylesheet reader column');
  assert.equal(mail.$('#sidebar').hidden, false);
  assert.equal(mail.$('#list').hidden, false);
});

test('opening mail shows one hint outside the scroll area, even while downloading', () => {
  const mail = setup(async () => new Promise(() => {}));
  mail.openMessage(selection());
  assert.equal(mail.hints().length, 1);
  const hint = mail.hints()[0];
  assert.equal(hint.parentElement, mail.$('#reader'));
  assert.equal(hint.closest('.read-scroll'), null);
  assert.deepEqual(hint.querySelectorAll('kbd').map(key => key.textContent), ['Space', 'E', 'S']);
  assert.equal(mail.$('#reader [data-action="reply"]').disabled, true);
  assert.equal(mail.S.readerHintUntil, mail.time.now() + 2000);
});

test('hint remains for two seconds, then fades for 150 ms and is removed', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  mail.time.advance(1999);
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), false);
  mail.time.advance(1);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), true);
  mail.time.advance(149);
  assert.equal(mail.hints().length, 1);
  mail.time.advance(1);
  assert.equal(mail.hints().length, 0);
  mail.renderReader();
  assert.equal(mail.hints().length, 0);
});

test('a full reader rebuild preserves the original hint deadline', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  const deadline = mail.S.readerHintUntil;
  mail.time.advance(1200);
  mail.S.lists.get('a|INBOX')[0].flagged = true;
  mail.renderReader();
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.S.readerHintUntil, deadline);
  mail.time.advance(800);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), true);
});

test('hiding a hint prevents partial, full and star redraws from resurrecting it', async () => {
  const body = deferred();
  const mail = setup(async cmd => cmd === 'get_message' ? body.promise : false);
  const opened = mail.openMessage(selection());
  mail.hideReaderHint();
  mail.time.advance(150);
  mail.onMailEvent({ type: 'messagePartial', ...selection(), view: { ...fullMessage(), partial: true } });
  assert.equal(mail.hints().length, 0);
  body.resolve(fullMessage());
  await opened;
  mail.S.lists.get('a|INBOX')[0].flagged = true;
  mail.renderReader();
  assert.equal(mail.hints().length, 0);
});

test('partial to complete mail retains the deadline and reveals reply only when usable', async () => {
  const body = deferred();
  const mail = setup(async cmd => cmd === 'get_message' ? body.promise : false);
  const opened = mail.openMessage(selection());
  const deadline = mail.S.readerHintUntil;
  mail.time.advance(700);
  mail.onMailEvent({ type: 'messagePartial', ...selection(), view: { ...fullMessage(), partial: true } });
  const replyHint = () => mail.hints()[0].querySelectorAll('kbd').find(key => key.textContent === 'R')?.parentElement;
  assert.equal(replyHint(), undefined);
  assert.equal(mail.$('#reader [data-action="reply"]').disabled, true);
  mail.time.advance(500);
  body.resolve(fullMessage());
  await opened;
  assert.equal(mail.S.readerHintUntil, deadline);
  assert.equal(replyHint().classList.contains('is-disabled'), false);
});

test('a failed attachment download preserves the partial iframe and offers a retry without enabling reply', async () => {
  const first = deferred(), retry = deferred();
  let reads = 0;
  const mail = setup(async cmd => cmd === 'get_message' ? (++reads === 1 ? first.promise : retry.promise) : false);
  const opened = mail.openMessage(selection());
  await settle();
  mail.onMailEvent({ type: 'messagePartial', ...selection(), view: { ...fullMessage(), html: '<p>已经收到的正文</p>', partial: true, uidValidity: 1 } });
  const frame = mail.$('#mail-frame');
  mail.$('.read-scroll').scrollTop = 180;
  first.reject(new Error('下载超时 <details>'));
  await opened;
  assert.equal(mail.$('#mail-frame'), frame, 'failed image/attachment download must keep the text document');
  assert.equal(frame.srcdocWrites, 1);
  assert.equal(mail.$('.read-scroll').scrollTop, 180);
  assert.match(mail.$('.partial-bar').textContent, /图片和附件下载失败/);
  assert.doesNotMatch(mail.$('.partial-bar').textContent, /还在下载/);
  assert.match(mail.$('.partial-bar').getAttribute('title'), /下载超时 <details>/);
  assert.equal(mail.$('#reader .list-empty'), null);
  assert.equal(mail.$('#reader [data-action="reply"]').disabled, true);
  assert.equal(mail.$('#reader [data-action="forward"]').disabled, true);
  const retried = mail.$('.partial-bar [data-action="download-full"]').click();
  await settle();
  assert.equal(mail.$('#mail-frame'), frame, 'retry must not discard received text');
  assert.match(mail.$('.partial-bar').textContent, /图片和附件还在下载/);
  retry.resolve(fullMessage());
  await retried;
  assert.equal(mail.$('.partial-bar'), null);
  assert.equal(mail.$('#reader [data-action="reply"]').disabled, false);
});

test('a deferred text view offers an explicit full download with the size and keeps content visible', async () => {
  const full = deferred();
  let reads = 0;
  const mail = setup(async cmd => cmd === 'get_message'
    ? (++reads === 1 ? { ...fullMessage(), partial: true, downloadDeferred: true, size: 28.5 * 1024 * 1024 } : full.promise)
    : false);
  await mail.openMessage(selection());
  const bar = mail.$('.partial-bar');
  assert.match(bar.textContent, /下载图片和附件/);
  assert.match(bar.textContent, /28.5 MB/);
  assert.doesNotMatch(bar.textContent, /还在下载|正在加载/);
  assert.equal(mail.$('#reader [data-action="reply"]').disabled, true);
  const requested = bar.querySelector('[data-action="download-full"]').click();
  await settle();
  assert.match(mail.$('.mail-body .plain').textContent, /Body/);
  assert.match(mail.$('.partial-bar').textContent, /图片和附件还在下载/);
  full.resolve(fullMessage());
  await requested;
  assert.equal(mail.$('.partial-bar'), null);
});

test('switching mail cancels old timers and a stale timer cannot hide the new hint', async () => {
  const mail = setup();
  await mail.openMessage(selection(3));
  const staleCallbacks = mail.time.callbacks();
  mail.time.advance(1000);
  await mail.openMessage(selection(2));
  const deadline = mail.S.readerHintUntil;
  for (const callback of staleCallbacks) callback();
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), false);
  assert.equal(mail.S.readerHintUntil, deadline);
  mail.time.advance(1000);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), false);
});

test('reopening the same mail resets the timer without stacking hints', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  mail.time.advance(1500);
  await mail.openMessage(selection());
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.S.readerHintUntil, mail.time.now() + 2000);
  mail.time.advance(500);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), false);
});

test('finishing an old download cannot revive a dismissed current hint', async () => {
  const old = deferred();
  const mail = setup(async (cmd, input) => cmd === 'get_message' && input.uid === 3 ? old.promise : fullMessage());
  const first = mail.openMessage(selection(3));
  await mail.openMessage(selection(2));
  mail.hideReaderHint({ immediate: true });
  old.resolve(fullMessage());
  await first;
  assert.equal(mail.S.sel.uid, 2);
  assert.equal(mail.hints().length, 0);
});

test('Escape and changing folders clear the hint immediately', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  mail.key('Escape');
  assert.equal(mail.S.sel, null);
  assert.equal(mail.hints().length, 0);
  await mail.openMessage(selection());
  mail.go('a', 'Archive');
  assert.equal(mail.hints().length, 0);
  mail.time.advance(3000);
  assert.equal(mail.hints().length, 0);
});

test('Escape closing a menu removes the hint without clearing selection', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  mail.$('#overlay').innerHTML = '<div class="menu"></div>';
  mail.key('Escape');
  assert.equal(mail.$('#overlay').innerHTML, '');
  assert.equal(mail.S.sel.uid, 3);
  assert.equal(mail.hints().length, 0);
  mail.renderReader();
  assert.equal(mail.hints().length, 0);
});

test('star shortcut dismisses this mail hint through its own reader redraw', async () => {
  const mail = setup(async (cmd,args) => cmd === 'get_message' ? fullMessage() : cmd === 'execute_mail_operation' ? {items:args.request.items.map(source=>({source,status:'succeeded'}))} : true);
  await mail.openMessage(selection());
  mail.key('s');
  await settle();
  assert.equal(mail.S.lists.get('a|INBOX')[0].flagged, true);
  mail.time.advance(150);
  assert.equal(mail.hints().length, 0);
  mail.renderReader();
  assert.equal(mail.hints().length, 0);
});

test('list navigation replaces the old hint and gives the next mail a fresh two seconds', async () => {
  const mail = setup();
  await mail.openMessage(selection(3));
  mail.time.advance(700);
  mail.key('j');
  await settle();
  assert.equal(mail.S.sel.uid, 2);
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), false);
  assert.equal(mail.S.readerHintUntil, mail.time.now() + 2000);
});

test('clearing selection or losing the selected message removes the hint', async () => {
  const mail = setup();
  await mail.openMessage(selection());
  const original = mail.S.lists.get('a|INBOX');
  mail.S.lists.set('a|INBOX', []);
  mail.renderReader();
  assert.equal(mail.hints().length, 0);
  assert.equal(mail.S.readerHintUntil, 0);
  mail.S.lists.set('a|INBOX', original);
  mail.renderReader();
  assert.equal(mail.hints().length, 0, 'returning list data must not revive an already cleared hint');
});

test('unavailable archive is omitted from the hint and its shortcut stays disabled', async () => {
  const mail = setup();
  mail.S.folders.a = [{ path: 'INBOX', role: 'inbox' }];
  await mail.openMessage(selection());
  const archive = mail.$('#reader [data-action="archive"]');
  assert.equal(archive.disabled, true);
  assert.deepEqual(mail.hints()[0].querySelectorAll('kbd').map(key => key.textContent), ['Space', 'S', 'R']);
  assert.doesNotMatch(mail.hints()[0].textContent, /不可归档/);
  mail.key('e');
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), false, 'a disabled shortcut has no effect');
});

test('archive hint returns when the toolbar gains an archive destination without restarting its timer', async () => {
  const mail = setup();
  mail.S.folders.a = [{ path: 'INBOX', role: 'inbox' }];
  await mail.openMessage(selection());
  const until = mail.S.readerHintUntil;
  const body = mail.$('#reader .read-scroll');
  mail.time.advance(500);
  mail.S.folders.a.push({ path: 'Archive', role: 'archive' });
  mail.renderReader();
  assert.equal(mail.$('#reader [data-action="archive"]').disabled, false);
  assert.deepEqual(mail.hints()[0].querySelectorAll('kbd').map(key => key.textContent), ['Space', 'E', 'S', 'R']);
  assert.equal(mail.S.readerHintUntil, until);
  assert.equal(mail.$('#reader .read-scroll'), body, 'folder availability must not rebuild the body');
  mail.S.folders.a = [{ path: 'INBOX', role: 'inbox' }];
  mail.renderReader();
  assert.equal(mail.$('#reader [data-action="archive"]').disabled, true);
  assert.deepEqual(mail.hints()[0].querySelectorAll('kbd').map(key => key.textContent), ['Space', 'S', 'R']);
  assert.equal(mail.S.readerHintUntil, until);
});

test('an effective archive shortcut opens the next mail with its own new hint', async () => {
  const mail = setup(async (cmd,args) => cmd === 'get_message' ? fullMessage() : cmd === 'execute_mail_operation' ? {items:args.request.items.map(source=>({source,status:'succeeded'}))} : true);
  await mail.openMessage(selection(3));
  mail.time.advance(500);
  mail.key('e');
  await settle();
  assert.equal(mail.S.sel.uid, 2);
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), false);
  assert.equal(mail.S.readerHintUntil, mail.time.now() + 2000);
  mail.time.advance(150);
  assert.equal(mail.hints().length, 1);
});

test('notification opening uses the same one-hint lifecycle', async () => {
  const mail = setup();
  await mail.openFromNotification(selection(2));
  assert.equal(mail.S.sel.uid, 2);
  assert.equal(mail.hints().length, 1);
  mail.time.advance(2150);
  assert.equal(mail.hints().length, 0);
});

test('notification hint starts only after the selected message first reaches the reader', async () => {
  const mail = setup();
  const messages = mail.S.lists.get('a|INBOX');
  mail.S.lists.clear();
  await mail.openFromNotification(selection(2));
  assert.equal(mail.hints().length, 0);
  mail.time.advance(3000);
  mail.S.lists.set('a|INBOX', messages);
  mail.renderReader();
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.S.readerHintUntil, mail.time.now() + 2000);
});

test('reader navigation helper is loaded before app.js in the real entry page', () => {
  const html = fs.readFileSync(require.resolve('../ui/index.html'), 'utf8');
  const helper = html.indexOf('src="reader-nav.js"');
  assert.ok(helper >= 0, 'reader helper must be loaded');
  assert.ok(helper < html.indexOf('src="app.js"'));
});

test('reader and hint enter once and resume elapsed motion across partial and full redraws', async () => {
  const body = deferred();
  const mail = setup(async cmd => cmd === 'get_message' ? body.promise : false);
  const opened = mail.openMessage(selection());
  assert.equal(mail.$('.read-scroll').classList.contains('is-entering'), true);
  assert.equal(mail.hints()[0].classList.contains('is-entering'), true);
  const deadline = mail.S.readerHintUntil;
  mail.time.advance(70);
  mail.onMailEvent({ type: 'messagePartial', ...selection(), view: { ...fullMessage(), partial: true } });
  assert.equal(mail.$('.read-scroll').style.animationDelay, '-70ms');
  assert.equal(mail.hints()[0].style.animationDelay, '-70ms');
  mail.time.advance(150);
  body.resolve(fullMessage());
  await opened;
  assert.equal(mail.$('.read-scroll').classList.contains('is-entering'), false);
  assert.equal(mail.hints()[0].classList.contains('is-entering'), false);
  assert.equal(mail.S.readerHintUntil, deadline);
  mail.S.lists.get('a|INBOX')[0].flagged = true;
  mail.renderReader();
  assert.equal(mail.$('.read-scroll').classList.contains('is-entering'), false);
});

test('rapidly switching mail starts a fresh entry and ignores older downloads', async () => {
  const old = deferred();
  const mail = setup(async (cmd, input) => cmd === 'get_message' && input.uid === 3 ? old.promise : fullMessage());
  const first = mail.openMessage(selection(3));
  mail.time.advance(80);
  await mail.openMessage(selection(2));
  mail.time.advance(80);
  await mail.openMessage(selection(1));
  assert.equal(mail.$('.read-scroll').style.animationDelay, '0ms');
  old.resolve(fullMessage());
  await first;
  assert.equal(mail.S.sel.uid, 1);
  assert.equal(mail.hints().length, 1);
  assert.equal(mail.$('.read-scroll').style.animationDelay, '0ms');
});

test('reduced motion presents the reader and hint immediately without entry effects', async () => {
  const mail = setup(undefined, { reducedMotion: true });
  await mail.openMessage(selection());
  assert.equal(mail.$('.read-scroll').classList.contains('is-entering'), false);
  assert.equal(mail.hints()[0].classList.contains('is-entering'), false);
  assert.equal(mail.S.readerHintUntil, mail.time.now() + 2000);
});

test('hiding during entry cancels its entry effect before the hint exits', () => {
  const mail = setup(async () => new Promise(() => {}));
  mail.openMessage(selection());
  mail.time.advance(40);
  mail.hideReaderHint();
  assert.equal(mail.hints()[0].classList.contains('is-entering'), false);
  assert.equal(mail.hints()[0].classList.contains('is-hiding'), true);
});

test('cached mail renders quietly and enables composing while server mutations await validation', async () => {
  const network = deferred(), cachedMessage = fullMessage();
  const mail = setup(async cmd => cmd === 'get_message' ? network.promise : false, { cachedMessage });
  const opened = mail.openMessage(selection());
  const actions = ['archive', 'delete', 'move-menu', 'junk', 'msg-menu'];
  try {
    await settle();
    assert.equal(mail.$('#reader .mail-body').querySelector('.plain').textContent, 'Body');
    assert.equal(mail.$('#reader .skeleton'), null);
    assert.equal(mail.$('#reader .offline-bar'), null, 'a routine cache hit must be silent');
    for (const action of ['reply', 'reply-all', 'forward']) {
      assert.equal(mail.$(`#reader [data-action="${action}"]`).disabled, false, action);
    }
    assert.match(mail.hints()[0].textContent, /R回复/);
    assert.doesNotMatch(mail.hints()[0].textContent, /暂不可回复/);
    assert.equal(mail.localReadOnly(mail.S.sel), true);
    for (const action of actions) {
      assert.equal(mail.$('#reader .toolbar').querySelector(`[data-action="${action}"]`).disabled, true, `${action} must remain disabled until source validation succeeds`);
    }
  } finally {
    network.resolve(cachedMessage);
    await opened;
  }
  assert.equal(mail.$('#reader .offline-bar'), null);
  assert.equal(mail.localReadOnly(mail.S.sel), false);
  for (const action of actions) {
    assert.equal(mail.$('#reader .toolbar').querySelector(`[data-action="${action}"]`).disabled, false, `${action} should regain its normal availability`);
  }
  assert.equal(mail.$('#reader .mail-body').querySelector('.plain').textContent, 'Body');
});

test('network validation failure is shown beside the cached body with a retry button', async () => {
  const network = deferred();
  const mail = setup(async cmd => cmd === 'get_message' ? network.promise : false, { cachedMessage: fullMessage() });
  const opened = mail.openMessage(selection());
  await settle();
  network.reject(Error('连接超时'));
  await opened;
  assert.equal(mail.$('#reader .mail-body').querySelector('.plain').textContent, 'Body');
  assert.equal(mail.$('#reader .mail-card').querySelector('.list-empty'), null, 'an error card must not hide readable cached content');
  assert.match(mail.$('#reader .offline-bar').textContent, /邮件状态未同步/);
  assert.doesNotMatch(mail.$('#reader .offline-bar').textContent, /连接超时|只读|本地缓存/);
  assert.match(mail.$('#reader .offline-bar').getAttribute('title'), /连接超时/);
  for (const action of ['reply', 'reply-all', 'forward']) {
    assert.equal(mail.$(`#reader [data-action="${action}"]`).disabled, false, action);
  }
  assert.doesNotMatch(mail.$('#reader .offline-bar').textContent, /正在同步/);
  assert.ok(mail.$('#reader .offline-bar').querySelector('[data-action="retry"]'));
  assert.equal(mail.$('#reader .toolbar').querySelector('[data-action="delete"]').disabled, true);
});

test('an ordinary local-only snapshot offers a reconnect action that unlocks the reader after validation', async () => {
  const mail = setup(undefined, { cachedMessage: fullMessage() });
  mail.S.lists.get('a|INBOX')[0].localOnly = true;
  await mail.openMessage(selection());
  assert.equal(mail.S.msg.localOnly, true);
  assert.equal(mail.S.msg.syncError, undefined);
  assert.equal(mail.$('#reader [data-action="reply"]').disabled, false);
  assert.equal(mail.$('#reader [data-action="archive"]').disabled, true);
  assert.equal(mail.calls.filter(call => call.cmd === 'get_message').length, 0, 'opening a known offline row stays local');
  const reconnect = mail.$('#reader .offline-bar').querySelector('[data-action="retry"]');
  assert.ok(reconnect, 'even snapshots without an error must offer an explicit reconnect action');
  await reconnect.click();
  assert.equal(mail.calls.filter(call => call.cmd === 'get_message').length, 1);
  assert.equal(mail.S.msg.localOnly, false);
  assert.equal(mail.$('#reader .offline-bar'), null);
  assert.equal(mail.$('#reader .toolbar').querySelector('[data-action="reply"]').disabled, false);
});

test('validating the same cached HTML preserves the iframe document and reading scroll position', async () => {
  const network = deferred();
  const cachedMessage = { ...fullMessage(), html: '<p>Long cached mail</p>', text: 'Long cached mail' };
  const mail = setup(async cmd => cmd === 'get_message' ? network.promise : false, { cachedMessage });
  const opened = mail.openMessage(selection());
  await settle();
  const frame = mail.$('#mail-frame'), scroll = mail.$('#reader .read-scroll');
  assert.ok(frame, 'the cached HTML iframe must be present before the network completes');
  assert.equal(frame.srcdocWrites, 1);
  scroll.scrollTop = 275;
  network.resolve({ ...cachedMessage });
  await opened;
  assert.ok(mail.$('#mail-frame') === frame, 'validation must reuse the already displayed iframe node');
  assert.equal(frame.srcdocWrites, 1, 'assigning srcdoc again would reload the iframe document');
  assert.ok(mail.$('#reader .read-scroll') === scroll, 'validation must retain the active scroll container');
  assert.equal(mail.$('#reader .read-scroll').scrollTop, 275);
  assert.equal(mail.$('#reader .offline-bar'), null);
  assert.equal(mail.$('#reader .toolbar').querySelector('[data-action="reply"]').disabled, false);
});

test('allowing remote images refreshes the cached iframe security policy for the mail or sender', async t => {
  for (const action of ['show-images', 'always-images']) {
    await t.test(action, async () => {
      const network = deferred();
      const cachedMessage = { ...fullMessage(), html: '<img src="https://images.example.test/picture.png">', hasRemote: true };
      const mail = setup(async cmd => cmd === 'get_message' ? network.promise : false, { cachedMessage });
      const opened = mail.openMessage(selection());
      await settle();
      const original = mail.$('#mail-frame');
      original.style.height = '1640px';
      mail.$('#reader .read-scroll').scrollTop = 320;
      assert.match(original.srcdoc, /img-src data: cid:/);
      assert.doesNotMatch(original.srcdoc, /img-src [^";]*https:/);
      try {
        await mail.$(`#reader [data-action="${action}"]`).click();
        const allowed = mail.$('#mail-frame');
        assert.match(allowed.srcdoc, /img-src data: cid: https: http:/, 'the image permission must update the actual iframe policy');
        assert.equal(allowed.style.height, '1640px', 'rebuilding the iframe to allow remote images must preserve its expanded height instead of collapsing to 200px');
        assert.equal(mail.$('#reader .read-scroll').scrollTop, 320, 'allowing remote images must preserve the current reading scroll position');
        assert.equal(mail.$('#reader [data-action="show-images"]'), null);
        assert.equal(mail.$('#reader [data-action="always-images"]'), null);
        const permission = action === 'always-images' ? 'from:sender@example.test' : 'a|INBOX|3';
        assert.equal(mail.S.showImages.has(permission), true);
      } finally {
        network.resolve(cachedMessage);
        await opened;
      }
      assert.match(mail.$('#mail-frame').srcdoc, /img-src data: cid: https: http:/, 'server validation must preserve the chosen image permission');
    });
  }
});

test('notification activation keeps its recorded mailbox identity when no list is loaded yet', async () => {
  const mail = setup(); mail.S.lists.clear();
  mail.S.accounts[0].receiveEpoch = 3;
  await mail.openFromNotification({ ...selection(42), receiveEpoch: 3, uidValidity: 17 });
  const input = mail.calls.find(call => call.cmd === 'get_message')?.input;
  assert.equal(input.receiveEpoch, 3);
  assert.equal(input.uidValidity, 17);
  assert.equal(input.uid, 42);
});

test('notification from a removed or replaced account cannot read a reused UID', async () => {
  const mail = setup(); mail.S.accounts[0].receiveEpoch = 3;
  await mail.openFromNotification({ ...selection(2), receiveEpoch: 1 });
  await mail.openFromNotification({ ...selection(2), accountId: 'removed' });
  assert.equal(mail.calls.some(call => call.cmd === 'get_message'), false);
  assert.equal(mail.S.sel, null);
  assert.ok(mail.notices.some(text => /失效|变化|不存在/.test(String(text))));
});
