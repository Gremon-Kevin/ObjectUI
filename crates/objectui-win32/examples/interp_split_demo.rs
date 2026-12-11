#![windows_subsystem = "windows"]

//! M6.7 interp Split demo（运行时解释器路径，对齐 codegen split_demo）。
//!
//! 复用 `split_view.oui`（codegen 路径同款 DSL），用 interp `Interp::<SplitController>`
//! 编译渲染。验证 interp 路径支持：Split draggable divider（ratio 单向 +
//! on-resize = => controller.set_ratio(r) + first/second 子块）。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_split_demo`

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
pub struct SplitController {
    pub ratio: f32,
}

#[bridge]
impl SplitController {
    pub fn new() -> Self {
        Self { ratio: 0.5 }
    }
    #[property(get)]
    pub fn ratio(&self) -> f32 {
        self.ratio
    }
    /// Split on-resize 写半：`set_ratio(r)` 经 invoke 调（#10）。
    #[invokable]
    pub fn set_ratio(&mut self, r: f32, cx: &mut Context<Self>) {
        self.ratio = r.clamp(0., 1.);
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
        .join("split_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<SplitController> = app.new(|_| SplitController::new());
        let interp = Interp::new(doc, "SplitView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<SplitController>();
}
