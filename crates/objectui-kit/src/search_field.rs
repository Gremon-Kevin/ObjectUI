//! SearchField widget — text input with a leading search icon (v0 read-only).
//!
//! v0: renders an icon + a read-only text display (value OneWay). Real
//! editable input reuses TextInputState; deferred wiring to kit SearchField.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, SharedString, Styled, StyledText, div, px};

pub struct SearchField {
    value: SharedString,
    placeholder: SharedString,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
}

impl SearchField {
    pub fn new() -> Self {
        Self {
            value: SharedString::from(""),
            placeholder: SharedString::from("search..."),
            bg: None,
            fg: None,
        }
    }

    pub fn value(mut self, v: impl Into<SharedString>) -> Self {
        self.value = v.into();
        self
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = p.into();
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.muted);
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl Default for SearchField {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for SearchField {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.9, 1.));
        let fg = self.fg.unwrap_or(gpui::black());
        let display = if self.value.is_empty() { self.placeholder } else { self.value };
        let _ = Role::TextInput;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .h(px(32.))
            .px(px(8.))
            .bg(bg)
            .text_color(fg)
            .child(StyledText::new(SharedString::from("🔍")))
            .child(StyledText::new(display))
            .into_any_element()
    }
}
