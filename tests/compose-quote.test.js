const test = require('node:test');
const assert = require('node:assert/strict');
const { createQuote, composeBody, previewDocument, sanitizeCss, sanitizeStyleBlock, safeUrl } = require('../ui/compose-quote.js');

test('a plain-text reply preserves the original text with quoted lines', () => {
  const quote = createQuote({ text: '原文第一行\r\n\r\n第二行', header: '小李写道：' });
  assert.equal(quote.rich, false);
  assert.equal(composeBody('谢谢\n会按时到场。', quote).body, '谢谢\n会按时到场。\n\n小李写道：\n> 原文第一行\n> \n> 第二行');
});

test('an absent quote keeps ordinary new mail plain text', () => {
  assert.deepEqual(composeBody('新邮件\n<hello>', null), { body: '新邮件\n<hello>', htmlBody: null });
});

test('HTML-only messages fail closed to an escaped plain fallback without a browser parser', () => {
  const quote = createQuote({ html: '<script>bad()</script><b>原文</b>', text: '原文', header: 'A <a@example.test> 写道：' });
  assert.equal(quote.rich, false);
  assert.doesNotMatch(quote.html, /<script|<b>/);
  assert.match(quote.html, /原文/);
});

test('rich replies escape typed content and preserve complete original HTML separately', () => {
  const quote = { rich: true, html: '<div class="mailpulse-original"><table><tr><td style="color:red">原邮件</td></tr></table></div>', text: '原邮件', header: 'A <a@example.test> 写道：' };
  const result = composeBody('收到 <不是标签>\n第二行 & 确认', quote);
  assert.equal(result.body, '收到 <不是标签>\n第二行 & 确认\n\nA <a@example.test> 写道：\n> 原邮件');
  assert.match(result.htmlBody, /收到 &lt;不是标签&gt;<br>第二行 &amp; 确认/);
  assert.match(result.htmlBody, /A &lt;a@example.test&gt; 写道：/);
  assert.match(result.htmlBody, /<table><tr><td style="color:red">原邮件<\/td><\/tr><\/table>/);
  assert.doesNotMatch(result.htmlBody, /&gt; 原邮件/);
});

test('quote preview denies scripts, forms and remote content by default', () => {
  const quote = { html: '<div class="mailpulse-original">内容</div>' };
  const preview = previewDocument(quote);
  assert.match(preview, /default-src 'none'/);
  assert.match(preview, /img-src data: cid:/);
  assert.doesNotMatch(preview, /img-src[^;]*https:/);
  assert.match(preview, /form-action 'none'/);
  assert.match(previewDocument(quote, { allowRemoteImages: true }), /img-src data: cid: https: http:/);
});

test('safe URLs retain original links and embedded image formats but reject executable URLs', () => {
  assert.equal(safeUrl('https://example.test/path?a=1&b=2', false), true);
  assert.equal(safeUrl('mailto:hello@example.test', false), true);
  assert.equal(safeUrl('data:image/png;base64,iVBORw0KGgo=', true), true);
  assert.equal(safeUrl('cid:original-logo', true), true);
  for (const value of ['javascript:alert(1)', 'java\nscript:alert(1)', 'data:text/html,hi', 'file:///tmp/private', 'blob:secret']) assert.equal(safeUrl(value, false), false, value);
  assert.equal(safeUrl('data:image/svg+xml,<svg onload="bad()"/>', true), false);
});

test('safe CSS keeps table layout, text formatting and media queries', () => {
  const css = 'table { border-collapse: collapse; width: 100% } .notice, td b { color: #234; font-weight: bold } @media (max-width: 600px) { .notice { padding: 8px } }';
  const result = sanitizeCss(css);
  assert.match(result, /border-collapse: collapse/);
  assert.match(result, /font-weight: bold/);
  assert.match(result, /@media \(max-width: 600px\)/);
});

test('quoted styles drop dark-only conditions and preserve the remaining media restriction', () => {
  const css = '.amount{color:#fff}';
  assert.equal(sanitizeStyleBlock(css, 'only screen and (prefers-color-scheme: dark)'), null);
  assert.deepEqual(sanitizeStyleBlock(css, '(prefers-color-scheme: dark), screen and\n\t(max-width: 600px)'), {
    css: '.mailpulse-original .amount {color:#fff}', media: 'screen and (max-width: 600px)',
  });
  for (const media of ['print', '(prefers-color-scheme: light)', 'not all and (prefers-color-scheme: dark)', '']) {
    assert.deepEqual(sanitizeStyleBlock(css, media), { css: '.mailpulse-original .amount {color:#fff}', media });
  }
  assert.equal(sanitizeStyleBlock(css, 'screen\x07and (min-width: 10px)'), null);
});

test('quoted style media never bypasses CSS scoping, nested dark filtering or declaration sanitization', () => {
  const dark = '@media (prefers-color-scheme: dark){p{color:#fff}}';
  assert.equal(sanitizeStyleBlock(dark, 'screen'), null);
  assert.deepEqual(sanitizeStyleBlock(dark + 'p{color:red;background:url(javascript:bad())}', 'print'), {
    css: '.mailpulse-original p {color:red}', media: 'print',
  });
});

test('CSS removes imports, executable legacy properties and unsafe URL schemes including escapes', () => {
  const css = '@import "https://tracking.example/style.css"; p { color:red; width:expression(alert(1)); behavior:url(x.htc); background:url(javascript:alert(1)); }';
  const result = sanitizeCss(css);
  assert.doesNotMatch(result, /@import|expression|behavior|javascript/i);
  assert.match(result, /color:red/);
  assert.equal(sanitizeCss('background: u\\72l(javascript:alert(1))', true), '');
  assert.equal(sanitizeCss('-moz-binding: url(https://example.test/x.xml)', true), '');
});

test('CSS scopes original body and document selectors away from the new reply', () => {
  const result = sanitizeCss('body { color:red } html body .item, h1 { font-size: 20px } @media screen { table { width: 300px } }');
  assert.match(result, /\.mailpulse-original\s*\{ color:red \}/);
  assert.match(result, /\.mailpulse-original \.item, \.mailpulse-original h1/);
  assert.match(result, /@media screen\s*\{\s*\.mailpulse-original table/);
  assert.doesNotMatch(result, /(?:^|\})\s*body\s*\{/);
});

test('quoted plain text and headers are escaped in preview', () => {
  const quote = createQuote({ text: '<img src=x onerror=bad()> & 原文', header: 'Someone' });
  assert.match(previewDocument(quote), /&lt;img src=x onerror=bad\(\)&gt; &amp; 原文/);
});

test('CID collection reads image URLs, decodes URI IDs, and ignores ordinary text', () => {
  const { cssCids } = require('../ui/compose-quote.js');
  assert.deepEqual(cssCids('background: url("cid:logo%40example.test"); background-image:url(cid:second); content:"cid:not-an-image"'), ['logo@example.test', 'second']);
  assert.deepEqual(cssCids('content: "cid:ignored"; background: url(https://example.test/a.png)'), []);
});

test('CSS preserves punctuation inside strings and safely quoted image URLs', () => {
  const result = sanitizeCss('font-family: "Some; Font"; color: red; background: url("https://example.test/a.png?v=1;2")', true);
  assert.match(result, /font-family: "Some; Font"/);
  assert.match(result, /background: url\("https:\/\/example.test\/a.png\?v=1;2"\)/);
});

test('image URLs cannot inject quotes, markup or CSS delimiters into wrapper backgrounds', () => {
  for (const url of ['https://example.test/x";color:red', 'https://example.test/<x>', 'https://example.test/\\bad']) assert.equal(safeUrl(url, true), false);
});

test('inert parsing preserves body attributes without rewriting quoted text or CSS', () => {
  const { inertSource } = require('../ui/compose-quote.js');
  const input = '<html><head><style>p:before{content:"<body>"}</style></head><body style="color:red" title="<body>quoted"><p>正文</p></body></html>';
  assert.equal(inertSource(input), '<html><head><style>p:before{content:"<body>"}</style></head><mailpulse-body style="color:red" title="<body>quoted"><p>正文</p></mailpulse-body></html>');
});

test('CID-looking text inside a CSS content string is not an image reference', () => {
  const { cssCids } = require('../ui/compose-quote.js');
  assert.deepEqual(cssCids('content: "url(cid:not-an-image)"; background:url(cid:actual)'), ['actual']);
});

test('escaped CSS quotes do not turn content text into CID references', () => {
  const { cssCids } = require('../ui/compose-quote.js');
  assert.deepEqual(cssCids(String.raw`content: "escaped \" url(cid:fake)"; background:url(cid:actual)`), ['actual']);
  assert.deepEqual(cssCids(String.raw`background:u\72l("cid:escaped-function")`), ['escaped-function']);
});


test('deeply nested mail CSS is bounded without losing adjacent ordinary rules', () => {
  const css = 'p { color:green }' + '@media screen {'.repeat(6000) + 'p { color:red }' + '}'.repeat(6000) + 'td { padding:8px }';
  const result = sanitizeCss(css);
  assert.match(result, /color:green/);
  assert.match(result, /padding:8px/);
  assert.doesNotMatch(result, /color:red/);
});

test('oversized stylesheets and declarations are discarded without partial CSS', () => {
  const large = 'a'.repeat(1024 * 1024 + 1);
  assert.equal(sanitizeCss('p { font-family:' + large + ' }'), '');
  assert.equal(sanitizeCss('font-family:' + large, true), '');
});

test('an unexpected HTML parser failure preserves the plain quote and allows composing', () => {
  const previous = globalThis.DOMParser;
  globalThis.DOMParser = class { parseFromString() { throw new RangeError('parser depth exceeded'); } };
  try {
    const quote = createQuote({ html: '<p>原文</p>', text: '原文', header: '对方写道：' });
    assert.equal(quote.rich, false);
    assert.equal(quote.text, '原文');
    assert.match(composeBody('收到', quote).body, /> 原文/);
  } finally {
    if (previous === undefined) delete globalThis.DOMParser; else globalThis.DOMParser = previous;
  }
});

test('rich reply HTML is used as the HTML body, with or without a quote', () => {
  const reply = '<div><b>粗体</b>回复</div>';
  const alone = composeBody('粗体回复', null, reply);
  assert.equal(alone.body, '粗体回复');
  assert.match(alone.htmlBody, /<b>粗体<\/b>回复/);
  assert.match(alone.htmlBody, /^<!doctype html>/);

  // 测试环境没有浏览器 HTML 解析器，直接构造已清理过的引用
  const rich = { rich: true, html: '<p>原文</p>', text: '原文', header: '在某时，A 写道：' };
  const withRich = composeBody('粗体回复', rich, reply);
  assert.match(withRich.htmlBody, /<b>粗体<\/b>回复[\s\S]*<blockquote[^>]*>[\s\S]*原文/);
  assert.match(withRich.body, /粗体回复\n\n在某时，A 写道：\n> 原文/);

  const plain = createQuote({ html: '', text: '纯文本 <原文>', header: 'A 写道：' });
  const withPlain = composeBody('回复', plain, reply);
  assert.match(withPlain.htmlBody, /<b>粗体<\/b>回复/);
  assert.match(withPlain.htmlBody, /纯文本 &lt;原文&gt;/, '纯文本引用在 HTML 里必须转义');
  assert.doesNotMatch(withPlain.htmlBody, /<原文>/);
});

test('canonical tracker URL normalization and endpoint rules match Rust parity and guardrails', () => {
  const {
    normalizeRemoteImageUrl,
    isKnownOpenTrackerUrl,
  } = require('../ui/compose-quote.js');

  // normalizeRemoteImageUrl: /// rejection, empty/template host rejection, spaces in path/query, userinfo & IPv6
  assert.equal(normalizeRemoteImageUrl('///evil.example/a.gif'), '');
  assert.equal(normalizeRemoteImageUrl('//'), '');
  assert.equal(normalizeRemoteImageUrl('https://'), '');
  assert.equal(normalizeRemoteImageUrl('https:///foo/bar.png'), '');
  assert.equal(normalizeRemoteImageUrl('https://{{domain}}/pixel.gif'), '');
  assert.equal(normalizeRemoteImageUrl('https://%7bhost%7d/pixel.gif'), '');
  assert.equal(normalizeRemoteImageUrl('//a.co/x.png'), 'https://a.co/x.png');
  assert.equal(normalizeRemoteImageUrl('https://cdn.example.com/my photo.jpg?a=1 2'), 'https://cdn.example.com/my photo.jpg?a=1 2');
  assert.equal(
    normalizeRemoteImageUrl('https://wx.mail.qq.com/info/report?func=1&items={{xmuin}}'),
    'https://wx.mail.qq.com/info/report?func=1&items={{xmuin}}'
  );

  // Known open trackers (existing apex+subdomains, userinfo/IPv6, raw space, and all corpus-verified endpoints)
  const trackers = [
    'https://emltrk.com/v2/abc',
    'https://s3.emltrk.com/v2/abc?f=1&i=2',
    'https://awstrack.me/I0/123',
    'https://user:pass@t.awstrack.me/I0/123',
    'https://[::1]/track/open?id=1',
    'https://cdn.example.com/track/open?name=my email',
    'https://eoapxl.com/p/1',
    'https://mmstat.com/g.gif',
    'https://ac.mmstat.com/g.gif',
    'https://abc.open.kit-mail2.com/123',
    'https://suredeliverses.com/api/webhook?upn=1',
    'https://sub.qcloudmail.com/api/webhook?id=1',
    'https://wx.mail.qq.com/info/report?func=1&items={{xmuin}}',
    'https://mail.qq.com/cgi-bin/do?action=read&kv=123',
    'https://mail.qq.com/cgi-bin/do?ACTION=open',
    'https://mail.qq.com/cgi-bin/get_buss_card?kvstring=abc',
    'https://rl.mail.qq.com/cgi-bin/getinvestigate?kvclick=1',
    'https://work.weixin.qq.com/wework_admin/report?q=1&type=2',
    'https://outsideapple.apple.com/img/APPLE_EMAIL_LINK/spacer4.gif?a=1',
    'https://c.apple.com/img/APPLE_EMAIL_LINK/spacer2.gif?v=2',
    'https://xp.apple.com/report/2/its_mail',
    'https://notifications.google.com/g/img/TOKEN.gif',
    'https://notifications.google.com/g/proof/img/TOKEN.gif',
    'https://notifications.googleapis.com/email/t/abc',
    'https://rover.ebay.com/roveropen/0/123/456',
    'https://suite4-cn.emarsys.net/img/TOKEN.gif',
    'https://track.smtp2go.net/open/TOKEN/1.gif',
    'https://email.ambushdesign.com/pub/as?_ei_=abc&_ri_=def',
    'https://kbas1.cgbchina.com.cn/s.html?uid=1',
    'https://kcart.alipay.com/web/bi.do?BIProfile=1',
    'https://t.myvisualiq.net/impression_pixel?id=1',
    'https://tapestry.tapad.com/tapestry/1?x=1',
    'https://ping.mm.taou.com/maimai/recall/email.jpg?m=1',
  ];
  for (const url of trackers) {
    assert.equal(isKnownOpenTrackerUrl(url), true, `expected tracker: ${url}`);
  }

  // Legitimate non-tracker URLs MUST NOT match
  const legitimate = [
    'https://rescdn.qqmail.com/qqmail/images/emailDownloadErweima.png',
    'https://mail.qq.com/cgi-bin/getqqicon?uin=123',
    'https://mail.qq.com/cgi-bin/do?other=1',
    'https://exmail.qq.com/cgi-bin/setting_qrcode_card',
    'https://appleseedcdn.apple.com/sp/assets/open/notices/banner.png',
    'https://giffgaffltd-mid-prod2-res.adobe-campaign.com/res/tracking/abc.png',
    'https://fakeawstrack.me/logo.png',
    'https://emarsys.net/img/logo.png',
    'https://email.example.com/pub/as?_ei_=onlyone',
    'https://ris.res-x.com/image.aspx?id=1',
    'https://nnfp.jss.com.cn/allow/service/getEwmImg.do?id=1',
  ];
  for (const url of legitimate) {
    assert.equal(isKnownOpenTrackerUrl(url), false, `must not flag legit URL: ${url}`);
  }
});

test('tracking pixel HTML/DOM rules strip QQ countKv, off-screen CSS, srcset trackers, Webpower, .html, Litmus CSS and unhooked hidden ancestors while preserving responsive/dark-mode images', () => {
  const {
    stripRemoteTrackingPixelsHtml,
    isRemoteTrackingPixelImg,
    sanitizeCss,
  } = require('../ui/compose-quote.js');

  // 1. QQ Mail countKv + bottomErweima + dark-mode logo + Litmus CSS beacon
  const qqHtml = [
    '<style>@media print { #_t { background-image: url("https://abc123.emltrk.com/v2/abc?f=1&i=2"); } } .keep { background: url("https://cdn.example.com/bg.png"); content: "url(https://abc123.emltrk.com/v2/keep-str)"; }</style>',
    '<img class="countKv" style="position:absolute; left:-10000px; top:-10000px;" src="https://wx.mail.qq.com/info/report?func=1&amp;items={{xmuin}}">',
    '<img class="countKv" style="position:absolute; left:-10000px; top:-10000px;" src="https://unknown.example.com/beacon.gif">',
    '<img class="bottomErweima" style="width:100%; display:none;" src="https://rescdn.qqmail.com/qqmail/images/emailDownloadErweima.png" alt="">',
    '<img class="dark-mode-show" width="36" height="36" alt="GitHub" style="display:none" src="https://cdn.mcauto-images-production.sendgrid.net/logo.png">',
  ].join('');

  const cleaned = stripRemoteTrackingPixelsHtml(qqHtml);
  assert.doesNotMatch(cleaned, /wx\.mail\.qq\.com\/info\/report/);
  assert.doesNotMatch(cleaned, /unknown\.example\.com\/beacon\.gif/);
  assert.match(cleaned, /background-image:\s*none/, 'Litmus CSS beacon replaced with none');
  assert.match(cleaned, /cdn\.example\.com\/bg\.png/, 'legitimate CSS background preserved');
  assert.match(cleaned, /abc123\.emltrk\.com\/v2\/keep-str/, 'quoted CSS content string untouched');
  assert.match(cleaned, /emailDownloadErweima\.png/, 'bottomErweima preserved');
  assert.match(cleaned, /dark-mode-show/, 'dark-mode logo preserved');

  // sanitizeCss strips Litmus CSS beacons in both rules and inline declarations
  const quoteCss = sanitizeCss('@media print { #_t { background-image: url(\'https://abc.emltrk.com/v2/abc\'); } } .bg { background: url("//cdn.example.com/hero.png"); }');
  assert.doesNotMatch(quoteCss, /emltrk\.com/);
  assert.match(quoteCss, /background-image:\s*none/);
  assert.match(quoteCss, /https:\/\/cdn\.example\.com\/hero\.png/);
  assert.equal(sanitizeCss('background-image: url("https://abc.emltrk.com/v2/abc")', true), 'background-image: none');

  // 2. Off-screen variants, ! important whitespace, min-width vs width declaration order, visibility:collapse, opacity:0%, srcset, HTML entities
  const edgeHtml = [
    '<img class="x" style="margin-left: -9999px ! important" src="https://t.example/mleft.gif">',
    '<img class="x" style="margin-top: -600px" src="https://t.example/mtop.gif">',
    '<img class="x" style="text-indent: -9999px" src="https://t.example/tindent.gif">',
    '<img class="x" style="clip: rect(0, 0, 0, 0)" src="https://t.example/clip.gif">',
    '<img class="x" style="clip-path: inset(50%)" src="https://t.example/clippath.gif">',
    '<img style="position:fixed; right:6000px" src="https://t.example/fixedright.gif">',
    '<img style="width: 1px ! important; height: 1px ! important;" src="https://t.example/imp.gif">',
    '<img style="visibility: collapse" src="https://t.example/collapse.gif">',
    '<img style="opacity: 0%" src="https://t.example/op0.gif">',
    '<img src="https://cdn.example/ok.png" srcset="https://cdn.example/1x.png 1x, https://s1.awstrack.me/I0/123 2x">',
    '<img src="https&#58;//mail.qq.com/cgi-bin/do?action=open&#x26;kv=1">',
    '<img style="border:0; height:1;" src="https://unknown.example/single-axis.gif">',
    '<img src="http://edm.nike.com.cn/x/p/?opaque123" width="5" height="5" alt="">',
    '<img src="https://unknown.example/open.html?id=1">',
    // Must KEEP:
    '<img style="min-width:100px; width:1px; height:1px" src="https://cdn.example/minw-wins.png">',
    '<img style="position:absolute; left:-10000px" alt="Accessible Banner" src="https://cdn.example/offscreen-alt.png">',
    '<a href="https://example.com"><img style="position:absolute; left:-10000px" src="https://cdn.example/offscreen-linked.png"></a>',
    '<img width="1" height="45" src="https://cdn.example/spacer-1x45.gif">',
    '<img width="700" height="1" src="https://cdn.example/divider-700x1.png">',
    '<img width="5" height="5" src="https://cdn.apple.com/corner-5x5.png" alt="">',
    '<img src="https://ris.res-x.com/image.aspx?id=42">',
    '<img src="https://nnfp.jss.com.cn/allow/service/getEwmImg.do?id=42">',
    '<a href="https://example.com"><img height="1" src="https://cdn.example/linked-1px.png"></a>',
  ].join('');
  const cleanedEdge = stripRemoteTrackingPixelsHtml(edgeHtml);
  for (const dropped of [
    'mleft.gif', 'mtop.gif', 'tindent.gif', 'clip.gif', 'clippath.gif', 'fixedright.gif',
    'imp.gif', 'collapse.gif', 'op0.gif', 'awstrack.me', 'mail.qq.com/cgi-bin/do',
    'single-axis.gif', 'edm.nike.com.cn/x/p/', 'open.html',
  ]) {
    assert.ok(!cleanedEdge.includes(dropped), `expected stripped: ${dropped}`);
  }
  for (const kept of [
    'minw-wins.png', 'offscreen-alt.png', 'offscreen-linked.png',
    'spacer-1x45.gif', 'divider-700x1.png', 'corner-5x5.png',
    'image.aspx', 'getEwmImg.do', 'linked-1px.png',
  ]) {
    assert.ok(cleanedEdge.includes(kept), `expected preserved: ${kept}`);
  }

  // 3. DOM ancestor checks: unhooked hidden single-img wrapper vs hooked responsive / font-size:0 / td height:0
  const makeNode = (tagName, attrs = {}, children = [], text = '') => {
    const node = {
      tagName: tagName.toUpperCase(),
      localName: tagName.toLowerCase(),
      attributes: attrs,
      children,
      parentElement: null,
      textContent: text,
      getAttribute: (k) => (k in attrs ? attrs[k] : null),
      hasAttribute: (k) => k in attrs,
    };
    for (const c of children) c.parentElement = node;
    return node;
  };

  // Unhooked hidden div + single img -> stripped
  const imgHiddenUnhooked = makeNode('img', { src: 'https://unknown.example/p.gif' });
  makeNode('div', { style: 'visibility:hidden;' }, [imgHiddenUnhooked]);
  assert.equal(isRemoteTrackingPixelImg(imgHiddenUnhooked), true);

  // Unhooked overflow:hidden;height:0 + 3x1 img -> stripped
  const img3x1 = makeNode('img', { src: 'https://unknown.example/g.gif', width: '3', height: '1', alt: '' });
  makeNode('div', { style: 'width:auto;line-height:0;font-size:0;height:0;overflow:hidden' }, [img3x1]);
  assert.equal(isRemoteTrackingPixelImg(img3x1), true);

  // Off-screen ancestor -> stripped
  const imgOffAnc = makeNode('img', { src: 'https://unknown.example/off.gif' });
  makeNode('div', { class: 'wrap', style: 'position:absolute;left:-10000px' }, [imgOffAnc]);
  assert.equal(isRemoteTrackingPixelImg(imgOffAnc), true);

  // Hooked responsive container -> PRESERVED
  const imgResponsive = makeNode('img', { src: 'https://gnv.apple.com/photo.jpg' });
  makeNode('div', { class: 'm-container', style: 'display:none' }, [imgResponsive]);
  assert.equal(isRemoteTrackingPixelImg(imgResponsive), false, 'hooked responsive container must be preserved');

  // font-size:0 container -> PRESERVED
  const imgFontZero = makeNode('img', { src: 'https://cdn.example.com/photo.jpg' });
  makeNode('td', { style: 'font-size:0;line-height:0;' }, [imgFontZero]);
  assert.equal(isRemoteTrackingPixelImg(imgFontZero), false, 'font-size:0 container must never be treated as hidden');

  // Bare td height:0 without overflow:hidden -> PRESERVED
  const imgTdHeightZero = makeNode('img', { src: 'https://cdn.example.com/photo.jpg' });
  makeNode('td', { height: '0', style: 'height:0;' }, [imgTdHeightZero]);
  assert.equal(isRemoteTrackingPixelImg(imgTdHeightZero), false, 'bare td height:0 without overflow:hidden must be preserved');

  // Multi-image unhooked hidden container -> PRESERVED
  const imgMulti1 = makeNode('img', { src: 'https://cdn.example.com/1.jpg' });
  const imgMulti2 = makeNode('img', { src: 'https://cdn.example.com/2.jpg' });
  makeNode('div', { style: 'display:none' }, [imgMulti1, imgMulti2]);
  assert.equal(isRemoteTrackingPixelImg(imgMulti1), false, 'multi-img hidden container must be preserved');
});
