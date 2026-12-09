const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const N = require('../ui/notification-open.js');

test('selectionFromNotification opens the mail when uid is present', () => {
  assert.deepEqual(
    N.selectionFromNotification({ accountId: 'a1', folder: 'INBOX', uid: 42 }),
    { accountId: 'a1', folder: 'INBOX', uid: 42 },
  );
  assert.deepEqual(
    N.selectionFromNotification({ accountId: 'a1', folder: '工作', uid: 7 }),
    { accountId: 'a1', folder: '工作', uid: 7 },
  );
});

test('selectionFromNotification without uid only switches account/folder', () => {
  assert.deepEqual(
    N.selectionFromNotification({ accountId: 'a1', folder: 'INBOX' }),
    { accountId: 'a1', folder: 'INBOX' },
  );
  assert.deepEqual(
    N.selectionFromNotification({ accountId: 'a1', folder: 'INBOX', uid: null }),
    { accountId: 'a1', folder: 'INBOX' },
  );
  const sel = N.selectionFromNotification({ accountId: 'a1', folder: '工作', uid: undefined });
  assert.deepEqual(sel, { accountId: 'a1', folder: '工作' });
  assert.equal('uid' in sel, false, 'summary click must not call openMessage with a uid');
});

test('selectionFromNotification rejects incomplete payloads', () => {
  assert.equal(N.selectionFromNotification(null), null);
  assert.equal(N.selectionFromNotification(undefined), null);
  assert.equal(N.selectionFromNotification({}), null);
  assert.equal(N.selectionFromNotification({ accountId: 'a1' }), null, 'folder required');
  assert.equal(N.selectionFromNotification({ folder: 'INBOX' }), null, 'accountId required');
  assert.equal(N.selectionFromNotification({ accountId: '', folder: 'INBOX', uid: 1 }), null);
});

test('index.html loads notification-open.js before app.js', () => {
  const html = fs.readFileSync(path.join(__dirname, '../ui/index.html'), 'utf8');
  const openAt = html.indexOf('notification-open.js');
  const appAt = html.indexOf('app.js');
  assert.ok(openAt >= 0, 'index.html must include notification-open.js');
  assert.ok(appAt >= 0, 'index.html must include app.js');
  assert.ok(openAt < appAt, 'notification-open.js must load before app.js');
});

// Contract for the later implementer: backend emits open-mail; app listens and opens.
test('app boot will listen for open-mail and open or focus from the payload', () => {
  const app = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  const lib = fs.readFileSync(require.resolve('../src-tauri/src/lib.rs'), 'utf8');
  // Narrow to setup / notification wiring, not the whole crate.
  const setupSlice = lib.includes('.setup(|app|')
    ? lib.slice(lib.indexOf('.setup(|app|'), lib.indexOf('.setup(|app|') + 12000)
    : lib;
  assert.match(app, /listen\(["']open-mail["']/, 'frontend must listen for open-mail');
  assert.match(app, /selectionFromNotification|MailBeaconNotificationOpen/, 'use the notification-open helper');
  assert.match(setupSlice, /on_action/, 'notification on_action must be registered in setup');
  assert.match(setupSlice, /open-mail/, 'tap handler must emit open-mail to the webview');
  assert.match(
    setupSlice,
    /show_main_window|set_focus/,
    'tap should show/focus the main window before opening mail',
  );
});

test('sync notify attaches click targets via show_system_notification from notification_payloads', () => {
  const sync = fs.readFileSync(require.resolve('../src-tauri/src/sync.rs'), 'utf8');
  const start = sync.indexOf('fn notify(');
  assert.ok(start >= 0, 'sync.rs must define notify');
  const slice = sync.slice(start).split(/\n(?:async )?fn /, 1)[0];
  assert.match(slice, /notification_payloads/, 'notify must build payloads with open targets');
  assert.doesNotMatch(
    slice,
    /notifications_for\(/,
    'notify should not use title/body-only notifications_for once payloads exist',
  );
  assert.match(
    slice,
    /crate::show_system_notification\s*\(/,
    'non-Windows notify must route click target through show_system_notification',
  );

  const lib = fs.readFileSync(require.resolve('../src-tauri/src/lib.rs'), 'utf8');
  const showStart = lib.indexOf('fn show_system_notification(');
  assert.ok(showStart >= 0, 'lib.rs must define show_system_notification');
  const showSlice = lib
    .slice(showStart)
    .split(/\n(?:#\[[^\]]+\]\n)*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+/, 1)[0];
  assert.match(showSlice, /macos_notify::show\s*\(/, 'macOS must route through macos_notify::show');
  assert.match(showSlice, /\.extra\(\s*["']accountId["']/, 'non-macOS builder must set accountId extra');
  assert.match(showSlice, /\.extra\(\s*["']folder["']/, 'non-macOS builder must set folder extra');
  assert.match(showSlice, /\.extra\(\s*["']uid["']/, 'non-macOS builder must set uid extra when present');
  assert.match(showSlice, /\.extra\(\s*["']receiveEpoch["']/, 'non-macOS builder must set receiveEpoch extra');
  assert.match(showSlice, /\.extra\(\s*["']uidValidity["']/, 'non-macOS builder must set uidValidity extra');
});

test('planOpenFromNotification switches view without implying go() cancel', () => {
  const sel = N.selectionFromNotification({ accountId: 'a1', folder: 'INBOX', uid: 9 });
  const plan = N.planOpenFromNotification(sel, { acct: 'a2', folder: 'INBOX' });
  assert.equal(plan.switchView, true);
  assert.equal(plan.openUid, true);
  assert.equal(plan.sel.uid, 9);

  const same = N.planOpenFromNotification(sel, { acct: 'a1', folder: 'INBOX' });
  assert.equal(same.switchView, false);
  assert.equal(same.openUid, true);

  const summary = N.selectionFromNotification({ accountId: 'a1', folder: '工作' });
  const sumPlan = N.planOpenFromNotification(summary, { acct: 'a1', folder: 'INBOX' });
  assert.equal(sumPlan.switchView, true);
  assert.equal(sumPlan.openUid, false);
});

test('app opens notification mail via openFromNotification not go()+openMessage race', () => {
  const app = fs.readFileSync(require.resolve('../ui/app.js'), 'utf8');
  assert.match(app, /function openFromNotification/, 'dedicated openFromNotification helper');
  assert.match(app, /openFromNotification\(sel\)/, 'open-mail listener uses openFromNotification');
  const listenStart = app.indexOf('listen("open-mail"');
  assert.ok(listenStart >= 0);
  const slice = app.slice(listenStart, listenStart + 400);
  assert.doesNotMatch(slice, /\bgo\(/, 'open-mail path must not call go() (openSeq cancel race)');
});

test('macOS notifications use event-driven NSUserNotificationCenterDelegate without vendored notify-rust', () => {
  const macos = fs.readFileSync(
    path.join(__dirname, '../src-tauri/src/macos_notify.rs'),
    'utf8',
  );
  assert.match(
    macos,
    /NSUserNotificationCenterDelegate/,
    'macOS notifications must register a single NSUserNotificationCenterDelegate',
  );
  assert.match(
    macos,
    /userNotificationCenter:didActivateNotification:/,
    'delegate must handle click activation via didActivateNotification:',
  );
  assert.match(
    macos,
    /setUserInfo\s*\(/,
    'macOS notification must attach target metadata via userInfo',
  );
  assert.match(
    macos,
    /deliver_notification_target\s*\(/,
    'click handler must route activated targets through deliver_notification_target',
  );

  const lib = fs.readFileSync(require.resolve('../src-tauri/src/lib.rs'), 'utf8');
  assert.match(
    lib,
    /macos_notify::install\s*\(/,
    'app setup must install the macOS notification delegate',
  );

  const rootCargo = fs.readFileSync(path.join(__dirname, '../Cargo.toml'), 'utf8');
  assert.doesNotMatch(
    rootCargo,
    /vendor\/notify-rust/,
    'workspace Cargo.toml must not patch vendored notify-rust',
  );
  assert.equal(
    fs.existsSync(path.join(__dirname, '../vendor/notify-rust')),
    false,
    'vendor/notify-rust directory should be removed',
  );
  const appCargo = fs.readFileSync(path.join(__dirname, '../src-tauri/Cargo.toml'), 'utf8');
  assert.match(
    appCargo,
    /\[target\.'cfg\(not\(target_os = "macos"\)\)'\.dependencies\][^\[]*tauri-plugin-notification/,
    'tauri-plugin-notification must be declared inside the non-macOS target dependencies section',
  );
  assert.equal(
    (appCargo.match(/\btauri-plugin-notification\b/g) || []).length,
    1,
    'tauri-plugin-notification must not also appear in unconditional dependencies',
  );
});

test('notification readiness defers cold-start navigation until accounts and listeners are ready', async () => {
  assert.equal(typeof N.createDelivery, 'function');
  const calls = [], opened = [];
  const delivery = N.createDelivery({ invoke: async command => { calls.push(command); return { accountId: 'a1', folder: 'INBOX', uid: 42 }; }, open: async selection => opened.push(selection), onError: error => { throw error; } });
  assert.equal(opened.length, 0);
  await delivery.ready();
  assert.deepEqual(calls, ['notification_ready']);
  assert.deepEqual(opened, [{ accountId: 'a1', folder: 'INBOX', uid: 42 }]);
  await delivery.ready();
  assert.equal(opened.length, 1, 'readiness drains only once');
});

test('new live notification arriving during the readiness handshake wins over the old pending click', async () => {
  assert.equal(typeof N.createDelivery, 'function');
  const opened = []; let finish;
  const delivery = N.createDelivery({ invoke: () => new Promise(resolve => { finish = resolve; }), open: async selection => opened.push(selection), onError: error => { throw error; } });
  delivery.receive({ accountId: 'a1', folder: 'INBOX', uid: 1 });
  const ready = delivery.ready();
  delivery.receive({ accountId: 'a1', folder: 'INBOX', uid: 3 });
  assert.equal(opened.length, 0);
  finish({ accountId: 'a1', folder: 'INBOX', uid: 2 }); await ready;
  assert.deepEqual(opened, [{ accountId: 'a1', folder: 'INBOX', uid: 3 }]);
  await delivery.receive({ accountId: 'a1', folder: 'INBOX', uid: 4 });
  assert.deepEqual(opened.at(-1), { accountId: 'a1', folder: 'INBOX', uid: 4 });
});

test('Windows notification identity survives delivery and rejects malformed identities', () => {
  const payload = { accountId: 'a1', folder: 'INBOX', uid: 42, receiveEpoch: 3, uidValidity: 17 };
  assert.deepEqual(N.selectionFromNotification(payload), payload);
  assert.deepEqual(N.selectionFromNotification({ accountId: 'a1', folder: 'INBOX', receiveEpoch: 3 }), { accountId: 'a1', folder: 'INBOX', receiveEpoch: 3 });
  for (const field of ['uid', 'receiveEpoch', 'uidValidity']) {
    for (const invalid of [0, -1, 1.5, 'invalid', Number.MAX_SAFE_INTEGER + 1]) {
      assert.equal(N.selectionFromNotification({ ...payload, [field]: invalid }), null, field + ':' + invalid);
    }
  }
});
