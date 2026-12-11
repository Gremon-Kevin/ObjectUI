//! Single-line text input (v0 — read-only display).
//!
//! v0 renders the current `value` as a styled box with a placeholder when
//! empty. Real text editing (cursor, selection, IME, keyboard input) is
//! deferred to §3.18.1 (M3+).

use objectui_core as gpui;
use gpui::{Div, Hsla, IntoElement, ParentElement, SharedString, Styled, StyledText, div, px};

pub struct TextField {
    value: SharedString,
    placeholder: SharedString,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    placeholder_fg: Option<Hsla>,
}

impl TextField {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            placeholder: "".into(),
            bg: None,
            fg: None,
            border: None,
            placeholder_fg: None,
        }
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = p.into();
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.muted);
        self.fg.get_or_insert(theme.color.fg);
        self.border.get_or_insert(theme.color.border);
        self.placeholder_fg.get_or_insert(theme.color.muted);
        self
    }
}

impl IntoElement for TextField {
    type Element = Div;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.95, 1.));
        let fg = self.fg.unwrap_or(gpui::black());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.7, 1.));
        let placeholder_fg = self.placeholder_fg.unwrap_or(gpui::hsla(0., 0., 0.5, 1.));

        let is_empty = self.value.is_empty();
        let text_color = if is_empty { placeholder_fg } else { fg };
        let text: SharedString = if is_empty {
            self.placeholder
        } else {
            self.value
        };

        div()
            .h(px(32.))
            .w_full()
            .px(px(8.))
            .flex()
            .items_center()
            .bg(bg)
            .text_color(text_color)
            .border_1()
            .border_color(border)
            .child(StyledText::new(text))
    }
}
