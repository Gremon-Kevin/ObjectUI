#![windows_subsystem = "windows"]

//! M6.7 Dialog overlay demo（codegen 路径）。
//!
//! `Dialog { open = controller.show; on-close = => controller.close() }`
//! 点击遮罩（Dialog 外部）触发 on-close。Button 触发 open。
//!
//! 运行：`cargo run -p objectui-win32 --example dialog_demo`

use objectui::dsl;
use objectui::bridge;
use objectui::BridgeRef;
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, black, div, white,
};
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

dsl!(include = "examples/dialog_view.oui", component = DialogView);

struct DialogApp {
    controller: Entity<DialogController>,
}

impl Render for DialogApp {
    fn render(&mut self, _w: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().bg(black()).text_color(white())
            .child(DialogView(cx, BridgeRef::new(self.controller.clone())))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(std::rc::Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<DialogController> = app.new(|_| DialogController::new());
        app.open_window(WindowOptions::default(), |_w, cx| {
            cx.new(|_| DialogApp { controller })
        }).expect("open window");
    });
}
