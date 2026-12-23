const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const appRaw = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
const appSource = appRaw.slice(0, appRaw.indexOf('(async function boot()'));

test('mock.js implements detect_proxy_suggestion and wake_offline_accounts matching backend contract', async () => {
  const ctx = vm.createContext({
    window: {},
    location: { search: '' },
    document: {},
    setTimeout: fn => { fn(); return 1; },
    clearTimeout() {},
    structuredClone,
  });
  vm.runInContext(fs.readFileSync(require.resolve('../ui/mock.js'), 'utf8'), ctx);
  const invoke = ctx.window.__TAURI__.core.invoke;

  // Domestic kinds & .cn/.edu.cn hosts always return null even when system proxy is set
  ctx.window.__mockSystemProxy = { kind: 'socks5', host: '127.0.0.1', port: 7897 };
  assert.equal(await invoke('detect_proxy_suggestion', { targetHost: 'imap.qq.com', kind: 'qq', excludeAccountId: null }), null);
  assert.equal(await invoke('detect_proxy_suggestion', { targetHost: 'mail.buaa.edu.cn', kind: 'custom', excludeAccountId: null }), null);
  assert.equal(await invoke('detect_proxy_suggestion', { targetHost: '127.0.0.1', kind: 'custom', excludeAccountId: null }), null);

  // Overseas host falls back to system proxy when no account proxy exists
  const sysSug = await invoke('detect_proxy_suggestion', { targetHost: 'imap.gmail.com', kind: 'gmail', excludeAccountId: null });
  assert.deepEqual(JSON.parse(JSON.stringify(sysSug)), {
    kind: 'socks5',
    host: '127.0.0.1',
    port: 7897,
    username: '',
    hasPassword: false,
    source: 'system',
    sourceEmail: null,
    matchCount: 0,
  });

  // wake_offline_accounts counts only offline accounts and supports optional accountId filter
  ctx.window.__mockLive = { a1: { state: 'offline' }, a2: { state: 'online' } };
  assert.equal(await invoke('wake_offline_accounts', {}), 1);
  assert.equal(await invoke('wake_offline_accounts', { accountId: 'a2' }), 0);
  assert.equal(await invoke('wake_offline_accounts', { accountId: 'a1' }), 1);
});

test('proxy smart prefill: auto-fills 4th Gmail from existing online Gmail accounts, stays silent on domestic/edu, and clears auto-proxy when switching back to QQ', async () => {
  const calls = [];
  const listeners = new Map();
  let currentForm = null;

  function makeDomFromHtml(html) {
    const parseAttrs = (raw = '') => Object.fromEntries([...raw.matchAll(/([\w-]+)(?:="([^"]*)")?/g)].map(([, k, v]) => [k, v ?? '']));
    const proxyBox = { hidden: /<div class="proxy-fields"[^>]*\bhidden\b/.test(html) };
    const hintMatch = html.match(/<div class="form-hint proxy-auto-hint"([^>]*)>([\s\S]*?)<\/div>/);
    const autoHintEl = {
      hidden: !!(hintMatch && /\bhidden\b/.test(hintMatch[1])),
      textContent: hintMatch ? hintMatch[2] : '',
    };
    const suggestMatch = html.match(/<div class="proxy-suggest-row"([^>]*)>/);
    const suggestAttrs = parseAttrs(suggestMatch ? suggestMatch[1] : '');
    const suggestTextEl = { textContent: '' };
    const suggestRow = {
      hidden: !!(suggestMatch && /\bhidden\b/.test(suggestMatch[1])),
      dataset: { proxySuggest: (suggestAttrs['data-proxy-suggest'] || '').replace(/&quot;/g, '"') },
      querySelector: sel => sel === '.proxy-suggest-text' ? suggestTextEl : null,
      closest: sel => sel === '.proxy-suggest-row' ? suggestRow : null,
    };
    const assistEl = { hidden: true, innerHTML: '' };
    const formMatch = html.match(/<form[^>]*id="acct-form"([^>]*)>/);
    const formAttrs = parseAttrs(formMatch ? formMatch[1] : '');
    const controls = [];
    const form = {
      id: 'acct-form',
      isConnected: true,
      dataset: formAttrs['data-proxy-auto'] ? { proxyAuto: formAttrs['data-proxy-auto'] } : {},
      elements: controls,
      matches: sel => sel === '#acct-form',
      closest: sel => sel === '#acct-form' ? form : sel === '#acct-form-wrap' || sel === '.settings-body, .welcome-card' ? wrap : null,
      querySelector(sel) {
        if (sel === '.proxy-fields') return proxyBox;
        if (sel === '.proxy-auto-hint') return autoHintEl;
        if (sel === '.proxy-suggest-row') return suggestRow;
        if (sel === '.acct-domain-assist') return assistEl;
        if (sel === 'button[type=submit]') return submitBtn;
        if (sel === '[data-action="apply-acct-proxy-retry"]') return retryBtn;
        return controls.find(c => sel === `#${c.id}` || sel.match(/\[name=["']?([^\]"']+)/)?.[1] === c.name) || null;
      },
      querySelectorAll: () => controls,
    };
    const submitBtn = { tagName: 'BUTTON', type: 'submit', disabled: false, textContent: '登录并添加', focus() { doc.activeElement = submitBtn; } };
    const bannerMatch = html.match(/<div class="proxy-repair-banner"([^>]*)>/);
    const retryBtn = bannerMatch ? {
      tagName: 'BUTTON',
      dataset: { action: 'apply-acct-proxy-retry' },
      disabled: false,
      focus() { doc.activeElement = retryBtn; },
      closest: sel => sel === '[data-action]' ? retryBtn : sel === '#acct-form' ? form : sel === '.proxy-repair-banner' ? {
        hidden: false,
        dataset: { proxySuggest: (parseAttrs(bannerMatch[1])['data-proxy-suggest'] || '').replace(/&quot;/g, '"') },
      } : null,
    } : null;
    controls.namedItem = name => controls.find(c => c.name === name || c.id === name) || null;
    for (const m of html.matchAll(/<input\b([^>]*)>|<select\b([^>]*)>([\s\S]*?)<\/select>/g)) {
      const attrs = parseAttrs(m[1] ?? m[2]);
      const opts = [...(m[3] || '').matchAll(/<option\b([^>]*)>/g)].map(o => parseAttrs(o[1]));
      const c = {
        tagName: m[1] !== undefined ? 'INPUT' : 'SELECT',
        id: attrs.id || '',
        name: attrs.name || '',
        type: attrs.type || (m[1] !== undefined ? 'text' : 'select-one'),
        value: opts.length ? (opts.find(o => 'selected' in o) || opts[0]).value : attrs.value || '',
        checked: 'checked' in attrs,
        required: 'required' in attrs,
        disabled: 'disabled' in attrs,
        form,
        dataset: {},
        focus() { if (!c.disabled) doc.activeElement = c; },
        closest: sel => sel === '#acct-form' ? form : sel === '#acct-form-wrap' ? wrap : null,
      };
      controls.push(c);
      if (c.name) form[c.name] = c;
    }
    form._proxyBox = proxyBox;
    form._autoHint = autoHintEl;
    form._suggestRow = suggestRow;
    form._suggestText = suggestTextEl;
    form._assist = assistEl;
    form._retryBtn = retryBtn;
    return form;
  }

  const wrap = {
    rawHtml: '',
    set innerHTML(html) {
      this.rawHtml = html;
      currentForm = makeDomFromHtml(html);
    },
    querySelector(sel) {
      if (sel === '#acct-form') return currentForm;
      if (sel === '#acct-form-wrap') return wrap;
      return currentForm?.querySelector(sel) || null;
    },
  };
  const doc = {
    activeElement: { tagName: 'BODY' },
    addEventListener(name, fn) {
      if (!listeners.has(name)) listeners.set(name, []);
      listeners.get(name).push(fn);
    },
    querySelector: sel => sel === '#acct-form-wrap' ? wrap : wrap.querySelector(sel),
    querySelectorAll: () => [],
  };
  class FormDataMock {
    constructor(f) {
      this.values = f.elements.filter(c => c.name && !c.disabled && (c.type !== 'checkbox' || c.checked))
        .map(c => [c.name, c.type === 'checkbox' ? 'on' : c.value]);
    }
    get(n) { return this.values.find(([k]) => k === n)?.[1] ?? null; }
    entries() { return this.values[Symbol.iterator](); }
    [Symbol.iterator]() { return this.entries(); }
  }

  let systemSuggestion = null;
  const ctx = vm.createContext({
    window: {
      MailBeaconAccountRepair: require('../ui/account-repair.js'),
      MailBeaconDropdown: { refresh() {} },
      __TAURI__: {
        core: {
          invoke: async (cmd, args) => {
            calls.push({ cmd, args: args === undefined ? undefined : JSON.parse(JSON.stringify(args)) });
            if (cmd === 'detect_proxy_suggestion') return systemSuggestion;
            if (cmd === 'add_account') throw new Error('直连 imap.gmail.com:993 超时（未启用代理）');
            return null;
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: doc,
    FormData: FormDataMock,
    console,
    setTimeout,
    clearTimeout,
  });
  vm.runInContext(appSource + `
    render=renderList=renderReader=renderSidebar=updateBadge=paintPreviews=closeOverlay=go=toast=function(){};
    globalThis.api = {
      S, accountForm, submitAccount, switchAccountFormKind, probeAccountFormProxy, updateAccountDomainAssist,
      setKind: k => { formKind = k; },
      getKind: () => formKind,
    };
  `, ctx);
  const { api } = ctx;
  const emit = async (name, ev) => { for (const fn of listeners.get(name) || []) await fn(ev); };

  // Updated label check
  api.setKind('qq');
  wrap.innerHTML = api.accountForm();
  assert.match(wrap.rawHtml, /使用网络代理连接此邮箱/);
  assert.doesNotMatch(wrap.rawHtml, /为此邮箱单独使用代理/);

  // Seed 3 online Gmail accounts with SOCKS5 127.0.0.1:7897 + 1 BUAA custom account
  api.S.accounts = [1, 2, 3].map(i => ({
    id: `g${i}`, kind: 'gmail', email: `g${i}@gmail.com`, name: `G${i}`, receiveProtocol: 'imap',
    imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465,
    proxy: { enabled: true, kind: 'socks5', host: '127.0.0.1', port: 7897, username: '', hasPassword: false },
  }));
  api.S.live = { g1: { state: 'online' }, g2: { state: 'online' }, g3: { state: 'online' } };

  // 1) Domestic QQ stays completely unproxied
  assert.equal(currentForm.proxyEnabled.checked, false);
  assert.equal(currentForm._proxyBox.hidden, true);

  // 2) Typing @foxmail.com under custom suggests QQ preset; @outlook.com suggests Outlook server hosts
  api.switchAccountFormKind('custom', wrap);
  currentForm.email.value = 'student@buaa.edu.cn';
  await emit('input', { target: currentForm.email });
  assert.equal(currentForm.proxyEnabled.checked, false, '.edu.cn must never auto-enable proxy');
  assert.equal(currentForm._suggestRow.hidden, true, '.edu.cn must never show proxy chip');

  currentForm.email.value = 'someone@foxmail.com';
  await emit('input', { target: currentForm.email });
  assert.equal(currentForm._assist.hidden, false);
  assert.match(currentForm._assist.innerHTML, /data-action="switch-detected-kind" data-kind="qq"/);

  currentForm.email.value = 'global@outlook.com';
  await emit('input', { target: currentForm.email });
  assert.equal(currentForm._assist.hidden, false);
  assert.match(currentForm._assist.innerHTML, /data-action="apply-provider-preset" data-domain="outlook\.com"/);
  const presetBtn = {
    dataset: { action: 'apply-provider-preset', domain: 'outlook.com' }, classList: { contains: () => false },
    disabled: false,
    closest: sel => sel === '[data-action]' ? presetBtn : sel === '#acct-form-wrap' ? wrap : null,
  };
  await emit('click', { target: presetBtn, preventDefault() {} });
  assert.equal(currentForm.imapHost.value, 'imap-mail.outlook.com');
  assert.equal(currentForm.smtpHost.value, 'smtp-mail.outlook.com');
  assert.equal(currentForm.smtpPort.value, '587');

  // 3) Switching to Gmail automatically checks proxyEnabled and fills SOCKS5 127.0.0.1:7897!
  api.switchAccountFormKind('gmail', wrap);
  assert.equal(currentForm.proxyEnabled.checked, true);
  assert.equal(currentForm._proxyBox.hidden, false);
  assert.equal(currentForm.proxyKind.value, 'socks5');
  assert.equal(currentForm.proxyHost.value, '127.0.0.1');
  assert.equal(currentForm.proxyPort.value, '7897');
  assert.equal(currentForm._autoHint.hidden, false);
  assert.match(currentForm._autoHint.textContent, /已按现有 Gmail 账户自动填入代理 SOCKS5 127\.0\.0\.1:7897/);

  // 4) Switching back to QQ without manual proxy edits automatically clears auto-filled proxy!
  api.switchAccountFormKind('qq', wrap);
  assert.equal(currentForm.proxyEnabled.checked, false);
  assert.equal(currentForm._proxyBox.hidden, true);
  assert.equal(currentForm.proxyHost.value, '');

  // 5) Cold-start 1st Gmail (no existing account proxies) probes detect_proxy_suggestion & auto-fills system proxy
  api.S.accounts = [];
  api.S.live = {};
  systemSuggestion = {
    kind: 'socks5', host: '127.0.0.1', port: 7897, username: '', hasPassword: false,
    source: 'system', sourceEmail: null, matchCount: 0,
  };
  api.switchAccountFormKind('gmail', wrap);
  await new Promise(r => setImmediate(r));
  assert.equal(currentForm.proxyEnabled.checked, true);
  assert.equal(currentForm.proxyHost.value, '127.0.0.1');
  assert.equal(currentForm.proxyPort.value, '7897');
  assert.match(currentForm._autoHint.textContent, /已填入检测到的本机代理 SOCKS5 127\.0\.0\.1:7897/);

  // 6) Unproxied timeout failure offers 1-click proxy retry and focuses retry button instead of password
  currentForm.proxyEnabled.checked = false;
  currentForm.dataset.proxyTouched = 'true';
  currentForm.email.value = 'li42584450@gmail.com';
  currentForm.password.value = 'abcd efgh ijkl mnop';
  await api.submitAccount(currentForm);
  assert.ok(currentForm._retryBtn, 'timeout failure must render 1-click proxy retry action');
  assert.equal(doc.activeElement, currentForm._retryBtn, 'timeout failure must not mislead focus onto password');
});

test('repair routing priority, multi-offline collapse, smart focus, 1-click proxy repair, and live Settings row refresh', async () => {
  const calls = [];
  const listeners = new Map();
  let focusedEl = null;
  let scrolledId = null;

  // Build lightweight DOM for #overlay settings sheet
  const overlay = {
    _html: '',
    sections: [],
    forms: [],
    set innerHTML(html) {
      this._html = html;
      this.sections = [];
      this.forms = [];
      const parts = html.split('<section class="settings-account" data-settings-account="').slice(1);
      for (const chunk of parts) {
        const qIdx = chunk.indexOf('">');
        const id = chunk.slice(0, qIdx);
        const body = chunk.slice(qIdx + 2);
        const sMatch = body.match(/<span class="s([^"]*)">([\s\S]*?)<\/span>/);
        const clsSet = new Set((sMatch?.[1] || '').trim().split(/\s+/).filter(Boolean));
        const statusSpan = {
          textContent: sMatch?.[2] || '',
          classList: {
            toggle(c, on) { if (on) clsSet.add(c); else clsSet.delete(c); },
            contains: c => clsSet.has(c),
          },
        };
        const toggleBtn = {
          attributes: {},
          setAttribute(k, v) { this.attributes[k] = v; },
          focus() { focusedEl = { kind: 'toggle', id }; },
        };
        const detailsPane = { hidden: /class="settings-account-details"[^>]*\bhidden\b/.test(body) };
        const proxySummary = { hidden: true, textContent: '' };
        const bulkSummary = { hidden: true, textContent: '', classList: { toggle() {} } };

        const bannerMatch = body.match(/<div class="proxy-repair-banner"([^>]*)>([\s\S]*?)<\/div>/);
        const dsMatch = bannerMatch?.[1]?.match(/data-proxy-suggest="([^"]*)"/);
        const banner = {
          hidden: !!(bannerMatch && /\bhidden\b/.test(bannerMatch[1])),
          dataset: { proxySuggest: dsMatch ? dsMatch[1].replace(/&quot;/g, '"') : '' },
          innerHTML: bannerMatch?.[2] || '',
        };
        const applyRepairBtn = {
          dataset: { action: 'apply-repair-proxy' }, classList: { contains: () => false },
          disabled: false,
          focus() { focusedEl = { kind: 'apply-repair-proxy', id }; },
          closest: sel => sel === '.proxy-repair-banner' ? banner : sel === '.account-repair-form' ? repairForm : sel === '[data-action]' ? applyRepairBtn : null,
        };
        const connMatch = body.match(/<p class="connection-status([^"]*)"[^>]*>([\s\S]*?)<\/p>/);
        const connCls = new Set((connMatch?.[1] || '').trim().split(/\s+/).filter(Boolean));
        const connStatus = {
          hidden: /<p class="connection-status[^"]*"[^>]*\bhidden\b/.test(body),
          textContent: connMatch?.[2] || '',
          classList: {
            remove(...cs) { cs.forEach(c => connCls.delete(c)); },
            add(...cs) { cs.forEach(c => connCls.add(c)); },
            toggle(c, on) { if (on) connCls.add(c); else connCls.delete(c); },
            contains: c => connCls.has(c),
          },
        };
        const makeInput = (name, value = '', checked = false) => ({
          name,
          type: name === 'proxyEnabled' || name === 'proxyClearPassword' ? 'checkbox' : 'text',
          value,
          checked,
          disabled: false,
          required: false,
          focus() { focusedEl = { kind: name, id }; },
          closest: () => null,
        });
        const controls = [
          makeInput('name', id),
          makeInput('password', ''),
          makeInput('imapHost', 'imap.gmail.com'),
          makeInput('imapPort', '993'),
          makeInput('smtpHost', 'smtp.gmail.com'),
          makeInput('smtpPort', '465'),
          makeInput('proxyEnabled', 'on', /name="proxyEnabled"[^>]*checked/.test(body)),
          makeInput('proxyKind', 'socks5'),
          makeInput('proxyHost', ''),
          makeInput('proxyPort', ''),
          makeInput('proxyUsername', ''),
          makeInput('proxyPassword', ''),
          makeInput('proxyClearPassword', ''),
        ];
        controls.namedItem = n => controls.find(c => c.name === n) || null;
        for (const c of controls) controls[c.name] = c;
        const detailsEl = { open: false };
        const repairPassBtn = { textContent: '显示', disabled: false };
        const testBtn = { dataset: { action: 'repair-test' }, disabled: false, focus() { focusedEl = { kind: 'repair-test', id }; } };
        const repairForm = {
          isConnected: true,
          dataset: { accountRepair: id },
          elements: controls,
          closest: sel => sel === 'details' ? detailsEl : null,
          scrollIntoView() { scrolledId = `form:${id}`; },
          querySelector(sel) {
            if (sel === '.connection-status') return connStatus;
            if (sel === '.proxy-repair-banner') return banner;
            if (sel === '[data-action="apply-repair-proxy"]') return banner.hidden ? null : applyRepairBtn;
            if (sel === '[data-action="repair-test"]') return testBtn;
            if (sel === '[data-action="repair-password"]') return repairPassBtn;
            if (sel === '.proxy-fields') return { hidden: !controls.proxyEnabled.checked };
            return controls.namedItem(sel.match(/name="([^"]+)"/)?.[1]) || null;
          },
          querySelectorAll: () => [...controls, repairPassBtn, testBtn],
        };
        const section = {
          dataset: { settingsAccount: id },
          repairForm,
          detailsEl,
          statusSpan,
          connStatus,
          banner,
          applyRepairBtn,
          querySelector(sel) {
            if (sel === '.settings-account-toggle') return toggleBtn;
            if (sel === '.settings-account-details') return detailsPane;
            if (sel === '.acct-row .meta .s') return statusSpan;
            if (sel === '.account-proxy-summary') return proxySummary;
            if (sel === '.account-bulk-summary') return bulkSummary;
            if (sel === '.account-repair-form') return repairForm;
            return null;
          },
        };
        this.sections.push(section);
        this.forms.push(repairForm);
      }
    },
    get innerHTML() { return this._html; },
    querySelector(sel) {
      if (sel === '#settings-sec-accounts') return { scrollIntoView() { scrolledId = 'settings-sec-accounts'; } };
      const m = sel.match(/^\[data-settings-account="([^"]+)"\]$/);
      if (m) return this.sections.find(s => s.dataset.settingsAccount === m[1]) || null;
      if (sel === '.settings-account') return this.sections[0] || null;
      return null;
    },
    querySelectorAll(sel) {
      if (sel === '.settings-account') return this.sections;
      return [];
    },
  };

  class FormDataMock {
    constructor(f) {
      this.values = f.elements.filter(c => c.name && !c.disabled && (c.type !== 'checkbox' || c.checked))
        .map(c => [c.name, c.type === 'checkbox' ? 'on' : c.value]);
    }
    entries() { return this.values[Symbol.iterator](); }
    [Symbol.iterator]() { return this.entries(); }
  }

  const doc = {
    activeElement: null,
    addEventListener(name, fn) {
      if (!listeners.has(name)) listeners.set(name, []);
      listeners.get(name).push(fn);
    },
    querySelector(sel) {
      if (sel === '#overlay') return overlay;
      if (sel === '#overlay .settings-account') return overlay.sections[0] || null;
      return null;
    },
    querySelectorAll(sel) {
      if (sel === '.account-repair-form') return overlay.forms;
      return [];
    },
  };

  const ctx = vm.createContext({
    window: {
      MailBeaconAccountRepair: require('../ui/account-repair.js'),
      MailBeaconPrefs: require('../ui/prefs.js'),
      MailBeaconBodyCache: require('../ui/body-cache.js'),
      MailBeaconDropdown: { refresh() {} },
      __TAURI__: {
        core: {
          invoke: async (cmd, args) => {
            calls.push({ cmd, args: args === undefined ? undefined : JSON.parse(JSON.stringify(args)) });
            if (cmd === 'update_account_connection') {
              const orig = api.S.accounts.find(a => a.id === args.accountId);
              return {
                ...orig,
                connectionRevision: (orig.connectionRevision || 1) + 1,
                proxy: {
                  enabled: args.input.proxy.enabled,
                  kind: args.input.proxy.kind,
                  host: args.input.proxy.host,
                  port: args.input.proxy.port,
                  username: args.input.proxy.username,
                  hasPassword: false,
                },
              };
            }
            return null;
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: doc,
    FormData: FormDataMock,
    console,
    setTimeout,
    clearTimeout,
  });
  vm.runInContext(appSource + `
    render=renderList=renderReader=renderSidebar=updateBadge=paintPreviews=toast=loadBodyCacheStatus=loadNotifyFolders=loadFolders=function(){};
    globalThis.api = { S, openRepairFromTrigger, openAccountRepair, onMailEvent, formatSettingsAccountStatus };
  `, ctx);
  const api = ctx.api;
  const emit = async (name, ev) => { for (const fn of listeners.get(name) || []) await fn(ev); };

  api.S.accounts = [
    { id: 'q1', kind: 'qq', email: 'q1@qq.com', name: 'QQ1', receiveProtocol: 'imap', imapHost: 'imap.qq.com', imapPort: 993, smtpHost: 'smtp.qq.com', smtpPort: 465, proxy: { enabled: false } },
    { id: 'g1', kind: 'gmail', email: 'g1@gmail.com', name: 'G1', receiveProtocol: 'imap', imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465, proxy: { enabled: true, kind: 'socks5', host: '127.0.0.1', port: 7897 } },
    { id: 'g2', kind: 'gmail', email: 'g2@gmail.com', name: 'G2', receiveProtocol: 'imap', imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465, proxy: { enabled: true, kind: 'socks5', host: '127.0.0.1', port: 7897 } },
    { id: 'g3', kind: 'gmail', email: 'g3@gmail.com', name: 'G3', receiveProtocol: 'imap', imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465, proxy: { enabled: true, kind: 'socks5', host: '127.0.0.1', port: 7897 } },
    { id: 'g4', kind: 'gmail', email: 'li42584450@gmail.com', name: 'G4', receiveProtocol: 'imap', imapHost: 'imap.gmail.com', imapPort: 993, smtpHost: 'smtp.gmail.com', smtpPort: 465, proxy: { enabled: false } },
  ];

  // 1) Mixed error + offline: q1 (index 0) is offline, g4 (index 4) is error -> prioritizes error g4 and focuses password!
  api.S.live = {
    q1: { state: 'offline', detail: '临时超时' },
    g1: { state: 'online', detail: '实时推送' },
    g2: { state: 'online', detail: '实时推送' },
    g3: { state: 'online', detail: '实时推送' },
    g4: { state: 'error', detail: '授权码错误' },
  };
  api.openRepairFromTrigger({ dataset: {} });
  assert.equal(api.S.settingsExpanded.get('g4'), true);
  assert.equal(api.S.settingsExpanded.get('q1'), false, 'must not expand offline q1 when error g4 takes priority');
  assert.deepEqual(focusedEl, { kind: 'password', id: 'g4' });

  // 2) Multiple offline accounts (0 errors): collapses all accounts instead of expanding 4 huge subforms
  overlay._html = ''; overlay.sections = [];
  api.S.live = {
    q1: { state: 'online', detail: '实时推送' },
    g1: { state: 'offline', detail: '无法连接本地代理 127.0.0.1:7897' },
    g2: { state: 'offline', detail: '无法连接本地代理 127.0.0.1:7897' },
    g3: { state: 'offline', detail: '无法连接本地代理 127.0.0.1:7897' },
    g4: { state: 'offline', detail: '直连超时' },
  };
  api.openRepairFromTrigger({ dataset: {} });
  assert.equal([...api.S.settingsExpanded.values()].every(v => v === false), true, 'multi-offline overview keeps subforms collapsed');
  assert.equal(scrolledId, 'settings-sec-accounts');
  assert.deepEqual(focusedEl, { kind: 'toggle', id: 'g1' });

  // 3) Single unproxied offline 4th Gmail (g4): opens g4 repair, shows 3-Gmail proxy comparison banner, focuses 1-click apply (NOT password), and 1-click saves & reconnects!
  overlay._html = ''; overlay.sections = [];
  api.S.live = {
    q1: { state: 'online', detail: '' },
    g1: { state: 'online', detail: '实时推送' },
    g2: { state: 'online', detail: '实时推送' },
    g3: { state: 'online', detail: '实时推送' },
    g4: { state: 'offline', detail: '直连 imap.gmail.com:993 超时（未启用代理）' },
  };
  // Verify no trailing " · " when online detail is empty
  assert.equal(api.formatSettingsAccountStatus(api.S.accounts[0]).text, 'QQ1 · 已连接');

  api.openRepairFromTrigger({ dataset: {} });
  const g4Sec = overlay.sections.find(s => s.dataset.settingsAccount === 'g4');
  assert.equal(g4Sec.detailsEl.open, true);
  assert.equal(g4Sec.connStatus.hidden, false);
  assert.match(g4Sec.connStatus.textContent, /直连 imap\.gmail\.com:993 超时/);
  assert.equal(g4Sec.banner.hidden, false);
  assert.match(g4Sec.banner.innerHTML, /其余 3 个 Gmail 账户通过代理 SOCKS5 127\.0\.0\.1:7897 连接正常/);
  assert.deepEqual(focusedEl, { kind: 'apply-repair-proxy', id: 'g4' }, 'must focus 1-click proxy repair button, never password');

  // Click [启用该代理并重连]
  await emit('click', { target: g4Sec.applyRepairBtn, preventDefault() {} });
  const saveCall = calls.find(c => c.cmd === 'update_account_connection');
  assert.ok(saveCall, '1-click repair must invoke update_account_connection');
  assert.deepEqual(saveCall.args.input.proxy, {
    enabled: true,
    kind: 'socks5',
    host: '127.0.0.1',
    port: 7897,
    username: '',
    password: '',
    clearPassword: false,
  });

  // 4) Live status event updates .acct-row .meta .s while Settings remains open
  api.onMailEvent({ type: 'status', accountId: 'g4', state: 'online', detail: '实时推送', connectionRevision: 2, receiveEpoch: 1 });
  assert.equal(g4Sec.statusSpan.textContent, 'G4 · 已连接 · 实时推送');
  assert.equal(g4Sec.statusSpan.classList.contains('warn'), false);
  assert.equal(g4Sec.statusSpan.classList.contains('err'), false);
});

test('single-account list status banner, offline-bar repair action + wake on retry, focus wake debounce, image accountId, and POP3 folder filter', async () => {
  const calls = [];
  const timers = new Map();
  let timerSeq = 0;
  let now = 10000;
  const realDateNow = Date.now;
  const rowsNode = { scrollTop: 0, clientHeight: 600, addEventListener() {}, focus() {} };
  const listEl = {
    innerHTML: '',
    childElementCount: 1,
    querySelector: sel => sel === '.rows' ? rowsNode : null,
    querySelectorAll: () => [],
  };
  const readerEl = {
    innerHTML: '',
    dataset: {},
    querySelector: () => null,
    querySelectorAll: () => [],
  };
  const overlayEl = { innerHTML: '' };
  const listeners = new Map();

  const ctx = vm.createContext({
    window: {
      MailBeaconSelection: require('../ui/mail-selection.js'),
      MailBeaconSearch: require('../ui/mail-search.js'),
      MailBeaconViews: require('../ui/views.js'),
      MailBeaconThreads: require('../ui/threads.js'),
      MailBeaconReaderNav: require('../ui/reader-nav.js'),
      MailBeaconNativeMenu: require('../ui/native-menu.js'),
      MailBeaconExtras: require('../ui/compose-extras.js'),
      __TAURI__: {
        core: {
          invoke: async (cmd, args) => {
            calls.push({ cmd, args: args === undefined ? undefined : JSON.parse(JSON.stringify(args)) });
            if (cmd === 'get_message_ref') {
              return {
                source: args.source,
                message: { subject: 'Hello', from: { name: 'A', addr: 'a@test' }, to: [], cc: [], text: 'cached', attachments: [], uidValidity: 7 },
                localOnly: !!args.localOnly,
                readMarked: !args.localOnly,
              };
            }
            return null;
          },
        },
        event: { listen: async () => {} },
      },
    },
    document: {
      hidden: false,
      documentElement: { dataset: {} },
      createElement: () => ({ innerHTML: '', querySelector: () => null }),
      activeElement: null,
      addEventListener(name, fn) {
        if (!listeners.has(name)) listeners.set(name, []);
        listeners.get(name).push(fn);
      },
      querySelector(sel) {
        if (sel === '#sidebar') return { innerHTML: '' };
        if (sel === '#list') return listEl;
        if (sel === '#reader') return readerEl;
        if (sel === '#overlay') return overlayEl;
        if (sel === '#folder-form' || sel === '#folder-name') return { focus() {} };
        return null;
      },
      querySelectorAll: () => [],
    },
    Date: Object.assign(function (...a) { return new Date(...a); }, { now: () => now }),
    console,
    setTimeout: (fn, ms) => { const id = ++timerSeq; timers.set(id, { fn, ms }); return id; },
    clearTimeout: id => timers.delete(id),
  });
  vm.runInContext(appSource + `
    syncNativeMenu=updateBadge=loadPreviews=toast=hideReaderHint=renderReaderHint=updateReaderFloatNav=syncDockedComposeLayout=function(){};
    globalThis.api = {
      S, renderList, renderReader, openCreateFolder, openImageViewer, scheduleOfflineAccountsWake, onBackendWindowVisibility,
    };
  `, ctx);
  const { api } = ctx;

  api.S.accounts = [
    { id: 'pop1', kind: 'qq', email: 'pop@qq.com', name: 'POP', receiveProtocol: 'pop3', receiveEpoch: 1 },
    { id: 'imapOff', kind: 'gmail', email: 'off@gmail.com', name: 'Off', receiveProtocol: 'imap', receiveEpoch: 1 },
    { id: 'imapOn', kind: 'exmail', email: 'on@company.com', name: 'On', receiveProtocol: 'imap', receiveEpoch: 1 },
  ];
  api.S.live = {
    pop1: { state: 'online', detail: 'POP3' },
    imapOff: { state: 'offline', detail: '直连 imap.gmail.com:993 超时' },
    imapOn: { state: 'online', detail: '实时推送' },
  };
  const msg = { accountId: 'imapOff', receiveEpoch: 1, folder: 'INBOX', uidValidity: 7, uid: 1, subject: 'Hi', fromAddr: 's@test', date: now, seen: false };
  api.S.lists.set('imapOff|INBOX', [msg]);

  // 1) Unified "all" view does NOT pollute #list with single-account status banner
  api.S.acct = 'all';
  api.renderList();
  assert.doesNotMatch(listEl.innerHTML, /account-list-status/);

  // 2) Single-account view on offline account shows .account-list-status with repair button, and removes it once online
  api.S.acct = 'imapOff';
  api.renderList();
  assert.match(listEl.innerHTML, /account-list-status/);
  assert.match(listEl.innerHTML, /直连 imap\.gmail\.com:993 超时/);
  assert.match(listEl.innerHTML, /data-action="repair-account" data-account-id="imapOff"/);

  api.S.live.imapOff.state = 'online';
  api.renderList();
  assert.doesNotMatch(listEl.innerHTML, /account-list-status/);

  // 3) Reader .offline-bar includes [连接设置] when account is offline and retry wakes offline account first
  api.S.live.imapOff.state = 'offline';
  api.S.sel = msg;
  api.S.msg = { subject: 'Hi', from: { name: 'S', addr: 's@test' }, to: [], cc: [], text: 'body', attachments: [], uidValidity: 7, localOnly: true, syncing: false, syncError: '连接超时' };
  api.renderReader();
  assert.match(readerEl.innerHTML, /class="img-bar offline-bar"/);
  assert.match(readerEl.innerHTML, /data-action="repair-account" data-account-id="imapOff"/);
  assert.match(readerEl.innerHTML, /data-action="retry"/);

  const retryBtn = { dataset: { action: 'retry' }, classList: { contains: () => false }, disabled: false, closest: s => s === '[data-action]' ? retryBtn : null };
  for (const fn of listeners.get('click') || []) await fn({ target: retryBtn, preventDefault() {} });
  assert.deepEqual(calls[0], { cmd: 'wake_offline_accounts', args: { accountId: 'imapOff' } });

  // 4) Window focus / visibility wake: 3s debounce + 5s cooldown, cancelled if suspended, no-op if all online
  calls.length = 0;
  timers.clear();
  api.scheduleOfflineAccountsWake();
  api.scheduleOfflineAccountsWake(); // debounced to single timer
  assert.equal(timers.size, 1);
  assert.equal([...timers.values()][0].ms, 3000);
  const firstTimer = [...timers.values()][0].fn;
  timers.clear();
  firstTimer();
  assert.deepEqual(calls, [{ cmd: 'wake_offline_accounts', args: {} }]);

  // Within 5s cooldown (e.g. 1s later), wait extends to 4000ms
  now += 1000;
  api.scheduleOfflineAccountsWake();
  assert.equal([...timers.values()][0].ms, 4000);

  // Suspending window cancels pending wake timer
  api.onBackendWindowVisibility({ visible: false });
  assert.equal([...timers.values()].every(t => t.ms === 90000), true, 'offline wake timer cancelled on suspend');
  api.onBackendWindowVisibility({ visible: true });

  // When all accounts are online, zero wake timers are scheduled
  timers.clear();
  api.S.live.imapOff.state = 'online';
  api.scheduleOfflineAccountsWake();
  assert.equal(timers.size, 0);

  // 5) openImageViewer passes selected message accountId fallback to open_inline_image
  calls.length = 0;
  api.S.sel = { accountId: 'imapOn', folder: 'INBOX', uid: 9 };
  api.openImageViewer({ currentSrc: 'https://img.example.test/p.png', src: 'https://img.example.test/p.png' }, null, null, null);
  assert.deepEqual(calls[0], { cmd: 'open_inline_image', args: { src: 'https://img.example.test/p.png', accountId: 'imapOn' } });

  // 6) openCreateFolder filters out POP3 accounts and selects online IMAP account even when POP3/offline come first
  api.S.acct = 'all';
  api.S.live.imapOff.state = 'offline';
  api.openCreateFolder();
  assert.doesNotMatch(overlayEl.innerHTML, /pop@qq\.com/);
  assert.match(overlayEl.innerHTML, /<option value="imapOn" selected>on@company\.com<\/option>/);
  Date.now = realDateNow;
});

test('password-protected donor proxy shows suggestion chip without auto-submitting empty password, and accountMenu renders status icon only for abnormal accounts', async () => {
  const appendedMenus = [];
  const overlay = {
    innerHTML: '',
    appendChild(node) { appendedMenus.push(node); },
  };
  const listeners = new Map();
  let focusedName = null;
  const doc = {
    activeElement: null,
    createElement() {
      return {
        className: '',
        id: '',
        innerHTML: '',
        style: {},
        offsetWidth: 220,
        offsetHeight: 160,
        setAttribute() {},
        querySelector: () => null,
        querySelectorAll: () => [],
      };
    },
    addEventListener(name, fn) {
      if (!listeners.has(name)) listeners.set(name, []);
      listeners.get(name).push(fn);
    },
    querySelector: sel => sel === '#overlay' ? overlay : null,
    querySelectorAll: () => [],
  };

  const ctx = vm.createContext({
    window: {
      innerWidth: 1200,
      innerHeight: 800,
      addEventListener() {},
      removeEventListener() {},
      MailBeaconAccountRepair: require('../ui/account-repair.js'),
      MailBeaconDropdown: { refresh() {} },
      __TAURI__: { core: { invoke: async () => null }, event: { listen: async () => {} } },
    },
    innerWidth: 1200,
    innerHeight: 800,
    document: doc,
    console,
    setTimeout,
    clearTimeout,
  });
  vm.runInContext(appSource + `
    globalThis.api = { S, accountForm, accountMenu, setKind: k => { formKind = k; } };
  `, ctx);
  const { api } = ctx;

  api.S.accounts = [
    {
      id: 'gAuth', kind: 'gmail', email: 'auth@gmail.com', name: 'Auth Gmail',
      proxy: { enabled: true, kind: 'socks5', host: '10.0.0.2', port: 1080, username: 'corp-user', hasPassword: true },
    },
    {
      id: 'gOff', kind: 'gmail', email: 'off@gmail.com', name: 'Offline Gmail',
      proxy: { enabled: false },
    },
  ];
  api.S.live = {
    gAuth: { state: 'online', detail: '实时推送' },
    gOff: { state: 'offline', detail: '直连超时' },
  };

  // 1) Password-protected donor proxy must NOT auto-check proxyEnabled; renders suggestion chip instead
  api.setKind('gmail');
  const html = api.accountForm();
  assert.doesNotMatch(html, /name="proxyEnabled" type="checkbox" checked/);
  assert.match(html, /class="proxy-suggest-row" data-proxy-suggest=/);
  assert.match(html, /可用现有代理 SOCKS5 10\.0\.0\.2:1080/);

  // Clicking [填入代理] fills host/port/username and focuses proxyPassword
  const controls = {
    proxyEnabled: { checked: false },
    proxyKind: { value: 'socks5' },
    proxyHost: { value: '', required: false },
    proxyPort: { value: '', required: false },
    proxyUsername: { value: '' },
    proxyPassword: { value: '', focus() { focusedName = 'proxyPassword'; } },
  };
  const autoHint = { hidden: true, textContent: '' };
  const suggestRow = {
    hidden: false,
    dataset: { proxySuggest: JSON.stringify({ kind: 'socks5', host: '10.0.0.2', port: 1080, username: 'corp-user', hasPassword: true, source: 'account' }) },
  };
  const form = {
    dataset: {},
    elements: { namedItem: n => controls[n] || null },
    querySelector: sel => sel === '.proxy-fields' ? { hidden: true } : sel === '.proxy-suggest-row' ? suggestRow : sel === '.proxy-auto-hint' ? autoHint : null,
  };
  const applyBtn = {
    dataset: { action: 'apply-suggested-proxy' },
    disabled: false,
    classList: { contains: () => false },
    closest: sel => sel === '[data-action]' ? applyBtn : sel === '.proxy-suggest-row' ? suggestRow : sel === 'form' ? form : null,
  };
  for (const fn of listeners.get('click') || []) await fn({ target: applyBtn, preventDefault() {} });
  assert.equal(controls.proxyEnabled.checked, true);
  assert.equal(controls.proxyHost.value, '10.0.0.2');
  assert.equal(controls.proxyPort.value, '1080');
  assert.equal(controls.proxyUsername.value, 'corp-user');
  assert.equal(focusedName, 'proxyPassword');
  assert.equal(autoHint.hidden, false);
  assert.match(autoHint.textContent, /请补充代理密码/);

  // 2) Top account switcher dropdown (accountMenu -> showMenu) marks ONLY gOff with 14px offline status icon
  api.accountMenu({ getBoundingClientRect: () => ({ left: 10, top: 10, bottom: 40 }) });
  assert.equal(appendedMenus.length, 1);
  const menuHtml = appendedMenus[0].innerHTML;
  assert.equal((menuHtml.match(/acct-status-icon/g) || []).length, 1);
  assert.match(menuHtml, /acct-status-icon is-offline" role="img" aria-label="未连接"/);
});
