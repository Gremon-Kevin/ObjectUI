//! Statistic widget — large numeric value with a label.
//!
//! v0: title (small muted) + value (large bold). Optional suffix (e.g. "%").

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, Styled, StyledText, div, px};
use gpui::SharedString;

pub struct Statistic {
    title: SharedString,
    value: SharedString,
    suffix: Option<SharedString>,
    fg: Option<Hsla>,
    muted: Option<Hsla>,
}

impl Statistic {
    pub fn new(title: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self { title: title.into(), value: value.into(), suffix: None, fg: None, muted: None }
    }

    pub fn suffix(mut self, s: impl Into<SharedString>) -> Self {
        self.suffix = Some(s.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self.muted.get_or_insert(theme.color.border);
        self
    }
}

impl IntoElement for Statistic {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let muted = self.muted.unwrap_or(gpui::hsla(0., 0., 0.5, 1.));
        let _ = Role::Group;
        let mut value_row: Div = div()
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(2.))
            .child(div().text_size(px(28.)).text_color(fg).child(gpui::StyledText::new(self.value)));
        if let Some(s) = self.suffix {
            value_row = value_row.child(
                div().text_size(px(16.)).text_color(fg).child(gpui::StyledText::new(s)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(12.)).text_color(muted).child(gpui::StyledText::new(self.title)))
            .child(value_row)
            .into_any_element()
    }
}
