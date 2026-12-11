//! Timeline widget — vertical list of timestamped events.
//!
//! v0: each item is a dot + content row. Controller supplies `Vec<BridgeValue>`
//! items; interp for-iter with `item.time`/`item.text` field access via Map.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, Styled, div, px};

pub struct TimelineItem {
    pub time: gpui::SharedString,
    pub text: gpui::SharedString,
}

pub struct Timeline {
    items: Vec<TimelineItem>,
    fg: Option<Hsla>,
    accent: Option<Hsla>,
}

impl Timeline {
    pub fn new() -> Self {
        Self { items: Vec::new(), fg: None, accent: None }
    }

    pub fn item(mut self, time: impl Into<gpui::SharedString>, text: impl Into<gpui::SharedString>) -> Self {
        self.items.push(TimelineItem { time: time.into(), text: text.into() });
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self.accent.get_or_insert(theme.color.accent);
        self
    }
}

impl Default for Timeline {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Timeline {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let accent = self.accent.unwrap_or(gpui::hsla(280., 0.55, 0.6, 1.));
        let _ = Role::List;
        let mut col: Div = div().flex().flex_col().gap(px(8.));
        for it in self.items {
            let dot = div().w(px(12.)).h(px(12.)).rounded_full().bg(accent).mt(px(4.));
            let time_el = div().text_color(accent).child(gpui::StyledText::new(it.time)).into_any_element();
            let text_el = div().text_color(fg).child(gpui::StyledText::new(it.text)).into_any_element();
            let body = div().flex().flex_col().gap(px(2.)).child(time_el).child(text_el);
            let row = div().flex().flex_row().gap(px(8.)).child(dot).child(body);
            col = col.child(row);
        }
        col.into_any_element()
    }
}
