const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const readUi = (file) => fs.readFileSync(path.join(__dirname, '..', 'ui', file), 'utf8');

const styleCss = readUi('style.css');
const productivityCss = readUi('productivity.css');
const composeSessionCss = readUi('compose-session.css');
const aboutCss = readUi('about.css');
const allCss = [styleCss, productivityCss, composeSessionCss, aboutCss].join('\n');

test('VIS-1: light and dark theme blocks define complete surface and semantic tokens', () => {
  const requiredTokens = [
    '--paper',
    '--elevated',
    '--accent',
    '--accent-soft',
    '--accent-light',
    '--muted',
    '--border',
    '--btn-hover',
    '--chip-hover',
    '--focus-ring',
    '--shadow-pop',
    '--hud-bg',
    '--hud-border',
  ];

  const darkStart = styleCss.indexOf('@media (prefers-color-scheme: dark)');
  assert.ok(darkStart > 0, 'expected dark mode media query in ui/style.css');
  const lightSection = styleCss.slice(0, darkStart);
  const darkSection = styleCss.slice(darkStart, darkStart + 2600);

  for (const token of requiredTokens) {
    assert.match(lightSection, new RegExp(`${token}\\s*:`), `missing ${token} in :root`);
    assert.match(darkSection, new RegExp(`${token}\\s*:`), `missing ${token} in dark mode`);
  }

  const darkPaper = darkSection.match(/--paper\s*:\s*([^;]+);/);
  assert.ok(darkPaper, 'expected --paper in dark theme');
  assert.doesNotMatch(darkPaper[1].trim(), /^#fff(?:fff)?$/i, 'dark --paper must not be pure white');
});

test('VIS-2..VIS-14: missing utility classes, virtual list geometry, and dark reader safeguards exist', () => {
  for (const selector of [
    '.danger',
    '.link',
    '.empty',
    '.form-grid textarea',
    '.mail-body:has(#mail-frame)',
    '.list-note.err',
    '.list-splitter::after',
    '.reader-empty',
  ]) {
    assert.ok(allCss.includes(selector), `expected selector ${selector}`);
  }

  assert.match(styleCss, /#compose-quote-frame/);
  assert.match(styleCss, /div\.compose-body\s+img/);
  assert.match(styleCss, /\.form-grid\s*\{[^}]*108px/);
  assert.match(styleCss, /\.proxy-fields\s*\{[^}]*108px/);
  assert.match(
    composeSessionCss,
    /\.compose-sheet\[data-mode="expanded"\]\s+\[data-action="compose-expand"\]\s*\{\s*display:\s*none/
  );
  assert.match(productivityCss, /body:has\(#compose-host:not\(\[hidden\]\)\)\s+\.send-buffer-stack/);

  // Virtual list 66px geometry contract must hold with zero vertical margin
  const rowBlock = styleCss.match(/(?:^|\n)\.row\s*\{([^}]*)\}/);
  assert.ok(rowBlock, 'expected standalone .row rule in ui/style.css');
  assert.match(rowBlock[1], /height:\s*66px/);
  assert.match(rowBlock[1], /box-sizing:\s*border-box/);
  assert.doesNotMatch(rowBlock[1], /margin:\s*[1-9]/, '.row must not add vertical margin');

  // About window aligns with neutral graphite palette (no legacy purple gradient)
  assert.doesNotMatch(aboutCss, /#7c3aed|#8b5cf6|blueviolet/i);
});

test('UX-1..UX-12: shared CSS component contracts for peer modules are present', () => {
  const requiredSelectors = [
    '.img-bar',
    '.img-bar.is-loading',
    '.img-bar.is-error',
    '.img-bar-text',
    '.img-bar-actions',
    '.image-lightbox',
    '.image-lightbox-toolbar',
    '.image-lightbox-title',
    '.image-lightbox-zoom',
    '.image-lightbox-btn',
    '.image-lightbox-stage',
    '.image-lightbox-img',
    '.image-lightbox-nav',
    '.reader-link-preview',
    '.reader-link-domain',
    '.reader-link-preview.is-warn',
    '.reader-float-nav',
    '.reader-float-btn',
    '.row-actions',
    '.row-action-btn',
    '#compose-host.is-docked',
    '#app.has-docked-reply',
    '.compose-inline-summary',
    '.recipient-chips-box',
    '.recipient-chip',
    '.recipient-chip.is-invalid',
    '.recipient-chip-remove',
    '.recipient-chip-input',
    '.search-chip-bar',
    '.search-filter-chip',
    '.search-quick-chips',
    '.search-quick-chip',
    '.compose-att-summary',
    '.compose-att-summary.is-warn',
    '.settings-nav',
    '.settings-nav-btn',
    '.unsaved-badge',
  ];

  for (const selector of requiredSelectors) {
    assert.ok(allCss.includes(selector), `missing shared UX selector: ${selector}`);
  }

  assert.match(styleCss, /\.image-lightbox\s*\{[^}]*z-index:\s*260/);
  assert.match(styleCss, /\.reader-link-preview\s*\{[^}]*z-index:\s*25/);
  assert.match(styleCss, /\.nav-item\s+\.count\.is-zero\s*\{[^}]*color:\s*var\(--text-3\)/);
  assert.match(styleCss, /\.row:has\(\.row-actions\)[\s\S]*?padding-right:\s*120px/);
  assert.match(composeSessionCss, /padding-bottom:\s*var\(--docked-reply-pad,\s*290px\)/);
  assert.match(productivityCss, /body\.rail-collapsed:has\(>\s*#compose-host\.is-docked:not\(\[hidden\]\)\)\s+\.send-buffer-stack/);
  const appJs = readUi('app.js');
  assert.doesNotMatch(appJs, /#2f6fe4/i, 'primary account palette slot must avoid colliding with selected row blue');
  assert.match(appJs, /document\.documentElement\?\.style\?\.setProperty\("--list-w"/);
});

test('VIS-4 & VIS-8: productivity panels and send records render crisp SVG icons instead of raw glyphs', async () => {
  const panels = require('../ui/productivity-panels.js');
  const sendRecords = require('../ui/send-records.js');

  const sidebarHtml = panels.savedSidebar(
    [{ id: 'v1', name: '重要合同', repairReason: '目录变更' }],
    'v1'
  );
  assert.match(sidebarHtml, /<svg class="i"/);
  assert.doesNotMatch(sidebarHtml, /[⌕⋯]/);
  assert.match(sidebarHtml, /aria-label="需要修复"/);

  const makeOverlay = () => {
    const stubNode = () => ({
      disabled: false,
      hidden: true,
      textContent: '',
      innerHTML: '',
      dataset: {},
      focus() {},
      addEventListener() {},
      querySelector: () => stubNode(),
      querySelectorAll: () => [],
    });
    const el = {
      innerHTML: '',
      querySelector(sel) {
        if (sel === 'form') {
          return {
            isConnected: true,
            elements: { namedItem: () => ({ value: '', checked: false, focus() {} }) },
            querySelector: () => stubNode(),
            querySelectorAll: () => [],
            addEventListener() {},
          };
        }
        return stubNode();
      },
    };
    return el;
  };

  const savedOverlay = makeOverlay();
  panels.editSavedView({ overlay: savedOverlay, view: null, initialSpec: {}, invoke: async () => ({}) });
  assert.match(savedOverlay.innerHTML, /data-panel-close[^>]*><svg class="i"/);
  assert.doesNotMatch(savedOverlay.innerHTML, />×</);

  const snoozeOverlay = makeOverlay();
  panels.snoozeDialog({ overlay: snoozeOverlay, title: '测试邮件', onSave: async () => {}, onClose() {} });
  assert.match(snoozeOverlay.innerHTML, /data-panel-close[^>]*><svg class="i"/);
  assert.doesNotMatch(snoozeOverlay.innerHTML, />×</);

  const recordsOverlay = makeOverlay();
  await sendRecords.open({
    overlay: recordsOverlay,
    accountId: 'a1',
    invoke: async () => [],
  });
  assert.match(recordsOverlay.innerHTML, /data-action="overlay-close"[^>]*><svg class="i"/);
  assert.doesNotMatch(recordsOverlay.innerHTML, />×</);
  sendRecords.close();
});
