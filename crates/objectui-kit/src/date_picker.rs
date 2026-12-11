//! DatePicker widget — date string input (v0: read-only display).
//!
//! v0: renders a `value` (ISO date string) in a field. Calendar popup +
//! real editing deferred.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, SharedString, Styled, StyledText, div, px};

pub struct DatePicker {
    value: SharedString,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
}

impl DatePicker {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self { value: value.into(), bg: None, fg: None }
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.muted);
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl IntoElement for DatePicker {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.9, 1.));
        let fg = self.fg.unwrap_or(gpui::black());
        let _ = Role::TextInput;
        div()
            .h(px(32.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .bg(bg)
            .text_color(fg)
            // 前缀用 ASCII（emoji 📅 不在字体 atlas → 乱码）。
            .child(StyledText::new(SharedString::from("Date: ")))
            .child(StyledText::new(self.value))
            .into_any_element()
    }
}
