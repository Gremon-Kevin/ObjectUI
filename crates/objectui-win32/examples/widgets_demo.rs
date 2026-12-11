#![windows_subsystem = "windows"]

//! M2 widget showcase — TextField / ScrollView / Menu / Tooltip / Spinner
//! (plus ProgressBar, shown in slider_demo). Each widget is rendered
//! against a `Theme::light()` preset so the chrome is visible.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, IntoElement, ParentElement, Render, Styled, StyledText,
    Window, WindowOptions, div, px, white,
};
use objectui_kit::{MenuItem, Menu, ScrollView, Spinner, TextField, Tooltip};
use objectui_theme::Theme;
use objectui_win32::Win32Platform;

struct WidgetsApp;

impl Render for WidgetsApp {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = Theme::light();

        div()
            .size_full()
            .bg(theme.color.bg)
            .text_color(theme.color.fg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.))
            .child(StyledText::new("TextField:"))
            .child(TextField::new("hello world").themed(&theme))
            .child(TextField::new("").placeholder("placeholder text").themed(&theme))
            .child(StyledText::new("Tooltip:"))
            .child(Tooltip::new("I am a tooltip").themed(&theme))
            .child(StyledText::new("Spinner:"))
            .child(Spinner::default())
            .child(StyledText::new("ScrollView:"))
            .child(
                div()
                    .w(gpui::px(240.))
                    .h(gpui::px(120.))
                    .child(
                        ScrollView::new()
                            .child(StyledText::new("line 1"))
                            .child(StyledText::new("line 2"))
                            .child(StyledText::new("line 3"))
                            .child(StyledText::new("line 4"))
                            .child(StyledText::new("line 5"))
                            .child(StyledText::new("line 6 (scroll to see)")),
                    ),
            )
            .child(StyledText::new("Menu:"))
            .child(
                Menu::new()
                    .themed(&theme)
                    .item(MenuItem::new("Open").on_select(|_app| {}))
                    .item(MenuItem::new("Save").on_select(|_app| {}))
                    .item(MenuItem::new("Quit").on_select(|_app| {})),
            )
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| WidgetsApp)
        })
        .expect("open window");
    });
}
