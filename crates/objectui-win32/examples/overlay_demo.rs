#![windows_subsystem = "windows"]

//! M6.7 Drawer/TabBar/Form demo（codegen 路径）。
//!
//! 运行：`cargo run -p objectui-win32 --example overlay_demo`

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

dsl!(include = "examples/overlay_view.oui", component = OverlayView);

struct OverlayApp {
    controller: Entity<OverlayController>,
}

impl Render for OverlayApp {
    fn render(&mut self, _w: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().bg(black()).text_color(white())
            .child(OverlayView(cx, BridgeRef::new(self.controller.clone())))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(std::rc::Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<OverlayController> = app.new(|_| OverlayController::new());
        app.open_window(WindowOptions::default(), |_w, cx| {
            cx.new(|_| OverlayApp { controller })
        }).expect("open window");
    });
}
