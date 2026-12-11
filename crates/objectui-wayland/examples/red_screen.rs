//! M1.5 verification binary: open a window whose root element has a solid
//! `red()` background on a Wayland compositor. This mirrors the M1
//! `objectui-win32/examples/red_window.rs` but uses `WaylandPlatform`
//! (melted from gpui_linux) instead of `Win32Platform`.
//!
//! On Linux: `cargo run -p objectui-wayland --example red_screen`
//! On Windows: this example is not compiled (crate is cfg-gated to Linux).

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, Render, Styled, Window, WindowOptions, div, red,
};
use objectui_wayland::WaylandPlatform;

struct RedView;

impl Render for RedView {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().bg(red())
    }
}

fn main() {
    let platform = WaylandPlatform::new();
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| RedView)
        })
        .expect("open window");
    });
}
