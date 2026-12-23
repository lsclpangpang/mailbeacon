fn main() {
    // Build scripts run on the host, so inspect Cargo's target configuration.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let is_windows_msvc = target_os == "windows" && target_env == "msvc";
    if is_windows_msvc {
        // MSVC reserves only 1 MiB by default. The GUI IPC dispatch can exhaust
        // that stack before an async command reaches its first network call.
        // Reserve 8 MiB for this EXE, retaining the default small initial commit;
        // do not change dependency DLLs or Tokio worker stack configuration.
        println!("cargo:rustc-link-arg-bin=mailbeacon-app=/STACK:8388608");
    }
    tauri_build::build();
    if is_windows_msvc {
        if let Some(out_dir) = std::env::var_os("OUT_DIR") {
            // `embed-resource` only emits `rustc-link-arg-bins` for `$OUT_DIR\resource.lib`,
            // leaving `--tests` executables without the Common-Controls v6 manifest on Windows.
            let res_lib = std::path::Path::new(&out_dir).join("resource.lib");
            if res_lib.is_file() {
                println!("cargo:rustc-link-arg-tests={}", res_lib.display());
            }
        }
    }
}
