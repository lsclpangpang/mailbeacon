const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const readerNav = require('../ui/reader-nav.js');
const recipients = require('../ui/recipients.js');
const mailSearch = require('../ui/mail-search.js');
const composeDraft = require('../ui/compose-draft.js');
const composeQuote = require('../ui/compose-quote.js');
const attachmentCenter = require('../ui/attachment-center.js');

const tick = () => new Promise(setImmediate);
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// ---------------------------------------------------------------------------
// 1. ui/reader-nav.js — inspectMailLink (UX-3)
// ---------------------------------------------------------------------------
test('UX-3: inspectMailLink ignores empty, fragment, cid, and executable schemes', () => {
  for (const raw of ['', '   ', '#section-2', 'cid:banner@mail', 'javascript:alert(1)', 'vbscript:msgbox', 'data:text/html,hi', 'file:///etc/passwd']) {
    const res = readerNav.inspectMailLink(raw, '点击这里');
    assert.equal(res.show, false, `must ignore ${raw}`);
    assert.equal(res.suspicious, false);
  }
});

test('UX-3: inspectMailLink decodes URLs, normalizes protocol-relative links, and allows matching subdomains', () => {
  const normal = readerNav.inspectMailLink('https://docs.example.com/path/%E8%B7%AF%E7%BA%BF%E5%9B%BE?tab=1', '查看文档');
  assert.equal(normal.show, true);
  assert.equal(normal.protocol, 'https:');
  assert.equal(normal.domain, 'docs.example.com');
  assert.match(normal.pathPreview, /\/path\/路线图\?tab=1/);
  assert.equal(normal.displayUrl, 'https://docs.example.com/path/路线图?tab=1');
  assert.equal(normal.suspicious, false);
  assert.equal(normal.warning, '');

  const protoRel = readerNav.inspectMailLink('//cdn.nesslabs.com/assets/banner.png', 'Banner');
  assert.equal(protoRel.show, true);
  assert.equal(protoRel.href, 'https://cdn.nesslabs.com/assets/banner.png');
  assert.equal(protoRel.domain, 'cdn.nesslabs.com');
  assert.equal(protoRel.suspicious, false);

  // Same registrable domain across subdomains (including multi-part TLD like co.uk / com.cn)
  const sameRoot = readerNav.inspectMailLink('https://login.accounts.google.com/signin', 'https://accounts.google.com');
  assert.equal(sameRoot.suspicious, false);
  const sameCnRoot = readerNav.inspectMailLink('https://sso.corp.com.cn/auth', 'mail.corp.com.cn');
  assert.equal(sameCnRoot.suspicious, false);

  // File names in visible text must not be mistaken for domains
  const fileLabel = readerNav.inspectMailLink('https://files.company.com/dl/1', 'Q4路线图.pdf');
  assert.equal(fileLabel.suspicious, false);
});

test('UX-3: inspectMailLink flags mismatched domains, bare IPs, and punycode IDNs', () => {
  const phish = readerNav.inspectMailLink('https://paypal.com.verify-account-security.net/login', 'https://www.paypal.com/login');
  assert.equal(phish.show, true);
  assert.equal(phish.suspicious, true);
  assert.equal(phish.domain, 'paypal.com.verify-account-security.net');
  assert.equal(phish.warning, '实际跳转至 paypal.com.verify-account-security.net');

  const domainTextPhish = readerNav.inspectMailLink('https://evil-tracker.org/redirect', 'accounts.google.com');
  assert.equal(domainTextPhish.suspicious, true);
  assert.equal(domainTextPhish.warning, '实际跳转至 evil-tracker.org');

  const bareIp = readerNav.inspectMailLink('http://198.51.100.42:8080/portal', '内网门户');
  assert.equal(bareIp.suspicious, true);
  assert.equal(bareIp.domain, '198.51.100.42:8080');
  assert.equal(bareIp.warning, '实际跳转至 198.51.100.42:8080');

  // Cyrillic 'а' homograph -> xn--80ak6aa92e.com
  const idn = readerNav.inspectMailLink('https://аррӏе.com/account', 'Apple');
  assert.equal(idn.suspicious, true);
  assert.match(idn.domain, /^xn--/);
  assert.equal(idn.warning, `实际跳转至 ${idn.domain}`);
});

// ---------------------------------------------------------------------------
// 2. ui/recipients.js — isValidEmail, splitPastedRecipients, parseRecipientChips (UX-11)
// ---------------------------------------------------------------------------
test('UX-11: isValidEmail validates standard, display-name, and IPv6 addresses while rejecting malformed inputs', () => {
  for (const good of [
    'jarvis@gmail.com',
    '张三 <zhang.san+1@company.com.cn>',
    '"Zhang, San" <z_san@sub-domain.org>',
    'ops@[2001:db8::1]',
    'admin@[192.168.1.1]',
  ]) {
    assert.equal(recipients.isValidEmail(good), true, `expected valid: ${good}`);
  }

  for (const bad of [
    '',
    'invalid-email-addr',
    'missing-tld@localhost',
    '@example.com',
    'user@',
    'a..b@example.com',
    '.leading@example.com',
    'user@.example.com',
    'user@example.123',
    'two@at@example.com',
    'a@b.com c@d.com',
    'Alice <a@b.com> trailing',
    '"Unclosed <a@b.com>',
    '<<a@b.com>>',
  ]) {
    assert.equal(recipients.isValidEmail(bad), false, `expected invalid: ${bad}`);
  }
});

test('UX-11: splitPastedRecipients handles newlines, tabs, Chinese punctuation, spaces, and quoted names with deduplication', () => {
  const pasted = [
    '"Zhang San" <a@b.com> "Li, Si" <c@d.com>',
    'wxm@company.com   chenjing@company.com\tzhang@company.com',
    'Anne-Laure Le Cunff <annelaure@nesslabs.com>；A@B.COM，王小明 <WXM@company.com>',
  ].join('\r\n');

  const list = recipients.splitPastedRecipients(pasted);
  assert.deepEqual(list, [
    '"Zhang San" <a@b.com>',
    '"Li, Si" <c@d.com>',
    'wxm@company.com',
    'chenjing@company.com',
    'zhang@company.com',
    'Anne-Laure Le Cunff <annelaure@nesslabs.com>',
  ]);
});

test('UX-11: parseRecipientChips produces display labels and per-chip validity', () => {
  const chips = recipients.parseRecipientChips('"Zhang, San" <z@example.com>, invalid-addr, 李四 <lisi@company.com>, bare@x.io');
  assert.deepEqual(chips, [
    { raw: '"Zhang, San" <z@example.com>', display: 'Zhang, San', name: 'Zhang, San', email: 'z@example.com', valid: true },
    { raw: 'invalid-addr', display: 'invalid-addr', name: '', email: 'invalid-addr', valid: false },
    { raw: '李四 <lisi@company.com>', display: '李四', name: '李四', email: 'lisi@company.com', valid: true },
    { raw: 'bare@x.io', display: 'bare@x.io', name: '', email: 'bare@x.io', valid: true },
  ]);
});

// ---------------------------------------------------------------------------
// 3. ui/mail-search.js — extractSearchSyntax & buildActiveFilterChips (UX-8)
// ---------------------------------------------------------------------------
test('UX-8: extractSearchSyntax extracts English and Chinese operators while preserving keywords', () => {
  const res = mailSearch.extractSearchSyntax('from:wxm@company.com is:unread is:starred has:attachment days:7 Q4 路线图', {
    after: '2026-01-01',
    before: '2026-02-01',
  });
  assert.equal(res.extracted, true);
  assert.equal(res.query, 'Q4 路线图');
  assert.equal(res.filters.sender, 'wxm@company.com');
  assert.equal(res.filters.unreadOnly, true);
  assert.equal(res.filters.flaggedOnly, true);
  assert.equal(res.filters.attachmentOnly, true);
  assert.equal(res.filters.relativeDays, 7);
  assert.equal(res.filters.after, '');
  assert.equal(res.filters.before, '');

  const zh = mailSearch.extractSearchSyntax('发件人:"王小明" is:未读 has:附件 最近:30天 报销', {});
  assert.equal(zh.extracted, true);
  assert.equal(zh.query, '报销');
  assert.equal(zh.filters.sender, '王小明');
  assert.equal(zh.filters.unreadOnly, true);
  assert.equal(zh.filters.attachmentOnly, true);
  assert.equal(zh.filters.relativeDays, 30);

  const plain = mailSearch.extractSearchSyntax('普通关键词 from:', {});
  assert.equal(plain.extracted, false);
  assert.equal(plain.query, '普通关键词 from:');
});

test('UX-8: buildActiveFilterChips covers active conditions and provides working clearPatch objects', () => {
  const filters = {
    sender: 'alice@example.com',
    unreadOnly: true,
    flaggedOnly: true,
    attachmentOnly: true,
    after: '2026-03-01',
    before: '2026-03-31',
  };
  const chips = mailSearch.buildActiveFilterChips(filters, { scope: 'all', includeExcluded: true });
  assert.deepEqual(chips.map((c) => c.key), [
    'scope', 'sender', 'unreadOnly', 'flaggedOnly', 'attachmentOnly', 'dateRange', 'includeExcluded',
  ]);
  assert.ok(chips.some((c) => c.label === '发件人: alice@example.com'));
  assert.ok(chips.some((c) => c.label === '日期: 2026-03-01 至 2026-03-31'));

  const daysChips = mailSearch.buildActiveFilterChips({ starredOnly: true, hasAttachment: true, days: 14 });
  assert.deepEqual(daysChips.map((c) => c.label), ['星标', '有附件', '最近 14 天']);
  const state = { starredOnly: true, hasAttachment: true, days: 14 };
  for (const chip of daysChips) Object.assign(state, chip.clearPatch);
  assert.equal(mailSearch.buildActiveFilterChips(state).length, 0);
});

// ---------------------------------------------------------------------------
// 4. ui/compose-draft.js — dedupe, summary, missing attachment intent (UX-12)
// ---------------------------------------------------------------------------
test('UX-12: dedupeIncomingAttachments catches duplicate name+size across existing and incoming batches', () => {
  const existing = [{ kind: 'file', token: 't1', name: 'Q4-预算.xlsx', size: 4200000 }];
  const incoming = [
    { token: 't2', name: 'q4-预算.xlsx', size: 4200000 }, // duplicate of existing (case-insensitive)
    { token: 't3', name: '纪要.pdf', size: 800000 },
    { token: 't4', name: '纪要.pdf', size: 800000 }, // duplicate within incoming batch
    { token: 't5', name: '纪要.pdf', size: 950000 }, // same name, different size -> allowed
  ];
  const { accepted, duplicates } = composeDraft.dedupeIncomingAttachments(existing, incoming);
  assert.deepEqual(accepted.map((a) => a.token), ['t3', 't5']);
  assert.deepEqual(duplicates.map((d) => d.token), ['t2', 't4']);
});

test('UX-12: summarizeAttachments formats counts and flags nearLimit at >= 40MB and overLimit at > 50MB', () => {
  const MB = 1024 * 1024;
  assert.equal(composeDraft.summarizeAttachments([]).label, '');
  const normal = composeDraft.summarizeAttachments([
    { name: 'a.pdf', size: Math.round(1.5 * MB) },
    { name: 'b.pdf', size: Math.round(2.7 * MB) },
  ]);
  assert.equal(normal.count, 2);
  assert.equal(normal.nearLimit, false);
  assert.equal(normal.overLimit, false);
  assert.equal(normal.label, '共 2 个附件 · 4.2 MB / 50 MB');

  const near = composeDraft.summarizeAttachments([{ name: 'big.zip', size: 40 * MB }]);
  assert.equal(near.nearLimit, true);
  assert.equal(near.overLimit, false);

  const over = composeDraft.summarizeAttachments([{ name: 'huge.zip', size: 51 * MB }]);
  assert.equal(over.nearLimit, true);
  assert.equal(over.overLimit, true);
});

test('UX-12: hasMissingAttachmentIntent detects positive cues, ignores negations, and ignores quotes/signatures', () => {
  assert.equal(composeDraft.hasMissingAttachmentIntent('各位好，详见附件，请查收。', []), true);
  assert.equal(composeDraft.hasMissingAttachmentIntent('Please see attached file for details.', []), true);
  assert.equal(composeDraft.hasMissingAttachmentIntent('随信附上最新合同版本。', []), true);

  // Already has attachment -> false
  assert.equal(composeDraft.hasMissingAttachmentIntent('详见附件', [{ token: 't1', name: 'a.pdf', size: 10 }]), false);

  // Negated contexts -> false
  for (const text of [
    '本次邮件无需附件，直接看正文即可。',
    '涉密材料暂不附上，线下同步。',
    '这封信没有附件，未附合同。',
    'There is no attachment in this email (not attached).',
  ]) {
    assert.equal(composeDraft.hasMissingAttachmentIntent(text, []), false, `negation should not trigger: ${text}`);
  }

  // Only inside quoted lines or signature block -> false
  const replyWithQuotedCue = [
    '好的，我已经收到了，周三下午准时参会。',
    '',
    '在 11月28日 15:48，王小明 <wxm@company.com> 写道：',
    '> 各位好，详见附件，请查收附件中的路线图。',
  ].join('\n');
  assert.equal(composeDraft.hasMissingAttachmentIntent(replyWithQuotedCue, []), false);

  const withSigCue = '收到，谢谢！\n--\n李四 | 法务部（合同模板见附件归档系统）';
  assert.equal(composeDraft.hasMissingAttachmentIntent(withSigCue, []), false);
});

// ---------------------------------------------------------------------------
// 5. ui/compose-quote.js — CSP, no upgrade-insecure-requests, // URLs, bmp/ico/avif, #fafafc (IMG-1/2/5/6, VIS-3)
// ---------------------------------------------------------------------------
test('IMG-1/2/5/6 & VIS-3: compose-quote enforces zero-script CSP without upgrade-insecure-requests, normalizes // URLs, and uses #fafafc + PingFang SC', () => {
  const docHtml = composeQuote.previewDocument(
    { html: '<div class="mailpulse-original">内容</div>' },
    { allowRemoteImages: true, upgradeInsecureRequests: true }
  );
  assert.match(docHtml, /default-src 'none'; script-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'; font-src data:; img-src data: cid: https: http:/);
  assert.doesNotMatch(docHtml, /upgrade-insecure-requests/);
  assert.match(docHtml, /background:#fafafc/);
  assert.match(docHtml, /"PingFang SC"/);

  const composed = composeQuote.composeBody('你好', null, '<div>正文</div>');
  assert.match(composed.htmlBody, /'PingFang SC'/);

  // bmp / ico / avif data URLs
  for (const mime of ['image/bmp', 'image/x-icon', 'image/vnd.microsoft.icon', 'image/ico', 'image/avif']) {
    assert.equal(composeQuote.safeUrl(`data:${mime};base64,AAAA`, true), true, mime);
  }
  assert.equal(composeQuote.safeUrl('//cdn.example.com/logo.png', true), true);
  assert.equal(composeQuote.safeUrl('///etc/passwd', true), false);
  assert.equal(composeQuote.normalizeUrl('//cdn.example.com/logo.png'), 'https://cdn.example.com/logo.png');

  const css = composeQuote.sanitizeCss("background-image: url('//cdn.example.com/bg.png'); background: url(//img.example.com/b.jpg)", true);
  assert.match(css, /url\('https:\/\/cdn\.example\.com\/bg\.png'\)/);
  assert.match(css, /url\(https:\/\/img\.example\.com\/b\.jpg\)/);
});

// ---------------------------------------------------------------------------
// 6. ui/attachment-center.js — BUG-3 (IME + blur click), VIS-8 (h1 + SVG), UX-5 (onSelectRow)
// ---------------------------------------------------------------------------
test('BUG-3, VIS-8 & UX-5: attachment-center separates text/select filter events, ignores IME composition, preserves first click on blur, uses h1+SVG, and fires onSelectRow', async (t) => {
  const handlers = new Map();
  const calls = [];
  const selectedRows = [];
  const rowItems = [
    { source: { accountId: 'a', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 10 }, partId: 0, rawHash: 'h10', parserVersion: 1, filename: '路线图.pdf', sender: 'wxm@company.com', mime: 'application/pdf', messageDate: 100, size: 1024 },
  ];

  const filterNodes = new Map([
    ['query', { tagName: 'INPUT', type: 'search', dataset: { centerFilter: 'query' }, value: '', matches: (s) => s === '[data-center-filter]' }],
    ['sender', { tagName: 'INPUT', type: 'text', dataset: { centerFilter: 'sender' }, value: '', matches: (s) => s === '[data-center-filter]' }],
    ['kind', { tagName: 'SELECT', type: 'select-one', dataset: { centerFilter: 'kind' }, value: 'all', matches: (s) => s === '[data-center-filter]' }],
    ['account', { tagName: 'SELECT', type: 'select-one', dataset: { centerFilter: 'account' }, value: '', matches: (s) => s === '[data-center-filter]' }],
    ['after', { tagName: 'INPUT', type: 'date', dataset: { centerFilter: 'after' }, value: '', matches: (s) => s === '[data-center-filter]' }],
    ['before', { tagName: 'INPUT', type: 'date', dataset: { centerFilter: 'before' }, value: '', matches: (s) => s === '[data-center-filter]' }],
  ]);

  const miscElements = new Map();
  const rowDomElement = { classList: { toggle() {} }, dataset: { centerIndex: '0' } };
  const container = {
    innerHTML: '',
    ownerDocument: { activeElement: null },
    addEventListener(type, fn, { signal }) {
      handlers.set(type, fn);
      signal.addEventListener('abort', () => handlers.delete(type), { once: true });
    },
    querySelector(selector) {
      const m = /^\[data-center-filter="([^"]+)"\]$/.exec(selector);
      if (m && filterNodes.has(m[1])) return filterNodes.get(m[1]);
      if (!miscElements.has(selector)) {
        miscElements.set(selector, { value: '', textContent: '', innerHTML: '', hidden: false, scrollTop: 0, focus() {} });
      }
      return miscElements.get(selector);
    },
    querySelectorAll(selector) {
      return selector === '[data-center-index]' ? [rowDomElement] : [];
    },
    contains() { return false; },
  };

  const center = attachmentCenter.mount({
    container,
    targets: [{ accountId: 'a', receiveEpoch: 1, folder: 'INBOX' }],
    accounts: [{ id: 'a', email: 'a@example.test', receiveProtocol: 'imap' }],
    formatDate: String,
    formatSize: String,
    accountName: String,
    onSelectRow: (row) => selectedRows.push(row),
    invoke: async (_cmd, { input }) => {
      calls.push(structuredClone(input));
      return { items: rowItems, coverage: [{ indexedMessages: 1, parsedMessages: 1, attachmentCount: 1 }], hasMore: false, nextCursor: null, catalogIncomplete: [] };
    },
  });
  t.after(() => center.dispose());
  await tick();

  // VIS-8: header uses <h1>附件</h1> and SVG icons instead of ↻ / ⌕
  assert.match(container.innerHTML, /<h1>附件<\/h1>/);
  assert.doesNotMatch(container.innerHTML, /<strong>附件<\/strong>|↻/);
  const listHtmlAfterInitialLoad = container.querySelector('.attachment-items').innerHTML;
  assert.match(listHtmlAfterInitialLoad, /<svg class="i"/);
  assert.doesNotMatch(listHtmlAfterInitialLoad, /⌕/);

  // BUG-3 part 1: IME composition input must NOT reset or clear loaded rows
  const queryInput = filterNodes.get('query');
  queryInput.value = 'lu';
  handlers.get('input')({ target: queryInput, isComposing: true });
  assert.equal(center.items.length, 1, 'IME composing must not wipe existing items');
  assert.match(container.querySelector('.attachment-items').innerHTML, /路线图\.pdf/);

  // Finishing IME composition triggers exactly one debounced reload
  queryInput.value = '路线图';
  handlers.get('compositionend')({ target: queryInput });
  // Even if WebKit dispatches a trailing non-composing input with the same text, it does not double-reset
  handlers.get('input')({ target: queryInput, isComposing: false });
  await wait(240);
  assert.equal(calls.at(-1).query, '路线图');
  assert.equal(center.items.length, 1);

  // BUG-3 part 2: Blurring query input when clicking an attachment fires 'change' on queryInput;
  // it MUST NOT reset rows, so the very first click on the attachment row succeeds and invokes onSelectRow!
  const callsBeforeBlur = calls.length;
  handlers.get('change')({ target: queryInput });
  assert.equal(calls.length, callsBeforeBlur, 'text input blur change must not trigger reload');
  assert.equal(center.items.length, 1, 'items must remain intact on text input blur');

  const selectBtn = {
    dataset: { centerAction: 'select' },
    closest(sel) {
      if (sel === '[data-center-action]') return this;
      if (sel === '[data-center-index]') return { dataset: { centerIndex: '0' } };
      return null;
    },
  };
  handlers.get('click')({ target: selectBtn });
  assert.equal(selectedRows.length, 1, 'first click after typing must select row and invoke onSelectRow');
  assert.equal(selectedRows[0].filename, '路线图.pdf');

  // Discrete select control ignores 'input' and reloads once on 'change'
  const kindSelect = filterNodes.get('kind');
  kindSelect.value = 'pdf';
  handlers.get('input')({ target: kindSelect });
  assert.equal(calls.length, callsBeforeBlur, 'select ignores input event');
  handlers.get('change')({ target: kindSelect });
  await tick();
  assert.equal(calls.length, callsBeforeBlur + 1);
  assert.equal(calls.at(-1).kind, 'pdf');
});

// ---------------------------------------------------------------------------
// 7. ui/image-lightbox.js — open/zoom/pan/nav/copy/save/open/capture-Esc/focus (UX-2 & IMG-8)
// ---------------------------------------------------------------------------
function createLightboxHarness() {
  const windowListeners = new Map();
  const toasts = [];
  const invokeCalls = [];
  const clipboardWrites = [];
  let activeElement = null;

  class MiniElement {
    constructor(tagName) {
      this.tagName = tagName.toUpperCase();
      this.id = '';
      this.className = '';
      this.dataset = {};
      this.style = {};
      this.hidden = false;
      this.disabled = false;
      this.alt = '';
      this.title = '';
      this.textContent = '';
      this.attributes = new Map();
      this.children = [];
      this.parentNode = null;
      this.isConnected = false;
      this.listeners = new Map();
      this._src = '';
      this.onerror = null;
      const self = this;
      this.classList = {
        _set: () => new Set(self.className.split(/\s+/).filter(Boolean)),
        add(...names) { const s = this._set(); names.forEach((n) => s.add(n)); self.className = [...s].join(' '); },
        remove(...names) { const s = this._set(); names.forEach((n) => s.delete(n)); self.className = [...s].join(' '); },
        toggle(name, force) {
          const s = this._set();
          const on = force === undefined ? !s.has(name) : !!force;
          if (on) s.add(name); else s.delete(name);
          self.className = [...s].join(' ');
          return on;
        },
        contains(name) { return this._set().has(name); },
      };
    }
    get src() { return this._src; }
    set src(v) { this._src = v; }
    setAttribute(k, v) { this.attributes.set(k, String(v)); }
    getAttribute(k) { return this.attributes.get(k) ?? null; }
    appendChild(child) {
      child.parentNode = this;
      this._setConnected(child, this.isConnected);
      this.children.push(child);
      return child;
    }
    _setConnected(node, connected) {
      node.isConnected = connected;
      for (const c of node.children) this._setConnected(c, connected);
    }
    remove() {
      if (this.parentNode) {
        this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
        this.parentNode = null;
      }
      this._setConnected(this, false);
    }
    addEventListener(type, fn) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(fn);
    }
    dispatch(type, props = {}) {
      const ev = {
        type,
        target: props.target || this,
        defaultPrevented: false,
        stopped: false,
        preventDefault() { this.defaultPrevented = true; },
        stopPropagation() { this.stopped = true; },
        stopImmediatePropagation() { this.stopped = true; },
        ...props,
      };
      let cur = ev.target;
      while (cur) {
        for (const fn of cur.listeners.get(type) || []) {
          fn(ev);
          if (ev.stopped) return ev;
        }
        cur = cur.parentNode;
      }
      return ev;
    }
    focus(opts) {
      this._lastFocusOpts = opts;
      activeElement = this;
    }
    matches(selector) {
      if (selector === 'button') return this.tagName === 'BUTTON';
      if (selector === 'button:not(:disabled)') return this.tagName === 'BUTTON' && !this.disabled;
      if (selector === '[data-lightbox-action]') return Boolean(this.dataset.lightboxAction);
      const actionMatch = /^\[data-lightbox-action="([^"]+)"\]$/.exec(selector);
      if (actionMatch) return this.dataset.lightboxAction === actionMatch[1];
      if (selector.startsWith('.')) return this.classList.contains(selector.slice(1));
      if (selector.startsWith('#')) return this.id === selector.slice(1);
      return false;
    }
    closest(selector) {
      let cur = this;
      while (cur) {
        if (cur.matches?.(selector)) return cur;
        cur = cur.parentNode;
      }
      return null;
    }
    querySelectorAll(selector) {
      const out = [];
      const visit = (node) => {
        for (const child of node.children) {
          if (child.matches(selector)) out.push(child);
          visit(child);
        }
      };
      visit(this);
      return out;
    }
    querySelector(selector) {
      return this.querySelectorAll(selector)[0] || null;
    }
    set innerHTML(html) {
      this.children = [];
      if (!html) return;
      // Build exact lightbox subtree matching ui/image-lightbox.js template
      const dialog = new MiniElement('div');
      dialog.className = 'image-lightbox';
      const toolbar = new MiniElement('div');
      toolbar.className = 'image-lightbox-toolbar';
      const title = new MiniElement('span');
      title.className = 'image-lightbox-title';
      const zoom = new MiniElement('span');
      zoom.className = 'image-lightbox-zoom';
      zoom.textContent = '适应窗口';
      toolbar.appendChild(title);
      toolbar.appendChild(zoom);
      for (const act of ['zoom-out', 'zoom-in', 'fit', 'actual', 'copy', 'save', 'open', 'close']) {
        const b = new MiniElement('button');
        b.className = 'image-lightbox-btn';
        b.dataset.lightboxAction = act;
        toolbar.appendChild(b);
      }
      const stage = new MiniElement('div');
      stage.className = 'image-lightbox-stage';
      const prev = new MiniElement('button');
      prev.className = 'image-lightbox-nav prev';
      prev.dataset.lightboxAction = 'prev';
      const img = new MiniElement('img');
      img.className = 'image-lightbox-img';
      const next = new MiniElement('button');
      next.className = 'image-lightbox-nav next';
      next.dataset.lightboxAction = 'next';
      stage.appendChild(prev);
      stage.appendChild(img);
      stage.appendChild(next);
      dialog.appendChild(toolbar);
      dialog.appendChild(stage);
      this.appendChild(dialog);
      this._rawHtml = html;
    }
    get innerHTML() { return this._rawHtml || ''; }
  }

  const body = new MiniElement('body');
  body.isConnected = true;
  const overlay = new MiniElement('div');
  overlay.id = 'overlay';
  body.appendChild(overlay);

  const doc = {
    body,
    get activeElement() { return activeElement; },
    createElement: (tag) => new MiniElement(tag),
    getElementById: (id) => body.querySelector(`#${id}`),
  };

  class FakeClipboardItem {
    constructor(items) { this.items = items; }
  }

  const win = {
    document: doc,
    ClipboardItem: FakeClipboardItem,
    Blob,
    Buffer,
    navigator: {
      clipboard: {
        write: async (items) => { clipboardWrites.push(items); },
      },
    },
    addEventListener(type, fn, capture) {
      const key = `${type}:${!!capture}`;
      if (!windowListeners.has(key)) windowListeners.set(key, []);
      windowListeners.get(key).push(fn);
    },
    removeEventListener(type, fn, capture) {
      const key = `${type}:${!!capture}`;
      const list = windowListeners.get(key) || [];
      windowListeners.set(key, list.filter((f) => f !== fn));
    },
    dispatchWindowKey(key, extra = {}) {
      let underlyingCalled = false;
      const ev = {
        key,
        isComposing: false,
        keyCode: 0,
        altKey: false,
        metaKey: false,
        ctrlKey: false,
        shiftKey: false,
        target: activeElement,
        defaultPrevented: false,
        immediateStopped: false,
        preventDefault() { this.defaultPrevented = true; },
        stopPropagation() {},
        stopImmediatePropagation() { this.immediateStopped = true; },
        ...extra,
      };
      for (const fn of [...(windowListeners.get('keydown:true') || [])]) {
        fn(ev);
        if (ev.immediateStopped) return { ev, underlyingCalled };
      }
      underlyingCalled = true;
      return { ev, underlyingCalled };
    },
  };

  const context = vm.createContext({ window: win, document: doc, ClipboardItem: FakeClipboardItem, Blob, Buffer, console, URL, Math, Number, String, Array, Promise });
  vm.runInContext(fs.readFileSync(require.resolve('../ui/image-lightbox.js'), 'utf8'), context);

  return {
    lightbox: win.MailImageLightbox,
    win,
    doc,
    body,
    overlay,
    toasts,
    invokeCalls,
    clipboardWrites,
    MiniElement,
    toast: (msg, isErr = false) => toasts.push({ msg, isErr }),
    invoke: async (cmd, args) => {
      invokeCalls.push({ cmd, args });
      if (cmd === 'save_inline_image') return `/Users/demo/Downloads/${args.suggestedName || 'img.png'}`;
      if (cmd === 'fetch_mail_image') return { dataUrl: 'data:image/png;base64,iVBORw0KGgo=', mime: 'image/png' };
      return null;
    },
  };
}

test('UX-2 & IMG-8: MailImageLightbox mounts outside #overlay, supports zoom/pan/nav/copy/save/open, intercepts Esc in capture phase, and restores focus', async () => {
  const h = createLightboxHarness();
  const trigger = new h.MiniElement('button');
  h.body.appendChild(trigger);
  trigger.focus();

  const pngData = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aB9sAAAAASUVORK5CYII=';
  const opened = h.lightbox.open({
    images: [
      { src: pngData, alt: '架构图', name: 'arch.png' },
      { src: 'https://example.com/chart.png', alt: '趋势图', name: 'chart.png' },
    ],
    index: 0,
    accountId: 'acct-1',
    invoke: h.invoke,
    toast: h.toast,
    returnFocusEl: trigger,
  });

  assert.equal(opened, true);
  assert.equal(h.lightbox.isOpen(), true);
  assert.equal(h.overlay.children.length, 0, 'must never touch #overlay');
  const root = h.doc.getElementById('image-lightbox-root');
  assert.ok(root, 'mounts #image-lightbox-root on document.body');
  assert.match(root.innerHTML, /image-lightbox-toolbar/);

  const title = root.querySelector('.image-lightbox-title');
  const zoomLabel = root.querySelector('.image-lightbox-zoom');
  const stage = root.querySelector('.image-lightbox-stage');
  const img = root.querySelector('.image-lightbox-img');
  assert.equal(title.textContent, '1 / 2 · arch.png');
  assert.equal(zoomLabel.textContent, '适应窗口');

  // Zoom in (+), 1:1, wheel zoom, and pan drag without accidental close
  h.win.dispatchWindowKey('+');
  assert.equal(zoomLabel.textContent, '125%');
  stage.dispatch('pointerdown', { pointerId: 1, button: 0, clientX: 100, clientY: 100, target: img });
  stage.dispatch('pointermove', { pointerId: 1, clientX: 140, clientY: 130, target: stage });
  assert.equal(stage.classList.contains('is-panning'), true);
  assert.match(img.style.transform, /translate\(40px, 30px\) scale\(1\.25\)/);
  stage.dispatch('pointerup', { pointerId: 1, target: stage });
  stage.dispatch('click', { target: stage });
  assert.equal(h.lightbox.isOpen(), true, 'releasing a pan drag on stage must not close lightbox');

  h.win.dispatchWindowKey('1');
  assert.equal(zoomLabel.textContent, '100%');
  assert.equal(img.classList.contains('is-actual'), true);
  h.win.dispatchWindowKey('0');
  assert.equal(zoomLabel.textContent, '适应窗口');

  // Copy, Save, Open actions
  root.querySelector('[data-lightbox-action="copy"]').dispatch('click');
  await tick();
  assert.equal(h.clipboardWrites.length, 1);
  assert.equal(h.toasts.at(-1).msg, '已复制图片');

  root.querySelector('[data-lightbox-action="save"]').dispatch('click');
  await tick();
  assert.deepEqual(JSON.parse(JSON.stringify(h.invokeCalls[0])), {
    cmd: 'save_inline_image',
    args: { src: pngData, accountId: 'acct-1', suggestedName: 'arch.png' },
  });
  assert.match(h.toasts.at(-1).msg, /Downloads\/arch\.png/);

  root.querySelector('[data-lightbox-action="open"]').dispatch('click');
  await tick();
  assert.deepEqual(JSON.parse(JSON.stringify(h.invokeCalls[1])), {
    cmd: 'open_inline_image',
    args: { src: pngData, accountId: 'acct-1' },
  });

  // Multi-image keyboard switch -> fallback remote fetch on error
  const navRight = h.win.dispatchWindowKey('ArrowRight');
  assert.equal(navRight.underlyingCalled, false, 'ArrowRight captured before underlying listeners');
  assert.equal(title.textContent, '2 / 2 · chart.png');
  assert.equal(img.src, 'https://example.com/chart.png');
  img.onerror?.();
  await tick();
  assert.equal(img.src, 'data:image/png;base64,iVBORw0KGgo=', 'falls back to fetch_mail_image with accountId');

  // Underlying reader shortcuts (e.g. Delete / j) are blocked while open
  assert.equal(h.win.dispatchWindowKey('Backspace').underlyingCalled, false);
  assert.equal(h.win.dispatchWindowKey('j').underlyingCalled, false);

  // Capture-phase Escape closes lightbox without leaking to underlying compose/reader, and restores focus
  const esc = h.win.dispatchWindowKey('Escape');
  assert.equal(esc.ev.defaultPrevented, true);
  assert.equal(esc.underlyingCalled, false, 'Escape must stopImmediatePropagation so underlying compose/reader stays open');
  assert.equal(h.lightbox.isOpen(), false);
  assert.equal(h.doc.getElementById('image-lightbox-root'), null);
  assert.equal(h.doc.activeElement, trigger, 'restores focus to returnFocusEl');
});
