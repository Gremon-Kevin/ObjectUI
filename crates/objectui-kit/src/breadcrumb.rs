//! Breadcrumb widget — a horizontal navigation trail with separators.

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct Breadcrumb {
    items: Vec<SharedString>,
    separator: SharedString,
    fg: Option<Hsla>,
    accent: Option<Hsla>,
}

impl Breadcrumb {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            separator: "/".into(),
            fg: None,
            accent: None,
        }
    }

    pub fn item(mut self, label: impl Into<SharedString>) -> Self {
        self.items.push(label.into());
        self
    }

    pub fn separator(mut self, s: impl Into<SharedString>) -> Self {
        self.separator = s.into();
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self.accent.get_or_insert(theme.color.accent);
        self
    }
}

impl Default for Breadcrumb {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Breadcrumb {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let accent = self.accent.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let mut row: Div = div().flex().flex_row().items_center().gap(px(4.));
        let last = self.items.len();
        for (i, label) in self.items.into_iter().enumerate() {
            let is_last = i + 1 == last;
            let c = if is_last { accent } else { fg };
            row = row.child(
                div()
                    .id(format!("kit-crumb-{}", i))
                    .role(Role::Link)
                    .aria_label(label.clone())
                    .text_color(c)
                    .child(StyledText::new(label)),
            );
            if !is_last {
                row = row.child(StyledText::new(self.separator.clone()));
            }
        }
        let _ = Role::Navigation;
        row.into_any_element()
    }
}
