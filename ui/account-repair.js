(function (root) {
  'use strict';
  function normalizePassword(kind, raw) {
    const text = String(raw ?? '');
    return String(kind || '').toLowerCase() === 'gmail' ? text.replace(/\s+/g, '') : text.trim();
  }
  function parseProxyPort(raw) {
    const text = String(raw ?? '').trim();
    if (!text) return 0;
    const port = Number(text);
    return Number.isInteger(port) && port >= 1 && port <= 65535 ? port : 0;
  }
  function input(account, fields) {
    const out = { expectedRevision: account.connectionRevision || 1 };
    for (const name of ['name', 'password', 'smtpHost', 'smtpPort', ...(account.receiveProtocol === 'pop3' ? ['pop3Host', 'pop3Port', 'pop3Tls'] : ['imapHost', 'imapPort'])]) {
      if (!(name in fields)) continue;
      out[name] = name === 'password'
        ? normalizePassword(account.kind, fields[name])
        : name.endsWith('Port') ? Number(fields[name]) : fields[name];
    }
    if ('proxyEnabled' in fields) {
      out.proxy = {
        enabled: Boolean(fields.proxyEnabled),
        kind: fields.proxyKind === 'http' ? 'http' : 'socks5',
        host: String(fields.proxyHost ?? '').trim(),
        port: parseProxyPort(fields.proxyPort),
        username: String(fields.proxyUsername ?? '').trim(),
        password: String(fields.proxyPassword ?? ''),
        clearPassword: Boolean(fields.proxyClearPassword),
      };
    }
    return out;
  }
  function capture(form) {
    return [...form.elements].filter(field => field.name).map(field => ({ name: field.name, value: field.value, checked: field.type === 'checkbox' ? field.checked : undefined }));
  }
  function restore(form, saved) {
    for (const field of form.elements) {
      const old = saved.find(item => item.name === field.name);
      if (!old) continue;
      field.value = old.value;
      if (old.checked !== undefined) field.checked = old.checked;
    }
  }
  function acceptEvent(account, event) {
    if (!account) return true;
    return (!event.connectionRevision || event.connectionRevision === (account.connectionRevision || 1))
      && (!event.receiveEpoch || event.receiveEpoch === (account.receiveEpoch || 1));
  }
  function testSummary(result) {
    const label = part => part?.ok ? '正常' : part?.detail || '未完成';
    return `收信：${label(result.receive)}；发信：${label(result.send)}`;
  }
  const api = { normalizePassword, parseProxyPort, input, capture, restore, acceptEvent, testSummary };
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.MailBeaconAccountRepair = api;
})(typeof window !== 'undefined' ? window : globalThis);
