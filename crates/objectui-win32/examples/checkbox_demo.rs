#![windows_subsystem = "windows"]

//! M2 widget demo — Checkbox. Two checkboxes; clicking toggles the state
//! and re-renders the label next to them.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, ParentElement, Render, Styled, StyledText,
    Window, WindowOptions, div, px, white,
};
use objectui_kit::Checkbox;
use objectui_win32::Win32Platform;

struct CheckboxApp {
    first: bool,
    second: bool,
}

impl Render for CheckboxApp {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let first = self.first;
        let second = self.second;
        let make = |checked: bool, idx: u8| {
            let weak = weak.clone();
            Checkbox::new(checked).on_change(move |next, app| {
                let _ = weak.update(app, |this, cx| {
                    if idx == 0 { this.first = next; } else { this.second = next; }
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
            .child(StyledText::new(format!("first = {first}, second = {second}")))
            .child(
                div().flex().flex_row().gap(px(8.)).items_center()
                    .child(make(first, 0))
                    .child(StyledText::new("Enable notifications")),
            )
            .child(
                div().flex().flex_row().gap(px(8.)).items_center()
                    .child(make(second, 1))
                    .child(StyledText::new("Auto-update")),
            )
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| CheckboxApp { first: false, second: true })
        })
        .expect("open window");
    });
}
