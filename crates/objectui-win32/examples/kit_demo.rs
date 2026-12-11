#![windows_subsystem = "windows"]

//! M4.x 全能力 demo —— `<=>` / `=> {block}` / slot / kit 控件 / 路径绑定 dispatch。
//!
//! 运行：`cargo run -p objectui-win32 --example kit_demo`

use std::rc::Rc;

use objectui::dsl;
use objectui::{bridge, BridgeRef};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, black, div, white,
};
use objectui_win32::Win32Platform;

#[bridge]
pub struct DemoController {
    pub count: i32,
    pub done: bool,
    pub volume: f32,
    pub name: String,
    pub counts: Vec<i32>,
}

impl DemoController {
    pub fn new() -> Self {
        Self {
            count: 0,
            done: false,
            volume: 0.5,
            name: "hello".to_string(),
            counts: vec![1, 2, 3, 4, 5],
        }
    }
    pub fn count(&self) -> i32 { self.count }
    pub fn done(&self) -> bool { self.done }
    pub fn volume(&self) -> f32 { self.volume }
    pub fn name(&self) -> &str { &self.name }
    pub fn counts(&self) -> &[i32] { &self.counts }
    pub fn progress(&self) -> f32 { (self.count as f32).clamp(0., 10.) / 10.0 }
    /// invokable（`=> controller.bump()`）。`=> { block }` 多次调用演示 M4.3。
    pub fn bump(&mut self, cx: &mut Context<Self>) {
        self.count += 1;
        cx.notify();
    }
    /// `<=>` 写半：`set_done` 由 codegen `<=>` 在 Checkbox.on_change 里调。
    pub fn set_done(&mut self, v: bool, cx: &mut Context<Self>) {
        self.done = v;
        cx.notify();
    }
    /// `<=>` 写半：`set_volume` 由 Slider.on_change 调。
    pub fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.volume = v;
        cx.notify();
    }
}

dsl!(include = "examples/kit_view.oui", component = KitView);

struct KitApp {
    controller: Entity<DemoController>,
}

impl Render for KitApp {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(black())
            .text_color(white())
            .child(KitView(cx, BridgeRef::new(self.controller.clone())))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _metas = objectui::register_bridges();
        let controller: Entity<DemoController> = app.new(|_| DemoController::new());
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| KitApp { controller: controller.clone() })
        })
        .expect("open window");
    });
}
