#![windows_subsystem = "windows"]

//! M7.1 clipboard demo (interp path): copy/paste via controller invokables
//! that call `App::read_from_clipboard` / `write_to_clipboard` directly.

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::{BridgeDispatch, BridgeObject};
use objectui::dsl::Parser as DslParser;
use objectui_core as gpui;
use objectui_core::{ClipboardItem, SharedString};
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

#[bridge]
pub struct ClipboardController {
    pub text: SharedString,
}

#[bridge]
impl ClipboardController {
    pub fn new() -> Self {
        Self { text: SharedString::from("hello clipboard") }
    }

    #[property(get, set)]
    pub fn text(&self) -> SharedString {
        self.text.clone()
    }

    /// Write the current `text` field to the system clipboard.
    #[invokable]
    pub fn copy_text(&self, cx: &mut Context<Self>) {
        let item = ClipboardItem::new_string(self.text.to_string());
        cx.write_to_clipboard(item);
    }

    /// Read the system clipboard into `text` (no-op if empty / non-text).
    #[invokable]
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.text = SharedString::from(s);
            cx.notify();
        }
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
        .join("clipboard_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ClipboardController> = app.new(|_| ClipboardController::new());
        let interp = Interp::new(doc, "ClipboardView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<ClipboardController>();
}
