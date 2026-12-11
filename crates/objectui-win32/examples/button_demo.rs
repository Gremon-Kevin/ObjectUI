#![windows_subsystem = "windows"]

//! M2 widget demo — Button. Three variants (Primary / Ghost / Danger) with
//! on_click handlers that bump a shared counter; the label re-renders to
//! confirm the reactive path end-to-end.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, ParentElement, Render, Styled, StyledText,
    Window, WindowOptions, div, px, white,
};
use objectui_kit::{Button, ButtonVariant};
use objectui_win32::Win32Platform;

struct ButtonApp {
    clicks: i32,
}

impl Render for ButtonApp {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let count = self.clicks;
        let weak = cx.weak_entity();
        let make = |label: &'static str, variant: ButtonVariant, delta: i32| {
            let weak = weak.clone();
            Button::new(label)
                .variant(variant)
                .on_click(move |app| {
                    let _ = weak.update(app, |this, cx| {
                        this.clicks += delta;
                        cx.notify();
                    });
                })
        };

        div()
            .size_full()
            .bg(gpui::black())
            .text_color(white())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(StyledText::new(format!("clicks = {count}")))
            .child(make("Primary", ButtonVariant::Primary, 1))
            .child(make("Ghost", ButtonVariant::Ghost, 1))
            .child(make("Danger", ButtonVariant::Danger, -1))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| ButtonApp { clicks: 0 })
        })
        .expect("open window");
    });
}
