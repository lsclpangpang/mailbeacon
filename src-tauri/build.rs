fn main() {
    configure_target(build_translation_bridge);
}

fn configure_target(compile_translation: fn()) {
    // Build scripts run on the host, so inspect Cargo's target configuration.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "macos" {
        compile_translation();
        println!("cargo:rustc-link-lib=static=MailTranslation");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,Translation");
        // macOS 11 has no system concurrency runtime. All async Swift
        // work is gated by the macOS 15 availability check.
        println!("cargo:rustc-link-arg=-Wl,-weak-lswift_Concurrency");
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
    if target_os == "windows" && target_env == "msvc" {
        // MSVC reserves only 1 MiB by default. The GUI IPC dispatch can exhaust
        // that stack before an async command reaches its first network call.
        // Reserve 8 MiB for this EXE, retaining the default small initial commit;
        // do not change dependency DLLs or Tokio worker stack configuration.
        println!("cargo:rustc-link-arg-bin=mailbeacon-app=/STACK:8388608");
        // Embed the Common-Controls v6 manifest directly via MSVC linker flags so both
        // `mailbeacon-app.exe` and `--lib --test` unit test binaries (`mailbeacon_app_lib-*.exe`)
        // load comctl32.dll v6 without duplicate `RT_MANIFEST` (`CVT1100`).
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        let attrs = tauri_build::Attributes::new()
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
        tauri_build::try_build(attrs).expect("failed to run tauri-build");
    } else {
        tauri_build::build();
    }
}

// Build one native slice per Cargo target. The universal Tauri build combines
// the two executables. Keep the old deployment target for non-translation use.
fn build_translation_bridge() {
    use std::{env, path::PathBuf, process::Command};

    let source = "native/MailTranslation.swift";
    println!("cargo:rerun-if-changed={source}");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("unsupported macOS architecture: {other}"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let xcrun = |args: &[&str]| {
        let output = Command::new("xcrun").args(args).output().expect("xcrun");
        assert!(output.status.success(), "xcrun {args:?} failed");
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    };
    let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-path"]);
    let swiftc = xcrun(&["--find", "swiftc"]);
    let status = Command::new(&swiftc)
        .args([
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-O",
            "-swift-version",
            "5",
        ])
        .args([
            "-module-name",
            "MailTranslation",
            "-target",
            &format!("{arch}-apple-macosx11.0"),
            "-sdk",
        ])
        .arg(&sdk)
        .arg(source)
        .arg("-o")
        .arg(out.join("libMailTranslation.a"))
        .status()
        .expect("swiftc");
    assert!(
        status.success(),
        "Mail translation requires a macOS 15 or newer SDK"
    );
    for path in [
        out,
        swiftc
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("lib/swift/macosx"),
        sdk.join("usr/lib/swift"),
    ] {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
}
