const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const draftHelper = require('../ui/compose-draft.js');
const editorHelper = require('../ui/compose-editor.js');
const recipientsHelper = require('../ui/recipients.js');
const searchHelper = require('../ui/mail-search.js');
const selectionHelper = require('../ui/mail-selection.js');
const operationsHelper = require('../ui/mail-operations.js');
const viewsHelper = require('../ui/views.js');
const prefsHelper = require('../ui/prefs.js');
const bodyCacheHelper = require('../ui/body-cache.js');
const rulesHelper = require('../ui/rules.js');
const threadsHelper = require('../ui/threads.js');
const extrasHelper = require('../ui/compose-extras.js');
const readerNavHelper = require('../ui/reader-nav.js');
const readerMotionHelper = require('../ui/reader-motion.js');
const quoteHelper = require('../ui/compose-quote.js');
const sessionHelper = require('../ui/compose-session.js');

const decode = (text) =>
  String(text).replace(/&(amp|lt|gt|quot|#39);/g, (_, entity) =>
    ({ amp: '&', lt: '<', gt: '>', quot: '"', '#39': "'" })[entity]);

const activeTimers = new Set();
const trackedSetTimeout = (fn, ms, ...rest) => {
  const t = setTimeout(() => {
    activeTimers.delete(t);
    fn(...rest);
  }, ms);
  activeTimers.add(t);
  return t;
};
const trackedClearTimeout = (t) => {
  activeTimers.delete(t);
  clearTimeout(t);
};
test.afterEach(() => {
  for (const t of activeTimers) clearTimeout(t);
  activeTimers.clear();
});

function createHarness(customInvoke = null, extraWindow = {}) {
  const listeners = {};
  const calls = [];
  const toasts = [];
  const storage = new Map();
  let confirmResult = true;

  class Element {
    constructor(tagName, attributes = {}, ownerDoc = null) {
      this.tagName = String(tagName).toUpperCase();
      this.attributes = { ...attributes };
      this.ownerDocument = ownerDoc || document;
      this.children = [];
      this.parentElement = null;
      this.dataset = {};
      for (const [k, v] of Object.entries(this.attributes)) {
        if (k.startsWith('data-')) {
          this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = v;
        }
      }
      this.id = this.attributes.id || '';
      this.name = this.attributes.name || '';
      this.type = this.attributes.type || (this.tagName === 'BUTTON' ? 'submit' : '');
      this.value = this.attributes.value || '';
      this.hidden = 'hidden' in this.attributes;
      this.disabled = 'disabled' in this.attributes;
      this.checked = 'checked' in this.attributes;
      this.required = 'required' in this.attributes;
      this.scrollTop = 0;
      this.scrollHeight = 900;
      this.clientHeight = 500;
      this.offsetWidth = 160;
      this.offsetHeight = 120;
      this.selectionStart = 0;
      this.selectionEnd = 0;
      this.style = {
        setProperty(k, v) { this[k] = v; },
        removeProperty(k) { delete this[k]; },
        getPropertyValue(k) { return this[k] || ''; },
      };
      this._events = {};
      this._classes = new Set((this.attributes.class || '').split(/\s+/).filter(Boolean));
      const classes = this._classes;
      this.classList = {
        contains: (n) => classes.has(n),
        add: (...ns) => ns.forEach((n) => n && classes.add(n)),
        remove: (...ns) => ns.forEach((n) => classes.delete(n)),
        toggle: (n, force) => {
          const on = force ?? !classes.has(n);
          if (on) classes.add(n);
          else classes.delete(n);
          return on;
        },
      };
    }
    get className() { return [...this._classes].join(' '); }
    set className(v) {
      this.attributes.class = String(v || '');
      this._classes.clear();
      for (const n of String(v || '').split(/\s+/).filter(Boolean)) this._classes.add(n);
    }
    get parentNode() { return this.parentElement; }
    get firstChild() { return this.children[0] || null; }
    get nextSibling() {
      if (!this.parentElement) return null;
      const idx = this.parentElement.children.indexOf(this);
      return idx >= 0 ? this.parentElement.children[idx + 1] || null : null;
    }
    get isConnected() {
      return roots.includes(this) || !!this.parentElement?.isConnected;
    }
    get childElementCount() { return this.children.filter((c) => c.tagName !== '#TEXT').length; }
    get elements() {
      const controls = this.querySelectorAll('input,select,textarea,button');
      const map = [...controls];
      for (const c of controls) if (c.name) map[c.name] = c;
      map.namedItem = (name) => controls.find((c) => c.name === name || c.id === name) || null;
      return map;
    }
    appendChild(child) {
      if (child.parentElement) child.remove();
      child.parentElement = this;
      this.children.push(child);
      return child;
    }
    append(...nodes) { nodes.forEach((n) => this.appendChild(n)); }
    insertBefore(node, ref) {
      if (node.parentElement) node.remove();
      node.parentElement = this;
      const idx = ref ? this.children.indexOf(ref) : -1;
      if (idx >= 0) this.children.splice(idx, 0, node);
      else this.children.push(node);
      return node;
    }
    insertAdjacentHTML(position, html) {
      const tmp = new Element('div', {}, this.ownerDocument);
      tmp.innerHTML = html;
      const nodes = [...tmp.children];
      if (position === 'beforeend') {
        for (const n of nodes) this.appendChild(n);
      } else if (position === 'afterend' && this.parentElement) {
        const ref = this.nextSibling;
        for (const n of nodes) this.parentElement.insertBefore(n, ref);
      }
    }
    remove() {
      if (this.parentElement) {
        const parent = this.parentElement;
        parent.children = parent.children.filter((c) => c !== this);
        if (!parent.children.length) parent._html = '';
        this.parentElement = null;
      }
    }
    cloneNode(deep = false) {
      const copy = new Element(this.tagName, this.attributes, this.ownerDocument);
      copy._html = this._html;
      copy._text = this._text;
      if (deep) {
        for (const child of this.children) copy.appendChild(child.cloneNode(true));
      }
      return copy;
    }
    get textContent() {
      return this._text ?? this.children.map((c) => c.textContent).join('');
    }
    set textContent(v) {
      this._text = String(v ?? '');
      this.children = [];
    }
    get outerHTML() {
      if (this.tagName === '#TEXT') return this.textContent;
      const tag = this.tagName.toLowerCase();
      const attrs = Object.entries(this.attributes).map(([k, v]) => (v === '' ? k : `${k}="${v}"`)).join(' ');
      return `<${tag}${attrs ? ' ' + attrs : ''}>${this.innerHTML}</${tag}>`;
    }
    set outerHTML(html) {
      if (!this.parentElement) return;
      const tmp = new Element('div', {}, this.ownerDocument);
      tmp.innerHTML = html;
      const parent = this.parentElement;
      const idx = parent.children.indexOf(this);
      this.parentElement = null;
      const replacements = tmp.children.map((c) => { c.parentElement = parent; return c; });
      parent.children.splice(idx, 1, ...replacements);
    }
    get innerHTML() {
      if (this._html !== undefined && !this.children.length) return this._html;
      return this._html ?? '';
    }
    set innerHTML(html) {
      const str = String(html ?? '');
      this._html = str;
      this._text = undefined;
      for (const c of this.children) c.parentElement = null;
      this.children = [];
      const stack = [this];
      const voidTags = new Set(['input', 'img', 'br', 'hr', 'meta', 'link', 'col', 'source']);
      for (const match of str.matchAll(/<\/?([\w-]+)([^>]*)>|([^<]+)/g)) {
        if (match[3]) {
          const text = new Element('#text', {}, this.ownerDocument);
          text.textContent = decode(match[3]);
          text.parentElement = stack.at(-1);
          stack.at(-1).children.push(text);
        } else if (match[0].startsWith('</')) {
          if (stack.length > 1) {
            const closing = stack.pop();
            if (closing.tagName === 'TEXTAREA') closing.value = closing.textContent.replace(/\r\n?/g, '\n').replace(/^\n/, '');
            if (closing.tagName === 'SELECT') {
              const opts = closing.querySelectorAll('option');
              closing.value = (opts.find((o) => 'selected' in o.attributes) || opts[0])?.value || '';
            }
          }
        } else {
          const tag = match[1].toLowerCase();
          const attrs = {};
          for (const attr of match[2].matchAll(/([\w:-]+)(?:="([^"]*)"|'([^']*)')?/g)) {
            attrs[attr[1]] = decode(attr[2] ?? attr[3] ?? '');
          }
          const el = new Element(tag, attrs, this.ownerDocument);
          el.parentElement = stack.at(-1);
          stack.at(-1).children.push(el);
          if (!voidTags.has(tag) && !match[0].endsWith('/>')) stack.push(el);
        }
      }
    }
    getAttribute(name) {
      if (name === 'src' && this._src !== undefined) return this._src;
      return name in this.attributes ? this.attributes[name] : null;
    }
    setAttribute(name, value) {
      const s = String(value);
      this.attributes[name] = s;
      if (name === 'id') this.id = s;
      if (name === 'src') this._src = s;
      if (name.startsWith('data-')) {
        this.dataset[name.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = s;
      }
    }
    hasAttribute(name) { return name in this.attributes; }
    toggleAttribute(name, force) {
      const on = force ?? !this.hasAttribute(name);
      if (on) this.setAttribute(name, '');
      else this.removeAttribute(name);
      return on;
    }
    removeAttribute(name) {
      delete this.attributes[name];
      if (name.startsWith('data-')) {
        delete this.dataset[name.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())];
      }
    }
    get src() { return this._src ?? this.attributes.src ?? ''; }
    set src(v) { this._src = String(v); this.attributes.src = String(v); }
    matches(selector) {
      if (!selector || this.tagName === '#TEXT') return false;
      return selector.split(',').some((rawPart) => {
        let part = rawPart.trim();
        if (!part) return false;
        let notExpr = null;
        part = part.replace(/:not\(([^)]+)\)/g, (_, inner) => { notExpr = inner; return ''; });
        if (notExpr && this.matches(notExpr)) return false;
        const attrs = [...part.matchAll(/\[([\w-]+)(?:(\^=|=)["']?([^\]"']*?)["']?(?:\s+i)?)?\]/g)];
        const caseInsensitive = [...part.matchAll(/\[([\w-]+)(?:\^=|=)["']?[^\]"']*?["']?(\s+i)?\]/g)].map((m) => !!m[2]);
        part = part.replace(/\[[^\]]+\]/g, '');
        const tag = part.match(/^[\w-]+/)?.[0];
        if (tag && this.tagName !== tag.toUpperCase()) return false;
        if ([...part.matchAll(/#([\w-]+)/g)].some((m) => m[1] !== this.id)) return false;
        if ([...part.matchAll(/\.([\w-]+)/g)].some((m) => !this.classList.contains(m[1]))) return false;
        return attrs.every(([, key, op, expected], idx) => {
          const actual = key.startsWith('data-')
            ? this.dataset[key.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())]
            : key === 'hidden'
              ? (this.hidden ? '' : undefined)
              : this.attributes[key];
          if (actual === undefined) return false;
          if (op === undefined) return true;
          const a = caseInsensitive[idx] ? String(actual).toLowerCase() : String(actual);
          const b = caseInsensitive[idx] ? String(expected).toLowerCase() : String(expected);
          return op === '^=' ? a.startsWith(b) : a === b;
        });
      });
    }
    closest(selector) {
      return this.matches(selector) ? this : this.parentElement?.closest(selector) || null;
    }
    querySelectorAll(selector) {
      const alternatives = selector.split(',').map((part) => part.trim().split(/\s+(?![^\[]*\])/).filter(Boolean));
      const found = [];
      const visit = (parent) => {
        for (const child of parent.children) {
          if (child.tagName === '#TEXT') continue;
          const ok = alternatives.some((parts) => {
            if (!child.matches(parts.at(-1))) return false;
            let cur = child.parentElement;
            for (let i = parts.length - 2; i >= 0; i--) {
              cur = cur?.closest(parts[i]) || null;
              if (!cur) return false;
              cur = cur.parentElement;
            }
            return true;
          });
          if (ok) found.push(child);
          visit(child);
        }
      };
      visit(this);
      return found;
    }
    querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
    contains(el) { return el === this || this.children.some((c) => c.contains?.(el)); }
    focus() { document.activeElement = this; }
    setSelectionRange(s, e) { this.selectionStart = s; this.selectionEnd = e; }
    getBoundingClientRect() { return { left: 0, top: 0, right: 200, bottom: 40, width: 200, height: 40 }; }
    scrollIntoView(opts) { this._scrolledIntoView = opts || true; }
    scrollTo(opts) { if (typeof opts?.top === 'number') this.scrollTop = opts.top; }
    addEventListener(type, fn) { (this._events[type] ||= []).push(fn); }
    dispatch(type, event = {}) {
      const ev = { type, target: this, preventDefault() { this.defaultPrevented = true; }, stopPropagation() { this.stopped = true; }, ...event };
      for (const fn of this._events[type] || []) fn(ev);
      return ev;
    }
    click(extra = {}) {
      if (this.disabled) return;
      return listeners.click?.({
        target: this,
        detail: 1,
        preventDefault() {},
        stopPropagation() {},
        ...extra,
      });
    }
  }

  const document = {
    activeElement: null,
    documentElement: { dataset: {} },
    createElement: (tag) => new Element(tag),
    addEventListener: (name, fn) => { listeners[name] = fn; },
    execCommand: () => true,
  };

  const appRoot = new Element('div', { id: 'app', class: 'app' }, document);
  const sidebar = new Element('aside', { id: 'sidebar', class: 'sidebar' }, document);
  const list = new Element('section', { id: 'list', class: 'list' }, document);
  const reader = new Element('main', { id: 'reader', class: 'reader' }, document);
  const overlay = new Element('div', { id: 'overlay' }, document);
  const composeHost = new Element('div', { id: 'compose-host', class: 'compose-host', hidden: '' }, document);
  const composeDock = new Element('div', { id: 'compose-dock', class: 'compose-dock', hidden: '' }, document);
  const toastEl = new Element('div', { id: 'toast', hidden: '' }, document);
  const body = new Element('body', {}, document);
  appRoot.append(sidebar, list, reader);
  body.append(appRoot, overlay, composeHost, composeDock, toastEl);
  document.body = body;
  const roots = [body];
  document.querySelector = (sel) => (body.matches(sel) ? body : body.querySelector(sel));
  document.querySelectorAll = (sel) => body.querySelectorAll(sel);

  const invoke = async (cmd, args) => {
    calls.push({ cmd, args });
    if (customInvoke) {
      const custom = await customInvoke(cmd, args);
      if (custom !== undefined) return custom;
    }
    if (cmd === 'get_prefs') return { autostart: false, tray: true, notify: true, notifyContent: 'full', dnd: false, dndStart: '22:00', dndEnd: '08:00', undoSendSeconds: 10, mutedAccounts: [], notifyFolders: {} };
    if (cmd === 'enqueue_send') return { id: 'send-1', accountId: args.draft.accountId, status: 'buffered', version: 1, deadline: Date.now() + 5000 };
    if (cmd === 'save_draft') return { accountId: args.draft.accountId, receiveEpoch: 1, folder: 'Drafts', uid: 88, uidValidity: 1, messageId: '<d88@test>' };
    if (cmd === 'compose_recovery_save') return args.input || null;
    if (cmd === 'compose_recovery_remove' || cmd === 'delete_draft' || cmd === 'release_attachments' || cmd === 'remove_account') return null;
    if (cmd === 'compose_recovery_list' || cmd === 'list_saved_views' || cmd === 'list_mail_reminders' || cmd === 'list_active_sends' || cmd === 'get_rules') return [];
    if (cmd === 'list_folders') return [{ path: 'INBOX', name: '收件箱', role: 'inbox' }, { path: 'Archive', name: '归档', role: 'archive' }, { path: 'Drafts', name: '草稿箱', role: 'drafts' }, { path: 'Trash', name: '已删除', role: 'trash' }];
    if (cmd === 'list_messages') return { items: [], hasMore: false };
    if (cmd === 'search_mail') return { items: [], coverage: [], hasMore: false, nextCursor: null, catalogIncomplete: [] };
    if (cmd === 'sidebar_counts') return { accounts: [] };
    if (cmd === 'execute_mail_operation') return { items: (args.request?.items || []).map((source) => ({ source, status: 'succeeded' })) };
    if (cmd === 'set_flag') return { seen: args.seen ?? true, flagged: args.flagged ?? false, flagsRevision: 10 };
    if (cmd === 'save_attachment') return `/Users/test/Downloads/att-${args.index}.pdf`;
    if (cmd === 'clean_html') return `<div>${args.html || ''}</div>`;
    if (cmd === 'contacts_list' || cmd === 'groups_list') return [];
    return null;
  };

  const safeSetTimeout = trackedSetTimeout;

  const windowObj = {
    innerWidth: 1280,
    innerHeight: 860,
    addEventListener: () => {},
    requestAnimationFrame: (cb) => safeSetTimeout(cb, 0),
    cancelAnimationFrame: (id) => trackedClearTimeout(id),
    matchMedia: () => ({ matches: true }),
    MailPulseDraft: draftHelper,
    MailPulseEditor: editorHelper,
    MailBeaconRecipients: recipientsHelper,
    MailBeaconSearch: searchHelper,
    MailBeaconSelection: selectionHelper,
    MailBeaconOperations: operationsHelper,
    MailBeaconViews: viewsHelper,
    MailBeaconPrefs: prefsHelper,
    MailBeaconBodyCache: bodyCacheHelper,
    MailBeaconRules: rulesHelper,
    MailBeaconThreads: threadsHelper,
    MailBeaconExtras: extrasHelper,
    MailBeaconReaderNav: readerNavHelper,
    MailBeaconReaderMotion: readerMotionHelper,
    MailPulseQuote: {
      ...quoteHelper,
      createQuote: ({ html = '', text = '', header = '' } = {}) => ({
        html: html || `<div class="mailpulse-original">${text}</div>`,
        text,
        header,
        rich: !!html,
        cids: [],
        notice: '',
      }),
    },
    MailBeaconComposeSession: sessionHelper,
    __TAURI__: { core: { invoke }, event: { listen: async () => () => {} } },
    ...extraWindow,
  };

  const context = vm.createContext({
    window: windowObj,
    document,
    console,
    URL,
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    CSS: { escape: (s) => String(s) },
    navigator: { clipboard: { writeText: async (text) => { calls.push({ cmd: 'clipboard', text }); } } },
    localStorage: {
      getItem: (k) => storage.get(k) ?? null,
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    confirm: () => confirmResult,
    setTimeout: safeSetTimeout,
    clearTimeout: trackedClearTimeout,
    structuredClone,
  });

  const appSrc = fs.readFileSync(path.join(__dirname, '../ui/app.js'), 'utf8');
  vm.runInContext(
    `${appSrc.slice(0, appSrc.indexOf('(async function boot()'))}
     const _origToast = toast;
     toast = function(msg, isErr) { recordToast(msg, !!isErr); _origToast(msg, isErr); };
     globalThis.api = {
       S, render, renderSidebar, renderList, renderReader, openSettings, openCompose, openContacts, openShortcuts, offerBufferedDraft,
       onMailEvent, onAttachmentsDropped, hydrateRemoteImages, attachFrameLinkAndImageHandlers,
       bindLinkPreviewEvents, inComposeSheet, attachmentOptions, saveImagePrefs, loadImagePrefs,
       getOpenSeq: () => openSeq,
     };`,
    Object.assign(context, {
      recordToast: (msg, isErr) => toasts.push({ msg: String(msg), isErr }),
    })
  );

  const { S } = context.api;
  S.accounts = [
    { id: 'a1', kind: 'imap', receiveProtocol: 'imap', receiveEpoch: 1, name: 'Alice', email: 'alice@example.com', signature: 'Best, Alice' },
    { id: 'a2', kind: 'imap', receiveProtocol: 'imap', receiveEpoch: 1, name: 'Bob', email: 'bob@work.test', proxy: { enabled: true, kind: 'socks5', host: '127.0.0.1', port: 1080 } },
  ];
  S.acct = 'a1';
  S.folder = 'INBOX';
  S.live = { a1: { state: 'online', detail: 'IDLE', unread: 2 }, a2: { state: 'online', detail: 'IDLE', unread: 0 } };
  S.folders.a1 = [
    { path: 'INBOX', name: '收件箱', role: 'inbox' },
    { path: 'Archive', name: '归档', role: 'archive' },
    { path: 'Drafts', name: '草稿箱', role: 'drafts' },
    { path: 'Trash', name: '已删除', role: 'trash' },
  ];
  S.folders.a2 = [...S.folders.a1];

  return {
    ...context.api,
    Element,
    document,
    window: windowObj,
    overlay,
    composeHost,
    composeDock,
    reader,
    list,
    sidebar,
    listeners,
    calls,
    toasts,
    storage,
    setConfirm: (val) => { confirmResult = val; },
    $: (sel, root = document) => root.querySelector(sel),
    $$: (sel, root = document) => root.querySelectorAll(sel),
    key(keyName, opts = {}) {
      const ev = {
        key: keyName,
        keyCode: opts.keyCode ?? 0,
        isComposing: !!opts.isComposing,
        metaKey: !!opts.metaKey,
        ctrlKey: !!opts.ctrlKey,
        altKey: !!opts.altKey,
        shiftKey: !!opts.shiftKey,
        repeat: !!opts.repeat,
        target: opts.target || document.activeElement || document.body,
        preventDefault() { this.defaultPrevented = true; },
      };
      listeners.keydown(ev);
      return ev;
    },
  };
}

test('index.html loads image-lightbox.js before app.js and mock.js implements image IPC commands', async () => {
  const html = fs.readFileSync(path.join(__dirname, '../ui/index.html'), 'utf8');
  const lightboxIdx = html.indexOf('<script src="image-lightbox.js"></script>');
  const appIdx = html.indexOf('<script src="app.js"></script>');
  assert.ok(lightboxIdx > 0 && appIdx > lightboxIdx, 'image-lightbox.js must load before app.js');

  const mockSrc = fs.readFileSync(path.join(__dirname, '../ui/mock.js'), 'utf8');
  const mockCtx = vm.createContext({
    window: {},
    location: { search: '' },
    localStorage: { getItem: () => null, setItem: () => {} },
    console,
    setTimeout: trackedSetTimeout,
    clearTimeout: trackedClearTimeout,
    structuredClone,
    btoa: (s) => Buffer.from(s, 'binary').toString('base64'),
    encodeURIComponent,
  });
  vm.runInContext(mockSrc, mockCtx);
  const inv = mockCtx.window.__TAURI__.core.invoke;
  const fetched = await inv('fetch_mail_image', { accountId: 'a1', url: 'http://cdn.example.com/banner.png' });
  assert.ok(fetched.dataUrl.startsWith('data:image/png;base64,'));
  assert.equal(fetched.mime, 'image/png');
  const saved = await inv('save_inline_image', { src: fetched.dataUrl, accountId: 'a1', suggestedName: 'chart.png' });
  assert.match(saved, /Downloads\/chart\.png$/);
  const opened = await inv('open_inline_image', { src: fetched.dataUrl, accountId: 'a1' });
  assert.equal(opened, null);
});

test('BUG-2: IME composition (isComposing, keyCode 229, compositionstart) never closes modals, compose, or triggers picker/contacts filter prematurely', async () => {
  const h = createHarness();
  h.openSettings();
  const sigInput = h.$('.signature-form textarea');
  sigInput.focus();

  // Pressing Escape during IME composition or with keyCode 229 must NOT close settings
  h.key('Escape', { target: sigInput, isComposing: true });
  assert.ok(h.$('.settings-body'), 'isComposing Escape must keep settings open');
  h.key('Escape', { target: sigInput, keyCode: 229 });
  assert.ok(h.$('.settings-body'), 'keyCode 229 Escape must keep settings open');

  listenersComposition: {
    h.listeners.compositionstart({ target: sigInput });
    h.key('Escape', { target: sigInput });
    assert.ok(h.$('.settings-body'), 'active compositionstart target must block Escape');
    h.listeners.compositionend({ target: sigInput });
  }
  h.$('[data-action="overlay-close"]').click();
  assert.equal(h.overlay.innerHTML, '');

  // Contacts search input ignores composing input and runs once on compositionend
  await h.openContacts();
  const contactsQ = h.$('#contacts-q');
  const callsBefore = h.calls.filter((c) => c.cmd === 'contacts_list').length;
  contactsQ.value = 'zhang';
  h.listeners.compositionstart({ target: contactsQ });
  h.listeners.input({ target: contactsQ, isComposing: true });
  assert.equal(h.S.contactsUi.query, '', 'composing pinyin must not update contactsUi.query');
  contactsQ.value = '张三';
  h.listeners.compositionend({ target: contactsQ });
  assert.equal(h.S.contactsUi.query, '张三');
  clearTimeout(h.S.contactsUi.timer);
  assert.equal(h.calls.filter((c) => c.cmd === 'contacts_list').length, callsBefore);
  h.$('[data-action="overlay-close"]').click();

  // Compose Escape during IME never closes or prompts discard
  h.openCompose({ to: 'bob@example.com', subject: '测试' });
  const body = h.$('#c-body');
  body.focus();
  h.key('Escape', { target: body, isComposing: true });
  assert.ok(h.$('.compose-sheet'), 'compose remains open on IME Escape');
  h.key('Escape', { target: body, keyCode: 229 });
  assert.ok(h.$('.compose-sheet'), 'compose remains open on keyCode 229 Escape');
  h.$('[data-action="compose-close"]').click();
});

test('BUG-6: inline compose and #compose-quote-frame block single-key reader shortcuts and scope Escape to compose', () => {
  const h = createHarness();
  const msg = { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uid: 10, uidValidity: 1, subject: 'Hello', fromName: 'Sender', fromAddr: 's@example.com', date: 1000, seen: true, flagged: false };
  h.S.lists.set('a1|INBOX', [msg]);
  h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 10, receiveEpoch: 1, uidValidity: 1 };
  h.S.msg = { subject: 'Hello', uidValidity: 1, from: { name: 'Sender', addr: 's@example.com' }, to: [], cc: [], date: 1000, text: 'Original text', html: '<p>Original HTML</p>' };
  h.render();

  h.openCompose({
    accountId: 'a1',
    to: 's@example.com',
    subject: 'Re: Hello',
    mode: 'inline',
    quote: { header: 'On today:', text: 'Original text', html: '<p>Original HTML</p>' },
  });
  const sheet = h.$('#compose-host .compose-sheet');
  assert.ok(sheet, 'inline compose mounted in #compose-host');
  assert.equal(h.composeHost.classList.contains('is-docked'), true, 'UX-10: #compose-host docks when reader message is open');

  const quoteFrame = h.$('#compose-quote-frame', sheet);
  const quoteDoc = { nodeType: 9 };
  const quoteLink = { ownerDocument: quoteDoc, closest: () => null };
  quoteFrame.contentDocument = quoteDoc;
  assert.equal(h.inComposeSheet(quoteLink, sheet), true, 'element inside quote iframe ownerDocument is recognized as inside compose');

  const opsBefore = h.calls.length;
  for (const k of ['Delete', 'Backspace', 'e', 's', 'j', 'k']) {
    h.key(k, { target: quoteLink });
  }
  const toolbarBtn = h.$('[data-action="add-attachment"]', sheet);
  h.key('Delete', { target: toolbarBtn });
  assert.equal(
    h.calls.slice(opsBefore).filter((c) => ['execute_mail_operation', 'set_flag'].includes(c.cmd)).length,
    0,
    'reader delete/archive/star shortcuts must never fire from inline compose or quote iframe'
  );

  // Escape inside quote iframe closes untouched inline compose while keeping S.sel open
  h.key('Escape', { target: quoteLink });
  assert.equal(h.$('#compose-host .compose-sheet'), null, 'Escape inside quote iframe closes inline compose');
  assert.ok(h.S.sel, 'underlying reader selection remains open');
});

test('BUG-7: attachment tokens are released on rejected drops, failed edit-draft, and overwritten/closed _nextCompose', async () => {
  let failClean = false;
  const h = createHarness(async (cmd) => {
    if (cmd === 'draft_attachments') return [{ token: 'tok-draft-1', name: 'spec.pdf', size: 120 }];
    if (cmd === 'clean_html' && failClean) throw new Error('sanitize failed');
    return undefined;
  });

  const plain = (v) => JSON.parse(JSON.stringify(v));
  // 1. Dropped attachments with no compose open -> released immediately
  h.onAttachmentsDropped([{ token: 'drop-no-compose', name: 'a.txt', size: 10 }]);
  assert.deepEqual(plain(h.calls.filter((c) => c.cmd === 'release_attachments').at(-1).args), { tokens: ['drop-no-compose'] });

  // 2. Dropped attachments when compose is collapsed or busy -> released immediately
  h.openCompose({ to: 'a@b.com', subject: 'Draft 1' });
  const sheet = h.$('.compose-sheet');
  sheet.dataset.busy = 'true';
  h.onAttachmentsDropped([{ token: 'drop-busy', name: 'b.txt', size: 10 }]);
  assert.deepEqual(plain(h.calls.filter((c) => c.cmd === 'release_attachments').at(-1).args), { tokens: ['drop-busy'] });
  sheet.dataset.busy = 'false';

  // 3. edit-draft while activeCompose() exists does NOT invoke draft_attachments
  h.S.sel = { accountId: 'a1', folder: 'Drafts', uid: 55 };
  h.S.lists.set('a1|Drafts', [{ accountId: 'a1', folder: 'Drafts', uid: 55, subject: 'Saved' }]);
  h.S.msg = { subject: 'Saved', uidValidity: 1, from: { name: 'A', addr: 'alice@example.com' }, to: [], cc: [], bcc: [], html: '<p>Hi</p>', attachments: [{ index: 0, name: 'spec.pdf', size: 120 }] };
  h.renderReader();
  const editBtn = new h.Element('button', { 'data-action': 'edit-draft' }, h.document);
  h.reader.appendChild(editBtn);
  await editBtn.click();
  assert.equal(h.calls.some((c) => c.cmd === 'draft_attachments'), false, 'active compose blocks draft_attachments');

  // 4. Overwriting _nextCompose and closing compose releases queued _nextCompose tokens
  h.openCompose({ to: 'next1@b.com', attachments: [{ kind: 'file', token: 'tok-next-1', name: 'n1.pdf', size: 5 }] });
  h.openCompose({ to: 'next2@b.com', attachments: [{ kind: 'file', token: 'tok-next-2', name: 'n2.pdf', size: 6 }] });
  assert.ok(h.calls.some((c) => c.cmd === 'release_attachments' && c.args.tokens.includes('tok-next-1')), 'overwritten _nextCompose releases token');
  h.$('[data-action="compose-close"]', sheet).click();
  assert.ok(h.calls.some((c) => c.cmd === 'release_attachments' && c.args.tokens.includes('tok-next-2')), 'closing compose releases _nextCompose token');

  // 5. edit-draft failure after draft_attachments releases picked tokens in finally
  failClean = true;
  await editBtn.click();
  assert.ok(h.calls.some((c) => c.cmd === 'release_attachments' && c.args.tokens.includes('tok-draft-1')), 'failed edit-draft releases picked tokens');
});

test('BUG-8: remove_account increments openSeq and purges all account caches, search snapshot, drafts, and active compose', async () => {
  const h = createHarness();
  const m1 = { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uid: 1, uidValidity: 1, subject: 'S1', fromAddr: 'x@y.com', date: 1 };
  h.S.lists.set('a1|INBOX', [m1]);
  h.S.localSnapshots.set('a1|INBOX', { items: [m1] });
  h.S.previews.set('a1|INBOX|1', 'preview');
  h.S.sidebarCounts.set('a1', { unread: 2 });
  h.S.results.set('__search', { query: 'S1', items: [m1] });
  h.S.outbox = [{ id: 9, accountId: 'a1', sendAt: 99999 }];
  h.offerBufferedDraft({ accountId: 'a1', folder: '__local_drafts', uid: 3 }, 'Undo', { silentToast: true });
  h.S.composeRecoveries = [{ sessionId: 'rec-1', accountId: 'a1', subject: 'Crash draft' }];
  h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 1 };
  h.S.msg = { subject: 'S1', from: { name: 'X', addr: 'x@y.com' }, to: [], cc: [], text: 'body' };

  // Open a reply tied to a1 in #compose-host so Settings can also open in #overlay
  h.openCompose({ accountId: 'a1', to: 'x@y.com', subject: 'Re: S1', mode: 'inline', quoteSource: { accountId: 'a1', folder: 'INBOX', uid: 1 } });
  assert.ok(h.$('#compose-host .compose-sheet'));

  const seqBefore = h.getOpenSeq();
  h.openSettings();
  await h.$('[data-remove="a1"]').click();

  assert.ok(h.getOpenSeq() > seqBefore, 'openSeq incremented to invalidate in-flight openMessage');
  assert.equal(h.S.accounts.length, 1);
  assert.equal(h.S.accounts[0].id, 'a2');
  assert.equal(h.S.folders.a1, undefined);
  assert.equal(h.S.sidebarCounts.has('a1'), false);
  assert.equal(h.S.localSnapshots.has('a1|INBOX'), false);
  assert.equal(h.S.previews.has('a1|INBOX|1'), false);
  assert.equal(h.S.results.has('__search'), false);
  assert.equal(h.S.outbox.length, 0);
  assert.equal(h.S.bufferDrafts.length, 0);
  assert.equal(h.S.composeRecoveries.length, 0);
  assert.equal(h.S.sel, null);
  assert.equal(h.S.msg, null);
  assert.equal(h.$('#compose-host .compose-sheet'), null, 'compose tied to removed account quoteSource is closed');
});

test('deleting a local draft during restore keeps the new selection and releases unneeded tokens', async () => {
  let finishDelete, finishRestore;
  const deletion = new Promise(resolve => { finishDelete = resolve; });
  const restore = new Promise(resolve => { finishRestore = resolve; });
  const h = createHarness(async cmd => {
    if (cmd === 'delete_draft') return deletion;
    if (cmd === 'get_message') return restore;
    if (cmd === 'draft_attachments') return [{ token: 'late-file', name: 'test.txt', size: 10 }];
  });
  const local = { accountId: 'a1', folder: '__local_drafts', uid: 11, subject: '草稿' };
  h.S.folder = local.folder;
  h.S.folders.a1.push({ path: local.folder, name: '本地草稿', role: 'local-drafts' });
  h.S.lists.set('a1|__local_drafts', [local]);
  h.S.sel = local;
  h.S.msg = { subject: local.subject, from: { addr: 'alice@example.com' }, to: [], cc: [], text: 'draft' };
  h.renderReader();
  h.offerBufferedDraft(local, local.subject, { silentToast: true });
  const opening = h.$('[data-buffer-draft]').click();
  const deleting = h.$('[data-action="delete-local-draft"]', h.reader).click();
  const selected = { accountId: 'a1', folder: 'INBOX', uid: 12, subject: '新邮件' };
  h.S.lists.set('a1|INBOX', [selected]);
  h.S.folder = 'INBOX';
  h.S.sel = selected;
  h.S.msg = { ...h.S.msg, subject: selected.subject };
  finishDelete(null);
  await deleting;
  finishRestore({ text: 'old draft', attachments: [{ index: 0 }] });
  await opening;
  assert.equal(h.S.sel?.uid, 12);
  assert.equal(h.S.msg?.subject, '新邮件');
  assert.equal(h.$('.compose-sheet'), null);
  assert.ok(h.calls.some(c => c.cmd === 'release_attachments' && c.args.tokens.includes('late-file')));
});

test('BUG-9 & BUG-10: flags sync updates __search and prunes __unread/__starred; delete-local-draft falls back to INBOX', async () => {
  const h = createHarness();
  const m1 = { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uid: 10, uidValidity: 1, seen: false, flagged: true, subject: 'A' };
  const m2 = { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uid: 20, uidValidity: 1, seen: false, flagged: true, subject: 'B' };
  h.S.lists.set('a1|INBOX', [{ ...m1 }, { ...m2 }]);
  h.S.lists.set('a1|__unread', [{ ...m1 }, { ...m2 }]);
  h.S.lists.set('a1|__starred', [{ ...m1 }, { ...m2 }]);
  h.S.results.set('__search', { query: 'test', items: [{ ...m1 }, { ...m2 }] });
  // Keep m2 selected so it stays visible while reading, whereas m1 is unselected and must be pruned
  h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 20 };

  h.onMailEvent({
    type: 'flags',
    accountId: 'a1',
    receiveEpoch: 1,
    uidValidity: 1,
    minUid: 1,
    flagsRevision: 5,
    items: [
      { uid: 10, seen: true, flagged: false },
      { uid: 20, seen: true, flagged: false },
    ],
  });

  const searchItems = h.S.results.get('__search').items;
  assert.equal(searchItems.find((x) => x.uid === 10).seen, true);
  assert.equal(searchItems.find((x) => x.uid === 10).flagged, false);
  assert.deepEqual(Array.from(h.S.lists.get('a1|__unread'), (x) => x.uid), [20], 'unselected read item pruned from __unread, selected retained');
  assert.deepEqual(Array.from(h.S.lists.get('a1|__starred'), (x) => x.uid), [20], 'unselected unstarred item pruned from __starred, selected retained');

  // BUG-10: deleting the last local draft exits __local_drafts to INBOX and increments openSeq
  const localDraft = { accountId: 'a1', receiveEpoch: 1, folder: '__local_drafts', uid: 1, subject: 'Local' };
  h.offerBufferedDraft({ ...localDraft, messageId: 'restored@example.test' }, 'Local', { silentToast: true });
  h.offerBufferedDraft({ ...localDraft, accountId: 'a2' }, 'Other', { silentToast: true });
  h.S.folder = '__local_drafts';
  h.S.folders.a1 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }, { path: '__local_drafts', name: '本地草稿', role: 'local-drafts' }];
  h.S.lists.set('a1|__local_drafts', [localDraft]);
  h.S.sel = { accountId: 'a1', folder: '__local_drafts', uid: 1 };
  h.S.msg = { subject: 'Local', from: { name: 'A', addr: 'alice@example.com' }, to: [], cc: [], text: 'draft' };
  h.renderReader();

  const seqBefore = h.getOpenSeq();
  await h.$('[data-action="delete-local-draft"]', h.reader).click();
  assert.ok(h.getOpenSeq() > seqBefore);
  assert.equal(h.S.folder, 'INBOX', 'automatically falls back to INBOX when __local_drafts disappears');
  assert.equal(h.S.sel, null);
  assert.deepEqual(Array.from(h.S.bufferDrafts, item => item.ref.accountId), ['a2']);
});

test('IMG-1, IMG-2, IMG-6, IMG-9, IMG-10: strict zero-script CSP without upgrade-insecure-requests, proxy/HTTP hydration, partial CID placeholder, and empty sender guard', async () => {
  let activeFetches = 0;
  let maxConcurrentFetches = 0;
  const h = createHarness(async (cmd, args) => {
    if (cmd === 'fetch_mail_image') {
      activeFetches++;
      maxConcurrentFetches = Math.max(maxConcurrentFetches, activeFetches);
      await new Promise((r) => trackedSetTimeout(r, 10));
      activeFetches--;
      return { dataUrl: `data:image/png;base64,fetched-${args.accountId}`, mime: 'image/png' };
    }
    return undefined;
  });

  // 1. Reader iframe sandbox + strict zero-script CSP + no upgrade-insecure-requests + empty sender guard (IMG-10)
  const m = { accountId: 'a2', receiveEpoch: 1, folder: 'INBOX', uid: 7, uidValidity: 1, subject: 'HTML Mail', fromAddr: '', date: 1000 };
  h.S.acct = 'a2';
  h.S.lists.set('a2|INBOX', [m]);
  h.S.sel = { accountId: 'a2', folder: 'INBOX', uid: 7 };
  h.S.msg = {
    subject: 'HTML Mail',
    uidValidity: 1,
    from: { name: 'NoAddr', addr: '   ' },
    to: [],
    cc: [],
    date: 1000,
    hasRemote: true,
    html: '<p>Hello <img src="http://img.example.com/1.png"></p>',
  };
  h.renderReader();

  let frame = h.$('#mail-frame', h.reader);
  assert.equal(frame.attributes.sandbox, 'allow-same-origin allow-popups allow-scripts');
  assert.match(frame.srcdoc, /script-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'/);
  assert.doesNotMatch(frame.srcdoc, /upgrade-insecure-requests/);
  assert.equal(h.$('[data-action="always-images"]', h.reader), null, 'IMG-10: empty sender address hides trust-sender button');

  // Attempt programmatic trust with empty addr -> must NOT pollute S.showImages with "from:"
  h.S.showImages.add('from:   ');
  h.saveImagePrefs();
  assert.deepEqual(JSON.parse(h.storage.get('mp.images') || '[]'), [], 'IMG-10: empty from: key never saved');
  h.S.showImages.delete('from:   ');

  // Allow images for this message -> verify CSP allows http: without upgrade-insecure-requests
  await h.$('[data-action="show-images"]', h.reader).click();
  frame = h.$('#mail-frame', h.reader);
  assert.match(frame.srcdoc, /img-src data: cid: https: http:/);
  assert.doesNotMatch(frame.srcdoc, /upgrade-insecure-requests/);

  // 2. hydrateRemoteImages: lazy data-src backfill + 6-way concurrency cap for proxy/http images
  const imgs = Array.from({ length: 10 }, (_, i) => {
    const img = new h.Element('img', i === 0
      ? { 'data-src': 'https://lazy.example.com/hero.png' }
      : { src: `https://cdn.example.com/pic-${i}.png` });
    img.complete = true;
    img.naturalWidth = 100;
    return img;
  });
  const fakeDoc = { querySelectorAll: (sel) => (sel === 'img' ? imgs : []) };
  const states = [];
  await h.hydrateRemoteImages(fakeDoc, 'a2', null, { onStatus: (st) => states.push(st) });
  assert.ok(maxConcurrentFetches <= 6 && maxConcurrentFetches >= 2, `concurrency capped at 6 (saw ${maxConcurrentFetches})`);
  assert.ok(imgs.every((img) => img.src.startsWith('data:image/png;base64,fetched-a2')), 'proxy account images hydrated via fetch_mail_image');
  assert.equal(states.at(-1)?.state, 'loaded');

  // 3. IMG-9: case-insensitive CID placeholder on partial mail
  const cidImg = new h.Element('img', { src: 'CID:UpperCaseBanner@test' });
  assert.equal(cidImg.matches('img[src^="cid:" i]'), true);
});

test('UX-1, UX-2, UX-3, UX-4: lightbox integration, nested link-image dedup, link phishing warning, save-all attachments, and sender trust revocation', async () => {
  const lightboxCalls = [];
  const h = createHarness(null, {
    MailImageLightbox: {
      open: (opts) => lightboxCalls.push(opts),
      close: () => {},
      isOpen: () => false,
    },
  });

  // Setup message with trusted sender and 2 attachments
  h.S.showImages.add('from:trusted@partner.com');
  h.saveImagePrefs();
  const m = { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uid: 30, uidValidity: 1, subject: 'Files', fromName: 'Partner', fromAddr: 'trusted@partner.com', date: 1000, seen: true };
  h.S.lists.set('a1|INBOX', [m]);
  h.S.sel = { accountId: 'a1', folder: 'INBOX', uid: 30 };
  h.S.msg = {
    subject: 'Files',
    uidValidity: 1,
    from: { name: 'Partner', addr: 'trusted@partner.com' },
    to: [{ name: 'Alice', addr: 'alice@example.com' }],
    cc: [],
    date: 1000,
    hasRemoteImages: true,
    html: '<p><img src="data:image/png;base64,AA=="></p>',
    attachments: [
      { index: 0, name: 'a.pdf', size: 100 },
      { index: 1, name: 'b.pdf', size: 200 },
    ],
  };
  h.renderReader();

  // UX-4: clickable sender-chip + copy-addr + save-all-attachments (UX-2)
  assert.ok(h.$('.sender-chip[data-action="show-person"]', h.reader), 'sender rendered as interactive chip');
  await h.$('[data-action="copy-addr"]', h.reader).click();
  assert.equal(h.calls.find((c) => c.cmd === 'clipboard')?.text, 'trusted@partner.com');

  await h.$('[data-action="save-all-attachments"]', h.reader).click();
  assert.equal(h.calls.filter((c) => c.cmd === 'save_attachment').length, 2, 'saves all attachments');

  // UX-2 & IMG-2: single-clicking standalone image opens MailImageLightbox; double-clicking linked image does NOT open external browser twice
  const standaloneImg = new h.Element('img', { src: 'data:image/png;base64,AA==', alt: 'Pic' });
  const linkAnchor = new h.Element('a', { href: 'https://promo.example.com' });
  const linkedImg = new h.Element('img', { src: 'data:image/png;base64,BB==', alt: 'Banner' });
  linkAnchor.appendChild(linkedImg);
  const rootDiv = new h.Element('div', {});
  rootDiv.append(standaloneImg, linkAnchor);
  const frameDoc = {
    querySelectorAll: (sel) => rootDiv.querySelectorAll(sel),
    addEventListener: (name, fn) => rootDiv.addEventListener(name, fn),
  };
  const mockFrame = new h.Element('iframe', {});
  h.attachFrameLinkAndImageHandlers(mockFrame, frameDoc, 'a1');

  rootDiv.dispatch('click', { target: standaloneImg, detail: 1 });
  assert.equal(lightboxCalls.length, 1, 'single click on standalone image opens MailImageLightbox');
  assert.equal(lightboxCalls[0].accountId, 'a1');

  // Simulate click(detail:1) followed immediately by dblclick on linkedImg
  rootDiv.dispatch('click', { target: linkedImg, detail: 1 });
  rootDiv.dispatch('dblclick', { target: linkedImg });
  assert.equal(lightboxCalls.length, 2, 'double click on linked image opens MailImageLightbox');
  assert.equal(h.calls.filter((c) => c.cmd === 'open_link').length, 0, 'cancelled pending link timer avoids opening browser on dblclick');

  // UX-3: phishing link hover shows .reader-link-preview.is-warn
  const phishRoot = new h.Element('div', {});
  const phishLink = new h.Element('a', { href: 'https://evil-login.biz/verify' });
  phishLink.textContent = 'https://paypal.com/security';
  phishRoot.appendChild(phishLink);
  h.bindLinkPreviewEvents(phishRoot);
  phishRoot.dispatch('mouseover', { target: phishLink });
  const previewBar = h.$('.reader-link-preview', h.reader);
  assert.ok(previewBar && !previewBar.hidden, 'link preview bar shown on hover');
  assert.equal(previewBar.classList.contains('is-warn'), true, 'mismatched domain text triggers phishing warning');
  assert.match(previewBar.textContent, /evil-login\.biz/);
});

test('UX-5, UX-6, UX-7, UX-8, UX-9: row hover triage, dynamic bulk unstar, search syntax chips, ? shortcut toggle, and read-only attachment-center preview', async () => {
  const h = createHarness(async (cmd, args) => {
    if (cmd === 'get_message_ref') {
      return {
        source: args.source,
        localOnly: true,
        readMarked: false,
        message: { subject: 'From Attachment Center', uidValidity: 9, from: { name: 'Boss', addr: 'boss@co.com' }, to: [], cc: [], date: 2000, text: 'Preview body', attachments: [] },
      };
    }
    return undefined;
  });

  const unreadStarred = { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uid: 101, uidValidity: 9, subject: 'Triage me', fromName: 'Boss', fromAddr: 'boss@co.com', date: 2000, seen: false, flagged: true };
  h.S.lists.set('a1|INBOX', [unreadStarred]);
  h.render();

  // UX-6: clicking row hover action [data-row-action="toggle-flagged"] toggles star WITHOUT opening mail or marking seen
  const starAct = h.$('.row [data-row-action="toggle-flagged"]', h.list);
  assert.ok(starAct, 'row hover actions rendered');
  await starAct.click();
  assert.equal(h.S.sel, null, 'row action must not open the message in reader');
  const flagOp = h.calls.find((c) => c.cmd === 'execute_mail_operation')?.args.request;
  assert.equal(flagOp?.action, 'flagged');
  assert.equal(flagOp?.value, false);

  // UX-7: batch mode with all-starred selection switches label & operation to unstar (value: false)
  unreadStarred.flagged = true;
  await h.$('[data-action="toggle-batch"]', h.list).click();
  assert.equal(h.S.batchMode, true);
  await h.$('[data-action="bulk-all"]', h.list).click();
  assert.match(h.$('[data-action="bulk-flagged"]', h.list).textContent, /取消星标/);
  await h.$('[data-action="bulk-flagged"]', h.list).click();
  assert.equal(h.calls.filter((c) => c.cmd === 'execute_mail_operation').at(-1).args.request.value, false, 'bulk star toggles off when all selected are starred');
  await h.$('[data-action="bulk-done"]', h.list).click();

  // UX-8: pressing Enter on #q with structured search syntax extracts chips
  await h.$('[data-action="search"]', h.sidebar).click();
  const q = h.$('#q', h.list);
  q.value = 'from:boss@co.com is:unread days:7 quarterly';
  q.focus();
  h.key('Enter', { target: q });
  assert.equal(h.S.query, 'quarterly');
  assert.equal(h.S.searchFilters.sender, 'boss@co.com');
  assert.equal(h.S.searchFilters.unreadOnly, true);
  assert.equal(h.S.searchFilters.relativeDays, 7);
  assert.ok(h.$('.search-chip-bar', h.list), 'active filter chips rendered');

  // UX-9: ? key opens and closes shortcut sheet
  h.document.activeElement = h.body;
  h.key('?', { target: h.reader });
  assert.ok(h.$('.shortcut-sheet', h.overlay), '? opens shortcut sheet');
  h.key('?', { target: h.overlay });
  assert.equal(h.overlay.innerHTML, '', '? closes open shortcut sheet');

  // UX-5: attachment center onSelectRow previews mail read-only without marking unread mail seen
  unreadStarred.seen = false;
  h.S.searching = false;
  h.S.folder = '__attachments';
  const opts = h.attachmentOptions();
  await opts.onSelectRow({
    source: { accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 9, uid: 101 },
    filename: 'report.pdf',
    sender: 'boss@co.com',
    messageDate: 2000,
  });
  assert.equal(h.calls.filter((c) => c.cmd === 'get_message_ref').at(-1).args.localOnly, true, 'attachment preview uses localOnly: true');
  assert.equal(unreadStarred.seen, false, 'unread status preserved');
  assert.match(h.reader.innerHTML, /From Attachment Center/);
});

test('UX-11 & UX-12: smart recipient paste & invalid chip warning, attachment dedupe & summary, missing attachment prompt, and dirty settings guard', async () => {
  const h = createHarness();
  h.openCompose({ accountId: 'a1', subject: '季度汇报' });
  const sheet = h.$('.compose-sheet');
  const toInput = h.$('#c-to', sheet);

  // UX-11: paste newline/semicolon separated addresses including an invalid address
  toInput.focus();
  h.listeners.paste({
    target: toInput,
    clipboardData: { getData: () => '"Zhang, San" <zhang@co.com>; bad-email\nalice@co.com\tzhang@co.com' },
    preventDefault() {},
  });
  assert.equal(toInput.value, '"Zhang, San" <zhang@co.com>, bad-email, alice@co.com', 'dedupes and preserves quoted comma name');
  assert.ok(h.$('.recipient-chip.is-invalid', sheet), 'invalid recipient highlighted as warning chip');

  // Fix recipients so we can test missing-attachment confirmation (UX-12)
  toInput.value = 'zhang@co.com';
  h.listeners.focusout({ target: toInput });
  assert.equal(h.$('.recipient-chip.is-invalid', sheet), null);

  const body = h.$('#c-body', sheet);
  body.innerHTML = '<div>你好，合同详见附件，请查收。</div>';
  await h.$('[data-action="send"]', sheet).click();
  const confirmBox = h.$('.compose-confirm', sheet);
  assert.equal(confirmBox.hidden, false, 'missing attachment prompt shown');
  assert.equal(confirmBox.dataset.kind, 'send-without-attachment');
  assert.equal(h.calls.some((c) => c.cmd === 'enqueue_send'), false, 'send blocked until confirmed');

  // Explicit confirm sends even without attachments
  await h.$('[data-action="compose-send-confirm"]', sheet).click();
  assert.equal(h.calls.some((c) => c.cmd === 'enqueue_send'), true, 'explicit confirm queues send');

  // Open another compose to test duplicate attachment dedupe + summary bar
  h.openCompose({ accountId: 'a1', to: 'zhang@co.com', subject: '带附件' });
  const sheet2 = h.$('.compose-sheet');
  h.onAttachmentsDropped([
    { token: 't1', name: '合同.pdf', size: 1024 * 1024 },
    { token: 't2', name: '合同.pdf', size: 1024 * 1024 },
  ]);
  assert.equal(sheet2._attachments.length, 1, 'duplicate name+size attachment skipped');
  assert.ok(h.calls.some((c) => c.cmd === 'release_attachments' && c.args.tokens.includes('t2')), 'skipped duplicate token released');
  assert.match(h.$('.compose-att-summary', sheet2).textContent, /共 1 个附件/);
  await h.$('[data-action="compose-discard"]', sheet2).click().catch?.(() => {});
  h.overlay.innerHTML = '';

  // UX-12: dirty settings form shows .unsaved-badge and prompts before closing
  h.openSettings();
  assert.ok(h.$('.settings-nav', h.overlay), 'settings jump navigation rendered');
  const sigForm = h.$('.signature-form', h.overlay);
  const sigTextarea = h.$('textarea', sigForm);
  sigTextarea.value = 'Modified unsaved signature';
  h.listeners.input({ target: sigTextarea });
  assert.equal(h.$('.unsaved-badge', sigForm).hidden, false, 'unsaved badge shown');

  await h.$('[data-action="overlay-close"]', h.overlay).click();
  assert.ok(h.$('.settings-body', h.overlay), 'dirty settings stays open and shows inline confirmation');
  assert.equal(h.$('.settings-unsaved-confirm', h.overlay).hidden, false);

  await h.$('[data-action="settings-discard-close"]', h.overlay).click();
  assert.equal(h.overlay.innerHTML, '', 'confirming discard closes settings');
});

test('IMG-TRACKER & VISIBILITY: QQ countKv stripped in srcdoc, hidden bottomErweima skipped by hydration/lightbox, and retry-images skips already-decoded visible images', async () => {
  const lightboxCalls = [];
  let brokenShouldFail = true;
  const h = createHarness(
    async (cmd, args) => {
      if (cmd === 'fetch_mail_image') {
        if (args.url.includes('broken-visible.png') && brokenShouldFail) {
          throw new Error('HTTP 500');
        }
        return { dataUrl: 'data:image/png;base64,iVBORw0KGgo=', mime: 'image/png' };
      }
      return undefined;
    },
    {
      MailImageLightbox: {
        open: (opts) => lightboxCalls.push(opts),
        close: () => {},
        isOpen: () => false,
      },
    }
  );

  const m = { accountId: 'a2', receiveEpoch: 1, folder: 'INBOX', uid: 77, uidValidity: 1, subject: 'QQ 通知', fromName: 'QQ', fromAddr: 'notify@qq.com', date: 3000, seen: true };
  h.S.acct = 'a2';
  h.S.lists.set('a2|INBOX', [m]);
  h.S.sel = { accountId: 'a2', folder: 'INBOX', uid: 77 };
  h.S.showImages.add('a2|INBOX|77');
  h.S.msg = {
    subject: 'QQ 通知',
    uidValidity: 1,
    from: { name: 'QQ', addr: 'notify@qq.com' },
    to: [],
    cc: [],
    date: 3000,
    hasRemote: true,
    html: [
      '<img class="countKv" style="position:absolute; left:-10000px; top:-10000px;" src="https://wx.mail.qq.com/info/report?func=1&amp;items={{xmuin}}">',
      '<img class="bottomErweima" style="width:100%; display:none;" src="https://rescdn.qqmail.com/qqmail/images/emailDownloadErweima.png" alt="">',
      '<img src="https://rescdn.qqmail.com/qqmail/images/header.png" alt="Header">',
      '<img src="https://rescdn.qqmail.com/qqmail/images/broken-visible.png" alt="">',
    ].join(''),
  };
  h.renderReader();

  const frame = h.$('#mail-frame', h.reader);
  assert.doesNotMatch(frame.srcdoc, /wx\.mail\.qq\.com\/info\/report/, 'QQ countKv stripped before srcdoc');
  assert.match(frame.srcdoc, /emailDownloadErweima\.png/, 'bottomErweima preserved in HTML');

  // Build iframe DOM with visible + hidden images and trigger frame.onload
  const body = new h.Element('body', {});
  const hiddenErweima = new h.Element('img', {
    class: 'bottomErweima',
    style: 'width:100%; display:none;',
    src: 'https://rescdn.qqmail.com/qqmail/images/emailDownloadErweima.png',
    alt: '',
  });
  hiddenErweima.complete = true;
  hiddenErweima.naturalWidth = 0;

  const decodedHeader = new h.Element('img', {
    src: 'https://rescdn.qqmail.com/qqmail/images/header.png',
    alt: 'Header',
  });
  decodedHeader.complete = true;
  decodedHeader.naturalWidth = 400;

  const brokenVisible = new h.Element('img', {
    src: 'https://rescdn.qqmail.com/qqmail/images/broken-visible.png',
    alt: '',
  });
  brokenVisible.complete = true;
  brokenVisible.naturalWidth = 0;

  body.append(hiddenErweima, decodedHeader, brokenVisible);
  const frameDoc = {
    body,
    documentElement: { scrollHeight: 400, style: {} },
    querySelectorAll: (sel) => body.querySelectorAll(sel),
    addEventListener: (name, fn) => body.addEventListener(name, fn),
  };
  frame.contentDocument = frameDoc;
  frame.onload();
  await new Promise((r) => trackedSetTimeout(r, 30));

  const firstFetches = h.calls.filter((c) => c.cmd === 'fetch_mail_image').map((c) => c.args.url);
  assert.deepEqual(
    firstFetches,
    [
      'https://rescdn.qqmail.com/qqmail/images/header.png',
      'https://rescdn.qqmail.com/qqmail/images/broken-visible.png',
    ],
    'hidden bottomErweima is skipped by hydration'
  );
  const imgBar = h.$('[data-remote-img-bar]', h.reader);
  assert.ok(imgBar, 'error image bar inserted into reader');
  assert.match(imgBar.textContent, /1 张图片加载失败/, 'only the visible broken image triggers failure banner');

  // Clicking visible image opens lightbox without including hidden bottomErweima
  body.dispatch('click', { target: decodedHeader, detail: 1 });
  assert.equal(lightboxCalls.length, 1);
  assert.equal(
    lightboxCalls[0].images.some((item) => item.src.includes('emailDownloadErweima.png')),
    false,
    'lightbox gallery excludes hidden bottomErweima'
  );

  // Clicking retry-images skips already-decoded header.png and only retries broken-visible.png
  const beforeRetryCount = h.calls.filter((c) => c.cmd === 'fetch_mail_image').length;
  brokenShouldFail = false;
  await h.$('[data-action="retry-images"]', h.reader).click();
  await new Promise((r) => trackedSetTimeout(r, 30));

  const retryFetches = h.calls.filter((c) => c.cmd === 'fetch_mail_image').slice(beforeRetryCount).map((c) => c.args.url);
  assert.deepEqual(
    retryFetches,
    ['https://rescdn.qqmail.com/qqmail/images/broken-visible.png'],
    'retry-images skips already-decoded header.png and retries only the failed visible image'
  );
  assert.equal(h.S.remoteImageStates.get('a2|INBOX|77')?.failed, 0);
});
