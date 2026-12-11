#![windows_subsystem = "windows"]

//! M6.1 interp 控制流 parity demo —— for / if-else / let / 三元
//! （运行时解释器路径，对齐 codegen for_if_demo 行为）。
//!
//! 链路：`ForIfController.counts()` getter 返回 `Vec<BridgeValue>`
//! （把 `Vec<i32>` 映射成 `BridgeValue::I32`），interp
//! `for n in controller.counts` 经 `get_member` → `BridgeValue::List` →
//! `into_iter_items` 迭代；`n` 作 for-var 压 locals 栈，`{n}` 模板读局部。
//! `controller.show_all` 经 `get_member` → bool，驱动 if/三元。
//! 点击 toggle 翻转 show_all → 列表前缀文本 + 条件块切换。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_for_if_demo`
//! 验收：
//!   a. 看到 "count: 1".."count: 3" + "showing all" + "summary: all"
//!   b. 点 toggle → "filtered" + "summary: filtered"
//!   c. 改 interp_for_if_view.oui（如加 Text）保存 → UI 变化

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui::{BridgeDispatch, BridgeObject, BridgeValue};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

/// for/if/let 业务对象。`counts()` 暴露 `Vec<BridgeValue>` 供 interp 迭代
/// （非标量列表经 get_member 返 `BridgeValue::List`，M6.1）。
#[bridge]
pub struct ForIfController {
    pub counts: Vec<i32>,
    pub show_all: bool,
}

#[bridge]
impl ForIfController {
    pub fn new() -> Self {
        Self {
            counts: vec![1, 2, 3],
            show_all: true,
        }
    }

    /// `#[property(get)]` → interp `controller.counts` 经 `get_member`。
    /// 返回 `Vec<BridgeValue>` → `BridgeValue::from` → `BridgeValue::List`。
    /// interp `for n in controller.counts` 迭代各项（i32）。
    #[property(get)]
    pub fn counts(&self) -> Vec<BridgeValue> {
        self.counts.iter().map(|&n| BridgeValue::from(n)).collect()
    }

    /// `#[property(get)]` → interp `controller.show_all` 经 `get_member`（bool）。
    #[property(get)]
    pub fn show_all(&self) -> bool {
        self.show_all
    }

    /// `#[invokable]` → interp `=> controller.toggle()` 经 `invoke`。
    #[invokable]
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.show_all = !self.show_all;
        cx.notify();
    }
}

struct InterpRoot {
    interp: Interp,
    reloader: Reloader,
}

impl Render for InterpRoot {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        if let Some(new_doc) = self.reloader.take_pending() {
            self.interp.swap_doc(new_doc);
            cx.notify();
        }
        let root: gpui::AnyElement = self.interp.compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    let oui_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("interp_for_if_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ForIfController> = app.new(|_| ForIfController::new());
        let interp = Interp::new(doc, "InterpView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

// 静态断言：ForIfController impl 了 interp 需要的两个 trait。
fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<ForIfController>();
}
