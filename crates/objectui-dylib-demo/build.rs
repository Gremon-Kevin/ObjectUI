//! cdylib 工具链断言：捕获 rustc commit-hash 烘焙进 cdylib 符号，
//! host `DylibController::load` 运行时对比（同 workspace 同 cargo build
//! → 同 commit → 一致）。不一致 = 违反同编译器契约 = 拒绝加载。
//!
//! 同逻辑在 `objectui-host/build.rs`；两 build.rs 各自捕获各自 crate 的
//! env var，但同 workspace 同 `cargo build` → 同 rustc → 同值。

use std::process::Command;

fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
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
    println!("cargo:rustc-env=OBJECTUI_HOST_RUSTC_COMMIT={commit}");
    println!("cargo:rerun-if-changed=build.rs");
}
