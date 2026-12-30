// Real Chrome checks for reader Space navigation and its shortcut hint.
// Uses ui/mock.js only. Run: node scripts/reader-e2e.mjs [ui-directory]
// Optional: CHROME_BIN, READER_CDP_PORT. No npm dependencies are required.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const ui = resolve(process.argv[2] || join(here, "../ui"));
const port = Number(process.env.READER_CDP_PORT || 9336);
const screenshots = ["/tmp/mailbeacon-reader-hud.png", "/tmp/mailbeacon-reader-hud-narrow.png", "/tmp/mailbeacon-reader-hud-narrow-disabled.png", "/tmp/mailbeacon-list-star-focus.png", "/tmp/mailbeacon-list-tab-focus.png", "/tmp/mailbeacon-new-mail-focused.png", "/tmp/mailbeacon-new-mail-batch-focused.png"];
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

async function waitForReaderScroll() {
  await waitFor(`typeof readerScrollMotion === 'undefined' || !readerScrollMotion?.active`, "reader scroll animation to finish");
}

async function waitForReaderEntry() {
  await waitFor(`[...document.querySelectorAll('#reader .read-scroll, #reader .reader-hint')].every(el =>
    el.getAnimations().every(animation => animation.playState === 'finished' || animation.playState === 'idle'))`, "reader entry animations to finish");
}

async function pressSpace({ waitForMotion = true, delay = 80 } = {}) {
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: " ", code: "Space", windowsVirtualKeyCode: 32, text: " ", unmodifiedText: " " });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: " ", code: "Space", windowsVirtualKeyCode: 32 });
  if (delay) await sleep(delay);
  if (waitForMotion) await waitForReaderScroll();
}

async function screenshot(path) {
  const image = await send("Page.captureScreenshot", { format: "png", captureBeyondViewport: false });
  writeFileSync(path, Buffer.from(image.data, "base64"));
}

function fixture(kind = "short") {
  const titles = ["阅读快捷键 · 验证邮件", "已读的相邻邮件", "优先阅读这封未读邮件", "列表中的最后一封"];
  const summaries = [100, 90, 80, 70].map((uid, index) => ({
    accountId: "a1", receiveEpoch: 1, folder: "INBOX", uidValidity: 1, uid, fromName: "MailBeacon 测试", fromAddr: "reader@example.invalid",
    to: "我", subject: titles[index], date: Date.now() - index * 60000, seen: index === 1 || index === 3,
    flagged: false, attachment: false, recipients: ["jarvis@gmail.com"],
  }));
  const body = "你好，\n\n这是一封模拟邮件。使用空格滚动阅读，到底后继续阅读下一封。\n\nMailBeacon";
  const bodies = Object.fromEntries(summaries.map((mail) => [mail.uid, {
    subject: mail.subject, from: { name: mail.fromName, addr: mail.fromAddr }, to: [{ name: "Jarvis", addr: "jarvis@gmail.com" }],
    cc: [], bcc: [], date: mail.date, html: null, text: body, attachments: [], hasRemote: false,
    messageId: `${mail.uid}@reader.invalid`, references: [], uidValidity: 1, receiptTo: null,
  }]));
  if (kind === "long") bodies[100].text = Array.from({ length: 110 }, (_, i) => `第 ${i + 1} 段：逐页阅读长邮件，每次空格都应保留当前邮件，不跳过尚未阅读的正文。`).join("\n\n");
  if (kind === "iframe") bodies[100].html = Array.from({ length: 150 }, (_, i) =>
    `<p style="height:160px;margin:0;border-bottom:1px solid #eee">第 ${i + 1} 段 · 超长 HTML 邮件的滚动验证</p>`).join("");
  return { summaries, bodies };
}

async function installFixture(kind) {
  const data = fixture(kind);
  await run(`
    window.__readerFixture = ${JSON.stringify(data)};
    window.__readerOnlineGate = null; window.__readerFlagGate = null;
    S.flagOperations.clear(); S.confirmedFlags.clear();
    window.__readerCalls = [];
    S.acct = 'a1'; S.folder = 'INBOX'; S.query = ''; S.searching = false; S.filter = 'all';
    S.threads = false; S.thread = null; S.results.clear(); S.lists.clear(); S.messages.clear(); S.byLocation?.clear(); S.byLogicalId?.clear(); S.logicalFlags?.clear(); S.loading.clear();
    S.indexing.clear(); S.removed.clear(); S.sel = null; S.msg = null; S.msgError = '';
    visibleListSnapshot?.reset(); visibleListPending = 0;
    const oldToast = document.querySelector('#toast'); oldToast.hidden = true; oldToast.textContent = '';
    S.lists.set('a1|INBOX', structuredClone(window.__readerFixture.summaries));
    S.exhausted.add('a1|INBOX');
    render();
  `);
}

async function open(uid) {
  await run(`
    const row = document.querySelector('[data-open="a1|${uid}|INBOX"]');
    if (!row) throw new Error('Missing fixture row ${uid}');
    row.click();
  `);
  await waitFor(`S.sel?.uid === ${uid} && S.msg && !S.msg.partial`, `mail ${uid} body`);
  await waitForReaderEntry();
  await run(`document.activeElement?.blur();`);
}

// Capture in the first rendered frame, before CDP round trips can outlast the short entrance.
async function captureOpeningMotion(uid) {
  return run(`
    const row = document.querySelector('[data-open="a1|${uid}|INBOX"]');
    if (!row) throw new Error('Missing fixture row ${uid}');
    row.click();
    await new Promise(resolve => requestAnimationFrame(resolve));
    const sample = el => {
      const css = getComputedStyle(el);
      return { opacity: Number(css.opacity), transform: css.transform, animationName: css.animationName,
        transitionDuration: css.transitionDuration,
        animations: el.getAnimations().map(animation => ({ state: animation.playState, time: animation.currentTime })) };
    };
    return { hint: sample(document.querySelector('.reader-hint')), reader: sample(document.querySelector('.read-scroll')) };
  `);
}

async function state() {
  return run(`
    const outer = document.querySelector('#reader .read-scroll');
    const frame = document.querySelector('#mail-frame');
    const inner = frame?.contentDocument?.scrollingElement;
    const hint = document.querySelector('.reader-hint');
    const metrics = (el) => el ? ({ top: el.scrollTop, height: el.clientHeight, total: el.scrollHeight }) : null;
    return {
      uid: S.sel?.uid, outer: metrics(outer), inner: metrics(inner), hintCount: document.querySelectorAll('.reader-hint').length,
      hintText: hint?.textContent, hintOpacity: hint ? Number(getComputedStyle(hint).opacity) : null,
      hintHiding: hint?.classList.contains('is-hiding'), hintUntil: S.readerHintUntil,
      hintTransform: hint ? getComputedStyle(hint).transform : null,
      readerOpacity: outer ? Number(getComputedStyle(outer).opacity) : null,
      readerTransform: outer ? getComputedStyle(outer).transform : null,
      activeAnimations: [...document.querySelectorAll('#reader .read-scroll, #reader .reader-hint')]
        .flatMap(el => el.getAnimations()).filter(animation => animation.playState === 'running' || animation.playState === 'pending').length,
      scrollActive: typeof readerScrollMotion !== 'undefined' && !!readerScrollMotion?.active,
      now: Date.now(), frameBottom: frame?.getBoundingClientRect().bottom, viewportBottom: outer?.getBoundingClientRect().bottom,
      frameTop: frame?.getBoundingClientRect().top, viewportTop: outer?.getBoundingClientRect().top,
      lastKey: window.__readerLastKey,
    };
  `);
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
  profile = mkdtempSync(join(tmpdir(), "mailbeacon-reader-"));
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
  await send("Page.addScriptToEvaluateOnNewDocument", { source: `
    let tauri;
    Object.defineProperty(window, '__TAURI__', { configurable: true, get: () => tauri, set: (value) => {
      const original = value.core.invoke;
      value.core.invoke = async (command, args = {}) => {
        if (command === 'apple_translation_available') return !!window.__appleMock;
        if (window.__appleMock && command === 'apple_translation_language') {
          window.__appleMock.sample = args.sample;
          if (window.__appleMock.detectionError) throw '识别语言失败';
          return args.sample.includes('Please confirm') ? 'en' : 'zh-Hans';
        }
        if (command === 'apple_translate') {
          window.__appleMock.calls.push(args);
          if (window.__appleMock.slow) await new Promise(resolve => window.__appleMock.resolve = resolve);
          if (window.__appleMock.fail) throw '模拟翻译失败';
          return args.texts.map(t => '译<' + t + '>');
        }
        if (command === 'cancel_apple_translation') { window.__appleMock.cancelled = args.requestId; return; }
        const fixture = window.__readerFixture;
        if (!fixture) return original(command, args);
        window.__readerCalls.push({ command, args: structuredClone(args) });
        const fixtureMessage = source => {
          const keys = ['accountId', 'receiveEpoch', 'folder', 'uidValidity', 'uid'];
          const summary = fixture.summaries.find(mail => keys.every(key => mail[key] === source?.[key]));
          if (!summary) throw new Error('Unexpected fixture message identity');
          return summary;
        };
        if (command === 'get_message_ref') {
          const summary = fixtureMessage(args.source), body = fixture.bodies[args.source.uid];
          if (!body) throw new Error('No fixture body for ' + args.source.uid);
          if (!args.localOnly && window.__readerOnlineGate?.uid === args.source.uid) await window.__readerOnlineGate.promise;
          if (!args.localOnly) summary.seen = true;
          return { source: structuredClone(args.source), message: structuredClone(body),
            localOnly: !!args.localOnly, readMarked: !args.localOnly, snapshotAt: args.localOnly ? Date.now() : null };
        }
        if (command === 'get_message') {
          const body = fixture.bodies[args.uid];
          if (!body) throw new Error('No fixture body for ' + args.uid);
          return structuredClone(body);
        }
        if (command === 'prefetch_message') return false;
        if (command === 'thread_messages') return [];
        if (command === 'search_mail' && fixture.searchPage) return structuredClone(fixture.searchPage);
        if (command === 'get_previews') return args.uids.map(uid => ({ uid, text: '模拟邮件，未连接真实邮箱' }));
        if (command === 'list_saved_messages') return {
          items: structuredClone(fixture.summaries.filter(m => m.accountId === args.accountId && m.folder === args.folder)),
          coverage: [{accountId:args.accountId,receiveEpoch:1,folder:args.folder,uidValidity:1}],
          headersComplete:true,hasMore:false,nextCursor:null,revision:1
        };
        if (command === 'list_messages') return { items: structuredClone(fixture.summaries.filter(m =>
          m.accountId === args.accountId && m.folder === args.folder && (!args.before || m.uid < args.before) &&
          (!args.flaggedOnly || m.flagged) && (!args.unreadOnly || !m.seen))), complete: true, more: false };
        if (command === 'execute_mail_operation') {
          const request = args.request;
          if (window.__readerFlagGate) {
            const result = await window.__readerFlagGate.promise;
            if (result) return { operationId:request.operationId, items:request.items.map(source=>({source,status:result.status,message:result.message})) };
          }
          if (!['seen', 'flagged'].includes(request.action) || typeof request.value !== 'boolean')
            throw new Error('Unsupported reader fixture operation');
          const items = request.items.map(source => {
            fixtureMessage(source)[request.action] = request.value;
            return { source: structuredClone(source), status: 'succeeded', message: '已完成' };
          });
          return { operationId: request.operationId, items, undoToken: null, expiresAt: 0 };
        }
        if (command === 'set_flag') return null;
        return original(command, args);
      };
      tauri = value;
    } });
    document.addEventListener('keydown', e => {
      window.__readerLastKey = { key: e.key, trusted: e.isTrusted, source: 'main', tag: e.target.tagName };
    }, true);
  ` });
  await send("Page.navigate", { url: pathToFileURL(join(ui, "index.html")).href });
  await send("Page.bringToFront");
  await waitFor(`typeof S !== 'undefined' && S.accounts.length === 2 && S.folders.a1 && S.folders.a2 && S.loading.size === 0`, "mock app startup");
  check("the page uses mock accounts and the new navigation helper", await run(`return S.accounts[0].email === 'jarvis@gmail.com' && !!window.MailBeaconReaderNav;`));

  await installFixture("short");
  const pointerClick = async (position) => {
    await send("Input.dispatchMouseEvent", { type: "mousePressed", button: "left", clickCount: 1, ...position });
    await send("Input.dispatchMouseEvent", { type: "mouseReleased", button: "left", clickCount: 1, ...position });
  };
  const keyPress = async (key, code, windowsVirtualKeyCode, modifiers = 0) => {
    await send("Input.dispatchKeyEvent", { type: "keyDown", key, code, windowsVirtualKeyCode, modifiers });
    await send("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode, modifiers });
  };
  await pointerClick(await run(`const r = document.querySelector('[data-open="a1|100|INBOX"]').getBoundingClientRect(); return { x: r.x + 80, y: r.y + 30 };`));
  await waitFor(`S.sel?.uid === 100 && S.msg && !S.msg.partial`, "pointer-selected focus fixture");
  await pointerClick(await run(`const r = document.querySelector('#list .rows').getBoundingClientRect(); return { x: r.x + 80, y: r.bottom - 30 };`));
  check("clicking the blank list area can focus the list container", await run(`return document.activeElement === document.querySelector('#list .rows');`));
  await keyPress("s", "KeyS", 83);
  await waitFor(`findMsg(S.sel)?.flagged && S.moving.size === 0 && S.loading.size === 0`, "keyboard star operation");
  const starFocus = await run(`const rows = document.querySelector('#list .rows'), css = getComputedStyle(rows); return {
    key: window.__readerLastKey, activeMail: document.activeElement.dataset.open,
    outlineStyle: css.outlineStyle, outlineWidth: css.outlineWidth, flagged: findMsg(S.sel).flagged,
    operations: window.__readerCalls.filter(c => c.command === 'execute_mail_operation').map(c => c.args.request.action),
  };`);
  check("real S stars the selected mail and restores its row without a list-wide focus ring",
    starFocus.key?.trusted && starFocus.key.key === "s" && starFocus.flagged && starFocus.activeMail === "a1|100|INBOX" &&
    (starFocus.outlineStyle === "none" || starFocus.outlineWidth === "0px") && starFocus.operations.join() === "flagged", starFocus);
  await screenshot(screenshots[3]);
  await keyPress("Tab", "Tab", 9);
  const tabFocus = await run(`const el = document.activeElement, css = getComputedStyle(el); return {
    key: window.__readerLastKey, activeMail: el.dataset.open, visible: el.matches(':focus-visible'),
    outlineStyle: css.outlineStyle, outlineWidth: css.outlineWidth,
  };`);
  check("real Tab moves to the next mail and retains a visible control focus indicator",
    tabFocus.key?.trusted && tabFocus.activeMail === "a1|90|INBOX" && tabFocus.visible &&
    tabFocus.outlineStyle !== "none" && Number.parseFloat(tabFocus.outlineWidth) > 0, tabFocus);
  await screenshot(screenshots[4]);
  await keyPress("a", "KeyA", 65, 2);
  const batchFocus = await run(`const rows = document.querySelector('#list .rows'), css = getComputedStyle(rows); return {
    batchMode: S.batchMode, count: S.batch.size, containerFocused: document.activeElement === rows,
    outlineStyle: css.outlineStyle, outlineWidth: css.outlineWidth,
  };`);
  check("multi-select keeps its keyboard scope without outlining the whole container",
    batchFocus.batchMode && batchFocus.count === 4 && batchFocus.containerFocused &&
    (batchFocus.outlineStyle === "none" || batchFocus.outlineWidth === "0px"), batchFocus);
  await keyPress("ArrowDown", "ArrowDown", 40);
  check("multi-select arrows still move focus onto an individual mail",
    await run(`return S.batchMode && document.activeElement.dataset.open === 'a1|100|INBOX';`));
  await run(`clearBatch(); S.sel = null; S.lists.set('a1|INBOX', []); renderList(); document.querySelector('#list .rows').focus();`);
  await keyPress("s", "KeyS", 83);
  const emptyFocus = await run(`const rows = document.querySelector('#list .rows'), css = getComputedStyle(rows); return {
    containerFocused: document.activeElement === rows, empty: currentList().length === 0,
    outlineStyle: css.outlineStyle, outlineWidth: css.outlineWidth,
  };`);
  check("an empty list retains the fallback keyboard scope without a container ring",
    emptyFocus.containerFocused && emptyFocus.empty && (emptyFocus.outlineStyle === "none" || emptyFocus.outlineWidth === "0px"), emptyFocus);

  const holdOnline = async (uid = 100) => run(`
    const gate = { uid: ${uid} }; gate.promise = new Promise((resolve,reject) => { gate.resolve=resolve; gate.reject=reject; });
    window.__readerOnlineGate = gate;
  `);
  const holdFlag = async () => run(`
    const gate = {}; gate.promise = new Promise((resolve,reject) => { gate.resolve=resolve; gate.reject=reject; });
    window.__readerFlagGate = gate;
  `);
  await installFixture("long");
  await run(`S.live.a1.state='online'; S.lists.get('a1|INBOX')[0].localOnly=true;`);
  await open(100); await holdFlag();
  await run(`window.__cachedBodyElement=document.querySelector('.mail-body'); window.__cachedBodyText=S.msg.text;
    document.querySelector('.read-scroll').scrollTop=180;
    window.__flagScroll=document.querySelector('.read-scroll').scrollTop;`);
  await keyPress("s", "KeyS", 83); await keyPress("s", "KeyS", 83);
  const cachedPending = await run(`return {
    localOnly:S.msg.localOnly, bodyKept:window.__cachedBodyElement===document.querySelector('.mail-body')&&S.msg.text===window.__cachedBodyText,
    reads:window.__readerCalls.filter(c=>c.command==='get_message_ref'&&!c.args.localOnly).length,
    writes:window.__readerCalls.filter(c=>c.command==='execute_mail_operation').length, flagged:findMsg(S.sel).flagged,
    saving:document.querySelector('.flag-feedback').textContent, busy:document.querySelector('[data-action="star"]').getAttribute('aria-busy'),
    scrollKept:document.querySelector('.read-scroll').scrollTop===window.__flagScroll
  };`);
  check("cached S submits once immediately, shows saving, and preserves body and scroll",
    cachedPending.localOnly && cachedPending.bodyKept && cachedPending.scrollKept && cachedPending.reads===0 && cachedPending.writes===1 && !cachedPending.flagged && cachedPending.busy==='true' && cachedPending.saving.includes('正在加星标'), cachedPending);
  await screenshot('/tmp/mailbeacon-star-saving.png');
  await run(`window.__readerFlagGate.resolve();`);
  await waitFor(`findMsg(S.sel)?.flagged && S.moving.size===0 && S.loading.size===0`, "cached S confirmed operation");
  const cachedFlagged = await run(`return { uid:S.sel.uid, localOnly:S.msg.localOnly, flagged:findMsg(S.sel).flagged,
    writes:window.__readerCalls.filter(c=>c.command==='execute_mail_operation').length,
    bodyKept:window.__cachedBodyElement===document.querySelector('.mail-body'),saving:document.querySelector('.flag-feedback').textContent };`);
  check("successful cached S keeps the cache readable without changing unrelated permissions",
    cachedFlagged.uid===100 && cachedFlagged.localOnly && cachedFlagged.flagged && cachedFlagged.writes===1 && cachedFlagged.bodyKept && !cachedFlagged.saving, cachedFlagged);
  await screenshot('/tmp/mailbeacon-cached-star-verified.png');

  await installFixture("short"); await holdOnline(); await open(100);
  await keyPress("s", "KeyS", 83);
  await waitFor(`findMsg(S.sel)?.flagged && S.moving.size===0`, "flag completes while body waits");
  const independent = await run(`return { syncing:S.msg.syncing, reads:window.__readerCalls.filter(c=>c.command==='get_message_ref'&&!c.args.localOnly).length,
    writes:window.__readerCalls.filter(c=>c.command==='execute_mail_operation').length };`);
  check("S completes without waiting for an ongoing body read", independent.syncing && independent.reads===1 && independent.writes===1, independent);
  await run(`window.__readerOnlineGate.resolve();`);
  await waitFor(`!S.msg.syncing && S.loading.size===0`, "body read finishes independently");

  for (const status of ['failed','unknown']) {
    await installFixture("short");
    await run(`S.lists.get('a1|INBOX')[0].localOnly=true;`);
    await open(100); await holdFlag(); await keyPress("s", "KeyS", 83);
    await run(`window.__readerFlagGate.resolve({status:${JSON.stringify(status)},message:'模拟服务器连接超时'});`);
    await waitFor(`S.flagOperations.size===0 && S.moving.size===0`, "flag outcome");
    const failure = await run(`return { localOnly:S.msg.localOnly, flagged:findMsg(S.sel).flagged, text:S.msg.text,
      error:document.querySelector('#toast').textContent, writes:window.__readerCalls.filter(c=>c.command==='execute_mail_operation').length };`);
    check(status+" flag results keep the mail readable without claiming success",
      failure.localOnly && !failure.flagged && failure.text && failure.writes===1 && (status==='failed'?failure.error.includes('模拟服务器连接超时'):failure.error.includes('待确认')), failure);
  }
  await screenshot('/tmp/mailbeacon-cached-star-failed.png');

  await installFixture("short");
  await run(`S.lists.get('a1|INBOX')[0].localOnly=true;`);
  await open(100); await holdFlag(); await keyPress("s", "KeyS", 83);
  await open(90); await run(`window.__readerFlagGate.resolve();`);
  await waitFor(`S.flagOperations.size===0 && S.loading.size===0`, "original mail star survives navigation");
  const changedSelection = await run(`return { uid:S.sel.uid, flagged:findMsg(S.sel).flagged,original:S.lists.get('a1|INBOX').find(m=>m.uid===100).flagged,
    writes:window.__readerCalls.filter(c=>c.command==='execute_mail_operation').length };`);
  check("switching mail preserves the original S and never stars the newly selected mail", changedSelection.uid===90 && !changedSelection.flagged && changedSelection.original && changedSelection.writes===1, changedSelection);

  await installFixture("short");
  const entryStart = await captureOpeningMotion(100);
  check("opening mail visibly animates both the shortcut hint and reader content",
    entryStart.hint.animationName === "reader-hint-enter" && entryStart.reader.animationName === "reader-content-enter" &&
    [entryStart.hint, entryStart.reader].every(item => item.opacity < 1 && item.animations.some(animation => animation.state === "running")), entryStart);
  await waitForReaderEntry();
  const entryEnd = await state();
  await sleep(70);
  const entryStill = await state();
  check("reader and shortcut hint stop moving after their short entrance",
    entryEnd.activeAnimations === 0 && entryEnd.readerOpacity === 1 && entryEnd.hintOpacity === 1 &&
    entryStill.activeAnimations === 0 && entryStill.readerTransform === entryEnd.readerTransform && entryStill.hintTransform === entryEnd.hintTransform,
    { reader: entryEnd.readerTransform, hint: entryEnd.hintTransform, active: entryStill.activeAnimations });
  await run(`S.msg.partial = true; renderReader(); S.msg.partial = false; renderReader();`);
  const rebuilt = await state();
  check("rebuilding the same mail after entrance does not replay either animation",
    rebuilt.activeAnimations === 0 && rebuilt.readerOpacity === 1 && rebuilt.hintOpacity === 1 && rebuilt.hintUntil === entryEnd.hintUntil,
    { active: rebuilt.activeAnimations, deadline: rebuilt.hintUntil });

  await installFixture("long");
  await open(100);
  const longBefore = await state();
  const longTarget = Math.min(longBefore.outer.total - longBefore.outer.height, longBefore.outer.top + longBefore.outer.height * 0.9);
  await pressSpace({ waitForMotion: false, delay: 40 });
  const longMiddle = await state();
  check("Space has a visible intermediate scroll frame before reaching its target",
    longMiddle.uid === 100 && longMiddle.scrollActive && longMiddle.outer.top > longBefore.outer.top && longMiddle.outer.top < longTarget,
    { top: longMiddle.outer.top, target: longTarget, active: longMiddle.scrollActive });
  await waitForReaderScroll();
  const longAfter = await state();
  check("Space scrolls a long plain mail without changing selection", longBefore.outer.total > longBefore.outer.height && longAfter.uid === 100 && longAfter.outer.top > longBefore.outer.top && longAfter.outer.top <= longBefore.outer.height * 0.9 + 1, { before: longBefore.outer, after: longAfter.outer });
  check("reader keyboard events are real trusted browser events", longAfter.lastKey?.trusted && longAfter.lastKey.key === " ", longAfter.lastKey);
  await run(`const outer = document.querySelector('.read-scroll'); outer.scrollTop = outer.scrollHeight - outer.clientHeight - outer.clientHeight * 0.45;`);
  await pressSpace({ waitForMotion: false, delay: 40 });
  const lastPageMiddle = await state();
  await pressSpace({ waitForMotion: false, delay: 0 });
  await pressSpace({ waitForMotion: false, delay: 0 });
  const repeatedSpace = await state();
  await waitForReaderScroll();
  const lastPageEnd = await state();
  check("additional Space presses during the final page animation keep the current mail",
    lastPageMiddle.scrollActive && lastPageMiddle.outer.top < lastPageMiddle.outer.total - lastPageMiddle.outer.height &&
    repeatedSpace.uid === 100 && lastPageEnd.uid === 100 &&
    Math.abs(lastPageEnd.outer.top - (lastPageEnd.outer.total - lastPageEnd.outer.height)) <= 1,
    { middle: lastPageMiddle.outer.top, repeatedUid: repeatedSpace.uid, final: lastPageEnd.outer });
  await pressSpace();
  check("a new Space after scrolling finishes chooses the later unread mail", (await state()).uid === 80);

  await installFixture("short");
  await open(100);
  const short = await state();
  await pressSpace();
  check("a short mail immediately advances past read mail to the next unread", short.outer.total <= short.outer.height + 1 && (await state()).uid === 80, short.outer);
  await pressSpace();
  check("without a later unread mail Space opens the adjacent row", (await state()).uid === 70);
  await pressSpace();
  const end = await run(`return { uid: S.sel?.uid, reader: !!document.querySelector('.mail-card'), toast: document.querySelector('#toast').textContent };`);
  check("Space at the final row preserves the current mail and reports the end", end.uid === 70 && end.reader && /没有下一封/.test(end.toast), end);

  await installFixture("iframe");
  await open(100);
  await waitFor(`document.querySelector('#mail-frame')?.contentDocument?.scrollingElement?.scrollHeight > 8000 && parseFloat(document.querySelector('#mail-frame').style.height) === 8000`, "overflowing mail iframe");
  await run(`
    const frame = document.querySelector('#mail-frame'), doc = frame.contentDocument;
    doc.addEventListener('keydown', e => { window.__readerLastKey = { key: e.key, trusted: e.isTrusted, source: 'iframe', tag: e.target.tagName }; }, true);
    doc.body.tabIndex = -1;
    frame.contentWindow.focus(); doc.body.focus({ preventScroll: true });
  `);
  let previous = await state(), nested = previous, safeSteps = true, count = 0;
  while (nested.inner.top <= 1 && count++ < 25) {
    await pressSpace();
    nested = await state();
    if (nested.uid !== 100 || !nested.inner) { safeSteps = false; break; }
    const delta = (nested.outer.top - previous.outer.top) + (nested.inner.top - previous.inner.top);
    safeSteps &&= delta > 0 && delta <= previous.outer.height * 0.9 + 2;
    previous = nested;
  }
  check("focused HTML iframe forwards real Space keydowns to the reader", nested.lastKey?.trusted && nested.lastKey.source === "iframe", nested.lastKey);
  check("over-8000px HTML scrolls outer then inner without skipping or changing mail", safeSteps && nested.uid === 100 && nested.inner?.top > 0 && nested.frameBottom <= nested.viewportBottom + 1, { steps: count, outer: nested.outer, inner: nested.inner });
  await run(`
    const outer = document.querySelector('.read-scroll'), inner = document.querySelector('#mail-frame').contentDocument.scrollingElement;
    outer.scrollTop = outer.scrollHeight; inner.scrollTop = 0;
  `);
  const partiallyVisible = await state();
  const visibleHeight = Math.max(0, Math.min(partiallyVisible.frameBottom, partiallyVisible.viewportBottom) - Math.max(partiallyVisible.frameTop, partiallyVisible.viewportTop));
  await pressSpace();
  const outerEnd = await state();
  check("at the outer bottom Space still reads remaining iframe content", outerEnd.uid === 100 && outerEnd.inner.top > 0, outerEnd.inner);
  check("a partly visible iframe advances by its visible area without skipping text", visibleHeight > 0 && visibleHeight < partiallyVisible.outer.height && outerEnd.inner.top <= visibleHeight * 0.9 + 1, { visibleHeight, innerStep: outerEnd.inner.top });
  await run(`const inner = document.querySelector('#mail-frame').contentDocument.scrollingElement; inner.scrollTop = inner.scrollHeight;`);
  await pressSpace();
  check("Space changes mail only after both scroll layers reach their end", (await state()).uid === 80);

  await installFixture("short");
  await open(100);
  await run(`S.searching = true; renderList(); document.querySelector('#q').focus();`);
  await pressSpace();
  const input = await run(`return { uid: S.sel?.uid, value: document.querySelector('#q').value, focus: document.activeElement.id, event: window.__readerLastKey };`);
  check("Space in a text input inserts text and preserves mail selection", input.uid === 100 && input.value === " " && input.focus === "q" && input.event.trusted, input);
  await run(`document.activeElement?.blur(); S.searching = false; S.query = ''; requestServerSearch(); render(); document.querySelector('#reader [data-action="star"]').focus();`);
  await pressSpace();
  const button = await run(`return { uid: S.sel?.uid, flagged: findMsg(S.sel).flagged, calls: window.__readerCalls.filter(c => c.command === 'execute_mail_operation' && c.args.request.action === 'flagged' && c.args.request.value === true).length, event: window.__readerLastKey };`);
  check("Space on a button keeps its native click behavior without navigating", button.uid === 100 && button.flagged && button.calls === 1 && button.event.tag === "BUTTON", button);

  await installFixture("short");
  const searching = await run(`
    const fixture = window.__readerFixture;
    fixture.searchPage = { items: fixture.summaries.slice(0, 3),
      coverage: [{ indexed: 5000, total: 5000, full: 3400, prefix: 1600 }] };
    openMailSearch();
    const q = document.querySelector('#q');
    const x = q.getBoundingClientRect().left;
    q.value = '31415';
    q.dispatchEvent(new Event('input', { bubbles: true }));
    return { busy: document.querySelector('#list').ariaBusy, inert: document.querySelector('#list .rows').inert,
      indicator: getComputedStyle(document.querySelector('.search-box .i')).animationName,
      shift: q.getBoundingClientRect().left - x };
  `);
  check("pending search uses the existing icon space", searching.busy === 'true' && searching.inert &&
    searching.indicator === 'spin' && searching.shift === 0, searching);
  await waitFor(`document.querySelector('.search-coverage')?.textContent.includes('3400')`, "initial search coverage");
  const searchRefresh = await run(`
    const row = document.querySelector('#list .row'), top = row.getBoundingClientRect().top;
    window.__readerFixture.firstRow = row;
    window.__readerFixture.searchPage.coverage[0].full++;
    requestServerSearch();
    renderList();
    const waitingTop = row.isConnected ? row.getBoundingClientRect().top : null;
    return { top, waitingTop };
  `);
  await waitFor(`document.querySelector('.search-coverage')?.textContent.includes('3401')`, "updated search coverage");
  const searchDone = await run(`
    const row = document.querySelector('#list .row');
    const result = { top: row.getBoundingClientRect().top, sameRow: row === window.__readerFixture.firstRow,
      focused: document.activeElement.id === 'q' };
    resetProductivityNavigation(); render();
    return result;
  `);
  check("background search preserves the first row while coverage changes",
    searchRefresh.top === searchRefresh.waitingTop && searchDone.top === searchRefresh.top && searchDone.sameRow && searchDone.focused,
    { searchRefresh, searchDone });

  await installFixture("short");
  await open(100);
  const firstHint = await state();
  const hintStyle = await run(`const hint = document.querySelector('.reader-hint'); return { pointer: getComputedStyle(hint).pointerEvents, focusable: hint.querySelectorAll('button,a,input,[tabindex]').length };`);
  check("opening mail shows one passive shortcut hint with all four labels", firstHint.hintCount === 1 && firstHint.hintOpacity === 1 && /Space.*E.*S.*R/.test(firstHint.hintText) && hintStyle.pointer === "none" && hintStyle.focusable === 0, { text: firstHint.hintText, style: hintStyle });
  await screenshot(screenshots[0]);
  await sleep(650);
  await open(90);
  const secondHint = await state();
  await run(`render(); render();`);
  const redrawHint = await state();
  check("switching mail replaces the hint and redraw does not restart its timer", secondHint.hintCount === 1 && secondHint.hintUntil > firstHint.hintUntil && redrawHint.hintCount === 1 && redrawHint.hintUntil === secondHint.hintUntil, { first: firstHint.hintUntil, second: secondHint.hintUntil, redraw: redrawHint.hintUntil });
  await sleep(Math.max(0, firstHint.hintUntil - Date.now() + 80));
  const afterOldTimer = await state();
  check("the old mail's timeout cannot remove the new mail's hint", afterOldTimer.hintCount === 1 && afterOldTimer.hintOpacity === 1, { now: afterOldTimer.now, deadline: secondHint.hintUntil });
  await sleep(Math.max(0, secondHint.hintUntil - Date.now() - 100));
  const beforeTimeout = await state();
  check("the new hint stays visible until nearly two seconds", beforeTimeout.hintCount === 1 && !beforeTimeout.hintHiding && beforeTimeout.hintOpacity === 1, { remaining: secondHint.hintUntil - beforeTimeout.now });
  await sleep(Math.max(0, secondHint.hintUntil - Date.now() + 35));
  const fading = await state();
  check("at two seconds the hint fades instead of disappearing instantly", fading.hintCount === 1 && fading.hintHiding && fading.hintOpacity > 0 && fading.hintOpacity < 1, { opacity: fading.hintOpacity, delay: fading.now - secondHint.hintUntil });
  await sleep(180);
  check("the faded hint is removed", (await state()).hintCount === 0);

  await send("Emulation.setDeviceMetricsOverride", { width: 852, height: 800, deviceScaleFactor: 1, mobile: false });
  await installFixture("short");
  await open(100);
  const narrow = await run(`
    const reader = document.querySelector('#reader'), hint = document.querySelector('.reader-hint');
    const r = reader.getBoundingClientRect(), h = hint.getBoundingClientRect();
    return { readerWidth: r.width, hintWidth: h.width, left: h.left - r.left, right: r.right - h.right,
      overflow: hint.scrollWidth - hint.clientWidth, text: hint.textContent };
  `);
  check("the hint fits a narrow reader without clipping or horizontal overflow", narrow.readerWidth <= 320 && narrow.left >= 0 && narrow.right >= 0 && narrow.overflow <= 1, narrow);
  await screenshot(screenshots[1]);
  await run(`S.folders.a1 = S.folders.a1.filter(f => !['archive','all'].includes(f.role)); S.msg.partial = true; renderReader();`);
  const narrowDisabled = await run(`
    const reader = document.querySelector('#reader'), hint = document.querySelector('.reader-hint');
    const r = reader.getBoundingClientRect(), children = [...hint.children].map(el => el.getBoundingClientRect()).filter(rect => rect.width > 0);
    return { readerWidth: r.width, overflow: hint.scrollWidth - hint.clientWidth, disabled: hint.querySelectorAll('.is-disabled').length,
      childrenFit: children.every(c => c.left >= r.left && c.right <= r.right), text: hint.textContent,
      keys: [...hint.querySelectorAll('kbd')].map(el => el.textContent) };
  `);
  check("unavailable archive and reply hints are hidden while Space and S fit the narrow reader",
    narrowDisabled.overflow <= 1 && narrowDisabled.childrenFit && narrowDisabled.disabled === 0 &&
    JSON.stringify(narrowDisabled.keys) === JSON.stringify(['Space', 'S']) && !/不可归档/.test(narrowDisabled.text), narrowDisabled);
  await screenshot(screenshots[2]);

  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await installFixture("long");
  const reducedEntry = await captureOpeningMotion(100);
  check("reduced motion shows the reader and hint without entrance animations or transitions",
    [reducedEntry.hint, reducedEntry.reader].every(item => item.opacity === 1 && item.animationName === "none" &&
      item.transitionDuration.split(",").every(duration => Number.parseFloat(duration) === 0) && item.animations.length === 0), reducedEntry);
  await waitFor(`S.sel?.uid === 100 && S.msg && !S.msg.partial`, "reduced-motion mail body");
  await run(`document.activeElement?.blur();`);
  const reducedBefore = await state();
  const reducedTarget = Math.min(reducedBefore.outer.total - reducedBefore.outer.height, reducedBefore.outer.top + reducedBefore.outer.height * 0.9);
  await pressSpace({ waitForMotion: false, delay: 0 });
  const reducedAfter = await state();
  check("reduced motion scrolls directly to the next page without an active animation",
    reducedAfter.uid === 100 && !reducedAfter.scrollActive && Math.abs(reducedAfter.outer.top - reducedTarget) <= 1,
    { top: reducedAfter.outer.top, target: reducedTarget, active: reducedAfter.scrollActive });
  await send("Emulation.setEmulatedMedia", { features: [] });
  await send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await installFixture("short");
  await run(`
    const template = window.__readerFixture.summaries[0];
    window.__historyMail = Array.from({ length: 3338 }, (_, i) => ({
      ...template, uid: 3338 - i, uidValidity: 1, receiveEpoch: 1,
      subject: '历史邮件 ' + (3338 - i), messageId: 'history-' + i + '@example.invalid',
      date: Date.now() - i * 60000, seen: true,
    }));
    window.__readerFixture.bodies[3338] = window.__readerFixture.bodies[100];
    window.__readerFixture.summaries = window.__historyMail.slice(0, 100);
    S.lists.set('a1|INBOX', window.__readerFixture.summaries);
    visibleListSnapshot.reset(); render();
  `);
  await open(3338);
  const historyBefore = await run(`
    const rows = document.querySelector('#list .rows'); rows.scrollTop = 66 * 5 + 11;
    window.__historyAnchor = currentList()[Math.floor(rows.scrollTop / 66)].uid;
    return { top: rows.scrollTop, uid: S.sel.uid };
  `);
  await run(`
    window.__readerFixture.summaries = window.__historyMail;
    onMailEvent({ type: 'listIndex', accountId: 'a1', folder: 'INBOX' });
  `);
  await waitFor(`!S.loading.has('a1|INBOX') && S.lists.get('a1|INBOX').length === 3338`, "historical index completion");
  const historyAfter = await run(`
    const rows = document.querySelector('#list .rows');
    return { length: currentList().length, pending: visibleListPending, banner: !!document.querySelector('.list-updates'),
      top: rows.scrollTop, anchor: currentList()[Math.floor(rows.scrollTop / 66)].uid, uid: S.sel.uid,
      expectedAnchor: window.__historyAnchor, domRows: rows.querySelectorAll('.row').length };
  `);
  check("historical index completion displays 3238 older mails without a new-mail banner or viewport jump",
    historyAfter.length === 3338 && historyAfter.pending === 0 && !historyAfter.banner &&
    historyAfter.top === historyBefore.top && historyAfter.anchor === historyAfter.expectedAnchor &&
    historyAfter.uid === historyBefore.uid && historyAfter.domRows < 100, historyAfter);
  // Every received summary has a full mock body, so banner clicks exercise the
  // real reader path and its normal read receipt instead of stopping at selection.
  const receiveBatch = async (entries) => run(`
    const template = window.__readerFixture.summaries[0];
    const body = window.__readerFixture.bodies[template.uid] || Object.values(window.__readerFixture.bodies)[0];
    const fresh = ${JSON.stringify(entries)}.map(({ uid, ...extra }, index) => ({
      ...template, uid, date: Date.now() + 1000 + index, subject: '新收到的邮件 ' + uid,
      messageId: uid + '@arrival.invalid', seen: false, ...extra,
    }));
    window.__readerFixture.summaries.unshift(...fresh);
    for (const mail of fresh) window.__readerFixture.bodies[mail.uid] = { ...body, subject: mail.subject,
      date: mail.date, messageId: mail.messageId, text: '新到邮件正文 ' + mail.uid };
    onMailEvent({ type: 'newMail', accountId: 'a1', messages: fresh });
    onMailEvent({ type: 'newMail', accountId: 'a1', messages: fresh });
    renderList(); renderList();
  `);
  const receive = (uid, extra = {}) => receiveBatch([{ uid, ...extra }]);
  const clickArrival = async () => pointerClick(await run(`
    const button = document.querySelector('[data-action="merge-list"]');
    if (!button) throw new Error('Missing new-mail notice');
    const rect = button.getBoundingClientRect();
    return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
  `));
  const arrivalState = async (uid) => run(`
    const rows = document.querySelector('#list .rows'), selected = document.querySelector('#list .row.sel');
    const row = document.querySelector('[data-open="a1|${uid}|INBOX"]');
    const viewport = rows.getBoundingClientRect(), rect = selected?.getBoundingClientRect();
    return { length: currentList().length, pending: visibleListPending,
      text: document.querySelector('.list-updates')?.textContent || '', top: rows.scrollTop,
      uid: S.sel?.uid, body: S.msg?.text, syncing: !!S.msg?.syncing, seen: S.lists.get('a1|INBOX').find(m => m.uid === ${uid})?.seen,
      active: document.activeElement?.dataset.open, selectedRow: selected?.dataset.open,
      arrivalRendered: !!row, selectedVisible: !!rect && rect.top >= viewport.top && rect.bottom <= viewport.bottom,
      focused: !!selected && document.activeElement === selected,
      anchor: currentList()[Math.floor(rows.scrollTop / ROW_H)]?.uid,
      reads: window.__readerCalls.filter(c => (c.command === 'get_message_ref' && !c.args.localOnly) ||
        (c.command === 'execute_mail_operation' && c.args.request.action === 'seen')).length };
  `);
  // Start far down the virtual list so receiving mail must reveal a new window.
  const away = await run(`
    const rows = document.querySelector('#list .rows'); rows.scrollTop = 200 * ROW_H + 11;
    updateListWindow();
    return { top: rows.scrollTop, anchor: currentList()[200].uid, uid: S.sel.uid,
      reads: window.__readerCalls.filter(c => c.command === 'get_message_ref' && !c.args.localOnly).length };
  `);
  await receive(3339);
  const beforeView = await arrivalState(3339);
  check("new mail appears at the top of the virtual list while preserving the current reader",
    beforeView.length === 3339 && beforeView.pending === 1 && beforeView.text === '收到 1 封新邮件 · 点击查看' &&
    beforeView.top === 0 && beforeView.anchor === 3339 && beforeView.uid === away.uid &&
    !beforeView.seen && beforeView.arrivalRendered && beforeView.reads === away.reads, beforeView);
  await clickArrival();
  await sleep(80);
  const afterView = await arrivalState(3339);
  check("clicking the notice opens the arrival and gives its visible row keyboard focus",
    afterView.length === 3339 && afterView.pending === 0 && !afterView.text && afterView.uid === 3339 &&
    afterView.body === '新到邮件正文 3339' && afterView.seen && afterView.arrivalRendered &&
    afterView.focused && afterView.active === 'a1|3339|INBOX' && afterView.selectedVisible &&
    afterView.reads > beforeView.reads, afterView);
  await screenshot(screenshots[5]);

  await receive(3340);
  await holdOnline(3340);
  await clickArrival();
  const openingArrival = await arrivalState(3340);
  check("arrival focus is applied immediately while its online body is still loading",
    openingArrival.uid === 3340 && openingArrival.syncing && openingArrival.focused && openingArrival.active === 'a1|3340|INBOX', openingArrival);
  await open(3339);
  await run(`document.querySelector('#list [data-action="list-menu"]').focus(); window.__readerOnlineGate.resolve();`);
  await sleep(80);
  const lateBody = await run(`return { uid: S.sel.uid, active: document.activeElement?.dataset.action, body: S.msg?.text };`);
  check("late completion of the arrival body cannot steal focus or reopen a mail the user left",
    lateBody.uid === 3339 && lateBody.active === 'list-menu' && lateBody.body === '新到邮件正文 3339', lateBody);

  // Reproduce reading and focusing an older row before three messages arrive
  // together. Keep the online body pending to expose late reader/focus resets.
  const batchAway = await run(`
    const old = currentList()[200];
    window.__readerFixture.bodies[old.uid] = { ...window.__readerFixture.bodies[3338],
      subject: old.subject, text: '正在阅读的旧邮件 ' + old.uid };
    const rows = document.querySelector('#list .rows'); rows.scrollTop = 200 * ROW_H;
    updateListWindow();
    const row = document.querySelector('[data-open="a1|' + old.uid + '|INBOX"]');
    const rect = row.getBoundingClientRect();
    return { uid: old.uid, x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
  `);
  await pointerClick({ x: batchAway.x, y: batchAway.y });
  await waitFor(`S.sel?.uid === ${batchAway.uid} && S.msg?.text === '正在阅读的旧邮件 ${batchAway.uid}' && !S.msg?.syncing`, "older selected mail body");
  await run(`document.querySelector('#list .row.sel').focus({ preventScroll: true });`);
  const batchBefore = await arrivalState(batchAway.uid);
  check("the batch fixture starts on a focused older read mail far down the list",
    batchBefore.uid === batchAway.uid && batchBefore.seen && batchBefore.focused && batchBefore.top > 100 * 66, batchBefore);
  await receiveBatch([{ uid: 3341 }, { uid: 3342 }, { uid: 3343 }]);
  const batchReceived = await arrivalState(3343);
  batchReceived.arrivals = await run(`return currentList().filter(m => [3341, 3342, 3343].includes(m.uid)).map(m => ({ uid: m.uid, seen: m.seen }));`);
  check("all three arrivals enter the list together while the current reader remains open",
    batchReceived.length === 3343 && batchReceived.pending === 3 &&
    batchReceived.text === '收到 3 封新邮件 · 点击查看' && batchReceived.uid === batchAway.uid &&
    batchReceived.top === 0 && batchReceived.arrivalRendered && batchReceived.reads === batchBefore.reads &&
    batchReceived.body === batchBefore.body && batchReceived.active !== 'a1|3343|INBOX' &&
    JSON.stringify(batchReceived.arrivals) === JSON.stringify([{ uid: 3343, seen: false }, { uid: 3342, seen: false }, { uid: 3341, seen: false }]), batchReceived);
  await holdOnline(3343);
  await clickArrival();
  const batchOpening = await arrivalState(3343);
  check("one notice click clears the entire batch and opens and focuses its newest row at the top",
    batchOpening.pending === 0 && !batchOpening.text && batchOpening.uid === 3343 && batchOpening.top === 0 &&
    batchOpening.focused && batchOpening.active === 'a1|3343|INBOX' && batchOpening.selectedVisible && batchOpening.syncing, batchOpening);
  await run(`window.__readerOnlineGate.resolve();`);
  await waitFor(`S.sel?.uid === 3343 && S.msg?.text === '新到邮件正文 3343' && !S.msg?.syncing`, "batch arrival online body");
  const batchLoaded = await arrivalState(3343);
  const batchUnread = await run(`return currentList().filter(m => [3341, 3342].includes(m.uid)).every(m => !m.seen);`);
  check("the completed batch stays at the newest mail with no old focus reset and other arrivals unread",
    batchLoaded.pending === 0 && !batchLoaded.text && batchLoaded.top === 0 && batchLoaded.focused &&
    batchLoaded.body === '新到邮件正文 3343' && batchLoaded.seen && batchUnread, batchLoaded);
  await screenshot(screenshots[6]);
  await receive(3344);
  const nextBatch = await arrivalState(3344);
  check("a later arrival creates a fresh notice after the earlier batch was acknowledged",
    nextBatch.pending === 1 && nextBatch.text === '收到 1 封新邮件 · 点击查看' && nextBatch.uid === 3343 &&
    nextBatch.arrivalRendered && !nextBatch.seen, nextBatch);

  // Real mouse wheel scrolling on a virtualized list (> VIRTUAL_MIN rows) must
  // stay pinned once wheel input stops — never self-scroll via CSS scroll anchoring.
  const wheelBox = await run(`
    const rows = document.querySelector('#list .rows');
    rows.scrollTop = 0;
    updateListWindow();
    const r = rows.getBoundingClientRect();
    return {
      virtual: !!rows.querySelector('.rows-window'),
      overflowAnchor: getComputedStyle(rows).overflowAnchor,
      x: Math.round(r.left + r.width / 2),
      y: Math.round(r.top + r.height / 2),
    };
  `);
  for (let i = 0; i < 5; i++) {
    await send("Input.dispatchMouseEvent", {
      type: "mouseWheel",
      x: wheelBox.x,
      y: wheelBox.y,
      deltaX: 0,
      deltaY: 120,
    });
    await sleep(40);
  }
  const readWheelMetrics = () => run(`
    const rows = document.querySelector('#list .rows');
    const win = rows.querySelector('.rows-window');
    const rowsRect = rows.getBoundingClientRect();
    const winRect = win.getBoundingClientRect();
    return {
      top: Math.round(rows.scrollTop),
      winStart: listWindow?.start ?? -1,
      topHeight: rows.querySelector('.rows-top')?.style.height || '',
      coversViewport: winRect.top <= rowsRect.top + 8 && winRect.bottom >= rowsRect.bottom - 8,
    };
  `);
  const afterDown = await readWheelMetrics();
  await sleep(450);
  const settledDown = await readWheelMetrics();
  check("virtual list wheel scrolling downward settles without scroll-anchoring runaway or blank gap",
    wheelBox.virtual && wheelBox.overflowAnchor === 'none' &&
    afterDown.winStart > 0 && settledDown.winStart > 0 &&
    Math.abs(settledDown.top - afterDown.top) <= 2 &&
    settledDown.top >= 450 && settledDown.top <= 750 &&
    settledDown.coversViewport, { wheelBox, afterDown, settledDown });

  for (let i = 0; i < 3; i++) {
    await send("Input.dispatchMouseEvent", {
      type: "mouseWheel",
      x: wheelBox.x,
      y: wheelBox.y,
      deltaX: 0,
      deltaY: -120,
    });
    await sleep(40);
  }
  const afterUp = await readWheelMetrics();
  await sleep(350);
  const settledUp = await readWheelMetrics();
  check("virtual list wheel scrolling upward also settles cleanly without drift",
    settledUp.top < settledDown.top &&
    Math.abs(settledUp.top - afterUp.top) <= 2 &&
    settledUp.coversViewport, { afterUp, settledUp });

  await installFixture("short");
  await open(100);
  await receive(101);
  const atTop = await arrivalState(101);
  check("an arrival appears at the top immediately without scrolling or replacing the open body",
    atTop.length === 5 && atTop.top === 0 && atTop.uid === 100 && !atTop.seen && atTop.arrivalRendered &&
    atTop.pending === 1 && atTop.text === '收到 1 封新邮件 · 点击查看', atTop);

  await installFixture("short");
  await run(`
    for (const mail of window.__readerFixture.summaries) mail.messageId = mail.uid + '@conversation.invalid';
    S.lists.set('a1|INBOX', structuredClone(window.__readerFixture.summaries));
    S.threads = true; visibleListSnapshot.reset(); render();
  `);
  await open(100);
  // A delayed delivery can sort behind a newer member of its conversation.
  // The notice must open this actual received identity, not g.latest.
  await receive(60, { date: Date.now() - 3600000, inReplyTo: '100@conversation.invalid', subject: 'Re: 阅读快捷键 · 验证邮件' });
  const threadBefore = await run(`
    const group = listGroups().find(g => g.items.some(m => m.uid === 60));
    return { latest: group?.latest.uid, count: group?.count, uid: S.sel?.uid, pending: visibleListPending };
  `);
  check("a delayed reply is already included in its conversation without replacing the open mail",
    threadBefore.latest === 100 && threadBefore.count === 2 && threadBefore.uid === 100 && threadBefore.pending === 1, threadBefore);
  await clickArrival();
  await sleep(80);
  const threadAfter = await arrivalState(60);
  check("the notice opens the actual delayed reply and focuses its conversation representative",
    threadAfter.uid === 60 && threadAfter.body === '新到邮件正文 60' && threadAfter.seen &&
    threadAfter.selectedRow === 'a1|100|INBOX' && threadAfter.focused && threadAfter.selectedVisible &&
    threadAfter.pending === 0 && !threadAfter.text, threadAfter);
  // List row click jitter regression checks (real mouse hover + click):
  // Hovering and clicking read rows, unread rows (through readMarked + unreadMeta
  // decrement), partially-clipped bottom rows, and virtualized 200-row lists must
  // preserve exact DOM node identity, 0px scrollTop/rect shift, and unbroken :hover/.row-actions.
  await installFixture("short");
  await run(`
    S.live.a1 = { state: 'online', unread: 2 };
    S.folders.a1 = [
      { path: 'INBOX', name: '收件箱', role: 'inbox' },
      { path: 'Archive', name: '归档', role: 'archive' },
      { path: 'Trash', name: '已删除', role: 'trash' },
    ];
    render();
    window.__jitterProbe = {
      start(openKey) {
        const list = document.querySelector('#list');
        const rowsEl = document.querySelector('#list .rows');
        const rowEl = document.querySelector(\`#list .rows .row[data-open="\${openKey}"]\`);
        const mailRowEl = rowEl?.closest('.mail-row');
        const actionsEl = rowEl?.querySelector('.row-actions');
        const seenBtnEl = actionsEl?.querySelector('[data-row-action="toggle-seen"]');
        const before = {
          scrollTop: rowsEl?.scrollTop ?? 0,
          top: rowEl ? Math.round(rowEl.getBoundingClientRect().top * 100) / 100 : null,
          hovered: !!mailRowEl?.matches(':hover'),
          unreadMeta: document.querySelector('#list .list-unread-meta')?.textContent || '',
        };
        let rowsReplaced = 0, rowReplaced = 0, actionsReplaced = 0;
        let curRows = rowsEl, curRow = rowEl, curActions = actionsEl;
        const frames = [];
        const mo = new MutationObserver(() => {
          const nr = document.querySelector('#list .rows');
          if (nr && nr !== curRows) { rowsReplaced++; curRows = nr; }
          const nRow = document.querySelector(\`#list .rows .row[data-open="\${openKey}"]\`);
          if (nRow && nRow !== curRow) { rowReplaced++; curRow = nRow; }
          const nAct = nRow?.querySelector('.row-actions');
          if (nAct !== curActions) { actionsReplaced++; curActions = nAct; }
        });
        mo.observe(list, { childList: true, subtree: true, attributes: true });
        let running = true;
        const sample = () => {
          const rEl = document.querySelector(\`#list .rows .row[data-open="\${openKey}"]\`);
          const mrEl = rEl?.closest('.mail-row');
          const aEl = rEl?.querySelector('.row-actions');
          const l1 = rEl?.querySelector('.l1');
          const dt = rEl?.querySelector('.date');
          const rs = document.querySelector('#list .rows');
          frames.push({
            sameRows: rs === rowsEl,
            sameRow: rEl === rowEl,
            sameActions: aEl === actionsEl,
            sameSeenBtn: aEl?.querySelector('[data-row-action="toggle-seen"]') === seenBtnEl,
            scrollTop: rs?.scrollTop ?? 0,
            top: rEl ? Math.round(rEl.getBoundingClientRect().top * 100) / 100 : null,
            hovered: !!mrEl?.matches(':hover'),
            l1PadRight: l1 ? getComputedStyle(l1).paddingRight : null,
            dateOpacity: dt ? Number(getComputedStyle(dt).opacity) : null,
            actionsOpacity: aEl ? Number(getComputedStyle(aEl).opacity) : null,
            actionsTransform: aEl ? getComputedStyle(aEl).transform : null,
            unread: !!rEl?.classList.contains('unread'),
            sel: !!rEl?.classList.contains('sel'),
            unreadMeta: document.querySelector('#list .list-unread-meta')?.textContent || '',
          });
          if (running) requestAnimationFrame(sample);
        };
        requestAnimationFrame(sample);
        window.__jitterProbe.stop = () => {
          running = false;
          mo.disconnect();
          const last = frames.at(-1) || {};
          return {
            before,
            rowsReplaced,
            rowReplaced,
            actionsReplaced,
            sameRowsEl: frames.length > 0 && frames.every((f) => f.sameRows),
            sameRowNode: frames.length > 0 && frames.every((f) => f.sameRow),
            sameActionsNode: frames.length > 0 && frames.every((f) => f.sameActions),
            sameSeenBtn: frames.length > 0 && frames.every((f) => f.sameSeenBtn),
            hoverDropped: frames.some((f) => !f.hovered),
            minActionsOpacity: Math.min(...frames.map((f) => f.actionsOpacity ?? 0)),
            padDropped: frames.some((f) => f.l1PadRight !== '120px'),
            dateFlashed: frames.some((f) => (f.dateOpacity ?? 1) > 0.01),
            transforms: [...new Set(frames.map((f) => f.actionsTransform))],
            scrollDelta: Math.abs((last.scrollTop ?? 0) - before.scrollTop),
            rectTopDelta: Math.abs((last.top ?? before.top) - before.top),
            afterSel: !!last.sel,
            afterUnread: !!last.unread,
            afterUnreadMeta: last.unreadMeta || '',
          };
        };
        return before;
      },
    };
  `);

  const hoverAndClickRow = async (openKey, customPoint = null) => {
    const pt = customPoint || await run(`
      const r = document.querySelector(\`#list .rows .row[data-open="\${${JSON.stringify(openKey)}}"]\`);
      const b = r.getBoundingClientRect();
      return { x: Math.round(b.left + Math.min(b.width / 2, 80)), y: Math.round(b.top + b.height / 2) };
    `);
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: pt.x, y: pt.y, button: "none", buttons: 0 });
    await sleep(220);
    await run(`window.__jitterProbe.start(${JSON.stringify(openKey)});`);
    await send("Input.dispatchMouseEvent", { type: "mousePressed", x: pt.x, y: pt.y, button: "left", buttons: 1, clickCount: 1 });
    await send("Input.dispatchMouseEvent", { type: "mouseReleased", x: pt.x, y: pt.y, button: "left", buttons: 0, clickCount: 1 });
    await sleep(320);
    return run(`return window.__jitterProbe.stop();`);
  };

  // 1) Hover & click READ row (uid 90)
  const readClick = await hoverAndClickRow("a1|90|INBOX");
  check("clicking a hovered read row patches in place with 0px shift and unbroken hover/row-actions",
    readClick.sameRowsEl && readClick.sameRowNode && readClick.sameActionsNode && readClick.sameSeenBtn &&
    readClick.rowsReplaced === 0 && readClick.rowReplaced === 0 && readClick.actionsReplaced === 0 &&
    !readClick.hoverDropped && readClick.minActionsOpacity >= 0.99 && !readClick.padDropped && !readClick.dateFlashed &&
    readClick.transforms.length === 1 && readClick.scrollDelta === 0 && readClick.rectTopDelta === 0 && readClick.afterSel,
    readClick);

  // 2) Hover & click UNREAD row (uid 80) through online seen transition + unreadMeta decrement
  const unreadClick = await hoverAndClickRow("a1|80|INBOX");
  check("clicking a hovered unread row survives readMarked + unreadMeta update with 0px shift and unbroken hover/row-actions",
    unreadClick.sameRowsEl && unreadClick.sameRowNode && unreadClick.sameActionsNode && unreadClick.sameSeenBtn &&
    unreadClick.rowsReplaced === 0 && unreadClick.rowReplaced === 0 && unreadClick.actionsReplaced === 0 &&
    !unreadClick.hoverDropped && unreadClick.minActionsOpacity >= 0.99 && !unreadClick.padDropped && !unreadClick.dateFlashed &&
    unreadClick.transforms.length === 1 && unreadClick.scrollDelta === 0 && unreadClick.rectTopDelta === 0 &&
    unreadClick.afterSel && !unreadClick.afterUnread && unreadClick.before.unreadMeta === '2 未读' && unreadClick.afterUnreadMeta === '1 未读',
    unreadClick);

  // 3) Clicking a partially-clipped bottom row must not yank scrollTop or shift row rect
  const clipSetup = await run(`
    const base = window.__readerFixture.summaries.slice();
    const extra = Array.from({ length: 30 }, (_, idx) => ({
      accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 1, uid: 5000 + idx,
      fromName: '长列表发件人 ' + idx, fromAddr: 'clip' + idx + '@example.invalid',
      to: '我', subject: '截断行验证 ' + idx, date: Date.now() - (idx + 10) * 60000,
      seen: true, flagged: false, attachment: false, recipients: ['jarvis@gmail.com'],
    }));
    for (const m of extra) {
      window.__readerFixture.bodies[m.uid] = { ...window.__readerFixture.bodies[100], subject: m.subject, text: '正文 ' + m.uid };
    }
    S.lists.set('a1|INBOX', [...base, ...extra]);
    renderList();
    const rows = document.querySelector('#list .rows');
    rows.scrollTop = 20;
    const rowsRect = rows.getBoundingClientRect();
    const clipped = [...document.querySelectorAll('#list .rows .row[data-open]')].find((r) => {
      const b = r.getBoundingClientRect();
      return b.top < rowsRect.bottom - 10 && b.bottom > rowsRect.bottom + 8;
    });
    if (!clipped) return null;
    const b = clipped.getBoundingClientRect();
    return { openKey: clipped.dataset.open, x: Math.round(b.left + 80), y: Math.round(Math.min(b.top + 15, rowsRect.bottom - 5)) };
  `);
  const clipClick = clipSetup ? await hoverAndClickRow(clipSetup.openKey, { x: clipSetup.x, y: clipSetup.y }) : null;
  check("clicking a partially-clipped bottom row preserves exact scrollTop, rect, and DOM node identity",
    !!clipClick && clipClick.sameRowsEl && clipClick.sameRowNode &&
    clipClick.rowsReplaced === 0 && clipClick.rowReplaced === 0 &&
    clipClick.scrollDelta === 0 && clipClick.rectTopDelta === 0 && clipClick.afterSel,
    { clipSetup, clipClick });

  // 4) Virtualized >120-row list click also patches in place with 0px shift and unbroken hover
  const virtOpenKey = await run(`
    const many = Array.from({ length: 200 }, (_, idx) => ({
      accountId: 'a1', receiveEpoch: 1, folder: 'INBOX', uidValidity: 1, uid: 6000 + idx,
      fromName: '虚拟行发件人 ' + idx, fromAddr: 'virt' + idx + '@example.invalid',
      to: '我', subject: '虚拟列表零抖动 ' + idx, date: Date.now() - (idx + 20) * 60000,
      seen: true, flagged: false, attachment: false, recipients: ['jarvis@gmail.com'],
    }));
    for (const m of many) {
      window.__readerFixture.bodies[m.uid] = { ...window.__readerFixture.bodies[100], subject: m.subject, text: '正文 ' + m.uid };
    }
    S.lists.set('a1|INBOX', many);
    renderList();
    const rows = document.querySelector('#list .rows');
    rows.scrollTop = 66 * 80;
    updateListWindow();
    const rowsRect = rows.getBoundingClientRect();
    const mid = [...document.querySelectorAll('#list .rows .row[data-open]')].find((r) => {
      const b = r.getBoundingClientRect();
      return b.top > rowsRect.top + 80 && b.bottom < rowsRect.bottom - 80;
    });
    return mid?.dataset.open || null;
  `);
  const virtClick = virtOpenKey ? await hoverAndClickRow(virtOpenKey) : null;
  check("clicking a hovered row in a virtualized 200-row list preserves DOM nodes, 0px shift, and hover/row-actions",
    !!virtClick && virtClick.sameRowsEl && virtClick.sameRowNode && virtClick.sameActionsNode &&
    virtClick.rowsReplaced === 0 && virtClick.rowReplaced === 0 && virtClick.actionsReplaced === 0 &&
    !virtClick.hoverDropped && virtClick.minActionsOpacity >= 0.99 && !virtClick.padDropped && !virtClick.dateFlashed &&
    virtClick.transforms.length === 1 && virtClick.scrollDelta === 0 && virtClick.rectTopDelta === 0 && virtClick.afterSel,
    { virtOpenKey, virtClick });

  await installFixture("short");
  const regroup = await run(`
    const seed = currentList()[0];
    const items = Array.from({ length: 200 }, (_, i) => ({
      ...seed, uid: i + 9000, date: seed.date - i * 10000, subject: 'Unique ' + i, messageId: 'id' + i,
    }));
    S.threads = true;
    const measure = messages => {
      S.lists.set('a1|INBOX', messages);
      renderList();
      const bottom = document.querySelector('.rows-bottom').offsetHeight;
      return { count: listWindow.units.length, bottom, expected: (listWindow.units.length - listWindow.end) * ROW_H };
    };
    const before = measure(items);
    const grouped = measure(items.map((m, i) => i < 150 ? m : {
      ...m, uid: m.uid + 9000, inReplyTo: 'id149', subject: 'Re: Unique 149',
    }));
    return [before, grouped, measure(items)];
  `);
  check("virtual spacers follow conversation count when mail count and visible rows stay unchanged",
    regroup.map(r => r.count).join() === "200,150,200" && regroup.every(r => r.bottom === r.expected), regroup);

  // Only replace the native IPC boundary. Use the actual frame, reader state,
  // search, cache and reply/forward builders in the existing offline fixture.
  await installFixture("short");
  await run(`
    window.__appleMock = { calls: [] };
    window.MailBeaconPlatform.isMac = true;
    await initReaderTranslation();
    viewCache.clear();
    Object.assign(__readerFixture.bodies[100], {
      subject: 'Receipt', text: 'Please confirm', hasRemote: true,
      html: '<table><tr><td>Please confirm</td><td><a href="https://example.org">Open</a></td></tr></table>' +
        '<code>SECRET</code><p hidden>HIDDEN</p><p style="display:none">INVISIBLE</p>' +
        '<p translate="NO"><b>NO_TRANSLATE</b></p><p aria-hidden="true">SHOULD_SKIP</p>' +
        '<p id="otp">Your code is <code>AB1234</code></p><p id="literal">Press <kbd>Enter</kbd> on <span translate="no">MyApp</span></p>' +
        '<p id="inline">Read <a href="https://example.org/help">more</a> here.<br>Thank you</p>' +
        '<div style="font-size:0"><p style="font-size:14px">Later part</p></div><img src="https://example.org/private.png">',
    });
    Object.assign(__readerFixture.bodies[90], { subject: 'Follow up', text: 'Please confirm by Monday.\\n\\nRead https://example.org/help now.\\nThank you' });
  `);
  await open(100);
  await waitFor(`document.querySelector('.translation-bar button') && document.querySelector('#mail-frame')?._fitDoc`, "Apple translation offer");
  check("detection alone never translates", await run(`return !__appleMock.calls.length;`));
  const translateButton = async () => run(`document.querySelector('.translation-bar button').click();`);
  await translateButton();
  await waitFor(`document.querySelector('.translation-bar [aria-pressed=true]')`, "translated controls");
  check("translations keep original frame, links, blocked images and draft sources", await run(`
    const doc = document.querySelector('#mail-frame').contentDocument;
    const request = __appleMock.calls[0];
    window.__translatedFrame = doc;
    return request.source === 'en' && request.texts.join('|') === 'Receipt|Please confirm|Open|Your code is|Press|on|Read|more|here.|Thank you|Later part' &&
      !/SECRET|HIDDEN|INVISIBLE|NO_TRANSLATE|SHOULD_SKIP|AB1234|Enter|MyApp/.test(__appleMock.sample) &&
      doc.querySelector('[translate]').textContent === 'NO_TRANSLATE' &&
      doc.querySelector('td').textContent === '译<Please confirm>' &&
      doc.querySelector('a').textContent === '译<Open>' && !doc.querySelector('a open') &&
      doc.querySelector('a').getAttribute('href') === 'https://example.org' &&
      doc.querySelector('img').getAttribute('src') === 'https://example.org/private.png' &&
      !!document.querySelector('[data-remote-img-bar]') &&
      document.querySelector('.subject-line h2').textContent === '译<Receipt>' &&
      S.msg.subject === 'Receipt' && draftFor('reply').quote.html === __readerFixture.bodies[100].html &&
      draftFor('forward').quote.text === 'Please confirm';
  `));
  check("bilingual HTML groups inline links with their paragraph and respects line breaks", await run(`
    const doc = document.querySelector('#mail-frame').contentDocument;
    const p = doc.querySelector('#inline'), link = p.querySelector('a');
    const modes = document.querySelectorAll('.translation-bar button');
    modes[0].click();
    const original = p.innerHTML;
    modes[2].click();
    const ok = p.textContent === 'Read more here.译<Read> 译<more> 译<here.>Thank you译<Thank you>'
      && p.querySelectorAll('br').length === 3 && !link.querySelector('br')
      && link.textContent === 'more' && p.querySelector('a') === link;
    modes[0].click();
    const restored = p.innerHTML === original;
    modes[1].click();
    return ok && restored;
  `));
  check("bilingual lines keep visible codes and translation opt-outs in their original positions", await run(`
    const doc = document.querySelector('#mail-frame').contentDocument;
    const modes = document.querySelectorAll('.translation-bar button');
    modes[2].click();
    const otp = doc.querySelector('#otp'), literal = doc.querySelector('#literal');
    const ok = otp.textContent === 'Your code is AB1234译<Your code is> AB1234' &&
      literal.textContent === 'Press Enter on MyApp译<Press> Enter 译<on> MyApp' &&
      !doc.querySelector('#otp code br, #literal [translate] br, #literal kbd br');
    modes[0].click();
    return ok && otp.textContent === 'Your code is AB1234' && literal.textContent === 'Press Enter on MyApp';
  `));
  check("search highlights, reader redraw and bilingual toggle restore the exact original", await run(`
    S.query = 'confirm'; highlightReaderSearch();
    document.querySelector('#reader').dataset.sig = '';
    renderReader();
    const doc = document.querySelector('#mail-frame').contentDocument;
    const modes = () => document.querySelectorAll('.translation-bar button');
    modes()[2].click();
    const both = doc.querySelector('td').textContent === 'Please confirm译<Please confirm>';
    modes()[0].click();
    const ok = both && doc === __translatedFrame && doc.querySelector('td').textContent === 'Please confirm'
      && !!doc.querySelector('td mark') && document.querySelector('.subject-line h2').textContent === 'Receipt';
    S.query = ''; highlightReaderSearch();
    return ok;
  `));
  await open(90);
  await waitFor(`document.querySelector('.translation-bar button')`, "plain text translation");
  await run(`__appleMock.fail = true;`);
  await translateButton();
  await waitFor(`document.querySelector('.translation-bar.is-error')`, "translation retry");
  check("failed translation keeps readable original", await run(`return document.querySelector('.mail-body .plain').textContent === S.msg.text;`));
  await run(`__appleMock.fail = false; __appleMock.slow = true;`);
  await translateButton();
  await open(100);
  await run(`__appleMock.resolve(); __appleMock.slow = false;`);
  await waitFor(`document.querySelector('.translation-bar button')`, "reopened HTML mail");
  check("switching messages cancels the previous request and ignores its late result", await run(`
    return __appleMock.cancelled === __appleMock.calls[2].requestId &&
      document.querySelector('.subject-line h2').textContent === 'Receipt';
  `));
  await translateButton();
  check("same message reuses bounded in-memory translations", await run(`
    return __appleMock.calls.length === 3 && document.querySelector('.subject-line h2').textContent === '译<Receipt>';
  `));
  await open(80);
  await sleep(280);
  check("Chinese mail has no automatic prompt", await run(`return !document.querySelector('.translation-bar');`));

  await run(`
    __appleMock.detectionError = true;
    __appleMock.sample = null;
    const row = __readerFixture.summaries.find(m => m.uid === 90);
    await previewAttachmentCenterMailNow(row, window.MailBeaconSearch.source(row));
  `);
  await waitFor(`__appleMock.sample && document.querySelector('.translation-shortcut')`, "offline translation shortcut after detection error");
  check("attachment preview translates without enabling server operations", await run(`
    const disabled = document.querySelector('[data-action="msg-menu"]').disabled;
    __appleMock.slow = true;
    __appleMock.resolve = null;
    document.querySelector('.translation-shortcut').click();
    return disabled && S.msg.localOnly && __appleMock.calls.at(-1).source === 'und' && !!__appleMock.resolve;
  `));
  await run(`
    onBodyCacheCleared({ accountId: 'a1', receiveEpoch: 1 });
    __appleMock.slow = false;
    __appleMock.resolve();
  `);
  await waitFor(`document.querySelector('.translation-bar [aria-pressed=true]')`, "current translation still displayed after cache clear");
  check("plain bilingual pairs each line, with original URL nodes and blank lines preserved", await run(`
    const plain = document.querySelector('.mail-body .plain');
    const link = plain.querySelector('a');
    const modes = document.querySelectorAll('.translation-bar button');
    modes[0].click();
    const original = plain.innerHTML;
    modes[2].click();
    const text = plain.textContent;
    const ok = text === 'Please confirm by Monday.译<Please confirm by Monday.>\\n\\nRead https://example.org/help now.译<Read> https://example.org/help 译<now.>\\nThank you译<Thank you>'
      && plain.querySelectorAll('br').length === 3 && plain.querySelector('a') === link;
    modes[0].click();
    return ok && plain.innerHTML === original && plain.textContent === S.msg.text && plain.querySelector('a') === link;
  `));
  check("a response arriving after a cache clear cannot repopulate its entry", await run(`
    const before = __appleMock.calls.length;
    const row = __readerFixture.summaries.find(m => m.uid === 90);
    await previewAttachmentCenterMailNow(row, window.MailBeaconSearch.source(row));
    document.querySelector('.translation-shortcut').click();
    return __appleMock.calls.length === before + 1 && document.querySelector('[data-action="msg-menu"]').disabled;
  `));

  console.log(`Screenshots: ${screenshots.join(", ")}`);
} catch (error) {
  check("browser test completed", false, error.stack || String(error));
} finally {
  await cleanup();
}

const passed = results.filter((result) => result.ok).length;
console.log(`\n${passed}/${results.length} reader browser checks passed; test Chrome closed.`);
if (passed !== results.length) process.exitCode = 1;
