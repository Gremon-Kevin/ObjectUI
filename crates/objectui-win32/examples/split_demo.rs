#![windows_subsystem = "windows"]

//! M6.7 Split draggable divider demo（codegen 路径）。
//!
//! 运行：`cargo run -p objectui-win32 --example split_demo`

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

dsl!(include = "examples/split_view.oui", component = SplitView);

struct SplitApp {
    controller: Entity<SplitController>,
}

impl Render for SplitApp {
    fn render(&mut self, _w: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().bg(black()).text_color(white())
            .child(SplitView(cx, BridgeRef::new(self.controller.clone())))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(std::rc::Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<SplitController> = app.new(|_| SplitController::new());
        app.open_window(WindowOptions::default(), |_w, cx| {
            cx.new(|_| SplitApp { controller })
        }).expect("open window");
    });
}
