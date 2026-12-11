//! TextArea widget — multi-line read-only text display (v0).
//!
//! v0: renders a `value` SharedString with `min_h` for multi-line appearance.
//! Editable multi-line input deferred (needs a multi-line TextInputState).

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, SharedString, Styled, div, px};

pub struct TextArea {
    value: SharedString,
    min_h: f32,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
}

impl TextArea {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            min_h: 80.,
            bg: None,
            fg: None,
            border: None,
        }
    }

    pub fn min_h(mut self, h: f32) -> Self {
        self.min_h = h.max(20.);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self.fg.get_or_insert(theme.color.fg);
        self.border.get_or_insert(theme.color.border);
        self
    }
}

impl IntoElement for TextArea {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::white());
        let fg = self.fg.unwrap_or(gpui::black());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let _ = Role::TextInput;
        div()
            .w_full()
            .min_h(px(self.min_h))
            .p(px(8.))
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .rounded(px(4.))
            .child(gpui::StyledText::new(self.value))
            .into_any_element()
    }
}
