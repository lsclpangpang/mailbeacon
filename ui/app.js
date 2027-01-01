"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// The fallback keeps embedded hosts which load app.js alone compatible with the
// existing macOS shortcut contract; the packaged UI always loads platform.js.
function primaryShortcut(key, options = {}) {
  return window.MailBeaconPlatform?.shortcut(key, options) || `${options.shift ? '⇧' : ''}⌘${key}`;
}

// ---------------------------------------------------------------------------
// 图标（线条风格，24 网格）
// ---------------------------------------------------------------------------
const ICON = {
  translate: '<path d="M3 5h12M9 2v3m3 0c-1 6-5 10-9 12M5 9c1 2 3 4 6 6m1 6 5-12 5 12m-8-4h6"/>',
  pen: '<path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.4 2.6a1 1 0 0 1 3 3l-9 9a2 2 0 0 1-.85.5l-2.87.84a.5.5 0 0 1-.62-.62l.84-2.87a2 2 0 0 1 .5-.85z"/>',
  search: '<circle cx="11" cy="11" r="7.5"/><path d="m20.5 20.5-4-4"/>',
  sliders: '<path d="M21 4h-7M10 4H3M21 12h-9M8 12H3M21 20h-5M12 20H3M14 2v4M8 10v4M16 18v4"/>',
  inbox: '<path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>',
  star: '<path d="M12 2.5l2.94 5.96 6.56.95-4.75 4.63 1.12 6.53L12 17.5l-5.87 3.07 1.12-6.53L2.5 9.41l6.56-.95z"/>',
  important: '<path d="M3 7a2 2 0 0 1 2-2h10l6 7-6 7H5a2 2 0 0 1-2-2l4-5z"/>',
  draft: '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/><path d="M14 2v4a2 2 0 0 0 2 2h4M16 13H8M16 17H8M10 9H8"/>',
  sent: '<path d="M22 2 15 22l-4-9-9-4z"/><path d="M22 2 11 13"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  template: '<rect x="4" y="3" width="16" height="18" rx="2"/><path d="M8 8h8M8 12h8M8 16h5"/>',
  mail: '<rect x="2" y="4" width="20" height="16" rx="2"/><path d="m22 7-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 7"/>',
  building: '<rect x="5" y="3" width="14" height="18" rx="2"/><path d="M9 7h1m4 0h1M9 11h1m4 0h1M9 15h1m4 0h1M10 21v-3h4v3"/>',
  junk: '<circle cx="12" cy="12" r="9.5"/><path d="M12 7.5v5M12 16.5h.01"/>',
  trash: '<path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>',
  archive: '<rect x="2" y="3" width="20" height="5" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4"/>',
  folder: '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2z"/>',
  x: '<path d="M18 6 6 18M6 6l12 12"/>',
  left: '<path d="m15 18-6-6 6-6"/>',
  right: '<path d="m9 18 6-6-6-6"/>',
  updown: '<path d="m7 15 5 5 5-5M7 9l5-5 5 5"/>',
  up: '<path d="m18 15-6-6-6 6"/>',
  down: '<path d="m6 9 6 6 6-6"/>',
  more: '<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>',
  sidebar: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9.5 4v16"/>',
  filter: '<path d="M22 3H2l8 9.46V19l4 2v-8.54z"/>',
  reply: '<path d="M9 17 4 12l5-5"/><path d="M20 18v-2a4 4 0 0 0-4-4H4"/>',
  replyAll: '<path d="m7 17-5-5 5-5M12 17l-5-5 5-5"/><path d="M22 18v-2a4 4 0 0 0-4-4H7"/>',
  forward: '<path d="m15 17 5-5-5-5"/><path d="M4 18v-2a4 4 0 0 1 4-4h12"/>',
  list: '<path d="M8 6h13"/><path d="M8 12h13"/><path d="M8 18h13"/><path d="M3 6h.01"/><path d="M3 12h.01"/><path d="M3 18h.01"/>',
  listOrdered: '<path d="M10 6h11"/><path d="M10 12h11"/><path d="M10 18h11"/><path d="M4 6h1v4"/><path d="M4 10h2"/><path d="M6 18H4c0-1 2-2 2-3s-1-1.5-2-1"/>',
  alignLeft: '<path d="M21 6H3"/><path d="M15 12H3"/><path d="M17 18H3"/>',
  alignCenter: '<path d="M21 6H3"/><path d="M17 12H7"/><path d="M19 18H5"/>',
  alignRight: '<path d="M21 6H3"/><path d="M21 12H9"/><path d="M21 18H7"/>',
  link: '<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>',
  image: '<rect width="18" height="18" x="3" y="3" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.09-3.09a2 2 0 0 0-2.82 0L6 21"/>',
  table: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/><path d="M3 15h18"/><path d="M9 3v18"/><path d="M15 3v18"/>',
  eraser: '<path d="m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21"/><path d="M22 21H7"/><path d="m5 11 9 9"/>',
  users: '<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/>',
  edit: '<path d="M12 20h9"/><path d="M16.38 3.62a2.12 2.12 0 1 1 3 3L7.37 18.64a2 2 0 0 1-.86.5l-2.87.84.84-2.87a2 2 0 0 1 .5-.86z"/>',
  clip: '<path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/>',
  app: '<rect x="3" y="3" width="18" height="18" rx="4"/><path d="M8 3v18M8 8h13"/>',
  file: '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>',
  unread: '<path d="M21.2 8.4c.5.38.8.97.8 1.6v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V10a2 2 0 0 1 .8-1.6l8-6a2 2 0 0 1 2.4 0z"/><path d="m22 10-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 10"/>',
  plus: '<path d="M5 12h14M12 5v14"/>',
  minus: '<path d="M5 12h14"/>',
  check: '<path d="M20 6 9 17l-5-5"/>',
  checkAll: '<path d="M18 6 7 17l-5-5M22 10l-7.5 7.5L13 16"/>',
  refresh: '<path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16"/><path d="M16 16h5v5"/>',
  download: '<path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4"/>',
  copy: '<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  help: '<circle cx="12" cy="12" r="9.5"/><path d="M9.3 9.2a2.8 2.8 0 0 1 5.4.9c0 1.8-2.7 2.4-2.7 4"/><path d="M12 17.2h.01"/>',
  shield: '<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>',
  userPlus: '<path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="8.5" cy="7" r="4"/><path d="M20 8v6M23 11h-6"/>',
  grip: '<circle cx="9" cy="6" r="1.15" fill="currentColor" stroke="none"/><circle cx="15" cy="6" r="1.15" fill="currentColor" stroke="none"/><circle cx="9" cy="12" r="1.15" fill="currentColor" stroke="none"/><circle cx="15" cy="12" r="1.15" fill="currentColor" stroke="none"/><circle cx="9" cy="18" r="1.15" fill="currentColor" stroke="none"/><circle cx="15" cy="18" r="1.15" fill="currentColor" stroke="none"/>',
  alert: '<path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/><path d="M12 9v4M12 17h.01"/>',
  bell: '<path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/>',
};
const icon = (name, cls = "") => `<svg class="i ${cls}" viewBox="0 0 24 24">${ICON[name]}</svg>`;

const ROLE_ICON = { inbox: "inbox", starred: "star", important: "important", drafts: "draft", sent: "sent", all: "mail", junk: "junk", trash: "trash", archive: "archive", other: "folder", outbox: "clock" };
const X = () => window.MailBeaconExtras;
const GMAIL_APP_PASSWORD_URL = "https://myaccount.google.com/apppasswords";
const KINDS = [
  { id: "exmail", label: "腾讯企业邮", hint: "网页版 设置 → 客户端设置 → 开启 IMAP/SMTP；开了「安全登录」的需要生成客户端专用密码。" },
  { id: "qq", label: "QQ 邮箱", hint: "网页版 设置 → 账号 → 开启 IMAP/SMTP 服务 → 生成授权码。" },
  { id: "163", label: "网易 163", hint: "网页版 设置 → POP3/SMTP/IMAP → 开启 IMAP/SMTP → 新增授权密码。" },
  { id: "126", label: "网易 126", hint: "网页版 设置 → POP3/SMTP/IMAP → 开启 IMAP/SMTP → 新增授权密码。" },
  {
    id: "gmail",
    label: "Gmail",
    hintParts: [
      "先开启两步验证，再前往 ",
      { label: "myaccount.google.com/apppasswords", url: GMAIL_APP_PASSWORD_URL },
      " 生成 16 位应用专用密码（可直接粘贴带空格的密码，会自动去空格）。若同浏览器登录多个 Google 账号看不到入口，请用无痕窗口登录目标账号打开。",
    ],
  },
  { id: "custom", label: "其他", hint: "填写服务器地址。SMTP 端口 587 走 STARTTLS，465 等其他端口走 SSL。" },
];
function kindHintHtml(kindId) {
  const k = KINDS.find((x) => x.id === kindId);
  if (!k) return "";
  if (Array.isArray(k.hintParts)) {
    return k.hintParts.map((part) => typeof part === "string"
      ? esc(part)
      : `<a href="${esc(part.url)}" data-link="${esc(part.url)}" class="hint-link">${esc(part.label)}</a>`
    ).join("");
  }
  return esc(k.hint || "");
}
const PALETTE = ["#475569", "#3b5978", "#4d6b5e", "#7c5e42", "#625578", "#3e6b78", "#6f584b", "#52606d"];

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------
const S = {
  accounts: [],
  live: {},            // accountId → { state, detail, unread }
  autoDownloads: {},   // accountId → 自动下载的运行状态，与表单草稿分开
  bulkDownloads: {},   // accountId → 手动全量下载的运行状态
  bodyCache: {},       // accountId → 邮件缓存的占用和后台预热进度
  bodyCacheCleanup: new Map(), // accountId → 手动清理范围、预览和执行状态
  archives: {},        // accountId → 当缓存用的下载目录
  bulkPending: new Map(),
  bulkEventSeq: new Map(),
  bulkErrors: new Map(),
  bulkDirectories: new Map(),
  bulkInheritFilters: new Map(), // accountId → 本次会话的全量下载过滤选择
  accountRepairEvents: new Map(),
  settingsExpanded: new Map(), // 折叠只隐藏现有表单，保留未保存输入
  accountOrderSeq: 0,
  accountOrderQueue: Promise.resolve(),
  accountOrderCommitted: null,
  accountListMutating: 0,
  folders: {},         // accountId → [{ path, name, role }]
  sidebarCounts: new Map(), // 账户级数量快照，不从当前分页或搜索结果推算
  remindersLoaded: false,
  folderSeq: new Map(),
  messages: new Map(), // sourceKey → 归一化后的唯一 Summary 实体
  byLogicalId: new Map(), // "acct|epoch|gm:<gmMsgid>" → Set<sourceKey>（仅 Gmail 64 位字符串 ID）
  byLocation: new Map(), // "acct|folder|uid" → Set<entity>（O(1) findMsg 二级索引）
  logicalFlags: new Map(), // "acct|epoch|gm:<gmMsgid>" → { seen, flagged } 跨目录确认版本栅栏
  lists: new Map(),    // "acct|folder" → [summary]（folder 也可能是 "__starred"）
  results: new Map(),  // "acct|folder" → { query, items }：服务器搜索结果，不覆盖 lists
  loading: new Set(),  // 正在加载的 "acct|folder"
  localLoading: new Set(), // 本地翻页独立于服务器核对，不占用网络加载状态
  localPageSeq: new Map(),
  listErrors: new Map(),
  mailboxGenerations: new Map(), // 最近一次确认的真实文件夹 UIDVALIDITY
  listArrivalSeq: 0,
  listArrivals: new Map(), // 新邮件确认版本，保护请求期间到达的邮件不被旧完整列表抹掉
  exhausted: new Set(),// 已经翻到底的 "acct|folder"
  listCompleteMeta: new Map(), // "acct|folder" → { uidValidity, flagsRevision, count }（用于跳过冗余 indexComplete 重载）
  morePages: new Map(),// "acct|folder" → 后端说后面还有更早的邮件
  listSeq: new Map(),  // 忽略已经被后续加载替代的列表请求
  moving: new Set(),
  flagOperations: new Map(), // 完整邮件身份 → 正在保存的标记；切信不会取消
  confirmedFlags: new Map(), // 每个标记的确认版本，防止旧后台快照覆盖用户操作
  seenIntents: new Map(), // 显式已读操作使先前开始的正文自动已读失效

  batch: new Set(),
  batchMode: false,
  batchAnchor: null,
  batchScope: "",
  archiveErrors: {},
  lastOperation: null,
  downloading: new Set(),
  removed: new Set(),  // 已经被服务器确认移走的 UID，拦截旧推送快照
  previews: new Map(), // "acct|folder|uid" → 摘要
  acct: "all",         // 当前账号，或 "all"
  folder: "INBOX",     // 当前文件夹 path，或 "__starred"
  sel: null,           // { accountId, folder, uid }
  msg: null,           // 打开的邮件正文
  msgLoading: false,
  msgProgress: 0,      // 正在下载的原文已收到的字节数
  msgTotal: null,      // 整封大小（后端查到才有）
  msgResumed: false,   // 当前进度是否包含断点续传字节
  msgError: "",
  readerHintUntil: 0,  // 本次打开的快捷键提示截止时间；普通重绘不重新计时
  showImages: new Set(),
  remoteImageStates: new Map(), // messageKey → { state: 'loading'|'loaded'|'error', failed, pending }
  attachmentPreviewMail: null,  // 附件中心联动预览的只读邮件摘要（不改动原列表未读状态）
  attachmentPreviewItem: null,  // 当前附件中心选中附件条目（用于源预览条与快捷操作）
  searching: false,
  searchComposing: false, // 中文/日文输入法组字期间不要重建输入框
  searchSeq: 0,
  searchErrors: [],
  checking: false, // 「收取」进行中
  indexing: new Map(),  // "acct|folder" → { query, running, complete, indexed, total, error }
  query: "",
  searchScope: "folder",
  searchIncludeExcluded: false,
  searchFilters: {},
  searchPage: null,
  savedViews: [], activeSavedView: null, savedSearchSpec: null,
  mailReminders: [], bufferRecords: [], productivityError: "",
  localSnapshots: new Map(),
  filter: "all",       // 列表筛选：all | unread | flagged | attachment | mentions
  ui: { listWidth: 400, collapsed: false, collapsedSections: Object.create(null), collapsedFolders: Object.create(null) }, // 列表宽度、侧栏收起与分组/树折叠状态（本地保存）
  prefs: null,         // 通知、托盘、开机启动（get_prefs）；保存成功后才更新
  prefsLoading: null,  // 首次读取单飞，连续修改按同一读取结果的调用顺序入队
  prefsWanted: null,   // 还在保存中的设置：连续改动在它的基础上叠加
  prefsQueue: Promise.resolve(),
  prefsPendingSave: Promise.resolve(), // 包含首次读取在内的完整保存过程，发送前等待
  prefsSeq: 0,
  folderErrors: new Map(), // accountId → 读取文件夹失败的原因（设置里的提醒文件夹）
  rules: [],           // 收信规则（服务器确认保存过的）
  rulesUi: null,       // 收信规则窗口：{ editing: { rule, index } | null, saving, focus }
  ruleErrors: new Map(), // 收信规则错误 → 上次提示的时间，同样的错误不反复弹
  templates: [],       // 邮件模板
  outbox: [],          // 定时发送的邮件（outbox_list）
  receiptsHandled: new Set(), // 本机已经回过或拒绝过回执的邮件（服务器不支持 $MDNSent 时也不再问）
  threads: false,      // 会话模式：列表按会话分组，阅读区列出整个会话
  thread: null,        // 正在看的会话：{ key, items }（含已发送等其他文件夹里的邮件）
  threadSeq: 0,
};

// ---------------------------------------------------------------------------
// 隐藏窗口双信号挂起、合并渲染与空闲内存裁剪（Wave 2.3）
// ---------------------------------------------------------------------------
const HIDDEN_IDLE_TRIM_MS = 90 * 1000;
const WAKING_FROM_BACKEND_MS = 500;
const MAX_INACTIVE_FOLDERS = 6;
const CONFIRMED_FLAGS_OBSERVED_CAP = 500;
const SEEN_INTENTS_CAP = 500;
const SHOW_IMAGES_MSG_CAP = 200;
const REMOTE_IMAGE_STATES_CAP = 100;
const RECEIPTS_HANDLED_CAP = 500;
const RULE_ERROR_TTL_MS = 10 * 60 * 1000;
const RULE_ERROR_CAP = 200;
const ATTACHMENT_METADATA_VISITED_CAP = 2000;
const BUFFER_TERMINAL_TTL_MS = 5 * 60 * 1000;
const BUFFER_RECORDS_CAP = 50;
const REMINDER_TERMINAL_TTL_MS = 5 * 60 * 1000;
const REMINDER_TERMINAL_CAP = 50;
const LIST_ARRIVALS_SAFETY_CAP = 1000;
const BOOT_SAVED_FALLBACK_MS = 80;
const folderLru = new Map();
let folderLruSeq = 0;
const confirmedObservedKeys = new Set();
const bufferTerminalSeenAt = new WeakMap();
const reminderTerminalSeenAt = new WeakMap();
let backendWindowVisible = true;
let backendVisibilityEventSeen = false;
let wakingFromBackend = false;
let wakingTimer = null;
let hiddenIdleTrimTimer = null;
const OFFLINE_WAKE_DEBOUNCE_MS = 3000;
const OFFLINE_WAKE_MIN_INTERVAL_MS = 5000;
let offlineWakeTimer = null;
let lastOfflineWakeAt = 0;
let wasWindowSuspended = false;
let renderRafId = 0;
const activeImagePollers = new Set();
const suspendDirty = {
  render: false,
  sidebarBadges: false,
  nativeMenu: false,
  sidebarCounts: false,
  previews: false,
  search: false,
  attachments: false,
  folders: new Map(), // "accountId|folder" -> { accountId, folder, forceRefresh }
  sendBuffer: false,
  imagePolls: false,
};

function isWindowSuspended() {
  return !backendWindowVisible || (typeof document !== "undefined" && document.hidden === true && !wakingFromBackend);
}

function cancelScheduledRender() {
  if (renderRafId) {
    if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(renderRafId);
    renderRafId = 0;
  }
}

function scheduleRender() {
  if (isWindowSuspended()) {
    cancelScheduledRender();
    suspendDirty.render = true;
    return;
  }
  if (typeof requestAnimationFrame !== "function") {
    render();
    return;
  }
  if (renderRafId) return;
  renderRafId = requestAnimationFrame(() => {
    renderRafId = 0;
    if (isWindowSuspended()) {
      suspendDirty.render = true;
      return;
    }
    render();
  });
}

function clearWakingFromBackend() {
  wakingFromBackend = false;
  if (wakingTimer != null) {
    clearTimeout(wakingTimer);
    wakingTimer = null;
  }
}

function markWakingFromBackend() {
  backendWindowVisible = true;
  if (typeof document !== "undefined" && document.hidden === true) {
    wakingFromBackend = true;
    if (wakingTimer != null) clearTimeout(wakingTimer);
    if (typeof setTimeout === "function") {
      wakingTimer = setTimeout(() => {
        wakingTimer = null;
        wakingFromBackend = false;
        syncWindowSuspensionState();
      }, WAKING_FROM_BACKEND_MS);
      wakingTimer?.unref?.();
    }
  } else {
    clearWakingFromBackend();
  }
  syncWindowSuspensionState();
}

function onBackendWindowVisibility(payload) {
  backendVisibilityEventSeen = true;
  const visible = payload?.visible !== false;
  if (visible) {
    markWakingFromBackend();
  } else {
    clearWakingFromBackend();
    backendWindowVisible = false;
    syncWindowSuspensionState();
  }
}

function onDocumentVisibilityChange() {
  if (typeof document !== "undefined" && document.hidden === false) {
    clearWakingFromBackend();
  }
  syncWindowSuspensionState();
}

function queueDeferredFolderRefresh(accountId, folder, forceRefresh = false) {
  if (!accountId || !folder) return;
  const k = key(accountId, folder);
  const prev = suspendDirty.folders.get(k);
  suspendDirty.folders.set(k, {
    accountId,
    folder,
    forceRefresh: !!(forceRefresh || prev?.forceRefresh),
  });
}

function scheduleAttachmentCenterRefresh() {
  if (!attachmentCenter) return;
  if (isWindowSuspended()) {
    suspendDirty.attachments = true;
    return;
  }
  attachmentCenter.scheduleRefresh();
}

function cancelHiddenIdleTrimTimer() {
  if (hiddenIdleTrimTimer != null) {
    clearTimeout(hiddenIdleTrimTimer);
    hiddenIdleTrimTimer = null;
  }
}

function armHiddenIdleTrimTimer() {
  if (hiddenIdleTrimTimer != null || typeof setTimeout !== "function") return;
  hiddenIdleTrimTimer = setTimeout(() => {
    hiddenIdleTrimTimer = null;
    runHiddenIdleTrim();
  }, HIDDEN_IDLE_TRIM_MS);
  hiddenIdleTrimTimer?.unref?.();
}

function collectActiveComposeTargets() {
  const sheet = typeof activeCompose === "function" ? activeCompose() : null;
  if (!sheet) return [];
  const raw = [
    sheet._replySource,
    sheet._quoteSource,
    sheet._originalDraft,
    sheet._autosave?.ref,
    sheet._nextCompose?.draftRef,
    sheet._nextCompose?.quoteSource,
    sheet._nextCompose?.replySource,
  ];
  return raw.filter((ref) => ref && typeof ref === "object" && ref.accountId && ref.folder);
}

function collectRetainedFolders() {
  // 计算需要保留的文件夹集合：所有账户 INBOX、当前视图文件夹、选中邮件及活跃写信关联文件夹
  const retainedKeys = new Set();
  for (const a of S.accounts) {
    if (a?.id) retainedKeys.add(key(a.id, "INBOX"));
  }
  if (S.folder) {
    if (S.acct === "all") {
      for (const a of S.accounts) if (a?.id) retainedKeys.add(key(a.id, S.folder));
    } else if (S.acct) {
      retainedKeys.add(key(S.acct, S.folder));
    }
  }
  if (S.sel?.accountId && S.sel?.folder) {
    retainedKeys.add(key(S.sel.accountId, S.sel.folder));
  }
  const composeTargets = collectActiveComposeTargets();
  for (const ref of composeTargets) {
    retainedKeys.add(key(ref.accountId, ref.folder));
  }
  return { retainedKeys, composeTargets };
}

function isFolderProtected(k, list, retainedKeys, composeTargets) {
  if (k.endsWith("|INBOX") || retainedKeys.has(k)) return true;
  if (Array.isArray(list)) {
    if (S.sel && list.some(isSel)) return true;
    if (composeTargets.length && list.some((m) => composeTargets.some((t) =>
      t.uid != null ? sameMsg(m, t.accountId, t.folder, t.uid) : (m.accountId === t.accountId && m.folder === t.folder)))) {
      return true;
    }
  }
  return false;
}

function evictFolderFromLists(k) {
  S.lists.delete(k);
  folderLru.delete(k);
  S.loading.delete(k);
  S.localLoading.delete(k);
  S.localSnapshots.delete(k);
  S.exhausted.delete(k);
  S.listCompleteMeta.delete(k);
  S.morePages.delete(k);
  S.listErrors.delete(k);
  S.listSeq.set(k, (S.listSeq.get(k) || 0) + 1);
  S.localPageSeq.set(k, (S.localPageSeq.get(k) || 0) + 1);
}

function gcUnreferencedEntities(composeTargets = collectActiveComposeTargets()) {
  const keepSk = new Set();
  const keepObj = new Set();
  const markRef = (m) => {
    if (!m || typeof m !== "object") return;
    keepObj.add(m);
    const sk = entitySourceKey(m);
    if (sk) keepSk.add(sk);
  };
  for (const list of S.lists.values()) {
    if (Array.isArray(list)) for (const m of list) markRef(m);
  }
  for (const res of S.results.values()) {
    if (Array.isArray(res?.items)) for (const m of res.items) markRef(m);
  }
  for (const snap of S.localSnapshots.values()) {
    if (Array.isArray(snap?.items)) for (const m of snap.items) markRef(m);
    if (Array.isArray(snap?.sourcePages)) {
      for (const p of snap.sourcePages) if (Array.isArray(p?.items)) for (const m of p.items) markRef(m);
    }
  }
  if (Array.isArray(S.thread?.items)) for (const m of S.thread.items) markRef(m);
  if (S.sel) {
    markRef(S.sel);
    const selMsg = findMsg(S.sel);
    if (selMsg) markRef(selMsg);
  }
  if (S.attachmentPreviewMail) markRef(S.attachmentPreviewMail);
  for (const ref of composeTargets) {
    markRef(ref);
    if (ref.uid != null) {
      const targetMsg = findMsg(ref);
      if (targetMsg) markRef(targetMsg);
    }
  }
  for (const sk of S.flagOperations.keys()) keepSk.add(sk);

  for (const [sk, m] of [...S.messages.entries()]) {
    if (!keepSk.has(sk) && !keepObj.has(m)) {
      deleteCanonicalEntity(m, sk);
    }
  }
  for (const [locKey, set] of [...S.byLocation.entries()]) {
    for (const m of [...set]) {
      const sk = entitySourceKey(m);
      if (!keepObj.has(m) && (!sk || !S.messages.has(sk))) set.delete(m);
    }
    if (!set.size) S.byLocation.delete(locKey);
  }
  for (const [lk, set] of [...S.byLogicalId.entries()]) {
    for (const sk of [...set]) {
      if (!S.messages.has(sk)) set.delete(sk);
    }
    if (!set.size) S.byLogicalId.delete(lk);
  }
}

function touchFolderLru(k) {
  if (!k || k.endsWith("|INBOX")) return;
  folderLru.delete(k);
  folderLru.set(k, ++folderLruSeq);
}

function evictInactiveFoldersLru(protectKey = null) {
  for (const k of [...folderLru.keys()]) {
    if (!S.lists.has(k)) folderLru.delete(k);
  }
  const nonInboxKeys = [];
  for (const k of S.lists.keys()) {
    if (!k.endsWith("|INBOX")) nonInboxKeys.push(k);
  }
  if (nonInboxKeys.length <= MAX_INACTIVE_FOLDERS) return 0;

  const { retainedKeys, composeTargets } = collectRetainedFolders();
  if (protectKey) retainedKeys.add(protectKey);
  const evictable = [];
  for (const k of nonInboxKeys) {
    if (isFolderProtected(k, S.lists.get(k), retainedKeys, composeTargets)) continue;
    evictable.push({ k, recency: folderLru.get(k) || 0 });
  }
  if (!evictable.length) return 0;
  evictable.sort((a, b) => a.recency - b.recency);
  let remaining = nonInboxKeys.length;
  let evicted = 0;
  for (const item of evictable) {
    if (remaining <= MAX_INACTIVE_FOLDERS) break;
    evictFolderFromLists(item.k);
    remaining--;
    evicted++;
  }
  if (evicted > 0) gcUnreferencedEntities(composeTargets);
  return evicted;
}

function runHiddenIdleTrim() {
  if (!isWindowSuspended()) return;
  // 1. 释放前端正文视图缓存（Rust 本地缓存保留，重新打开仍瞬开）
  viewCache?.clear?.();
  readerTranslation?.clearCache();

  // 2. 驱逐所有非保护文件夹（保留所有账户 INBOX、当前视图、选中邮件、活跃写信目标）
  const { retainedKeys, composeTargets } = collectRetainedFolders();
  for (const [k, list] of [...S.lists.entries()]) {
    if (isFolderProtected(k, list, retainedKeys, composeTargets)) continue;
    evictFolderFromLists(k);
  }

  // 3. 非搜索态清理搜索结果缓存
  if (!searchActive()) {
    S.results.clear();
    S.searchPage = null;
  }

  // 4. 回收不再被任何保留列表/搜索/会话/选中项/活跃写信引用的实体
  gcUnreferencedEntities(composeTargets);
  pruneBufferRecords();
  pruneMailReminders();
}

function loadVisiblePreviews() {
  if (isWindowSuspended()) {
    suspendDirty.previews = true;
    return;
  }
  if (!S.accounts.length || ["__snoozed", "__reminders", "__attachments"].includes(S.folder)) return;
  if (listWindow && listWindow.rowsEl?.isConnected) {
    loadWindowPreviews(listWindow);
    return;
  }
  const items = currentList().slice(0, PREVIEW_EAGER);
  if (!items.length) return;
  const byFolder = new Map();
  for (const m of items) {
    if (!m?.accountId || !m?.folder || m.folder.startsWith("__")) continue;
    const k = key(m.accountId, m.folder);
    if (!byFolder.has(k)) byFolder.set(k, []);
    byFolder.get(k).push(m);
  }
  for (const [k, msgs] of byFolder) {
    const i = k.indexOf("|");
    loadPreviews(k.slice(0, i), k.slice(i + 1), msgs);
  }
}

function resumeActiveImagePollers() {
  for (const poller of [...activeImagePollers]) poller.resume();
}

function flushDeferredSidebarCounts() {
  if (!window.MailBeaconSidebarCounts || isWindowSuspended()) return;
  for (const pending of sidebarLocalInFlight.values()) {
    if (pending === "__all__") {
      sidebarLocalAll = true;
      sidebarLocalAccounts.clear();
      break;
    }
    if (!sidebarLocalAll) sidebarLocalAccounts.add(pending);
  }
  if (!sidebarLocalAll && !sidebarLocalAccounts.size && !sidebarRemoteRequests.size) return;
  ++sidebarCountsSeq;
  clearTimeout(sidebarCountsTimer);
  sidebarCountsTimer = setTimeout(refreshSidebarCounts, 150);
}

function hasOfflineAccounts() {
  return S.accounts.some((a) => S.live[a.id]?.state === "offline");
}

function cancelOfflineWakeSchedule() {
  if (offlineWakeTimer != null) {
    clearTimeout(offlineWakeTimer);
    offlineWakeTimer = null;
  }
}

function scheduleOfflineAccountsWake() {
  if (isWindowSuspended() || !hasOfflineAccounts()) {
    cancelOfflineWakeSchedule();
    return;
  }
  cancelOfflineWakeSchedule();
  if (typeof setTimeout !== "function") return;
  const now = Date.now();
  const elapsed = now - lastOfflineWakeAt;
  const wait = lastOfflineWakeAt > 0 && elapsed < OFFLINE_WAKE_MIN_INTERVAL_MS
    ? Math.max(OFFLINE_WAKE_DEBOUNCE_MS, OFFLINE_WAKE_MIN_INTERVAL_MS - elapsed)
    : OFFLINE_WAKE_DEBOUNCE_MS;
  offlineWakeTimer = setTimeout(() => {
    offlineWakeTimer = null;
    if (isWindowSuspended() || !hasOfflineAccounts()) return;
    lastOfflineWakeAt = Date.now();
    invoke("wake_offline_accounts", {}).catch(() => {});
  }, wait);
  offlineWakeTimer?.unref?.();
}

function onEnterWindowSuspended() {
  if (renderRafId) {
    cancelScheduledRender();
    suspendDirty.render = true;
  }
  if (bufferTick != null) {
    clearTimeout(bufferTick);
    bufferTick = null;
    if (S.bufferRecords.some((r) => ["buffered", "paused", "submitting"].includes(r.status))) {
      suspendDirty.sendBuffer = true;
    }
  }
  if (sidebarCountsTimer != null) {
    clearTimeout(sidebarCountsTimer);
    sidebarCountsTimer = null;
    suspendDirty.sidebarCounts = true;
  }
  if (searchRefreshTimer != null) {
    clearTimeout(searchRefreshTimer);
    searchRefreshTimer = null;
    if (searchActive()) suspendDirty.search = true;
  }
  if (nativeMenuExpiryTimer != null) {
    clearTimeout(nativeMenuExpiryTimer);
    nativeMenuExpiryTimer = null;
    suspendDirty.nativeMenu = true;
  }
  for (const poller of [...activeImagePollers]) poller.pause();
  cancelOfflineWakeSchedule();
  armHiddenIdleTrimTimer();
}

function onExitWindowSuspended() {
  cancelHiddenIdleTrimTimer();
  const dirtyFolders = [...suspendDirty.folders.values()];
  suspendDirty.folders.clear();
  const needSearch = suspendDirty.search;
  suspendDirty.search = false;
  const needAttachments = suspendDirty.attachments;
  suspendDirty.attachments = false;
  const needSidebarCounts = suspendDirty.sidebarCounts;
  suspendDirty.sidebarCounts = false;
  const needSidebarBadges = suspendDirty.sidebarBadges;
  suspendDirty.sidebarBadges = false;
  const needRender = suspendDirty.render;
  suspendDirty.render = false;
  const needNativeMenu = suspendDirty.nativeMenu;
  suspendDirty.nativeMenu = false;
  const needSendBuffer = suspendDirty.sendBuffer;
  suspendDirty.sendBuffer = false;
  const needPreviews = suspendDirty.previews;
  suspendDirty.previews = false;
  const needImagePolls = suspendDirty.imagePolls;
  suspendDirty.imagePolls = false;

  let folderRefreshed = false;
  for (const item of dirtyFolders) {
    if (!item || !account(item.accountId)) continue;
    if (S.folder === item.folder && !S.activeSavedView && (S.acct === "all" || S.acct === item.accountId)) {
      if (item.forceRefresh) {
        const alreadyActive = folderChangeRefreshes.has(key(item.accountId, item.folder));
        refreshChangedFolder(item.accountId, item.folder);
        if (!alreadyActive) folderRefreshed = true;
      } else {
        folderRefreshed = true;
        loadList(item.accountId, item.folder, { force: true, indexComplete: true });
      }
    }
  }
  if (needSearch && searchActive()) scheduleSearchRefresh();
  if (needAttachments) attachmentCenter?.scheduleRefresh?.();
  if (needSidebarCounts) flushDeferredSidebarCounts();
  if (needRender && !folderRefreshed) render();
  else if (needSidebarBadges && !needRender && !folderRefreshed) updateSidebarCountBadges();
  if (needNativeMenu) syncNativeMenu();
  if (needSendBuffer || S.bufferRecords.some((r) => ["buffered", "paused", "submitting"].includes(r.status))) {
    renderSendBuffer();
  }
  if (needPreviews) loadVisiblePreviews();
  if (needImagePolls) resumeActiveImagePollers();
  scheduleOfflineAccountsWake();
}

function syncWindowSuspensionState({ forceDataset = false } = {}) {
  const suspended = isWindowSuspended();
  if (typeof document !== "undefined" && document?.documentElement?.dataset) {
    const val = String(suspended);
    if (forceDataset || document.documentElement.dataset.windowHidden !== val) {
      document.documentElement.dataset.windowHidden = val;
    }
  }
  if (suspended === wasWindowSuspended) return suspended;
  wasWindowSuspended = suspended;
  if (suspended) onEnterWindowSuspended();
  else onExitWindowSuspended();
  return suspended;
}

const $ = (sel, root = document) => root.querySelector(sel);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const key = (a, f) => `${a}|${f}`;
const messageKey = (m) => key(key(m.accountId, m.folder), m.uid);
const keepPresent = (messages) => messages.filter((m) => !S.removed.has(messageKey(m)));
const selectionOf = (m) => ({ accountId: m.accountId, folder: m.folder, uid: m.uid });
const account = (id) => S.accounts.find((a) => a.id === id);
const colorOf = (s) => {
  let h = 0;
  for (const c of String(s)) h = (h * 31 + c.codePointAt(0)) >>> 0;
  return PALETTE[h % PALETTE.length];
};
const initial = (s) => (String(s || "?").trim()[0] || "?").toUpperCase();
const avatar = (label, seed, cls = "") => `<div class="avatar ${cls}" style="--av:${colorOf(seed)}">${esc(initial(label))}</div>`;

const PROVIDER_SHORT_LABELS = { gmail: "Gmail", exmail: "企业邮", qq: "QQ", 163: "163", 126: "126" };
const ACCOUNT_ALIAS_MAX = 24;
function normalizeAccountAlias(raw) {
  return String(raw ?? "")
    .replace(/[\r\n\t]/g, " ")
    .replace(/[\u0000-\u001f\u007f-\u009f]/g, "")
    .replace(/\s+/g, " ")
    .trim();
}
function accountAlias(a) {
  return normalizeAccountAlias(a?.alias);
}
function accountDisplayName(a) {
  return accountAlias(a) || String(a?.name || "").trim() || String(a?.email || "").trim() || "";
}
function accountOptionLabel(a) {
  if (!a) return "";
  const alias = accountAlias(a);
  return alias ? `${alias} · ${a.email}` : a.email;
}
function composeFromOptionHtml(acc, selected = false) {
  const alias = accountAlias(acc);
  const label = alias ? `${alias} <${acc.email}>` : `${acc.name} <${acc.email}>`;
  return `<option value="${esc(acc.id)}"${selected ? " selected" : ""}>${esc(label)}</option>`;
}
function accountTagTitle(a) {
  if (!a) return "";
  const alias = accountAlias(a);
  return alias ? `${alias} · ${a.email}` : (a.email || "");
}
function settingsAccountTitleHtml(a) {
  if (!a) return "";
  const alias = accountAlias(a);
  return alias ? `${esc(alias)} <span class="acct-row-email">${esc(a.email)}</span>` : esc(a.email);
}
function accountShortLabel(a) {
  if (!a) return "";
  const alias = accountAlias(a);
  if (alias) return alias;
  const sameKindCount = S.accounts.filter((x) => x.kind === a.kind).length;
  const providerLabel = PROVIDER_SHORT_LABELS[a.kind];
  if (providerLabel && sameKindCount <= 1) return providerLabel;
  const rawName = String(a.name || "").trim();
  const base = rawName || String(a.email || "").split("@")[0] || providerLabel || "邮箱";
  const firstToken = base.split(/\s+/)[0] || base;
  return [...firstToken].slice(0, /[\u4e00-\u9fff]/.test(firstToken) ? 3 : 6).join("");
}

// 账户色独立于联系人头像；先用差异较大的色相，并为每个账户记住色槽。
const ACCOUNT_PALETTE = [
  "#8d5bd6", "#c47710", "#168b55", "#4f5bd5", "#d34d75", "#148ba6",
  "#dc1818", "#809210", "#e119b3", "#12a012", "#b419e4", "#c77258",
  "#846d2c", "#6788cc", "#cb64b6", "#f15c4b",
];
const accountColorSlots = new Map();
const accountSlotColors = new Map(ACCOUNT_PALETTE.map((color, slot) => [slot, color]));
let accountColorsLoaded = false;
function accountSlotColor(slot) {
  if (accountSlotColors.has(slot)) return accountSlotColors.get(slot);
  const hue = ((slot - ACCOUNT_PALETTE.length) * 137.507764 + 55) % 360;
  // 补充色保持相近的感知亮度，在浅色与深色背景上都能看清。
  let low = 0, high = 1;
  for (let i = 0; i < 16; i++) {
    const light = (low + high) / 2, amplitude = .65 * Math.min(light, 1 - light);
    const rgb = [0, 8, 4].map((n) => {
      const k = (n + hue / 30) % 12;
      const c = light - amplitude * Math.max(-1, Math.min(k - 3, 9 - k, 1));
      return c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4;
    });
    const luminance = rgb.reduce((sum, c, index) => sum + c * [.2126, .7152, .0722][index], 0);
    if (luminance < .2) low = light; else high = light;
  }
  const color = `hsl(${hue.toFixed(3)}, 65%, ${((low + high) * 50).toFixed(2)}%)`;
  accountSlotColors.set(slot, color);
  return color;
}
function accountColor(a) {
  if (!accountColorsLoaded) {
    accountColorsLoaded = true;
    try {
      const saved = JSON.parse(localStorage.getItem("mb.account-colors") || "[]");
      const used = new Set();
      if (Array.isArray(saved)) for (const entry of saved) {
        if (!Array.isArray(entry)) continue;
        const [id, slot] = entry;
        if (typeof id !== "string" || !id || !Number.isSafeInteger(slot) || slot < 0 || slot >= 10000 || used.has(slot) || accountColorSlots.has(id)) continue;
        accountColorSlots.set(id, slot); used.add(slot);
      }
    } catch {} // 本地存储不可用时，在当前会话内保持配色。
  }
  const used = new Set(accountColorSlots.values());
  let changed = false, next = 0;
  for (const item of [...S.accounts, a]) {
    if (!item?.id || accountColorSlots.has(item.id)) continue;
    while (used.has(next)) next++;
    accountColorSlots.set(item.id, next); used.add(next); changed = true;
  }
  if (changed) {
    try { localStorage.setItem("mb.account-colors", JSON.stringify([...accountColorSlots])); } catch {}
  }
  return accountSlotColor(accountColorSlots.get(a?.id) ?? 0);
}

// 账户用邮箱类型识别；发件人与联系人继续使用姓名头像。
function accountBadge(a, cls = "") {
  const provider = a ? KINDS.find((x) => x.id === a.kind) : null;
  const kind = a ? provider?.id || "custom" : "all";
  let mark = icon(kind === "all" ? "inbox" : kind === "exmail" ? "building" : "mail");
  if (kind === "gmail") mark = `<svg class="account-mark" viewBox="0 0 24 24" fill="none">
    <path fill="#4285f4" d="M2 6.5 5.5 9v11H3a1 1 0 0 1-1-1z"/>
    <path fill="#34a853" d="m18.5 9 3.5-2.5V19a1 1 0 0 1-1 1h-2.5z"/>
    <path fill="#ea4335" d="m5.5 4 6.5 5 6.5-5v5L12 14 5.5 9z"/>
    <path fill="#c5221f" d="M2 6.5V5a2 2 0 0 1 3.5-1v5z"/>
    <path fill="#fbbc04" d="M18.5 4A2 2 0 0 1 22 5v1.5L18.5 9z"/>
  </svg>`;
  else if (["qq", "163", "126"].includes(kind)) mark = `<span class="account-wordmark">${kind === "qq" ? "QQ" : kind}</span>`;
  return `<span class="account-badge ${cls}" data-provider="${kind}" aria-hidden="true" title="${esc(kind === "all" ? "所有账户" : provider?.label || "邮箱")}">${mark}${a ? `<span class="account-color" style="background:${accountColor(a)}"></span>` : ""}</span>`;
}

function fmtDate(ms, long = false) {
  if (!ms) return "";
  const d = new Date(ms);
  const now = new Date();
  const hm = `${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`;
  if (long) {
    const y = d.getFullYear() === now.getFullYear() ? "" : `${d.getFullYear()}年`;
    return `${y}${d.getMonth() + 1}月${d.getDate()}日 ${hm}`;
  }
  const day = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = (day(now) - day(d)) / 86400000;
  if (diff === 0) return hm;
  if (diff === 1) return "昨天";
  if (d.getFullYear() === now.getFullYear()) return `${d.getMonth() + 1}月${d.getDate()}日`;
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`;
}

function fmtSize(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

let toastTimer;
function toast(text, isErr = false) {
  const t = $("#toast");
  t.innerHTML = `<span>${esc(text)}</span>${isErr ? '<button data-action="dismiss-toast" aria-label="关闭提示">×</button>' : ""}`;
  t.className = "toast" + (isErr ? " err" : "");
  t.hidden = false;
  clearTimeout(toastTimer);
  if (!isErr) toastTimer = setTimeout(() => (t.hidden = true), 2400);
}
const fail = (e) => toast(String(e), true);

// ---------------------------------------------------------------------------
// 数据
// ---------------------------------------------------------------------------
function folderInfo(accountId, path) {
  return (S.folders[accountId] || []).find((f) => f.path === path);
}
function folderByRole(accountId, role) {
  return (S.folders[accountId] || []).find((f) => f.role === role);
}

let sidebarCountsTimer = null, sidebarCountsSeq = 0;
let sidebarLocalAll = false;
const sidebarLocalAccounts = new Set();
const sidebarLocalInFlight = new Map();
const sidebarRemoteRequests = new Map();
const sidebarRemoteFolders = new Map();
const sidebarRemoteRunning = new Set();
function accountSetKeyCompat(accounts, withRevision = false) {
  if (window.MailBeaconAccountOrder?.accountSetKey) {
    return window.MailBeaconAccountOrder.accountSetKey(accounts, withRevision);
  }
  return JSON.stringify(
    [...(accounts || [])]
      .sort((a, b) => String(a?.id || "").localeCompare(String(b?.id || "")))
      .map((a) => (withRevision
        ? [a.id, a.receiveEpoch ?? 1, a.connectionRevision ?? 1]
        : [a.id, a.receiveEpoch ?? 1]))
  );
}
const sidebarAccountScope = () => accountSetKeyCompat(S.accounts, true);
function mergeRequestedSidebarFolders(map, accountId, folders) {
  if (Array.isArray(folders) && folders.length) {
    if (!map.has(accountId)) map.set(accountId, new Set(folders.filter(Boolean)));
    else {
      const cur = map.get(accountId);
      if (cur instanceof Set) for (const f of folders) if (f) cur.add(f);
    }
  } else {
    map.set(accountId, null);
  }
}
function applySidebarCounts(snapshot) {
  for (const [id, row] of S.sidebarCounts) {
    const a = account(id);
    if (!a || row.receiveEpoch !== (a.receiveEpoch ?? 1)) S.sidebarCounts.delete(id);
  }
  for (const row of snapshot?.accounts || []) {
    const a = account(row.accountId);
    if (a && row.receiveEpoch === (a.receiveEpoch ?? 1)) S.sidebarCounts.set(a.id, row);
  }
  if (isWindowSuspended()) {
    suspendDirty.sidebarBadges = true;
    return;
  }
  updateSidebarCountBadges();
}
function onSidebarCountsEvent(payload) {
  if (Array.isArray(payload?.accounts)) applySidebarCounts(payload);
  else scheduleSidebarCounts();
}
function updateSidebarCountBadges() {
  const counts = window.MailBeaconSidebarCounts;
  const sidebar = $('#sidebar');
  if (!counts || !sidebar) return;
  let changed = false;
  for (const button of sidebar.querySelectorAll?.('[data-go], [data-action="send-records"]') || []) {
    const model = counts.badge(counts.resolve(S, button.dataset.go || button.dataset.action), button.dataset.go || button.dataset.action);
    if (!model) continue;
    let badge = button.querySelector('.count');
    if (!badge) {
      badge = document.createElement('span');
      badge.className = 'count';
      button.append(badge);
      changed = true;
    }
    const isPartial = !!model.partial;
    const isZero = model.text === '0' || model.text === '—';
    const hasContains = typeof badge.classList?.contains === 'function';
    const hasGetAttr = typeof badge.getAttribute === 'function';
    if (badge.textContent !== model.text) {
      badge.textContent = model.text;
      changed = true;
    }
    if (!hasContains || badge.classList.contains('partial') !== isPartial) {
      badge.classList.toggle('partial', isPartial);
      changed = true;
    }
    if (!hasContains || badge.classList.contains('is-zero') !== isZero) {
      badge.classList.toggle('is-zero', isZero);
      changed = true;
    }
    if (!hasGetAttr || badge.getAttribute('title') !== model.title) {
      badge.setAttribute('title', model.title);
      changed = true;
    }
    if (!hasGetAttr || badge.getAttribute('aria-label') !== model.ariaLabel) {
      badge.setAttribute('aria-label', model.ariaLabel);
      changed = true;
    }
  }
  if (changed) sidebar._lastHtml = "";
}
function scheduleSidebarCounts({ accountId = null, remote = false, force = false, folders = null } = {}) {
  if (!window.MailBeaconSidebarCounts) return;
  // Re-enqueue any in-flight local refresh whose result will be discarded by ++sidebarCountsSeq.
  for (const pending of sidebarLocalInFlight.values()) {
    if (pending === "__all__") {
      sidebarLocalAll = true;
      sidebarLocalAccounts.clear();
      break;
    }
    if (!sidebarLocalAll) sidebarLocalAccounts.add(pending);
  }
  if (accountId) {
    if (!sidebarLocalAll) sidebarLocalAccounts.add(accountId);
  } else {
    sidebarLocalAll = true;
    sidebarLocalAccounts.clear();
  }
  if (remote) for (const a of S.accounts.filter(a => !accountId || a.id === accountId)) {
    sidebarRemoteRequests.set(a.id, force || sidebarRemoteRequests.get(a.id) || false);
    mergeRequestedSidebarFolders(sidebarRemoteFolders, a.id, folders);
  }
  ++sidebarCountsSeq;
  clearTimeout(sidebarCountsTimer);
  sidebarCountsTimer = null;
  if (isWindowSuspended()) {
    suspendDirty.sidebarCounts = true;
    return;
  }
  sidebarCountsTimer = setTimeout(refreshSidebarCounts, 150);
}
async function refreshSidebarCounts() {
  if (!window.MailBeaconSidebarCounts) return;
  if (isWindowSuspended()) {
    clearTimeout(sidebarCountsTimer);
    sidebarCountsTimer = null;
    suspendDirty.sidebarCounts = true;
    return;
  }
  sidebarCountsTimer = null;
  const seq = ++sidebarCountsSeq, scope = sidebarAccountScope();
  const localAccountId = (!sidebarLocalAll && sidebarLocalAccounts.size === 1)
    ? [...sidebarLocalAccounts][0]
    : null;
  sidebarLocalAll = false;
  sidebarLocalAccounts.clear();
  const requested = [...sidebarRemoteRequests]; sidebarRemoteRequests.clear();
  const requestedFolders = new Map(sidebarRemoteFolders); sidebarRemoteFolders.clear();
  const current = () => seq === sidebarCountsSeq && scope === sidebarAccountScope();
  sidebarLocalInFlight.set(seq, localAccountId || "__all__");
  try {
    const snapshot = await invoke('get_sidebar_counts', { accountId: localAccountId });
    if (current()) applySidebarCounts(snapshot);
  } catch (error) { console.warn('读取邮件数量失败', error); }
  finally { sidebarLocalInFlight.delete(seq); }
  if (scope !== sidebarAccountScope() || isWindowSuspended()) {
    for (const [id, force] of requested) if (account(id)) {
      sidebarRemoteRequests.set(id, force || sidebarRemoteRequests.get(id) || false);
      const folderSet = requestedFolders.get(id);
      mergeRequestedSidebarFolders(sidebarRemoteFolders, id, folderSet instanceof Set ? [...folderSet] : null);
    }
    if (isWindowSuspended()) {
      if (sidebarRemoteRequests.size) suspendDirty.sidebarCounts = true;
      return;
    }
    if (sidebarRemoteRequests.size) scheduleSidebarCounts();
    return;
  }
  await Promise.allSettled(requested.filter(([id]) => account(id)).map(async ([accountId, force]) => {
    const folderSet = requestedFolders.get(accountId);
    if (sidebarRemoteRunning.has(accountId)) {
      sidebarRemoteRequests.set(accountId, force || sidebarRemoteRequests.get(accountId) || false);
      mergeRequestedSidebarFolders(sidebarRemoteFolders, accountId, folderSet instanceof Set ? [...folderSet] : null);
      return;
    }
    sidebarRemoteRunning.add(accountId);
    try {
      const folderList = folderSet instanceof Set && folderSet.size ? [...folderSet] : null;
      const snapshot = await invoke('refresh_sidebar_counts', folderList ? { accountId, force, folders: folderList } : { accountId, force });
      if (current()) applySidebarCounts(snapshot);
    } catch (error) { console.warn('核对邮件数量失败', error); }
    finally {
      sidebarRemoteRunning.delete(accountId);
      // A mutation during STATUS needs a new round, not the running job's old snapshot.
      if (sidebarRemoteRequests.has(accountId)) scheduleSidebarCounts({ accountId });
    }
  }));
}

/** 当前视图里的邮件（已按时间排好、按搜索和「只看未读」过滤） */
function searchActive() { return window.MailBeaconSearch?.active(S) ?? !!S.query.trim(); }
function dedupeLogicalMessages(items, preferredFolder = "INBOX") {
  if (!Array.isArray(items) || items.length < 2) return items;
  const chosen = new Map();
  const score = (m) => (isSel(m) ? 4 : 0) + (m.folder === "INBOX" ? 2 : 0) + (m.folder === preferredFolder ? 1 : 0);
  for (const m of items) {
    const lk = logicalKey(m);
    if (!lk) continue;
    const prev = chosen.get(lk);
    if (!prev || score(m) > score(prev)) chosen.set(lk, m);
  }
  if (!chosen.size) return items;
  const emitted = new Set();
  const out = [];
  for (const m of items) {
    const lk = logicalKey(m);
    if (!lk) { out.push(m); continue; }
    if (emitted.has(lk)) continue;
    emitted.add(lk);
    out.push(chosen.get(lk));
  }
  return out;
}
function currentListRaw() {
  const query = S.query.trim();
  const q = query.toLocaleLowerCase();
  const scoped = S.results.get("__search");
  if (searchActive() && scoped?.query === query) {
    // Provisional rows are display-only. Navigation, selection and bulk
    // operations must never treat the previous query as confirmed matches.
    return scoped.pending ? [] : dedupeLogicalMessages(scoped.items, S.folder);
  }
  if (searchActive() && !q) return [];
  const ids = S.acct === "all" ? S.accounts.map((a) => a.id) : [S.acct];
  let items = ids.flatMap((id) => {
    const k = key(id, S.folder);
    // 服务器已按正文等字段匹配过，不再用本地摘要二次过滤；结果到达前先在已加载邮件中即时筛选。
    const result = S.results.get(k);
    if (q && result?.query === query) return result.items;
    const list = S.lists.get(k) || [];
    if (!q) return list;
    return list.filter((m) =>
      [m.fromName, m.fromAddr, m.subject, m.to, S.previews.get(messagePreviewKey(m))]
        .some((x) => typeof x === "string" && x.toLocaleLowerCase().includes(q)));
  });
  // 按收件时间排，不按 UID：导入/迁移过的邮箱里两者顺序可能不一致
  items = items.slice().sort((a, b) => b.date - a.date || b.uid - a.uid);
  if (q || window.MailBeaconViews.isVirtual(S.folder)) items = dedupeLogicalMessages(items, S.folder);
  // 「所有未读」里刚读过的邮件移出列表（正在看的那封除外）
  if (S.folder === "__unread") items = items.filter((m) => !m.seen || isSel(m));
  if (S.folder === "__starred") items = items.filter((m) => m.flagged || isSel(m));
  // 搜索时筛选栏隐藏，筛选也不生效，避免结果被看不见的条件过滤
  if (S.searching || q) return items;
  if (S.mailReminders?.length && S.mailReminders.some((r) => r?.kind === "snooze")) {
    items = items.filter(m => !window.MailBeaconProductivity?.hiddenBySnooze(m, S.mailReminders, { folder: S.folder, search: searchActive() }));
  }
  return window.MailBeaconViews.filterMessages(items, S.filter, (id) => [account(id)?.email].filter(Boolean), isSel);
}
let visibleListSnapshot = null, visibleListPending = 0, visibleListArrivals = [], deferredListRender = false, renderedListKeys = [], renderedListScope = "";
let renderListCache = null;
function withRenderListCache(fn) {
  if (renderListCache) return fn();
  renderListCache = { list: null, hasList: false, groups: null, hasGroups: false };
  try {
    return fn();
  } finally {
    renderListCache = null;
  }
}
const listMessageKey = m => window.MailBeaconProductivity?.sourceKey(m) || messageKey(m);
function currentList() {
  if (renderListCache?.hasList) return renderListCache.list;
  const items = currentListRaw();
  let result = items;
  if (window.MailBeaconReaderMotion?.createListSnapshot) {
    visibleListSnapshot ||= window.MailBeaconReaderMotion.createListSnapshot(listMessageKey);
    const scope = JSON.stringify([S.acct,S.folder,S.activeSavedView,S.savedSearchSpec,S.searchScope,S.searchIncludeExcluded,S.query,S.searchFilters,S.filter,S.threads]);
    const snapshot = visibleListSnapshot.update(items,{scope,gesture:typeof batchDrag !== 'undefined' && !!batchDrag});
    visibleListPending = snapshot.pending;
    visibleListArrivals = snapshot.arrivals;
    result = snapshot.items;
  }
  if (renderListCache) {
    renderListCache.list = result;
    renderListCache.hasList = true;
  }
  return result;
}
function openNewMail() {
  currentList();
  const arrivals = visibleListArrivals.slice();
  const target = arrivals[0];
  if (!target) return renderList();
  const batch = new Set(arrivals.map(listMessageKey));
  return guardComposeNavigation(() => {
    // The original target may have been removed or replaced while saving.
    const remaining = currentList().filter(message => batch.has(listMessageKey(message)));
    if (!remaining.length) return renderList();
    // Dismiss the batch the user chose, without marking its other messages read
    // or swallowing mail received while a draft was being saved.
    for (const message of remaining) visibleListSnapshot?.acknowledge(message);
    return openMessageNow(remaining[0], { focusRow: true, alignRow: "start" });
  }, target);
}
/** 所有缓存的邮件列表，包括搜索结果 */
const allLists = () => [...S.lists.values(), ...[...S.results.values()].map((r) => r.items), ...(S.thread ? [S.thread.items] : [])];
const isSel = (m) => S.sel && S.sel.accountId === m.accountId && S.sel.folder === m.folder && S.sel.uid === m.uid;

const sameMsg = (m, accountId, folder, uid) => m.accountId === accountId && m.folder === folder && m.uid === uid;
function entitySourceKey(m) {
  if (!m || !m.accountId || m.uid == null) return "";
  if (typeof MS === "function" && MS()?.key) return MS().key(m);
  return JSON.stringify([m.accountId, m.receiveEpoch ?? 1, m.folder || "INBOX", m.uidValidity ?? 0, m.uid]);
}
function logicalKey(m) {
  if (!m?.accountId || typeof m.gmMsgid !== "string" || !m.gmMsgid) return null;
  return `${m.accountId}|${m.receiveEpoch ?? 1}|gm:${m.gmMsgid}`;
}
function sameLabels(a, b) {
  if (a === b) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}
function syncGmailStarredLabel(m, flagged) {
  if (!Array.isArray(m?.gmLabels)) return;
  const has = m.gmLabels.includes("\\Starred");
  if (flagged && !has) m.gmLabels = [...m.gmLabels, "\\Starred"];
  else if (!flagged && has) m.gmLabels = m.gmLabels.filter((l) => l !== "\\Starred");
}
function removeGmailLabel(m, label) {
  if (!label || !Array.isArray(m?.gmLabels)) return;
  if (m.gmLabels.includes(label)) m.gmLabels = m.gmLabels.filter((l) => l !== label);
}
function addGmailLabel(m, label) {
  if (!label || !Array.isArray(m?.gmLabels)) return;
  if (!m.gmLabels.includes(label)) m.gmLabels = [...m.gmLabels, label];
}
function gmailLabelForFolder(accountId, folderPath) {
  if (!folderPath || folderPath.startsWith("__")) return null;
  if (folderPath === "INBOX") return "\\Inbox";
  const role = folderInfo(accountId, folderPath)?.role;
  if (role === "all") return null;
  const roleMap = {
    inbox: "\\Inbox",
    starred: "\\Starred",
    important: "\\Important",
    sent: "\\Sent",
    drafts: "\\Draft",
    junk: "\\Spam",
    trash: "\\Trash",
  };
  return roleMap[role] || folderPath;
}
function isInboxMember(m) {
  if (!m) return false;
  if (m.folder === "INBOX") return true;
  return Array.isArray(m.gmLabels) && m.gmLabels.includes("\\Inbox");
}
function collectByLocation(accountId, folder, uid, predicate = null) {
  const found = new Set();
  const loc = S.byLocation.get(locationKey(accountId, folder, uid));
  if (loc) {
    for (const m of loc) {
      if (!predicate || predicate(m)) found.add(m);
    }
  }
  // Safe targeted check for any un-interned objects in active thread/search views.
  if (Array.isArray(S.thread?.items)) {
    for (const m of S.thread.items) {
      if (!found.has(m) && sameMsg(m, accountId, folder, uid) && (!predicate || predicate(m))) found.add(m);
    }
  }
  if (S.results.size) {
    for (const res of S.results.values()) {
      if (!Array.isArray(res?.items)) continue;
      for (const m of res.items) {
        if (!found.has(m) && sameMsg(m, accountId, folder, uid) && (!predicate || predicate(m))) found.add(m);
      }
    }
  }
  // Only fall back to the owning folder & virtual lists when S.byLocation has no canonical entity
  // (e.g. un-interned test fixtures); never scan allLists() or S.messages.values().
  if (!loc || !loc.size) {
    for (const listKey of [key(accountId, folder), key(accountId, "__unread"), key(accountId, "__starred")]) {
      const list = S.lists.get(listKey);
      if (!Array.isArray(list)) continue;
      for (const m of list) {
        if (!found.has(m) && sameMsg(m, accountId, folder, uid) && (!predicate || predicate(m))) found.add(m);
      }
    }
  }
  return found;
}
function collectByLogicalId(accountId, epoch, gmId, excludeSet = null) {
  const found = new Set();
  if (!gmId) return found;
  const lk = `${accountId}|${epoch}|gm:${gmId}`;
  const skSet = S.byLogicalId.get(lk);
  if (skSet) {
    for (const sk of skSet) {
      const m = S.messages.get(sk);
      if (m && (!excludeSet || !excludeSet.has(m))) found.add(m);
    }
  }
  if (Array.isArray(S.thread?.items)) {
    for (const m of S.thread.items) {
      if ((!excludeSet || !excludeSet.has(m)) && !found.has(m)
        && m.accountId === accountId && (m.receiveEpoch ?? 1) === epoch && m.gmMsgid === gmId) {
        found.add(m);
      }
    }
  }
  if (S.results.size) {
    for (const res of S.results.values()) {
      if (!Array.isArray(res?.items)) continue;
      for (const m of res.items) {
        if ((!excludeSet || !excludeSet.has(m)) && !found.has(m)
          && m.accountId === accountId && (m.receiveEpoch ?? 1) === epoch && m.gmMsgid === gmId) {
          found.add(m);
        }
      }
    }
  }
  return found;
}
function isEntityInboxUnread(target) {
  if (!target) return null;
  const { accountId, folder, uid } = target;
  const epoch = target.receiveEpoch ?? account(accountId)?.receiveEpoch ?? 1;
  const matchSet = collectByLocation(accountId, folder, uid);
  const gmId = [target.gmMsgid, ...[...matchSet].map((m) => m.gmMsgid)]
    .find((v) => typeof v === "string" && v.length > 0) || null;
  if (gmId) {
    for (const m of collectByLogicalId(accountId, epoch, gmId, matchSet)) {
      matchSet.add(m);
    }
  }
  const matches = [...matchSet];
  const inboxRows = matches.filter(isInboxMember);
  if (!inboxRows.length) return isInboxMember(target) ? !target.seen : null;
  const realInbox = inboxRows.find((m) => m.folder === "INBOX");
  return realInbox ? !realInbox.seen : !inboxRows[0].seen;
}
function locationKey(accountId, folder, uid) {
  return `${accountId}|${folder}|${uid}`;
}
function registerLocationIndex(m) {
  if (!m || !m.accountId || !m.folder || !m.uid) return;
  const k = locationKey(m.accountId, m.folder, m.uid);
  let set = S.byLocation.get(k);
  if (!set) { set = new Set(); S.byLocation.set(k, set); }
  set.add(m);
}
function unregisterLocationIndex(m) {
  if (!m || !m.accountId || !m.folder || !m.uid) return;
  const k = locationKey(m.accountId, m.folder, m.uid);
  const set = S.byLocation.get(k);
  if (set) {
    set.delete(m);
    if (!set.size) S.byLocation.delete(k);
  }
}
function registerLogicalIndex(m, sk = entitySourceKey(m)) {
  const lk = logicalKey(m);
  if (!lk || !sk) return;
  let set = S.byLogicalId.get(lk);
  if (!set) {
    set = new Set();
    S.byLogicalId.set(lk, set);
  }
  set.add(sk);
}
function isObservedOnlyConfirmedEntry(entry) {
  if (!entry || typeof entry !== "object") return false;
  const values = Object.values(entry);
  return values.length > 0 && values.every((v) => v && v.origin !== "mutation");
}
function setConfirmedFlagsEntry(id, saved) {
  if (!id || !saved || !Object.keys(saved).length) return;
  S.confirmedFlags.delete(id);
  S.confirmedFlags.set(id, saved);
  if (isObservedOnlyConfirmedEntry(saved)) {
    confirmedObservedKeys.delete(id);
    confirmedObservedKeys.add(id);
    if (confirmedObservedKeys.size > CONFIRMED_FLAGS_OBSERVED_CAP) {
      for (const oldest of confirmedObservedKeys) {
        if (confirmedObservedKeys.size <= CONFIRMED_FLAGS_OBSERVED_CAP) break;
        const entry = S.confirmedFlags.get(oldest);
        if (!entry || !isObservedOnlyConfirmedEntry(entry)) {
          confirmedObservedKeys.delete(oldest);
          continue;
        }
        if (S.flagOperations.has(oldest) || S.seenIntents.has(oldest)) continue;
        const liveEntity = S.messages.get(oldest);
        if (liveEntity) {
          const entryRevs = Object.values(entry)
            .map((v) => v?.revision)
            .filter(Number.isSafeInteger);
          if (entryRevs.length) {
            liveEntity._observedRev = Math.max(
              Number.isSafeInteger(liveEntity._observedRev) ? liveEntity._observedRev : -1,
              ...entryRevs,
            );
          }
        }
        S.confirmedFlags.delete(oldest);
        confirmedObservedKeys.delete(oldest);
      }
    }
  } else {
    confirmedObservedKeys.delete(id);
  }
}
function setSeenIntent(id, operationId) {
  if (!id) return;
  S.seenIntents.delete(id);
  S.seenIntents.set(id, operationId);
  if (S.seenIntents.size > SEEN_INTENTS_CAP) {
    for (const oldest of S.seenIntents.keys()) {
      if (S.seenIntents.size <= SEEN_INTENTS_CAP) break;
      if (S.flagOperations.has(oldest)) continue;
      S.seenIntents.delete(oldest);
    }
  }
}
function deleteCanonicalEntity(m, sk = entitySourceKey(m)) {
  if (!sk) return;
  const existing = S.messages.get(sk) || m;
  S.messages.delete(sk);
  if (existing) unregisterLocationIndex(existing);
  const lk = existing && logicalKey(existing);
  const set = lk && S.byLogicalId.get(lk);
  if (set) {
    set.delete(sk);
    if (!set.size) S.byLogicalId.delete(lk);
  }
  const saved = S.confirmedFlags.get(sk);
  if (saved && isObservedOnlyConfirmedEntry(saved)) {
    S.confirmedFlags.delete(sk);
    confirmedObservedKeys.delete(sk);
  }
  S.seenIntents.delete(sk);
}
function recordLogicalFlagMutation(lk, flag, value, { primaryFolder = null, primaryRev = undefined, folderRevisions = null, siblings = [] } = {}) {
  if (!lk) return;
  const entryMap = S.logicalFlags.get(lk) || {};
  const prev = entryMap[flag];
  const exactRevs = {};
  const minRevs = { ...(prev?.minFolderRevisions || {}) };
  if (primaryFolder && Number.isSafeInteger(primaryRev)) {
    exactRevs[primaryFolder] = primaryRev;
    minRevs[primaryFolder] = primaryRev;
  }
  if (folderRevisions && typeof folderRevisions === "object") {
    for (const [fld, rev] of Object.entries(folderRevisions)) {
      if (Number.isSafeInteger(rev)) {
        exactRevs[fld] = rev;
        minRevs[fld] = rev;
      }
    }
  }
  for (const sib of siblings) {
    if (!sib?.folder || Number.isSafeInteger(exactRevs[sib.folder])) continue;
    const sibSk = entitySourceKey(sib);
    const sibSavedRev = sibSk ? S.confirmedFlags.get(sibSk)?.[flag]?.revision : undefined;
    const sibObservedRev = (sibSk ? S.messages.get(sibSk)?._observedRev : undefined) ?? sib._observedRev;
    const sibConfirmedRev = Number.isSafeInteger(sibSavedRev) ? sibSavedRev : sibObservedRev;
    if (Number.isSafeInteger(sibConfirmedRev)) {
      minRevs[sib.folder] = Math.max(minRevs[sib.folder] || 0, sibConfirmedRev + 1);
    }
  }
  entryMap[flag] = {
    value,
    origin: "mutation",
    folderRevisions: exactRevs,
    minFolderRevisions: minRevs,
  };
  S.logicalFlags.set(lk, entryMap);
}
function reconcileLogicalFlags(source, merged, revision, { fromLocal = false, serverPush = false, acknowledgement = false } = {}) {
  if (acknowledgement || !merged) return merged;
  const lk = logicalKey(merged) || logicalKey(source);
  if (!lk) return merged;
  const entryMap = S.logicalFlags.get(lk);
  if (!entryMap) return merged;
  const folder = merged.folder || source?.folder || "INBOX";
  const sk = entitySourceKey(source);
  for (const flag of ["seen", "flagged"]) {
    if (typeof merged[flag] !== "boolean") continue;
    const logical = entryMap[flag];
    if (!logical || logical.origin !== "mutation") continue;
    const minRev = logical.minFolderRevisions?.[folder];
    if (Number.isSafeInteger(minRev)) {
      if (!Number.isSafeInteger(revision) || revision < minRev) {
        merged[flag] = logical.value;
        if (sk) {
          const saved = S.confirmedFlags.get(sk) || {};
          saved[flag] = { revision: minRev, value: logical.value, origin: "mutation" };
          setConfirmedFlagsEntry(sk, saved);
        }
      } else if (!fromLocal) {
        logical.value = merged[flag];
        logical.origin = "observed";
        logical.folderRevisions[folder] = revision;
        logical.minFolderRevisions[folder] = revision;
      }
    } else if (merged[flag] !== logical.value) {
      merged[flag] = logical.value;
      const calibrated = Number.isSafeInteger(revision) ? revision + 1 : null;
      if (calibrated !== null) logical.minFolderRevisions[folder] = calibrated;
      if (sk) {
        const saved = S.confirmedFlags.get(sk) || {};
        saved[flag] = { revision: calibrated, value: logical.value, origin: "mutation" };
        setConfirmedFlagsEntry(sk, saved);
      }
    } else if (Number.isSafeInteger(revision)) {
      logical.minFolderRevisions[folder] = revision;
    }
  }
  return merged;
}
function purgeAccountEntities(accountId, predicate = null) {
  for (const [sk, m] of S.messages) {
    if (m.accountId !== accountId || (predicate && !predicate(m))) continue;
    deleteCanonicalEntity(m, sk);
  }
  const prefix = `["${accountId}",`;
  for (const map of [S.confirmedFlags, S.seenIntents, S.flagOperations]) {
    for (const k of [...map.keys()]) {
      if (!k.startsWith(prefix)) continue;
      if (!predicate) {
        map.delete(k);
        if (map === S.confirmedFlags) confirmedObservedKeys.delete(k);
        continue;
      }
      try {
        const parsed = JSON.parse(k);
        if (Array.isArray(parsed) && predicate({
          accountId: parsed[0],
          receiveEpoch: parsed[1],
          folder: parsed[2],
          uidValidity: parsed[3],
          uid: parsed[4],
        })) {
          map.delete(k);
          if (map === S.confirmedFlags) confirmedObservedKeys.delete(k);
        }
      } catch { /* ignore malformed custom key */ }
    }
  }
  if (!predicate) {
    for (const k of [...S.byLogicalId.keys()]) if (k.startsWith(accountId + "|")) S.byLogicalId.delete(k);
    for (const k of [...S.byLocation.keys()]) if (k.startsWith(accountId + "|")) S.byLocation.delete(k);
    for (const k of [...S.logicalFlags.keys()]) if (k.startsWith(accountId + "|")) S.logicalFlags.delete(k);
  } else {
    for (const k of [...S.logicalFlags.keys()]) {
      if (k.startsWith(accountId + "|") && !S.byLogicalId.has(k)) S.logicalFlags.delete(k);
    }
  }
}
function internMessage(raw, revision = undefined, options = {}) {
  if (!raw || typeof raw !== "object") return raw;
  const acknowledgement = options === true || !!options?.acknowledgement;
  const fromLocal = !!options?.fromLocal;
  const serverPush = !!options?.serverPush;
  const sk = entitySourceKey(raw);
  if (!sk) return raw;
  const existing = S.messages.get(sk);
  const merged = mergeConfirmedFlags(raw, raw, revision, acknowledgement, { serverPush, interning: true });
  const lk = logicalKey(merged) || (existing && logicalKey(existing));
  if (lk && !merged.gmMsgid && existing?.gmMsgid) merged.gmMsgid = existing.gmMsgid;
  reconcileLogicalFlags(raw, merged, revision, { fromLocal, serverPush, acknowledgement });
  if (typeof merged.flagged === "boolean") syncGmailStarredLabel(merged, merged.flagged);
  if (existing) {
    const keepOnline = fromLocal && existing.localOnly === false;
    const prevGmMsgid = existing.gmMsgid;
    const prevGmThrid = existing.gmThrid;
    const prevGmLabels = existing.gmLabels;
    const prevObservedRev = existing._observedRev;
    Object.assign(existing, merged);
    if (keepOnline) existing.localOnly = false;
    if (merged.gmMsgid === undefined && prevGmMsgid !== undefined) existing.gmMsgid = prevGmMsgid;
    if (merged.gmThrid === undefined && prevGmThrid !== undefined) existing.gmThrid = prevGmThrid;
    if (merged.gmLabels === undefined && prevGmLabels !== undefined) existing.gmLabels = prevGmLabels;
    const nextObservedRev = Math.max(
      Number.isSafeInteger(prevObservedRev) ? prevObservedRev : -1,
      Number.isSafeInteger(merged._observedRev) ? merged._observedRev : -1,
    );
    if (nextObservedRev >= 0) existing._observedRev = nextObservedRev;
    registerLogicalIndex(existing, sk);
    registerLocationIndex(existing);
    return existing;
  }
  const canonical = { ...merged };
  S.messages.set(sk, canonical);
  registerLogicalIndex(canonical, sk);
  registerLocationIndex(canonical);
  return canonical;
}
function syncVirtualListsForAccount(accountId, candidates = []) {
  const unreadKey = key(accountId, "__unread");
  if (S.lists.has(unreadKey)) {
    const list = (S.lists.get(unreadKey) || []).filter((m) => !m.seen || isSel(m));
    const unreadSources = new Set(listSources(accountId, "__unread").map((s) => s.folder));
    const seenSk = new Set();
    const seenLk = new Set();
    for (const x of list) {
      const sk = entitySourceKey(x); if (sk) seenSk.add(sk);
      const lk = logicalKey(x); if (lk) seenLk.add(lk);
    }
    for (const m of candidates) {
      if (m.accountId !== accountId || m.seen || !unreadSources.has(m.folder)) continue;
      const sk = entitySourceKey(m), lk = logicalKey(m);
      if ((sk && seenSk.has(sk)) || (lk && seenLk.has(lk))) continue;
      list.push(m);
      if (sk) seenSk.add(sk);
      if (lk) seenLk.add(lk);
    }
    list.sort((a, b) => b.date - a.date || b.uid - a.uid);
    S.lists.set(unreadKey, list);
  }
  const starredKey = key(accountId, "__starred");
  if (S.lists.has(starredKey)) {
    const list = (S.lists.get(starredKey) || []).filter((m) => m.flagged || isSel(m));
    const starredSources = new Set(listSources(accountId, "__starred").map((s) => s.folder));
    const seenSk = new Set();
    const seenLk = new Set();
    for (const x of list) {
      const sk = entitySourceKey(x); if (sk) seenSk.add(sk);
      const lk = logicalKey(x); if (lk) seenLk.add(lk);
    }
    const byGroup = new Map();
    for (const m of candidates) {
      if (m.accountId !== accountId || !m.flagged) continue;
      const isGmail = typeof m.gmMsgid === "string" && m.gmMsgid.length > 0;
      if (!isGmail && !starredSources.has(m.folder)) continue;
      const groupKey = logicalKey(m) || entitySourceKey(m);
      const prev = byGroup.get(groupKey);
      if (!prev || (starredSources.has(m.folder) && !starredSources.has(prev.folder))) byGroup.set(groupKey, m);
    }
    for (const m of byGroup.values()) {
      const sk = entitySourceKey(m), lk = logicalKey(m);
      if ((sk && seenSk.has(sk)) || (lk && seenLk.has(lk))) continue;
      list.push(m);
      if (sk) seenSk.add(sk);
      if (lk) seenLk.add(lk);
    }
    list.sort((a, b) => b.date - a.date || b.uid - a.uid);
    S.lists.set(starredKey, list);
  }
}
function findMsg(sel) {
  if (!sel) return null;
  const locCandidates = S.byLocation?.get(locationKey(sel.accountId, sel.folder, sel.uid));
  if (locCandidates) {
    for (const m of locCandidates) {
      if ((!sel.receiveEpoch || !m.receiveEpoch || m.receiveEpoch === sel.receiveEpoch) && (!sel.uidValidity || !m.uidValidity || m.uidValidity === sel.uidValidity)) {
        return m;
      }
    }
  }
  for (const list of allLists()) {
    const m = list.find((x) => sameMsg(x, sel.accountId, sel.folder, sel.uid) && (!sel.receiveEpoch || !x.receiveEpoch || x.receiveEpoch === sel.receiveEpoch) && (!sel.uidValidity || !x.uidValidity || x.uidValidity === sel.uidValidity));
    if (m) return m;
  }
  if (S.attachmentPreviewMail && sameMsg(S.attachmentPreviewMail, sel.accountId, sel.folder, sel.uid)) {
    return S.attachmentPreviewMail;
  }
  for (const m of S.messages.values()) {
    if (sameMsg(m, sel.accountId, sel.folder, sel.uid) && (!sel.receiveEpoch || !m.receiveEpoch || m.receiveEpoch === sel.receiveEpoch) && (!sel.uidValidity || !m.uidValidity || m.uidValidity === sel.uidValidity)) {
      return m;
    }
  }
  return null;
}

function applyEntityPatch(target, patch, { source = null, flagsRevision = undefined, folderRevisions = null, acknowledgement = false, updateUnreadCount = false, prevInboxUnread = undefined } = {}) {
  if (!target || !patch) return [];
  const { accountId, folder, uid } = target;
  const epoch = target.receiveEpoch ?? source?.receiveEpoch ?? account(accountId)?.receiveEpoch ?? 1;
  const matchesPrimary = (m) => sameMsg(m, accountId, folder, uid)
    && (!source || sameMailSource(window.MailBeaconSearch?.source(m), source));

  const primarySet = collectByLocation(accountId, folder, uid, matchesPrimary);
  const primaryList = [...primarySet];
  const gmId = [patch.gmMsgid, target.gmMsgid, ...primaryList.map((m) => m.gmMsgid)]
    .find((v) => typeof v === "string" && v.length > 0) || null;
  const lk = gmId ? `${accountId}|${epoch}|gm:${gmId}` : null;

  const hasCrossFolderField = "seen" in patch || "flagged" in patch || "gmLabels" in patch;
  const siblingSet = gmId && hasCrossFolderField
    ? collectByLogicalId(accountId, epoch, gmId, primarySet)
    : new Set();

  const allMatched = [...primaryList, ...siblingSet];
  const inboxEntities = allMatched.filter(isInboxMember);
  const realInboxBefore = inboxEntities.find((m) => m.folder === "INBOX");
  const computedWasInboxUnread = inboxEntities.length
    ? (realInboxBefore ? !realInboxBefore.seen : !inboxEntities[0].seen)
    : null;
  const wasInboxUnread = typeof prevInboxUnread === "boolean" || prevInboxUnread === null
    ? prevInboxUnread
    : computedWasInboxUnread;

  if (acknowledgement) {
    const flagKeys = ["seen", "flagged"].filter((f) => typeof patch[f] === "boolean");
    if (flagKeys.length) {
      const primarySource = source || primaryList[0] || target;
      const primaryRev = Number.isSafeInteger(flagsRevision)
        ? flagsRevision
        : (Number.isSafeInteger(folderRevisions?.[folder]) ? folderRevisions[folder] : undefined);
      if (lk) {
        for (const f of flagKeys) {
          recordLogicalFlagMutation(lk, f, patch[f], {
            primaryFolder: folder,
            primaryRev,
            folderRevisions,
            siblings: [...siblingSet],
          });
        }
      }
      if (entitySourceKey(primarySource)) {
        const flagPatch = Object.fromEntries(flagKeys.map((f) => [f, patch[f]]));
        mergeConfirmedFlags(primarySource, flagPatch, primaryRev, true);
      }
      for (const sib of siblingSet) {
        const sibRev = Number.isSafeInteger(folderRevisions?.[sib.folder]) ? folderRevisions[sib.folder] : undefined;
        const flagPatch = Object.fromEntries(flagKeys.map((f) => [f, patch[f]]));
        mergeConfirmedFlags(sib, flagPatch, sibRev, true);
      }
    }
  }

  for (const m of primaryList) {
    Object.assign(m, patch);
    if (typeof patch.flagged === "boolean") syncGmailStarredLabel(m, patch.flagged);
    if (gmId && !m.gmMsgid) m.gmMsgid = gmId;
    registerLogicalIndex(m);
  }

  if (siblingSet.size) {
    const sibPatch = {};
    if (typeof patch.seen === "boolean") sibPatch.seen = patch.seen;
    if (typeof patch.flagged === "boolean") sibPatch.flagged = patch.flagged;
    if (Array.isArray(patch.gmLabels)) sibPatch.gmLabels = [...patch.gmLabels];
    for (const sib of siblingSet) {
      Object.assign(sib, sibPatch);
      if (typeof sibPatch.flagged === "boolean") syncGmailStarredLabel(sib, sibPatch.flagged);
      registerLogicalIndex(sib);
    }
  }

  if (updateUnreadCount && typeof patch.seen === "boolean") {
    const live = S.live[accountId];
    const inboxRev = folder === "INBOX" && Number.isSafeInteger(flagsRevision)
      ? flagsRevision
      : (Number.isSafeInteger(folderRevisions?.INBOX) ? folderRevisions.INBOX : undefined);
    const alreadyCountedByUnreadEvent = Number.isSafeInteger(inboxRev)
      && Number.isSafeInteger(live?.unreadCountRevision)
      && live.unreadCountRevision >= inboxRev;
    if (live && Number.isSafeInteger(inboxRev)) {
      live.unreadRevision = Math.max(live.unreadRevision || 0, inboxRev);
    }
    if (typeof wasInboxUnread === "boolean" && live && typeof live.unread === "number" && !alreadyCountedByUnreadEvent) {
      const nowInboxUnread = !patch.seen;
      if (wasInboxUnread !== nowInboxUnread) {
        live.unread = Math.max(0, live.unread + (nowInboxUnread ? 1 : -1));
      }
      if (Number.isSafeInteger(inboxRev)) {
        live.unreadCountRevision = Math.max(live.unreadCountRevision || 0, inboxRev);
      }
    }
  }

  if ("seen" in patch || "flagged" in patch) {
    syncVirtualListsForAccount(accountId, allMatched);
  }
  return allMatched;
}

function dropEntity(target, { action = null, targetFolder = null, viewFolder = null, prevInboxUnread = undefined, inboxRevision = undefined } = {}) {
  if (!target) return [];
  const { accountId, folder, uid } = target;
  const epoch = target.receiveEpoch ?? account(accountId)?.receiveEpoch ?? 1;
  const primaryMatches = [...collectByLocation(accountId, folder, uid)];
  const gmId = [target.gmMsgid, ...primaryMatches.map((m) => m.gmMsgid)]
    .find((v) => typeof v === "string" && v.length > 0) || null;

  const allMailPath = folderByRole(accountId, "all")?.path || "[Gmail]/All Mail";
  const isAllMailSource = folder === allMailPath || folderInfo(accountId, folder)?.role === "all";
  const targetRole = targetFolder ? folderInfo(accountId, targetFolder)?.role : null;
  const dropAllSiblings = !!gmId && (action === "trash" || action === "junk" || targetRole === "trash" || targetRole === "junk");

  const toDrop = new Map();
  const addDrop = (acct, fld, u, ep = epoch, uv = undefined) => {
    const id = `${acct}|${fld}|${u}`;
    if (!toDrop.has(id)) toDrop.set(id, { accountId: acct, folder: fld, uid: u, receiveEpoch: ep, uidValidity: uv });
  };
  addDrop(accountId, folder, uid, epoch, target.uidValidity);

  const adjustUnreadForRemoval = (wasUnread) => {
    const live = S.live[accountId];
    if (!wasUnread || !live || typeof live.unread !== "number") return;
    const alreadyCounted = Number.isSafeInteger(inboxRevision)
      && Number.isSafeInteger(live.unreadCountRevision)
      && live.unreadCountRevision >= inboxRevision;
    if (Number.isSafeInteger(inboxRevision)) {
      live.unreadRevision = Math.max(live.unreadRevision || 0, inboxRevision);
    }
    if (!alreadyCounted) {
      live.unread = Math.max(0, live.unread - 1);
      if (Number.isSafeInteger(inboxRevision)) {
        live.unreadCountRevision = Math.max(live.unreadCountRevision || 0, inboxRevision);
      }
    }
  };

  if (gmId) {
    const siblings = [...collectByLogicalId(accountId, epoch, gmId)];
    const computedInboxUnread = (() => {
      const inboxRows = siblings.filter(isInboxMember);
      if (!inboxRows.length) return false;
      const realInbox = inboxRows.find((m) => m.folder === "INBOX");
      return realInbox ? !realInbox.seen : !inboxRows[0].seen;
    })();
    const wasInboxUnread = typeof prevInboxUnread === "boolean" ? prevInboxUnread : computedInboxUnread;

    if (dropAllSiblings) {
      for (const sib of siblings) {
        addDrop(sib.accountId, sib.folder, sib.uid, sib.receiveEpoch ?? epoch, sib.uidValidity);
      }
      adjustUnreadForRemoval(wasInboxUnread);
    } else if (action === "archive") {
      // Gmail archive ALWAYS removes \Inbox and retains the [Gmail]/All Mail entity!
      for (const sib of siblings) {
        removeGmailLabel(sib, "\\Inbox");
        if (sib.folder === "INBOX") {
          addDrop(sib.accountId, "INBOX", sib.uid, sib.receiveEpoch ?? epoch, sib.uidValidity);
        }
      }
      if (isAllMailSource) {
        toDrop.delete(`${accountId}|${folder}|${uid}`);
      }
      for (const listKey of [key(accountId, "INBOX"), key(accountId, "__unread")]) {
        if (S.lists.has(listKey)) {
          S.lists.set(listKey, (S.lists.get(listKey) || []).filter((m) => m.gmMsgid !== gmId));
        }
      }
      adjustUnreadForRemoval(wasInboxUnread);
    } else if (action === "move" || action === "inbox") {
      const effectiveTarget = action === "inbox" ? "INBOX" : targetFolder;
      const dstLabel = gmailLabelForFolder(accountId, effectiveTarget);
      const srcFolderForLabel = isAllMailSource ? viewFolder : folder;
      const srcLabel = srcFolderForLabel && srcFolderForLabel !== allMailPath
        ? gmailLabelForFolder(accountId, srcFolderForLabel)
        : null;
      for (const sib of siblings) {
        if (srcLabel) removeGmailLabel(sib, srcLabel);
        if (dstLabel) addGmailLabel(sib, dstLabel);
        if (srcLabel === "\\Inbox" && sib.folder === "INBOX") {
          addDrop(sib.accountId, "INBOX", sib.uid, sib.receiveEpoch ?? epoch, sib.uidValidity);
        }
      }
      if (isAllMailSource) {
        // Projected row in viewFolder (e.g. "Work" -> "Projects"): keep All Mail entity, remove only from viewFolder!
        toDrop.delete(`${accountId}|${folder}|${uid}`);
        if (viewFolder && viewFolder !== folder && S.lists.has(key(accountId, viewFolder))) {
          S.lists.set(key(accountId, viewFolder), (S.lists.get(accountId + "|" + viewFolder) || []).filter((m) => m.gmMsgid !== gmId));
        }
        if (srcLabel === "\\Inbox" && S.lists.has(key(accountId, "__unread"))) {
          S.lists.set(key(accountId, "__unread"), (S.lists.get(key(accountId, "__unread")) || []).filter((m) => m.gmMsgid !== gmId));
        }
      }
      if (srcLabel === "\\Inbox" && dstLabel !== "\\Inbox") {
        adjustUnreadForRemoval(wasInboxUnread);
      }
    }
  }

  const dropped = [...toDrop.values()];
  const droppedKeys = new Set(dropped.map((d) => locationKey(d.accountId, d.folder, d.uid)));
  const isDropped = (m) => droppedKeys.has(locationKey(m.accountId, m.folder, m.uid));
  for (const d of dropped) {
    if (action) S.removed.add(messageKey(d));
    viewCache.deleteMessage(d.accountId, d.folder, d.uid);
    const loc = S.byLocation.get(locationKey(d.accountId, d.folder, d.uid));
    if (loc) {
      for (const m of [...loc]) deleteCanonicalEntity(m);
    }
    const directSk = entitySourceKey(d);
    if (directSk && S.messages.has(directSk)) {
      deleteCanonicalEntity(S.messages.get(directSk), directSk);
    }
  }
  if (S.thread) {
    S.thread.items = S.thread.items.filter((m) => !isDropped(m));
    S.thread.stale = true;
  }
  for (const [k, list] of S.lists) {
    if (!k.startsWith(accountId + "|")) continue;
    const nextList = list.filter((m) => !isDropped(m));
    if (nextList.length !== list.length) S.lists.set(k, nextList);
  }
  for (const r of S.results.values()) {
    const nextItems = r.items.filter((m) => !isDropped(m));
    if (nextItems.length !== r.items.length) r.items = nextItems;
  }
  if (dropped.length) {
    attachmentCenter?.dropSource?.((src) => !!src && isDropped(src));
    scheduleAttachmentCenterRefresh();
  }
  return dropped;
}

/** 本地修改某封邮件（所有列表里的副本一起改） */
function patchMsg(accountId, folder, uid, patch, source = null) {
  applyEntityPatch({ accountId, folder, uid }, patch, { source });
}
function dropMsg(accountId, folder, uid) {
  dropEntity({ accountId, folder, uid });
}

async function loadFolders(accountId, { report = false } = {}) {
  const epoch = account(accountId)?.receiveEpoch ?? 1;
  const seq = (S.folderSeq.get(accountId) || 0) + 1;
  S.folderSeq.set(accountId, seq);
  try {
    const saved = await invoke("list_saved_folders", { accountId }).catch(() => []);
    if (saved?.length && S.folderSeq.get(accountId) === seq && (account(accountId)?.receiveEpoch ?? 1) === epoch && !S.folders[accountId]) { S.folders[accountId] = saved; render(); }
    const folders = await invoke("list_folders", { accountId });
    if (S.folderSeq.get(accountId) === seq && (account(accountId)?.receiveEpoch ?? 1) === epoch) {
      const view = S.folder;
      const prevSources = window.MailBeaconViews.isVirtual(view)
        ? JSON.stringify(window.MailBeaconViews.sources(view, S.folders[accountId] || []))
        : "";
      S.folders[accountId] = folders;
      scheduleSidebarCounts({ accountId, remote: true });
      S.folderErrors.delete(accountId);
      redrawNotifySection(accountId);
      // 之前因为缺少文件夹列表没能加载的聚合视图，或真实源文件夹变化（如 Gmail 星标走 All Mail），现在补上
      const k = key(accountId, view);
      const nextSources = window.MailBeaconViews.isVirtual(view)
        ? JSON.stringify(window.MailBeaconViews.sources(view, folders || []))
        : "";
      if (window.MailBeaconViews.isVirtual(view) && (S.acct === accountId || S.acct === "all")
          && !S.loading.has(k) && (!S.lists.has(k) || prevSources !== nextSources)) {
        loadList(accountId, view, { force: true });
      }
      render();
    }
    return folders;
  } catch (e) {
    if (report) throw e;
    console.warn("读取文件夹失败", e);
    return S.folders[accountId] || null;
  }
}

/**
 * list_messages 的返回值：{ items, complete }。`complete` 表示后端已经把整个
 * 文件夹一次给全了（摘要早就索引到本地），界面不用再显示「加载更早的邮件」。
 * 旧版本后端和测试里的假数据只有数组，按“还有更早的”处理。
 */
function listedPage(res) {
  if (Array.isArray(res)) return { items: res, complete: false, more: null, flagsRevision: undefined };
  if (Array.isArray(res?.items)) {
    return {
      items: res.items,
      complete: !!res.complete,
      more: typeof res.more === "boolean" ? res.more : null,
      uidValidity: res.uidValidity || null,
      flagsRevision: Number.isSafeInteger(res.flagsRevision) ? res.flagsRevision : undefined,
    };
  }
  // 不是约定的结构（旧后端、测试里的空返回值）：不动当前列表
  return { items: null, complete: false, more: null, flagsRevision: undefined };
}

function mergeListRows(previous, incoming) {
  const merged = new Map(keepPresent(previous).map(m => [MS().key(m), m]));
  for (const m of keepPresent(incoming)) merged.set(MS().key(m), m);
  return [...merged.values()].sort((a, b) => b.date - a.date || b.uid - a.uid);
}

function isFolderVisibleInView(accountId, realFolder) {
  if (!(S.acct === "all" || S.acct === accountId)) return false;
  if (S.folder === realFolder) return true;
  if (window.MailBeaconViews?.isVirtual(S.folder)) {
    return listSources(accountId, S.folder).some((src) => src.folder === realFolder);
  }
  return false;
}

function listSources(accountId, folder) {
  return window.MailBeaconViews.isVirtual(folder)
    ? window.MailBeaconViews.sources(folder, S.folders[accountId] || [])
    : [{ folder }];
}

function pruneSettledListArrivals(accountId, folder, virtual, sourcePages, arrivalSeq) {
  if (!S.listArrivals.size) return;
  const k = key(accountId, folder);
  const otherVirtualLoading = [...S.loading].some((lk) => lk !== k && lk.startsWith(accountId + "|")
    && window.MailBeaconViews?.isVirtual(lk.slice(accountId.length + 1)));
  if (otherVirtualLoading) return;
  const settledFolders = new Set();
  if (!virtual) {
    settledFolders.add(folder);
  } else {
    for (const src of sourcePages || []) {
      if (src?.folder && !S.loading.has(key(accountId, src.folder))) settledFolders.add(src.folder);
    }
  }
  if (!settledFolders.size) return;
  for (const [id, arrived] of S.listArrivals) {
    if (arrived && arrived.accountId === accountId && settledFolders.has(arrived.folder)
      && (arrived.version || 0) <= arrivalSeq) {
      S.listArrivals.delete(id);
    }
  }
}

async function loadList(accountId, folder, { more = false, force = false, forceRefresh = false, indexComplete = false, fromBoot = false } = {}) {
  const k = key(accountId, folder);
  const epoch = account(accountId)?.receiveEpoch ?? 1;
  const arrivalSeq = S.listArrivalSeq;
  if (more && S.localSnapshots.has(k)) return moreSavedMessages(accountId, folder);
  if (S.loading.has(k) && !force) return;
  const seq = (S.listSeq.get(k) || 0) + 1;
  S.listSeq.set(k, seq);
  S.loading.add(k);
  S.listErrors.delete(k);
  touchFolderLru(k);
  if (!fromBoot) render();
  let bootSavedTimer = null;
  let listSettled = false;
  try {
    const existing = S.lists.get(k) || [];
    let before = null;
    if (more && existing.length) {
      before = existing[0].uid;
      for (let i = 1; i < existing.length; i++) {
        if (existing[i].uid < before) before = existing[i].uid;
      }
    }
    // `force` replaces an in-flight UI request; only an explicit refresh or
    // mail operation should bypass the complete local index on the server.
    const refresh = forceRefresh && !more ? { forceRefresh: true } : {};
    const virtual = window.MailBeaconViews.isVirtual(folder);
    if (virtual && window.MailBeaconViews.needsFolders(folder) && !S.folders[accountId]) {
      const folders = await invoke("list_saved_folders", { accountId }).catch(() => null);
      if (S.listSeq.get(k) !== seq || (account(accountId)?.receiveEpoch ?? 1) !== epoch) return;
      if (Array.isArray(folders) && folders.length) S.folders[accountId] = folders;
    }
    const alreadyCompleteInMemory = !forceRefresh && S.exhausted.has(k) && (S.lists.get(k)?.length > 0) && !S.localSnapshots.has(k);
    const shouldPrefetchSaved = !more && !indexComplete && !alreadyCompleteInMemory && account(accountId)?.receiveProtocol !== "pop3" && (virtual || !folder.startsWith("__"));
    const isSavedStale = () => listSettled || S.listSeq.get(k) !== seq || (account(accountId)?.receiveEpoch ?? 1) !== epoch;
    const applySavedSnapshot = (saved) => {
      if (isSavedStale()) return;
      if (saved) {
        for (const part of saved.sourcePages) invalidateInboxGeneration(accountId, part.items, part.folder, k, savedSourceValidity(part));
      }
      if (saved && (saved.items.length || saved.sourcePages.some(p => p.items.length))) {
        S.lists.set(k, mergeListRows(S.lists.get(k) || [], saved.updates));
        S.localSnapshots.set(k, saved);
        S.exhausted.delete(k);
        S.listCompleteMeta.delete(k);
        if (fromBoot) scheduleRender();
        else render();
      }
    };
    if (shouldPrefetchSaved) {
      if (fromBoot) {
        // Warm boot: list_messages resolves locally in milliseconds; defer
        // list_saved_messages so we avoid redundant IPC + double-render unless
        // list_messages actually blocks on network IMAP.
        if (typeof setTimeout === "function") {
          bootSavedTimer = setTimeout(() => {
            bootSavedTimer = null;
            if (isSavedStale()) return;
            loadSavedPage(accountId, folder, false, isSavedStale).then(applySavedSnapshot).catch(() => {});
          }, BOOT_SAVED_FALLBACK_MS);
          bootSavedTimer?.unref?.();
        }
      } else {
        const saved = await loadSavedPage(accountId, folder, false, isSavedStale).catch(() => null);
        applySavedSnapshot(saved);
        if (S.listSeq.get(k) !== seq || (account(accountId)?.receiveEpoch ?? 1) !== epoch) return;
      }
    }
    let response, sourcePages;
    if (virtual) {
      // 聚合视图：读取该账号对应的真实文件夹后合并，邮件仍带各自的真实文件夹
      if (more) return;
      const folders = S.folders[accountId] || (await loadFolders(accountId));
      // 读不到文件夹列表时不能当成「没有邮件」缓存下来；列表读到后会自动重新加载
      if (!folders && window.MailBeaconViews.needsFolders(folder)) return;
      const sources = window.MailBeaconViews.sources(folder, folders || []);
      const parts = await Promise.all(sources.map((src) => invoke("list_messages", {
        accountId, folder: src.folder, before: null, flaggedOnly: !!src.flaggedOnly, unreadOnly: !!src.unreadOnly, ...refresh,
      })));
      const pages = parts.map(listedPage);
      sourcePages = pages.map((part, index) => ({ ...part, folder: sources[index].folder }));
      response = { items: pages.flatMap(part => part.items || []), complete: pages.every(part => part.complete), more: pages.some(part => part.more) };
    } else {
      response = await invoke("list_messages", { accountId, folder, before, flaggedOnly: false, unreadOnly: false, ...refresh });
      sourcePages = [{ ...listedPage(response), folder }];
    }
    listSettled = true;
    if (bootSavedTimer != null) { clearTimeout(bootSavedTimer); bootSavedTimer = null; }
    if (S.listSeq.get(k) !== seq || (account(accountId)?.receiveEpoch ?? 1) !== epoch) return;
    // 这次请求已通过代次检查，是移动完成后重新读取的服务器结果。
    // 若 UID 被服务器重新使用，以服务器为准，不永久隐藏它。
    const page = listedPage(response);
    if (!page.items) return;
    const got = virtual
      ? sourcePages.flatMap(part => (part.items || []).map(m => internMessage(m, part.flagsRevision)))
      : page.items.map(m => internMessage(m, page.flagsRevision));
    for (const source of sourcePages) invalidateInboxGeneration(accountId, source.items, source.folder, k, source.uidValidity);
    const byFolder = new Map();
    for (const m of got) {
      let arr = byFolder.get(m.folder);
      if (!arr) { arr = []; byFolder.set(m.folder, arr); }
      arr.push(m);
    }
    for (const [real, msgs] of byFolder) invalidateInboxGeneration(accountId, msgs, real, k);
    for (const m of got) S.removed.delete(messageKey(m));
    if (page.complete) {
      const arrived = (S.lists.get(k) || []).filter(m => (S.listArrivals.get(MS().key(m))?.version || 0) > arrivalSeq);
      S.lists.set(k, mergeListRows(got, arrived));
      S.localSnapshots.delete(k);
    } else {
      // The live first page only describes its own rows. Local history may have
      // been paged further while this request was waiting for the server.
      S.lists.set(k, mergeListRows(S.lists.get(k) || [], got));
      const saved = S.localSnapshots.get(k);
      if (saved && forceRefresh) saved.headersComplete = false;
    }
    touchFolderLru(k);
    evictInactiveFoldersLru(k);
    pruneSettledListArrivals(accountId, folder, virtual, sourcePages, arrivalSeq);
    const local = S.localSnapshots.get(k);
    if (page.complete || (page.more === false && !local)) {
      // 整个文件夹都在本地了，或者服务器说没有更早的了
      S.exhausted.add(k);
      S.morePages.delete(k);
      if (!virtual && page.complete) {
        const uv = page.uidValidity ?? sourcePages[0]?.uidValidity ?? got.find((m) => m.uidValidity)?.uidValidity ?? S.mailboxGenerations.get(k) ?? null;
        const rev = Number.isSafeInteger(page.flagsRevision) ? page.flagsRevision : null;
        S.listCompleteMeta.set(k, { uidValidity: uv, flagsRevision: rev, count: (S.lists.get(k) || []).length });
      } else {
        S.listCompleteMeta.delete(k);
      }
    } else if (page.more === true || local) {
      S.exhausted.delete(k);
      S.listCompleteMeta.delete(k);
      S.morePages.set(k, true);
    } else if (!more) {
      // 旧后端/测试里的数组：沿用原来的「加载满 100 封才显示加载更早」
      S.exhausted.delete(k);
      S.listCompleteMeta.delete(k);
      S.morePages.delete(k);
    }
    for (const [real, msgs] of byFolder) {
      if ((S.acct === "all" || S.acct === accountId) && (S.folder === folder || isFolderVisibleInView(accountId, real))) {
        loadPreviews(accountId, real, msgs);
      }
    }
  } catch (e) {
    if (S.listSeq.get(k) !== seq || (account(accountId)?.receiveEpoch ?? 1) !== epoch) return;
    S.listErrors.set(k, String(e));
    if (!(S.lists.get(k)?.length || S.localSnapshots.has(k))) fail(e);
  } finally {
    listSettled = true;
    if (bootSavedTimer != null) { clearTimeout(bootSavedTimer); bootSavedTimer = null; }
    if (S.listSeq.get(k) === seq) S.loading.delete(k);
    scheduleSidebarCounts();
    if (fromBoot) scheduleRender();
    else render();
  }
}

let searchTimer = null;
let searchRefreshTimer = null;

/**
 * 后台索引刚建完（或失败）时，本地库里才有最终结果，需要再查一次。
 * 多个账号的完成事件合并成一次请求；用户改了关键词或重新搜索时取消。
 */
function scheduleSearchRefresh() {
  const query = S.query.trim();
  if (!searchActive()) return;
  const seq = S.searchSeq;
  clearTimeout(searchRefreshTimer);
  searchRefreshTimer = null;
  if (isWindowSuspended()) {
    suspendDirty.search = true;
    return;
  }
  searchRefreshTimer = setTimeout(() => {
    searchRefreshTimer = null;
    if (isWindowSuspended()) {
      suspendDirty.search = true;
      return;
    }
    // 这次事件已经过期（用户又输入/发起了新搜索）就不要打扰列表
    if (seq !== S.searchSeq || query !== S.query.trim()) return;
    requestServerSearch();
  }, 150);
}

function requestServerSearch({ more = false } = {}) {
  const selected = S.acct === "all" ? S.accounts : [account(S.acct)].filter(Boolean);
  if (!S.activeSavedView && selected.length === 1 && selected[0].receiveProtocol === "pop3" && S.searchScope === "folder") {
    S.results.delete("__search");
    S.searchPage = null;
    return requestLegacySearch();
  }
  const current = S.results.get("__search");
  // A click queued on the old "more" button must not cancel the new query.
  if (more && (!current?.nextCursor || current.pending)) return;
  clearTimeout(searchTimer);
  const query = S.query.trim();
  const seq = ++S.searchSeq;
  S.searchErrors = [];
  if (!searchActive()) { S.results.clear(); S.searchPage = null; S.indexing.clear(); return; }
  const epochs = accountSetKeyCompat(S.accounts, false);
  const cursor = more ? current.nextCursor : null;
  const input = S.activeSavedView ? {id:null,spec:window.MailBeaconSearch.editSpec(S.savedSearchSpec,S),cursor} : window.MailBeaconSearch.request(S, cursor);
  // Only a keyword edit may carry visible rows across requests. A refresh of
  // the same query keeps the entire committed page, including its coverage.
  const scopeKey = JSON.stringify([epochs, S.activeSavedView, { ...(input.spec || input), query: null, cursor: null }]);
  const sameScope = current?.scopeKey === scopeKey;
  if (!more && (!sameScope || current.query !== query || !S.searchPage)) {
    if (!sameScope) S.searchPage = null;
    S.results.set("__search", { query, scopeKey, pending: true, items: sameScope ? current.items : [] });
  }
  searchTimer = setTimeout(async () => {
    try {
      const page = await invoke(S.activeSavedView ? "search_saved_view" : "search_mail", S.activeSavedView ? input : { input });
      if (seq !== S.searchSeq || query !== S.query.trim() || epochs !== accountSetKeyCompat(S.accounts, false)) return;
      if (!page || !Array.isArray(page.items)) throw new Error("搜索结果格式无效，请重试");
      const revByFolder = new Map((page.coverage || [])
        .filter(c => Number.isSafeInteger(c.flagsRevision))
        .map(c => [`${c.accountId}|${c.receiveEpoch ?? 1}|${c.folder}`, c.flagsRevision]));
      const interned = page.items.map(m => internMessage(
        m,
        revByFolder.get(`${m.accountId}|${m.receiveEpoch ?? 1}|${m.folder}`)
          ?? (Number.isSafeInteger(page.flagsRevision) ? page.flagsRevision : undefined),
      ));
      const previous = more ? S.results.get("__search")?.items || [] : [];
      S.results.set("__search", { ...page, query, scopeKey, items: previous.concat(interned) });
      S.searchPage = page;
    } catch (error) {
      if (seq !== S.searchSeq) return;
      if (S.results.get("__search")?.pending) {
        S.results.set("__search", { query, scopeKey, items: [] });
        S.searchPage = null;
      }
      S.searchErrors = [{ query, email: "搜索", message: String(error) }];
    }
    renderList();
  }, 180);
}

function extractSearchSyntaxCompat(rawQuery, currentFilters = {}) {
  if (window.MailBeaconSearch?.extractSearchSyntax) {
    const res = window.MailBeaconSearch.extractSearchSyntax(rawQuery, currentFilters);
    if (res && res.filters) {
      const f = { ...(currentFilters || {}), ...res.filters };
      if (res.filters.starredOnly !== undefined && res.filters.flaggedOnly === undefined) f.flaggedOnly = !!res.filters.starredOnly;
      if (res.filters.hasAttachment !== undefined && res.filters.attachmentOnly === undefined) f.attachmentOnly = !!res.filters.hasAttachment;
      if (res.filters.days !== undefined && res.filters.relativeDays === undefined) f.relativeDays = res.filters.days;
      return { ...res, filters: f };
    }
    return res;
  }
  const filters = { ...(currentFilters || {}) };
  let extracted = false;
  const kept = [];
  const tokens = String(rawQuery || "").match(/(?:[^\s"]+|"[^"]*")+/g) || [];
  for (const token of tokens) {
    const fromMatch = /^(?:from|发件人):(.+)$/i.exec(token);
    if (fromMatch) {
      const sender = fromMatch[1].replace(/^"|"$/g, "").trim();
      if (sender) { filters.sender = sender; extracted = true; continue; }
    }
    if (/^is:unread$/i.test(token)) { filters.unreadOnly = true; extracted = true; continue; }
    if (/^is:(?:starred|flagged)$/i.test(token)) { filters.flaggedOnly = true; extracted = true; continue; }
    if (/^has:attachment$/i.test(token)) { filters.attachmentOnly = true; extracted = true; continue; }
    const daysMatch = /^days:(\d+)$/i.exec(token);
    if (daysMatch) {
      const days = Number(daysMatch[1]);
      if (days > 0 && days <= 3650) {
        const d = new Date(Date.now() - (days - 1) * 86400000);
        const pad = (n) => String(n).padStart(2, "0");
        filters.after = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
        filters.relativeDays = days;
        extracted = true;
        continue;
      }
    }
    kept.push(token);
  }
  return { query: extracted ? kept.join(" ").trim() : String(rawQuery || ""), filters, extracted };
}

function buildActiveFilterChipsCompat(filters = {}, options = {}) {
  if (window.MailBeaconSearch?.buildActiveFilterChips) {
    return window.MailBeaconSearch.buildActiveFilterChips(filters, options);
  }
  const chips = [];
  if (filters.sender) chips.push({ key: "sender", label: `发件人: ${filters.sender}`, clearPatch: { sender: "" } });
  if (filters.unreadOnly) chips.push({ key: "unreadOnly", label: "未读", clearPatch: { unreadOnly: false } });
  if (filters.flaggedOnly) chips.push({ key: "flaggedOnly", label: "星标", clearPatch: { flaggedOnly: false } });
  if (filters.attachmentOnly) chips.push({ key: "attachmentOnly", label: "有附件", clearPatch: { attachmentOnly: false } });
  if (filters.after || filters.before) {
    const label = filters.after && filters.before ? `${filters.after} ~ ${filters.before}` : filters.after ? `${filters.after} 起` : `至 ${filters.before}`;
    chips.push({ key: "dateRange", label: `日期: ${label}`, clearPatch: { after: "", before: "", relativeDays: null } });
  } else if (filters.relativeDays) {
    chips.push({ key: "days", label: `最近 ${filters.relativeDays} 天`, clearPatch: { relativeDays: null, after: "" } });
  }
  if (options.includeExcluded) chips.push({ key: "includeExcluded", label: "含垃圾箱/已删除", clearPatch: { includeExcluded: false } });
  return chips;
}

function defaultSearchScope() {
  return window.MailBeaconSearch?.defaultScope?.(S) ?? "folder";
}

function openMailSearch() {
  setDrawerOpen(false);
  if (!S.searching) {
    const scope = defaultSearchScope();
    if (scope !== "folder" || (S.searchScope === "account" && S.acct === "all")) S.searchScope = scope;
  }
  S.searching = true;
  renderList();
  $("#q")?.focus();
}

function searchChipOptions() {
  return {
    scope: S.searchScope,
    defaultScope: defaultSearchScope(),
    includeExcluded: S.searchIncludeExcluded,
    lockedScope: !!S.activeSavedView,
    accountLabel: S.acct !== "all" ? (accountAlias(account(S.acct)) || account(S.acct)?.email || "") : "",
  };
}

function searchControls() {
  if (!S.searching) return "";
  const f = S.searchFilters;
  const options = searchChipOptions();
  const activeChips = buildActiveFilterChipsCompat(f, options) || [];
  const chipBar = activeChips.length
    ? `<div class="search-chip-bar" role="group" aria-label="已生效筛选条件">${activeChips.map((chip, idx) => `<button class="search-filter-chip" type="button" data-action="clear-search-chip" data-chip-index="${idx}" title="移除条件：${esc(chip.label)}"><span>${esc(chip.label)}</span><span aria-hidden="true">×</span></button>`).join("")}<button class="link" type="button" data-action="clear-search-filters">清空条件</button></div>`
    : !S.query.trim()
      ? `<div class="search-quick-chips" role="group" aria-label="快捷搜索条件"><button class="search-quick-chip" type="button" data-action="quick-search-chip" data-chip="attachment">有附件</button><button class="search-quick-chip" type="button" data-action="quick-search-chip" data-chip="unread">未读</button><button class="search-quick-chip" type="button" data-action="quick-search-chip" data-chip="starred">星标</button><button class="search-quick-chip" type="button" data-action="quick-search-chip" data-chip="days7">最近 7 天</button><button class="search-quick-chip" type="button" data-action="quick-search-chip" data-chip="sender">发件人:</button></div>`
      : "";
  return `<div class="search-controls" role="group" aria-label="搜索范围与条件">
    <select id="search-scope" aria-label="搜索范围" ${S.activeSavedView ? "disabled" : ""}>
      <option value="folder" ${S.searchScope === "folder" ? "selected" : ""} ${options.defaultScope !== "folder" ? "disabled" : ""}>${String(S.folder).startsWith("__") ? "当前聚合视图" : "当前文件夹"}</option>
      <option value="account" ${S.searchScope === "account" ? "selected" : ""} ${S.acct === "all" ? "disabled" : ""}>当前账户</option>
      <option value="all" ${S.searchScope === "all" ? "selected" : ""}>全部账户</option>
    </select>
    ${[["unreadOnly","未读"],["flaggedOnly","星标"],["attachmentOnly","有附件"]].map(([name,label])=>`<label><input type="checkbox" data-search-filter="${name}" ${f[name] ? "checked" : ""}>${label}</label>`).join("")}
    <details><summary>更多条件</summary><div class="search-advanced"><input aria-label="发件人" placeholder="发件人" data-search-filter="sender" value="${esc(f.sender || "")}"><label>从 <input type="date" aria-label="开始日期" data-search-filter="after" value="${esc(f.after || "")}"></label><label>至 <input type="date" aria-label="结束日期" data-search-filter="before" value="${esc(f.before || "")}"></label><label><input id="search-include-excluded" type="checkbox" ${S.searchIncludeExcluded ? "checked" : ""}>跨文件夹时包含垃圾邮件和垃圾篓</label></div></details>
    ${S.activeSavedView ? "" : '<button class="link search-save" data-action="save-search">保存为智能文件夹</button>'}
  </div>${chipBar}${S.activeSavedView ? `<div class="saved-search-name"><strong>${esc(S.savedViews.find(v=>v.id===S.activeSavedView)?.name||'智能文件夹')}</strong><span>临时修改条件不会覆盖保存定义</span><button class="link search-save" data-action="save-search">编辑保存的条件</button></div>` : ""}`;
}

function localReadOnly(m) { return !!m && (!!m.localOnly || (isSel(m) && !!S.msg?.localOnly)); }

function savedSourceValidity(page) {
  return page?.coverage?.find(c => c.folder === page.folder && c.uidValidity)?.uidValidity
    || page?.items?.find(m => m.uidValidity)?.uidValidity || null;
}
function savedSourceRevision(page, folder = page?.folder) {
  if (Number.isSafeInteger(page?.flagsRevision)) return page.flagsRevision;
  const cov = page?.coverage?.find(c => c.folder === folder && Number.isSafeInteger(c.flagsRevision));
  return cov ? cov.flagsRevision : undefined;
}

function savedListSnapshot(sourcePages) {
  const matches = (p, m) => (!p.flaggedOnly || m.flagged) && (!p.unreadOnly || !m.seen);
  return {
    sourcePages,
    items: sourcePages.flatMap(p => p.items.filter(m => matches(p, m))),
    updates: sourcePages.flatMap(p => (p.updates || []).filter(m => matches(p, m))),
    hasMore: sourcePages.some(p => p.hasMore),
    nextCursor: sourcePages.length === 1 ? sourcePages[0].nextCursor : null,
    headersComplete: sourcePages.every(p => p.headersComplete === true),
  };
}

async function loadSavedPage(accountId, folder, more = false, isStale = null) {
  const k = key(accountId, folder), previous = S.localSnapshots.get(k);
  const sources = listSources(accountId, folder).filter(src => !src.folder.startsWith("__"));
  const oldPages = previous?.sourcePages || (previous ? [{ ...previous, folder }] : []);
  const sourcePages = (await Promise.all(sources.map(async src => {
    const old = oldPages.find(p => p.folder === src.folder);
    if (more && !old?.hasMore) return old ? { ...old, updates: [] } : null;
    const page = await invoke("list_saved_messages", { accountId, folder: src.folder, cursor: more ? old?.nextCursor : null });
    if (isStale?.()) return null;
    if (!page || !Array.isArray(page.items)) return null;
    const fresh = { ...page, ...src };
    const sameGeneration = !!savedSourceValidity(old) && savedSourceValidity(old) === savedSourceValidity(fresh);
    const position = !more && sameGeneration && old.hasMore && old.nextCursor
      ? { hasMore: old.hasMore, nextCursor: old.nextCursor } : {};
    const rev = savedSourceRevision(page, src.folder);
    const interned = page.items.map(m => internMessage(m, rev, { fromLocal: true }));
    // Local origin does not make a message permanently offline. openMessage
    // already shows its cached body first and validates the exact source online.
    return { ...fresh, ...position, updates: interned, items: sameGeneration ? mergeListRows(old.items || [], interned) : interned };
  }))).filter(Boolean);
  if (isStale?.() || !sourcePages.length) return null;
  return savedListSnapshot(sourcePages);
}
async function moreSavedMessages(accountId = null, folder = S.folder) {
  if (!accountId) {
    const ids = S.acct === "all" ? S.accounts.map(a => a.id) : [S.acct];
    return Promise.all(ids.map(id => moreSavedMessages(id, folder)));
  }
  const k = key(accountId, folder);
  const epoch = account(accountId)?.receiveEpoch ?? 1, previous = S.localSnapshots.get(k);
  if (!previous?.hasMore || S.localLoading.has(k)) return;
  const seq = (S.localPageSeq.get(k) || 0) + 1, listSeq = S.listSeq.get(k);
  S.localPageSeq.set(k, seq); S.localLoading.add(k);
  const stale = () => (account(accountId)?.receiveEpoch ?? 1) !== epoch || S.localPageSeq.get(k) !== seq || S.listSeq.get(k) !== listSeq || S.localSnapshots.get(k) !== previous;
  renderList();
  try {
    const page = await loadSavedPage(accountId, folder, true, stale);
    if (!page || stale()) return;
    for (const part of page.sourcePages) invalidateInboxGeneration(accountId, part.items, part.folder, k, savedSourceValidity(part));
    S.lists.set(k, mergeListRows(S.lists.get(k) || [], page.updates)); S.localSnapshots.set(k, page);
  } catch (e) { if (!stale()) fail(e); }
  finally { if (S.localPageSeq.get(k) === seq) S.localLoading.delete(k); renderList(); }
}

function requestLegacySearch() {
  clearTimeout(searchTimer);
  const query = S.query.trim();
  const seq = ++S.searchSeq;
  S.searchErrors = [];
  // 进度/失败提示是跟一次搜索走的，关键词清空后不再保留
  if (!query) S.indexing.clear();
  // 聚合视图只在已加载的邮件里本地筛选；退出搜索时重新读取。
  if (window.MailBeaconViews.isVirtual(S.folder)) {
    if (!query) {
      const targets = S.acct === "all" ? S.accounts : [account(S.acct)].filter(Boolean);
      targets.forEach((a) => loadList(a.id, S.folder, { force: true }));
    }
    return;
  }
  if (!query) {
    // 搜索结果单独存放，退出搜索时原列表和已翻页的缓存都还在。
    S.results.clear();
    // POP3 首次搜索可能要读很久，退出搜索时让后台停下，释放邮箱连接。
    S.accounts.forEach((a) => invoke("cancel_search", { accountId: a.id }).catch(() => {}));
    return;
  }
  searchTimer = setTimeout(async () => {
    const accounts = S.acct === "all" ? S.accounts : [account(S.acct)].filter(Boolean);
    // 各账号分别结算：一个账号失败不影响其他账号显示服务器结果
    const settled = await Promise.allSettled(accounts.map((a) => invoke("search_messages", {
      accountId: a.id, folder: S.folder, query,
    })));
    if (seq !== S.searchSeq || query !== S.query.trim()) return;
    const errors = [];
    settled.forEach((r, i) => {
      const a = accounts[i];
      const k = key(a.id, S.folder);
      if (r.status === "fulfilled") {
        // 契约：{ items, indexing }；indexing 为 null（POP3）时就是普通结果。
        // 后端灰度期间还可能返回旧数组，按旧结构兜底。
        const rawItems = Array.isArray(r.value) ? r.value : (r.value?.items ?? []);
        const items = rawItems.map(m => internMessage(m));
        const indexing = Array.isArray(r.value) ? null : (r.value?.indexing ?? null);
        S.results.set(k, { query, items });
        loadPreviews(a.id, S.folder, items);
        if (indexing) S.indexing.set(k, { query, ...indexing });
        else S.indexing.delete(k);
      } else {
        // 失败的账号没有服务器结果，列表里只剩已加载邮件的本地匹配，要留着提示；
        // 之前同一关键词的旧结果也清掉，免得提示和列表对不上
        S.results.delete(k);
        errors.push({ email: a.email, message: String(r.reason?.message ?? r.reason) });
      }
    });
    S.searchErrors = errors.map((e) => ({ ...e, query }));
    renderList();
  }, 180);
}

/**
 * 列表顶部的常驻提示，按重要性拼接：
 * 索引建立失败 → 正在建立索引（进度）→ 服务器搜索失败。
 * 只显示当前视图里、与当前关键词匹配的那次搜索。
 */
function searchNotice() {
  const query = S.query.trim();
  if (!searchActive()) return "";
  if (!S.searchPage && S.results.get("__search")?.pending) return "";
  if (S.searchPage) {
    const page = S.searchPage;
    const times = (page.coverage || []).map(c => c.snapshotAt).filter(Boolean);
    const stamp = times.length ? `最近同步 ${fmtDate(Math.min(...times), true)}` : "尚无同步记录";
    const hasCoverageErr = (page.coverage || []).some(c => c.error) || (page.catalogIncomplete || []).length > 0;
    return `<div class="list-note search-coverage${hasCoverageErr ? " err" : ""}" role="status">${esc(window.MailBeaconSearch.coverageText(page.coverage, page.catalogIncomplete))} · ${esc(stamp)}</div>` + (S.searchErrors || []).map(e => `<div class="list-note err">${esc(e.message)} <button class="link" data-action="search-refresh">刷新搜索</button></div>`).join("");
  }
  const ids = S.acct === "all" ? S.accounts.map((a) => a.id) : [S.acct];
  const failed = [];
  const running = [];
  for (const id of ids) {
    const state = S.indexing.get(key(id, S.folder));
    if (!state || state.query !== query) continue;
    const email = account(id)?.email || id;
    if (state.error) failed.push({ email, error: String(state.error) });
    else if (state.running && !state.complete) running.push({ email, state });
  }
  const notes = [];
  if (failed.length) {
    const detail = failed.map((e) => `${esc(e.email)}：${esc(e.error)}`).join("；");
    notes.push(`<div class="list-note err">本地索引建立失败（${detail}），下面只列出已索引邮件中的匹配。</div>`);
  }
  if (running.length) {
    const detail = running.map(({ email, state }) => {
      const total = Number(state.total) || 0;
      const indexed = Math.max(0, Number(state.indexed) || 0);
      const bodyTotal = Number(state.bodyTotal) || 0;
      const bodyIndexed = Math.max(0, Number(state.bodyIndexed) || 0);
      let counts;
      // 还不知道总数时只是在检查有没有新邮件，不要显示 0/0 封
      if (total === 0) counts = "正在检查新邮件…";
      else if (bodyTotal > 0 && bodyIndexed < bodyTotal) counts = `摘要 ${indexed}/${total} 封，正文 ${bodyIndexed}/${bodyTotal} 封`;
      else counts = `${indexed}/${total} 封`;
      return `${esc(email)}：${counts}`;
    }).join("；");
    notes.push(`<div class="list-note">正在建立本地搜索索引（${detail}），完成后会显示全部匹配；首次需要把历史邮件的摘要和正文开头下载一遍（耗时取决于邮箱大小和服务器速度），之后只做增量更新。</div>`);
  }
  // 服务器搜索失败的提示：这时列表里只是已加载邮件中的匹配，更早的邮件可能没搜到
  const errors = (S.searchErrors || []).filter((e) => e.query === query);
  if (errors.length) {
    const detail = errors.map((e) => `${e.email}：${e.message}`).join("；");
    notes.push(`<div class="list-note err">搜索暂不可用（${esc(detail)}），无法确认完整结果。请重试或检查账户连接。</div>`);
  }
  return notes.join("");
}

/** 「收取」：让账号（「全部账号」时是每个账号）的收信连接立刻检查新邮件，结果用提示告诉用户。
 * 收件箱的新邮件照常由推送事件加进列表；看着别的文件夹或聚合视图时重新读一遍。 */
async function checkMail() {
  const targets = S.acct === "all" ? S.accounts : [account(S.acct)].filter(Boolean);
  if (S.checking || !targets.length) return;
  // 收取期间可能切换了文件夹：重新读的是开始时那个文件夹
  const folder = S.folder;
  S.checking = true;
  renderList();
  const settled = await Promise.allSettled(targets.map((a) => invoke("check_mail", { accountId: a.id })));
  S.checking = false;
  for (const a of targets) scheduleSidebarCounts({ accountId: a.id, remote: true, force: true });
  const received = settled.reduce((n, r) => n + (r.status === "fulfilled" ? r.value : 0), 0);
  const failed = settled.flatMap((r, i) => (r.status === "rejected" ? [`${targets[i].email}：${String(r.reason?.message ?? r.reason)}`] : []));
  if (folder !== "INBOX") for (const a of targets) loadList(a.id, folder, { force: true, forceRefresh: true });
  renderList();
  const news = received ? `收到 ${received} 封新邮件` : "没有新邮件";
  if (!failed.length) return toast(news);
  toast(`${failed.length < targets.length ? `${news}；` : ""}收取失败：${failed.join("；")}`, true);
}

const previewQueue = new Set();
const PREVIEW_BATCH = 20;
// 一次最多给这么多封补正文摘要：长列表只渲染可见窗口，滚动时按窗口分批
// 下载（见 loadWindowPreviews），不会一次为几千封各下载 16KB
const PREVIEW_EAGER = 120;
// 正在下载的邮件正文 { accountId, done }：同一账号的摘要批次先等它（最多几秒），不和读信抢带宽
let opening = null;
let prefetchViewTimer = null;
const PREVIEW_YIELD_MS = 5000;
const MAX_PREVIEW_CACHE_ENTRIES = 2000;

function createFallbackViewCache() {
  const entries = new Map();
  let totalBytes = 0;
  const maxEntries = 24, maxBytes = 32 * 1024 * 1024, maxSingleBytes = 8 * 1024 * 1024;
  const keyOf = (s) => s?.accountId && s?.folder && s?.uid != null
    ? `${s.accountId}|${Number.isSafeInteger(s.receiveEpoch) && s.receiveEpoch > 0 ? s.receiveEpoch : 1}|${s.folder}|${Number.isSafeInteger(s.uidValidity) && s.uidValidity > 0 ? s.uidValidity : 0}|${s.uid}`
    : null;
  const removeKey = (k) => { const e = entries.get(k); if (!e) return false; entries.delete(k); totalBytes = Math.max(0, totalBytes - e.bytes); return true; };
  return {
    get(s) { const k = keyOf(s), hit = k && entries.get(k); if (!hit) return null; entries.delete(k); entries.set(k, hit); return { ...hit.view, source: { ...hit.source } }; },
    has(s) { const k = keyOf(s); return !!k && entries.has(k); },
    put(s, v) {
      const k = keyOf(s);
      if (!k || !v || v.partial || v.downloadDeferred || v.localOnly || v.syncError || v.downloadError) return false;
      const bytes = ((v.html?.length || 0) + (v.text?.length || 0) + (v.replyHtml?.length || 0) + (v.subject?.length || 0)) * 2 + 1024;
      if (bytes > maxSingleBytes || bytes > maxBytes) { removeKey(k); return false; }
      removeKey(k);
      const src = { accountId: s.accountId, receiveEpoch: s.receiveEpoch || 1, folder: s.folder, uidValidity: s.uidValidity || 0, uid: s.uid };
      entries.set(k, { source: src, view: { ...v, source: src }, bytes });
      totalBytes += bytes;
      for (const oldKey of entries.keys()) { if (entries.size <= maxEntries && totalBytes <= maxBytes) break; removeKey(oldKey); }
      return true;
    },
    deleteMessage(accountId, folder, uid) { for (const [k, e] of [...entries]) if (e.source.accountId === accountId && e.source.folder === folder && e.source.uid === uid) removeKey(k); },
    invalidateFolderGeneration(accountId, folder, keepUidValidity = null) { for (const [k, e] of [...entries]) if (e.source.accountId === accountId && e.source.folder === folder && (keepUidValidity == null || e.source.uidValidity !== keepUidValidity)) removeKey(k); },
    invalidateAccount(accountId, keepEpoch = null) { for (const [k, e] of [...entries]) if (e.source.accountId === accountId && (keepEpoch == null || e.source.receiveEpoch !== keepEpoch)) removeKey(k); },
    clear() { entries.clear(); totalBytes = 0; },
    stats() { return { size: entries.size, totalBytes, maxEntries, maxBytes, maxSingleBytes }; },
  };
}
const viewCache = window.MailBeaconBodyCache?.createViewCache?.() || createFallbackViewCache();
S.viewCache = viewCache;

function setPreviewCached(k, text) {
  if (S.previews.has(k)) S.previews.delete(k);
  S.previews.set(k, text);
  if (S.previews.size > MAX_PREVIEW_CACHE_ENTRIES) {
    for (const oldest of S.previews.keys()) {
      S.previews.delete(oldest);
      if (S.previews.size <= MAX_PREVIEW_CACHE_ENTRIES) break;
    }
  }
}

const previewKey = (accountId, folder, uid, epoch = 1, validity = 0) => `${key(key(accountId, folder), uid)}${validity ? `|${epoch}|${validity}` : ''}`;
const messagePreviewKey = m => previewKey(m.accountId, m.folder, m.uid, m.receiveEpoch ?? 1, m.uidValidity || 0);

async function loadPreviews(accountId, folder, msgs) {
  if (isWindowSuspended()) {
    suspendDirty.previews = true;
    return;
  }
  const epoch = account(accountId)?.receiveEpoch ?? 1;
  const folderKey = key(accountId, folder), generation = S.listSeq.get(folderKey) || 0;
  const validity = S.mailboxGenerations.get(folderKey) || msgs.find(m => m.uidValidity)?.uidValidity || 0;
  if (validity && !S.mailboxGenerations.has(folderKey)) S.mailboxGenerations.set(folderKey, validity);
  const wasVisibleAtStart = isFolderVisibleInView(accountId, folder);
  const stale = () => (account(accountId)?.receiveEpoch ?? 1) !== epoch || (S.listSeq.get(folderKey) || 0) !== generation
    || (validity && S.mailboxGenerations.get(folderKey) !== validity)
    || (wasVisibleAtStart && !isFolderVisibleInView(accountId, folder));
  const cacheKey = uid => previewKey(accountId, folder, uid, epoch, validity);
  const queuedKey = uid => `${epoch}|${generation}|${cacheKey(uid)}`;
  const need = msgs
    .filter(m => (m.receiveEpoch ?? epoch) === epoch && (!validity || m.uidValidity === validity))
    .filter((m) => !S.previews.has(cacheKey(m.uid)) && !previewQueue.has(queuedKey(m.uid)))
    .map((m) => m.uid)
    .slice(0, PREVIEW_EAGER);
  need.forEach((u) => previewQueue.add(queuedKey(u)));
  try {
    for (let i = 0; i < need.length; i += PREVIEW_BATCH) {
      if (isWindowSuspended()) {
        suspendDirty.previews = true;
        return;
      }
      if (opening?.accountId === accountId) {
        let timer;
        await Promise.race([opening.done, new Promise((r) => { timer = setTimeout(r, PREVIEW_YIELD_MS); })]);
        clearTimeout(timer);
      }
      if (stale()) return;
      if (isWindowSuspended()) {
        suspendDirty.previews = true;
        return;
      }
      const chunk = need.slice(i, i + PREVIEW_BATCH);
      if (!chunk.length) continue;
      try {
        const got = await invoke("get_previews", { accountId, folder, uids: chunk, ...(validity ? { receiveEpoch: epoch, uidValidity: validity } : {}) });
        if (stale()) return;
        const texts = new Map(got.map((p) => [p.uid, p.text]));
        // 服务器没给摘要的（有的服务器不支持这段部分 FETCH）记成空串，
        // 免得每次重画列表都再请求一遍
        for (const uid of chunk) setPreviewCached(cacheKey(uid), texts.get(uid) || "");
        paintPreviews();
      } catch (e) {
        console.warn("摘要加载失败", e);
      }
    }
  } finally {
    need.forEach((u) => previewQueue.delete(queuedKey(u)));
  }
}

/** 把已经拿到的摘要直接填进列表行，不重画整个列表（几千行时重画很贵）。 */
function paintPreviews() {
  if (typeof document.querySelectorAll !== "function") return;
  let painted = false;
  for (const row of document.querySelectorAll("#list .rows .row[data-open]")) {
    const prev = row.querySelector(".prev");
    if (!prev || prev.textContent) continue;
    const { accountId, folder, uid } = rowSelection(row);
    const source = findMsg({ accountId, folder, uid });
    const text = source && S.previews.get(messagePreviewKey(source));
    if (text) {
      prev.innerHTML = searchText(text);
      const mailRow = row.closest?.(".mail-row");
      if (mailRow) mailRow._rowSig = "";
      painted = true;
    }
  }
  if (painted) {
    const list = $("#list");
    if (list) {
      if (list._renderVirtual && list._renderHeadSig && listWindow) {
        list._renderSig = `${list._renderHeadSig}\0${computeListWindowSig(listWindow.units, listWindow.start, listWindow.end, listWindow.grouped, listWindow.multi)}`;
      } else {
        list._renderSig = "";
      }
    }
  }
}

// 行高固定（与 style.css 的 .row 高度一致）：几千封的长列表只渲染可见的
// 一小段，上下用空白占位撑出滚动条，滚动时平移到下一段。
const ROW_H = 66;
const OVERSCAN = 6;
/** 超过这么多行就不再整表渲染（一次性建几千个节点会卡住滚动，界面发白） */
const VIRTUAL_MIN = 120;

let listWindow = null;
let listScrollRaf = 0;

/** 长列表当前该渲染哪一段 [start, end)：由滚动位置和可视高度决定。 */
function listWindowRange(total, scrollTop, height) {
  const count = Math.min(total, Math.ceil((height || 600) / ROW_H) + OVERSCAN * 2);
  const start = Math.max(0, Math.min(Math.floor((scrollTop || 0) / ROW_H) - OVERSCAN, total - count));
  return { start, end: start + count };
}

/** 给窗口里的行按文件夹分批取正文摘要。 */
function loadWindowPreviews(w) {
  if (isWindowSuspended()) {
    suspendDirty.previews = true;
    return;
  }
  const byFolder = new Map();
  for (const g of w.units.slice(w.start, w.end)) {
    const m = g.latest;
    const k = key(m.accountId, m.folder);
    if (!byFolder.has(k)) byFolder.set(k, []);
    byFolder.get(k).push(m);
  }
  for (const [k, msgs] of byFolder) {
    const i = k.indexOf("|");
    loadPreviews(k.slice(0, i), k.slice(i + 1), msgs);
  }
}

/** 只重画可见窗口里的行：DOM 里始终只有几十行。 */
function updateListWindow() {
  if (isWindowSuspended()) return;
  const w = listWindow;
  if (!w || !w.rowsEl?.isConnected) return;
  const total = w.units.length;
  const { start, end } = listWindowRange(total, w.rowsEl.scrollTop, w.rowsEl.clientHeight || 600);
  if (start === w.start && end === w.end) return;
  w.start = start;
  w.end = end;
  const win = w.rowsEl.querySelector(".rows-window");
  if (!win) return;
  const active = document.activeElement;
  const hadWinFocus = !!(active && typeof win.contains === "function" && win.contains(active));
  let focusMatch = null;
  if (hadWinFocus) {
    const selMail = active.closest?.("[data-select-mail]")?.dataset?.selectMail;
    const rowAct = active.closest?.("[data-row-action]")?.dataset?.rowAction;
    const openVal = active.closest?.("[data-open]")?.dataset?.open;
    if (selMail) focusMatch = { selector: "[data-select-mail]", key: "selectMail", val: selMail };
    else if (rowAct && openVal) focusMatch = { openVal, rowAct };
    else if (openVal) focusMatch = { selector: "[data-open]", key: "open", val: openVal };
  }
  win.innerHTML = w.units.slice(start, end).map((g) => rowHtml(g, w.grouped, w.multi)).join("");
  if (hadWinFocus) {
    let restored = null;
    if (focusMatch?.rowAct) {
      const r = [...win.querySelectorAll("[data-open]")].find((n) => n.dataset.open === focusMatch.openVal);
      restored = r && [...r.querySelectorAll("[data-row-action]")].find((n) => n.dataset.rowAction === focusMatch.rowAct);
    } else if (focusMatch?.selector) {
      restored = [...win.querySelectorAll(focusMatch.selector)].find((n) => n.dataset[focusMatch.key] === focusMatch.val && !n.disabled);
    }
    (restored || w.rowsEl)?.focus?.({ preventScroll: true });
  }
  const top = w.rowsEl.querySelector(".rows-top");
  const bottom = w.rowsEl.querySelector(".rows-bottom");
  if (top) top.style.height = `${start * ROW_H}px`;
  if (bottom) bottom.style.height = `${Math.max(0, total - end) * ROW_H}px`;
  const rowMeta = computeListRowMeta(w.units, start, end, w.grouped, w.multi);
  stampListRowSigs(win, rowMeta.rowSigs, rowMeta.dateSigs);
  const list = $("#list");
  if (list && list._renderHeadSig && list._renderVirtual) {
    list._renderSig = `${list._renderHeadSig}\0${computeListWindowSig(w.units, start, end, w.grouped, w.multi, rowMeta.rowSigs)}`;
  }
  loadWindowPreviews(w);
}

function onListScroll() {
  if (listScrollRaf) return;
  const run = () => { listScrollRaf = 0; updateListWindow(); };
  listScrollRaf = typeof requestAnimationFrame === "function" ? requestAnimationFrame(run) : setTimeout(run, 16);
}

/** 选中的邮件不在窗口里时（键盘上下、跳转），先把它滚进可见范围。 */
function revealSelectedRow({ align = "nearest" } = {}) {
  if (align === "start" && S.sel) {
    const rows = $("#list .rows");
    const groups = listWindow?.units || listGroups();
    const idx = groups ? groups.findIndex(g => g.items.some(isSel)) : currentList().findIndex(isSel);
    if (rows && idx >= 0) {
      rows.scrollTop = idx * ROW_H;
      updateListWindow();
      return;
    }
  }
  const row = $(".row.sel");
  if (row) { row.scrollIntoView({ block: "nearest" }); return; }
  const w = listWindow;
  if (!w || !S.sel) return;
  const idx = w.units.findIndex((g) => (w.grouped ? groupSelected(g) : isSel(g.latest)));
  if (idx < 0) return;
  const height = w.rowsEl.clientHeight || 600;
  w.rowsEl.scrollTop = Math.max(0, idx * ROW_H - height / 2);
  updateListWindow();
  $(".row.sel")?.scrollIntoView({ block: "nearest" });
}

let lastBadgeCount = null;
function updateBadge() {
  const total = S.accounts.reduce((n, a) => n + (S.live[a.id]?.unread || 0), 0);
  if (total === lastBadgeCount) return;
  lastBadgeCount = total;
  invoke("set_badge", { count: total }).catch(() => {
    if (lastBadgeCount === total) lastBadgeCount = null;
  });
}

/** UID 可在文件夹重建后复用；新一代首屏不能接上旧分页和摘要。 */
function invalidateInboxGeneration(accountId, messages, folder = 'INBOX', requestKey = null, knownValidity = null) {
  const validity = knownValidity || messages?.find(m => m.uidValidity)?.uidValidity;
  if (!validity) return;
  const generationKey = key(accountId, folder), previousValidity = S.mailboxGenerations.get(generationKey);
  S.mailboxGenerations.set(generationKey, validity);
  const obsolete = m => m?.accountId === accountId && m.folder === folder && m.uidValidity !== validity;
  const changed = m => !!m?.uidValidity && obsolete(m);
  const cached = [...allLists(), ...[...S.localSnapshots.values()].map(page => page.items || [])];
  const obsoleteSnapshots = [...S.localSnapshots].filter(([k, page]) => k.startsWith(accountId + '|')
    && (page.sourcePages || [{ ...page, folder: k.slice(accountId.length + 1) }]).some(p => p.folder === folder && savedSourceValidity(p) && savedSourceValidity(p) !== validity)).map(([k]) => k);
  if (previousValidity === validity && !changed(S.sel) && !cached.some(list => list.some(changed)) && !obsoleteSnapshots.length) return;
  if (!previousValidity && !changed(S.sel) && !cached.some(list => list.some(changed)) && !obsoleteSnapshots.length) return;
  const affected = new Set([key(accountId, folder)]);
  for (const k of obsoleteSnapshots) affected.add(k);
  for (const [k, list] of S.lists) {
    if (list.some(obsolete)) { S.lists.set(k, list.filter(m => !obsolete(m))); affected.add(k); }
  }
  for (const [k, result] of S.results) if (result.items.some(obsolete)) S.results.delete(k);
  for (const k of affected) {
    if (k !== requestKey) { S.listSeq.set(k, (S.listSeq.get(k) || 0) + 1); S.loading.delete(k); }
    S.localPageSeq.set(k, (S.localPageSeq.get(k) || 0) + 1);
    const retained = S.localSnapshots.get(k)?.sourcePages?.filter(p => p.folder !== folder) || [];
    if (retained.length) S.localSnapshots.set(k, savedListSnapshot(retained));
    else S.localSnapshots.delete(k);
    S.localLoading.delete(k); S.morePages.delete(k); S.exhausted.delete(k); S.listCompleteMeta.delete(k); S.indexing.delete(k); S.listErrors.delete(k);
  }
  const prefix = key(accountId, folder) + '|';
  purgeAccountEntities(accountId, obsolete);
  viewCache.invalidateFolderGeneration(accountId, folder, validity);
  for (const k of [...S.previews.keys()]) if (k.startsWith(prefix)) S.previews.delete(k);
  for (const k of [...S.remoteImageStates.keys()]) if (k.startsWith(prefix)) S.remoteImageStates.delete(k);
  for (const [id, arrived] of S.listArrivals) if (arrived.accountId === accountId && arrived.folder === folder && arrived.uidValidity !== validity) S.listArrivals.delete(id);
  for (const set of [S.removed, S.showImages]) for (const k of [...set]) if (k.startsWith(prefix)) set.delete(k);
  clearTimeout(searchTimer); searchTimer = null;
  clearTimeout(searchRefreshTimer); searchRefreshTimer = null;
  ++S.searchSeq;
  S.results.delete('__search'); S.searchPage = null; S.searchErrors = [];
  clearBatch();
  if (obsolete(S.sel)) {
    ++openSeq; ++S.threadSeq;
    S.sel = null; S.msg = null; S.thread = null;
    S.msgLoading = false; S.msgError = ''; S.msgProgress = 0; S.msgTotal = null;
    hideReaderHint({ immediate: true }); cancelReaderScroll();
  } else if (S.thread) S.thread.items = S.thread.items.filter(m => !obsolete(m));
}

// Incoming snapshots carry the revision captured before their server read.
// Preserve only confirmed fields on the exact source; unrelated/new mail still arrives.
function mergeConfirmedFlags(source, incoming, revision, acknowledgement = false, { serverPush = false, interning = false } = {}) {
  const id = entitySourceKey(source);
  const existingSaved = id ? S.confirmedFlags.get(id) : null;
  const saved = existingSaved || {};
  const canonical = id ? S.messages.get(id) : null;
  const fallbackRev = Number.isSafeInteger(canonical?._observedRev)
    ? canonical._observedRev
    : (Number.isSafeInteger(source?._observedRev) ? source._observedRev : null);
  const canSkipObservedWrite = !!id
    && !acknowledgement
    && (!!canonical || interning)
    && !existingSaved
    && !S.flagOperations.has(id)
    && !S.seenIntents.has(id);
  const next = { ...incoming };
  let acceptedObservedIntRev = false;
  let wroteSaved = false;
  for (const flag of ["seen", "flagged"]) {
    if (typeof incoming[flag] !== "boolean") continue;
    const confirmed = saved[flag];
    const fallbackVal = !confirmed && fallbackRev !== null
      ? (canonical && typeof canonical[flag] === "boolean"
        ? canonical[flag]
        : (typeof source?.[flag] === "boolean" ? source[flag] : undefined))
      : undefined;
    const effectiveConfirmed = confirmed || (typeof fallbackVal === "boolean"
      ? { revision: fallbackRev, value: fallbackVal, origin: "observed" }
      : null);
    if (Number.isSafeInteger(revision)) {
      // A server snapshot captured at this mutation's revision was read after
      // its STORE; a delayed acknowledgement must not overwrite that observation.
      if (effectiveConfirmed && Number.isSafeInteger(effectiveConfirmed.revision)
          && (revision < effectiveConfirmed.revision || (acknowledgement && revision === effectiveConfirmed.revision))) {
        next[flag] = effectiveConfirmed.value;
      } else if (canSkipObservedWrite) {
        acceptedObservedIntRev = true;
      } else {
        saved[flag] = { revision, value: incoming[flag], origin: acknowledgement ? "mutation" : "observed" };
        wroteSaved = true;
        if (!acknowledgement) acceptedObservedIntRev = true;
      }
    } else if (acknowledgement) {
      const baseRev = Number.isSafeInteger(confirmed?.revision)
        ? confirmed.revision
        : (typeof fallbackVal === "boolean" ? fallbackRev : null);
      saved[flag] = {
        revision: Number.isSafeInteger(baseRev) ? baseRev + 1 : null,
        value: incoming[flag],
        origin: "mutation",
      };
      wroteSaved = true;
    } else if (confirmed && confirmed.origin === "mutation") {
      if (serverPush && !Number.isSafeInteger(confirmed.revision)) {
        saved[flag] = { revision: null, value: incoming[flag], origin: "observed" };
        wroteSaved = true;
      } else {
        next[flag] = confirmed.value;
      }
    }
  }
  if (acceptedObservedIntRev && Number.isSafeInteger(revision)) {
    const nextRev = Math.max(Number.isSafeInteger(fallbackRev) ? fallbackRev : -1, revision);
    if (canonical) canonical._observedRev = nextRev;
    if (interning) next._observedRev = nextRev;
  }
  if (id && (wroteSaved || (existingSaved && Object.keys(saved).length))) {
    setConfirmedFlagsEntry(id, saved);
  }
  return next;
}
function olderFlagsSnapshot(source, revision, { serverPush = false } = {}) {
  const id = entitySourceKey(source);
  const saved = id ? S.confirmedFlags.get(id) : null;
  if (saved && Object.values(saved).some(confirmed => Number.isSafeInteger(revision)
    ? Number.isSafeInteger(confirmed.revision) && revision < confirmed.revision
    : confirmed.origin === "mutation" && (!serverPush || Number.isSafeInteger(confirmed.revision)))) {
    return true;
  }
  if (Number.isSafeInteger(revision)) {
    const observedRev = (id ? S.messages.get(id)?._observedRev : undefined) ?? source?._observedRev;
    if (Number.isSafeInteger(observedRev) && revision < observedRev) return true;
  }
  return false;
}
function flagsEventMatches(ev, source) {
  return (ev.folder == null || ev.folder === source.folder)
    && (ev.receiveEpoch == null || ev.receiveEpoch === (source.receiveEpoch ?? 1))
    && (ev.uidValidity == null || ev.uidValidity === source.uidValidity);
}

function searchIncludesFolder(accountId, folder) {
  if (S.activeSavedView) return S.savedSearchSpec?.scope === "all"
    || S.savedSearchSpec?.targets?.some(target => target.accountId === accountId && target.folder === folder);
  return S.searchScope === "all" || ((S.acct === "all" || S.acct === accountId)
    && (S.searchScope === "account" || listSources(accountId, S.folder).some(source => source.folder === folder)));
}

const folderChangeRefreshes = new Map();
async function refreshChangedFolder(accountId, folder) {
  const configured = account(accountId), k = key(accountId, folder);
  if (isWindowSuspended()) {
    queueDeferredFolderRefresh(accountId, folder, true);
    return;
  }
  const epoch = configured?.receiveEpoch ?? 1, revision = configured?.connectionRevision ?? 1;
  const active = folderChangeRefreshes.get(k);
  if (active?.epoch === epoch && active.revision === revision) {
    active.dirty = true;
    return;
  }
  const job = { epoch, revision, dirty: false };
  folderChangeRefreshes.set(k, job);
  try {
    do {
      if (isWindowSuspended()) {
        queueDeferredFolderRefresh(accountId, folder, true);
        break;
      }
      job.dirty = false;
      await loadList(accountId, folder, { force: true, forceRefresh: true });
      // A later change invalidates the active snapshot and queues one newer
      // read. Only continue while this view and receiving connection still own it.
    } while (job.dirty && folderChangeRefreshes.get(k) === job
      && S.folder === folder && !S.activeSavedView && (S.acct === "all" || S.acct === accountId)
      && account(accountId)
      && (account(accountId)?.receiveEpoch ?? 1) === epoch
      && (account(accountId)?.connectionRevision ?? 1) === revision);
  } finally {
    if (folderChangeRefreshes.get(k) === job) folderChangeRefreshes.delete(k);
  }
}

function shouldSkipIndexCompleteReload(accountId, viewFolder, ev) {
  if (!accountId || !viewFolder || window.MailBeaconViews?.isVirtual(viewFolder)) return false;
  const k = key(accountId, viewFolder);
  if (!S.exhausted.has(k) || S.localSnapshots.has(k) || S.loading.has(k) || S.listErrors.has(k)) return false;
  const meta = S.listCompleteMeta.get(k);
  if (!meta) return false;
  const evUv = ev?.uidValidity;
  const evRev = ev?.flagsRevision;
  if (evUv == null || !Number.isSafeInteger(evRev)) return false;
  if (meta.uidValidity == null || evUv !== meta.uidValidity) return false;
  if (!Number.isSafeInteger(meta.flagsRevision) || evRev !== meta.flagsRevision) return false;
  return true;
}

function onMailEvent(ev) {
  if (ev.type === "localIndex") { scheduleSidebarCounts(); scheduleSearchRefresh(); scheduleAttachmentCenterRefresh(); return; }
  const a = ev.accountId;
  const configured = account(a);
  if (window.MailBeaconAccountRepair && !window.MailBeaconAccountRepair.acceptEvent(configured, ev)) {
    // 新连接可能先于保存命令的答复发布状态；等账户快照更新后再处理。
    if (configured && ev.connectionRevision > (configured.connectionRevision || 1)) {
      const queue = S.accountRepairEvents.get(a) || [];
      queue.push(ev);
      S.accountRepairEvents.set(a, queue.slice(-64));
    }
    return;
  }
  if (ev.type === "folderChanged") {
    const folder = ev.folder;
    if (!configured || typeof folder !== "string" || !folder || folder.startsWith("__")) return;
    const affected = new Set([folder, ...window.MailBeaconViews.VIEWS
      .filter(view => listSources(a, view.key).some(source => source.folder === folder))
      .map(view => view.key)]);
    // The server changed this folder and invalidated its local coverage. Keep
    // already loaded history, but reject snapshots and cursors from before it.
    for (const view of affected) {
      const k = key(a, view);
      S.listSeq.set(k, (S.listSeq.get(k) || 0) + 1);
      S.localPageSeq.set(k, (S.localPageSeq.get(k) || 0) + 1);
      S.loading.delete(k); S.localLoading.delete(k);
      S.localSnapshots.delete(k); S.exhausted.delete(k); S.listCompleteMeta.delete(k); S.morePages.delete(k);
      S.results.delete(k); S.indexing.delete(k); S.listErrors.delete(k);
    }
    if (S.thread && S.sel?.accountId === a) S.thread.stale = true;
    const selected = S.acct === "all" || S.acct === a;
    if (searchActive() && searchIncludesFolder(a, folder)) {
      clearTimeout(searchTimer); searchTimer = null;
      clearTimeout(searchRefreshTimer); searchRefreshTimer = null;
      ++S.searchSeq;
      S.searchPage = null;
      const previous = S.results.get("__search");
      if (previous) S.results.set("__search", { ...previous, hasMore: false, nextCursor: null });
      scheduleSearchRefresh();
    }
    viewCache.invalidateFolderGeneration(a, folder);
    scheduleSidebarCounts({ accountId: a, remote: true, force: true, folders: [folder] });
    scheduleAttachmentCenterRefresh();
    if (selected && affected.has(S.folder) && !S.activeSavedView) {
      refreshChangedFolder(a, S.folder);
    }
    return;
  }
  if (['searchIndex', 'listIndex'].includes(ev.type)) scheduleAttachmentCenterRefresh();
  if (ev.type === 'inbox' || ev.type === 'newMail') invalidateInboxGeneration(a, ev.messages);
  if (['inbox', 'newMail', 'listIndex', 'searchIndex'].includes(ev.type)) scheduleSidebarCounts({ accountId: a, remote: ev.type === 'newMail' });
  const opened = S.sel && S.sel.accountId === a && S.sel.folder === ev.folder && S.sel.uid === ev.uid
    && (ev.receiveEpoch == null || ev.receiveEpoch === (S.sel.receiveEpoch ?? 1))
    && (ev.uidValidity == null || ev.uidValidity === S.sel.uidValidity)
    && (ev.view?.uidValidity == null || ev.view.uidValidity === S.sel.uidValidity);
  if (ev.type === "messageProgress") {
    if (!opened) return;
    S.msgProgress = ev.received;
    S.msgTotal = ev.total ?? null;
    if (ev.resumed === true) S.msgResumed = true;
    const el = $(".dl-progress");
    if (el) el.textContent = progressText(S.msgProgress, S.msgTotal, S.msgResumed);
    return;
  }
  // 大邮件先出的文字版：整封还没到时先显示
  if (ev.type === "messagePartial") {
    if (opened && !S.msg && !S.msgError) {
      // Keep the exact identity with this temporary view so a failed full
      // download can retain its text without borrowing another mail's body.
      S.msg = { ...ev.view, source: window.MailBeaconSearch.source(S.sel, ev.view) };
      scheduleRender();
    }
    return;
  }
  if (ev.type === "listIndex") {
    // 后台把这个文件夹的摘要索引补完了：当前正看着它（或包含它的聚合视图）
    // 就重新读一遍，列表从服务器分页换成一次显示全部
    const folder = ev.folder;
    if (!folder) return;
    if (!ev.error && searchActive() && searchIncludesFolder(a, folder)) scheduleSearchRefresh();
    if (!(S.acct === "all" || S.acct === a)) return;
    const sources = window.MailBeaconViews.isVirtual(S.folder)
      ? window.MailBeaconViews.sources(S.folder, S.folders[a] || [])
      : [];
    if (S.folder === folder || sources.some((src) => src.folder === folder)) {
      if (ev.error) { S.listErrors.set(key(a, S.folder), ev.error); renderList(); }
      else if (shouldSkipIndexCompleteReload(a, S.folder, ev)) return;
      else if (isWindowSuspended()) queueDeferredFolderRefresh(a, S.folder, false);
      else loadList(a, S.folder, { force: true, indexComplete: true });
    }
    return;
  }
  if (ev.type === "bodyCache") {
    bodyCacheSeq.set(a, (bodyCacheSeq.get(a) || 0) + 1);
    S.bodyCache[a] = ev;
    renderBodyCacheStatus(a);
    return;
  }
  if (ev.type === "bulkDownload") {
    const prevState = S.bulkDownloads[a]?.state;
    S.bulkEventSeq.set(a, (S.bulkEventSeq.get(a) || 0) + 1);
    S.bulkDownloads[a] = ev;
    renderBulkDownloadStatus(a, { syncAccounts: prevState !== ev.state });
    // 全量下载开始时目录会被记成缓存来源：设置页上已经列着的话刷新一下
    if (ev.state === "preparing" && S.archives[a]) loadArchives(a);
    return;
  }
  if (ev.type === "autoDownload") {
    S.autoDownloads[a] = { state: ev.state, detail: ev.detail, lastPath: ev.lastPath, savedCount: ev.savedCount };
    renderAutoDownloadStatus(a);
    return;
  }
  if (ev.type === "searchIndex") {
    const folder = ev.folder;
    if (!folder) return;
    const k = key(a, folder);
    const prev = S.indexing.get(k);
    const next = ev.indexing || null;
    if (next) {
      // 事件本身不带关键词：沿用当前搜索词；没有搜索时保留上次的关键词，退出搜索后 clear
      S.indexing.set(k, { query: S.query.trim() || prev?.query || "", ...next });
    } else {
      S.indexing.delete(k);
    }
    const inView = S.searchScope === "all" || ((S.acct === "all" || a === S.acct) && (S.searchScope === "account" || folder === S.folder));
    // Paged searches publish coverage with the results. Only legacy searches
    // render the per-account indexing events directly.
    if (S.searching && inView && !S.results.has("__search")) renderList();
    // 索引刚建完/失败：本地库这时才有最终结果，防抖再查一次。只处理从“未完成”到
    // “完成/失败”的跳变，避免同一状态的事件反复触发刷新（requestServerSearch 里
    // 还会校验 searchSeq 和 query，用户改了关键词就放弃这次刷新）。
    const done = !!next && (!!next.complete || !!next.error);
    const wasDone = !!prev && (!!prev.complete || !!prev.error);
    // 索引每前进一批，本地库里的匹配就多一批：搜索开着的时候要跟着刷新，
    // 否则用户会一直看到点开搜索那一刻的旧结果。相同进度的事件不重复请求。
    const changed = !!next && (!prev
      || prev.indexed !== next.indexed
      || prev.bodyIndexed !== next.bodyIndexed
      || prev.total !== next.total
      || !!prev.complete !== !!next.complete
      || String(prev.error || "") !== String(next.error || ""));
    if (inView && S.searching && (changed || (done && !wasDone))) scheduleSearchRefresh();
    // 不在搜索时：后台索引刚跑完，本地库里的已读/星标和新邮件已经是最新的，
    // 重新读一遍列表即可；读本地索引不碰网络，也不会再触发索引任务
    if (inView && !S.searching && done && !wasDone) {
      if (next.error) { S.listErrors.set(k, next.error); renderList(); }
      else if (shouldSkipIndexCompleteReload(a, folder, ev)) return;
      else if (isWindowSuspended()) queueDeferredFolderRefresh(a, folder, false);
      else loadList(a, folder, { force: true, indexComplete: true });
    }
    return;
  }
  // 刚添加的账号：同步任务可能比 add_account 先返回结果，事件照样记下，不能丢
  const live = (S.live[a] ||= { state: "connecting", detail: "", unread: null });
  live.receiveEpoch = configured?.receiveEpoch ?? 1;
  switch (ev.type) {
    case "status": {
      if (ev.state === "online") scheduleSidebarCounts({ accountId: a, remote: true });
      if (ev.state === "connecting" || (ev.state === "online" && live.state !== "online")) {
        for (const id of S.removed) if (id.startsWith(a + "|")) S.removed.delete(id);
      }
      live.state = ev.state;
      live.detail = ev.detail;
      if (!hasOfflineAccounts()) cancelOfflineWakeSchedule();
      const repair = [...(document.querySelectorAll?.('.account-repair-form') || [])].find(form => form.dataset.accountRepair === a);
      if (repair?.dataset.awaitConnection === 'true') {
        const status = $('.connection-status', repair);
        if (status) {
          status.textContent = ev.state === 'online' ? '收信连接已恢复；发信状态请用“检测收发信”确认。' : ev.state === 'connecting' ? '设置已保存，正在重新连接…' : `设置已保存，连接仍失败：${ev.detail || ev.state}`;
          status.classList?.toggle?.('err', ev.state === 'error');
          status.classList?.toggle?.('warn', ev.state === 'offline');
          status.hidden = false;
        }
        if (ev.state === 'online') hideRepairProxyBanner(repair);
      } else if (repair && repair.dataset.dirty !== 'true') {
        syncRepairInitialStatus(repair, configured, live);
        if (ev.state === 'offline' && !configured?.proxy?.enabled) {
          refreshRepairProxySuggestion(a, repair);
        } else if (ev.state === 'online') {
          hideRepairProxyBanner(repair);
        }
      }
      renderSettingsAccounts(a);
      if (ev.state === "online" && !S.folders[a]) loadFolders(a);
      break;
    }
    case "inbox": {
      if (Number.isSafeInteger(ev.flagsRevision)) live.unreadRevision = Math.max(live.unreadRevision || 0, ev.flagsRevision);
      // 首屏只有最新 100 封（服务器分页的第一页）：保留已经从本地索引导入的
      // 更早邮件，重连后不要把用户翻出来的列表打回第一页
      const k = key(a, "INBOX");
      const fresh = keepPresent(ev.messages).map(m => internMessage(m, ev.flagsRevision, { serverPush: true }));
      const current = S.lists.get(k) || [];
      const minUid = fresh.length ? Math.min(...fresh.map((m) => m.uid)) : Infinity;
      const started = new Set(fresh.map((m) => m.uid));
      const older = current.filter((m) => !started.has(m.uid)
        && (m.uid < minUid || olderFlagsSnapshot(m, ev.flagsRevision, { serverPush: true })));
      const nextInboxList = fresh.concat(older);
      S.lists.set(k, nextInboxList);
      const inboxMeta = S.listCompleteMeta.get(k);
      if (inboxMeta) {
        inboxMeta.count = nextInboxList.length;
        if (Number.isSafeInteger(ev.flagsRevision) && (!Number.isSafeInteger(inboxMeta.flagsRevision) || ev.flagsRevision > inboxMeta.flagsRevision)) {
          inboxMeta.flagsRevision = ev.flagsRevision;
        }
      }
      if (isFolderVisibleInView(a, "INBOX")) loadPreviews(a, "INBOX", fresh);
      break;
    }
    case "newMail": {
      if (Number.isSafeInteger(ev.flagsRevision)) live.unreadRevision = Math.max(live.unreadRevision || 0, ev.flagsRevision);
      if (S.thread) S.thread.stale = true;
      const list = S.lists.get(key(a, "INBOX")) || [];
      const fresh = keepPresent(ev.messages).map(m => internMessage(m, ev.flagsRevision, { serverPush: true }));
      for (const m of fresh) {
        const arrivalKey = MS().key(m);
        S.listArrivals.delete(arrivalKey);
        S.listArrivals.set(arrivalKey, { ...MS().source(m), version: ++S.listArrivalSeq });
      }
      while (S.listArrivals.size > LIST_ARRIVALS_SAFETY_CAP) {
        const oldest = S.listArrivals.keys().next().value;
        if (oldest === undefined) break;
        S.listArrivals.delete(oldest);
      }
      const freshUids = new Set(fresh.map((m) => m.uid));
      // POP3 的序号可能在删除后重用；同 UID 的新摘要应替换旧行。
      const nextInbox = fresh.concat(list.filter((m) => !freshUids.has(m.uid)));
      S.lists.set(key(a, "INBOX"), nextInbox);
      const inboxMeta = S.listCompleteMeta.get(key(a, "INBOX"));
      if (inboxMeta) {
        inboxMeta.count = nextInbox.length;
        if (Number.isSafeInteger(ev.flagsRevision) && (!Number.isSafeInteger(inboxMeta.flagsRevision) || ev.flagsRevision > inboxMeta.flagsRevision)) {
          inboxMeta.flagsRevision = ev.flagsRevision;
        }
      }
      // 已加载的聚合视图也收到新邮件（直接复用归一化实体，不克隆副本）
      for (const [view, match] of [["__unread", (m) => !m.seen], ["__starred", (m) => m.flagged]]) {
        const k = key(a, view);
        if (!S.lists.has(k)) continue;
        const add = fresh.filter(match);
        const uids = new Set(add.map((m) => m.uid));
        const lks = new Set(add.map(logicalKey).filter(Boolean));
        S.lists.set(k, add.concat(S.lists.get(k).filter((m) => !(m.folder === "INBOX" && uids.has(m.uid)) && !(logicalKey(m) && lks.has(logicalKey(m))))));
      }
      // Only receive events are new mail; index completion and pagination fill
      // historical rows without adding to the new-mail prompt.
      visibleListSnapshot?.markNew(fresh);
      // During a drag keep pointer targets fixed; release adds the arrivals.
      if (batchDrag) currentList();
      if (isFolderVisibleInView(a, "INBOX")) loadPreviews(a, "INBOX", fresh);
      break;
    }
    case "flags": {
      const targetFolder = ev.folder || "INBOX";
      const partial = ev.partial === true;
      const revIsInt = Number.isSafeInteger(ev.flagsRevision);
      if (targetFolder === "INBOX" && revIsInt) {
        live.unreadRevision = Math.max(live.unreadRevision || 0, ev.flagsRevision);
      }
      const byUid = new Map((ev.items || []).map((f) => [f.uid, f]));
      const folderKey = key(a, targetFolder);
      const changedSiblings = [];
      const virtualCandidates = [];
      const observedTransitions = [];
      let anyFlagChanged = false;
      let anyRemoved = false;
      const resolveFlagEventItem = (m, raw) => {
        if (!raw) return null;
        const base = mergeConfirmedFlags(m, raw, ev.flagsRevision, false, { serverPush: true });
        if (typeof raw.gmMsgid === "string" && raw.gmMsgid && !base.gmMsgid) base.gmMsgid = raw.gmMsgid;
        else if (!base.gmMsgid && m?.gmMsgid) base.gmMsgid = m.gmMsgid;
        base.accountId = m.accountId;
        base.receiveEpoch = m.receiveEpoch ?? ev.receiveEpoch ?? configured?.receiveEpoch ?? 1;
        base.folder = m.folder || targetFolder;
        return reconcileLogicalFlags(m, base, ev.flagsRevision, { serverPush: true });
      };
      const applyRawToMsg = (m, raw) => {
        const sk = entitySourceKey(m);
        const lk = logicalKey(m);
        const rawGmId = typeof raw.gmMsgid === "string" && raw.gmMsgid ? raw.gmMsgid : "";
        const curGmId = typeof m.gmMsgid === "string" && m.gmMsgid ? m.gmMsgid : "";
        const gmIdSame = !rawGmId || rawGmId === curGmId;
        const labelsProvided = Array.isArray(raw.gmLabels);
        const labelsSame = !labelsProvided || sameLabels(m.gmLabels, raw.gmLabels);
        const starLabelConsistent = !Array.isArray(m.gmLabels) || m.gmLabels.includes("\\Starred") === !!m.flagged;
        const saved = sk ? S.confirmedFlags.get(sk) : null;
        const hasPendingIntent = !!sk && (S.flagOperations.has(sk) || S.seenIntents.has(sk));
        const prevLogical = lk ? S.logicalFlags.get(lk) : null;
        const prevSeenMut = prevLogical?.seen?.origin === "mutation";
        const prevFlagMut = prevLogical?.flagged?.origin === "mutation";
        const observedOnlyMatch = !hasPendingIntent && (
          (!saved && (!revIsInt || (sk && S.messages.has(sk)))) || (
            saved?.seen && saved?.flagged
            && saved.seen.origin !== "mutation" && saved.flagged.origin !== "mutation"
            && saved.seen.value === raw.seen && saved.flagged.value === raw.flagged
          )
        );
        if (
          observedOnlyMatch
          && !prevSeenMut && !prevFlagMut
          && m.seen === raw.seen
          && m.flagged === raw.flagged
          && gmIdSame
          && labelsSame
          && starLabelConsistent
        ) {
          if (revIsInt) {
            m._observedRev = Math.max(m._observedRev ?? -1, ev.flagsRevision);
            if (saved) {
              if (!Number.isSafeInteger(saved.seen.revision) || ev.flagsRevision >= saved.seen.revision) {
                saved.seen.revision = ev.flagsRevision;
              }
              if (!Number.isSafeInteger(saved.flagged.revision) || ev.flagsRevision >= saved.flagged.revision) {
                saved.flagged.revision = ev.flagsRevision;
              }
            }
          }
          return false;
        }
        const f = resolveFlagEventItem(m, raw);
        if (!f) return false;
        const seenChanged = typeof f.seen === "boolean" && m.seen !== f.seen;
        const flaggedChanged = typeof f.flagged === "boolean" && m.flagged !== f.flagged;
        const gmIdChanged = !!rawGmId && rawGmId !== curGmId;
        const prevLabels = m.gmLabels;
        if (seenChanged) m.seen = f.seen;
        if (flaggedChanged) m.flagged = f.flagged;
        if (gmIdChanged) m.gmMsgid = rawGmId;
        if (labelsProvided && !sameLabels(m.gmLabels, raw.gmLabels)) m.gmLabels = [...raw.gmLabels];
        syncGmailStarredLabel(m, m.flagged);
        const effectiveLabelsChanged = !sameLabels(prevLabels, m.gmLabels);
        if (!effectiveLabelsChanged) m.gmLabels = prevLabels;
        if (gmIdChanged) registerLogicalIndex(m);
        if (revIsInt) m._observedRev = Math.max(m._observedRev ?? -1, ev.flagsRevision);
        const curLogical = logicalKey(m) ? S.logicalFlags.get(logicalKey(m)) : null;
        const transitionedToObserved = (prevSeenMut && curLogical?.seen?.origin === "observed")
          || (prevFlagMut && curLogical?.flagged?.origin === "observed");
        if (seenChanged || flaggedChanged || gmIdChanged || effectiveLabelsChanged) {
          anyFlagChanged = true;
          changedSiblings.push(m);
          virtualCandidates.push(m);
          return true;
        }
        if (transitionedToObserved) observedTransitions.push(m);
        return false;
      };
      if (S.lists.has(folderKey)) {
        const list = S.lists.get(folderKey) || [];
        const kept = [];
        for (const m of list) {
          if (!flagsEventMatches(ev, m)) { kept.push(m); continue; }
          const raw = byUid.get(m.uid);
          if (raw) {
            applyRawToMsg(m, raw);
            kept.push(m);
          } else if (partial || m.uid < ev.minUid || isSel(m) || olderFlagsSnapshot(m, ev.flagsRevision, { serverPush: true })) {
            kept.push(m);
          } else {
            deleteCanonicalEntity(m);
            anyRemoved = true;
          }
        }
        if (kept.length !== list.length) S.lists.set(folderKey, kept);
      } else if (partial) {
        for (const raw of ev.items || []) {
          if (typeof raw.gmMsgid === "string" && raw.gmMsgid) {
            const temp = { accountId: a, receiveEpoch: ev.receiveEpoch ?? configured?.receiveEpoch ?? 1, folder: targetFolder, uidValidity: ev.uidValidity ?? 0, uid: raw.uid, gmMsgid: raw.gmMsgid };
            const f = resolveFlagEventItem(temp, raw);
            if (f) changedSiblings.push({ ...temp, seen: f.seen, flagged: f.flagged, gmMsgid: raw.gmMsgid, gmLabels: raw.gmLabels });
          }
        }
      }
      // 搜索结果里的同一封邮件也同步已读和星标（覆盖旧 POP3 搜索与现代 IMAP __search）
      for (const resKey of [folderKey, "__search"]) {
        const res = S.results.get(resKey);
        if (!res?.items) continue;
        const kept = [];
        for (const m of res.items) {
          if (m.accountId !== a || m.folder !== targetFolder || !flagsEventMatches(ev, m)) {
            kept.push(m);
            continue;
          }
          const raw = byUid.get(m.uid);
          if (raw) {
            applyRawToMsg(m, raw);
            kept.push(m);
          } else if (partial || m.uid < ev.minUid || isSel(m) || olderFlagsSnapshot(m, ev.flagsRevision, { serverPush: true })) {
            kept.push(m);
          } else {
            anyRemoved = true;
          }
        }
        if (kept.length !== res.items.length) res.items = kept;
      }
      // Gmail 同一逻辑邮件跨文件夹副本同步标记（仅查 S.byLogicalId O(1)，不扫描 allLists()）
      const syncLogicalSiblings = (u, recordVisibleChanges) => {
        if (typeof u.gmMsgid !== "string" || !u.gmMsgid) return;
        const lk = `${a}|${u.receiveEpoch ?? configured?.receiveEpoch ?? 1}|gm:${u.gmMsgid}`;
        const skSet = S.byLogicalId.get(lk);
        if (!skSet || !skSet.size) return;
        const logicalMap = S.logicalFlags.get(lk);
        for (const sk of skSet) {
          const sib = S.messages.get(sk);
          if (!sib || sib === u || sib.folder === targetFolder) continue;
          const sibSaved = S.confirmedFlags.get(sk);
          let sibChanged = false;
          let sibSavedTouched = false;
          if (typeof u.seen === "boolean") {
            if (sib.seen !== u.seen) { sib.seen = u.seen; sibChanged = true; }
            if (sibSaved?.seen && logicalMap?.seen?.origin === "observed") {
              sibSaved.seen = { ...sibSaved.seen, value: u.seen, origin: "observed" };
              sibSavedTouched = true;
            }
          }
          if (typeof u.flagged === "boolean") {
            if (sib.flagged !== u.flagged) { sib.flagged = u.flagged; sibChanged = true; }
            const beforeStar = sib.gmLabels;
            syncGmailStarredLabel(sib, u.flagged);
            if (sib.gmLabels !== beforeStar) sibChanged = true;
            if (sibSaved?.flagged && logicalMap?.flagged?.origin === "observed") {
              sibSaved.flagged = { ...sibSaved.flagged, value: u.flagged, origin: "observed" };
              sibSavedTouched = true;
            }
          }
          if (sibSavedTouched) setConfirmedFlagsEntry(sk, sibSaved);
          if (Array.isArray(u.gmLabels) && !sameLabels(sib.gmLabels, u.gmLabels)) {
            const prevSibLabels = sib.gmLabels;
            sib.gmLabels = [...u.gmLabels];
            syncGmailStarredLabel(sib, sib.flagged);
            if (sameLabels(prevSibLabels, sib.gmLabels)) sib.gmLabels = prevSibLabels;
            else sibChanged = true;
          }
          if (sibChanged && recordVisibleChanges) {
            anyFlagChanged = true;
            virtualCandidates.push(sib);
          }
        }
      };
      for (const u of changedSiblings) syncLogicalSiblings(u, true);
      for (const u of observedTransitions) syncLogicalSiblings(u, false);
      // 聚合视图同步；不再符合视图条件或在别处删除的移出（正在阅读的除外）
      if (anyFlagChanged || anyRemoved || !S.lists.has(folderKey)) {
        for (const view of ["__unread", "__starred"]) {
          const k = key(a, view);
          const virtual = S.lists.get(k);
          if (!virtual) continue;
          const kept = [];
          let virtualChanged = false;
          for (const m of virtual) {
            if (m.folder === targetFolder && flagsEventMatches(ev, m)) {
              const raw = byUid.get(m.uid);
              if (raw) {
                if (applyRawToMsg(m, raw)) virtualChanged = true;
                const matchesView = view === "__unread" ? !m.seen : !!m.flagged;
                if (matchesView || isSel(m)) kept.push(m);
                else { virtualChanged = true; anyRemoved = true; }
              } else if (partial || m.uid < ev.minUid || isSel(m) || olderFlagsSnapshot(m, ev.flagsRevision, { serverPush: true })) {
                kept.push(m);
              } else {
                virtualChanged = true;
                anyRemoved = true;
              }
            } else {
              const matchesView = view === "__unread" ? !m.seen : !!m.flagged;
              if (matchesView || isSel(m)) kept.push(m);
              else { virtualChanged = true; anyRemoved = true; }
            }
          }
          if (virtualChanged || kept.length !== virtual.length) S.lists.set(k, kept);
        }
      }
      const folderMeta = S.listCompleteMeta.get(folderKey);
      if (folderMeta && (folderMeta.uidValidity == null || ev.uidValidity == null || folderMeta.uidValidity === ev.uidValidity)) {
        if (revIsInt && (!Number.isSafeInteger(folderMeta.flagsRevision) || ev.flagsRevision > folderMeta.flagsRevision)) {
          folderMeta.flagsRevision = ev.flagsRevision;
        }
        if (S.lists.has(folderKey)) folderMeta.count = (S.lists.get(folderKey) || []).length;
      }
      if (!anyFlagChanged && !anyRemoved) return;
      syncVirtualListsForAccount(a, virtualCandidates);
      scheduleSidebarCounts({ accountId: a });
      break;
    }
    case "unread": {
      const unreadRev = ev.flagsRevision ?? ev.flags_revision;
      if (Number.isSafeInteger(unreadRev)) {
        if (Number.isSafeInteger(live.unreadRevision) && unreadRev < live.unreadRevision) return;
        live.unreadRevision = unreadRev;
        live.unreadCountRevision = Math.max(live.unreadCountRevision || 0, unreadRev);
      }
      if (live.unread === ev.count) return;
      live.unread = ev.count;
      updateBadge();
      break;
    }
    case "ruleError": {
      // 目标文件夹被删了时每封新邮件都会失败一次；十分钟内同样的错误只提示一次
      const now = Date.now();
      const text = `${account(ev.accountId)?.email || ""}：${ev.detail}`;
      const last = S.ruleErrors.get(text);
      if (last && now - last < RULE_ERROR_TTL_MS) return;
      for (const [errText, ts] of S.ruleErrors) {
        if (now - ts >= RULE_ERROR_TTL_MS) S.ruleErrors.delete(errText);
      }
      S.ruleErrors.delete(text);
      S.ruleErrors.set(text, now);
      while (S.ruleErrors.size > RULE_ERROR_CAP) {
        const oldest = S.ruleErrors.keys().next().value;
        if (oldest === undefined) break;
        S.ruleErrors.delete(oldest);
      }
      toast(text, true);
      return;
    }
  }
  scheduleRender();
}

// ---------------------------------------------------------------------------
// 渲染
// ---------------------------------------------------------------------------
function render() {
  cancelScheduledRender();
  if (isWindowSuspended()) {
    suspendDirty.render = true;
    return;
  }
  withRenderListCache(() => {
    syncNativeMenu();
    if (!S.accounts.length) {
      renderWelcome();
      return;
    }
    renderSidebar();
    renderList();
    renderReader();
  });
}

function syncSummary() {
  const N = S.accounts.length;
  if (!N) return { cls: "connecting", text: "正在同步…" };
  let E = 0, O = 0, C = 0;
  for (const a of S.accounts) {
    const st = S.live[a.id]?.state || "connecting";
    if (st === "error") E++;
    else if (st === "offline") O++;
    else if (st === "connecting") C++;
  }
  if (E >= 1 && O >= 1) return { cls: "error", text: `${E + O} 个邮箱连接异常` };
  if (E >= 1) return { cls: "error", text: N === 1 ? "邮箱登录失败" : `${E} 个邮箱登录失败` };
  if (O === N) {
    const hostOnline = typeof navigator === "undefined" || navigator.onLine !== false;
    return { cls: "offline", text: N === 1 && hostOnline ? "邮箱连接中断" : "网络断开，正在重连…" };
  }
  if (O >= 1) return { cls: "partial", text: `${O} 个邮箱未连接` };
  if (C >= 1) return { cls: "connecting", text: "正在同步…" };
  const allPop3 = S.accounts.every((a) => a.receiveProtocol === "pop3");
  return { cls: "", text: allPop3 ? "已同步 · 定时检查" : "已同步 · 实时推送" };
}

function accountLiveStateRank(state) {
  if (state === "error") return 0;
  if (state === "offline") return 1;
  if (state === "connecting") return 2;
  return 3;
}

function syncTooltipText(sync) {
  const formatLine = (x) => {
    const l = S.live[x.id];
    const fallback = { error: "登录失败", offline: "未连接，正在重试", connecting: "正在连接…", online: "已连接" }[l?.state] || l?.state || "";
    return `${x.email}：${l?.detail || fallback}`;
  };
  const indexed = S.accounts.map((acct, idx) => ({
    acct,
    idx,
    state: S.live[acct.id]?.state || "connecting",
  }));
  indexed.sort((a, b) => accountLiveStateRank(a.state) - accountLiveStateRank(b.state) || a.idx - b.idx);
  if (S.accounts.length > 3) {
    const nonOnline = indexed.filter((item) => item.state !== "online");
    const onlineCount = S.accounts.length - nonOnline.length;
    if (nonOnline.length > 0 && onlineCount > 0) {
      return [sync.text, ...nonOnline.map((item) => formatLine(item.acct)), `其余 ${onlineCount} 个邮箱连接正常`].join("\n");
    }
  }
  return [sync.text, ...indexed.map((item) => formatLine(item.acct))].join("\n");
}

function accountStatusIconHtml(accountId) {
  if (!accountId) return "";
  const st = S.live[accountId]?.state;
  if (st === "error") return `<span class="acct-status-icon is-error" role="img" aria-label="登录失败">${icon("alert")}</span>`;
  if (st === "offline") return `<span class="acct-status-icon is-offline" role="img" aria-label="未连接">${icon("junk")}</span>`;
  return "";
}

function accountNavTitle(acct) {
  if (!acct) return "";
  const alias = accountAlias(acct);
  const head = alias ? `${alias} · ${acct.email}` : acct.email;
  const l = S.live[acct.id];
  const detail = String(l?.detail || "").trim();
  if (l?.state === "error") return `${head}\n登录失败${detail ? `：${detail}` : ""}`;
  if (l?.state === "offline") return `${head}\n未连接（正在重试）${detail ? `：${detail}` : ""}`;
  return head;
}

function createFolderTargetAccount() {
  if (window.MailBeaconNativeMenu?.createFolderAccount) {
    return window.MailBeaconNativeMenu.createFolderAccount(S);
  }
  const candidates = S.acct === "all" ? S.accounts : S.accounts.filter((a) => a.id === S.acct);
  return candidates.find((a) => a.receiveProtocol !== "pop3" && !["offline", "error", "connecting"].includes(S.live[a.id]?.state)) || null;
}

function navItem(label, iconName, active, attrs, count, extraClass = "", tileVariant = "") {
  const badge = count && typeof count === 'object' ? window.MailBeaconSidebarCounts?.badge(count, attrs.match(/data-go="([^"]+)"/)?.[1] || attrs.match(/data-action="([^"]+)"/)?.[1])
    : count !== undefined && count !== null && count !== '' ? { text: String(count) } : null;
  const isZero = !!badge && (badge.text === '0' || badge.text === '—');
  const leadIcon = tileVariant
    ? `<span class="nav-tile nav-tile--${esc(tileVariant)}" aria-hidden="true">${icon(iconName)}</span>`
    : icon(iconName);
  return `<button class="nav-item${active ? " active" : ""}${extraClass ? ` ${extraClass}` : ""}" ${attrs}>
    ${leadIcon}<span class="label">${esc(label)}</span>${badge ? `<span class="count${badge.partial ? ' partial' : ''}${isZero ? ' is-zero' : ''}"${badge.title ? ` title="${esc(badge.title)}" aria-label="${esc(badge.ariaLabel)}"` : ''}>${esc(badge.text)}</span>` : ""}
  </button>`;
}

const SIDEBAR_SECTION_KEYS = new Set(["mail", "productivity", "saved", "accounts", "folders"]);
const FORBIDDEN_UI_KEYS = new Set(["__proto__", "constructor", "prototype"]);
const hasOwn = (obj, k) => !!obj && typeof obj === "object" && Object.prototype.hasOwnProperty.call(obj, k);

function sanitizeCollapsedSections(raw) {
  const plain = Object.create(null);
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return plain;
  for (const [k, v] of Object.entries(raw)) {
    if (SIDEBAR_SECTION_KEYS.has(k) && v) plain[k] = true;
  }
  return plain;
}

function sanitizeCollapsedFolders(raw) {
  const plain = Object.create(null);
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return plain;
  for (const [acctId, map] of Object.entries(raw)) {
    if (!acctId || FORBIDDEN_UI_KEYS.has(acctId)) continue;
    if (!map || typeof map !== "object" || Array.isArray(map)) continue;
    const cleaned = Object.create(null);
    let count = 0;
    for (const [nodeKey, v] of Object.entries(map)) {
      if (!nodeKey || FORBIDDEN_UI_KEYS.has(nodeKey)) continue;
      if (v) {
        cleaned[nodeKey] = true;
        count++;
      }
    }
    if (count > 0) plain[acctId] = cleaned;
  }
  return plain;
}

function getAccountCustomFolders(acctId) {
  const folders = S.folders[acctId] || [];
  return [
    ...folders.filter((x) => x.role === "important"),
    ...folders.filter((x) => x.role === "other"),
  ];
}

function buildFolderTree(others) {
  if (window.MailBeaconSidebarTree?.build) {
    return window.MailBeaconSidebarTree.build(others);
  }
  const ancestorMap = new Map();
  const roots = others.map((f) => {
    ancestorMap.set(f.path, []);
    return {
      virtual: false,
      path: f.path,
      nodeKey: f.path,
      label: f.name || f.path,
      fullDisplayPath: f.name || f.path,
      role: f.role,
      depth: 0,
      children: [],
      folder: f,
    };
  });
  return { hasNesting: false, roots, ancestorMap };
}

function sideSectionToggleTitle(title, collapsed, activeLabel) {
  if (collapsed && activeLabel) return `展开「${title}」（当前：${activeLabel}）`;
  return `${collapsed ? "展开" : "收起"}「${title}」`;
}

function sideChevSvg() {
  return `<svg class="i side-chev" viewBox="0 0 24 24" aria-hidden="true">${ICON.right}</svg>`;
}

function renderSideSection({ key, title, bodyHtml, isFirst = false, activeLabel = "", collapsible = true, headExtraHtml = "", headClass = "" }) {
  const collapsed = collapsible && hasOwn(S.ui?.collapsedSections, key) && !!S.ui.collapsedSections[key];
  const hasActive = !!activeLabel;
  const toggleTitle = sideSectionToggleTitle(title, collapsed, activeLabel);
  const bodyId = `side-sec-${key}`;
  const headCls = `side-section-head${headClass ? ` ${headClass}` : ""}`;
  const headContent = collapsible
    ? `<button type="button" class="side-section-toggle" data-action="toggle-side-section" data-section="${esc(key)}" data-section-title="${esc(title)}" aria-expanded="${!collapsed}" aria-controls="${bodyId}" title="${esc(toggleTitle)}" aria-label="${esc(toggleTitle)}">${sideChevSvg()}<span class="side-section-title">${esc(title)}</span><span class="side-section-active-badge" aria-hidden="true"><span class="side-section-active-dot"></span><span class="side-section-active-name">${esc(activeLabel)}</span></span></button>${headExtraHtml}`
    : `<span class="side-section-static"><span class="side-section-title">${esc(title)}</span></span>${headExtraHtml}`;
  const bodyMarkup = bodyHtml
    ? `<div class="side-section-body" id="${bodyId}"${collapsed ? ' inert aria-hidden="true"' : ''}><div class="side-section-inner">${bodyHtml}</div></div>`
    : "";
  return `<section class="side-section${isFirst ? " is-first" : ""}${collapsed ? " is-collapsed" : ""}${hasActive ? " has-active" : ""}" data-side-section="${esc(key)}"><div class="${headCls}">${headContent}</div>${bodyMarkup}</section>`;
}

function formatNavCountBadge(count, targetKey) {
  const badge = count && typeof count === "object" ? window.MailBeaconSidebarCounts?.badge(count, targetKey)
    : count !== undefined && count !== null && count !== "" ? { text: String(count) } : null;
  if (!badge) return "";
  const isZero = badge.text === "0" || badge.text === "—";
  return `<span class="count${badge.partial ? " partial" : ""}${isZero ? " is-zero" : ""}"${badge.title ? ` title="${esc(badge.title)}" aria-label="${esc(badge.ariaLabel)}"` : ""}>${esc(badge.text)}</span>`;
}

function renderFolderTreeMarkup(tree, countFor) {
  let activeLabel = "";
  const hasSaved = !!S.activeSavedView;
  if (!tree.hasNesting) {
    const html = tree.roots.map((node) => {
      const isActive = !hasSaved && S.folder === node.path;
      if (isActive) activeLabel = node.label;
      return navItem(node.label, ROLE_ICON[node.role] || "folder", isActive, `data-go="${esc(node.path)}" title="${esc(node.fullDisplayPath)}"`, countFor(node.path));
    }).join("");
    return { html, activeLabel };
  }

  // Locate active folder label and its ancestor chain before rendering so collapsed parents show indicator + title.
  const activeAncestors = !hasSaved && tree.ancestorMap.has(S.folder)
    ? new Set(tree.ancestorMap.get(S.folder) || [])
    : new Set();
  function findActiveNodeLabel(nodes) {
    for (const n of nodes) {
      if (!n.virtual && n.path === S.folder) return n.label;
      if (n.children.length) {
        const found = findActiveNodeLabel(n.children);
        if (found) return found;
      }
    }
    return "";
  }
  if (!hasSaved && tree.ancestorMap.has(S.folder)) {
    activeLabel = findActiveNodeLabel(tree.roots);
  }

  const counter = { n: 0 };
  const collapsedMap = hasOwn(S.ui?.collapsedFolders, S.acct) ? S.ui.collapsedFolders[S.acct] : null;

  function renderNodes(nodes) {
    return nodes.map((node) => {
      const hasChildren = node.children.length > 0;
      const collapsed = hasChildren && hasOwn(collapsedMap, node.nodeKey) && !!collapsedMap[node.nodeKey];
      const isActive = !node.virtual && !hasSaved && S.folder === node.path;
      const hasActiveDesc = hasChildren && activeAncestors.has(node.nodeKey);
      const subId = hasChildren ? `side-fsub-${++counter.n}` : "";
      const cappedDepth = Math.min(node.depth, 4);
      const rowTitle = collapsed && hasActiveDesc && activeLabel
        ? `${node.fullDisplayPath}（当前：${activeLabel}）`
        : node.fullDisplayPath;
      const descDot = hasActiveDesc ? '<span class="folder-desc-dot" aria-hidden="true"></span>' : "";
      let rowHtml = "";

      if (node.virtual) {
        rowHtml = `<div class="folder-row"><button type="button" class="nav-item folder-virtual-toggle" data-action="toggle-folder-node" data-folder-node="${esc(node.nodeKey)}" data-folder-label="${esc(node.label)}" data-folder-full="${esc(node.fullDisplayPath)}" aria-expanded="${!collapsed}" aria-controls="${subId}" title="${esc(rowTitle)}">${sideChevSvg()}${icon("folder")}<span class="label">${esc(node.label)}</span>${descDot}</button></div>`;
      } else {
        const badgeHtml = formatNavCountBadge(countFor(node.path), node.path);
        const navBtn = `<button type="button" class="nav-item folder-nav-item${isActive ? " active" : ""}" data-go="${esc(node.path)}" data-folder-full="${esc(node.fullDisplayPath)}" title="${esc(rowTitle)}">${icon(ROLE_ICON[node.role] || "folder")}<span class="label">${esc(node.label)}</span>${descDot}${badgeHtml}</button>`;
        if (hasChildren) {
          const twistLabel = `${collapsed ? "展开" : "收起"}「${node.label}」子文件夹`;
          rowHtml = `<div class="folder-row"><button type="button" class="folder-twist" data-action="toggle-folder-node" data-folder-node="${esc(node.nodeKey)}" data-folder-label="${esc(node.label)}" aria-expanded="${!collapsed}" aria-controls="${subId}" aria-label="${esc(twistLabel)}" title="${esc(twistLabel)}">${sideChevSvg()}</button>${navBtn}</div>`;
        } else {
          rowHtml = `<div class="folder-row"><span class="folder-twist-spacer" aria-hidden="true"></span>${navBtn}</div>`;
        }
      }

      const childrenHtml = hasChildren
        ? `<div class="folder-children" id="${subId}" role="group"${collapsed ? ' inert aria-hidden="true"' : ''}><div class="folder-children-inner">${renderNodes(node.children)}</div></div>`
        : "";
      return `<div class="folder-tree-node${collapsed ? " is-collapsed" : ""}${hasActiveDesc ? " has-active-descendant" : ""}" data-folder-node="${esc(node.nodeKey)}"${hasActiveDesc && activeLabel ? ` data-active-desc-label="${esc(activeLabel)}"` : ""} style="--depth:${cappedDepth}">${rowHtml}${childrenHtml}</div>`;
    }).join("");
  }

  return { html: renderNodes(tree.roots), activeLabel };
}

function buildSidebarHtml() {
  const all = S.acct === "all";
  const a = account(S.acct);
  const card = all
    ? `${accountBadge(null)}<div class="meta"><div class="name">所有账户</div><div class="mail">${S.accounts.length} 个邮箱</div></div>`
    : `${accountBadge(a)}<div class="meta"><div class="name">${esc(accountAlias(a) || a.name)}</div><div class="mail">${esc(a.email)}</div></div>`;

  const unread = all
    ? S.accounts.reduce((n, x) => n + (S.live[x.id]?.unread || 0), 0)
    : S.live[S.acct]?.unread || 0;

  const countFor = (folder, fallback) => window.MailBeaconSidebarCounts?.resolve(S, folder) ?? fallback;
  const isNavActive = (folder) => !S.activeSavedView && S.folder === folder;

  // 1. 邮件分组（平级对齐，彻底移除 .is-sub 假缩进；单账户次级系统文件夹通过细分隔线区分）
  let mailActiveLabel = "";
  const inboxActive = isNavActive("INBOX");
  if (inboxActive) mailActiveLabel = "收件箱";
  let mailNav = navItem("收件箱", "inbox", inboxActive, 'data-go="INBOX" title="未读数包含稍后处理的邮件"', countFor("INBOX", unread || ""), "", "dark");
  for (const v of window.MailBeaconViews.VIEWS) {
    if (!all && (v.key === "__drafts" || v.key === "__sent")) continue;
    if (!all && v.key === "__starred" && a?.receiveProtocol === "pop3") continue;
    const label = !all && v.key === "__unread" ? "未读" : v.label;
    const active = isNavActive(v.key);
    if (active) mailActiveLabel = label;
    mailNav += navItem(label, v.icon, active, `data-go="${v.key}"`, countFor(v.key, v.key === "__unread" ? unread || "" : ""));
  }
  if (!all) {
    const folders = S.folders[S.acct] || [];
    for (const role of ["drafts", "sent"]) {
      const f = folders.find((x) => x.role === role);
      if (f) {
        const active = isNavActive(f.path);
        if (active) mailActiveLabel = f.name;
        mailNav += navItem(f.name, ROLE_ICON[role], active, `data-go="${esc(f.path)}"`, countFor(f.path));
      }
    }
    let secondaryMailNav = "";
    for (const role of ["all", "archive", "junk", "trash"]) {
      const f = folders.find((x) => x.role === role);
      if (f) {
        const active = isNavActive(f.path);
        if (active) mailActiveLabel = f.name;
        secondaryMailNav += navItem(f.name, ROLE_ICON[role], active, `data-go="${esc(f.path)}"`, countFor(f.path));
      }
    }
    if (secondaryMailNav) {
      mailNav += '<div class="side-sub-sep" role="separator" aria-hidden="true"></div>' + secondaryMailNav;
    }
  }
  const mailSectionHtml = renderSideSection({
    key: "mail",
    title: "邮件",
    bodyHtml: mailNav,
    isFirst: true,
    activeLabel: mailActiveLabel,
    collapsible: true,
  });

  // 2. 整理与效率分组
  let prodActiveLabel = "";
  let prodNav = "";
  const scheduled = S.outbox.filter((i) => all || i.accountId === S.acct).length;
  if (scheduled || S.folder === "__outbox") {
    const active = isNavActive("__outbox");
    if (active) prodActiveLabel = "定时发送";
    prodNav += navItem("定时发送", "clock", active, 'data-go="__outbox"', countFor("__outbox", scheduled));
  }
  const snoozedActive = isNavActive("__snoozed");
  if (snoozedActive) prodActiveLabel = "稍后处理";
  prodNav += navItem("稍后处理", "clock", snoozedActive, 'data-go="__snoozed"', countFor("__snoozed"), "", "orange");
  const remindersActive = isNavActive("__reminders");
  if (remindersActive) prodActiveLabel = "跟进提醒";
  prodNav += navItem("跟进提醒", "checkAll", remindersActive, 'data-go="__reminders"', countFor("__reminders"));
  const attachmentsActive = isNavActive("__attachments");
  if (attachmentsActive) prodActiveLabel = "附件";
  prodNav += navItem("附件", "clip", attachmentsActive, 'data-go="__attachments"', countFor("__attachments"), "", "blue");
  prodNav += navItem("发送记录", "sent", false, 'data-action="send-records"', countFor("send-records"));
  const prodSectionHtml = renderSideSection({
    key: "productivity",
    title: "整理与效率",
    bodyHtml: prodNav,
    activeLabel: prodActiveLabel,
    collapsible: true,
  });

  // 3. 智能文件夹分组
  const savedSectionHtml = window.MailBeaconProductivity?.savedSidebar(
    S.savedViews,
    S.activeSavedView,
    { collapsed: hasOwn(S.ui?.collapsedSections, "saved") && !!S.ui.collapsedSections.saved }
  ) || "";

  // 4. 邮箱分组（所有账户模式）与 5. 文件夹分组（单账户支持真实嵌套树）
  const canCreateFolder = !!createFolderTargetAccount();
  const createFolderBtn = `<button type="button" class="icon-btn side-section-action" data-action="create-folder" title="新建文件夹" aria-label="新建文件夹"${canCreateFolder ? "" : " disabled"}>${icon("plus")}</button>`;
  let accountsSectionHtml = "";
  let foldersBodyHtml = "";
  let foldersActiveLabel = "";
  let foldersCollapsible = false;

  if (all) {
    const accountsBody = S.accounts.map((x) =>
      `<button class="nav-item account-nav" data-switch="${esc(x.id)}" title="${esc(accountNavTitle(x))}">${accountBadge(x, "sm")}<span class="label">${esc(accountAlias(x) || x.email)}</span>${accountStatusIconHtml(x.id)}${S.live[x.id]?.unread ? `<span class="count">${S.live[x.id].unread}</span>` : ""}</button>`).join("");
    accountsSectionHtml = renderSideSection({
      key: "accounts",
      title: "邮箱",
      bodyHtml: accountsBody,
      collapsible: true,
    });
  } else {
    const others = getAccountCustomFolders(S.acct);
    if (others.length > 0) {
      foldersCollapsible = true;
      const tree = buildFolderTree(others);
      const rendered = renderFolderTreeMarkup(tree, countFor);
      foldersBodyHtml = rendered.html;
      foldersActiveLabel = rendered.activeLabel;
    }
  }

  const foldersSectionHtml = all ? "" : renderSideSection({
    key: "folders",
    title: "文件夹",
    bodyHtml: foldersBodyHtml,
    activeLabel: foldersActiveLabel,
    collapsible: foldersCollapsible,
    headExtraHtml: createFolderBtn,
    headClass: "folder-label",
  });

  const sync = syncSummary();
  return `
    <div class="side-top" data-tauri-drag-region><button class="icon-btn" data-action="toggle-sidebar" title="收起侧栏" aria-label="收起侧栏" aria-pressed="false">${icon("sidebar")}</button></div>
    <div class="side-scroll">
      <button class="account-card" data-action="account-menu">${card}${icon("updown", "chev")}</button>
      <button class="compose-btn" data-action="compose">${icon("pen")}<span>写邮件</span><kbd class="compose-kbd" aria-hidden="true">${esc(primaryShortcut("N"))}</kbd></button>
      <button class="nav-item nav-search-trigger" data-action="search">${icon("search")}<span class="label">搜索邮件…</span><kbd class="nav-kbd" aria-hidden="true">${esc(primaryShortcut("F"))}</kbd></button>
      ${mailSectionHtml}
      ${prodSectionHtml}
      ${savedSectionHtml}
      ${accountsSectionHtml}
      ${foldersSectionHtml}
    </div>
    <div class="side-bottom">
      <div class="side-footer-links" role="toolbar" aria-label="快捷入口">
        <button class="side-footer-btn" type="button" data-action="contacts">通讯录</button>
        <button class="side-footer-btn" type="button" data-action="rules">收信规则</button>
        <button class="side-footer-btn" type="button" data-action="settings">设置</button>
        <button class="icon-btn side-shortcuts-btn" type="button" data-action="shortcuts" title="键盘快捷键 (?)" aria-label="键盘快捷键 (?)">${icon("help")}</button>
      </div>
      <div class="side-foot" data-sync-state="${esc(sync.cls || "ok")}" ${["error", "offline", "partial"].includes(sync.cls) ? 'role="button" tabindex="0" data-action="repair-account" aria-label="修复账户连接"' : ''} title="${esc(syncTooltipText(sync))}">
        <span class="dot ${sync.cls}"></span><span class="sync-text">${esc(sync.text)}</span>
      </div>
    </div>`;
}

function directChildByClass(el, cls) {
  if (!el) return null;
  if (el.children) {
    for (const child of el.children) {
      if (child?.classList?.contains?.(cls)) return child;
    }
  }
  return el.querySelector?.(`.${cls}`) || null;
}

function syncSidebarCollapseInert(sidebarEl) {
  if (!sidebarEl?.querySelectorAll) return;
  for (const sec of sidebarEl.querySelectorAll(".side-section") || []) {
    const collapsed = !!sec.classList?.contains?.("is-collapsed");
    const body = directChildByClass(sec, "side-section-body");
    if (body) {
      if ("inert" in body) body.inert = collapsed;
      if (collapsed) body.setAttribute?.("aria-hidden", "true");
    }
  }
  for (const node of sidebarEl.querySelectorAll(".folder-tree-node") || []) {
    const collapsed = !!node.classList?.contains?.("is-collapsed");
    const children = directChildByClass(node, "folder-children");
    if (children) {
      if ("inert" in children) children.inert = collapsed;
      if (collapsed) children.setAttribute?.("aria-hidden", "true");
    }
  }
}

function toggleSideSection(sectionKey, triggerEl = null) {
  if (!SIDEBAR_SECTION_KEYS.has(sectionKey)) return;
  if (!S.ui || typeof S.ui !== "object") S.ui = { listWidth: LIST_DEFAULT_W, collapsed: false, collapsedSections: Object.create(null), collapsedFolders: Object.create(null) };
  if (!S.ui.collapsedSections || typeof S.ui.collapsedSections !== "object") S.ui.collapsedSections = Object.create(null);
  const nextCollapsed = !(hasOwn(S.ui.collapsedSections, sectionKey) && S.ui.collapsedSections[sectionKey]);
  if (nextCollapsed) S.ui.collapsedSections[sectionKey] = true;
  else if (hasOwn(S.ui.collapsedSections, sectionKey)) delete S.ui.collapsedSections[sectionKey];
  saveUiPrefs();

  const sidebarEl = $("#sidebar");
  const btn = triggerEl || sidebarEl?.querySelector?.(`.side-section-toggle[data-section="${sectionKey}"]`);
  const secEl = btn?.closest?.(".side-section");
  const bodyEl = directChildByClass(secEl, "side-section-body");
  if (!secEl || !bodyEl || !secEl.classList) {
    renderSidebar();
    return;
  }

  secEl.classList.toggle("is-collapsed", nextCollapsed);
  btn.setAttribute("aria-expanded", String(!nextCollapsed));
  const title = btn.dataset?.sectionTitle || secEl.querySelector?.(".side-section-title")?.textContent || "";
  const activeName = secEl.classList.contains("has-active")
    ? (secEl.querySelector?.(".side-section-active-name")?.textContent || "")
    : "";
  const nextTitle = sideSectionToggleTitle(title, nextCollapsed, activeName);
  btn.title = nextTitle;
  btn.setAttribute("aria-label", nextTitle);
  if ("inert" in bodyEl) bodyEl.inert = nextCollapsed;
  if (nextCollapsed) bodyEl.setAttribute("aria-hidden", "true");
  else bodyEl.removeAttribute("aria-hidden");
  if (sidebarEl) sidebarEl._lastHtml = buildSidebarHtml();
}

function toggleFolderNode(nodeKey, triggerEl = null) {
  if (!S.acct || S.acct === "all" || FORBIDDEN_UI_KEYS.has(S.acct) || !nodeKey || FORBIDDEN_UI_KEYS.has(nodeKey)) return;
  if (!S.ui || typeof S.ui !== "object") S.ui = { listWidth: LIST_DEFAULT_W, collapsed: false, collapsedSections: Object.create(null), collapsedFolders: Object.create(null) };
  if (!S.ui.collapsedFolders || typeof S.ui.collapsedFolders !== "object") S.ui.collapsedFolders = Object.create(null);
  if (!hasOwn(S.ui.collapsedFolders, S.acct) || !S.ui.collapsedFolders[S.acct] || typeof S.ui.collapsedFolders[S.acct] !== "object") {
    S.ui.collapsedFolders[S.acct] = Object.create(null);
  }
  const acctMap = S.ui.collapsedFolders[S.acct];
  const nextCollapsed = !(hasOwn(acctMap, nodeKey) && acctMap[nodeKey]);
  if (nextCollapsed) acctMap[nodeKey] = true;
  else {
    if (hasOwn(acctMap, nodeKey)) delete acctMap[nodeKey];
    if (Object.keys(acctMap).length === 0) delete S.ui.collapsedFolders[S.acct];
  }
  saveUiPrefs();

  const sidebarEl = $("#sidebar");
  const nodeEl = triggerEl?.closest?.(".folder-tree-node")
    || [...(sidebarEl?.querySelectorAll?.(".folder-tree-node") || [])].find((el) => el.dataset?.folderNode === nodeKey);
  const childrenEl = directChildByClass(nodeEl, "folder-children");
  if (!nodeEl || !childrenEl || !nodeEl.classList) {
    renderSidebar();
    return;
  }

  nodeEl.classList.toggle("is-collapsed", nextCollapsed);
  const rowEl = directChildByClass(nodeEl, "folder-row");
  const toggleBtn = rowEl?.querySelector?.('[data-action="toggle-folder-node"]') || triggerEl;
  if (toggleBtn) {
    toggleBtn.setAttribute("aria-expanded", String(!nextCollapsed));
    if (toggleBtn.classList?.contains?.("folder-twist")) {
      const label = toggleBtn.dataset?.folderLabel || "";
      const tip = `${nextCollapsed ? "展开" : "收起"}「${label}」子文件夹`;
      toggleBtn.title = tip;
      toggleBtn.setAttribute("aria-label", tip);
    }
  }
  if (nodeEl.classList.contains("has-active-descendant")) {
    const labelTarget = rowEl?.querySelector?.(".folder-nav-item, .folder-virtual-toggle");
    const fullPath = labelTarget?.dataset?.folderFull || "";
    const activeDesc = nodeEl.dataset?.activeDescLabel || "";
    if (labelTarget && fullPath) {
      labelTarget.title = nextCollapsed && activeDesc ? `${fullPath}（当前：${activeDesc}）` : fullPath;
    }
  }
  if ("inert" in childrenEl) childrenEl.inert = nextCollapsed;
  if (nextCollapsed) childrenEl.setAttribute("aria-hidden", "true");
  else childrenEl.removeAttribute("aria-hidden");
  if (sidebarEl) sidebarEl._lastHtml = buildSidebarHtml();
}

function resolveNavSection({ acct = S.acct, folder = S.folder, savedViewId = S.activeSavedView } = {}) {
  if (savedViewId) return "saved";
  if (["__outbox", "__snoozed", "__reminders", "__attachments"].includes(folder)) return "productivity";
  if (folder === "INBOX" || window.MailBeaconViews?.isVirtual?.(folder)) return "mail";
  if (acct && acct !== "all") {
    const info = folderInfo(acct, folder);
    if (info) {
      if (["inbox", "drafts", "sent", "all", "archive", "junk", "trash"].includes(info.role)) return "mail";
      if (["important", "other"].includes(info.role)) return "folders";
    } else if (folder && !String(folder).startsWith("__")) {
      return "folders";
    }
  }
  return "mail";
}

function revealActiveNav({ acct = S.acct, folder = S.folder, savedViewId = S.activeSavedView } = {}) {
  let changed = false;
  const sec = resolveNavSection({ acct, folder, savedViewId });
  if (hasOwn(S.ui?.collapsedSections, sec) && S.ui.collapsedSections[sec]) {
    delete S.ui.collapsedSections[sec];
    changed = true;
  }
  if (sec === "folders" && acct && acct !== "all" && folder && hasOwn(S.ui?.collapsedFolders, acct) && S.ui.collapsedFolders[acct]) {
    const acctMap = S.ui.collapsedFolders[acct];
    const others = getAccountCustomFolders(acct);
    const tree = buildFolderTree(others);
    const ancestors = tree.ancestorMap.get(folder) || [];
    for (const ancKey of ancestors) {
      if (hasOwn(acctMap, ancKey) && acctMap[ancKey]) {
        delete acctMap[ancKey];
        changed = true;
      }
    }
    if (Object.keys(acctMap).length === 0) {
      delete S.ui.collapsedFolders[acct];
    }
  }
  if (changed) saveUiPrefs();
  return changed;
}

function handleSidebarTreeKey(e) {
  if ((e.key !== "ArrowLeft" && e.key !== "ArrowRight") || e.shiftKey) return false;
  if (!e.target?.closest?.("#sidebar")) return false;

  const secToggle = e.target.closest(".side-section-toggle");
  if (secToggle) {
    const expanded = secToggle.getAttribute("aria-expanded") === "true";
    if (e.key === "ArrowLeft" && expanded) {
      e.preventDefault();
      toggleSideSection(secToggle.dataset.section, secToggle);
      return true;
    }
    if (e.key === "ArrowRight" && !expanded) {
      e.preventDefault();
      toggleSideSection(secToggle.dataset.section, secToggle);
      return true;
    }
    return false;
  }

  const folderTrigger = e.target.closest(".folder-twist, .folder-nav-item, .folder-virtual-toggle");
  const nodeEl = folderTrigger?.closest?.(".folder-tree-node");
  if (!nodeEl) return false;

  const rowEl = directChildByClass(nodeEl, "folder-row");
  const toggleBtn = rowEl?.querySelector?.('[data-action="toggle-folder-node"]');
  const hasChildren = !!toggleBtn;
  const isCollapsed = nodeEl.classList.contains("is-collapsed");

  if (e.key === "ArrowRight") {
    if (hasChildren && isCollapsed) {
      e.preventDefault();
      toggleFolderNode(toggleBtn.dataset.folderNode, toggleBtn);
      return true;
    }
    if (hasChildren && !isCollapsed) {
      const childrenWrap = directChildByClass(nodeEl, "folder-children");
      const firstChild = childrenWrap?.querySelector?.(".folder-tree-node");
      const firstRow = directChildByClass(firstChild, "folder-row");
      const target = firstRow?.querySelector?.(".folder-nav-item, .folder-virtual-toggle") || firstRow?.querySelector?.(".folder-twist");
      if (target) {
        e.preventDefault();
        target.focus();
        return true;
      }
    }
    return false;
  }

  if (e.key === "ArrowLeft") {
    if (hasChildren && !isCollapsed) {
      e.preventDefault();
      toggleFolderNode(toggleBtn.dataset.folderNode, toggleBtn);
      return true;
    }
    const parentNode = nodeEl.parentElement?.closest?.(".folder-tree-node");
    if (parentNode) {
      const parentRow = directChildByClass(parentNode, "folder-row");
      const target = parentRow?.querySelector?.(".folder-nav-item, .folder-virtual-toggle") || parentRow?.querySelector?.(".folder-twist");
      if (target) {
        e.preventDefault();
        target.focus();
        return true;
      }
    }
    return false;
  }
  return false;
}

function renderSidebar() {
  if (isWindowSuspended()) {
    suspendDirty.render = true;
    return;
  }
  syncNativeMenu();
  const sidebarEl = $("#sidebar");
  if (!sidebarEl) return;
  const sidebarHtml = buildSidebarHtml();
  const hasSidebarDom = typeof sidebarEl.childElementCount === "number" ? sidebarEl.childElementCount > 0 : !!sidebarEl.innerHTML;
  if (sidebarEl._lastHtml === sidebarHtml && hasSidebarDom) return;
  const prevSideScroll = sidebarEl.querySelector?.(".side-scroll")?.scrollTop || 0;
  sidebarEl._lastHtml = sidebarHtml;
  sidebarEl.innerHTML = sidebarHtml;
  syncSidebarCollapseInert(sidebarEl);
  const nextSideScroll = sidebarEl.querySelector?.(".side-scroll");
  if (nextSideScroll && prevSideScroll > 0) nextSideScroll.scrollTop = prevSideScroll;
  syncDrawerA11y();
}

function singleAccountListStatusMarkup() {
  if (!S.acct || S.acct === "all" || !account(S.acct)) return "";
  const l = S.live[S.acct];
  if (!l || !["error", "offline"].includes(l.state)) return "";
  const detail = String(l.detail || "").trim();
  if (l.state === "error") {
    return `<div class="list-note err account-list-status" role="status"><span>当前邮箱登录失败${detail ? `：${esc(detail)}` : ""}</span><button class="link" type="button" data-action="repair-account" data-account-id="${esc(S.acct)}">连接设置</button></div>`;
  }
  return `<div class="list-note warn account-list-status" role="status"><span>当前邮箱未连接${detail ? `（${esc(detail)}）` : ""}，正在后台重连</span><button class="link" type="button" data-action="repair-account" data-account-id="${esc(S.acct)}">连接设置</button></div>`;
}

/** 列表顶部的筛选：全部、未读、红旗、附件、@我（只在已加载的邮件里筛选）。 */
function filterBar() {
  return `<div class="filter-bar" role="toolbar" aria-label="筛选">${window.MailBeaconViews.FILTERS.map((f) =>
    `<button class="filter-chip ${S.filter === f.key ? "on" : ""}" data-action="filter" data-filter="${f.key}" aria-pressed="${S.filter === f.key}">${f.label}</button>`).join("")}</div>`;
}

function folderTitle() {
  if (S.activeSavedView) return S.savedViews.find(v=>v.id===S.activeSavedView)?.name || "智能文件夹";
  if (["__snoozed","__reminders","__attachments"].includes(S.folder)) return ({__snoozed:"稍后处理",__reminders:"跟进提醒",__attachments:"附件"})[S.folder];
  if (S.folder === "INBOX") return S.acct === "all" ? "所有收件箱" : "收件箱";
  if (window.MailBeaconViews.isVirtual(S.folder)) return window.MailBeaconViews.label(S.folder);
  if (S.folder === "__outbox") return "定时发送";
  return folderInfo(S.acct, S.folder)?.name || S.folder;
}

// ---------------------------------------------------------------------------
// 布局：列表宽度可拖动，侧栏可收起（收起后鼠标移到左边缘临时呼出）
// ---------------------------------------------------------------------------
const UI_STORE = "mp.ui";
const LIST_MIN_W = 280;
const LIST_MAX_W = 600;
const LIST_DEFAULT_W = 400;

function clampListWidth(width, collapsed = S.ui?.collapsed) {
  const sideW = collapsed ? 0 : 252;
  const availMax = Math.max(LIST_MIN_W, (window.innerWidth || 1200) - sideW - 460);
  const max = Math.min(LIST_MAX_W, availMax);
  return Math.round(Math.max(LIST_MIN_W, Math.min(Number(width) || LIST_DEFAULT_W, max)));
}

function loadUiPrefs() {
  try {
    const saved = JSON.parse(localStorage.getItem(UI_STORE) || "{}");
    return {
      listWidth: Math.round(Math.max(LIST_MIN_W, Math.min(LIST_MAX_W, Number(saved.listWidth) || LIST_DEFAULT_W))),
      collapsed: !!saved.collapsed,
      collapsedSections: sanitizeCollapsedSections(saved.collapsedSections),
      collapsedFolders: sanitizeCollapsedFolders(saved.collapsedFolders),
    };
  } catch {
    return { listWidth: LIST_DEFAULT_W, collapsed: false, collapsedSections: Object.create(null), collapsedFolders: Object.create(null) };
  }
}

function saveUiPrefs() {
  try {
    localStorage.setItem(UI_STORE, JSON.stringify({
      listWidth: S.ui.listWidth,
      collapsed: S.ui.collapsed,
      collapsedSections: sanitizeCollapsedSections(S.ui?.collapsedSections),
      collapsedFolders: sanitizeCollapsedFolders(S.ui?.collapsedFolders),
    }));
  } catch {}
}

/** 把宽度和收起状态应用到三栏网格上。 */
function isDrawerViewport() {
  return typeof window !== "undefined" && Number(window.innerWidth) > 0 && window.innerWidth <= 840;
}

function isDrawerOpen() {
  return !!document.querySelector(".app")?.classList?.contains("drawer-open");
}

function mobileDrawerButtonHtml() {
  return `<button class="icon-btn mobile-menu-btn" type="button" data-action="toggle-drawer" title="导航菜单" aria-label="打开导航菜单" aria-controls="sidebar" aria-expanded="${isDrawerOpen() ? "true" : "false"}">${icon("sidebar")}</button>`;
}

function syncDrawerA11y() {
  const drawerMode = isDrawerViewport();
  const open = drawerMode && isDrawerOpen();
  const sidebar = $("#sidebar");
  if (sidebar && "inert" in sidebar) sidebar.inert = drawerMode && !open;
  for (const selector of ["#list", "#reader", "#compose-host", "#compose-dock", "#app-menu"]) {
    const background = $(selector);
    if (background && "inert" in background) background.inert = open;
  }
  const sideToggle = typeof sidebar?.querySelector === "function" ? sidebar.querySelector('[data-action="toggle-sidebar"]') : null;
  if (sideToggle?.setAttribute) {
    sideToggle.setAttribute("aria-label", drawerMode ? "关闭导航菜单" : "收起侧栏");
    sideToggle.setAttribute("title", drawerMode ? "关闭导航菜单" : "收起侧栏");
    sideToggle.setAttribute("aria-pressed", drawerMode ? String(open) : "false");
  }
  for (const trigger of document.querySelectorAll?.('[data-action="toggle-drawer"]') || []) {
    trigger?.setAttribute?.("aria-expanded", String(open));
  }
}

function setDrawerOpen(open, { restoreFocus = false } = {}) {
  const app = document.querySelector(".app");
  if (!app?.classList) return;
  const wasOpen = app.classList.contains("drawer-open");
  const next = !!open && isDrawerViewport();
  app.classList.toggle("drawer-open", next);
  document.body?.classList?.toggle("drawer-open", next);
  syncDrawerA11y();
  if (wasOpen !== next) syncNativeMenu();
  if (next && !wasOpen) {
    $('#sidebar [data-action="toggle-sidebar"]')?.focus?.();
  } else if (!next && wasOpen && restoreFocus) {
    $('[data-action="toggle-drawer"]')?.focus?.();
  }
}

function applyLayout() {
  const app = document.querySelector(".app");
  if (!app) return;
  const listW = `${clampListWidth(S.ui.listWidth)}px`;
  app.style.setProperty("--list-w", listW);
  document.documentElement?.style?.setProperty("--list-w", listW);
  app.classList.toggle("rail-collapsed", S.ui.collapsed);
  if (!S.ui.collapsed) app.classList.remove("rail-peek");
  if (!isDrawerViewport()) setDrawerOpen(false);
  else syncDrawerA11y();
  document.body.classList.toggle("rail-collapsed", !!S.ui.collapsed);
  updateDockedReplyPad();
}

function setRailPeek(on) {
  if (!S.ui.collapsed) return;
  document.querySelector(".app")?.classList.toggle("rail-peek", !!on);
}

function toggleSidebar() {
  if (isDrawerViewport()) {
    const next = !isDrawerOpen();
    setDrawerOpen(next, { restoreFocus: !next });
    return;
  }
  S.ui.collapsed = !S.ui.collapsed;
  applyLayout();
  saveUiPrefs();
  renderList();
}

/** 拖动列表右边缘调整宽度；双击恢复默认。 */
function startListResize(e) {
  if (e.button != null && e.button !== 0) return;
  // 有弹层（设置、收信规则等）盖在上面时，不能去拖被遮住的列表分隔条
  if ($("#overlay")?.childElementCount) return;
  e.preventDefault();
  const handle = e.currentTarget;
  const pointerId = e.pointerId;
  const startX = e.clientX;
  const startWidth = clampListWidth(S.ui.listWidth);
  handle.classList.add("dragging");
  document.body.classList.add("resizing-list");
  try { if (pointerId != null) handle.setPointerCapture?.(pointerId); } catch {}
  let resizeRaf = 0;
  let pendingWidth = startWidth;
  let done = false;
  const flushResize = () => {
    resizeRaf = 0;
    S.ui.listWidth = pendingWidth;
    applyLayout();
  };
  const move = (ev) => {
    if (done) return;
    pendingWidth = clampListWidth(startWidth + ev.clientX - startX);
    if (typeof requestAnimationFrame === "function") {
      if (!resizeRaf) resizeRaf = requestAnimationFrame(flushResize);
    } else {
      flushResize();
    }
  };
  const up = () => {
    if (done) return;
    done = true;
    if (resizeRaf) {
      if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(resizeRaf);
      flushResize();
    }
    handle.classList.remove("dragging");
    document.body.classList.remove("resizing-list");
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", up);
    window.removeEventListener("blur", up);
    handle.removeEventListener("lostpointercapture", up);
    try { if (pointerId != null && handle.hasPointerCapture?.(pointerId)) handle.releasePointerCapture?.(pointerId); } catch {}
    saveUiPrefs();
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", up);
  window.addEventListener("blur", up);
  handle.addEventListener("lostpointercapture", up);
}

function resetListWidth() {
  S.ui.listWidth = LIST_DEFAULT_W;
  applyLayout();
  saveUiPrefs();
}

/** 列表里的一行（会话模式下是一整个会话）。 */
function flagProgressLabel(pending) {
  if (!pending) return "";
  return pending.action === "flagged" ? (pending.value ? "正在加星标…" : "正在取消星标…")
    : (pending.value ? "正在标为已读…" : "正在标为未读…");
}

function searchText(text) {
  return window.MailBeaconSearch?.highlightText(text, searchActive() ? S.query : "") ?? esc(text);
}

function rowActionsModel(m, g, unread, flagged = !!g?.flagged, pendingFlag = null) {
  if (S.batchMode || !m || m.folder === "__outbox" || m.folder === "__local_drafts") return [];
  const role = folderInfo(m.accountId, m.folder)?.role || (m.folder === "INBOX" ? "inbox" : "other");
  const moving = S.moving.has(messageKey(m)) && !pendingFlag;
  if (moving) return [];
  const busy = Boolean(pendingFlag);
  const readOnly = localReadOnly(m);
  // 预热/本地缓存正文在毫秒级联网校验期间保持按钮数量与宽度稳定，避免 4→2→4 跳动；仍通过 aria-disabled 禁止并发移动。
  const transientSyncing = !m.localOnly && isSel(m) && !!S.msg?.localOnly && !!S.msg?.syncing;
  const hardReadOnly = readOnly && !transientSyncing;
  const moveBusy = busy || transientSyncing;
  const canArchive = !hardReadOnly && !!(folderByRole(m.accountId, "archive") || folderByRole(m.accountId, "all")) && role !== "archive" && role !== "all";
  const canTrash = !hardReadOnly && role !== "trash" && role !== "local-drafts" && !!folderByRole(m.accountId, "trash");
  const canFlag = account(m.accountId)?.receiveProtocol !== "pop3";
  const actions = [];
  if (canArchive) actions.push({ action: "archive", title: "归档", iconName: "archive", busy: moveBusy, syncing: !busy && transientSyncing });
  if (canTrash) actions.push({ action: "trash", title: "删除", iconName: "trash", busy: moveBusy, syncing: !busy && transientSyncing });
  actions.push({
    action: "toggle-seen",
    targetKey: "rowTargetSeen",
    targetAttr: "data-row-target-seen",
    targetVal: unread ? "1" : "0",
    title: unread ? "标为已读" : "标为未读",
    iconName: unread ? "mail" : "unread",
    busy,
  });
  if (canFlag) {
    actions.push({
      action: "toggle-flagged",
      targetKey: "rowTargetFlagged",
      targetAttr: "data-row-target-flagged",
      targetVal: flagged ? "0" : "1",
      title: flagged ? "取消星标" : "加星标",
      iconName: "star",
      on: !!flagged,
      busy,
    });
  }
  return actions;
}

function rowActionButtonsHtml(actions) {
  return actions.map((a) => `<span class="row-action-btn${a.on ? " on" : ""}" role="button" data-row-action="${a.action}"${a.targetAttr ? ` ${a.targetAttr}="${a.targetVal}"` : ""}${a.busy ? ' aria-disabled="true"' : ""}${a.syncing ? ' data-row-syncing="1"' : ""} title="${a.title}" aria-label="${a.title}">${icon(a.iconName)}</span>`).join("");
}

function rowActionsHtml(m, g, unread, flagged = !!g?.flagged, pendingFlag = null) {
  const actions = rowActionsModel(m, g, unread, flagged, pendingFlag);
  return actions.length ? `<span class="row-actions" role="group" aria-label="邮件快捷操作">${rowActionButtonsHtml(actions)}</span>` : "";
}

function rowDateInnerHtml(m, g, { snooze, pendingFlag, displayFlagged, multi, rowAcct }) {
  return `${snooze ? `<span class="snooze-badge" title="稍后处理：${esc(fmtDate(snooze.dueAt,true))}" aria-label="稍后处理：${esc(fmtDate(snooze.dueAt,true))}">◷ ${esc(fmtDate(snooze.dueAt))}</span>` : ""}${pendingFlag ? `<span class="flag-saving" role="status" aria-label="${flagProgressLabel(pendingFlag)}" title="${flagProgressLabel(pendingFlag)}">${icon("refresh")}</span>` : ""}${displayFlagged ? icon("star", "star") : ""}${g.attachment ? icon("clip") : ""}${multi ? `<span class="acct-tag" title="${esc(accountTagTitle(rowAcct))}"><span class="acct-dot" style="background:${accountColor(rowAcct)}"></span><span class="acct-tag-text">${esc(accountShortLabel(rowAcct))}</span></span>` : ""}${esc(fmtDate(m.date))}`;
}

function rowViewModel(g, grouped, multi) {
  const m = g.latest;
  const sentView = S.folder !== "INBOX" && ["sent", "outbox"].includes(folderInfo(m.accountId, m.folder)?.role || (m.folder === "__outbox" ? "outbox" : ""));
  const who = sentView ? (m.to ? `发给 ${m.to}` : "(无收件人)")
    : g.count > 1 ? (g.participants.length > 3 ? `${g.participants.slice(0, 3).join("、")} 等` : g.participants.join("、"))
    : (m.fromName || m.fromAddr || "(未知发件人)");
  const prev = S.previews.get(messagePreviewKey(m)) || "";
  const unread = g.unread > 0;
  const sel = !S.batchMode && (grouped ? groupSelected(g) : isSel(m));
  const checked = MS().state(g, S.batch);
  const snooze = window.MailBeaconProductivity?.snoozeFor(m, S.mailReminders);
  const pendingFlag = (g.items || [m]).map(item => S.flagOperations.get(MS().key(item))).find(Boolean);
  const displayUnread = pendingFlag?.action === "seen" ? !pendingFlag.value : unread;
  const displayFlagged = pendingFlag?.action === "flagged" ? !!pendingFlag.value : !!g.flagged;
  const isMoving = S.moving.has(messageKey(m)) && !pendingFlag;
  const rowAcct = multi ? account(m.accountId) : null;
  const subject = m.subject || "(无主题)";
  const query = searchActive() ? S.query : "";
  return {
    m, g, who, subject, prev, query, unread, sel, checked, snooze, pendingFlag,
    displayUnread, displayFlagged, isMoving, multi, rowAcct,
  };
}

function rowHtml(g, grouped, multi) {
  const vm = rowViewModel(g, grouped, multi);
  const { m, who, subject, prev, sel, checked, pendingFlag, displayUnread, displayFlagged, isMoving } = vm;
  return `<div class="mail-row ${S.batchMode?"selectable":""} ${checked!=="none"?"batch-selected":""} ${isMoving?"is-moving":""}">${S.batchMode ? `<button class="mail-checkbox" role="checkbox" aria-checked="${checked==="mixed"?"mixed":checked==="all"}" aria-label="选择 ${esc(subject)}" data-select-mail="${esc(MS().key(m))}">${checked==="all"?icon("check"):checked==="mixed"?icon("minus"):""}</button>` : ""}<button class="row ${displayUnread ? "unread" : ""} ${sel ? "sel" : ""}" data-open="${esc(m.accountId)}|${m.uid}|${esc(m.folder)}"${S.batchMode ? ` aria-pressed="${checked!=="none"}"` : ""}${g.count > 1 ? ` aria-label="${esc(`${who}，${subject}，会话共 ${g.count} 封${displayUnread ? `，${g.unread} 封未读` : ""}`)}"` : ""}>
    ${displayUnread ? '<span class="unread-dot"></span>' : ""}
    <div class="l1"><span class="from">${searchText(who)}</span>${g.count > 1 ? `<span class="thread-count" aria-hidden="true">${g.count}</span>` : ""}<span class="date">${rowDateInnerHtml(m, g, vm)}</span></div>
    <div class="l2"><span class="subj">${searchText(subject)}</span><span class="prev">${searchText(prev)}</span></div>${rowActionsHtml(m, g, displayUnread, displayFlagged, pendingFlag)}
  </button></div>`;
}

function hasRenderedDom(el) {
  if (!el) return false;
  if (typeof el.nodeType === "number") return !!(el.firstElementChild || el.childElementCount > 0);
  return !!(el.firstElementChild || el.childElementCount > 0 || el.innerHTML);
}

function computeListRowMeta(units, start, end, grouped, multi) {
  const rowSigs = [];
  const dateSigs = [];
  const hasBatch = S.batchMode || S.batch.size > 0;
  const hasReminders = Array.isArray(S.mailReminders) && S.mailReminders.length > 0;
  const hasFlagOps = S.flagOperations.size > 0;
  const hasMoving = S.moving.size > 0;
  const sentFolder = S.folder !== "INBOX";
  for (let i = start; i < end; i++) {
    const g = units[i];
    if (!g) continue;
    const m = g.latest;
    const mk = messageKey(m);
    const prev = S.previews.get(messagePreviewKey(m)) || "";
    const sel = !S.batchMode && (grouped ? groupSelected(g) : isSel(m));
    const checked = hasBatch ? MS().state(g, S.batch) : "";
    const snooze = hasReminders ? window.MailBeaconProductivity?.snoozeFor(m, S.mailReminders) : null;
    const pendingFlag = hasFlagOps ? (g.items || [m]).map(item => S.flagOperations.get(MS().key(item))).find(Boolean) : null;
    const displayFlagged = pendingFlag?.action === "flagged" ? !!pendingFlag.value : !!g.flagged;
    const isMoving = hasMoving && S.moving.has(mk) && !pendingFlag;
    const readOnly = localReadOnly(m);
    const transientSyncing = !m.localOnly && isSel(m) && !!S.msg?.localOnly && !!S.msg?.syncing;
    const role = folderInfo(m.accountId, m.folder)?.role || (m.folder === "INBOX" ? "inbox" : m.folder === "__outbox" ? "outbox" : "");
    const sentView = sentFolder && (role === "sent" || role === "outbox");
    const who = sentView ? (m.to || "") : g.count > 1 ? g.participants.slice(0, 4).join("\x1f") : (m.fromName || m.fromAddr || "");
    const dateText = fmtDate(m.date);
    const rowAcct = multi ? account(m.accountId) : null;
    const dateSig = [
      snooze ? `${snooze.dueAt}:${fmtDate(snooze.dueAt, true)}:${fmtDate(snooze.dueAt)}` : "",
      pendingFlag ? `${pendingFlag.action}:${pendingFlag.value}` : "",
      displayFlagged ? 1 : 0,
      g.attachment ? 1 : 0,
      multi ? `${rowAcct?.id || ""}:${rowAcct?.email || ""}:${accountAlias(rowAcct)}:${accountColor(rowAcct)}:${accountShortLabel(rowAcct)}` : "",
      dateText,
    ].join("\x1f");
    dateSigs.push(dateSig);
    rowSigs.push(
      `${m.accountId}\x1f${m.folder}\x1f${m.uid}\x1f${m.receiveEpoch ?? 1}\x1f${m.uidValidity ?? 0}`
      + `\x1f${g.count}\x1f${g.unread}\x1f${g.flagged ? 1 : 0}\x1f${g.attachment ? 1 : 0}`
      + `\x1f${sel ? 1 : 0}\x1f${checked}\x1f${isMoving ? 1 : 0}\x1f${readOnly ? 1 : 0}\x1f${transientSyncing ? 1 : 0}`
      + `\x1f${pendingFlag ? `${pendingFlag.action}:${pendingFlag.value}` : ""}`
      + `\x1f${snooze ? snooze.dueAt : ""}`
      + `\x1f${who}\x1f${m.subject || ""}\x1f${m.date || 0}\x1f${dateSig}\x1f${prev}`,
    );
  }
  return { rowSigs, dateSigs };
}

function computeListWindowSig(units, start, end, grouped, multi, rowSigs = null) {
  const sigs = rowSigs || computeListRowMeta(units, start, end, grouped, multi).rowSigs;
  return [`${units.length}|${start}|${end}|${grouped ? 1 : 0}|${multi ? 1 : 0}`, ...sigs].join("\x1e");
}

function stampListRowSigs(rowContainer, rowSigs, dateSigs) {
  if (!rowContainer || !rowContainer.children || typeof rowContainer.children.length !== "number") return;
  let idx = 0;
  for (let i = 0; i < rowContainer.children.length && idx < rowSigs.length; i++) {
    const child = rowContainer.children[i];
    if (!child?.classList?.contains?.("mail-row")) continue;
    child._rowSig = rowSigs[idx];
    child._dateSig = dateSigs[idx];
    idx++;
  }
}

function patchRowText(el, rawText, query) {
  if (!el) return;
  if (!query) {
    if (el.textContent !== rawText) el.textContent = rawText;
    return;
  }
  const nextHtml = searchText(rawText);
  if (el._searchHtml !== nextHtml) {
    el.innerHTML = nextHtml;
    el._searchHtml = nextHtml;
  }
}

function patchRowActions(rowBtn, actions) {
  const actionsEl = rowBtn.querySelector(".row-actions");
  if (!actions.length) {
    actionsEl?.remove?.();
    return;
  }
  if (!actionsEl) {
    rowBtn.insertAdjacentHTML("beforeend", `<span class="row-actions" role="group" aria-label="邮件快捷操作">${rowActionButtonsHtml(actions)}</span>`);
    return;
  }
  const existingBtns = actionsEl.children ? [...actionsEl.children] : [];
  const sameLayout = existingBtns.length === actions.length
    && existingBtns.every((btn, i) => btn.dataset?.rowAction === actions[i].action);
  if (!sameLayout) {
    actionsEl.innerHTML = rowActionButtonsHtml(actions);
    return;
  }
  for (let i = 0; i < actions.length; i++) {
    const btn = existingBtns[i];
    const a = actions[i];
    btn.classList.toggle("on", !!a.on);
    if (a.busy) {
      if (btn.getAttribute("aria-disabled") !== "true") btn.setAttribute("aria-disabled", "true");
    } else if (btn.getAttribute("aria-disabled") != null) {
      btn.removeAttribute("aria-disabled");
    }
    if (a.syncing) {
      if (btn.dataset.rowSyncing !== "1") btn.dataset.rowSyncing = "1";
    } else if (btn.dataset.rowSyncing !== undefined) {
      delete btn.dataset.rowSyncing;
    }
    const prevIcon = btn._iconName || (a.action === "toggle-seen"
      ? (btn.dataset?.rowTargetSeen === "1" ? "mail" : "unread")
      : a.iconName);
    if (a.targetKey && btn.dataset[a.targetKey] !== a.targetVal) {
      btn.dataset[a.targetKey] = a.targetVal;
    }
    if (btn.getAttribute("title") !== a.title) btn.setAttribute("title", a.title);
    if (btn.getAttribute("aria-label") !== a.title) btn.setAttribute("aria-label", a.title);
    if (prevIcon !== a.iconName) {
      btn.innerHTML = icon(a.iconName);
    }
    btn._iconName = a.iconName;
  }
}

function patchMailRow(mailRowEl, rowBtn, g, grouped, multi, rowSig, dateSig) {
  const vm = rowViewModel(g, grouped, multi);
  const { m, who, subject, prev, query, sel, checked, pendingFlag, displayUnread, displayFlagged, isMoving } = vm;
  mailRowEl.classList.toggle("is-moving", isMoving);
  mailRowEl.classList.toggle("batch-selected", checked !== "none");
  rowBtn.classList.toggle("unread", displayUnread);
  rowBtn.classList.toggle("sel", sel);
  if (g.count > 1) {
    const label = `${who}，${subject}，会话共 ${g.count} 封${displayUnread ? `，${g.unread} 封未读` : ""}`;
    if (rowBtn.getAttribute("aria-label") !== label) rowBtn.setAttribute("aria-label", label);
  } else if (rowBtn.getAttribute("aria-label") != null) {
    rowBtn.removeAttribute("aria-label");
  }
  const dot = rowBtn.querySelector(".unread-dot");
  if (displayUnread && !dot) {
    const nextDot = document.createElement("span");
    nextDot.className = "unread-dot";
    rowBtn.insertBefore(nextDot, rowBtn.firstChild);
  } else if (!displayUnread && dot) {
    dot.remove();
  }
  const l1 = rowBtn.querySelector(".l1");
  const fromEl = l1.querySelector(".from");
  const dateEl = l1.querySelector(".date");
  patchRowText(fromEl, who, query);
  let countEl = l1.querySelector(".thread-count");
  if (g.count > 1) {
    if (!countEl) {
      countEl = document.createElement("span");
      countEl.className = "thread-count";
      countEl.setAttribute("aria-hidden", "true");
      l1.insertBefore(countEl, dateEl);
    }
    const countText = String(g.count);
    if (countEl.textContent !== countText) countEl.textContent = countText;
  } else if (countEl) {
    countEl.remove();
  }
  if (mailRowEl._dateSig !== dateSig) {
    dateEl.innerHTML = rowDateInnerHtml(m, g, vm);
    mailRowEl._dateSig = dateSig;
  }
  const l2 = rowBtn.querySelector(".l2");
  patchRowText(l2.querySelector(".subj"), subject, query);
  patchRowText(l2.querySelector(".prev"), prev, query);
  patchRowActions(rowBtn, rowActionsModel(m, g, displayUnread, displayFlagged, pendingFlag));
  mailRowEl._rowSig = rowSig;
}

function tryPatchListInPlace(list, oldRows, {
  units, winStart, winEnd, grouped, multi, virtual, emptyMode,
  structHeadSig, headSig, fullSig, unreadMeta, scrollMoved, searchHead, coverageHtml,
  nextListKeys, scope, rowMeta,
  isSearchActive, loading, localLoading, incomplete, listError, canMore, hasMoreSaved,
}) {
  if (!hasRenderedDom(list) || !units || !units.length || emptyMode || S.batchMode || scrollMoved) return false;
  if (list._renderStructHeadSig !== structHeadSig || list._renderVirtual !== virtual) return false;
  if (S.searching && !searchHead) return false;
  if (!oldRows || oldRows.nodeType !== 1 || typeof oldRows.querySelectorAll !== "function" || !oldRows.classList) return false;
  if (typeof document.createElement !== "function") return false;
  let rowContainer = oldRows;
  if (virtual) {
    if (!listWindow || listWindow.rowsEl !== oldRows || listWindow.start !== winStart || listWindow.end !== winEnd) return false;
    rowContainer = oldRows.querySelector?.(".rows-window");
    if (!rowContainer || rowContainer.nodeType !== 1) return false;
  }
  if (!rowContainer.children || typeof rowContainer.children.length !== "number") return false;
  const visibleCount = winEnd - winStart;
  if (visibleCount <= 0 || !rowMeta || rowMeta.rowSigs.length !== visibleCount) return false;
  const existingMailRows = [];
  for (let i = 0; i < rowContainer.children.length; i++) {
    const child = rowContainer.children[i];
    if (child?.classList?.contains?.("mail-row")) existingMailRows.push(child);
  }
  if (existingMailRows.length !== visibleCount) return false;
  const rowBtns = new Array(visibleCount);
  for (let i = 0; i < visibleCount; i++) {
    const mailRowEl = existingMailRows[i];
    const g = units[winStart + i];
    const m = g?.latest;
    if (!m || !mailRowEl.classList?.toggle || typeof mailRowEl.querySelector !== "function") return false;
    const rowBtn = mailRowEl.querySelector(".row[data-open]");
    const expectedOpen = `${m.accountId}|${m.uid}|${m.folder}`;
    if (!rowBtn || rowBtn.dataset?.open !== expectedOpen || !rowBtn.classList?.toggle) return false;
    if (typeof rowBtn.getAttribute !== "function" || typeof rowBtn.setAttribute !== "function"
      || typeof rowBtn.removeAttribute !== "function" || typeof rowBtn.insertBefore !== "function") return false;
    const l1 = rowBtn.querySelector(".l1");
    const l2 = rowBtn.querySelector(".l2");
    if (!l1?.querySelector(".from") || !l1?.querySelector(".date") || !l2?.querySelector(".subj") || !l2?.querySelector(".prev")) return false;
    rowBtns[i] = rowBtn;
  }
  const moreBtn = canMore ? $('.list-more[data-action="more"]', oldRows) : null;
  if (canMore && !moreBtn) return false;
  const savedMoreBtn = !isSearchActive && hasMoreSaved ? $('.list-more[data-action="saved-more"]', oldRows) : null;
  if (!isSearchActive && hasMoreSaved && !savedMoreBtn) return false;
  const retryHistoryBtn = !isSearchActive && incomplete ? $('.list-more[data-action="retry-history"]', oldRows) : null;
  if (!isSearchActive && incomplete && !retryHistoryBtn) return false;
  if (coverageHtml && list._renderHeadSig !== headSig) {
    const note = $(".search-coverage", list);
    if (!note) return false;
    if (note.outerHTML !== coverageHtml) note.outerHTML = coverageHtml;
  }
  if (!S.searching) {
    const titleWrap = $(".list-head-title", list);
    if (titleWrap && typeof titleWrap.appendChild === "function") {
      let metaEl = $(".list-unread-meta", titleWrap);
      if (unreadMeta) {
        if (!metaEl) {
          metaEl = document.createElement("span");
          metaEl.className = "list-unread-meta";
          titleWrap.appendChild(metaEl);
        }
        if (metaEl.textContent !== unreadMeta) metaEl.textContent = unreadMeta;
      } else if (metaEl) {
        metaEl.remove();
      }
    }
    const checkBtn = $('[data-action="check-mail"]', list);
    if (checkBtn) {
      checkBtn.classList?.toggle?.("spin", !!S.checking);
      checkBtn.disabled = !!S.checking;
    }
  }
  if (moreBtn) {
    const text = loading ? "正在加载…" : "加载更早的邮件";
    if (moreBtn.textContent !== text) moreBtn.textContent = text;
  }
  if (savedMoreBtn) {
    savedMoreBtn.disabled = !!localLoading;
    const text = localLoading ? "正在读取本地邮件…" : "加载更早的邮件";
    if (savedMoreBtn.textContent !== text) savedMoreBtn.textContent = text;
  }
  if (retryHistoryBtn) {
    retryHistoryBtn.disabled = !!(loading && !listError);
    const text = listError ? "历史同步失败，点击重试" : loading ? "正在后台核对邮件，本地邮件可继续浏览…" : "历史尚未同步完整，点击继续同步";
    if (retryHistoryBtn.textContent !== text) retryHistoryBtn.textContent = text;
  }
  for (let i = 0; i < visibleCount; i++) {
    const mailRowEl = existingMailRows[i];
    const nextSig = rowMeta.rowSigs[i];
    if (mailRowEl._rowSig === nextSig) continue;
    patchMailRow(mailRowEl, rowBtns[i], units[winStart + i], grouped, multi, nextSig, rowMeta.dateSigs[i]);
  }
  list._renderSig = fullSig;
  list._renderHeadSig = headSig;
  list._renderStructHeadSig = structHeadSig;
  list._renderVirtual = virtual;
  renderedListKeys = nextListKeys;
  renderedListScope = scope;
  if (virtual && listWindow) {
    listWindow.units = units;
    listWindow.grouped = grouped;
    listWindow.multi = multi;
  }
  if (document.activeElement === oldRows && !S.batchMode) {
    $(".row.sel", list)?.focus?.({ preventScroll: true });
  }
  return true;
}

function renderList() {
  if (isWindowSuspended()) {
    suspendDirty.render = true;
    return;
  }
  return withRenderListCache(() => {
  if (typeof batchDrag !== "undefined" && batchDrag) { deferredListRender = true; return; }
  const list = $("#list");
  const isSearchActive = searchActive();
  const scoped = isSearchActive && S.results.get("__search");
  const searchPending = !!scoped?.pending;
  // Keep progress accessible outside the inert provisional rows.
  if (searchPending) list?.setAttribute?.("aria-busy", "true");
  else list?.removeAttribute?.("aria-busy");
  if (renderProductivityList()) {
    listWindow = null;
    if (list) { list._renderSig = ""; list._renderHeadSig = ""; list._renderStructHeadSig = ""; list._renderVirtual = false; }
    return;
  }
  reconcileBatchScope();
  syncNativeMenu();
  if (!list) return;
  const matches = currentList();
  const items = searchPending ? dedupeLogicalMessages(scoped.items, S.folder) : matches;
  const k = key(S.acct, S.folder);
  const loading = S.acct === "all" ? S.accounts.some((a) => S.loading.has(key(a.id, S.folder))) : S.loading.has(k);
  const listKeys = (S.acct === "all" ? S.accounts.map(a => a.id) : [S.acct]).map(id => key(id, S.folder));
  const snapshots = listKeys.map(k => S.localSnapshots.get(k)).filter(Boolean);
  const localLoading = listKeys.some(k => S.localLoading.has(k));
  const incomplete = snapshots.some(page => !page.headersComplete);
  const listError = listKeys.map(k => S.listErrors.get(k)).find(Boolean);
  const waitingInbox = S.folder === "INBOX" && (S.acct === "all"
    ? S.accounts.every((a) => !S.lists.has(key(a.id, "INBOX")))
    : !S.lists.has(key(S.acct, "INBOX")));
  const multi = S.accounts.length > 1 && S.acct === "all";

  const activeQuery = document.activeElement?.id === "q" ? document.activeElement.value : null;
  const queryValue = activeQuery ?? S.query;
  const titleText = folderTitle();
  const searchControlsHtml = searchControls();
  const searchNoticeHtml = isSearchActive ? searchNotice() : "";
  // A single coverage notice can change independently of the rows. Errors
  // with retry controls and legacy notices still require a structural update.
  const coverageHtml = S.searchPage && !S.searchErrors.length ? searchNoticeHtml : "";
  const singleAcctStatusHtml = isSearchActive ? "" : singleAccountListStatusMarkup();
  const bulkBarHtml = bulkBar();

  // 记住原来的滚动位置和可视高度，长列表按它算出这次要渲染的行
  const scope = searchPending && items.length ? renderedListScope : selectionScope();
  const oldRows = $(".rows", list);
  const oldScroll = oldRows ? oldRows.scrollTop : 0;
  let scroll = renderedListScope === scope ? oldScroll : 0;
  let nextListKeys = [];
  const viewHeight = oldRows ? oldRows.clientHeight : 600;

  let grouped = null;
  let units = null;
  let virtual = false;
  let winStart = 0;
  let winEnd = 0;
  let emptyMode = "";
  let noFolders = false;
  let canMore = false;
  let hasMoreSearch = false;
  let hasMoreSaved = false;
  if (!items.length && searchPending) {
    emptyMode = "searching";
  } else if (!items.length && isSearchActive && S.searchErrors.length) {
    emptyMode = "search-error";
  } else if (!items.length && (loading || waitingInbox)) {
    emptyMode = "skeleton";
  } else if (!items.length) {
    noFolders = window.MailBeaconViews.needsFolders(S.folder) &&
      (S.acct === "all" ? S.accounts : [account(S.acct)].filter(Boolean)).some((a) => !S.folders[a.id]);
    emptyMode = `empty:${isSearchActive ? 1 : 0}:${noFolders ? 1 : 0}:${S.filter}`;
  } else {
    grouped = searchPending && S.threads ? TH().groupThreads(items, isMine) : listGroups();
    units = grouped || items.map((m) => ({ latest: m, items: [m], count: 1, unread: m.seen ? 0 : 1, flagged: m.flagged, attachment: m.attachment }));
    // A new reply can replace a conversation's representative. Any retained
    // member still identifies the same visible row for scroll anchoring.
    nextListKeys = units.map(g => g.items.map(listMessageKey));
    if (renderedListScope === scope) {
      const previous = new Set(renderedListKeys.flat());
      const arrived = new Set(visibleListArrivals.map(listMessageKey).filter(id => !previous.has(id)));
      const arrivalIndex = nextListKeys.findIndex(keys => keys.some(id => arrived.has(id)));
      // Receiving mail makes its row visible immediately, while the reader
      // stays on the current message. History and later renders keep the anchor.
      if (arrivalIndex >= 0) scroll = arrivalIndex * ROW_H;
      else if (window.MailBeaconReaderMotion?.anchorScroll) scroll = window.MailBeaconReaderMotion.anchorScroll(renderedListKeys, nextListKeys, scroll, ROW_H);
    }
    virtual = units.length > VIRTUAL_MIN;
    if (virtual) {
      const range = listWindowRange(units.length, scroll, viewHeight || 600);
      winStart = range.start;
      winEnd = range.end;
    } else {
      winStart = 0;
      winEnd = units.length;
    }
    canMore = S.acct !== "all" && !window.MailBeaconViews.isVirtual(S.folder) && !isSearchActive && !S.exhausted.has(k)
      && (S.morePages.get(k) === true || items.length >= 100) && !S.localSnapshots.has(k);
    hasMoreSearch = !!(isSearchActive && S.results.get("__search")?.hasMore);
  }
  if (!isSearchActive) {
    hasMoreSaved = snapshots.some(page => page.hasMore);
  }

  const activeAccountIds = (S.acct === "all" || (S.searching && S.searchScope === "all") || S.activeSavedView)
    ? S.accounts.map(a => a.id)
    : [S.acct];
  const accountsStructSig = activeAccountIds.map((id) => {
    const a = account(id);
    const flds = S.folders[id] || [];
    return `${id}:${a?.receiveProtocol || ""}:${flds.length}:${folderByRole(id, "archive")?.path || ""}:${folderByRole(id, "all")?.path || ""}:${folderByRole(id, "trash")?.path || ""}`;
  }).join(",");
  const accountsSig = activeAccountIds.map((id) => {
    const a = account(id);
    const flds = S.folders[id] || [];
    return `${id}:${a?.email || ""}:${a?.name || ""}:${a?.alias || ""}:${a?.kind || ""}:${a?.receiveProtocol || ""}:${flds.length}:${folderByRole(id, "archive")?.path || ""}:${folderByRole(id, "all")?.path || ""}:${folderByRole(id, "trash")?.path || ""}`;
  }).join(",");
  const unreadSummaryCount = S.folder === "INBOX" && !isSearchActive && !S.activeSavedView
    ? (S.acct === "all"
      ? S.accounts.reduce((n, x) => n + (S.live[x.id]?.unread || 0), 0)
      : (S.live[S.acct]?.unread || 0))
    : 0;
  const unreadMeta = unreadSummaryCount > 0 ? `${unreadSummaryCount} 未读` : "";
  const structHeadSig = [
    scope,
    titleText,
    S.searching ? 1 : 0,
    queryValue,
    S.batchMode ? 1 : 0,
    incomplete ? 1 : 0,
    waitingInbox ? 1 : 0,
    multi ? 1 : 0,
    visibleListPending,
    items.length,
    units?.length || 0, // Conversation count determines virtual spacer heights.
    virtual ? 1 : 0,
    emptyMode,
    searchPending ? 1 : 0,
    canMore ? 1 : 0,
    hasMoreSearch ? 1 : 0,
    hasMoreSaved ? 1 : 0,
    accountsStructSig,
    searchControlsHtml,
    coverageHtml ? "coverage" : searchNoticeHtml,
    singleAcctStatusHtml,
    bulkBarHtml,
  ].join("\x1d");
  const headSig = [
    structHeadSig,
    coverageHtml,
    accountsSig,
    unreadMeta,
    S.checking ? 1 : 0,
    loading ? 1 : 0,
    localLoading ? 1 : 0,
    listError || "",
  ].join("\x1d");
  const rowMeta = units ? computeListRowMeta(units, winStart, winEnd, !!grouped, multi) : null;
  const windowSig = units ? computeListWindowSig(units, winStart, winEnd, !!grouped, multi, rowMeta.rowSigs) : "";
  const fullSig = `${headSig}\0${windowSig}`;
  const scrollMoved = scroll !== oldScroll;
  const searchHead = S.searching ? $("#q", list)?.closest(".list-head") : null;
  if (
    hasRenderedDom(list)
    && list._renderSig === fullSig
    && !scrollMoved
    && (!S.searching || !!searchHead)
    && (!virtual || (listWindow && listWindow.rowsEl === oldRows))
  ) {
    renderedListKeys = nextListKeys;
    renderedListScope = scope;
    if (virtual && listWindow && units) {
      listWindow.units = units;
      listWindow.grouped = !!grouped;
      listWindow.multi = multi;
    }
    if (document.activeElement === oldRows && !S.batchMode) {
      $(".row.sel", list)?.focus?.({ preventScroll: true });
    }
    return;
  }
  if (tryPatchListInPlace(list, oldRows, {
    units,
    winStart,
    winEnd,
    grouped: !!grouped,
    multi,
    virtual,
    emptyMode,
    structHeadSig,
    headSig,
    fullSig,
    unreadMeta,
    scrollMoved,
    searchHead,
    coverageHtml,
    nextListKeys,
    scope,
    rowMeta,
    isSearchActive,
    loading,
    localLoading,
    incomplete,
    listError,
    canMore,
    hasMoreSaved,
  })) {
    return;
  }

  const head = S.searching
    ? `${mobileDrawerButtonHtml()}
       <div class="search-box">${icon("search")}<input id="q" placeholder="搜索发件人、主题、内容（支持 from: / has:attachment / is:unread）" value="${esc(queryValue)}" autocomplete="off" spellcheck="false"></div>
       <button class="icon-btn${S.batchMode ? " active" : ""}" data-action="toggle-batch" title="${S.batchMode ? "退出多选" : "多选邮件"}" aria-label="${S.batchMode ? "退出多选" : "多选邮件"}" aria-pressed="${!!S.batchMode}">${icon("checkAll")}</button>
       <button class="icon-btn" data-action="search-close" title="取消">${icon("x")}</button>
       <button class="icon-btn" data-action="list-menu" title="更多">${icon("more")}</button>`
    : `${mobileDrawerButtonHtml()}
       <div class="list-head-title" data-tauri-drag-region><h1>${esc(titleText)}</h1>${unreadMeta ? `<span class="list-unread-meta">${esc(unreadMeta)}</span>` : ""}</div>
       <button class="icon-btn${S.batchMode ? " active" : ""}" data-action="toggle-batch" title="${S.batchMode ? "退出多选" : "多选邮件"}" aria-label="${S.batchMode ? "退出多选" : "多选邮件"}" aria-pressed="${!!S.batchMode}">${icon("checkAll")}</button>
       <button class="icon-btn${S.checking ? " spin" : ""}" data-action="check-mail" title="收取新邮件 (${primaryShortcut('N', { shift: true })})"${S.checking ? " disabled" : ""}>${icon("refresh")}</button>
       <button class="icon-btn" data-action="list-menu" title="更多">${icon("more")}</button>`;
  const filters = S.searching ? "" : filterBar();

  let body = "";
  if (emptyMode === "skeleton") {
    listWindow = null;
    body = Array.from({ length: 8 }, () => `<div class="skeleton"><i style="width:${40 + Math.random() * 25}%"></i><i style="width:${70 + Math.random() * 25}%"></i></div>`).join("");
  } else if (emptyMode === "searching" || emptyMode === "search-error") {
    // Progress uses the search icon; errors are already shown in the notice.
    listWindow = null;
  } else if (!items.length) {
    listWindow = null;
    body = `<div class="list-empty">${isSearchActive ? "当前已覆盖内容中没有匹配；请查看上方搜索范围与覆盖" : noFolders ? "还没读到邮箱的文件夹列表，连接后会自动显示" : S.filter !== "all" ? "没有符合筛选的邮件" : "这里没有邮件"}</div>`;
  } else {
    if (virtual) {
      // 几千封只渲染可见的一段，上下空白占位撑出滚动条；滚动时 updateListWindow 平移
      listWindow = { units, grouped: !!grouped, multi, rowsEl: null, start: winStart, end: winEnd };
      body = `<div class="rows-top" style="height:${winStart * ROW_H}px"></div>
        <div class="rows-window">${units.slice(winStart, winEnd).map((g) => rowHtml(g, !!grouped, multi)).join("")}</div>
        <div class="rows-bottom" style="height:${Math.max(0, units.length - winEnd) * ROW_H}px"></div>`;
    } else {
      listWindow = null;
      body = units.map((g) => rowHtml(g, !!grouped, multi)).join("");
    }
    if (hasMoreSearch) body += `<button class="list-more" data-action="search-more">加载更多搜索结果</button>`;
    if (canMore) body += `<button class="list-more" data-action="more">${loading ? "正在加载…" : "加载更早的邮件"}</button>`;
  }
  if (!isSearchActive) {
    if (hasMoreSaved) body += `<button class="list-more" data-action="saved-more"${localLoading ? " disabled" : ""}>${localLoading ? "正在读取本地邮件…" : "加载更早的邮件"}</button>`;
    if (incomplete) body += `<button class="list-more" data-action="retry-history"${loading && !listError ? " disabled" : ""}>${listError ? "历史同步失败，点击重试" : loading ? "正在后台核对邮件，本地邮件可继续浏览…" : "历史尚未同步完整，点击继续同步"}</button>`;
  }

  const focused = document.activeElement;
  const focusedSelectId = focused?.closest?.(".select-control")?.querySelector?.("select")?.id || "";
  const focusedId = focusedSelectId || focused?.id || "";
  const hadFocus = focused?.id === "q";
  const listFocused = focused?.closest?.("#list") === list;
  const focusedData = listFocused ? { ...focused.dataset } : null;
  const searchCaret = listFocused && typeof focused.selectionStart === "number" ? [focused.selectionStart,focused.selectionEnd] : null;
  const advancedOpen = $(".search-controls details",list)?.open;
  const pendingAttrs = searchPending ? " inert" : "";
  const content = `${searchControlsHtml}${filters}${singleAcctStatusHtml}${!isSearchActive && incomplete ? '<div class="list-note">已显示本地邮件，历史邮件将在后台补齐</div>' : ""}${searchNoticeHtml}${visibleListPending ? `<button class="list-updates" data-action="merge-list">收到 ${visibleListPending} 封新邮件 · 点击查看</button>` : ""}${bulkBarHtml}<div class="rows${S.batchMode?" selection-mode":""}" tabindex="-1"${pendingAttrs}>${body}</div>`;
  if (searchHead) {
    // 搜索返回、收信和索引更新都可能在选字时重绘。输入框必须始终留在
    // 文档中；移走再放回或重写 value/选区也会打断原生输入法。
    while (searchHead.nextSibling) searchHead.nextSibling.remove();
    searchHead.insertAdjacentHTML("afterend", content);
    const q = $("#q", searchHead);
    if (!hadFocus && !S.searchComposing && q.value !== S.query) q.value = S.query;
  } else {
    list.innerHTML = `<div class="list-head" data-tauri-drag-region>${head}</div>${content}`;
  }
  list._renderSig = fullSig;
  list._renderHeadSig = headSig;
  list._renderStructHeadSig = structHeadSig;
  list._renderVirtual = virtual;
  const rowsEl = $(".rows", list);
  if (rowsEl && rowMeta) {
    stampListRowSigs(virtual ? $(".rows-window", rowsEl) : rowsEl, rowMeta.rowSigs, rowMeta.dateSigs);
  }
  const advanced = $(".search-controls details",list);
  if (advanced && advancedOpen) advanced.open = true;
  rowsEl.scrollTop = scroll;
  renderedListKeys=nextListKeys; renderedListScope=scope;
  if (virtual && listWindow) {
    listWindow.rowsEl = rowsEl;
    rowsEl.addEventListener("scroll", onListScroll, { passive: true });
    if (rowsEl.clientHeight && rowsEl.clientHeight !== viewHeight) updateListWindow();
    loadWindowPreviews(listWindow);
  }
  if (listFocused && !(hadFocus && searchHead)) {
    let replacement;
    if (["search-scope","search-include-excluded"].includes(focusedId)) replacement = $("#"+focusedId,list);
    for (const [field, selector] of [["selectMail", "[data-select-mail]"], ["open", "[data-open]"], ["action", "[data-action]"], ["searchFilter", "[data-search-filter]"]]) {
      if (!focusedData[field]) continue;
      replacement = [...list.querySelectorAll(selector)].find(node => node.dataset[field] === focusedData[field] && !node.disabled);
      break;
    }
    // 空白列表区的焦点回到当前邮件；容器只承担空列表或批量选择的键盘兜底。
    replacement ||= $(".row.sel", list);
    if (replacement?.tagName === "SELECT" && window.MailBeaconDropdown?.focus) {
      window.MailBeaconDropdown.focus(replacement);
    } else {
      (replacement || rowsEl)?.focus({ preventScroll: true });
    }
    if (replacement && searchCaret) replacement.setSelectionRange?.(...searchCaret);
  }
  });
}

// ---------------------------------------------------------------------------
// 已读回执、定时发送
// ---------------------------------------------------------------------------
const receiptKey = (m, v) => `${messageKey(m)}|${v?.messageId || ""}`;

function addReceiptHandled(k) {
  if (!k) return;
  S.receiptsHandled.delete(k);
  S.receiptsHandled.add(k);
  while (S.receiptsHandled.size > RECEIPTS_HANDLED_CAP) {
    const oldest = S.receiptsHandled.values().next().value;
    if (oldest === undefined) break;
    S.receiptsHandled.delete(oldest);
  }
}

function loadReceiptPrefs() {
  try { for (const k of JSON.parse(localStorage.getItem("mb.receipts") || "[]")) addReceiptHandled(k); } catch {}
}
function saveReceiptPrefs() {
  try { localStorage.setItem("mb.receipts", JSON.stringify([...S.receiptsHandled].slice(-RECEIPTS_HANDLED_CAP))); } catch {}
}

/** 发件人请求了已读回执：问用户要不要发，绝不自动发送。 */
function receiptBar(v, m, role) {
  if (!X().offerReceipt(v, role, account(m.accountId)?.email, S.receiptsHandled.has(receiptKey(m, v)))) return "";
  return `<div class="img-bar receipt-bar" role="group" aria-label="已读回执">发件人请求已读回执${esc(X().receiptNote(v))}
    <button data-action="receipt-send">发送回执</button><button class="link" data-action="receipt-ignore">不发送</button></div>`;
}

async function answerReceipt(send) {
  const m = findMsg(S.sel), v = S.msg;
  if (!m || !v || v.localOnly || S.receiptBusy) return;
  const k = receiptKey(m, v);
  S.receiptBusy = true;
  for (const b of document.querySelectorAll(".receipt-bar button")) b.disabled = true;
  try {
    await invoke(send ? "send_receipt" : "ignore_receipt", { accountId: m.accountId, folder: m.folder, uid: m.uid, receiveEpoch: m.receiveEpoch ?? 1, uidValidity: v.uidValidity });
    addReceiptHandled(k);
    saveReceiptPrefs();
    if (send) toast("已发送已读回执");
  } catch (e) {
    fail(e);
  } finally {
    S.receiptBusy = false;
  }
  renderReader();
}

const outboxItem = (m) => S.outbox.find((i) => i.accountId === m.accountId && i.id === m.uid);

function outboxBar(m, role) {
  if (role !== "outbox") return "";
  const item = outboxItem(m);
  if (!item) return "";
  const when = X().fmtSendAt(item.sendAt);
  const problem = item.lastError
    ? `<div class="outbox-error">发送需要处理：${esc(item.lastError)}${item.attempts >= 5 ? '（已停止自动重试）<button class="secondary" data-action="send-records">查看发送记录</button>' : "（稍后重试）"}</div>` : "";
  const editing = S.outboxEditing === `${m.accountId}|${m.uid}`;
  return `<div class="img-bar outbox-bar">${icon("clock")}<span>将于 ${esc(when)} 发送${item.sendAt < Date.now() && !item.lastError ? "（MailBeacon 运行时到点发出）" : ""}</span>
    ${editing ? `<input type="datetime-local" id="outbox-send-at" value="${X().toLocalInput(item.sendAt)}" aria-label="新的发送时间"><button data-action="outbox-reschedule-ok">确定</button><button class="link" data-action="outbox-reschedule-cancel">取消</button>` : ""}
    ${problem}</div>`;
}

async function refreshOutbox() {
  try { S.outbox = await invoke("outbox_list", {}); } catch (e) { console.warn("读取定时发送失败", e); }
}

/** 后台发出、取消或改了时间：更新文件夹（「定时发送」只在有邮件时出现）和列表。 */
async function onOutboxEvent(ev) {
  await refreshOutbox();
  if (ev.state === "sent") toast(`定时邮件「${ev.detail || "(无主题)"}」已发出`);
  if (ev.state === "failed") toast(`定时发送需要处理：${ev.detail}`, true);
  if ((ev.state === "sent" || ev.state === "cancelled") && S.sel?.folder === "__outbox" && S.sel.accountId === ev.accountId && S.sel.uid === ev.id) {
    S.sel = null;
    S.msg = null;
  }
  await loadFolders(ev.accountId);
  if (S.folder === "__outbox" && (S.acct === ev.accountId || S.acct === "all")) await loadList(ev.accountId, "__outbox", { force: true });
  if (S.folder === "__outbox" && !S.outbox.some((i) => S.acct === "all" || i.accountId === S.acct)) S.folder = "INBOX";
  scheduleRender();
}

async function outboxAction(action) {
  const m = findMsg(S.sel);
  if (!m) return;
  const where = { accountId: m.accountId, id: m.uid };
  try {
    if (action === "send-now") {
      await invoke("outbox_send_now", where);
    } else if (action === "cancel") {
      if (!confirm("取消定时发送？邮件会存进草稿，可以继续编辑。")) return;
      const draft = await invoke("outbox_cancel", where);
      toast(draft?.folder === "__local_drafts" ? "已取消定时，邮件已存进本地草稿" : "已取消定时，邮件已存进草稿");
      loadFolders(m.accountId);
    } else if (action === "reschedule-ok") {
      const at = X().fromLocalInput($("#outbox-send-at")?.value);
      if (Number.isNaN(at)) return toast("请选择发送时间", true);
      await invoke("outbox_reschedule", { ...where, sendAt: at });
      S.outboxEditing = null;
      toast(`改为 ${X().fmtSendAt(at)} 发送`);
    }
  } catch (e) {
    fail(e);
  }
  await refreshOutbox();
  renderReader();
}

/** 收件人/抄送里的一个名字：点开能看完整地址、复制或直接写邮件。 */
function recipientChips(list, me) {
  return list.map((p) => {
    const self = Boolean(me) && p.addr.toLowerCase() === me;
    const label = self ? "我" : (p.name || p.addr);
    const full = p.name ? `${p.name} <${p.addr}>` : p.addr;
    return `<button class="person" data-action="show-person" data-name="${esc(p.name)}" data-addr="${esc(p.addr)}" title="${esc(full)}">${esc(label)}</button>`;
  }).join("、");
}

let readerHintTimer = null;
let readerHintGeneration = 0;
let readerHintOpening = null;
let readerHintOwner = null;
let readerEntry = null;
let readerScrollMotion = null;

function prefersReducedMotion() {
  return !!window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
}

function getReaderScrollMotion() {
  return readerScrollMotion ||= window.MailBeaconReaderMotion.createScrollMotion({
    requestFrame: callback => window.requestAnimationFrame(callback),
    cancelFrame: id => window.cancelAnimationFrame(id),
    now: () => Date.now(),
    reducedMotion: prefersReducedMotion,
  });
}

function cancelReaderScroll() { readerScrollMotion?.cancel(); }

function watchReaderScrollInput(doc) {
  for (const name of ["wheel", "touchstart", "pointerdown"]) {
    doc.addEventListener(name, cancelReaderScroll, { capture: true, passive: true });
  }
}

function applyReaderEntry(element, startedAt, duration) {
  const elapsed = Math.max(0, Date.now() - startedAt);
  if (!element || elapsed >= duration || prefersReducedMotion()) return;
  element.classList.add("is-entering");
  // 正文下载、星标等会重建节点：沿用原来的动画进度，避免同一封信反复闪入。
  element.style.animationDelay = `${-elapsed}ms`;
}

function hideReaderHint({ immediate = false } = {}) {
  S.readerHintUntil = 0;
  readerHintOpening = null;
  clearTimeout(readerHintTimer);
  readerHintTimer = null;
  const generation = ++readerHintGeneration;
  const hint = $(".reader-hint", $("#reader") || document);
  if (!hint) return;
  if (immediate) { hint.remove(); return; }
  hint.classList.remove("is-entering");
  hint.classList.add("is-hiding");
  readerHintTimer = setTimeout(() => {
    if (generation !== readerHintGeneration) return;
    hint.remove();
    readerHintTimer = null;
  }, 150);
}

function showReaderHint() {
  hideReaderHint({ immediate: true });
  if (!S.sel || !findMsg(S.sel)) return;
  readerHintOwner = { key: messageKey(S.sel), seq: openSeq, startedAt: Date.now() };
  S.readerHintUntil = Date.now() + 2000;
  const generation = readerHintGeneration;
  renderReaderHint();
  readerHintTimer = setTimeout(() => {
    if (generation === readerHintGeneration) hideReaderHint();
  }, 2000);
}

function renderReaderHint() {
  const reader = $("#reader");
  if (!reader) return;
  if (!S.sel) { hideReaderHint({ immediate: true }); return; }
  const id = messageKey(S.sel);
  // 通知可能先选中、后收到列表；等阅读区真正能呈现这封信时再开始两秒计时。
  if (readerHintOpening?.seq === openSeq && readerHintOpening.key === id && findMsg(S.sel)) {
    showReaderHint();
    return;
  }
  if (!S.readerHintUntil || S.readerHintUntil <= Date.now() ||
      readerHintOwner?.key !== id || readerHintOwner.seq !== openSeq) return;
  const archive = $('[data-action="archive"]', reader);
  const reply = $('[data-action="reply"]', reader);
  const labels = window.MailBeaconReaderNav.readerHintLabels({
    canArchive: !!archive && !archive.disabled,
    canReply: !!S.msg && !S.msg.partial && !!reply && !reply.disabled,
  });
  let hint = $(".reader-hint", reader);
  if (!hint) {
    hint = document.createElement("div");
    hint.className = "reader-hint";
    hint.setAttribute("aria-label", "阅读快捷键");
    reader.appendChild(hint);
    applyReaderEntry(hint, readerHintOwner.startedAt, 180);
  }
  const html = labels.map((x) => `<span class="reader-hint-item${x.disabled ? " is-disabled" : ""}"><kbd>${esc(x.key)}</kbd><span>${esc(x.label)}</span></span>`).join('<span class="reader-hint-sep" aria-hidden="true">·</span>');
  if (hint.innerHTML !== html) hint.innerHTML = html;
}

/** Refresh controls/status around an unchanged body without detaching its iframe. */
function updateReaderAroundBody(reader, markup) {
  const next = document.createElement("div");
  next.innerHTML = markup;
  const pairs = [".mail-card .mail-body", ".mail-card", ".read-scroll"]
    .map(selector => [$(selector, reader), $(selector, next)]);
  if (pairs.some(([keep, replacement]) => !keep?.parentNode || !replacement?.parentNode)) return false;
  for (const [keep, replacement] of pairs) {
    const parent = keep.parentNode;
    for (const child of [...parent.childNodes]) if (child !== keep) parent.removeChild(child);
    let before = keep;
    for (const child of [...replacement.parentNode.childNodes]) {
      if (child === replacement) before = null;
      else parent.insertBefore(child, before);
    }
  }
  return true;
}

let readerImageAbort = null;
let readerImageHideTimer = null;
let pendingStarPopKey = null;

function addShowImagesMessageKey(msgKey) {
  if (!msgKey) return;
  S.showImages.delete(msgKey);
  S.showImages.add(msgKey);
  pruneShowImagesMessageKeys();
}

function pruneShowImagesMessageKeys() {
  let msgCount = 0;
  for (const k of S.showImages) {
    if (typeof k === "string" && !k.startsWith("from:")) msgCount++;
  }
  if (msgCount <= SHOW_IMAGES_MSG_CAP) return;
  let excess = msgCount - SHOW_IMAGES_MSG_CAP;
  for (const k of S.showImages) {
    if (excess <= 0) break;
    if (typeof k === "string" && k.startsWith("from:")) continue;
    S.showImages.delete(k);
    excess--;
  }
}

function setRemoteImageState(msgKey, st) {
  if (!msgKey) return;
  S.remoteImageStates.delete(msgKey);
  S.remoteImageStates.set(msgKey, st);
  while (S.remoteImageStates.size > REMOTE_IMAGE_STATES_CAP) {
    const oldest = S.remoteImageStates.keys().next().value;
    if (oldest === undefined) break;
    S.remoteImageStates.delete(oldest);
  }
}

function senderImageTrustKey(addr) {
  const trimmed = String(addr || "").trim().toLowerCase();
  return trimmed ? `from:${trimmed}` : "";
}

function isSenderImageTrusted(addr) {
  const k = senderImageTrustKey(addr);
  return !!k && S.showImages.has(k);
}

function canShowRemoteImages(m, v) {
  if (!m || !v) return false;
  const imgKey = key(key(m.accountId, m.folder), m.uid);
  return S.showImages.has(imgKey) || isSenderImageTrusted(v.from?.addr);
}

function revokeSenderImageTrust(addr) {
  const trustKey = senderImageTrustKey(addr);
  if (!trustKey || !S.showImages.has(trustKey)) return;
  S.showImages.delete(trustKey);
  if (S.sel) S.remoteImageStates.delete(messageKey(S.sel));
  saveImagePrefs();
  toast(`已取消始终显示 ${String(addr).trim()} 的图片`);
  renderReader();
}

function remoteImageBarMarkup(v, m, showImg) {
  if (!v?.html || !v.hasRemote) return "";
  const imgKey = key(key(m.accountId, m.folder), m.uid);
  if (!showImg) {
    const canTrustSender = !!senderImageTrustKey(v.from?.addr);
    return `<div class="img-bar" data-remote-img-bar="${esc(imgKey)}" role="region" aria-label="外部图片隐私保护"><span class="img-bar-text">${icon("shield")}<span>为保护隐私，已拦截外部图片</span></span><span class="img-bar-actions"><button data-action="show-images">本次显示</button>${canTrustSender ? '<button class="link" data-action="always-images">信任此发件人</button>' : ""}</span></div>`;
  }
  const st = S.remoteImageStates.get(imgKey);
  if (st?.state === "loading") {
    return `<div class="img-bar is-loading" data-remote-img-bar="${esc(imgKey)}" role="status"><span class="img-bar-text">正在加载外部图片…</span></div>`;
  }
  if (st?.state === "error" && st.failed > 0) {
    return `<div class="img-bar is-error" data-remote-img-bar="${esc(imgKey)}" role="status"><span class="img-bar-text">${st.failed} 张图片加载失败</span><span class="img-bar-actions"><button class="link" type="button" data-action="retry-images">重试</button></span></div>`;
  }
  return "";
}

function syncRemoteImageBarDom(imgKey) {
  const reader = $("#reader");
  if (!reader || !S.sel || messageKey(S.sel) !== imgKey || !S.msg) return;
  const m = findMsg(S.sel);
  if (!m) return;
  const showImg = canShowRemoteImages(m, S.msg);
  const nextHtml = remoteImageBarMarkup(S.msg, m, showImg);
  const existing = $('[data-remote-img-bar]', reader);
  if (!nextHtml) {
    existing?.remove?.();
    return;
  }
  if (existing) {
    const tmp = document.createElement("div");
    tmp.innerHTML = nextHtml;
    const replacement = tmp.children?.[0] || tmp.firstChild;
    if (replacement && existing.parentNode) {
      existing.parentNode.insertBefore(replacement, existing);
      existing.remove();
    }
    return;
  }
  const head = $(".mail-card .mail-head", reader);
  if (head?.parentNode) {
    const tmp = document.createElement("div");
    tmp.innerHTML = nextHtml;
    const node = tmp.children?.[0] || tmp.firstChild;
    if (node) head.parentNode.insertBefore(node, head.nextSibling || null);
  }
}

function hideReaderLinkPreview() {
  const reader = $("#reader");
  const bar = reader && $(".reader-link-preview", reader);
  bar?.remove?.();
}

function inspectMailLinkCompat(href, visibleText) {
  if (window.MailBeaconReaderNav?.inspectMailLink) {
    return window.MailBeaconReaderNav.inspectMailLink(href, visibleText);
  }
  const raw = String(href || "").trim();
  if (!raw || raw.startsWith("#") || /^(?:cid|javascript|vbscript|about|data):/i.test(raw)) {
    return { show: false };
  }
  if (/^(?:mailto|tel):/i.test(raw)) {
    let decoded = raw;
    try { decoded = decodeURIComponent(raw); } catch {}
    const domain = raw.toLowerCase().startsWith("mailto:") ? decoded.slice(7).split("?")[0] : decoded.slice(4);
    return { show: true, href: raw, domain, displayUrl: decoded, suspicious: false, warning: "" };
  }
  let parsed;
  try { parsed = new URL(raw); } catch { return { show: false }; }
  if (!/^https?:$/i.test(parsed.protocol)) return { show: false };
  const host = parsed.hostname.toLowerCase();
  const baseDomain = (h) => {
    const parts = h.replace(/\.$/, "").split(".").filter(Boolean);
    if (parts.length <= 2) return parts.join(".");
    const twoLevel = /^(?:co|com|org|net|edu|gov|ac)\.[a-z]{2}$/i.test(parts.slice(-2).join("."));
    return parts.slice(twoLevel ? -3 : -2).join(".");
  };
  const isIp = /^\d{1,3}(?:\.\d{1,3}){3}$/.test(host) || host.includes(":");
  const punycode = host.includes("xn--");
  const textTrim = String(visibleText || "").trim();
  let textHost = "";
  const urlLike = /^(?:https?:\/\/)?([a-z0-9-]+(?:\.[a-z0-9-]+)+)(?:[/:?#]|$)/i.exec(textTrim);
  if (urlLike && !textTrim.includes("@")) textHost = urlLike[1].toLowerCase();
  const mismatch = !!textHost && baseDomain(textHost) !== baseDomain(host);
  const suspicious = mismatch || punycode || (!!textHost && isIp);
  let decodedUrl = parsed.href;
  try { decodedUrl = decodeURIComponent(parsed.href); } catch {}
  const displayUrl = decodedUrl.length > 96 ? `${decodedUrl.slice(0, 62)}…${decodedUrl.slice(-26)}` : decodedUrl;
  return {
    show: true,
    href: parsed.href,
    domain: host,
    displayUrl,
    suspicious,
    warning: suspicious ? `实际跳转至 ${host}` : "",
  };
}

function showReaderLinkPreview(linkEl) {
  const reader = $("#reader");
  if (!reader || !linkEl) return;
  const rawAttr = linkEl.getAttribute?.("href") || linkEl.dataset?.link || linkEl.href || "";
  if (!rawAttr || String(rawAttr).trim().startsWith("#")) return hideReaderLinkPreview();
  const href = linkEl.dataset?.link || linkEl.href || rawAttr;
  const info = inspectMailLinkCompat(href, linkEl.textContent || "");
  if (!info?.show) return hideReaderLinkPreview();
  let bar = $(".reader-link-preview", reader);
  if (!bar) {
    bar = document.createElement("div");
    bar.className = "reader-link-preview";
    bar.setAttribute("role", "status");
    reader.appendChild(bar);
  }
  bar.classList.toggle("is-warn", !!info.suspicious);
  const rest = info.domain && info.displayUrl ? info.displayUrl.replace(info.domain, `\0${info.domain}\0`) : info.displayUrl || info.href;
  const parts = String(rest).split("\0");
  const urlHtml = parts.length === 3
    ? `${esc(parts[0])}<strong class="reader-link-domain">${esc(parts[1])}</strong>${esc(parts[2])}`
    : `<strong class="reader-link-domain">${esc(info.domain || "")}</strong> ${esc(info.displayUrl || info.href)}`;
  bar.innerHTML = info.suspicious
    ? `<span class="reader-link-warn">⚠ ${esc(info.warning || `实际跳转至 ${info.domain}`)}</span> · <span class="reader-link-url">${urlHtml}</span>`
    : `<span class="reader-link-url">${urlHtml}</span>`;
}

function bindLinkPreviewEvents(docOrRoot) {
  if (!docOrRoot?.addEventListener) return;
  docOrRoot.addEventListener("mouseover", (e) => {
    const a = e.target?.closest?.("a[href], [data-link]");
    if (a) showReaderLinkPreview(a);
  });
  docOrRoot.addEventListener("mouseout", (e) => {
    const a = e.target?.closest?.("a[href], [data-link]");
    if (a && (!e.relatedTarget || !a.contains?.(e.relatedTarget))) hideReaderLinkPreview();
  });
  docOrRoot.addEventListener("focusin", (e) => {
    const a = e.target?.closest?.("a[href], [data-link]");
    if (a) showReaderLinkPreview(a);
  });
  docOrRoot.addEventListener("focusout", (e) => {
    if (e.target?.closest?.("a[href], [data-link]")) hideReaderLinkPreview();
  });
}

function updateReaderFloatNav() {
  const reader = $("#reader");
  const scroll = reader && $(".read-scroll", reader);
  if (!reader || !scroll) return;
  const existing = $(".reader-float-nav", reader);
  if (!S.sel || !S.msg || (scroll.scrollTop || 0) <= 420) {
    existing?.remove?.();
    return;
  }
  const attCount = S.msg.attachments?.length || 0;
  let showAttBtn = attCount > 0;
  const attsEl = $(".atts", scroll);
  if (showAttBtn && attsEl?.getBoundingClientRect && scroll.getBoundingClientRect) {
    showAttBtn = attsEl.getBoundingClientRect().bottom < scroll.getBoundingClientRect().top + 12;
  }
  let nav = existing;
  if (!nav) {
    nav = document.createElement("div");
    nav.className = "reader-float-nav";
    nav.setAttribute("role", "toolbar");
    nav.setAttribute("aria-label", "阅读快速定位");
    reader.appendChild(nav);
  }
  const html = `<button class="reader-float-btn" type="button" tabindex="-1" data-action="reader-scroll-top" title="回到顶部">↑ 顶部</button>${showAttBtn ? `<button class="reader-float-btn" type="button" tabindex="-1" data-action="reader-scroll-atts" title="跳至附件区">${icon("clip")}<span>附件(${attCount})</span></button>` : ""}`;
  if (nav.innerHTML !== html) nav.innerHTML = html;
}

let readerTranslation = null;

function syncReaderTranslation(reader, m, view) {
  if (!readerTranslation) return;
  if (!view || S.msgError) return readerTranslation.close();
  const key = JSON.stringify([m.accountId, m.receiveEpoch ?? view.receiveEpoch ?? 1,
    m.folder, m.uidValidity ?? view.uidValidity, m.uid]);
  readerTranslation.open(reader, key, openSeq, view);
}

async function initReaderTranslation() {
  if (!window.MailBeaconPlatform?.isMac || !window.MailBeaconTranslation) return;
  if (!await invoke("apple_translation_available").catch(() => false)) return;
  readerTranslation = window.MailBeaconTranslation.create({
    invoke, icon, fit: fitMailFrame,
    highlight: (node, query = searchActive() ? S.query : "") => window.MailBeaconSearch.highlight(node, query),
    isCurrent: seq => seq === openSeq && !!S.sel && !!S.msg && !S.msgError,
  });
  renderReader();
}

function renderReader() {
  if (isWindowSuspended()) {
    suspendDirty.render = true;
    return;
  }
  return withRenderListCache(() => {
  syncNativeMenu();
  const r = $("#reader");
  if (!r) return;
  const m = findMsg(S.sel);
  document.querySelector(".app")?.classList?.toggle("has-selection", !!(S.sel && m));
  if (!S.sel || !m) {
    readerTranslation?.close();
    pendingStarPopKey = null;
    readerImageAbort?.abort();
    readerImageAbort = null;
    clearTimeout(readerImageHideTimer);
    hideReaderLinkPreview();
    cancelReaderScroll();
    const alreadyEmpty = r.dataset.sig === "" && r._emptyRendered === true && !r._bodyView && hasRenderedDom(r);
    r.dataset.sig = "";
    r._bodyView = null;
    if (!alreadyEmpty) {
      r._emptyRendered = true;
      r.innerHTML = `<div class="toolbar" data-tauri-drag-region></div>
        <div class="reader-empty"><div><div class="reader-empty-icon">${icon("mail", "big")}</div><div>没有选中邮件</div><p class="reader-empty-sub">选择左侧邮件阅读，或使用快捷键快速处理</p><div class="reader-empty-tips"><span><kbd>J</kbd> / <kbd>K</kbd> 切换</span><span><kbd>Space</kbd> 翻页读未读</span><button class="link" type="button" data-action="compose"><kbd>${esc(primaryShortcut("N"))}</kbd> 写新邮件</button><button class="link" type="button" data-action="shortcuts"><kbd>?</kbd> 快捷键</button></div></div></div>`;
    }
    if (!S.sel || readerHintOpening?.seq !== openSeq || readerHintOpening.key !== messageKey(S.sel)) {
      hideReaderHint({ immediate: true });
    }
    if (alreadyEmpty) syncDockedComposeLayoutIfChanged();
    else syncDockedComposeLayout();
    return;
  }
  const { items, index: idx } = listEntries();
  const role = folderInfo(m.accountId, m.folder)?.role || (m.folder === "INBOX" ? "inbox" : "other");
  const hasArchive = folderByRole(m.accountId, "archive") || folderByRole(m.accountId, "all");
  const v = S.msg;
  const moving = S.moving.has(messageKey(m)) || localReadOnly(m);
  const pendingFlag = S.flagOperations.get(MS().key(m));
  const canArchive = !moving && !!hasArchive && role !== "archive" && role !== "all";

  // 正文 iframe 已经在显示同一封邮件时不重建，也跳过大段 toolbar/card HTML 字符串拼装
  const strip = threadStrip(m);
  const receiptHtml = v && !v.partial && !v.localOnly ? receiptBar(v, m, role) : "";
  const outboxHtml = v ? outboxBar(m, role) : "";
  const extra = `${receiptHtml}${outboxHtml}`;
  const readerAcctAbnormal = ["error", "offline"].includes(S.live[m.accountId]?.state) ? S.live[m.accountId].state : "";
  const attPreviewItem = S.attachmentPreviewItem;
  const attPreviewSource = attPreviewItem?.source || null;
  const readerMsgSource = v ? window.MailBeaconSearch?.source(m, v) : null;
  const isAttachmentLinkedPreview = S.folder === "__attachments"
    && !!S.attachmentPreviewMail
    && (!attPreviewSource || !readerMsgSource || sameMailSource(readerMsgSource, attPreviewSource));
  const sig = `${extra}|${key(key(m.accountId, m.folder), m.uid)}|${v ? (v.partial ? "p" : "v") : ""}|${S.msgError}|${S.showImages.size}|${canShowRemoteImages(m, v) ? 1 : 0}|${m.flagged}|${idx}|${items.length}|${role}|${moving}|${strip}|${v?.localOnly}|${v?.syncing}|${v?.syncError}|${v?.downloadDeferred}|${v?.downloadError}|${pendingFlag?.action}|${pendingFlag?.value}|${readerAcctAbnormal}|${isAttachmentLinkedPreview ? 1 : 0}|${attPreviewItem?.filename || ""}|${attPreviewItem?.partId ?? ""}`;
  if (r.dataset.sig === sig && (!readerTranslation || !v ||
      (r._bodyView?.html === v.html && r._bodyView?.text === v.text && r._bodyView?.subject === v.subject))) {
    syncReaderTranslation(r, m, v);
    // 文件夹可能在正文之后才加载完成；更新按钮状态时保留正文和滚动位置。
    const archiveButton = $('[data-action="archive"]', r);
    if (archiveButton) archiveButton.disabled = !canArchive;
    highlightReaderSearch();
    renderReaderHint();
    syncDockedComposeLayoutIfChanged();
    return;
  }

  // 完整缓存即可写回复；是否能修改服务器上的原邮件另行判断。
  const wait = !v || v.partial || S.msgError ? " disabled" : "";
  const menuWait = wait || (localReadOnly(m) ? " disabled" : "");

  const toolbar = `<div class="toolbar" data-tauri-drag-region>
      <button class="tb-btn plain" data-action="close" title="关闭 (Esc)">${icon("x")}<span class="tb-back-label">返回</span></button>
      <div class="vsep"></div>
      <button class="tb-btn" data-action="prev" title="上一封 (K)" ${idx <= 0 ? "disabled" : ""}>${icon("left")}</button>
      <button class="tb-btn" data-action="next" title="下一封 (J)" ${idx < 0 || idx >= items.length - 1 ? "disabled" : ""}>${icon("right")}</button>
      <div class="spacer" data-tauri-drag-region></div>
      ${role === "drafts" || role === "local-drafts" ? `<button class="tb-btn" data-action="edit-draft" title="继续编辑" ${v && !v.partial ? "" : "disabled"}>${icon("edit")}</button>` : ""}
      ${role === "outbox" ? `<button class="tb-btn" data-action="outbox-send-now" title="立即发送">${icon("sent")}</button>
      <button class="tb-btn" data-action="outbox-reschedule" title="修改发送时间">${icon("clock")}</button>
      <button class="tb-btn" data-action="outbox-cancel" title="取消定时（转为草稿）">${icon("trash")}</button>`
      : role === "local-drafts" ? `<button class="tb-btn" data-action="delete-local-draft" title="删除草稿">${icon("trash")}</button>` : `<button class="tb-btn" data-action="reply" title="回复 (R)"${wait}>${icon("reply")}</button>
      <button class="tb-btn" data-action="reply-all" title="全部回复 (A)"${wait}>${icon("replyAll")}</button>
      <button class="tb-btn" data-action="forward" title="转发 (F)"${wait}>${icon("forward")}</button>
      <div class="vsep"></div>
      <button class="tb-btn" data-action="junk" ${moving ? "disabled" : ""} title="${role === "junk" ? "不是垃圾邮件" : "标为垃圾邮件"}">${icon("junk")}</button>
      <button class="tb-btn" data-action="move-menu" ${moving ? "disabled" : ""} title="移动到…">${icon("folder")}</button>
      <button class="tb-btn" data-action="snooze" title="稍后处理" ${account(m.accountId)?.receiveProtocol === "pop3" || !window.MailBeaconSearch?.source(m) ? "disabled" : ""}>${icon("clock")}</button>
      <button class="tb-btn" data-action="archive" title="归档 (E)" ${canArchive ? "" : "disabled"}>${icon("archive")}</button>
      <button class="tb-btn" data-action="delete" ${moving ? "disabled" : ""} title="${role === "trash" ? "彻底删除" : "删除 (⌫)"}">${icon("trash")}</button>
      <button class="tb-btn" data-action="msg-menu" title="更多"${menuWait}>${icon("more")}</button>`}
    </div>`;

  const subject = v?.subject || m.subject || "(无主题)";
  let card;
  if (S.msgError) {
    card = `<div class="mail-card"><div class="list-empty">${esc(S.msgError)}<br><br><button class="secondary" data-action="retry">重试</button></div></div>`;
  } else if (!v) {
    card = `<div class="mail-card"><div class="mail-head">${avatar(m.fromName || m.fromAddr, m.fromAddr)}
      <div class="who"><div class="line1"><span class="name">${esc(m.fromName || m.fromAddr)}</span><span class="addr">${esc(m.fromAddr)}</span></div></div>
      <div class="when">${esc(fmtDate(m.date, true))}</div></div>
      <div class="mail-body"><div class="dl-progress" role="status">${esc(progressText(S.msgProgress, S.msgTotal, S.msgResumed))}</div><div class="skeleton" style="border:0;padding:0 0 24px"><i style="width:80%"></i><i style="width:92%"></i><i style="width:64%"></i></div></div></div>`;
  } else {
    const me = account(m.accountId)?.email.toLowerCase();
    const toLine = [
      v.to?.length ? `收件人：${recipientChips(v.to, me)}` : "",
      v.cc?.length ? `抄送：${recipientChips(v.cc, me)}` : "",
      v.bcc?.length ? `密送：${recipientChips(v.bcc, me)}` : "",
    ].filter(Boolean).join("　");
    const showImg = canShowRemoteImages(m, v);
    const genuineOffline = !!v.syncError || !!readerAcctAbnormal;
    const attachmentSourceBar = v.localOnly && !v.syncing && isAttachmentLinkedPreview && !genuineOffline
      ? `<div class="attachment-source-bar" role="region" aria-label="来自附件中心预览"><div class="attachment-source-meta">${attPreviewItem?.filename ? `<strong>${esc(attPreviewItem.filename)}</strong>${Number.isFinite(attPreviewItem.size) ? `<span class="attachment-source-size">${esc(fmtSize(attPreviewItem.size))}</span>` : ""}` : ""}<span class="status-pill status-pill--neutral is-neutral">来自附件中心预览（未改变已读状态）</span></div><div class="attachment-source-actions"><button class="ghost-btn" type="button" data-action="open-attachment-source-mail">前往原邮件</button>${attPreviewItem ? '<button class="ghost-btn" type="button" data-action="attachment-preview-save">下载</button><button class="secondary" type="button" data-action="attachment-preview-open">快速预览</button>' : ""}</div></div>`
      : "";
    const offlineBar = v.localOnly && !v.syncing && (!isAttachmentLinkedPreview || genuineOffline)
      ? `<div class="img-bar offline-bar" role="status" title="${esc(v.syncError || "连接邮箱后可同步邮件状态")}；删除、移动暂不可用，仍可尝试同步标记、回复并保存草稿"><span>邮件状态未同步</span><span class="img-bar-actions">${readerAcctAbnormal ? `<button class="link" type="button" data-action="repair-account" data-account-id="${esc(m.accountId)}">连接设置</button>` : ""}<button data-action="retry">重新连接</button></span></div>`
      : "";
    const imgBar = attachmentSourceBar + remoteImageBarMarkup(v, m, showImg)
      + offlineBar
      + receiptHtml + outboxHtml
      + (v.partial ? `<div class="partial-bar" role="status"${v.downloadError ? ` title="${esc(v.downloadError)}"` : ""}>${icon("clock")}${v.downloadError
        ? '<span>图片和附件下载失败，正文仍可阅读</span><button class="secondary" data-action="download-full">重试下载</button>'
        : v.downloadDeferred
          ? `<span>正文已加载</span><button class="secondary" data-action="download-full">下载图片和附件${v.size ? `（${esc(fmtBytes(v.size))}）` : ""}</button>`
          : `<span>图片和附件还在下载</span><span class="dl-progress">${esc(progressText(S.msgProgress, S.msgTotal ?? v.size, S.msgResumed))}</span>`}</div>` : "");
    const attList = v.attachments || [];
    const atts = attList.length
      ? `<div class="atts">${attList.map((x) => `<button class="att" data-att="${x.index}" data-attachment-source="${esc(JSON.stringify({ ...selectionOf(m), receiveEpoch: m.receiveEpoch ?? v.receiveEpoch ?? 1, uidValidity: v.uidValidity, localOnly: !!v.localOnly, index: x.index }))}" title="单击预览，双击打开，右键显示更多">${icon("file")}<span class="n">${esc(x.name)}</span><span class="s">${fmtSize(x.size)}</span></button>`).join("")}${attList.length >= 2 ? `<button class="att-save-all" type="button" data-action="save-all-attachments" title="将全部附件保存到下载文件夹">${icon("download")}<span>全部保存</span></button>` : ""}</div>` : "";
    const body = v.html
      ? `<iframe id="mail-frame" sandbox="allow-same-origin allow-popups allow-scripts" referrerpolicy="no-referrer"></iframe>`
      : `<div class="plain">${linkify(v.text)}</div>`;
    const fromAddr = String(v.from?.addr || "").trim();
    const fromName = String(v.from?.name || "").trim();
    const senderLine = fromAddr
      ? `<button class="person sender-chip" type="button" data-action="show-person" data-name="${esc(fromName)}" data-addr="${esc(fromAddr)}" title="${esc(fromName ? `${fromName} <${fromAddr}>` : fromAddr)}"><span class="name">${esc(fromName || fromAddr)}</span>${fromName ? `<span class="addr">${esc(fromAddr)}</span>` : ""}</button><button class="icon-btn copy-addr-btn" type="button" data-action="copy-addr" data-addr="${esc(fromAddr)}" title="复制发件人邮箱 (${esc(fromAddr)})" aria-label="复制发件人邮箱">${icon("copy")}</button>`
      : `<span class="name">${esc(fromName || "(未知发件人)")}</span>`;
    card = `<div class="mail-card">
      <div class="mail-head">${avatar(fromName || fromAddr, fromAddr)}
        <div class="who"><div class="line1">${senderLine}</div>
        <div class="to">${toLine}</div></div>
        <div class="when">${esc(fmtDate(v.date || m.date, true))}</div>
      </div>${imgBar}${atts}
      <div class="mail-body">${body}</div>
    </div>
    ${role === "outbox" ? "" : `<div class="quick-reply-dock" role="region" aria-label="快速回复">
      <div class="quick-reply-modes" role="group" aria-label="回复方式">
        <button class="quick-reply-mode is-primary" type="button" data-action="reply"${wait}>${icon("reply")}<span>回复</span></button>
        <button class="quick-reply-mode" type="button" data-action="reply-all"${wait}>${icon("replyAll")}<span>全部回复</span></button>
        <button class="quick-reply-mode" type="button" data-action="forward"${wait}>${icon("forward")}<span>转发</span></button>
      </div>
      <button class="quick-reply-teaser" type="button" data-action="reply"${wait}><span>快速回复 ${esc(fromName || fromAddr || "发件人")}…</span><kbd aria-hidden="true">R</kbd></button>
    </div>`}`;
  }

  const privacyBadge = v?.html && !S.msgError
    ? (v.hasRemote && !canShowRemoteImages(m, v)
      ? `<span class="privacy-pill" title="零脚本沙箱隔离，并已拦截外部图片与追踪像素">${icon("shield")}<span>已拦截外部追踪</span></span>`
      : `<span class="privacy-pill" title="零脚本沙箱隔离，并自动剥离已读追踪像素">${icon("shield")}<span>隐私沙箱保护</span></span>`)
    : "";
  const bodyView = v && !S.msgError
    ? { source: window.MailBeaconSearch.source(m, v), subject: v.subject, html: v.html, text: v.text, partial: !!v.partial,
        remoteAllowed: canShowRemoteImages(m, v) } : null;
  const previousBody = r._bodyView;
  const markup = `${toolbar}<div class="read-scroll">
    <div class="subject-line"><h2>${esc(subject)}</h2>
      ${privacyBadge}
      <span class="flag-feedback" role="status">${pendingFlag ? esc(flagProgressLabel(pendingFlag)) : ""}</span>
      <button class="star-btn ${m.flagged ? "on" : ""}" data-action="star" aria-pressed="${!!m.flagged}" ${pendingFlag ? 'disabled aria-busy="true"' : ''} title="${pendingFlag ? flagProgressLabel(pendingFlag) : m.flagged ? "取消星标 (S)" : "加星标 (S)"}">${pendingFlag ? icon("refresh", "flag-saving") : icon("star")}</button></div>
    ${strip}${card}</div>`;
  const sameSource = !!(bodyView && previousBody && sameMailSource(bodyView.source, previousBody.source));
  const keptBody = sameSource
    && bodyView.html === previousBody.html && bodyView.text === previousBody.text
    && bodyView.partial === previousBody.partial
    && bodyView.remoteAllowed === previousBody.remoteAllowed
    && updateReaderAroundBody(r, markup);
  const prevFrameHeight = !keptBody && sameSource && previousBody?.html && bodyView?.html
    ? ($("#mail-frame", r)?.style?.height || "")
    : "";
  const prevScrollTop = !keptBody && sameSource
    ? ($(".read-scroll", r)?.scrollTop || 0)
    : 0;
  r.dataset.sig = sig;
  r._bodyView = bodyView;
  r._emptyRendered = false;
  if (!keptBody) {
    hideReaderLinkPreview();
    cancelReaderScroll();
    r.innerHTML = markup;
    const scrollEl = $(".read-scroll", r);
    scrollEl?.addEventListener?.("scroll", updateReaderFloatNav, { passive: true });
    if (readerEntry?.seq === openSeq && readerEntry.key === messageKey(m)) {
      readerEntry.startedAt ??= Date.now();
      applyReaderEntry(scrollEl, readerEntry.startedAt, 200);
    }
    if (v?.html) {
      if (prevFrameHeight) {
        const nextFrame = $("#mail-frame", r);
        if (nextFrame?.style) nextFrame.style.height = prevFrameHeight;
      }
      mountFrame(v, m);
    } else {
      readerImageAbort?.abort();
      readerImageAbort = null;
    }
    if (prevScrollTop > 0 && scrollEl) scrollEl.scrollTop = prevScrollTop;
  } else {
    $(".read-scroll", r)?.addEventListener?.("scroll", updateReaderFloatNav, { passive: true });
  }
  if (pendingStarPopKey && pendingStarPopKey !== messageKey(m)) {
    pendingStarPopKey = null;
  } else if (pendingStarPopKey && pendingStarPopKey === messageKey(m) && m.flagged && !pendingFlag) {
    pendingStarPopKey = null;
    const starBtn = $(".star-btn", r);
    if (starBtn?.classList) {
      starBtn.classList.add("is-popping");
      const clearPop = () => {
        clearTimeout(starBtn._popTimer);
        starBtn._popTimer = 0;
        starBtn.classList.remove("is-popping");
      };
      starBtn.addEventListener?.("animationend", clearPop, { once: true });
      const timer = setTimeout(clearPop, 350);
      timer?.unref?.();
      starBtn._popTimer = timer;
    }
  }
  syncReaderTranslation(r, m, v);
  highlightReaderSearch();
  renderReaderHint();
  updateReaderFloatNav();
  syncDockedComposeLayout();
  });
}

function highlightReaderSearch() {
  const reader = $("#reader"), query = searchActive() ? S.query : "";
  if (!reader) return;
  for (const root of reader.querySelectorAll?.('.subject-line h2, .mail-head .who, .mail-body .plain') || []) {
    window.MailBeaconSearch?.highlight?.(root, query);
  }
  const doc = $("#mail-frame", reader)?.contentDocument;
  if (doc?.body) window.MailBeaconSearch?.highlight?.(doc.body, query);
}

function linkify(text) {
  return esc(text).replace(/((?:https?:\/\/|mailto:|tel:)[^\s<>"']+[^\s<>"'.,;:!?)\]）。，])/gi, '<a href="$1" data-link="$1">$1</a>');
}

function fitMailFrame(frame, doc) {
  // A mail using vh/% plus padding can otherwise grow its iframe on every
  // ResizeObserver notification. Long mail stays available via iframe scrolling.
  const de = doc?.documentElement;
  if (!de) return;
  const outerW = frame.clientWidth || 0;
  if (frame._fitDoc !== doc || frame._fitLastOuterW !== outerW) {
    frame._fitDoc = doc;
    frame._fitLastOuterW = outerW;
    frame._fitOverflowLatched = false;
  }
  const winHNow = () => (
    Number.isFinite(doc.defaultView?.innerHeight)
      ? doc.defaultView.innerHeight
      : Number.isFinite(frame.clientHeight)
        ? frame.clientHeight
        : parseFloat(frame.style?.height)
  );
  const measureScrollH = () => {
    const deH = de.scrollHeight;
    const b = doc.body;
    const bodyScroll = Number.isFinite(b?.scrollHeight) ? b.scrollHeight : null;
    const bodyOffset = Number.isFinite(b?.offsetHeight) ? b.offsetHeight : null;
    const bodyH = (bodyScroll !== null || bodyOffset !== null)
      ? Math.max(bodyScroll || 0, bodyOffset || 0)
      : null;
    if (bodyH === null) return deH;
    const wh = winHNow();
    if (Number.isFinite(wh) && deH > wh + 1) return Math.max(deH, bodyH);
    return bodyH;
  };
  const measureHbar = () => {
    const winH = winHNow();
    if (Number.isFinite(winH) && Number.isFinite(de.clientHeight) && de.scrollWidth > de.clientWidth) {
      return Math.max(0, winH - de.clientHeight);
    }
    return 0;
  };
  let scrollH = measureScrollH();
  let hbar = measureHbar();
  if (scrollH + hbar > 8000) frame._fitOverflowLatched = true;
  let capped = !!frame._fitOverflowLatched;
  if (de.style) {
    const nextOverflowY = capped ? "auto" : "hidden";
    if (de.style.overflowY !== nextOverflowY) {
      de.style.overflowY = nextOverflowY;
      scrollH = measureScrollH();
      hbar = measureHbar();
      if (scrollH + hbar > 8000) {
        frame._fitOverflowLatched = true;
        capped = true;
        de.style.overflowY = "auto";
      }
    }
  }
  const height = Math.min(8000, Math.max(120, scrollH + hbar));
  const value = `${height}px`;
  if (frame.style.height !== value) frame.style.height = value;
}

function sizeMailImages(doc, fit, signal = null) {
  // WebKit can inflate an undecoded image when height:auto overrides its HTML
  // height. Keep that placeholder height until a real image ratio is available.
  const MAX_POLL_TICKS = 150;
  const MAX_POLL_MS = 15000;
  const pending = new Set();
  let pollTimer = null;
  let pollTicks = 0;
  let pollStartedAt = 0;
  const stopPoll = () => {
    if (pollTimer != null) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  };
  const syncSizePoller = () => {
    if (!signal?.aborted && pending.size > 0) activeImagePollers.add(poller);
    else activeImagePollers.delete(poller);
  };
  const pollPending = () => {
    pollTimer = null;
    if (signal?.aborted) {
      pending.clear();
      activeImagePollers.delete(poller);
      return;
    }
    if (isWindowSuspended()) {
      if (pending.size) suspendDirty.imagePolls = true;
      return;
    }
    let anyChanged = false;
    for (const img of [...pending]) {
      if (img.complete) {
        pending.delete(img);
        update(img);
        anyChanged = true;
      }
    }
    if (anyChanged) fit();
    pollTicks++;
    const elapsed = pollStartedAt ? (Date.now() - pollStartedAt) : 0;
    if (pending.size && pollTicks < MAX_POLL_TICKS && elapsed < MAX_POLL_MS && typeof setTimeout === "function") {
      pollTimer = setTimeout(pollPending, 80);
      pollTimer?.unref?.();
    } else {
      pending.clear();
      syncSizePoller();
    }
  };
  const poller = {
    pause() {
      stopPoll();
      if (pending.size && !signal?.aborted) suspendDirty.imagePolls = true;
    },
    resume() {
      if (signal?.aborted || !pending.size) {
        activeImagePollers.delete(poller);
        return;
      }
      if (isWindowSuspended()) {
        suspendDirty.imagePolls = true;
        return;
      }
      if (pollTimer == null && pollTicks < MAX_POLL_TICKS) {
        pollStartedAt = Date.now();
        pollPending();
      }
    },
  };
  signal?.addEventListener?.("abort", () => { stopPoll(); pending.clear(); activeImagePollers.delete(poller); }, { once: true });
  const trackPending = (img) => {
    if (img.complete || signal?.aborted || typeof doc.readyState !== "string" || typeof setTimeout !== "function") return;
    pending.add(img);
    syncSizePoller();
    if (isWindowSuspended()) {
      suspendDirty.imagePolls = true;
      return;
    }
    if (pollTimer == null) {
      pollTicks = 0;
      pollStartedAt = Date.now();
      pollTimer = setTimeout(pollPending, 80);
      pollTimer?.unref?.();
    }
  };
  const update = (img) => img.toggleAttribute("data-mailbeacon-loaded", img.complete && img.naturalWidth > 0);
  const changed = (e) => {
    if (e.target?.tagName !== "IMG") return;
    if (e.target.complete) {
      pending.delete(e.target);
      if (!pending.size) {
        stopPoll();
        syncSizePoller();
      }
    }
    update(e.target);
    fit();
  };
  const decoded = (img) => {
    update(img);
    trackPending(img);
    // Sandboxed WebKit frames do not reliably dispatch image events to outer
    // listeners. The decode promise also covers images loaded after frame.onload.
    if (img.decode) img.decode().then(() => changed({ target: img }), () => changed({ target: img }));
  };
  doc.addEventListener("load", changed, true);
  doc.addEventListener("error", changed, true);
  const mo = new MutationObserver((records) => {
    for (const img of new Set(records.map((record) => record.target))) {
      if (img.tagName === "IMG") decoded(img);
    }
  });
  mo.observe(doc.documentElement, { subtree: true, attributes: true, attributeFilter: ["src", "srcset", "sizes"] });
  signal?.addEventListener?.("abort", () => mo.disconnect?.(), { once: true });
  for (const img of doc.querySelectorAll("img")) decoded(img);
}

function keepMailFragment(e, link) {
  const href = link.getAttribute?.("href");
  if (!href?.startsWith("#")) return false;
  e.preventDefault();
  let id = href.slice(1);
  try { id = decodeURIComponent(id); } catch {}
  link.ownerDocument?.getElementById?.(id)?.scrollIntoView?.({ block: "nearest" });
  return true;
}


function suggestedImageName(src, fallback = "image.png") {
  if (!src) return fallback;
  if (/^data:image\/([a-z0-9.+-]+)/i.test(src)) {
    const ext = RegExp.$1.toLowerCase().replace("jpeg", "jpg").replace("svg+xml", "svg").replace("x-icon", "ico");
    return `inline-image.${ext}`;
  }
  try {
    const u = new URL(src);
    const tail = decodeURIComponent(u.pathname.split("/").pop() || "").trim();
    if (tail) return tail;
  } catch {}
  return fallback;
}

function collectFrameImages(doc) {
  const out = [];
  for (const img of doc?.querySelectorAll?.("img") || []) {
    if (isRemoteTrackingPixelImg(img)) continue;
    if (isHiddenInLayout(img, doc)) continue;
    const src = String(img.currentSrc || img.src || "").trim();
    if (!src || /^cid:/i.test(src)) continue;
    out.push({ el: img, src, alt: img.alt || "", name: img.alt || suggestedImageName(src) });
  }
  return out;
}

function openImageViewer(img, doc, accountId = null, returnFocusEl = null) {
  if (!img) return false;
  const src = String(img.currentSrc || img.src || "").trim();
  if (!src || /^cid:/i.test(src)) return false;
  const resolvedAccountId = accountId || S.sel?.accountId || (S.acct && S.acct !== "all" ? S.acct : null) || null;
  if (window.MailImageLightbox?.open) {
    const list = collectFrameImages(doc);
    const idx = Math.max(0, list.findIndex((item) => item.el === img || item.src === src));
    window.MailImageLightbox.open({
      images: list.length ? list.map(({ src: s, alt, name }) => ({ src: s, alt, name })) : [{ src, alt: img.alt || "", name: suggestedImageName(src) }],
      index: idx,
      accountId: resolvedAccountId,
      invoke,
      toast,
      onStateChange: () => syncNativeMenu(),
      returnFocusEl,
    });
    return true;
  }
  invoke("open_inline_image", resolvedAccountId ? { src, accountId: resolvedAccountId } : { src }).catch(fail);
  return true;
}

function openMailImage(e, doc = null, accountId = null, returnFocusEl = null) {
  const img = e.target?.closest?.("img");
  if (!img) return;
  const src = String(img.currentSrc || img.src || "").trim();
  if (!src || /^cid:/i.test(src)) return;
  e.preventDefault();
  openImageViewer(img, doc || img.ownerDocument, accountId, returnFocusEl);
}

const Q = () => window.MailBeaconQuote || window.MailPulseQuote;

function parseRemoteHttpUrlFallback(raw) {
  const s = String(raw || "").trim();
  if (!s) return null;
  let candidate = "";
  if (s.startsWith("//")) {
    if (s.startsWith("///") || s.length <= 2) return null;
    candidate = `https:${s}`;
  } else if (/^https?:\/\//i.test(s)) {
    candidate = s;
  } else {
    return null;
  }
  if (/[\u0000-\u001f\u007f]/.test(candidate)) return null;
  const authMatch = /^https?:\/\/([^/?#\\]*)/i.exec(candidate);
  const authority = authMatch ? authMatch[1] : "";
  if (!authority) return null;
  const atIdx = authority.lastIndexOf("@");
  const hostPort = atIdx >= 0 ? authority.slice(atIdx + 1) : authority;
  if (!hostPort || /[{}<>\\"\s]|%7[bd]/i.test(hostPort)) return null;
  const rawHost = hostPort.startsWith("[")
    ? (hostPort.indexOf("]") > 1 ? hostPort.slice(0, hostPort.indexOf("]") + 1) : "")
    : hostPort.split(":")[0];
  if (!rawHost) return null;

  const encoded = candidate.replace(/ /g, "%20");
  if (typeof URL === "function") {
    try {
      const parsed = new URL(encoded);
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
      const host = String(parsed.hostname || "").toLowerCase();
      if (!host || /[{}]|%7[bd]/i.test(host)) return null;
      return {
        url: candidate,
        host,
        path: String(parsed.pathname || "/").toLowerCase(),
        query: String(parsed.search || "").replace(/^\?/, "").toLowerCase(),
      };
    } catch {
      return null;
    }
  }
  const m = /^https?:\/\/(?:[^/?#@\\]*@)?(\[[^\]]+\]|[^/?#:[\]{}\s\\]+)(?::\d+)?(?=[/?#]|$)(\/[^?#]*)?(?:\?([^#]*))?/i.exec(encoded);
  if (!m) return null;
  const host = m[1].toLowerCase();
  if (!host || /[{}]|%7[bd]/i.test(host)) return null;
  return {
    url: candidate,
    host,
    path: (m[2] || "/").toLowerCase(),
    query: (m[3] || "").toLowerCase(),
  };
}

function hostMatchesFallback(host, domain) {
  return host === domain || host.endsWith("." + domain);
}

function stripCssImportantLocal(raw) {
  return String(raw ?? "").trim().toLowerCase().replace(/!\s*important\s*$/i, "").trim();
}

function parseHtmlDimLocal(raw) {
  const s = String(raw ?? "").trim().toLowerCase();
  if (!s || s === "auto") return null;
  if (s.endsWith("%")) {
    const n = Number(s.slice(0, -1).trim());
    if (!Number.isFinite(n)) return null;
    return n <= 0 ? { bound: 0, px: 0 } : { bound: 2, px: null };
  }
  const n = Number(s.endsWith("px") ? s.slice(0, -2).trim() : s);
  if (!Number.isFinite(n)) return null;
  if (n <= 0) return { bound: 0, px: 0 };
  return n <= 1 ? { bound: 1, px: n } : { bound: 2, px: n };
}

function parseCssDimLocal(raw) {
  const s = stripCssImportantLocal(raw);
  if (!s || /^(?:auto|none|initial|inherit|unset)$/.test(s)) return null;
  const m = /^([+-]?(?:\d+\.?\d*|\.\d+))\s*(px|pt|pc|cm|mm|in|rem|em|vw|vh|%)?$/.exec(s);
  if (!m) return null;
  const val = Number(m[1]), unit = m[2] || "";
  if (!Number.isFinite(val)) return null;
  if (val <= 0) return { bound: 0, px: 0 };
  if (!unit || unit === "px") return val <= 1 ? { bound: 1, px: val } : { bound: 2, px: val };
  return { bound: 2, px: null };
}

function parseCssOffsetPxLocal(raw) {
  const s = stripCssImportantLocal(raw);
  if (!s) return null;
  const m = /^([+-]?(?:\d+\.?\d*|\.\d+))\s*(px)?$/.exec(s);
  if (!m) return null;
  const val = Number(m[1]);
  return Number.isFinite(val) ? val : null;
}

function isClipRectZeroLocal(val) {
  const m = /^rect\(([^)]*)\)$/i.exec(val);
  if (!m) return false;
  const parts = m[1].split(/[\s,]+/).filter(Boolean);
  if (parts.length !== 4) return false;
  return parts.every((part) => {
    const num = part.endsWith("px") ? part.slice(0, -2) : part;
    const n = Number(num);
    return num !== "" && Number.isFinite(n) && n === 0;
  });
}

function isClipPathHiddenLocal(val) {
  const m = /^inset\(([^)]*)\)$/i.exec(val);
  if (!m) return false;
  const insetPart = m[1].split(/\bround\b/i)[0].trim();
  const tokens = insetPart.split(/\s+/).filter(Boolean);
  if (!tokens.length || tokens.length > 4) return false;
  const pct = (tok) => {
    if (!tok.endsWith("%")) return null;
    const n = Number(tok.slice(0, -1).trim());
    return Number.isFinite(n) ? n : null;
  };
  const pairHidden = (a, b) => {
    const pa = pct(a), pb = pct(b);
    if (pa != null && pb != null) return pa + pb >= 100;
    if (pa != null) return pa >= 100;
    if (pb != null) return pb >= 100;
    return false;
  };
  if (tokens.length === 1) { const a = pct(tokens[0]); return a != null && a >= 50; }
  if (tokens.length === 2) {
    const tb = pct(tokens[0]), lr = pct(tokens[1]);
    return (tb != null && tb >= 50) || (lr != null && lr >= 50);
  }
  if (tokens.length === 3) {
    const lr = pct(tokens[1]);
    return pairHidden(tokens[0], tokens[2]) || (lr != null && lr >= 50);
  }
  return pairHidden(tokens[0], tokens[2]) || pairHidden(tokens[1], tokens[3]);
}

function resolveAxisDimLocal(raw, min, max) {
  let eff = raw || null;
  if (max) {
    if (max.bound === 0) eff = max;
    else if (max.bound === 1) {
      if (eff?.bound !== 0) eff = max;
    } else if (eff && max.px != null && eff.px != null && max.px < eff.px) {
      eff = { bound: eff.bound, px: max.px };
    }
  }
  if (min && min.bound === 2) {
    if (eff && min.px != null && eff.px != null && eff.px >= min.px) {
      eff = { bound: 2, px: eff.px };
    } else {
      eff = min;
    }
  }
  return eff;
}

function splitCssDeclsLocal(source) {
  const parts = [];
  let start = 0, quote = "", round = 0;
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    if (c === "\\") { i++; continue; }
    if (quote) { if (c === quote) quote = ""; continue; }
    if (c === '"' || c === "'") { quote = c; continue; }
    if (c === "(") round++;
    else if (c === ")" && round > 0) round--;
    else if (c === ";" && !round) { parts.push(source.slice(start, i)); start = i + 1; }
  }
  parts.push(source.slice(start));
  return parts;
}

function inspectInlineStyleLocal(styleStr) {
  const stripped = String(styleStr || "").replace(/\/\*[\s\S]*?\*\//g, "");
  let rawW = null, maxW = null, minW = null;
  let rawH = null, maxH = null, minH = null;
  let display = "", visibility = "", opacity = null;
  let position = "";
  const offsets = { left: null, top: null, right: null, bottom: null };
  let marginLeft = null, marginTop = null, textIndent = null;
  let clipHidden = false, clipPathHidden = false;
  let overflowX = "", overflowY = "";

  for (const decl of splitCssDeclsLocal(stripped)) {
    const idx = decl.indexOf(":");
    if (idx < 1) continue;
    const prop = decl.slice(0, idx).trim().toLowerCase();
    const rawVal = decl.slice(idx + 1);
    const val = stripCssImportantLocal(rawVal);
    if (prop === "width") { const d = parseCssDimLocal(rawVal); if (d) rawW = d; }
    else if (prop === "height") { const d = parseCssDimLocal(rawVal); if (d) rawH = d; }
    else if (prop === "max-width") { const d = parseCssDimLocal(rawVal); if (d) maxW = d; }
    else if (prop === "max-height") { const d = parseCssDimLocal(rawVal); if (d) maxH = d; }
    else if (prop === "min-width") { const d = parseCssDimLocal(rawVal); if (d) minW = d; }
    else if (prop === "min-height") { const d = parseCssDimLocal(rawVal); if (d) minH = d; }
    else if (prop === "display") display = val;
    else if (prop === "visibility") visibility = val;
    else if (prop === "opacity" && val !== "") {
      const op = val.endsWith("%") ? Number(val.slice(0, -1).trim()) : Number(val);
      if (Number.isFinite(op)) opacity = op;
    } else if (prop === "position") position = val;
    else if (prop === "left" || prop === "top" || prop === "right" || prop === "bottom") {
      offsets[prop] = parseCssOffsetPxLocal(rawVal);
    } else if (prop === "margin-left") marginLeft = parseCssOffsetPxLocal(rawVal);
    else if (prop === "margin-top") marginTop = parseCssOffsetPxLocal(rawVal);
    else if (prop === "text-indent") textIndent = parseCssOffsetPxLocal(rawVal);
    else if (prop === "clip") clipHidden = isClipRectZeroLocal(val);
    else if (prop === "clip-path") clipPathHidden = isClipPathHiddenLocal(val);
    else if (prop === "overflow") {
      const parts = val.split(/\s+/).filter(Boolean);
      if (parts.length) { overflowX = parts[0]; overflowY = parts[1] || parts[0]; }
    } else if (prop === "overflow-x") overflowX = val;
    else if (prop === "overflow-y") overflowY = val;
  }

  const hidden = display === "none"
    || visibility === "hidden"
    || visibility === "collapse"
    || (opacity != null && opacity <= 0);
  const posOffscreen = (position === "absolute" || position === "fixed")
    && Object.values(offsets).some((n) => n != null && (n <= -500 || n >= 5000));
  const negFlowOffscreen = (marginLeft != null && marginLeft <= -500)
    || (marginTop != null && marginTop <= -500)
    || (textIndent != null && textIndent <= -500);
  const hasClipOverflow = overflowX === "hidden" || overflowX === "clip" || overflowY === "hidden" || overflowY === "clip";

  return {
    rawW, maxW, minW, rawH, maxH, minH,
    hidden,
    offscreen: posOffscreen || negFlowOffscreen || clipHidden || clipPathHidden,
    hasClipOverflow,
  };
}

function normalizeRemoteImageUrl(raw) {
  const q = Q();
  if (q?.normalizeRemoteImageUrl) return q.normalizeRemoteImageUrl(raw);
  const parsed = parseRemoteHttpUrlFallback(raw);
  return parsed ? parsed.url : "";
}

function isKnownOpenTrackerUrl(raw) {
  const q = Q();
  if (q?.isKnownOpenTrackerUrl) return q.isKnownOpenTrackerUrl(raw);
  const parsed = parseRemoteHttpUrlFallback(raw);
  if (!parsed) return false;
  const { host, path, query } = parsed;
  if (
    hostMatchesFallback(host, "emltrk.com")
    || hostMatchesFallback(host, "eoapxl.com")
    || hostMatchesFallback(host, "awstrack.me")
    || hostMatchesFallback(host, "mmstat.com")
    || host.includes(".open.kit-mail")
  ) {
    return true;
  }
  if ((hostMatchesFallback(host, "suredeliverses.com") || hostMatchesFallback(host, "qcloudmail.com")) && path.includes("/api/webhook")) {
    return true;
  }
  if (
    path.includes("/wf/open")
    || path.includes("/track/open")
    || path.includes("/notifications/beacon/")
    || path.includes("/email_open_log_pic")
    || path.includes("/registeremailopened")
    || path.includes("/trace/v1/report")
  ) {
    return true;
  }
  if (hostMatchesFallback(host, "mail.qq.com") && path === "/info/report") return true;
  if (hostMatchesFallback(host, "mail.qq.com") && path === "/cgi-bin/do" && (query.includes("kv=") || query.includes("action="))) return true;
  if (hostMatchesFallback(host, "mail.qq.com") && path === "/cgi-bin/get_buss_card" && query.includes("kvstring=")) return true;
  if (hostMatchesFallback(host, "rl.mail.qq.com") && path === "/cgi-bin/getinvestigate") return true;
  if (host === "work.weixin.qq.com" && path === "/wework_admin/report") return true;
  if ((host === "outsideapple.apple.com" || host === "c.apple.com") && path.startsWith("/img/apple_email_link/spacer")) return true;
  if (host === "xp.apple.com" && path.startsWith("/report/")) return true;
  if (host === "notifications.google.com" && (path.startsWith("/g/img/") || path.startsWith("/g/proof/img/"))) return true;
  if (host === "notifications.googleapis.com" && path.startsWith("/email/t/")) return true;
  if (host === "rover.ebay.com" && path.startsWith("/roveropen/")) return true;
  if (hostMatchesFallback(host, "emarsys.net") && path.startsWith("/img/") && path.endsWith(".gif")) return true;
  if (host === "track.smtp2go.net" && path.startsWith("/open/")) return true;
  if (path === "/pub/as" && query.includes("_ei_=") && query.includes("_ri_=")) return true;
  if (hostMatchesFallback(host, "cgbchina.com.cn") && path === "/s.html") return true;
  if (host === "kcart.alipay.com" && path === "/web/bi.do") return true;
  if (host === "t.myvisualiq.net" && path.startsWith("/impression_pixel")) return true;
  if (host === "tapestry.tapad.com" && path.startsWith("/tapestry/")) return true;
  if (host === "ping.mm.taou.com" && path.startsWith("/maimai/recall/")) return true;
  return false;
}

function collectRemoteCandidatesFallback(getAttr) {
  const candidates = [];
  for (const name of ["src", "data-mp-remote-src", "data-src", "data-original"]) {
    const parsed = parseRemoteHttpUrlFallback(getAttr(name));
    if (parsed) candidates.push(parsed);
  }
  const srcset = String(getAttr("srcset") || "");
  if (srcset) {
    for (const part of srcset.split(",")) {
      const token = part.trim().split(/\s+/)[0] || "";
      const parsed = parseRemoteHttpUrlFallback(token);
      if (parsed) candidates.push(parsed);
    }
  }
  return candidates;
}

function countDescendantImgsLocal(el) {
  if (!el) return 0;
  if (typeof el.querySelectorAll === "function") return el.querySelectorAll("img").length;
  if (!Array.isArray(el.children)) return 2;
  let count = 0;
  const stack = [...el.children];
  while (stack.length) {
    const node = stack.pop();
    if (!node) continue;
    if (String(node.localName || node.tagName || "").toLowerCase() === "img") count++;
    if (Array.isArray(node.children)) for (const c of node.children) stack.push(c);
  }
  return count;
}

function inspectElementAncestorsLocal(img) {
  let insideLink = false;
  let offscreenAncestor = false;
  let unhookedHiddenSingleImgAncestor = false;
  let cur = img?.parentElement || img?.parentNode || null;
  let depth = 0;
  while (cur && depth < 64) {
    depth++;
    const tag = String(cur.localName || cur.tagName || "").toLowerCase();
    if (!tag || tag === "#document" || tag === "#document-fragment" || tag === "body" || tag === "html" || tag === "mailpulse-body") {
      break;
    }
    if (tag === "a") insideLink = true;
    const getAncAttr = (name) => (typeof cur.getAttribute === "function" ? (cur.getAttribute(name) || "") : (cur.attributes?.[name] || ""));
    const styleAttr = getAncAttr("style");
    if (styleAttr) {
      const st = inspectInlineStyleLocal(styleAttr);
      const ancEffW = resolveAxisDimLocal(st.rawW, st.minW, st.maxW);
      const ancEffH = resolveAxisDimLocal(st.rawH, st.minH, st.maxH);
      const ancCollapsed = st.hasClipOverflow && (ancEffW?.bound === 0 || ancEffH?.bound === 0);
      if (st.offscreen) offscreenAncestor = true;
      if (!unhookedHiddenSingleImgAncestor && (st.hidden || ancCollapsed)) {
        const ancHasHook = Boolean(String(getAncAttr("class") || cur.className || "").trim() || String(getAncAttr("id") || cur.id || "").trim());
        if (!ancHasHook) {
          const hasText = Boolean(String(cur.textContent || "").trim());
          if (!hasText && countDescendantImgsLocal(cur) === 1) {
            unhookedHiddenSingleImgAncestor = true;
          }
        }
      }
    }
    cur = cur.parentElement || cur.parentNode || null;
  }
  return { insideLink, offscreenAncestor, unhookedHiddenSingleImgAncestor };
}

function isRemoteTrackingPixelByAttrs(getAttr, hasAttr, ctx = null) {
  const q = Q();
  if (q?.isRemoteTrackingPixelByAttrs) return q.isRemoteTrackingPixelByAttrs(getAttr, hasAttr, ctx);
  const candidates = collectRemoteCandidatesFallback(getAttr);
  if (!candidates.length) return false;
  if (hasAttr("data-tracking") || candidates.some((c) => isKnownOpenTrackerUrl(c.url))) return true;

  const st = inspectInlineStyleLocal(getAttr("style"));
  const effWDim = resolveAxisDimLocal(st.rawW || parseHtmlDimLocal(getAttr("width")), st.minW, st.maxW);
  const effHDim = resolveAxisDimLocal(st.rawH || parseHtmlDimLocal(getAttr("height")), st.minH, st.maxH);
  const effW = effWDim ? effWDim.bound : null;
  const effH = effHDim ? effHDim.bound : null;
  const hasLarge = effW === 2 || effH === 2;
  const hasHook = Boolean(String(getAttr("class") || "").trim() || String(getAttr("id") || "").trim());
  const hasAlt = Boolean(String(getAttr("alt") || "").trim());
  const insideLink = Boolean(ctx?.insideLink);

  if ((effW === 0 || effW === 1) && (effH === 0 || effH === 1)) return true;
  if (st.offscreen && !hasLarge && !hasAlt && !insideLink) return true;
  if ((st.hidden || effW === 0 || effH === 0) && !hasLarge && !hasHook && !hasAlt) return true;
  if (((effW === 1 && effH === null) || (effH === 1 && effW === null)) && !hasHook && !hasAlt && !insideLink) return true;
  const isWebpower = candidates.some((c) => (c.path === "/x/p" || c.path === "/x/p/") && c.query.trim().length > 0);
  const dimsUnsetOrLe5 = (!effWDim || (effWDim.px != null && effWDim.px <= 5))
    && (!effHDim || (effHDim.px != null && effHDim.px <= 5));
  if (isWebpower && dimsUnsetOrLe5 && !hasAlt && !insideLink) return true;
  const primaryPath = candidates[0].path;
  if ((primaryPath.endsWith(".html") || primaryPath.endsWith(".htm")) && !hasLarge && !hasHook && !hasAlt && !insideLink) return true;
  if (ctx?.offscreenAncestor && !hasLarge && !hasAlt && !insideLink) return true;
  if (ctx?.unhookedHiddenSingleImgAncestor && !hasHook && !hasAlt && !insideLink) {
    const isTiny3x1 = effWDim?.px != null && effHDim?.px != null
      && effWDim.px <= 3 && effHDim.px <= 3
      && (effWDim.px <= 1 || effHDim.px <= 1);
    if (!hasLarge || isTiny3x1) return true;
  }
  return false;
}

function isRemoteTrackingPixelImg(img) {
  const q = Q();
  if (q?.isRemoteTrackingPixelImg) return q.isRemoteTrackingPixelImg(img);
  if (!img) return false;
  const getAttr = (name) => {
    if (typeof img.getAttribute === "function") {
      const v = img.getAttribute(name);
      if (v != null && v !== "") return v;
    }
    if (name === "src") return img.src || "";
    if (name === "srcset") return img.srcset || "";
    if (name === "data-mp-remote-src") return img.dataset?.mpRemoteSrc || "";
    if (name === "data-src") return img.dataset?.src || "";
    if (name === "data-original") return img.dataset?.original || "";
    if (name === "alt") return img.alt || "";
    if (name === "class") return img.className || "";
    if (name === "id") return img.id || "";
    return "";
  };
  const hasAttr = (name) => typeof img.hasAttribute === "function"
    ? img.hasAttribute(name)
    : (name === "data-tracking" && img.dataset?.tracking !== undefined);
  return isRemoteTrackingPixelByAttrs(getAttr, hasAttr, inspectElementAncestorsLocal(img));
}

function decodeHtmlEntitiesFallback(str) {
  return String(str || "").replace(/&(?:#x([0-9a-f]+)|#(\d+)|(amp|quot|apos|lt|gt));/gi, (m, hex, dec, named) => {
    if (hex) {
      const cp = parseInt(hex, 16);
      return cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : m;
    }
    if (dec) {
      const cp = parseInt(dec, 10);
      return cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : m;
    }
    switch (named.toLowerCase()) {
      case "amp": return "&";
      case "quot": return '"';
      case "apos": return "'";
      case "lt": return "<";
      case "gt": return ">";
      default: return m;
    }
  });
}

function stripCssTrackerUrlsFallback(source) {
  const input = String(source || "");
  if (!input || !/url|\\75|\\55|\\72|\\52|\\6c|\\4c/i.test(input)) return input;
  const decodeCssSimple = (v) => v.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\\([0-9a-f]{1,6})(?:\r\n|[\t\n\r\f ])?|\\([^\r\n\f])/gi, (_, hex, ch) => {
    const pt = hex ? parseInt(hex, 16) : 0;
    return hex ? (pt > 0 && pt <= 0x10ffff ? String.fromCodePoint(pt) : "\ufffd") : ch;
  });
  let out = "", quote = "", i = 0;
  while (i < input.length) {
    const ch = input[i];
    if (!quote && ch === "/" && input[i + 1] === "*") {
      const end = input.indexOf("*/", i + 2);
      const next = end >= 0 ? end + 2 : input.length;
      out += input.slice(i, next);
      i = next;
      continue;
    }
    if (quote) {
      if (ch === "\\" && i + 1 < input.length) { out += input.slice(i, i + 2); i += 2; continue; }
      if (ch === quote) quote = "";
      out += ch; i++; continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; out += ch; i++; continue; }
    if (!i || !/[a-z0-9_-]/i.test(input[i - 1])) {
      const fnMatch = /^((?:[a-z_-]|\\[0-9a-f]{1,6}(?:\r\n|[\t\n\r\f ])?|\\[^\r\n\f])+)\s*\(/i.exec(input.slice(i));
      if (fnMatch && decodeCssSimple(fnMatch[1]).toLowerCase() === "url") {
        const rest = input.slice(i + fnMatch[0].length);
        const argMatch = /^\s*(?:"((?:\\.|[^"\\\r\n])*)"|'((?:\\.|[^'\\\r\n])*)'|([^)'"\s]*))\s*\)/.exec(rest);
        if (argMatch) {
          const decodedInner = decodeCssSimple(argMatch[1] ?? argMatch[2] ?? argMatch[3] ?? "").trim();
          const fullLen = fnMatch[0].length + argMatch[0].length;
          out += isKnownOpenTrackerUrl(decodedInner) ? "none" : input.slice(i, i + fullLen);
          i += fullLen;
          continue;
        }
      }
    }
    out += ch; i++;
  }
  return out;
}

function stripRemoteTrackingPixelsHtml(html) {
  const q = Q();
  if (q?.stripRemoteTrackingPixelsHtml) return q.stripRemoteTrackingPixelsHtml(html);
  const source = String(html || "");
  if (!source || (!/<img\b/i.test(source) && !/<style\b/i.test(source))) return source;
  let anchorDepth = 0;
  return source.replace(
    /<!--[\s\S]*?(?:-->|$)|(<style\b(?:[^>"']|"[^"]*"|'[^']*')*>)([\s\S]*?)(<\/style\s*>)|<(\/?)a(?=[\s/>])(?:[^>"']|"[^"]*"|'[^']*')*>|<img\b(?:[^>"']|"[^"]*"|'[^']*')*>/gi,
    (match, styleOpen, styleBody, styleClose, aClose) => {
      if (match.startsWith("<!--")) return match;
      if (styleOpen) return styleOpen + stripCssTrackerUrlsFallback(styleBody) + styleClose;
      if (aClose !== undefined) {
        if (aClose === "/") anchorDepth = Math.max(0, anchorDepth - 1);
        else if (!match.endsWith("/>")) anchorDepth++;
        return match;
      }
      const attrs = new Map();
      const present = new Set();
      const re = /([a-zA-Z_:][\w:.-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
      let m;
      let first = true;
      while ((m = re.exec(match)) !== null) {
        if (first) { first = false; continue; }
        const key = m[1].toLowerCase();
        present.add(key);
        const val = decodeHtmlEntitiesFallback(m[2] ?? m[3] ?? m[4] ?? "");
        if (!attrs.has(key)) attrs.set(key, val);
      }
      return isRemoteTrackingPixelByAttrs((k) => attrs.get(k) || "", (k) => present.has(k), { insideLink: anchorDepth > 0 }) ? "" : match;
    }
  );
}

function parseZeroPxCss(val) {
  const s = String(val ?? "").trim().toLowerCase();
  if (!s || s === "none" || s === "auto" || s === "initial" || s === "inherit" || s === "unset") return false;
  const m = /^([+-]?(?:\d+\.?\d*|\.\d+))\s*(px|%|em|rem|pt|vh|vw)?$/.exec(s);
  if (!m) return false;
  const n = Number(m[1]);
  return Number.isFinite(n) && n <= 0;
}

function explicitZeroAxes(el) {
  const rawStyle = typeof el?.getAttribute === "function" ? (el.getAttribute("style") || "") : (el?.attributes?.style || "");
  const st = rawStyle ? inspectInlineStyleLocal(rawStyle) : null;
  const htmlW = parseHtmlDimLocal(typeof el?.getAttribute === "function" ? el.getAttribute("width") : el?.attributes?.width);
  const htmlH = parseHtmlDimLocal(typeof el?.getAttribute === "function" ? el.getAttribute("height") : el?.attributes?.height);
  const effW = resolveAxisDimLocal(st?.rawW || htmlW, st?.minW || null, st?.maxW || null);
  const effH = resolveAxisDimLocal(st?.rawH || htmlH, st?.minH || null, st?.maxH || null);
  const s = el?.style && typeof el.style === "object" ? el.style : null;
  return {
    zeroW: effW?.bound === 0 || (s ? (parseZeroPxCss(s.width) || parseZeroPxCss(s.maxWidth)) : false),
    zeroH: effH?.bound === 0 || (s ? (parseZeroPxCss(s.height) || parseZeroPxCss(s.maxHeight)) : false),
  };
}

function isHiddenByComputedStyle(cs, el) {
  if (!cs) return false;
  const display = String(cs.display || "").trim().toLowerCase();
  if (display === "none") return true;
  const visibility = String(cs.visibility || "").trim().toLowerCase();
  if (visibility === "hidden" || visibility === "collapse") return true;
  const rawOpacity = String(cs.opacity ?? "").trim().toLowerCase();
  if (rawOpacity !== "") {
    const op = rawOpacity.endsWith("%") ? parseFloat(rawOpacity.slice(0, -1)) : parseFloat(rawOpacity);
    if (Number.isFinite(op) && op <= 0) return true;
  }

  const ovTokens = `${cs.overflow || ""} ${cs.overflowX || ""} ${cs.overflowY || ""}`.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const hasClipOv = ovTokens.includes("hidden") || ovTokens.includes("clip");
  if (hasClipOv) {
    if (parseZeroPxCss(cs.maxHeight) || parseZeroPxCss(cs.maxWidth)) return true;
    const usedZeroW = parseZeroPxCss(cs.width);
    const usedZeroH = parseZeroPxCss(cs.height);
    if (usedZeroW || usedZeroH) {
      // Used `height: 0px` / `width: 0px` occurs naturally on visible `overflow: hidden`
      // card wrappers and UA `img { overflow: clip }` while an un-dimensioned image is
      // pending or broken. Require an explicitly authored zero dimension on that axis.
      const { zeroW, zeroH } = explicitZeroAxes(el);
      if ((usedZeroW && zeroW) || (usedZeroH && zeroH)) return true;
    }
  }

  const pos = String(cs.position || "").trim().toLowerCase();
  if (pos === "absolute" || pos === "fixed") {
    for (const prop of ["left", "top", "right", "bottom"]) {
      const n = parseCssOffsetPxLocal(cs[prop]);
      if (n != null && (n <= -500 || n >= 5000)) return true;
    }
  }
  for (const prop of ["marginLeft", "marginTop", "textIndent"]) {
    const n = parseCssOffsetPxLocal(cs[prop]);
    if (n != null && n <= -500) return true;
  }
  const clip = String(cs.clip || "").trim().toLowerCase();
  if (clip && isClipRectZeroLocal(clip)) return true;
  const clipPath = String(cs.clipPath || "").trim().toLowerCase();
  if (clipPath && isClipPathHiddenLocal(clipPath)) return true;
  return false;
}

function isHiddenByInlineStyle(el) {
  if (!el) return false;
  const rawStyle = typeof el.getAttribute === "function" ? (el.getAttribute("style") || "") : (el.attributes?.style || "");
  if (rawStyle) {
    const st = inspectInlineStyleLocal(rawStyle);
    if (st.hidden || st.offscreen) return true;
    if (st.hasClipOverflow) {
      const effW = resolveAxisDimLocal(st.rawW, st.minW, st.maxW);
      const effH = resolveAxisDimLocal(st.rawH, st.minH, st.maxH);
      if (effW?.bound === 0 || effH?.bound === 0) return true;
    }
  }
  const s = el.style;
  if (s && typeof s === "object") {
    if (isHiddenByComputedStyle(s, el)) return true;
  }
  return false;
}

function isHiddenInLayout(img, doc) {
  if (!img) return false;
  const view = doc?.defaultView || img?.ownerDocument?.defaultView || null;
  const getCS = typeof view?.getComputedStyle === "function" ? view.getComputedStyle.bind(view) : null;
  const body = doc?.body || img?.ownerDocument?.body || null;
  let el = img;
  let depth = 0;
  while (el && depth < 64) {
    depth++;
    const tag = String(el.localName || el.tagName || "").toLowerCase();
    if (tag === "html" || tag === "#document") break;
    if (getCS) {
      try {
        const cs = getCS(el);
        if (isHiddenByComputedStyle(cs, el)) return true;
      } catch {
        if (isHiddenByInlineStyle(el)) return true;
      }
    } else {
      if (isHiddenByInlineStyle(el)) return true;
    }
    if (el === body || tag === "body") break;
    el = el.parentElement || el.parentNode || null;
  }
  return false;
}

const DIRECT_IMAGE_STALL_MS = 8000;

function createFrameAbortController() {
  if (typeof AbortController === "function") return new AbortController();
  const listeners = new Set();
  const signal = {
    aborted: false,
    addEventListener(type, fn) { if (type === "abort" && typeof fn === "function") listeners.add(fn); },
    removeEventListener(type, fn) { if (type === "abort") listeners.delete(fn); },
  };
  return {
    signal,
    abort() {
      if (signal.aborted) return;
      signal.aborted = true;
      for (const fn of [...listeners]) { listeners.delete(fn); fn(); }
    },
  };
}

function observeMailDocumentResize(doc, fit, signal = null) {
  if (typeof ResizeObserver !== "function" || !doc?.documentElement) return null;
  const observer = new ResizeObserver(fit);
  observer.observe(doc.documentElement);
  if (doc.body?.nodeType === 1) {
    observer.observe(doc.body);
    for (const child of doc.body.children || []) {
      if (child?.nodeType === 1) observer.observe(child);
    }
  }
  signal?.addEventListener?.("abort", () => observer.disconnect?.(), { once: true });
  return observer;
}

/**
 * Initialize a srcdoc iframe as soon as its new HTML document finishes parsing
 * (DOMContentLoaded / interactive) instead of waiting for slow external images
 * or tracking pixels to finish blocking frame.onload.
 */
function bindFrameLifecycle(frame, initialDoc, { signal = null, onReady, onLoad = null } = {}) {
  let mountedDoc = null;
  let domReadyWatched = null;
  let pollTimer = null;
  let polls = 0;
  const stopPoll = () => {
    if (pollTimer != null) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  };
  signal?.addEventListener?.("abort", stopPoll, { once: true });
  const initDoc = (doc) => {
    if (!doc || signal?.aborted || frame.isConnected === false) return false;
    if (doc === mountedDoc) return false;
    mountedDoc = doc;
    stopPoll();
    onReady(doc);
    return true;
  };
  const inspectCandidate = () => {
    pollTimer = null;
    if (signal?.aborted || frame.isConnected === false || ++polls > 300) return;
    const doc = frame.contentDocument;
    if (doc && doc !== initialDoc) {
      if (doc.readyState === "loading") {
        // Note: WKWebView suppresses DOMContentLoaded listeners inside script-src 'none'
        // frames, so attach DOMContentLoaded for standard engines AND keep polling readyState.
        if (domReadyWatched !== doc) {
          domReadyWatched = doc;
          doc.addEventListener?.("DOMContentLoaded", () => initDoc(doc), { once: true });
        }
      } else if (doc.documentElement && doc.body) {
        initDoc(doc);
        return;
      }
    }
    pollTimer = setTimeout(inspectCandidate, polls <= 4 ? 4 : 16);
    pollTimer?.unref?.();
  };
  frame.onload = () => {
    stopPoll();
    if (signal?.aborted || frame.isConnected === false) return;
    const doc = frame.contentDocument;
    if (!doc) return;
    const firstInit = initDoc(doc);
    onLoad?.(doc, { firstInit });
  };
  if (initialDoc && typeof initialDoc.readyState === "string" && typeof setTimeout === "function") {
    pollTimer = setTimeout(inspectCandidate, 0);
    pollTimer?.unref?.();
  }
}

async function hydrateRemoteImages(doc, accountId, signal, { onStatus = null, forceRetry = false, registerFrameLoad = null } = {}) {
  if (!doc?.querySelectorAll) return;
  const imgs = [...(doc.querySelectorAll("img") || [])];
  const useProxy = !!account(accountId)?.proxy?.enabled;
  const hasDecodedRealImage = (img) => {
    if (!(img?.complete && img.naturalWidth > 0)) return false;
    const rawAttr = typeof img.getAttribute === "function" ? (img.getAttribute("src") || "") : "";
    const cur = String(rawAttr || img.currentSrc || img.src || "").trim();
    if (!cur || cur.startsWith("about:")) return false;
    if (cur.startsWith("data:") && cur.length < 200 && !img.dataset?.mpHydrated) return false;
    return true;
  };
  const remoteEntries = [];
  // 两阶段读写分离：先统一读布局/样式判断追踪像素与隐藏图片，再统一写 DOM，避免循环内读写交替引发样式重算抖动。
  const trackers = [];
  const visibleImgs = [];
  for (const img of imgs) {
    if (isRemoteTrackingPixelImg(img)) {
      trackers.push(img);
    } else if (!isHiddenInLayout(img, doc)) {
      visibleImgs.push(img);
    }
  }
  for (const img of trackers) img.remove?.();
  for (const img of visibleImgs) {
    const getAttr = (name) => typeof img.getAttribute === "function" ? (img.getAttribute(name) || "") : "";
    const curSrc = String(getAttr("src") || img.src || "").trim();
    const lazyCandidate = normalizeRemoteImageUrl(
      img.dataset?.mpOriginalSrc || getAttr("data-mp-remote-src") || getAttr("data-src") || getAttr("data-original")
    );
    let url = normalizeRemoteImageUrl(curSrc);
    const willAssignLazy = !url && lazyCandidate && (!curSrc || curSrc.startsWith("about:") || (curSrc.startsWith("data:") && curSrc.length < 200));
    if (willAssignLazy) {
      url = lazyCandidate;
    } else if (curSrc.startsWith("//")) {
      url = normalizeRemoteImageUrl(curSrc);
    }
    if (!url) continue;
    const wasFailed = img.dataset?.mpFailed === "1";
    if (forceRetry && hasDecodedRealImage(img) && !wasFailed) continue;
    if (String(getAttr("loading") || img.loading || "").trim().toLowerCase() === "lazy") {
      img.removeAttribute?.("loading");
    }
    if ((willAssignLazy || curSrc.startsWith("//")) && !useProxy && !/^http:\/\//i.test(url) && !forceRetry) {
      try { img.src = url; } catch {}
    }
    if (img.dataset) {
      img.dataset.mpOriginalSrc ||= url;
      if (forceRetry) delete img.dataset.mpFailed;
    }
    remoteEntries.push({ img, url });
  }
  if (!remoteEntries.length) {
    onStatus?.({ state: "loaded", failed: 0, pending: 0 });
    return;
  }

  const MAX_FETCH_CONCURRENCY = 6;
  let pendingDirect = 0;
  let failedCount = 0;
  let fetchRunning = 0;
  let activeWorkers = 0;
  const fetchQueue = [];
  const workerPromises = new Set();
  const DIRECT_POLL_MAX_TICKS = 150;
  const DIRECT_POLL_MAX_MS = 15000;
  const directChecks = new Set();
  let directPollTimer = null;
  let directPollTicks = 0;
  let directPollStartedAt = 0;
  const stopDirectPoll = () => {
    if (directPollTimer != null) {
      clearTimeout(directPollTimer);
      directPollTimer = null;
    }
  };
  const syncDirectPoller = () => {
    if (!signal?.aborted && directChecks.size > 0) activeImagePollers.add(directPoller);
    else activeImagePollers.delete(directPoller);
  };
  const addDirectCheck = (fn) => {
    if (signal?.aborted) return;
    directChecks.add(fn);
    syncDirectPoller();
  };
  const removeDirectCheck = (fn) => {
    directChecks.delete(fn);
    if (!directChecks.size) {
      stopDirectPoll();
      activeImagePollers.delete(directPoller);
    }
  };
  const clearDirectChecks = () => {
    stopDirectPoll();
    directChecks.clear();
    activeImagePollers.delete(directPoller);
  };
  const sweepDirect = () => {
    for (const check of [...directChecks]) check();
  };
  const ensureDirectPoll = (isContinuation = false) => {
    if (!directChecks.size || directPollTimer != null || signal?.aborted || typeof setTimeout !== "function") return;
    syncDirectPoller();
    if (isWindowSuspended()) {
      suspendDirty.imagePolls = true;
      return;
    }
    if (!isContinuation) {
      directPollTicks = 0;
      directPollStartedAt = Date.now();
    }
    if (directPollTicks >= DIRECT_POLL_MAX_TICKS || (Date.now() - directPollStartedAt) >= DIRECT_POLL_MAX_MS) {
      clearDirectChecks();
      return;
    }
    directPollTimer = setTimeout(() => {
      directPollTimer = null;
      if (signal?.aborted) {
        clearDirectChecks();
        return;
      }
      if (isWindowSuspended()) {
        if (directChecks.size) suspendDirty.imagePolls = true;
        return;
      }
      directPollTicks++;
      sweepDirect();
      if (directChecks.size) {
        if (directPollTicks < DIRECT_POLL_MAX_TICKS && (Date.now() - directPollStartedAt) < DIRECT_POLL_MAX_MS) {
          ensureDirectPoll(true);
        } else {
          clearDirectChecks();
        }
      } else {
        syncDirectPoller();
      }
    }, 100);
    directPollTimer?.unref?.();
  };
  const directPoller = {
    pause() {
      stopDirectPoll();
      if (directChecks.size && !signal?.aborted) suspendDirty.imagePolls = true;
    },
    resume() {
      if (signal?.aborted || !directChecks.size) {
        activeImagePollers.delete(directPoller);
        return;
      }
      if (isWindowSuspended()) {
        suspendDirty.imagePolls = true;
        return;
      }
      sweepDirect();
      if (directChecks.size && directPollTicks < DIRECT_POLL_MAX_TICKS) {
        directPollStartedAt = Date.now();
        ensureDirectPoll(true);
      } else {
        clearDirectChecks();
      }
    },
  };
  signal?.addEventListener?.("abort", () => {
    clearDirectChecks();
    while (fetchQueue.length) {
      const item = fetchQueue.shift();
      item?.onDone?.();
    }
  }, { once: true });
  const report = () => {
    if (signal?.aborted) return;
    const totalPending = pendingDirect + fetchRunning + fetchQueue.length;
    onStatus?.({
      state: totalPending > 0 ? "loading" : failedCount > 0 ? "error" : "loaded",
      failed: failedCount,
      pending: totalPending,
    });
  };

  const TRANSPARENT_SPACER_GIF = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
  const isLayoutSpacerImg = (img) => {
    if (!img) return false;
    const getAttr = (name) => typeof img.getAttribute === "function" ? (img.getAttribute(name) || "") : (img.attributes?.[name] || "");
    if (String(getAttr("alt") || img.alt || "").trim()) return false;
    const parsePx = (v) => {
      if (v == null) return null;
      const s = String(v).trim().toLowerCase();
      if (!s || s.endsWith("%")) return null;
      const m = s.match(/^([0-9]+(?:\.[0-9]+)?)(?:px)?$/);
      return m ? parseFloat(m[1]) : null;
    };
    const attrW = parsePx(getAttr("width"));
    const attrH = parsePx(getAttr("height"));
    if ((attrW != null && attrW <= 1) || (attrH != null && attrH <= 1)) return true;
    const rawStyle = String(getAttr("style") || "");
    if (rawStyle) {
      const st = inspectInlineStyleLocal(rawStyle);
      const effW = resolveAxisDimLocal(st.rawW, st.minW, st.maxW);
      const effH = resolveAxisDimLocal(st.rawH, st.minH, st.maxH);
      if ((effW?.bound != null && effW.bound <= 1) || (effH?.bound != null && effH.bound <= 1)) return true;
    }
    return false;
  };

  const recordBackendFailure = (img) => {
    if (hasDecodedRealImage(img) || isHiddenInLayout(img, doc)) {
      if (img?.dataset) delete img.dataset.mpFailed;
      return;
    }
    if (isLayoutSpacerImg(img)) {
      if (img?.dataset) delete img.dataset.mpFailed;
      try {
        img.removeAttribute?.("srcset");
        img.src = TRANSPARENT_SPACER_GIF;
      } catch {}
      return;
    }
    failedCount++;
    if (img.dataset) img.dataset.mpFailed = "1";
    const rawAttr = typeof img?.getAttribute === "function" ? (img.getAttribute("src") || "") : "";
    const liveUrl = normalizeRemoteImageUrl(rawAttr || img?.src || "");
    if (!liveUrl || img?.complete) return;
    let settled = false;
    const cleanup = () => {
      removeDirectCheck(checkLateLoad);
      img?.removeEventListener?.("load", tryRecover);
      img?.removeEventListener?.("error", stopWatch);
    };
    const stopWatch = () => {
      if (settled) return;
      settled = true;
      cleanup();
    };
    const tryRecover = () => {
      if (settled || signal?.aborted) return;
      if (!hasDecodedRealImage(img)) {
        if (img?.complete) stopWatch();
        return;
      }
      settled = true;
      cleanup();
      failedCount = Math.max(0, failedCount - 1);
      if (img.dataset) delete img.dataset.mpFailed;
      report();
    };
    const checkLateLoad = () => {
      if (hasDecodedRealImage(img)) tryRecover();
      else if (img?.complete) stopWatch();
    };
    addDirectCheck(checkLateLoad);
    ensureDirectPoll();
    signal?.addEventListener?.("abort", stopWatch, { once: true });
    img?.addEventListener?.("load", tryRecover, { once: true });
    img?.addEventListener?.("error", stopWatch, { once: true });
    if (typeof img?.decode === "function") {
      img.decode().then(tryRecover, () => { if (img?.complete) stopWatch(); });
    }
  };

  const fetchViaBackend = async (img, url, { shouldSkipApply = null } = {}) => {
    if (signal?.aborted || shouldSkipApply?.()) return;
    try {
      const res = await invoke("fetch_mail_image", { accountId: accountId || null, url });
      if (signal?.aborted || shouldSkipApply?.()) return;
      if (res?.dataUrl) {
        img.removeAttribute?.("srcset");
        img.src = res.dataUrl;
        if (img.dataset) { img.dataset.mpHydrated = "1"; delete img.dataset.mpFailed; }
      } else {
        recordBackendFailure(img);
      }
    } catch {
      if (signal?.aborted || shouldSkipApply?.()) return;
      recordBackendFailure(img);
    }
  };

  const pumpFetchQueue = () => {
    while (activeWorkers < MAX_FETCH_CONCURRENCY && fetchQueue.length > 0 && !signal?.aborted) {
      activeWorkers++;
      let worker = null;
      let done = false;
      worker = (async () => {
        try {
          while (fetchQueue.length > 0 && !signal?.aborted) {
            const next = fetchQueue.shift();
            if (!next) break;
            if (next.shouldSkipApply?.() || isHiddenInLayout(next.img, doc)) {
              next.onDone?.();
              report();
              continue;
            }
            fetchRunning++;
            report();
            try {
              await fetchViaBackend(next.img, next.url, { shouldSkipApply: next.shouldSkipApply || null });
            } finally {
              next.onDone?.();
              fetchRunning = Math.max(0, fetchRunning - 1);
              report();
            }
          }
        } finally {
          done = true;
          activeWorkers = Math.max(0, activeWorkers - 1);
          if (worker) workerPromises.delete(worker);
          if (fetchQueue.length > 0 && !signal?.aborted) pumpFetchQueue();
        }
      })();
      if (!done) workerPromises.add(worker);
    }
  };

  const enqueueBackendFetch = (item) => {
    if (signal?.aborted) {
      item?.onDone?.();
      return;
    }
    fetchQueue.push(item);
    report();
    pumpFetchQueue();
  };

  registerFrameLoad?.(sweepDirect);

  for (const { img, url } of remoteEntries) {
    if (useProxy || /^http:\/\//i.test(url) || forceRetry) {
      fetchQueue.push({ img, url });
    } else if (img.complete) {
      if (!(img.naturalWidth > 0)) fetchQueue.push({ img, url });
    } else if (typeof img.addEventListener === "function") {
      let settled = false;
      let stallTimer = null;
      pendingDirect++;
      const finishDirect = () => {
        if (settled) return false;
        settled = true;
        if (stallTimer != null) { clearTimeout(stallTimer); stallTimer = null; }
        removeDirectCheck(checkComplete);
        cleanup();
        pendingDirect = Math.max(0, pendingDirect - 1);
        return true;
      };
      const fallbackToBackend = () => {
        if (!finishDirect()) return;
        if (signal?.aborted) return;
        if (hasDecodedRealImage(img) || isHiddenInLayout(img, doc)) {
          report();
          return;
        }
        let directLoadedWhileFetching = false;
        const onLateLoad = () => {
          if (img.naturalWidth > 0) directLoadedWhileFetching = true;
        };
        img.addEventListener?.("load", onLateLoad, { once: true });
        enqueueBackendFetch({
          img,
          url,
          shouldSkipApply: () => directLoadedWhileFetching || hasDecodedRealImage(img),
          onDone: () => { img.removeEventListener?.("load", onLateLoad); },
        });
      };
      const onLoad = () => {
        if (!finishDirect()) return;
        report();
      };
      const onError = () => fallbackToBackend();
      const checkComplete = () => {
        if (!img.complete) return;
        if (img.naturalWidth > 0) onLoad();
        else onError();
      };
      const cleanup = () => {
        img.removeEventListener?.("load", onLoad);
        img.removeEventListener?.("error", onError);
      };
      addDirectCheck(checkComplete);
      ensureDirectPoll();
      if (typeof setTimeout === "function") {
        stallTimer = setTimeout(fallbackToBackend, DIRECT_IMAGE_STALL_MS);
        stallTimer?.unref?.();
        signal?.addEventListener?.("abort", () => {
          if (stallTimer != null) { clearTimeout(stallTimer); stallTimer = null; }
        }, { once: true });
      }
      img.addEventListener("load", onLoad, { once: true });
      img.addEventListener("error", onError, { once: true });
      if (typeof img.decode === "function") {
        img.decode().then(
          () => { if (img.complete && img.naturalWidth > 0) onLoad(); },
          () => { if (img.complete && !(img.naturalWidth > 0)) onError(); }
        );
      }
    }
  }

  report();
  if (!fetchQueue.length) return;
  pumpFetchQueue();
  while (workerPromises.size > 0 && !signal?.aborted) {
    await Promise.all([...workerPromises]);
  }
}

function attachFrameLinkAndImageHandlers(frame, doc, accountId, { isReader = false, v = null } = {}) {
  doc.addEventListener("click", (e) => {
    if (isReader && v?.partial && v?.downloadDeferred) {
      const cidImg = e.target?.closest?.('img[src^="cid:" i]');
      if (cidImg) {
        e.preventDefault();
        openMessage(S.sel, { forceOnline: true, downloadFull: true });
        return;
      }
    }
    const a = e.target?.closest?.("a[href]");
    const img = e.target?.closest?.("img");
    if (a) {
      if (keepMailFragment(e, a)) return;
      e.preventDefault();
      if (img) {
        clearTimeout(frame._linkClickTimer);
        if (e.detail && e.detail > 1) return;
        const url = a.href;
        frame._linkClickTimer = setTimeout(() => {
          frame._linkClickTimer = null;
          invoke("open_link", { url }).catch(fail);
        }, 220);
        return;
      }
      invoke("open_link", { url: a.href }).catch(fail);
      return;
    }
    if (img && window.MailImageLightbox?.open) {
      const src = String(img.currentSrc || img.src || "").trim();
      if (src && !/^cid:/i.test(src)) {
        e.preventDefault();
        openImageViewer(img, doc, accountId, frame);
      }
    }
  });
  doc.addEventListener("dblclick", (e) => {
    clearTimeout(frame._linkClickTimer);
    frame._linkClickTimer = null;
    openMailImage(e, doc, accountId, frame);
  });
}

function mountFrame(v, m) {
  const frame = $("#mail-frame");
  if (!frame) return;
  readerImageAbort?.abort();
  readerImageAbort = createFrameAbortController();
  const activeAbort = readerImageAbort;
  const imgKey = key(key(m.accountId, m.folder), m.uid);
  const remote = canShowRemoteImages(m, v);
  // 默认拦截远程图片（防止追踪像素），点「显示图片」后放开；配合 script-src 'none' 双保险禁绝文档内脚本执行
  const csp = `default-src 'none'; script-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline' data:${remote ? " https: http:" : ""}; font-src data:${remote ? " https: http:" : ""}; img-src data: cid:${remote ? " https: http:" : ""}`;
  const partialCidCss = v.partial
    ? `img[src^="cid:" i]{box-sizing:border-box;display:inline-block;min-width:120px;min-height:42px;max-height:96px;padding:10px 14px;border-radius:8px;border:1px dashed #cbd5e1;background:#f4f5f8;color:#64748b;font-size:12px;opacity:.82${v.downloadDeferred ? ";cursor:pointer" : ""}}`
    : "";
  const initialDoc = frame.contentDocument;
  let notifyFrameLoaded = null;
  bindFrameLifecycle(frame, initialDoc, {
    signal: activeAbort.signal,
    onReady: (doc) => {
      window.MailBeaconSearch?.highlight?.(doc.body, searchActive() ? S.query : "");
      const fit = () => fitMailFrame(frame, doc);
      sizeMailImages(doc, fit, activeAbort.signal);
      if (v.partial) {
        for (const cidImg of doc.querySelectorAll?.('img[src^="cid:" i]') || []) {
          const tip = v.downloadDeferred ? "内联图片待加载（点击下载完整邮件）" : "内联图片正在加载…";
          cidImg.alt ||= tip;
          cidImg.title = tip;
        }
      }
      fit();
      readerTranslation?.refresh();
      observeMailDocumentResize(doc, fit, activeAbort.signal);
      for (const a of doc.querySelectorAll("a[href], area[href]")) a.target = "_blank";
      attachFrameLinkAndImageHandlers(frame, doc, m.accountId, { isReader: true, v });
      bindLinkPreviewEvents(doc);
      doc.addEventListener("keydown", (e) => onKey(e));
      watchReaderScrollInput(doc);
      if (remote) {
        hydrateRemoteImages(doc, m.accountId, activeAbort.signal, {
          registerFrameLoad: (fn) => { notifyFrameLoaded = fn; },
          onStatus: (st) => {
            if (activeAbort.signal.aborted) return;
            clearTimeout(readerImageHideTimer);
            if (st.state === "loaded") {
              const wasLoading = S.remoteImageStates.get(imgKey)?.state === "loading";
              if (wasLoading) {
                readerImageHideTimer = setTimeout(() => {
                  if (activeAbort.signal.aborted) return;
                  S.remoteImageStates.delete(imgKey);
                  syncRemoteImageBarDom(imgKey);
                }, 600);
                readerImageHideTimer?.unref?.();
              } else {
                S.remoteImageStates.delete(imgKey);
                syncRemoteImageBarDom(imgKey);
              }
            } else {
              setRemoteImageState(imgKey, st);
              syncRemoteImageBarDom(imgKey);
            }
            fit();
          },
        });
      }
    },
    onLoad: (doc, { firstInit }) => {
      notifyFrameLoaded?.();
      if (!firstInit) {
        window.MailBeaconSearch?.highlight?.(doc.body, searchActive() ? S.query : "");
        fitMailFrame(frame, doc);
      }
    },
  });
  const rawBodyHtml = stripRemoteTrackingPixelsHtml(v.html);
  const bodyHtml = Q()?.neutralizeDarkColorSchemeMedia
    ? Q().neutralizeDarkColorSchemeMedia(rawBodyHtml)
    : rawBodyHtml;
  // 保留邮件自己的表格宽度；break-word 不会像 anywhere 一样压缩列的最小内容宽度。
  frame.srcdoc = `<!doctype html><html><head><meta charset="utf-8">
    <meta name="color-scheme" content="light only">
    <meta http-equiv="Content-Security-Policy" content="${csp}">
    <base target="_blank">
    <style>:root{color-scheme:light only}html,body{margin:0;background:#ffffff;color:#18181b}body{box-sizing:border-box;padding:20px 0 24px;font:14.5px/1.72 -apple-system,BlinkMacSystemFont,"SF Pro Text","PingFang SC","Hiragino Sans GB","Segoe UI","Microsoft YaHei",sans-serif;overflow-wrap:break-word}
    @media (prefers-color-scheme: dark){html,body{background:#fafaf9}body{padding:20px 24px 24px}}
    img{max-width:100%}img:where([data-mailbeacon-loaded]){height:auto}img:not(a img){cursor:zoom-in}pre{white-space:pre-wrap}a{color:#1e4e8c}::-webkit-scrollbar{width:8px;height:8px}::-webkit-scrollbar-thumb{background:rgba(128,128,128,.28);border-radius:8px;border:2px solid transparent;background-clip:content-box}::-webkit-scrollbar-thumb:hover{background:rgba(128,128,128,.48)}::-webkit-scrollbar-track{background:transparent}${window.MailBeaconSearch?.highlightCss || ""}${partialCidCss}</style></head><body>${bodyHtml}</body></html>`;
}

// ---------------------------------------------------------------------------
// 操作
// ---------------------------------------------------------------------------
let openSeq = 0;

// ---------------------------------------------------------------------------
// 会话
// ---------------------------------------------------------------------------
const TH = () => window.MailBeaconThreads;
const isMine = (m) => S.accounts.some((a) => a.email.toLowerCase() === String(m.fromAddr || "").toLowerCase());
/** 会话模式下当前列表的分组；不是会话模式时为 null。 */
const listGroups = () => {
  if (renderListCache?.hasGroups) return renderListCache.groups;
  const groups = S.threads ? TH().groupThreads(currentList(), isMine) : null;
  if (renderListCache) {
    renderListCache.groups = groups;
    renderListCache.hasGroups = true;
  }
  return groups;
};
/** 这一行是不是正在看的会话（看的可能是已发送里自己的回复，不在列表里）。按邮件位置比较：列表刷新后是新对象。 */
const inThread = (x) => !!S.thread?.items.some((y) => sameMsg(y, x.accountId, x.folder, x.uid));
const groupSelected = (g) => g.items.some(isSel) || (!!S.thread?.items.some(isSel) && g.items.some(inThread));
/** 向服务器查到的会话一分钟内有效；期间删除、移动、收到新邮件或发信会让它失效。 */
const THREAD_TTL = 60 * 1000;

function loadThreadPrefs() {
  try { S.threads = localStorage.getItem("mb.threads") === "1"; } catch {}
}

function toggleThreads() {
  S.threads = !S.threads;
  try { localStorage.setItem("mb.threads", S.threads ? "1" : "0"); } catch {}
  if (S.threads && S.sel) loadThread(S.sel);
  if (!S.threads) S.thread = null;
  render();
}

/** 选中的邮件所在的会话（只看已加载的列表）。 */
function listedConversation(sel) {
  const groups = listGroups() || TH().groupThreads(currentList(), isMine);
  const g = groups.find((x) => x.items.some((m) => sameMsg(m, sel.accountId, sel.folder, sel.uid)));
  return g ? g.items : [];
}

const threadHas = (sel) => !!S.thread?.items.some((m) => sameMsg(m, sel.accountId, sel.folder, sel.uid));

/** 打开邮件时先用列表里已有的同一会话邮件，正文出来后再向服务器查完整的会话。 */
function showListedThread(sel) {
  // 已经在这个会话里（例如点开会话里自己的回复）：保留已有的邮件，只补上列表里新出现的，
  // 等 loadThread 再刷新；不能只用列表重建，否则不在列表里的那封就找不到了
  if (threadHas(sel)) {
    if (S.thread.stale) S.thread.items = TH().mergeConversation(S.thread.items, listedConversation(sel));
    return;
  }
  S.thread = { key: messageKey(sel), items: TH().mergeConversation([], listedConversation(sel)), at: 0, stale: true };
}

/** 向服务器要整个会话（含已发送里自己的回复）。同一会话刚查过就不再查。 */
async function loadThread(sel) {
  if (threadHas(sel) && !S.thread.stale && Date.now() - S.thread.at < THREAD_TTL) return;
  const seq = ++S.threadSeq;
  const m = findMsg(sel);
  const hint = m?.messageId ? { messageId: m.messageId, inReplyTo: m.inReplyTo || "", references: m.references || [] } : null;
  try {
    const found = await invoke("thread_messages", { accountId: sel.accountId, folder: sel.folder, uid: sel.uid, hint });
    if (seq !== S.threadSeq || !S.threads || !isSel(sel)) return;
    const interned = Array.isArray(found) ? found.map((x) => internMessage(x)) : [];
    S.thread = { key: messageKey(sel), items: TH().mergeConversation(interned, listedConversation(sel)), at: Date.now(), stale: false };
    renderReader();
  } catch (e) {
    console.warn("读取会话失败", e);
  }
}

/** 显式整理会话时，其他已加载成员逐封确认已读；打开邮件本身不调用此路径。 */
function markConversationRead(sel) {
  const unread = listedConversation(sel).filter(m => !m.seen && !localReadOnly(m) && !sameMsg(m, sel.accountId, sel.folder, sel.uid));
  if (unread.length) return runMailOperation('seen', unread, { value: true, quiet: true });
}

/** 阅读区上方的会话列表；只有一封时不显示。 */
function threadStrip(m) {
  if (!S.threads || !S.thread) return "";
  const items = TH().mergeConversation(S.thread.items, listedConversation(m));
  if (items.length < 2) return "";
  return `<section class="thread" aria-label="会话">
    <div class="thread-head">此会话共 ${items.length} 封</div>
    <ol class="thread-list">${items.map((x) => {
      const cur = sameMsg(x, m.accountId, m.folder, m.uid);
      // 和列表不在同一个文件夹的标出来（例如收件箱里看到的「已发送」回复）
      const base = window.MailBeaconViews.isVirtual(S.folder)
        ? window.MailBeaconViews.sources(S.folder, S.folders[x.accountId] || []).map((src) => src.folder)
        : [S.folder];
      const where = base.includes(x.folder) ? "" : folderInfo(x.accountId, x.folder)?.name || x.folder;
      const who = isMine(x) ? "我" : x.fromName || x.fromAddr || "(未知发件人)";
      const prev = S.previews.get(messagePreviewKey(x)) || "";
      return `<li><button class="thread-item${cur ? " cur" : ""}${x.seen ? "" : " unread"}" data-thread-open="${esc(x.accountId)}|${x.uid}|${esc(x.folder)}"${cur ? ' aria-current="true"' : ""}>
        <span class="avatar sm" aria-hidden="true" style="--av:${colorOf(x.fromAddr)}">${esc(initial(who))}</span><span class="who">${esc(who)}${x.seen ? "" : '<span class="sr-only">（未读）</span>'}</span>${where ? `<span class="where">${esc(where)}</span>` : ""}
        <span class="prev">${esc(prev || x.subject || "")}</span><span class="date">${esc(fmtDate(x.date))}</span></button></li>`;
    }).join("")}</ol></section>`;
}
function fmtBytes(n) {
  return n >= 1024 * 1024 ? `${(n / 1024 / 1024).toFixed(1)} MB` : `${Math.round(n / 1024)} KB`;
}

/** 连接和协议读取也会产生进度字节，不能把等待一律称为下载。 */
function progressText(received, total, resumed = false) {
  if (!received) return "正在打开邮件…";
  // 收到的字节里还有命令往返和先取的正文，可能略多于整封大小
  if (total) received = Math.min(received, total);
  const verb = resumed ? "继续加载" : "正在加载";
  return `${verb} ${fmtBytes(received)}${total ? ` / ${fmtBytes(total)}` : ""}`;
}

function sameOpenSelection(a, b) {
  if (!a || !b) return false;
  if (a.accountId !== b.accountId || a.folder !== b.folder || a.uid !== b.uid || !!a.localOnly !== !!b.localOnly) return false;
  if ((a.receiveEpoch || 1) !== (b.receiveEpoch || 1)) return false;
  if ((a.uidValidity || 0) !== (b.uidValidity || 0)) return false;
  return true;
}

function openMessage(sel, options) { return guardComposeNavigation(() => openMessageNow(sel, options), sel); }
async function openMessageNow(sel, { forceOnline = false, focusRow = false, alignRow = "nearest", downloadFull = false, reveal = true } = {}) {
  clearTimeout(stepRepeatTimer); stepRepeatTimer = 0;
  clearBatch();
  S.attachmentPreviewMail = null;
  S.attachmentPreviewItem = null;
  const current = findMsg(sel);
  // A refreshed list is authoritative about offline availability. An old
  // selection must not pin a reconnected message to the local-only path.
  sel = { ...current, ...sel, localOnly: !forceOnline && !!(current ? current.localOnly : sel.localOnly) };
  // 连点同一封正在打开的邮件时直接复用在途请求，避免自断后端 reader 连接（SYNC-5.2）
  if (!forceOnline && opening?.inFlight && sameOpenSelection(opening.sel, sel) && (!downloadFull || opening.downloadFull)) {
    if (reveal !== false) revealSelectedRow({ align: alignRow });
    if (focusRow) $("#list .row.sel")?.focus({ preventScroll: true });
    return opening.done;
  }
  clearTimeout(prefetchViewTimer);
  prefetchViewTimer = null;
  const knownSource = !forceOnline && !downloadFull && !sel.localOnly ? window.MailBeaconSearch?.source(sel) : null;
  const hotView = knownSource && (account(sel.accountId)?.receiveEpoch ?? 1) === (knownSource.receiveEpoch ?? 1)
    ? viewCache.get(knownSource) : null;
  const partial = (forceOnline || downloadFull) && S.msg?.partial && !S.msg.localOnly
    && sameMailSource(S.msg.source, window.MailBeaconSearch?.source(sel))
    ? { ...S.msg, downloadDeferred: false, downloadError: undefined } : null;
  const prewarmed = hotView
    ? { ...hotView, source: { ...knownSource }, localOnly: true, syncing: true, receiptTo: null }
    : null;
  cancelReaderScroll();
  hideReaderHint({ immediate: true });
  const seq = ++openSeq;
  S.sel = sel;
  visibleListSnapshot?.acknowledge(sel);
  readerEntry = { key: messageKey(sel), seq, startedAt: null };
  readerHintOpening = { key: messageKey(sel), seq };
  S.msgProgress = 0;
  S.msgTotal = null;
  S.msgResumed = false;
  S.msgError = "";
  S.msg = prewarmed || partial;
  if (S.threads) showListedThread(sel); else S.thread = null;
  render();
  if (reveal !== false) revealSelectedRow({ align: alignRow });
  if (focusRow) $("#list .row.sel")?.focus({ preventScroll: true });
  const download = { accountId: sel.accountId, sel: { ...sel }, downloadFull: !!downloadFull, inFlight: true, done: null };
  download.done = fetchMessage(sel, seq, { downloadFull, prewarmedView: prewarmed });
  opening = download;
  try {
    await download.done;
  } finally {
    download.inFlight = false;
    if (opening === download) opening = null;
    if (seq === openSeq) {
      S.msgProgress = 0;
      S.msgTotal = null;
      S.msgResumed = false;
    }
  }
}

function sameMailSource(a, b) {
  return !!a && !!b && ["accountId", "receiveEpoch", "folder", "uidValidity", "uid"].every(k => a[k] === b[k]);
}

async function fetchMessage(sel, seq, { downloadFull = false, prewarmedView = null } = {}) {
  const source = window.MailBeaconSearch.source(sel);
  const cacheGeneration = bodyCacheClearedSeq.get(sel.accountId) || 0;
  const seenIntent = S.seenIntents.get(MS().key(sel));
  const stale = () => seq !== openSeq
    || !account(sel.accountId)
    || (account(sel.accountId)?.receiveEpoch ?? 1) !== (sel.receiveEpoch ?? 1)
    || (source && !sameMailSource(source, window.MailBeaconSearch.source(S.sel)))
    || (source && (() => {
      const current = findMsg({ accountId: sel.accountId, folder: sel.folder, uid: sel.uid });
      return current && !sameMailSource(source, window.MailBeaconSearch.source(current));
    })());
  const snapshotView = result => {
    if (!sameMailSource(source, result?.source) || !result?.message
        || (result.message.uidValidity != null && result.message.uidValidity !== source.uidValidity)) {
      throw new Error("返回的邮件身份与当前邮件不一致，请刷新列表后重试");
    }
    return { ...result.message, source: { ...source }, localOnly: !!result.localOnly, snapshotAt: result.snapshotAt, syncError: result.syncError, receiveEpoch: source.receiveEpoch };
  };
  // A flag validation must not hide an already opened body if its disk copy
  // has since been removed. Reuse only a complete view with this exact source.
  let cached = prewarmedView
    ? { ...prewarmedView, receiptTo: null }
    : (!stale() && S.msg?.localOnly && !S.msg.partial && sameMailSource(source, S.msg.source)
      ? { ...S.msg, receiptTo: null } : null);
  try {
    const localFolder = ["__local_drafts", "__outbox"].includes(sel.folder);
    const pop3 = account(sel.accountId)?.receiveProtocol === "pop3";
    const preReadEntity = findMsg(sel);
    const prevInboxUnread = preReadEntity ? isEntityInboxUnread(preReadEntity) : (sel.folder === "INBOX" ? !sel.seen : null);
    let v, readMarked = false, readFlagsRevision = undefined, readGmMsgid = undefined;
    if (localFolder || pop3) {
      v = await invoke("get_message", { accountId: sel.accountId, folder: sel.folder, uid: sel.uid });
      readMarked = pop3;
    } else {
      if (!source) throw new Error("这封邮件的身份尚未确认，请联网刷新列表后重新打开");
      let onlineDone = false;
      // Probe the local copy alongside online validation. A slow/offline archive
      // must not hold up a body that is already available from the server.
      const localProbe = sel.localOnly ? null : invoke("get_message_ref", { source, localOnly: true })
        .then(result => {
          if (prewarmedView || onlineDone || stale() || (bodyCacheClearedSeq.get(sel.accountId) || 0) !== cacheGeneration) return;
          cached = { ...snapshotView(result), localOnly: true, syncing: true, receiptTo: null };
          S.msg = cached;
          S.msgError = "";
          render();
        }).catch(() => { /* Missing/evicted/corrupt cache: keep the online path. */ });
      let result;
      try {
        result = await invoke("get_message_ref", { source, localOnly: !!sel.localOnly, ...(downloadFull ? { downloadFull: true } : {}) });
        // Validate before ending the probe: a rejected response may still have a
        // usable local copy. Only a verified success can suppress a late cache read.
        if (!stale()) snapshotView(result);
      } catch (error) {
        await localProbe;
        throw error;
      } finally { onlineDone = true; }
      if (stale()) return;
      if (result.localOnly && (bodyCacheClearedSeq.get(sel.accountId) || 0) !== cacheGeneration) {
        cached = null;
        S.msg = null;
        throw new Error("本机缓存已清理，请重新打开邮件");
      }
      v = { ...snapshotView(result), syncing: false };
      readMarked = !v.localOnly && !!result.readMarked;
      readFlagsRevision = Number.isSafeInteger(result.flagsRevision) ? result.flagsRevision : undefined;
      readGmMsgid = typeof result.gmMsgid === "string" && result.gmMsgid
        ? result.gmMsgid
        : (typeof result.message?.gmMsgid === "string" && result.message.gmMsgid ? result.message.gmMsgid : undefined);
    }
    if (stale()) return;
    S.msg = v;
    S.msgError = "";
    const m = findMsg(sel);
    if (readGmMsgid && m && !m.gmMsgid) {
      m.gmMsgid = readGmMsgid;
      registerLogicalIndex(m);
    }
    if (readMarked && m && seenIntent === S.seenIntents.get(MS().key(sel))) {
      applyEntityPatch(
        { ...sel, gmMsgid: readGmMsgid || m.gmMsgid },
        { seen: true, ...(readGmMsgid ? { gmMsgid: readGmMsgid } : {}) },
        {
          source,
          flagsRevision: readFlagsRevision,
          acknowledgement: true,
          updateUnreadCount: true,
          prevInboxUnread,
        },
      );
      updateBadge();
    }
    applyEntityPatch(sel, { localOnly: !!v.localOnly }, { source });
    if (!v.localOnly && !v.partial && !v.downloadDeferred && !v.syncError && source) {
      viewCache.put(source, v);
    }
    if (!v.localOnly && !v.partial) { if (S.threads) loadThread(sel); prefetchNext(); }
  } catch (e) {
    if (stale()) return;
    if (cached) { S.msg = { ...cached, syncing: false, syncError: String(e) }; S.msgError = ""; }
    else if (S.msg?.partial && !S.msg.localOnly && sameMailSource(source, S.msg.source)) {
      S.msg = { ...S.msg, downloadDeferred: false, downloadError: String(e) };
      S.msgError = "";
    }
    else S.msgError = String(e);
  }
  if (!stale()) render();
}

/** 看信时优先按 Space/J/K 路径把后续未读及相邻邮件预热到本地与前端视图缓存，切换时零延迟。 */
function prefetchNext() {
  clearTimeout(prefetchViewTimer);
  prefetchViewTimer = null;
  const { items, index, entries } = listEntries();
  if (index < 0) return;
  const unreadAhead = entries.slice(index + 1).find((e) => e.unread)?.target || null;
  const primary = unreadAhead || items[index + 1] || null;
  if (primary) {
    invoke("prefetch_message", { accountId: primary.accountId, folder: primary.folder, uid: primary.uid }).catch(() => {});
  }
  const capturedSeq = openSeq;
  const seenKeys = new Set();
  const viewTargets = [];
  for (const candidate of [unreadAhead, items[index + 1], items[index - 1]]) {
    if (!candidate || candidate.localOnly) continue;
    const acct = account(candidate.accountId);
    if (!acct || acct.receiveProtocol === "pop3") continue;
    const src = window.MailBeaconSearch?.source(candidate);
    if (!src || viewCache.has(src)) continue;
    const k = messageKey(src);
    if (seenKeys.has(k)) continue;
    seenKeys.add(k);
    viewTargets.push(src);
    if (viewTargets.length >= 2) break;
  }
  if (!viewTargets.length) return;
  prefetchViewTimer = setTimeout(async () => {
    prefetchViewTimer = null;
    for (const src of viewTargets) {
      if (capturedSeq !== openSeq) return;
      const clearedBefore = bodyCacheClearedSeq.get(src.accountId) || 0;
      try {
        const view = await invoke("prefetch_message_view", { source: src });
        if (capturedSeq !== openSeq) return;
        if ((bodyCacheClearedSeq.get(src.accountId) || 0) !== clearedBefore) continue;
        if ((account(src.accountId)?.receiveEpoch ?? 1) !== src.receiveEpoch) continue;
        if (view && typeof view === "object" && !view.partial && !view.downloadDeferred && !view.localOnly) {
          viewCache.put(src, { ...view, source: { ...src }, localOnly: false });
        }
      } catch {
        // 后端尚未注册或网络取消时静默跳过，保留原 prefetch_message 保底
      }
    }
  }, 150);
  prefetchViewTimer?.unref?.();
}

/** 上一封/下一封按列表里的行走：会话模式下一行是一个会话。 */
function listEntries() {
  const groups = listGroups();
  const items = groups ? groups.map((g) => g.latest) : currentList();
  const index = groups ? groups.findIndex(groupSelected) : items.findIndex(isSel);
  const entries = items.map((target, i) => ({ target, unread: groups ? groups[i].unread > 0 : !target.seen }));
  return { items, index, entries };
}

function readerSpaceGeometry(reader, outer) {
  const frame = $("#mail-frame", reader);
  const inner = frame?.contentDocument?.scrollingElement;
  const viewportRect = outer.getBoundingClientRect();
  const frameRect = frame?.getBoundingClientRect();
  const docked = $("#compose-host.is-docked:not([hidden])");
  const dockedRect = docked?.getBoundingClientRect?.();
  let viewportBottom = viewportRect.bottom;
  if (dockedRect && Number.isFinite(dockedRect.top) && dockedRect.top > viewportRect.top && dockedRect.top < viewportBottom) {
    viewportBottom = dockedRect.top;
  }
  return {
    outer, inner,
    frameTop: frameRect?.top, frameBottom: frameRect?.bottom,
    viewportTop: viewportRect.top, viewportBottom,
  };
}

function spaceBackward() {
  const reader = $("#reader");
  const outer = reader && $(".read-scroll", reader);
  if (!outer) return false;
  const motion = getReaderScrollMotion();
  if (motion.active) return true;
  const geom = readerSpaceGeometry(reader, outer);
  const plan = window.MailBeaconReaderNav.spaceBackwardPlan?.(geom);
  if (!plan) return false;
  motion.scroll(plan.target === "inner" ? geom.inner : outer, plan.top);
  return true;
}

function spaceForward() {
  const reader = $("#reader");
  const outer = reader && $(".read-scroll", reader);
  if (!outer) return;
  const motion = getReaderScrollMotion();
  // 滚动完成后必须再按一次才允许换信，快速连按不排队、也不跳过未读正文。
  if (motion.active) return;
  const geom = readerSpaceGeometry(reader, outer);
  const plan = window.MailBeaconReaderNav.spaceScrollPlan(geom);
  if (plan) {
    motion.scroll(plan.target === "inner" ? geom.inner : outer, plan.top);
    return;
  }
  // 用同一份列表快照先确定目标身份，再让 openMessage 改选择和已读状态。
  const { entries, index } = listEntries();
  const next = window.MailBeaconReaderNav.nextMailTarget(entries, index, { preferUnread: true });
  if (next) return openMessage(next);
  if (index < 0) return toast("当前邮件已不在列表中");
  const k = key(S.acct, S.folder);
  const hasMore = S.acct !== "all" && !window.MailBeaconViews.isVirtual(S.folder) && !searchActive() &&
    !S.exhausted.has(k) && (S.morePages.get(k) === true || entries.length >= 100);
  toast(hasMore ? "当前已加载列表已到末尾" : "没有下一封了");
}

let stepRepeatTimer = 0;
function step(delta, { repeat = false } = {}) {
  const hadBatch = S.batch.size > 0;
  clearBatch();
  const { items, index } = listEntries();
  if (!items.length) { if (hadBatch) renderList(); return; }
  let i = index;
  i = i < 0 ? 0 : Math.min(items.length - 1, Math.max(0, i + delta));
  const m = items[i];
  if (!isSel(m)) {
    const target = { accountId: m.accountId, folder: m.folder, uid: m.uid };
    clearTimeout(stepRepeatTimer);
    stepRepeatTimer = 0;
    if (repeat) {
      S.sel = target;
      ++openSeq;
      S.msg = null;
      renderList();
      renderReader();
      if (typeof revealSelectedRow === "function") revealSelectedRow();
      stepRepeatTimer = setTimeout(() => {
        stepRepeatTimer = 0;
        if (overlayHasContent() || S.compose) return;
        if (S.sel && sameMsg(S.sel, target.accountId, target.folder, target.uid)) {
          openMessage(target);
        }
      }, 120);
    } else {
      openMessage(target);
    }
  } else if (hadBatch) renderList();
}

const MS = () => window.MailBeaconSelection;
const MO = () => window.MailBeaconOperations;
let operationSequence = 0;
let pendingDeleteConfirm = null;
function selectionScope() {
  return JSON.stringify([S.acct,S.folder,S.activeSavedView,S.savedSearchSpec,S.query,S.filter,S.threads,S.searching,S.searchScope,S.searchIncludeExcluded,S.searchFilters]);
}
function clearBatch({ exit = true } = {}) {
  finishBatchDrag(true);
  S.batch.clear(); S.batchAnchor = null;
  if (exit) S.batchMode = false;
}
function reconcileBatchScope() {
  const scope = selectionScope();
  if (S.batchScope !== scope) { clearBatch(); S.batchScope = scope; }
  if (S.batch.size) S.batch = MS().retain(S.batch, selectionGroups());
}
function enterBatchMode(selectAll = false) {
  finishBatchDrag(true);
  S.batchMode = true;
  S.batchScope = selectionScope();
  hideReaderHint({ immediate: true });
  if (selectAll) S.batch = MS().all(selectionGroups());
  renderList();
  $(".rows")?.focus({ preventScroll: true });
}
function focusBatchRow(index) {
  const groups = selectionGroups();
  if (!groups.length) return;
  index = Math.max(0, Math.min(groups.length - 1, index));
  const id = MS().key(groups[index].latest);
  const rows = $(".rows");
  if (listWindow && rows) {
    const top = index * ROW_H + 6;
    if (top < rows.scrollTop) rows.scrollTop = top;
    else if (top + ROW_H > rows.scrollTop + rows.clientHeight) rows.scrollTop = top + ROW_H - rows.clientHeight;
    updateListWindow();
  }
  const button = [...(document.querySelectorAll?.('[data-select-mail]') || [])].find(el => el.dataset.selectMail === id);
  const row = button?.parentElement.querySelector('.row');
  row?.focus({ preventScroll: true });
  row?.scrollIntoView({ block: 'nearest' });
}
function selectionGroups() {
  return listGroups() || currentList().map(m => ({ latest:m, items:[m] }));
}
function selectMailRow(id, range = false) {
  if (!S.batchMode) { S.batchMode = true; S.batchScope = selectionScope(); }
  const groups = selectionGroups();
  const index = groups.findIndex(g => MS().key(g.latest) === id);
  const anchor = range ? groups.findIndex(g => MS().key(g.latest) === S.batchAnchor) : null;
  S.batch = MS().toggle(S.batch, groups, index, anchor);
  if (!range) S.batchAnchor = id;
  renderList();
  // Re-rendering must not send keyboard focus back to the reader or document.
  focusBatchRow(index);
}
function bulkBar() {
  if (!S.batchMode && !S.batch.size) return "";
  const selectedItems = S.batch.size ? MS().items(selectionGroups(), S.batch) : [];
  const count = selectedItems.length;
  const busy = S.moving.size > 0 || !count;
  const allFlagged = count > 0 && selectedItems.every((m) => m.flagged);
  const actions = [["seen","已读"],["unseen","未读"],["flagged",allFlagged?"取消星标":"星标"],["archive","归档"],["move","移动"]];
  if (S.accounts.some(a => a.receiveProtocol !== "pop3")) actions.push(["snooze","稍后处理"]);
  actions.push(["trash","删除"]);
  return `<div class="bulk-bar" role="toolbar" aria-label="批量邮件操作"><div class="bulk-count"><span class="bulk-count-label" aria-live="polite">已选 ${count} 封</span><button data-action="bulk-all">全选已加载</button><button data-action="bulk-clear"${count?"":" disabled"}>清空</button><button class="bulk-done" data-action="bulk-done">完成</button></div><div class="bulk-actions">
    ${actions.map(([action,label])=>`<button data-action="bulk-${action}" ${busy?'disabled':''}>${label}</button>`).join("")}</div></div>`;
}
// Drag selection keeps capture on the stable scroll container, never a virtual row.
let batchDrag = null;
let batchDragRaf = 0;
let batchClickUntil = 0;
function paintBatchSelection() {
  const groups = selectionGroups();
  const byId = new Map(groups.map(g => [MS().key(g.latest), g]));
  for (const checkbox of document.querySelectorAll?.('#list [data-select-mail]') || []) {
    const group = byId.get(checkbox.dataset.selectMail);
    const state = group ? MS().state(group, S.batch) : "none";
    checkbox.setAttribute('aria-checked', state === 'mixed' ? 'mixed' : String(state === 'all'));
    const mark = state === 'all' ? icon('check') : state === 'mixed' ? icon('minus') : '';
    if ('innerHTML' in checkbox) checkbox.innerHTML = mark;
    else checkbox.textContent = state === 'all' ? '✓' : state === 'mixed' ? '−' : '';
    checkbox.parentElement.classList.toggle('batch-selected', state !== 'none');
    checkbox.parentElement.querySelector('.row')?.setAttribute('aria-pressed', String(state !== 'none'));
  }
  const selectedItems = MS().items(groups, S.batch);
  const count = selectedItems.length;
  const label = $('.bulk-count-label');
  if (label) label.textContent = `已选 ${count} 封`;
  const flagBtn = $('[data-action="bulk-flagged"]');
  if (flagBtn) flagBtn.textContent = count > 0 && selectedItems.every((m) => m.flagged) ? '取消星标' : '星标';
  for (const button of document.querySelectorAll?.('.bulk-actions button') || []) button.disabled = !count || S.moving.size > 0;
  const clear = $('[data-action="bulk-clear"]');
  if (clear) clear.disabled = !count;
  const list = $("#list");
  if (list) { list._renderSig = ""; list._renderHeadSig = ""; list._renderStructHeadSig = ""; }
  syncNativeMenu();
}
function validBatchDrag(drag) {
  return S.batchMode && drag.rows.isConnected && drag.scope === selectionScope() && !$('#overlay')?.innerHTML;
}
function updateBatchDrag(drag) {
  if (!validBatchDrag(drag)) return finishBatchDrag(true);
  const rect = drag.rows.getBoundingClientRect();
  const index = MS().rowIndexAt(drag.y, rect.top + 6, drag.rows.scrollTop, drag.groups.length, ROW_H);
  if (index === drag.end) return;
  drag.end = index;
  S.batch = MS().dragRange(drag.base, drag.groups, drag.anchor, index, drag.remove);
  paintBatchSelection();
}
function tickBatchDrag() {
  batchDragRaf = 0;
  const drag = batchDrag;
  if (!drag?.dragging) return;
  if (!validBatchDrag(drag)) return finishBatchDrag(true);
  const rect = drag.rows.getBoundingClientRect();
  const velocity = MS().edgeVelocity(drag.y, rect.top, rect.bottom);
  if (velocity) {
    drag.rows.scrollTop = Math.max(0, Math.min(drag.rows.scrollHeight - drag.rows.clientHeight, drag.rows.scrollTop + velocity));
    updateListWindow();
    updateBatchDrag(drag);
  }
  if (batchDrag === drag) batchDragRaf = requestAnimationFrame(tickBatchDrag);
}
function startBatchDrag(e) {
  batchClickUntil = 0;
  if (!S.batchMode || e.button !== 0 || e.isPrimary === false || e.pointerType === 'touch' || $('#overlay')?.innerHTML) return;
  if (e.target?.closest?.('[data-row-action]')) return;
  const rows = e.target.closest?.('.rows');
  const button = e.target.closest?.('[data-select-mail]');
  const row = e.target.closest?.('.row[data-open]');
  if (!rows || (!button && !row)) return;
  const groups = selectionGroups();
  const message = row && findMsg(rowSelection(row));
  const id = button?.dataset.selectMail || (message && MS().key(message));
  const anchor = groups.findIndex(g => MS().key(g.latest) === id);
  if (anchor < 0) return;
  finishBatchDrag(true);
  batchDrag = {rows, groups, scope:selectionScope(), base:new Set(S.batch), anchor, id,
    pointerId:e.pointerId, startX:e.clientX, startY:e.clientY, y:e.clientY, dragging:false, end:-1,
    remove:MS().state(groups[anchor], S.batch) === 'all'};
}
function moveBatchDrag(e) {
  const drag = batchDrag;
  if (!drag || drag.pointerId !== e.pointerId) return;
  if (!validBatchDrag(drag)) return finishBatchDrag(true);
  drag.y = e.clientY;
  if (!drag.dragging) {
    if (Math.hypot(e.clientX - drag.startX, e.clientY - drag.startY) < 5) return;
    drag.dragging = true;
    drag.rows.classList.add('drag-selecting');
    drag.rows.setPointerCapture?.(drag.pointerId);
    drag.rows.focus({preventScroll:true});
    if (typeof requestAnimationFrame === 'function') batchDragRaf = requestAnimationFrame(tickBatchDrag);
  }
  e.preventDefault();
  updateBatchDrag(drag);
}
function finishBatchDrag(cancel = false) {
  const drag = batchDrag;
  if (!drag) return;
  batchDrag = null; // release may synchronously fire lostpointercapture.
  if (deferredListRender) { deferredListRender=false; setTimeout(()=>renderList(),0); }
  if (batchDragRaf && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(batchDragRaf);
  batchDragRaf = 0;
  drag.rows.classList.remove('drag-selecting');
  if (drag.dragging) {
    batchClickUntil = Date.now() + 250;
    if (cancel && S.batchMode && drag.scope === selectionScope()) S.batch = MS().retain(drag.base, selectionGroups());
    if (!cancel) S.batchAnchor = drag.id;
    paintBatchSelection();
    try { drag.rows.releasePointerCapture?.(drag.pointerId); } catch { /* capture ended with its pointer */ }
  }
}
function suppressBatchClick(e) {
  if (!batchClickUntil) return false;
  const suppressed = Date.now() <= batchClickUntil && e.detail !== 0 && !!e.target.closest?.('.rows');
  batchClickUntil = 0;
  if (suppressed) { e.preventDefault(); e.stopPropagation(); }
  return suppressed;
}
document.addEventListener('pointerdown', e => {
  startBatchDrag(e);
  startAccountDrag(e);
});
document.addEventListener('pointermove', e => {
  moveBatchDrag(e);
  moveAccountDrag(e);
});
document.addEventListener('pointerup', e => {
  if (batchDrag?.pointerId === e.pointerId) {
    moveBatchDrag(e); // the release can arrive beyond the last move event.
    finishBatchDrag(false);
  }
  if (accountDrag?.pointerId === e.pointerId) {
    if (accountDrag.dragging) moveAccountDrag(e);
    finishAccountDrag(false);
  }
});
document.addEventListener('pointercancel', e => {
  if (batchDrag?.pointerId === e.pointerId) finishBatchDrag(true);
  if (accountDrag?.pointerId === e.pointerId) finishAccountDrag(true);
});
document.addEventListener('lostpointercapture', e => {
  if (batchDrag?.pointerId === e.pointerId) finishBatchDrag(true);
  // 触屏拖动把隐式捕获从把手转移到容器时，把手会冒泡 lostpointercapture，只响应容器自身失捕。
  if (accountDrag?.dragging && accountDrag.pointerId === e.pointerId && (!e.target || e.target === accountDrag.list)) {
    finishAccountDrag(true);
  }
});
window.addEventListener?.('blur', () => {
  finishBatchDrag(true);
  finishAccountDrag(true);
});

function confirmPermanent(items) {
  return new Promise(resolve => {
    pendingDeleteConfirm = resolve;
    const names = [...new Set(items.map(m=>account(m.accountId)?.email || m.accountId))].join("、");
    $("#overlay").innerHTML = `<div class="scrim"><section class="sheet delete-confirm" role="dialog" aria-modal="true" aria-labelledby="delete-title"><h2 id="delete-title">彻底删除 ${items.length} 封邮件？</h2><p>这些邮件已在「已删除」中。删除后无法撤销，也不能从服务器恢复。</p><p class="hint">${esc(names)}</p><div class="confirm-actions"><button class="secondary" data-action="delete-cancel">取消</button><button class="danger" data-action="delete-confirm">彻底删除 ${items.length} 封</button></div></section></div>`;
    $('[data-action="delete-cancel"]')?.focus();
  });
}
function finishDeleteConfirmation(yes) {
  const resolve = pendingDeleteConfirm;
  pendingDeleteConfirm = null;
  closeOverlay();
  resolve?.(yes);
}
function operationDestination(source, target, action, result) {
  const receipt = result?.status === "succeeded" && result.undo;
  const destination = receipt?.destination;
  if (receipt?.original && MS().key(receipt.original) === MS().key(source)
      && destination?.accountId === source.accountId && destination.receiveEpoch === source.receiveEpoch
      && typeof destination.folder === "string" && destination.folder) return destination.folder;
  // For an uncertain result these are verification candidates, never proof of
  // success. Only a subsequent server list may add a destination row.
  return target || (action === "inbox" ? "INBOX" : (folderByRole(source.accountId,action) || (action === "archive" && folderByRole(source.accountId,"all")))?.path);
}
function refreshOperationSources(items, target, { action = null, results = [], forceRefresh = false, viewFolder = null } = {}) {
  const folders = new Map();
  const outcomes = new Map(results.filter(item=>item.source).map(item=>[MS().key(item.source),item]));
  const add = (id,folder,verify) => {
    const k=key(id,folder);
    folders.set(k,{id,folder,verify:!!verify || !!folders.get(k)?.verify});
  };
  for (const m of items) {
    const current = account(m.accountId);
    if (!current || (m.receiveEpoch != null && (current.receiveEpoch ?? 1) !== m.receiveEpoch)) continue;
    const result=outcomes.get(MS().key(m));
    const uncertain=!result || !["succeeded","failed"].includes(result.status);
    // Confirmed source removals and flags already update the local index. Keep
    // its complete list; only destinations and uncertain results need a refresh.
    const verifySource=forceRefresh || uncertain;
    add(m.accountId,m.folder,verifySource);
    const destination = operationDestination(m,target,action,result);
    const verifyDestination=forceRefresh || uncertain || (result.status === "succeeded" && !["seen","flagged"].includes(action));
    if (destination && destination !== m.folder) add(m.accountId,destination,verifyDestination);
    if (viewFolder && viewFolder !== m.folder && viewFolder !== destination
        && (!!m.gmMsgid || folderInfo(m.accountId, m.folder)?.role === "all")) {
      add(m.accountId, viewFolder, verifySource);
    }
    if (Array.isArray(result?.affectedFolders)) {
      for (const af of result.affectedFolders) {
        if (!af || af === m.folder || af === destination) continue;
        if (S.lists.has(key(m.accountId, af)) || S.folder === af) add(m.accountId, af, forceRefresh || uncertain);
      }
    }
    if (window.MailBeaconViews.isVirtual(S.folder)) {
      const sources=window.MailBeaconViews.sources(S.folder,S.folders[m.accountId]||[]);
      const verify=forceRefresh || sources.some(src=>(src.folder===m.folder && verifySource) || (src.folder===destination && destination!==m.folder && verifyDestination));
      add(m.accountId,S.folder,verify);
    }
  }
  for (const {id,folder,verify} of folders.values()) loadList(id,folder,{force:true,...(verify ? {forceRefresh:true} : {})});
  const realFoldersByAccount = new Map();
  for (const { id, folder } of folders.values()) {
    if (!folder || folder.startsWith("__") || window.MailBeaconViews.isVirtual(folder)) continue;
    if (!realFoldersByAccount.has(id)) realFoldersByAccount.set(id, []);
    realFoldersByAccount.get(id).push(folder);
  }
  for (const id of new Set([...folders.values()].map(f => f.id))) {
    const affected = realFoldersByAccount.get(id);
    scheduleSidebarCounts({ accountId: id, remote: !["seen", "flagged"].includes(action), force: true, ...(affected?.length ? { folders: affected } : {}) });
  }
}
function showOperationOutcome(result) {
  S.lastOperation = result;
  syncNativeMenu();
  const summary = MO().summary(result);
  toast(summary.text,!summary.ok);
  const box = $("#toast");
  if (!box) return;
  box.insertAdjacentHTML("beforeend", '<button data-action="operation-details">查看记录</button>');
  if(summary.failed && S.lastRequest) box.insertAdjacentHTML("beforeend", '<button data-action="operation-retry">重试失败项</button>');
  if(summary.unknown || (summary.failed && !S.lastRequest)) box.insertAdjacentHTML("beforeend", '<button data-action="operation-refresh">刷新核对</button>');
  if (result.undoToken && result.expiresAt > Date.now()) {
    clearTimeout(toastTimer);
    box.insertAdjacentHTML("beforeend", '<button data-action="operation-undo">撤销</button>');
    toastTimer = setTimeout(()=> { $('[data-action="operation-undo"]',box)?.remove(); if(summary.ok) box.hidden=true; }, Math.min(10000,result.expiresAt-Date.now()));
  }
}
async function showOperationHistory() {
  hideReaderHint({ immediate: true });
  menuReturnFocus = document.activeElement;
  const overlay = $("#overlay");
  // 先占住弹层，再异步取记录；迟到的请求不能覆盖后来打开的写信表单。
  overlay.innerHTML = `<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="operation-history-title"><section class="sheet operation-history"><header><h2 id="operation-history-title">操作记录</h2><button class="icon-btn" data-action="overlay-close" aria-label="关闭">${icon("x")}</button></header><p class="hint">只重试明确失败的邮件；结果待确认时请先刷新原文件夹和目标文件夹核对。</p><div class="operation-records" role="status"><p class="hint">正在读取操作记录…</p></div></section></div>`;
  const sheet = $(".operation-history", overlay);
  $('[data-action="overlay-close"]', sheet)?.focus();
  try {
    const results = await invoke("list_mail_operations");
    if (!sheet.isConnected) return;
    $(".operation-records", sheet).innerHTML = results.length ? results.map(r=>`<article><strong>${esc(MO().summary(r).text)}</strong>${r.items.map(m=>`<p><span class="operation-state ${esc(m.status)}">${esc({succeeded:"成功",failed:"失败",unknown:"待确认"}[m.status]||"待确认")}</span>${esc(account(m.source.accountId)?.email||m.source.accountId)} · ${esc(folderInfo(m.source.accountId,m.source.folder)?.name||m.source.folder)} · #${m.source.uid}<small>${esc(m.message)}</small></p>`).join("")}</article>`).join("") : '<p class="hint">还没有操作记录</p>';
  } catch(e) {
    if (sheet.isConnected) { $(".operation-records", sheet).innerHTML = '<p class="hint">读取失败，请关闭后重试。</p>'; fail(e); }
  }
}

async function undoLastOperation() {
  const result = S.lastOperation;
  if (!result?.undoToken || result.expiresAt <= Date.now()) return toast("撤销已过期，请到目标文件夹核对",true);
  const token = result.undoToken; result.undoToken = null;
  syncNativeMenu();
  S.lastRequest = null;
  $('[data-action="operation-undo"]')?.remove();
  $('[data-action="operation-retry"]')?.remove();
  try {
    const undone = await invoke("undo_mail_operation",{token});
    refreshOperationSources([...undone.items.map(m=>m.source),...result.items.map(m=>m.source)],null,{results:undone.items});
    // 撤销是逐项反向移动，不能拿原来的归档/删除动作重试。
    S.lastRequest = null;
    showOperationOutcome(undone);
  } catch(e) { fail(e); }
}
async function runMailOperation(action, messages, {value=null,target=null,quiet=false}={}) {
  const items = [];
  for (const source of messages) {
    // 查同位置的新摘要仅用于检测身份变化，不能拿它替换历史操作的完整引用。
    const current = findMsg(selectionOf(source));
    const recordedIdentity = source.receiveEpoch != null || source.uidValidity != null;
    if (recordedIdentity && ((account(source.accountId)?.receiveEpoch ?? 1) !== (source.receiveEpoch ?? 1)
        || (current && MS().key(current) !== MS().key(source)))) {
      toast("原邮件所属邮箱已发生变化，请刷新后重新选择；未操作其他邮件", true);
      return false;
    }
    // 仅最初的无身份 UI selection 可解析当前摘要，历史操作引用绝不重新绑定。
    items.push(recordedIdentity ? { ...current, ...source, localOnly: !!(current?.localOnly || source.localOnly) } : current || source);
  }
  if (!items.length || items.some(m=>S.moving.has(messageKey(m)))) return false;
  const flagOperation = action === "seen" || action === "flagged";
  if (flagOperation && items.some(m => !account(m.accountId)
      || (account(m.accountId).receiveProtocol !== "pop3" && !window.MailBeaconSearch.source(m)))) {
    return toast("原邮件身份尚未确认或已变化，请刷新后重新选择；未修改邮件", true);
  }
  // The guarded mutation validates the exact mailbox and UID itself. Reading a
  // cached body is independent and must never block or cancel a flag intent.
  if (!flagOperation && items.some(m=>localReadOnly(m))) return toast("离线快照只供阅读，请连接邮箱后再整理",true);
  let confirmed = false;
  if (action === "trash") {
    const parts = MO().partitionTrash(items,(a,f)=>folderInfo(a,f)?.role);
    if (parts.permanent.length && parts.normal.length) return toast("请分开选择普通邮件和已删除邮件，避免误删",true);
    if (parts.permanent.length && !(confirmed = await confirmPermanent(parts.permanent))) return false;
  }
  const refs = items.map(m=>MS().source(m));
  const activeViewFolder = typeof S.folder === "string" && S.folder && !S.folder.startsWith("__") && !S.activeSavedView ? S.folder : undefined;
  const prevInboxUnreadByKey = new Map();
  for (const m of items) prevInboxUnreadByKey.set(MS().key(m), isEntityInboxUnread(m));
  const request = {operationId:globalThis.crypto?.randomUUID?.() || `mail-${Date.now()}-${++operationSequence}`,action,value,target,permanentConfirmed:confirmed,items:refs,...(activeViewFolder ? {viewFolder:activeViewFolder} : {})};
  for (const m of items) {
    S.moving.add(messageKey(m));
    if (flagOperation) S.flagOperations.set(MS().key(m), { action, value, operationId: request.operationId });
    if (action === "seen") setSeenIntent(MS().key(m), request.operationId);
  }
  renderList();
  renderReader();
  const before = currentList();
  const batchOperation = S.batchMode;
  const selected = S.sel && {...S.sel};
  const selectedIndex = selected ? before.findIndex(m=>messageKey(m)===messageKey(selected)) : -1;
  try {
    const reply = await invoke("execute_mail_operation",{request});
    if (!Array.isArray(reply?.items)) throw new Error("未收到操作完成记录，请刷新核对，勿重复操作");
    const result = { ...MO().completeResult(reply,refs), action, value };
    const successful = [];
    const countedLogicalKeys = new Set();
    for (const item of result.items) {
      if (item.status !== "succeeded") continue;
      const source = refs.find(m=>MS().key(m)===MS().key(item.source));
      if (!source || !account(source.accountId) || (account(source.accountId).receiveEpoch ?? 1) !== source.receiveEpoch) continue;
      const current = findMsg(source);
      if (current && MS().key(current)!==MS().key(source)) continue;
      const primaryRev = Number.isSafeInteger(item.flagsRevision)
        ? item.flagsRevision
        : (Number.isSafeInteger(item.folderRevisions?.[source.folder]) ? item.folderRevisions[source.folder] : undefined);
      const appliedValue = flagOperation ? mergeConfirmedFlags(source, { [action]: value }, primaryRev, true)[action] : value;
      if (flagOperation && appliedValue !== value) item.superseded = true;
      if (!current) continue;
      successful.push(source);
      const lk = logicalKey(current);
      const shouldCountUnread = !lk || !countedLogicalKeys.has(lk);
      if (lk) countedLogicalKeys.add(lk);
      const capturedPrevInboxUnread = prevInboxUnreadByKey.get(MS().key(source));
      if (action === "seen" || action === "flagged") {
        applyEntityPatch(
          { ...current, ...source },
          { [action]: appliedValue },
          {
            source,
            flagsRevision: primaryRev,
            folderRevisions: item.folderRevisions || null,
            acknowledgement: !item.superseded,
            updateUnreadCount: action === "seen" && shouldCountUnread,
            prevInboxUnread: capturedPrevInboxUnread,
          },
        );
      } else {
        const gmId = current.gmMsgid;
        const targetRole = target ? folderInfo(source.accountId, target)?.role : null;
        const isDestructiveMove = action === "trash" || action === "junk" || targetRole === "trash" || targetRole === "junk";
        const inboxRev = source.folder === "INBOX" && Number.isSafeInteger(primaryRev)
          ? primaryRev
          : (Number.isSafeInteger(item.folderRevisions?.INBOX) ? item.folderRevisions.INBOX : undefined);
        dropEntity(
          { ...current, ...source },
          {
            action,
            targetFolder: target,
            viewFolder: activeViewFolder,
            prevInboxUnread: shouldCountUnread ? capturedPrevInboxUnread : false,
            inboxRevision: inboxRev,
          },
        );
        const destination = operationDestination(source,target,action,item);
        const allMailPath = folderByRole(source.accountId, "all")?.path;
        for (const folder of [destination,...window.MailBeaconViews.VIEWS.map(v=>v.key)].filter(Boolean)) {
          if (folder===source.folder || (folder===S.folder && window.MailBeaconViews.isVirtual(folder))) continue;
          if (gmId && !isDestructiveMove && (folder === allMailPath || folder === "[Gmail]/All Mail" || folder === "__starred")) continue;
          const k=key(source.accountId,folder); S.lists.delete(k); folderLru.delete(k); S.loading.delete(k); S.exhausted.delete(k); S.listCompleteMeta.delete(k); S.listSeq.set(k,(S.listSeq.get(k)||0)+1);
        }
      }
      S.batch.delete(MS().key(source));
    }
    if (!["seen","flagged"].includes(action) && selected && isSel(selected) && successful.some(m=>messageKey(m)===messageKey(selected))
        && !currentListRaw().some(m=>messageKey(m)===messageKey(selected))) {
      const removed = new Set(successful.map(messageKey));
      const next = [...before.slice(selectedIndex+1),...before.slice(0,selectedIndex).reverse()].find(m=>!removed.has(messageKey(m)));
      if (next && !batchOperation && !S.batchMode) openMessage(selectionOf(next)); else { ++openSeq; S.sel=null; S.msg=null; }
    }
    refreshOperationSources(items,target,{action,results:result.items,viewFolder:activeViewFolder});
    if (!quiet || !MO().summary(result).ok) { S.lastRequest=request; showOperationOutcome(result); }
    return MO().summary(result).ok;
  } catch(e) {
    fail(`操作结果未确认：${String(e)}。请刷新核对，勿重复操作`);
    refreshOperationSources(items,target,{action,viewFolder:activeViewFolder});
    return false;
  } finally {
    for (const m of items) {
      S.moving.delete(messageKey(m));
      if (S.flagOperations.get(MS().key(m))?.operationId === request.operationId) S.flagOperations.delete(MS().key(m));
    }
    updateBadge(); render();
  }
}
async function moveCurrent(role,target,source=S.sel) {
  if (!source || !findMsg(source) || target===source.folder) return false;
  return runMailOperation(target ? "move" : role,[source],{target:target||null});
}
async function bulkAction(action,button) {
  const items = MS().items(selectionGroups(),S.batch);
  if (!items.length) return;
  if (action==="snooze") {
    const sources = items.map(m => window.MailBeaconSearch?.source(m)).filter(s => s && account(s.accountId)?.receiveProtocol !== "pop3");
    if (!sources.length) return toast("所选邮件暂不支持稍后处理", true);
    menuReturnFocus = document.activeElement;
    return window.MailBeaconProductivity?.snoozeDialog({
      overlay: $('#overlay'),
      title: `批量稍后处理 · 共 ${sources.length} 封`,
      onClose: closeOverlay,
      onSave: async dueAt => {
        const outcomes = await Promise.allSettled(sources.map(source => invoke('set_mail_snooze', { source, dueAt, id: null, expectedVersion: null, anchors: [] })));
        outcomes.forEach(r => { if (r.status === 'fulfilled') upsertReminder(r.value); });
        renderSidebar(); renderList();
        const failed = outcomes.filter(r => r.status === 'rejected');
        if (failed.length) throw new Error(`已设置 ${outcomes.length - failed.length} 封，失败 ${failed.length} 封：${failed.map(r => r.reason).join('；')}`);
        toast(`已将 ${sources.length} 封邮件设为稍后处理`);
      },
    });
  }
  if (action==="move") {
    const ids = [...new Set(items.map(m=>m.accountId))];
    const folders = (S.folders[ids[0]]||[]).filter(f=>ids.every(id=>(S.folders[id]||[]).some(other=>other.path===f.path)) && items.every(m=>m.folder!==f.path));
    return folders.length ? showMenu(button,folders.map(f=>({label:f.name,run:()=>runMailOperation("move",items,{target:f.path})}))) : toast("所选账户没有共同的目标文件夹，请分账户移动",true);
  }
  if (action==="trash") {
    const parts = MO().partitionTrash(items,(a,f)=>folderInfo(a,f)?.role);
    // Permanent deletion is always a separate, explicit batch.
    if (parts.normal.length && parts.permanent.length) return runMailOperation("trash",parts.normal);
  }
  const value = action === "unseen" ? false : action === "seen" ? true : action === "flagged" ? !items.every(m => m.flagged) : null;
  return runMailOperation(action==="unseen"?"seen":action,items,{value});
}

async function downloadMessage(source = S.sel) {
  if (!source) return;
  const sel = selectionOf(source);
  const id = messageKey(sel);
  if (S.downloading.has(id)) return;
  S.downloading.add(id);
  syncNativeMenu();
  toast("正在下载邮件…");
  try {
    const path = await invoke("save_message", sel);
    toast(`邮件已保存到 ${path.split(/[\\/]/).slice(-2).join("/")}`);
  } catch (e) {
    fail(e);
  } finally {
    S.downloading.delete(id);
    syncNativeMenu();
  }
}

async function setFlag(m, flag, value) {
  if (!m || m.folder === "__outbox") return;
  const popKey = flag === "flagged" && value && !m.flagged && S.sel && messageKey(S.sel) === messageKey(m)
    ? messageKey(m)
    : null;
  if (flag === "flagged") pendingStarPopKey = popKey;
  try {
    return await runMailOperation(flag, [m], { value });
  } finally {
    if (popKey && pendingStarPopKey === popKey) pendingStarPopKey = null;
  }
}
async function markAllRead() {
  return runMailOperation("seen",currentList().filter(m=>!m.seen),{value:true});
}

function go(folder, acct = S.acct) { return guardComposeNavigation(() => goNow(folder, acct)); }
function goNow(folder, acct = S.acct) {
  setDrawerOpen(false);
  clearTimeout(stepRepeatTimer); stepRepeatTimer = 0;
  clearTimeout(searchLocalTimer); searchLocalTimer = 0;
  clearBatch();
  ++openSeq;
  resetProductivityNavigation();
  S.acct = acct;
  S.folder = folder;
  S.sel = null;
  S.msg = null;
  S.filter = "all";
  revealActiveNav({ acct, folder, savedViewId: null });
  if (["__snoozed","__reminders","__attachments"].includes(folder)) { refreshMailReminders(); render(); return; }
  const targets = acct === "all" ? S.accounts.map((a) => a.id) : [acct];
  for (const id of targets) {
    touchFolderLru(key(id, folder));
  }
  evictInactiveFoldersLru();
  for (const id of targets) {
    // 列表现在优先读本地索引（完整收件箱一次给全），进入文件夹时重新读一遍
    // 才能保证「所有收件箱」也拿到每个账号的完整列表
    loadList(id, folder);
    if (!S.folders[id]) loadFolders(id);
  }
  render();
}

/** 从系统通知打开：切视图时不走 go() 的 ++openSeq，避免取消紧随其后的 openMessage。 */
function openFromNotification(sel) {
  markWakingFromBackend();
  return guardComposeNavigation(() => openFromNotificationNow(sel), sel);
}
async function openFromNotificationNow(sel) {
  const plan = window.MailBeaconNotificationOpen?.planOpenFromNotification?.(sel, {
    acct: S.acct,
    folder: S.folder,
  });
  if (!plan) return;
  const currentAccount = account(plan.sel.accountId);
  if (!currentAccount || (plan.sel.receiveEpoch != null && plan.sel.receiveEpoch !== (currentAccount.receiveEpoch ?? 1))) {
    return toast("这条通知已失效：原邮箱不存在或账户已发生变化，请从当前邮箱打开邮件", true);
  }
  revealActiveNav({ acct: plan.sel.accountId, folder: plan.sel.folder, savedViewId: null });
  if (plan.switchView || S.activeSavedView || ["__snoozed","__reminders","__attachments"].includes(S.folder)) {
    resetProductivityNavigation();
    S.acct = plan.sel.accountId;
    S.folder = plan.sel.folder;
    S.filter = "all";
    touchFolderLru(key(plan.sel.accountId, plan.sel.folder));
    evictInactiveFoldersLru();
    loadList(plan.sel.accountId, plan.sel.folder);
    if (!S.folders[plan.sel.accountId]) loadFolders(plan.sel.accountId);
    if (!plan.openUid) {
      S.sel = null;
      S.msg = null;
      render();
    }
  }
  if (plan.openUid) await openMessage(plan.sel);
  else if (!plan.switchView) render();
}

// ---------------------------------------------------------------------------
// 原生菜单：状态变化合并同步，执行时再次检查，避免过期菜单操作旧邮件。
// ---------------------------------------------------------------------------
let nativeMenuStarted = false;
let nativeMenuPending = false;
let nativeMenuQueued = false;
let nativeMenuWriting = false;
let nativeMenuDirty = false;
let nativeMenuSignature = "";
let nativeMenuExpiryTimer = null;
let applicationMenuOpen = false;
let applicationMenuEditTarget = null;
const usesNativeMenu = () => !!window.__TAURI_INTERNALS__ && !!window.MailBeaconNativeMenu;
document.addEventListener("focusin", (event) => {
  if (!window.MailBeaconPlatform?.isWindows || !usesNativeMenu()) return;
  if (event.target.matches?.('textarea, #c-body, input:not([type="checkbox"]):not([type="radio"]):not([type="button"]):not([type="submit"]):not([type="file"]):not([type="range"]):not([type="color"])')) {
    applicationMenuEditTarget = event.target;
  }
});
async function openApplicationMenu(anchor) {
  if (!window.MailBeaconPlatform?.isWindows || !usesNativeMenu() || applicationMenuOpen || !anchor) return;
  applicationMenuOpen = true;
  anchor.setAttribute("aria-expanded", "true");
  try {
    // Tab/Enter can move focus onto this button. Restore the existing edit
    // target so native Cut/Copy/Paste keeps the input or rich-text selection.
    const edit = applicationMenuEditTarget;
    if (document.activeElement === anchor && edit?.isConnected && !edit.disabled && edit.getClientRects().length) {
      const sheet = edit.id === "c-body" && edit.closest(".compose-sheet");
      if (sheet) restoreSelection(sheet);
      else edit.focus({ preventScroll: true });
    } else if (!document.activeElement || document.activeElement === document.body || document.activeElement === document.documentElement) {
      anchor.focus?.({ preventScroll: true });
    }
    // Refresh availability before entering the native menu's event loop.
    await invoke("set_native_menu_state", { states: nativeMenuStates() });
    const rect = anchor.getBoundingClientRect();
    await invoke("popup_native_menu", { x: rect.left, y: rect.bottom + 4 });
  } catch (error) {
    fail(`打开应用菜单失败：${String(error)}`);
  } finally {
    applicationMenuOpen = false;
    anchor.setAttribute("aria-expanded", "false");
    if (!document.activeElement || document.activeElement === document.body || document.activeElement === document.documentElement) {
      anchor.focus?.({ preventScroll: true });
    }
  }
}
function overlayHasContent() {
  const el = $("#overlay");
  if (!el) return false;
  return typeof el.childElementCount === "number" ? el.childElementCount > 0 : !!el.innerHTML;
}
function nativeMenuStates() {
  const modal = overlayHasContent() || isDrawerOpen()
    || !!window.MailImageLightbox?.isOpen?.()
    || !!window.MailBeaconAttachments?.previewActive?.();
  return window.MailBeaconNativeMenu?.states(S, {
    message: findMsg(S.sel), modal, pending: nativeMenuPending, now: Date.now(),
  }) || [];
}
function syncNativeMenu() {
  if (!nativeMenuStarted || nativeMenuQueued) return;
  if (isWindowSuspended()) {
    clearTimeout(nativeMenuExpiryTimer);
    nativeMenuExpiryTimer = null;
    suspendDirty.nativeMenu = true;
    return;
  }
  nativeMenuQueued = true;
  Promise.resolve().then(flushNativeMenu);
}
async function flushNativeMenu() {
  nativeMenuQueued = false;
  if (isWindowSuspended()) {
    clearTimeout(nativeMenuExpiryTimer);
    nativeMenuExpiryTimer = null;
    suspendDirty.nativeMenu = true;
    return;
  }
  if (nativeMenuWriting) { nativeMenuDirty = true; return; }
  clearTimeout(nativeMenuExpiryTimer);
  nativeMenuExpiryTimer = null;
  const expiry = S.lastOperation?.undoToken && S.lastOperation.expiresAt;
  if (expiry > Date.now()) nativeMenuExpiryTimer = setTimeout(syncNativeMenu, Math.min(2147483647, expiry - Date.now() + 1));
  const states = nativeMenuStates();
  const signature = JSON.stringify(states);
  if (signature === nativeMenuSignature) return;
  nativeMenuWriting = true;
  try {
    await invoke("set_native_menu_state", { states });
    nativeMenuSignature = signature;
  } catch (e) { console.warn("更新原生菜单失败", e); }
  finally {
    nativeMenuWriting = false;
    if (nativeMenuDirty) { nativeMenuDirty = false; syncNativeMenu(); }
  }
}
async function initNativeMenu() {
  if (!usesNativeMenu() || nativeMenuStarted) return;
  const appMenu = $("#app-menu");
  if (appMenu) appMenu.hidden = !window.MailBeaconPlatform?.isWindows;
  nativeMenuStarted = true;
  const cleanup = [];
  try {
    cleanup.push(await listen("native-menu-error", (e) => fail(String(e.payload))));
    cleanup.push(await listen("native-menu", (e) => runNativeMenuAction(e.payload).catch(fail)));
    // 各类表单共用 overlay；观察内容变化即可覆盖打开、关闭和异步加载，不修改 DOM。
    if (typeof MutationObserver === "function" && $("#overlay")) {
      new MutationObserver(syncNativeMenu).observe($("#overlay"), { childList: true, subtree: true });
    }
    syncNativeMenu();
  } catch (e) {
    nativeMenuStarted = false;
    for (const stop of cleanup) stop?.();
    fail(`原生菜单暂时不可用：${String(e)}`);
  }
}

async function runNativeMenuAction(action) {
  if (window.MailBeaconAttachments?.previewActive?.() || window.MailImageLightbox?.isOpen?.()) return;
  if (!nativeMenuStates().some(item => item.id === action && item.enabled)) return;
  const m = findMsg(S.sel);
  const source = m ? { ...MS().source(m), localOnly: localReadOnly(m) } : null;
  nativeMenuPending = true;
  syncNativeMenu();
  try {
    switch (action) {
      case "settings": return openSettings();
      case "compose": setDrawerOpen(false); return openCompose();
      case "check-mail": return await checkMail();
      case "download-message": return await downloadMessage(source);
      case "create-folder": return openCreateFolder(null, window.MailBeaconNativeMenu.createFolderAccount(S)?.id);
      case "search": return openMailSearch();
      case "toggle-sidebar": return toggleSidebar();
      case "toggle-threads": return toggleThreads();
      case "filter-all": case "filter-unread": case "filter-starred":
        S.filter = { "filter-all":"all", "filter-unread":"unread", "filter-starred":"flagged" }[action];
        return renderList();
      case "send-records": return await openSendRecords();
      case "operation-history": return await showOperationHistory();
      case "reply": case "reply-all": case "forward": {
        const draft = draftFor(action);
        if (draft) { hideReaderHint(); return openCompose(draft); }
        return;
      }
      case "archive": hideReaderHint(); return await moveCurrent("archive", null, source);
      case "trash": return await moveCurrent("trash", null, source);
      case "move": {
        const anchor = $('#reader [data-action="move-menu"]');
        return anchor && showMoveMenu(anchor, source);
      }
      case "toggle-seen": return await setFlag(source, "seen", !m.seen);
      case "toggle-flagged": hideReaderHint(); return await setFlag(source, "flagged", !m.flagged);
      case "undo-mail-operation": return await undoLastOperation();
      case "shortcuts": setDrawerOpen(false); return openShortcuts();
    }
  } finally {
    nativeMenuPending = false;
    syncNativeMenu();
  }
}

function openShortcuts() {
  setDrawerOpen(false);
  if ($("#overlay").innerHTML) return;
  hideReaderHint({ immediate: true });
  menuReturnFocus = document.activeElement;
  const groups = [
    ["常用操作", [[primaryShortcut("N"), "写新邮件"], [primaryShortcut("N", { shift: true }), "收取新邮件"], [`${primaryShortcut("F")} · /`, "搜索邮件"], [primaryShortcut(","), "设置"], ["?", "打开 / 关闭快捷键说明"]]],
    ["阅读与分拣", [["J / ↓ · K / ↑", "下一封 · 上一封"], ["Space", "先滚动正文，到底后优先打开下一封未读"], ["E · S · U", "归档 · 星标 · 切换已读"], ["R · A · F", "快速回复 · 全部回复 · 转发（加 Shift 打开完整窗口）"], ["Delete / ⌫", "移到已删除；已删除中的邮件需确认后彻底删除"], [`${primaryShortcut("A")}（列表）`, "全选当前已加载邮件并进入多选"], ["Shift + F10", "打开当前焦点邮件快捷菜单"], ["Esc", "关闭弹层、退出多选、搜索或取消选择"]]],
    ["编辑文字", [[`${primaryShortcut("Z")} / ${primaryShortcut("Z", { shift: true })}`, "撤销 / 重做文字编辑"], [["A", "C", "X", "V"].map(key => primaryShortcut(key)).join(" · "), "全选 · 复制 · 剪切 · 粘贴"], [primaryShortcut("Enter"), "发送当前邮件"]]],
  ];
  $("#overlay").innerHTML = `<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="shortcuts-title"><section class="sheet shortcut-sheet">
    <div class="sheet-head"><h3 id="shortcuts-title">键盘快捷键</h3><button class="icon-btn" type="button" data-action="overlay-close" aria-label="关闭快捷键说明">${icon("x")}</button></div>
    <div class="shortcut-content" tabindex="0" role="region" aria-label="快捷键列表">${groups.map(([title,rows]) => `<section><h4>${title}</h4><dl>${rows.map(([keys,label]) => `<div><dt><kbd>${keys}</kbd></dt><dd>${label}</dd></div>`).join("")}</dl></section>`).join("")}
    <p class="shortcut-note">在输入框、写信窗口和其他弹层中，单字母阅读快捷键不会生效。邮件整理的撤销请使用「编辑 → 撤销邮件操作」，与文字撤销分别处理。</p></div>
  </section></div>`;
  $('.shortcut-sheet [data-action="overlay-close"]')?.focus();
}

// ---------------------------------------------------------------------------
// 弹层：菜单、写信、设置
// ---------------------------------------------------------------------------
let menuReturnFocus = null;
let menuCleanup = null;
let attachmentMenuRequest = 0;
function openSendRecords() {
  setDrawerOpen(false);
  hideReaderHint({ immediate: true });
  return window.MailBeaconSendRecords?.open({
    overlay: $("#overlay"), invoke, accountId: S.acct === "all" ? null : S.acct,
    onBufferAction: bufferAction,
    onCheck: async (id, record) => {
      try {
        if (record?.id) {
          try {
            const verified = await invoke("verify_unknown_send", { id: record.id, sendId: record.id });
            if (verified?.id) {
              onSendRecord(verified);
              if (verified.status === "accepted") {
                const msg = "已在服务器「已发送」中核对确认邮件已送达";
                toast(msg);
                return msg;
              }
            }
          } catch {
            // 后端命令未就绪或离线无法直接对账时回退至跳转已发送目录人工核查
          }
        }
        await loadFolders(id, { report: true });
        const sent = folderByRole(id, "sent");
        if (!sent) return fail("此账户没有已发送文件夹，可在邮箱网页版核查；发送记录查不到不代表没有发送");
        closeOverlay(); go(sent.path, id);
      } catch (e) { fail(e); }
    },
  });
}

const SETTINGS_SUBFORM_SELECTOR = ".alias-form, .signature-form, .body-cache-form, .auto-download-form, .account-repair-form";

function hasDirtySettingsForms() {
  const overlay = $("#overlay");
  if (!overlay || typeof overlay.querySelectorAll !== "function") return false;
  return !![...overlay.querySelectorAll(SETTINGS_SUBFORM_SELECTOR)]
    .some((form) => form.dataset?.dirty === "true");
}

function markSettingsSubformDirty(form, dirty = true) {
  if (!form) return;
  form.dataset.dirty = dirty ? "true" : "false";
  const badge = $(".unsaved-badge", form);
  if (badge) badge.hidden = !dirty;
  if (!dirty && !hasDirtySettingsForms()) {
    const confirmBox = $("#overlay .settings-unsaved-confirm");
    if (confirmBox) confirmBox.hidden = true;
  }
}

function requestOverlayClose() {
  const overlay = $("#overlay");
  if (overlay && hasDirtySettingsForms()) {
    const confirmBox = $(".settings-unsaved-confirm", overlay);
    if (confirmBox) {
      if (confirmBox.hidden) {
        confirmBox.hidden = false;
        $('[data-action="settings-stay"]', confirmBox)?.focus();
      } else {
        confirmBox.hidden = true;
        const dirtyForm = [...(overlay.querySelectorAll?.(SETTINGS_SUBFORM_SELECTOR) || [])]
          .find((form) => form.dataset?.dirty === "true");
        const restoreTarget = dirtyForm?.querySelector?.("textarea, input:not([type='hidden']):not(:disabled), select:not(:disabled), button:not(:disabled)")
          || overlay.querySelector?.('.sheet [data-action="overlay-close"]')
          || overlay.querySelector?.('.sheet button:not(:disabled)');
        restoreTarget?.focus?.({ preventScroll: true });
      }
      return;
    }
  }
  closeOverlay();
}

function closeOverlay() {
  finishAccountDrag(true);
  ++mailAttachmentRequest;
  if (pendingDeleteConfirm) { const resolve=pendingDeleteConfirm; pendingDeleteConfirm=null; resolve(false); }
  window.MailBeaconSendRecords?.close();
  if ($('.sheet[data-busy="true"]', $('#overlay'))) return;
  ++attachmentMenuRequest;
  menuCleanup?.();
  window.MailBeaconDropdown?.close();
  const compose = $(".compose-sheet", $('#overlay'));
  if (compose) closeComposeView(compose);
  $("#overlay").innerHTML = "";
  // 刷新邮箱会重绘侧栏，账户菜单仍要把焦点还给当前的入口。
  const focus = menuReturnFocus?.isConnected ? menuReturnFocus
    : menuReturnFocus?.dataset?.action === "account-menu" ? $('[data-action="account-menu"]') : null;
  menuReturnFocus = null;
  if (focus?.isConnected) focus.focus();
}

function showMenu(anchor, entries, point = null) {
  finishBatchDrag(true);
  finishAccountDrag(true);
  ++attachmentMenuRequest;
  menuCleanup?.();
  const overlay = $("#overlay");
  const r = anchor.getBoundingClientRect();
  menuReturnFocus = anchor;
  overlay.innerHTML = '<div class="scrim" style="background:none" data-close></div>';
  const panels = [];
  const closeChildren = (depth) => {
    while (panels.length > depth + 1) {
      const child = panels.pop();
      child.parent?.setAttribute("aria-expanded", "false");
      child.parent?.removeAttribute("aria-controls");
      child.menu.remove();
    }
  };
  const draw = (items, depth, parent = null, label = "邮件操作") => {
    const menu = document.createElement("div");
    menu.className = `menu${depth ? " menu-submenu" : ""}`;
    menu.setAttribute("role", "menu");
    menu.setAttribute("aria-label", label);
    menu.id = `action-menu-${depth}`;
    menu.innerHTML = items.map((e, i) => {
      if (e === "-") return '<div class="sep" role="separator"></div>';
      if (e.account !== undefined) {
        const textHtml = e.sublabel
          ? `<span class="account-choice-text"><span class="account-choice-label">${esc(e.label)}</span><span class="account-choice-mail">${esc(e.sublabel)}</span></span>`
          : `<span class="account-choice-label">${esc(e.label)}</span>`;
        return `<button role="menuitemradio" aria-checked="${!!e.check}" class="account-choice ${e.check ? "is-selected" : ""}" tabindex="-1" data-mi="${i}" title="${esc(e.account ? accountNavTitle(e.account) : e.label)}">${accountBadge(e.account, "sm")}${textHtml}${e.account ? accountStatusIconHtml(e.account.id) : ""}<span class="check" aria-hidden="true">${e.check ? icon("check") : ""}</span></button>`;
      }
      const children = !!e.children?.length;
      const image = safeAppIcon(e.image);
      const glyph = e.icon === "app" && !children
        ? `<span class="menu-app-icon" aria-hidden="true">${icon("app")}${image ? `<img src="${esc(image)}" alt="" decoding="async">` : ""}</span>`
        : e.check !== undefined ? `<span class="check">${e.check ? icon("check") : ""}</span>` : e.icon ? icon(e.icon) : "";
      return `<button role="menuitem" tabindex="-1" data-mi="${i}" title="${esc(e.label)}" ${e.disabled ? "disabled" : ""} ${children ? 'aria-haspopup="menu" aria-expanded="false"' : ""}>${glyph}<span class="menu-label">${esc(e.label)}</span>${e.sub ? `<span class="sub">${esc(e.sub)}</span>` : ""}${children ? `<span class="menu-chevron" aria-hidden="true">${icon("right")}</span>` : ""}</button>`;
    }).join("");
    overlay.appendChild(menu);
    const panel = { menu, parent };
    panels.push(panel);
    for (const img of menu.querySelectorAll(".menu-app-icon img")) {
      img.onload = () => img.parentElement.classList.add("has-image");
      img.onerror = () => { img.hidden = true; img.parentElement.classList.remove("has-image"); };
      if (img.complete && img.naturalWidth) img.onload();
    }
    const w = menu.offsetWidth, h = menu.offsetHeight;
    const origin = parent?.getBoundingClientRect();
    const owner = parent?.closest(".menu").getBoundingClientRect();
    const left = owner ? (owner.right + w + 4 <= innerWidth - 8 ? owner.right + 4 : owner.left - w - 4)
      : point ? point.x : r.left;
    const top = origin ? origin.top - 6 : point ? point.y
      : r.bottom + h + 6 > innerHeight ? r.top - h - 6 : r.bottom + 6;
    menu.style.left = Math.max(8, Math.min(left, innerWidth - w - 8)) + "px";
    menu.style.top = Math.max(8, Math.min(top, innerHeight - h - 8)) + "px";
    const buttons = [...menu.querySelectorAll('button:not(:disabled)')];
    const expand = (button, focus) => {
      const e = items[+button.dataset.mi];
      if (!e.children?.length) return;
      if (panels[depth + 1]?.parent !== button) {
        closeChildren(depth);
        draw(e.children, depth + 1, button, e.label);
        button.setAttribute("aria-expanded", "true");
        button.setAttribute("aria-controls", panels[depth + 1].menu.id);
      }
      if (focus) panels[depth + 1].menu.querySelector('button:not(:disabled)')?.focus();
    };
    menu.onkeydown = (ev) => {
      if (ev.isComposing || ev.metaKey || ev.ctrlKey || ev.altKey) return;
      if (ev.key === "Tab") { ev.preventDefault(); ev.stopPropagation(); closeOverlay(); return; }
      if ((ev.key === "ArrowLeft" || ev.key === "Escape") && depth) {
        ev.preventDefault(); ev.stopPropagation(); closeChildren(depth - 1); parent.focus(); return;
      }
      if (ev.key === "ArrowRight") {
        ev.preventDefault(); ev.stopPropagation();
        if (buttons.includes(document.activeElement)) expand(document.activeElement, true);
        return;
      }
      if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(ev.key) || !buttons.length) return;
      ev.preventDefault(); ev.stopPropagation(); closeChildren(depth);
      const i = buttons.indexOf(document.activeElement);
      const next = ev.key === "Home" ? 0 : ev.key === "End" ? buttons.length - 1
        : (i + (ev.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length;
      buttons[next].focus();
    };
    menu.onpointerover = (ev) => {
      const b = ev.target.closest("[data-mi]");
      if (!b || b.disabled || b.contains(ev.relatedTarget)) return;
      b.focus({ preventScroll: true });
      if (items[+b.dataset.mi].children?.length) expand(b, false);
      else closeChildren(depth);
    };
    menu.onscroll = () => closeChildren(depth);
    menu.onclick = (ev) => {
      const b = ev.target.closest("[data-mi]");
      if (!b || b.disabled) return;
      const entry = items[+b.dataset.mi];
      if (entry.children?.length) { expand(b, true); return; }
      closeOverlay();
      entry.run?.();
    };
    return menu;
  };
  const menu = draw(entries, 0);
  menu.querySelector('button:not(:disabled)')?.focus();
  // 别的入口可能直接换成写信/设置弹层，旧菜单的事件不能关掉新弹层。
  const onResize = () => {
    if (menu.isConnected && menu.parentElement === overlay) closeOverlay();
    else cleanup();
  };
  window.addEventListener("resize", onResize);
  const cleanup = () => {
    window.removeEventListener("resize", onResize);
    if (menuCleanup === cleanup) menuCleanup = null;
  };
  menuCleanup = cleanup;
}

function searchBySender(addr) {
  const sender = String(addr || "").trim();
  if (!sender) return;
  clearBatch();
  S.searching = true;
  S.searchScope = S.acct === "all" ? "all" : "account";
  S.searchFilters = { ...S.searchFilters, sender };
  reconcileBatchScope();
  requestServerSearch();
  renderList();
}

async function openContactsWithPrefill(name, addr) {
  await openContacts();
  if (!S.contactsUi) return;
  const lower = String(addr || "").trim().toLowerCase();
  const existing = (S.contactsUi.all || []).find((c) => (c.emails || []).some((e) => String(e).toLowerCase() === lower));
  if (existing) {
    S.contactsUi.detail = { contact: existing.id };
    renderContactsList();
    renderContactDetail();
    return;
  }
  S.contactsUi.detail = { contact: null };
  renderContactsList();
  renderContactDetail();
  const nameInput = $("#contact-name");
  const emailsInput = $("#contact-emails");
  if (nameInput && name) nameInput.value = name;
  if (emailsInput && addr) emailsInput.value = addr;
  (nameInput && !name ? nameInput : emailsInput || nameInput)?.focus?.();
}

/** 点发件人/收件人/抄送里的名字：菜单第一行显示完整地址，可复制、查往来邮件、写邮件或存通讯录。 */
function personMenuEntries(name, addr) {
  const cleanAddr = String(addr || "").trim();
  if (!cleanAddr) return null;
  const cleanName = String(name || "").trim();
  const full = cleanName ? `${cleanName} <${cleanAddr}>` : cleanAddr;
  const entries = [
    { label: full, disabled: true },
    "-",
    { label: "复制邮箱地址", icon: "copy", run: () => copyAddress(cleanAddr) },
    ...(cleanName ? [{ label: "复制姓名与地址", icon: "copy", run: () => copyAddress(full) }] : []),
    { label: "查看往来邮件", icon: "search", run: () => searchBySender(cleanAddr) },
    { label: "写邮件", icon: "pen", run: () => openCompose({ to: full }) },
    { label: "添加到通讯录…", icon: "userPlus", run: () => openContactsWithPrefill(cleanName, cleanAddr) },
  ];
  const ruleAcct = (S.sel?.accountId && account(S.sel.accountId)?.receiveProtocol !== "pop3")
    ? S.sel.accountId
    : rulesAccounts()[0]?.id;
  if (ruleAcct && window.MailBeaconRules?.ruleFromMessage) {
    entries.push({
      label: "按此发件人新建规则…",
      icon: "filter",
      run: () => openRules({ draft: window.MailBeaconRules.ruleFromMessage({ accountId: ruleAcct, fromName: cleanName, fromAddr: cleanAddr }) }),
    });
  }
  if (isSenderImageTrusted(cleanAddr)) {
    entries.push("-", { label: "取消始终显示此发件人图片", icon: "image", run: () => revokeSenderImageTrust(cleanAddr) });
  }
  return entries;
}

/** 未知类型（例如 .lic）没有系统推荐时，优先列出常见编辑器。 */
const ATTACHMENT_EDITORS = /^(TextEdit|Visual Studio Code|Code|Sublime Text|Typora|BBEdit|Xcode|TextMate|MacVim|文本编辑)$/i;

/** 系统推荐的应用；没有推荐时退回已安装应用，编辑器排前面。 */
function openWithApps(data) {
  const recommended = data?.recommended || [];
  const apps = recommended.length ? recommended : data?.installed || [];
  const unique = new Map();
  for (const app of apps) {
    if (!app?.path || !app.name) continue;
    const previous = unique.get(app.path);
    if (!previous || app.isDefault) unique.set(app.path, app);
  }
  const isEditor = (app) => ATTACHMENT_EDITORS.test(app.name) || ATTACHMENT_EDITORS.test(app.path.split("/").pop().replace(/\.app$/i, ""));
  const rank = (app) => app.isDefault ? 0 : !recommended.length && isEditor(app) ? 1 : 2;
  return [...unique.values()].sort((a, b) => rank(a) - rank(b));
}

/** 应用图标只接受后端生成的小尺寸 PNG，不加载本地路径或远程图片。 */
function safeAppIcon(value) {
  return typeof value === "string" && value.length <= 100000 && /^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/.test(value) ? value : null;
}

function appMenuEntries(source, apps) {
  return apps.map((app) => ({
    label: app.name,
    icon: "app",
    image: safeAppIcon(app.icon),
    sub: app.isDefault ? "默认" : undefined,
    run: () => openAttachmentWithApp(source, app.path),
  }));
}

/** 右键附件：常用操作在一级菜单，应用放进可滚动的「打开方式」二级菜单。 */
async function showAttachmentMenu(att) {
  const request = ++attachmentMenuRequest;
  const previousOverlay = $("#overlay")?.firstChild;
  const source = JSON.parse(att.dataset.attachmentSource);
  const windowsChooser = window.MailBeaconPlatform?.isWindows;
  const data = windowsChooser ? {} : await invoke("attachment_open_with", source).catch((err) => {
    fail(err);
    return null;
  });
  if (!data || !att.isConnected || request !== attachmentMenuRequest || $("#overlay")?.firstChild !== previousOverlay) return;
  const apps = openWithApps(data);
  const entries = [{ label: "打开", icon: "file", run: () => openAttachment(source, att) }];
  if (windowsChooser) entries.push({ label: "打开方式…", icon: "app", run: () => chooseAttachmentApp(source) });
  else if (apps.length) entries.push({ label: "打开方式", icon: "app", children: appMenuEntries(source, apps) });
  entries.push(
    "-",
    { label: "保存到「下载」", icon: "download", run: () => saveAttachmentFile(source) },
    { label: window.MailBeaconPlatform?.revealLabel || "在 Finder 中显示", icon: "folder", run: () => revealAttachment(source) },
  );
  showMenu(att, entries);
}

/** 双击/回车：先用默认程序打开；没有默认程序时退回「打开方式」列表。 */
async function openAttachment(source, anchor) {
  const request = ++attachmentMenuRequest;
  const previousOverlay = $("#overlay")?.firstChild;
  const stale = () => request !== attachmentMenuRequest || (anchor && !anchor.isConnected)
    || $("#overlay")?.firstChild !== previousOverlay;
  try {
    await invoke("open_attachment", source);
  } catch (err) {
    if (stale()) return;
    if (window.MailBeaconPlatform?.isWindows && anchor) {
      fail(err);
      return showMenu(anchor, [{ label: "选择打开应用…", icon: "app", run: () => chooseAttachmentApp(source) }]);
    }
    const data = await invoke("attachment_open_with", source).catch(() => null);
    if (stale()) return;
    const apps = openWithApps(data);
    if (!anchor || !apps.length) return fail(err);
    toast("没有默认打开方式，请选择应用");
    showMenu(anchor, appMenuEntries(source, apps));
  }
}

async function chooseAttachmentApp(source) {
  try { await invoke("choose_attachment_app", source); }
  catch (err) { fail(err); }
}

async function openAttachmentWithApp(source, appPath) {
  try {
    await invoke("open_attachment_with_app", { ...source, app: appPath });
  } catch (err) {
    fail(err);
  }
}

async function saveAttachmentFile(source) {
  try {
    const path = await invoke("save_attachment", source);
    toast(`已保存到 ${path.split(/[\\/]/).slice(-2).join("/")}`);
  } catch (err) {
    fail(err);
  }
}

async function revealAttachment(source) {
  try {
    await invoke("reveal_attachment", source);
  } catch (err) {
    fail(err);
  }
}

function showPersonMenu(btn) {
  const entries = personMenuEntries(btn.dataset.name || "", btn.dataset.addr || "");
  if (entries) showMenu(btn, entries);
}

/** 复制到剪贴板：优先 navigator.clipboard，旧 WebView 退回 execCommand。 */
async function copyText(text) {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {}
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.top = "-1000px";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    return ok;
  } catch {
    return false;
  }
}

async function copyAddress(addr) {
  if (await copyText(addr)) toast(`已复制 ${addr}`);
  else fail("复制失败，请手动选择地址");
}

function showMoveMenu(anchor, source, point = null) {
  if (!source || !findMsg(source)) return;
  const sel = { ...MS().source({ ...findMsg(source), ...source }), localOnly: localReadOnly(source) };
  const moving = S.moving.has(messageKey(sel));
  const activeRealFolder = typeof S.folder === "string" && S.folder && !S.folder.startsWith("__") && !S.activeSavedView ? S.folder : null;
  const isProjected = activeRealFolder && activeRealFolder !== sel.folder && folderInfo(sel.accountId, sel.folder)?.role === "all";
  const folders = (S.folders[sel.accountId] || []).filter((f) =>
    f.path !== sel.folder
    && f.role !== "starred"
    && (!isProjected || (f.path !== activeRealFolder && f.role !== "all"))
  );
  showMenu(anchor, [
    ...folders.map((f) => ({ label: f.name, icon: ROLE_ICON[f.role] || "folder", disabled: moving, run: () => moveCurrent("other", f.path, sel) })),
    ...(folders.length ? ["-"] : []),
    { label: "新建文件夹并移动…", icon: "plus", disabled: moving, run: () => openCreateFolder(sel) },
  ], point);
}

function showMessageMenu(anchor, source, point = null) {
  const m = findMsg(source);
  if (!m || m.folder === "__outbox") return;
  const sel = selectionOf(m);
  const seen = m.seen, flagged = m.flagged;
  const moving = S.moving.has(messageKey(sel));
  const downloading = S.downloading.has(messageKey(sel));
  // 保留右键时的完整身份，避免菜单打开后同 UID 的新邮件被误操作。
  const deleteSource = { ...MS().source(m), localOnly: localReadOnly(m) };
  const role = folderInfo(sel.accountId, sel.folder)?.role;
  const canTrash = () => sel.folder !== "__local_drafts" && !["trash", "local-drafts"].includes(folderInfo(sel.accountId, sel.folder)?.role);
  const canJunk = sel.folder !== "__local_drafts" && role !== "local-drafts";
  showMenu(anchor, [
    { label: seen ? "标为未读" : "标为已读", icon: "unread", sub: "U", disabled: moving, run: () => setFlag(deleteSource, "seen", !seen) },
    { label: flagged ? "取消星标" : "加星标", icon: "star", sub: "S", disabled: moving, run: () => setFlag(deleteSource, "flagged", !flagged) },
    "-",
    ...(readerTranslation && isSel(m) ? readerTranslation.menu() : []),
    { label: "稍后处理…", icon:"clock", disabled: moving || account(m.accountId)?.receiveProtocol === "pop3" || !window.MailBeaconSearch?.source(m), run: () => snoozeMessage(m) },
    { label: downloading ? "正在下载邮件…" : "下载邮件（.eml）", icon: "download", disabled: downloading || moving, run: () => downloadMessage(sel) },
    { label: "移动到…", icon: "folder", disabled: moving, run: () => showMoveMenu(anchor, sel, point) },
    ...(canJunk ? [{ label: role === "junk" ? "不是垃圾邮件" : "标为垃圾邮件", icon: "junk", disabled: moving || localReadOnly(m), run: () => moveCurrent(role === "junk" ? "inbox" : "junk", role === "junk" ? "INBOX" : null, deleteSource) }] : []),
    ...(canTrash() ? [{ label: "删除邮件", icon: "trash", sub: "⌫", disabled: moving || localReadOnly(m) || !folderByRole(sel.accountId, "trash"), run: () => {
      // 此入口只移入已删除；角色在菜单显示期间变化也不能转成永久删除。
      if (!canTrash() || !folderByRole(sel.accountId, "trash")) return toast("邮件状态已变化，请重新打开菜单", true);
      return moveCurrent("trash", null, deleteSource);
    } }] : []),
    ...(rulesAccounts().some((a) => a.id === m.accountId) && m.fromAddr
      ? ["-", { label: "按此发件人新建规则…", icon: "filter", run: () => openRules({ draft: window.MailBeaconRules.ruleFromMessage(m) }) }] : []),
  ], point);
}

function rowSelection(row) {
  const [accountId, uid, ...rest] = row.dataset.open.split("|");
  return { accountId, uid: +uid, folder: rest.join("|") };
}

function accountMenu(anchor) {
  const entries = [];
  if (S.accounts.length > 1) entries.push({ label: "所有账户", account: null, check: S.acct === "all", run: () => go("INBOX", "all") });
  for (const a of S.accounts) {
    const alias = accountAlias(a);
    entries.push({ label: alias || a.email, sublabel: alias ? a.email : "", account: a, check: S.acct === a.id, run: () => go("INBOX", a.id) });
  }
  entries.push("-", { label: "添加邮箱…", icon: "plus", run: () => openSettings(true) });
  showMenu(anchor, entries);
}

function openCreateFolder(source = null, preferredAccount = null) {
  setDrawerOpen(false);
  hideReaderHint({ immediate: true });
  const moving = source ? { ...MS().source({ ...findMsg(source), ...source }), localOnly: localReadOnly(source) } : null;
  const imapAccounts = S.accounts.filter((a) => a.receiveProtocol !== "pop3");
  if (!imapAccounts.length) {
    toast("POP3 账户不支持新建服务器文件夹", true);
    return;
  }
  const hasImap = (id) => !!id && imapAccounts.some((a) => a.id === id);
  const onlineDefault = createFolderTargetAccount()?.id;
  const selectedAccount = (hasImap(moving?.accountId) && moving.accountId)
    || (hasImap(preferredAccount) && preferredAccount)
    || (hasImap(onlineDefault) && onlineDefault)
    || (S.acct !== "all" && hasImap(S.acct) ? S.acct : imapAccounts[0].id);
  if (!selectedAccount) return;
  $("#overlay").innerHTML = `<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="folder-title"><div class="sheet folder-sheet">
    <div class="sheet-head"><h3 id="folder-title">${moving ? "新建文件夹并移动邮件" : "新建文件夹"}</h3><button class="icon-btn" data-action="overlay-close" aria-label="关闭">${icon("x")}</button></div>
    <form id="folder-form" class="folder-form">
      <label for="folder-account">邮箱</label>
      <select id="folder-account" ${moving || imapAccounts.length === 1 ? "disabled" : ""}>${imapAccounts.map((a) => `<option value="${esc(a.id)}" ${a.id === selectedAccount ? "selected" : ""}>${esc(accountOptionLabel(a))}</option>`).join("")}</select>
      <label for="folder-name">文件夹名称</label><input id="folder-name" placeholder="例如：工作资料" maxlength="255" required autocomplete="off">
      ${moving ? `<p class="hint">将移动「${esc(findMsg(moving)?.subject || "当前邮件")}」</p>` : ""}
      <p class="folder-error" role="alert" hidden></p>
      <div class="folder-actions"><button class="secondary" type="button" data-action="overlay-close">取消</button><button class="primary" type="submit">${moving ? "创建并移动" : "创建"}</button></div>
    </form>
  </div></div>`;
  $("#folder-form")._source = moving;
  $("#folder-name").focus();
}

async function submitFolder(form) {
  if (form.dataset.busy === "true" || form.dataset.created === "true") return;
  const accountId = $("#folder-account", form).value;
  const name = $("#folder-name", form).value.trim();
  const error = $(".folder-error", form);
  if (!name) { error.hidden = false; error.textContent = "请填写文件夹名称"; return; }
  const button = $('button[type="submit"]', form);
  const sheet = form.closest(".sheet");
  form.dataset.busy = sheet.dataset.busy = "true";
  button.disabled = true;
  button.textContent = "正在创建…";
  error.hidden = true;
  try {
    const folder = await invoke("create_folder", { accountId, name });
    form.dataset.created = "true";
    // 创建已完成，即便后续刷新/移动失败也保留真实存在的文件夹。
    const folders = S.folders[accountId] ||= [];
    if (!folders.some((f) => f.path === folder.path)) folders.push(folder);
    revealActiveNav({ acct: accountId, folder: folder.path, savedViewId: null });
    renderSidebar();
    try {
      await loadFolders(accountId, { report: true });
    } catch (e) {
      error.hidden = false;
      error.textContent = `文件夹「${folder.name}」已创建，但列表刷新失败：${String(e)}。请关闭此窗口后刷新。`;
      button.hidden = true;
      return;
    }
    if (form._source) {
      button.textContent = "正在移动…";
      const moved = await moveCurrent("other", folder.path, form._source);
      if (!moved) {
        error.hidden = false;
        error.textContent = `文件夹「${folder.name}」已创建。邮件移动未确认完成，请关闭此窗口并检查邮件所在位置。`;
        button.hidden = true;
        return;
      }
    } else {
      go(folder.path, accountId);
      toast(`已创建「${folder.name}」`);
    }
    sheet.dataset.busy = "false";
    if (form.isConnected) closeOverlay();
  } catch (e) {
    error.hidden = false;
    error.textContent = String(e);
  } finally {
    form.dataset.busy = sheet.dataset.busy = "false";
    button.disabled = false;
    button.textContent = form._source ? "创建并移动" : "创建";
  }
}

function quoteHeader(v) {
  const who = v.from.name ? `${v.from.name} <${v.from.addr}>` : v.from.addr;
  return `在 ${fmtDate(v.date, true)}，${who} 写道：`;
}

function draftFor(mode) {
  const m = findMsg(S.sel);
  const v = S.msg;
  // 先出的文字版没有附件和内嵌图片，要等整封到了才能回复、转发
  if (!m || !v || v.partial) return null;
  const me = account(m.accountId).email.toLowerCase();
  const fmt = (p) => (p.name ? `${p.name} <${p.addr}>` : p.addr);
  const strip = (s) => s.replace(/^((re|fw|fwd|回复|答复|转发)\s*[:：]\s*)+/i, "");
  const original = {
    quote: { html: v.replyHtml || v.html, text: v.text || "", header: quoteHeader(v) },
    quotePreviewHtml: v.html,
    quoteSource: { ...selectionOf(m), receiveEpoch: m.receiveEpoch ?? 1, uidValidity: v.uidValidity },
    quoteHasRemote: v.hasRemote,
    quoteRemoteImages: canShowRemoteImages(m, v),
  };
  if (mode === "forward") {
    original.quote.header = `---------- 转发的邮件 ----------\n发件人：${fmt(v.from)}\n日期：${fmtDate(v.date, true)}\n主题：${v.subject}\n收件人：${v.to.map(fmt).join(", ")}`;
    const attachments = window.MailPulseDraft.messageAttachments(v, { ...selectionOf(m), receiveEpoch: m.receiveEpoch ?? 1, uidValidity: v.uidValidity });
    return { ...original, accountId: m.accountId, to: "", cc: "", subject: "Fwd: " + strip(v.subject), body: "", attachments };
  }
  let to = [v.from];
  let cc = [];
  if (mode === "reply-all") {
    to = to.concat(v.to).filter((p) => p.addr.toLowerCase() !== me);
    cc = v.cc.filter((p) => p.addr.toLowerCase() !== me);
  }
  if (v.from.addr.toLowerCase() === me) to = v.to; // 回复自己发出的邮件 → 发给原收件人
  const uniq = (l) => l.filter((p, i) => l.findIndex((x) => x.addr.toLowerCase() === p.addr.toLowerCase()) === i);
  return {
    ...original,
    accountId: m.accountId,
    to: uniq(to).map(fmt).join(", "),
    cc: uniq(cc).map(fmt).join(", "),
    subject: "Re: " + strip(v.subject),
    body: "",
    inReplyTo: v.messageId,
    references: v.references,
  };
}

let composeNavigationGate = null;
function activeCompose() { return $('.compose-sheet'); }

function composeRecoveryPayload(sheet) {
  const focused = document.activeElement;
  return {
    draft: buildDraft(sheet),
    editor: {
      html: $('#c-body', sheet).innerHTML,
      quote: sheet._quote || null,
      quotePreview: sheet._quotePreview || null,
      quoteSource: sheet._quoteSource || null,
      quoteRemoteImages: !!sheet._quoteRemoteImages,
      signatureBlock: sheet._signatureBlock,
      originalDraft: sheet._originalDraft || null,
      serverDraft: sheet._autosave?.ref || null,
      replySource: sheet._replySource || null,
      sourceSubject: sheet._sourceSubject || '',
      mode: sheet.dataset.mode || 'expanded',
      focus: focused?.closest?.('.compose-sheet') === sheet ? { field: focused.id, start: focused.selectionStart, end: focused.selectionEnd } : sheet._sessionFocus || null,
      scrollTop: ($('.compose-editor', sheet) || $('#c-body', sheet))?.scrollTop || 0,
    },
  };
}

function initializeComposeSession(sheet, recovery) {
  const helper = window.MailBeaconComposeSession;
  if (!helper) return;
  sheet._session = helper.create({
    id: recovery?.sessionId || globalThis.crypto?.randomUUID?.() || `compose-${Date.now()}-${Math.random().toString(36).slice(2)}`,
    revision: recovery ? recovery.revision + 1 : 0,
    initial: composeRecoveryPayload(sheet),
    save: input => invoke('compose_recovery_save', { input }),
    remove: input => invoke('compose_recovery_remove', input),
    onState: state => {
      sheet.dataset.saveState = state;
      if (state === 'saved') setComposeHint(sheet, '草稿已保存到本机');
      if (state === 'error') setComposeHint(sheet, '本地草稿未保存，请重试后再离开');
      renderComposeDock();
    },
  });
  if (recovery) {
    sheet._recovered = true;
    sheet._originalDraft = recovery.editor?.originalDraft || null;
    sheet._signatureBlock = recovery.editor?.signatureBlock ?? null;
    // 恢复快照可能比上次自动保存的草稿新。保留替换目标，不能把当前内容当作已写入。
    sheet._autosave.reset(null, recovery.editor?.serverDraft || null);
    sheet._sessionFocus = recovery.editor?.focus || null;
    const scrollTarget = $('.compose-editor', sheet) || $('#c-body', sheet);
    if (scrollTarget) scrollTarget.scrollTop = recovery.editor?.scrollTop || 0;
  }
}

async function persistComposeSession(sheet) {
  if (!sheet?._session || sheet._session.closed) return;
  clearTimeout(sheet._changeTimer);
  sheet._session.update(composeRecoveryPayload(sheet));
  try { return await sheet._session.flush(); }
  catch (error) { setComposeHint(sheet, `本地草稿保存失败：${error}`); throw error; }
}

function composePersistenceBarrier(sheet) {
  if (sheet._saveBarrier) return sheet._saveBarrier;
  rememberSelection();
  const focus = document.activeElement;
  if (focus?.closest?.('.compose-sheet') === sheet) sheet._sessionFocus = { field: focus.id, start: focus.selectionStart, end: focus.selectionEnd };
  const controls = [...sheet.querySelectorAll('input,textarea,select,button')].map(control => [control, control.disabled]);
  const editor = $('#c-body', sheet);
  sheet.dataset.busy = 'true';
  controls.forEach(([control]) => { control.disabled = true; });
  editor.setAttribute('contenteditable', 'false');
  sheet._saveBarrier = (async () => {
    try { await persistComposeSession(sheet); }
    finally {
      sheet.dataset.busy = 'false';
      controls.forEach(([control, disabled]) => { control.disabled = disabled; });
      editor.setAttribute('contenteditable', 'true');
      sheet._saveBarrier = null;
    }
  })();
  return sheet._saveBarrier;
}

let dockedComposeObserver = null;
let lastDockedComposeSig = null;

function dockedComposeStateSig() {
  const host = $("#compose-host");
  const sheet = activeCompose();
  const inlineOpen = !!sheet && sheet.dataset?.mode === "inline" && !!host && !host.hidden;
  const readerOpen = !!S.sel && !!findMsg(S.sel) && !$("#sidebar")?.hidden;
  const docked = inlineOpen && readerOpen;
  const mode = sheet?.dataset?.mode || "";
  const headersOpen = inlineOpen && !!sheet.classList?.contains?.("inline-headers-open");
  const toVal = inlineOpen && !headersOpen ? ($("#c-to", sheet)?.value || "") : "";
  const ccVal = inlineOpen && !headersOpen ? ($("#c-cc", sheet)?.value || "") : "";
  const hasDockedClass = !!host?.classList?.contains?.("is-docked");
  const hasAppDockedClass = !!$("#app")?.classList?.contains?.("has-docked-reply");
  return `${!!sheet}|${mode}|${!!host?.hidden}|${readerOpen}|${docked}|${hasDockedClass}|${hasAppDockedClass}|${headersOpen}|${toVal}|${ccVal}`;
}

function syncDockedComposeLayoutIfChanged() {
  const sig = dockedComposeStateSig();
  if (sig === lastDockedComposeSig) return;
  syncDockedComposeLayout();
}

function updateDockedReplyPad() {
  const host = $("#compose-host");
  const docked = !!host && !host.hidden && !!host.classList?.contains("is-docked");
  if (!docked) {
    document.documentElement?.style?.removeProperty("--docked-reply-pad");
    document.documentElement?.style?.removeProperty("--docked-reply-offset");
    return;
  }
  const height = Math.ceil(host.getBoundingClientRect?.().height || host.offsetHeight || 0);
  const pad = `${Math.max(220, height + 28)}px`;
  document.documentElement?.style?.setProperty("--docked-reply-pad", pad);
  document.documentElement?.style?.setProperty("--docked-reply-offset", `${Math.max(200, height + 24)}px`);
}

function syncComposeInlineSummary(sheet = activeCompose()) {
  if (!sheet) return;
  const summary = $(".compose-inline-summary", sheet);
  if (!summary) return;
  const isInline = sheet.dataset.mode === "inline";
  summary.hidden = !isInline;
  if (!isInline) {
    sheet.classList?.remove("inline-headers-open");
    return;
  }
  const headersOpen = !!sheet.classList?.contains("inline-headers-open");
  const label = $(".compose-inline-target", summary);
  const toggleBtn = $('[data-action="compose-toggle-headers"]', summary);
  if (headersOpen) {
    if (label) label.textContent = "快速回复信头";
    if (toggleBtn) toggleBtn.textContent = "收起信头";
  } else {
    const toVal = ($("#c-to", sheet)?.value || "").trim() || "(未填写收件人)";
    const ccVal = ($("#c-cc", sheet)?.value || "").trim();
    if (label) label.textContent = `回复：${toVal}${ccVal ? ` · 抄送 ${ccVal}` : ""}`;
    if (toggleBtn) toggleBtn.textContent = "收件人 / 主题";
  }
}

function syncDockedComposeLayout() {
  const host = $("#compose-host");
  const appEl = $("#app");
  const sheet = activeCompose();
  const inlineOpen = !!sheet && sheet.dataset.mode === "inline" && !!host && !host.hidden;
  const readerOpen = !!S.sel && !!findMsg(S.sel) && !$("#sidebar")?.hidden;
  const docked = inlineOpen && readerOpen;
  host?.classList?.toggle("is-docked", docked);
  appEl?.classList?.toggle("has-docked-reply", docked);
  if (host && !dockedComposeObserver && typeof ResizeObserver === "function") {
    dockedComposeObserver = new ResizeObserver(() => updateDockedReplyPad());
    dockedComposeObserver.observe(host);
  }
  if (sheet) syncComposeInlineSummary(sheet);
  updateDockedReplyPad();
  lastDockedComposeSig = dockedComposeStateSig();
}

function setComposeMode(sheet, mode) {
  if (!sheet?.isConnected) return;
  const host = $('#compose-host');
  if (!host) return;
  const wrapper = sheet.closest('.scrim');
  if (!wrapper) return;
  if (mode === 'expanded') {
    if ($('#overlay').childElementCount && !sheet.closest('#overlay')) return toast('请先关闭当前弹层，再恢复草稿');
    $('#overlay').appendChild(wrapper);
    host.hidden = true;
    wrapper.setAttribute('aria-modal', 'true');
  } else {
    host.appendChild(wrapper);
    host.hidden = mode === 'collapsed';
    wrapper.setAttribute('aria-modal', 'false');
  }
  sheet.dataset.mode = mode;
  const expand = $('[data-action="compose-expand"]', sheet);
  if (expand) expand.hidden = mode === 'expanded';
  syncDockedComposeLayout();
  renderComposeDock();
  syncNativeMenu();
}

function restoreComposeView(sheet = activeCompose()) {
  if (!sheet) return;
  if (sheet.dataset.mode === 'collapsed') setComposeMode(sheet, 'expanded');
  if (sheet.dataset.mode === 'collapsed') return;
  const remembered = sheet._sessionFocus;
  const input = remembered?.field ? $('#' + remembered.field, sheet) : $('#c-body', sheet);
  (input || $('#c-body', sheet))?.focus();
  if (input?.matches('input,textarea') && typeof remembered?.start === 'number') input.setSelectionRange(remembered.start, remembered.end);
  else restoreSelection(sheet);
}

async function collapseCompose(sheet = activeCompose()) {
  if (!sheet || (sheet.dataset.busy === 'true' && !sheet._saveBarrier)) return false;
  try { await composePersistenceBarrier(sheet); }
  catch (error) { fail(error); return false; }
  setComposeMode(sheet, 'collapsed');
  $('#compose-dock [data-action="compose-restore"]')?.focus();
  return true;
}

function renderComposeDock() {
  const dock = $('#compose-dock');
  if (!dock) return;
  const sheet = activeCompose();
  const active = sheet?.dataset.mode === 'collapsed';
  const records = (S.composeRecoveries || []).filter(item => item.sessionId !== sheet?._session?.id);
  const title = sheet && ($('#c-subject', sheet)?.value || '无主题');
  dock.innerHTML = (active ? `<button data-action="compose-restore">${sheet._replySource ? '回复' : '草稿'}：${esc(sheet._sourceSubject || title)} · ${sheet.dataset.saveState === 'error' ? '保存失败' : '已保存'}</button>` : '')
    + records.map(item => `<button data-recover-compose="${esc(item.sessionId)}">恢复草稿：${esc(item.subject || '无主题')}</button>`).join('')
    + (S.bufferDrafts || []).map((item, index) => `<button data-buffer-draft="${index}">${item.options?.status === 'rejected' ? '继续编辑未发出的邮件' : '继续编辑已撤销的邮件'}：${esc(item.subject || '草稿')}</button>`).join('')
    + (S.composeRecoveryError ? `<span class="hint compose-recovery-error" role="status">${esc(S.composeRecoveryError)}</span><button data-action="compose-recovery-retry">重试恢复列表</button>` : '');
  dock.hidden = !dock.innerHTML;
  if (dock.hidden) {
    document.documentElement?.style?.removeProperty("--compose-dock-offset");
  } else {
    const dockH = Math.ceil(dock.getBoundingClientRect?.().height || dock.offsetHeight || 52);
    document.documentElement?.style?.setProperty("--compose-dock-offset", `${Math.max(72, dockH + 24)}px`);
  }
}

/** A cancelled/rejected send is already a durable local draft. Never replace active compose. */
function offerBufferedDraft(ref, subject = '', options = {}) {
  if (!ref || ref.folder !== '__local_drafts' || !account(ref.accountId)) return -1;
  S.bufferDrafts ||= [];
  let idx = S.bufferDrafts.findIndex(item => sameDraft(item.ref, ref));
  if (idx < 0) {
    S.bufferDrafts.push({ ref, subject, options });
    idx = S.bufferDrafts.length - 1;
  } else {
    S.bufferDrafts[idx] = { ref, subject: subject || S.bufferDrafts[idx].subject, options: { ...S.bufferDrafts[idx].options, ...options } };
  }
  draftSaved(ref);
  renderComposeDock();
  if (!options.silentToast) {
    const isRejected = options.status === 'rejected';
    if (options.hasActiveCompose) {
      toast(isRejected ? '已恢复为本地草稿，请先保存或关闭当前写信窗口后从下方继续编辑' : '已撤销并存入本地草稿，请先保存或关闭当前写信窗口后从下方继续编辑');
    } else {
      toast(isRejected ? '已恢复为本地草稿，可从下方继续编辑' : '已撤销并存入本地草稿，可从下方继续编辑');
    }
  }
  return idx;
}

async function continueBufferedDraft(index) {
  const item = S.bufferDrafts?.[index];
  if (!item) return;
  if (activeCompose()) { restoreComposeView(); return toast('请先保存并关闭当前草稿'); }
  if ($('#overlay').innerHTML) return toast('请先关闭当前弹层');
  let picked = [], adopted = false;
  try {
    const view = await invoke('get_message', { ...item.ref });
    picked = view.attachments?.length ? await invoke('draft_attachments', { ...item.ref, indices: view.attachments.map(a => a.index) }) : [];
    const draft = window.MailPulseDraft.draftFromView(view, item.ref, picked);
    draft.requestReceipt = item.options?.requestReceipt ?? !!view.receiptTo;
    draft.followupSeconds = item.options?.followupSeconds ?? null;
    if (view.html) draft.html = window.MailPulseEditor.unwrapOuterDiv(await invoke('clean_html', { html: view.html, blockRemote: true }));
    const currentIndex = S.bufferDrafts.indexOf(item);
    if (currentIndex < 0 || activeCompose() || $('#overlay').innerHTML) return;
    openCompose(draft);
    adopted = true;
    S.bufferDrafts.splice(currentIndex, 1);
    renderComposeDock();
  } catch (error) { fail(error); }
  finally { if (!adopted && picked.length) invoke('release_attachments', { tokens: picked.map(a => a.token) }).catch(() => {}); }
}

async function refreshComposeRecoveries() {
  if (!window.MailBeaconComposeSession) return;
  try {
    const records = await invoke('compose_recovery_list');
    if (!Array.isArray(records)) throw new Error('恢复列表格式无效');
    S.composeRecoveries = records.filter(item => account(item.accountId));
    S.composeRecoveryError = '';
  } catch (error) { S.composeRecoveryError = `草稿恢复暂不可用：${error}`; }
  renderComposeDock();
}

async function restoreComposeRecovery(sessionId) {
  if (activeCompose()) { restoreComposeView(); return toast('请先保存并关闭当前草稿'); }
  if ($('#overlay').innerHTML) return toast('请先关闭当前弹层');
  let picked = [], adopted = false;
  try {
    const record = await invoke('compose_recovery_restore', { sessionId });
    picked = record.attachments || [];
    const { draft, editor } = record;
    const html = await invoke('clean_html', { html: editor.html || '' });
    if (activeCompose() || $('#overlay').innerHTML) return;
    openCompose({ ...draft, html, quote: editor.quote, quotePreviewHtml: editor.quotePreview?.html,
      quoteSource: editor.quoteSource, quoteRemoteImages: editor.quoteRemoteImages,
      replySource: editor.replySource, sourceSubject: editor.sourceSubject,
      attachments: window.MailPulseDraft.addAttachments([], picked), recovery: record });
    adopted = true;
    restoreComposeView();
  } catch (error) { fail(`恢复草稿失败：${error}`); }
  finally { if (!adopted && picked.length) invoke('release_attachments', { tokens: picked.map(a => a.token) }).catch(() => {}); }
}

function guardComposeNavigation(commit, target = null) {
  const sheet = activeCompose();
  if (!sheet || sheet.dataset.mode !== 'inline' || (target && sheet._replySource && sameMsg(target, sheet._replySource.accountId, sheet._replySource.folder, sheet._replySource.uid))) return commit();
  const helper = window.MailBeaconComposeSession;
  if (!helper) return commit();
  composeNavigationGate ||= helper.navigationGate();
  return composeNavigationGate(() => composePersistenceBarrier(sheet), () => { setComposeMode(sheet, 'collapsed'); return commit(); }).catch(error => { fail(error); return false; });
}

function closeComposeView(sheet) {
  if (!sheet) return;
  clearTimeout(sheet._changeTimer);
  clearTimeout(sheet._suggestTimer);
  sheet._quoteImageAbort?.abort?.();
  sheet._quoteImageAbort = null;
  sheet._quoteObserver?.disconnect();
  sheet._autosave?.dispose();
  if (sheet._session && !sheet._session.closed) sheet._session.end().then(refreshComposeRecoveries).catch(error => { S.composeRecoveryError = `草稿清理未完成：${error}`; renderComposeDock(); });
  releaseComposeAttachments(sheet);
  const wrapper = sheet.closest('.scrim');
  if (sheet.closest('#overlay')) $('#overlay').innerHTML = '';
  else wrapper?.remove();
  if ($('#compose-host')) $('#compose-host').hidden = true;
  syncDockedComposeLayout();
  renderComposeDock();
  syncNativeMenu();
}

function inComposeSheet(target, sheet = activeCompose()) {
  if (!target || !sheet) return false;
  if (target === sheet || target.closest?.('.compose-sheet') === sheet) return true;
  const quoteDocument = $('#compose-quote-frame', sheet)?.contentDocument;
  return !!quoteDocument && (target === quoteDocument || target.ownerDocument === quoteDocument);
}

function canSendCompose(target = document.activeElement, composing = false) {
  const sheet = activeCompose();
  if (!sheet) return false;
  const blocked = (!!$('#overlay')?.innerHTML && !sheet.closest('#overlay')) || !!sheet._suggest || ['.contact-picker','.compose-popover','.compose-confirm'].some(selector=>{const node=$(selector,sheet);return node && !node.hidden;}) || !!window.MailBeaconAttachments?.previewActive();
  return sheet.dataset.mode !== 'collapsed' && sheet.dataset.busy !== 'true' && !blocked && !composing
    && inComposeSheet(target, sheet);
}

function isValidEmailCompat(tokenOrAddr) {
  if (window.MailBeaconRecipients?.isValidEmail) {
    return window.MailBeaconRecipients.isValidEmail(tokenOrAddr);
  }
  const R = window.MailBeaconRecipients;
  const raw = String(tokenOrAddr || "").trim();
  const addr = R?.emailOf ? R.emailOf(raw) : (/<([^>]+)>/.exec(raw)?.[1] || raw).trim();
  if (!addr || /[\s\x00-\x1f\x7f]/.test(addr)) return false;
  const at = addr.lastIndexOf("@");
  if (at <= 0 || at === addr.length - 1 || addr.indexOf("@") !== at) return false;
  const local = addr.slice(0, at);
  const domain = addr.slice(at + 1);
  if (!local || local.startsWith(".") || local.endsWith(".") || local.includes("..")) return false;
  if (/^\[IPv6:[0-9a-f:.]+\]$/i.test(domain) || /^\[[0-9a-f:.]+\]$/i.test(domain)) return true;
  const labels = domain.split(".");
  return labels.length >= 2 && labels.every((l) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(l) || /^xn--[a-z0-9-]+$/i.test(l));
}

function splitPastedRecipientsCompat(rawText) {
  if (window.MailBeaconRecipients?.splitPastedRecipients) {
    return window.MailBeaconRecipients.splitPastedRecipients(rawText);
  }
  const text = String(rawText || "");
  const parts = [];
  let cur = "", inQuotes = false, inAngle = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === '"' && text[i - 1] !== "\\") { inQuotes = !inQuotes; cur += ch; continue; }
    if (!inQuotes) {
      if (ch === "<") { inAngle++; cur += ch; continue; }
      if (ch === ">" && inAngle > 0) { inAngle--; cur += ch; continue; }
      if (inAngle === 0 && /[\r\n\t,;，；]/.test(ch)) {
        if (cur.trim()) parts.push(cur.trim());
        cur = "";
        continue;
      }
      if (inAngle === 0 && /\s/.test(ch) && /@[^\s<>]+$/.test(cur.trim()) && !cur.includes("<")) {
        const rest = text.slice(i).trimStart();
        if (rest && !rest.startsWith("<")) {
          parts.push(cur.trim());
          cur = "";
          continue;
        }
      }
    }
    cur += ch;
  }
  if (cur.trim()) parts.push(cur.trim());
  const seen = new Set();
  return parts.filter((item) => {
    const k = (window.MailBeaconRecipients?.emailOf?.(item) || item).toLowerCase();
    if (!k || seen.has(k)) return false;
    seen.add(k);
    return true;
  });
}

function parseRecipientChipsCompat(value) {
  if (window.MailBeaconRecipients?.parseRecipientChips) {
    return window.MailBeaconRecipients.parseRecipientChips(value);
  }
  const tokens = splitPastedRecipientsCompat(value);
  return tokens.map((raw) => {
    const angleMatch = /^(.*?)\s*<([^>]*)>$/.exec(raw);
    const name = angleMatch ? angleMatch[1].replace(/^"|"$/g, "").trim() : "";
    const email = (angleMatch ? angleMatch[2] : raw).trim();
    const valid = isValidEmailCompat(raw);
    return { raw, display: name || email || raw, name, email, valid };
  });
}

function renderRecipientFieldFeedback(sheet, input, { forceComplete = false } = {}) {
  if (!sheet || !input || !RECIPIENT_FIELDS.has(input.id)) return;
  const box = sheet.querySelector(`[data-recipient-chips="${input.id}"]`);
  const val = String(input.value || "");
  const focused = !forceComplete && document.activeElement === input;
  const tokenStart = window.MailBeaconRecipients?.currentToken
    ? window.MailBeaconRecipients.currentToken(val, val.length).start
    : Math.max(0, val.lastIndexOf(",") + 1);
  const checkSource = focused && !/[,;，；]\s*$/.test(val)
    ? val.slice(0, tokenStart)
    : val;
  const chips = parseRecipientChipsCompat(checkSource);
  const invalidChips = chips.filter((c) => !c.valid);
  input.classList?.toggle("is-invalid", invalidChips.length > 0);
  if (invalidChips.length > 0) input.setAttribute?.("aria-invalid", "true");
  else input.removeAttribute?.("aria-invalid");
  if (!box) return;
  if (!chips.length) {
    box.hidden = true;
    box.innerHTML = "";
    syncComposeInlineSummary(sheet);
    updateDockedReplyPad();
    return;
  }
  box.hidden = false;
  box.innerHTML = chips.map((chip, idx) => `<span class="recipient-chip${chip.valid ? "" : " is-invalid"}" title="${esc(chip.valid ? chip.raw : `邮箱格式有误：${chip.raw}`)}"><span>${esc(chip.display)}${chip.valid ? "" : " ⚠"}</span><button class="recipient-chip-remove" type="button" tabindex="-1" data-action="remove-recipient-chip" data-field="${esc(input.id)}" data-chip-raw="${esc(chip.raw)}" aria-label="移除 ${esc(chip.display)}">×</button></span>`).join("");
  syncComposeInlineSummary(sheet);
  updateDockedReplyPad();
}

function refreshAllRecipientChips(sheet) {
  if (!sheet) return;
  for (const id of RECIPIENT_FIELDS) {
    const input = $(`#${id}`, sheet);
    if (input) renderRecipientFieldFeedback(sheet, input);
  }
}

function openCompose(d = {}) {
  setDrawerOpen(false);
  // A second shortcut must not replace an unfinished (or sending) draft.
  const existing = $("#c-body");
  if (existing) {
    const sheet = existing.closest('.compose-sheet');
    restoreComposeView(sheet);
    if (Object.keys(d).length) {
      if (sheet._nextCompose?.attachments) releasePickedTokens(sheet._nextCompose.attachments);
      sheet._nextCompose = d;
      const button = $('[data-action="compose-next"]', sheet);
      if (button) button.hidden = false;
      setComposeHint(sheet, '当前另有草稿，可保存后开始另一封');
    }
    existing.focus(); return;
  }
  const from = d.accountId || (S.acct !== "all" ? S.acct : S.accounts[0].id);
  const showCc = !!(d.cc || d.bcc);
  const editorHelper = window.MailPulseEditor;
  // 重新打开的草稿正文里已经有签名，不再插入，也不再随发件人自动替换（签名块为 null）。
  const signature = account(from)?.signature || "";
  const reopened = !!d.draftRef;
  const editorHtml = d.html != null ? d.html
    : reopened ? `<div>${editorHelper.textToHtml(d.body || "")}</div>`
    : editorHelper.initialHtml(d.body || "", signature);
  const signatureBlock = reopened || d.html != null ? null : editorHelper.signatureBlock(signature);
  const preservedQuote = d.quote ? window.MailPulseQuote.createQuote(d.quote) : null;
  const quoteMarkup = preservedQuote ? `<section class="compose-quote" aria-label="原邮件引用">
    <div class="compose-quote-head"><span>原邮件</span>${preservedQuote.rich && d.quoteHasRemote && !d.quoteRemoteImages ? '<button class="link" data-action="quote-images">显示引用中的图片</button>' : ""}</div>
    ${preservedQuote.notice ? `<p class="compose-quote-notice" role="status">${esc(preservedQuote.notice)}</p>` : ""}
    <div class="compose-quote-header">${esc(preservedQuote.header)}</div>
    ${preservedQuote.rich ? '<iframe id="compose-quote-frame" title="保留格式的原邮件" sandbox="allow-same-origin allow-scripts" referrerpolicy="no-referrer"></iframe>' : `<pre class="compose-quote-plain">${esc(preservedQuote.text)}</pre>`}
  </section>` : "";
  $("#overlay").innerHTML = `<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="compose-title"><div class="sheet compose-sheet">
    <div class="sheet-head"><h3 id="compose-title">${esc(d.subject ? d.subject : "新邮件")}</h3><div class="compose-session-tools"><button class="secondary" data-action="compose-next" hidden>保存并开始另一封</button><button class="secondary" data-action="compose-expand" title="展开完整编辑器" hidden>展开</button><button class="icon-btn" data-action="compose-collapse" title="折叠写信" aria-label="折叠写信窗口">${icon("minus")}</button><button class="icon-btn" data-action="compose-close" title="关闭" aria-label="关闭写信窗口">${icon("x")}</button></div></div>
    <div class="compose-content">
    <div class="compose-inline-summary" hidden><span class="compose-inline-target"></span><button class="link" type="button" data-action="compose-toggle-headers">收件人 / 主题</button></div>
    ${S.accounts.length > 1 ? `<div class="field"><label for="c-from">发件人</label><select id="c-from">${S.accounts.map((a) => composeFromOptionHtml(a, a.id === from)).join("")}</select></div>` : ""}
    <div class="field"><label>收件人</label><input id="c-to" value="${esc(d.to || "")}" spellcheck="false" autocomplete="off" role="combobox" aria-autocomplete="list" aria-controls="c-suggest" aria-expanded="false"><button class="link" data-action="pick-contacts" title="从通讯录选择">通讯录</button>${showCc ? "" : '<button class="link" data-action="show-cc">抄送 / 密送</button>'}</div>
    <div class="recipient-chips-box" data-recipient-chips="c-to" hidden></div>
    <div class="field cc-row" ${showCc ? "" : "hidden"}><label>抄送</label><input id="c-cc" value="${esc(d.cc || "")}" spellcheck="false" autocomplete="off" role="combobox" aria-autocomplete="list" aria-controls="c-suggest" aria-expanded="false"></div>
    <div class="recipient-chips-box" data-recipient-chips="c-cc" hidden></div>
    <div class="field cc-row" ${showCc ? "" : "hidden"}><label>密送</label><input id="c-bcc" value="${esc(d.bcc || "")}" spellcheck="false" autocomplete="off" role="combobox" aria-autocomplete="list" aria-controls="c-suggest" aria-expanded="false"></div>
    <div class="recipient-chips-box" data-recipient-chips="c-bcc" hidden></div>
    <div class="recipient-suggest" id="c-suggest" role="listbox" aria-label="联系人建议" hidden></div>
    <div class="contact-picker" hidden></div>
    <div class="field"><label>主题</label><input id="c-subject" value="${esc(d.subject || "")}"></div>
    ${preservedQuote ? '<div class="compose-editor">' : ""}
    ${composeToolbar()}
    <div class="compose-popover" hidden></div>
    <div class="compose-body" id="c-body" contenteditable="true" role="textbox" aria-multiline="true" spellcheck="true" data-placeholder="${preservedQuote ? "在这里写回复…" : "写点什么…"}" aria-label="邮件正文"></div>
    ${quoteMarkup}${preservedQuote ? "</div>" : ""}
    <div class="compose-atts" aria-label="附件" hidden></div>
    </div>
    <div class="compose-confirm" role="group" aria-label="邮件确认" hidden>
      <p class="compose-confirm-message" role="alert"></p>
      <div class="compose-confirm-actions"><button class="secondary" data-action="compose-continue">继续编辑</button>
        <button class="secondary" data-action="compose-confirm-add-att" hidden>添加附件</button>
        <button class="danger-link" data-action="compose-discard" hidden>不保存</button>
        <button class="primary" data-action="compose-save-draft" hidden>保存草稿</button>
        <button class="primary" data-action="compose-send-confirm" hidden>仍然发送</button></div>
    </div>
    <div class="sheet-foot"><button class="secondary" data-action="add-attachment" title="添加附件，也可以把文件拖进窗口">${icon("clip")}附件</button>
      <span class="hint">${esc(d.note || `多个收件人用逗号分隔 · ${primaryShortcut("Enter")} 发送`)}</span>
      <label class="receipt-toggle" title="请收件人在读到邮件后回一封已读回执；对方可以拒绝"><input type="checkbox" id="c-receipt"${d.requestReceipt ? " checked" : ""}>已读回执</label>
      <label class="followup-toggle"><input type="checkbox" id="c-followup"${d.followupSeconds ? ' checked' : ''}>未回复提醒<select id="c-followup-delay" aria-label="未回复提醒时间"><option value="86400" ${d.followupSeconds === 86400 ? 'selected' : ''}>1天后</option><option value="172800" ${!d.followupSeconds || d.followupSeconds === 172800 ? 'selected' : ''}>2天后</option><option value="604800" ${d.followupSeconds === 604800 ? 'selected' : ''}>7天后</option></select></label>
      <button class="secondary" data-action="compose-close">取消</button>
      <button class="secondary" data-action="compose-schedule" title="定时发送">${icon("clock")}定时</button>
      <button class="primary" data-action="send">${icon("sent")}发送</button></div>
  </div></div>`;
  const sheet = $(".sheet");
  sheet.dataset.from = from;
  sheet.dataset.inReplyTo = d.inReplyTo || "";
  sheet.dataset.references = JSON.stringify(d.references || []);
  sheet._signatureBlock = signatureBlock;
  sheet._quote = preservedQuote;
  sheet._quoteSource = d.quoteSource ? { ...d.quoteSource } : null;
  sheet._quoteRemoteImages = !!d.quoteRemoteImages;
  if (preservedQuote?.rich) {
    sheet._quotePreview = window.MailPulseQuote.createQuote({ ...d.quote, html: d.quotePreviewHtml || d.quote.html });
    mountComposeQuote(sheet);
  }
  // 编辑器内容在解析外层标记之后单独赋值，读回来的 innerHTML 就是浏览器规范化后的形式。
  $("#c-body", sheet).innerHTML = editorHtml;
  sheet._attachments = d.attachments ? d.attachments.slice() : [];
  sheet.dataset.mode = 'expanded';
  sheet._replySource = d.replySource || d.quoteSource || null;
  sheet._sourceSubject = d.sourceSubject || d.subject || '';
  renderComposeAttachments(sheet);
  sheet._initialDraft = composeSnapshot(sheet);
  // 重新打开的草稿：原稿一直保留，自动保存写进单独的副本；
  // 用户「保存草稿」或发送后才删除原稿，「不保存」只删副本。
  sheet._originalDraft = d.draftRef || null;
  sheet._autosave = window.MailPulseDraft.createAutosaver({
    delay: DRAFT_AUTOSAVE_MS,
    timers: {
      setTimeout: (fn, baseDelay) => {
        const totalAttBytes = (sheet._attachments || []).reduce((sum, a) => sum + (Number(a?.size) || 0), 0);
        const effectiveDelay = totalAttBytes > LARGE_DRAFT_ATTACHMENT_BYTES ? LARGE_DRAFT_AUTOSAVE_MS : baseDelay;
        const handle = setTimeout(fn, effectiveDelay);
        handle?.unref?.();
        return handle;
      },
      clearTimeout: (id) => clearTimeout(id),
    },
    save: async (_snapshot, previous) => {
      const ref = await invoke("save_draft", { draft: buildDraft(sheet), previous });
      if (!ref?.folder || !ref.accountId) throw new Error("草稿保存未确认，请重试");
      return ref;
    },
    onSaved: (ref) => { draftSaved(ref); setComposeHint(sheet, `草稿已保存 ${fmtDate(Date.now())}`); if (sheet.isConnected) persistComposeSession(sheet).catch(() => {}); },
    onError: (e) => setComposeHint(sheet, `草稿保存失败：${e}`),
  });
  // 只有从草稿箱打开的原稿有已保存的初始版本。预填的回复也可能直接点「保存并开始另一封」。
  if (sheet._originalDraft) sheet._autosave.reset(sheet._initialDraft, null);
  initializeComposeSession(sheet, d.recovery);
  refreshAllRecipientChips(sheet);
  if (d.mode === 'inline' && $('#compose-host')) setComposeMode(sheet, 'inline');
  else syncDockedComposeLayout();
  const focus = d.to ? $("#c-body") : $("#c-to");
  focus.focus();
}

const FONTS = [
  ["", "字体"], ["PingFang SC, -apple-system, sans-serif", "苹方"], ["SimSun, Songti SC, serif", "宋体"],
  ["Microsoft YaHei, Segoe UI, sans-serif", "微软雅黑"],
  ["SimHei, Heiti SC, sans-serif", "黑体"], ["KaiTi, Kaiti SC, serif", "楷体"], ["Arial, Helvetica, sans-serif", "Arial"],
  ["Times New Roman, Times, serif", "Times"], ["Courier New, monospace", "等宽"],
];
const SIZES = [["", "字号"], ["small", "小"], ["normal", "正常"], ["large", "大"], ["huge", "特大"]];

function composeToolbar() {
  const tool = (cmd, label, content) => `<button class="tool" type="button" data-action="fmt" data-cmd="${cmd}" title="${label}" aria-label="${label}">${content}</button>`;
  return `<div class="compose-toolbar" role="toolbar" aria-label="格式">
    <select data-fmt="font" title="字体" aria-label="字体">${FONTS.map(([v, l]) => `<option value="${esc(v)}">${esc(l)}</option>`).join("")}</select>
    <select data-fmt="size" title="字号" aria-label="字号">${SIZES.map(([v, l]) => `<option value="${v}">${l}</option>`).join("")}</select>
    <label class="tool color" title="文字颜色"><span>A</span><input type="color" data-fmt="color" value="#c00000" aria-label="文字颜色"></label>
    <span class="tool-sep"></span>
    ${tool("bold", `加粗 ${primaryShortcut("B")}`, "<b>B</b>")}${tool("italic", `斜体 ${primaryShortcut("I")}`, "<i>I</i>")}${tool("underline", `下划线 ${primaryShortcut("U")}`, "<u>U</u>")}${tool("strike", "删除线", "<s>S</s>")}
    <span class="tool-sep"></span>
    ${tool("ul", "项目符号", icon("list"))}${tool("ol", "编号", icon("listOrdered"))}
    ${tool("align-left", "左对齐", icon("alignLeft"))}${tool("align-center", "居中", icon("alignCenter"))}${tool("align-right", "右对齐", icon("alignRight"))}
    <span class="tool-sep"></span>
    ${tool("link", "插入链接", icon("link"))}${tool("image", "插入图片", icon("image"))}${tool("table", "插入表格", icon("table"))}
    ${tool("clear", "清除格式", icon("eraser"))}
    <span class="tool-sep"></span>
    <button class="tool" type="button" data-action="compose-templates" title="模板" aria-label="模板">${icon("template")}</button>
  </div>`;
}

// ---------------------------------------------------------------------------
// 收件人联想和通讯录选择
// ---------------------------------------------------------------------------
const RECIPIENT_FIELDS = new Set(["c-to", "c-cc", "c-bcc"]);

function scheduleSuggest(input) {
  const sheet = input.closest(".compose-sheet");
  if (!sheet) return;
  clearTimeout(sheet._suggestTimer);
  sheet._suggestTimer = setTimeout(() => loadSuggestions(sheet, input), 120);
}

async function loadSuggestions(sheet, input) {
  const R = window.MailBeaconRecipients;
  const token = R.currentToken(input.value, input.selectionStart ?? input.value.length);
  const seq = (sheet._suggestSeq || 0) + 1;
  sheet._suggestSeq = seq;
  if (!token.text) return hideSuggestions(sheet);
  let items = [];
  try {
    items = (await invoke("contacts_suggest", { query: token.text })) || [];
  } catch (e) {
    console.warn("联系人联想失败", e);
  }
  // 结果到达前用户可能已经按了 Esc、选了联想或换到别的输入框
  if (sheet._suggestSeq !== seq || !sheet.isConnected || document.activeElement !== input) return;
  if (!items.length) return hideSuggestions(sheet);
  sheet._suggest = { input, items, index: 0 };
  renderSuggestions(sheet);
}

function renderSuggestions(sheet) {
  const box = $(".recipient-suggest", sheet);
  const { input, items, index } = sheet._suggest;
  box.innerHTML = items.map((s, i) => {
    const main = s.kind === "group" ? `${esc(s.name)} <span class="s">${s.members.length} 人</span>` : esc(s.name || s.email);
    const sub = s.kind === "group" ? "分组" : s.name ? esc(s.email) : (s.kind === "recent" ? "最近联系人" : "");
    const forget = s.kind === "recent" ? `<button type="button" class="icon-btn suggest-forget" data-action="suggest-forget" data-index="${i}" title="不再推荐" aria-label="不再推荐 ${esc(s.email)}">${icon("x")}</button>` : "";
    return `<div class="suggest-row" role="none"><button type="button" id="c-suggest-${i}" class="suggest-item ${i === index ? "active" : ""}" data-action="suggest-pick" data-index="${i}" role="option" aria-selected="${i === index}">
      <span class="n">${main}</span><span class="e">${sub}</span></button>${forget}</div>`;
  }).join("");
  input.setAttribute("aria-expanded", "true");
  input.setAttribute("aria-activedescendant", `c-suggest-${index}`);
  const field = input.closest(".field");
  if (typeof field?.offsetTop === "number") box.style.top = `${field.offsetTop + field.offsetHeight}px`;
  box.hidden = false;
}

function hideSuggestions(sheet) {
  clearTimeout(sheet._suggestTimer);
  // 让还没返回的联想请求作废
  sheet._suggestSeq = (sheet._suggestSeq || 0) + 1;
  if (sheet._suggest) {
    sheet._suggest.input.setAttribute("aria-expanded", "false");
    sheet._suggest.input.removeAttribute("aria-activedescendant");
  }
  sheet._suggest = null;
  const box = $(".recipient-suggest", sheet);
  if (box && !box.hidden) {
    box.hidden = true;
    box.innerHTML = "";
  }
}

function pickSuggestion(sheet, index) {
  const current = sheet._suggest;
  const item = current?.items[index];
  if (!item) return;
  const R = window.MailBeaconRecipients;
  const input = current.input;
  const next = R.applySuggestion(input.value, input.selectionStart ?? input.value.length, R.suggestionText(item));
  // 分组可能包含已经填过的地址
  input.value = item.kind === "group" ? R.dedupe(next.value) : next.value;
  const caret = item.kind === "group" ? input.value.length : next.caret;
  input.focus();
  input.setSelectionRange?.(caret, caret);
  hideSuggestions(sheet);
  renderRecipientFieldFeedback(sheet, input);
  composeChanged(sheet);
}

async function forgetSuggestion(sheet, index) {
  const current = sheet._suggest;
  const item = current?.items[index];
  if (!item) return;
  try {
    await invoke("contacts_forget", { email: item.email });
  } catch (e) {
    return fail(e);
  }
  if (sheet._suggest !== current) return;
  current.items.splice(index, 1);
  if (!current.items.length) return hideSuggestions(sheet);
  current.index = Math.min(current.index, current.items.length - 1);
  renderSuggestions(sheet);
}

function showCcRows(sheet) {
  sheet.querySelectorAll(".cc-row").forEach((x) => (x.hidden = false));
  $('[data-action="show-cc"]', sheet)?.remove();
}

async function openContactPicker(sheet) {
  const box = $(".contact-picker", sheet);
  let contacts, groups;
  try {
    [contacts, groups] = await Promise.all([invoke("contacts_list", { query: null }), invoke("groups_list")]);
  } catch (e) {
    return fail(e);
  }
  const R = window.MailBeaconRecipients;
  const byId = new Map((contacts || []).map((c) => [c.id, c]));
  const contactRows = (contacts || []).filter((c) => c.emails?.length).map((c) => {
    const address = R.formatAddress(c.name, c.emails[0]);
    return `<label class="picker-row" data-picker-text="${esc(`${c.name} ${c.emails.join(" ")} ${c.org}`.toLowerCase())}">
      <input type="checkbox" data-pick-address="${esc(address)}"><span class="n">${esc(c.name || c.emails[0])}</span><span class="e">${esc(c.emails[0])}</span></label>`;
  }).join("");
  const groupRows = (groups || []).filter((g) => g.members.length).map((g) => {
    const members = g.members.map((id) => byId.get(id)).filter((c) => c?.emails?.length).map((c) => R.formatAddress(c.name, c.emails[0]));
    return `<label class="picker-row" data-picker-text="${esc(g.name.toLowerCase())}">
      <input type="checkbox" data-pick-group="${esc(JSON.stringify(members))}"><span class="n">${esc(g.name)}</span><span class="e">分组 · ${members.length} 人</span></label>`;
  }).join("");
  box.innerHTML = `<div class="picker-head"><input id="c-picker-q" placeholder="搜索联系人或分组" autocomplete="off">
      <button class="icon-btn" data-action="picker-close" title="关闭" aria-label="关闭通讯录">${icon("x")}</button></div>
    <div class="picker-list">${groupRows}${contactRows || '<div class="picker-empty">通讯录里还没有联系人，可以在侧栏「通讯录」中添加或导入。</div>'}</div>
    <div class="picker-actions"><button class="secondary" data-action="picker-add" data-target="to">添加到收件人</button>
      <button class="secondary" data-action="picker-add" data-target="cc">抄送</button>
      <button class="secondary" data-action="picker-add" data-target="bcc">密送</button></div>`;
  box.hidden = false;
  $("#c-picker-q", box)?.focus();
}

function closeContactPicker(sheet) {
  const box = $(".contact-picker", sheet);
  box.hidden = true;
  box.innerHTML = "";
  $('[data-action="pick-contacts"]', sheet)?.focus();
}

function addPickedRecipients(sheet, target) {
  const box = $(".contact-picker", sheet);
  const addresses = [];
  for (const el of box.querySelectorAll("[data-pick-group]")) if (el.checked) addresses.push(...JSON.parse(el.dataset.pickGroup));
  for (const el of box.querySelectorAll("[data-pick-address]")) if (el.checked) addresses.push(el.dataset.pickAddress);
  if (!addresses.length) return toast("请先勾选联系人");
  const field = $(`#c-${target}`, sheet);
  field.value = window.MailBeaconRecipients.addRecipients(field.value, addresses);
  if (target !== "to") showCcRows(sheet);
  closeContactPicker(sheet);
  renderRecipientFieldFeedback(sheet, field, { forceComplete: true });
  composeChanged(sheet);
}

function filterContactPicker(input) {
  const q = input.value.trim().toLowerCase();
  for (const row of input.closest(".contact-picker").querySelectorAll(".picker-row")) {
    row.hidden = !!q && !row.dataset.pickerText.includes(q);
  }
}

// ---------------------------------------------------------------------------
// 通讯录管理
// ---------------------------------------------------------------------------
async function openContacts() {
  setDrawerOpen(false);
  hideReaderHint({ immediate: true });
  S.contactsUi = { query: "", detail: null };
  $("#overlay").innerHTML = `<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="contacts-title"><div class="sheet contacts-sheet">
    <div class="sheet-head"><h3 id="contacts-title">通讯录</h3><button class="icon-btn" data-action="overlay-close" aria-label="关闭">${icon("x")}</button></div>
    <div class="contacts-toolbar"><input id="contacts-q" placeholder="搜索姓名、邮箱、单位" autocomplete="off">
      <button class="secondary" data-action="contact-new">新建联系人</button>
      <button class="secondary" data-action="group-new">新建分组</button>
      <button class="secondary" data-action="contacts-import" title="vCard（.vcf）或 CSV（Outlook、Gmail、网易导出）">导入</button>
      <button class="secondary" data-action="contacts-export" title="导出为 vCard">导出</button></div>
    <div class="contacts-body"><div class="contacts-list" aria-label="联系人"></div><div class="contacts-detail"></div></div>
  </div></div>`;
  await refreshContacts();
}

/**
 * 重新读取通讯录。列表按搜索词过滤；右侧编辑区和分组成员始终用完整列表，
 * 搜索不会让正在编辑的联系人「消失」，也不会漏掉被过滤掉的分组成员。
 * `detail` 为 false 时不重画编辑区，保留未保存的输入。
 */
async function refreshContacts({ detail = true } = {}) {
  const ui = S.contactsUi;
  if (!ui || !$(".contacts-sheet")) return;
  const seq = (ui.seq || 0) + 1;
  ui.seq = seq;
  try {
    const [all, groups, filtered] = await Promise.all([
      invoke("contacts_list", { query: null }),
      invoke("groups_list"),
      ui.query ? invoke("contacts_list", { query: ui.query }) : null,
    ]);
    if (ui.seq !== seq || S.contactsUi !== ui) return;
    ui.all = all || [];
    ui.contacts = filtered || ui.all;
    ui.groups = groups || [];
  } catch (e) {
    return fail(e);
  }
  if (ui.detail?.contact != null && !ui.all.some((c) => c.id === ui.detail.contact)) ui.detail = null;
  if (ui.detail?.group != null && !ui.groups.some((g) => g.id === ui.detail.group)) ui.detail = null;
  renderContactsList();
  if (detail) renderContactDetail();
}

function renderContactsList() {
  const ui = S.contactsUi;
  const box = $(".contacts-list");
  if (!box) return;
  const groups = ui.groups.map((g) => `<button class="contact-row ${ui.detail?.group === g.id ? "sel" : ""}" data-group-id="${g.id}">
      ${icon("users")}<span class="n">${esc(g.name)}</span><span class="e">${g.members.length} 人</span></button>`).join("");
  const contacts = ui.contacts.map((c) => `<button class="contact-row ${ui.detail?.contact === c.id ? "sel" : ""}" data-contact-id="${c.id}">
      ${avatar(c.name || c.emails[0], c.emails[0], "sm")}<span class="n">${esc(c.name || c.emails[0])}</span><span class="e">${esc(c.emails[0])}${c.emails.length > 1 ? ` 等 ${c.emails.length} 个` : ""}</span></button>`).join("");
  box.innerHTML = (groups ? `<div class="contacts-section">分组</div>${groups}` : "") +
    `<div class="contacts-section">联系人 · ${ui.contacts.length}</div>` +
    (contacts || `<div class="picker-empty">${ui.query ? "没有找到匹配的联系人" : "还没有联系人。可以新建，或导入 vCard / CSV。"}</div>`);
}

function renderContactDetail() {
  const ui = S.contactsUi;
  const box = $(".contacts-detail");
  if (!box) return;
  const detail = ui.detail;
  if (!detail) {
    box.innerHTML = `<div class="picker-empty">选择左侧的联系人或分组，或者新建一个。</div>`;
    return;
  }
  if (detail.group !== undefined) {
    const group = ui.groups.find((g) => g.id === detail.group) || { id: null, name: "", members: [] };
    const members = group.id === null ? "" : `<div class="form-title">成员</div><div class="member-list">${ui.all.map((c) =>
      `<label class="picker-row"><input type="checkbox" data-member-id="${c.id}" ${group.members.includes(c.id) ? "checked" : ""}>
        <span class="n">${esc(c.name || c.emails[0])}</span><span class="e">${esc(c.emails[0])}</span></label>`).join("") || '<div class="picker-empty">先添加联系人</div>'}</div>`;
    box.innerHTML = `<div class="form-grid contact-form"><label for="group-name">分组名称</label><input id="group-name" value="${esc(group.name)}">
      <div class="form-actions">${group.id === null ? "" : '<button class="danger-link" data-action="group-delete">删除分组</button>'}<button class="primary" data-action="group-save">保存</button></div></div>${members}`;
    return;
  }
  const c = ui.all.find((x) => x.id === detail.contact) || { id: null, name: "", emails: [], org: "", note: "" };
  box.innerHTML = `<div class="form-grid contact-form">
      <label for="contact-name">姓名</label><input id="contact-name" value="${esc(c.name)}">
      <label for="contact-emails">邮箱</label><textarea id="contact-emails" rows="3" placeholder="每行一个" spellcheck="false">${esc(c.emails.join("\n"))}</textarea>
      <label for="contact-org">单位</label><input id="contact-org" value="${esc(c.org)}">
      <label for="contact-note">备注</label><textarea id="contact-note" rows="2">${esc(c.note)}</textarea>
      <div class="form-actions">${c.id === null ? "" : `<button class="danger-link" data-action="contact-delete">删除</button>
        <button class="danger-link" data-action="contact-delete-confirm" hidden>确认删除</button>`}
        <button class="primary" data-action="contact-save">保存</button></div></div>`;
  // textarea 的初始内容在 HTML 解析时会丢掉开头的换行，单独赋值
  $("#contact-emails", box).value = c.emails.join("\n");
  $("#contact-note", box).value = c.note;
}

async function saveContact() {
  const ui = S.contactsUi;
  const contact = {
    id: ui.detail?.contact ?? null,
    name: $("#contact-name").value.trim(),
    emails: $("#contact-emails").value.split(/[\n,，;；]+/).map((x) => x.trim()).filter(Boolean),
    org: $("#contact-org").value.trim(),
    note: $("#contact-note").value.trim(),
  };
  try {
    const id = await invoke("contact_save", { contact });
    ui.detail = { contact: id };
    toast("已保存");
    await refreshContacts();
  } catch (e) {
    fail(e);
  }
}

async function deleteContact() {
  const ui = S.contactsUi;
  try {
    await invoke("contact_delete", { id: ui.detail.contact });
    ui.detail = null;
    toast("已删除");
    await refreshContacts();
  } catch (e) {
    fail(e);
  }
}

async function saveGroup() {
  const ui = S.contactsUi;
  try {
    const id = await invoke("group_save", { id: ui.detail?.group ?? null, name: $("#group-name").value });
    ui.detail = { group: id };
    await refreshContacts();
  } catch (e) {
    fail(e);
  }
}

async function deleteGroup() {
  const ui = S.contactsUi;
  try {
    await invoke("group_delete", { id: ui.detail.group });
    ui.detail = null;
    await refreshContacts();
  } catch (e) {
    fail(e);
  }
}

/** 只增减刚勾选的那个成员，其余成员保持不变。 */
async function updateGroupMembers(checkbox) {
  const ui = S.contactsUi;
  const group = ui.groups.find((g) => g.id === ui.detail?.group);
  if (!group) return;
  const id = Number(checkbox.dataset.memberId);
  const previous = group.members;
  const members = checkbox.checked
    ? (previous.includes(id) ? previous : previous.concat(id))
    : previous.filter((m) => m !== id);
  // 先更新本地，连续快速勾选时下一次基于这一次的结果；失败再撤回
  group.members = members;
  renderContactsList();
  try {
    await invoke("group_members_set", { id: group.id, members });
  } catch (e) {
    if (group.members === members) {
      group.members = previous;
      checkbox.checked = !checkbox.checked;
      renderContactsList();
    }
    fail(e);
  }
}

async function importContacts() {
  try {
    const result = await invoke("contacts_import");
    if (!result) return;
    toast(`导入完成：新增 ${result.added}，合并 ${result.updated}，跳过 ${result.skipped}（没有有效邮箱）`);
    await refreshContacts();
  } catch (e) {
    fail(e);
  }
}

async function exportContacts() {
  try {
    const path = await invoke("contacts_export");
    if (path) toast(`已导出到 ${path.split(/[\\/]/).slice(-2).join("/")}`);
  } catch (e) {
    fail(e);
  }
}

/** 编辑器里最近一次的选区：点工具栏或输入框会让编辑器失去焦点，执行命令前要还原。 */
function rememberSelection() {
  const sel = typeof window.getSelection === "function" ? window.getSelection() : null;
  if (!sel || !sel.rangeCount) return;
  const editor = $("#c-body");
  const range = sel.getRangeAt(0);
  if (editor && editor.contains(range.commonAncestorContainer)) editor.closest(".sheet")._range = range.cloneRange();
}

/** 选区当前就在编辑器里时以它为准，否则还原记下的选区。 */
function restoreSelection(sheet) {
  const editor = $("#c-body", sheet);
  const sel = typeof window.getSelection === "function" ? window.getSelection() : null;
  const current = sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (current && editor.contains(current.commonAncestorContainer)) {
    sheet._range = current.cloneRange();
    return editor.focus();
  }
  editor.focus();
  if (sel && sheet._range && editor.contains(sheet._range.commonAncestorContainer)) {
    sel.removeAllRanges();
    sel.addRange(sheet._range);
  }
}

let applyingFormat = false;
function editorCommand(sheet, command, value = null, { keepFocus = null } = {}) {
  if (sheet.dataset.busy === "true") return;
  // 还原选区、执行命令时浏览器会把焦点移到编辑器；这期间的失焦不算用户离开下拉框
  applyingFormat = true;
  try {
    if (keepFocus) {
      // 下拉框要留着焦点（方向键继续选），只还原编辑器里的选区
      const sel = typeof window.getSelection === "function" ? window.getSelection() : null;
      const editor = $("#c-body", sheet);
      if (sel && sheet._range && !sheet._range.collapsed && editor.contains(sheet._range.commonAncestorContainer)) {
        sel.removeAllRanges();
        sel.addRange(sheet._range);
      } else if (sel) {
        // 编辑器还没获得过焦点或仅为折叠光标：把光标放进编辑器并重置下拉值，样式作用于接下来的输入
        restoreSelection(sheet);
        keepFocus.value = "";
        window.MailBeaconDropdown?.refresh?.(keepFocus);
        keepFocus = null;
      }
    } else {
      restoreSelection(sheet);
    }
    // 格式命令用内联样式（span style），收件方客户端兼容最好；插入 HTML/文字时关掉，
    // 否则浏览器会给插入的内容附上一堆 background-color: initial 之类的样式。
    document.execCommand("styleWithCSS", false, !["insertHTML", "insertText"].includes(command));
    document.execCommand(command, false, value);
    if (command === "insertHTML") stripStyleNoise($("#c-body", sheet));
    rememberSelection();
    keepFocus?.focus();
  } finally {
    applyingFormat = false;
  }
  composeChanged(sheet);
}

/**
 * Chrome/WebKit 插入 HTML 时会补上 background-color: initial 之类的样式，
 * 去掉这些没有意义的声明，以及因此变成空壳的 <span>。
 */
function stripStyleNoise(editor) {
  for (const el of editor.querySelectorAll("[style]")) {
    if (!el.style?.removeProperty) return;
    for (const prop of [...el.style]) {
      const val = el.style.getPropertyValue(prop).trim().toLowerCase();
      if (/^(initial|inherit|unset)$/.test(val)
        || (prop === "background-color" && (val === "transparent" || /^rgba\(\s*0\s*,\s*0\s*,\s*0\s*,\s*0(?:\.0+)?\s*\)$/.test(val)))) {
        el.style.removeProperty(prop);
      }
    }
    if (!el.getAttribute("style")?.trim()) el.removeAttribute("style");
  }
  for (const span of [...editor.querySelectorAll("span")].reverse()) {
    if (!span.attributes.length) span.replaceWith(...span.childNodes);
  }
}

function runFormat(sheet, action, value, options) {
  if (action === "link") return showComposePopover(sheet, "link");
  if (action === "table") return showComposePopover(sheet, "table");
  if (action === "image") return insertInlineImage(sheet);
  const command = window.MailPulseEditor.commandFor(action, value);
  if (command) editorCommand(sheet, command[0], command[1], options);
}

function showComposePopover(sheet, kind) {
  rememberSelection();
  const box = $(".compose-popover", sheet);
  box.dataset.kind = kind;
  if (kind === "templates") return renderTemplatesPopover(sheet);
  if (kind === "schedule") return renderSchedulePopover(sheet);
  box.innerHTML = kind === "link"
    ? `<label>链接地址</label><input id="c-link" placeholder="https://example.com 或邮箱地址" spellcheck="false">
       <button class="secondary" data-action="popover-cancel">取消</button><button class="primary" data-action="popover-ok">插入</button>`
    : `<label>表格</label><input id="c-rows" value="3" inputmode="numeric" aria-label="行数"> 行 × <input id="c-cols" value="3" inputmode="numeric" aria-label="列数"> 列
       <button class="secondary" data-action="popover-cancel">取消</button><button class="primary" data-action="popover-ok">插入</button>`;
  box.hidden = false;
  const edWrap = $(".compose-editor", sheet);
  if (edWrap) edWrap.scrollTop = 0;
  $(kind === "link" ? "#c-link" : "#c-rows", box)?.focus?.({ preventScroll: true });
  if (edWrap) edWrap.scrollTop = 0;
}

// ---------------------------------------------------------------------------
// 模板
// ---------------------------------------------------------------------------
async function renderTemplatesPopover(sheet) {
  const box = $(".compose-popover", sheet);
  let loadError = "";
  try { S.templates = await invoke("templates_list"); } catch (e) { loadError = String(e); }
  const list = loadError ? `<span class="hint err">模板读取失败：${esc(loadError)}</span>` : S.templates.map((t) => `<span class="template-chip"><button class="secondary" type="button" data-template-id="${esc(t.id)}" title="${esc(t.subject || "")}">${esc(t.name)}</button><button class="icon-btn" type="button" data-template-delete="${esc(t.id)}" aria-label="删除模板「${esc(t.name)}」">${icon("x")}</button></span>`).join("");
  box.innerHTML = `<div class="templates-list" role="group" aria-label="插入模板">${loadError ? list : list || '<span class="hint">还没有模板，可以把当前邮件存成模板</span>'}</div>
    <input id="c-template-name" placeholder="模板名称" aria-label="模板名称" autocomplete="off">
    <button class="secondary" type="button" data-action="template-save">存为模板</button>
    <button class="secondary" data-action="popover-cancel">关闭</button>`;
  box.hidden = false;
  const edWrap = $(".compose-editor", sheet);
  if (edWrap) edWrap.scrollTop = 0;
  (box.querySelector("[data-template-id]") || $("#c-template-name", box))?.focus?.({ preventScroll: true });
  if (edWrap) edWrap.scrollTop = 0;
}

/** 编辑器里用户写的内容（不含签名），存模板用。 */
function editorContent(sheet) {
  const editor = $("#c-body", sheet);
  if (typeof editor?.cloneNode === "function") {
    const copy = editor.cloneNode(true);
    copy.querySelectorAll("[data-mp-signature], .mp-signature").forEach((n) => n.remove());
    return copy.innerHTML.trim();
  }
  const raw = String(editor?.innerHTML || "");
  return raw.replace(/<div[^>]*\b(?:data-mp-signature|mp-signature)\b[^>]*>[\s\S]*?<\/div>/gi, "").trim();
}

async function saveTemplate(sheet) {
  const name = $("#c-template-name", sheet).value.trim();
  if (!name) return toast("请填写模板名称", true);
  const html = editorContent(sheet), subject = $("#c-subject", sheet).value;
  const existing = S.templates.find((t) => t.name === name);
  if (existing && !confirm(`替换已有的模板「${name}」？`)) return;
  const next = existing ? S.templates.map((t) => (t === existing ? { ...t, subject, html } : t)) : [...S.templates, { id: "", name, subject, html }];
  try {
    S.templates = await invoke("templates_save", { templates: next });
    toast(`已存为模板「${name}」`);
    await renderTemplatesPopover(sheet);
    $(".compose-popover", sheet).querySelector(`[data-template-id="${CSS.escape(S.templates.find((t) => t.name === name)?.id || "")}"]`)?.focus();
  } catch (e) {
    fail(e);
  }
}

async function deleteTemplate(sheet, id) {
  const t = S.templates.find((x) => x.id === id);
  if (!t || !confirm(`删除模板「${t.name}」？`)) return;
  try {
    S.templates = await invoke("templates_save", { templates: S.templates.filter((x) => x !== t) });
    renderTemplatesPopover(sheet);
  } catch (e) {
    fail(e);
  }
}

/** 插入模板：主题为空时填上；编辑器里只有签名时放在签名前，否则插到光标处。 */
async function insertTemplate(sheet, id) {
  const t = S.templates.find((x) => x.id === id);
  if (!t) return;
  hideComposePopover(sheet);
  const subject = $("#c-subject", sheet);
  if (!subject.value.trim() && t.subject) subject.value = t.subject;
  let html;
  try {
    html = window.MailPulseEditor.unwrapOuterDiv(await invoke("clean_html", { html: t.html, blockRemote: false }));
  } catch (e) {
    // 没清理过的 HTML 不能放进主窗口的编辑器
    return fail(`模板没能插入：${e}`);
  }
  const body = $("#c-body", sheet);
  const signature = body.querySelector("[data-mp-signature], .mp-signature");
  if (!editorContent(sheet).replace(/<div><br><\/div>|<br>/g, "").trim()) {
    for (const n of [...body.childNodes]) if (n !== signature) n.remove();
    if (signature) signature.insertAdjacentHTML("beforebegin", html + "<div><br></div>");
    else body.innerHTML = html;
  } else {
    editorCommand(sheet, "insertHTML", html);
  }
  composeChanged(sheet);
}

// ---------------------------------------------------------------------------
// 定时发送
// ---------------------------------------------------------------------------
function renderSchedulePopover(sheet) {
  const box = $(".compose-popover", sheet);
  const now = Date.now();
  box.innerHTML = `<label for="c-send-at">定时发送</label>
    ${X().quickSendTimes(now).map((q) => `<button class="secondary" type="button" data-send-at="${q.at}">${q.label}</button>`).join("")}
    <input type="datetime-local" id="c-send-at" value="${X().toLocalInput(X().defaultSendAt(now))}" min="${X().toLocalInput(now)}">
    <button class="secondary" data-action="popover-cancel">取消</button><button class="primary" type="button" data-action="schedule-ok">定时发送</button>
    <span class="hint">到时间时 MailBeacon 需要在运行（可以在后台）</span>`;
  box.hidden = false;
  const edWrap = $(".compose-editor", sheet);
  if (edWrap) edWrap.scrollTop = 0;
  $("#c-send-at", box)?.focus?.({ preventScroll: true });
  if (edWrap) edWrap.scrollTop = 0;
}

/** 定时发送和发送走同一条路：同样的检查（含无主题确认）、同样在提交期间锁住编辑。 */
function scheduleCompose(sheet, sendAt) {
  if (Number.isNaN(sendAt)) return toast("请选择发送时间", true);
  return sendCompose({ sendAt });
}

function hideComposePopover(sheet) {
  const box = $(".compose-popover", sheet);
  box.hidden = true;
  box.innerHTML = "";
}

function confirmComposePopover(sheet, target = null) {
  const box = $(".compose-popover", sheet);
  const helper = window.MailPulseEditor;
  if (box.dataset.kind === "templates") {
    // 模板名称框里回车＝存为模板；焦点在模板按钮上时由按钮自己处理
    if (target?.id === "c-template-name") return saveTemplate(sheet);
    return;
  }
  if (box.dataset.kind === "schedule") return scheduleCompose(sheet, X().fromLocalInput($("#c-send-at", box).value));
  if (box.dataset.kind === "link") {
    const url = helper.normalizeLink($("#c-link", box).value);
    if (!url) return toast("链接地址无效，只支持网址和邮箱", true);
    hideComposePopover(sheet);
    return editorCommand(sheet, "createLink", url);
  }
  const rows = parseInt($("#c-rows", box).value, 10) || 1;
  const cols = parseInt($("#c-cols", box).value, 10) || 1;
  hideComposePopover(sheet);
  editorCommand(sheet, "insertHTML", helper.tableHtml(rows, cols));
}

async function insertInlineImage(sheet) {
  rememberSelection();
  try {
    const url = await invoke("pick_inline_image");
    if (url) editorCommand(sheet, "insertHTML", `<img src="${esc(url)}">`);
  } catch (e) {
    fail(e);
  }
}

const MAX_PASTED_IMAGE = 10 * 1024 * 1024;

/**
 * 粘贴或拖入编辑器：HTML 交给后端清理（复制的表格常同时带一张预览图，以 HTML 为准），
 * 只有图片时转成 data URL，其余按纯文本插入。
 */
async function insertTransfer(e, data) {
  const sheet = e.target.closest?.(".compose-sheet");
  if (!sheet || sheet.dataset.busy === "true" || !data) return;
  e.preventDefault();
  const html = data.getData("text/html");
  const onlyImage = /^\s*(<meta[^>]*>\s*)?(<img\b[^>]*>\s*)?$/i.test(html || "");
  const image = [...(data.files || [])].find((f) => /^image\/(png|jpe?g|gif|webp|bmp|avif|x-icon|vnd\.microsoft\.icon)$/i.test(f.type));
  if (image && onlyImage) {
    if (image.size > MAX_PASTED_IMAGE) return toast("图片超过 10 MB，请作为附件发送", true);
    const url = await new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result);
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(image);
    }).catch(() => null);
    if (url) editorCommand(sheet, "insertHTML", `<img src="${esc(url)}">`);
    return;
  }
  if (html && !onlyImage) {
    try {
      const clean = await invoke("clean_html", { html });
      if (clean) return editorCommand(sheet, "insertHTML", clean);
    } catch (err) {
      console.warn("清理粘贴内容失败，改为纯文本", err);
    }
  }
  const text = data.getData("text/plain");
  if (text) editorCommand(sheet, "insertText", text);
}

function mountComposeQuote(sheet) {
  const frame = $("#compose-quote-frame", sheet);
  if (!frame) return;
  sheet._quoteObserver?.disconnect();
  sheet._quoteImageAbort?.abort?.();
  sheet._quoteImageAbort = createFrameAbortController();
  const quoteAbort = sheet._quoteImageAbort;
  const quoteAccountId = sheet._quoteSource?.accountId || sheet._replySource?.accountId || sheet._originalDraft?.accountId || sheet._initialDraft?.accountId || $("#c-from", sheet)?.value || sheet.dataset?.from || S.sel?.accountId || null;
  const initialDoc = frame.contentDocument;
  let notifyFrameLoaded = null;
  bindFrameLifecycle(frame, initialDoc, {
    signal: quoteAbort.signal,
    onReady: (doc) => {
      const fit = () => fitMailFrame(frame, doc);
      sizeMailImages(doc, fit, quoteAbort.signal);
      fit();
      sheet._quoteObserver = observeMailDocumentResize(doc, fit, quoteAbort.signal);
      attachFrameLinkAndImageHandlers(frame, doc, quoteAccountId, { isReader: false });
      bindLinkPreviewEvents(doc);
      doc.addEventListener("keydown", onKey);
      if (sheet._quoteRemoteImages) {
        hydrateRemoteImages(doc, quoteAccountId, quoteAbort.signal, {
          registerFrameLoad: (fn) => { notifyFrameLoaded = fn; },
          onStatus: () => fit(),
        });
      }
    },
    onLoad: (doc, { firstInit }) => {
      notifyFrameLoaded?.();
      if (!firstInit) fitMailFrame(frame, doc);
    },
  });
  let docHtml = window.MailPulseQuote.previewDocument(sheet._quotePreview, {
    allowRemoteImages: sheet._quoteRemoteImages,
    upgradeInsecureRequests: false,
  });
  if (typeof docHtml === "string" && !/script-src\s+'none'/i.test(docHtml)) {
    docHtml = docHtml.replace(/default-src\s+'none';?/i, "default-src 'none'; script-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';");
  }
  frame.srcdoc = docHtml;
}

function composeValues(sheet, { full = true } = {}) {
  return {
    accountId: $("#c-from", sheet)?.value || sheet.dataset.from,
    to: $("#c-to", sheet).value,
    cc: $("#c-cc", sheet).value,
    bcc: $("#c-bcc", sheet).value,
    subject: $("#c-subject", sheet).value,
    requestReceipt: !!$('#c-receipt', sheet)?.checked,
    followupSeconds: $('#c-followup', sheet)?.checked ? Number($('#c-followup-delay', sheet)?.value || 172800) : null,
    ...(() => {
      const raw = $("#c-body", sheet).innerHTML;
      const html = full ? raw : window.MailPulseEditor.fingerprintHtml(raw);
      return { body: window.MailPulseEditor.htmlToText(html), html };
    })(),
    attachments: window.MailPulseDraft.toRefs(sheet._attachments || []),
  };
}

const DRAFT_AUTOSAVE_MS = 30000;
const LARGE_DRAFT_ATTACHMENT_BYTES = 5 * 1024 * 1024;
const LARGE_DRAFT_AUTOSAVE_MS = 120000;
const MAX_ATTACHMENT_BYTES = 50 * 1024 * 1024;

function setComposeHint(sheet, text) {
  const hint = $(".sheet-foot .hint", sheet);
  if (hint && sheet.dataset.busy !== "true") hint.textContent = text;
}

/**
 * 用于比较是否改过的快照：正文里的图片数据只留指纹，不把几 MB 的 base64 拿来比较。
 */
function composeSnapshot(sheet) {
  const { html, ...values } = composeValues(sheet, { full: false });
  return { ...values, html };
}

/** 内容变化后稍等片刻再生成快照，连续输入时不反复序列化整篇正文。 */
function composeChanged(sheet) {
  clearTimeout(sheet._changeTimer);
  sheet._changeTimer = setTimeout(() => {
    if (sheet.isConnected) {
      sheet._autosave?.change(composeSnapshot(sheet));
      persistComposeSession(sheet).catch(() => {});
    }
  }, COMPOSE_CHANGE_DEBOUNCE_MS);
}
const COMPOSE_CHANGE_DEBOUNCE_MS = 350;

function dedupeIncomingAttachmentsCompat(existingList, incomingList) {
  if (window.MailPulseDraft?.dedupeIncomingAttachments) {
    return window.MailPulseDraft.dedupeIncomingAttachments(existingList, incomingList);
  }
  const existing = existingList || [];
  const accepted = [];
  const duplicates = [];
  for (const item of incomingList || []) {
    const isDup = item?.name && typeof item.size === "number" && (
      existing.some((x) => x.name === item.name && x.size === item.size) ||
      accepted.some((x) => x.name === item.name && x.size === item.size)
    );
    if (isDup) duplicates.push(item);
    else accepted.push(item);
  }
  return { accepted, duplicates };
}

function summarizeAttachmentsCompat(list, limitBytes = MAX_ATTACHMENT_BYTES) {
  if (window.MailPulseDraft?.summarizeAttachments) {
    return window.MailPulseDraft.summarizeAttachments(list, limitBytes);
  }
  const items = list || [];
  const totalBytes = window.MailPulseDraft.totalSize(items);
  const nearLimit = totalBytes >= 40 * 1024 * 1024;
  const overLimit = totalBytes > limitBytes;
  return {
    count: items.length,
    totalBytes,
    nearLimit,
    overLimit,
    label: `共 ${items.length} 个附件 · ${fmtSize(totalBytes)} / ${Math.round(limitBytes / 1024 / 1024)} MB`,
  };
}

function hasMissingAttachmentIntentCompat(plainText, attachments) {
  if (window.MailPulseDraft?.hasMissingAttachmentIntent) {
    return window.MailPulseDraft.hasMissingAttachmentIntent(plainText, attachments);
  }
  if ((attachments || []).length > 0) return false;
  const cleaned = String(plainText || "")
    .split(/\r?\n/)
    .filter((line) => !/^\s*>/.test(line))
    .join("\n")
    .split(/\n--\s*\n/)[0];
  if (!cleaned.trim()) return false;
  if (/(?:未附|无需附件|不含附件|没有附件|不带附件|no\s+attachment|without\s+attachment)/i.test(cleaned)) return false;
  return /(?:见附件|详见附件|附上|查收附件|附件中|附件如下|see\s+attached|attached\s+file|find\s+attached)/i.test(cleaned);
}

function renderComposeAttachments(sheet) {
  const box = $(".compose-atts", sheet);
  if (!box) return;
  const list = sheet._attachments || [];
  box.hidden = !list.length;
  if (!list.length) {
    box.innerHTML = "";
    updateDockedReplyPad();
    return;
  }
  const summary = summarizeAttachmentsCompat(list, MAX_ATTACHMENT_BYTES);
  box.innerHTML = `<span class="compose-att-summary${summary.nearLimit || summary.overLimit ? " is-warn" : ""}">${esc(summary.label)}</span>` +
    list.map((a) => `<span class="att-chip">${icon("file")}<span class="n">${esc(a.name)}</span><span class="s">${fmtSize(a.size || 0)}</span><button class="icon-btn" data-action="remove-attachment" data-key="${esc(window.MailPulseDraft.attachmentKey(a))}" title="移除附件" aria-label="移除 ${esc(a.name)}">${icon("x")}</button></span>`).join("");
  updateDockedReplyPad();
}

function releasePickedTokens(list) {
  const tokens = (list || [])
    .filter((a) => a && (a.kind === "file" || (!a.kind && a.token)) && a.token)
    .map((a) => a.token);
  if (tokens.length) invoke("release_attachments", { tokens }).catch(() => {});
}

function addComposeAttachments(sheet, picked) {
  if (!picked?.length) return;
  const { accepted, duplicates } = dedupeIncomingAttachmentsCompat(sheet._attachments || [], picked);
  if (duplicates?.length) {
    releasePickedTokens(duplicates);
    toast(`已跳过重复附件「${duplicates.map((d) => d.name).join("、")}」`);
  }
  if (!accepted?.length) return;
  sheet._attachments = window.MailPulseDraft.addAttachments(sheet._attachments || [], accepted);
  renderComposeAttachments(sheet);
  const confirmBox = $(".compose-confirm", sheet);
  if (confirmBox && !confirmBox.hidden && confirmBox.dataset.kind === "send-without-attachment") {
    hideComposeConfirmation(sheet);
  }
  const limit = window.MailPulseDraft.limitMessage(sheet._attachments, MAX_ATTACHMENT_BYTES);
  if (limit) toast(limit, true);
  composeChanged(sheet);
}

/** 文件被拖进窗口：仅当前可见展开的写信窗口才加为附件，折叠或遮挡时拒绝并释放令牌。 */
function onAttachmentsDropped(picked) {
  const sheet = $("#c-body")?.closest(".sheet");
  const obscuredByOverlay = !!$("#overlay")?.innerHTML && !sheet?.closest("#overlay");
  if (!sheet || sheet.dataset.busy === "true" || sheet.dataset.mode === "collapsed" || obscuredByOverlay) {
    releasePickedTokens(picked);
    if (picked?.length) {
      toast(sheet?.dataset.mode === "collapsed"
        ? "请先展开底栏草稿，再拖入文件作为附件"
        : "先打开写信窗口，再把文件拖进来作为附件");
    }
    return;
  }
  addComposeAttachments(sheet, picked);
}

async function pickComposeAttachments(sheet) {
  try {
    addComposeAttachments(sheet, await invoke("pick_attachments"));
  } catch (e) {
    fail(e);
  }
}

/** 草稿保存后刷新草稿箱列表（已加载时），本地草稿会让侧栏出现「本地草稿」。 */
function draftSaved(ref) {
  if (!ref) return;
  const a = ref.accountId;
  scheduleSidebarCounts({ accountId: a, remote: ref.folder !== "__local_drafts", force: true });
  if (S.lists.has(key(a, ref.folder))) loadList(a, ref.folder, { force: true });
  const reloadDrafts = () => {
    if (S.lists.has(key(a, "__drafts")) || S.folder === "__drafts") loadList(a, "__drafts", { force: true });
  };
  // 本地草稿可能让「本地草稿」文件夹第一次出现，先刷新文件夹列表
  if (ref.folder === "__local_drafts") loadFolders(a).then(reloadDrafts);
  else reloadDrafts();
}

/** 发送和保存草稿共用：编辑区文字加上引用、附件和回复信息。 */
function buildDraft(sheet) {
  const { html, ...values } = composeValues(sheet);
  const draft = {
    ...values,
    ...window.MailPulseQuote.composeBody(values.body, sheet._quote || null, html),
    inReplyTo: sheet.dataset.inReplyTo || null,
    references: JSON.parse(sheet.dataset.references || "[]"),
    requestReceipt: !!$("#c-receipt", sheet)?.checked,
  };
  if (sheet._quote) Object.assign(draft, { quoteSource: sheet._quoteSource, quoteCids: sheet._quote.cids || [] });
  return draft;
}

const sameDraft = (a, b) => !!a && !!b && a.accountId === b.accountId && (a.receiveEpoch ?? 1) === (b.receiveEpoch ?? 1) && a.folder === b.folder && a.uid === b.uid && a.uidValidity === b.uidValidity && a.messageId === b.messageId;

/** 释放写信窗口登记的本地附件令牌（含排队的下一封草稿，后端会丢掉暂存的内容）。 */
function releaseComposeAttachments(sheet) {
  releasePickedTokens(sheet?._attachments);
  if (sheet?._nextCompose?.attachments) {
    releasePickedTokens(sheet._nextCompose.attachments);
    sheet._nextCompose.attachments = [];
  }
}

/** 旧服务器或重建前草稿箱的引用不能隐藏恰好同 UID 的邮件。 */
function dropDraftFromList(ref) {
  if (!ref.uid) return;
  if (ref.folder === "__local_drafts") {
    // 本地草稿编号在同一个账号内不复用，列表删除时不一定有 Message-ID。
    S.bufferDrafts = (S.bufferDrafts || []).filter(item => !sameMsg(item.ref, ref.accountId, ref.folder, ref.uid));
    renderComposeDock();
  } else {
    if ((account(ref.accountId)?.receiveEpoch ?? 1) !== (ref.receiveEpoch ?? 1)) return;
    // dropMsg 会同步移除普通列表、搜索和会话里的副本，任一已知版本冲突都不能盲删。
    const rebuilt = allLists().some(list => list.some(m => sameMsg(m, ref.accountId, ref.folder, ref.uid)
      && m.uidValidity != null && m.uidValidity !== ref.uidValidity));
    if (rebuilt) return;
  }
  dropMsg(ref.accountId, ref.folder, ref.uid);
}

/** 删除草稿并从已加载的列表里移除。 */
async function deleteDraft(ref) {
  try {
    await invoke("delete_draft", { draft: ref });
    dropDraftFromList(ref);
    draftSaved(ref);
  } catch (e) {
    console.warn("删除草稿失败", e);
  }
}

async function saveDraftAndClose(sheet) {
  if (sheet.dataset.busy === "true") return;
  hideComposeConfirmation(sheet);
  const controls=[...sheet.querySelectorAll('input,textarea,select,button')].map(control=>[control,control.disabled]);
  const editor=$('#c-body',sheet);
  sheet.dataset.busy = "true";
  controls.forEach(([control])=>{control.disabled=true;});
  editor.setAttribute('contenteditable','false');
  try {
    await persistComposeSession(sheet);
    sheet._autosave.change(composeSnapshot(sheet));
    const original = sheet._originalDraft;
    const ref = await sheet._autosave.flush() ?? original;
    if (original && !sameDraft(original, ref)) await deleteDraft(original);
    sheet.dataset.busy = "false";
    toast(ref.folder === "__local_drafts" ? "已保存到本地草稿" : "已保存到草稿箱");
    if (sheet.isConnected) closeComposeView(sheet);
  } catch (e) { fail(e); }
  finally {
    sheet.dataset.busy = "false";
    controls.forEach(([control,disabled])=>{control.disabled=disabled;});
    editor.setAttribute('contenteditable','true');
  }
}

async function discardCompose(sheet) {
  // 只删除这次自动保存出来的副本；重新打开的原稿保持原样。
  const ref = await sheet._autosave?.settle();
  if (sheet._session) await sheet._session.end();
  closeComposeView(sheet);
  if (ref && !sameDraft(ref, sheet._originalDraft)) await deleteDraft(ref);
}

function showComposeConfirmation(sheet, kind) {
  const box = $(".compose-confirm", sheet);
  if (box.hidden) {
    const active = document.activeElement;
    const input = active?.closest(".sheet") === sheet && active.matches("input,textarea,select,[contenteditable]") ? active : $("#c-body", sheet);
    sheet._confirmFocus = { input, start: input.selectionStart, end: input.selectionEnd };
  }
  box.dataset.kind = kind;
  $(".compose-confirm-message", box).textContent = kind === "discard"
    ? "关闭前保存为草稿？"
    : kind === "send-without-attachment"
      ? "正文中提到了附件，但当前尚未添加附件，仍然发送？"
      : "这封邮件没有主题，仍然发送？";
  $('[data-action="compose-discard"]', box).hidden = kind !== "discard";
  $('[data-action="compose-save-draft"]', box).hidden = kind !== "discard";
  const addAttBtn = $('[data-action="compose-confirm-add-att"]', box);
  if (addAttBtn) addAttBtn.hidden = kind !== "send-without-attachment";
  const sendConfirm = $('[data-action="compose-send-confirm"]', box);
  sendConfirm.hidden = !["send-without-subject", "send-without-attachment"].includes(kind);
  sendConfirm.textContent = "仍然发送";
  box.hidden = false;
  $('[data-action="send"]', sheet).disabled = true;
  (kind === "send-without-attachment" && addAttBtn ? addAttBtn : $('[data-action="compose-continue"]', box)).focus();
}

function hideComposeConfirmation(sheet) {
  $(".compose-confirm", sheet).hidden = true;
  sheet._pendingSendAt = null;
  sheet._allowEmptySubject = false;
  $('[data-action="send"]', sheet).disabled = false;
  const focus = sheet._confirmFocus;
  delete sheet._confirmFocus;
  if (focus?.input.isConnected) {
    focus.input.focus();
    if (focus.input.matches("input,textarea") && typeof focus.start === "number") focus.input.setSelectionRange(focus.start, focus.end);
    else if (focus.input.id === "c-body") restoreSelection(sheet);
  }
}

function requestComposeClose() {
  const sheet = $("#c-body")?.closest(".sheet");
  if (!sheet || sheet.dataset.busy === "true") return;
  const current = composeSnapshot(sheet);
  if (sheet._recovered || JSON.stringify(current) !== JSON.stringify(sheet._initialDraft)) {
    showComposeConfirmation(sheet, "discard");
  } else closeComposeView(sheet);
}

/** 发送；给了 `sendAt` 时改为定时发送。 */
async function sendCompose({ allowEmptySubject = false, allowMissingAttachment = false, sendAt = null } = {}) {
  const sheet = $('.compose-sheet');
  const btn = sheet && $('[data-action="send"]', sheet);
  if (!sheet || !btn || sheet.dataset.busy === "true") return;
  if (sheet.dataset.mode === 'collapsed' || ($('#overlay')?.innerHTML && !sheet.closest('#overlay'))) return;
  const confirmation = $(".compose-confirm", sheet);
  if (!confirmation.hidden) {
    // 确认框开着时只有「仍然发送」能继续；它沿用弹出确认时选的发送时间（可能是定时）
    if (confirmation.dataset.kind === "send-without-subject") {
      if (!allowEmptySubject) return;
      sendAt = sheet._pendingSendAt ?? null;
      hideComposeConfirmation(sheet);
    } else if (confirmation.dataset.kind === "send-without-attachment") {
      if (!allowMissingAttachment) return;
      allowEmptySubject = allowEmptySubject || !!sheet._allowEmptySubject;
      sendAt = sheet._pendingSendAt ?? null;
      hideComposeConfirmation(sheet);
    } else return;
  }
  const draft = buildDraft(sheet);
  if(sendAt && draft.followupSeconds)return fail("定时发送暂不支持未回复提醒，请关闭提醒后再设定时间");
  if(draft.followupSeconds && account(draft.accountId)?.receiveProtocol === "pop3")return fail("POP3 账户暂不支持未回复提醒");
  if (!draft.to.trim() && !draft.cc.trim() && !draft.bcc.trim()) return fail("请填写收件人");
  const limit = window.MailPulseDraft.limitMessage(sheet._attachments || [], MAX_ATTACHMENT_BYTES);
  if (limit) return fail(limit);
  if (!draft.subject.trim() && !allowEmptySubject) {
    showComposeConfirmation(sheet, "send-without-subject");
    sheet._pendingSendAt = sendAt;
    if (sendAt) {
      $(".compose-confirm-message", sheet).textContent = `这封邮件没有主题，仍然定时发送（${X().fmtSendAt(sendAt)}）？`;
      $('[data-action="compose-send-confirm"]', sheet).textContent = "仍然定时发送";
    }
    return;
  }
  const userPlainText = window.MailPulseEditor.htmlToText(editorContent(sheet));
  if (!allowMissingAttachment && hasMissingAttachmentIntentCompat(userPlainText, sheet._attachments || [])) {
    showComposeConfirmation(sheet, "send-without-attachment");
    sheet._pendingSendAt = sendAt;
    sheet._allowEmptySubject = allowEmptySubject;
    if (sendAt) {
      $(".compose-confirm-message", sheet).textContent = `正文中提到了附件但尚未添加附件，仍然定时发送（${X().fmtSendAt(sendAt)}）？`;
      $('[data-action="compose-send-confirm"]', sheet).textContent = "仍然定时发送";
    }
    return;
  }
  const source = sheet._quoteSource;
  const controls = [...sheet.querySelectorAll("input,textarea,select,button")].map((control) => ({ control, disabled: control.disabled }));
  const editor = $("#c-body", sheet);
  sheet.dataset.busy = "true";
  for (const { control } of controls) control.disabled = true;
  editor.setAttribute("contenteditable", "false");
  const hint = $(".sheet-foot .hint", sheet);
  const previousHint = hint.textContent;
  hint.textContent = sendAt ? "正在保存定时邮件…" : "正在保存到发送队列…";
  btn.innerHTML = sendAt ? `${icon("clock")}保存中…` : `${icon("sent")}发送中…`;
  let settingsReady = !!sendAt;
  const hadSendIdBeforeAttempt = !!sheet._sendId;
  let enqueuedPersisted = false;
  try {
    const undoSeconds = sendAt ? null : await confirmedSendBufferSeconds();
    settingsReady = true;
    // 先等正在进行的自动保存结束，发送成功后由后端删除这份草稿。
    await persistComposeSession(sheet);
    const autosaved = await sheet._autosave.settle();
    const draftRefs = [autosaved, sheet._originalDraft].filter((ref, i, all) => ref && all.findIndex((x) => sameDraft(x, ref)) === i);
    if (sendAt) await invoke("schedule_mail", { draft, draftRefs, sendAt, composeSessionId: sheet._session?.id || null, composeRevision: sheet._session?.revision ?? null });
    else {
      const createId = () => globalThis.crypto?.randomUUID?.() || `send-${Date.now()}-${Math.random().toString(36).slice(2)}`;
      if (window.MailBeaconSendRecords) window.MailBeaconSendRecords.submissionId(sheet, draft, createId);
      else sheet._sendId ||= createId();
      let result;
      try {
        result = await invoke("enqueue_send", { draft, draftRefs, requestId: sheet._sendId, composeSessionId: sheet._session?.id || sheet._sendId, composeRevision: sheet._session?.revision || 1, undoSeconds, followupSeconds: draft.followupSeconds || null });
      } catch (enqueueErr) {
        // enqueue_send 仅做本机校验与入队从不发 SMTP：若本机尚未持久化该请求记录，必须解锁 _sendId 允许用户修正后重发（SEND-3）
        const currentId = sheet._sendId;
        let persisted = !!currentId && (S.bufferRecords || []).some((r) => r.id === currentId || r.requestId === currentId);
        if (!persisted && currentId) {
          const rows = await invoke("list_send_records", { accountId: draft.accountId || null, offset: 0 }).catch(() => null);
          if (Array.isArray(rows)) persisted = rows.some((r) => r.id === currentId || r.requestId === currentId);
        }
        enqueuedPersisted = persisted;
        if (!persisted && !hadSendIdBeforeAttempt) {
          sheet._sendId = null;
          sheet._sendFingerprint = null;
        }
        throw enqueueErr;
      }
      enqueuedPersisted = true;
      onSendRecord(result);
      if (!result || !["buffered", "paused", "submitting", "accepted", "rejected", "unknown", "cancelled"].includes(result.status)) {
        throw new Error("发送结果未确认，请先在发送记录中核对");
      }
      if (["rejected","unknown","cancelled"].includes(result.status)) {
        sheet.dataset.busy = "false";
        closeComposeView(sheet);
        await openSendRecords();
        return;
      }
    }
    // 回复会出现在会话里：下次看这个会话时重新查
    if (S.thread) S.thread.stale = true;
    for (const ref of draftRefs) dropDraftFromList(ref);
    sheet.dataset.busy = "false";
    if (sheet.isConnected) closeComposeView(sheet);
    if (sendAt) {
      toast(`将于 ${X().fmtSendAt(sendAt)} 发送`);
      await refreshOutbox();
      render();
      return;
    }
    toast("已加入发送队列，可在下方或发送记录中查看状态");
    // 回复标记只在服务器接受后由实际发送路径处理，不在入队时提前显示。
  } catch (e) {
    const message = settingsReady ? String(e) : `无法读取发送设置，邮件未发送：${String(e)}`;
    fail(message);
    sheet._submitError = settingsReady && (enqueuedPersisted || hadSendIdBeforeAttempt || sendAt)
      ? (sendAt ? message : `发送结果未确认：${message}。可在侧栏“发送记录”中检查；不要另开邮件盲目重发。`)
      : message;
    sheet._autosave.resume();
  } finally {
    sheet.dataset.busy = "false";
    for (const { control, disabled } of controls) control.disabled = disabled;
    editor.setAttribute("contenteditable", "true");
    btn.innerHTML = `${icon("sent")}发送`;
    hint.textContent = sheet._submitError || previousHint;
  }
}

let formKind = "qq";
let formReceiveProtocol = "imap";
let lastDetectedProxySuggestion = null;
let acctProxyProbeSeq = 0;
let acctEmailProbeTimer = null;

const DOMESTIC_ACCOUNT_KINDS = new Set(["qq", "exmail", "163", "126"]);
const DOMESTIC_MAIL_DOMAINS = new Set([
  "qq.com", "foxmail.com", "vip.qq.com", "exmail.qq.com",
  "163.com", "126.com", "yeah.net", "188.com",
  "sina.com", "sina.cn", "sohu.com", "aliyun.com",
  "139.com", "189.cn", "wo.cn",
]);
const EMAIL_DOMAIN_TO_KIND = {
  "gmail.com": "gmail",
  "googlemail.com": "gmail",
  "qq.com": "qq",
  "foxmail.com": "qq",
  "vip.qq.com": "qq",
  "163.com": "163",
  "126.com": "126",
};
const CUSTOM_OVERSEAS_PRESETS = {
  "outlook.com": { label: "Outlook", imapHost: "imap-mail.outlook.com", imapPort: 993, pop3Host: "outlook.office365.com", pop3Port: 995, smtpHost: "smtp-mail.outlook.com", smtpPort: 587 },
  "hotmail.com": { label: "Outlook", imapHost: "imap-mail.outlook.com", imapPort: 993, pop3Host: "outlook.office365.com", pop3Port: 995, smtpHost: "smtp-mail.outlook.com", smtpPort: 587 },
  "live.com": { label: "Outlook", imapHost: "imap-mail.outlook.com", imapPort: 993, pop3Host: "outlook.office365.com", pop3Port: 995, smtpHost: "smtp-mail.outlook.com", smtpPort: 587 },
  "msn.com": { label: "Outlook", imapHost: "imap-mail.outlook.com", imapPort: 993, pop3Host: "outlook.office365.com", pop3Port: 995, smtpHost: "smtp-mail.outlook.com", smtpPort: 587 },
  "office365.com": { label: "Microsoft 365", imapHost: "outlook.office365.com", imapPort: 993, pop3Host: "outlook.office365.com", pop3Port: 995, smtpHost: "smtp.office365.com", smtpPort: 587 },
  "icloud.com": { label: "iCloud", imapHost: "imap.mail.me.com", imapPort: 993, pop3Host: "", pop3Port: 995, smtpHost: "smtp.mail.me.com", smtpPort: 587 },
  "me.com": { label: "iCloud", imapHost: "imap.mail.me.com", imapPort: 993, pop3Host: "", pop3Port: 995, smtpHost: "smtp.mail.me.com", smtpPort: 587 },
  "mac.com": { label: "iCloud", imapHost: "imap.mail.me.com", imapPort: 993, pop3Host: "", pop3Port: 995, smtpHost: "smtp.mail.me.com", smtpPort: 587 },
  "yahoo.com": { label: "Yahoo", imapHost: "imap.mail.yahoo.com", imapPort: 993, pop3Host: "pop.mail.yahoo.com", pop3Port: 995, smtpHost: "smtp.mail.yahoo.com", smtpPort: 465 },
  "ymail.com": { label: "Yahoo", imapHost: "imap.mail.yahoo.com", imapPort: 993, pop3Host: "pop.mail.yahoo.com", pop3Port: 995, smtpHost: "smtp.mail.yahoo.com", smtpPort: 465 },
  "proton.me": { label: "Proton Mail", imapHost: "127.0.0.1", imapPort: 1143, pop3Host: "", pop3Port: 995, smtpHost: "127.0.0.1", smtpPort: 1025, localBridge: true },
  "protonmail.com": { label: "Proton Mail", imapHost: "127.0.0.1", imapPort: 1143, pop3Host: "", pop3Port: 995, smtpHost: "127.0.0.1", smtpPort: 1025, localBridge: true },
};

function extractEmailDomain(email) {
  const raw = String(email || "").trim().toLowerCase();
  const at = raw.lastIndexOf("@");
  return at >= 0 ? raw.slice(at + 1).trim() : "";
}

function isLoopbackOrPrivateHost(rawHost) {
  const host = String(rawHost || "").trim().toLowerCase().replace(/^\[|\]$/g, "");
  if (!host) return false;
  if (host === "localhost" || host === "::1" || !host.includes(".")) return true;
  if (/^127\./.test(host) || /^10\./.test(host) || /^192\.168\./.test(host) || /^169\.254\./.test(host)) return true;
  const m172 = /^172\.(\d+)\./.exec(host);
  if (m172) {
    const second = Number(m172[1]);
    if (second >= 16 && second <= 31) return true;
  }
  return false;
}

function isDomesticOrLocalTarget({ kind = "", email = "", host = "" } = {}) {
  const normKind = String(kind || "").trim().toLowerCase();
  if (DOMESTIC_ACCOUNT_KINDS.has(normKind)) return true;
  const domain = extractEmailDomain(email);
  const checkDomain = (d) => {
    if (!d) return false;
    if (d.endsWith(".cn") || d.endsWith(".local") || d.endsWith(".internal") || d.endsWith(".lan")) return true;
    for (const dom of DOMESTIC_MAIL_DOMAINS) {
      if (d === dom || d.endsWith("." + dom)) return true;
    }
    return false;
  };
  if (checkDomain(domain)) return true;
  if (CUSTOM_OVERSEAS_PRESETS[domain]?.localBridge) return true;
  const normHost = String(host || "").trim().toLowerCase().replace(/^\[|\]$/g, "");
  if (normHost && (isLoopbackOrPrivateHost(normHost) || checkDomain(normHost))) return true;
  return false;
}

function targetHostForAccountProbe(kind, email, form = null) {
  const normKind = String(kind || "").trim().toLowerCase();
  if (normKind === "gmail") return "imap.gmail.com";
  if (DOMESTIC_ACCOUNT_KINDS.has(normKind)) return "";
  const explicitHost = form
    ? String(formControl(form, "imapHost")?.value || formControl(form, "pop3Host")?.value || "").trim()
    : "";
  if (explicitHost) return explicitHost;
  const domain = extractEmailDomain(email);
  const preset = CUSTOM_OVERSEAS_PRESETS[domain];
  if (preset && !preset.localBridge) return preset.imapHost;
  return domain && domain.includes(".") ? `imap.${domain}` : "";
}

function findLocalAccountProxySuggestion({ kind = "", email = "", targetHost = "", excludeAccountId = null, allowAnyTarget = false } = {}) {
  if (!allowAnyTarget && isDomesticOrLocalTarget({ kind, email, host: targetHost })) return null;
  const normKind = String(kind || "").trim().toLowerCase();
  const domain = extractEmailDomain(email);
  const normTargetHost = String(targetHost || "").trim().toLowerCase();
  const candidates = S.accounts.filter((a) =>
    a && a.id !== excludeAccountId
    && a.proxy?.enabled && a.proxy.host && a.proxy.port
    && !["offline", "error", "connecting"].includes(S.live[a.id]?.state));
  if (!candidates.length) return null;
  const isSameProvider = (a) => {
    if (normKind && normKind !== "custom" && String(a.kind || "").toLowerCase() === normKind) return true;
    if (domain && extractEmailDomain(a.email) === domain) return true;
    const acctHost = String(a.imapHost || a.pop3Host || "").trim().toLowerCase();
    return !!(normTargetHost && acctHost && acctHost === normTargetHost);
  };
  const donor = candidates.find((a) => !a.proxy.hasPassword && isSameProvider(a))
    || candidates.find((a) => !a.proxy.hasPassword)
    || candidates.find((a) => isSameProvider(a))
    || candidates[0];
  const p = donor.proxy;
  const pKind = p.kind === "http" ? "http" : "socks5";
  const sameProxy = (a) => (a.proxy.kind === "http" ? "http" : "socks5") === pKind
    && a.proxy.host === p.host
    && Number(a.proxy.port) === Number(p.port);
  const matched = candidates.filter(sameProxy);
  const sameProviderMatched = matched.filter(isSameProvider);
  return {
    kind: pKind,
    host: p.host,
    port: Number(p.port),
    username: p.username || "",
    hasPassword: !!p.hasPassword,
    source: "account",
    sourceEmail: donor.email || null,
    matchCount: sameProviderMatched.length || matched.length,
    sameProvider: sameProviderMatched.length > 0,
  };
}

function isConnectionTimeoutOrProxyError(rawError) {
  const text = String(rawError || "");
  return /超时|timed?\s*out|代理|proxy|无法连接|connection\s+refused|unreachable|网络|reset|eof/i.test(text)
    && !/授权码|应用专用密码|authentication|auth\b|invalid\s+credentials|密码错误|用户名或密码/i.test(text);
}

function formControl(form, name) {
  return form?.elements?.namedItem?.(name) || form?.elements?.[name] || form?.[name] || null;
}

function formatProxySuggestionChip(suggestion) {
  if (!suggestion?.host || !suggestion?.port) return "";
  const summary = formatProxySummary({ enabled: true, ...suggestion });
  return suggestion.source === "system"
    ? `检测到本机代理 ${summary}`
    : `可用现有代理 ${summary}`;
}

function formatRepairProxyBannerText(acct, suggestion) {
  const summary = formatProxySummary({ enabled: true, ...suggestion });
  if (suggestion.source === "account" && suggestion.matchCount >= 1) {
    const providerLabel = String(acct?.kind || "").toLowerCase() === "gmail" && suggestion.sameProvider !== false ? " Gmail " : " ";
    return `其余 ${suggestion.matchCount} 个${providerLabel}账户通过代理 ${summary} 连接正常`;
  }
  return `检测到本机代理 ${summary} 正在运行`;
}

function proxyFormSection(proxy = null, { idPrefix = "acct", repair = false, autoHint = "", suggestProxy = null } = {}) {
  const p = proxy || {};
  const enabled = !!p.enabled;
  const kind = p.kind === "http" ? "http" : "socks5";
  const host = p.host || "";
  const port = p.port ? String(p.port) : "";
  const username = p.username || "";
  const hasPassword = repair && !!p.hasPassword;
  const kindId = `${idPrefix}-proxy-kind`;
  const showSuggest = !!(suggestProxy && !enabled);
  return `<label>网络代理</label><label class="proxy-toggle"><input name="proxyEnabled" type="checkbox"${enabled ? " checked" : ""}>使用网络代理连接此邮箱</label>
      <div class="form-hint proxy-auto-hint"${autoHint ? "" : " hidden"}>${esc(autoHint)}</div>
      <div class="proxy-suggest-row"${showSuggest ? "" : " hidden"} data-proxy-suggest="${suggestProxy ? esc(JSON.stringify(suggestProxy)) : ""}"><span class="proxy-suggest-text">${showSuggest ? esc(formatProxySuggestionChip(suggestProxy)) : ""}</span><button class="link" type="button" data-action="apply-suggested-proxy">填入代理</button></div>
      <div class="proxy-fields"${enabled ? "" : " hidden"}>
        <label for="${esc(kindId)}">代理类型</label><select name="proxyKind" id="${esc(kindId)}"><option value="socks5" data-description="通用代理，由代理端解析域名"${kind !== "http" ? " selected" : ""}>SOCKS5</option><option value="http" data-description="HTTP CONNECT 隧道代理"${kind === "http" ? " selected" : ""}>HTTP</option></select>
        <label>代理地址</label><div class="pair"><input name="proxyHost" value="${esc(host)}" placeholder="127.0.0.1" spellcheck="false" autocomplete="off" aria-label="代理主机"${enabled ? " required" : ""}><input name="proxyPort" type="number" min="1" max="65535" value="${esc(port)}" placeholder="7897" inputmode="numeric" aria-label="代理端口"${enabled ? " required" : ""}></div>
        <label>代理账号</label><input name="proxyUsername" value="${esc(username)}" placeholder="可选，无认证留空" spellcheck="false" autocomplete="off">
        <label>代理密码</label><div class="connection-password"><input name="proxyPassword" type="password" placeholder="${hasPassword ? "已保存代理密码；留空保持不变" : "可选，无认证留空"}" autocomplete="new-password"><button class="link" type="button" data-action="toggle-proxy-password">显示</button>${repair ? `<label class="proxy-clear"${hasPassword ? "" : " hidden"}><input name="proxyClearPassword" type="checkbox">清除</label>` : ""}</div>
        ${repair ? `<div class="form-hint proxy-password-hint"${hasPassword ? "" : " hidden"}>已保存代理密码；留空保存将保留原密码，勾选“清除”或清空代理账号后保存将移除。</div>` : ""}
      </div>`;
}

function syncProxyFields(form) {
  if (!form) return;
  const enabled = !!formControl(form, "proxyEnabled")?.checked;
  const box = $(".proxy-fields", form);
  if (box) box.hidden = !enabled;
  const host = formControl(form, "proxyHost");
  const port = formControl(form, "proxyPort");
  if (host) host.required = enabled;
  if (port) port.required = enabled;
  const suggestRow = $(".proxy-suggest-row", form);
  if (suggestRow && enabled) suggestRow.hidden = true;
  const kind = formControl(form, "proxyKind");
  if (kind) window.MailBeaconDropdown?.refresh(kind);
}

function applySuggestionToFormControls(form, suggestion, { auto = false } = {}) {
  if (!form || !suggestion?.host || !suggestion?.port) return false;
  const enabledEl = formControl(form, "proxyEnabled");
  const kindEl = formControl(form, "proxyKind");
  const hostEl = formControl(form, "proxyHost");
  const portEl = formControl(form, "proxyPort");
  const userEl = formControl(form, "proxyUsername");
  if (enabledEl) enabledEl.checked = true;
  if (kindEl) kindEl.value = suggestion.kind === "http" ? "http" : "socks5";
  if (hostEl) hostEl.value = String(suggestion.host);
  if (portEl) portEl.value = String(suggestion.port);
  if (userEl && suggestion.username !== undefined) userEl.value = String(suggestion.username || "");
  if (form.dataset) {
    if (auto) form.dataset.proxyAuto = "true";
    else {
      form.dataset.proxyTouched = "true";
      delete form.dataset.proxyAuto;
    }
  }
  syncProxyFields(form);
  return true;
}

function clearAutoPrefilledProxy(form) {
  if (!form) return;
  const enabledEl = formControl(form, "proxyEnabled");
  const kindEl = formControl(form, "proxyKind");
  const hostEl = formControl(form, "proxyHost");
  const portEl = formControl(form, "proxyPort");
  const userEl = formControl(form, "proxyUsername");
  const passEl = formControl(form, "proxyPassword");
  if (enabledEl) enabledEl.checked = false;
  if (kindEl) kindEl.value = "socks5";
  if (hostEl) hostEl.value = "";
  if (portEl) portEl.value = "";
  if (userEl) userEl.value = "";
  if (passEl) passEl.value = "";
  if (form.dataset) delete form.dataset.proxyAuto;
  const hint = $(".proxy-auto-hint", form);
  if (hint) { hint.hidden = true; hint.textContent = ""; }
  const suggestRow = $(".proxy-suggest-row", form);
  if (suggestRow) { suggestRow.hidden = true; suggestRow.dataset.proxySuggest = ""; }
  syncProxyFields(form);
}

function formatProxySummary(proxy) {
  if (!proxy?.enabled || !proxy.host || !proxy.port) return "";
  const scheme = proxy.kind === "http" ? "HTTP" : "SOCKS5";
  const rawHost = String(proxy.host);
  const host = rawHost.includes(":") && !rawHost.startsWith("[") ? `[${rawHost}]` : rawHost;
  return `${scheme} ${host}:${proxy.port}`;
}

function markAccountRepairDirty(repair) {
  repair.dataset.awaitConnection = 'false';
  markSettingsSubformDirty(repair, true);
  const status = $('.connection-status', repair);
  if (!status) return;
  status.hidden = false;
  status.classList.remove('err');
  status.classList?.remove?.('warn');
  status.textContent = '设置尚未保存；修改后请重新检测。';
}

function updateAccountDomainAssist(form) {
  if (!form) return;
  const assist = $(".acct-domain-assist", form);
  if (!assist) return;
  const email = formControl(form, "email")?.value || "";
  const domain = extractEmailDomain(email);
  if (!domain) {
    assist.hidden = true;
    assist.innerHTML = "";
    return;
  }
  const matchedKind = EMAIL_DOMAIN_TO_KIND[domain];
  if (matchedKind && matchedKind !== formKind) {
    const label = KINDS.find((k) => k.id === matchedKind)?.label || matchedKind;
    assist.innerHTML = `检测到 ${esc(domain)} 邮箱 · <button class="link" type="button" data-action="switch-detected-kind" data-kind="${esc(matchedKind)}">切换到 ${esc(label)} 预设</button>`;
    assist.hidden = false;
    return;
  }
  const customPreset = CUSTOM_OVERSEAS_PRESETS[domain];
  if (customPreset && !customPreset.localBridge) {
    if (formKind !== "custom") {
      assist.innerHTML = `检测到 ${esc(customPreset.label)} 邮箱 · <button class="link" type="button" data-action="apply-provider-preset" data-domain="${esc(domain)}">切换为「其他」并填入 ${esc(customPreset.label)} 服务器</button>`;
      assist.hidden = false;
      return;
    }
    const recvField = formReceiveProtocol === "pop3" ? formControl(form, "pop3Host") : formControl(form, "imapHost");
    const smtpField = formControl(form, "smtpHost");
    const expectedRecv = formReceiveProtocol === "pop3" ? customPreset.pop3Host : customPreset.imapHost;
    if ((expectedRecv && recvField && recvField.value.trim() !== expectedRecv) || (smtpField && smtpField.value.trim() !== customPreset.smtpHost)) {
      assist.innerHTML = `已识别 ${esc(customPreset.label)} 邮箱 · <button class="link" type="button" data-action="apply-provider-preset" data-domain="${esc(domain)}">一键填入 ${esc(customPreset.label)} 服务器地址</button>`;
      assist.hidden = false;
      return;
    }
  }
  assist.hidden = true;
  assist.innerHTML = "";
}

async function probeAccountFormProxy(form) {
  if (!form || !form.isConnected) return;
  if (form.dataset?.proxyTouched === "true" || formControl(form, "proxyEnabled")?.checked) return;
  const email = formControl(form, "email")?.value || "";
  const explicitHost = String(formControl(form, "imapHost")?.value || formControl(form, "pop3Host")?.value || "").trim();
  if (!hasIdentifiableOverseasTarget(formKind, email, explicitHost)) {
    const suggestRow = $(".proxy-suggest-row", form);
    if (suggestRow) suggestRow.hidden = true;
    return;
  }
  const targetHost = targetHostForAccountProbe(formKind, email, form);
  if (!targetHost) return;
  const seq = ++acctProxyProbeSeq;
  try {
    const suggestion = await invoke("detect_proxy_suggestion", {
      targetHost,
      kind: formKind,
      excludeAccountId: null,
    });
    if (!suggestion?.host || !suggestion?.port) return;
    lastDetectedProxySuggestion = suggestion;
    if (seq !== acctProxyProbeSeq || !form.isConnected) return;
    if (form.dataset?.proxyTouched === "true" || formControl(form, "proxyEnabled")?.checked) return;
    const curEmail = formControl(form, "email")?.value || "";
    if (isDomesticOrLocalTarget({ kind: formKind, email: curEmail })) return;
    const domain = extractEmailDomain(curEmail);
    const sameDomainAccount = suggestion.source === "account" && suggestion.sourceEmail && domain && extractEmailDomain(suggestion.sourceEmail) === domain;
    if (!suggestion.hasPassword && (formKind === "gmail" || sameDomainAccount)) {
      applySuggestionToFormControls(form, suggestion, { auto: true });
      const hint = $(".proxy-auto-hint", form);
      if (hint) {
        const summary = formatProxySummary({ enabled: true, ...suggestion });
        hint.textContent = suggestion.source === "system"
          ? `已填入检测到的本机代理 ${summary}`
          : formKind === "gmail"
            ? `已按现有 Gmail 账户自动填入代理 ${summary}`
            : `已按现有同域名账户自动填入代理 ${summary}`;
        hint.hidden = false;
      }
    } else {
      const suggestRow = $(".proxy-suggest-row", form);
      if (suggestRow) {
        suggestRow.dataset.proxySuggest = JSON.stringify(suggestion);
        const textEl = $(".proxy-suggest-text", suggestRow);
        if (textEl) textEl.textContent = formatProxySuggestionChip(suggestion);
        suggestRow.hidden = false;
      }
    }
  } catch {}
}

function hasIdentifiableOverseasTarget(kind, email, host = "") {
  const normKind = String(kind || "").trim().toLowerCase();
  if (DOMESTIC_ACCOUNT_KINDS.has(normKind)) return false;
  if (isDomesticOrLocalTarget({ kind: normKind, email, host })) return false;
  if (normKind && normKind !== "custom") return true;
  const domain = extractEmailDomain(email);
  const normHost = String(host || "").trim();
  return Boolean((domain && domain.includes(".")) || (normHost && normHost.includes(".")));
}

function accountForm(err = "", { email = "", retryProxy = null } = {}) {
  const custom = formKind === "custom";
  const pop3 = formReceiveProtocol === "pop3";
  const localSug = (!err && hasIdentifiableOverseasTarget(formKind, email))
    ? findLocalAccountProxySuggestion({ kind: formKind, email })
    : null;
  let initialProxy = null;
  let autoHint = "";
  let suggestProxy = null;
  if (localSug && !localSug.hasPassword && (formKind === "gmail" || localSug.sameProvider)) {
    initialProxy = {
      enabled: true,
      kind: localSug.kind,
      host: localSug.host,
      port: localSug.port,
      username: localSug.username || "",
    };
    const summary = formatProxySummary(initialProxy);
    autoHint = formKind === "gmail"
      ? `已按现有 Gmail 账户自动填入代理 ${summary}`
      : `已按现有同域名账户自动填入代理 ${summary}`;
  } else if (localSug && !isDomesticOrLocalTarget({ kind: formKind, email })) {
    suggestProxy = localSug;
  }
  const retrySummary = retryProxy ? formatProxySummary({ enabled: true, ...retryProxy }) : "";
  return `<div class="kinds">${KINDS.map((x) => `<button class="kind ${x.id === formKind ? "on" : ""}" data-kind="${x.id}">${esc(x.label)}</button>`).join("")}</div>
    <form class="form-grid" id="acct-form" autocomplete="off"${initialProxy ? ' data-proxy-auto="true"' : ""}>
      <label>邮箱地址</label><input name="email" type="email" placeholder="${formKind === "gmail" ? "you@gmail.com" : formKind === "exmail" ? "you@company.com" : "you@" + (formKind === "custom" ? "example.com" : formKind + ".com")}" required spellcheck="false">
      <div class="form-hint acct-domain-assist" hidden></div>
      <label>授权码</label><input name="password" type="password" placeholder="不是网页登录密码" required>
      <div class="form-hint">${kindHintHtml(formKind)}</div>
      <label>显示名称</label><input name="name" placeholder="可选，发信时对方看到的名字">
      <label for="receive-protocol">收信协议</label><select name="receiveProtocol" id="receive-protocol"><option value="imap" data-description="文件夹、已读与实时推送" ${!pop3 ? "selected" : ""}>IMAP</option><option value="pop3" data-description="仅收取收件箱邮件" ${pop3 ? "selected" : ""}>POP3</option></select>
      ${custom && !pop3 ? `<label>IMAP</label><div class="pair"><input name="imapHost" placeholder="imap.example.com" spellcheck="false"><input name="imapPort" value="993" inputmode="numeric"></div>` : ""}
      ${pop3 ? `<label>POP3</label><div class="pair"><input name="pop3Host" placeholder="pop.example.com" spellcheck="false"><input name="pop3Port" value="995" inputmode="numeric"></div><label class="check"><input name="pop3Tls" type="checkbox" checked>使用 SSL/TLS</label>` : ""}
      ${custom ? `
      <label>SMTP</label><div class="pair"><input name="smtpHost" placeholder="smtp.example.com" spellcheck="false"><input name="smtpPort" value="465" inputmode="numeric"></div>` : ""}
      ${proxyFormSection(initialProxy, { idPrefix: "acct", repair: false, autoHint, suggestProxy })}
      ${err ? `<div class="form-err">${esc(err)}</div>` : ""}
      ${retryProxy ? `<div class="proxy-repair-banner" data-proxy-suggest="${esc(JSON.stringify(retryProxy))}"><span>${esc(retryProxy.source === "system" ? `检测到本机代理 ${retrySummary} 正在运行` : `其他账户正在使用代理 ${retrySummary}`)}</span><button class="secondary" type="button" data-action="apply-acct-proxy-retry">启用代理并重试</button></div>` : ""}
      <div class="form-actions"><button class="primary" type="submit">登录并添加</button></div>
    </form>`;
}

async function submitAccount(form) {
  if (form.dataset.busy === "true") return;
  form.dataset.busy = "true";
  const f = new FormData(form);
  const rawPassword = String(f.get("password") ?? "");
  const password = window.MailBeaconAccountRepair?.normalizePassword
    ? window.MailBeaconAccountRepair.normalizePassword(formKind, rawPassword)
    : rawPassword;
  const input = { kind: formKind, email: f.get("email"), password, name: f.get("name") || "", receiveProtocol: f.get("receiveProtocol") || "imap" };
  if (formKind === "custom") {
    Object.assign(input, {
      imapHost: f.get("imapHost") || "", imapPort: +f.get("imapPort") || 993,
      smtpHost: f.get("smtpHost"), smtpPort: +f.get("smtpPort") || 465,
    });
  }
  if (input.receiveProtocol === "pop3") {
    input.pop3Host = f.get("pop3Host") || "";
    input.pop3Port = +f.get("pop3Port") || 995;
    input.pop3Tls = !!f.get("pop3Tls");
  }
  const hadProxyEnabled = !!formControl(form, "proxyEnabled")?.checked;
  if (hadProxyEnabled) {
    const parsePort = window.MailBeaconAccountRepair?.parseProxyPort
      || ((raw) => { const n = Number(String(raw ?? "").trim()); return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : 0; });
    input.proxy = {
      enabled: true,
      kind: f.get("proxyKind") === "http" ? "http" : "socks5",
      host: String(f.get("proxyHost") || "").trim(),
      port: parsePort(f.get("proxyPort")),
      username: String(f.get("proxyUsername") || "").trim(),
      password: String(f.get("proxyPassword") || ""),
    };
  }
  const wasTouched = form.dataset?.proxyTouched === "true";
  const keep = window.MailBeaconAccountRepair.capture(form);
  const btn = $("button[type=submit]", form);
  btn.disabled = true;
  btn.textContent = "正在登录…";
  finishAccountDrag(true);
  S.accountListMutating++;
  try {
    await S.accountOrderQueue;
    const a = await invoke("add_account", { input });
    S.accounts.push(a);
    ++S.accountOrderSeq;
    S.accountOrderCommitted = S.accounts.map((x) => x.id);
    S.live[a.id] = { state: "connecting", detail: "", unread: 0 };
    closeOverlay();
    go("INBOX", a.id);
    toast(`已添加 ${a.email}`);
  } catch (e) {
    const errText = String(e);
    const timeoutOrProxy = isConnectionTimeoutOrProxyError(errText);
    let retryProxy = null;
    if (timeoutOrProxy && !hadProxyEnabled && !isDomesticOrLocalTarget({ kind: formKind, email: input.email, host: input.imapHost || input.pop3Host })) {
      retryProxy = findLocalAccountProxySuggestion({ kind: formKind, email: input.email, targetHost: input.imapHost || input.pop3Host });
      if (!retryProxy) {
        const targetHost = targetHostForAccountProbe(formKind, input.email, form);
        if (targetHost) {
          retryProxy = await invoke("detect_proxy_suggestion", { targetHost, kind: formKind, excludeAccountId: null }).catch(() => null);
          if (retryProxy?.host && retryProxy?.port) lastDetectedProxySuggestion = retryProxy;
          else retryProxy = null;
        }
      }
    }
    const box = form.closest(".settings-body, .welcome-card");
    if (!form.isConnected) { fail(errText); return; }
    $("#acct-form-wrap", box).innerHTML = accountForm(errText, { email: input.email, retryProxy });
    const nf = $("#acct-form", box);
    window.MailBeaconAccountRepair.restore(nf, keep);
    if (wasTouched && nf.dataset) nf.dataset.proxyTouched = "true";
    syncProxyFields(nf);
    updateAccountDomainAssist(nf);
    if (timeoutOrProxy) {
      const retryBtn = $('[data-action="apply-acct-proxy-retry"]', nf);
      const focusTarget = retryBtn
        || (hadProxyEnabled ? formControl(nf, "proxyHost") : formControl(nf, "proxyEnabled"))
        || nf.password;
      focusTarget?.focus?.();
    } else {
      nf.password?.focus?.();
    }
  } finally {
    S.accountListMutating--;
  }
}

function formatRepairLiveFaultText(live) {
  if (!live || !["error", "offline"].includes(live.state)) return "";
  const detail = String(live.detail || "").trim();
  if (live.state === "error") return `当前登录失败${detail ? `：${detail}` : ""}`;
  return `当前连接中断（正在自动重试）${detail ? `：${detail}` : ""}`;
}

function syncRepairInitialStatus(form, acct, live = S.live[acct?.id]) {
  const status = $(".connection-status", form);
  if (!status) return;
  const fault = formatRepairLiveFaultText(live);
  if (!fault) {
    status.hidden = true;
    status.textContent = "";
    status.classList?.remove?.("err", "warn");
    return;
  }
  status.hidden = false;
  status.textContent = fault;
  status.classList?.toggle?.("err", live?.state === "error");
  status.classList?.toggle?.("warn", live?.state === "offline");
}

function renderRepairProxyBannerDom(form, acct, suggestion) {
  const banner = $(".proxy-repair-banner", form);
  if (!banner) return;
  if (!suggestion?.host || !suggestion?.port || formControl(form, "proxyEnabled")?.checked) {
    banner.hidden = true;
    banner.dataset.proxySuggest = "";
    banner.innerHTML = "";
    return;
  }
  banner.dataset.proxySuggest = JSON.stringify(suggestion);
  banner.innerHTML = `<span>${esc(formatRepairProxyBannerText(acct, suggestion))}</span><button type="button" class="secondary" data-action="apply-repair-proxy">启用该代理并重连</button>`;
  banner.hidden = false;
}

function hideRepairProxyBanner(form) {
  const banner = $(".proxy-repair-banner", form);
  if (!banner) return;
  banner.hidden = true;
  banner.dataset.proxySuggest = "";
  banner.innerHTML = "";
}

async function refreshRepairProxySuggestion(accountId, form = null) {
  const acct = account(accountId);
  const targetForm = form || [...(document.querySelectorAll?.(".account-repair-form") || [])].find((f) => f.dataset.accountRepair === accountId);
  if (!acct || !targetForm || !targetForm.isConnected) return null;
  if (acct.proxy?.enabled || formControl(targetForm, "proxyEnabled")?.checked) {
    hideRepairProxyBanner(targetForm);
    return null;
  }
  const targetHost = acct.receiveProtocol === "pop3" ? acct.pop3Host : acct.imapHost;
  if (isDomesticOrLocalTarget({ kind: acct.kind, email: acct.email, host: targetHost })) {
    hideRepairProxyBanner(targetForm);
    return null;
  }
  try {
    const detected = await invoke("detect_proxy_suggestion", {
      targetHost: targetHost || null,
      kind: acct.kind || null,
      excludeAccountId: acct.id,
    });
    if (!targetForm.isConnected) return null;
    if (detected?.host && detected?.port) {
      lastDetectedProxySuggestion = detected;
      renderRepairProxyBannerDom(targetForm, acct, detected);
      return detected;
    }
  } catch {}
  return null;
}

function accountConnectionForm(a) {
  const pop = a.receiveProtocol === 'pop3';
  const prefix = pop ? 'pop3' : 'imap';
  const currentHost = a[prefix + 'Host'] || '';
  const currentPort = a[prefix + 'Port'] || (pop ? 995 : 993);
  const live = S.live[a.id];
  const faultText = formatRepairLiveFaultText(live);
  const faultCls = live?.state === 'error' ? ' err' : live?.state === 'offline' ? ' warn' : '';
  const localSug = (!a.proxy?.enabled && live?.state === 'offline')
    ? findLocalAccountProxySuggestion({ kind: a.kind, email: a.email, targetHost: currentHost, excludeAccountId: a.id })
    : null;
  return `<details class="account-connection settings-section"><summary>连接设置与授权码</summary>
    <form class="form-grid account-repair-form" data-account-repair="${esc(a.id)}" autocomplete="off">
      <div class="proxy-repair-banner"${localSug ? ` data-proxy-suggest="${esc(JSON.stringify(localSug))}"` : " hidden"}>${localSug ? `<span>${esc(formatRepairProxyBannerText(a, localSug))}</span><button type="button" class="secondary" data-action="apply-repair-proxy">启用该代理并重连</button>` : ""}</div>
      <label>显示名称</label><input name="name" value="${esc(a.name)}">
      <label>新授权码</label><div class="connection-password"><input name="password" type="password" placeholder="留空保持原授权码" autocomplete="new-password"><button class="link" type="button" data-action="repair-password">显示</button></div>
      ${a.kind === 'gmail' ? `<div class="form-hint">${kindHintHtml('gmail')}</div>` : ''}
      <label>${pop ? 'POP3' : 'IMAP'} 收信服务器</label><div class="pair"><input name="${prefix}Host" value="${esc(currentHost)}" required spellcheck="false" aria-label="收信服务器"><input name="${prefix}Port" type="number" min="1" max="65535" value="${currentPort}" required aria-label="收信端口"></div>
      ${pop ? `<label class="check"><input name="pop3Tls" type="checkbox" ${a.pop3Tls !== false ? 'checked' : ''}>收信使用 SSL/TLS</label>` : ''}
      <label>SMTP 发信服务器</label><div class="pair"><input name="smtpHost" value="${esc(a.smtpHost || '')}" required spellcheck="false" aria-label="发信服务器"><input name="smtpPort" type="number" min="1" max="65535" value="${a.smtpPort || 465}" required aria-label="发信端口"></div>
      ${proxyFormSection(a.proxy, { idPrefix: `repair-${a.id}`, repair: true })}
      <p class="form-hint">邮箱地址和接收协议保持不变。检测只验证连接与认证，不发送邮件。更换收信服务器会暂停下载、隔离旧缓存；原导出文件保留。</p>
      ${a.previousArchiveDirs?.length ? `<p class="form-hint">历史导出目录（仅保留文件，不复用到新服务器）：${a.previousArchiveDirs.map(esc).join('、')}</p>` : ''}
      <div class="connection-actions"><button type="button" class="secondary" data-action="repair-test">检测收发信</button><button type="button" class="secondary" data-action="repair-reconnect">重试已保存的连接</button><button type="submit" class="primary">保存并重连</button></div>
      <p class="connection-status${faultCls}" role="status" aria-live="polite"${faultText ? '' : ' hidden'}>${esc(faultText)}</p>
    </form></details>`;
}

function adoptRepairedAccount(next) {
  const old = account(next.id);
  S.accounts = S.accounts.map(a => a.id === next.id ? next : a);
  if ((next.receiveEpoch || 1) !== (old?.receiveEpoch || 1)) {
    viewCache.invalidateAccount(next.id, next.receiveEpoch || 1);
    readerTranslation?.clearCache();
    window.MailBeaconAttachments?.closePreview();
    attachmentCenter?.dispose(); attachmentCenter=null;
    const belongs = k => k.startsWith(next.id + '|');
    // 代次持续递增，旧请求的 finally 也不能释放新请求的 loading 状态。
    for (const k of new Set([...S.listSeq.keys(), ...S.loading, ...S.localLoading])) if (belongs(k)) {
      S.listSeq.set(k, (S.listSeq.get(k) || 0) + 1);
      S.localPageSeq.set(k, (S.localPageSeq.get(k) || 0) + 1);
    }
    S.folderSeq.set(next.id, (S.folderSeq.get(next.id) || 0) + 1);
    for (const map of [S.lists, S.results, S.indexing, S.localSnapshots, S.morePages, S.previews, S.listErrors, S.mailboxGenerations, S.remoteImageStates, S.listCompleteMeta, folderLru]) {
      for (const k of [...map.keys()]) if (belongs(k)) map.delete(k);
    }
    for (const set of [S.loading, S.localLoading, S.exhausted, S.removed, S.showImages]) {
      for (const k of [...set]) if (belongs(k)) set.delete(k);
    }
    for (const [id, arrived] of S.listArrivals) if (arrived.accountId === next.id) S.listArrivals.delete(id);
    purgeAccountEntities(next.id);
    // __search 是跨账户快照；游标和覆盖统计必须跟随整个查询一起失效。
    clearTimeout(searchTimer); searchTimer = null;
    clearTimeout(searchRefreshTimer); searchRefreshTimer = null;
    ++S.searchSeq;
    S.results.delete('__search'); S.searchPage = null; S.searchErrors = [];
    clearBatch();
    delete S.folders[next.id];
    S.folderErrors.delete(next.id);
    S.live[next.id] = { state: 'connecting', detail: '', unread: 0 };
    if (S.sel?.accountId === next.id) {
      ++openSeq; ++S.threadSeq;
      S.sel = null; S.msg = null; S.thread = null;
      S.msgLoading = false; S.msgError = ''; S.msgProgress = 0; S.msgTotal = null;
      hideReaderHint({ immediate: true });
      cancelReaderScroll();
    }
  }
  if ((next.connectionRevision || 1) !== (old?.connectionRevision || 1) && ["offline", "error"].includes(S.live[next.id]?.state)) {
    S.live[next.id] = { ...S.live[next.id], state: "connecting", detail: "" };
  }
  const events = S.accountRepairEvents.get(next.id) || [];
  S.accountRepairEvents.delete(next.id);
  for (const event of events) onMailEvent(event);
  renderSettingsAccounts(next.id);
  render();
}

async function runAccountRepair(form, action) {
  if (!form || form.dataset.busy === 'true') return;
  const a = account(form.dataset.accountRepair);
  if (!a) return;
  const status = $('.connection-status', form);
  const controls = [...form.querySelectorAll('input,select,button')];
  const fields = Object.fromEntries(new FormData(form));
  if (a.receiveProtocol === 'pop3') fields.pop3Tls = !!form.elements.pop3Tls.checked;
  if (formControl(form, 'proxyEnabled')) {
    fields.proxyEnabled = !!formControl(form, 'proxyEnabled').checked;
    fields.proxyKind = formControl(form, 'proxyKind')?.value || 'socks5';
    fields.proxyHost = formControl(form, 'proxyHost')?.value || '';
    fields.proxyPort = formControl(form, 'proxyPort')?.value || '';
    fields.proxyUsername = formControl(form, 'proxyUsername')?.value || '';
    fields.proxyPassword = formControl(form, 'proxyPassword')?.value || '';
    fields.proxyClearPassword = !!formControl(form, 'proxyClearPassword')?.checked;
  }
  const input = window.MailBeaconAccountRepair.input(a, fields);
  form.dataset.busy = 'true';
  form.dataset.awaitConnection = action === 'test' ? 'false' : 'true';
  for (const c of controls) c.disabled = true;
  status.hidden = false;
  status.classList.remove('err');
  status.classList?.remove?.('warn');
  status.textContent = action === 'test' ? '正在分别检测收信和发信…' : '正在保存并重建此账户连接…';
  try {
    if (action === 'test') {
      const result = await invoke('test_account_connection', { accountId: a.id, input });
      if (form.isConnected) status.textContent = window.MailBeaconAccountRepair.testSummary(result);
    } else {
      const next = await invoke(action === 'reconnect' ? 'reconnect_account' : 'update_account_connection', action === 'reconnect' ? { accountId: a.id } : { accountId: a.id, input });
      adoptRepairedAccount(next);
      if (form.isConnected) {
        markSettingsSubformDirty(form, false);
        form.elements.password.value = '';
        form.elements.password.type = 'password';
        form.querySelector('[data-action="repair-password"]').textContent = '显示';
        const hasProxyPassword = !!next.proxy?.hasPassword;
        const proxyPass = formControl(form, 'proxyPassword');
        if (proxyPass) {
          proxyPass.value = '';
          proxyPass.type = 'password';
          proxyPass.placeholder = hasProxyPassword ? '已保存代理密码；留空保持不变' : '可选，无认证留空';
        }
        const proxyToggle = form.querySelector('[data-action="toggle-proxy-password"]');
        if (proxyToggle) proxyToggle.textContent = '显示';
        const clearCheck = formControl(form, 'proxyClearPassword');
        if (clearCheck) {
          clearCheck.checked = false;
          const clearWrap = clearCheck.closest?.('.proxy-clear');
          if (clearWrap) clearWrap.hidden = !hasProxyPassword;
        }
        const proxyHint = form.querySelector('.proxy-password-hint');
        if (proxyHint) proxyHint.hidden = !hasProxyPassword;
        if (action !== 'reconnect' && next.proxy) {
          const enabledEl = formControl(form, 'proxyEnabled');
          const kindEl = formControl(form, 'proxyKind');
          const hostEl = formControl(form, 'proxyHost');
          const portEl = formControl(form, 'proxyPort');
          const userEl = formControl(form, 'proxyUsername');
          if (enabledEl) enabledEl.checked = !!next.proxy.enabled;
          if (kindEl) kindEl.value = next.proxy.kind === 'http' ? 'http' : 'socks5';
          if (hostEl) hostEl.value = next.proxy.host || '';
          if (portEl) portEl.value = next.proxy.port ? String(next.proxy.port) : '';
          if (userEl) userEl.value = next.proxy.username || '';
          syncProxyFields(form);
          if (next.proxy.enabled) hideRepairProxyBanner(form);
        }
        status.textContent = S.live[next.id]?.state === 'online' ? '收信连接已恢复；可检测发信连接。' : '设置已保存，正在重新连接…';
        if (next.receiveEpoch !== a.receiveEpoch) status.textContent += '收信身份已更新，旧导出文件保留；下载需重新选择目录。';
      }
    }
  } catch (error) {
    if (form.isConnected) { status.textContent = String(error); status.classList.add('err'); form.dataset.awaitConnection = 'false'; }
    // 恢复提交可能已完成配置落盘，刷新非敏感快照以便原地重试。
    try { const current = await invoke('snapshot'); for (const next of current.accounts) adoptRepairedAccount(next); } catch {}
  } finally {
    form.dataset.busy = 'false';
    for (const c of controls) c.disabled = false;
    const kindEl = formControl(form, 'proxyKind');
    if (kindEl) window.MailBeaconDropdown?.refresh(kindEl);
  }
}

function formatSettingsAccountStatus(a, live = S.live[a?.id]) {
  const l = live || {};
  const detail = String(l.detail || "").trim();
  let st = "";
  if (l.state === "online") st = detail ? `已连接 · ${detail}` : "已连接";
  else if (l.state === "connecting") st = detail ? `正在连接 · ${detail}` : "正在连接…";
  else if (l.state === "offline") st = detail ? `连接中断，正在重试：${detail}` : "连接中断，正在重试…";
  else if (l.state === "error") st = detail || "登录或配置失败";
  const name = String(a?.name || "").trim();
  const text = name && st ? `${name} · ${st}` : (name || st);
  const cls = l.state === "error" ? "err" : l.state === "offline" ? "warn" : "";
  return { text, cls, st };
}

function focusAccountRepairForm(form, acct) {
  if (!form) return;
  const live = S.live[acct?.id];
  const detail = String(live?.detail || "");
  const isProxyIssue = /代理|proxy/i.test(detail);
  if (live?.state === "error" && !isProxyIssue) {
    form.elements?.password?.focus?.();
    return;
  }
  const applyBannerBtn = $('[data-action="apply-repair-proxy"]', form);
  if (applyBannerBtn && !applyBannerBtn.closest?.(".proxy-repair-banner")?.hidden) {
    applyBannerBtn.focus?.();
    return;
  }
  if (isProxyIssue || live?.state === "offline") {
    const proxyEnabledEl = formControl(form, "proxyEnabled");
    if (proxyEnabledEl?.checked) {
      const target = (/密码|认证|auth/i.test(detail) ? formControl(form, "proxyPassword") : formControl(form, "proxyHost"))
        || $('[data-action="repair-test"]', form);
      target?.focus?.();
    } else {
      (proxyEnabledEl || $('[data-action="repair-test"]', form))?.focus?.();
    }
    return;
  }
  form.elements?.password?.focus?.();
}

function openAccountRepair(id) {
  if (!id) return;
  if (!$("#overlay .settings-account")) {
    for (const a of S.accounts) S.settingsExpanded.set(a.id, a.id === id);
  } else {
    S.settingsExpanded.set(id, true);
  }
  openSettings();
  syncSettingsNavActive($("#overlay"), `settings-sec-account-${id}`);
  const form = [...(document.querySelectorAll?.('.account-repair-form') || [])].find(f => f.dataset.accountRepair === id);
  if (form) {
    const details = form.closest?.('details');
    if (details) details.open = true;
    form.scrollIntoView?.({ block: 'nearest' });
    const acct = account(id);
    syncRepairInitialStatus(form, acct);
    focusAccountRepairForm(form, acct);
    if (acct && !acct.proxy?.enabled && S.live[id]?.state === 'offline') {
      refreshRepairProxySuggestion(id, form);
    }
  }
}

function openRepairFromTrigger(btn) {
  const explicitId = btn?.dataset?.accountId;
  if (explicitId && account(explicitId)) return openAccountRepair(explicitId);
  if (S.acct && S.acct !== "all" && account(S.acct) && ["error", "offline"].includes(S.live[S.acct]?.state)) {
    return openAccountRepair(S.acct);
  }
  const errorAccounts = S.accounts.filter((a) => S.live[a.id]?.state === "error");
  const offlineAccounts = S.accounts.filter((a) => S.live[a.id]?.state === "offline");
  const totalAbnormal = errorAccounts.length + offlineAccounts.length;
  if (totalAbnormal <= 1) {
    const target = errorAccounts[0]?.id || offlineAccounts[0]?.id || S.accounts[0]?.id;
    return openAccountRepair(target);
  }
  for (const a of S.accounts) S.settingsExpanded.set(a.id, false);
  if (errorAccounts.length >= 1) {
    const primaryId = errorAccounts[0].id;
    S.settingsExpanded.set(primaryId, true);
    openSettings();
    $("#settings-sec-accounts", $("#overlay") || document)?.scrollIntoView?.({ block: "start" });
    const form = [...(document.querySelectorAll?.('.account-repair-form') || [])].find((f) => f.dataset.accountRepair === primaryId);
    if (form) {
      const details = form.closest?.("details");
      if (details) details.open = true;
      const acct = account(primaryId);
      syncRepairInitialStatus(form, acct);
      focusAccountRepairForm(form, acct);
    }
    return;
  }
  openSettings();
  $("#settings-sec-accounts", $("#overlay") || document)?.scrollIntoView?.({ block: "start" });
  const firstOfflineId = offlineAccounts[0]?.id;
  const firstSection = firstOfflineId && $(`[data-settings-account="${firstOfflineId}"]`, $("#overlay") || document);
  $(".settings-account-toggle", firstSection || $("#overlay") || document)?.focus?.();
}

function openSettings(addOnly = false) {
  setDrawerOpen(false);
  finishAccountDrag(true);
  hideReaderHint({ immediate: true });
  const initialAccount = account(S.acct)?.id || S.accounts[0]?.id;
  for (const a of S.accounts) {
    if (!S.settingsExpanded.has(a.id)) S.settingsExpanded.set(a.id, a.id === initialAccount);
  }
  const canReorder = S.accounts.length > 1;
  const rows = S.accounts.map((a, index) => {
    const statusInfo = formatSettingsAccountStatus(a);
    const expanded = S.settingsExpanded.get(a.id);
    const proxySummary = formatProxySummary(a.proxy);
    const dragAria = accountDragAriaLabel(a.email, index, S.accounts.length);
    return `<section class="settings-account" data-settings-account="${esc(a.id)}"><div class="acct-row${canReorder ? " is-draggable" : ""}" id="settings-sec-account-${esc(a.id)}">
      ${canReorder ? `<button class="account-drag-handle" type="button" data-account-drag="${esc(a.id)}" aria-label="${esc(dragAria)}" title="拖动调整顺序（聚焦后可用 ↑ ↓ 或 Home/End 移动）">${icon("grip")}</button>` : ""}
      <button class="settings-account-toggle" type="button" data-action="toggle-settings-account" aria-expanded="${expanded}" aria-controls="settings-account-details-${esc(a.id)}">
        ${accountBadge(a)}
        <span class="meta"><span class="n">${settingsAccountTitleHtml(a)}</span><span class="s${statusInfo.cls ? ` ${statusInfo.cls}` : ""}">${esc(statusInfo.text)}</span><span class="account-proxy-summary"${proxySummary ? "" : " hidden"}>${proxySummary ? `代理 · ${esc(proxySummary)}` : ""}</span><span class="account-bulk-summary" hidden></span></span>
        ${icon("right", "account-disclosure")}
      </button>
      <button class="danger-link" data-remove="${esc(a.id)}">移除</button></div>
      <div class="settings-account-details" id="settings-account-details-${esc(a.id)}" ${expanded ? "" : "hidden"}>
      ${accountAliasForm(a)}
      ${accountOperationalKpiGrid(a)}
      ${accountConnectionForm(a)}
      ${accountNotifySection(a)}
      <form class="signature-form settings-section" data-signature-account="${esc(a.id)}">
        <label for="signature-${esc(a.id)}">邮件签名</label>
        <textarea id="signature-${esc(a.id)}" name="signature" rows="3" placeholder="姓名、职务或联系方式">${esc(a.signature || "")}</textarea>
        <div class="signature-actions"><span class="hint">新邮件、回复和转发时自动加入；留空保存可关闭。</span><span class="unsaved-badge" hidden>更改尚未保存</span><button class="secondary" type="submit">保存签名</button></div>
        <p class="signature-status" role="status" hidden></p>
      </form>
      ${bodyCacheForm(a)}
      ${autoDownloadForm(a)}
      ${bulkDownloadSection(a)}</div></section>`;
  }).join("");
  const accountNavLinks = S.accounts.map((a) =>
    `<button class="settings-nav-btn settings-nav-account" type="button" data-settings-jump="settings-sec-account-${esc(a.id)}" data-settings-jump-account="${esc(a.id)}" title="${esc(a.email)}"><span class="acct-dot" style="background:${accountColor(a)}" aria-hidden="true"></span><span class="label">${esc(accountAlias(a) || a.name || a.email)}</span></button>`
  ).join("");
  const settingsNav = addOnly ? "" : `<nav class="settings-nav" aria-label="设置分组导航">
    <div class="settings-rail-group">通用</div>
    <button class="settings-nav-btn active" aria-current="true" type="button" data-settings-jump="settings-sec-general">${icon("sliders")}<span class="label">常规与发送</span></button>
    <button class="settings-nav-btn" type="button" data-settings-jump="settings-sec-notify">${icon("bell")}<span class="label">通知与免打扰</span></button>
    <div class="settings-rail-group">邮箱账户</div>
    <button class="settings-nav-btn" type="button" data-settings-jump="settings-sec-accounts">${icon("mail")}<span class="label">全部账户 (${S.accounts.length})</span></button>
    ${accountNavLinks ? `<div class="settings-nav-accounts">${accountNavLinks}</div>` : ""}
    <div class="settings-rail-foot">
      <button class="settings-nav-btn settings-rail-add" type="button" data-settings-jump="settings-sec-add">${icon("plus")}<span class="label">添加邮箱</span></button>
    </div>
  </nav>`;
  const settingsBodyHtml = `<div class="settings-body">
      ${addOnly ? "" : `${prefsForm()}<div class="settings-accounts-head" id="settings-sec-accounts"><div class="form-title">邮箱账户</div>${canReorder ? '<span class="settings-accounts-hint">拖动调整顺序</span>' : ""}</div><div class="settings-account-list" data-settings-account-list>${rows}</div><span class="sr-only account-order-live" role="status" aria-live="polite"></span><div class="form-title" id="settings-sec-add">添加邮箱</div>`}
      <div id="acct-form-wrap">${accountForm()}</div>
    </div>`;
  $("#overlay").innerHTML = `<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="settings-title"><div class="sheet settings-sheet${addOnly ? " settings-sheet--add" : ""}">
    <div class="sheet-head"><h3 id="settings-title">${addOnly ? "添加邮箱" : "设置"}</h3><button class="icon-btn" type="button" data-action="overlay-close" aria-label="关闭设置" title="关闭设置">${icon("x")}</button></div>
    <div class="settings-unsaved-confirm" role="alert" hidden><span class="settings-unsaved-text">有尚未保存的账户设置修改，确定放弃修改并关闭？</span><div class="settings-unsaved-actions"><button class="secondary" type="button" data-action="settings-stay">留在设置</button><button class="danger" type="button" data-action="settings-discard-close">放弃并关闭</button></div></div>
    ${addOnly ? settingsBodyHtml : `<div class="settings-layout">${settingsNav}${settingsBodyHtml}</div>`}
    </div></div>`;
  renderAutoDownloadStatus();
  renderBulkDownloadStatus();
  renderSettingsAccounts();
  const acctFormEl = $("#overlay #acct-form");
  if (acctFormEl) probeAccountFormProxy(acctFormEl);
  if (!addOnly) {
    const overlayEl = $("#overlay");
    syncSettingsNavActive(overlayEl, "settings-sec-general");
    const settingsBody = overlayEl?.querySelector?.(".settings-body");
    if (settingsBody && typeof settingsBody.addEventListener === "function") {
      let navRaf = 0;
      settingsBody.addEventListener("scroll", () => {
        if (navRaf) return;
        const run = () => { navRaf = 0; syncSettingsNavActive(overlayEl); };
        navRaf = typeof requestAnimationFrame === "function" ? requestAnimationFrame(run) : setTimeout(run, 16);
      }, { passive: true });
    }
    for (const a of S.accounts) {
      if (S.settingsExpanded.get(a.id) && !a.proxy?.enabled && S.live[a.id]?.state === "offline") {
        refreshRepairProxySuggestion(a.id);
      }
    }
    loadBodyCacheStatus();
    for (const a of S.accounts) if (!Array.isArray(S.folders[a.id])) loadNotifyFolders(a.id);
  }
}

function escapeCssIdent(value) {
  const s = String(value ?? "");
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(s);
  return s.replace(/([^\w-])/g, "\\$1");
}

function findSettingsSectionById(overlay, id) {
  if (!overlay?.querySelector || !id) return null;
  const escaped = escapeCssIdent(id);
  try {
    const found = overlay.querySelector(`#${escaped}`);
    if (found) return found;
  } catch {}
  if (escaped !== id) {
    try { return overlay.querySelector(`#${id}`) || null; } catch {}
  }
  return null;
}

function syncSettingsNavActive(overlay, explicitId = null) {
  if (!overlay) return;
  const btns = [...(overlay.querySelectorAll?.(".settings-nav-btn[data-settings-jump]") || [])];
  if (!btns.length) return;
  let targetId = explicitId;
  if (!targetId) {
    const body = overlay.querySelector?.(".settings-body");
    targetId = btns[0].dataset.settingsJump;
    if (body && (body.scrollTop || 0) > 4) {
      if (body.scrollHeight > 0 && body.clientHeight > 0 && body.scrollTop + body.clientHeight >= body.scrollHeight - 8) {
        targetId = btns[btns.length - 1].dataset.settingsJump;
      } else if (typeof body.getBoundingClientRect === "function") {
        const threshold = body.getBoundingClientRect().top + 28;
        for (const b of btns) {
          const sec = findSettingsSectionById(overlay, b.dataset.settingsJump);
          if (sec && typeof sec.getBoundingClientRect === "function" && sec.getBoundingClientRect().top <= threshold) {
            targetId = b.dataset.settingsJump;
          }
        }
      }
    }
  }
  for (const b of btns) {
    const on = b.dataset.settingsJump === targetId;
    b.classList?.toggle("active", on);
    if (on) b.setAttribute?.("aria-current", "true");
    else b.removeAttribute?.("aria-current");
  }
}

// ---------------------------------------------------------------------------
// 邮箱账户排序（Pointer Events 拖拽 + 键盘方向键，原地重排 DOM 并串行落盘）
// ---------------------------------------------------------------------------
let accountDrag = null, accountDragRaf = 0, accountDragClickUntil = 0;

function accountDragAriaLabel(email, index, total) {
  return `调整 ${email} 的顺序，当前第 ${index + 1} / ${total} 位，拖动或按方向键及 Home/End 移动`;
}

function sameAccountOrderCompat(a, b) {
  if (window.MailBeaconAccountOrder?.sameOrder) return window.MailBeaconAccountOrder.sameOrder(a, b);
  return Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((id, i) => id === b[i]);
}

function reorderAccountsCompat(accounts, orderedIds) {
  if (window.MailBeaconAccountOrder?.reorder) return window.MailBeaconAccountOrder.reorder(accounts, orderedIds);
  if (!Array.isArray(accounts) || !Array.isArray(orderedIds) || accounts.length !== orderedIds.length) return null;
  const byId = new Map(accounts.map((a) => [a.id, a]));
  const seen = new Set(), next = [];
  let changed = false;
  for (let i = 0; i < orderedIds.length; i++) {
    const id = orderedIds[i];
    if (seen.has(id) || !byId.has(id)) return null;
    seen.add(id);
    const item = byId.get(id);
    if (accounts[i] !== item) changed = true;
    next.push(item);
  }
  return { changed, accounts: next, ids: next.map((a) => a.id) };
}

function projectAccountOrderCompat(accounts, preferredIds) {
  if (window.MailBeaconAccountOrder?.projectOrder) return window.MailBeaconAccountOrder.projectOrder(accounts, preferredIds);
  if (!Array.isArray(accounts) || !Array.isArray(preferredIds)) return null;
  const byId = new Map(accounts.map((a) => [a.id, a]));
  const used = new Set(), next = [];
  for (const id of preferredIds) {
    if (used.has(id) || !byId.has(id)) continue;
    used.add(id);
    next.push(byId.get(id));
  }
  for (const item of accounts) if (!used.has(item.id)) { used.add(item.id); next.push(item); }
  const changed = next.some((item, i) => accounts[i] !== item);
  return { changed, accounts: next, ids: next.map((a) => a.id) };
}

function moveAccountToCompat(accounts, accountId, targetIndex) {
  if (window.MailBeaconAccountOrder?.moveTo) return window.MailBeaconAccountOrder.moveTo(accounts, accountId, targetIndex);
  const from = accounts.findIndex((a) => a.id === accountId);
  if (from < 0 || accounts.length < 2) return { changed: false, index: from, ids: accounts.map((a) => a.id), accounts: [...accounts] };
  const to = Math.max(0, Math.min(accounts.length - 1, targetIndex));
  if (to === from) return { changed: false, index: from, ids: accounts.map((a) => a.id), accounts: [...accounts] };
  const next = [...accounts];
  const [moved] = next.splice(from, 1);
  next.splice(to, 0, moved);
  return { changed: true, index: to, ids: next.map((a) => a.id), accounts: next };
}

function targetIndexForAccountPointer(pointerY, rects, draggedIndex) {
  if (window.MailBeaconAccountOrder?.targetIndexForPointer) {
    return window.MailBeaconAccountOrder.targetIndexForPointer(pointerY, rects, draggedIndex);
  }
  let target = 0;
  for (let i = 0; i < rects.length; i++) {
    if (i === draggedIndex) continue;
    if (pointerY > rects[i].top + rects[i].height / 2) target++;
  }
  return target;
}

function accountDragEdgeVelocity(y, top, bottom) {
  if (window.MailBeaconAccountOrder?.edgeVelocity) return window.MailBeaconAccountOrder.edgeVelocity(y, top, bottom);
  if (y < top + 48) return -Math.ceil(Math.min(1, (top + 48 - y) / 48) * 14);
  if (y > bottom - 48) return Math.ceil(Math.min(1, (y - (bottom - 48)) / 48) * 14);
  return 0;
}

function announceAccountOrder(message) {
  if (!message) return;
  const live = $("#overlay .account-order-live");
  if (!live) return;
  // 连续播报相同文案时补零宽空格，确保读屏软件重新播报。
  live.textContent = live.textContent === message ? `${message}​` : message;
}

function syncSettingsAccountDomOrder(ids, listEl = null) {
  const list = listEl || $("#overlay .settings-account-list");
  if (!list || typeof list.querySelectorAll !== "function") return;
  const existing = [...list.querySelectorAll(".settings-account")];
  if (existing.length < 2) return;
  const byId = new Map(existing.map((el) => [el.dataset.settingsAccount, el]));
  const ordered = ids.map((id) => byId.get(id)).filter(Boolean);
  for (const el of existing) if (!ordered.includes(el)) ordered.push(el);
  for (let i = 0; i < ordered.length; i++) {
    const current = list.children?.[i] || null;
    if (current !== ordered[i]) list.insertBefore(ordered[i], current);
    const id = ordered[i].dataset?.settingsAccount;
    const handle = ordered[i].querySelector?.(".account-drag-handle");
    const acct = id && account(id);
    if (handle?.setAttribute && acct) {
      handle.setAttribute("aria-label", accountDragAriaLabel(acct.email, i, ordered.length));
    }
  }
  const navAccounts = $("#overlay .settings-nav-accounts");
  if (navAccounts && typeof navAccounts.querySelectorAll === "function") {
    const navItems = [...navAccounts.querySelectorAll(".settings-nav-account")];
    if (navItems.length >= 2) {
      const navById = new Map(navItems.map((el) => [el.dataset?.settingsJumpAccount, el]));
      const navOrdered = ids.map((id) => navById.get(id)).filter(Boolean);
      for (const el of navItems) if (!navOrdered.includes(el)) navOrdered.push(el);
      for (let i = 0; i < navOrdered.length; i++) {
        const cur = navAccounts.children?.[i] || null;
        if (cur !== navOrdered[i]) navAccounts.insertBefore(navOrdered[i], cur);
      }
    }
  }
}

function syncOpenAccountSelectors() {
  const composeSheet = activeCompose();
  if (composeSheet) {
    const fromSel = $("#c-from", composeSheet);
    if (fromSel) {
      const keepVal = fromSel.value;
      fromSel.innerHTML = S.accounts.map((acc) => composeFromOptionHtml(acc, acc.id === keepVal)).join("");
      if (keepVal && S.accounts.some((acc) => acc.id === keepVal)) fromSel.value = keepVal;
      window.MailBeaconDropdown?.refresh(fromSel);
    }
  }
  const attachSel = $('#list [data-center-filter="account"]');
  if (attachSel) {
    const keepVal = attachSel.value;
    const scopedAccounts = S.acct === "all" ? S.accounts : S.accounts.filter((a) => a.id === S.acct);
    const imapAccounts = scopedAccounts.filter((a) => a.receiveProtocol !== "pop3");
    attachSel.innerHTML = `<option value="">全部当前账户</option>${imapAccounts.map((a) => `<option value="${esc(a.id)}"${a.id === keepVal ? " selected" : ""}>${esc(accountOptionLabel(a))}</option>`).join("")}`;
    attachSel.value = keepVal && imapAccounts.some((a) => a.id === keepVal) ? keepVal : "";
    window.MailBeaconDropdown?.refresh(attachSel);
  }
}

function applyAccountOrderLocally(ids, { announce = "" } = {}) {
  const result = reorderAccountsCompat(S.accounts, ids);
  if (!result) return false;
  const focusedHandleId = document.activeElement?.closest?.(".account-drag-handle")?.dataset?.accountDrag || null;
  S.accounts = result.accounts;
  syncSettingsAccountDomOrder(result.ids);
  if (focusedHandleId) {
    const handle = [...($("#overlay .settings-account-list")?.querySelectorAll(".account-drag-handle") || [])]
      .find((el) => el.dataset.accountDrag === focusedHandleId);
    handle?.focus?.({ preventScroll: true });
  }
  syncOpenAccountSelectors();
  renderSidebar();
  announceAccountOrder(announce);
  return result.changed;
}

async function commitAccountOrder(nextIds, { announce = "" } = {}) {
  if (S.accountListMutating > 0) return false;
  const previousIds = S.accounts.map((a) => a.id);
  const preview = reorderAccountsCompat(S.accounts, nextIds);
  if (!preview || !preview.changed) return false;
  if (!S.accountOrderCommitted) S.accountOrderCommitted = previousIds;
  applyAccountOrderLocally(preview.ids, { announce });
  const seq = ++S.accountOrderSeq;
  let ok = false;
  const run = S.accountOrderQueue.then(async () => {
    let error = null;
    let committed = null;
    try {
      committed = await invoke("reorder_accounts", { accountIds: preview.ids });
      const nextCommitted = Array.isArray(committed) ? [...committed] : [...preview.ids];
      if (reorderAccountsCompat(S.accounts, nextCommitted)) {
        S.accountOrderCommitted = nextCommitted;
      }
      ok = true;
    } catch (e) {
      error = e;
    }
    if (seq !== S.accountOrderSeq) return;
    if (error !== null) {
      finishAccountDrag(true);
      const projected = projectAccountOrderCompat(S.accounts, S.accountOrderCommitted);
      if (projected) {
        applyAccountOrderLocally(projected.ids, { announce: "保存账户顺序失败，已恢复原顺序" });
      } else {
        syncSettingsAccountDomOrder(S.accounts.map((a) => a.id));
        announceAccountOrder("保存账户顺序失败，已恢复原顺序");
      }
      fail(error);
      return;
    }
    if (Array.isArray(committed)) {
      const reconciled = reorderAccountsCompat(S.accounts, committed);
      if (reconciled?.changed) applyAccountOrderLocally(reconciled.ids);
    }
  });
  S.accountOrderQueue = run;
  await run;
  return ok;
}

function positionAccountDragGhost(drag) {
  if (!drag.ghost) return;
  const ghostHeight = drag.ghost.offsetHeight || drag.rowHeight || 60;
  const viewH = typeof window !== "undefined" && Number.isFinite(window.innerHeight) ? window.innerHeight : 900;
  const top = Math.max(8, Math.min(viewH - ghostHeight - 8, drag.y - drag.offsetY));
  drag.ghost.style.top = `${top}px`;
}

function updateAccountDragPosition(drag) {
  if (!drag.list.isConnected || !drag.section.isConnected) return finishAccountDrag(true);
  const items = [...drag.list.querySelectorAll(".settings-account")];
  const draggedIndex = items.indexOf(drag.section);
  if (draggedIndex < 0) return;
  const rects = items.map((el) => el.getBoundingClientRect());
  const target = targetIndexForAccountPointer(drag.y, rects, draggedIndex);
  if (target === draggedIndex) return;
  const others = items.filter((el) => el !== drag.section);
  drag.list.insertBefore(drag.section, others[target] || null);
}

function tickAccountDrag() {
  accountDragRaf = 0;
  const drag = accountDrag;
  if (!drag?.dragging) return;
  if (!drag.list.isConnected || !drag.section.isConnected) return finishAccountDrag(true);
  if (drag.scrollBox) {
    const rect = drag.scrollBox.getBoundingClientRect();
    const velocity = accountDragEdgeVelocity(drag.y, rect.top, rect.bottom);
    if (velocity) {
      const maxScroll = Math.max(0, drag.scrollBox.scrollHeight - drag.scrollBox.clientHeight);
      const nextTop = Math.max(0, Math.min(maxScroll, drag.scrollBox.scrollTop + velocity));
      if (nextTop !== drag.scrollBox.scrollTop) {
        drag.scrollBox.scrollTop = nextTop;
        updateAccountDragPosition(drag);
      }
    }
  }
  if (accountDrag === drag) accountDragRaf = requestAnimationFrame(tickAccountDrag);
}

function createAccountDragGhost(drag) {
  if (typeof document.createElement !== "function" || !document.body?.append || typeof drag.row.cloneNode !== "function") {
    return null;
  }
  const ghost = document.createElement("div");
  ghost.className = "account-drag-ghost";
  ghost.setAttribute("aria-hidden", "true");
  const clone = drag.row.cloneNode(true);
  clone.querySelectorAll?.("[id]").forEach((el) => el.removeAttribute("id"));
  clone.querySelectorAll?.("button").forEach((el) => { el.tabIndex = -1; });
  // 浮层自带左右 10px 内边距 + 1px 边框，向外补偿 11px 以保持内部行宽与水平对齐一致。
  const viewW = typeof window !== "undefined" && Number.isFinite(window.innerWidth) ? window.innerWidth : 1320;
  const padInset = 11;
  const left = Math.max(8, drag.left - padInset);
  const width = Math.min(Math.max(120, viewW - left - 8), drag.width + padInset * 2);
  ghost.style.left = `${left}px`;
  ghost.style.width = `${width}px`;
  ghost.append(clone);
  document.body.append(ghost);
  return ghost;
}

function startAccountDrag(e) {
  accountDragClickUntil = 0;
  if (e.button !== 0 || e.isPrimary === false || S.accounts.length < 2 || S.accountListMutating > 0) return;
  if (e.target?.closest?.("[data-remove], .settings-account-details, input, textarea, select, a")) return;
  const handle = e.target?.closest?.(".account-drag-handle");
  if (e.pointerType === "touch" && !handle) return;
  const row = e.target?.closest?.(".acct-row");
  const section = row?.closest?.(".settings-account");
  const list = section?.closest?.(".settings-account-list");
  if (!row || !section || !list) return;
  const startOrder = [...list.querySelectorAll(".settings-account")].map((el) => el.dataset.settingsAccount).filter(Boolean);
  if (startOrder.length < 2) return;
  finishAccountDrag(true);
  const rect = typeof row.getBoundingClientRect === "function"
    ? row.getBoundingClientRect()
    : { top: e.clientY, left: 0, width: 480, height: 60 };
  accountDrag = {
    list,
    scrollBox: list.closest?.(".settings-body") || null,
    section,
    row,
    accountId: section.dataset.settingsAccount,
    startOrder,
    pointerId: e.pointerId,
    startX: e.clientX,
    startY: e.clientY,
    y: e.clientY,
    offsetY: e.clientY - rect.top,
    left: rect.left,
    width: rect.width,
    rowHeight: rect.height || 60,
    dragging: false,
    ghost: null,
  };
}

function moveAccountDrag(e) {
  const drag = accountDrag;
  if (!drag || drag.pointerId !== e.pointerId) return;
  if (!drag.list.isConnected || !drag.section.isConnected) return finishAccountDrag(true);
  drag.y = e.clientY;
  if (!drag.dragging) {
    if (Math.hypot(e.clientX - drag.startX, e.clientY - drag.startY) < 5) return;
    drag.dragging = true;
    drag.list.classList.add("is-reordering");
    drag.section.classList.add("is-drag-placeholder");
    drag.ghost = createAccountDragGhost(drag);
    try { drag.list.setPointerCapture?.(drag.pointerId); } catch {}
    if (typeof requestAnimationFrame === "function") accountDragRaf = requestAnimationFrame(tickAccountDrag);
  }
  e.preventDefault?.();
  positionAccountDragGhost(drag);
  updateAccountDragPosition(drag);
}

function finishAccountDrag(cancel = false) {
  const drag = accountDrag;
  if (!drag) return;
  accountDrag = null; // releasePointerCapture 可能同步触发 lostpointercapture
  if (accountDragRaf && typeof cancelAnimationFrame === "function") cancelAnimationFrame(accountDragRaf);
  accountDragRaf = 0;
  drag.ghost?.remove?.();
  drag.list.classList?.remove("is-reordering");
  drag.section.classList?.remove("is-drag-placeholder");
  if (drag.dragging) {
    accountDragClickUntil = Date.now() + 250;
    try { drag.list.releasePointerCapture?.(drag.pointerId); } catch {}
    if (cancel) {
      syncSettingsAccountDomOrder(S.accounts.map((a) => a.id), drag.list);
      return;
    }
    const finalIds = [...drag.list.querySelectorAll(".settings-account")]
      .map((el) => el.dataset.settingsAccount)
      .filter(Boolean);
    if (!sameAccountOrderCompat(S.accounts.map((a) => a.id), finalIds)) {
      const moved = account(drag.accountId);
      const pos = finalIds.indexOf(drag.accountId) + 1;
      const announce = moved && pos > 0 ? `已将 ${moved.email} 移至第 ${pos} 位` : "已调整账户顺序";
      commitAccountOrder(finalIds, { announce });
    }
  }
}

function suppressAccountDragClick(e) {
  if (!accountDragClickUntil) return false;
  const onListOrScrim = !!e.target?.closest?.(".settings-account-list") || !!e.target?.classList?.contains?.("scrim");
  const suppressed = Date.now() <= accountDragClickUntil && e.detail !== 0 && onListOrScrim;
  accountDragClickUntil = 0;
  if (suppressed) { e.preventDefault(); e.stopPropagation(); }
  return suppressed;
}

function moveAccountByKeyboard(handle, key) {
  const accountId = handle?.dataset?.accountDrag;
  if (!accountId || S.accounts.length < 2 || S.accountListMutating > 0) return false;
  if (accountDrag?.dragging) finishAccountDrag(true);
  const from = S.accounts.findIndex((a) => a.id === accountId);
  if (from < 0) return false;
  const target = key === "ArrowUp" ? from - 1
    : key === "ArrowDown" ? from + 1
    : key === "Home" ? 0
    : key === "End" ? S.accounts.length - 1
    : from;
  const moved = moveAccountToCompat(S.accounts, accountId, target);
  if (!moved.changed) return true;
  const acct = account(accountId);
  commitAccountOrder(moved.ids, {
    announce: acct ? `已将 ${acct.email} 移至第 ${moved.index + 1} 位` : "已调整账户顺序",
  });
  handle.focus?.({ preventScroll: true });
  handle.scrollIntoView?.({ block: "nearest" });
  return true;
}

// ---------------------------------------------------------------------------
// 通知、托盘、开机启动
// ---------------------------------------------------------------------------
// 画界面用：还在保存中的改动优先，免得重画时把刚勾的选项抹掉
const currentPrefs = () => S.prefsWanted || S.prefs || { autostart: false, tray: true, notify: true, notifyContent: "full", dnd: false, dndStart: "22:00", dndEnd: "08:00", mutedAccounts: [], notifyFolders: {} };
const checked = (on) => (on ? " checked" : "");

function prefsForm() {
  const p = currentPrefs();
  return `<form class="prefs-form" aria-label="应用设置">
      <section class="send-prefs" id="settings-sec-general" aria-labelledby="sending-prefs-title">
        <div class="form-title" id="sending-prefs-title">邮件发送</div>
        <div class="prefs-row"><label for="undo-send-seconds">发送缓冲时间</label><select id="undo-send-seconds" name="undoSendSeconds" aria-describedby="send-buffer-hint">${[0,5,10,20,30].map(n=>`<option value="${n}"${(p.undoSendSeconds??10)===n?' selected':''}>${n?`${n} 秒${n===10?'（默认）':''}`:'关闭（立即发送）'}</option>`).join('')}</select></div>
        <p class="hint" id="send-buffer-hint">缓冲期间可撤销。修改后自动保存，仅影响之后新发送的邮件；已排队和定时邮件不变。</p>
      </section>
      <div class="form-title" id="settings-sec-notify">通知与常规</div>
      <label class="prefs-toggle"><input type="checkbox" name="notify"${checked(p.notify)}>新邮件弹出系统通知</label>
      <div class="prefs-row"><label for="prefs-content">通知内容</label>
        <select class="auto-download-filter" id="prefs-content" name="notifyContent"${p.notify ? "" : " disabled"}>
          ${window.MailBeaconPrefs.CONTENT.map((c) => `<option value="${c.key}"${p.notifyContent === c.key ? " selected" : ""}>${c.label}</option>`).join("")}
        </select></div>
      <label class="prefs-toggle"><input type="checkbox" name="dnd"${checked(p.dnd)}${p.notify ? "" : " disabled"}>免打扰时段</label>
      <div class="prefs-row prefs-times"><input type="time" name="dndStart" value="${esc(p.dndStart)}"${p.dnd && p.notify ? "" : " disabled"} aria-label="免打扰开始时间"><span>至</span><input type="time" name="dndEnd" value="${esc(p.dndEnd)}"${p.dnd && p.notify ? "" : " disabled"} aria-label="免打扰结束时间"></div>
      <p class="hint">免打扰期间照常收信，只是不弹通知；结束时间早于开始时间表示跨过午夜。窗口在前台时不弹通知。</p>
      <label class="prefs-toggle"><input type="checkbox" name="tray"${checked(p.tray)}>显示托盘图标（关闭窗口后继续在后台收信）</label>
      <label class="prefs-toggle"><input type="checkbox" name="autostart"${checked(p.autostart)}>开机自动启动（在后台运行）</label>
      <p class="prefs-status" role="status" hidden></p>
    </form>`;
}

function accountNotifySection(a) {
  const p = currentPrefs();
  const muted = (p.mutedAccounts || []).includes(a.id);
  const chosen = new Set(p.notifyFolders?.[a.id] || []);
  const loaded = Array.isArray(S.folders[a.id]);
  const failed = !loaded && S.folderErrors.get(a.id);
  const folders = window.MailBeaconPrefs.notifiableFolders(S.folders[a.id]);
  const hintId = `notify-hint-${esc(a.id)}`;
  const list = failed ? `<p class="hint err">读取文件夹失败：${esc(failed)} <button class="link" type="button" data-action="retry-notify-folders">重试</button></p>`
    : !loaded ? `<p class="hint">正在读取文件夹…</p>`
    : folders.length ? `<fieldset class="notify-folders"><legend class="hint">收件箱之外，这些文件夹有新邮件也提醒（例如被规则移走的邮件）：</legend>${folders.map((f) => `<label><input type="checkbox" name="notifyFolder" value="${esc(f.path)}"${checked(chosen.has(f.path))}${muted || !p.notify ? " disabled" : ""}>${esc(f.name || f.path)}</label>`).join("")}</fieldset>`
    : `<p class="hint">没有可以单独提醒的文件夹。</p>`;
  return `<section class="account-notify settings-section" data-notify-account="${esc(a.id)}">
    <label class="prefs-toggle"><input type="checkbox" name="accountNotify" aria-describedby="${hintId}"${checked(!muted)}${p.notify ? "" : " disabled"}>此账号新邮件提醒</label>
    <p class="hint account-notify-hint" id="${hintId}">${esc(window.MailBeaconPrefs.accountNotifyHint(p, a.id))}</p>
    ${list}
  </section>`;
}

/** 设置开着时，只重画这个账号的提醒设置（文件夹列表读到了或读取失败）。 */
function redrawNotifySection(accountId) {
  const a = account(accountId);
  const el = [...($("#overlay")?.querySelectorAll("[data-notify-account]") || [])].find((x) => x.dataset.notifyAccount === accountId);
  if (!a || !el) return;
  // 重画会换掉节点，焦点在里面时放回同名的控件上
  const focused = el.contains?.(document.activeElement) ? document.activeElement : null;
  const name = focused?.name, value = focused?.value;
  el.outerHTML = accountNotifySection(a);
  if (focused) {
    const fresh = [...$("#overlay").querySelectorAll("[data-notify-account]")].find((x) => x.dataset.notifyAccount === accountId);
    [...(fresh?.querySelectorAll(`[name="${name}"]`) || [])].find((x) => x.value === value)?.focus();
  }
}

/** 设置里要列出每个账号的文件夹；还没读到的现在读。读到后 loadFolders 会重画那一块。 */
function loadNotifyFolders(accountId) {
  S.folderErrors.delete(accountId);
  return Promise.resolve(loadFolders(accountId, { report: true })).then(() => redrawNotifySection(accountId), (e) => {
    // 同时有别的读取成功了就不报错
    if (Array.isArray(S.folders[accountId])) return;
    S.folderErrors.set(accountId, String(e));
    redrawNotifySection(accountId);
  });
}

function forgetAccountPrefs(id) {
  if (S.prefs) S.prefs = window.MailBeaconPrefs.forgetAccount(S.prefs, id);
  if (S.prefsWanted) S.prefsWanted = window.MailBeaconPrefs.forgetAccount(S.prefsWanted, id);
}

/** 读出发生变化的那块设置（常规表单或某个账号）。 */
function prefsControls(target) {
  const within = (sel) => { const el = target.closest?.(sel); return el?.matches?.(sel) ? el : null; };
  const form = within(".prefs-form");
  if (form) {
    const f = (name) => form.querySelector(`[name="${name}"]`);
    return { notify: f("notify").checked, notifyContent: f("notifyContent").value, dnd: f("dnd").checked, dndStart: f("dndStart").value, dndEnd: f("dndEnd").value, tray: f("tray").checked, autostart: f("autostart").checked, undoSendSeconds: Number(f("undoSendSeconds")?.value ?? 10) };
  }
  const section = within("[data-notify-account]");
  if (!section) return null;
  const list = section.querySelector(".notify-folders");
  return { accounts: { [section.dataset.notifyAccount]: {
    notify: section.querySelector('[name="accountNotify"]').checked,
    folders: list ? [...list.querySelectorAll('[name="notifyFolder"]')].filter((c) => c.checked).map((c) => c.value) : null,
  } } };
}

function setPrefsStatus(text, isErr = false) {
  const el = $("#overlay .prefs-status");
  if (!el) return isErr && toast(text, true);
  el.hidden = !text;
  el.textContent = text;
  el.classList.toggle("err", isErr);
}

/** 把界面上的勾选状态、可用状态和提示改成 S.prefs（保存失败时回滚）。 */
function syncPrefsForm() {
  const overlay = $("#overlay");
  const form = overlay?.querySelector?.(".prefs-form");
  const p = currentPrefs();
  if (form) {
    const f = (name) => form.querySelector(`[name="${name}"]`);
    for (const k of ["notify", "dnd", "tray", "autostart"]) f(k).checked = !!p[k];
    if (f("undoSendSeconds")) f("undoSendSeconds").value = p.undoSendSeconds ?? 10;
    if (f("undoSendSeconds")) window.MailBeaconDropdown?.refresh(f("undoSendSeconds"));
    f("notifyContent").value = p.notifyContent;
    f("dndStart").value = p.dndStart;
    f("dndEnd").value = p.dndEnd;
    f("notifyContent").disabled = f("dnd").disabled = !p.notify;
    f("dndStart").disabled = f("dndEnd").disabled = !(p.notify && p.dnd);
    window.MailBeaconDropdown?.refresh(f("notifyContent"));
  }
  for (const section of overlay?.querySelectorAll("[data-notify-account]") || []) {
    const id = section.dataset.notifyAccount, muted = (p.mutedAccounts || []).includes(id);
    const chosen = new Set(p.notifyFolders?.[id] || []);
    const toggle = section.querySelector('[name="accountNotify"]');
    toggle.checked = !muted;
    toggle.disabled = !p.notify;
    for (const c of section.querySelectorAll('[name="notifyFolder"]')) {
      c.checked = chosen.has(c.value);
      c.disabled = muted || !p.notify;
    }
    section.querySelector(".account-notify-hint").textContent = window.MailBeaconPrefs.accountNotifyHint(p, id);
  }
}

/**
 * 保存一处改动。保存按顺序一个接一个发出，每次都带上之前还在保存中的改动，
 * 所以快速连点不同的选项不会互相覆盖；最后一次保存的结果决定界面显示。
 */
function savePrefs(changes) {
  const saving = savePrefsChange(changes);
  S.prefsPendingSave = saving;
  return saving;
}

async function loadPrefsOnce() {
  if (S.prefs) return S.prefs;
  if (!S.prefsLoading) S.prefsLoading = invoke("get_prefs").then(stored => {
    if (!stored) throw new Error("设置尚未读取，请稍后重试");
    if (!S.prefs) S.prefs = stored;
    return S.prefs;
  });
  const loading = S.prefsLoading;
  try { return await loading; }
  finally { if (S.prefsLoading === loading) S.prefsLoading = null; }
}

async function confirmedSendBufferSeconds() {
  for (;;) {
    const saving = S.prefsPendingSave;
    await saving;
    if (saving !== S.prefsPendingSave) continue;
    await loadPrefsOnce();
    if (saving !== S.prefsPendingSave) continue;
    if (!S.prefs) throw new Error("设置尚未读取，请稍后重试");
    return S.prefs.undoSendSeconds ?? 10;
  }
}

async function savePrefsChange(changes) {
  const seq = ++S.prefsSeq;
  setPrefsStatus("正在保存…");
  if (!S.prefs) {
    // 设置还没读到：先读，免得用默认值覆盖已保存的静音和文件夹选择
    try {
      await loadPrefsOnce();
    } catch (e) {
      if (seq === S.prefsSeq) setPrefsStatus(`设置还没读取成功：${e}`, true);
      return;
    }
  }
  const next = window.MailBeaconPrefs.fromControls(S.prefsWanted || S.prefs, changes);
  S.prefsWanted = next;
  let error = null;
  const run = S.prefsQueue.then(async () => {
    try {
      S.prefs = await invoke("save_prefs", { prefs: next });
    } catch (e) {
      error = e;
    }
  });
  S.prefsQueue = run;
  await run;
  if (seq !== S.prefsSeq) return;
  S.prefsWanted = null;
  setPrefsStatus(error === null ? "已保存" : String(error), error !== null);
  syncPrefsForm();
}

// ---------------------------------------------------------------------------
// 收信规则
// ---------------------------------------------------------------------------
const R = () => window.MailBeaconRules;
/** POP3 只有收件箱，规则移不了也标不了服务器上的状态。 */
const rulesAccounts = () => S.accounts.filter((a) => a.receiveProtocol !== "pop3");
const accountOptions = (selected) => rulesAccounts().map((a) => `<option value="${esc(a.id)}"${a.id === selected ? " selected" : ""}>${esc(accountOptionLabel(a))}</option>`).join("");

async function openRules({ draft = null } = {}) {
  setDrawerOpen(false);
  hideReaderHint({ immediate: true });
  S.rulesUi = { editing: draft ? { rule: draft, index: null } : null, saving: false };
  $("#overlay").innerHTML = `<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="rules-title"><div class="sheet rules-sheet">
    <div class="sheet-head"><h3 id="rules-title">收信规则</h3><button class="icon-btn" data-action="overlay-close" aria-label="关闭">${icon("x")}</button></div>
    <div class="rules-body"></div></div></div>`;
  renderRules();
  try {
    S.rules = await invoke("get_rules");
  } catch (e) {
    fail(e);
  }
  if (!S.rulesUi) return;
  renderRules();
  if (draft) {
    loadRuleFolders(draft.accountId);
    $("#overlay #rule-name")?.focus();
  } else {
    $("#overlay .rules-body")?.querySelector("button:not(:disabled)")?.focus();
  }
}

/** 编辑器要列出账号的文件夹；还没读到的现在读，读到后补上默认的目标文件夹。 */
function loadRuleFolders(accountId) {
  if (Array.isArray(S.folders[accountId])) return;
  if (S.rulesUi) S.rulesUi.folderError = null;
  const rule = () => S.rulesUi?.editing?.rule;
  Promise.resolve(loadFolders(accountId, { report: true })).then(() => {
    const r = rule();
    if (!r || r.accountId !== accountId) return;
    if (r.actions.moveTo === "") r.actions.moveTo = R().defaultTarget(S.folders[accountId]);
    renderRules();
  }, (e) => {
    if (rule()?.accountId !== accountId || Array.isArray(S.folders[accountId])) return;
    S.rulesUi.folderError = String(e);
    renderRules();
  });
}

function renderRules() {
  const body = $("#overlay")?.querySelector(".rules-body");
  if (!body || !S.rulesUi) return;
  body.innerHTML = S.rulesUi.editing ? ruleEditor(S.rulesUi.editing.rule) : rulesList();
  // 列表重画后把焦点放回刚操作的那条规则（排序后它换了位置）
  const want = S.rulesUi.focus;
  if (want && !S.rulesUi.editing && !S.rulesUi.saving) {
    S.rulesUi.focus = null;
    const row = [...body.querySelectorAll("[data-rule-id]")].find((r) => r.dataset.ruleId === want.id);
    const pick = (sel) => { const el = row?.querySelector(sel); return el && !el.disabled ? el : null; };
    const other = { "rule-up": "rule-down", "rule-down": "rule-up" }[want.action];
    (pick(`[data-action="${want.action}"]`) || (other && pick(`[data-action="${other}"]`)) || pick("[data-rule-toggle]")
      || body.querySelector('[data-action="rule-new"]'))?.focus();
  }
}

function rulesList() {
  const busy = S.rulesUi.saving ? " disabled" : "";
  const accounts = rulesAccounts();
  const rows = S.rules.map((r, i) => `<li class="rule-row${r.enabled ? "" : " off"}" data-rule-index="${i}" data-rule-id="${esc(r.id)}">
      <input type="checkbox" data-rule-toggle${r.enabled ? " checked" : ""}${busy} aria-label="启用「${esc(r.name)}」">
      <div class="meta"><div class="n">${esc(r.name)}</div><div class="s">${esc(account(r.accountId)?.email || "")} · ${esc(R().describe(r, S.folders[r.accountId]))}</div></div>
      <button class="icon-btn" data-action="rule-up" aria-label="上移「${esc(r.name)}」"${i === 0 ? " disabled" : busy}>${icon("up")}</button>
      <button class="icon-btn" data-action="rule-down" aria-label="下移「${esc(r.name)}」"${i === S.rules.length - 1 ? " disabled" : busy}>${icon("down")}</button>
      <button class="secondary" data-action="rule-edit"${busy}>编辑</button>
      <button class="danger-link" data-action="rule-delete"${busy}>删除</button>
    </li>`).join("");
  return `<p class="hint">收件箱来了新邮件时，按从上到下的顺序检查每条规则，命中的都会执行（移动以第一条为准）。MailBeacon 运行时生效，关闭期间到达的邮件可以用「对收件箱最近 500 封执行」补上；从别的文件夹移回收件箱的邮件不会再被移走。POP3 账号不支持。自动下载开启后，新到收件箱且符合下载过滤条件的邮件，被规则移到其他文件夹后仍会保存完整 .eml（含附件）。</p>
    <div class="rules-toolbar"><button class="primary" data-action="rule-new"${accounts.length ? busy : " disabled"}>新建规则</button>
      ${accounts.length ? `<span class="rules-run"><select id="rules-run-account" aria-label="要整理的邮箱">${accountOptions(S.acct)}</select><button class="secondary" data-action="rules-run"${busy}>对收件箱最近 500 封执行</button></span>` : `<span class="hint">需要先添加 IMAP 邮箱。</span>`}</div>
    ${S.rules.length ? `<ul class="rules-list">${rows}</ul>` : `<p class="rules-empty">还没有规则。可以按发件人、收件人、主题或附件，把邮件自动移到文件夹、标为已读或加星标。</p>`}`;
}

function ruleEditor(rule) {
  const r = R();
  const targets = r.moveTargets(S.folders[rule.accountId]);
  // 规则里的文件夹被删了也要显示出来，免得一保存就悄悄丢掉
  const loaded = Array.isArray(S.folders[rule.accountId]);
  const missing = loaded && rule.actions.moveTo && !targets.some((f) => f.path === rule.actions.moveTo) ? [{ path: rule.actions.moveTo, name: `${rule.actions.moveTo}（找不到）` }] : [];
  const moving = rule.actions.moveTo !== null && rule.actions.moveTo !== undefined;
  const opt = (list, value) => list.map((o) => `<option value="${o.key}"${o.key === value ? " selected" : ""}>${o.label}</option>`).join("");
  const conds = rule.conditions.map((c, i) => `<div class="rule-cond" data-cond-index="${i}">
      <select name="field" aria-label="条件 ${i + 1} 的字段">${opt(r.FIELDS, c.field)}</select>
      <select name="op" aria-label="条件 ${i + 1} 的方式">${opt(c.field === "attachment" ? r.ATTACHMENT_OPS : r.OPS, c.op)}</select>
      ${c.field === "attachment" ? "" : `<input name="value" value="${esc(c.value)}" placeholder="${c.field === "subject" ? "例如：发票" : "例如：@bank.com"}" aria-label="条件 ${i + 1} 的内容" spellcheck="false" autocomplete="off">`}
      <button class="icon-btn" type="button" data-action="rule-cond-remove" aria-label="删除条件 ${i + 1}"${rule.conditions.length === 1 ? " disabled" : ""}>${icon("x")}</button>
    </div>`).join("");
  const a = rule.actions;
  return `<form class="rule-form" aria-label="${S.rulesUi.editing.index === null ? "新建规则" : "编辑规则"}">
    <div class="rule-grid">
      <label for="rule-name">名称</label><input id="rule-name" name="name" value="${esc(rule.name)}" placeholder="例如：银行账单" autocomplete="off">
      <label for="rule-account">邮箱账号</label><select id="rule-account" name="accountId">${accountOptions(rule.accountId)}</select>
      <label for="rule-match">满足</label><select id="rule-match" name="matchAll"><option value="all"${rule.matchAll ? " selected" : ""}>以下全部条件</option><option value="any"${rule.matchAll ? "" : " selected"}>以下任意一个条件</option></select>
    </div>
    <div class="rule-conds">${conds}</div>
    <button class="link" type="button" data-action="rule-cond-add"${rule.conditions.length >= 20 ? " disabled" : ""}>${icon("plus")}添加条件</button>
    <fieldset class="rule-actions"><legend>然后</legend>
      <label class="prefs-toggle"><input type="checkbox" name="move"${moving ? " checked" : ""}>移到文件夹</label>
      <select name="moveTo" aria-label="目标文件夹"${moving ? "" : " disabled"}>${!loaded ? `<option value="${esc(a.moveTo || "")}">${S.rulesUi.folderError ? "文件夹列表读取失败" : "正在读取文件夹…"}</option>` : ""}${loaded && !a.moveTo ? `<option value="" selected>请选择文件夹</option>` : ""}${loaded ? [...targets, ...missing].map((f) => `<option value="${esc(f.path)}"${f.path === a.moveTo ? " selected" : ""}>${esc(f.name || f.path)}</option>`).join("") : ""}</select>
      ${!loaded && S.rulesUi.folderError ? `<p class="hint err rule-folder-error">读取文件夹失败：${esc(S.rulesUi.folderError)} <button class="link" type="button" data-action="rule-folders-retry">重试</button></p>` : ""}
      <label class="prefs-toggle"><input type="checkbox" name="markRead"${a.markRead ? " checked" : ""}>标为已读</label>
      <label class="prefs-toggle"><input type="checkbox" name="flag"${a.flag ? " checked" : ""}>加星标</label>
    </fieldset>
    <label class="prefs-toggle"><input type="checkbox" name="enabled"${rule.enabled ? " checked" : ""}>启用这条规则</label>
    <p class="rule-problem" role="alert"></p>
    <div class="rule-buttons"><button class="secondary" type="button" data-action="rule-cancel">取消</button><button class="primary" type="submit"${S.rulesUi.saving ? " disabled" : ""}>保存规则</button></div>
  </form>`;
}

/** 从编辑表单读出规则（保留原 id）。 */
function readRuleForm(form) {
  const prev = S.rulesUi.editing.rule;
  const f = (name) => form.querySelector(`[name="${name}"]`);
  const moveOn = f("move").checked;
  return {
    ...prev,
    name: f("name").value,
    accountId: f("accountId").value,
    matchAll: f("matchAll").value !== "any",
    enabled: f("enabled").checked,
    conditions: [...form.querySelectorAll(".rule-cond")].map((row) => {
      const field = row.querySelector('[name="field"]').value;
      return { field, op: row.querySelector('[name="op"]').value, value: field === "attachment" ? "" : row.querySelector('[name="value"]')?.value || "" };
    }),
    // 勾了「移到文件夹」但还没选到（例如文件夹还在读取）时是 ""，保存前会提示
    actions: { moveTo: moveOn ? f("moveTo").value : null, markRead: f("markRead").checked, flag: f("flag").checked },
  };
}

/** 表单里换了字段、账号或「移到文件夹」后重画编辑器，让可选项跟着变。 */
function ruleFormChanged(form, target) {
  const rule = readRuleForm(form);
  const conditionIndex = target.name === "field" ? +target.closest(".rule-cond").dataset.condIndex : null;
  if (target.name === "field") {
    const c = rule.conditions[conditionIndex];
    if (c.field === "attachment" || !R().OPS.some((o) => o.key === c.op)) c.op = "contains";
  }
  // 换了账号：原来的目标文件夹属于旧账号，换成新账号的默认文件夹（还在读取时先留空）
  if (target.name === "accountId" && rule.actions.moveTo !== null) {
    rule.actions.moveTo = R().defaultTarget(S.folders[rule.accountId]);
  }
  // 刚勾上「移到文件夹」：下拉框之前是禁用的，它的值不算用户的选择
  if (target.name === "move" && target.checked && S.rulesUi.editing.rule.actions.moveTo === null) {
    rule.actions.moveTo = R().defaultTarget(S.folders[rule.accountId]);
  }
  S.rulesUi.editing.rule = rule;
  if (target.name === "accountId") loadRuleFolders(rule.accountId);
  if (["field", "accountId", "move"].includes(target.name)) {
    renderRules();
    const row = conditionIndex === null ? "" : `.rule-cond[data-cond-index="${conditionIndex}"] `;
    $(`#overlay .rule-form ${row}[name="${target.name}"]`)?.focus();
  }
}

function editRuleConditions(form, change) {
  const rule = readRuleForm(form);
  change(rule.conditions);
  S.rulesUi.editing.rule = rule;
  renderRules();
}

/** 保存整套规则；成功时用服务器规范化后的结果。 */
async function saveRules(list) {
  if (S.rulesUi) S.rulesUi.saving = true;
  renderRules();
  try {
    S.rules = await invoke("save_rules", { rules: list });
    return true;
  } catch (e) {
    fail(e);
    return false;
  } finally {
    if (S.rulesUi) S.rulesUi.saving = false;
    renderRules();
  }
}

async function submitRule(form) {
  const rule = readRuleForm(form);
  const problem = R().problem(rule) || (rule.actions.moveTo === "" ? "请选择要移到的文件夹" : "");
  if (problem) {
    const el = $(".rule-problem", form);
    el.textContent = problem;
    return;
  }
  S.rulesUi.editing.rule = rule;
  const { index } = S.rulesUi.editing;
  const list = index === null ? [...S.rules, rule] : S.rules.map((r, i) => (i === index ? rule : r));
  if (await saveRules(list)) {
    S.rulesUi.editing = null;
    renderRules();
  }
}

async function runRulesNow(accountId) {
  if (S.rulesUi) S.rulesUi.saving = true;
  renderRules();
  try {
    const report = await invoke("run_rules", { accountId });
    const summary = report.matched ? `已处理 ${report.matched} 封邮件，其中 ${report.moved} 封移到了其他文件夹` : "收件箱最近的邮件都没有命中规则";
    toast(report.errors?.length ? `${summary}；${report.errors[0]}` : summary, !!report.errors?.length);
    if (report.matched) {
      // 收件箱和正在看的视图都刷新；正在看的邮件被移走了就关掉
      if (report.moved) {
        S.lists.delete(key(accountId, "INBOX"));
        S.localSnapshots.delete(key(accountId, "INBOX"));
      }
      const viewing = S.acct === accountId || S.acct === "all";
      for (const folder of new Set(["INBOX", ...(viewing ? [S.folder] : [])])) await loadList(accountId, folder, { force: true, forceRefresh: true });
      if (S.sel?.accountId === accountId && !findMsg(S.sel)) { S.sel = null; S.msg = null; render(); }
    }
  } catch (e) {
    fail(e);
  } finally {
    if (S.rulesUi) S.rulesUi.saving = false;
    renderRules();
  }
}

function onRulesClick(btn) {
  const row = btn.closest("[data-rule-index]");
  const index = row ? +row.dataset.ruleIndex : null;
  const form = btn.closest(".rule-form");
  switch (btn.dataset.action) {
    case "rule-new": {
      const accountId = rulesAccounts().some((a) => a.id === S.acct) ? S.acct : rulesAccounts()[0]?.id;
      S.rulesUi.editing = { rule: R().blankRule(accountId), index: null };
      loadRuleFolders(accountId);
      renderRules();
      return $("#overlay #rule-name")?.focus();
    }
    case "rule-edit":
      S.rulesUi.editing = { rule: structuredClone(S.rules[index]), index };
      loadRuleFolders(S.rules[index].accountId);
      renderRules();
      return $("#overlay #rule-name")?.focus();
    case "rule-cancel":
      S.rulesUi.editing = null;
      return renderRules();
    case "rule-delete":
      if (!confirm(`删除规则「${S.rules[index].name}」？`)) return;
      S.rulesUi.focus = { id: "", action: "rule-new" };
      return saveRules(S.rules.filter((_, i) => i !== index));
    case "rule-up":
    case "rule-down":
      S.rulesUi.focus = { id: S.rules[index].id, action: btn.dataset.action };
      return saveRules(R().move(S.rules, index, btn.dataset.action === "rule-up" ? -1 : 1));
    case "rule-cond-add":
      return editRuleConditions(form, (c) => c.push({ field: "subject", op: "contains", value: "" }));
    case "rule-cond-remove":
      return editRuleConditions(form, (c) => c.splice(+btn.closest(".rule-cond").dataset.condIndex, 1));
    case "rules-run":
      return runRulesNow($("#rules-run-account").value);
    case "rule-folders-retry":
      return loadRuleFolders(S.rulesUi.editing.rule.accountId);
  }
}

function toggleSettingsAccount(section) {
  const id = section?.dataset.settingsAccount;
  if (!id) return;
  const nextExpanded = !S.settingsExpanded.get(id);
  S.settingsExpanded.set(id, nextExpanded);
  renderSettingsAccounts(id);
  const acct = account(id);
  if (nextExpanded && acct && !acct.proxy?.enabled && S.live[id]?.state === "offline") {
    refreshRepairProxySuggestion(id, $(".account-repair-form", section));
  }
}

function renderSettingsAccounts(accountId) {
  const overlay = $("#overlay");
  if (!overlay) return;
  for (const section of overlay.querySelectorAll(".settings-account")) {
    const id = section.dataset.settingsAccount;
    if (!id || (accountId && accountId !== id)) continue;
    const acct = account(id);
    const expanded = S.settingsExpanded.get(id) === true;
    $(".settings-account-toggle", section).setAttribute("aria-expanded", String(expanded));
    $(".settings-account-details", section).hidden = !expanded;
    const nameLine = $(".acct-row .meta .n", section);
    if (nameLine && acct) {
      nameLine.innerHTML = settingsAccountTitleHtml(acct);
    }
    const navBtn = [...(overlay.querySelectorAll?.(".settings-nav-account") || [])].find((el) => el.dataset?.settingsJumpAccount === id);
    const navLink = navBtn?.querySelector?.(".label");
    if (navLink && acct) {
      navLink.textContent = accountAlias(acct) || acct.name || acct.email;
    }
    const statusLine = $(".acct-row .meta .s", section);
    if (statusLine && acct) {
      const statusInfo = formatSettingsAccountStatus(acct);
      statusLine.textContent = statusInfo.text;
      statusLine.classList?.toggle?.("err", statusInfo.cls === "err");
      statusLine.classList?.toggle?.("warn", statusInfo.cls === "warn");
    }
    const proxySummary = $(".account-proxy-summary", section);
    if (proxySummary) {
      const proxyText = formatProxySummary(acct?.proxy);
      proxySummary.hidden = !proxyText;
      proxySummary.textContent = proxyText ? `代理 · ${proxyText}` : "";
    }
    const summary = $(".account-bulk-summary", section), runtime = S.bulkDownloads[id];
    const progress = bulkDownloadProgress(runtime);
    const label = { preparing: "正在准备", scanning: "正在统计", downloading: "正在下载", cancelling: "正在取消", cancelled: "已取消", complete: "下载完成", error: "下载未全部完成" }[runtime?.state];
    summary.hidden = !label;
    summary.textContent = label ? `${label} · ${progress.text}` : "";
    summary.classList.toggle("err", progress.error);
  }
}

function bulkDownloadSection(a) {
  return `<section class="bulk-download-section settings-section" data-bulk-download-account="${esc(a.id)}" aria-labelledby="bulk-title-${esc(a.id)}">
    <h4 id="bulk-title-${esc(a.id)}">下载此账号全部邮件</h4>
    <p class="hint">下载所有文件夹中的历史邮件，包括收件箱、草稿、已发送、垃圾邮件、已删除和自建文件夹，保存为完整 .eml（含附件）。</p>
    <label class="bulk-download-toggle"><input class="bulk-download-inherit" type="checkbox" aria-describedby="bulk-filter-hint-${esc(a.id)}">继承该账号的黑白名单规则</label>
    <p class="bulk-download-saved-rule hint"></p>
    <p class="hint" id="bulk-filter-hint-${esc(a.id)}">未勾选时不做过滤；勾选后使用任务开始时已保存的规则，即使自动下载关闭也生效。未启用黑白名单时不做过滤。修改规则请先在上方保存，已开始的任务不受后续修改影响。</p>
    <div class="bulk-download-actions"><button class="secondary" type="button" data-action="start-bulk-download">选择文件夹并开始…</button><button class="secondary" type="button" data-action="cancel-bulk-download" hidden>取消下载</button></div>
    <div class="bulk-download-progress" hidden><p class="bulk-download-progress-label"></p><progress class="bulk-download-progress-bar" max="100" aria-label="邮件处理进度"></progress></div>
    <p class="bulk-download-runtime" role="status" aria-live="polite"></p>
    <p class="bulk-download-task-rule" hidden></p>
    <p class="bulk-download-counts" hidden></p>
    <p class="bulk-download-folder" hidden></p>
    <p class="bulk-download-directory" hidden></p>
    <p class="bulk-download-error err" role="alert" hidden></p>
    <p class="hint">中断后已保存的文件会保留；再次选择同一目录可继续核验并保存，不重复保存已核验的邮件。关闭 MailBeacon 会中断本次下载，重新打开后需手动开始。</p>
  </section>`;
}

function bulkDownloadActive(status) {
  return ["preparing", "scanning", "downloading", "cancelling"].includes(status?.state);
}

function bulkDownloadProgress(runtime) {
  const visible = !!runtime && runtime.state !== "idle";
  const error = runtime?.state === "error" || (runtime?.failedCount || 0) > 0;
  const complete = runtime?.state === "complete" && !error;
  if (runtime?.totalCount == null) {
    const scanning = ["preparing", "scanning"].includes(runtime?.state);
    return { visible, error, complete: false, percent: null,
      text: `${scanning ? "正在统计邮件总数" : `已处理 ${runtime?.processedCount || 0} 封 · 总数未能完整统计`} · 已统计文件夹 ${runtime?.foldersScanned || 0} / ${runtime?.folderCount || 0}` };
  }
  const total = Math.max(0, runtime.totalCount), processed = Math.max(0, runtime.processedCount || 0);
  const percent = total === 0 ? (complete ? 100 : 0) : Math.min(100, Math.floor(processed * 100 / total));
  return { visible, error, complete, percent, text: `已处理 ${processed} / 总计 ${total} 封 · ${percent}%` };
}

function bulkDownloadInheritance(accountId) {
  return S.bulkInheritFilters.get(accountId) ?? (S.bulkDownloads[accountId]?.inheritFilters === true);
}

function changeBulkDownloadInheritance(section, enabled) {
  const accountId = section?.dataset.bulkDownloadAccount;
  if (!accountId) return;
  if (!S.bulkPending.has(accountId) && !bulkDownloadActive(S.bulkDownloads[accountId])) {
    S.bulkInheritFilters.set(accountId, enabled === true);
  }
  renderBulkDownloadStatus(accountId);
}

function renderBulkDownloadStatus(accountId, { syncAccounts = true } = {}) {
  const overlay = $("#overlay");
  if (!overlay) return;
  for (const section of overlay.querySelectorAll(".bulk-download-section")) {
    const id = section.dataset.bulkDownloadAccount;
    if (!id || (accountId && accountId !== id)) continue;
    const runtime = S.bulkDownloads[id], pending = S.bulkPending.get(id);
    const active = bulkDownloadActive(runtime);
    const inherit = $(".bulk-download-inherit", section);
    inherit.checked = active ? runtime.inheritFilters === true : bulkDownloadInheritance(id);
    inherit.disabled = !!pending || active;
    const saved = autoDownloadSettings(account(id));
    const modeLabel = { blacklist: "黑名单：命中则跳过", whitelist: "白名单：命中才下载" };
    $(".bulk-download-saved-rule", section).textContent = modeLabel[saved.filterMode]
      ? `该账号已保存${modeLabel[saved.filterMode]}；${autoDownloadRuleSummary(saved)}`
      : "该账号已保存的设置未启用黑白名单，继承后仍不做过滤。";
    const taskRule = $(".bulk-download-task-rule", section);
    taskRule.hidden = !runtime || runtime.state === "idle";
    taskRule.textContent = runtime?.inheritFilters
      ? `本次任务：继承${modeLabel[runtime.filterMode] || "规则（未启用黑白名单，不做过滤）"}${modeLabel[runtime.filterMode] ? `；${autoDownloadScopeLabel(runtime.keywordScope)}` : ""}，使用任务开始时的已保存规则。`
      : "本次任务：未继承黑白名单，不做过滤。";
    const start = $('[data-action="start-bulk-download"]', section);
    const cancel = $('[data-action="cancel-bulk-download"]', section);
    start.disabled = !!pending || active;
    const activeLabel = { preparing: "正在准备…", scanning: "正在统计…", downloading: "正在下载…", cancelling: "正在取消…" }[runtime?.state];
    start.textContent = pending === "choosing" ? "正在选择文件夹…" : pending === "starting" ? "正在开始…" : activeLabel || (runtime && runtime.state !== "idle" ? "再次选择文件夹下载…" : "选择文件夹并开始…");
    cancel.hidden = !active;
    cancel.disabled = !!pending || runtime?.state === "cancelling";
    cancel.textContent = pending === "cancelling" || runtime?.state === "cancelling" ? "正在取消…" : "取消下载";
    const labels = { idle: "尚未开始全量下载", preparing: "正在读取所有文件夹…", scanning: "正在统计邮件总数…", downloading: "正在下载…", cancelling: "正在取消，已保存的邮件会保留…", cancelled: "已取消，已保存的邮件已保留", complete: modeLabel[runtime?.filterMode] ? "符合规则的邮件下载完成" : "全部邮件下载完成", error: "下载未全部完成，可选择同一目录重试" };
    const status = $(".bulk-download-runtime", section);
    status.textContent = runtime?.detail || labels[runtime?.state] || labels.idle;
    status.classList.toggle("err", runtime?.state === "error");
    const progress = bulkDownloadProgress(runtime), progressBox = $(".bulk-download-progress", section), progressBar = $(".bulk-download-progress-bar", section);
    progressBox.hidden = !progress.visible;
    progressBox.classList.toggle("err", progress.error);
    progressBox.classList.toggle("complete", progress.complete);
    progressBox.classList.toggle("active", active);
    $(".bulk-download-progress-label", section).textContent = progress.text;
    progressBar.setAttribute("aria-valuetext", progress.text);
    if (progress.percent == null) progressBar.removeAttribute("value");
    else progressBar.setAttribute("value", String(progress.percent));
    const counts = $(".bulk-download-counts", section);
    counts.hidden = !runtime || runtime.state === "idle";
    counts.textContent = runtime ? `已保存 ${runtime.savedCount || 0} 封 · 已有 ${runtime.existingCount || 0} 封 · 跳过 ${runtime.skippedCount || 0} 封${runtime.vanishedCount ? ` · 已从服务器移除 ${runtime.vanishedCount} 封` : ""} · 失败 ${runtime.failedCount || 0} 项 · 文件夹 ${runtime.foldersDone || 0} / ${runtime.folderCount || 0}` : "";
    const folder = $(".bulk-download-folder", section);
    folder.hidden = !runtime?.currentFolder;
    folder.textContent = runtime?.currentFolder ? `当前文件夹：${runtime.currentFolder}` : "";
    const directory = $(".bulk-download-directory", section);
    directory.hidden = !runtime?.directory;
    directory.textContent = runtime?.directory ? `保存位置：${runtime.directory}` : "";
    const error = $(".bulk-download-error", section);
    error.textContent = S.bulkErrors.get(id) || "";
    error.hidden = !error.textContent;
  }
  renderAccountOperationalKpis(accountId);
  if (syncAccounts) renderSettingsAccounts(accountId);
}

async function startBulkDownload(section) {
  const accountId = section.dataset.bulkDownloadAccount;
  if (S.bulkPending.has(accountId) || bulkDownloadActive(S.bulkDownloads[accountId])) return;
  // 在选择文件夹前锁定本次选择；重新打开设置也不能改变待启动请求。
  const inheritFilters = $(".bulk-download-inherit", section).checked === true;
  S.bulkInheritFilters.set(accountId, inheritFilters);
  S.bulkPending.set(accountId, "choosing");
  S.bulkErrors.delete(accountId);
  renderBulkDownloadStatus(accountId);
  try {
    const directory = await invoke("choose_download_directory", { directory: S.bulkDirectories.get(accountId) || autoDownloadSettings(account(accountId)).directory || null });
    if (directory == null || !account(accountId)) return;
    S.bulkDirectories.set(accountId, directory);
    S.bulkPending.set(accountId, "starting");
    renderBulkDownloadStatus(accountId);
    const eventSeq = S.bulkEventSeq.get(accountId);
    const status = await invoke("start_bulk_download", { accountId, directory, inheritFilters });
    if (account(accountId) && S.bulkEventSeq.get(accountId) === eventSeq) S.bulkDownloads[accountId] = status;
  } catch (e) {
    if (account(accountId)) S.bulkErrors.set(accountId, String(e));
  } finally {
    S.bulkPending.delete(accountId);
    renderBulkDownloadStatus(accountId);
  }
}

async function cancelBulkDownload(section) {
  const accountId = section.dataset.bulkDownloadAccount;
  const runtime = S.bulkDownloads[accountId];
  if (S.bulkPending.has(accountId) || !bulkDownloadActive(runtime) || runtime.state === "cancelling") return;
  S.bulkPending.set(accountId, "cancelling");
  S.bulkErrors.delete(accountId);
  renderBulkDownloadStatus(accountId);
  const eventSeq = S.bulkEventSeq.get(accountId);
  try {
    const status = await invoke("cancel_bulk_download", { accountId });
    if (account(accountId) && S.bulkEventSeq.get(accountId) === eventSeq) S.bulkDownloads[accountId] = status;
  } catch (e) {
    if (account(accountId)) S.bulkErrors.set(accountId, String(e));
  } finally {
    S.bulkPending.delete(accountId);
    renderBulkDownloadStatus(accountId);
  }
}

function accountAliasForm(a) {
  const savedAlias = accountAlias(a);
  const previewLabel = accountShortLabel(a);
  const id = esc(a.id);
  return `<form class="alias-form" data-alias-account="${id}" data-saved-alias="${esc(savedAlias)}">
    <label for="alias-${id}">邮箱别名</label>
    <div class="alias-input-row">
      <input id="alias-${id}" name="alias" type="text" maxlength="${ACCOUNT_ALIAS_MAX}" placeholder="例如：北航、QQ、公司（留空自动显示）" value="${esc(savedAlias)}" autocomplete="off">
      <span class="acct-tag alias-preview" aria-hidden="true"><span class="acct-dot" style="background:${accountColor(a)}"></span><span class="acct-tag-text">${esc(previewLabel)}</span></span>
    </div>
    <div class="alias-actions"><span class="hint">仅用于列表标签与侧栏展示，不影响发信人姓名；留空保存可恢复默认。</span><span class="unsaved-badge" hidden>更改尚未保存</span><button class="secondary" type="submit">保存别名</button></div>
    <p class="alias-status" role="status" hidden></p>
  </form>`;
}

function updateAliasFormPreviewAndDirty(form) {
  if (!form) return;
  const acct = account(form.dataset.aliasAccount);
  const input = $('input[name="alias"]', form);
  const normalized = normalizeAccountAlias(input?.value ?? "");
  const saved = form.dataset.savedAlias ?? accountAlias(acct);
  const previewText = $(".alias-preview .acct-tag-text", form);
  if (previewText) {
    previewText.textContent = acct ? accountShortLabel({ ...acct, alias: normalized }) : normalized;
  }
  markSettingsSubformDirty(form, normalized !== saved);
}

async function saveAccountAlias(form) {
  const button = $('button[type="submit"]', form);
  if (!button || button.disabled) return;
  const status = $(".alias-status", form);
  const input = $('input[name="alias"]', form);
  const accountId = form.dataset.aliasAccount;
  const rawValue = input?.value ?? "";
  button.disabled = true;
  button.textContent = "正在保存…";
  if (status) status.hidden = true;
  try {
    const updated = await invoke("set_account_alias", { accountId, alias: rawValue });
    const nextAlias = normalizeAccountAlias(updated?.alias ?? rawValue);
    const targetId = updated?.id || accountId;
    const old = account(targetId);
    if (old) old.alias = nextAlias;
    if (form.isConnected !== false) {
      form.dataset.savedAlias = nextAlias;
      if (input && input.value === rawValue) {
        input.value = nextAlias;
        const previewText = $(".alias-preview .acct-tag-text", form);
        if (previewText && old) previewText.textContent = accountShortLabel(old);
        markSettingsSubformDirty(form, false);
      } else {
        updateAliasFormPreviewAndDirty(form);
      }
    }
    renderSettingsAccounts(targetId);
    renderSidebar();
    renderList();
    syncOpenAccountSelectors();
    renderReader();
    if (status) {
      status.textContent = nextAlias ? "别名已保存" : "已恢复默认显示";
      status.classList.remove("err");
    }
  } catch (e) {
    if (status) {
      status.textContent = String(e);
      status.classList.add("err");
    }
  } finally {
    if (status) status.hidden = false;
    button.disabled = false;
    button.textContent = "保存别名";
  }
}

async function saveSignature(form) {
  const button = $('button[type="submit"]', form);
  if (button.disabled) return;
  const status = $(".signature-status", form);
  button.disabled = true;
  button.textContent = "正在保存…";
  status.hidden = true;
  try {
    const updated = await invoke("save_signature", { accountId: form.dataset.signatureAccount, signature: $("textarea", form).value });
    const old = account(updated.id);
    if (old) old.signature = updated.signature;
    markSettingsSubformDirty(form, false);
    status.textContent = updated.signature ? "签名已保存" : "签名已关闭";
    status.classList.remove("err");
  } catch (e) {
    status.textContent = String(e);
    status.classList.add("err");
  } finally {
    status.hidden = false;
    button.disabled = false;
    button.textContent = "保存签名";
  }
}

// ---------------------------------------------------------------------------
// 邮件缓存：新信缓存、历史预热、按收件时间清理本机正文附件
// ---------------------------------------------------------------------------

const BC = () => window.MailBeaconBodyCache;
// 每个账号收到的 bodyCache 事件数：命令的回复比事件旧时不覆盖
const bodyCacheSeq = new Map();
const bodyCacheClearedSeq = new Map();

function onBodyCacheCleared(event) {
  const id = event?.accountId, acct = account(id);
  if (!acct || event.receiveEpoch !== (acct.receiveEpoch ?? 1)) return;
  viewCache.invalidateAccount(id);
  readerTranslation?.clearCache();
  bodyCacheClearedSeq.set(id, (bodyCacheClearedSeq.get(id) || 0) + 1);
  bodyCacheSeq.set(id, (bodyCacheSeq.get(id) || 0) + 1);
  // S.msg is the actively displayed view, not a reusable multi-mail body cache.
  // Keep it and list summaries; invalidate older local-body probes and counts.
  delete S.bodyCache[id];
  const cleanup = S.bodyCacheCleanup.get(id);
  if (cleanup && cleanup.phase !== 'clearing') {
    cleanup.seq++; cleanup.phase = 'idle'; cleanup.preview = cleanup.result = cleanup.error = null;
  }
  renderBodyCacheStatus(id);
  scheduleAttachmentCenterRefresh();
  fetchBodyCache(id, 'body_cache_status', event.receiveEpoch)
    .then(() => { if (account(id) && (account(id).receiveEpoch ?? 1) === event.receiveEpoch) renderBodyCacheStatus(id); })
    .catch(error => console.warn('清理后读取缓存占用失败', error));
}

/** 用命令的回复更新状态；请求期间来过更新的事件就以事件为准 */
async function fetchBodyCache(accountId, cmd, receiveEpoch) {
  const seq = bodyCacheSeq.get(accountId) || 0;
  const p = await invoke(cmd, { accountId });
  if ((bodyCacheSeq.get(accountId) || 0) === seq
      && (receiveEpoch == null || (account(accountId) && (account(accountId).receiveEpoch ?? 1) === receiveEpoch))) S.bodyCache[accountId] = p;
}

function computeAccountKpiData(accountId) {
  const acct = account(accountId);
  const bc = typeof BC === "function" ? BC() : null;
  const settings = bc ? bc.settingsOf(acct) : { enabled: true, limitMb: 2048, maxMailMb: 5, autoCleanupDays: 0 };
  const p = S.bodyCache[accountId];
  const formatBytes = (bytes) => {
    const n = Math.max(0, Number(bytes) || 0);
    if (bc && typeof bc.size === "function") return bc.size(n);
    return fmtSize(n);
  };
  const limitBytes = (acct?.bodyCache?.limitMb ? settings.limitMb * 1024 * 1024 : null) || p?.limitBytes || settings.limitMb * 1024 * 1024;
  const cachedBytes = p ? Math.max(0, Number(p.cachedBytes) || 0) : null;
  const cachePct = cachedBytes != null && limitBytes > 0
    ? Math.min(100, Math.round((cachedBytes * 100) / limitBytes))
    : 0;
  const cacheValue = cachedBytes != null ? formatBytes(cachedBytes) : "—";
  const cacheSub = cachedBytes != null
    ? `上限 ${formatBytes(limitBytes)} · ${cachePct}%`
    : `上限 ${formatBytes(limitBytes)} · 读取中…`;

  const cachedCount = p ? Math.max(0, Number(p.cachedCount) || 0) : null;
  const archivedCount = p ? Math.max(0, Number(p.archived) || 0) : 0;
  const countValue = cachedCount != null ? `${cachedCount} 封` : "—";
  const countSub = !p
    ? "正在读取缓存统计…"
    : p.state === "off"
      ? (cachedCount > 0 ? "后台缓存已关闭，打开过的邮件已保留" : "后台缓存已关闭")
      : archivedCount > 0
        ? `其中 ${archivedCount} 封直接复用已下载`
        : p.state === "running"
          ? `正在预热 ${p.done || 0} / ${p.total || 0} 封`
          : cachedCount > 0
            ? `历史预热上限 ${settings.maxMailMb} MB`
            : "打开过的邮件会自动缓存";
  const cachePillMap = {
    done: { tone: "ok", label: "已同步" },
    running: { tone: "track", label: "缓存中" },
    waiting: { tone: "wait", label: "待更新" },
    full: { tone: "wait", label: "已达上限" },
    error: { tone: "bad", label: "异常" },
    off: { tone: "neutral", label: "已关闭" },
  };
  const countPill = p?.state ? (cachePillMap[p.state] || null) : null;

  const runtime = S.bulkDownloads[accountId];
  const progress = bulkDownloadProgress(runtime);
  const isBulkIdle = !runtime || runtime.state === "idle";
  const bulkPct = !isBulkIdle && progress.percent != null ? Math.max(0, Math.min(100, progress.percent)) : 0;
  const bulkStateLabel = {
    preparing: "准备中",
    scanning: "统计中",
    downloading: `${bulkPct}%`,
    cancelling: "取消中",
    cancelled: progress.percent != null ? `${bulkPct}%` : "已取消",
    complete: progress.error ? `${bulkPct}%` : "100%",
    error: progress.percent != null ? `${bulkPct}%` : "未完成",
  }[runtime?.state] || "未开始";
  const bulkValue = isBulkIdle
    ? "未开始"
    : (progress.percent != null && !["preparing", "scanning", "cancelling"].includes(runtime?.state) ? `${bulkPct}%` : bulkStateLabel);
  const bulkSub = isBulkIdle
    ? "尚未开始全量下载"
    : runtime?.totalCount != null
      ? `已处理 ${runtime.processedCount || 0} / ${runtime.totalCount} 封 · 文件夹 ${runtime.foldersDone || 0}/${runtime.folderCount || 0}`
      : `已处理 ${runtime?.processedCount || 0} 封 · 文件夹 ${runtime?.foldersDone || runtime?.foldersScanned || 0}/${runtime?.folderCount || 0}`;
  const bulkBarPct = isBulkIdle ? 0 : (runtime?.state === "complete" && !progress.error ? 100 : bulkPct);

  return {
    cacheValue, cacheSub, cachePct, cacheEmpty: cachedBytes == null || cachePct <= 0,
    countValue, countSub, countPill,
    bulkValue, bulkSub, bulkBarPct, bulkEmpty: isBulkIdle || bulkBarPct <= 0, bulkErr: !!progress.error,
  };
}

function accountOperationalKpiGrid(a) {
  if (!a || a.receiveProtocol === "pop3") return "";
  const k = computeAccountKpiData(a.id);
  const pillHtml = k.countPill
    ? `<span class="status-pill status-pill--${k.countPill.tone} is-${k.countPill.tone}" data-kpi-pill>${esc(k.countPill.label)}</span>`
    : `<span class="status-pill status-pill--neutral is-neutral" data-kpi-pill hidden></span>`;
  return `<div class="unslop-kpi-grid" data-account-kpi-grid="${esc(a.id)}">
    <article class="unslop-kpi" data-kpi="cache-usage">
      <div class="unslop-kpi-top">${icon("archive")}<span>本机缓存占用</span></div>
      <div class="unslop-kpi-num" data-kpi-value>${esc(k.cacheValue)}</div>
      <div class="unslop-kpi-sub" data-kpi-sub>${esc(k.cacheSub)}</div>
      <div class="unslop-progress is-lg${k.cacheEmpty ? " is-empty" : ""}" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${k.cachePct}" aria-label="本机缓存占用" data-kpi-bar><i style="--v:${k.cachePct};--c:var(--accent)"></i></div>
    </article>
    <article class="unslop-kpi" data-kpi="cache-count">
      <div class="unslop-kpi-top">${icon("mail")}<span>已缓存邮件</span>${pillHtml}</div>
      <div class="unslop-kpi-num" data-kpi-value>${esc(k.countValue)}</div>
      <div class="unslop-kpi-sub" data-kpi-sub>${esc(k.countSub)}</div>
    </article>
    <article class="unslop-kpi" data-kpi="bulk-backup">
      <div class="unslop-kpi-top">${icon("download")}<span>全量 .eml 备份</span></div>
      <div class="unslop-kpi-num" data-kpi-value>${esc(k.bulkValue)}</div>
      <div class="unslop-kpi-sub" data-kpi-sub>${esc(k.bulkSub)}</div>
      <div class="unslop-progress is-lg is-ok${k.bulkErr ? " is-err" : ""}${k.bulkEmpty ? " is-empty" : ""}" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${k.bulkBarPct}" aria-label="全量 .eml 备份进度" data-kpi-bar><i style="--v:${k.bulkBarPct};--c:var(--ok)"></i></div>
    </article>
  </div>`;
}

function renderAccountOperationalKpis(accountId) {
  const overlay = $("#overlay");
  if (!overlay?.querySelectorAll) return;
  for (const grid of overlay.querySelectorAll("[data-account-kpi-grid]") || []) {
    const id = grid.dataset?.accountKpiGrid;
    if (!id || (accountId && accountId !== id)) continue;
    const k = computeAccountKpiData(id);
    const usageCard = grid.querySelector?.('[data-kpi="cache-usage"]');
    if (usageCard) {
      const val = usageCard.querySelector?.("[data-kpi-value]");
      const subEl = usageCard.querySelector?.("[data-kpi-sub]");
      const barEl = usageCard.querySelector?.("[data-kpi-bar]");
      if (val) val.textContent = k.cacheValue;
      if (subEl) subEl.textContent = k.cacheSub;
      if (barEl) {
        barEl.classList?.toggle?.("is-empty", k.cacheEmpty);
        barEl.setAttribute?.("aria-valuenow", String(k.cachePct));
        const fill = barEl.querySelector?.("i");
        if (fill) fill.style?.setProperty?.("--v", String(k.cachePct));
      }
    }
    const countCard = grid.querySelector?.('[data-kpi="cache-count"]');
    if (countCard) {
      const val = countCard.querySelector?.("[data-kpi-value]");
      const subEl = countCard.querySelector?.("[data-kpi-sub]");
      const pill = countCard.querySelector?.("[data-kpi-pill]");
      if (val) val.textContent = k.countValue;
      if (subEl) subEl.textContent = k.countSub;
      if (pill) {
        pill.hidden = !k.countPill;
        if (k.countPill) {
          pill.textContent = k.countPill.label;
          pill.className = `status-pill status-pill--${k.countPill.tone} is-${k.countPill.tone}`;
        }
      }
    }
    const bulkCard = grid.querySelector?.('[data-kpi="bulk-backup"]');
    if (bulkCard) {
      const val = bulkCard.querySelector?.("[data-kpi-value]");
      const subEl = bulkCard.querySelector?.("[data-kpi-sub]");
      const barEl = bulkCard.querySelector?.("[data-kpi-bar]");
      if (val) val.textContent = k.bulkValue;
      if (subEl) subEl.textContent = k.bulkSub;
      if (barEl) {
        barEl.classList?.toggle?.("is-empty", k.bulkEmpty);
        barEl.classList?.toggle?.("is-err", k.bulkErr);
        barEl.setAttribute?.("aria-valuenow", String(k.bulkBarPct));
        const fill = barEl.querySelector?.("i");
        if (fill) fill.style?.setProperty?.("--v", String(k.bulkBarPct));
      }
    }
  }
}

function bodyCacheForm(a) {
  if (a.receiveProtocol === "pop3") return "";
  const c = BC().settingsOf(a), id = esc(a.id);
  const automatic = BC().cleanupChoice(c.autoCleanupDays), cleanup = bodyCacheCleanupState(a.id);
  return `<form class="body-cache-form settings-section" data-body-cache-account="${id}" data-receive-epoch="${a.receiveEpoch ?? 1}" aria-label="${esc(a.email)} 的邮件缓存设置">
    <div class="form-subtitle">邮件缓存</div>
    <label class="auto-download-toggle"><input type="checkbox" name="enabled" ${c.enabled ? "checked" : ""}>启用后台缓存，收到新邮件后自动缓存正文和附件</label>
    <div class="body-cache-sizes">
      <label for="cache-limit-${id}">缓存总量</label><span class="unit-input"><input type="number" id="cache-limit-${id}" name="limitMb" min="64" max="102400" step="1" value="${c.limitMb}" inputmode="numeric">MB</span>
      <label for="cache-max-${id}">历史预热单封上限</label><span class="unit-input"><input type="number" id="cache-max-${id}" name="maxMailMb" min="1" max="32" step="1" value="${c.maxMailMb}" inputmode="numeric">MB</span>
      <label for="cache-auto-days-${id}">自动保留期限</label><div><select id="cache-auto-days-${id}" name="autoCleanupPeriod">${bodyCachePeriodOptions(automatic, true)}</select><span class="unit-input cache-auto-custom"${automatic === 'custom' ? '' : ' hidden'}><input type="number" name="autoCleanupCustomDays" min="1" max="36500" step="1" value="${c.autoCleanupDays || 30}" aria-label="自动清理的自定义天数"${automatic === 'custom' ? '' : ' disabled'}>天</span></div>
    </div>
    <p class="hint">新收到的邮件单封不超过 32 MB 时自动缓存；历史邮件按上面的单封上限从新到旧预热。超过缓存总量时清理最久没看的缓存，打开过的邮件也会缓存。自动清理默认关闭，开启后按收件时间保留指定天数。</p>
    <progress class="body-cache-bar" hidden></progress>
    <div class="auto-download-actions"><p class="body-cache-status" role="status"></p>
      <span class="unsaved-badge" hidden>更改尚未保存</span>
      <button class="secondary" type="button" data-action="refresh-body-cache">立即更新缓存</button>
      <button class="primary" type="submit">保存设置</button></div>
    <section class="archive-dirs" aria-labelledby="cache-cleanup-title-${id}">
      <div class="form-subtitle" id="cache-cleanup-title-${id}">清理本机缓存</div>
      <div class="body-cache-sizes"><label for="cache-cleanup-days-${id}">清理范围</label><div><select id="cache-cleanup-days-${id}" name="cleanupPeriod">${bodyCachePeriodOptions(cleanup.period, false)}</select><span class="unit-input cache-manual-custom"${cleanup.period === 'custom' ? '' : ' hidden'}><input type="number" name="cleanupCustomDays" min="1" max="36500" step="1" value="${esc(cleanup.customDays)}" aria-label="手动清理的自定义天数"${cleanup.period === 'custom' ? '' : ' disabled'}>天前</span></div></div>
      <p class="hint">按邮件收件时间清理，仅移除本机缓存的正文和附件；服务器邮件、邮件列表及用户归档下载文件保留。清理后的旧邮件不会立即自动补回，手动打开时可重新下载。按期限清理会跳过收件时间未知的邮件，选择“全部”时包含这些邮件。</p>
      <button class="secondary" type="button" data-action="preview-body-cache-cleanup">查看可清理内容</button>
      <div class="body-cache-cleanup-result" role="status" aria-live="polite"></div>
    </section>
    <div class="archive-dirs">
      <div class="form-subtitle">已下载的邮件</div>
      <p class="hint">自动下载、全量下载存下来的邮件直接当缓存读，不用再从服务器下载，也不占缓存总量。只读使用，不会修改或删除这些文件。</p>
      <div class="unslop-table-head" aria-hidden="true"><span>来源</span><span>本机路径</span><span>状态</span><span>操作</span></div>
      <ul class="archive-list unslop-table"></ul>
      <button class="secondary" type="button" data-action="add-archive-dir">添加已下载目录…</button>
    </div>
  </form>`;
}

function bodyCachePeriodOptions(selected, automatic) {
  const options = automatic ? [['0', '不自动清理（默认）']] : [];
  options.push(...BC().CLEANUP_DAYS.map(days => [String(days), automatic ? `保留最近 ${days} 天` : `${days} 天前收到的邮件`]));
  options.push(['custom', '自定义天数']);
  if (!automatic) options.push(['all', '全部本机缓存']);
  return options.map(([value, label]) => `<option value="${value}"${selected === value ? ' selected' : ''}>${label}</option>`).join('');
}

function bodyCacheCleanupState(accountId) {
  const receiveEpoch = account(accountId)?.receiveEpoch ?? 1;
  let state = S.bodyCacheCleanup.get(accountId);
  if (!state || state.receiveEpoch !== receiveEpoch) {
    state = { receiveEpoch, period: '30', customDays: '30', phase: 'idle', seq: 0 };
    S.bodyCacheCleanup.set(accountId, state);
  }
  return state;
}

function cleanupBusy(state) { return ['previewing', 'clearing'].includes(state?.phase); }

function bodyCacheCleanupChanged(form) {
  const state = bodyCacheCleanupState(form.dataset.bodyCacheAccount);
  if (state.phase === 'clearing') return;
  state.period = form.elements.cleanupPeriod.value;
  state.customDays = form.elements.cleanupCustomDays.value;
  state.seq++;
  state.phase = 'idle';
  state.preview = state.result = state.error = null;
  renderBodyCacheCleanup(form.dataset.bodyCacheAccount);
}

function cancelBodyCacheCleanup(form) { bodyCacheCleanupChanged(form); }

function renderBodyCacheCleanup(accountId) {
  for (const form of $('#overlay')?.querySelectorAll('.body-cache-form') || []) {
    const id = form.dataset.bodyCacheAccount;
    if (accountId && accountId !== id) continue;
    const state = bodyCacheCleanupState(id), busy = cleanupBusy(state), f = form.elements;
    $('.cache-auto-custom', form).hidden = f.autoCleanupPeriod.value !== 'custom';
    f.autoCleanupCustomDays.disabled = f.autoCleanupPeriod.value !== 'custom';
    $('.cache-manual-custom', form).hidden = f.cleanupPeriod.value !== 'custom';
    f.cleanupPeriod.disabled = state.phase === 'clearing';
    f.cleanupCustomDays.disabled = f.cleanupPeriod.value !== 'custom' || state.phase === 'clearing';
    $('[data-action="preview-body-cache-cleanup"]', form).disabled = busy;
    $('button[type="submit"]', form).disabled = busy || form.dataset.cacheSaving === 'true';
    $('[data-action="refresh-body-cache"]', form).disabled = busy || !BC().canRefresh(S.bodyCache[id]);
    let content = '';
    if (state.phase === 'previewing') content = '<p class="hint">正在统计可清理的本机缓存…</p>';
    else if (state.phase === 'clearing') content = '<p class="hint">正在清理本机缓存…</p>';
    else if (state.phase === 'error') content = `<p class="hint err">${esc(state.error)}</p>`;
    else if (state.phase === 'preview') {
      const p = state.preview;
      const unknown = p.unknownDateCount
        ? `${state.criteria.olderThanDays == null ? '包含' : '已跳过'} ${p.unknownDateCount} 封收件时间未知的邮件。` : '';
      content = p.count > 0
        ? `<p class="hint">${state.criteria.olderThanDays == null ? '全部本机缓存' : `${state.criteria.olderThanDays} 天前收到的邮件缓存`}：预计清理 ${p.count} 封，释放 ${esc(BC().cleanupSize(p.bytes))}。${unknown}</p><p class="hint">仅清理本机正文和附件，服务器邮件、邮件列表及用户归档下载文件保留。</p><div class="auto-download-actions"><button class="secondary" type="button" data-action="cancel-body-cache-cleanup">取消</button><button class="danger" type="button" data-action="clear-body-cache">清理本机缓存</button></div>`
        : `<p class="hint">没有符合条件的本机缓存。${unknown}</p>`;
    } else if (state.phase === 'done') {
      const r = state.result;
      content = `<p class="hint${r.failedCount ? ' err' : ''}">已清理 ${r.removedCount} 封，释放 ${esc(BC().cleanupSize(r.freedBytes))}。${r.failedCount ? `${r.failedCount} 封未能清理，可重新查看后重试。` : ''}</p>`;
    }
    $('.body-cache-cleanup-result', form).innerHTML = content;
  }
}

async function previewBodyCacheCleanup(form) {
  const accountId = form.dataset.bodyCacheAccount, acct = account(accountId);
  if (!acct || Number(form.dataset.receiveEpoch) !== (acct.receiveEpoch ?? 1)) return;
  const state = bodyCacheCleanupState(accountId);
  if (cleanupBusy(state)) return;
  state.period = form.elements.cleanupPeriod.value;
  state.customDays = form.elements.cleanupCustomDays.value;
  const { days, error } = BC().cleanupDays(state.period, state.customDays);
  if (error) { state.phase = 'error'; state.error = error; renderBodyCacheCleanup(accountId); return; }
  const criteria = { accountId, receiveEpoch: state.receiveEpoch, olderThanDays: days };
  const seq = ++state.seq;
  const current = () => S.bodyCacheCleanup.get(accountId) === state && state.seq === seq
    && !!account(accountId) && (account(accountId).receiveEpoch ?? 1) === criteria.receiveEpoch;
  state.phase = 'previewing';
  state.preview = state.result = state.error = null;
  renderBodyCacheCleanup(accountId);
  try {
    const preview = await invoke('preview_body_cache_cleanup', criteria);
    if (!current()) return;
    state.criteria = criteria;
    state.preview = preview;
    state.phase = 'preview';
  } catch (error) {
    if (!current()) return;
    state.phase = 'error'; state.error = String(error);
  }
  if (current()) renderBodyCacheCleanup(accountId);
}

async function clearBodyCache(form) {
  const accountId = form.dataset.bodyCacheAccount, state = S.bodyCacheCleanup.get(accountId);
  if (state?.phase !== 'preview' || !(state.preview?.count > 0)) return;
  const { days, error } = BC().cleanupDays(form.elements.cleanupPeriod.value, form.elements.cleanupCustomDays.value);
  const criteria = state.criteria, acct = account(accountId);
  if (error || days !== criteria.olderThanDays || !acct || (acct.receiveEpoch ?? 1) !== criteria.receiveEpoch) {
    cancelBodyCacheCleanup(form); return;
  }
  const seq = ++state.seq;
  const current = () => S.bodyCacheCleanup.get(accountId) === state && state.seq === seq
    && !!account(accountId) && (account(accountId).receiveEpoch ?? 1) === criteria.receiveEpoch;
  state.phase = 'clearing';
  renderBodyCacheCleanup(accountId);
  try {
    const result = await invoke('clear_body_cache', criteria);
    if (!current()) return;
    state.result = result; state.phase = 'done'; state.preview = null;
    try { await fetchBodyCache(accountId, 'body_cache_status', criteria.receiveEpoch); }
    catch (error) { console.warn('清理后读取缓存占用失败', error); }
  } catch (error) {
    if (!current()) return;
    state.phase = 'error'; state.error = String(error); state.preview = null;
  }
  if (current()) { renderBodyCacheStatus(accountId); renderBodyCacheCleanup(accountId); }
}

function renderArchiveDirs(accountId) {
  const overlay = $("#overlay");
  if (!overlay) return;
  for (const form of overlay.querySelectorAll(".body-cache-form")) {
    const id = form.dataset.bodyCacheAccount;
    if (accountId && accountId !== id) continue;
    const rows = BC().archiveRows(S.archives[id]);
    $(".archive-list", form).innerHTML = S.archiveErrors[id] ? `<li class="archive-empty err">读取失败：${esc(S.archiveErrors[id])} <button type="button" class="link" data-action="retry-archive-dirs" data-account-id="${esc(id)}">重试</button>${rows.length ? "（上次的目录信息已保留）" : ""}</li>` : rows.length
      ? rows.map((r) => `<li><span class="archive-kind">${esc(r.label)}</span><span class="archive-path" title="${esc(r.path)}">${esc(r.path)}</span><span class="archive-status">${r.note ? `<span class="status-pill status-pill--bad is-bad archive-note">${esc(r.note)}</span>` : '<span class="status-pill status-pill--ok is-ok">在线</span>'}</span><span class="archive-ops">${r.removable ? `<button class="link" type="button" data-action="remove-archive-dir" data-path="${esc(r.path)}">移除</button>` : '<span class="archive-op-muted">自动管理</span>'}</span></li>`).join("")
      : `<li class="archive-empty">${S.archives[id] ? "还没有。做过全量下载后会自动加进来。" : "正在读取…"}</li>`;
  }
}

// 每个账号最近一次目录列表请求的序号：慢的旧回复不覆盖新结果
const archiveSeq = new Map();

/** 发一个返回目录列表的命令，只有它还是最新的一次请求时才采用 */
async function updateArchives(accountId, cmd, input) {
  const seq = (archiveSeq.get(accountId) || 0) + 1;
  archiveSeq.set(accountId, seq);
  const list = await invoke(cmd, { accountId, ...input });
  if (archiveSeq.get(accountId) !== seq) return false;
  S.archives[accountId] = list;
  delete S.archiveErrors[accountId];
  renderArchiveDirs(accountId);
  return true;
}

async function loadArchives(accountId) {
  try {
    await updateArchives(accountId, "archive_status");
  } catch (e) {
    console.warn("读取下载目录失败", e);
    S.archiveErrors[accountId] = String(e);
    renderArchiveDirs(accountId);
  }
}

async function addArchiveDir(accountId) {
  try {
    const directory = await invoke("choose_download_directory", { directory: null });
    if (directory == null) return;
    await updateArchives(accountId, "add_archive_dir", { directory });
  } catch (e) {
    toast(String(e), true);
  }
}

async function removeArchiveDir(accountId, path) {
  try {
    await updateArchives(accountId, "remove_archive_dir", { path });
    toast("已不再当缓存使用，文件没有删除");
  } catch (e) {
    toast(String(e), true);
  }
}

function renderBodyCacheStatus(accountId) {
  const overlay = $("#overlay");
  if (!overlay) return;
  for (const form of overlay.querySelectorAll(".body-cache-form")) {
    const id = form.dataset.bodyCacheAccount;
    if (accountId && accountId !== id) continue;
    const p = S.bodyCache[id];
    const status = $(".body-cache-status", form);
    status.textContent = BC().statusText(p, BC().settingsOf(account(id)));
    status.classList.toggle("err", p?.state === "error");
    const b = BC().bar(p), bar = $(".body-cache-bar", form);
    bar.hidden = !b.visible;
    bar.max = b.max;
    if (b.value == null) bar.removeAttribute("value");
    else bar.value = b.value;
    $('[data-action="refresh-body-cache"]', form).disabled = !BC().canRefresh(p);
  }
  renderAccountOperationalKpis(accountId);
  renderBodyCacheCleanup(accountId);
}

/** 设置页上显示了缓存设置的账号，读一次当前占用和进度（之后靠 bodyCache 事件更新） */
async function loadBodyCacheStatus() {
  const overlay = $("#overlay");
  const ids = [...(overlay?.querySelectorAll(".body-cache-form") || [])].map((f) => f.dataset.bodyCacheAccount);
  for (const accountId of ids) {
    try {
      await fetchBodyCache(accountId, "body_cache_status");
    } catch (e) {
      console.warn("读取缓存状态失败", e);
    }
    renderBodyCacheStatus(accountId);
    // 不等它：下载目录卡住（网盘、睡着的移动硬盘）时别挡住后面账号的缓存状态
    renderArchiveDirs(accountId);
    loadArchives(accountId);
  }
}

async function saveBodyCache(form) {
  const button = $('button[type="submit"]', form);
  if (button.disabled) return;
  const status = $(".body-cache-status", form);
  const f = form.elements;
  const retention = BC().cleanupDays(f.autoCleanupPeriod?.value ?? '0', f.autoCleanupCustomDays?.value, true);
  const { settings, error } = retention.error ? retention : BC().fromForm({ enabled: f.enabled.checked, limitMb: f.limitMb.value, maxMailMb: f.maxMailMb.value, autoCleanupDays: retention.days });
  if (error) {
    status.textContent = error;
    status.classList.toggle("err", true);
    return;
  }
  button.disabled = true;
  form.dataset.cacheSaving = 'true';
  try {
    const accountId = form.dataset.bodyCacheAccount;
    const updated = await invoke("set_body_cache", { accountId, settings });
    const old = account(updated.id);
    if (old) old.bodyCache = updated.bodyCache;
    const curCache = S.bodyCache[accountId];
    if (curCache) {
      S.bodyCache[accountId] = {
        ...curCache,
        limitBytes: settings.limitMb * 1024 * 1024,
        state: !settings.enabled ? "off" : (curCache.state === "off" ? "waiting" : curCache.state),
      };
    }
    markSettingsSubformDirty(form, false);
    renderAccountOperationalKpis(accountId);
    toast("缓存设置已保存");
  } catch (e) {
    status.textContent = String(e);
    status.classList.toggle("err", true);
  } finally {
    delete form.dataset.cacheSaving;
    button.disabled = false;
    renderBodyCacheCleanup(form.dataset.bodyCacheAccount);
  }
}

async function refreshBodyCache(accountId) {
  try {
    await fetchBodyCache(accountId, "refresh_body_cache");
  } catch (e) {
    toast(String(e), true);
  }
  renderBodyCacheStatus(accountId);
}

const AUTO_DOWNLOAD_KEYWORD_FIELDS = [
  ["subject", "邮件主题"], ["sender", "发送人"], ["recipient", "收件人"], ["body", "正文"],
];

function autoDownloadScopeLabel(scope) {
  return scope === "fields" ? "按字段设置（任意一个字段命中即可）" : "任意命中（主题、发件人、正文）";
}

function autoDownloadFilterHint(scope) {
  const matching = scope === "fields"
    ? "各字段关键词只匹配对应内容，任意一个字段命中即视为命中，空字段忽略。发送人匹配名称或地址；收件人匹配邮件头中收件人、抄送和密送的名称或地址。四个字段合计最多 100 个关键词。"
    : "任一关键词包含于主题、发件人名称或地址、正文即视为命中。最多 100 个关键词。";
  return matching + "每行一个，每个最多 200 个字符；不区分大小写，不匹配附件。切换匹配方式或选择不过滤时，已填写的关键词会保留，只有当前启用的规则生效。";
}

function autoDownloadRuleSummary(config) {
  const preview = words => words.slice(0, 3).map(word => {
    const chars = [...word];
    return chars.length > 60 ? chars.slice(0, 60).join("") + "…" : word;
  }).join("、") + (words.length > 3 ? ` 等 ${words.length} 个` : "");
  const keywords = config.keywordScope === "fields"
    ? AUTO_DOWNLOAD_KEYWORD_FIELDS.filter(([field]) => config.fieldKeywords[field].length)
      .map(([field, label]) => `${label}：${preview(config.fieldKeywords[field])}`).join("；")
    : `关键词：${preview(config.keywords)}`;
  return `${autoDownloadScopeLabel(config.keywordScope)}；${keywords || "尚未填写关键词"}`;
}

function autoDownloadSettings(a) {
  const config = a?.autoDownload;
  return {
    enabled: config?.enabled === true,
    directory: config?.directory || "",
    filterMode: ["whitelist", "blacklist"].includes(config?.filterMode) ? config.filterMode : "none",
    keywords: Array.isArray(config?.keywords) ? config.keywords.filter(word => typeof word === "string") : [],
    keywordScope: config?.keywordScope === "fields" ? "fields" : "any",
    fieldKeywords: Object.fromEntries(AUTO_DOWNLOAD_KEYWORD_FIELDS.map(([field]) => [field,
      Array.isArray(config?.fieldKeywords?.[field]) ? config.fieldKeywords[field].filter(word => typeof word === "string") : [],
    ])),
  };
}

function autoDownloadKeywords(text, mode) {
  if (!["none", "whitelist", "blacklist"].includes(mode)) throw new Error("请选择有效的关键词过滤模式");
  const seen = new Set(), keywords = [];
  for (const line of text.split(/\r?\n/)) {
    const keyword = line.trim();
    if (!keyword) continue;
    if ([...keyword].length > 200) throw new Error("每个关键词最多 200 个字符");
    const key = keyword.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    keywords.push(keyword);
  }
  if (keywords.length > 100) throw new Error("最多可设置 100 个关键词");
  if (mode !== "none" && !keywords.length) throw new Error("请至少填写一个关键词，或选择不过滤");
  return keywords;
}

function autoDownloadKeywordChipsInner(words) {
  if (!words?.length) return "";
  const shown = words.slice(0, 8);
  const more = words.length - shown.length;
  return `${shown.map((w) => `<span class="status-pill status-pill--neutral is-neutral" role="listitem">${esc(w)}</span>`).join("")}${more > 0 ? `<span class="status-pill status-pill--neutral is-neutral" role="listitem">+${more}</span>` : ""}`;
}

function autoDownloadKeywordChipsHtml(config) {
  const words = !config || config.filterMode === "none"
    ? []
    : (config.keywordScope === "fields"
      ? AUTO_DOWNLOAD_KEYWORD_FIELDS.flatMap(([field]) => config.fieldKeywords[field] || [])
      : (config.keywords || []));
  const inner = autoDownloadKeywordChipsInner(words);
  return `<div class="keyword-chips" role="list" aria-label="已生效关键词"${inner ? "" : " hidden"}>${inner}</div>`;
}

function parseKeywordLinesPreview(text) {
  const seen = new Set(), out = [];
  for (const line of String(text || "").split(/\r?\n/)) {
    const w = line.trim();
    if (!w) continue;
    const k = w.toLowerCase();
    if (seen.has(k)) continue;
    seen.add(k);
    out.push(w);
  }
  return out;
}

function syncAutoDownloadKeywordChips(form) {
  const chipsEl = $(".keyword-chips", form);
  if (!chipsEl) return;
  const mode = $('[name="filterMode"]', form)?.value || "none";
  const scope = $('[name="keywordScope"]', form)?.value || "any";
  let words = [];
  if (mode !== "none") {
    if (scope === "fields") {
      const seen = new Set();
      for (const [field] of AUTO_DOWNLOAD_KEYWORD_FIELDS) {
        for (const w of parseKeywordLinesPreview($(`[name="${field}Keywords"]`, form)?.value)) {
          const k = w.toLowerCase();
          if (!seen.has(k)) { seen.add(k); words.push(w); }
        }
      }
    } else {
      words = parseKeywordLinesPreview($('[name="keywords"]', form)?.value);
    }
  }
  const inner = autoDownloadKeywordChipsInner(words);
  chipsEl.innerHTML = inner;
  chipsEl.hidden = !inner;
}

function autoDownloadForm(a) {
  const config = autoDownloadSettings(a);
  return `<form class="auto-download-form settings-section" data-auto-download-account="${esc(a.id)}" aria-label="${esc(a.email)} 的自动下载设置">
    <label class="auto-download-toggle"><input type="checkbox" name="enabled" ${config.enabled ? "checked" : ""}>自动下载新邮件</label>
    <label class="auto-download-path-label" for="download-directory-${esc(a.id)}">本地保存位置</label>
    <div class="auto-download-path"><input type="text" id="download-directory-${esc(a.id)}" name="directory" value="${esc(config.directory)}" placeholder="选择文件夹或输入完整路径" spellcheck="false" autocomplete="off"><button class="secondary" type="button" data-action="choose-download-directory">选择文件夹…</button></div>
    <label class="auto-download-path-label" for="download-filter-${esc(a.id)}">关键词过滤</label>
    <select class="auto-download-filter" id="download-filter-${esc(a.id)}" name="filterMode">
      <option value="none" ${config.filterMode === "none" ? "selected" : ""}>不过滤</option>
      <option value="whitelist" ${config.filterMode === "whitelist" ? "selected" : ""}>白名单：命中才下载</option>
      <option value="blacklist" ${config.filterMode === "blacklist" ? "selected" : ""}>黑名单：命中则跳过</option>
    </select>
    <label class="auto-download-path-label" for="download-scope-${esc(a.id)}">匹配方式</label>
    <select class="auto-download-filter" id="download-scope-${esc(a.id)}" name="keywordScope" aria-describedby="download-filter-hint-${esc(a.id)}" ${config.filterMode === "none" ? "disabled" : ""}>
      <option value="any" ${config.keywordScope === "any" ? "selected" : ""}>任意命中（原模式）</option>
      <option value="fields" ${config.keywordScope === "fields" ? "selected" : ""}>按字段设置</option>
    </select>
    ${autoDownloadKeywordChipsHtml(config)}
    <div class="auto-download-any-keywords" ${config.keywordScope !== "any" ? "hidden" : ""}>
      <label class="auto-download-path-label" for="download-keywords-${esc(a.id)}">关键词（每行一个）</label>
      <textarea class="auto-download-keywords" id="download-keywords-${esc(a.id)}" name="keywords" rows="3" placeholder="例如：GitHub&#10;发票" spellcheck="false" aria-describedby="download-filter-hint-${esc(a.id)}" ${config.filterMode === "none" || config.keywordScope !== "any" ? "disabled" : ""}>${esc(config.keywords.join("\n"))}</textarea>
    </div>
    <div class="auto-download-field-keywords" ${config.keywordScope !== "fields" ? "hidden" : ""}>
      ${AUTO_DOWNLOAD_KEYWORD_FIELDS.map(([field, label]) => `<div class="auto-download-keyword-field">
        <label class="auto-download-path-label" for="download-${field}-keywords-${esc(a.id)}">${label}关键词</label>
        <textarea class="auto-download-keywords" id="download-${field}-keywords-${esc(a.id)}" name="${field}Keywords" rows="3" placeholder="每行一个，留空则不匹配此字段" spellcheck="false" aria-describedby="download-filter-hint-${esc(a.id)}" ${config.filterMode === "none" || config.keywordScope !== "fields" ? "disabled" : ""}>${esc(config.fieldKeywords[field].join("\n"))}</textarea>
      </div>`).join("")}
    </div>
    <p class="auto-download-filter-hint hint" id="download-filter-hint-${esc(a.id)}">${autoDownloadFilterHint(config.keywordScope)}</p>
    <p class="hint">仅将启用后新到收件箱且符合过滤条件的邮件保存为完整 .eml（含附件）。这些邮件被本应用的收信规则移到其他文件夹后仍会保存，无需开启文件夹通知。不下载历史邮件，也不下载直接到达其他文件夹的邮件。MailBeacon 运行时自动保存，重新打开后补下关闭期间的新邮件。更改路径或有效过滤规则，仅影响保存后的新邮件，不追溯旧邮件。</p>
    <div class="auto-download-actions"><p class="auto-download-runtime" role="status"></p><button class="secondary" type="submit">保存设置</button></div>
    <p class="auto-download-last" hidden></p>
    <p class="auto-download-status" role="status" hidden></p>
  </form>`;
}

function renderAutoDownloadStatus(accountId) {
  const overlay = $("#overlay");
  if (!overlay) return;
  for (const form of overlay.querySelectorAll(".auto-download-form")) {
    const id = form.dataset.autoDownloadAccount;
    if (accountId && accountId !== id) continue;
    const config = autoDownloadSettings(account(id));
    const runtime = S.autoDownloads[id];
    const status = $(".auto-download-runtime", form);
    const labels = { disabled: "未开启自动下载", waiting: "等待新邮件", downloading: "正在下载新邮件…", error: "自动下载失败，稍后重试" };
    status.textContent = runtime?.detail || labels[runtime?.state] || (config.enabled ? "等待自动下载状态…" : labels.disabled);
    if (runtime?.savedCount > 0) status.textContent += ` · 已保存 ${runtime.savedCount} 封`;
    status.classList.toggle("err", runtime?.state === "error");
    const last = $(".auto-download-last", form);
    last.hidden = !runtime?.lastPath;
    last.textContent = runtime?.lastPath ? `最近保存：${runtime.lastPath}` : "";
  }
}

function updateAutoDownloadKeywordControls(form) {
  const scope = $('[name="keywordScope"]', form).value;
  const inactive = form._autoDownloadBusy === true || $('[name="filterMode"]', form).value === "none";
  $('[name="keywordScope"]', form).disabled = inactive;
  $('[name="keywords"]', form).disabled = inactive || scope !== "any";
  for (const [field] of AUTO_DOWNLOAD_KEYWORD_FIELDS) $('[name="' + field + 'Keywords"]', form).disabled = inactive || scope !== "fields";
  $(".auto-download-any-keywords", form).hidden = scope !== "any";
  $(".auto-download-field-keywords", form).hidden = scope !== "fields";
  $(".auto-download-filter-hint", form).textContent = autoDownloadFilterHint(scope);
  syncAutoDownloadKeywordChips(form);
}

function autoDownloadChanged(form) {
  updateAutoDownloadKeywordControls(form);
  markSettingsSubformDirty(form, true);
  const status = $(".auto-download-status", form);
  status.textContent = "更改尚未保存";
  status.hidden = false;
  status.classList.remove("err");
}

function autoDownloadBusy(form, busy) {
  form._autoDownloadBusy = busy;
  for (const input of form.querySelectorAll("input, select, textarea, button")) input.disabled = busy;
  updateAutoDownloadKeywordControls(form);
}

async function chooseAutoDownloadDirectory(form) {
  if (form._autoDownloadBusy) return;
  const input = $('[name="directory"]', form);
  const status = $(".auto-download-status", form);
  autoDownloadBusy(form, true);
  try {
    const directory = await invoke("choose_download_directory", { directory: input.value || null });
    if (directory != null) {
      input.value = directory;
      autoDownloadChanged(form);
    }
  } catch (e) {
    status.textContent = String(e);
    status.classList.add("err");
    status.hidden = false;
  } finally {
    autoDownloadBusy(form, false);
  }
}

async function saveAutoDownload(form) {
  if (form._autoDownloadBusy) return;
  const accountId = form.dataset.autoDownloadAccount;
  const button = $('button[type="submit"]', form);
  const status = $(".auto-download-status", form);
  const enabled = $('[name="enabled"]', form).checked;
  const directory = $('[name="directory"]', form).value;
  const filterMode = $('[name="filterMode"]', form).value;
  autoDownloadBusy(form, true);
  button.textContent = "正在保存…";
  status.hidden = true;
  try {
    const keywordScope = $('[name="keywordScope"]', form).value;
    if (!["any", "fields"].includes(keywordScope)) throw new Error("请选择有效的关键词匹配方式");
    // 两种模式的草稿都保存，但仅要求当前启用的模式填写关键词。
    const keywords = autoDownloadKeywords($('[name="keywords"]', form).value, keywordScope === "any" ? filterMode : "none");
    const fieldKeywords = Object.fromEntries(AUTO_DOWNLOAD_KEYWORD_FIELDS.map(([field]) => [field,
      autoDownloadKeywords($('[name="' + field + 'Keywords"]', form).value, "none"),
    ]));
    const fieldCount = Object.values(fieldKeywords).reduce((count, words) => count + words.length, 0);
    if (fieldCount > 100) throw new Error("四个字段合计最多可设置 100 个关键词");
    if (keywordScope === "fields" && filterMode !== "none" && !fieldCount) throw new Error("请至少在一个字段填写关键词，或选择不过滤");
    if (!["none", "whitelist", "blacklist"].includes(filterMode)) throw new Error("请选择有效的关键词过滤模式");
    const updated = await invoke("save_auto_download", { accountId, enabled, directory, filterMode, keywords, keywordScope, fieldKeywords });
    const old = account(accountId);
    // 其他设置可能同时保存，只合并本次更改的字段。
    if (old) old.autoDownload = updated.autoDownload;
    markSettingsSubformDirty(form, false);
    const saved = autoDownloadSettings(updated);
    $('[name="enabled"]', form).checked = saved.enabled;
    $('[name="directory"]', form).value = saved.directory;
    $('[name="filterMode"]', form).value = saved.filterMode;
    $('[name="keywords"]', form).value = saved.keywords.join("\n");
    $('[name="keywordScope"]', form).value = saved.keywordScope;
    for (const name of ["filterMode", "keywordScope"]) window.MailBeaconDropdown?.refresh($(`[name="${name}"]`, form));
    for (const [field] of AUTO_DOWNLOAD_KEYWORD_FIELDS) $('[name="' + field + 'Keywords"]', form).value = saved.fieldKeywords[field].join("\n");
    syncAutoDownloadKeywordChips(form);
    status.textContent = saved.enabled ? "自动下载已开启，设置已保存" : "自动下载已关闭，设置已保存";
    // 自动下载目录也是缓存来源
    if (S.archives[accountId]) loadArchives(accountId);
    status.classList.remove("err");
    renderAutoDownloadStatus(accountId);
    renderBulkDownloadStatus(accountId);
  } catch (e) {
    status.textContent = String(e);
    status.classList.add("err");
  } finally {
    status.hidden = false;
    autoDownloadBusy(form, false);
    button.textContent = "保存设置";
  }
}

function renderWelcome() {
  setDrawerOpen(false);
  $("#app")?.classList?.add("is-welcome");
  $("#app").style.gridTemplateColumns = "1fr";
  // The ordinary reader sits in column 3; that implicit column has no width
  // under inline-size containment once the welcome view hides the other panes.
  $("#reader").style.gridColumn = "1 / -1";
  $("#sidebar").hidden = $("#list").hidden = true;
  listWindow = null;
  const listEl = $("#list");
  if (listEl) { listEl._renderSig = ""; listEl._renderHeadSig = ""; listEl._renderStructHeadSig = ""; listEl._renderVirtual = false; }
  $("#reader")._emptyRendered = false;
  if ($(".welcome")) return;
  $("#reader").innerHTML = `<div class="toolbar" data-tauri-drag-region style="border:0;background:none"></div>
    <div class="welcome"><div class="welcome-card">
      <img src="icon.png" width="64" height="64" alt="">
      <h2>欢迎使用 MailBeacon</h2>
      <p>新邮件到达服务器后立即推送到这里。先添加一个邮箱吧。</p>
      <div id="acct-form-wrap">${accountForm()}</div>
    </div></div>`;
  const welcomeForm = $("#reader #acct-form");
  if (welcomeForm && !isDomesticOrLocalTarget({ kind: formKind })) probeAccountFormProxy(welcomeForm);
}

function leaveWelcome() {
  $("#app")?.classList?.remove("is-welcome");
  $("#app").style.gridTemplateColumns = "";
  $("#reader").style.gridColumn = "";
  $("#sidebar").hidden = $("#list").hidden = false;
  const listEl = $("#list");
  if (listEl) { listEl._renderSig = ""; listEl._renderHeadSig = ""; listEl._renderStructHeadSig = ""; listEl._renderVirtual = false; }
  $("#reader").dataset.sig = "";
  $("#reader")._emptyRendered = false;
}

// ---------------------------------------------------------------------------
// 事件
// ---------------------------------------------------------------------------
document.addEventListener("contextmenu", (e) => {
  const att = e.target.closest?.("[data-att]");
  if (att) {
    if (att._clickPreviewTimer) { clearTimeout(att._clickPreviewTimer); att._clickPreviewTimer = null; }
    e.preventDefault();
    showAttachmentMenu(att);
    return;
  }
  const row = e.target.closest?.(".row[data-open]");
  if (!row) return;
  e.preventDefault();
  // 不打开邮件，避免右键操作把未读邮件变成已读。
  showMessageMenu(row, rowSelection(row), { x: e.clientX, y: e.clientY });
});

function switchAccountFormKind(nextKind, wrap) {
  if (!wrap) return null;
  formKind = nextKind;
  const prev = $("#acct-form", wrap);
  const proxyManuallySet = prev
    ? (prev.dataset?.proxyTouched === "true" || (!!formControl(prev, "proxyEnabled")?.checked && prev.dataset?.proxyAuto !== "true"))
    : false;
  const keepNames = proxyManuallySet
    ? ["email", "name", "proxyEnabled", "proxyKind", "proxyHost", "proxyPort", "proxyUsername", "proxyPassword"]
    : ["email", "name"];
  const prevEmail = prev ? (formControl(prev, "email")?.value || "") : "";
  const keep = prev ? keepNames.map((fieldName) => {
    const field = formControl(prev, fieldName);
    return field ? { name: fieldName, type: field.type, value: field.value, checked: field.checked } : null;
  }).filter(Boolean) : [];
  wrap.innerHTML = accountForm("", { email: prevEmail });
  const nextForm = $("#acct-form", wrap);
  for (const saved of keep) {
    const field = formControl(nextForm, saved.name);
    if (!field) continue;
    if (field.type === "checkbox") field.checked = saved.checked;
    else if (saved.value) field.value = saved.value;
  }
  if (proxyManuallySet && nextForm?.dataset) {
    nextForm.dataset.proxyTouched = "true";
    delete nextForm.dataset.proxyAuto;
    const hint = $(".proxy-auto-hint", nextForm);
    if (hint) hint.hidden = true;
  }
  syncProxyFields(nextForm);
  updateAccountDomainAssist(nextForm);
  if (nextForm && !proxyManuallySet && !formControl(nextForm, "proxyEnabled")?.checked && !isDomesticOrLocalTarget({ kind: formKind, email: prevEmail })) {
    probeAccountFormProxy(nextForm);
  }
  return nextForm;
}

// 双击附件直接用默认程序打开（右键才弹菜单）
document.addEventListener("dblclick", (e) => {
  const att = e.target.closest?.("[data-att]");
  if (!att) return;
  if (att._clickPreviewTimer) { clearTimeout(att._clickPreviewTimer); att._clickPreviewTimer = null; }
  e.preventDefault();
  openAttachment(JSON.parse(att.dataset.attachmentSource), att);
});

document.addEventListener("click", async (e) => {
  const t = e.target;
  if (t.closest('[data-saved-action],[data-reminder-action],[data-buffer-action],[data-productivity-action]')) { await productivityClick(e); return; }
  const recoveryButton = t.closest('[data-recover-compose]');
  if (recoveryButton) return restoreComposeRecovery(recoveryButton.dataset.recoverCompose);
  const bufferedDraft = t.closest('[data-buffer-draft]');
  if (bufferedDraft) return continueBufferedDraft(Number(bufferedDraft.dataset.bufferDraft));
  if (suppressBatchClick(e) || suppressAccountDragClick(e)) return;
  if (t.closest("[data-close]")) return closeOverlay();
  if (t.classList.contains("scrim") && !t.querySelector(".sheet .compose-body")) return requestOverlayClose();

  const settingsJump = t.closest?.("[data-settings-jump]");
  if (settingsJump) {
    const ov = $("#overlay") || document;
    const acctJumpId = settingsJump.dataset.settingsJumpAccount;
    const expandedNow = !!acctJumpId && !S.settingsExpanded.get(acctJumpId);
    if (expandedNow) {
      S.settingsExpanded.set(acctJumpId, true);
      renderSettingsAccounts(acctJumpId);
    }
    syncSettingsNavActive(ov, settingsJump.dataset.settingsJump);
    const sec = findSettingsSectionById(ov, settingsJump.dataset.settingsJump);
    if (expandedNow) {
      const acct = account(acctJumpId);
      const acctSection = sec?.closest?.(".settings-account") || [...(ov.querySelectorAll?.(".settings-account") || [])].find((el) => el.dataset?.settingsAccount === acctJumpId);
      if (acct && !acct.proxy?.enabled && S.live[acctJumpId]?.state === "offline") {
        refreshRepairProxySuggestion(acctJumpId, $(".account-repair-form", acctSection || ov));
      }
    }
    sec?.scrollIntoView?.({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "start" });
    return;
  }

  // 写信正文里的链接也走系统打开器，避免在 contenteditable 中导航离开窗口。
  const composeBody = t.closest?.("#c-body");
  const composeLink = t.closest?.("a[href]");
  if (composeBody && composeLink) {
    e.preventDefault();
    return invoke("open_link", { url: composeLink.href }).catch(fail);
  }

  const kind = t.closest(".kind[data-kind]");
  if (kind) {
    switchAccountFormKind(kind.dataset.kind, kind.closest("#acct-form-wrap"));
    return;
  }
  const rm = t.closest("[data-remove]");
  if (rm) {
    const a = account(rm.dataset.remove);
    if (!a) return;
    const pending = S.outbox.filter((i) => i.accountId === a.id).length;
    if (!confirm(`移除 ${a.email}？\n只会从 MailBeacon 中移除，不影响服务器上的邮件。${pending ? `\n还有 ${pending} 封定时邮件没发出，会一起删除。` : ""}`)) return;
    finishAccountDrag(true);
    S.accountListMutating++;
    try {
      await S.accountOrderQueue;
      await invoke("remove_account", { accountId: a.id });
      ++openSeq; ++S.threadSeq;
      viewCache.invalidateAccount(a.id);
      readerTranslation?.clearCache();
      window.MailBeaconAttachments?.closePreview();
      attachmentCenter?.dispose(); attachmentCenter = null; attachmentCenterScope = "";
      S.attachmentPreviewMail = null;
      S.attachmentPreviewItem = null;
      S.mailReminders = S.mailReminders.filter((r) => r.accountId !== a.id);
      S.outbox = S.outbox.filter((i) => i.accountId !== a.id);
      S.bufferRecords = (S.bufferRecords || []).filter((r) => r.accountId !== a.id);
      S.bufferDrafts = (S.bufferDrafts || []).filter((d) => d.ref.accountId !== a.id);
      S.composeRecoveries = (S.composeRecoveries || []).filter((r) => r.accountId !== a.id);
      S.accounts = S.accounts.filter((x) => x.id !== a.id);
      ++S.accountOrderSeq;
      S.accountOrderCommitted = S.accounts.map((x) => x.id);
      const belongs = (k) => k.startsWith(a.id + "|");
      for (const k of new Set([...S.listSeq.keys(), ...S.loading, ...S.localLoading])) if (belongs(k)) {
        S.listSeq.set(k, (S.listSeq.get(k) || 0) + 1);
        S.localPageSeq.set(k, (S.localPageSeq.get(k) || 0) + 1);
      }
      S.folderSeq.set(a.id, (S.folderSeq.get(a.id) || 0) + 1);
      for (const map of [S.lists, S.results, S.indexing, S.localSnapshots, S.morePages, S.previews, S.listErrors, S.mailboxGenerations, S.remoteImageStates, S.listCompleteMeta, folderLru]) {
        for (const k of [...map.keys()]) if (belongs(k)) map.delete(k);
      }
      for (const set of [S.loading, S.localLoading, S.exhausted, S.removed, S.showImages]) {
        for (const k of [...set]) if (belongs(k)) set.delete(k);
      }
      for (const [id, arrived] of S.listArrivals) if (arrived.accountId === a.id) S.listArrivals.delete(id);
      purgeAccountEntities(a.id);
      clearTimeout(searchTimer); searchTimer = null;
      clearTimeout(searchRefreshTimer); searchRefreshTimer = null;
      ++S.searchSeq;
      S.results.delete("__search"); S.searchPage = null; S.searchErrors = [];
      clearBatch();
      delete S.folders[a.id];
      S.folderErrors.delete(a.id);
      S.sidebarCounts.delete(a.id);
      delete S.bodyCache[a.id];
      S.bodyCacheCleanup.delete(a.id);
      delete S.archives[a.id];
      delete S.archiveErrors[a.id];
      S.accountRepairEvents.delete(a.id);
      delete S.live[a.id];
      delete S.autoDownloads[a.id];
      delete S.bulkDownloads[a.id];
      S.bulkPending.delete(a.id);
      S.bulkEventSeq.delete(a.id);
      S.bulkErrors.delete(a.id);
      S.bulkDirectories.delete(a.id);
      S.bulkInheritFilters.delete(a.id);
      S.settingsExpanded.delete(a.id);
      forgetAccountPrefs(a.id);
      const composeSheet = activeCompose();
      if (composeSheet) {
        const fromSel = $("#c-from", composeSheet);
        const curAcct = fromSel?.value || composeSheet._initialDraft?.accountId;
        if (curAcct === a.id) {
          if (!S.accounts.length || composeSheet._originalDraft?.accountId === a.id || composeSheet._quoteSource?.accountId === a.id) {
            closeComposeView(composeSheet);
          } else if (fromSel) {
            fromSel.innerHTML = S.accounts.map((acc) => composeFromOptionHtml(acc, false)).join("");
            fromSel.value = S.accounts[0].id;
            composeChanged(composeSheet);
          }
        } else if (fromSel) {
          const keepVal = fromSel.value;
          fromSel.innerHTML = S.accounts.map((acc) => composeFromOptionHtml(acc, acc.id === keepVal)).join("");
        }
      }
      if (S.acct === a.id || S.accounts.length < 2) S.acct = S.accounts.length === 1 ? S.accounts[0].id : "all";
      if (S.sel?.accountId === a.id) {
        S.sel = null; S.msg = null; S.thread = null;
        S.msgLoading = false; S.msgError = ""; S.msgProgress = 0; S.msgTotal = null;
        hideReaderHint({ immediate: true });
        cancelReaderScroll();
      } else if (S.thread) {
        S.thread.items = S.thread.items.filter((item) => item.accountId !== a.id);
      }
      S.folder = "INBOX";
      refreshProductivity();
      renderComposeDock();
      updateBadge();
      if (S.accounts.length) openSettings(); else closeOverlay();
      render();
    } catch (err) {
      fail(err);
    } finally {
      S.accountListMutating--;
    }
    return;
  }
  const tplBtn = t.closest("[data-template-id]");
  if (tplBtn) return insertTemplate(tplBtn.closest(".compose-sheet"), tplBtn.dataset.templateId);
  const tplDel = t.closest("[data-template-delete]");
  if (tplDel) return deleteTemplate(tplDel.closest(".compose-sheet"), tplDel.dataset.templateDelete);
  const quick = t.closest("[data-send-at]");
  if (quick) return scheduleCompose(quick.closest(".compose-sheet"), +quick.dataset.sendAt);
  const rowAct = t.closest?.("[data-row-action]");
  if (rowAct) {
    e.preventDefault();
    e.stopPropagation();
    if (rowAct.getAttribute?.("aria-disabled") === "true") return;
    const rowEl = rowAct.closest(".row[data-open]");
    const rowTarget = rowEl && findMsg(rowSelection(rowEl));
    if (!rowTarget) return;
    const action = rowAct.dataset.rowAction;
    if ((action === "archive" || action === "trash") && localReadOnly(rowTarget)) return;
    const src = MS().source(rowTarget);
    const group = S.threads ? listGroups()?.find((g) => g.latest && sameMsg(g.latest, rowTarget.accountId, rowTarget.folder, rowTarget.uid)) : null;
    const targets = group?.items?.length ? group.items.map((item) => MS().source(item)) : [src];
    switch (action) {
      case "archive": return moveCurrent("archive", null, src);
      case "trash": return moveCurrent("trash", null, src);
      case "toggle-seen": {
        const nextSeen = rowAct.dataset.rowTargetSeen != null ? rowAct.dataset.rowTargetSeen === "1" : !rowTarget.seen;
        return runMailOperation("seen", targets, { value: nextSeen });
      }
      case "toggle-flagged": {
        const nextFlagged = rowAct.dataset.rowTargetFlagged != null ? rowAct.dataset.rowTargetFlagged === "1" : !rowTarget.flagged;
        return runMailOperation("flagged", targets, { value: nextFlagged });
      }
    }
    return;
  }
  const selectRow = t.closest("[data-select-mail]");
  if (selectRow) { e.preventDefault(); return selectMailRow(selectRow.dataset.selectMail,e.shiftKey); }
  const openRow = t.closest("[data-open]");
  if (openRow) {
    if (S.batchMode || e.metaKey || e.ctrlKey || e.shiftKey) { e.preventDefault(); const m=findMsg(rowSelection(openRow)); return m && selectMailRow(MS().key(m),e.shiftKey); }
    return openMessage(rowSelection(openRow), { reveal: false });
  }
  const threadItem = t.closest("[data-thread-open]");
  if (threadItem) {
    const [accountId, uid, ...folder] = threadItem.dataset.threadOpen.split("|");
    return openMessage({ accountId, uid: +uid, folder: folder.join("|") });
  }
  const goBtn = t.closest("[data-go]");
  if (goBtn) { setDrawerOpen(false); return go(goBtn.dataset.go); }
  const sw = t.closest("[data-switch]");
  if (sw) { setDrawerOpen(false); return go("INBOX", sw.dataset.switch); }
  const att = t.closest("[data-att]");
  if (att) {
    // 键盘回车/空格（detail === 0）立即预览；鼠标单击延迟触发快速预览以免与双击默认应用打开冲突。
    if (e.detail === 0) {
      previewMailAttachment(JSON.parse(att.dataset.attachmentSource), att).catch(fail);
    } else if (e.detail === 1 && window.MailBeaconAttachments?.showPreview) {
      clearTimeout(att._clickPreviewTimer);
      const timer = setTimeout(() => {
        att._clickPreviewTimer = null;
        previewMailAttachment(JSON.parse(att.dataset.attachmentSource), att).catch(fail);
      }, 180);
      timer?.unref?.();
      att._clickPreviewTimer = timer;
    }
    return;
  }
  const link = t.closest("[data-link]");
  if (link) {
    e.preventDefault();
    return invoke("open_link", { url: link.dataset.link }).catch(fail);
  }

  const contactRow = t.closest("[data-contact-id]");
  if (contactRow && S.contactsUi) {
    S.contactsUi.detail = { contact: Number(contactRow.dataset.contactId) };
    renderContactsList();
    return renderContactDetail();
  }
  const groupRow = t.closest("[data-group-id]");
  if (groupRow && S.contactsUi) {
    S.contactsUi.detail = { group: Number(groupRow.dataset.groupId) };
    renderContactsList();
    return renderContactDetail();
  }
  const btn = t.closest("[data-action]");
  if (!btn || btn.disabled) return;
  const m = findMsg(S.sel);
  if (btn.dataset.action.startsWith("bulk-") && !["bulk-clear","bulk-all","bulk-done"].includes(btn.dataset.action)) return bulkAction(btn.dataset.action.slice(5),btn);
  switch (btn.dataset.action) {
    case "retry-archive-dirs": return loadArchives(btn.dataset.accountId);
    case "dismiss-toast": $("#toast").hidden=true; return;
    case "delete-cancel": return finishDeleteConfirmation(false);
    case "delete-confirm": return finishDeleteConfirmation(true);
    case "bulk-clear": clearBatch({exit:false}); renderList(); $(".rows")?.focus(); return;
    case "bulk-done": clearBatch(); renderList(); $(".rows")?.focus(); return;
    case "bulk-all": return enterBatchMode(true);
    case "toggle-batch":
      if (S.batchMode) { clearBatch(); renderList(); $(".rows")?.focus(); }
      else enterBatchMode();
      return;
    case "shortcuts": setDrawerOpen(false); return openShortcuts();
    case "settings-stay": {
      const box = $("#overlay .settings-unsaved-confirm");
      if (box) box.hidden = true;
      return;
    }
    case "settings-discard-close": return closeOverlay();
    case "operation-details": return showOperationHistory();
    case "operation-undo": return undoLastOperation();
    case "operation-refresh": return refreshOperationSources(S.lastOperation?.items.map(m=>m.source)||[],S.lastRequest?.target,{action:S.lastRequest?.action,results:S.lastOperation?.items,forceRefresh:true});
    case "operation-retry": { const req=S.lastRequest, items=MO().retryItems(S.lastOperation); return req && runMailOperation(req.action,items,{value:req.value,target:req.target}); }
    case "toggle-settings-account": return toggleSettingsAccount(btn.closest(".settings-account"));
    case "retry-notify-folders": return loadNotifyFolders(btn.closest("[data-notify-account]").dataset.notifyAccount);
    case "refresh-body-cache": return refreshBodyCache(btn.closest(".body-cache-form").dataset.bodyCacheAccount);
    case "preview-body-cache-cleanup": return previewBodyCacheCleanup(btn.closest(".body-cache-form"));
    case "clear-body-cache": return clearBodyCache(btn.closest(".body-cache-form"));
    case "cancel-body-cache-cleanup": return cancelBodyCacheCleanup(btn.closest(".body-cache-form"));
    case "add-archive-dir": return addArchiveDir(btn.closest(".body-cache-form").dataset.bodyCacheAccount);
    case "remove-archive-dir": return removeArchiveDir(btn.closest(".body-cache-form").dataset.bodyCacheAccount, btn.dataset.path);
    case "choose-download-directory": return chooseAutoDownloadDirectory(btn.closest(".auto-download-form"));
    case "start-bulk-download": return startBulkDownload(btn.closest(".bulk-download-section"));
    case "cancel-bulk-download": return cancelBulkDownload(btn.closest(".bulk-download-section"));
    case "account-menu": return accountMenu(btn);
    case "compose": setDrawerOpen(false); return openCompose();
    case "compose-collapse": return collapseCompose(btn.closest('.compose-sheet'));
    case "compose-restore": return restoreComposeView();
    case "compose-expand": setComposeMode(btn.closest('.compose-sheet'), 'expanded'); return restoreComposeView(btn.closest('.compose-sheet'));
    case "compose-toggle-headers": {
      const sheet = btn.closest(".compose-sheet");
      if (sheet) {
        sheet.classList.toggle("inline-headers-open");
        syncComposeInlineSummary(sheet);
        updateDockedReplyPad();
        if (sheet.classList.contains("inline-headers-open")) $("#c-to", sheet)?.focus();
        else $("#c-body", sheet)?.focus();
      }
      return;
    }
    case "remove-recipient-chip": {
      const sheet = btn.closest(".compose-sheet");
      const input = sheet && $(`#${btn.dataset.field}`, sheet);
      if (!input) return;
      const targetRaw = btn.dataset.chipRaw || "";
      const remaining = parseRecipientChipsCompat(input.value).filter((c) => c.raw !== targetRaw).map((c) => c.raw);
      input.value = remaining.join(", ");
      renderRecipientFieldFeedback(sheet, input, { forceComplete: true });
      composeChanged(sheet);
      return;
    }
    case "compose-recovery-retry": return refreshComposeRecoveries();
    case "compose-next": {
      const sheet = btn.closest('.compose-sheet'), next = sheet._nextCompose;
      sheet._nextCompose = null;
      await saveDraftAndClose(sheet);
      if (!sheet.isConnected) return openCompose(next || {});
      sheet._nextCompose = next;
      return;
    }
    case "compose-close": return requestComposeClose();
    case "compose-continue": return hideComposeConfirmation(btn.closest(".sheet"));
    case "compose-confirm-add-att": {
      const sheet = btn.closest(".compose-sheet");
      hideComposeConfirmation(sheet);
      return pickComposeAttachments(sheet);
    }
    case "compose-discard": {
      const box = btn.closest(".compose-confirm");
      if (!box.hidden && box.dataset.kind === "discard") return discardCompose(btn.closest(".sheet"));
      return;
    }
    case "compose-save-draft": return saveDraftAndClose(btn.closest(".sheet"));
    case "suggest-pick": return pickSuggestion(btn.closest(".compose-sheet"), Number(btn.dataset.index));
    case "suggest-forget": return forgetSuggestion(btn.closest(".compose-sheet"), Number(btn.dataset.index));
    case "pick-contacts": return openContactPicker(btn.closest(".compose-sheet"));
    case "picker-close": return closeContactPicker(btn.closest(".compose-sheet"));
    case "picker-add": return addPickedRecipients(btn.closest(".compose-sheet"), btn.dataset.target);
    case "contacts": setDrawerOpen(false); return openContacts();
    case "rules": setDrawerOpen(false); return openRules();
    case "rule-new": case "rule-edit": case "rule-cancel": case "rule-delete": case "rule-up": case "rule-down":
    case "rule-cond-add": case "rule-cond-remove": case "rules-run": case "rule-folders-retry": return onRulesClick(btn);
    case "contact-new": S.contactsUi.detail = { contact: null }; renderContactsList(); return renderContactDetail();
    case "contact-save": return saveContact();
    case "contact-delete": btn.hidden = true; $('[data-action="contact-delete-confirm"]').hidden = false; return;
    case "contact-delete-confirm": return deleteContact();
    case "group-new": S.contactsUi.detail = { group: null }; renderContactsList(); return renderContactDetail();
    case "group-save": return saveGroup();
    case "group-delete": return deleteGroup();
    case "contacts-import": return importContacts();
    case "contacts-export": return exportContacts();
    case "fmt": return runFormat(btn.closest(".compose-sheet"), btn.dataset.cmd);
    case "popover-ok": return confirmComposePopover(btn.closest(".compose-sheet"));
    case "popover-cancel": {
      const sheet = btn.closest(".compose-sheet");
      hideComposePopover(sheet);
      return restoreSelection(sheet);
    }
    case "add-attachment": return pickComposeAttachments(btn.closest(".sheet"));
    case "remove-attachment": {
      const sheet = btn.closest(".sheet");
      const removed = (sheet._attachments || []).find((a) => window.MailPulseDraft.attachmentKey(a) === btn.dataset.key);
      if (removed?.kind === "file") invoke("release_attachments", { tokens: [removed.token] }).catch(() => {});
      sheet._attachments = window.MailPulseDraft.removeAttachment(sheet._attachments || [], btn.dataset.key);
      renderComposeAttachments(sheet);
      return composeChanged(sheet);
    }
    case "delete-local-draft": {
      if (!m) return;
      const ref = { accountId: m.accountId, receiveEpoch: m.receiveEpoch ?? 1, folder: m.folder, uid: m.uid, uidValidity: null, messageId: "" };
      try {
        await invoke("delete_draft", { draft: ref });
        dropDraftFromList(ref);
        if (isSel(m)) {
          ++openSeq;
          S.sel = null;
          S.msg = null;
        }
        draftSaved(ref);
        await loadFolders(m.accountId);
        if (S.folder === "__local_drafts") {
          const targetIds = S.acct === "all" ? S.accounts.map((x) => x.id) : [S.acct];
          const stillHasLocalDrafts = targetIds.some((id) =>
            (S.folders[id] || []).some((f) => f.path === "__local_drafts")
            || (S.lists.get(key(id, "__local_drafts")) || []).length > 0);
          if (!stillHasLocalDrafts) {
            S.folder = "INBOX";
            for (const id of targetIds) loadList(id, "INBOX");
          }
        }
        renderComposeDock();
        render();
      } catch (e) {
        fail(e);
      }
      return;
    }
    case "edit-draft": {
      if (!m || !S.msg) return;
      if (activeCompose()) { restoreComposeView(); return toast("请先保存并关闭当前草稿"); }
      if ($("#overlay .sheet")) return toast("请先关闭当前弹层");
      const view = S.msg, where = { ...selectionOf(m), receiveEpoch: m.receiveEpoch ?? view.receiveEpoch ?? 1, uidValidity: view.uidValidity ?? null };
      let picked = [], adopted = false;
      try {
        // 只取视图列出的附件；回复引用里的内嵌图片不是附件
        const indices = (view.attachments || []).map((a) => a.index);
        picked = indices.length ? await invoke("draft_attachments", { ...where, indices }) : [];
        if (activeCompose() || $("#overlay .sheet")) return;
        const draft = window.MailPulseDraft.draftFromView(view, where, picked);
        // 自己的草稿里有回执请求头，说明当时勾了「已读回执」
        draft.requestReceipt = !!view.receiptTo;
        // 草稿的 HTML 要放进主窗口的编辑器，先按白名单清理
        if (view.html) {
          const clean = await invoke("clean_html", { html: view.html, blockRemote: true });
          if (activeCompose() || $("#overlay .sheet")) return;
          draft.html = window.MailPulseEditor.unwrapOuterDiv(clean);
        }
        openCompose(draft);
        adopted = true;
        return;
      } catch (e) {
        return fail(e);
      } finally {
        if (!adopted && picked.length) releasePickedTokens(picked);
      }
    }
    case "compose-send-confirm": {
      const sheet = btn.closest(".compose-sheet");
      const kind = $(".compose-confirm", sheet)?.dataset.kind;
      return sendCompose({
        allowEmptySubject: kind === "send-without-subject" || !!sheet?._allowEmptySubject,
        allowMissingAttachment: kind === "send-without-attachment",
      });
    }
    case "compose-templates": return showComposePopover(btn.closest(".compose-sheet"), "templates");
    case "template-save": return saveTemplate(btn.closest(".compose-sheet"));
    case "compose-schedule": return showComposePopover(btn.closest(".compose-sheet"), "schedule");
    case "schedule-ok": return scheduleCompose(btn.closest(".compose-sheet"), X().fromLocalInput($("#c-send-at").value));
    case "receipt-send": return answerReceipt(true);
    case "receipt-ignore": return answerReceipt(false);
    case "outbox-send-now": return outboxAction("send-now");
    case "outbox-cancel": return outboxAction("cancel");
    case "outbox-reschedule": S.outboxEditing = `${m?.accountId}|${m?.uid}`; renderReader(); return $("#outbox-send-at")?.focus();
    case "outbox-reschedule-ok": return outboxAction("reschedule-ok");
    case "outbox-reschedule-cancel": S.outboxEditing = null; return renderReader();
    case "quote-images": {
      const sheet = btn.closest(".sheet");
      sheet._quoteRemoteImages = true;
      btn.hidden = true;
      return mountComposeQuote(sheet);
    }
    case "overlay-close": return requestOverlayClose();
    case "show-cc":
      document.querySelectorAll(".cc-row").forEach((x) => (x.hidden = false));
      btn.remove();
      return $("#c-cc").focus();
    case "send": return sendCompose();
    case "app-menu": return openApplicationMenu(btn);
    case "settings": setDrawerOpen(false); return openSettings();
    case "send-records": setDrawerOpen(false); return openSendRecords();
    case "snooze": return snoozeMessage(m);
    case "save-search": return editSmartView(S.activeSavedView);
    case "merge-list": return openNewMail();
    case "toggle-side-section": return toggleSideSection(btn.dataset.section, btn);
    case "toggle-folder-node": return toggleFolderNode(btn.dataset.folderNode, btn);
    case "create-folder": setDrawerOpen(false); return openCreateFolder(null, createFolderTargetAccount()?.id || null);
    case "search": return openMailSearch();
    case "search-close":
      resetProductivityNavigation();
      requestServerSearch();
      return render();
    case "clear-search-chip": {
      const chips = buildActiveFilterChipsCompat(S.searchFilters, searchChipOptions()) || [];
      const chip = chips[Number(btn.dataset.chipIndex)];
      if (!chip?.clearPatch) return;
      const patch = chip.clearPatch;
      if ("includeExcluded" in patch) S.searchIncludeExcluded = !!patch.includeExcluded;
      if ("scope" in patch && !S.activeSavedView) S.searchScope = window.MailBeaconSearch.resolveScope(S, patch.scope);
      for (const [k, val] of Object.entries(patch)) {
        if (k === "includeExcluded" || k === "scope") continue;
        S.searchFilters[k] = val;
        if (k === "starredOnly") S.searchFilters.flaggedOnly = !!val;
        if (k === "hasAttachment") S.searchFilters.attachmentOnly = !!val;
        if (k === "days" || k === "relativeDays") { S.searchFilters.relativeDays = val; if (!val) S.searchFilters.after = ""; }
      }
      reconcileBatchScope();
      requestServerSearch();
      renderList();
      return;
    }
    case "clear-search-filters": {
      S.searchFilters = {};
      S.searchIncludeExcluded = false;
      if (!S.activeSavedView) S.searchScope = defaultSearchScope();
      reconcileBatchScope();
      requestServerSearch();
      renderList();
      return;
    }
    case "quick-search-chip": {
      const kind = btn.dataset.chip;
      if (kind === "sender") {
        const q = $("#q");
        if (q) { q.value = "from:"; q.focus(); q.setSelectionRange?.(5, 5); }
        return;
      }
      if (kind === "attachment") S.searchFilters.attachmentOnly = true;
      else if (kind === "unread") S.searchFilters.unreadOnly = true;
      else if (kind === "starred") S.searchFilters.flaggedOnly = true;
      else if (kind === "days7") S.searchFilters.relativeDays = 7;
      reconcileBatchScope();
      requestServerSearch();
      renderList();
      return;
    }
    case "filter":
      S.filter = btn.dataset.filter || "all";
      return renderList();
    case "list-menu":
      return showMenu(btn, [
        { label: "保存为智能文件夹…", icon:"search", run: () => editSmartView(null) },
        { label: "按会话显示", check: S.threads, run: toggleThreads },
        "-",
        { label: S.batchMode ? "退出多选" : "多选邮件", icon: "checkAll", run: () => { if (S.batchMode) { clearBatch(); renderList(); } else enterBatchMode(); } },
        { label: "已加载邮件标为已读", icon: "checkAll", run: markAllRead },
        { label: "操作记录", icon: "clock", run: showOperationHistory },
        { label: "刷新", icon: "refresh", run: () => {
          const targets = S.acct === "all" ? S.accounts.map((a) => a.id) : [S.acct];
          for (const id of targets) { scheduleSidebarCounts({accountId:id,remote:true,force:true}); loadFolders(id); loadList(id, S.folder, { force: true, forceRefresh: true }); }
        } },
      ]);
    case "repair-test": return runAccountRepair(btn.closest('.account-repair-form'), 'test');
    case "repair-reconnect": return runAccountRepair(btn.closest('.account-repair-form'), 'reconnect');
    case "repair-password": {
      const input = btn.closest('.connection-password')?.querySelector('input');
      if (!input) return;
      input.type = input.type === 'password' ? 'text' : 'password';
      btn.textContent = input.type === 'password' ? '显示' : '隐藏';
      return;
    }
    case "toggle-proxy-password": {
      const input = btn.closest('.connection-password')?.querySelector('input[name="proxyPassword"]');
      if (!input) return;
      input.type = input.type === 'password' ? 'text' : 'password';
      btn.textContent = input.type === 'password' ? '显示' : '隐藏';
      return;
    }
    case "switch-detected-kind": {
      const wrap = btn.closest("#acct-form-wrap");
      const targetKind = btn.dataset.kind;
      if (wrap && targetKind) {
        const nf = switchAccountFormKind(targetKind, wrap);
        nf?.password?.focus?.();
      }
      return;
    }
    case "apply-provider-preset": {
      const domain = btn.dataset.domain;
      const preset = CUSTOM_OVERSEAS_PRESETS[domain];
      const wrap = btn.closest("#acct-form-wrap");
      if (!preset || !wrap) return;
      let targetForm = $("#acct-form", wrap);
      if (formKind !== "custom") {
        targetForm = switchAccountFormKind("custom", wrap);
      }
      if (!targetForm) return;
      if (formReceiveProtocol === "pop3") {
        if (preset.pop3Host && formControl(targetForm, "pop3Host")) formControl(targetForm, "pop3Host").value = preset.pop3Host;
        if (preset.pop3Port && formControl(targetForm, "pop3Port")) formControl(targetForm, "pop3Port").value = String(preset.pop3Port);
      } else {
        if (preset.imapHost && formControl(targetForm, "imapHost")) formControl(targetForm, "imapHost").value = preset.imapHost;
        if (preset.imapPort && formControl(targetForm, "imapPort")) formControl(targetForm, "imapPort").value = String(preset.imapPort);
      }
      if (preset.smtpHost && formControl(targetForm, "smtpHost")) formControl(targetForm, "smtpHost").value = preset.smtpHost;
      if (preset.smtpPort && formControl(targetForm, "smtpPort")) formControl(targetForm, "smtpPort").value = String(preset.smtpPort);
      updateAccountDomainAssist(targetForm);
      probeAccountFormProxy(targetForm);
      formControl(targetForm, "password")?.focus?.();
      return;
    }
    case "apply-suggested-proxy": {
      const row = btn.closest(".proxy-suggest-row");
      const form = btn.closest("form");
      if (!row?.dataset?.proxySuggest || !form) return;
      try {
        const suggestion = JSON.parse(row.dataset.proxySuggest);
        applySuggestionToFormControls(form, suggestion, { auto: false });
        row.hidden = true;
        if (suggestion.hasPassword) {
          const hint = $(".proxy-auto-hint", form);
          if (hint) {
            hint.textContent = "已填入代理地址与账号，请补充代理密码";
            hint.hidden = false;
          }
          formControl(form, "proxyPassword")?.focus?.();
        }
      } catch {}
      return;
    }
    case "apply-acct-proxy-retry": {
      const banner = btn.closest(".proxy-repair-banner");
      const form = btn.closest("#acct-form");
      if (!banner?.dataset?.proxySuggest || !form) return;
      try {
        const suggestion = JSON.parse(banner.dataset.proxySuggest);
        applySuggestionToFormControls(form, suggestion, { auto: false });
        banner.hidden = true;
        if (suggestion.hasPassword) {
          formControl(form, "proxyPassword")?.focus?.();
          return;
        }
        return submitAccount(form);
      } catch {}
      return;
    }
    case "apply-repair-proxy": {
      const banner = btn.closest(".proxy-repair-banner");
      const form = btn.closest(".account-repair-form");
      if (!banner?.dataset?.proxySuggest || !form) return;
      try {
        const suggestion = JSON.parse(banner.dataset.proxySuggest);
        applySuggestionToFormControls(form, suggestion, { auto: false });
        hideRepairProxyBanner(form);
        if (suggestion.hasPassword) {
          markAccountRepairDirty(form);
          const status = $(".connection-status", form);
          if (status) {
            status.hidden = false;
            status.textContent = "已填入代理地址，请补充代理密码后点击“保存并重连”。";
          }
          formControl(form, "proxyPassword")?.focus?.();
          return;
        }
        return runAccountRepair(form, "save");
      } catch {}
      return;
    }
    case "repair-account": setDrawerOpen(false); return openRepairFromTrigger(btn);
    case "check-mail": return checkMail();
    case "toggle-sidebar": return toggleSidebar();
    case "toggle-drawer": {
      const next = !isDrawerOpen();
      return setDrawerOpen(next, { restoreFocus: !next });
    }
    case "close-drawer": return setDrawerOpen(false, { restoreFocus: true });
    case "search-more": return requestServerSearch({ more: true });
    case "search-refresh": return requestServerSearch();
    case "saved-more": return moreSavedMessages();
    case "retry-history": return Promise.all((S.acct === "all" ? S.accounts.map(a => a.id) : [S.acct]).map(id => loadList(id, S.folder, { force: true, forceRefresh: true })));
    case "more": return loadList(S.acct, S.folder, { more: true });
    case "close": return guardComposeNavigation(() => { ++openSeq; S.sel = null; S.msg = null; S.attachmentPreviewMail = null; S.attachmentPreviewItem = null; return render(); });
    case "prev": return step(-1);
    case "next": return step(1);
    case "retry": {
      if (S.sel?.accountId && S.live[S.sel.accountId]?.state === "offline") {
        invoke("wake_offline_accounts", { accountId: S.sel.accountId }).catch(() => {});
      }
      return openMessage(S.sel, { forceOnline: true });
    }
    case "download-full": return openMessage(S.sel, { forceOnline: true, downloadFull: true });
    case "star": return m && setFlag(m, "flagged", !m.flagged);
    case "delete": return moveCurrent("trash");
    case "archive": return moveCurrent("archive");
    case "junk": {
      const role = folderInfo(m.accountId, m.folder)?.role;
      return moveCurrent(role === "junk" ? "inbox" : "junk", role === "junk" ? "INBOX" : null);
    }
    case "move-menu": return showMoveMenu(btn, m);
    case "msg-menu": return showMessageMenu(btn, m);
    case "show-person": return showPersonMenu(btn);
    case "copy-addr": return btn.dataset.addr && copyAddress(btn.dataset.addr);
    case "open-attachment-source-mail": {
      const src = S.attachmentPreviewItem?.source || (m && window.MailBeaconSearch?.source(m, S.msg));
      if (src) return openFromNotification(src);
      return;
    }
    case "attachment-preview-save": {
      if (S.attachmentPreviewItem) return attachmentOptions(false).onFileAction("save", S.attachmentPreviewItem).catch(fail);
      return;
    }
    case "attachment-preview-open": {
      if (S.attachmentPreviewItem && window.MailBeaconAttachments?.showPreview) {
        const items = attachmentCenter?.items || [];
        const foundIdx = items.findIndex((item) => sameAttachmentPreviewItem(item, S.attachmentPreviewItem));
        const list = foundIdx >= 0 ? items : [S.attachmentPreviewItem];
        const idx = foundIdx >= 0 ? foundIdx : 0;
        return window.MailBeaconAttachments.showPreview(list, idx, attachmentOptions(false), btn);
      }
      return;
    }
    case "save-all-attachments": {
      const v = S.msg;
      if (!m || !v?.attachments?.length) return;
      btn.disabled = true;
      let saved = 0, failed = 0;
      try {
        const base = {
          ...selectionOf(m),
          receiveEpoch: m.receiveEpoch ?? v.receiveEpoch ?? 1,
          uidValidity: v.uidValidity,
          localOnly: !!v.localOnly,
        };
        for (const a of v.attachments) {
          try {
            await invoke("save_attachment", { ...base, index: a.index });
            saved++;
          } catch { failed++; }
        }
        if (saved && !failed) toast(`已全部保存 ${saved} 个附件到「下载」`);
        else if (saved) toast(`已保存 ${saved} 个附件，${failed} 个保存失败`, true);
        else toast("附件保存失败", true);
      } finally {
        if (btn.isConnected) btn.disabled = false;
      }
      return;
    }
    case "reader-scroll-top": {
      const scroller = $("#reader .read-scroll");
      if (!scroller) return;
      cancelReaderScroll();
      const inner = $("#mail-frame")?.contentDocument?.scrollingElement;
      if (inner) {
        if (typeof inner.scrollTo === "function" && !prefersReducedMotion()) inner.scrollTo({ top: 0, behavior: "smooth" });
        else inner.scrollTop = 0;
      }
      if (typeof scroller.scrollTo === "function" && !prefersReducedMotion()) scroller.scrollTo({ top: 0, behavior: "smooth" });
      else scroller.scrollTop = 0;
      return;
    }
    case "reader-scroll-atts": {
      const atts = $("#reader .atts");
      atts?.scrollIntoView?.({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "nearest" });
      return;
    }
    case "reply": case "reply-all": case "forward": {
      const d = draftFor(btn.dataset.action);
      if (!d) return toast("邮件还在加载");
      const wantInline = btn.dataset.action !== "forward" && !e.shiftKey && !!$("#compose-host");
      return openCompose({ ...d, mode: wantInline ? "inline" : "expanded" });
    }
    case "show-images":
    case "always-images": {
      const v = S.msg;
      if (!m || !v) return;
      const msgKey = key(key(m.accountId, m.folder), m.uid);
      if (btn.dataset.action === "always-images") {
        const trustKey = senderImageTrustKey(v.from?.addr);
        if (trustKey) {
          S.showImages.add(trustKey);
          saveImagePrefs();
        } else {
          addShowImagesMessageKey(msgKey);
        }
      } else {
        addShowImagesMessageKey(msgKey);
      }
      setRemoteImageState(msgKey, { state: "loading", failed: 0, pending: 0 });
      return renderReader();
    }
    case "retry-images": {
      const v = S.msg;
      const frame = $("#mail-frame");
      const doc = frame?.contentDocument;
      if (!m || !v || !doc) return renderReader();
      const msgKey = key(key(m.accountId, m.folder), m.uid);
      readerImageAbort?.abort?.();
      const controller = typeof AbortController === "function" ? new AbortController() : null;
      readerImageAbort = controller;
      setRemoteImageState(msgKey, { state: "loading", failed: 0, pending: 0 });
      syncRemoteImageBarDom(msgKey);
      hydrateRemoteImages(doc, m.accountId, controller?.signal, {
        forceRetry: true,
        onStatus: (st) => {
          if (!isSel(m) || S.msg !== v) return;
          setRemoteImageState(msgKey, st);
          syncRemoteImageBarDom(msgKey);
          fitMailFrame(frame, doc);
          if (st.state === "loaded") {
            clearTimeout(readerImageHideTimer);
            const timer = setTimeout(() => {
              if (!isSel(m) || S.msg !== v) return;
              if (S.remoteImageStates.get(msgKey)?.state === "loaded") {
                setRemoteImageState(msgKey, { state: "done", failed: 0, pending: 0 });
                syncRemoteImageBarDom(msgKey);
              }
            }, 900);
            timer?.unref?.();
            readerImageHideTimer = timer;
          }
        },
      });
      return;
    }
  }
});

function onSearchOptionsChange(e) {
  if (e.target.id === "search-scope") S.searchScope = window.MailBeaconSearch.resolveScope(S, e.target.value);
  else if (e.target.id === "search-include-excluded") S.searchIncludeExcluded = e.target.checked;
  else if (e.target.dataset?.searchFilter) {
    const key = e.target.dataset.searchFilter;
    S.searchFilters[key] = e.target.type === "checkbox" ? e.target.checked : e.target.value;
    if ((key === "after" || key === "before") && S.searchFilters[key]) S.searchFilters.relativeDays = null;
  }
  else return;
  // Exit immediately; an in-flight search must never leave picks from its old scope active.
  reconcileBatchScope();
  requestServerSearch();
  renderList();
}
document.addEventListener("change", onSearchOptionsChange);

document.addEventListener("change", (e) => {
  const cacheForm = e.target.closest?.('.body-cache-form');
  if (cacheForm) {
    if (['cleanupPeriod', 'cleanupCustomDays'].includes(e.target.name)) bodyCacheCleanupChanged(cacheForm);
    else {
      markSettingsSubformDirty(cacheForm, true);
      renderBodyCacheCleanup(cacheForm.dataset.bodyCacheAccount);
    }
    return;
  }
  const repairForm = e.target.closest?.('.account-repair-form');
  if (repairForm) {
    if (e.target.name === 'proxyEnabled') {
      if (e.target.checked) {
        const hostEl = formControl(repairForm, 'proxyHost');
        const portEl = formControl(repairForm, 'proxyPort');
        if (hostEl && portEl && !hostEl.value.trim() && !portEl.value.trim()) {
          const acct = account(repairForm.dataset.accountRepair);
          const candidate = findLocalAccountProxySuggestion({
            kind: acct?.kind,
            email: acct?.email,
            targetHost: acct?.imapHost || acct?.pop3Host,
            excludeAccountId: acct?.id,
            allowAnyTarget: true,
          }) || (!lastDetectedProxySuggestion?.hasPassword ? lastDetectedProxySuggestion : null);
          if (candidate && !candidate.hasPassword && candidate.host && candidate.port) {
            const kindEl = formControl(repairForm, 'proxyKind');
            if (kindEl) kindEl.value = candidate.kind === 'http' ? 'http' : 'socks5';
            hostEl.value = String(candidate.host);
            portEl.value = String(candidate.port);
          }
        }
        hideRepairProxyBanner(repairForm);
      }
      syncProxyFields(repairForm);
    } else if (e.target.name === 'proxyClearPassword' && e.target.checked) {
      const proxyPass = formControl(repairForm, 'proxyPassword');
      if (proxyPass) proxyPass.value = '';
    }
    if (['proxyEnabled', 'proxyKind', 'proxyClearPassword', 'pop3Tls'].includes(e.target.name)) {
      markAccountRepairDirty(repairForm);
    }
    return;
  }
  if (e.target.name === "proxyEnabled" || e.target.name === "proxyKind") {
    const acctForm = e.target.form || e.target.closest?.("#acct-form");
    if (acctForm) {
      if (acctForm.dataset) {
        acctForm.dataset.proxyTouched = "true";
        delete acctForm.dataset.proxyAuto;
      }
      const hint = $(".proxy-auto-hint", acctForm);
      if (hint) hint.hidden = true;
      if (e.target.name === "proxyEnabled" && e.target.checked) {
        const hostEl = formControl(acctForm, "proxyHost");
        const portEl = formControl(acctForm, "proxyPort");
        if (hostEl && portEl && !hostEl.value.trim() && !portEl.value.trim()) {
          const email = formControl(acctForm, "email")?.value || "";
          const candidate = findLocalAccountProxySuggestion({ kind: formKind, email, allowAnyTarget: true })
            || (!lastDetectedProxySuggestion?.hasPassword ? lastDetectedProxySuggestion : null);
          if (candidate && !candidate.hasPassword && candidate.host && candidate.port) {
            const kindEl = formControl(acctForm, "proxyKind");
            if (kindEl) kindEl.value = candidate.kind === "http" ? "http" : "socks5";
            hostEl.value = String(candidate.host);
            portEl.value = String(candidate.port);
          }
        }
      }
      syncProxyFields(acctForm);
    }
    return;
  }
  if (e.target.id !== "receive-protocol") return;
  formReceiveProtocol = e.target.value === "pop3" ? "pop3" : "imap";
  const wrap = e.target.closest("#acct-form-wrap");
  const form = e.target.form;
  // 只恢复新表单仍有的字段；协议专属服务器字段使用各自的默认值。
  const keep = [...form.elements].filter((field) => field.name).map((field) => ({
    name: field.name, value: field.value, checked: field.checked,
  }));
  const wasTouched = form?.dataset?.proxyTouched === "true";
  const wasAuto = form?.dataset?.proxyAuto === "true";
  const prevEmail = formControl(form, "email")?.value || "";
  wrap.innerHTML = accountForm("", { email: prevEmail });
  const nextForm = $("#acct-form", wrap);
  for (const saved of keep) {
    const field = nextForm.elements.namedItem(saved.name);
    if (!field) continue;
    if (field.type === "checkbox") field.checked = saved.checked;
    else field.value = saved.value;
  }
  if (nextForm?.dataset) {
    if (wasTouched) nextForm.dataset.proxyTouched = "true";
    if (wasAuto && !wasTouched) nextForm.dataset.proxyAuto = "true";
  }
  syncProxyFields(nextForm);
  updateAccountDomainAssist(nextForm);
  $("#receive-protocol", wrap)?.focus();
});

document.addEventListener("submit", (e) => {
  if (e.target.matches?.(".account-repair-form")) {
    e.preventDefault();
    return runAccountRepair(e.target, "save");
  }
  if (e.target.matches?.(".rule-form")) {
    e.preventDefault();
    submitRule(e.target);
  } else if (e.target.id === "acct-form") {
    e.preventDefault();
    submitAccount(e.target);
  } else if (e.target.id === "folder-form") {
    e.preventDefault();
    submitFolder(e.target);
  } else if (e.target.matches(".alias-form")) {
    e.preventDefault();
    saveAccountAlias(e.target);
  } else if (e.target.matches(".signature-form")) {
    e.preventDefault();
    saveSignature(e.target);
  } else if (e.target.matches(".body-cache-form")) {
    e.preventDefault();
    saveBodyCache(e.target);
  } else if (e.target.matches(".auto-download-form")) {
    e.preventDefault();
    saveAutoDownload(e.target);
  }
});


// 组字中的拼音不参与搜索；部分输入法在 compositionend 后还会补发
// 相同内容的 input，只提交一次，避免重启已经排队的搜索。
let searchLocalTimer = 0;
function updateSearchQuery(input) {
  if (S.query === input.value) return;
  S.query = input.value;
  requestServerSearch();
  const activeCount = S.acct === "all"
    ? S.accounts.reduce((sum, a) => sum + (S.lists.get(key(a.id, S.folder))?.length || 0), 0)
    : (S.lists.get(key(S.acct, S.folder))?.length || 0);
  clearTimeout(searchLocalTimer);
  // Make provisional rows inert immediately, even in large folders. Keep
  // debouncing the expensive local filtering and reader highlighting.
  const delayList = activeCount > 250 && !S.results.get("__search")?.pending;
  if (!delayList) renderList();
  if (activeCount > 250) {
    searchLocalTimer = setTimeout(() => {
      searchLocalTimer = 0;
      if (!S.accounts.length) return;
      if (delayList) renderList();
      highlightReaderSearch();
    }, 60);
  } else {
    highlightReaderSearch();
  }
}

const composingTargets = new WeakSet();

document.addEventListener("compositionstart", (e) => {
  if (e.target && typeof e.target === "object") composingTargets.add(e.target);
  if (e.target?.id === "q") S.searchComposing = true;
});

document.addEventListener("compositionend", (e) => {
  if (e.target && typeof e.target === "object") composingTargets.delete(e.target);
  if (e.target?.id === "q") {
    S.searchComposing = false;
    updateSearchQuery(e.target);
    return;
  }
  if (e.target?.id === "c-picker-q") return filterContactPicker(e.target);
  if (e.target?.id === "contacts-q" && S.contactsUi) {
    S.contactsUi.query = e.target.value.trim();
    clearTimeout(S.contactsUi.timer);
    S.contactsUi.timer = setTimeout(() => refreshContacts({ detail: false }), 150);
    return;
  }
  if (RECIPIENT_FIELDS.has(e.target?.id)) {
    scheduleSuggest(e.target);
    const sheet = e.target.closest?.(".compose-sheet");
    if (sheet) {
      renderRecipientFieldFeedback(sheet, e.target);
      composeChanged(sheet);
    }
  }
});

document.addEventListener("input", (e) => {
  const aliasForm = e.target.closest?.(".alias-form");
  if (aliasForm) {
    updateAliasFormPreviewAndDirty(aliasForm);
    return;
  }
  const sigForm = e.target.closest?.(".signature-form");
  if (sigForm) {
    const savedSig = account(sigForm.dataset.signatureAccount)?.signature || "";
    const curSig = $("textarea", sigForm)?.value ?? "";
    markSettingsSubformDirty(sigForm, curSig !== savedSig);
    return;
  }
  const cacheForm = e.target.closest('.body-cache-form');
  if (cacheForm) {
    if (['cleanupPeriod', 'cleanupCustomDays'].includes(e.target.name)) bodyCacheCleanupChanged(cacheForm);
    else {
      markSettingsSubformDirty(cacheForm, true);
      renderBodyCacheCleanup(cacheForm.dataset.bodyCacheAccount);
    }
    return;
  }
  const repair = e.target.closest?.('.account-repair-form');
  if (repair) {
    if (e.target.name === 'proxyPassword' && e.target.value) {
      const clearCheck = formControl(repair, 'proxyClearPassword');
      if (clearCheck?.checked) clearCheck.checked = false;
    }
    markAccountRepairDirty(repair);
    return;
  }
  const downloadForm = e.target.closest(".auto-download-form");
  if (downloadForm) return autoDownloadChanged(downloadForm);
  const targetComposing = !!(e.isComposing || (e.target && typeof e.target === "object" && composingTargets.has(e.target)));
  if (e.target.id === "q") {
    if (targetComposing || S.searchComposing) return;
    updateSearchQuery(e.target);
  }
  if (RECIPIENT_FIELDS.has(e.target.id)) {
    if (targetComposing) return;
    scheduleSuggest(e.target);
    const sheet = e.target.closest?.(".compose-sheet");
    if (sheet) renderRecipientFieldFeedback(sheet, e.target);
  }
  if (e.target.id === "c-picker-q") {
    if (targetComposing) return;
    return filterContactPicker(e.target);
  }
  if (e.target.id === "contacts-q" && S.contactsUi) {
    if (targetComposing) return;
    S.contactsUi.query = e.target.value.trim();
    clearTimeout(S.contactsUi.timer);
    S.contactsUi.timer = setTimeout(() => refreshContacts({ detail: false }), 150);
    return;
  }
  const acctForm = e.target.closest?.("#acct-form");
  if (acctForm) {
    if (["proxyHost", "proxyPort", "proxyUsername", "proxyPassword"].includes(e.target.name)) {
      if (acctForm.dataset) {
        acctForm.dataset.proxyTouched = "true";
        delete acctForm.dataset.proxyAuto;
      }
      const hint = $(".proxy-auto-hint", acctForm);
      if (hint) hint.hidden = true;
      return;
    }
    if (["email", "imapHost", "pop3Host", "smtpHost"].includes(e.target.name)) {
      updateAccountDomainAssist(acctForm);
      const curEmail = formControl(acctForm, "email")?.value || "";
      const curHost = String(formControl(acctForm, "imapHost")?.value || formControl(acctForm, "pop3Host")?.value || "").trim();
      if (!hasIdentifiableOverseasTarget(formKind, curEmail, curHost)) {
        if (acctForm.dataset?.proxyAuto === "true" && acctForm.dataset?.proxyTouched !== "true") {
          clearAutoPrefilledProxy(acctForm);
        } else {
          const suggestRow = $(".proxy-suggest-row", acctForm);
          if (suggestRow) suggestRow.hidden = true;
        }
        clearTimeout(acctEmailProbeTimer);
        return;
      }
      if (e.target.name === "email" || e.target.name === "imapHost" || e.target.name === "pop3Host") {
        if (acctForm.dataset?.proxyTouched !== "true" && !formControl(acctForm, "proxyEnabled")?.checked) {
          const localSug = findLocalAccountProxySuggestion({ kind: formKind, email: curEmail, targetHost: curHost });
          if (localSug) {
            if (!localSug.hasPassword && localSug.sameProvider) {
              applySuggestionToFormControls(acctForm, localSug, { auto: true });
              const hint = $(".proxy-auto-hint", acctForm);
              if (hint) {
                hint.textContent = `已按现有同域名账户自动填入代理 ${formatProxySummary({ enabled: true, ...localSug })}`;
                hint.hidden = false;
              }
            } else {
              const suggestRow = $(".proxy-suggest-row", acctForm);
              if (suggestRow) {
                suggestRow.dataset.proxySuggest = JSON.stringify(localSug);
                const textEl = $(".proxy-suggest-text", suggestRow);
                if (textEl) textEl.textContent = formatProxySuggestionChip(localSug);
                suggestRow.hidden = false;
              }
            }
          }
        }
        clearTimeout(acctEmailProbeTimer);
        acctEmailProbeTimer = setTimeout(() => {
          acctEmailProbeTimer = null;
          probeAccountFormProxy(acctForm);
        }, 180);
        acctEmailProbeTimer?.unref?.();
      }
      return;
    }
  }
  const compose = e.target.closest?.(".compose-sheet");
  if (compose && !e.target.closest(".contact-picker")) composeChanged(compose);
});

document.addEventListener("change", (e) => {
  if (['c-receipt','c-followup','c-followup-delay'].includes(e.target.id)) {
    const compose = e.target.closest('.compose-sheet');
    if (compose) composeChanged(compose);
    return;
  }
  const ruleForm = e.target.closest?.(".rule-form");
  if (ruleForm?.matches?.(".rule-form") && S.rulesUi?.editing) return ruleFormChanged(ruleForm, e.target);
  if (e.target.matches?.("[data-rule-toggle]")) {
    const index = +e.target.closest("[data-rule-index]").dataset.ruleIndex;
    S.rulesUi.focus = { id: S.rules[index].id, action: "toggle" };
    return saveRules(S.rules.map((r, i) => (i === index ? { ...r, enabled: e.target.checked } : r)));
  }
  const prefs = prefsControls(e.target);
  if (prefs) return savePrefs(prefs);
  if (e.target.classList?.contains("bulk-download-inherit")) {
    return changeBulkDownloadInheritance(e.target.closest(".bulk-download-section"), e.target.checked);
  }
  const downloadForm = e.target.closest(".auto-download-form");
  if (downloadForm) return autoDownloadChanged(downloadForm);
  if (e.target.dataset?.memberId && S.contactsUi) return updateGroupMembers(e.target);
  const fmt = e.target.dataset?.fmt;
  if (fmt) {
    const sheet = e.target.closest(".compose-sheet");
    const select = e.target.tagName === "SELECT";
    if (sheet && e.target.value) runFormat(sheet, fmt, e.target.value, select ? { keepFocus: e.target } : undefined);
    return;
  }
  if (e.target.id !== "c-from") return;
  const sheet = e.target.closest(".sheet");
  const body = $("#c-body", sheet);
  const before = body.innerHTML;
  const next = window.MailPulseEditor.switchSignature(before, sheet._signatureBlock, account(e.target.value)?.signature || "");
  if (next.html !== before) {
    // 只替换签名节点，保留其余内容的光标位置和撤销记录；不支持时退回整体替换
    const node = body.querySelector("[data-mp-signature]");
    if (node && typeof node.insertAdjacentHTML === "function" && node.outerHTML === sheet._signatureBlock) {
      if (next.block) node.insertAdjacentHTML("afterend", next.block);
      node.remove();
    } else if (!node && sheet._signatureBlock === "" && typeof body.insertAdjacentHTML === "function") {
      body.insertAdjacentHTML("beforeend", next.block);
    } else {
      body.innerHTML = next.html;
    }
  }
  sheet._signatureBlock = next.block;
  composeChanged(sheet);
});

document.addEventListener("paste", (e) => {
  if (RECIPIENT_FIELDS.has(e.target?.id)) {
    const raw = e.clipboardData?.getData?.("text/plain") ?? "";
    const tokens = splitPastedRecipientsCompat(raw);
    if (tokens.length > 1 || /[\r\n\t;，；]/.test(raw)) {
      e.preventDefault();
      const input = e.target;
      const start = input.selectionStart ?? input.value.length;
      const end = input.selectionEnd ?? input.value.length;
      const combined = `${input.value.slice(0, start)}, ${tokens.join(", ")}, ${input.value.slice(end)}`;
      const merged = splitPastedRecipientsCompat(combined);
      input.value = merged.join(", ");
      const caret = input.value.length;
      input.setSelectionRange?.(caret, caret);
      const sheet = input.closest?.(".compose-sheet");
      if (sheet) {
        hideSuggestions(sheet);
        renderRecipientFieldFeedback(sheet, input, { forceComplete: true });
        composeChanged(sheet);
      }
      return;
    }
  }
  if (e.target.closest?.("#c-body")) return insertTransfer(e, e.clipboardData);
});

// 拖进编辑器的网页内容同样要清理（文件拖拽由 Tauri 接管，登记为附件）
let draggingInsideEditor = false;
document.addEventListener("dragstart", (e) => { if (S.batchMode && e.target.closest?.(".rows")) e.preventDefault(); draggingInsideEditor = !!e.target.closest?.("#c-body"); });
document.addEventListener("dragend", () => { draggingInsideEditor = false; });
document.addEventListener("drop", (e) => {
  if (!e.target.closest?.("#c-body")) return;
  // 编辑器内部拖动（移动选中的文字）交给浏览器原生处理
  if (draggingInsideEditor) { draggingInsideEditor = false; return; }
  // 插到放下的位置，而不是原来的光标处
  const range = document.caretRangeFromPoint?.(e.clientX, e.clientY);
  if (range && typeof window.getSelection === "function") {
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }
  return insertTransfer(e, e.dataTransfer);
});

// 字体、字号下拉框离开时回到提示项：下次再选同一项也会生效，也不会显示与光标处不符的值
document.addEventListener("focusout", (e) => {
  if (!applyingFormat && e.target.matches?.("select[data-fmt]")) {
    e.target.value = "";
    window.MailBeaconDropdown?.refresh?.(e.target);
  }
  if (RECIPIENT_FIELDS.has(e.target.id)) {
    const sheet = e.target.closest(".compose-sheet");
    if (sheet?._suggest?.input === e.target) hideSuggestions(sheet);
    if (sheet) renderRecipientFieldFeedback(sheet, e.target, { forceComplete: true });
  }
});

// 工具栏和应用菜单都保留原编辑焦点，让原生复制/粘贴仍作用于输入区。
document.addEventListener("mousedown", (e) => {
  if (e.target.closest?.('.compose-toolbar button, .recipient-suggest button, [data-action="app-menu"]')) e.preventDefault();
});

document.addEventListener("selectionchange", rememberSelection);

function onKey(e) {
  // 统一在最顶层拦截中文/日文输入法组合态（含 WebKit keyCode 229 及 compositionstart 活跃目标），
  // 防止按 Esc 取消拼音候选词或回车上屏时误关弹窗、写信窗或清空搜索。
  if (e.isComposing || e.keyCode === 229
      || (e.target && typeof e.target === "object" && composingTargets.has(e.target))
      || (e.target?.id === "q" && S.searchComposing)) return;
  if (window.MailImageLightbox?.isOpen?.()) return;
  if (["Enter", " "].includes(e.key) && e.target.closest?.("#app-menu")) return;
  if (e.key === "Escape" && accountDrag?.dragging) {
    e.preventDefault();
    finishAccountDrag(true);
    return;
  }
  const dragHandle = e.target?.closest?.(".account-drag-handle");
  if (dragHandle && !e.metaKey && !e.ctrlKey && !e.altKey && ["ArrowUp", "ArrowDown", "Home", "End"].includes(e.key)) {
    e.preventDefault();
    moveAccountByKeyboard(dragHandle, e.key);
    return;
  }
  if(e.key === "Escape")++mailAttachmentRequest;
  const productivitySheet=$("#overlay .productivity-sheet");
  if(productivitySheet && window.MailBeaconProductivity?.trapFocus(e,productivitySheet))return;
  if (window.MailBeaconAttachments?.previewActive()) return;
  // A drawer covers the current selection, including a docked reply. Leave
  // button activation and tree navigation to the sidebar, and Escape to the
  // normal overlay/drawer close order below.
  if (isDrawerOpen() && e.key !== "Escape" && !overlayHasContent()) {
    if (!e.metaKey && !e.ctrlKey && !e.altKey) handleSidebarTreeKey(e);
    return;
  }
  if (e.target?.id === "q" && e.key === "Enter" && !e.metaKey && !e.ctrlKey && !e.altKey) {
    const parsed = extractSearchSyntaxCompat(e.target.value, S.searchFilters);
    if (parsed?.extracted) {
      e.preventDefault();
      S.searchFilters = parsed.filters;
      if (e.target.value !== parsed.query) e.target.value = parsed.query;
      S.query = parsed.query;
      reconcileBatchScope();
      requestServerSearch();
      renderList();
      highlightReaderSearch();
      return;
    }
  }
  if ((e.key === 'Enter' || e.key === ' ') && !e.isComposing && !e.metaKey && !e.ctrlKey && !e.altKey && e.target.closest?.('[data-action="repair-account"]')) {
    e.preventDefault();
    return e.target.closest('[data-action="repair-account"]').click();
  }
  if (e.key !== " ") cancelReaderScroll();
  if (e.target.id === "outbox-send-at" && e.key === "Enter") {
    e.preventDefault();
    return outboxAction("reschedule-ok");
  }
  // 链接/表格输入框：Esc 只关输入框，回车确认
  const popover = e.target.closest?.(".compose-popover");
  if (popover && (e.key === "Escape" || e.key === "Enter") && !e.isComposing) {
    // 焦点在按钮上时回车就是点这个按钮
    if (e.key === "Enter" && e.target.tagName === "BUTTON") return;
    e.preventDefault();
    const sheet = popover.closest(".compose-sheet");
    if (e.key === "Enter") return confirmComposePopover(sheet, e.target);
    hideComposePopover(sheet);
    return restoreSelection(sheet);
  }
  // 收件人联想：方向键选择，回车或 Tab 确认，Esc 只关列表
  const suggestSheet = RECIPIENT_FIELDS.has(e.target.id) ? e.target.closest(".compose-sheet") : null;
  // keyCode 229：WebKit 里输入法确认的回车 isComposing 可能是 false
  if (suggestSheet?._suggest?.input === e.target && !e.isComposing && e.keyCode !== 229 && !e.metaKey && !e.ctrlKey) {
    const current = suggestSheet._suggest;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      current.index = (current.index + (e.key === "ArrowDown" ? 1 : -1) + current.items.length) % current.items.length;
      return renderSuggestions(suggestSheet);
    }
    if (e.key === "Enter" || (e.key === "Tab" && !e.shiftKey)) {
      e.preventDefault();
      return pickSuggestion(suggestSheet, current.index);
    }
    if (e.key === "Tab") hideSuggestions(suggestSheet);
    // Shift+Delete：键盘删除高亮的最近联系人
    if (e.key === "Delete" && e.shiftKey && current.items[current.index]?.kind === "recent") {
      e.preventDefault();
      return forgetSuggestion(suggestSheet, current.index);
    }
    if (e.key === "Escape") {
      e.preventDefault();
      return hideSuggestions(suggestSheet);
    }
  }
  // 通讯录选择器里按 Esc 只关选择器
  const picker = e.target.closest?.(".contact-picker");
  if (picker && e.key === "Escape") {
    e.preventDefault();
    return closeContactPicker(picker.closest(".compose-sheet"));
  }
  const shortcuts = $(".shortcut-sheet");
  if (shortcuts && e.key === "Tab") {
    e.preventDefault();
    const stops = [...shortcuts.querySelectorAll('button, [tabindex="0"]')];
    const index = stops.indexOf(document.activeElement);
    const next = e.shiftKey ? (index <= 0 ? stops.length - 1 : index - 1) : (index + 1) % stops.length;
    stops[next]?.focus();
    return;
  }
  const typing = e.target.closest?.("input, textarea, select, [contenteditable]");
  if (shortcuts && e.key === "?" && !typing && !e.metaKey && !e.ctrlKey && !e.altKey) {
    e.preventDefault();
    return closeOverlay();
  }
  const overlay = $("#overlay").innerHTML !== "";
  const row = e.target.closest?.(".row[data-open]");
  if (!overlay && row && (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10"))) {
    e.preventDefault();
    return showMessageMenu(row, rowSelection(row));
  }
  const sendShortcut = window.MailBeaconPlatform?.isSendShortcut(e)
    ?? (e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.repeat && e.key === "Enter");
  if (sendShortcut && canSendCompose(e.target, e.isComposing || e.keyCode === 229)) {
    e.preventDefault();
    return sendCompose();
  }
  if (e.key === "Escape") {
    hideReaderHint({ immediate: true });
    if (overlay) {
      const sheet = $(".compose-sheet", $('#overlay'));
      if (!sheet) return requestOverlayClose();
      e.preventDefault();
      if (sheet.dataset.busy === "true") return;
      return !$(".compose-confirm", sheet).hidden ? hideComposeConfirmation(sheet) : requestComposeClose();
    }
    if (isDrawerOpen()) {
      e.preventDefault();
      setDrawerOpen(false, { restoreFocus: true });
      return;
    }
    const inline = activeCompose();
    if (inline && inline.dataset.mode !== 'collapsed' && inComposeSheet(e.target, inline)) {
      e.preventDefault();
      if (inline.dataset.busy === "true") return;
      return !$('.compose-confirm', inline).hidden ? hideComposeConfirmation(inline) : requestComposeClose();
    }
    if (S.batchMode || S.batch.size) { e.preventDefault(); clearBatch(); renderList(); $(".rows")?.focus(); return; }
    if (S.searching) { resetProductivityNavigation(); requestServerSearch(); return render(); }
    if (S.sel) { e.preventDefault(); return guardComposeNavigation(() => { ++openSeq; S.sel = null; S.msg = null; return render(); }); }
  }
  if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.isComposing && e.keyCode !== 229) {
    const k = e.key.toLowerCase();
    const action = k === "n" ? (e.shiftKey ? "check-mail" : "compose") : !e.shiftKey && ({ f:"search", ",":"settings" })[k];
    if (action) {
      if (usesNativeMenu() && nativeMenuStarted) {
        // WebView2 can intercept Ctrl shortcuts before native menu delivery.
        // Reuse the same availability and pending guards for DOM key events.
        if (window.MailBeaconPlatform?.isWindows && e.ctrlKey && !e.metaKey) {
          e.preventDefault();
          if (!e.repeat) return runNativeMenuAction(action).catch(fail);
        }
        // WKWebView retains its native delivery without a duplicate action.
        return;
      }
      e.preventDefault();
      const modalSheet = overlay && !$("#overlay > .menu");
      if (modalSheet) { if (action === "compose") $("#c-body")?.focus(); return; }
      if (overlay) closeOverlay();
      if (action === "settings") return openSettings();
      if (!S.accounts.length) return;
      if (action === "check-mail") return checkMail();
      if (action === "compose") return openCompose();
      return openMailSearch();
    }
  }
  const activeSheet = activeCompose();
  const insideCompose = !!activeSheet && activeSheet.dataset.mode !== 'collapsed' && inComposeSheet(e.target, activeSheet);
  const listFocus = e.target.closest?.("#list");
  if (!typing && !overlay && !insideCompose && !e.isComposing && e.keyCode!==229 && !e.altKey && listFocus && (e.metaKey || e.ctrlKey) && e.key.toLowerCase()==="a") {
    e.preventDefault(); return enterBatchMode(true);
  }
  if (typing || overlay || insideCompose || e.metaKey || e.ctrlKey || e.altKey || e.isComposing || e.keyCode===229 || !S.accounts.length) return;
  if (handleSidebarTreeKey(e)) return;
  if (e.key === "?") {
    e.preventDefault();
    return openShortcuts();
  }
  if (S.batchMode) {
    // Toolbar buttons retain their native keyboard activation.
    if (listFocus && !row && !e.target.closest?.("[data-select-mail]") && e.target.closest?.("button") && [" ","Enter"].includes(e.key)) return;
    if (listFocus && [" ","Enter","ArrowDown","ArrowUp","j","k"].includes(e.key)) {
      e.preventDefault();
      const group = row && findMsg(rowSelection(row));
      const id = group ? MS().key(group) : e.target.closest?.('[data-select-mail]')?.dataset.selectMail;
      const index = selectionGroups().findIndex(g => MS().key(g.latest) === id);
      if ([" ","Enter"].includes(e.key)) { if (id && !e.repeat) selectMailRow(id,e.shiftKey); }
      else focusBatchRow(index < 0 ? 0 : index + (["ArrowDown","j"].includes(e.key) ? 1 : -1));
      return;
    }
    if (["r","a","f","e","s","u","Delete","Backspace","#"," ","Enter","j","k","ArrowDown","ArrowUp"].includes(e.key)) {
      e.preventDefault();
      if (listFocus && S.batch.size && ["e","s","u","Delete","Backspace","#"].includes(e.key))
        return bulkAction({e:"archive",s:"flagged",u:"seen",Delete:"trash",Backspace:"trash","#":"trash"}[e.key],e.target);
      return;
    }
  }
  if (S.batch.size && ["e","s","u","Delete","Backspace","#"].includes(e.key)) {
    if (listFocus) {
      e.preventDefault();
      return bulkAction({e:"archive",s:"flagged",u:"seen",Delete:"trash",Backspace:"trash","#":"trash"}[e.key],e.target);
    }
    // 重绘、移除行等可能让焦点落在 body；不能悄悄转成对旧阅读邮件的操作。
    const readerFocus = e.target.closest?.("#reader") || (e.target.ownerDocument && e.target.ownerDocument === $("#mail-frame")?.contentDocument);
    if (!readerFocus) { e.preventDefault(); return; }
  }
  const m = findMsg(S.sel);
  const click = (a) => $(`[data-action="${a}"]`)?.click();
  switch (e.key) {
    case " ": {
      if (e.isComposing || e.keyCode === 229 || !S.sel || !m) return;
      // 列表行也是 button；其他控件的空格仍用于原生点击、勾选等操作。
      if (!row && e.target.closest?.('button, a[href], summary, [role="button"], [role="checkbox"], [role="switch"]')) return;
      if (!$(".read-scroll", $("#reader") || document)) return;
      if (e.shiftKey) {
        const scrolled = !e.repeat && spaceBackward();
        if (scrolled || row) e.preventDefault();
        if (scrolled) hideReaderHint();
        return;
      }
      e.preventDefault();
      if (e.repeat) return;
      hideReaderHint();
      return spaceForward();
    }
    case "PageDown": case "PageUp": {
      const frameDoc = $("#mail-frame")?.contentDocument;
      if (!frameDoc || e.target?.ownerDocument !== frameDoc) return;
      const inner = frameDoc.scrollingElement;
      const innerScrollable = inner && inner.scrollHeight - inner.clientHeight > 1 && frameDoc.documentElement?.style?.overflowY !== "hidden";
      if (innerScrollable) return;
      const outer = $("#reader .read-scroll");
      if (!outer) return;
      e.preventDefault();
      cancelReaderScroll();
      const { viewportTop, viewportBottom } = readerSpaceGeometry($("#reader"), outer);
      const height = Math.min(outer.clientHeight, viewportBottom - viewportTop);
      const delta = Math.max(1, height * 0.9) * (e.key === "PageDown" ? 1 : -1);
      if (typeof outer.scrollBy === "function") outer.scrollBy({ top: delta, behavior: prefersReducedMotion() ? "auto" : "smooth" });
      else outer.scrollTop += delta;
      return;
    }
    case "ArrowDown": case "j": e.preventDefault(); hideReaderHint(); return step(1, { repeat: !!e.repeat });
    case "ArrowUp": case "k": e.preventDefault(); hideReaderHint(); return step(-1, { repeat: !!e.repeat });
    case "/": e.preventDefault(); return click("search");
    case "r": case "a": case "f": case "F":
      if (m && S.msg?.partial) return toast("邮件还在加载");
      // 点击会同步聚焦写信输入框，先取消默认输入，避免把快捷键字符写进正文或收件人。
      if (m) e.preventDefault();
      if (e.key === "r" && m && S.msg && $('#reader [data-action="reply"]') && !$('#reader [data-action="reply"]').disabled) hideReaderHint();
      return m && click({ r: "reply", a: "reply-all", f: "forward" }[e.key.toLowerCase()]);
    case "R": case "A": {
      if (m && S.msg?.partial) return toast("邮件还在加载");
      if (!m) return;
      e.preventDefault();
      if (e.key === "R" && S.msg && $('#reader [data-action="reply"]') && !$('#reader [data-action="reply"]').disabled) hideReaderHint();
      const d = draftFor(e.key === "R" ? "reply" : "reply-all");
      return d ? openCompose({ ...d, mode: "expanded" }) : toast("邮件还在加载");
    }
    case "e":
      if (m && $('#reader [data-action="archive"]') && !$('#reader [data-action="archive"]').disabled) hideReaderHint();
      return m && click("archive");
    case "s":
      if (e.repeat) return;
      if (m) e.preventDefault();
      if (m && m.folder !== "__outbox") hideReaderHint();
      return m && setFlag(m, "flagged", !m.flagged);
    case "u":
      if (e.repeat) return;
      if (m) e.preventDefault();
      return m && setFlag(m, "seen", !m.seen);
    case "Backspace": case "Delete": case "#": return m && click("delete");
  }
}
document.addEventListener("keydown", onKey);
watchReaderScrollInput(document);

function saveImagePrefs() {
  try {
    localStorage.setItem("mp.images", JSON.stringify([...S.showImages].filter((x) => typeof x === "string" && x.startsWith("from:") && x.slice(5).trim().length > 0)));
  } catch {}
}
function loadImagePrefs() {
  try {
    for (const x of JSON.parse(localStorage.getItem("mp.images") || "[]")) {
      if (typeof x === "string" && x.startsWith("from:") && x.slice(5).trim().length > 0) S.showImages.add(x);
    }
  } catch {}
}

// Durable productivity features share the existing navigation and compose paths.
let attachmentCenter = null, attachmentCenterScope = '', bufferTick = null, productivitySeq = 0, mailAttachmentRequest = 0, remindersRefreshInFlight = 0;
const attachmentMetadataVisited = new Set();
const terminalReminderVersions = new Map();
const TERMINAL_REMINDER_VERSIONS_CAP = 200;

function markAttachmentMetadataVisited(k) {
  if (!k) return;
  attachmentMetadataVisited.delete(k);
  attachmentMetadataVisited.add(k);
  while (attachmentMetadataVisited.size > ATTACHMENT_METADATA_VISITED_CAP) {
    const oldest = attachmentMetadataVisited.values().next().value;
    if (oldest === undefined) break;
    attachmentMetadataVisited.delete(oldest);
  }
}

function isActiveBufferRecord(r) {
  return !!r && ["buffered", "paused", "submitting", "prepared"].includes(r.status);
}

function bufferRecordTimestamp(r, now = Date.now()) {
  if (Number.isFinite(r?.updatedAt)) return r.updatedAt;
  if (Number.isFinite(r?.createdAt)) return r.createdAt;
  let seen = bufferTerminalSeenAt.get(r);
  if (seen === undefined) {
    seen = now;
    if (r && typeof r === "object") bufferTerminalSeenAt.set(r, seen);
  }
  return seen;
}

function pruneBufferRecords(now = Date.now()) {
  if (!Array.isArray(S.bufferRecords) || !S.bufferRecords.length) return;
  const active = [];
  const terminal = [];
  for (const r of S.bufferRecords) {
    if (!r) continue;
    if (isActiveBufferRecord(r)) {
      active.push(r);
    } else {
      const ts = bufferRecordTimestamp(r, now);
      if (now - ts < BUFFER_TERMINAL_TTL_MS) terminal.push({ r, ts });
    }
  }
  const maxTerminal = Math.max(0, BUFFER_RECORDS_CAP - active.length);
  const keptTerminal = terminal.length > maxTerminal
    ? terminal.slice().sort((a, b) => a.ts - b.ts).slice(-maxTerminal)
    : terminal;
  const keptSet = new Set([...active, ...keptTerminal.map((x) => x.r)]);
  const next = S.bufferRecords.filter((r) => keptSet.has(r));
  if (next.length !== S.bufferRecords.length) S.bufferRecords = next;
}

function isTerminalReminder(r) {
  return !!r && (r.state === "completed" || r.state === "cancelled");
}

function recordTerminalReminderVersion(id, version) {
  if (!id || !Number.isFinite(version) || version <= 0) return;
  const prev = terminalReminderVersions.get(id);
  if (prev !== undefined && prev > version) return;
  terminalReminderVersions.delete(id);
  terminalReminderVersions.set(id, version);
  while (terminalReminderVersions.size > TERMINAL_REMINDER_VERSIONS_CAP) {
    const oldest = terminalReminderVersions.keys().next().value;
    if (oldest === undefined) break;
    terminalReminderVersions.delete(oldest);
  }
}

function reminderTerminalTimestamp(r, now = Date.now()) {
  if (Number.isFinite(r?.updatedAt)) return r.updatedAt;
  if (Number.isFinite(r?.completedAt)) return r.completedAt;
  let seen = reminderTerminalSeenAt.get(r);
  if (seen === undefined) {
    seen = now;
    if (r && typeof r === "object") reminderTerminalSeenAt.set(r, seen);
  }
  return seen;
}

function pruneMailReminders({ now = Date.now(), keepTerminalIds = null } = {}) {
  if (!Array.isArray(S.mailReminders) || !S.mailReminders.length) return;
  const active = [];
  const terminal = [];
  for (const r of S.mailReminders) {
    if (!r) continue;
    if (!isTerminalReminder(r)) {
      const termVer = terminalReminderVersions.get(r.id);
      if (termVer !== undefined && Number.isFinite(r.version) && r.version <= termVer) continue;
      active.push(r);
    } else {
      recordTerminalReminderVersion(r.id, r.version);
      if (keepTerminalIds && keepTerminalIds.has(r.id)) {
        const ts = reminderTerminalTimestamp(r, now);
        if (now - ts < REMINDER_TERMINAL_TTL_MS) terminal.push({ r, ts });
      }
    }
  }
  const keptTerminal = terminal.length > REMINDER_TERMINAL_CAP
    ? terminal.slice().sort((a, b) => a.ts - b.ts).slice(-REMINDER_TERMINAL_CAP)
    : terminal;
  const keptSet = new Set([...active, ...keptTerminal.map((x) => x.r)]);
  const next = S.mailReminders.filter((r) => keptSet.has(r));
  if (next.length !== S.mailReminders.length) S.mailReminders = next;
}

function resetProductivityNavigation() {
  ++mailAttachmentRequest;
  clearTimeout(stepRepeatTimer); stepRepeatTimer = 0;
  clearTimeout(searchLocalTimer); searchLocalTimer = 0;
  clearTimeout(searchTimer); clearTimeout(searchRefreshTimer); ++S.searchSeq;
  S.searchComposing=false;
  S.attachmentPreviewMail=null;
  S.attachmentPreviewItem=null;
  if (S.searching && defaultSearchScope() !== "folder") S.searchScope = "folder";
  S.activeSavedView=null; S.savedSearchSpec=null; S.searching=false; S.query=''; S.searchFilters={}; S.searchPage=null; S.searchErrors=[]; S.results.delete('__search');
  visibleListSnapshot?.reset(); visibleListPending=0; visibleListArrivals=[]; renderedListKeys=[]; renderedListScope="";
  attachmentCenter?.dispose(); attachmentCenter=null; attachmentCenterScope='';
  window.MailBeaconAttachments?.closePreview();
}
async function refreshProductivity() {
  if(!window.MailBeaconProductivity)return;
  const seq=++productivitySeq;
  ++remindersRefreshInFlight;
  let results;
  try {
    results=await Promise.allSettled([invoke('list_saved_views'),invoke('list_mail_reminders',{accountId:null}),invoke('list_active_sends')]);
  } finally {
    remindersRefreshInFlight = Math.max(0, remindersRefreshInFlight - 1);
  }
  if(seq!==productivitySeq)return;
  const names=['智能文件夹','提醒','发送队列'];
  S.productivityError=results.map((r,i)=>r.status==='rejected'?`${names[i]}读取失败：${r.reason}`:'').filter(Boolean).join('；');
  if(results[0].status==='fulfilled'&&Array.isArray(results[0].value)) S.savedViews=results[0].value;
  if(results[1].status==='fulfilled'&&Array.isArray(results[1].value)) {
    const keepTerminalIds = new Set(S.mailReminders.filter(isTerminalReminder).map((r) => r.id));
    S.remindersLoaded=true;
    S.mailReminders=window.MailBeaconProductivity.mergeVersions(S.mailReminders,results[1].value).filter(r=>account(r.accountId));
    pruneMailReminders({ keepTerminalIds });
  }
  if(results[2].status==='fulfilled'&&Array.isArray(results[2].value)) {
    S.bufferRecords=window.MailBeaconProductivity.mergeVersions(S.bufferRecords,results[2].value).filter(r=>account(r.accountId));
    pruneBufferRecords();
  }
  renderSidebar(); renderList(); renderSendBuffer();
  if(S.productivityError)fail(S.productivityError);
}
function upsertReminder(record) {
  if(!record?.id)return;
  const ver = Number(record.version || 0);
  const prior=S.mailReminders.find(r=>r.id===record.id);
  if(prior && Number(prior.version || 0) > ver)return;
  const recordedTermVer = terminalReminderVersions.get(record.id);
  if (!isTerminalReminder(record) && recordedTermVer !== undefined && Number.isFinite(record.version) && record.version <= recordedTermVer) return;
  if (isTerminalReminder(record)) {
    recordTerminalReminderVersion(record.id, ver);
    if (remindersRefreshInFlight > 0) {
      reminderTerminalSeenAt.set(record, Date.now());
      S.mailReminders = S.mailReminders.filter(r => r.id !== record.id).concat(record);
      pruneMailReminders({ keepTerminalIds: new Set(S.mailReminders.filter(isTerminalReminder).map((r) => r.id)) });
    } else {
      S.mailReminders = S.mailReminders.filter(r => r.id !== record.id);
      pruneMailReminders();
    }
    return;
  }
  terminalReminderVersions.delete(record.id);
  S.mailReminders=S.mailReminders.filter(r=>r.id!==record.id).concat(record);
  pruneMailReminders({ keepTerminalIds: remindersRefreshInFlight > 0 ? new Set(S.mailReminders.filter(isTerminalReminder).map((r) => r.id)) : null });
}
async function refreshMailReminders() {
  ++remindersRefreshInFlight;
  try {
    const rows=await invoke('list_mail_reminders',{accountId:null});
    if(Array.isArray(rows)){
      const keepTerminalIds = new Set(S.mailReminders.filter(isTerminalReminder).map((r) => r.id));
      S.remindersLoaded=true;
      S.mailReminders=window.MailBeaconProductivity.mergeVersions(S.mailReminders,rows).filter(r=>account(r.accountId));
      pruneMailReminders({ keepTerminalIds });
    }
    renderSidebar(); renderList();
  }
  catch(error){fail(`提醒读取失败：${error}`);}
  finally { remindersRefreshInFlight = Math.max(0, remindersRefreshInFlight - 1); }
}
function openSmartView(id) {
  setDrawerOpen(false);
  const view=S.savedViews.find(v=>v.id===id); if(!view)return;
  return guardComposeNavigation(()=>{
    resetProductivityNavigation(); clearBatch(); ++openSeq; S.sel=null; S.msg=null;
    S.activeSavedView=id; S.savedSearchSpec=JSON.parse(JSON.stringify(view.spec)); S.searching=true;
    revealActiveNav({ acct: S.acct, folder: S.folder, savedViewId: id });
    const spec=view.spec; S.query=spec.query||''; S.searchScope=spec.scope==='all'?'all':'folder'; S.searchIncludeExcluded=spec.includeExcluded;
    S.searchFilters={unreadOnly:spec.unreadOnly,flaggedOnly:spec.flaggedOnly,attachmentOnly:spec.attachmentOnly,sender:spec.sender,relativeDays:spec.relativeDays,after:window.MailBeaconProductivity.dateInput(spec.after),before:window.MailBeaconProductivity.dateInput(spec.before?spec.before-1:null)};
    requestServerSearch(); render();
  });
}
async function editSmartView(id) {
  setDrawerOpen(false);
  const view=S.savedViews.find(v=>v.id===id);
  try {
    if(activeCompose()?.dataset.mode==='expanded')return toast('请先折叠当前草稿');
    const captureCurrent=()=>window.MailBeaconSearch.captureSpec({...S,searchScope:"folder"},S.accounts,S.folders);
    const initialSpec=view ? window.MailBeaconSearch.editSpec(view.spec,S.activeSavedView===view.id?S:{...S,query:view.spec.query,searchIncludeExcluded:view.spec.includeExcluded,searchFilters:{...view.spec,after:window.MailBeaconProductivity.dateInput(view.spec.after),before:window.MailBeaconProductivity.dateInput(view.spec.before?view.spec.before-1:null)}}) : window.MailBeaconSearch.captureSpec(S,S.accounts,S.folders);
    menuReturnFocus=document.activeElement;
    window.MailBeaconProductivity.editSavedView({overlay:$('#overlay'),view,initialSpec,invoke,captureCurrent,position:S.savedViews.length,onClose:closeOverlay,onSaved:async saved=>{
      closeOverlay(); S.savedViews=await invoke('list_saved_views'); if(saved)openSmartView(saved.id); else if(S.activeSavedView===id)go('INBOX'); else renderSidebar();
    }});
  }catch(error){fail(error);}
}
function snoozeMessage(message,existing=null) {
  const source=window.MailBeaconSearch?.source(message);
  if(!source || account(source.accountId)?.receiveProtocol==='pop3')return fail('请先完整同步这封 IMAP 邮件的身份');
  const candidates=S.threads && S.thread?.items?.some(m=>window.MailBeaconProductivity.sourceKey(m)===window.MailBeaconProductivity.sourceKey(source)) ? S.thread.items.filter(m=>m.accountId===source.accountId && m.folder.toUpperCase()==='INBOX') : [message];
  const sources=candidates.map(m=>window.MailBeaconSearch.source(m)).filter(Boolean);
  menuReturnFocus=document.activeElement;
  window.MailBeaconProductivity.snoozeDialog({overlay:$('#overlay'),title:`${message.subject||'无主题'}${sources.length>1?` · 当前会话 ${sources.length} 封`:''}`,onClose:closeOverlay,onSave:async dueAt=>{
    const outcomes=await Promise.allSettled(sources.map(source=>invoke('set_mail_snooze',{source,dueAt,id:existing?.id||null,expectedVersion:existing?.version??null,anchors:[]})));
    outcomes.forEach(r=>{if(r.status==='fulfilled')upsertReminder(r.value);});
    renderSidebar(); renderList();
    const failed=outcomes.filter(r=>r.status==='rejected');
    if(failed.length)throw new Error(`已设置 ${outcomes.length-failed.length} 封，失败 ${failed.length} 封：${failed.map(r=>r.reason).join('；')}`);
    toast('已设为稍后处理');
  }});
}
async function reminderAction(action,record) {
  if(action==='open'){
    if(record.kind==='followup'&&!record.source){await openSendRecords();return;}
    if(record.state==='orphaned'||!record.source)return fail('原邮件位置待确认，请在原邮箱中查找；不会打开可能重用的 UID');
    return openFromNotification(record.source);
  }
  const update=async dueAt=>{const next=await invoke('update_mail_reminder',{id:record.id,expectedVersion:record.version,action,dueAt:dueAt??null});upsertReminder(next);renderSidebar();renderList();};
  if(action==='reschedule')return window.MailBeaconProductivity.snoozeDialog({overlay:$('#overlay'),title:'修改提醒时间',initialDue:record.dueAt,onSave:update,onClose:closeOverlay});
  await update();
}
function sameAttachmentPreviewItem(a, b) {
  if (!a || !b) return false;
  return a.partId === b.partId
    && a.rawHash === b.rawHash
    && (a.parserVersion ?? null) === (b.parserVersion ?? null)
    && a.source?.accountId === b.source?.accountId
    && (a.source?.receiveEpoch ?? 1) === (b.source?.receiveEpoch ?? 1)
    && a.source?.folder === b.source?.folder
    && (a.source?.uidValidity ?? 0) === (b.source?.uidValidity ?? 0)
    && a.source?.uid === b.source?.uid;
}

async function previewAttachmentCenterMail(row) {
  const source = row?.source && window.MailBeaconSearch?.source(row.source);
  if (!source || S.folder !== "__attachments") return;
  if (activeCompose()?.dataset.mode === "expanded") return;
  return guardComposeNavigation(() => previewAttachmentCenterMailNow(row, source), source);
}
async function previewAttachmentCenterMailNow(row, source) {
  const existing = findMsg(source);
  S.attachmentPreviewItem = row ? { ...row, source: { ...source } } : null;
  S.attachmentPreviewMail = existing
    ? { ...existing }
    : {
        accountId: source.accountId,
        receiveEpoch: source.receiveEpoch,
        folder: source.folder,
        uidValidity: source.uidValidity,
        uid: source.uid,
        subject: row.subject || row.mailSubject || row.filename || "(无主题)",
        fromName: row.fromName || row.senderName || "",
        fromAddr: row.fromAddr || row.senderAddr || row.sender || "",
        date: row.messageDate || row.date || 0,
        seen: row.seen ?? true,
        flagged: !!row.flagged,
        attachment: true,
        localOnly: true,
      };
  const seq = ++openSeq;
  S.sel = { ...source, localOnly: true };
  S.msg = null;
  S.msgError = "";
  S.msgProgress = 0;
  S.msgTotal = null;
  S.thread = null;
  renderReader();
  try {
    const result = await invoke("get_message_ref", { source, localOnly: true });
    if (seq !== openSeq || !result?.message) return;
    S.msg = {
      ...result.message,
      source: { ...source },
      localOnly: true,
      snapshotAt: result.snapshotAt,
      receiveEpoch: source.receiveEpoch,
    };
    S.msgError = "";
  } catch (e) {
    if (seq !== openSeq) return;
    S.msgError = String(e);
  }
  if (seq === openSeq) renderReader();
}
function attachmentOptions(localOnly=false) {
  return {invoke,localOnly,formatDate:fmtDate,formatSize:fmtSize,accountName:id=>accountOptionLabel(account(id))||id,onError:fail,onPreviewChange:()=>syncNativeMenu(),
    onSelectRow:row=>previewAttachmentCenterMail(row),
    onSource:source=>openFromNotification(source),
    onFileAction:async(action,item)=>{const path=await invoke('indexed_attachment_action',{item:{source:item.source,partId:item.partId,rawHash:item.rawHash,parserVersion:item.parserVersion},action,localOnly});if(action==='save')toast(`已保存到下载：${path}`);},
    onMenu:(event,item)=>showMenu(event.target,[{label:'快速预览',icon:'search',run:()=>window.MailBeaconAttachments.showPreview([item],0,attachmentOptions(localOnly),event.target)},{label:'默认应用打开',icon:'file',run:()=>attachmentOptions(localOnly).onFileAction('open',item).catch(fail)},{label:'保存到下载',icon:'download',run:()=>attachmentOptions(localOnly).onFileAction('save',item).catch(fail)},{label:'返回原邮件',icon:'mail',run:()=>openFromNotification(item.source)}],{x:event.clientX,y:event.clientY})};
}
async function previewMailAttachment(ref,trigger) {
  // These sources have no IMAP mailbox generation. Keep the established file
  // opening path available to keyboard users, just as it is for a double click.
  if (["__local_drafts", "__outbox"].includes(ref.folder) || account(ref.accountId)?.receiveProtocol === "pop3") {
    return openAttachment(ref, trigger);
  }
  const request=++mailAttachmentRequest, overlayAtStart=$("#overlay")?.innerHTML, composeAtStart=activeCompose();
  const source=window.MailBeaconSearch.source(ref,ref); if(!source)throw new Error('附件所属邮件身份不完整，请重新打开邮件');
  const selection=JSON.stringify(S.sel),epoch=account(source.accountId)?.receiveEpoch;
  const items=await invoke('index_message_attachments',{source,localOnly:!!ref.localOnly});
  if(request!==mailAttachmentRequest||!trigger.isConnected||selection!==JSON.stringify(S.sel)||epoch!==account(source.accountId)?.receiveEpoch||overlayAtStart!==$("#overlay")?.innerHTML||composeAtStart!==activeCompose())return;
  const index=items.findIndex(item=>item.partId===ref.index);
  if(index<0)throw new Error('附件位置已变化，请重新打开邮件');
  window.MailBeaconAttachments.showPreview(items,index,attachmentOptions(!!ref.localOnly),trigger);
}
let reminderListScope = "";
function disposeAttachmentCenter() {
  if (!attachmentCenterScope) return;
  attachmentCenter?.dispose?.();
  attachmentCenter = null;
  attachmentCenterScope = "";
  S.attachmentPreviewItem = null;
}
function renderProductivityList() {
  if (S.searching || searchActive()) {
    disposeAttachmentCenter();
    reminderListScope = "";
    return false;
  }
  if (S.folder === '__attachments') {
    reminderListScope = "";
    const accounts=S.acct==='all'?S.accounts:S.accounts.filter(a=>a.id===S.acct);
    const targets=accounts.filter(a=>a.receiveProtocol!=='pop3').flatMap(a=>(S.folders[a.id]||[]).filter(f=>!['trash','junk','drafts'].includes(f.role)&&!f.path.startsWith('__')).map(f=>({accountId:a.id,receiveEpoch:a.receiveEpoch||1,folder:f.path})));
    const scope=JSON.stringify([S.acct,[...targets].sort((a,b)=>a.accountId.localeCompare(b.accountId)||a.folder.localeCompare(b.folder))]);
    if(!attachmentCenter || scope!==attachmentCenterScope){disposeAttachmentCenter();attachmentCenter=window.MailBeaconAttachments.mount({...attachmentOptions(),container:$('#list'),targets,accounts,onCollect:collectAttachmentMetadata,resetCollection:()=>attachmentMetadataVisited.clear()});attachmentCenterScope=scope;}
    return true;
  }
  disposeAttachmentCenter();
  if(!['__snoozed','__reminders'].includes(S.folder)){reminderListScope="";return false;}
  const remScope=`${S.acct}|${S.folder}`;
  const listEl=$('#list');
  const prevRemScroll=reminderListScope===remScope?(listEl?.querySelector?.('.reminder-items')?.scrollTop||0):0;
  listEl.innerHTML=`<div class="list-head" data-tauri-drag-region>${mobileDrawerButtonHtml()}<h1>${esc(folderTitle())}</h1><button class="icon-btn" data-productivity-action="refresh" aria-label="刷新提醒">${icon('refresh')}</button></div>${S.folder==='__reminders'?'<div class="reminder-tools"><button class="secondary" data-productivity-action="check">立即核对回复</button><button class="link" data-productivity-action="cancel-scan">取消核对</button></div><p class="list-note">只核对本机已同步范围，未完成同步时保持“待核对”；应用退出期间不会执行提醒。</p>':''}<div class="reminder-items">${window.MailBeaconProductivity.reminderList(S.mailReminders,{kind:S.folder==='__snoozed'?'snoozed':'followup',accountId:S.acct==='all'?null:S.acct,formatDate:t=>fmtDate(t,true),lookup:r=>findMsg(r.source)||S.bufferRecords.find(s=>s.id===r.sendRecordId),accountName:id=>accountOptionLabel(account(id))||id})}</div>`;
  reminderListScope=remScope;
  const remItems=listEl?.querySelector?.('.reminder-items');
  if(remItems&&prevRemScroll>0)remItems.scrollTop=prevRemScroll;
  return true;
}
async function collectAttachmentMetadata(targets,signal=null,progress=()=>{}) {
  const allowed=new Set(targets.map(t=>JSON.stringify([t.accountId,t.receiveEpoch,t.folder]))),seen=new Set();
  const candidates=[...S.lists.values()].flat().filter(m=>{const source=window.MailBeaconSearch.source(m);if(!source||!m.attachment||!allowed.has(JSON.stringify([m.accountId,m.receiveEpoch,m.folder])))return false;const k=window.MailBeaconProductivity.sourceKey(m);if(seen.has(k)||attachmentMetadataVisited.has(k))return false;seen.add(k);return true;}).slice(0,20);
  if(!candidates.length)return toast('本轮已检查当前已加载的附件摘要；未缓存正文的邮件请先下载，刷新后可重新检查。');
  let failed=0,processed=0;for(const m of candidates){if(signal?.aborted)return;try{await invoke('index_message_attachments',{source:window.MailBeaconSearch.source(m),localOnly:true});}catch{failed++;}markAttachmentMetadataVisited(window.MailBeaconProductivity.sourceKey(m));progress(++processed,candidates.length);}
  if(signal?.aborted)return;
  scheduleSidebarCounts();
  toast(`已检查 ${processed} 封本地邮件，${failed} 封需先下载正文；可再次点击继续下一批`,!!failed); attachmentCenter?.refresh();
}
function onSendRecord(record) {
  if(!record?.id)return;
  const previous=S.bufferRecords.find(r=>r.id===record.id);
  if(previous && (previous.version||0)>(record.version||0))return;
  if (!isActiveBufferRecord(record) && !Number.isFinite(record.updatedAt) && !Number.isFinite(record.createdAt)) {
    bufferTerminalSeenAt.set(record, Date.now());
  }
  S.bufferRecords=S.bufferRecords.filter(r=>r.id!==record.id).concat(record);
  pruneBufferRecords();
  renderSendBuffer();
  const sentFolder = record.status === "accepted" ? folderByRole(record.accountId, "sent")?.path : null;
  scheduleSidebarCounts({
    accountId: record.accountId,
    remote: record.status === "accepted" && record.copyStatus === "saved",
    force: true,
    ...(sentFolder ? { folders: [sentFolder] } : {}),
  });
  const copyTerminal = ['saved', 'not_applicable', 'notApplicable', 'skipped'].includes(record.copyStatus);
  if(record.status==='accepted'&&previous?.status!=='accepted'){toast(copyTerminal?'服务器已接受邮件':'服务器已接受邮件，已发送副本待同步');if(S.thread)S.thread.stale=true;}
  if(['unknown','rejected','paused'].includes(record.status)&&previous?.status!==record.status)toast(window.MailBeaconSendRecords.statusLabel(record),true);
}
function renderSendBuffer() {
  if(!window.MailBeaconProductivity||!document.body)return;
  if (isWindowSuspended()) {
    clearTimeout(bufferTick);
    bufferTick = null;
    suspendDirty.sendBuffer = true;
    return;
  }
  let stack=$('#send-buffer-stack');if(!stack){stack=document.createElement('div');stack.id='send-buffer-stack';stack.className='send-buffer-stack';stack.setAttribute('aria-label','发送队列');document.body.append(stack);}
  const active=S.bufferRecords.filter(r=>['buffered','paused','submitting'].includes(r.status));
  const signature=JSON.stringify(active.map(r=>[r.id,r.status,r.version]));
  if(stack.dataset.signature!==signature){stack.dataset.signature=signature;stack.innerHTML=window.MailBeaconProductivity.bufferMarkup(active);}
  for(const node of stack.querySelectorAll('[data-buffer-id]')){const r=active.find(r=>r.id===node.dataset.bufferId);if(r?.status==='buffered')$('.buffer-state',node).textContent=`${Math.max(0,Math.ceil((r.deadline-Date.now())/1000))} 秒后发送`;}
  clearTimeout(bufferTick);bufferTick=null;if(active.some(r=>r.status==='buffered'))bufferTick=setTimeout(renderSendBuffer,250);
}
async function bufferAction(action,record) {
  const explicitRestore = action === 'restore';
  if(action==='cancel'){
    const cancelled=await invoke('cancel_buffered_send',{sendId:record.id});onSendRecord(cancelled);
    if(cancelled.status!=='cancelled')return toast('发送已开始，未能撤销。请在发送记录中核对',true);
    record=cancelled;
    action='restore';
  }
  if(action==='restore'){
    const result=await invoke('restore_buffered_send',{sendId:record.id,includeAttachments:false});
    const status = (record?.status === 'rejected' || result.record?.status === 'rejected') ? 'rejected' : 'cancelled';
    const fromRecordsModal = explicitRestore && !!$('#overlay')?.querySelector?.('.send-records-sheet');
    const hasCompose = !!activeCompose();
    try {
      const idx = offerBufferedDraft(result.draftRef, result.record?.subject ?? record?.subject, {
        requestReceipt: result.requestReceipt,
        followupSeconds: result.followupSeconds,
        status,
        hasActiveCompose: fromRecordsModal && hasCompose,
        silentToast: fromRecordsModal && !hasCompose,
      });
      if (fromRecordsModal && !hasCompose && idx >= 0) {
        closeOverlay();
        await continueBufferedDraft(idx);
        if (activeCompose()) {
          toast(status === 'rejected' ? '已恢复为本地草稿，请修改后重新发送' : '已恢复草稿，可继续编辑');
        }
      }
    } finally {
      if(result.attachments?.length)await invoke('release_attachments',{tokens:result.attachments.map(a=>a.token)}).catch(()=>{});
    }
    return;
  }
  if(action==='sendNow'){const result=await invoke('send_buffered_now',{sendId:record.id,expectedVersion:record.version});onSendRecord(result);}
}
async function productivityClick(event) {
  const t=event.target;
  const saved=t.closest('[data-saved-action]');
  if(saved){event.preventDefault();if(saved.dataset.savedAction==='open')await openSmartView(saved.dataset.savedId);else await editSmartView(saved.dataset.savedId);return true;}
  const reminder=t.closest('[data-reminder-action]');
  if(reminder){event.preventDefault();const record=S.mailReminders.find(r=>r.id===reminder.closest('[data-reminder-id]').dataset.reminderId);if(record)try{await reminderAction(reminder.dataset.reminderAction,record);}catch(error){fail(error);}return true;}
  const buffer=t.closest('[data-buffer-action]');
  if(buffer){event.preventDefault();if(buffer.disabled)return true;buffer.disabled=true;const record=S.bufferRecords.find(r=>r.id===buffer.closest('[data-buffer-id]').dataset.bufferId);try{if(record)await bufferAction(buffer.dataset.bufferAction,record);}catch(error){fail(error);}finally{buffer.disabled=false;}return true;}
  const action=t.closest('[data-productivity-action]')?.dataset.productivityAction;
  if(action){event.preventDefault();try{if(action==='refresh')await refreshMailReminders();else if(action==='check'){toast('正在核对已同步范围…');const rows=await invoke('check_mail_reminders',{accountId:S.acct==='all'?null:S.acct});if(Array.isArray(rows))rows.forEach(upsertReminder);renderSidebar();renderList();}else if(action==='cancel-scan'){await Promise.all((S.acct==='all'?S.accounts:S.accounts.filter(a=>a.id===S.acct)).map(a=>invoke('cancel_mail_reminder_scan',{accountId:a.id})));toast('已请求取消核对');}}catch(error){fail(error);}return true;}
  return false;
}
function onTrayCompose() {
  markWakingFromBackend();
  return runNativeMenuAction("compose").catch(fail);
}
document.addEventListener('visibilitychange', onDocumentVisibilityChange);

// ---------------------------------------------------------------------------
// 启动
// ---------------------------------------------------------------------------
(async function boot() {
  syncWindowSuspensionState({ forceDataset: true });
  loadImagePrefs();
  S.ui = loadUiPrefs();
  const railExpand = $("#rail-expand");
  if (railExpand) railExpand.innerHTML = icon("sidebar");
  applyLayout();
  const splitter = $("#list-splitter");
  splitter?.addEventListener("pointerdown", startListResize);
  splitter?.addEventListener("dblclick", resetListWidth);
  bindLinkPreviewEvents($("#reader"));
  $("#side-hotzone")?.addEventListener("mouseenter", () => setRailPeek(true));
  $("#sidebar")?.addEventListener("mouseleave", () => setRailPeek(false));
  if (typeof window.addEventListener === "function") {
    let windowResizeListRaf = 0;
    window.addEventListener("resize", () => {
      applyLayout();
      if (!windowResizeListRaf) {
        const run = () => { windowResizeListRaf = 0; updateListWindow(); };
        windowResizeListRaf = typeof requestAnimationFrame === "function" ? requestAnimationFrame(run) : setTimeout(run, 16);
      }
    });
    window.addEventListener("online", () => {
      invoke("notify_network_change").catch(() => {});
    });
    window.addEventListener("focus", () => {
      scheduleOfflineAccountsWake();
    });
  }
  if (typeof MutationObserver === "function" && $("#overlay")) {
    new MutationObserver(() => { if (overlayHasContent()) finishBatchDrag(true); }).observe($("#overlay"), {childList:true});
  }
  loadThreadPrefs();
  loadReceiptPrefs();
  void initReaderTranslation();
  const notificationDelivery = window.MailBeaconNotificationOpen?.createDelivery({
    invoke, open: sel => openFromNotification(sel), onError: fail,
  });
  await listen("tray-compose", () => onTrayCompose());
  await Promise.all([
    initNativeMenu(),
    listen("main-window-visibility", (e) => onBackendWindowVisibility(e.payload)),
    listen("mail", (e) => onMailEvent(e.payload)),
    listen("body-cache-cleared", e => onBodyCacheCleared(e.payload)),
    listen("attachments-dropped", (e) => onAttachmentsDropped(e.payload)),
    listen("outbox", (e) => onOutboxEvent(e.payload)),
    listen("sidebarCounts", (e) => onSidebarCountsEvent(e.payload)),
    listen("send-record-changed", e => { onSendRecord(e.payload); window.MailBeaconSendRecords?.changed(); }),
    listen("mail-reminder-changed", e => { upsertReminder(e.payload); scheduleRender(); }),
    listen("attachment-preview-closed", e => window.MailBeaconAttachments?.nativeClosed(e.payload)),
    listen("open-mail", (e) => notificationDelivery?.receive(e.payload)),
  ]);
  refreshOutbox();
  // 设置在 savePrefs 里也会补读；这里提前读好，打开设置时显示的就是已保存的值
  loadPrefsOnce().then(() => syncPrefsForm()).catch((e) => console.warn("读取设置失败", e));
  const snap = await invoke("snapshot");
  if (!backendVisibilityEventSeen) {
    backendWindowVisible = snap.windowVisible ?? true;
    syncWindowSuspensionState({ forceDataset: true });
  }
  S.accounts = snap.accounts;
  S.accountOrderCommitted = S.accounts.map((a) => a.id);
  refreshComposeRecoveries();
  refreshProductivity();
  S.autoDownloads = { ...(snap.autoDownloads || {}), ...S.autoDownloads };
  S.bulkDownloads = { ...(snap.bulkDownloads || {}), ...S.bulkDownloads };
  for (const [id, l] of Object.entries(snap.live)) {
    S.live[id] = { state: l.state || "connecting", detail: l.detail, unread: l.unread, receiveEpoch: account(id)?.receiveEpoch ?? 1 };
    if (l.inbox?.length) {
      const inbox = l.inbox.map((m) => internMessage(m, l.flagsRevision));
      S.lists.set(key(id, "INBOX"), inbox);
      loadPreviews(id, "INBOX", inbox);
    }
  }
  if (S.accounts.length === 1) S.acct = S.accounts[0].id;
  scheduleSidebarCounts();
  for (const a of S.accounts) loadFolders(a.id);
  // 首屏先用后台缓存的第一页快速显示；本地索引里已经有整个文件夹时，
  // 这里接着把完整列表读出来（读本地库，不碰网络）
  for (const id of S.acct === "all" ? S.accounts.map((a) => a.id) : [S.acct]) loadList(id, S.folder, { fromBoot: true });
  updateBadge();
  render();
  // Cold-start notification activation waits for listeners, accounts and the
  // initial view. A newer live click wins if it arrives during this handshake.
  await notificationDelivery?.ready();
})();

// 第一次添加账号后从欢迎页切到三栏
const _render = render;
render = function () {
  if (isWindowSuspended()) {
    cancelScheduledRender();
    suspendDirty.render = true;
    return;
  }
  if (S.accounts.length && $("#sidebar").hidden) leaveWelcome();
  _render();
};
