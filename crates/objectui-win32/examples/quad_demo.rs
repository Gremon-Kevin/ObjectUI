#![windows_subsystem = "windows"]

//! M2 / M3 verification binary: the solid (untextured) pipeline draws real
//! per-quad geometry from `Scene::quads`. Each `div().bg(color).size(px(N))`
//! produces a `Quad` primitive whose `bounds` (origin + size) the renderer
//! turns into a 6-vertex (two-triangle) `SolidVertex` buffer, so each quad is
//! drawn at its actual position/size with its actual `background.as_solid()`
//! color — not a single fullscreen quad colored by the first scene quad.
//!
//! The window root is a fullscreen black background; two absolutely-positioned
//! colored rectangles sit on top. If the solid pass is broken, only the black
//! clear shows (no rectangles). If it regressed to the old fullscreen-uniform
//! behavior, only one color would fill the screen.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, ParentElement, Render, Styled, Window,
    WindowOptions, black, div, green, px, red,
};
use objectui_win32::Win32Platform;

struct QuadView;

impl Render for QuadView {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(black())
            .child(
                div()
                    .absolute()
                    .top(px(80.))
                    .left(px(100.))
                    .size(px(240.))
                    .bg(green()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(200.))
                    .left(px(420.))
                    .size(px(160.))
                    .bg(red()),
            )
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| QuadView)
        })
        .expect("open window");
    });
}
