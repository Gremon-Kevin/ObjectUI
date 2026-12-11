#![windows_subsystem = "windows"]

//! M3 verification binary: the renderer now consumes `Scene::monochrome_sprites`
//! (populated by gpui paint_glyph via PlatformTextSystem + PlatformAtlas during
//! scene building). The solid pass draws `div().bg(black())` as a black quad;
//! the text pass draws the "Hello" glyphs as textured quads with per-vertex color.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, ParentElement, Render, Styled, StyledText, Window,
    WindowOptions, div, black, white,
};
use objectui_win32::Win32Platform;

struct TextView;

impl Render for TextView {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(black())
            .text_color(white())
            .child(StyledText::new("Hello"))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| TextView)
        })
        .expect("open window");
    });
}
