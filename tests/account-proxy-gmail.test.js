const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const appRaw = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
const appSource = appRaw.slice(0, appRaw.indexOf('(async function boot()'));

function parseAttrs(raw = '') {
  return Object.fromEntries([...raw.matchAll(/([\w-]+)(?:="([^"]*)")?/g)].map(([, key, value]) => [key, value ?? '']));
}

function buildAccountHarness(invokeImpl = async () => null) {
  const listeners = new Map();
  const calls = [];
  const refreshed = [];
  const body = { tagName: 'BODY' };
  let form = null;
  let proxyBox = null;
  let kinds = [];
  let links = [];

  const document = {
    activeElement: body,
    addEventListener(name, fn) {
      if (!listeners.has(name)) listeners.set(name, []);
      listeners.get(name).push(fn);
    },
    querySelector: sel => sel === '#acct-form-wrap' ? wrap : wrap.querySelector(sel),
    querySelectorAll: sel => sel === '.kind[data-kind]' ? kinds : [],
  };

  const wrap = {
    rawHtml: '',
    querySelector(sel) {
      if (sel === '#acct-form') return form;
      if (sel === '#acct-form-wrap') return wrap;
      if (sel === '.proxy-fields') return proxyBox;
      return form?.querySelector(sel) || null;
    },
    set innerHTML(html) {
      this.rawHtml = html;
      if (document.activeElement?.form === form) document.activeElement = body;
      const controls = [];
      const proxyMatch = html.match(/<div class="proxy-fields"([^>]*)>/);
      proxyBox = {
        hidden: !!(proxyMatch && /\bhidden\b/.test(proxyMatch[1])),
        className: 'proxy-fields',
      };
      kinds = [...html.matchAll(/<button class="kind[^"]*" data-kind="([^"]+)">/g)].map(([, id]) => ({
        dataset: { kind: id },
        classList: { contains: () => false },
        closest: sel => sel === '.kind[data-kind]' ? kinds.find(k => k.dataset.kind === id) : sel === '#acct-form-wrap' ? wrap : null,
      }));
      links = [...html.matchAll(/<a\b([^>]*)>([\s\S]*?)<\/a>/g)].map(([, raw, text]) => {
        const attrs = parseAttrs(raw);
        const node = {
          href: attrs.href || '',
          className: attrs.class || '',
          textContent: text,
          dataset: { link: attrs['data-link'] },
          closest: sel => sel === '[data-link]' ? node : null,
          classList: { contains: () => false },
        };
        return node;
      });
      const submitBtn = { tagName: 'BUTTON', type: 'submit', disabled: false, textContent: '登录并添加' };
      form = {
        id: 'acct-form',
        isConnected: true,
        dataset: {},
        elements: controls,
        matches: sel => sel === '#acct-form',
        closest: sel => sel === '.settings-body, .welcome-card' || sel === '#acct-form-wrap' ? wrap : sel === '#acct-form' ? form : null,
        querySelector(sel) {
          if (sel === '.proxy-fields') return proxyBox;
          if (sel === 'button[type=submit]') return submitBtn;
          if (sel === '[data-action="toggle-proxy-password"]') return toggleBtn;
          return controls.find(c => sel === `#${c.id}` || sel.match(/\[name=["']?([^\]"']+)/)?.[1] === c.name) || null;
        },
        querySelectorAll: () => controls,
      };
      const toggleBtn = {
        tagName: 'BUTTON',
        dataset: { action: 'toggle-proxy-password' },
        textContent: '显示',
        disabled: false,
        closest: sel => sel === '[data-action]' ? toggleBtn : sel === '.connection-password' ? { querySelector: s => s.includes('proxyPassword') ? form.proxyPassword : null } : null,
        classList: { contains: () => false },
      };
      controls.namedItem = name => controls.find(c => c.name === name || c.id === name) || null;
      for (const match of html.matchAll(/<input\b([^>]*)>|<select\b([^>]*)>([\s\S]*?)<\/select>/g)) {
        const attrs = parseAttrs(match[1] ?? match[2]);
        const options = [...(match[3] || '').matchAll(/<option\b([^>]*)>/g)].map(o => parseAttrs(o[1]));
        const control = {
          tagName: match[1] !== undefined ? 'INPUT' : 'SELECT',
          id: attrs.id || '',
          name: attrs.name || '',
          type: attrs.type || (match[1] !== undefined ? 'text' : 'select-one'),
          value: options.length ? (options.find(o => 'selected' in o) || options[0]).value : attrs.value || '',
          checked: 'checked' in attrs,
          required: 'required' in attrs,
          disabled: 'disabled' in attrs,
          form,
          dataset: {},
          classList: { contains: () => false },
          matches: sel => sel === 'input' ? control.tagName === 'INPUT' : sel === 'select' && control.tagName === 'SELECT',
          closest: sel => sel === '#acct-form-wrap' ? wrap : sel === '#acct-form' ? form : null,
          focus() { if (control.form === form && !control.disabled) document.activeElement = control; },
        };
        controls.push(control);
        if (control.name) form[control.name] = control;
      }
      form.toggleBtn = toggleBtn;
    },
  };

  class FormDataFixture {
    constructor(current) {
      this.values = current.elements
        .filter(c => c.name && !c.disabled && (c.type !== 'checkbox' || c.checked))
        .map(c => [c.name, c.type === 'checkbox' ? 'on' : c.value]);
    }
    entries() { return this.values[Symbol.iterator](); }
    [Symbol.iterator]() { return this.entries(); }
    get(name) { return this.values.find(([k]) => k === name)?.[1] ?? null; }
  }

  const sandbox = vm.createContext({
    window: {
      MailBeaconAccountRepair: require('../ui/account-repair.js'),
      MailBeaconDropdown: { refresh: el => refreshed.push(el?.name || el?.id || null) },
      __TAURI__: {
        core: {
          invoke: async (cmd, args) => {
            calls.push({ cmd, args: structuredClone(args) });
            return invokeImpl(cmd, args);
          },
        },
        event: { listen: async () => {} },
      },
    },
    document,
    FormData: FormDataFixture,
    console,
    setTimeout,
    clearTimeout,
  });
  vm.runInContext(appSource + `
    render=renderList=renderReader=renderSidebar=updateBadge=paintPreviews=closeOverlay=go=toast=function(){};
    globalThis.api = {
      S, accountForm, accountConnectionForm, submitAccount, runAccountRepair, openSettings,
      formatProxySummary, syncProxyFields, kindHintHtml,
      setFormKind: k => { formKind = k; },
      setReceiveProtocol: p => { formReceiveProtocol = p; },
    };
  `, sandbox);

  const emit = async (name, event) => {
    for (const fn of listeners.get(name) || []) await fn(event);
  };

  return {
    api: sandbox.api,
    document,
    wrap,
    calls,
    refreshed,
    form: () => form,
    proxyBox: () => proxyBox,
    kinds: () => kinds,
    links: () => links,
    emit,
  };
}

test('Gmail form and repair form render clickable external app-password link and invoke open_link', async () => {
  const h = buildAccountHarness();
  h.api.setFormKind('gmail');
  h.wrap.innerHTML = h.api.accountForm();

  assert.ok(h.wrap.rawHtml.includes('<a href="https://myaccount.google.com/apppasswords" data-link="https://myaccount.google.com/apppasswords" class="hint-link">myaccount.google.com/apppasswords</a>'));
  assert.match(h.wrap.rawHtml, /两步验证/);
  assert.match(h.wrap.rawHtml, /自动去空格/);
  assert.match(h.wrap.rawHtml, /无痕窗口/);

  let prevented = false;
  await h.emit('click', { target: h.links()[0], preventDefault() { prevented = true; } });
  assert.equal(prevented, true);
  assert.deepEqual(h.calls, [{ cmd: 'open_link', args: { url: 'https://myaccount.google.com/apppasswords' } }]);

  const gmailRepair = h.api.accountConnectionForm({
    id: 'g1', kind: 'gmail', email: 'u@gmail.com', name: 'Gmail', receiveProtocol: 'imap',
    imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465,
  });
  assert.ok(gmailRepair.includes('<a href="https://myaccount.google.com/apppasswords" data-link="https://myaccount.google.com/apppasswords" class="hint-link">myaccount.google.com/apppasswords</a>'));

  const qqRepair = h.api.accountConnectionForm({
    id: 'q1', kind: 'qq', email: 'u@qq.com', name: 'QQ', receiveProtocol: 'imap',
    imapHost: 'imap.qq.com', imapPort: 993, smtpHost: 'smtp.qq.com', smtpPort: 465,
  });
  assert.equal(qqRepair.includes('myaccount.google.com/apppasswords'), false);
});

test('toggling proxyEnabled updates visibility and required flags in place without rebuilding form or losing focus', async () => {
  const h = buildAccountHarness();
  h.api.setFormKind('gmail');
  h.wrap.innerHTML = h.api.accountForm();

  const initialForm = h.form();
  const checkbox = initialForm.proxyEnabled;
  assert.equal(h.proxyBox().hidden, true);
  assert.equal(initialForm.proxyHost.required, false);
  assert.equal(initialForm.proxyPort.required, false);

  checkbox.focus();
  checkbox.checked = true;
  await h.emit('change', { target: checkbox });

  assert.equal(h.form(), initialForm, '#acct-form must not be rebuilt when toggling proxyEnabled');
  assert.equal(h.document.activeElement, checkbox, 'focus must stay on proxyEnabled checkbox');
  assert.equal(h.proxyBox().hidden, false);
  assert.equal(initialForm.proxyHost.required, true);
  assert.equal(initialForm.proxyPort.required, true);
  assert.ok(h.refreshed.includes('proxyKind'));

  checkbox.checked = false;
  await h.emit('change', { target: checkbox });
  assert.equal(h.form(), initialForm);
  assert.equal(h.document.activeElement, checkbox);
  assert.equal(h.proxyBox().hidden, true);
  assert.equal(initialForm.proxyHost.required, false);
  assert.equal(initialForm.proxyPort.required, false);
});

test('switching kind and receiveProtocol preserves filled proxy inputs and refreshes proxyKind dropdown', async () => {
  const h = buildAccountHarness();
  h.api.setFormKind('gmail');
  h.wrap.innerHTML = h.api.accountForm();

  const f = h.form();
  f.email.value = 'u@gmail.com';
  f.name.value = 'User';
  f.proxyEnabled.checked = true;
  await h.emit('change', { target: f.proxyEnabled });
  f.proxyKind.value = 'http';
  f.proxyHost.value = '127.0.0.1';
  f.proxyPort.value = '7897';
  f.proxyUsername.value = 'alice';
  f.proxyPassword.value = 'proxy-pass';

  h.refreshed.length = 0;
  await h.emit('click', { target: h.kinds().find(k => k.dataset.kind === 'custom'), preventDefault() {} });
  const afterKind = h.form();
  assert.equal(afterKind.email.value, 'u@gmail.com');
  assert.equal(afterKind.proxyEnabled.checked, true);
  assert.equal(afterKind.proxyKind.value, 'http');
  assert.equal(afterKind.proxyHost.value, '127.0.0.1');
  assert.equal(afterKind.proxyPort.value, '7897');
  assert.equal(afterKind.proxyUsername.value, 'alice');
  assert.equal(afterKind.proxyPassword.value, 'proxy-pass');
  assert.equal(h.proxyBox().hidden, false);
  assert.equal(afterKind.proxyHost.required, true);
  assert.ok(h.refreshed.includes('proxyKind'));

  h.refreshed.length = 0;
  afterKind.receiveProtocol.focus();
  afterKind.receiveProtocol.value = 'pop3';
  await h.emit('change', { target: afterKind.receiveProtocol });
  const afterProto = h.form();
  assert.equal(afterProto.proxyEnabled.checked, true);
  assert.equal(afterProto.proxyKind.value, 'http');
  assert.equal(afterProto.proxyHost.value, '127.0.0.1');
  assert.equal(afterProto.proxyPort.value, '7897');
  assert.equal(afterProto.proxyUsername.value, 'alice');
  assert.equal(afterProto.proxyPassword.value, 'proxy-pass');
  assert.equal(h.proxyBox().hidden, false);
  assert.equal(h.document.activeElement, afterProto.receiveProtocol);
  assert.ok(h.refreshed.includes('proxyKind'));
});

test('submitAccount normalizes Gmail password, sends proxy payload, and preserves proxy inputs on failure', async () => {
  const h = buildAccountHarness(async cmd => {
    if (cmd === 'add_account') throw new Error('模拟登录失败');
    return null;
  });
  h.api.setFormKind('gmail');
  h.wrap.innerHTML = h.api.accountForm();

  const f = h.form();
  f.email.value = 'user@gmail.com';
  f.password.value = ' abcd efgh ijkl mnop ';
  f.name.value = 'Gmail';
  f.proxyEnabled.checked = true;
  await h.emit('change', { target: f.proxyEnabled });
  f.proxyKind.value = 'http';
  f.proxyHost.value = ' 127.0.0.1 ';
  f.proxyPort.value = '8080';
  f.proxyUsername.value = ' user ';
  f.proxyPassword.value = 'secret';

  await h.api.submitAccount(f);

  assert.equal(h.calls.length, 1);
  assert.equal(h.calls[0].cmd, 'add_account');
  assert.equal(h.calls[0].args.input.password, 'abcdefghijklmnop');
  assert.deepEqual(h.calls[0].args.input.proxy, {
    enabled: true, kind: 'http', host: '127.0.0.1', port: 8080, username: 'user', password: 'secret',
  });

  const restored = h.form();
  assert.equal(restored.proxyEnabled.checked, true);
  assert.equal(restored.proxyKind.value, 'http');
  assert.equal(restored.proxyHost.value, ' 127.0.0.1 ');
  assert.equal(restored.proxyPort.value, '8080');
  assert.equal(restored.proxyUsername.value, ' user ');
  assert.equal(restored.proxyPassword.value, 'secret');
  assert.equal(h.proxyBox().hidden, false);
  assert.equal(restored.proxyHost.required, true);
  assert.equal(h.document.activeElement, restored.password);
});

test('formatProxySummary formats enabled proxies including IPv6 and omits disabled proxies', () => {
  const h = buildAccountHarness();
  assert.equal(h.api.formatProxySummary(null), '');
  assert.equal(h.api.formatProxySummary({ enabled: false, kind: 'socks5', host: '127.0.0.1', port: 7897 }), '');
  assert.equal(h.api.formatProxySummary({ enabled: true, kind: 'socks5', host: '127.0.0.1', port: 7897 }), 'SOCKS5 127.0.0.1:7897');
  assert.equal(h.api.formatProxySummary({ enabled: true, kind: 'http', host: '::1', port: 8080 }), 'HTTP [::1]:8080');
});

test('repair form handles proxy changes, password visibility, and clears proxy password after save', async () => {
  const calls = [];
  const listeners = new Map();
  const proxySummaryEl = { hidden: true, textContent: '' };
  const section = {
    dataset: { settingsAccount: 'a1' },
    querySelector(sel) {
      if (sel === '.settings-account-toggle') return { setAttribute() {} };
      if (sel === '.settings-account-details') return { hidden: false };
      if (sel === '.account-proxy-summary') return proxySummaryEl;
      if (sel === '.account-bulk-summary') return { hidden: true, textContent: '', classList: { toggle() {} } };
      return null;
    },
  };
  const overlay = { querySelectorAll: sel => sel === '.settings-account' ? [section] : [] };
  const statusEl = { hidden: true, textContent: '', classList: { remove() {}, add() {} } };
  const proxyBox = { hidden: true };
  const clearWrap = { hidden: true };
  const proxyHint = { hidden: true };
  const repairPassBtn = { textContent: '显示', disabled: false };
  const proxyToggleBtn = {
    textContent: '显示',
    disabled: false,
    dataset: { action: 'toggle-proxy-password' },
    classList: { contains: () => false },
  };
  const makeControl = (name, props = {}) => {
    const c = {
      name,
      type: props.type || 'text',
      value: props.value ?? '',
      checked: !!props.checked,
      required: false,
      disabled: false,
      placeholder: '',
      classList: { contains: () => false },
      closest: sel => sel === '.account-repair-form' ? repairForm : sel === '.proxy-clear' ? clearWrap : null,
      ...props,
    };
    return c;
  };
  const controls = [
    makeControl('name', { value: 'Gmail' }),
    makeControl('password', { type: 'password', value: 'abcd efgh ijkl mnop' }),
    makeControl('imapHost', { value: 'imap.gmail.com' }),
    makeControl('imapPort', { value: '993' }),
    makeControl('smtpHost', { value: 'smtp.gmail.com' }),
    makeControl('smtpPort', { value: '465' }),
    makeControl('proxyEnabled', { type: 'checkbox', checked: false }),
    makeControl('proxyKind', { type: 'select-one', value: 'socks5' }),
    makeControl('proxyHost', { value: '' }),
    makeControl('proxyPort', { value: '' }),
    makeControl('proxyUsername', { value: '' }),
    makeControl('proxyPassword', { type: 'password', value: '' }),
    makeControl('proxyClearPassword', { type: 'checkbox', checked: false }),
  ];
  controls.namedItem = name => controls.find(c => c.name === name) || null;
  for (const c of controls) controls[c.name] = c;

  const repairForm = {
    isConnected: true,
    dataset: { accountRepair: 'a1' },
    elements: controls,
    matches: sel => sel === '.account-repair-form',
    querySelector(sel) {
      if (sel === '.connection-status') return statusEl;
      if (sel === '.proxy-fields') return proxyBox;
      if (sel === '[data-action="repair-password"]') return repairPassBtn;
      if (sel === '[data-action="toggle-proxy-password"]') return proxyToggleBtn;
      if (sel === '.proxy-password-hint') return proxyHint;
      return null;
    },
    querySelectorAll: () => [...controls, repairPassBtn, proxyToggleBtn],
  };
  proxyToggleBtn.closest = sel => sel === '[data-action]'
    ? proxyToggleBtn
    : sel === '.connection-password'
      ? { querySelector: s => s.includes('proxyPassword') ? controls.proxyPassword : null }
      : null;

  class FormDataFixture {
    constructor(current) {
      this.values = current.elements
        .filter(c => c.name && !c.disabled && (c.type !== 'checkbox' || c.checked))
        .map(c => [c.name, c.type === 'checkbox' ? 'on' : c.value]);
    }
    entries() { return this.values[Symbol.iterator](); }
    [Symbol.iterator]() { return this.entries(); }
  }

  const sandbox = vm.createContext({
    window: {
      MailBeaconAccountRepair: require('../ui/account-repair.js'),
      MailBeaconDropdown: { refresh() {} },
      __TAURI__: {
        core: {
          invoke: async (cmd, args) => {
            calls.push({ cmd, args });
            if (cmd === 'test_account_connection') return { receive: { ok: true }, send: { ok: true } };
            if (cmd === 'update_account_connection') {
              return {
                id: 'a1', kind: 'gmail', email: 'u@gmail.com', name: 'Gmail', receiveProtocol: 'imap',
                receiveEpoch: 1, connectionRevision: 2,
                imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465,
                proxy: {
                  enabled: args.input.proxy.enabled,
                  kind: args.input.proxy.kind,
                  host: args.input.proxy.host,
                  port: args.input.proxy.port,
                  username: args.input.proxy.username,
                  hasPassword: !args.input.proxy.clearPassword && !!args.input.proxy.password,
                },
              };
            }
            return null;
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: {
      addEventListener(name, fn) {
        if (!listeners.has(name)) listeners.set(name, []);
        listeners.get(name).push(fn);
      },
      querySelector: sel => sel === '#overlay' ? overlay : null,
      querySelectorAll: () => [],
    },
    FormData: FormDataFixture,
    console,
    setTimeout,
    clearTimeout,
  });
  vm.runInContext(appSource + `
    render=renderList=renderReader=renderSidebar=updateBadge=paintPreviews=toast=function(){};
    globalThis.api = { S, runAccountRepair, accountConnectionForm };
  `, sandbox);
  sandbox.api.S.accounts = [{
    id: 'a1', kind: 'gmail', email: 'u@gmail.com', name: 'Gmail', receiveProtocol: 'imap',
    receiveEpoch: 1, connectionRevision: 1,
    imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465,
    proxy: { enabled: false, kind: 'socks5', host: '', port: 0, username: '', hasPassword: false },
  }];
  const emit = async (name, ev) => { for (const fn of listeners.get(name) || []) await fn(ev); };

  // Enable proxy via change event
  controls.proxyEnabled.checked = true;
  await emit('change', { target: controls.proxyEnabled });
  assert.equal(proxyBox.hidden, false);
  assert.equal(controls.proxyHost.required, true);
  assert.match(statusEl.textContent, /设置尚未保存/);

  controls.proxyKind.value = 'http';
  controls.proxyHost.value = '127.0.0.1';
  controls.proxyPort.value = '7897';
  controls.proxyUsername.value = 'alice';
  controls.proxyPassword.value = 'secret-proxy';

  // Reveal proxy password
  await emit('click', { target: proxyToggleBtn, preventDefault() {} });
  assert.equal(controls.proxyPassword.type, 'text');
  assert.equal(proxyToggleBtn.textContent, '隐藏');

  // Test connection sends normalized Gmail password + proxy
  await sandbox.api.runAccountRepair(repairForm, 'test');
  assert.equal(calls[0].cmd, 'test_account_connection');
  assert.equal(calls[0].args.input.password, 'abcdefghijklmnop');
  assert.equal(calls[0].args.input.proxy.kind, 'http');

  // Save clears proxyPassword, resets type='password', reveals clear control, updates summary
  await sandbox.api.runAccountRepair(repairForm, 'save');
  assert.equal(calls[1].cmd, 'update_account_connection');
  assert.equal(controls.proxyPassword.value, '');
  assert.equal(controls.proxyPassword.type, 'password');
  assert.equal(proxyToggleBtn.textContent, '显示');
  assert.equal(clearWrap.hidden, false);
  assert.equal(proxyHint.hidden, false);
  assert.equal(proxySummaryEl.hidden, false);
  assert.equal(proxySummaryEl.textContent, '代理 · HTTP 127.0.0.1:7897');

  // Checking proxyClearPassword marks dirty and clears typed password; typing new password unchecks it
  controls.proxyPassword.value = 'typed';
  controls.proxyClearPassword.checked = true;
  await emit('change', { target: controls.proxyClearPassword });
  assert.equal(controls.proxyPassword.value, '');
  assert.match(statusEl.textContent, /设置尚未保存/);

  controls.proxyPassword.value = 'newer';
  await emit('input', { target: controls.proxyPassword });
  assert.equal(controls.proxyClearPassword.checked, false);

  // Repair form markup with saved proxy password renders clear checkbox visible
  const markupWithSaved = sandbox.api.accountConnectionForm({
    ...sandbox.api.S.accounts[0],
    proxy: { enabled: true, kind: 'socks5', host: '127.0.0.1', port: 7897, username: 'alice', hasPassword: true },
  });
  assert.match(markupWithSaved, /<label class="proxy-clear"><input name="proxyClearPassword" type="checkbox">清除<\/label>/);
});
