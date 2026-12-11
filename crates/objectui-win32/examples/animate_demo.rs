#![windows_subsystem = "windows"]

//! M7.2 animation demo (interp path): transition block + Spinner + Dialog.

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::{BridgeDispatch, BridgeObject};
use objectui::dsl::Parser as DslParser;
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

#[bridge]
pub struct AnimateController {
    pub visible: bool,
    pub dialog_open: bool,
}

#[bridge]
impl AnimateController {
    pub fn new() -> Self {
        Self { visible: true, dialog_open: false }
    }

    #[property(get)]
    pub fn visible(&self) -> bool {
        self.visible
    }

    #[property(get)]
    pub fn dialog_open(&self) -> bool {
        self.dialog_open
    }

    #[invokable]
    pub fn toggle_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog_open = !self.dialog_open;
        cx.notify();
    }

    #[invokable]
    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog_open = false;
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
        .join("animate_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<AnimateController> = app.new(|_| AnimateController::new());
        let interp = Interp::new(doc, "AnimateView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<AnimateController>();
}
