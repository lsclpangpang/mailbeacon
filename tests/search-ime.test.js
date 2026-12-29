const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

// Model removal and focus loss, rather than replacing renderList with a spy.
// Input writes are tracked because assigning value or selection can itself
// interrupt the native input method even when the DOM node stays connected.
function page(invoke = async () => ({ items: [], coverage: [], hasMore: false })) {
  const listeners = {}, timers = new Set();
  const body = {}, overlay = { innerHTML: '' };
  const document = { activeElement: body, addEventListener(name, fn) { listeners[name] = fn; } };
  const decode = value => value.replaceAll('&quot;', '"').replaceAll('&#39;', "'").replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&amp;', '&');
  const list = {
    children: [],
    attributes: new Map(),
    setAttribute(key, value) { this.attributes.set(key, value); },
    removeAttribute(key) { this.attributes.delete(key); },
    contains(node) { return this.children.some(child => child.contains(node)); },
    get innerHTML() { return this.children.map(child => child.html).join(''); },
    set innerHTML(html) {
      for (const child of [...this.children]) child.remove();
      const start = html.indexOf('<div class="list-head"');
      if (start >= 0) {
        const tags = /<div\b[^>]*>|<\/div>/g;
        tags.lastIndex = start;
        let depth = 0, end = 0, tag;
        while ((tag = tags.exec(html))) {
          depth += tag[0].startsWith('</') ? -1 : 1;
          if (depth === 0) { end = tags.lastIndex; break; }
        }
        this.children.push(section(html.slice(start, end), true));
        if (html.slice(end)) this.children.push(section(html.slice(end)));
      } else if (html) this.children.push(section(html));
    },
    insertAdjacentHTML(position, html) {
      assert.equal(position, 'beforeend');
      this.children.push(section(html));
    },
    querySelector(selector) {
      if (selector === '.list-head') return this.children.find(child => child.head) || null;
      for (const child of this.children) {
        const found = child.querySelector(selector);
        if (found) return found;
      }
      return null;
    },
    querySelectorAll() { return []; },
  };
  function section(html, head = false) {
    const element = {
      html, head,
      contains(node) { return node === this || node === this.q || node === this.rows; },
      get nextSibling() { return list.children[list.children.indexOf(this) + 1] || null; },
      get nextElementSibling() { return this.nextSibling; },
      remove() {
        if (this.contains(document.activeElement)) document.activeElement = body;
        const index = list.children.indexOf(this);
        if (index >= 0) list.children.splice(index, 1);
      },
      insertAdjacentHTML(position, content) {
        assert.equal(position, 'afterend');
        list.children.splice(list.children.indexOf(this) + 1, 0, section(content));
      },
      querySelector(selector) {
        if (selector === '#q') return this.q || null;
        if (selector === '.rows') return this.rows || null;
        if (selector === '.search-controls details') return this.advanced || null;
        return null;
      },
    };
    const match = /<input\b[^>]*id="q"[^>]*value="([^"]*)"/.exec(html);
    if (match) {
      let value = decode(match[1]);
      element.q = {
        id: 'q', dataset: {}, selectionStart: 0, selectionEnd: 0, selectionDirection: 'none',
        writes: { value: 0, focus: 0, selection: 0 },
        get isConnected() { return list.children.includes(element); },
        get value() { return value; },
        set value(next) { this.writes.value++; value = next; },
        nativeInput(next, start = next.length, end = start, direction = 'none') {
          value = next; this.selectionStart = start; this.selectionEnd = end; this.selectionDirection = direction;
        },
        focus() { this.writes.focus++; document.activeElement = this; },
        setSelectionRange(start, end, direction = 'none') {
          this.writes.selection++; this.selectionStart = start; this.selectionEnd = end; this.selectionDirection = direction;
        },
        closest(selector) {
          if (selector === '.list-head') return element;
          if (selector === '#list') return list;
          if (selector.split(/,\s*/).includes('input')) return this;
          return null;
        },
      };
    }
    if (/class="rows(?:\s[^"]*)?"/.test(html)) element.rows = {
      scrollTop: 0, clientHeight: 600,
      focus() { document.activeElement = this; },
      closest(selector) { return selector === '#list' ? list : null; },
      addEventListener() {},
    };
    if (html.includes('search-controls')) element.advanced = { open: false };
    return element;
  }
  document.querySelector = selector => selector === '#list' ? list : selector === '#overlay' ? overlay : list.querySelector(selector);
  document.querySelectorAll = () => [];
  const context = vm.createContext({
    document, console,
    setTimeout(fn, delay) { const timer = setTimeout(() => { timers.delete(timer); fn(); }, delay); timers.add(timer); return timer; },
    clearTimeout(timer) { timers.delete(timer); clearTimeout(timer); },
    window: {
      MailBeaconSearch: require('../ui/mail-search.js'), MailBeaconSelection: require('../ui/mail-selection.js'),
      MailBeaconOperations: require('../ui/mail-operations.js'), MailBeaconViews: require('../ui/views.js'),
      MailBeaconThreads: require('../ui/threads.js'), MailBeaconPrefs: require('../ui/prefs.js'),
      __TAURI__: { core: { invoke }, event: { listen: async () => {} } },
    },
  });
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  vm.runInContext(`${source.slice(0, source.indexOf('(async function boot()'))}
    renderSidebar = renderReader = updateBadge = () => {};
    globalThis.api = { S, renderList, render, onMailEvent, requestServerSearch, onSearchOptionsChange,
      currentList, selectionGroups, markAllRead, onKey, resetProductivityNavigation };
  `, context);
  const { S } = context.api;
  Object.assign(S, { acct: 'a', accounts: [{ id: 'a', email: 'demo@example.test', receiveEpoch: 1 }], searching: true });
  S.folders.a = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
  S.lists.set('a|INBOX', []);
  context.api.renderList();
  const q = list.querySelector('#q');
  q.focus();
  q.writes = { value: 0, focus: 0, selection: 0 };
  return {
    ...context.api, document, list, q, listeners,
    key(key, extra = {}) {
      const event = { key, target: q, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }, ...extra };
      context.api.onKey(event);
      return event;
    },
    close() { for (const timer of timers) clearTimeout(timer); },
  };
}

function preserved(t, q = t.q) {
  assert.equal(t.list.querySelector('#q') === q, true, 'the original search input stays connected');
  assert.equal(t.document.activeElement === q, true, 'native input focus is unchanged');
  assert.deepEqual(q.writes, { value: 0, focus: 0, selection: 0 }, 'rendering never writes to the focused input');
}

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

function searchFixture(t, count = 1) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pending = [];
  const p = page((cmd, args) => {
    if (cmd === 'search_mail' || cmd === 'search_saved_view') {
      return new Promise((resolve, reject) => pending.push({ args, resolve, reject }));
    }
  });
  t.after(() => p.close());
  const mail = uid => ({ accountId: 'a', folder: 'INBOX', uidValidity: 7, receiveEpoch: 1, uid,
    subject: 'Body-only match', date: uid, seen: false });
  p.S.lists.set('a|INBOX', Array.from({ length: count }, (_, i) => mail(i + 1)));
  const settle = () => new Promise(resolve => setImmediate(resolve));
  return Object.assign(p, {
    pending, settle,
    type(value) {
      p.q.nativeInput(value);
      p.listeners.input({ target: p.q });
    },
    async answer(uids, extra = {}) {
      pending.shift().resolve({ items: uids.map(mail), coverage: [{ indexed: 300, total: 300, full: 260 }], ...extra });
      await settle();
    },
  });
}

for (const count of [1, 300]) test(`editing a query keeps body hits and coverage until the latest response (${count} loaded)`, async t => {
  const p = searchFixture(t, count);
  p.type('31415');
  t.mock.timers.tick(60);
  assert.equal(p.list.attributes.get('aria-busy'), 'true');
  assert.doesNotMatch(p.list.innerHTML, /没有匹配/);
  t.mock.timers.tick(120);
  await p.answer([7], { hasMore: true, nextCursor: 'old-page' });
  p.type('3141');
  t.mock.timers.tick(60);
  assert.match(p.list.innerHTML, /data-open="a\|7\|INBOX"/);
  assert.equal(p.list.attributes.get('aria-busy'), 'true');
  assert.match(p.list.innerHTML, /search-coverage/);
  assert.doesNotMatch(p.list.innerHTML, /没有匹配|search-more/);
  p.requestServerSearch({ more: true }); // A late click cannot reuse the previous cursor.
  t.mock.timers.tick(120);
  assert.equal(p.pending[0].args.input.cursor, null);
  p.type('31416');
  t.mock.timers.tick(180);
  await p.answer([8]);
  assert.match(p.list.innerHTML, /data-open="a\|7\|INBOX"/);
  await p.answer([9]);
  assert.equal(p.list.attributes.has('aria-busy'), false);
  assert.doesNotMatch(p.list.innerHTML, /data-open="a\|[78]\|INBOX"/);
  assert.match(p.list.innerHTML, /data-open="a\|9\|INBOX"/);
  preserved(p);
});

test('provisional hits are display-only, including during the large-folder debounce', async t => {
  const p = searchFixture(t, 300);
  p.S.threads = true;
  p.type('one');
  t.mock.timers.tick(180);
  await p.answer(Array.from({ length: 15 }, (_, i) => i + 7));
  const rows = p.list.querySelector('.rows');
  rows.scrollTop = 211;
  p.type('two');
  assert.equal(p.currentList().length, 0);
  assert.equal(p.selectionGroups().length, 0);
  assert.equal(await p.markAllRead(), false);
  assert.equal(p.list.attributes.get('aria-busy'), 'true');
  assert.match(p.list.innerHTML, /class="rows"[^>]* inert/);
  t.mock.timers.tick(60);
  assert.match(p.list.innerHTML, /data-open="a\|7\|INBOX"/);
  assert.equal(p.list.querySelector('.rows').scrollTop, 211);
  t.mock.timers.tick(120);
  await p.answer([99]);
  assert.doesNotMatch(p.list.innerHTML, / inert/);
  assert.equal(p.selectionGroups()[0].latest.uid, 99);
  assert.equal(p.list.querySelector('.rows').scrollTop, 0);
});

test('index events during refresh keep the coverage and rows mounted', async t => {
  const p = searchFixture(t);
  p.type('31415');
  t.mock.timers.tick(180);
  await p.answer([7]);
  const rows = p.list.querySelector('.rows');
  const progress = complete => p.onMailEvent({ type: 'searchIndex', accountId: 'a', folder: 'INBOX',
    indexing: { indexed: 300, total: 300, complete, running: !complete } });
  progress(false);
  t.mock.timers.tick(150);
  for (const complete of [false, true]) {
    progress(complete);
    p.renderList(); // Other sync events may also request a render during debounce.
    assert.match(p.list.innerHTML, /search-coverage/);
    assert.doesNotMatch(p.list.innerHTML, /正在建立本地搜索索引/);
    assert.equal(p.list.querySelector('.rows'), rows);
    assert.equal(p.currentList()[0].uid, 7);
  }
  t.mock.timers.tick(150);
  t.mock.timers.tick(180);
  await p.answer([7]);
  assert.equal(p.list.querySelector('.rows'), rows);
  preserved(p);
});

test('failed edits discard provisional rows and only confirmed empty results say no matches', async t => {
  const p = searchFixture(t);
  p.type('one');
  t.mock.timers.tick(180);
  await p.answer([7]);
  p.type('two');
  t.mock.timers.tick(180);
  p.pending.shift().reject(new Error('offline'));
  await p.settle();
  assert.equal(p.list.attributes.has('aria-busy'), false);
  assert.match(p.list.innerHTML, /offline/);
  assert.doesNotMatch(p.list.innerHTML, /data-open=|没有匹配|search-coverage/);
  p.type('three');
  t.mock.timers.tick(180);
  await p.answer([]);
  assert.match(p.list.innerHTML, /没有匹配/);
  preserved(p);
});

test('scope changes and clearing a query immediately drop previous rows and coverage', async t => {
  const p = searchFixture(t);
  p.type('one');
  t.mock.timers.tick(180);
  await p.answer([7]);
  p.onSearchOptionsChange({ target: { id: 'search-scope', value: 'all' } });
  assert.doesNotMatch(p.list.innerHTML, /data-open=|search-coverage|没有匹配/);
  t.mock.timers.tick(180);
  await p.answer([8]);
  p.type('three');
  assert.equal(p.list.attributes.get('aria-busy'), 'true');
  p.type('');
  assert.equal(p.list.attributes.has('aria-busy'), false);
  assert.doesNotMatch(p.list.innerHTML, /search-coverage|data-open="a\|8\|INBOX"/);
  assert.match(p.list.innerHTML, /data-open="a\|1\|INBOX"/);
});

test('list refresh preserves a composing input, marked text and selection', t => {
  const p = page(); t.after(() => p.close());
  p.listeners.compositionstart({ target: p.q });
  p.q.nativeInput('jiangzheng', 0, 10, 'backward');
  p.renderList();
  preserved(p);
  assert.equal(p.q.value, 'jiangzheng');
  assert.deepEqual([p.q.selectionStart, p.q.selectionEnd, p.q.selectionDirection], [0, 10, 'backward']);
  assert.equal(p.S.query, '');
});

test('ordinary typing preserves the input and a non-collapsed selection', t => {
  const p = page(); t.after(() => p.close());
  p.q.nativeInput('合同报告', 1, 3, 'backward');
  p.listeners.input({ target: p.q, isComposing: false });
  preserved(p);
  assert.equal(p.S.query, '合同报告');
  assert.deepEqual([p.q.selectionStart, p.q.selectionEnd, p.q.selectionDirection], [1, 3, 'backward']);
});

test('background unread updates leave the composing search input untouched', t => {
  const p = page(); t.after(() => p.close());
  p.listeners.compositionstart({ target: p.q });
  p.q.nativeInput('jiangzheng');
  p.onMailEvent({ type: 'unread', accountId: 'a', count: 7 });
  preserved(p);
  assert.equal(p.S.live.a.unread, 7);
  assert.equal(p.q.value, 'jiangzheng');
});

test('a pending search result can render while the next word is composing', async t => {
  let finish;
  const pending = new Promise(resolve => { finish = resolve; });
  const p = page(async cmd => cmd === 'search_mail' ? pending : undefined); t.after(() => p.close());
  p.S.query = '合同';
  p.q.nativeInput('合同');
  p.requestServerSearch();
  await sleep(210);
  p.listeners.compositionstart({ target: p.q });
  p.q.nativeInput('合同jiangzheng');
  finish({ items: [], coverage: [], hasMore: false });
  await sleep(5);
  assert.equal(p.S.searchPage?.hasMore, false, 'the response was processed');
  preserved(p);
  assert.equal(p.q.value, '合同jiangzheng');
  assert.equal(p.S.query, '合同');
});

test('composition commit and final input submit the Chinese query once', t => {
  const p = page(); t.after(() => p.close());
  p.listeners.compositionstart({ target: p.q });
  p.q.nativeInput('jiangzheng');
  p.listeners.input({ target: p.q, isComposing: true });
  assert.equal(p.S.query, '');
  p.q.nativeInput('蒋政');
  p.listeners.compositionend({ target: p.q });
  const seq = p.S.searchSeq;
  p.listeners.input({ target: p.q, isComposing: false });
  preserved(p);
  assert.equal(p.S.query, '蒋政');
  assert.equal(p.S.searchComposing, false);
  assert.equal(p.S.searchSeq, seq, 'the final browser input does not restart the committed search');
});

for (const mode of ['composition flag', 'isComposing', 'WebKit keyCode 229']) {
  test(`Escape remains available to the input method with ${mode}`, t => {
    const p = page(); t.after(() => p.close());
    if (mode === 'composition flag') p.listeners.compositionstart({ target: p.q });
    const event = p.key('Escape', mode === 'isComposing' ? { isComposing: true } : mode === 'WebKit keyCode 229' ? { keyCode: 229 } : {});
    assert.equal(p.S.searching, true);
    assert.equal(event.defaultPrevented, false, 'the input method handles candidate cancellation');
    preserved(p);
  });
}

test('Escape closes search after the input method finishes', t => {
  const p = page(); t.after(() => p.close());
  p.listeners.compositionstart({ target: p.q });
  p.q.nativeInput('蒋政');
  p.listeners.compositionend({ target: p.q });
  p.key('Escape');
  assert.equal(p.S.searching, false);
  assert.equal(p.S.query, '');
  assert.equal(p.list.querySelector('#q'), null);
});

test('navigation clears the composition state before a new search opens', t => {
  const p = page(); t.after(() => p.close());
  p.listeners.compositionstart({ target: p.q });
  p.resetProductivityNavigation();
  p.renderList();
  p.S.searching = true;
  p.renderList();
  const q = p.list.querySelector('#q');
  q.nativeInput('报告');
  p.listeners.input({ target: q, isComposing: false });
  assert.equal(p.S.searchComposing, false);
  assert.equal(p.S.query, '报告');
});

test('an inactive retained input follows a newly selected saved query', t => {
  const p = page(); t.after(() => p.close());
  p.document.activeElement = {};
  p.S.query = '智能文件夹';
  p.renderList();
  assert.equal(p.list.querySelector('#q') === p.q, true);
  assert.equal(p.q.value, '智能文件夹');
  assert.equal(p.q.writes.value, 1);
  p.renderList();
  assert.equal(p.q.writes.value, 1, 'an unchanged inactive value is not rewritten');
});
