#![windows_subsystem = "windows"]

//! M3 退出标准验收 — 跨窗口通信 demo。
//!
//! 两窗共享一个 `SettingsController` bridge（`#[bridge]` impl 块用
//! `#[property(get, set)]` / `#[invokable]` helper 属性，验证 Step 4 的
//! auto-setter + members codegen）。
//!
//! 链路：A 窗点 Button → `settings.update(cx, |s, cx| s.toggle(cx))`
//! → `toggle` 内 `cx.notify()`（SettingsController entity）→ gpui
//! `App::notify` 扇出到所有读取该 entity 的窗口（A 与 B 都在 render
//! 里 `settings.read(cx).dark_mode()` 建立追踪）→ 两窗同帧重渲染，
//! B 窗颜色从 light→dark 同帧切换。

use std::rc::Rc;

use objectui::bridge;
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    StyledText, Window, WindowOptions, div, px,
};
use objectui_kit::Button;
use objectui_theme::{Theme, ThemeMode};
use objectui_win32::Win32Platform;

/// 共享 bridge 对象。`#[bridge]` 标在 impl 块上（Step 4 验证）：
///   - `#[property(get, set)]` → 宏生成 `set_dark_mode(&mut self, v, cx)`
///     （赋字段 + `cx.notify()`），同时记录 member。
///   - `#[invokable]` → 记录 member（DSL `=>` 回调转发目标）。
#[bridge]
struct SettingsController {
    dark_mode: bool,
}

#[bridge]
impl SettingsController {
    #[property(get, set)]
    fn dark_mode(&self) -> bool {
        self.dark_mode
    }

    #[invokable]
    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.dark_mode = !self.dark_mode;
        cx.notify();
    }
}

impl SettingsController {
    fn new() -> Self {
        Self { dark_mode: false }
    }

    fn theme(&self) -> Theme {
        Theme::from_mode(if self.dark_mode { ThemeMode::Dark } else { ThemeMode::Light })
    }
}

/// A 窗：有 Button 触发 toggle。
struct ControlWindow {
    settings: Entity<SettingsController>,
}

impl Render for ControlWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let dark = self.settings.read(cx).dark_mode();
        let theme = self.settings.read(cx).theme();
        let weak = cx.weak_entity();
        let settings = self.settings.clone();

        // Use the generated auto-setter `set_dark_mode` to verify Step 4.
        let btn = {
            let settings = settings.clone();
            Button::new(if dark { "Switch to light" } else { "Switch to dark" })
                .themed(&theme)
                .on_click(move |app| {
                    let _ = weak.update(app, |_view, cx| {
                        // Toggle via the generated auto-setter; both windows
                        // observe the entity so both re-render same frame.
                        settings.update(cx, |s, cx| {
                            let next = !s.dark_mode();
                            s.set_dark_mode(next, cx);
                        });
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
            .child(StyledText::new("Control window (A)"))
            .child(StyledText::new(format!("dark_mode = {dark}")))
            .child(btn)
    }
}

/// B 窗：被动展示当前 mode + 颜色。
struct DisplayWindow {
    settings: Entity<SettingsController>,
}

impl Render for DisplayWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let dark = self.settings.read(cx).dark_mode();
        let theme = self.settings.read(cx).theme();

        div()
            .size_full()
            .bg(theme.color.bg)
            .text_color(theme.color.fg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(StyledText::new("Display window (B)"))
            .child(StyledText::new(format!("observed dark_mode = {dark}")))
            .child(StyledText::new(if dark { "(dark theme)" } else { "(light theme)" }))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let settings = app.new(|_| SettingsController::new());
        let settings_a = settings.clone();
        let settings_b = settings.clone();
        app.open_window(
            WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Control".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_window, cx| cx.new(|_| ControlWindow { settings: settings_a }),
        )
        .expect("open control window");
        app.open_window(
            WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Display".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_window, cx| cx.new(|_| DisplayWindow { settings: settings_b }),
        )
        .expect("open display window");
    });
}
