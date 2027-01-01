// Real Chrome checks for sidebar account identity, keyboard interaction and fixed bottom controls.
// Uses ui/mock.js only. Run: node scripts/sidebar-e2e.mjs [ui-directory]
// Optional: CHROME_BIN, SIDEBAR_CDP_PORT. No npm dependencies are required.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const ui = resolve(process.argv[2] || join(here, "../ui"));
const port = Number(process.env.SIDEBAR_CDP_PORT || 9337);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const results = [];
let chrome, profile, socket, exited = false, spawnError, exitPromise;
let sequence = 0;
const pending = new Map();

function chromePath() {
  const candidates = [
    process.env.CHROME_BIN,
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    ...String(process.env.PATH || "").split(delimiter).flatMap((dir) =>
      ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"].map((name) => join(dir, name))),
  ];
  const found = candidates.find((path) => path && existsSync(path));
  if (!found) throw new Error("Chrome was not found; set CHROME_BIN to its executable path.");
  return found;
}

async function freePort() {
  const server = createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", resolve);
  });
  await new Promise((resolve) => server.close(resolve));
}

function send(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = ++sequence;
    const timer = setTimeout(() => { pending.delete(id); reject(new Error(`CDP timed out: ${method}`)); }, 15000);
    pending.set(id, { resolve, reject, timer });
    socket.send(JSON.stringify({ id, method, params }));
  });
}

async function run(source) {
  const response = await send("Runtime.evaluate", {
    expression: `(async () => { ${source} })()`, awaitPromise: true, returnByValue: true,
  });
  if (response.exceptionDetails) throw new Error(JSON.stringify(response.exceptionDetails));
  return response.result?.value;
}

async function waitFor(expression, label, timeout = 5000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await run(`return !!(${expression});`)) return;
    await sleep(25);
  }
  throw new Error(`Timed out waiting for ${label}`);
}

function check(name, ok, detail = "") {
  results.push({ name, ok: !!ok });
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? ` — ${typeof detail === "string" ? detail : JSON.stringify(detail)}` : ""}`);
}

async function cleanup() {
  for (const item of pending.values()) { clearTimeout(item.timer); item.reject(new Error("Browser closed")); }
  pending.clear();
  socket?.close();
  if (chrome && !exited) {
    chrome.kill("SIGTERM");
    await Promise.race([exitPromise, sleep(3000)]);
    if (!exited) { chrome.kill("SIGKILL"); await Promise.race([exitPromise, sleep(2000)]); }
  }
  if (profile) {
    for (let attempt = 0; attempt < 10; attempt++) {
      try {
        rmSync(profile, { recursive: true, force: true });
        break;
      } catch (error) {
        if (attempt === 9 || !["ENOTEMPTY", "EBUSY", "EPERM"].includes(error?.code)) break;
        await sleep(150);
      }
    }
  }
}

try {
  await freePort(); // Never connect to or terminate somebody else's browser.
  profile = mkdtempSync(join(tmpdir(), "mailbeacon-sidebar-"));
  chrome = spawn(chromePath(), [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
    `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, "--window-size=1280,900", "about:blank",
  ], { stdio: "ignore" });
  exitPromise = new Promise((resolve) => {
    chrome.once("exit", () => { exited = true; resolve(); });
    chrome.once("error", (error) => { spawnError = error; exited = true; resolve(); });
  });
  let target;
  for (let i = 0; i < 80 && !target; i++) {
    if (spawnError) throw spawnError;
    if (exited) throw new Error("Chrome exited before its debugging endpoint was ready.");
    try {
      const response = await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: "PUT", signal: AbortSignal.timeout(500) });
      if (response.ok) target = await response.json();
    } catch {}
    if (!target) await sleep(100);
  }
  if (!target?.webSocketDebuggerUrl) throw new Error("Chrome debugging endpoint did not start.");
  socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data), item = pending.get(message.id);
    if (!item) return;
    clearTimeout(item.timer); pending.delete(message.id);
    if (message.error) item.reject(new Error(JSON.stringify(message.error)));
    else item.resolve(message.result);
  };
  await send("Page.enable");
  await send("Network.enable");
  await send("Network.setBlockedURLs", { urls: ["http://*", "https://*"] });
  await send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "no-preference" }] });
  await send("Page.navigate", { url: pathToFileURL(join(ui, "index.html")).href });
  await waitFor("typeof S !== 'undefined' && S.accounts.length === 2 && S.folders.a1 && S.folders.a2 && S.loading.size === 0", "mock accounts and initial lists");
  await run(`
    window.__sidebarOriginalAccounts = structuredClone(S.accounts);
    S.acct = 'all'; S.folder = 'INBOX'; S.sel = null; S.msg = null;
    S.live = { a1: { state: 'online', detail: 'IMAP IDLE connected' }, a2: { state: 'online', detail: 'Ready' } };
    render();
  `);

  // Native popup behavior is checked by the installed Windows UI smoke. Here
  // exercise the shared CSS with the Windows-only bridge button exposed.
  const originalPlatform = await run(`return document.documentElement.dataset.platform;`);
  const macLayout = await run(`
    document.documentElement.dataset.platform = 'macos';
    const button = document.querySelector('#app-menu');
    return { menuHidden: button.hidden && button.getClientRects().length === 0,
      sidebarLeft: document.querySelector('.side-top button').getBoundingClientRect().left,
      inset: getComputedStyle(document.documentElement).getPropertyValue('--window-controls-inset').trim() };
  `);
  check('macOS keeps its traffic-light inset and has no in-window application menu', macLayout.menuHidden && macLayout.inset === '68px' && macLayout.sidebarLeft === 78, macLayout);
  const windowsLayout = await run(`
    document.documentElement.dataset.platform = 'windows';
    const button = document.querySelector('#app-menu'); button.hidden = false;
    const menu = button.getBoundingClientRect(), sidebar = document.querySelector('.side-top button').getBoundingClientRect();
    toggleSidebar();
    const expand = document.querySelector('#rail-expand').getBoundingClientRect();
    const title = document.querySelector('.list-head h1').getBoundingClientRect();
    return { expanded: menu.right < sidebar.left, collapsed: menu.right < expand.left && expand.right < title.left };
  `);
  check('Windows menu leaves room for expanded and collapsed sidebar controls', windowsLayout.expanded && windowsLayout.collapsed, windowsLayout);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 4, y: 400 });
  const peek = await run(`return document.querySelector('#app').classList.contains('rail-peek');`);
  check('hovering at the desktop left edge reveals the collapsed sidebar', peek);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 600, y: 400 });
  for (const surface of ['settings', 'compose']) {
    await run(surface === 'settings' ? 'await openSettings();' : 'await openCompose();');
    const hit = await run(`
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const menu = document.querySelector('#app-menu'), rect = menu.getBoundingClientRect();
      return document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2)?.closest('#app-menu') === menu;
    `);
    check(`Windows application menu remains clickable above ${surface}`, hit);
    await run('closeOverlay();');
  }
  await run(`
    if (S.ui.collapsed) toggleSidebar();
    document.querySelector('#app-menu').hidden = true;
    document.documentElement.dataset.platform = ${JSON.stringify(originalPlatform)};
  `);

  for (const theme of ['light', 'dark']) {
    await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: theme }] });
    const contrast = await run(`
      const foot = document.querySelector('.side-foot');
      const css = getComputedStyle(foot), bg = getComputedStyle(document.querySelector('#sidebar')).backgroundColor;
      const channels = color => color.match(/[\\d.]+/g).slice(0, 3).map(Number);
      const luminance = color => channels(color).map(c => { c /= 255; return c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4; }).reduce((total, c, i) => total + c * [.2126, .7152, .0722][i], 0);
      const a = luminance(css.color), b = luminance(bg);
      return { foreground: css.color, background: bg, fontSize: css.fontSize, ratio: (Math.max(a, b) + .05) / (Math.min(a, b) + .05) };
    `);
    check(`${theme} small status text has at least 4.5:1 contrast`, contrast.ratio >= 4.5, contrast);
  }

  const identities = await run(`return [...document.querySelectorAll('#sidebar .account-badge')].map(el => el.dataset.provider);`);
  check("sidebar identifies aggregate, Gmail and enterprise accounts", JSON.stringify(identities) === JSON.stringify(['all', 'gmail', 'exmail']), identities);

  await click('[data-action="account-menu"]');
  const picker = await run(`return [...document.querySelectorAll('.menu [role="menuitemradio"]')].map(el => ({ label: el.textContent.trim(), selected: el.getAttribute('aria-checked'), styled: el.classList.contains('is-selected'), provider: el.querySelector('.account-badge')?.dataset.provider }));`);
  check("account picker exposes radio selection and identity for every choice", picker.length === 3 && picker[0].selected === 'true' && picker[0].styled && picker.slice(1).every(item => item.selected === 'false') && picker.map(item => item.provider).join(',') === 'all,gmail,exmail', picker);
  await key('ArrowDown', 40);
  const focusAfterDown = await run(`return document.activeElement?.textContent.trim();`);
  await key('Enter', 13);
  await waitFor("S.acct === 'a1' && !document.querySelector('.menu')", "keyboard account switch");
  check("ArrowDown then Enter activates the focused account", focusAfterDown === 'jarvis@gmail.com' && await run("return S.acct === 'a1' && S.folder === 'INBOX';"), focusAfterDown);

  await click('[data-action="account-menu"]');
  const selected = await run(`return [...document.querySelectorAll('.menu [aria-checked="true"]')].map(el => el.textContent.trim());`);
  check("reopening the picker reflects the newly selected account", selected.length === 1 && selected[0] === 'jarvis@gmail.com', selected);
  await key('End', 35);
  const endFocus = await run(`return document.activeElement.textContent.trim();`);
  await key('Home', 36);
  const homeFocus = await run(`return document.activeElement.textContent.trim();`);
  await key('ArrowUp', 38);
  const wrapFocus = await run(`return document.activeElement.textContent.trim();`);
  check("Home, End and ArrowUp navigate across account menu actions", endFocus === '添加邮箱…' && homeFocus === '所有账户' && wrapFocus === endFocus, { endFocus, homeFocus, wrapFocus });
  // Background mail refresh replaces the account trigger while this menu stays open.
  await run(`await loadList('a1', 'INBOX', { force: true });`);
  await key('Escape', 27);
  check("Escape dismisses account menu and returns focus to its trigger", await run(`return !document.querySelector('.menu') && document.activeElement?.matches('[data-action="account-menu"]');`));

  await click('[data-action="account-menu"]');
  await click('.menu [data-mi="2"]');
  await waitFor("S.acct === 'a2' && !document.querySelector('.menu')", "pointer account switch");
  check("pointer selection opens the enterprise inbox", await run("return S.acct === 'a2' && S.folder === 'INBOX';"));

  const colors = await run(`
    S.acct = 'all'; render();
    return S.accounts.map(a => {
      const nav = document.querySelector('[data-switch="' + a.id + '"] .account-color');
      const row = [...document.querySelectorAll('[data-open]')].find(el => el.dataset.open.startsWith(a.id + '|'))?.querySelector('.acct-dot');
      return { email: a.email, badge: nav ? getComputedStyle(nav).backgroundColor : null, source: row ? getComputedStyle(row).backgroundColor : null };
    });
  `);
  check("account badge colors match the corresponding aggregate mail source", colors.length === 2 && colors.every(item => item.badge && item.badge === item.source), colors);

  for (const [state, expectedText, expectedClass] of [
    ['online', '已同步 · 实时推送', ''], ['connecting', '正在同步…', 'connecting'],
    ['error', '1 个邮箱登录失败', 'error'], ['offline', '1 个邮箱未连接', 'partial'],
  ]) {
    const status = await run(`
      S.live.a1 = { state: ${JSON.stringify(state)}, detail: 'Server detail with <angle> and "quotes" END' };
      S.live.a2 = { state: 'online', detail: 'Ready' };
      renderSidebar();
      const foot = document.querySelector('.side-foot');
      const a1Icon = document.querySelector('[data-switch="a1"] .acct-status-icon');
      const a2Icon = document.querySelector('[data-switch="a2"] .acct-status-icon');
      return { text: foot.textContent.trim(), title: foot.title, dot: foot.querySelector('.dot').className, a1HasIcon: !!a1Icon, a2HasIcon: !!a2Icon };
    `);
    check(`${state} status keeps its text, indicator and complete details`, status.text === expectedText && status.title.includes(expectedText) && status.title.includes('jarvis@gmail.com：Server detail with <angle> and "quotes" END') && status.title.includes('li@company.com：Ready') && status.dot.trim() === `dot ${expectedClass}`.trim() && status.a1HasIcon === ['error', 'offline'].includes(state) && !status.a2HasIcon, status);
  }
  const allOffline = await run(`
    S.live.a1 = { state: 'offline', detail: 'a1 disconnected' };
    S.live.a2 = { state: 'offline', detail: 'a2 disconnected' };
    renderSidebar();
    const foot = document.querySelector('.side-foot');
    return { text: foot.textContent.trim(), dot: foot.querySelector('.dot').className };
  `);
  check("all accounts offline shows global network disconnect indicator", allOffline.text === '网络断开，正在重连…' && allOffline.dot.trim() === 'dot offline', allOffline);
  await run(`S.live.a2 = { state: 'online', detail: 'Ready' };`);

  await run(`
    const bad = S.accounts[0];
    bad.email = 'very.long.account.address.'.repeat(8) + '"<&@example.test';
    bad.name = '<img src=x onerror="window.__sidebarInjected=true">';
    bad.kind = '"><svg onload="window.__sidebarInjected=true">';
    S.live.a1 = { state: 'error', detail: 'Authentication failed: '.repeat(30) + 'FINAL DETAIL' };
    S.acct = 'a1'; S.folder = 'INBOX';
    S.folders.a1 = Array.from({ length: 45 }, (_, i) => ({ path: 'Folder' + i, name: '长文件夹 ' + i, role: 'other' }));
    renderSidebar();
  `);
  const escaped = await run(`return { provider: document.querySelector('.account-card .account-badge')?.dataset.provider, email: document.querySelector('.account-card .mail').textContent, name: document.querySelector('.account-card .name').textContent, injected: !!window.__sidebarInjected || !!document.querySelector('#sidebar img'), title: document.querySelector('.side-foot').title };`);
  check("unknown provider and untrusted account text render safely without losing full titles", escaped.provider === 'custom' && !escaped.injected && escaped.name.startsWith('<img') && escaped.email.includes('"<&@example.test') && escaped.title.endsWith('li@company.com：Ready') && escaped.title.includes('FINAL DETAIL'), escaped.provider);

  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 520, deviceScaleFactor: 1, mobile: false });
  // Resizing can schedule a sidebar render; measure its current nodes after it settles.
  await run(`await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));`);
  const fixed = await run(`
    const scroll = document.querySelector('.side-scroll');
    const settings = document.querySelector('#sidebar [data-action="settings"]');
    const status = document.querySelector('.side-foot');
    const bottom = document.querySelector('.side-bottom');
    const before = settings.getBoundingClientRect();
    scroll.scrollTop = scroll.scrollHeight;
    // scrollTop and layout reads are synchronous; do not yield to unrelated mock renders.
    const after = settings.getBoundingClientRect();
    const sr = document.querySelector('#sidebar').getBoundingClientRect();
    const tr = status.getBoundingClientRect();
    const text = status.querySelector('.sync-text');
    return { outside: !scroll.contains(settings), shared: !!bottom && bottom.contains(settings) && bottom.contains(status), scroll: scroll.scrollTop, topBefore: before.top, topAfter: after.top, visible: after.top >= 0 && after.bottom <= innerHeight && after.left >= sr.left && after.right <= sr.right, noOverlap: (after.right <= tr.left || after.bottom <= tr.top) && tr.right <= sr.right, settingsWidth: after.width, settingsFits: settings.scrollWidth <= settings.clientWidth + 1 && after.width >= 32, syncText: text?.textContent?.trim() || '', fitsWithoutClipping: !!text && text.scrollWidth <= text.clientWidth + 1, noSidebarOverflow: document.querySelector('#sidebar').scrollWidth <= document.querySelector('#sidebar').clientWidth };
  `);
  check("settings and status share the fixed area outside overflowing folders", fixed.outside && fixed.shared && fixed.scroll > 0 && Math.abs(fixed.topBefore - fixed.topAfter) < 1 && fixed.visible, fixed);
  check("long failing account keeps compact status readable without squeezing settings or overflowing the narrow sidebar", fixed.settingsFits && fixed.noOverlap && fixed.syncText === '1 个邮箱登录失败' && fixed.fitsWithoutClipping && fixed.noSidebarOverflow, fixed);
  await click('#sidebar [data-action="settings"]');
  await waitFor("document.querySelector('.sheet .settings-body')", "settings opened from fixed bottom button");
  check("fixed settings button still opens settings after navigation scrolls", await run(`return !!document.querySelector('.sheet .settings-body');`));
  await run("closeOverlay();");

  // Three stable account identities exercise color allocation separately from
  // sender avatars, including the same identity rendered in four locations.
  await run(`
    S.accounts = [...structuredClone(window.__sidebarOriginalAccounts), { id: 'a3', kind: 'qq', name: 'Third account', email: 'third@example.test' }];
    S.live = { a1: { state: 'online', detail: 'IMAP IDLE connected' }, a2: { state: 'online', detail: 'Ready' }, a3: { state: 'online', detail: 'Fixture' } };
    S.folders.a3 = [{ path: 'INBOX', name: '收件箱', role: 'inbox' }];
    const first = S.lists.get('a1|INBOX')[0];
    S.lists.set('a3|INBOX', [{ ...first, accountId: 'a3', uid: 99991, subject: 'Third account fixture' }]);
    S.acct = 'all'; S.folder = 'INBOX'; render();
  `);
  const accountColors = await badgeColors();
  check('small account dots retain at least 7px of visible color inside their borders', accountColors.length === 3 && accountColors.every(item => item.fill >= 7), accountColors.map(({ id, fill }) => ({ id, fill })));
  const hues = accountColors.map(item => hue(item.color));
  const hueGaps = hues.flatMap((a, i) => hues.slice(i + 1).map(b => Math.min(Math.abs(a - b), 360 - Math.abs(a - b))));
  check('the first three accounts have distinct colors and clearly separated hues', new Set(accountColors.map(item => item.color)).size === 3 && hueGaps.every(gap => gap >= 60), { colors: accountColors.map(item => item.color), hues, minimumGap: Math.min(...hueGaps) });
  for (const theme of ['light', 'dark']) {
    await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: theme }] });
    const values = await badgeColors();
    const contrast = values.map(item => ({ id: item.id, ratio: contrastRatio(item.color, item.background) }));
    check(`${theme} account dots have at least 3:1 contrast against their badge`, contrast.length === 3 && contrast.every(item => item.ratio >= 3), contrast);
  }
  await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'light' }] });
  const surfaces = await run(`
    const color = el => el ? getComputedStyle(el).backgroundColor : null;
    return S.accounts.map(a => ({ id: a.id,
      sidebar: color(document.querySelector('[data-switch="' + a.id + '"] .account-color')),
      row: color([...document.querySelectorAll('[data-open]')].find(el => el.dataset.open.startsWith(a.id + '|'))?.querySelector('.acct-dot')),
    }));
  `);
  await click('[data-action="account-menu"]');
  const pickerColors = await run(`return S.accounts.map(a => ({ id: a.id, color: getComputedStyle([...document.querySelectorAll('.menu [role="menuitemradio"]')].find(el => el.querySelector('.account-choice-label')?.textContent.trim() === a.email).querySelector('.account-color')).backgroundColor }));`);
  await run(`closeOverlay(); openSettings();`);
  const settingsColors = await run(`return S.accounts.map(a => ({ id: a.id, color: getComputedStyle(document.querySelector('[data-settings-account="' + a.id + '"] .account-color')).backgroundColor }));`);
  check('all three account colors agree across sidebar, picker, settings and aggregate rows', surfaces.every(item => item.sidebar && item.sidebar === item.row && item.sidebar === pickerColors.find(a => a.id === item.id)?.color && item.sidebar === settingsColors.find(a => a.id === item.id)?.color), surfaces);
  await run(`
    closeOverlay(); S.accounts.reverse();
    S.accounts.find(a => a.id === 'a1').email = 'renamed.account@example.test';
    renderSidebar();
  `);
  const reordered = await badgeColors();
  check('account identity keeps its assigned color after reordering and an address update', reordered.every(item => item.color === surfaces.find(before => before.id === item.id)?.sidebar), reordered.map(({ id, color }) => ({ id, color })));
  const selectedSource = await run(`
    const message = S.lists.get('a1|INBOX')[0];
    S.sel = { accountId: message.accountId, folder: message.folder, uid: message.uid };
    renderList();
    const dot = document.querySelector('.row.sel .acct-dot');
    const css = dot && getComputedStyle(dot);
    return { color: css?.backgroundColor, ring: css?.boxShadow, width: css && parseFloat(css.width) };
  `);
  check('selected aggregate mail keeps its account color visible inside a white isolation ring', selectedSource.color === surfaces.find(item => item.id === 'a1')?.sidebar && selectedSource.width >= 8 && selectedSource.ring?.includes('rgb(255, 255, 255)') && /0px 0px 0px [1-9][0-9.]*px/.test(selectedSource.ring), selectedSource);
  const expandedColors = await run(`
    const previousAccounts = S.accounts;
    try {
      S.accounts = Array.from({ length: 16 }, (_, i) => ({ id: 'a' + (i + 1), kind: 'custom', name: 'Account ' + (i + 1), email: 'account' + (i + 1) + '@example.test' }));
      renderSidebar();
      return S.accounts.map(a => ({ id: a.id, color: getComputedStyle(document.querySelector('[data-switch="' + a.id + '"] .account-color')).backgroundColor }));
    } finally {
      S.accounts = previousAccounts;
      renderSidebar();
    }
  `);
  const expandedPairs = expandedColors.flatMap((a, i) => expandedColors.slice(i + 1).map(b => ({
    accounts: [a.id, b.id], colors: [a.color, b.color],
    distance: Math.hypot(...channels(a.color).map((value, channel) => value - channels(b.color)[channel])),
  })));
  const closestPair = expandedPairs.reduce((closest, pair) => pair.distance < closest.distance ? pair : closest);
  check('sixteen accounts never receive near-identical rendered source colors', expandedColors.length === 16 && expandedPairs.every(pair => pair.distance >= 45), { minimumRgbDistance: closestPair.distance, accounts: closestPair.accounts, colors: closestPair.colors });
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'light' }] });
  await run(`
    S.accounts = [...structuredClone(window.__sidebarOriginalAccounts), { id: 'a3', kind: 'qq', name: 'Third account', email: 'third@example.test' }];
    S.live = Object.fromEntries(S.accounts.map(a => [a.id, { state: 'online', detail: 'Mock account ready' }]));
    S.acct = 'all'; S.folder = 'INBOX'; S.sel = null; S.msg = null;
    render();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  `);
  const crop = await run(`
    const sidebar = document.querySelector('#sidebar').getBoundingClientRect();
    const accounts = [...document.querySelectorAll('#sidebar .account-nav')];
    const first = accounts[0].getBoundingClientRect(), last = accounts.at(-1).getBoundingClientRect();
    const y = Math.max(0, first.top - 35);
    return { x: sidebar.x, y, width: sidebar.width, height: last.bottom + 35 - y, scale: 1 };
  `);
  const screenshot = await send('Page.captureScreenshot', { format: 'png', clip: crop });
  writeFileSync('/tmp/mailbeacon-account-colors.png', Buffer.from(screenshot.data, 'base64'));

  // Use the complete mock backend, including real operation -> count refresh hooks.
  await run(`
    S.accounts=structuredClone(window.__sidebarOriginalAccounts);
    S.live=(await invoke('snapshot')).live;
    S.acct='a2'; S.folder='INBOX'; S.query=''; S.searching=false; S.filter='all'; S.sel=null; S.msg=null;
    await loadFolders('a2'); await loadList('a2','INBOX',{force:true}); await refreshProductivity();
    await refreshSidebarCounts(); render();
  `);
  const counts=await run(`
    const badge=key=>document.querySelector('[data-go="'+key+'"] .count')?.textContent;
    const expected={}; for(const f of S.folders.a2) if(f.path!=='INBOX')expected[f.path]=(await invoke('list_messages',{accountId:'a2',folder:f.path})).length;
    return {expected,actual:Object.fromEntries(Object.keys(expected).map(k=>[k,badge(k)])),starred:badge('__starred'),expectedStarred:(await invoke('list_messages',{accountId:'a2',folder:'INBOX',flaggedOnly:true})).length,
      snoozed:badge('__snoozed'),reminders:badge('__reminders'),attachments:badge('__attachments'),sends:document.querySelector('[data-action="send-records"] .count')?.textContent};
  `);
  check('all folder totals and zero productivity counts are shown before folders are opened',Object.entries(counts.expected).every(([k,v])=>counts.actual[k]===String(v))&&counts.starred===String(counts.expectedStarred)&&counts.snoozed==='0'&&counts.reminders==='0'&&counts.sends==='0'&&/^\d+$/.test(counts.attachments),counts);
  await click('.row');
  await waitFor('S.sel && S.msg && !S.msgLoading','selected mail ready');
  const beforeStar=await run(`return {count:Number(document.querySelector('[data-go="__starred"] .count').textContent),flagged:findMsg(S.sel).flagged,selected:JSON.stringify(S.sel)};`);
  await key('s',83);
  await waitFor('S.moving.size===0 && !S.msgLoading','star operation complete');
  await waitFor(`document.querySelector('[data-go="__starred"] .count').textContent===${JSON.stringify(String(beforeStar.count+(beforeStar.flagged?-1:1)))}`,'star count automatically updates');
  const afterStar=await run(`return {selected:JSON.stringify(S.sel),focused:document.activeElement?.dataset.open,outline:getComputedStyle(document.querySelector('#list .rows')).outlineStyle};`);
  check('S changes the sidebar star count and keeps the selected mail without a container outline',afterStar.selected===beforeStar.selected&&afterStar.outline==='none',afterStar);
  const countFocus=await run(`
    const button=document.querySelector('[data-go="__starred"]');button.focus();
    const scroll=document.querySelector('.side-scroll');scroll.scrollTop=70;const before=scroll.scrollTop;
    await refreshSidebarCounts();
    return {sameNode:document.activeElement===button,connected:button.isConnected,scrollSame:document.querySelector('.side-scroll').scrollTop===before};
  `);
  check('background count refresh preserves sidebar keyboard focus and scrolling',countFocus.sameNode&&countFocus.connected&&countFocus.scrollSame,countFocus);
  await run(`document.querySelector('.side-scroll').scrollTop=0;document.querySelector('#list .rows').focus();`);
  const countShot=await send('Page.captureScreenshot',{format:'png'});
  writeFileSync('/tmp/mailbeacon-sidebar-counts.png',Buffer.from(countShot.data,'base64'));

  const partialCounts=await run(`
    window.__sidebarSavedCounts=structuredClone(S.sidebarCounts.get('a2'));
    const snapshot=S.sidebarCounts.get('a2');
    snapshot.starred={value:1,exact:false}; snapshot.attachments={value:19,exact:false};
    for(const folder of snapshot.folders) if(folder.count.value>0) folder.count.exact=false;
    renderSidebar();
    const badge=key=>{const el=document.querySelector('[data-go="'+key+'"] .count');return {text:el.textContent,title:el.title,aria:el.getAttribute('aria-label')};};
    return {starred:badge('__starred'),attachments:badge('__attachments'),all:[...document.querySelectorAll('#sidebar .nav-item .count')].map(el=>el.textContent)};
  `);
  check('partial counts across the sidebar show plain numbers, with coverage only in hints',
    partialCounts.starred.text==='1'&&partialCounts.attachments.text==='19'&&partialCounts.all.every(text=>/^(?:[0-9]+|—)$/.test(text))
      &&[partialCounts.starred,partialCounts.attachments].every(b=>b.title.includes('完整数量尚未确认')&&b.aria===b.title),partialCounts);
  const partialShot=await send('Page.captureScreenshot',{format:'png'});
  writeFileSync('/tmp/mailbeacon-sidebar-plain-counts.png',Buffer.from(partialShot.data,'base64'));
  const completedCount=await run(`
    S.sidebarCounts.get('a2').starred={value:1,exact:true}; updateSidebarCountBadges();
    const el=document.querySelector('[data-go="__starred"] .count');
    return {text:el.textContent,title:el.title,partial:el.classList.contains('partial')};
  `);
  check('completed sync keeps the same numeric badge and clears the partial hint',completedCount.text==='1'&&!completedCount.partial&&!completedCount.title.includes('未确认'),completedCount);
  await run(`S.sidebarCounts.set('a2',window.__sidebarSavedCounts);renderSidebar();`);

  // --- New hierarchy, collapsible sections, nested folder tree & macOS GPU motion E2E checks ---
  const peerAll = await run(`
    S.acct = 'all'; S.folder = 'INBOX'; S.activeSavedView = null;
    S.ui.collapsedSections = {}; S.ui.collapsedFolders = {};
    renderSidebar();
    const mailKeys = ['INBOX', '__unread', '__starred', '__drafts', '__sent'];
    const rects = mailKeys.map(k => {
      const el = document.querySelector('#sidebar [data-side-section="mail"] [data-go="' + k + '"]');
      return el ? { key: k, left: el.getBoundingClientRect().left, isSub: el.classList.contains('is-sub') } : null;
    });
    const anySub = document.querySelectorAll('#sidebar .is-sub').length;
    const anySubSep = document.querySelectorAll('#sidebar .side-sub-sep').length;
    const foldersAbsent = !document.querySelector('#sidebar [data-side-section="folders"]');
    return { rects, anySub, anySubSep, foldersAbsent };
  `);
  const allLeft0 = peerAll.rects[0]?.left;
  check('all-accounts mail peers align identically with zero .is-sub and no orphaned folders section',
    peerAll.rects.every(r => r && !r.isSub && Math.abs(r.left - allLeft0) < 0.5)
      && peerAll.anySub === 0 && peerAll.anySubSep === 0 && peerAll.foldersAbsent, peerAll);

  const peerSingle = await run(`
    S.acct = 'a2'; S.folder = 'INBOX'; S.activeSavedView = null;
    renderSidebar();
    const items = [...document.querySelectorAll('#sidebar [data-side-section="mail"] .nav-item')].map(el => ({
      go: el.dataset.go, left: el.getBoundingClientRect().left, isSub: el.classList.contains('is-sub')
    }));
    const sep = document.querySelector('#sidebar [data-side-section="mail"] .side-sub-sep');
    return { items, hasSep: !!sep, anySub: document.querySelectorAll('#sidebar .is-sub').length };
  `);
  const singleLeft0 = peerSingle.items[0]?.left;
  check('single-account primary and secondary mail peers share identical left axis separated by .side-sub-sep',
    peerSingle.items.length >= 6 && peerSingle.items.every(i => !i.isSub && Math.abs(i.left - singleLeft0) < 0.5)
      && peerSingle.hasSep && peerSingle.anySub === 0, peerSingle);

  // In-place section collapse/expand + active badge + revealActiveNav auto-expand
  const secToggleSetup = await run(`
    const sec = document.querySelector('#sidebar [data-side-section="productivity"]');
    const btn = sec.querySelector('.side-section-toggle');
    const body = sec.querySelector('.side-section-body');
    window.__prodSecNode = sec;
    window.__prodBodyNode = body;
    btn.focus();
    const chevMatrix = getComputedStyle(btn.querySelector('.side-chev')).transform;
    return { expandedBefore: btn.getAttribute('aria-expanded'), heightBefore: body.getBoundingClientRect().height, chevExpanded: chevMatrix };
  `);
  await click('#sidebar [data-side-section="productivity"] .side-section-toggle');
  await sleep(260);
  const secCollapsed = await run(`
    const sec = document.querySelector('#sidebar [data-side-section="productivity"]');
    const btn = sec.querySelector('.side-section-toggle');
    const body = sec.querySelector('.side-section-body');
    const stored = JSON.parse(localStorage.getItem('mp.ui') || '{}');
    return {
      sameNode: sec === window.__prodSecNode && body === window.__prodBodyNode,
      collapsed: sec.classList.contains('is-collapsed'),
      expandedAttr: btn.getAttribute('aria-expanded'),
      inert: body.inert,
      ariaHidden: body.getAttribute('aria-hidden'),
      height: body.getBoundingClientRect().height,
      focused: document.activeElement === btn,
      persisted: stored?.collapsedSections?.productivity === true,
      chevCollapsed: getComputedStyle(btn.querySelector('.side-chev')).transform,
    };
  `);
  check('clicking productivity section header collapses in place, preserves node/focus, sets inert, and persists mp.ui',
    secToggleSetup.expandedBefore === 'true' && secToggleSetup.heightBefore > 20
      && secCollapsed.sameNode && secCollapsed.collapsed && secCollapsed.expandedAttr === 'false'
      && secCollapsed.inert === true && secCollapsed.ariaHidden === 'true' && secCollapsed.height < 0.5
      && secCollapsed.focused && secCollapsed.persisted
      && /matrix\(\s*[-0-9.e]+,\s*1,\s*-1,\s*[-0-9.e]+,\s*0,\s*0\s*\)/.test(secToggleSetup.chevExpanded)
      && (secCollapsed.chevCollapsed === 'none' || /matrix\(\s*1,\s*0,\s*0,\s*1,\s*0,\s*0\s*\)/.test(secCollapsed.chevCollapsed)), { secToggleSetup, secCollapsed });

  // Collapse mail while on INBOX -> shows active badge; go('__unread') auto-expands mail
  await click('#sidebar [data-side-section="mail"] .side-section-toggle');
  await sleep(240);
  const mailCollapsedActive = await run(`
    const sec = document.querySelector('#sidebar [data-side-section="mail"]');
    const btn = sec.querySelector('.side-section-toggle');
    const badge = sec.querySelector('.side-section-active-badge');
    const name = sec.querySelector('.side-section-active-name')?.textContent;
    const dot = sec.querySelector('.side-section-active-dot');
    return {
      collapsed: sec.classList.contains('is-collapsed'),
      hasActive: sec.classList.contains('has-active'),
      badgeOpacity: Number(getComputedStyle(badge).opacity),
      name,
      hasDot: !!dot && dot.getBoundingClientRect().width >= 4,
      title: btn.title,
    };
  `);
  check('collapsing active mail section reveals active indicator dot and label badge',
    mailCollapsedActive.collapsed && mailCollapsedActive.hasActive && mailCollapsedActive.badgeOpacity > 0.9
      && mailCollapsedActive.name === '收件箱' && mailCollapsedActive.hasDot && mailCollapsedActive.title.includes('当前：收件箱'), mailCollapsedActive);

  const mailAutoExpanded = await run(`
    go('__unread');
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const sec = document.querySelector('#sidebar [data-side-section="mail"]');
    return {
      folder: S.folder,
      collapsed: sec.classList.contains('is-collapsed'),
      expandedAttr: sec.querySelector('.side-section-toggle').getAttribute('aria-expanded'),
      persistedCollapsed: !!S.ui.collapsedSections?.mail,
    };
  `);
  check('navigating to __unread auto-expands the collapsed mail section',
    mailAutoExpanded.folder === '__unread' && !mailAutoExpanded.collapsed && mailAutoExpanded.expandedAttr === 'true' && !mailAutoExpanded.persistedCollapsed, mailAutoExpanded);

  // Restore productivity section back to expanded
  await click('#sidebar [data-side-section="productivity"] .side-section-toggle');
  await sleep(240);

  // Nested folder tree: inject MUTF-7 & ASCII nested folders, virtual parent, dotted flat name, depth > 4 cap
  const originalA2Folders = await run(`
    window.__savedA2Folders = structuredClone(S.folders.a2);
    S.acct = 'a2'; S.folder = 'INBOX'; S.activeSavedView = null;
    S.ui.collapsedSections = {}; S.ui.collapsedFolders = {};
    const sys = S.folders.a2.filter(f => f.role !== 'other' && f.role !== 'important');
    S.folders.a2 = [
      ...sys,
      { path: '工作', name: '工作', role: 'other' },
      { path: '工作/项目A', name: '项目A', role: 'other' },
      { path: '工作/项目A/预算', name: '预算', role: 'other' },
      { path: '&W1hoYw-/&UXZO1mV2-A/&m47g1g-', name: '子项', role: 'other' },
      { path: '归档资料/2026', name: '2026', role: 'other' },
      { path: 'v1.2 发布', name: 'v1.2 发布', role: 'other' },
      { path: '深层/L1/L2/L3/L4/L5', name: 'L5', role: 'other' },
    ];
    renderSidebar();
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const sidebar = document.querySelector('#sidebar .side-scroll');
    const rowLeft = (nodeKey) => {
      const n = [...document.querySelectorAll('#sidebar .folder-tree-node')].find(el => el.dataset.folderNode === nodeKey);
      if (!n) return null;
      const btn = n.querySelector(':scope > .folder-row .folder-nav-item, :scope > .folder-row .folder-virtual-toggle');
      return { left: btn.getBoundingClientRect().left, depth: n.style.getPropertyValue('--depth'), virtual: !!n.querySelector(':scope > .folder-row .folder-virtual-toggle') };
    };
    return {
      d0: rowLeft('工作'),
      d1: rowLeft('工作/项目A'),
      d2: rowLeft('工作/项目A/预算'),
      vParent: rowLeft('group:归档资料'),
      vChild: rowLeft('归档资料/2026'),
      flatDot: rowLeft('v1.2 发布'),
      mutf7Leaf: rowLeft('&W1hoYw-/&UXZO1mV2-A/&m47g1g-'),
      deepCap: rowLeft('深层/L1/L2/L3/L4/L5'),
      noOverflow: sidebar.scrollWidth <= sidebar.clientWidth + 1,
    };
  `);
  check('nested folder tree indents progressively by depth, caps at depth 4, preserves flat dotted names, and has zero horizontal overflow',
    originalA2Folders.d0 && originalA2Folders.d1 && originalA2Folders.d2
      && originalA2Folders.d0.left < originalA2Folders.d1.left && originalA2Folders.d1.left < originalA2Folders.d2.left
      && originalA2Folders.vParent?.virtual === true && originalA2Folders.vChild?.depth === '1'
      && originalA2Folders.flatDot?.depth === '0' && !originalA2Folders.flatDot?.virtual
      && originalA2Folders.mutf7Leaf?.depth === '2'
      && originalA2Folders.deepCap?.depth === '4'
      && originalA2Folders.noOverflow, originalA2Folders);

  // Clicking .folder-twist collapses in place WITHOUT changing S.folder; clicking .folder-nav-item navigates
  await run(`
    const workNode = [...document.querySelectorAll('#sidebar .folder-tree-node')].find(el => el.dataset.folderNode === '工作');
    window.__workNode = workNode;
    window.__workChildren = workNode.querySelector(':scope > .folder-children');
  `);
  await click('#sidebar .folder-tree-node[data-folder-node="工作"] > .folder-row > .folder-twist');
  await sleep(260);
  const twistCollapsed = await run(`
    const workNode = document.querySelector('#sidebar .folder-tree-node[data-folder-node="工作"]');
    const children = workNode.querySelector(':scope > .folder-children');
    return {
      sameNode: workNode === window.__workNode && children === window.__workChildren,
      collapsed: workNode.classList.contains('is-collapsed'),
      inert: children.inert,
      height: children.getBoundingClientRect().height,
      folderUnchanged: S.folder === 'INBOX',
    };
  `);
  check('clicking folder twist collapses child subtree in place without navigating away from current folder',
    twistCollapsed.sameNode && twistCollapsed.collapsed && twistCollapsed.inert && twistCollapsed.height < 0.5 && twistCollapsed.folderUnchanged, twistCollapsed);

  // Keyboard ArrowRight expands, ArrowRight moves focus to first child, ArrowLeft returns to parent, ArrowLeft collapses
  await run(`document.querySelector('#sidebar .folder-tree-node[data-folder-node="工作"] > .folder-row > .folder-twist').focus();`);
  await key('ArrowRight', 39);
  await sleep(60);
  const afterArrowRightExpand = await run(`return !document.querySelector('#sidebar .folder-tree-node[data-folder-node="工作"]').classList.contains('is-collapsed');`);
  await key('ArrowRight', 39);
  const focusOnChild = await run(`return document.activeElement?.dataset?.go === '工作/项目A';`);
  await key('ArrowLeft', 37); // collapses 项目A (has child 预算)
  const childCollapsed = await run(`return document.querySelector('#sidebar .folder-tree-node[data-folder-node="工作/项目A"]').classList.contains('is-collapsed');`);
  await key('ArrowLeft', 37); // already collapsed -> moves focus back to parent 工作
  const focusBackOnParent = await run(`return document.activeElement?.dataset?.go === '工作';`);
  check('ArrowRight and ArrowLeft provide tree expand/collapse and parent/child focus ergonomics',
    afterArrowRightExpand && focusOnChild && childCollapsed && focusBackOnParent,
    { afterArrowRightExpand, focusOnChild, childCollapsed, focusBackOnParent });

  // Click nested leaf folder after expanding -> navigates cleanly; collapse ancestor -> shows active-descendant dot
  await run(`
    go('工作/项目A/预算', 'a2');
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
  `);
  const navigatedNested = await run(`
    const parentExpanded = !document.querySelector('#sidebar .folder-tree-node[data-folder-node="工作/项目A"]').classList.contains('is-collapsed');
    return { folder: S.folder, parentExpanded, active: document.querySelector('#sidebar .folder-nav-item[data-go="工作/项目A/预算"]')?.classList.contains('active') };
  `);
  check('navigating to a nested folder auto-expands collapsed ancestors and highlights the leaf',
    navigatedNested.folder === '工作/项目A/预算' && navigatedNested.parentExpanded && navigatedNested.active, navigatedNested);

  // macOS GPU motion tokens + .row-actions vertical centering preserved
  const motionCheck = await run(`
    const prevPlat = document.documentElement.dataset.platform;
    document.documentElement.dataset.platform = 'macos';
    const rootStyle = getComputedStyle(document.documentElement);
    const macDurMed = rootStyle.getPropertyValue('--dur-med').trim();
    const macPress = rootStyle.getPropertyValue('--press-scale').trim();
    S.folders.a2 = window.__savedA2Folders;
    S.ui.collapsedSections = {};
    S.ui.collapsedFolders = {};
    saveUiPrefs();
    S.acct = 'a2'; S.folder = 'INBOX';
    render();
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const row = document.querySelector('#list .row');
    const actions = document.querySelector('#list .row-actions');
    const rowRect = row.getBoundingClientRect();
    const actRect = actions.getBoundingClientRect();
    const centered = Math.abs((actRect.top + actRect.height / 2) - (rowRect.top + rowRect.height / 2)) < 2;
    document.documentElement.dataset.platform = prevPlat;
    return { macDurMed, macPress, centered, rowHeight: rowRect.height };
  `);
  check('macOS platform activates tuned GPU motion tokens and preserves .row-actions vertical centering on 66px rows',
    motionCheck.macDurMed === '210ms' && motionCheck.macPress === '0.985' && motionCheck.centered && Math.abs(motionCheck.rowHeight - 66) < 0.5, motionCheck);

  await send('Emulation.setDeviceMetricsOverride', { width: 800, height: 700, deviceScaleFactor: 1, mobile: false });
  const drawer = await run(`
    S.sel = selectionOf(currentList()[0]);
    render();
    const ops = [], original = runMailOperation;
    runMailOperation = action => ops.push(action);
    try {
      document.querySelector('[data-action="toggle-drawer"]').click();
      const focus = document.activeElement;
      for (const key of ['Delete', 'e', 's']) {
        focus.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
      }
      document.querySelector('#list .row').focus();
      return { ops, open: isDrawerOpen(), stayed: document.activeElement === focus && focus.closest('#sidebar') != null };
    } finally {
      runMailOperation = original;
      setDrawerOpen(false);
    }
  `);
  check('open drawer keeps focus and shortcuts away from selected mail', drawer.open && drawer.stayed && !drawer.ops.length, drawer);

  for (const acct of ['a1', 'all']) {
    const scopes = await run(`
      const values = [];
      for (const folder of ['__attachments', '__snoozed', '__reminders']) {
        goNow(folder, '${acct}');
        document.querySelector('[data-action="search"]').click();
        const select = document.querySelector('#search-scope');
        values.push({ value: select.value, invalid: !!select.querySelector('option[value="folder"]:enabled') });
        document.querySelector('[data-chip="unread"]')?.click();
        document.querySelector('[data-action="clear-search-filters"]')?.click();
        values.at(-1).reset = S.searchScope;
      }
      goNow('INBOX', '${acct}');
      document.querySelector('[data-action="search"]').click();
      return { values, inbox: S.searchScope };
    `);
    const expected = acct === 'all' ? 'all' : 'account';
    check(`search and reset in productivity views use ${expected} scope without changing Inbox`,
      scopes.values.every(v => v.value === expected && !v.invalid && v.reset === expected) && scopes.inbox === 'folder', scopes);
  }

  // Account Alias end-to-end flow: Settings live preview, dirty guard, instant refresh across All-Accounts/Sidebar/Switcher/Card, mobile fit, and clear-to-default
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  const aliasInitial = await run(`
    closeOverlay();
    resetProductivityNavigation();
    S.acct = 'all'; S.folder = 'INBOX';
    S.accounts.forEach(a => { a.alias = ''; });
    render();
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    openSettings();
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const sec = document.querySelector('#overlay .settings-account[data-settings-account="a1"]');
    const toggle = sec.querySelector('.settings-account-toggle');
    if (toggle.getAttribute('aria-expanded') !== 'true') toggle.click();
    const details = sec.querySelector('.settings-account-details');
    const firstChildIsAliasForm = details.firstElementChild?.classList.contains('alias-form');
    const form = sec.querySelector('.alias-form');
    const input = form.querySelector('input[name="alias"]');
    const beforePreview = form.querySelector('.alias-preview .acct-tag-text')?.textContent.trim();
    input.value = '北航研究生';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    const livePreview = form.querySelector('.alias-preview .acct-tag-text')?.textContent.trim();
    const dirtyVisible = !form.querySelector('.unsaved-badge').hidden && form.dataset.dirty === 'true';
    return { firstChildIsAliasForm, beforePreview, livePreview, dirtyVisible };
  `);
  check('Settings .alias-form mounts first with live .alias-preview and unsaved dirty badge',
    aliasInitial.firstChildIsAliasForm && aliasInitial.beforePreview === 'Gmail' && aliasInitial.livePreview === '北航研究生' && aliasInitial.dirtyVisible,
    aliasInitial);

  const aliasSaved = await run(`
    const sec = document.querySelector('#overlay .settings-account[data-settings-account="a1"]');
    const form = sec.querySelector('.alias-form');
    form.querySelector('button[type="submit"]').click();
    for (let i = 0; i < 40 && form.dataset.dirty === 'true'; i++) await new Promise(r => setTimeout(r, 20));
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const statusText = form.querySelector('.alias-status')?.textContent.trim();
    const badgeHidden = form.querySelector('.unsaved-badge').hidden;
    const rowTitleText = sec.querySelector('.acct-row .meta .n')?.textContent.trim();
    const rowEmailText = sec.querySelector('.acct-row .meta .n .acct-row-email')?.textContent.trim();
    const a1Row = [...document.querySelectorAll('#list [data-open]')].find(el => el.dataset.open.startsWith('a1|'));
    const listTagText = a1Row?.querySelector('.acct-tag-text')?.textContent.trim();
    const listTagTitle = a1Row?.querySelector('.acct-tag')?.getAttribute('title');
    const listRowHeight = a1Row?.getBoundingClientRect().height;
    const navLabel = document.querySelector('#sidebar .account-nav[data-switch="a1"] .label')?.textContent.trim();
    const navTitle = document.querySelector('#sidebar .account-nav[data-switch="a1"]')?.getAttribute('title');
    const smtpNameIntact = S.accounts.find(a => a.id === 'a1')?.name === 'Jarvis Li';
    closeOverlay();
    accountMenu(document.querySelector('#sidebar [data-action="account-menu"]'));
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const a1Choice = [...document.querySelectorAll('.menu .account-choice')].find(el => el.querySelector('.account-choice-label')?.textContent.trim() === '北航研究生');
    const menuMail = a1Choice?.querySelector('.account-choice-mail')?.textContent.trim();
    closeOverlay();
    goNow('INBOX', 'a1');
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const cardName = document.querySelector('#sidebar .account-card .name')?.textContent.trim();
    const cardMail = document.querySelector('#sidebar .account-card .mail')?.textContent.trim();
    return { statusText, badgeHidden, rowTitleText, rowEmailText, listTagText, listTagTitle, listRowHeight, navLabel, navTitle, smtpNameIntact, menuMail, cardName, cardMail };
  `);
  check('saving account alias immediately updates All-Accounts .acct-tag, sidebar, switcher, account card, and Settings row without mutating SMTP name',
    aliasSaved.statusText === '别名已保存'
    && aliasSaved.badgeHidden
    && aliasSaved.rowTitleText.includes('北航研究生')
    && aliasSaved.rowEmailText === 'jarvis@gmail.com'
    && aliasSaved.listTagText === '北航研究生'
    && aliasSaved.listTagTitle === '北航研究生 · jarvis@gmail.com'
    && Math.abs(aliasSaved.listRowHeight - 66) < 0.5
    && aliasSaved.navLabel === '北航研究生'
    && aliasSaved.navTitle === '北航研究生 · jarvis@gmail.com'
    && aliasSaved.smtpNameIntact
    && aliasSaved.menuMail === 'jarvis@gmail.com'
    && aliasSaved.cardName === '北航研究生'
    && aliasSaved.cardMail === 'jarvis@gmail.com',
    aliasSaved);

  // Mobile 390x844 overflow check for Settings .alias-form
  await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  const mobileAlias = await run(`
    openSettings();
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const form = document.querySelector('#overlay .settings-account[data-settings-account="a1"] .alias-form');
    const sheet = document.querySelector('#overlay .sheet');
    const input = form.querySelector('input[name="alias"]');
    const preview = form.querySelector('.alias-preview');
    const formRect = form.getBoundingClientRect();
    const sheetRect = sheet.getBoundingClientRect();
    const inputRect = input.getBoundingClientRect();
    const previewRect = preview.getBoundingClientRect();
    return {
      overflowX: document.documentElement.scrollWidth > document.documentElement.clientWidth,
      formFitsSheet: formRect.right <= sheetRect.right + 1,
      inputFitsForm: inputRect.right <= formRect.right + 1,
      previewFitsForm: previewRect.right <= formRect.right + 1,
    };
  `);
  check('Settings .alias-form fits cleanly on Mobile 390x844 with zero horizontal overflow',
    !mobileAlias.overflowX && mobileAlias.formFitsSheet && mobileAlias.inputFitsForm && mobileAlias.previewFitsForm,
    mobileAlias);

  // Clear alias back to default and verify full UI restoration + clean mock state
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  const aliasCleared = await run(`
    const sec = document.querySelector('#overlay .settings-account[data-settings-account="a1"]');
    const form = sec.querySelector('.alias-form');
    const input = form.querySelector('input[name="alias"]');
    input.value = '';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    const fallbackPreview = form.querySelector('.alias-preview .acct-tag-text')?.textContent.trim();
    form.querySelector('button[type="submit"]').click();
    for (let i = 0; i < 40 && form.dataset.dirty === 'true'; i++) await new Promise(r => setTimeout(r, 20));
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const statusText = form.querySelector('.alias-status')?.textContent.trim();
    const rowTitleText = sec.querySelector('.acct-row .meta .n')?.textContent.trim();
    const hasSecondaryEmail = !!sec.querySelector('.acct-row .meta .n .acct-row-email');
    const cardName = document.querySelector('#sidebar .account-card .name')?.textContent.trim();
    closeOverlay();
    goNow('INBOX', 'all');
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    const listTagText = [...document.querySelectorAll('#list [data-open]')].find(el => el.dataset.open.startsWith('a1|'))?.querySelector('.acct-tag-text')?.textContent.trim();
    const navLabel = document.querySelector('#sidebar .account-nav[data-switch="a1"] .label')?.textContent.trim();
    return { fallbackPreview, statusText, rowTitleText, hasSecondaryEmail, cardName, listTagText, navLabel };
  `);
  check('clearing account alias restores default automatic label across preview, list, sidebar, card, and Settings row',
    aliasCleared.fallbackPreview === 'Gmail'
    && aliasCleared.statusText === '已恢复默认显示'
    && aliasCleared.rowTitleText === 'jarvis@gmail.com'
    && !aliasCleared.hasSecondaryEmail
    && aliasCleared.cardName === 'Jarvis Li'
    && aliasCleared.listTagText === 'Gmail'
    && aliasCleared.navLabel === 'jarvis@gmail.com',
    aliasCleared);

} catch (error) {
  check('browser test completes without an unexpected exception', false, error.stack || String(error));
} finally {
  await cleanup();
}

console.log(`\nSidebar checks: ${results.filter(result => result.ok).length}/${results.length} passed. Owned Chrome closed and temporary profile removed.`);
if (results.some(result => !result.ok)) process.exitCode = 1;

async function key(value, code) {
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: value, code: value, windowsVirtualKeyCode: code, ...(value === 'Enter' ? { text: '\r', unmodifiedText: '\r' } : {}) });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: value, code: value, windowsVirtualKeyCode: code });
}

async function badgeColors() {
  return run(`return S.accounts.map(a => {
    const dot = document.querySelector('[data-switch="' + a.id + '"] .account-color'), css = getComputedStyle(dot);
    return { id: a.id, color: css.backgroundColor, background: getComputedStyle(dot.closest('.account-badge')).backgroundColor, fill: parseFloat(css.width) - parseFloat(css.borderLeftWidth) - parseFloat(css.borderRightWidth) };
  });`);
}

function channels(color) {
  return color.match(/[0-9.]+/g).slice(0, 3).map(Number);
}

function hue(color) {
  const [r, g, b] = channels(color).map(c => c / 255);
  const max = Math.max(r, g, b), min = Math.min(r, g, b), delta = max - min;
  if (!delta) return 0;
  const h = max === r ? (g - b) / delta : max === g ? (b - r) / delta + 2 : (r - g) / delta + 4;
  return (h * 60 + 360) % 360;
}

function contrastRatio(foreground, background) {
  const luminance = color => channels(color).map(c => { c /= 255; return c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4; }).reduce((sum, c, i) => sum + c * [.2126, .7152, .0722][i], 0);
  const a = luminance(foreground), b = luminance(background);
  return (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
}

async function click(selector) {
  const point = await run(`
    const element = document.querySelector(${JSON.stringify(selector)});
    if (!element) throw new Error('Missing element: ' + ${JSON.stringify(selector)});
    element.scrollIntoView({ block: 'nearest' });
    const rect = element.getBoundingClientRect();
    return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
  `);
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', button: 'left', clickCount: 1, ...point });
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', button: 'left', clickCount: 1, ...point });
}
