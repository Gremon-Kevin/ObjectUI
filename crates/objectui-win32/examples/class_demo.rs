#![windows_subsystem = "windows"]

//! M7.0 class + state blocks + color literals demo.
//!
//! 验收：两个带 class 的 Button（primary / secondary）——hover 时背景变亮
//! （lighten），pressed 时变暗（darken）。颜色用 `#hex` 字面量声明。
//! `tr"Increment"` v0 = identity（渲染不变，语法落地）。
//!
//! 运行：`cargo run -p objectui-win32 --example class_demo`

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui::{BridgeDispatch, BridgeObject};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render,
    Styled, Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

#[bridge]
pub struct ClassController {
    pub count: i64,
}

#[bridge]
impl ClassController {
    pub fn new() -> Self {
        Self { count: 0 }
    }

    #[property(get)]
    pub fn count(&self) -> i64 {
        self.count
    }

    #[invokable]
    pub fn increment(&mut self, cx: &mut Context<Self>) {
        self.count += 1;
        cx.notify();
    }

    #[invokable]
    pub fn decrement(&mut self, cx: &mut Context<Self>) {
        self.count -= 1;
        cx.notify();
    }
}

struct ClassRoot {
    interp: Interp,
    reloader: Reloader,
}

impl Render for ClassRoot {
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
        .join("class_demo.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ClassController> = app.new(|_| ClassController::new());
        let interp = Interp::new(doc, "ClassDemo", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| ClassRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<ClassController>();
}
