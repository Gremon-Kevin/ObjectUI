//! ButtonGroup widget — a horizontal/vertical group of buttons sharing a border.
//!
//! v0: children are AnyElement (caller passes Button instances). Adjacent
//! borders collapse for a connected look.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Styled, div, px};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonGroupDirection {
    #[default]
    Horizontal,
    Vertical,
}

pub struct ButtonGroup {
    children: Vec<AnyElement>,
    direction: ButtonGroupDirection,
    bg: Option<Hsla>,
    border: Option<Hsla>,
}

impl ButtonGroup {
    pub fn new() -> Self {
        Self { children: Vec::new(), direction: ButtonGroupDirection::default(), bg: None, border: None }
    }

    pub fn direction(mut self, d: ButtonGroupDirection) -> Self {
        self.direction = d;
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.muted);
        self.border.get_or_insert(theme.color.border);
        self
    }
}

impl Default for ButtonGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for ButtonGroup {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let mut el: Div = match self.direction {
            ButtonGroupDirection::Horizontal => div().flex().flex_row(),
            ButtonGroupDirection::Vertical => div().flex().flex_col(),
        };
        el = el.border_1().border_color(border).overflow_hidden();
        // Wrap each child with a border to collapse shared edges.
        let mut wrapped: Vec<AnyElement> = Vec::new();
        for (i, c) in self.children.into_iter().enumerate() {
            let mut cell: Div = div().child(c);
            if i > 0 {
                cell = match self.direction {
                    ButtonGroupDirection::Horizontal => cell.border_l_1().border_color(border),
                    ButtonGroupDirection::Vertical => cell.border_t_1().border_color(border),
                };
            }
            wrapped.push(cell.into_any_element());
        }
        el.children(wrapped).into_any_element()
    }
}
