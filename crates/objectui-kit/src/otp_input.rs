//! OTPInput widget — one-time-password code input (v0: single field display).
//!
//! v0: renders the code as a single read-only text in a row of slots.
//! Multi-box editable input deferred (needs focus traversal + per-digit
//! TextInputState).

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, SharedString, Styled, StyledText, div, px};

pub struct OtpInput {
    value: SharedString,
    length: usize,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
}

impl OtpInput {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self { value: value.into(), length: 6, bg: None, fg: None, border: None }
    }

    pub fn length(mut self, n: usize) -> Self {
        self.length = n.max(1);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self.fg.get_or_insert(theme.color.fg);
        self.border.get_or_insert(theme.color.border);
        self
    }
}

impl IntoElement for OtpInput {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::white());
        let fg = self.fg.unwrap_or(gpui::black());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let _ = Role::Group;
        let chars: Vec<char> = self.value.chars().collect();
        let mut row: Div = div().flex().flex_row().gap(px(6.));
        for i in 0..self.length {
            let ch = chars.get(i).map(|c| c.to_string()).unwrap_or_default();
            row = row.child(
                div()
                    .w(px(32.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(bg)
                    .text_color(fg)
                    .border_1()
                    .border_color(border)
                    .rounded(px(4.))
                    .child(StyledText::new(SharedString::from(ch))),
            );
        }
        row.into_any_element()
    }
}
