//! Divider widget — a 1px horizontal or vertical separator line.
//!
//! v0: decorative (no a11y role). A future version may attach
//! `Role::Separator` + `aria_orientation` when an id is supplied.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, Styled, div, px};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DividerOrientation {
    #[default]
    Horizontal,
    Vertical,
}

pub struct Divider {
    orientation: DividerOrientation,
    color: Option<Hsla>,
}

impl Divider {
    pub fn new() -> Self {
        Self { orientation: DividerOrientation::default(), color: None }
    }

    pub fn orientation(mut self, o: DividerOrientation) -> Self {
        self.orientation = o;
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.color.get_or_insert(theme.color.border);
        self
    }
}

impl Default for Divider {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Divider {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let color = self.color.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        match self.orientation {
            DividerOrientation::Horizontal => div().w_full().h(px(1.)).bg(color),
            DividerOrientation::Vertical => div().h_full().w(px(1.)).bg(color),
        }
        .into_any_element()
    }
}
