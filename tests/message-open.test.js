const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

// 读信：大邮件不排在摘要后面，先出文字，下载有进度
function app(invoke) {
  const calls = [];
  const source = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  const context = vm.createContext({
    window: { MailBeaconSearch: require('../ui/mail-search.js'), MailBeaconSelection: require('../ui/mail-selection.js'), MailBeaconOperations: require('../ui/mail-operations.js'), MailBeaconViews: require('../ui/views.js'), MailBeaconPrefs: require('../ui/prefs.js'), MailBeaconBodyCache: require('../ui/body-cache.js'), MailBeaconRules: require('../ui/rules.js'), MailBeaconThreads: require('../ui/threads.js'), MailBeaconExtras: require('../ui/compose-extras.js'), __TAURI__: { core: { invoke: async (cmd, input) => { if (cmd === 'get_message_ref') { if (input.localOnly) throw new Error('No local body in this fixture'); calls.push({ cmd: 'get_message', input: input.source }); const message = await invoke('get_message', input.source); return { message, source: input.source, localOnly: false, readMarked: false }; } calls.push({ cmd, input }); return invoke(cmd, input); } }, event: { listen: async () => {} } } },
    document: {
      activeElement: null,
      querySelector: () => null,
      querySelectorAll: () => [],
      addEventListener: () => {},
    },
    console, setTimeout, clearTimeout,
  });
  const beforeBoot = source.slice(0, source.indexOf('(async function boot()'));
  vm.runInContext(`${beforeBoot}
    const shown = [];
    renderList = () => {};
    render = () => shown.push(S.msg && { subject: S.msg.subject, partial: !!S.msg.partial });
    renderReader = render;
    globalThis.api = { S, openMessage, loadPreviews, onMailEvent, progressText, draftFor, shown };
  `, context);
  context.api.S.accounts = [{ id: 'a', email: 'a@example.com', receiveEpoch: 1, receiveProtocol: 'imap' }];
  return { ...context.api, calls };
}

function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

const tick = () => new Promise((r) => setTimeout(r, 0));
const msgs = (n) => Array.from({ length: n }, (_, i) => ({ uid: i + 1 }));
const sel = { accountId: 'a', folder: 'INBOX', uid: 7, receiveEpoch: 1, uidValidity: 1 };

test('local folders and POP3 open after account repair and ignore bodies from an earlier connection', async () => {
  for (const folder of ['__local_drafts', '__outbox', 'INBOX']) {
    const pending = deferred();
    const mail = app(async cmd => cmd === 'get_message' ? pending.promise : null);
    const acct = mail.S.accounts[0];
    acct.receiveEpoch = 2;
    if (folder === 'INBOX') acct.receiveProtocol = 'pop3';
    const row = { accountId: 'a', folder, uid: 7, receiveEpoch: 2, uidValidity: 0, seen: true };
    mail.S.lists.set('a|' + folder, [row]);
    const selection = { accountId: 'a', folder, uid: 7 };
    const opening = mail.openMessage(selection);
    await tick();
    acct.receiveEpoch = 3;
    pending.resolve({ subject: '正文' });
    await opening;
    assert.equal(mail.S.msg, null, folder);
    mail.S.lists.set('a|' + folder, [{ ...row, receiveEpoch: 3 }]);
    await mail.openMessage(selection);
    assert.equal(mail.S.msg?.subject, '正文', folder);
  }
});

test('previews are fetched in batches of 20', async () => {
  const mail = app(async (cmd, { uids }) => (cmd === 'get_previews' ? uids.map((uid) => ({ uid, text: `p${uid}` })) : null));
  await mail.loadPreviews('a', 'INBOX', msgs(50));
  assert.deepEqual(mail.calls.filter((c) => c.cmd === 'get_previews').map((c) => c.input.uids.length), [20, 20, 10]);
});

test('preview batches carry one exact receive and mailbox generation and ignore mixed old identities', async () => {
  const mail = app(async (cmd, { uids }) => uids.map(uid => ({ uid, text: `p${uid}` })));
  mail.S.mailboxGenerations.set('a|INBOX', 8);
  await mail.loadPreviews('a', 'INBOX', [
    { ...sel, uid: 4, uidValidity: 7 }, { ...sel, uid: 5, uidValidity: 8 }, { ...sel, uid: 6, uidValidity: 8, receiveEpoch: 2 },
  ]);
  assert.equal(mail.calls.length, 1);
  assert.equal(mail.calls[0].input.receiveEpoch, 1);
  assert.equal(mail.calls[0].input.uidValidity, 8);
  assert.deepEqual([...mail.calls[0].input.uids], [5]);
  assert.equal(mail.S.previews.get('a|INBOX|5|1|8'), 'p5');
  assert.equal(mail.S.previews.has('a|INBOX|4|1|7'), false);
});

test('previews wait while a message is downloading', async () => {
  const body = deferred();
  const mail = app(async (cmd, input) => {
    if (cmd === 'get_message') return body.promise;
    if (cmd === 'get_previews') return input.uids.map((uid) => ({ uid, text: '' }));
    return null;
  });
  mail.S.lists.set('a|INBOX', [{ accountId: 'a', folder: 'INBOX', uid: 7, seen: true }]);
  const opened = mail.openMessage(sel);
  await tick();
  const previews = mail.loadPreviews('a', 'INBOX', msgs(30));
  await tick();
  assert.equal(mail.calls.filter((c) => c.cmd === 'get_previews').length, 0, '读信时摘要先让路');
  body.resolve({ subject: '通知' });
  await opened;
  await previews;
  assert.equal(mail.calls.filter((c) => c.cmd === 'get_previews').length, 2);
});

test('another account keeps loading previews while a message downloads', async () => {
  const body = deferred();
  const mail = app(async (cmd, input) => {
    if (cmd === 'get_message') return body.promise;
    if (cmd === 'get_previews') return input.uids.map((uid) => ({ uid, text: '' }));
    return null;
  });
  const opened = mail.openMessage(sel);
  await tick();
  await mail.loadPreviews('b', 'INBOX', msgs(5));
  assert.equal(mail.calls.filter((c) => c.cmd === 'get_previews').length, 1, '别的账号走自己的连接');
  body.resolve({ subject: 'x' });
  await opened;
});

test('a slow download holds previews back for a few seconds at most', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const mail = app(async (cmd, input) => {
    if (cmd === 'get_message') return new Promise(() => {}); // 一直下不完
    if (cmd === 'get_previews') return input.uids.map((uid) => ({ uid, text: '' }));
    return null;
  });
  mail.openMessage(sel);
  await Promise.resolve();
  const previews = mail.loadPreviews('a', 'INBOX', msgs(5));
  for (let i = 0; i < 5; i++) await Promise.resolve();
  assert.equal(mail.calls.filter((c) => c.cmd === 'get_previews').length, 0);
  t.mock.timers.tick(5000);
  await previews;
  assert.equal(mail.calls.filter((c) => c.cmd === 'get_previews').length, 1);
});

function withList(mail) {
  Object.assign(mail.S, { accounts: [{ id: 'a', email: 'a@example.com' }], acct: 'a', folder: 'INBOX' });
  mail.S.lists.set('a|INBOX', [9, 7, 5].map((uid) => ({ accountId: 'a', folder: 'INBOX', uid, receiveEpoch: 1, uidValidity: 1, date: uid, seen: true })));
}

test('after a message opens, the next one in the list is prefetched', async () => {
  const mail = app(async (cmd) => (cmd === 'get_message' ? { subject: 'x' } : false));
  withList(mail);
  await mail.openMessage(sel);
  await tick();
  assert.deepEqual(mail.calls.filter((c) => c.cmd === 'prefetch_message').map((c) => ({ ...c.input })), [{ accountId: 'a', folder: 'INBOX', uid: 5 }]);
});

test('nothing is prefetched for a message the user already left', async () => {
  const first = deferred();
  const mail = app(async (cmd, { uid }) => (cmd === 'get_message' ? (uid === 7 ? first.promise : { subject: 'y' }) : false));
  withList(mail);
  const opened = mail.openMessage(sel);
  await tick();
  await mail.openMessage({ ...sel, uid: 9 });
  first.resolve({ subject: 'x' });
  await opened;
  await tick();
  assert.deepEqual(mail.calls.filter((c) => c.cmd === 'prefetch_message').map((c) => c.input.uid), [7], '只预取 9 的下一封');
});

test('download progress is tracked only for the message being opened', async () => {
  const body = deferred();
  const mail = app(async (cmd) => (cmd === 'get_message' ? body.promise : false));
  const opened = mail.openMessage(sel);
  await tick();
  mail.onMailEvent({ type: 'messageProgress', accountId: 'a', folder: 'INBOX', uid: 8, received: 999 });
  assert.equal(mail.S.msgProgress, 0, '别的邮件的进度不算');
  mail.onMailEvent({ type: 'messageProgress', accountId: 'a', folder: 'INBOX', uid: 7, received: 348160 });
  assert.equal(mail.S.msgProgress, 348160);
  body.resolve({ subject: 'x' });
  await opened;
  assert.equal(mail.S.msgProgress, 0, '下载完清零');
});

test('progress reads in KB/MB, with the total when known', () => {
  const mail = app(async () => null);
  assert.equal(mail.progressText(0), '正在打开邮件…');
  assert.equal(mail.progressText(348160), '正在加载 340 KB');
  assert.equal(mail.progressText(348160, 910336), '正在加载 340 KB / 889 KB');
  assert.equal(mail.progressText(1572864, 1890304), '正在加载 1.5 MB / 1.8 MB');
  assert.equal(mail.progressText(1000000, 910336), '正在加载 889 KB / 889 KB', '不超过总量');
});

test('a large message shows its text first, then the full message replaces it', async () => {
  const full = deferred();
  const mail = app(async (cmd) => (cmd === 'get_message' ? full.promise : false));
  const opened = mail.openMessage(sel);
  await tick();
  mail.onMailEvent({ type: 'messagePartial', ...sel, view: { subject: '通知', partial: true, size: 910336 } });
  assert.equal(mail.S.msg.partial, true, '文字先出来');
  full.resolve({ subject: '通知' });
  await opened;
  assert.equal(!!mail.S.msg.partial, false);
  assert.deepEqual([...mail.shown].filter(Boolean).map((x) => x.partial), [true, false]);
});

test('a failed full download keeps the matching partial readable without treating it as a complete cache', async () => {
  const full = deferred();
  const mail = app(async cmd => cmd === 'get_message' ? full.promise : false);
  withList(mail);
  const opened = mail.openMessage(sel);
  await tick();
  mail.onMailEvent({ type: 'messagePartial', ...sel, view: { subject: '通知', text: '已收到的正文', partial: true, uidValidity: 1 } });
  full.reject(new Error('下载邮件超时'));
  await opened;
  assert.equal(mail.S.msg.text, '已收到的正文');
  assert.equal(mail.S.msg.partial, true);
  assert.notEqual(mail.S.msg.localOnly, true);
  assert.equal(mail.S.msgError, '', 'the error card must not hide received text');
  assert.match(mail.S.msg.downloadError, /下载邮件超时/);
  assert.deepEqual({ ...mail.S.msg.source }, sel);
  assert.equal(mail.draftFor('reply'), null);
  assert.equal(mail.draftFor('forward'), null);
  assert.equal(mail.calls.filter(c => c.cmd === 'prefetch_message').length, 0);
});

test('retrying the same partial keeps its text while a fresh full download runs', async () => {
  const first = deferred(), retry = deferred();
  let reads = 0;
  const mail = app(async cmd => cmd === 'get_message' ? (++reads === 1 ? first.promise : retry.promise) : false);
  const opened = mail.openMessage(sel);
  await tick();
  mail.onMailEvent({ type: 'messagePartial', ...sel, view: { subject: '通知', text: '保持可读', partial: true } });
  first.reject(new Error('连接中断'));
  await opened;
  const retried = mail.openMessage(sel, { forceOnline: true, downloadFull: true });
  await tick();
  assert.equal(mail.S.msg?.text, '保持可读');
  assert.equal(mail.S.msg.partial, true);
  assert.equal(mail.S.msg.downloadError, undefined);
  retry.resolve({ subject: '通知', text: '完整正文' });
  await retried;
  assert.equal(mail.S.msg.text, '完整正文');
  assert.equal(!!mail.S.msg.partial, false);
});

test('a deferred text view opens without prefetching and only requests the full payload explicitly', async () => {
  const full = deferred();
  let reads = 0;
  const mail = app(async cmd => cmd === 'get_message'
    ? (++reads === 1 ? { subject: '通知', text: '正文已收到', partial: true, downloadDeferred: true, size: 30 * 1024 * 1024 } : full.promise)
    : false);
  withList(mail);
  await mail.openMessage(sel);
  assert.equal(mail.S.msg.partial, true);
  assert.equal(mail.S.msg.downloadDeferred, true);
  assert.equal(mail.calls.filter(c => c.cmd === 'get_message').length, 1);
  assert.equal(mail.calls.filter(c => c.cmd === 'prefetch_message').length, 0);
  const requested = mail.openMessage(sel, { forceOnline: true, downloadFull: true });
  await tick();
  assert.equal(mail.S.msg.text, '正文已收到');
  assert.equal(mail.S.msg.downloadDeferred, false);
  full.resolve({ subject: '通知', text: '完整内容' });
  await requested;
  assert.equal(!!mail.S.msg.partial, false);
});

test('a failure from the previous folder cannot attach an error to a new partial with the same UID', async () => {
  const first = deferred(), next = deferred();
  const mail = app(async (cmd, input) => cmd === 'get_message' ? (input.folder === 'INBOX' ? first.promise : next.promise) : false);
  const opened = mail.openMessage(sel);
  await tick();
  mail.onMailEvent({ type: 'messagePartial', ...sel, view: { subject: '旧正文', partial: true } });
  const other = { ...sel, folder: 'Archive', uidValidity: 2 };
  const switched = mail.openMessage(other);
  await tick();
  mail.onMailEvent({ type: 'messagePartial', ...other, view: { subject: '新正文', partial: true, uidValidity: 2 } });
  first.reject(new Error('旧下载失败'));
  await opened;
  assert.equal(mail.S.msg.subject, '新正文');
  assert.equal(mail.S.msg.downloadError, undefined);
  assert.equal(mail.S.msgError, '');
  next.resolve({ subject: '新正文', uidValidity: 2 });
  await switched;
});

test('retry does not reuse a partial from an obsolete mailbox generation', async () => {
  const full = deferred();
  const mail = app(async cmd => cmd === 'get_message' ? full.promise : false);
  mail.S.sel = sel;
  mail.S.msg = { subject: '旧正文', text: '旧内容', partial: true, source: { ...sel }, uidValidity: 1 };
  const newer = { ...sel, uidValidity: 2 };
  const opened = mail.openMessage(newer, { forceOnline: true });
  await tick();
  assert.equal(mail.S.msg, null);
  full.reject(new Error('当前连接失败'));
  await opened;
  assert.match(mail.S.msgError, /当前连接失败/);
});

test('a text-only view for another message, or one arriving after the full message, is ignored', async () => {
  const full = deferred();
  const mail = app(async (cmd) => (cmd === 'get_message' ? full.promise : false));
  const opened = mail.openMessage(sel);
  await tick();
  mail.onMailEvent({ type: 'messagePartial', ...sel, uid: 9, view: { subject: '别的', partial: true } });
  assert.equal(mail.S.msg, null);
  full.resolve({ subject: '通知' });
  await opened;
  mail.onMailEvent({ type: 'messagePartial', ...sel, view: { subject: '通知', partial: true } });
  assert.equal(!!mail.S.msg.partial, false, '整封已经到了，不能退回文字版');
});

test('the total size from the backend is used for progress', async () => {
  const mail = app(async (cmd) => (cmd === 'get_message' ? new Promise(() => {}) : false));
  mail.openMessage(sel);
  await tick();
  mail.onMailEvent({ type: 'messageProgress', ...sel, received: 348160, total: 910336 });
  assert.equal(mail.progressText(mail.S.msgProgress, mail.S.msgTotal), '正在加载 340 KB / 889 KB');
});

test('replying waits until the whole message has arrived', () => {
  const mail = app(async () => null);
  mail.S.accounts = [{ id: 'a', email: 'me@example.com' }];
  mail.S.lists.set('a|INBOX', [{ accountId: 'a', folder: 'INBOX', uid: 7, date: 1 }]);
  mail.S.sel = sel;
  mail.S.msg = { subject: 'x', partial: true, from: { name: '', addr: 'nic@example.com' }, to: [], cc: [], attachments: [] };
  assert.equal(mail.draftFor('reply'), null);
});

test('late body fragments and progress from an older mailbox generation never reach the current reader', () => {
  const mail = app(async () => null);
  mail.S.sel = { ...sel, uidValidity: 2 };
  mail.onMailEvent({ type: 'messagePartial', accountId: 'a', folder: 'INBOX', uid: 7,
    receiveEpoch: 1, view: { subject: 'Old mailbox', partial: true, uidValidity: 1 } });
  assert.equal(mail.S.msg, null);
  mail.onMailEvent({ type: 'messageProgress', ...sel, received: 900 });
  assert.equal(mail.S.msgProgress, 0);
  mail.onMailEvent({ type: 'messagePartial', ...mail.S.sel,
    view: { subject: 'Current mailbox', partial: true, uidValidity: 2 } });
  assert.equal(mail.S.msg.subject, 'Current mailbox');
});

test('partial bodies cannot contradict their envelope identity or receiving endpoint', () => {
  const mail = app(async () => null);
  mail.S.sel = { ...sel, uidValidity: 2, receiveEpoch: 2 };
  mail.onMailEvent({ type: 'messagePartial', ...mail.S.sel,
    view: { subject: 'Old body', partial: true, uidValidity: 1 } });
  assert.equal(mail.S.msg, null);
  mail.onMailEvent({ type: 'messagePartial', ...mail.S.sel, receiveEpoch: 1,
    view: { subject: 'Old endpoint', partial: true, uidValidity: 2 } });
  assert.equal(mail.S.msg, null);
  mail.onMailEvent({ type: 'messageProgress', ...mail.S.sel, receiveEpoch: 1, received: 900 });
  assert.equal(mail.S.msgProgress, 0);
});
