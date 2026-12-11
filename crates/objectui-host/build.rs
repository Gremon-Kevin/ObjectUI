//! objectui-host build script — 工具链断言。
//!
//! 捕获编译期 rustc 版本 + commit-hash，暴露为 `OBJECTUI_HOST_RUSTC_VERSION` /
//! `OBJECTUI_HOST_RUSTC_COMMIT` env var。`objectui-host` 暴露为 pub const，
//! `DylibController::load` 运行时与 cdylib 导出的版本对比——不一致则 panic
//! （同编译器是 dylib 热重载的 unsafe 契约，违反 = UB）。
//!
//! cdylib 侧 `objectui-codegen/src/bridge.rs::gen_dylib_exports` 烘焙同
//! `OBJECTUI_HOST_RUSTC_COMMIT` env var 进 `#[no_mangle] static`，host
//! dlopen 后读符号对比。两 crate 同 workspace 同 `cargo build` → 同 env。

use std::process::Command;

fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    // rustc --version → "rustc 1.85.0 (xxx 2026-xx-xx)"
    let version = Command::new(&rustc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    // rustc --version --commit-hash → 含 commit-hash 行
    let commit = Command::new(&rustc)
        .args(["--version", "--commit-hash"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("commit-hash:"))
                .map(|l| l.trim_start_matches("commit-hash:").trim().to_string())
        })
        .unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=OBJECTUI_HOST_RUSTC_VERSION={version}");
    println!("cargo:rustc-env=OBJECTUI_HOST_RUSTC_COMMIT={commit}");
    println!("cargo:rerun-if-changed=build.rs");
}
