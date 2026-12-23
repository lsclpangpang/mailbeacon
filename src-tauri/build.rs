fn main() {
    // Build scripts run on the host, so inspect Cargo's target configuration.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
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
