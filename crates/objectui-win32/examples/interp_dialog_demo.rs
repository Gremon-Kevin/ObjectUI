#![windows_subsystem = "windows"]

//! M6.7 interp Dialog demo（运行时解释器路径，对齐 codegen dialog_demo）。
//!
//! 复用 `dialog_view.oui`（codegen 路径同款 DSL），用 interp `Interp::<DialogController>`
//! 编译渲染。验证 interp 路径支持：Dialog overlay（open 单向 bool + on-close 回调
//! + 子节点卡片内容）。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_dialog_demo`

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui::{BridgeDispatch, BridgeObject};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

#[bridge]
pub struct DialogController {
    pub show: bool,
}

#[bridge]
impl DialogController {
    pub fn new() -> Self {
        Self { show: false }
    }
    #[property(get)]
    pub fn show(&self) -> bool {
        self.show
    }
    #[invokable]
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.show = true;
        cx.notify();
    }
    #[invokable]
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.show = false;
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
        .join("dialog_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<DialogController> = app.new(|_| DialogController::new());
        let interp = Interp::new(doc, "DialogView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<DialogController>();
}
