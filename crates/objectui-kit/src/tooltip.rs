//! Tooltip (v0 — static label).
//!
//! v0: renders the content text in a small bordered pill. The
//! hover-reveal behavior (show only while the anchor is hovered, with show
//! delay + anchored positioning) is deferred — TODO: requires an
//! `Entity<TooltipState>` host view so `on_hover` can flip state and drive
//! `cx.notify()` for a same-frame re-render. The v0 widget is enough to
//! validate the visual chrome end-to-end.

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct Tooltip {
    content: SharedString,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    id: Option<ElementId>,
}

impl Tooltip {
    pub fn new(content: impl Into<SharedString>) -> Self {
        Self { content: content.into(), bg: None, fg: None, border: None, id: None }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.fg);
        self.fg.get_or_insert(theme.color.bg);
        self.border.get_or_insert(theme.color.border);
        self
    }
}

impl IntoElement for Tooltip {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::black());
        let fg = self.fg.unwrap_or(gpui::white());
        let border = self.border.unwrap_or(gpui::transparent_black());
        let content = self.content.clone();

        div()
            .id(self.id.unwrap_or_else(|| "kit-tooltip".into()))
            .role(Role::Tooltip)
            .aria_label(content.clone())
            .px(px(6.))
            .py(px(2.))
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .child(StyledText::new(content))
            .into_any_element()
    }
}
