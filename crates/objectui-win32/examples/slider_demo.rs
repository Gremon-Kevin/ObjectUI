#![windows_subsystem = "windows"]

//! M2 widget demo — Slider. A slider and a progress bar driven by the same
//! value; clicking the track advances the value by one step and both
//! widgets re-render the same frame.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, ParentElement, Render, Styled, StyledText,
    Window, WindowOptions, div, px, white,
};
use objectui_kit::{ProgressBar, Slider};
use objectui_win32::Win32Platform;

struct SliderApp {
    value: f32,
}

impl Render for SliderApp {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let value = self.value;
        let weak = cx.weak_entity();

        let slider = {
            let weak = weak.clone();
            Slider::new(value).on_change(move |next, app| {
                let _ = weak.update(app, |this, cx| {
                    this.value = next;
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
            .gap(px(16.))
            .child(StyledText::new(format!("value = {:.2}", value)))
            .child(slider)
            .child(ProgressBar::new(value))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| SliderApp { value: 0.3 })
        })
        .expect("open window");
    });
}
