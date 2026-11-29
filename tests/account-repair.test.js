const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const A = require('../ui/account-repair.js');

test('repair input cannot replace account identity and empty password means keep', () => {
  const account = { id: 'a', email: 'demo@example.test', receiveProtocol: 'imap', connectionRevision: 4 };
  assert.deepEqual(A.input(account, { email: 'other@example.test', password: '', imapHost: 'mail.example.test', imapPort: '993', smtpHost: 'smtp.example.test', smtpPort: '587', name: 'Demo' }), {
    expectedRevision: 4, name: 'Demo', password: '', imapHost: 'mail.example.test', imapPort: 993, smtpHost: 'smtp.example.test', smtpPort: 587,
  });
});

test('stale configuration events cannot replace repaired account status', () => {
  const a = { connectionRevision: 3, receiveEpoch: 2 };
  assert.equal(A.acceptEvent(a, { connectionRevision: 2 }), false);
  assert.equal(A.acceptEvent(a, { connectionRevision: 3, receiveEpoch: 1 }), false);
  assert.equal(A.acceptEvent(a, { connectionRevision: 3, receiveEpoch: 2 }), true);
  assert.equal(A.acceptEvent(undefined, { connectionRevision: 1 }), true);
});

test('failed new-account form retains custom servers, TLS and temporary password', () => {
  const values = { email: 'demo@example.test', password: 'new input only', name: 'Demo', pop3Host: 'pop.example.test', pop3Port: '110', pop3Tls: false, smtpHost: 'smtp.example.test', smtpPort: '587' };
  const controls = Object.entries(values).map(([name, value]) => ({ name, value: typeof value === 'boolean' ? 'on' : value, type: typeof value === 'boolean' ? 'checkbox' : 'text', checked: value }));
  const copy = A.capture({ elements: controls });
  const rebuilt = { elements: controls.map(c => ({ ...c, value: '', checked: true })) };
  A.restore(rebuilt, copy);
  assert.deepEqual(A.capture(rebuilt), copy);
});

test('connection test distinguishes receive and send without claiming both repaired', () => {
  assert.match(A.testSummary({ receive: { ok: true }, send: { ok: false, detail: 'TLS failed' } }), /收信：正常.*发信：TLS failed/);
});

test('real page loads repair helpers and exposes existing-account repair commands', () => {
  const page = fs.readFileSync('ui/index.html', 'utf8');
  assert.ok(page.indexOf('account-repair.js') >= 0 && page.indexOf('account-repair.js') < page.indexOf('app.js'));
  const app = fs.readFileSync('ui/app.js', 'utf8');
  for (const cmd of ['test_account_connection', 'update_account_connection', 'reconnect_account']) assert.ok(app.includes(cmd));
  assert.ok(app.includes('MailBeaconAccountRepair.restore(nf, keep)'));
});

test('normalizePassword strips all whitespace for Gmail and only trims other providers', () => {
  assert.equal(A.normalizePassword('gmail', ' abcd efgh\tijkl\u3000mnop \n'), 'abcdefghijklmnop');
  assert.equal(A.normalizePassword('GMAIL', '  a b\u00a0c  '), 'abc');
  assert.equal(A.normalizePassword('qq', '  my pass word  '), 'my pass word');
  assert.equal(A.normalizePassword('exmail', ' secret\tvalue '), 'secret\tvalue');
  assert.equal(A.normalizePassword('custom', '  keep middle  '), 'keep middle');
  assert.equal(A.normalizePassword(undefined, '  keep middle  '), 'keep middle');
  assert.equal(A.normalizePassword('gmail', ''), '');
  assert.equal(A.normalizePassword('gmail', null), '');
});

test('repair input normalizes passwords by provider kind and builds strict proxy payloads only when present', () => {
  const gmail = { id: 'g', kind: 'gmail', email: 'u@gmail.com', receiveProtocol: 'imap', connectionRevision: 2 };
  const built = A.input(gmail, {
    name: 'Gmail User',
    password: 'abcd efgh ijkl mnop',
    imapHost: 'imap.gmail.com',
    imapPort: '993',
    smtpHost: 'smtp.gmail.com',
    smtpPort: '465',
    proxyEnabled: true,
    proxyKind: 'socks5',
    proxyHost: ' 127.0.0.1 ',
    proxyPort: '7897',
    proxyUsername: ' alice ',
    proxyPassword: 'p w',
    proxyClearPassword: false,
  });
  assert.equal(built.password, 'abcdefghijklmnop');
  assert.deepEqual(Object.keys(built.proxy).sort(), ['clearPassword', 'enabled', 'host', 'kind', 'password', 'port', 'username']);
  assert.deepEqual(built.proxy, {
    enabled: true,
    kind: 'socks5',
    host: '127.0.0.1',
    port: 7897,
    username: 'alice',
    password: 'p w',
    clearPassword: false,
  });

  const nonGmail = { id: 'q', kind: 'qq', email: 'u@qq.com', receiveProtocol: 'imap', connectionRevision: 5 };
  const cleared = A.input(nonGmail, {
    password: '  keep space  ',
    proxyEnabled: false,
    proxyKind: 'http',
    proxyHost: '::1',
    proxyPort: '',
    proxyUsername: '',
    proxyPassword: '',
    proxyClearPassword: true,
  });
  assert.equal(cleared.password, 'keep space');
  assert.deepEqual(cleared.proxy, {
    enabled: false,
    kind: 'http',
    host: '::1',
    port: 0,
    username: '',
    password: '',
    clearPassword: true,
  });

  const badPort = A.input(nonGmail, { proxyEnabled: true, proxyHost: '127.0.0.1', proxyPort: '70000' });
  assert.equal(badPort.proxy.port, 0);
});

test('capture and restore retain proxy inputs alongside custom server settings', () => {
  const values = {
    email: 'demo@example.test',
    password: 'abcd efgh ijkl mnop',
    name: 'Demo',
    proxyEnabled: true,
    proxyKind: 'http',
    proxyHost: '127.0.0.1',
    proxyPort: '7897',
    proxyUsername: 'proxy-user',
    proxyPassword: 'proxy-secret-value',
  };
  const controls = Object.entries(values).map(([name, value]) => ({
    name,
    value: typeof value === 'boolean' ? 'on' : value,
    type: typeof value === 'boolean' ? 'checkbox' : name === 'proxyKind' ? 'select-one' : 'text',
    checked: typeof value === 'boolean' ? value : false,
  }));
  const copy = A.capture({ elements: controls });
  const rebuilt = { elements: controls.map(c => ({ ...c, value: c.name === 'proxyKind' ? 'socks5' : '', checked: false })) };
  A.restore(rebuilt, copy);
  assert.deepEqual(A.capture(rebuilt), copy);
});
