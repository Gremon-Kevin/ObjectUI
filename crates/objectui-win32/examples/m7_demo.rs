#![windows_subsystem = "windows"]

//! M7.0 完整 demo (interp 路径)：theme 继承 + mixin class + switch + i18n
//! locale 切换 + 资源 @"" 语法。验证 M7.0 退出标准的核心子集。

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::{BridgeDispatch, BridgeObject};
use objectui::dsl::Parser as DslParser;
use objectui_core as gpui;
use objectui_core::SharedString;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

#[bridge]
pub struct M7Controller {
    pub lang: SharedString,
}

#[bridge]
impl M7Controller {
    pub fn new() -> Self {
        Self { lang: SharedString::from("en") }
    }

    #[property(get)]
    pub fn lang(&self) -> SharedString {
        self.lang.clone()
    }

    #[invokable]
    pub fn set_en(&mut self, cx: &mut Context<Self>) {
        self.lang = SharedString::from("en");
        cx.notify();
    }

    #[invokable]
    pub fn set_zh(&mut self, cx: &mut Context<Self>) {
        self.lang = SharedString::from("zh");
        cx.notify();
    }

    /// Dummy: theme toggle would update a ThemeState entity. v0 demo
    /// keeps it as a no-op to avoid wiring a second entity.
    #[invokable]
    pub fn toggle_theme(&self, _cx: &mut Context<Self>) {}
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
        .join("m7_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<M7Controller> = app.new(|_| M7Controller::new());
        let interp = Interp::new(doc, "M7View", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<M7Controller>();
}
