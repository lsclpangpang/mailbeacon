const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

// Exercise both real iframe mount functions with a document whose CSS makes
// its scroll height depend on its viewport, as vh/% email layouts can do.
function mount(kind, contentHeight, images = [], { platform = 'macos', remote = false, query = '' } = {}) {
  const observers = [];
  const mutations = [];
  const listeners = {};
  const listenerOptions = {};
  const calls = [];
  const highlights = [];
  const frame = { style: { height: '180px' }, isConnected: true };
  const links = [{ target: '_self' }, { target: '_top' }, { target: '' }];
  frame.contentDocument = {
    body: {},
    documentElement: { get scrollHeight() { return contentHeight(frame); } },
    addEventListener(name, handler, options) { listeners[name] = handler; listenerOptions[name] = options; },
    querySelectorAll: selector => selector === 'img' ? images : (selector.includes('a[href]') ? links : []),
  };
  const sheet = { querySelector: () => frame, _quotePreview: { html: '<p>Original</p>' } };
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  const context = vm.createContext({
    window: { MailBeaconSearch: require('../ui/mail-search.js'), MailBeaconSelection: require('../ui/mail-selection.js'), MailBeaconOperations: require('../ui/mail-operations.js'), MailBeaconViews: require('../ui/views.js'), MailBeaconPrefs: require('../ui/prefs.js'), MailBeaconBodyCache: require('../ui/body-cache.js'), MailBeaconRules: require('../ui/rules.js'), MailBeaconThreads: require('../ui/threads.js'), MailBeaconExtras: require('../ui/compose-extras.js'), __TAURI__: { core: { invoke: async (cmd, input) => { calls.push({ cmd, input }); } }, event: { listen: async () => {} } }, MailPulseQuote: require('../ui/compose-quote.js') },
    document: { querySelector: () => frame, addEventListener() {} },
    ResizeObserver: class { constructor(callback) { this.callback = callback; observers.push(this); } observe() {} disconnect() {} },
    MutationObserver: class { constructor(callback) { this.callback = callback; mutations.push(this); } observe() {} },
    console, setTimeout, clearTimeout,
  });
  context.window.MailBeaconSearch = { ...context.window.MailBeaconSearch, highlight: (root, query) => highlights.push({ root, query }) };
  context.window.MailBeaconPlatform = require('../ui/platform.js').forPlatform(platform);
  vm.runInContext(source.slice(0, source.indexOf('(async function boot()')) + '\nglobalThis.api = { S, mountFrame, mountComposeQuote, linkify };', context);
  context.api.S.query = query;
  if (remote) vm.runInContext('S.showImages.add("from:test@example.test")', context);
  sheet._quoteRemoteImages = remote;
  if (kind === 'quote') context.api.mountComposeQuote(sheet);
  else context.api.mountFrame({ html: '<p>Original</p>', from: { addr: 'test@example.test' } }, { accountId: 'a', folder: 'INBOX', uid: 1 });
  frame.onload();
  return { frame, highlights, S: context.api.S, resize: () => observers.at(-1).callback(), mutate: records => mutations.at(-1).callback(records), listeners, listenerOptions, calls, links, linkify: context.api.linkify };
}

test('reader frame highlights the current query when its document finishes loading', () => {
  const { frame, highlights, S } = mount('reader', () => 300, [], { query: 'GitHub' });
  assert.deepEqual(highlights, [{ root: frame.contentDocument.body, query: 'GitHub' }]);
  S.query = '产品';
  frame.onload();
  assert.equal(highlights.at(-1).query, '产品', 'a delayed load uses the latest keyword');
  assert.match(frame.srcdoc, /data-mailbeacon-search-hit/);
});

test('reply quote previews do not inherit search highlighting', () => {
  const { highlights } = mount('quote', () => 300, [], { query: 'Original' });
  assert.equal(highlights.length, 0);
});

function mailImage(complete, naturalWidth) {
  const attrs = new Set();
  return {
    tagName: 'IMG', complete, naturalWidth,
    toggleAttribute(name, enabled) { if (enabled) attrs.add(name); else attrs.delete(name); },
    hasAttribute(name) { return attrs.has(name); },
  };
}

for (const kind of ['reader', 'quote']) {
  test(`${kind} enforces zero-script CSP and permits HTTP/HTTPS images only when remote content is allowed`, () => {
    for (const platform of ['macos', 'windows']) {
      const allowed = mount(kind, () => 300, [], { platform, remote: true }).frame.srcdoc;
      for (const directive of ["default-src 'none'", "script-src 'none'", "object-src 'none'", "base-uri 'none'", "form-action 'none'"]) {
        assert.ok(allowed.includes(directive), `${kind} (${platform}) must enforce ${directive}`);
      }
      assert.doesNotMatch(allowed, /upgrade-insecure-requests/, 'must not force HTTPS upgrade on pure-HTTP mail image hosts');
      assert.match(allowed, /img-src data: cid: https: http:/);

      const blocked = mount(kind, () => 300, [], { platform, remote: false }).frame.srcdoc;
      assert.ok(blocked.includes("script-src 'none'"));
      assert.doesNotMatch(blocked, /upgrade-insecure-requests|img-src[^;"]*(?:https:|http:)/);
      assert.match(blocked, /img-src data: cid:(?:;|")/);
    }
  });

  test(`${kind} scales decoded images without inflating blocked or pending image placeholders`, () => {
    const loaded = mailImage(true, 1600);
    const blocked = mailImage(true, 0);
    const pending = mailImage(false, 0);
    // A stale/sender-provided marker must not make an undecoded image responsive.
    blocked.toggleAttribute('data-mailbeacon-loaded', true);
    const { frame } = mount(kind, () => 450, [loaded, blocked, pending]);
    assert.equal(loaded.hasAttribute('data-mailbeacon-loaded'), true);
    assert.equal(blocked.hasAttribute('data-mailbeacon-loaded'), false);
    assert.equal(pending.hasAttribute('data-mailbeacon-loaded'), false);
    assert.doesNotMatch(frame.srcdoc, /img\s*\{[^}]*height\s*:\s*auto/);
    assert.match(frame.srcdoc, /img:where\(\[data-mailbeacon-loaded\]\)\s*\{height:auto\}/);
  });

  test(`${kind} updates image sizing and frame height when an image later loads or fails`, () => {
    const img = mailImage(false, 0);
    let height = 300;
    const { frame, listeners, listenerOptions } = mount(kind, () => height, [img]);
    assert.equal(listenerOptions.load, true, 'image load events do not bubble');
    assert.equal(listenerOptions.error, true, 'image error events do not bubble');
    img.complete = true;
    img.naturalWidth = 1600;
    height = 500;
    listeners.load({ target: img });
    assert.equal(img.hasAttribute('data-mailbeacon-loaded'), true);
    assert.equal(frame.style.height, '500px');
    img.naturalWidth = 0;
    height = 350;
    listeners.error({ target: img });
    assert.equal(img.hasAttribute('data-mailbeacon-loaded'), false);
    assert.equal(frame.style.height, '350px');
    // Fonts, stylesheets and other load targets must not be treated as images.
    listeners.load({ target: { tagName: 'LINK' } });
  });

  test(`${kind} observes decoding and source changes even when sandboxed image events are suppressed`, async () => {
    const img = mailImage(false, 0);
    let resolve, reject;
    img.decode = () => new Promise((yes, no) => { resolve = yes; reject = no; });
    const { mutate } = mount(kind, () => 300, [img]);
    img.complete = true;
    img.naturalWidth = 1600;
    resolve();
    await Promise.resolve();
    assert.equal(img.hasAttribute('data-mailbeacon-loaded'), true);
    img.complete = false;
    img.naturalWidth = 0;
    mutate([{ target: img }]);
    assert.equal(img.hasAttribute('data-mailbeacon-loaded'), false);
    img.complete = true;
    reject(new Error('Image could not be decoded'));
    await Promise.resolve();
    assert.equal(img.hasAttribute('data-mailbeacon-loaded'), false);
  });

  test(`${kind} viewport-dependent email height converges instead of growing forever`, () => {
    const { frame, resize } = mount(kind, frame => parseFloat(frame.style.height) + 40);
    for (let i = 0; i < 250; i++) resize();
    const height = frame.style.height;
    resize();
    assert.equal(frame.style.height, height);
    assert.ok(parseFloat(height) <= 8000);
  });

  test(`${kind} keeps normal mail height and bounds oversized layouts without truncating the source`, () => {
    let height = 450;
    const { frame, resize } = mount(kind, () => height);
    assert.equal(frame.style.height, '450px');
    const html = frame.srcdoc;
    height = 100000000;
    resize();
    assert.ok(parseFloat(frame.style.height) <= 8000);
    assert.equal(frame.srcdoc, html);
    assert.match(frame.srcdoc, /Original/);
  });
}

test('plain-text mail bodies linkify every opener-supported link scheme', () => {
  const { linkify } = mount('reader', () => 300);
  const linked = linkify('http://example.test mailto:person@example.test tel:+8613812345678');
  assert.match(linked, /<a href="http:\/\/example\.test" data-link="http:\/\/example\.test">/);
  assert.match(linked, /<a href="mailto:person@example\.test" data-link="mailto:person@example\.test">/);
  assert.match(linked, /<a href="tel:\+8613812345678" data-link="tel:\+8613812345678">/);
  assert.doesNotMatch(linkify('javascript:alert(1)'), /data-link/);
});

for (const kind of ['reader', 'quote']) {
  test(`${kind} hyperlinks are opened through the system opener`, async () => {
    for (const url of ['https://example.test/report', 'mailto:person@example.test', 'tel:+8613812345678']) {
      const mounted = mount(kind, () => 300);
      const link = { href: url };
      const target = { closest: selector => selector === 'a[href]' ? link : null };
      let prevented = 0;
      await mounted.listeners.click({ target, preventDefault() { prevented++; } });
      assert.equal(prevented, 1);
      assert.equal(mounted.calls.length, 1);
      assert.equal(mounted.calls[0].cmd, 'open_link');
      assert.equal(mounted.calls[0].input.url, url);
    }
  });

  test(`${kind} keeps internal fragment links inside the iframe`, async () => {
    const mounted = mount(kind, () => 300);
    let scrolled = 0;
    const destination = { scrollIntoView: () => { scrolled++; } };
    const link = {
      href: 'about:srcdoc#details',
      getAttribute: name => name === 'href' ? '#details' : null,
      ownerDocument: { getElementById: id => id === 'details' ? destination : null },
    };
    const target = { closest: selector => selector === 'a[href]' ? link : null };
    let prevented = 0;
    await mounted.listeners.click({ target, preventDefault() { prevented++; } });
    assert.equal(prevented, 1);
    assert.equal(scrolled, 1);
    assert.equal(mounted.calls.length, 0);
  });
}

// WebKit 不给沙箱 iframe 跑外层挂的点击监听，链接只能靠新窗口请求交给后端；
// 邮件自带的 _self/_top 会让 iframe 原地跳转或被拦下，所以要统一改成 _blank。
test('reader rewrites every mail link to request a new window', () => {
  const { links } = mount('reader', () => 300);
  assert.deepEqual(links.map(a => a.target), ['_blank', '_blank', '_blank']);
});

// 正文图片：双击写入系统临时目录并用默认程序打开（与附件双击同链路）。

for (const kind of ['reader', 'quote']) {
  test(`${kind} double-click on a data: image opens it through open_inline_image`, async () => {
    const mounted = mount(kind, () => 300);
    assert.equal(typeof mounted.listeners.dblclick, 'function', 'mail frame must listen for dblclick on images');
    const img = { tagName: 'IMG', currentSrc: '', src: 'data:image/png;base64,iVBORw0KGgo=' };
    const target = { closest: selector => selector === 'img' ? img : null };
    let prevented = 0;
    await mounted.listeners.dblclick({ target, preventDefault() { prevented++; } });
    assert.equal(prevented, 1);
    assert.equal(mounted.calls.length, 1);
    assert.equal(mounted.calls[0].cmd, 'open_inline_image');
    assert.equal(mounted.calls[0].input.src, img.src);
  });

  test(`${kind} double-click on a remote image opens it through open_inline_image`, async () => {
    const mounted = mount(kind, () => 300);
    assert.equal(typeof mounted.listeners.dblclick, 'function');
    const img = { tagName: 'IMG', currentSrc: 'https://example.test/a.png', src: 'https://example.test/a.png' };
    const target = { closest: selector => selector === 'img' ? img : null };
    await mounted.listeners.dblclick({ target, preventDefault() {} });
    assert.equal(mounted.calls.length, 1);
    assert.equal(mounted.calls[0].cmd, 'open_inline_image');
    assert.equal(mounted.calls[0].input.src, 'https://example.test/a.png');
  });

  test(`${kind} prefers currentSrc over src when opening an image`, async () => {
    const mounted = mount(kind, () => 300);
    const img = { tagName: 'IMG', currentSrc: 'https://cdn.example.test/full.png', src: 'https://example.test/thumb.png' };
    const target = { closest: selector => selector === 'img' ? img : null };
    await mounted.listeners.dblclick({ target, preventDefault() {} });
    assert.equal(mounted.calls[0].input.src, 'https://cdn.example.test/full.png');
  });

  test(`${kind} double-click outside images does not open anything`, async () => {
    const mounted = mount(kind, () => 300);
    assert.equal(typeof mounted.listeners.dblclick, 'function');
    const target = { closest: () => null };
    await mounted.listeners.dblclick({ target, preventDefault() {} });
    assert.equal(mounted.calls.length, 0);
  });

  test(`${kind} double-click on an image with empty src does not invoke`, async () => {
    const mounted = mount(kind, () => 300);
    const img = { tagName: 'IMG', currentSrc: '', src: '' };
    const target = { closest: selector => selector === 'img' ? img : null };
    await mounted.listeners.dblclick({ target, preventDefault() {} });
    assert.equal(mounted.calls.length, 0);
  });
}

test('open_inline_image backend materializes into private inline-images cache and registers image commands', () => {
  const lib = fs.readFileSync(require.resolve('../src-tauri/src/lib.rs'), 'utf8');
  const cleanup = fs.readFileSync(require.resolve('../src-tauri/src/cache_cleanup.rs'), 'utf8');
  const start = lib.indexOf('async fn open_inline_image');
  assert.ok(start >= 0, 'must expose async open_inline_image command');
  const slice = lib.slice(start, start + 3500);
  assert.doesNotMatch(slice, /temp_dir\(\)/, 'must not write inline images into world-readable public temp_dir()');
  assert.match(slice, /materialize_private_inline_image/, 'must materialize via private_fs-backed cache_cleanup helper');
  assert.match(slice, /open_with_system/, 'macOS open path must use open_with_system like open_attachment');
  assert.match(cleanup, /INLINE_IMAGES_DIR:\s*&str\s*=\s*"inline-images"/, 'private inline image cache lives under inline-images/');
  assert.match(cleanup, /private_fs::create_private_dir/, 'inline-images directory must enforce private permissions');
  assert.match(cleanup, /private_fs::protect_file/, 'materialized inline image files must enforce private permissions');
  const handlers = lib.match(/generate_handler!\[([\s\S]*?)\]\)/);
  assert.ok(handlers, 'generate_handler! list missing');
  for (const cmd of ['open_inline_image', 'fetch_mail_image', 'save_inline_image']) {
    assert.match(handlers[1], new RegExp(`\\b${cmd}\\b`), `${cmd} must be registered in generate_handler!`);
  }
});

for (const kind of ['reader', 'quote']) {
  test(`${kind} expands iframe height on DOMContentLoaded without waiting for slow remote images to finish frame.onload`, async () => {
    const timers = new Map();
    let nextTimerId = 0;
    const observers = [];
    const observedTargets = [];
    const calls = [];
    const domReadyListeners = [];
    const initialBlankDoc = { readyState: 'complete', documentElement: { scrollHeight: 200 }, body: {} };
    let scrollH = 1680;
    const wrapperChild = { nodeType: 1 };
    const pendingImg = {
      tagName: 'IMG',
      complete: false,
      naturalWidth: 0,
      dataset: {},
      getAttribute: (name) => (name === 'src' ? 'http://cdn.example.test/promo.png' : ''),
      src: 'http://cdn.example.test/promo.png',
      toggleAttribute() {},
      addEventListener() {},
      removeEventListener() {},
    };
    const srcdocDoc = {
      readyState: 'loading',
      body: { nodeType: 1, children: [wrapperChild] },
      documentElement: { get scrollHeight() { return scrollH; } },
      addEventListener(name, handler) {
        if (name === 'DOMContentLoaded') domReadyListeners.push(handler);
      },
      querySelectorAll: (selector) => (selector === 'img' ? [pendingImg] : []),
    };
    const frame = {
      style: { height: '200px' },
      isConnected: true,
      contentDocument: initialBlankDoc,
    };
    const sheet = {
      querySelector: () => frame,
      _quotePreview: { html: '<p>Quote</p><img src="http://cdn.example.test/promo.png">' },
      _quoteRemoteImages: true,
    };
    const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
    const context = vm.createContext({
      window: {
        MailBeaconSearch: require('../ui/mail-search.js'),
        MailBeaconSelection: require('../ui/mail-selection.js'),
        MailBeaconOperations: require('../ui/mail-operations.js'),
        MailBeaconViews: require('../ui/views.js'),
        MailBeaconPrefs: require('../ui/prefs.js'),
        MailBeaconBodyCache: require('../ui/body-cache.js'),
        MailBeaconRules: require('../ui/rules.js'),
        MailBeaconThreads: require('../ui/threads.js'),
        MailBeaconExtras: require('../ui/compose-extras.js'),
        __TAURI__: {
          core: {
            invoke: async (cmd, input) => {
              calls.push({ cmd, input });
              if (cmd === 'fetch_mail_image') return { dataUrl: 'data:image/png;base64,iVBORw0KGgo=', mime: 'image/png' };
            },
          },
          event: { listen: async () => {} },
        },
        MailPulseQuote: require('../ui/compose-quote.js'),
      },
      document: { querySelector: () => frame, addEventListener() {} },
      ResizeObserver: class {
        constructor(cb) { this.cb = cb; observers.push(this); }
        observe(target) { observedTargets.push(target); }
        disconnect() {}
      },
      MutationObserver: class { observe() {} },
      setTimeout: (fn) => { const id = ++nextTimerId; timers.set(id, fn); return id; },
      clearTimeout: (id) => { timers.delete(id); },
      console,
    });
    context.window.MailBeaconPlatform = require('../ui/platform.js').forPlatform('macos');
    vm.runInContext(source.slice(0, source.indexOf('(async function boot()')) + '\nglobalThis.api = { S, mountFrame, mountComposeQuote };', context);
    vm.runInContext('S.showImages.add("from:david@cloudcone.test")', context);

    if (kind === 'quote') context.api.mountComposeQuote(sheet);
    else context.api.mountFrame({ html: '<p>Sale</p><img src="http://cdn.example.test/promo.png">', from: { addr: 'david@cloudcone.test' } }, { accountId: 'a', folder: 'INBOX', uid: 9 });

    // Simulate srcdoc navigation committing to the new document while images are still pending (frame.onload has NOT fired).
    frame.contentDocument = srcdocDoc;
    for (const [, fn] of [...timers]) fn();
    assert.equal(domReadyListeners.length, 1, 'attaches DOMContentLoaded while srcdoc is parsing');
    assert.equal(frame.style.height, '200px', 'still waiting for HTML parse before DOMContentLoaded');

    srcdocDoc.readyState = 'interactive';
    domReadyListeners[0]();
    await Promise.resolve();
    await Promise.resolve();

    assert.equal(frame.style.height, '1680px', 'expands to full mail height immediately at DOMContentLoaded before frame.onload');
    assert.equal(observers.length, 1, 'attaches ResizeObserver at DOMContentLoaded');
    assert.ok(observedTargets.includes(srcdocDoc.documentElement) && observedTargets.includes(wrapperChild), 'observes inner wrapper elements even if html/body use height:100%');
    assert.equal(calls.filter((c) => c.cmd === 'fetch_mail_image').length, 1, 'starts remote image hydration without waiting for stalled subresources to finish frame.onload');

    // When frame.onload eventually fires much later, it refreshes layout without duplicating observers or image fetches.
    scrollH = 2240;
    frame.onload();
    assert.equal(frame.style.height, '2240px');
    assert.equal(observers.length, 1, 'frame.onload must not duplicate ResizeObserver');
    assert.equal(calls.filter((c) => c.cmd === 'fetch_mail_image').length, 1, 'frame.onload must not re-run hydrateRemoteImages');
  });
}

test('reader strips 1x1 and webhook open-tracking pixels before mounting srcdoc and never requests or counts them as failed images', async () => {
  const calls = [];
  const realImg = {
    tagName: 'IMG',
    complete: true,
    naturalWidth: 0,
    dataset: {},
    getAttribute: (name) => (name === 'src' ? 'https://s3.ap-southeast-1.amazonaws.com/pigeon/logo.png' : name === 'width' ? '105' : ''),
    hasAttribute: () => false,
    src: 'https://s3.ap-southeast-1.amazonaws.com/pigeon/logo.png',
    toggleAttribute() {},
  };
  let spyRemoved = 0;
  const spyImg = {
    tagName: 'IMG',
    complete: true,
    naturalWidth: 0,
    dataset: {},
    getAttribute: (name) => {
      if (name === 'src') return 'https://1308011998-sg.callback.suredeliverses.com/api/webhook?upn=16XDTs';
      if (name === 'width' || name === 'height') return '1';
      if (name === 'style') return 'height:1px !important;width:1px !important;';
      return '';
    },
    hasAttribute: () => false,
    remove() { spyRemoved++; },
    src: 'https://1308011998-sg.callback.suredeliverses.com/api/webhook?upn=16XDTs',
    toggleAttribute() {},
  };
  const frame = {
    style: { height: '200px' },
    isConnected: true,
    contentDocument: {
      body: {},
      documentElement: { scrollHeight: 640 },
      addEventListener() {},
      querySelectorAll: (sel) => (sel === 'img' ? [realImg, spyImg] : []),
    },
  };
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  const context = vm.createContext({
    window: {
      MailBeaconSearch: require('../ui/mail-search.js'),
      MailBeaconSelection: require('../ui/mail-selection.js'),
      MailBeaconOperations: require('../ui/mail-operations.js'),
      MailBeaconViews: require('../ui/views.js'),
      MailBeaconPrefs: require('../ui/prefs.js'),
      MailBeaconBodyCache: require('../ui/body-cache.js'),
      MailBeaconRules: require('../ui/rules.js'),
      MailBeaconThreads: require('../ui/threads.js'),
      MailBeaconExtras: require('../ui/compose-extras.js'),
      __TAURI__: {
        core: {
          invoke: async (cmd, input) => {
            calls.push({ cmd, input });
            if (cmd === 'fetch_mail_image') {
              if (String(input.url).includes('suredeliverses.com')) throw new Error('服务器返回的不是有效图片');
              return { dataUrl: 'data:image/png;base64,iVBORw0KGgo=', mime: 'image/png' };
            }
          },
        },
        event: { listen: async () => {} },
      },
      MailPulseQuote: require('../ui/compose-quote.js'),
    },
    document: { querySelector: (sel) => (sel === '#mail-frame' ? frame : null), addEventListener() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    MutationObserver: class { observe() {} disconnect() {} },
    setTimeout,
    clearTimeout,
    console,
  });
  context.window.MailBeaconPlatform = require('../ui/platform.js').forPlatform('macos');
  vm.runInContext(source.slice(0, source.indexOf('(async function boot()')) + '\nglobalThis.api = { S, mountFrame };', context);
  vm.runInContext('S.accounts = [{ id: "g1", email: "me@gmail.com", proxy: { enabled: true, kind: "socks5", host: "127.0.0.1", port: 7897 } }]; S.showImages.add("from:noreply@email-service.bybit.com");', context);

  const html = '<img src="https://s3.ap-southeast-1.amazonaws.com/pigeon/logo.png" width="105">'
    + '<img src="https://assets.claude.ai/dark.png" alt="Anthropic" class="dark-logo" width="201" style="display:none">'
    + '<img src="https://1308011998-sg.callback.suredeliverses.com/api/webhook?upn=16XDTs" alt="" height="1" width="1" style="height:1px !important;width:1px !important;">';
  context.api.mountFrame(
    { html, hasRemote: true, from: { addr: 'noreply@email-service.bybit.com' } },
    { accountId: 'g1', folder: 'INBOX', uid: 597 }
  );

  assert.match(frame.srcdoc, /bybit|pigeon\/logo\.png/);
  assert.match(frame.srcdoc, /assets\.claude\.ai\/dark\.png/, 'must keep dark-mode logos');
  assert.doesNotMatch(frame.srcdoc, /suredeliverses\.com/, 'must strip tracking pixel from srcdoc before browser can request it');

  frame.onload();
  await new Promise((r) => setTimeout(r, 20));

  const fetchedUrls = calls.filter((c) => c.cmd === 'fetch_mail_image').map((c) => c.input.url);
  assert.deepEqual(fetchedUrls, ['https://s3.ap-southeast-1.amazonaws.com/pigeon/logo.png'], 'backend image fetcher must never be called for tracking pixels');
  assert.equal(spyRemoved, 1, 'any residual tracking pixel node in DOM is removed');
  const imgState = context.api.S.remoteImageStates.get('g1|INBOX|597');
  assert.notEqual(imgState?.state, 'error', 'must not record an image failure state for stripped tracking pixels');
  assert.equal(imgState?.failed ?? 0, 0, 'failed count must remain 0');
});

test('hydrateRemoteImages suppresses false failure banner when WebView decodes image before or after backend fetch error, while reporting genuine broken images', async () => {
  function makeImg({ src, dataSrc = '', complete = false, naturalWidth = 0 }) {
    const listeners = new Map();
    return {
      tagName: 'IMG',
      complete,
      naturalWidth,
      src,
      dataset: dataSrc ? { src: dataSrc } : {},
      getAttribute(name) {
        if (name === 'src') return this.src;
        if (name === 'data-src') return dataSrc;
        return '';
      },
      hasAttribute: () => false,
      toggleAttribute() {},
      addEventListener(type, fn) {
        const list = listeners.get(type) || [];
        list.push(fn);
        listeners.set(type, list);
      },
      removeEventListener(type, fn) {
        const list = listeners.get(type);
        if (!list) return;
        listeners.set(type, list.filter((f) => f !== fn));
      },
      emit(type) {
        for (const fn of [...(listeners.get(type) || [])]) fn({ target: this });
      },
    };
  }

  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  function bootReaderHarness(imgs) {
    const hideTimers = [];
    const frame = {
      style: { height: '200px' },
      isConnected: true,
      contentDocument: {
        body: {},
        documentElement: { scrollHeight: 480 },
        addEventListener() {},
        querySelectorAll: (sel) => (sel === 'img' ? imgs : []),
      },
    };
    const context = vm.createContext({
      window: {
        MailBeaconSearch: require('../ui/mail-search.js'),
        MailBeaconSelection: require('../ui/mail-selection.js'),
        MailBeaconOperations: require('../ui/mail-operations.js'),
        MailBeaconViews: require('../ui/views.js'),
        MailBeaconPrefs: require('../ui/prefs.js'),
        MailBeaconBodyCache: require('../ui/body-cache.js'),
        MailBeaconRules: require('../ui/rules.js'),
        MailBeaconThreads: require('../ui/threads.js'),
        MailBeaconExtras: require('../ui/compose-extras.js'),
        __TAURI__: {
          core: {
            invoke: async (cmd) => {
              if (cmd === 'fetch_mail_image') throw new Error('下载图片失败：HTTP 403 Forbidden');
            },
          },
          event: { listen: async () => {} },
        },
        MailPulseQuote: require('../ui/compose-quote.js'),
      },
      document: { querySelector: (sel) => (sel === '#mail-frame' ? frame : null), addEventListener() {} },
      ResizeObserver: class { observe() {} disconnect() {} },
      MutationObserver: class { observe() {} disconnect() {} },
      setTimeout: (fn, ms) => {
        if (ms >= 500) {
          hideTimers.push(fn);
          return { unref() {} };
        }
        return setTimeout(fn, ms);
      },
      clearTimeout,
      console,
    });
    context.window.MailBeaconPlatform = require('../ui/platform.js').forPlatform('macos');
    vm.runInContext(
      source.slice(0, source.indexOf('(async function boot()')) + '\nglobalThis.api = { S, mountFrame, remoteImageBarMarkup };',
      context
    );
    vm.runInContext(
      'S.accounts = [{ id: "g1", email: "me@gmail.com", proxy: { enabled: true, kind: "socks5", host: "127.0.0.1", port: 7897 } }]; S.showImages.add("from:support@racknerd.com");',
      context
    );
    return { frame, api: context.api, flushHideTimers: () => { while (hideTimers.length) hideTimers.shift()(); } };
  }

  const msg = {
    html: '<img src="https://my.racknerd.com/assets/img/logo.png" alt="RackNerd LLC">',
    hasRemote: true,
    from: { addr: 'support@racknerd.com' },
  };
  const sel = { accountId: 'g1', folder: 'INBOX', uid: 611 };

  // (a) Already-decoded WebView image (complete && naturalWidth > 0) when fetch_mail_image fails -> 0 failed, no banner
  {
    const decodedLogo = makeImg({ src: 'https://my.racknerd.com/assets/img/logo.png', complete: true, naturalWidth: 290 });
    const { frame, api, flushHideTimers } = bootReaderHarness([decodedLogo]);
    api.mountFrame(msg, sel);
    frame.onload();
    await new Promise((r) => setTimeout(r, 20));

    const st = api.S.remoteImageStates.get('g1|INBOX|611');
    assert.notEqual(st?.state, 'error', 'already-decoded image must not enter error state');
    assert.equal(st?.failed ?? 0, 0, 'failedCount must stay 0');
    assert.equal(decodedLogo.dataset.mpFailed, undefined, 'must not mark mpFailed on decoded image');
    assert.doesNotMatch(api.remoteImageBarMarkup(msg, sel, true), /图片加载失败/, 'must never render failure banner');
    flushHideTimers();
    assert.equal(api.remoteImageBarMarkup(msg, sel, true), '', 'loading bar hides cleanly after debounce');
  }

  // (b) fetch_mail_image fails first while WebView is still loading, then native <img> load succeeds -> banner clears to 0 failed
  {
    const inflightLogo = makeImg({ src: 'https://my.racknerd.com/assets/img/logo.png', complete: false, naturalWidth: 0 });
    const { frame, api } = bootReaderHarness([inflightLogo]);
    api.mountFrame(msg, sel);
    frame.onload();
    await new Promise((r) => setTimeout(r, 20));

    assert.equal(api.S.remoteImageStates.get('g1|INBOX|611')?.failed, 1, 'initially records 1 failed while WebView has not decoded yet');
    assert.match(api.remoteImageBarMarkup(msg, sel, true), /1 张图片加载失败/);

    inflightLogo.complete = true;
    inflightLogo.naturalWidth = 290;
    inflightLogo.emit('load');

    const cleared = api.S.remoteImageStates.get('g1|INBOX|611');
    assert.notEqual(cleared?.state, 'error', 'late native load clears error state');
    assert.equal(cleared?.failed ?? 0, 0, 'failedCount decrements back to 0');
    assert.equal(inflightLogo.dataset.mpFailed, undefined, 'clears mpFailed dataset flag');
    assert.equal(api.remoteImageBarMarkup(msg, sel, true), '', 'failure banner disappears once image decodes');
  }

  // (c) Genuine broken image (naturalWidth === 0 + fetch_mail_image fails, plus tiny lazy placeholder) -> accurately reports failure
  {
    const brokenImg = makeImg({ src: 'https://my.racknerd.com/assets/img/missing.png', complete: true, naturalWidth: 0 });
    const lazyPlaceholder = makeImg({
      src: 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7',
      dataSrc: 'https://my.racknerd.com/assets/img/lazy.png',
      complete: true,
      naturalWidth: 1,
    });
    const { frame, api } = bootReaderHarness([brokenImg, lazyPlaceholder]);
    api.mountFrame(msg, sel);
    frame.onload();
    await new Promise((r) => setTimeout(r, 20));

    const st = api.S.remoteImageStates.get('g1|INBOX|611');
    assert.equal(st?.state, 'error');
    assert.equal(st?.failed, 2, 'broken image and unhydrated 1x1 lazy placeholder both count as failed');
    assert.match(api.remoteImageBarMarkup(msg, sel, true), /2 张图片加载失败/);
  }
});

for (const kind of ['reader', 'quote']) {
  test(`${kind} fitMailFrame prevents WKWebView @media + scrollbar oscillation at critical widths while keeping >8000px scrolling`, () => {
    const observers = [];
    let outerW = 653;
    let desktopScrollH = 1541;
    let mobileScrollH = 1550;
    const deStyle = { overflowY: '' };
    const frame = {
      style: { height: '200px' },
      isConnected: true,
      get clientWidth() { return outerW; },
    };
    // Simulate macOS WKWebView layout where a horizontal scrollbar (9px) reduces clientHeight,
    // spawning a 9px vertical scrollbar unless overflowY === 'hidden', which in turn shrinks
    // clientWidth across @media (max-width: 649px) (653 -> 644px).
    const computeLayout = () => {
      const winH = parseFloat(frame.style.height) || 200;
      const desktopOverflowsX = 710 > outerW;
      const hbarIfDesktop = desktopOverflowsX ? 9 : 0;
      const spawnsSpuriousVbar = deStyle.overflowY !== 'hidden' && (winH - hbarIfDesktop < desktopScrollH);
      const clientWidth = outerW - (spawnsSpuriousVbar ? 9 : 0);
      const mqMobile = clientWidth <= 649;
      const scrollWidth = mqMobile ? clientWidth : Math.max(clientWidth, 710);
      const scrollHeight = mqMobile ? mobileScrollH : desktopScrollH;
      const hbar = scrollWidth > clientWidth ? 9 : 0;
      const clientHeight = winH - hbar;
      return { winH, clientWidth, clientHeight, scrollWidth, scrollHeight, mqMobile };
    };
    const de = {
      style: deStyle,
      get clientWidth() { return computeLayout().clientWidth; },
      get clientHeight() { return computeLayout().clientHeight; },
      get scrollWidth() { return computeLayout().scrollWidth; },
      get scrollHeight() { return computeLayout().scrollHeight; },
    };
    frame.contentDocument = {
      body: {},
      documentElement: de,
      defaultView: { get innerHeight() { return parseFloat(frame.style.height) || 200; } },
      addEventListener() {},
      querySelectorAll: () => [],
    };
    const sheet = { querySelector: () => frame, _quotePreview: { html: '<p>Meta</p>' }, _quoteRemoteImages: false };
    const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
    const context = vm.createContext({
      window: {
        MailBeaconSearch: require('../ui/mail-search.js'),
        MailBeaconSelection: require('../ui/mail-selection.js'),
        MailBeaconOperations: require('../ui/mail-operations.js'),
        MailBeaconViews: require('../ui/views.js'),
        MailBeaconPrefs: require('../ui/prefs.js'),
        MailBeaconBodyCache: require('../ui/body-cache.js'),
        MailBeaconRules: require('../ui/rules.js'),
        MailBeaconThreads: require('../ui/threads.js'),
        MailBeaconExtras: require('../ui/compose-extras.js'),
        MailBeaconPlatform: require('../ui/platform.js').forPlatform('macos'),
        __TAURI__: { core: { invoke: async () => {} }, event: { listen: async () => {} } },
        MailPulseQuote: require('../ui/compose-quote.js'),
      },
      document: { querySelector: () => frame, addEventListener() {} },
      ResizeObserver: class { constructor(cb) { observers.push(cb); } observe() {} disconnect() {} },
      MutationObserver: class { observe() {} disconnect() {} },
      setTimeout,
      clearTimeout,
      console,
    });
    vm.runInContext(
      source.slice(0, source.indexOf('(async function boot()')) + '\nglobalThis.api = { S, mountFrame, mountComposeQuote };',
      context
    );

    if (kind === 'quote') context.api.mountComposeQuote(sheet);
    else context.api.mountFrame({ html: '<p>Meta</p>', from: { addr: 'meta@example.test' } }, { accountId: 'a', folder: 'INBOX', uid: 610 });
    frame.onload();

    // 1. At critical 653px width: locks overflowY='hidden', adds +9px horizontal scrollbar thickness (1541 + 9 = 1550px), and never oscillates
    assert.equal(deStyle.overflowY, 'hidden', 'suppresses spurious inner vertical scrollbar below 8000px');
    assert.equal(de.clientWidth, 653, 'preserves full 653px desktop clientWidth without flipping @media <=649px');
    assert.equal(frame.style.height, '1550px', 'compensates +9px horizontal scrollbar height in 1 step');
    assert.equal(de.clientHeight, 1541, 'unclipped content clientHeight equals desktop scrollHeight');
    for (let i = 0; i < 20; i++) observers.at(-1)();
    assert.equal(frame.style.height, '1550px', 'remains completely stable across repeated ResizeObserver ticks');
    assert.equal(deStyle.overflowY, 'hidden');

    // 2. Ultra-long >8000px email latches overflowY='auto' and caps at 8000px without boundary toggling
    desktopScrollH = 12000;
    mobileScrollH = 12400;
    observers.at(-1)();
    assert.equal(frame.style.height, '8000px');
    assert.equal(deStyle.overflowY, 'auto', 'ultra-long >8000px mail keeps inner vertical scrolling');
    desktopScrollH = 7996;
    mobileScrollH = 7996;
    observers.at(-1)();
    assert.equal(deStyle.overflowY, 'auto', 'latched overflow does not toggle near the 8000px boundary at same width');

    // 3. Resizing outer pane width resets the latch when content reflows below 8000px
    outerW = 760;
    desktopScrollH = 1400;
    mobileScrollH = 1480;
    observers.at(-1)();
    assert.equal(deStyle.overflowY, 'hidden', 'resets latch on outer width resize');
    assert.equal(frame.style.height, '1400px', 'no horizontal overflow at 760px -> exact scrollHeight');
  });
}

test('reader and compose scroll containers reserve stable scrollbar-gutter', () => {
  const css = fs.readFileSync(require.resolve('../ui/style.css'), 'utf8');
  assert.match(css, /\.read-scroll\s*\{[^}]*scrollbar-gutter:\s*stable\b/, '.read-scroll must set scrollbar-gutter: stable');
  assert.match(css, /\.compose-editor\s*\{[^}]*scrollbar-gutter:\s*stable\b/, '.compose-editor must set scrollbar-gutter: stable');
});

test('app.js tracker fallback (without MailPulseQuote or URL global) maintains 1:1 parity with compose-quote.js', () => {
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  const quote = require('../ui/compose-quote.js');
  const context = vm.createContext({
    window: {
      __TAURI__: { core: { invoke: async () => {} }, event: { listen: async () => {} } },
    },
    document: { querySelector: () => null, addEventListener() {} },
    console, setTimeout, clearTimeout,
  });
  vm.runInContext(
    source.slice(0, source.indexOf('(async function boot()'))
      + '\nglobalThis.api = { normalizeRemoteImageUrl, isKnownOpenTrackerUrl, isRemoteTrackingPixelByAttrs, isRemoteTrackingPixelImg, stripRemoteTrackingPixelsHtml };',
    context
  );
  const fb = context.api;

  const urlSamples = [
    '///evil.example/a.gif',
    'https://',
    'https:///foo',
    'https://{{domain}}/x',
    'https://wx.mail.qq.com/info/report?func=1&items={{xmuin}}',
    'https://user:pass@t.awstrack.me/I0/123',
    'https://[::1]/track/open',
    'https://cdn.example.com/my photo.jpg',
    'https://mail.qq.com/cgi-bin/do?kv=123',
    'https://mail.qq.com/cgi-bin/getqqicon?uin=123',
    'https://outsideapple.apple.com/img/APPLE_EMAIL_LINK/spacer4.gif?a=1',
    'https://notifications.google.com/g/img/TOK.gif',
    'https://rover.ebay.com/roveropen/0/1/2',
    'https://suite4-cn.emarsys.net/img/t.gif',
    'https://track.smtp2go.net/open/t/1.gif',
    'https://email.ambushdesign.com/pub/as?_ei_=1&_ri_=2',
    'https://kbas1.cgbchina.com.cn/s.html?u=1',
    'https://kcart.alipay.com/web/bi.do?x=1',
    'https://t.myvisualiq.net/impression_pixel?x=1',
    'https://tapestry.tapad.com/tapestry/1',
    'https://ping.mm.taou.com/maimai/recall/e.jpg',
    'https://rescdn.qqmail.com/qqmail/images/emailDownloadErweima.png',
  ];
  for (const u of urlSamples) {
    assert.equal(fb.normalizeRemoteImageUrl(u), quote.normalizeRemoteImageUrl(u), `normalize parity: ${u}`);
    assert.equal(fb.isKnownOpenTrackerUrl(u), quote.isKnownOpenTrackerUrl(u), `tracker parity: ${u}`);
  }

  const html = [
    '<style>#_t{background-image:url("https://abc.emltrk.com/v2/abc")}</style>',
    '<img class="countKv" style="position:absolute; left:-10000px; top:-10000px;" src="https://wx.mail.qq.com/info/report?func=1&amp;items={{xmuin}}">',
    '<img class="bottomErweima" style="width:100%; display:none;" src="https://rescdn.qqmail.com/qqmail/images/emailDownloadErweima.png" alt="">',
    '<img style="min-width:100px; width:1px; height:1px" src="https://cdn.example/keep.png">',
    '<img style="width: 1px ! important; height: 1px ! important" src="https://cdn.example/drop.gif">',
    '<img src="https://cdn.example/ok.png" srcset="https://cdn.example/1x.png 1x, https://t.awstrack.me/I0/1 2x">',
    '<img src="http://edm.nike.com.cn/x/p/?opaque" width="5" height="5" alt="">',
    '<img width="5" height="5" src="https://cdn.apple.com/corner.png">',
  ].join('');
  assert.equal(fb.stripRemoteTrackingPixelsHtml(html), quote.stripRemoteTrackingPixelsHtml(html));
});

test('hydrateRemoteImages skips CSS-hidden/off-screen images while still reporting visible broken alt="" images, clears loading=lazy, and strips srcset', async () => {
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  const calls = [];
  const context = vm.createContext({
    window: {
      MailBeaconSearch: require('../ui/mail-search.js'),
      MailBeaconSelection: require('../ui/mail-selection.js'),
      MailBeaconOperations: require('../ui/mail-operations.js'),
      MailBeaconViews: require('../ui/views.js'),
      MailBeaconPrefs: require('../ui/prefs.js'),
      MailBeaconBodyCache: require('../ui/body-cache.js'),
      MailBeaconRules: require('../ui/rules.js'),
      MailBeaconThreads: require('../ui/threads.js'),
      MailBeaconExtras: require('../ui/compose-extras.js'),
      MailBeaconPlatform: require('../ui/platform.js').forPlatform('macos'),
      MailPulseQuote: require('../ui/compose-quote.js'),
      __TAURI__: {
        core: {
          invoke: async (cmd, input) => {
            calls.push({ cmd, input });
            if (cmd === 'fetch_mail_image') {
              if (input.url.includes('broken.png')) throw new Error('HTTP 404');
              return { dataUrl: 'data:image/png;base64,iVBORw0KGgo=', mime: 'image/png' };
            }
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: { querySelector: () => null, addEventListener() {} },
    console, setTimeout, clearTimeout, URL,
  });
  vm.runInContext(
    source.slice(0, source.indexOf('(async function boot()'))
      + '\nglobalThis.api = { S, hydrateRemoteImages, isHiddenInLayout, collectFrameImages, remoteImageBarMarkup };',
    context
  );
  context.api.S.accounts = [{ id: 'p1', email: 'me@test', proxy: { enabled: true } }];

  const styles = new WeakMap();
  const makeEl = (tag, attrs = {}, computed = {}, parent = null) => {
    const map = { ...attrs };
    const el = {
      tagName: tag.toUpperCase(),
      localName: tag.toLowerCase(),
      parentElement: parent,
      dataset: {},
      complete: true,
      naturalWidth: 0,
      get src() { return map.src || ''; },
      set src(v) { map.src = v; },
      get alt() { return map.alt || ''; },
      getAttribute: (k) => (k in map ? map[k] : null),
      hasAttribute: (k) => k in map,
      removeAttribute: (k) => { delete map[k]; },
      getBoundingClientRect: () => ({ width: 0, height: 0 }),
    };
    styles.set(el, {
      display: 'inline',
      visibility: 'visible',
      opacity: '1',
      overflow: 'visible',
      overflowX: 'visible',
      overflowY: 'visible',
      width: 'auto',
      height: 'auto',
      maxWidth: 'none',
      maxHeight: 'none',
      position: 'static',
      ...computed,
    });
    return el;
  };

  const body = makeEl('body', {}, { display: 'block' });
  const hiddenAncestor = makeEl('div', { class: 'mobile-only' }, { display: 'none' }, body);
  const hiddenByClass = makeEl('img', { class: 'bottomErweima', src: 'https://rescdn.qqmail.com/hidden-erweima.png', loading: 'lazy' }, { display: 'none' }, body);
  const hiddenByAncestor = makeEl('img', { src: 'https://cdn.example.com/in-hidden-div.png' }, {}, hiddenAncestor);
  const hiddenByClip = makeEl('img', { class: 'sr', src: 'https://cdn.example.com/clipped.png' }, { clip: 'rect(0px, 0px, 0px, 0px)' }, body);
  const hiddenByCollapse = makeEl('img', { class: 'vis', src: 'https://cdn.example.com/collapse.png' }, { visibility: 'collapse' }, body);
  const hiddenByOpacity = makeEl('img', { class: 'op', src: 'https://cdn.example.com/op0.png' }, { opacity: '0' }, body);
  const hiddenByOverflow = makeEl('div', { class: 'pre' }, { overflow: 'hidden', maxHeight: '0px' }, body);
  const hiddenInsideOverflow = makeEl('img', { src: 'https://cdn.example.com/in-overflow.png' }, {}, hiddenByOverflow);

  // Visible broken <img alt=""> simulating WKWebView UA `overflow: clip` + collapsed 0x0 rect & used dims!
  const visibleBroken = makeEl(
    'img',
    { src: 'https://cdn.example.com/broken.png', alt: '', loading: 'lazy' },
    { overflow: 'clip', overflowX: 'clip', overflowY: 'clip', width: '0px', height: '0px', maxWidth: 'none', maxHeight: 'none' },
    body
  );
  // Visible lazy image with srcset that succeeds via backend
  const visibleLazy = makeEl(
    'img',
    { src: 'https://cdn.example.com/hero.png', srcset: 'https://cdn.example.com/hero@2x.png 2x', loading: 'lazy', alt: 'Hero' },
    { width: '600px', height: '300px' },
    body
  );

  const allImgs = [
    hiddenByClass, hiddenByAncestor, hiddenByClip, hiddenByCollapse,
    hiddenByOpacity, hiddenInsideOverflow, visibleBroken, visibleLazy,
  ];
  const doc = {
    body,
    defaultView: { getComputedStyle: (el) => styles.get(el) || {} },
    querySelectorAll: (sel) => (sel === 'img' ? allImgs : []),
  };

  // collectFrameImages must skip all hidden images and keep only visible ones
  const collected = context.api.collectFrameImages(doc);
  assert.deepEqual(
    Array.from(collected, (i) => i.src),
    ['https://cdn.example.com/broken.png', 'https://cdn.example.com/hero.png'],
    'collectFrameImages skips hidden/dark-mode/off-screen images'
  );

  const statuses = [];
  await context.api.hydrateRemoteImages(doc, 'p1', null, { onStatus: (st) => statuses.push(st) });

  const fetched = calls.filter((c) => c.cmd === 'fetch_mail_image').map((c) => c.input.url);
  assert.deepEqual(
    fetched,
    ['https://cdn.example.com/broken.png', 'https://cdn.example.com/hero.png'],
    'hidden images are never queued to fetch_mail_image'
  );
  assert.equal(hiddenByClass.hasAttribute('loading'), true, 'hidden image left untouched');
  assert.equal(visibleBroken.hasAttribute('loading'), false, 'loading=lazy removed from visible remote image');
  assert.equal(visibleLazy.hasAttribute('loading'), false, 'loading=lazy removed from visible remote image');
  assert.equal(visibleLazy.hasAttribute('srcset'), false, 'fetchViaBackend clears srcset when applying dataUrl');
  assert.match(visibleLazy.src, /^data:image\/png;base64,/);

  const finalStatus = statuses.at(-1);
  assert.equal(finalStatus.state, 'error');
  assert.equal(finalStatus.failed, 1, 'visible broken <img alt=""> MUST still report 1 failed image');

  // Verify hidden image failing alone yields loaded with failed === 0 (zero false banner)
  calls.length = 0;
  const hiddenOnlyDoc = {
    body,
    defaultView: { getComputedStyle: (el) => styles.get(el) || {} },
    querySelectorAll: (sel) => (sel === 'img' ? [hiddenByClass, hiddenByAncestor, hiddenByClip] : []),
  };
  const hiddenStatuses = [];
  await context.api.hydrateRemoteImages(hiddenOnlyDoc, 'p1', null, { onStatus: (st) => hiddenStatuses.push(st) });
  assert.equal(calls.length, 0, 'no backend fetch for hidden-only images');
  assert.deepEqual({ ...hiddenStatuses.at(-1) }, { state: 'loaded', failed: 0, pending: 0 });
});

test('hydrateRemoteImages: recordBackendFailure recovers via polling even after early decode() rejection; fallbackToBackend uses bounded 6-way pump; forceRetry skips decoded images', async () => {
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  let active = 0;
  let maxConcurrent = 0;
  let failUrl = 'https://cdn.example.com/late-recover.png';
  const fetchedUrls = [];
  const context = vm.createContext({
    window: {
      MailBeaconSearch: require('../ui/mail-search.js'),
      MailBeaconSelection: require('../ui/mail-selection.js'),
      MailBeaconOperations: require('../ui/mail-operations.js'),
      MailBeaconViews: require('../ui/views.js'),
      MailBeaconPrefs: require('../ui/prefs.js'),
      MailBeaconBodyCache: require('../ui/body-cache.js'),
      MailBeaconRules: require('../ui/rules.js'),
      MailBeaconThreads: require('../ui/threads.js'),
      MailBeaconExtras: require('../ui/compose-extras.js'),
      MailBeaconPlatform: require('../ui/platform.js').forPlatform('macos'),
      MailPulseQuote: require('../ui/compose-quote.js'),
      __TAURI__: {
        core: {
          invoke: async (cmd, input) => {
            if (cmd !== 'fetch_mail_image') return;
            fetchedUrls.push(input.url);
            active++;
            maxConcurrent = Math.max(maxConcurrent, active);
            await new Promise((r) => setTimeout(r, 15));
            active--;
            if (input.url === failUrl) throw new Error('HTTP 502');
            return { dataUrl: 'data:image/png;base64,iVBORw0KGgo=', mime: 'image/png' };
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: { querySelector: () => null, addEventListener() {} },
    console, setTimeout, clearTimeout, URL,
  });
  vm.runInContext(
    source.slice(0, source.indexOf('(async function boot()'))
      + '\nglobalThis.api = { S, hydrateRemoteImages };',
    context
  );
  context.api.S.accounts = [
    { id: 'd1', email: 'direct@test' },
    { id: 'p1', email: 'proxy@test', proxy: { enabled: true } },
  ];

  const makeDirectImg = (src, { complete = false, naturalWidth = 0, earlyRejectDecode = false } = {}) => {
    const listeners = new Map();
    const attrs = { src };
    return {
      tagName: 'IMG',
      complete,
      naturalWidth,
      dataset: {},
      get src() { return attrs.src || ''; },
      set src(v) { attrs.src = v; },
      getAttribute: (k) => (k in attrs ? attrs[k] : null),
      hasAttribute: (k) => k in attrs,
      removeAttribute: (k) => { delete attrs[k]; },
      addEventListener(type, fn) { (listeners.get(type) || listeners.set(type, []).get(type)).push(fn); },
      removeEventListener(type, fn) {
        const arr = listeners.get(type);
        if (arr) listeners.set(type, arr.filter((f) => f !== fn));
      },
      emit(type) { for (const fn of [...(listeners.get(type) || [])]) fn({ target: this }); },
      decode: earlyRejectDecode ? () => Promise.reject(new Error('not ready')) : undefined,
    };
  };

  // (1) recordBackendFailure: decode() rejects while complete === false, then silent completion recovers via ensureDirectPoll!
  {
    const img = makeDirectImg('https://cdn.example.com/late-recover.png', { complete: false, naturalWidth: 0, earlyRejectDecode: true });
    const statuses = [];
    const doc = { querySelectorAll: (sel) => (sel === 'img' ? [img] : []) };
    // Proxy account so no directChecks existed beforehand — recordBackendFailure MUST start ensureDirectPoll itself!
    await context.api.hydrateRemoteImages(doc, 'p1', null, { onStatus: (st) => statuses.push(st) });
    assert.equal(statuses.at(-1).state, 'error');
    assert.equal(statuses.at(-1).failed, 1);

    // Wait a tick for early decode() rejection to settle (complete is still false!)
    await new Promise((r) => setTimeout(r, 15));
    // Now simulate WebKit decoding silently without emitting 'load'
    img.complete = true;
    img.naturalWidth = 320;
    await new Promise((r) => setTimeout(r, 150));

    assert.equal(statuses.at(-1).state, 'loaded', 'ensureDirectPoll recovers late decode even without load event or after early decode() rejection');
    assert.equal(statuses.at(-1).failed, 0);
    assert.equal(img.dataset.mpFailed, undefined);
  }

  // (2) fallbackToBackend: 10 direct HTTPS images fail simultaneously + 1 staggered later -> bounded <= 6 concurrency & clean settlement!
  {
    active = 0;
    maxConcurrent = 0;
    fetchedUrls.length = 0;
    const directImgs = Array.from({ length: 11 }, (_, i) => makeDirectImg(`https://cdn.example.com/fb-${i}.png`));
    const statuses = [];
    const doc = { querySelectorAll: (sel) => (sel === 'img' ? directImgs : []) };
    // Initial call has empty fetchQueue (all 11 are direct HTTPS), returns immediately while waiting on direct events
    await context.api.hydrateRemoteImages(doc, 'd1', null, { onStatus: (st) => statuses.push(st) });
    assert.equal(statuses.at(-1).state, 'loading');
    assert.equal(statuses.at(-1).pending, 11);

    // Fire 10 simultaneous direct errors -> must be capped at 6 concurrent backend fetches!
    for (let i = 0; i < 10; i++) directImgs[i].emit('error');
    await new Promise((r) => setTimeout(r, 90));
    assert.ok(maxConcurrent <= 6 && maxConcurrent >= 2, `fallbackToBackend concurrency must be capped at 6 (saw ${maxConcurrent})`);
    assert.equal(statuses.at(-1).state, 'loading', '11th direct image is still pending');
    assert.equal(statuses.at(-1).pending, 1);

    // Now workers have exited (activeWorkers === 0); 11th direct image fails later -> fresh worker MUST pump it and settle!
    directImgs[10].emit('error');
    await new Promise((r) => setTimeout(r, 60));
    assert.equal(fetchedUrls.length, 11, 'all 11 fallback images including staggered late one were pumped');
    assert.deepEqual({ ...statuses.at(-1) }, { state: 'loaded', failed: 0, pending: 0 });
  }

  // (3) forceRetry: skips already-decoded images unless mpFailed === "1", clearing mpFailed AFTER checking
  {
    fetchedUrls.length = 0;
    failUrl = '';
    const decodedOk = makeDirectImg('https://cdn.example.com/already-ok.png', { complete: true, naturalWidth: 400 });
    const failedMarked = makeDirectImg('https://cdn.example.com/was-failed.png', { complete: true, naturalWidth: 10 });
    failedMarked.dataset.mpFailed = '1';
    const brokenImg = makeDirectImg('https://cdn.example.com/still-broken.png', { complete: true, naturalWidth: 0 });
    brokenImg.dataset.mpFailed = '1';
    const doc = { querySelectorAll: (sel) => (sel === 'img' ? [decodedOk, failedMarked, brokenImg] : []) };
    const statuses = [];
    await context.api.hydrateRemoteImages(doc, 'd1', null, { forceRetry: true, onStatus: (st) => statuses.push(st) });

    assert.deepEqual(
      fetchedUrls,
      ['https://cdn.example.com/was-failed.png', 'https://cdn.example.com/still-broken.png'],
      'forceRetry skips already-decoded images without mpFailed, and retries mpFailed images'
    );
    assert.equal(failedMarked.dataset.mpFailed, undefined);
    assert.equal(brokenImg.dataset.mpFailed, undefined);
    assert.deepEqual({ ...statuses.at(-1) }, { state: 'loaded', failed: 0, pending: 0 });
  }
});

test('hydrateRemoteImages: synchronous worker skip never hits TDZ or hangs; visible overflow:hidden card containers with collapsed 0px used height are NOT treated as hidden', async () => {
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  const fetchedUrls = [];
  const context = vm.createContext({
    window: {
      MailBeaconSearch: require('../ui/mail-search.js'),
      MailBeaconSelection: require('../ui/mail-selection.js'),
      MailBeaconOperations: require('../ui/mail-operations.js'),
      MailBeaconViews: require('../ui/views.js'),
      MailBeaconPrefs: require('../ui/prefs.js'),
      MailBeaconBodyCache: require('../ui/body-cache.js'),
      MailBeaconRules: require('../ui/rules.js'),
      MailBeaconThreads: require('../ui/threads.js'),
      MailBeaconExtras: require('../ui/compose-extras.js'),
      MailBeaconPlatform: require('../ui/platform.js').forPlatform('macos'),
      MailPulseQuote: require('../ui/compose-quote.js'),
      __TAURI__: {
        core: {
          invoke: async (cmd, input) => {
            if (cmd !== 'fetch_mail_image') return;
            fetchedUrls.push(input.url);
            throw new Error('HTTP 404');
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: { querySelector: () => null, addEventListener() {} },
    console, setTimeout, clearTimeout, URL,
  });
  vm.runInContext(
    source.slice(0, source.indexOf('(async function boot()'))
      + '\nglobalThis.api = { S, hydrateRemoteImages, isHiddenInLayout };',
    context
  );
  context.api.S.accounts = [{ id: 'p1', email: 'proxy@test', proxy: { enabled: true } }];

  // (1) Synchronous worker skip: image is visible during collection, then becomes hidden before worker pops it.
  // Must resolve cleanly with zero ReferenceError (TDZ) and zero workerPromises hang!
  {
    let csCalls = 0;
    const flipImg = {
      tagName: 'IMG',
      localName: 'img',
      complete: true,
      naturalWidth: 0,
      dataset: {},
      src: 'https://cdn.example.com/flips-hidden.png',
      getAttribute: (k) => (k === 'src' ? 'https://cdn.example.com/flips-hidden.png' : null),
      hasAttribute: () => false,
    };
    const doc = {
      body: { tagName: 'BODY', localName: 'body' },
      defaultView: {
        getComputedStyle: () => {
          csCalls++;
          // First call (during collection): visible; second call (inside pumpFetchQueue worker): display:none
          return csCalls === 1 ? { display: 'inline' } : { display: 'none' };
        },
      },
      querySelectorAll: (sel) => (sel === 'img' ? [flipImg] : []),
    };
    const statuses = [];
    await context.api.hydrateRemoteImages(doc, 'p1', null, { onStatus: (st) => statuses.push(st) });
    assert.equal(fetchedUrls.length, 0, 'synchronously skipped worker must not call fetch_mail_image');
    assert.deepEqual({ ...statuses.at(-1) }, { state: 'loaded', failed: 0, pending: 0 });
  }

  // (2) Visible overflow:hidden card container & rounded <img> with collapsed 0px used height MUST NOT be hidden,
  // while maxHeight: 0px and explicit inline overflow:hidden;height:0 MUST remain hidden.
  {
    fetchedUrls.length = 0;
    const styles = new WeakMap();
    const makeEl = (tag, attrs = {}, computed = {}, parent = null) => {
      const map = { ...attrs };
      const el = {
        tagName: tag.toUpperCase(),
        localName: tag.toLowerCase(),
        parentElement: parent,
        dataset: {},
        complete: true,
        naturalWidth: 0,
        get src() { return map.src || ''; },
        set src(v) { map.src = v; },
        getAttribute: (k) => (k in map ? map[k] : null),
        hasAttribute: (k) => k in map,
        removeAttribute: (k) => { delete map[k]; },
      };
      styles.set(el, {
        display: 'block',
        visibility: 'visible',
        opacity: '1',
        overflow: 'visible',
        width: '600px',
        height: 'auto',
        maxWidth: 'none',
        maxHeight: 'none',
        position: 'static',
        ...computed,
      });
      return el;
    };

    const body = makeEl('body', {}, { display: 'block' });
    // Visible card wrapper whose used height collapsed to 0px while child <img alt=""> is broken/pending
    const cardDiv = makeEl(
      'div',
      { style: 'overflow:hidden; border-radius:8px; line-height:0; font-size:0;' },
      { overflow: 'hidden', height: '0px', maxHeight: 'none' },
      body
    );
    const cardBrokenImg = makeEl(
      'img',
      { src: 'https://cdn.example.com/card-broken.png', alt: '' },
      { display: 'inline', overflow: 'clip', width: '0px', height: '0px', maxHeight: 'none', maxWidth: 'none' },
      cardDiv
    );
    // Visible rounded <img> with inline overflow:hidden (no authored height:0) whose used height collapsed to 0px
    const roundedBrokenImg = makeEl(
      'img',
      { style: 'overflow:hidden; border-radius:8px;', src: 'https://cdn.example.com/rounded-broken.png', alt: '' },
      { display: 'inline', overflow: 'hidden', width: '0px', height: '0px', maxHeight: 'none', maxWidth: 'none' },
      body
    );
    // Explicitly hidden via CSS max-height: 0px + overflow: hidden
    const maxZeroDiv = makeEl('div', { class: 'pre' }, { overflow: 'hidden', maxHeight: '0px', height: '0px' }, body);
    const hiddenByMaxH = makeEl('img', { src: 'https://cdn.example.com/hidden-maxh.png' }, { display: 'inline' }, maxZeroDiv);
    // Explicitly hidden via inline overflow: hidden; height: 0
    const inlineZeroDiv = makeEl(
      'div',
      { class: 'wrap', style: 'overflow:hidden; height:0;' },
      { overflow: 'hidden', height: '0px', maxHeight: 'none' },
      body
    );
    const hiddenByInlineH = makeEl('img', { src: 'https://cdn.example.com/hidden-inlineh.png' }, { display: 'inline' }, inlineZeroDiv);

    const doc = {
      body,
      defaultView: { getComputedStyle: (el) => styles.get(el) || {} },
      querySelectorAll: (sel) => (sel === 'img' ? [cardBrokenImg, roundedBrokenImg, hiddenByMaxH, hiddenByInlineH] : []),
    };

    assert.equal(context.api.isHiddenInLayout(cardBrokenImg, doc), false, 'visible overflow:hidden card container with collapsed used 0px height must NOT be hidden');
    assert.equal(context.api.isHiddenInLayout(roundedBrokenImg, doc), false, 'visible overflow:hidden rounded img with collapsed used 0px height must NOT be hidden');
    assert.equal(context.api.isHiddenInLayout(hiddenByMaxH, doc), true, 'max-height:0px + overflow:hidden must remain hidden');
    assert.equal(context.api.isHiddenInLayout(hiddenByInlineH, doc), true, 'explicit inline height:0 + overflow:hidden must remain hidden');

    const statuses = [];
    await context.api.hydrateRemoteImages(doc, 'p1', null, { onStatus: (st) => statuses.push(st) });
    assert.deepEqual(
      fetchedUrls,
      ['https://cdn.example.com/card-broken.png', 'https://cdn.example.com/rounded-broken.png'],
      'visible card and rounded images are hydrated while genuinely hidden ones are skipped'
    );
    assert.deepEqual({ ...statuses.at(-1) }, { state: 'error', failed: 2, pending: 0 });
  }
});
