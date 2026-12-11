//! M1 verification binary: open a window whose root element has a solid
//! `red()` background and let the Vulkan renderer clear the swapchain to
//! that color. Change `red()` → `blue()` and the on-screen color changes —
//! that is the entire M1 verification contract. No graphics pipeline yet.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, Render, Styled, Window, WindowOptions, div, red,
};
use objectui_win32::Win32Platform;

struct RedView;

impl Render for RedView {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().bg(red())
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| RedView)
        })
        .expect("open window");
    });
}
