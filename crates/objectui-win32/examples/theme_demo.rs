#![windows_subsystem = "windows"]

//! M2 退出标准验收 — 亮暗切换 demo。
//!
//! 一个窗口持有 `Entity<ThemeState>` bridge。按 Button 调
//! `theme_state.update(cx, |s, cx| s.toggle(cx))` → setter 内 `cx.notify()`
//! → gpui `App::notify` 扇出到所有读取该 entity 的窗口（此处仅本窗）
//! → 同帧重渲染。所有控件颜色从 `Theme::light()`/`dark()` 重新解析。

use std::rc::Rc;

use objectui::bridge;
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    StyledText, Window, WindowOptions, div, px,
};
use objectui_kit::{Button, Checkbox};
use objectui_theme::{ThemeMode, ThemeState};
use objectui_win32::Win32Platform;

#[bridge]
struct SettingsController {
    dark_mode: bool,
}

impl SettingsController {
    fn new() -> Self {
        Self { dark_mode: false }
    }
    fn dark_mode(&self) -> bool {
        self.dark_mode
    }
    fn toggle_dark_mode(&mut self, cx: &mut Context<Self>) {
        self.dark_mode = !self.dark_mode;
        cx.notify();
    }
}

struct ThemeApp {
    settings: Entity<SettingsController>,
    theme_state: Entity<ThemeState>,
    check: bool,
}

impl Render for ThemeApp {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let dark = self.settings.read(cx).dark_mode();
        let theme = self.theme_state.read(cx).theme();
        let weak = cx.weak_entity();
        let check = self.check;

        let toggle_btn = {
            let weak = weak.clone();
            Button::new("Toggle light / dark").on_click(move |app| {
                let _ = weak.update(app, |this, cx| {
                    this.settings.update(cx, |s, cx| s.toggle_dark_mode(cx));
                    this.theme_state.update(cx, |t, cx| {
                        t.set_mode(
                            if this.settings.read(cx).dark_mode() {
                                ThemeMode::Dark
                            } else {
                                ThemeMode::Light
                            },
                            cx,
                        );
                    });
                    cx.notify();
                });
            })
        };

        let check_box = {
            let weak = weak.clone();
            Checkbox::new(check)
                .themed(&theme)
                .on_change(move |next, app| {
                    let _ = weak.update(app, |this, cx| {
                        this.check = next;
                        cx.notify();
                    });
                })
        };

        div()
            .size_full()
            .bg(theme.color.bg)
            .text_color(theme.color.fg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(StyledText::new(format!("mode = {}", if dark { "dark" } else { "light" })))
            .child(toggle_btn.themed(&theme))
            .child(check_box)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.))
                    .items_center()
                    .child(StyledText::new(if check { "checked" } else { "unchecked" })),
            )
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let settings = app.new(|_| SettingsController::new());
        let theme_state = app.new(|_| ThemeState::new(ThemeMode::Light));
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| ThemeApp {
                settings,
                theme_state,
                check: false,
            })
        })
        .expect("open window");
    });
}
