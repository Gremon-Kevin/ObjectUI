#![windows_subsystem = "windows"]

//! M6.7 interp Drawer/TabBar/Form demo（运行时解释器路径，对齐 codegen overlay_demo）。
//!
//! 复用 `overlay_view.oui`（codegen 路径同款 DSL），用 interp `Interp::<OverlayController>`
//! 编译渲染。验证 interp 路径支持：Drawer（open/side/on-close + 子节点）+
//! TabBar（active + on-change = => controller.set_active(i)）+ Form（on-submit）。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_overlay_demo`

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
pub struct OverlayController {
    pub active: usize,
    pub drawer_open: bool,
    pub flag: bool,
}

#[bridge]
impl OverlayController {
    pub fn new() -> Self {
        Self { active: 0, drawer_open: false, flag: false }
    }
    #[property(get)]
    pub fn active(&self) -> usize {
        self.active
    }
    /// TabBar on-change 写半：`set_active(i)` 经 invoke 调（#10）。
    #[invokable]
    pub fn set_active(&mut self, i: usize, cx: &mut Context<Self>) {
        self.active = i;
        cx.notify();
    }
    #[property(get)]
    pub fn drawer_open(&self) -> bool {
        self.drawer_open
    }
    #[property(get)]
    pub fn flag(&self) -> bool {
        self.flag
    }
    #[invokable]
    pub fn open_drawer(&mut self, cx: &mut Context<Self>) {
        self.drawer_open = true;
        cx.notify();
    }
    #[invokable]
    pub fn close_drawer(&mut self, cx: &mut Context<Self>) {
        self.drawer_open = false;
        cx.notify();
    }
    #[invokable]
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        self.flag = !self.flag;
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
        .join("overlay_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<OverlayController> = app.new(|_| OverlayController::new());
        let interp = Interp::new(doc, "OverlayView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<OverlayController>();
}
