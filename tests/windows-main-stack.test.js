import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

let directory;
let executable;

const EXPECTED_WINDOWS_MSVC_LINK_ARGS = [
  'cargo:rustc-link-arg-bin=mailbeacon-app=/STACK:8388608',
  'cargo:rustc-link-arg=/MANIFEST:EMBED',
  "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'",
];

before(() => {
  directory = mkdtempSync(join(tmpdir(), 'mailbeacon-build-rules-'));
  executable = join(directory, process.platform === 'win32' ? 'probe.exe' : 'probe');
  const source = join(directory, 'probe.rs');
  // Execute the real target rules, isolating Tauri resources and Swift compilation since
  // these tests exercise linker directives independently of a Tauri build.
  const mockTauriBuild = `
mod tauri_build {
    pub struct WindowsAttributes {
        without_manifest: bool,
    }
    impl WindowsAttributes {
        pub fn new_without_app_manifest() -> Self {
            Self { without_manifest: true }
        }
    }
    pub struct Attributes {
        without_manifest: bool,
    }
    impl Attributes {
        pub fn new() -> Self {
            Self { without_manifest: false }
        }
        pub fn windows_attributes(mut self, w: WindowsAttributes) -> Self {
            self.without_manifest = w.without_manifest;
            self
        }
    }
    pub fn try_build(attrs: Attributes) -> Result<(), &'static str> {
        println!("tauri-build-ran");
        if attrs.without_manifest {
            println!("tauri-without-app-manifest");
        }
        Ok(())
    }
    pub fn build() {
        println!("tauri-build-ran");
    }
}
`;
  writeFileSync(source, [
    mockTauriBuild, 'mod build_script { use super::tauri_build;',
    'include!(' + JSON.stringify(resolve('src-tauri/build.rs')) + ');',
    'pub fn probe() { configure_target(|| println!("swift-build-ran")); } }',
    'fn main() { build_script::probe(); }',
  ].join('\n'));
  const compilation = spawnSync('rustc', ['--edition=2024', source, '-o', executable], {
    encoding: 'utf8', timeout: 30_000,
  });
  assert.equal(compilation.status, 0, compilation.stderr || String(compilation.error));
});

after(() => {
  if (directory) rmSync(directory, { recursive: true, force: true });
});

function buildOutput(os, targetEnvironment, host, profile = 'release') {
  const execution = spawnSync(executable, [], {
    encoding: 'utf8', timeout: 10_000,
    env: {
      ...process.env,
      CARGO_CFG_TARGET_OS: os,
      CARGO_CFG_TARGET_ENV: targetEnvironment,
      HOST: host,
      PROFILE: profile,
    },
  });
  assert.equal(execution.status, 0, execution.stderr || String(execution.error));
  const lines = execution.stdout.trim().split(/\r?\n/);
  assert.equal(lines.filter(line => line === 'tauri-build-ran').length, 1);
  assert.equal(lines.includes('swift-build-ran'), os === 'macos');
  assert.equal(lines.includes('cargo:rustc-link-lib=static=MailTranslation'), os === 'macos');
  const isWindowsMsvc = os === 'windows' && targetEnvironment === 'msvc';
  assert.equal(lines.includes('tauri-without-app-manifest'), isWindowsMsvc);
  return lines.filter(line => /^cargo::?rustc-link-arg/.test(line));
}

test('Windows MSVC app reserves 8 MiB stack and embeds Common-Controls v6 manifest without duplicate RC manifest', () => {
  assert.deepEqual(
    buildOutput('windows', 'msvc', 'aarch64-apple-darwin'),
    EXPECTED_WINDOWS_MSVC_LINK_ARGS,
  );
});

test('Windows debug app uses the same binary-scoped stack allocation and embedded manifest directives', () => {
  assert.deepEqual(
    buildOutput('windows', 'msvc', 'x86_64-pc-windows-msvc', 'debug'),
    EXPECTED_WINDOWS_MSVC_LINK_ARGS,
  );
});

test('stack and manifest linker settings follow the compile target and do not leak into other platforms or linkers', () => {
  for (const [os, environment] of [['macos', ''], ['linux', 'gnu'], ['windows', 'gnu'], ['windows', 'gnullvm']]) {
    const expected = os === 'macos' ? [
      'cargo:rustc-link-arg=-Wl,-weak_framework,Translation',
      'cargo:rustc-link-arg=-Wl,-weak-lswift_Concurrency',
      'cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift',
    ] : [];
    assert.deepEqual(buildOutput(os, environment, 'x86_64-pc-windows-msvc'), expected, `${os}/${environment}`);
  }
});
