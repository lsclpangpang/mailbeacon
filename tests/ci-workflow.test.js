const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '..');
const read = file => fs.readFileSync(path.join(root, file), 'utf8');
const job = (source, id) =>
  source.match(new RegExp(`^  ${id}:\\n([\\s\\S]*?)(?=^  [a-z][a-z_-]*:|$(?![\\s\\S]))`, 'm'))?.[1] || '';

test('CI runs headless browser E2E suite on ubuntu-latest and archives screenshots on failure', () => {
  const source = read('.github/workflows/ci.yml');
  const e2e = job(source, 'e2e');
  assert.match(e2e, /runs-on: ubuntu-latest/);
  assert.match(e2e, /npm run test:e2e/);
  assert.match(e2e, /node scripts\/account-repair-e2e\.mjs/);
  assert.match(e2e, /node scripts\/cached-reader-e2e\.mjs/);
  assert.match(e2e, /node scripts\/send-records-e2e\.mjs/);
  assert.match(e2e, /if: failure\(\)/);
  assert.match(e2e, /MailBeacon-E2E-screenshots/);
});

test('CI runs macOS WebKit image regression and gates heavy Windows smoke to ready PRs or dispatch', () => {
  const source = read('.github/workflows/ci.yml');
  const triggers = source.slice(source.indexOf('\non:'), source.indexOf('\npermissions:'));
  assert.match(triggers, /ready_for_review/);
  assert.match(triggers, /build_macos_preview:/);
  assert.match(triggers, /run_windows:/);

  const check = job(source, 'check');
  assert.match(check, /swift scripts\/mail-images-webkit\.swift/);

  const windows = job(source, 'windows');
  assert.match(windows, /!github\.event\.pull_request\.draft/);
  assert.match(windows, /inputs\.run_windows \|\| inputs\.windows_release_probe != ''/);
});

test('macOS preview DMG build is opt-in via workflow_dispatch only and keeps read-only permissions', () => {
  const source = read('.github/workflows/ci.yml');
  const preview = job(source, 'macos-preview');
  assert.match(preview, /if: github\.event_name == 'workflow_dispatch' && inputs\.build_macos_preview/);
  assert.match(preview, /runs-on: macos-latest/);
  assert.match(preview, /npx tauri build --target aarch64-apple-darwin --bundles app,dmg/);
  assert.match(preview, /codesign --verify --deep --strict/);
  assert.match(preview, /MailBeacon-macOS-arm64-preview/);
  assert.match(preview, /if-no-files-found: error/);
  assert.doesNotMatch(source, /RELEASE_DEPLOY_KEY|contents: write/);
});
