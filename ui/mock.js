// 只在普通浏览器里预览界面时使用：模拟 Tauri 后端，返回假数据。App 里不会加载。
(function () {
  const now = Date.now();
  const H = 3600e3;
  const accounts = [
    { id: "a1", kind: "gmail", email: "jarvis@gmail.com", name: "Jarvis Li", alias: "", signature: "Jarvis Li\nProduct · MailBeacon", receiveEpoch: 1, connectionRevision: 1, imapHost: "imap.example.test", imapPort: 993, smtpHost: "smtp.example.test", smtpPort: 465 },
    { id: "a2", kind: "exmail", email: "li@company.com", name: "李嘉文", alias: "", signature: "李嘉文 | 市场部", receiveEpoch: 1, connectionRevision: 1, imapHost: "imap.example.test", imapPort: 993, smtpHost: "smtp.example.test", smtpPort: 465 },
  ];
  const fieldKeys = ["subject", "sender", "recipient", "body"];
  const emptyFieldKeywords = () => Object.fromEntries(fieldKeys.map(key => [key, []]));
  const normalizeKeywords = values => {
    if (!Array.isArray(values)) throw "关键词必须是列表";
    const seen = new Set(), normalized = [];
    for (const value of values) {
      if (typeof value !== "string") throw "关键词必须是文本";
      const keyword = value.trim();
      if (!keyword) continue;
      if ([...keyword].length > 200) throw "每个关键词最多 200 个字符";
      const key = keyword.toLowerCase();
      if (!seen.has(key)) { seen.add(key); normalized.push(keyword); }
    }
    if (normalized.length > 100) throw "最多可设置 100 个关键词";
    return normalized;
  };
  const normalizeMockAlias = (raw) => {
    if (raw != null && typeof raw !== "string") throw "邮箱别名必须是文本";
    const normalized = String(raw ?? "")
      .replace(/[\r\n\t]/g, " ")
      .replace(/[\u0000-\u001f\u007f-\u009f]/g, "")
      .replace(/\s+/g, " ")
      .trim();
    if ([...normalized].length > 24) throw "邮箱别名最多 24 个字符";
    return normalized;
  };
  const defaultProxy = () => ({ enabled: false, kind: "socks5", host: "", port: 0, username: "", hasPassword: false });
  const applyMockProxy = (existing, inputProxy) => {
    const base = { ...defaultProxy(), ...(existing || {}) };
    if (!inputProxy) return base;
    const enabled = !!inputProxy.enabled;
    const kind = inputProxy.kind === "http" ? "http" : "socks5";
    const host = String(inputProxy.host || "").trim().replace(/^\[(.+)\]$/, "$1");
    const port = Number(inputProxy.port) || 0;
    const username = String(inputProxy.username || "").trim();
    const rawPassword = String(inputProxy.password || "");
    const clearPassword = !!inputProxy.clearPassword;
    if (enabled) {
      if (!host || /[\s/\\@\x00-\x1f\x7f]/.test(host)) throw "请填写有效的代理服务器地址";
      if (!Number.isInteger(port) || port < 1 || port > 65535) throw "代理端口需在 1–65535 之间";
    }
    if (/[\r\n]/.test(username) || /[\r\n]/.test(rawPassword)) throw "代理用户名或密码不能包含换行符";
    if (rawPassword && !username) throw "填写代理密码时请同时填写代理用户名";
    let hasPassword = !!base.hasPassword;
    if (clearPassword || !username) hasPassword = false;
    else if (rawPassword) hasPassword = true;
    return { enabled, kind, host, port, username, hasPassword };
  };
  for (const account of accounts) {
    account.autoDownload = { enabled: false, directory: "", filterMode: "none", keywords: [], keywordScope: "any", fieldKeywords: emptyFieldKeywords() };
    account.proxy = defaultProxy();
  }
  const autoDownloads = Object.fromEntries(accounts.map(a => [a.id, { state: "disabled", detail: "未开启自动下载", savedCount: 0 }]));
  const bulkIdle = () => ({ state: "idle", detail: "尚未开始全量下载", directory: "", currentFolder: null, inheritFilters: false, filterMode: "none", keywordScope: "any", savedCount: 0, existingCount: 0, skippedCount: 0, failedCount: 0, vanishedCount: 0, totalCount: null, processedCount: 0, foldersScanned: 0, foldersDone: 0, folderCount: 0 });
  const bulkDownloads = Object.fromEntries(accounts.map(a => [a.id, bulkIdle()]));
  const bulkJobs = new Map(), bulkArchives = new Map();
  const manualDownloadPaths = new Set();
  const mailListeners = new Set();
  const productivityListeners = new Map();
  const emitProductivity = (name, value) => {
    const payload = structuredClone(value);
    setTimeout(() => { for (const listener of productivityListeners.get(name) || []) listener({ payload }); }, 0);
  };
  // 当缓存用的下载目录（设置页「邮件缓存」）
  const archiveDirs = {};
  const mockArchives = (accountId) => (archiveDirs[accountId] ||= [
    { path: "/Users/demo/Mail/自动下载", kind: "auto", online: true, removable: false },
    { path: "/Volumes/Backup/全部邮件", kind: "bulk", online: false, removable: true },
  ]);
  let rules = [];
  let templates = [];
  let outbox = [], outboxId = 0;
  const sendRecords = [];
  const sendRecordRaw = new Map();
  const sendRecord = (draft, id, scheduledId = null) => {
    const old = sendRecords.find(r => r.id === id);
    if (old) return old;
    const record = { id, accountId:draft.accountId, from:accounts.find(a=>a.id===draft.accountId)?.email || '', subject:draft.subject, recipients:[draft.to], createdAt:Date.now(), status:'accepted', copyStatus:'saved', scheduledId };
    sendRecords.unshift(record);
    sendRecordRaw.set(id, draft.body || '');
    return record;
  };
  const outboxListeners = new Set();
  const emitOutbox = (payload) => setTimeout(() => { for (const l of outboxListeners) l({ payload }); }, 0);
  let prefs = { autostart: false, tray: true, notify: true, notifyContent: "full", dnd: false, dndStart: "22:00", dndEnd: "08:00", mutedAccounts: [], notifyFolders: {}, undoSendSeconds: 10 };
  try {
    const saved = JSON.parse(localStorage.getItem('mb.mock-prefs') || 'null');
    if (saved && typeof saved === 'object' && !Array.isArray(saved)) prefs = { ...prefs, ...saved };
    if (![0,5,10,20,30].includes(prefs.undoSendSeconds)) prefs.undoSendSeconds = 10;
  } catch (_) { /* A damaged demo preference file uses the defaults. */ }
  const raw = [
    ["a1", "Anne-Laure Le Cunff", "annelaure@nesslabs.com", "Ness Labs: Outsourcing Discovery 🍎", 0.3, false, false, false, "What do we lose when we outsource the process of discovery? This question has been on my mind these past few weeks."],
    ["a2", "王小明", "wxm@company.com", "Q4 产品路线图评审（周三下午）", 1.2, false, true, true, "各位好，附件是 Q4 路线图初稿，周三下午 3 点在 5 楼大会议室过一遍，请提前看一下标黄的部分。"],
    ["a1", "GitHub", "noreply@github.com", "[GitHub] A new SSH key was added to your account", 2.5, true, false, false, "The following SSH key was added to your account. If you believe this key was added in error, you can remove it."],
    ["a1", "Vercel", "notifications@vercel.com", "1 domain needs configuration on team 'personal'", 5, true, false, false, "We noticed that a domain on your team is not configured correctly. Visit the dashboard to finish setup."],
    ["a2", "陈静", "chenjing@company.com", "Re: 报销流程调整", 20, true, false, false, "好的，我这边已经同步给财务了，下周一开始按新流程走，旧的单据这周内提交还可以按原流程处理。"],
    ["a1", "Craft Docs", "hello@craft.do", "Craft 更新 - 快捷指令、小组件、本地化", 26, true, false, false, "这次更新带来了全新的快捷指令支持、主屏小组件，以及完整的简体中文界面。"],
    ["a1", "Linear", "changelog@linear.app", "Changelog: Triage intelligence & faster sync", 30, true, true, false, "This week we shipped triage intelligence, a rebuilt sync engine that is up to 3x faster, and dozens of fixes."],
    ["a2", "IT 服务台", "it@company.com", "【通知】本周六凌晨 2:00-4:00 邮件系统维护", 50, true, false, false, "维护期间邮件收发可能出现短暂延迟，客户端无需任何操作，维护结束后会自动恢复。"],
    ["a1", "长桥证券（香港）", "service@longbridge.hk", "换汇提醒", 60, true, false, false, "尊敬的用户：您的长桥综合账户（H…）本月有一笔换汇申请已完成，请登录 App 查看详情。"],
    ["a1", "Lemon Squeezy", "hello@lemonsqueezy.com", "You've been paid!", 75, true, false, true, "Lemon Squeezy just sent a payout of $1,284.00 to your bank account. It should arrive in 1-3 business days."],
    ["a2", "张磊", "zhanglei@company.com", "接口文档 v2 已更新", 98, true, false, true, "v2 主要改了鉴权部分，老的 token 方式会保留到月底，新接入的服务直接用 OAuth。"],
    ["a1", "DEX 周刊", "weekly@dex.dev", "#367 压缩和解压缩", 120, true, false, false, "本期聊聊 zstd 字典训练、Brotli 在静态资源上的取舍，以及一个用 Rust 写的流式解压库。"],
  ];
  let uid = 500;
  const inbox = { a1: [], a2: [] };
  for (const r of raw) {
    inbox[r[0]].push({ accountId: r[0], folder: "INBOX", uid: uid--, fromName: r[1], fromAddr: r[2], to: "我", subject: r[3], date: now - r[4] * H, seen: r[5], flagged: r[6], attachment: r[7], _prev: r[8] });
  }
  const defaultFolders = (role) => [
    { path: "INBOX", name: "收件箱", role: "inbox" },
    { path: "Drafts", name: "草稿", role: "drafts" },
    { path: "Sent", name: "已发送", role: "sent" },
    ...(role === "a1" ? [{ path: "[Gmail]/All Mail", name: "所有邮件", role: "all" }] : [{ path: "Archive", name: "归档", role: "archive" }]),
    { path: "Junk", name: "垃圾邮件", role: "junk" },
    { path: "Trash", name: "已删除", role: "trash" },
    ...(role === "a2" ? [{ path: "&UXZO1mWHTvZZOQ-", name: "项目资料", role: "other" }] : []),
  ];
  const folders = Object.fromEntries(accounts.map(a => [a.id, defaultFolders(a.id)]));
  const mailboxes = Object.fromEntries(accounts.map(a => [a.id, new Map(folders[a.id].map(f => [f.path, f.path === "INBOX" ? inbox[a.id] : []]))]));
  let nextUid = 600;
  // 一段来回的会话：王小明发来路线图评审 → 我在已发送里的回复 → 王小明再回复
  for (const m of inbox.a2) m.messageId = `m${m.uid}@company.com`;
  const roadmap = inbox.a2.find((m) => m.subject.startsWith("Q4 产品路线图"));
  roadmap.subject = "Q4 产品路线图评审";
  roadmap.date = now - 30 * H;
  roadmap.seen = true;
  const reply = { accountId: "a2", folder: "Sent", uid: 90, fromName: "李嘉文", fromAddr: "li@company.com", to: "王小明", subject: "Re: Q4 产品路线图评审", date: now - 26 * H, seen: true, flagged: false, attachment: false, messageId: "r90@company.com", inReplyTo: roadmap.messageId, references: [roadmap.messageId], _prev: "收到，标黄部分我周二前看完，周三会上给意见。" };
  mailboxes.a2.get("Sent").push(reply);
  inbox.a2.unshift({ accountId: "a2", folder: "INBOX", uid: 520, fromName: "王小明", fromAddr: "wxm@company.com", to: "我", subject: "Re: Q4 产品路线图评审", date: now - 0.5 * H, seen: false, flagged: false, attachment: false, messageId: "m520@company.com", inReplyTo: reply.messageId, references: [roadmap.messageId, reply.messageId], _prev: "好的，那周三下午 3 点见，会议室已经订好了。" });
  const messages = (a, f = "INBOX") => mailboxes[a]?.get(f) || [];
  const find = (a, u, f = "INBOX") => messages(a, f).find(m => m.uid === u);
  const messageRecipients = accountId => [{ name: "", addr: accounts.find(a => a.id === accountId).email }];
  const newsletterParagraphs = [
    "What do we lose when we outsource the process of discovery? This question has been on my mind these past few weeks, as I've followed the debate around claims to have solved hundreds of longstanding mathematical problems.",
    "As a hypercurious neuroscientist and writer, I know how much joy can be found in research and creative work. So beyond the very real practical concerns, I wanted to explore the human side of the debate.",
  ];
  const newsletterText = ["October 15th, 2026", "A newsletter by Anne-Laure Le Cunff", "Hi friends,", ...newsletterParagraphs, "Stay curious,", "Anne-Laure"].join("\n\n");
  // The text alternative includes the same visible newsletter content as its HTML.
  const messageText = message => message._prev + "\n\n详细内容见附件，有问题随时找我。\n\n祝好\n" + message.fromName + "\nhttps://example.com/docs" + (message.fromAddr.includes("nesslabs") ? "\n\n" + newsletterText : "");
  const bulkActive = status => ["preparing", "scanning", "downloading", "cancelling"].includes(status?.state);
  const publishBulk = (accountId, status) => {
    bulkDownloads[accountId] = status;
    for (const listener of mailListeners) listener({ payload: { type: "bulkDownload", accountId, ...structuredClone(status) } });
  };
  const runBulkFolder = (accountId, job) => {
    if (bulkJobs.get(accountId) !== job || job.cancelled) return;
    const previous = bulkDownloads[accountId], folder = job.plan[previous.foldersDone];
    if (!folder) {
      publishBulk(accountId, { ...previous, state: "complete", detail: previous.filterMode === "none" ? "全部邮件下载完成" : "符合规则的邮件下载完成", currentFolder: null });
      bulkJobs.delete(accountId);
      return;
    }
    if (location.search.includes("bulk-runtime-error")) {
      publishBulk(accountId, { ...previous, state: "error", detail: "部分邮件下载失败：磁盘已满，可选择同一目录重试", failedCount: previous.failedCount + 1, currentFolder: folder.name });
      bulkJobs.delete(accountId);
      return;
    }
    const status = { ...previous, state: "downloading", detail: previous.filterMode === "none" ? "正在下载全部邮件…" : "正在按规则下载邮件…", currentFolder: folder.name, foldersDone: previous.foldersDone + 1 };
    for (const uid of folder.uids) {
      status.processedCount++;
      const message = find(accountId, uid, folder.path);
      if (!message) { status.vanishedCount++; continue; }
      const fields = {
        subject: [message.subject], sender: [message.fromName, message.fromAddr],
        recipient: messageRecipients(accountId).flatMap(address => [address.name, address.addr]),
        body: [messageText(message)],
      };
      const contains = (values, keywords) => keywords.some(keyword => values.some(value => (value || "").toLowerCase().includes(keyword)));
      const hit = status.keywordScope === "fields"
        ? fieldKeys.some(key => contains(fields[key], job.fieldKeywords[key]))
        : contains([...fields.subject, ...fields.sender, ...fields.body], job.keywords);
      if ((status.filterMode === "whitelist" && !hit) || (status.filterMode === "blacklist" && hit)) {
        status.skippedCount++;
        continue;
      }
      const key = `${folder.path}|${message.uid}`;
      if (job.archive.has(key)) status.existingCount++;
      else { job.archive.add(key); status.savedCount++; }
    }
    publishBulk(accountId, status);
    setTimeout(() => runBulkFolder(accountId, job), location.search.includes("bulk-slow") ? 4000 : 650);
  };
  const scanBulkFolder = (accountId, job) => {
    if (bulkJobs.get(accountId) !== job || job.cancelled) return;
    const previous = bulkDownloads[accountId], folder = job.folders[previous.foldersScanned];
    if (!folder) {
      publishBulk(accountId, { ...previous, state: "downloading", detail: "邮件总数统计完成，正在开始下载…", totalCount: job.plan.reduce((sum, entry) => sum + entry.uids.length, 0), currentFolder: null });
      setTimeout(() => runBulkFolder(accountId, job), 100);
      return;
    }
    job.plan.push({ ...folder, uids: messages(accountId, folder.path).map(message => message.uid) });
    publishBulk(accountId, { ...previous, state: "scanning", detail: "正在统计邮件总数…", foldersScanned: previous.foldersScanned + 1, currentFolder: folder.name });
    setTimeout(() => scanBulkFolder(accountId, job), location.search.includes("bulk-slow") ? 700 : 250);
  };
  const html = `<div style="background:#f6f5f3;padding:28px 0"><div style="max-width:560px;margin:0 auto;background:#fff;padding:36px 40px;font-family:Georgia,serif;color:#222">
    <p style="text-align:center;color:#666;font-size:13px">October 15th, 2026<br><i>A newsletter by <a href="https://nesslabs.com">Anne-Laure Le Cunff</a></i></p>
    <p>Hi friends,</p>${newsletterParagraphs.map(paragraph => `<p>${paragraph}</p>`).join("")}
    <img src="https://example.com/banner.png" alt="" width="480"><p>Stay curious,<br>Anne-Laure</p></div></div>`;
  const operationHistory = new Map();
  for (const acct of accounts) { acct.receiveEpoch = 1; acct.receiveProtocol = "imap"; }
  for (const boxes of Object.values(mailboxes)) for (const list of boxes.values()) for (const m of list) Object.assign(m, { receiveEpoch: 1, uidValidity: 20261019 });
  function mockSearch(input) {
    const ids = input.scope === "all" || !input.accountId ? accounts.map(a => a.id) : [input.accountId];
    const targets = input.targets ? input.targets.map(t => ({id:t.accountId,folder:t.folder})) : ids.flatMap(id => (input.scope === "folder" ? folders[id].filter(f => input.folder === "__sent" ? f.role === "sent" : input.folder === "__drafts" ? f.role === "drafts" : ["__unread","__starred"].includes(input.folder) ? f.path === "INBOX" : f.path === input.folder) : folders[id].filter(f => input.includeExcluded || !["junk","trash"].includes(f.role))).map(f => ({ id, folder:f.path })));
    let items = targets.flatMap(t => messages(t.id,t.folder));
    const needle = (input.query || "").toLowerCase();
    items = items.filter(m => [m.subject,m.fromName,m.fromAddr,m._prev].some(v => String(v || "").toLowerCase().includes(needle)) && (!input.unreadOnly || !m.seen) && (!input.flaggedOnly || m.flagged) && (!input.attachmentOnly || m.attachment) && (!input.sender || (m.fromName+" "+m.fromAddr).toLowerCase().includes(input.sender.toLowerCase())) && (!input.after || m.date >= input.after) && (!input.before || m.date < input.before)).sort((a,b)=>b.date-a.date||b.uid-a.uid);
    if (input.sort === 'dateAsc') items.reverse();
    const offset=Number(input.cursor)||0, hasMore=items.length>offset+100;
    return {items:items.slice(offset,offset+100),hasMore,nextCursor:hasMore?String(offset+100):null,revision:1,catalogIncomplete:[],coverage:targets.map(t=>({accountId:t.id,receiveEpoch:1,folder:t.folder,uidValidity:20261019,indexed:messages(t.id,t.folder).length,total:messages(t.id,t.folder).length,full:messages(t.id,t.folder).length,prefix:0,skipped:0,snapshotAt:Date.now(),error:null}))};
  }
  // This store belongs only to the browser demo. It never opens SMTP, files or native applications.
  const productivityKey = 'mb.mock-productivity.v1';
  let restoredProductivity = {};
  try { restoredProductivity = JSON.parse(localStorage.getItem(productivityKey) || '{}'); } catch (_) { /* A damaged demo can start empty. */ }
  let savedViews = restoredProductivity.savedViews || [], reminders = restoredProductivity.reminders || [];
  const buffers = new Map((restoredProductivity.buffers || []).map(item => [item.record.id, item]));
  const sourceRef = m => ({accountId:m.accountId,receiveEpoch:m.receiveEpoch,folder:m.folder,uidValidity:m.uidValidity,uid:m.uid});
  const sameSource = (a,b) => !!a && !!b && ['accountId','receiveEpoch','folder','uidValidity','uid'].every(key => a[key] === b[key]);
  const saveProductivity = () => localStorage.setItem(productivityKey, JSON.stringify({savedViews,reminders,buffers:[...buffers.values()]}));
  const accountFor = id => { const account=accounts.find(a=>a.id===id);if(!account)throw '邮箱账户不存在';return account; };
  const exactSource = source => {
    const account=accountFor(source.accountId), message=find(source.accountId,source.uid,source.folder);
    if (source.receiveEpoch!==account.receiveEpoch || source.uidValidity!==20261019 || !message || !sameSource(source,message)) throw '原邮件身份已变化，请刷新';
    return message;
  };
  const targetsFor = spec => {
    if (spec.specVersion!==1 || !['all','fixed'].includes(spec.scope)) throw '搜索规则版本或范围无效';
    if (spec.scope==='all') {
      if (spec.targets?.length) throw '全部账户范围不能附带固定来源';
      return accounts.flatMap(a=>folders[a.id].filter(f=>spec.includeExcluded||!['junk','trash'].includes(f.role)).map(f=>({accountId:a.id,receiveEpoch:a.receiveEpoch,folder:f.path})));
    }
    if (!spec.targets?.length) throw '请指定搜索范围';
    return spec.targets.map(target=>{
      if(accountFor(target.accountId).receiveEpoch!==target.receiveEpoch||!folders[target.accountId].some(f=>f.path===target.folder))throw '保存范围已失效，请修复';
      return target;
    });
  };
  const sendChanged = record => { saveProductivity(); emitProductivity('send-record-changed',record); };
  const reminderChanged = reminder => { saveProductivity(); emitProductivity('mail-reminder-changed',reminder); };
  const armReminder = reminder => {
    if(reminder.state!=='scheduled')return;
    setTimeout(()=>{if(reminder.state==='scheduled'&&reminder.dueAt<=Date.now()){
      reminder.state=reminder.kind==='snooze'?'due':'checking';reminder.version++;reminderChanged(reminder);
    }},Math.min(2147483647,Math.max(0,reminder.dueAt-Date.now())));
  };
  const startMockSubmission = entry => {
    const r=entry.record;if(!['buffered','paused'].includes(r.status))return r;
    const account=accountFor(r.accountId);
    if(entry.fingerprint!==`${account.email}|${account.smtpHost}|${account.smtpPort}`){r.status='paused';r.error='演示：发件身份已变化';r.version++;sendChanged(r);return r;}
    clearTimeout(entry.timer);delete entry.timer;r.status='submitting';r.version++;sendChanged(r);
    setTimeout(()=>{
      if(r.status!=='submitting')return;
      r.status=['rejected','unknown'].includes(window.__mockSendOutcome)?window.__mockSendOutcome:'accepted';r.updatedAt=Date.now();r.version++;
      r.error=r.status==='accepted'?null:`演示：${r.status==='unknown'?'发送结果待确认，不自动重试':'服务器明确拒绝'}`;
      if(r.status==='accepted'){
        r.acceptedAt=Date.now();r.copyStatus='saved';window.__lastSent=structuredClone(entry.draft);
        if(entry.followupSeconds&&!reminders.some(m=>m.sendRecordId===r.id)){
          const reminder={id:`followup-${r.id}`,kind:'followup',accountId:r.accountId,receiveEpoch:account.receiveEpoch,source:null,sendRecordId:r.id,anchorMessageId:r.messageId,threadRootMessageId:r.messageId,anchors:[r.messageId],acceptedAt:r.acceptedAt,dueAt:r.acceptedAt+entry.followupSeconds*1000,state:'scheduled',version:1,createdAt:r.acceptedAt,notifiedAt:null,lastVerifiedAt:null,scope:[],coverage:[],error:null};
          reminders.push(reminder);reminderChanged(reminder);armReminder(reminder);
        }
      }
      sendChanged(r);
    },400);
    return r;
  };
  for(const entry of buffers.values()){
    if(entry.record.status==='buffered')entry.record.status='paused';
    if(entry.record.status==='submitting')entry.record.status='unknown';
    delete entry.timer;sendRecords.push(entry.record);sendRecordRaw.set(entry.record.id,entry.draft.body||'');
  }
  for(const reminder of reminders)armReminder(reminder);
  const parseAddresses = value => String(value||'').split(/[,;]/).map(addr=>addr.trim()).filter(Boolean).map(addr=>({name:'',addr}));
  const draftMessage = entry => ({subject:entry.draft.subject,from:{name:accountFor(entry.record.accountId).name,addr:entry.record.from},to:parseAddresses(entry.draft.to),cc:parseAddresses(entry.draft.cc),bcc:parseAddresses(entry.draft.bcc),date:entry.record.createdAt,html:entry.draft.htmlBody||null,text:entry.draft.body||'',hasRemote:false,attachments:(entry.draft.attachments||[]).map((a,index)=>({index,name:a.name||`演示附件${index+1}.pdf`,size:a.size||182344})),messageId:entry.record.messageId,references:[],receiptTo:entry.draft.requestReceipt?entry.record.from:null,receiptHandled:false});
  const mockPng='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aB9sAAAAASUVORK5CYII=';
  const attachmentRows = () => accounts.flatMap(a=>[...mailboxes[a.id].values()].flat()).filter(m=>m.attachment).flatMap(m=>[
    ['Q4 路线图-初稿.pdf','application/pdf',2481000],['数据附表.xlsx','application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',182000],['路线图配图.png','image/png',68],
  ].map(([filename,mime,size],partId)=>({source:sourceRef(m),partId,rawHash:[...`${m.accountId}/${m.folder}/${m.uid}`].map(c=>c.charCodeAt(0).toString(16).padStart(2,'0')).join('').slice(0,64).padEnd(64,'0'),parserVersion:1,filename,mime,size,sender:m.fromAddr,messageDate:m.date,availability:'unknown'})));
  const verifiedAttachment = item => {
    exactSource(item.source);const found=attachmentRows().find(row=>sameSource(row.source,item.source)&&row.partId===item.partId);
    if(!found||found.rawHash!==item.rawHash||found.parserVersion!==item.parserVersion)throw '附件原文或解析版本已改变，请刷新';return found;
  };
  const previewJobs=new Map(),cancelledPreviews=new Set();
  // Allows the browser harness to simulate closing a native Quick Look window; no OS process is launched.
  window.__mockCloseAttachmentPreview=requestId=>{if(previewJobs.delete(requestId))emitProductivity('attachment-preview-closed',{requestId,error:null});};
  const handlers = {
    get_sidebar_counts: ({accountId=null}={}) => {
      const count=value=>({value,exact:true,snapshotAt:Date.now()});
      return {accounts:accounts.filter(a=>!accountId||a.id===accountId).map(a=>{
        const catalog=folders[a.id]||[];
        const rows=catalog.map(f=>({folder:f.path,uidValidity:1,count:count(messages(a.id,f.path).length),
          starred:count(messages(a.id,f.path).filter(m=>m.flagged).length),
          attachments:count(attachmentRows().filter(item=>item.source.accountId===a.id&&item.source.folder===f.path).length)}));
        return {accountId:a.id,receiveEpoch:a.receiveEpoch,folders:rows,
          starred:count(messages(a.id).filter(m=>m.flagged).length),
          attachments:count(attachmentRows().filter(item=>item.source.accountId===a.id&&catalog.some(f=>f.path===item.source.folder&&!['junk','trash','drafts'].includes(f.role))).length),
          sendRecords:count(sendRecords.filter(r=>r.accountId===a.id).length),
          localDrafts:count([...buffers.values()].filter(entry=>entry.draftRef?.accountId===a.id).length),
          outbox:count(outbox.filter(r=>r.accountId===a.id).length)};
      })};
    },
    refresh_sidebar_counts: ({accountId,force,folders}={}) => {
      void force; void folders;
      const snapshot=handlers.get_sidebar_counts({accountId});
      emitProductivity('sidebarCounts',snapshot);return snapshot;
    },
    list_saved_views: () => savedViews.map(view=>{let repairReason=null;try{targetsFor(view.spec);}catch(error){repairReason=String(error);}return {...view,repairReason};}).sort((a,b)=>a.position-b.position||a.id.localeCompare(b.id)),
    save_saved_view: ({id,name,position=0,spec,expectedRevision}) => {
      targetsFor(spec);if(!name?.trim())throw '请填写名称';const old=savedViews.find(v=>v.id===id);
      if((id&&!old)||(old&&expectedRevision!==old.revision)||(!old&&expectedRevision!=null))throw '视图已更新，请刷新';
      const view={id:id||`view-${Date.now()}-${savedViews.length}`,name:name.trim(),position,revision:(old?.revision||0)+1,spec:structuredClone(spec),repairReason:null};
      savedViews=savedViews.filter(v=>v.id!==id).concat(view);saveProductivity();return view;
    },
    delete_saved_view: ({id,expectedRevision}) => {const view=savedViews.find(v=>v.id===id);if(!view||view.revision!==expectedRevision)throw '视图已更新，请刷新';savedViews=savedViews.filter(v=>v.id!==id);saveProductivity();},
    search_saved_view: ({id,spec,cursor}) => {
      const input=structuredClone(spec||savedViews.find(v=>v.id===id)?.spec);if(!input)throw '视图不存在';const targets=targetsFor(input);
      if(input.relativeDays){const start=new Date();start.setHours(0,0,0,0);start.setDate(start.getDate()-(input.relativeDays-1));input.after=start.getTime();const end=new Date();end.setDate(end.getDate()+1);end.setHours(0,0,0,0);input.before=end.getTime();}
      return mockSearch({...input,targets,cursor});
    },
    enqueue_send: ({draft,requestId,composeSessionId,composeRevision,undoSeconds=10,followupSeconds=null}) => {
      const account=accountFor(draft.accountId);if(![0,5,10,20,30].includes(undoSeconds))throw '缓冲时间无效';
      const payload=JSON.stringify({draft,composeSessionId,composeRevision,undoSeconds,followupSeconds});const old=[...buffers.values()].find(e=>e.requestId===requestId&&e.record.accountId===draft.accountId);
      if(old){if(old.payload!==payload)throw '发送请求内容冲突';return old.record;}
      const id=`mock-buffer-${draft.accountId}-${requestId}`,record={id,accountId:draft.accountId,from:account.email,subject:draft.subject,recipients:parseAddresses([draft.to,draft.cc,draft.bcc].filter(Boolean).join(',')).map(a=>a.addr),messageId:`${id}@example.test`,createdAt:Date.now(),updatedAt:Date.now(),status:'buffered',copyStatus:'pending',error:null,copyError:null,version:1,acceptedAt:null,deadline:Date.now()+undoSeconds*1000,scheduledId:null,previousId:null};
      const entry={record,draft:structuredClone(draft),requestId,payload,composeSessionId,followupSeconds,fingerprint:`${account.email}|${account.smtpHost}|${account.smtpPort}`};
      buffers.set(id,entry);sendRecords.unshift(record);sendRecordRaw.set(id,draft.body||'');sendChanged(record);
      localStorage.removeItem('mb.mock-compose.'+composeSessionId);entry.timer=setTimeout(()=>startMockSubmission(entry),undoSeconds*1000);return record;
    },
    cancel_buffered_send: ({sendId}) => {const entry=buffers.get(sendId);if(!entry)throw '发送记录不存在';const r=entry.record;if(r.status==='cancelled')return r;if(!['buffered','paused'].includes(r.status))throw '已开始发送，无法撤销';clearTimeout(entry.timer);delete entry.timer;r.status='cancelled';r.version++;sendChanged(r);return r;},
    send_buffered_now: ({sendId,expectedVersion}) => {const entry=buffers.get(sendId);if(!entry)throw '发送记录不存在';if(entry.record.version!==expectedVersion)throw '发送状态已更新';return startMockSubmission(entry);},
    restore_buffered_send: ({sendId,includeAttachments=true}) => {
      let entry=buffers.get(sendId);
      if(!entry){
        const record=sendRecords.find(r=>r.id===sendId&&['cancelled','rejected'].includes(r.status));
        if(record){
          entry={record,draft:{accountId:record.accountId,to:(record.recipients||[]).join(', '),subject:record.subject||'',body:sendRecordRaw.get(sendId)||'',attachments:[]},followupSeconds:null};
          buffers.set(sendId,entry);
        }
      }
      if(!entry||!['cancelled','rejected','paused'].includes(entry.record.status))throw '请先撤销发送';
      if(entry.record.status==='paused'){clearTimeout(entry.timer);delete entry.timer;entry.record.status='cancelled';entry.record.version++;sendChanged(entry.record);}
      const accountId=entry.record.accountId,folder='__local_drafts';
      entry.draftRef ||= {accountId,receiveEpoch:accountFor(accountId).receiveEpoch,folder,uid:nextUid++,uidValidity:null,messageId:entry.record.messageId,superseded:[]};
      saveProductivity();const message=draftMessage(entry);
      const attachments=includeAttachments===false?[]:message.attachments.map(a=>({token:`mock-restored-${sendId}-${a.index}`,name:a.name,size:a.size}));
      return {record:entry.record,message,attachments,draftRef:entry.draftRef,requestReceipt:!!entry.draft.requestReceipt,followupSeconds:entry.followupSeconds};
    },
    verify_unknown_send: ({id,sendId}) => {
      const targetId = sendId || id;
      const record = sendRecords.find(r=>r.id===targetId);
      if(!record)throw '发送记录不存在';
      const sentList = mailboxes[record.accountId]?.get('Sent') || [];
      if(record.messageId && sentList.some(m=>m.messageId===record.messageId)){
        record.status='accepted';record.copyStatus='saved';record.error=null;record.version=(record.version||0)+1;sendChanged(record);
      }
      return record;
    },
    notify_network_change: () => null,
    detect_proxy_suggestion: ({ targetHost = null, kind = null, excludeAccountId = null } = {}) => {
      const k = String(kind || "").trim().toLowerCase();
      if (["qq", "exmail", "163", "126"].includes(k)) return null;
      const host = String(targetHost || "").trim().toLowerCase().replace(/^\[|\]$/g, "");
      if (host) {
        if (!host.includes(".") || host === "localhost" || host === "127.0.0.1" || host === "::1"
          || host.endsWith(".cn") || host.endsWith(".local")
          || ["qq.com", "foxmail.com", "163.com", "126.com", "yeah.net", "sina.com", "aliyun.com"].some(d => host === d || host.endsWith("." + d))) {
          return null;
        }
      }
      const candidates = accounts.filter(a => a.id !== excludeAccountId && a.proxy?.enabled && a.proxy.host && a.proxy.port
        && !["offline", "error"].includes(window.__mockLive?.[a.id]?.state));
      if (candidates.length) {
        const same = candidates.find(a => !a.proxy.hasPassword && ((k && k !== "custom" && a.kind === k) || (host && (a.imapHost || "").toLowerCase() === host)));
        const donor = same || candidates.find(a => !a.proxy.hasPassword) || candidates[0];
        const p = donor.proxy;
        const pKind = p.kind === "http" ? "http" : "socks5";
        const matchCount = candidates.filter(a => (a.proxy.kind === "http" ? "http" : "socks5") === pKind && a.proxy.host === p.host && a.proxy.port === p.port).length;
        return {
          kind: pKind,
          host: p.host,
          port: Number(p.port),
          username: p.username || "",
          hasPassword: !!p.hasPassword,
          source: "account",
          sourceEmail: donor.email || null,
          matchCount,
        };
      }
      const sys = window.__mockSystemProxy;
      if (sys?.host && sys?.port) {
        return {
          kind: sys.kind === "http" ? "http" : "socks5",
          host: String(sys.host),
          port: Number(sys.port),
          username: String(sys.username || ""),
          hasPassword: !!sys.hasPassword,
          source: "system",
          sourceEmail: null,
          matchCount: 0,
        };
      }
      return null;
    },
    wake_offline_accounts: ({ accountId = null } = {}) => {
      const liveMap = window.__mockLive || {};
      let woken = 0;
      for (const a of accounts) {
        if (accountId && a.id !== accountId) continue;
        if (liveMap[a.id]?.state === "offline") woken++;
      }
      return woken;
    },
    list_mail_reminders: ({accountId}={}) => reminders.filter(r=>!accountId||r.accountId===accountId).sort((a,b)=>a.dueAt-b.dueAt),
    set_mail_snooze: ({source,dueAt,id,expectedVersion}) => {
      const mail=exactSource(source);if(dueAt<=Date.now())throw '请选择未来时间';if(['sent','drafts','junk','trash','outbox'].includes(folders[source.accountId].find(f=>f.path===source.folder)?.role))throw '此文件夹不支持稍后处理';
      const old=reminders.find(r=>sameSource(r.source,source));if(old&&(expectedVersion!==old.version||(id&&id!==old.id)))throw '提醒已更新，请刷新';
      const reminder=old||{id:`snooze-${Date.now()}-${reminders.length}`,kind:'snooze',accountId:source.accountId,receiveEpoch:source.receiveEpoch,source:sourceRef(mail),sendRecordId:null,createdAt:Date.now(),version:0,scope:[],coverage:[]};
      Object.assign(reminder,{dueAt,state:'scheduled',version:reminder.version+1,anchorMessageId:mail.messageId||'',anchors:mail.messageId?[mail.messageId]:[],notifiedAt:null,lastVerifiedAt:null,error:null});if(!old)reminders.push(reminder);reminderChanged(reminder);armReminder(reminder);return reminder;
    },
    update_mail_reminder: ({id,expectedVersion,action,dueAt}) => {
      const r=reminders.find(r=>r.id===id);if(!r||r.version!==expectedVersion)throw '提醒已更新，请刷新';
      if(action==='reschedule'){if(dueAt<=Date.now())throw '请选择未来时间';r.dueAt=dueAt;r.state='scheduled';r.notifiedAt=null;r.lastVerifiedAt=null;}
      else if(action==='restore'&&r.kind==='snooze')r.state='due';else if(action==='cancel')r.state='cancelled';else if(action==='complete')r.state='completed';else throw '无效提醒操作';
      r.version++;reminderChanged(r);armReminder(r);return r;
    },
    check_mail_reminders: ({accountId}={}) => {
      for(const account of accounts.filter(a=>!accountId||a.id===accountId)){
        emitProductivity('mail-reminder-scan',{accountId:account.id,state:'checking',processedHeaders:0});
        for(const r of reminders.filter(r=>r.accountId===account.id&&r.kind==='followup'&&['scheduled','checking','due'].includes(r.state)&&r.dueAt<=Date.now())){
          r.state=window.__mockRemindersOffline?'checking':'due';r.error=window.__mockRemindersOffline?'演示：离线，尚未完整核对':null;
          if(!r.error){r.scope=folders[account.id].filter(f=>['inbox','archive','other','all'].includes(f.role)).map(f=>f.path);r.lastVerifiedAt=Date.now();}r.version++;reminderChanged(r);
        }
        emitProductivity('mail-reminder-scan',{accountId:account.id,state:window.__mockRemindersOffline?'incomplete':'complete',processedHeaders:messages(account.id).length});
      }
      return handlers.list_mail_reminders({accountId});
    },
    cancel_mail_reminder_scan: ({accountId}) => emitProductivity('mail-reminder-scan',{accountId,state:'incomplete',processedHeaders:0}),
    list_attachments: ({input}) => {
      const targets=targetsFor({specVersion:1,scope:input.targets?.length?'fixed':'all',targets:input.targets||[]});
      let items=attachmentRows().filter(item=>targets.some(t=>t.accountId===item.source.accountId&&t.receiveEpoch===item.source.receiveEpoch&&t.folder===item.source.folder));
      const kind=item=>item.mime==='application/pdf'?'pdf':item.mime.startsWith('image/')?'image':item.filename.endsWith('.xlsx')?'spreadsheet':'other';
      items=items.filter(i=>(!input.kind||input.kind==='all'||kind(i)===input.kind)&&i.filename.toLowerCase().includes((input.query||'').toLowerCase())&&i.sender.toLowerCase().includes((input.sender||'').toLowerCase())&&(!input.after||i.messageDate>=input.after)&&(!input.before||i.messageDate<input.before)).sort((a,b)=>b.messageDate-a.messageDate||b.source.uid-a.source.uid||a.partId-b.partId);
      const offset=Number(input.cursor)||0,size=Math.max(1,Math.min(200,input.pageSize||100)),hasMore=items.length>offset+size;
      return {items:items.slice(offset,offset+size),hasMore,nextCursor:hasMore?String(offset+size):null,revision:1,catalogIncomplete:[],coverage:targets.map(t=>({...t,indexedMessages:messages(t.accountId,t.folder).length,parsedMessages:messages(t.accountId,t.folder).length,attachmentCount:attachmentRows().filter(i=>i.source.accountId===t.accountId&&i.source.folder===t.folder).length}))};
    },
    index_message_attachments: ({source}) => {exactSource(source);return attachmentRows().filter(item=>sameSource(item.source,source));},
    preview_attachment: ({requestId,item}) => {
      if(cancelledPreviews.has(requestId)||previewJobs.has(requestId))throw '预览已取消或请求重复';const row=verifiedAttachment(item);
      if(row.mime==='application/pdf'){previewJobs.set(requestId,row);return {requestId,kind:'nativePdf',filename:row.filename,mime:row.mime,dataUrl:null};}
      if(row.mime!=='image/png')throw '此类型暂不支持快速预览，请下载或用默认应用打开';return {requestId,kind:'image',filename:row.filename,mime:row.mime,dataUrl:mockPng};
    },
    cancel_attachment_preview: ({requestId}) => {cancelledPreviews.add(requestId);window.__mockCloseAttachmentPreview(requestId);},
    indexed_attachment_action: ({item,action}) => {const row=verifiedAttachment(item);if(!['open','save'].includes(action))throw '无效附件操作';window.__lastMockAttachmentAction={item:row,action};return `/Users/demo/Downloads/${row.filename}`;},
    compose_recovery_save: ({ input }) => {
      if([...buffers.values()].some(entry=>entry.composeSessionId===input.sessionId))throw '此写信会话已交给发送队列';
      const key = 'mb.mock-compose.' + input.sessionId;
      const previous = JSON.parse(localStorage.getItem(key) || 'null');
      if (previous?.deleted || (previous && previous.revision > input.revision)) throw '草稿版本已失效';
      localStorage.setItem(key, JSON.stringify(input));
      return { sessionId:input.sessionId, revision:input.revision, accountId:input.draft.accountId, subject:input.draft.subject };
    },
    compose_recovery_list: () => Object.keys(localStorage).filter(key => key.startsWith('mb.mock-compose.')).map(key => JSON.parse(localStorage.getItem(key))).filter(record => !record.deleted).map(record => ({ sessionId:record.sessionId,revision:record.revision,accountId:record.draft.accountId,subject:record.draft.subject })),
    compose_recovery_restore: ({ sessionId }) => {
      const record = JSON.parse(localStorage.getItem('mb.mock-compose.' + sessionId) || 'null');
      if (!record || record.deleted) throw '草稿不存在';
      return { ...record, attachments:(record.draft.attachments || []).map((a,i) => ({token:a.token || `recovered-${i}`,name:`恢复附件${i+1}`,size:1})) };
    },
    compose_recovery_remove: ({ sessionId, revision }) => localStorage.setItem('mb.mock-compose.' + sessionId, JSON.stringify({sessionId,revision,deleted:true})),
    search_mail: ({input}) => mockSearch(input),
    list_saved_folders: ({accountId}) => folders[accountId],
    list_saved_messages: ({accountId,folder,cursor}) => mockSearch({scope:"folder",accountId,folder,query:"",cursor}),
    get_message_ref: ({source,localOnly}) => {
      if(source.uidValidity!==20261019 || source.receiveEpoch!==1) throw "原邮件身份已变化";
      const old = find(source.accountId,source.uid,source.folder)?.seen;
      const message = handlers.get_message(source);
      if(localOnly) { find(source.accountId,source.uid,source.folder).seen=old; message.receiptTo=null; }
      return {message,source,localOnly,readMarked:!localOnly,snapshotAt:localOnly?Date.now():null};
    },
    notification_ready: () => null,
    choose_attachment_app: () => null,
    snapshot: () => ({
      accounts,
      autoDownloads,
      bulkDownloads,
      live: {
        a1: { state: "online", detail: "实时推送", unread: messages("a1").filter((m) => !m.seen).length, inbox: messages("a1") },
        a2: { state: "online", detail: "实时推送", unread: messages("a2").filter((m) => !m.seen).length, inbox: messages("a2") },
      },
    }),
    list_folders: ({ accountId }) => [...folders[accountId], ...(outbox.some((i) => i.accountId === accountId) ? [{ path: "__outbox", name: "定时发送", role: "outbox" }] : [])],
    check_mail: () => new Promise((resolve) => setTimeout(() => resolve(location.search.includes("check-new") ? 1 : 0), 600)),
    list_messages: ({ accountId, folder, flaggedOnly, unreadOnly, before }) => folder === "__outbox"
      ? outbox.filter((i) => i.accountId === accountId).map((i) => ({ accountId, folder, uid: i.id, fromName: "我", fromAddr: accounts.find((a) => a.id === accountId).email, to: i.to, subject: i.subject, date: i.sendAt, seen: true, flagged: false, attachment: false, recipients: [] }))
      : ((flaggedOnly && folder === "[Gmail]/All Mail" && !messages(accountId, folder).length)
          ? messages(accountId, "INBOX")
          : messages(accountId, folder))
      .filter(m => (!flaggedOnly || m.flagged) && (!unreadOnly || !m.seen) && (!before || m.uid < before))
      .map((m) => ({ recipients: [accounts.find((a) => a.id === accountId)?.email].filter(Boolean), ...m })),
    get_previews: ({ accountId, folder, uids }) => uids.map((u) => ({ uid: u, text: find(accountId, u, folder)?._prev || "" })),
    thread_messages: ({ accountId, folder, uid }) => {
      const open = find(accountId, uid, folder);
      if (!open?.messageId) return open ? [open] : [];
      const ids = new Set([open.messageId, open.inReplyTo, ...(open.references || [])].filter(Boolean));
      const root = open.references?.[0] || open.inReplyTo || open.messageId;
      // 和后端一样只找当前文件夹、收件箱、已发送和归档
      const searched = new Set([folder, "INBOX", ...folders[accountId].filter((f) => f.role === "sent" || f.role === "archive").map((f) => f.path)]);
      const all = [...mailboxes[accountId].entries()].filter(([path]) => searched.has(path)).flatMap(([, list]) => list);
      const hit = (m) => ids.has(m.messageId) || m.references?.includes(root) || m.references?.includes(open.messageId) || m.inReplyTo === open.messageId;
      return all.filter(hit).sort((a, b) => a.date - b.date);
    },
    prefetch_message: () => false,
    prefetch_message_view: ({ source }) => {
      try {
        if (!source || source.uidValidity !== 20261019 || source.receiveEpoch !== 1) return null;
        const old = find(source.accountId, source.uid, source.folder)?.seen;
        const message = handlers.get_message(source);
        if (find(source.accountId, source.uid, source.folder)) find(source.accountId, source.uid, source.folder).seen = old;
        message.receiptTo = null;
        return message;
      } catch {
        return null;
      }
    },
    get_message: ({ accountId, folder, uid }) => {
      if(folder==='__local_drafts'){
        const entry=[...buffers.values()].find(e=>e.draftRef?.accountId===accountId&&e.draftRef.uid===uid);
        if(!entry)throw '恢复草稿不存在';return draftMessage(entry);
      }
      if (folder === "__outbox") {
        const i = outbox.find((x) => x.accountId === accountId && x.id === uid);
        if (!i) throw "这封定时邮件已经发出或取消";
        return { subject: i.subject, from: { name: "我", addr: accounts.find((a) => a.id === accountId).email }, to: [{ name: "", addr: i.to }], cc: [], bcc: [], date: i.sendAt, html: i.draft.htmlBody || null, text: i.draft.body, hasRemote: false, attachments: [], messageId: null, references: [], receiptTo: null, receiptHandled: false };
      }
      const m = find(accountId, uid, folder);
      if (!m) throw "邮件不存在，请刷新后再试";
      m.seen = true;
      const isNews = m.fromAddr.includes("nesslabs");
      return {
        subject: m.subject, from: { name: m.fromName, addr: m.fromAddr },
        to: messageRecipients(accountId), cc: [],
        date: m.date, html: isNews ? html : null,
        text: messageText(m),
        hasRemote: isNews, attachments: m.attachment ? [{ index: 0, name: "Q4 路线图-初稿.pdf", size: 2_481_000 }, { index: 1, name: "数据附表.xlsx", size: 182_000 }, {index:2,name:"路线图配图.png",size:68}] : [],
        messageId: m.messageId || `m${m.uid}@example.test`, references: m.references || [], uidValidity: 20261019,
        // 陈静的邮件请求了已读回执
        receiptTo: m.fromAddr.startsWith("chenjing") ? m.fromAddr : null, receiptHandled: !!m._receiptHandled,
      };
    },
    send_receipt: ({ accountId, folder, uid }) => { const m = find(accountId, uid, folder); m._receiptHandled = true; window.__receipts = [...(window.__receipts || []), "sent"]; return null; },
    ignore_receipt: ({ accountId, folder, uid }) => { const m = find(accountId, uid, folder); m._receiptHandled = true; window.__receipts = [...(window.__receipts || []), "ignored"]; return null; },
    templates_list: () => templates,
    templates_save: ({ templates: next }) => {
      const names = new Set();
      for (const [i, t] of next.entries()) {
        t.name = t.name.trim();
        if (!t.name) throw "模板需要一个名称";
        if (names.has(t.name)) throw `已经有名为「${t.name}」的模板`;
        names.add(t.name);
        t.id ||= `t${Date.now()}-${i}`;
      }
      templates = next;
      return templates;
    },
    schedule_mail: ({ draft, sendAt }) => {
      if (sendAt < Date.now() + 60e3) throw "定时发送的时间至少要在一分钟之后";
      const item = { accountId: draft.accountId, id: ++outboxId, sendAt, created: Date.now(), subject: draft.subject, to: draft.to, recipients: [draft.to], attempts: 0, lastError: null, draft };
      outbox.push(item);
      emitOutbox({ accountId: item.accountId, id: item.id, state: "scheduled" });
      return item;
    },
    outbox_list: ({ accountId }) => outbox.filter((i) => !accountId || i.accountId === accountId),
    outbox_reschedule: ({ accountId, id, sendAt }) => {
      if (sendAt < Date.now() + 60e3) throw "定时发送的时间至少要在一分钟之后";
      const i = outbox.find((x) => x.accountId === accountId && x.id === id);
      Object.assign(i, { sendAt, attempts: 0, lastError: null });
      emitOutbox({ accountId, id, state: "scheduled" });
      return i;
    },
    outbox_send_now: ({ accountId, id }) => {
      const i = outbox.find((x) => x.accountId === accountId && x.id === id);
      outbox = outbox.filter((x) => x !== i);
      mailboxes[accountId].get("Sent").unshift({ accountId, receiveEpoch: 1, uidValidity: 20261019, folder: "Sent", uid: ++nextUid, fromName: "我", fromAddr: accounts.find((a) => a.id === accountId).email, to: i.to, subject: i.subject, date: Date.now(), seen: true, flagged: false, attachment: false });
      sendRecord(i.draft, `scheduled-${accountId}-${id}`, id);
      emitOutbox({ accountId, id, state: "sent", detail: i.subject });
      return null;
    },
    outbox_cancel: ({ accountId, id }) => {
      const i = outbox.find((x) => x.accountId === accountId && x.id === id);
      outbox = outbox.filter((x) => x !== i);
      mailboxes[accountId].get("Drafts").unshift({ accountId, receiveEpoch: 1, uidValidity: 20261019, folder: "Drafts", uid: ++nextUid, fromName: "我", fromAddr: accounts.find((a) => a.id === accountId).email, to: i.to, subject: i.subject, date: Date.now(), seen: true, flagged: false, attachment: false });
      emitOutbox({ accountId, id, state: "cancelled" });
      return { accountId, folder: "Drafts", uid: nextUid, receiveEpoch: accounts.find(a => a.id === accountId)?.receiveEpoch ?? 1, uidValidity: 20261019, messageId: "" };
    },
    list_mail_operations: () => [...operationHistory.values()].reverse(),
    execute_mail_operation: ({request}) => {
      if (operationHistory.has(request.operationId)) return operationHistory.get(request.operationId);
      const result={operationId:request.operationId,items:[],undoToken:null,expiresAt:0};
      for(const source of request.items) {
        const m=find(source.accountId,source.uid,source.folder);
        if(!m || source.receiveEpoch!==(accounts.find(a=>a.id===source.accountId)?.receiveEpoch||1) || source.uidValidity!==(m.uidValidity||1)) {
          result.items.push({source,status:'failed',message:'邮件身份已变化，请刷新重选'}); continue;
        }
        if(location.search.includes('move-error')) { result.items.push({source,status:'unknown',message:'连接中断，请刷新核对'}); continue; }
        if(['seen','flagged'].includes(request.action)) { m[request.action]=request.value; result.items.push({source,status:'succeeded',message:'已完成'}); continue; }
        const destination=request.target || folders[source.accountId].find(f=>f.role===request.action)?.path || (request.action==='archive'?folders[source.accountId].find(f=>f.role==='all')?.path:null);
        const permanent=request.action==='trash' && folders[source.accountId].some(f=>f.role==='trash' && f.path===source.folder);
        if(permanent && !request.permanentConfirmed) { result.items.push({source,status:'failed',message:'彻底删除需要确认'}); continue; }
        if(!permanent && (!mailboxes[source.accountId].has(destination) || destination===source.folder)) { result.items.push({source,status:'failed',message:'目标文件夹不可用'}); continue; }
        const target=permanent?null:{...source,folder:destination,uid:++nextUid,uidValidity:20261019};
        if(target) messages(source.accountId,destination).push({...m,...target});
        mailboxes[source.accountId].set(source.folder,messages(source.accountId,source.folder).filter(item=>item!==m));
        result.items.push({source,status:'succeeded',message:'已完成',undo:target?{original:source,destination:target}:null});
      }
      if(result.items.some(i=>i.undo)) { result.undoToken=request.operationId; result.expiresAt=Date.now()+10000; }
      operationHistory.set(request.operationId,result);
      return result;
    },
    undo_mail_operation: ({token}) => {
      const original=operationHistory.get(token);
      if(!original?.undoToken || original.expiresAt<=Date.now()) throw '撤销已过期或已执行';
      original.undoToken=null;
      const items=[];
      for(const [i,item] of original.items.entries()) if(item.undo) {
        const r=handlers.execute_mail_operation({request:{operationId:`undo:${token}:${i}`,action:'move',items:[item.undo.destination],target:item.undo.original.folder}});
        items.push(...r.items);
      }
      return {operationId:`undo:${token}`,items};
    },
    set_flag: ({ accountId, folder, uids, flag, value }) => {
      for (const uid of uids) {
        const m = find(accountId, uid, folder);
        if (m) m[flag === "seen" ? "seen" : "flagged"] = value;
      }
      return null;
    },
    move_messages: ({ accountId, folder, uids, role, target }) => {
      if (location.search.includes("move-error")) throw "移动失败：连接中断，请刷新查看邮件所在位置";
      const destination = target || folders[accountId].find(f => f.role === role)?.path || (role === "archive" ? folders[accountId].find(f => f.role === "all")?.path : null);
      const permanent = role === "trash" && folder === "Trash";
      if (!permanent && (!destination || !mailboxes[accountId].has(destination))) throw "目标文件夹不存在";
      const source = messages(accountId, folder);
      if (!uids.every(uid => source.some(m => m.uid === uid))) throw "邮件不存在，请刷新后再试";
      if (!permanent) messages(accountId, destination).push(...source.filter(m => uids.includes(m.uid)).map(m => ({ ...m, folder: destination, uid: nextUid++ })));
      mailboxes[accountId].set(folder, source.filter(m => !uids.includes(m.uid)));
      return null;
    },
    create_folder: ({ accountId, name }) => {
      name = name.trim();
      if (!name) throw "请输入文件夹名称";
      if (/[\/\r\n]/.test(name)) throw "文件夹名称不能包含斜线或换行";
      if (folders[accountId].some(f => f.name.toLowerCase() === name.toLowerCase())) throw "同名文件夹已存在，请换个名称";
      const folder = { path: name, name, role: "other" };
      folders[accountId].push(folder);
      mailboxes[accountId].set(folder.path, []);
      return folder;
    },
    set_body_cache: ({ accountId, settings }) => {
      const a = accounts.find(a => a.id === accountId);
      a.bodyCache = settings;
      return a;
    },
    body_cache_status: ({ accountId }) => {
      const a = accounts.find(a => a.id === accountId);
      const limit = (a.bodyCache?.limitMb || 2048) * 1024 * 1024;
      return { state: "done", done: 412, total: 412, archived: 120, cachedCount: 436, cachedBytes: 367_001_600, limitBytes: limit, detail: "" };
    },
    refresh_body_cache: ({ accountId }) => {
      const a = accounts.find(a => a.id === accountId);
      const limit = (a.bodyCache?.limitMb || 2048) * 1024 * 1024;
      let done = 412;
      const tick = setInterval(() => {
        done += 37;
        const finished = done >= 860;
        for (const l of mailListeners) l({ payload: { type: "bodyCache", accountId, state: finished ? "done" : "running", done: Math.min(done, 860), total: 860, cachedCount: 436 + done - 412, cachedBytes: 367_001_600 + (done - 412) * 180_000, limitBytes: limit, detail: "" } });
        if (finished) clearInterval(tick);
      }, 400);
      return { state: "waiting", done: 412, total: 860, cachedCount: 436, cachedBytes: 367_001_600, limitBytes: limit, detail: "" };
    },
    archive_status: ({ accountId }) => mockArchives(accountId),
    add_archive_dir: ({ accountId, directory }) => {
      mockArchives(accountId).push({ path: directory, kind: "bulk", online: true, removable: true });
      return mockArchives(accountId);
    },
    remove_archive_dir: ({ accountId, path }) => {
      archiveDirs[accountId] = mockArchives(accountId).filter(d => d.path !== path);
      return archiveDirs[accountId];
    },
    save_signature: ({ accountId, signature }) => {
      const a = accounts.find(a => a.id === accountId);
      a.signature = signature;
      return a;
    },
    set_account_alias: ({ accountId, alias }) => {
      const a = accountFor(accountId);
      a.alias = normalizeMockAlias(alias);
      return { ...a, proxy: a.proxy ? { ...a.proxy } : undefined };
    },
    choose_download_directory: () => {
      if (location.search.includes("directory-error")) throw "无法打开文件夹选择器";
      return location.search.includes("directory-cancel") ? null : "/Users/me/Documents/邮件归档";
    },
    start_bulk_download: ({ accountId, directory, inheritFilters = false }) => {
      const a = accounts.find(a => a.id === accountId);
      if (!a) throw "邮箱账户不存在";
      if (bulkActive(bulkDownloads[accountId])) throw "此账号已有全量下载任务正在运行";
      if (!directory?.startsWith("/")) throw "请选择有效的本地文件夹";
      if (location.search.includes("bulk-error")) throw "无法开始下载：目录不可写，请选择其他文件夹";
      const archiveKey = `${accountId}|${directory}`;
      if (!bulkArchives.has(archiveKey)) bulkArchives.set(archiveKey, new Set());
      const filterMode = inheritFilters ? a.autoDownload.filterMode : "none";
      const keywordScope = filterMode === "none" ? "any" : a.autoDownload.keywordScope;
      const fieldKeywords = Object.fromEntries(fieldKeys.map(key => [key, a.autoDownload.fieldKeywords[key].map(word => word.toLowerCase())]));
      const job = { archive: bulkArchives.get(archiveKey), cancelled: false, keywords: a.autoDownload.keywords.map(word => word.toLowerCase()), fieldKeywords, folders: structuredClone(folders[accountId]), plan: [] };
      bulkJobs.set(accountId, job);
      const status = { ...bulkIdle(), state: "preparing", detail: "正在读取所有文件夹…", inheritFilters, filterMode, keywordScope, directory: `${directory}/${a.email}`, folderCount: folders[accountId].length };
      publishBulk(accountId, status);
      setTimeout(() => scanBulkFolder(accountId, job), 100);
      return status;
    },
    cancel_bulk_download: ({ accountId }) => {
      if (!accounts.some(a => a.id === accountId)) throw "邮箱账户不存在";
      const previous = bulkDownloads[accountId], job = bulkJobs.get(accountId);
      if (!bulkActive(previous) || !job || job.cancelled) return previous;
      job.cancelled = true;
      const status = { ...previous, state: "cancelling", detail: "正在取消，已保存的邮件会保留…" };
      publishBulk(accountId, status);
      setTimeout(() => {
        if (bulkJobs.get(accountId) !== job) return;
        publishBulk(accountId, { ...status, state: "cancelled", detail: "已取消，已保存的邮件已保留" });
        bulkJobs.delete(accountId);
      }, 100);
      return status;
    },
    save_auto_download: ({ accountId, enabled, directory, filterMode, keywords, keywordScope, fieldKeywords }) => {
      const a = accounts.find(a => a.id === accountId);
      if (!a) throw "邮箱账户不存在";
      if (location.search.includes("auto-save-error")) throw "保存失败：目录不可写，请选择其他文件夹";
      if (enabled && (!directory.startsWith("/") || /[\x00-\x1f]/.test(directory))) throw "请选择文件夹或输入有效的完整路径";
      filterMode = filterMode ?? a.autoDownload.filterMode;
      keywordScope = keywordScope ?? a.autoDownload.keywordScope;
      if (!["none", "whitelist", "blacklist"].includes(filterMode)) throw "请选择有效的关键词过滤模式";
      if (!["any", "fields"].includes(keywordScope)) throw "请选择有效的关键词匹配方式";
      const normalized = normalizeKeywords(keywords ?? a.autoDownload.keywords);
      const fields = fieldKeywords ?? a.autoDownload.fieldKeywords;
      const normalizedFields = Object.fromEntries(fieldKeys.map(key => [key, normalizeKeywords(fields[key] ?? [])]));
      const fieldCount = Object.values(normalizedFields).reduce((count, words) => count + words.length, 0);
      if (fieldCount > 100) throw "四个字段合计最多可设置 100 个关键词";
      if (filterMode !== "none" && !(keywordScope === "fields" ? fieldCount : normalized.length)) throw "请至少填写一个关键词，或选择不过滤";
      a.autoDownload = { enabled, directory, filterMode, keywords: normalized, keywordScope, fieldKeywords: normalizedFields };
      autoDownloads[accountId] = enabled
        ? { state: "waiting", detail: "等待新邮件", savedCount: 0 }
        : { state: "disabled", detail: "未开启自动下载", savedCount: 0 };
      if (enabled && location.search.includes("auto-runtime-error")) autoDownloads[accountId] = { state: "error", detail: "自动下载失败：磁盘已满，将自动重试", savedCount: 0 };
      for (const listener of mailListeners) listener({ payload: { type: "autoDownload", accountId, ...structuredClone(autoDownloads[accountId]) } });
      return a;
    },
    save_message: ({ accountId, folder, uid }) => {
      if (location.search.includes("download-error")) throw "邮件保存失败：下载文件夹不可写";
      const m = find(accountId, uid, folder);
      if (!m) throw "邮件不存在，请刷新后再试";
      const clean = m.subject.replace(/[\x00-\x1f\x7f-\x9f]/g, "").replace(/[\\/:*?"<>|]/g, "_").replace(/^[.\s]+|[.\s]+$/g, "");
      let stem = "", bytes = 0;
      for (const character of clean) {
        const point = character.codePointAt(0), length = point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
        if (bytes + length > 180) break;
        stem += character; bytes += length;
      }
      if (!stem) stem = `邮件-${uid}`;
      for (let index = 1; ; index++) {
        const path = `/Users/me/Downloads/${stem}${index === 1 ? "" : ` (${index})`}.eml`;
        if (manualDownloadPaths.has(path)) continue;
        manualDownloadPaths.add(path);
        return path;
      }
    },
    set_badge: () => null, open_link: ({ url } = {}) => { window.__lastOpenedLink = url || null; return null; },
    get_rules: () => structuredClone(rules),
    save_rules: ({ rules: next }) => {
      for (const [i, r] of next.entries()) {
        if (!r.conditions?.length) throw `「${r.name || "规则"}」至少需要一个条件`;
        if (!r.actions.moveTo && !r.actions.markRead && !r.actions.flag) throw `「${r.name || "规则"}」至少需要一个动作`;
        r.name = r.name.trim() || `规则 ${i + 1}`;
        r.id ||= `r${Date.now()}-${i}`;
      }
      rules = structuredClone(next);
      return structuredClone(rules);
    },
    run_rules: ({ accountId }) => {
      const mine = rules.filter((r) => r.enabled && r.accountId === accountId);
      if (!mine.length) throw "这个账号还没有启用的规则";
      const hit = (r, m) => {
        const test = (c) => {
          if (c.field === "attachment") return m.attachment === (c.op !== "notContains");
          const values = c.field === "from" ? [m.fromName, m.fromAddr] : c.field === "to" ? [m.to] : [m.subject];
          const v = c.value.toLowerCase();
          const any = values.some((x) => (c.op === "equals" ? x.toLowerCase() === v : x.toLowerCase().includes(v)));
          return c.op === "notContains" ? !any : any;
        };
        return r.matchAll ? r.conditions.every(test) : r.conditions.some(test);
      };
      let matched = 0, moved = 0;
      const box = mailboxes[accountId];
      for (const m of [...messages(accountId)].slice(0, 500)) {
        const applied = mine.filter((r) => hit(r, m));
        if (!applied.length) continue;
        matched++;
        if (applied.some((r) => r.actions.markRead)) m.seen = true;
        if (applied.some((r) => r.actions.flag)) m.flagged = true;
        const target = applied.find((r) => r.actions.moveTo)?.actions.moveTo;
        if (target) {
          box.set("INBOX", messages(accountId).filter((x) => x !== m));
          if (!box.has(target)) box.set(target, []);
          box.get(target).unshift({ ...m, folder: target });
          moved++;
        }
      }
      return { matched, moved, errors: [] };
    },
    get_prefs: () => structuredClone(prefs),
    save_prefs: ({ prefs: next }) => {
      if (![next.dndStart, next.dndEnd].every((t) => /^([01]\d|2[0-3]):[0-5]\d$/.test(String(t).trim()))) throw "免打扰时间格式应为 HH:MM";
      if (![0,5,10,20,30].includes(next.undoSendSeconds)) throw "缓冲时间无效";
      localStorage.setItem('mb.mock-prefs', JSON.stringify(next));
      prefs = structuredClone(next);
      return structuredClone(prefs);
    },
    attachment_open_with: () => ({ path: "/tmp/季度路线图.pdf", recommended: [
      { name: "预览", path: "/System/Applications/Preview.app", icon: null, isDefault: true },
      { name: "Google Chrome", path: "/Applications/Google Chrome.app", icon: null, isDefault: false },
      { name: "WPS Office", path: "/Applications/wpsoffice.app", icon: null, isDefault: false },
    ], installed: [] }),
    open_attachment: () => null, open_attachment_with_app: () => null, reveal_attachment: () => null,
    save_attachment: () => "/Users/me/Downloads/附件.pdf", send_mail: ({ draft, sendId }) => { window.__lastSent = draft; return new Promise((r) => setTimeout(() => r(sendRecord(draft, sendId || `mock-${Date.now()}`)), 600)); },
    list_send_records: ({ accountId, offset = 0 } = {}) => sendRecords.filter(r=>!accountId || r.accountId===accountId).slice(offset, offset+100),
    list_active_sends: () => sendRecords.filter(r=>['buffered','paused','submitting'].includes(r.status)),
    read_send_record: ({ sendId }) => { const record = sendRecords.find(r=>r.id===sendId); if (!record) throw '发送记录不存在'; return { record, text:sendRecordRaw.get(sendId), raw:`Subject: ${record.subject}\r\n\r\n${sendRecordRaw.get(sendId)}`, truncated:false }; },
    export_send_record: ({ sendId }) => { if (!sendRecords.some(r=>r.id===sendId)) throw '发送记录不存在'; return `/Users/demo/Downloads/${sendId}.eml`; },
    retry_send_copy: ({ sendId }) => { const record = sendRecords.find(r=>r.id===sendId); if (record?.status !== 'accepted') throw '发送结果尚未确认'; record.copyStatus='saved'; record.copyError=null; return record; },
    resend_record: ({ sendId, confirmed }) => { if (!confirmed) throw '需要明确确认'; const previous=sendRecords.find(r=>r.id===sendId); if (!previous || !['prepared','rejected','unknown'].includes(previous.status)) throw '不能重复发送'; const old=sendRecords.find(r=>r.previousId===sendId); if (old) return old; const record=sendRecord({accountId:previous.accountId,to:previous.recipients.join(','),subject:previous.subject,body:sendRecordRaw.get(sendId)}, `resend-${Date.now()}`); record.previousId=sendId; return record; },
    pick_attachments: () => [{ token: `mock-${Date.now()}`, name: "季度报价.pdf", size: 182344 }],
    save_draft: ({ draft }) => ({ accountId: draft.accountId, folder: "Drafts", uid: Date.now() % 100000, receiveEpoch: accounts.find(a => a.id === draft.accountId)?.receiveEpoch ?? 1, uidValidity: 20261019, messageId: `<mock-${Date.now()}@mailbeacon>` }),
    delete_draft: () => null,
    draft_attachments: ({accountId,folder,uid,indices=[]}) => {
      if(folder!=='__local_drafts')return [];
      const entry=[...buffers.values()].find(e=>e.draftRef?.accountId===accountId&&e.draftRef.uid===uid);
      if(!entry)throw '恢复草稿不存在';return draftMessage(entry).attachments.filter(a=>indices.includes(a.index)).map(a=>({token:`mock-restored-${entry.record.id}-${a.index}`,name:a.name,size:a.size}));
    }, release_attachments: () => null,
    contacts_suggest: ({ query }) => {
      const q = query.toLowerCase();
      const people = mockContacts.filter((c) => c.name.toLowerCase().includes(q) || c.emails.some((e) => e.includes(q)))
        .map((c) => ({ kind: "contact", name: c.name, email: c.emails[0], groupId: null, members: [] }));
      const groups = mockGroups.filter((g) => g.name.toLowerCase().includes(q)).map((g) => ({
        kind: "group", name: g.name, email: "", groupId: g.id,
        members: g.members.map((id) => mockContacts.find((c) => c.id === id)).filter(Boolean).map((c) => `${c.name} <${c.emails[0]}>`),
      }));
      return people.concat(groups).slice(0, 8);
    },
    contacts_forget: () => null,
    contacts_list: ({ query }) => mockContacts.filter((c) => !query || JSON.stringify(c).toLowerCase().includes(query.toLowerCase())),
    contact_save: ({ contact }) => {
      if (contact.id) Object.assign(mockContacts.find((c) => c.id === contact.id), contact);
      else mockContacts.push({ ...contact, id: ++mockSeq });
      return contact.id || mockSeq;
    },
    contact_delete: ({ id }) => { mockContacts = mockContacts.filter((c) => c.id !== id); return null; },
    groups_list: () => mockGroups,
    group_save: ({ id, name }) => { if (id) mockGroups.find((g) => g.id === id).name = name; else mockGroups.push({ id: ++mockSeq, name, members: [] }); return id || mockSeq; },
    group_delete: ({ id }) => { mockGroups = mockGroups.filter((g) => g.id !== id); return null; },
    group_members_set: ({ id, members }) => { mockGroups.find((g) => g.id === id).members = members; return null; },
    contacts_import: () => ({ added: 2, updated: 0, skipped: 0 }),
    contacts_export: () => "/Users/me/Documents/MailBeacon 通讯录.vcf",
    clean_html: ({ html }) => html.replace(/<(script|style|iframe)[\s\S]*?<\/\1>/gi, "").replace(/\son\w+="[^"]*"/gi, ""),
    pick_inline_image: () => "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aB9sAAAAASUVORK5CYII=",
    fetch_mail_image: ({ accountId = null, url } = {}) => {
      if (!url || !/^https?:\/\//i.test(String(url))) throw "无效的远程图片地址";
      window.__lastFetchedMailImage = { accountId, url };
      if (String(url).includes("fail-image")) throw "演示：远程图片加载失败";
      return { dataUrl: mockPng, mime: "image/png" };
    },
    open_inline_image: ({ src, accountId = null } = {}) => {
      if (!src || !String(src).trim()) throw "无效的图片地址";
      window.__lastOpenedInlineImage = { src, accountId };
      return null;
    },
    save_inline_image: ({ src, accountId = null, suggestedName = null } = {}) => {
      if (!src || !String(src).trim()) throw "无效的图片地址";
      const base = String(suggestedName || "image.png").replace(/[\\/:*?"<>|\x00-\x1f]/g, "_").trim() || "image.png";
      const file = /\.[a-z0-9]{2,5}$/i.test(base) ? base : `${base}.png`;
      let path = `/Users/me/Downloads/${file}`;
      for (let i = 1; manualDownloadPaths.has(path); i++) {
        const dot = file.lastIndexOf(".");
        path = `/Users/me/Downloads/${file.slice(0, dot)} (${i})${file.slice(dot)}`;
      }
      manualDownloadPaths.add(path);
      window.__lastSavedInlineImage = { src, accountId, suggestedName, path };
      return path;
    },
    test_account_connection: ({ accountId, input }) => {
      const existing = accounts.find(a => a.id === accountId);
      if (input.proxy) applyMockProxy(existing?.proxy, input.proxy);
      if (input.proxy?.enabled && String(input.proxy.host || "").includes("fail")) {
        return {
          receive: { ok: false, detail: "演示：代理连接失败" },
          send: { ok: false, detail: "演示：代理连接失败" },
        };
      }
      return {
        receive: { ok: input.password !== 'wrong', detail: input.password === 'wrong' ? '演示：授权码错误' : '演示：收信连接正常' },
        send: { ok: !String(input.smtpHost || '').includes('fail'), detail: '演示：SMTP 连接失败' },
      };
    },
    update_account_connection: ({ accountId, input }) => {
      const a = accounts.find(a => a.id === accountId);
      if (!a) throw '账户不存在';
      if (input.password === 'storage-error') throw '演示：本地凭据无法保存，仍保留旧设置';
      const proxy = input.proxy ? applyMockProxy(a.proxy, input.proxy) : { ...defaultProxy(), ...(a.proxy || {}) };
      const next = { ...a, ...input, proxy, connectionRevision: (a.connectionRevision || 1) + 1, receiveEpoch: a.receiveEpoch || 1 };
      const prefix = a.receiveProtocol === 'pop3' ? 'pop3' : 'imap';
      if ((a[prefix + 'Host'] && input[prefix + 'Host'] !== a[prefix + 'Host']) || (a[prefix + 'Port'] && input[prefix + 'Port'] !== a[prefix + 'Port'])) next.receiveEpoch++;
      delete next.password; delete next.expectedRevision;
      Object.assign(a, next);
      setTimeout(() => { for (const l of mailListeners) l({ payload: { type: 'status', accountId, state: 'online', detail: '演示：已重新连接', connectionRevision: next.connectionRevision, receiveEpoch: next.receiveEpoch } }); }, 20);
      return { ...next, proxy: { ...proxy } };
    },
    reconnect_account: ({ accountId }) => {
      const a = accounts.find(a => a.id === accountId);
      if (!a) throw '账户不存在';
      a.connectionRevision = (a.connectionRevision || 1) + 1;
      setTimeout(() => { for (const l of mailListeners) l({ payload: { type: 'status', accountId, state: 'online', detail: '演示：已重新连接', connectionRevision: a.connectionRevision, receiveEpoch: a.receiveEpoch || 1 } }); }, 20);
      return { ...a };
    },
    add_account: ({ input = {} } = {}) => {
      const proxy = applyMockProxy(null, input.proxy);
      if (!window.__mockAllowAddAccount) throw "登录失败：LOGIN failed（请确认填的是授权码/应用专用密码，并已开启 IMAP）";
      const id = `a${accounts.length + 1}`;
      const created = {
        id,
        kind: input.kind || "custom",
        email: String(input.email || "").trim(),
        name: String(input.name || "").trim() || String(input.email || "").trim(),
        alias: "",
        signature: "",
        receiveProtocol: input.receiveProtocol === "pop3" ? "pop3" : "imap",
        receiveEpoch: 1,
        connectionRevision: 1,
        imapHost: input.imapHost || "imap.example.test",
        imapPort: Number(input.imapPort) || 993,
        pop3Host: input.pop3Host || "",
        pop3Port: Number(input.pop3Port) || 995,
        pop3Tls: input.pop3Tls !== false,
        smtpHost: input.smtpHost || "smtp.example.test",
        smtpPort: Number(input.smtpPort) || 465,
        autoDownload: { enabled: false, directory: "", filterMode: "none", keywords: [], keywordScope: "any", fieldKeywords: emptyFieldKeywords() },
        proxy,
      };
      accounts.push(created);
      folders[id] = defaultFolders(id);
      mailboxes[id] = new Map(folders[id].map(f => [f.path, []]));
      autoDownloads[id] = { state: "disabled", detail: "未开启自动下载", savedCount: 0 };
      bulkDownloads[id] = bulkIdle();
      return { ...created, proxy: { ...proxy } };
    },
    remove_account: () => null,
    reorder_accounts: ({ accountIds } = {}) => {
      if (!Array.isArray(accountIds) || accountIds.length !== accounts.length) {
        throw "账号列表已变化，请刷新后重试";
      }
      const byId = new Map(accounts.map(a => [a.id, a]));
      const seen = new Set();
      const next = [];
      for (const id of accountIds) {
        if (typeof id !== "string") throw "账号标识必须是文本";
        if (seen.has(id)) throw "账号顺序包含重复项";
        const item = byId.get(id);
        if (!item) throw "账号列表已变化，请刷新后重试";
        seen.add(id);
        next.push(item);
      }
      accounts.splice(0, accounts.length, ...next);
      return accounts.map(a => a.id);
    },
  };
  let mockSeq = 10;
  let mockContacts = [
    { id: 1, name: "张磊", emails: ["zhanglei@company.com"], org: "研发部", note: "" },
    { id: 2, name: "王芳", emails: ["wangfang@company.com", "fang.wang@gmail.com"], org: "市场部", note: "" },
  ];
  let mockGroups = [{ id: 3, name: "项目组", members: [1, 2] }];
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, args) => {
        // 测试用：window.__mockFail = { list_folders: "连接失败" } 让某个命令失败
        if (window.__mockFail?.[cmd]) throw window.__mockFail[cmd];
        if (cmd === "list_saved_folders" && window.__mockFail?.list_folders) throw window.__mockFail.list_folders;
        await new Promise((r) => setTimeout(r, 30));
        if (!handlers[cmd]) throw `mock: 未实现 ${cmd}`;
        return structuredClone(await handlers[cmd](args || {}));
      },
    },
    event: { listen: async (name, listener) => {
      if (name === "mail") mailListeners.add(listener);
      if (name === "outbox") outboxListeners.add(listener);
      if(!productivityListeners.has(name))productivityListeners.set(name,new Set());productivityListeners.get(name).add(listener);
      return () => { mailListeners.delete(listener); outboxListeners.delete(listener); productivityListeners.get(name)?.delete(listener); };
    } },
  };
  // 预览不同状态：?empty 显示欢迎页，?open 打开第一封
  if (location.search.includes("empty")) {
    handlers.snapshot = () => ({ accounts: [], live: {}, autoDownloads: {}, bulkDownloads: {} });
  }
  if (location.search.includes("open")) {
    setTimeout(() => document.querySelector(".row")?.click(), 300);
  }
  if (location.search.includes("compose")) {
    setTimeout(() => document.querySelector('[data-action="compose"]')?.click(), 300);
  }
  if (location.search.includes("flow")) {
    // 和 App 里自动化测试相同的步骤：打开纯文本邮件 → 回复
    setTimeout(async () => {
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      [...document.querySelectorAll(".row")].find((r) => r.textContent.includes("路线图")).click();
      await sleep(500);
      document.querySelector('[data-action="reply"]').click();
      await sleep(300);
      document.querySelector("#c-body").value = "收到，周三见。" + document.querySelector("#c-body").value;
    }, 400);
  }
  if (location.search.includes("dark")) {
    document.documentElement.style.colorScheme = "dark";
  }
})();
