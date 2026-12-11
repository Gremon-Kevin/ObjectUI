#![windows_subsystem = "windows"]

//! dylib 热重载 demo —— Rust 控制器编成 cdylib，运行时 dlopen + interp 渲染。
//! 改控制器 .rs → Reloader 触发 rebuild → swap cdylib → UI 更新。
//!
//! ## 前置：先建 cdylib
//! ```
//! cargo build -p objectui-dylib-demo --features dylib_export
//! ```
//! 产 `target/debug/objectui_dylib_demo.dll`（Win）/ `.so`（Linux）。
//!
//! ## 运行
//! ```
//! cargo run -p objectui-win32 --example dylib_demo
//! ```
//! 启动后点 +/-（count 经 cdylib get_member/invoke）。改
//! `crates/objectui-dylib-demo/src/lib.rs`（如 increment 改 +2）→
//! Reloader `pending_rebuild` → host 调 `rebuild_cdylib` + `DylibController::load`
//! + `interp.swap_root_with_cx` → UI 用新 cdylib（v0 状态重置：member_names
//! ABI deferred → count 归 0）。

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::dsl::Parser as DslParser;
use objectui::BridgeHandle;
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, ParentElement, Render, Styled, Window,
    WindowOptions, div,
};
use objectui_host::{rebuild_cdylib, DylibController};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

struct DylibRoot {
    interp: Interp,
    reloader: Reloader,
    cdylib_crate: &'static str,
    type_name: &'static str,
}

impl Render for DylibRoot {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        // .oui 热重载（interp 已有路径）。
        if let Some(new_doc) = self.reloader.take_pending() {
            self.interp.swap_doc(new_doc);
            cx.notify();
        }
        // cdylib 热重载：.rs 改动 → pending_rebuild → rebuild + swap。
        if self.reloader.take_pending_rebuild() {
            let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../crates/objectui-dylib-demo");
            match rebuild_cdylib(self.cdylib_crate, &manifest_dir, None) {
                Ok(path) => {
                    // unsafe：cdylib 由同工具链编译（MSRV 1.85 锁定）。
                    match unsafe { DylibController::load(&path.to_string_lossy(), self.type_name, cx) } {
                        Ok(dc) => {
                            let new_root: Rc<dyn BridgeHandle> = Rc::new(dc);
                            self.interp.swap_root_with_cx(new_root, cx);
                            cx.notify();
                        }
                        Err(e) => eprintln!("dylib load failed: {e}"),
                    }
                }
                Err(e) => eprintln!("dylib rebuild failed: {e}"),
            }
        }
        let root: gpui::AnyElement = self.interp.compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let oui_path = workspace.join("crates/objectui-win32/examples/dylib_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    // cdylib 路径（要求先 `cargo build -p objectui-dylib-demo --features dylib_export`）。
    let cdylib_path = workspace.join("target/debug/objectui_dylib_demo.dll");
    let cdylib_path = if cdylib_path.exists() {
        cdylib_path
    } else {
        // Linux/Mac 兜底。
        let alt = workspace.join("target/debug/libobjectui_dylib_demo.so");
        let alt2 = workspace.join("target/debug/libobjectui_dylib_demo.dylib");
        if alt.exists() { alt }
        else if alt2.exists() { alt2 }
        else {
            panic!(
                "cdylib not found. Run: cargo build -p objectui-dylib-demo --features dylib_export"
            );
        }
    };

    let manifest_dir = workspace.join("crates/objectui-dylib-demo");
    let cdylib_src = manifest_dir.join("src/lib.rs");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(move |app: &mut App| {
        let _ = objectui::register_bridges();
        let dc = unsafe { DylibController::load(&cdylib_path.to_string_lossy(), "CounterController", app) }
            .expect("load cdylib");
        let root: Rc<dyn BridgeHandle> = Rc::new(dc);
        let interp = Interp::new(doc, "DylibView", root);

        let mut reloader = Reloader::new(oui_path);
        reloader.add_dylib_watches(&[cdylib_src]);

        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| DylibRoot {
                interp,
                reloader,
                cdylib_crate: "objectui-dylib-demo",
                type_name: "CounterController",
            })
        })
        .expect("open window");
    });
}
