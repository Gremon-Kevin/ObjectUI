//! Grid widget — CSS grid container with a fixed column count.
//!
//! v0: `div().grid().grid_cols(n)`。children 自动 flow 进 grid cells。

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Styled, div, px};

pub struct Grid {
    children: Vec<AnyElement>,
    cols: u16,
    gap: Option<f32>,
    bg: Option<Hsla>,
}

impl Grid {
    pub fn new(cols: u16) -> Self {
        Self { children: Vec::new(), cols: cols.max(1), gap: None, bg: None }
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    pub fn gap(mut self, g: f32) -> Self {
        self.gap = Some(g);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self
    }
}

impl IntoElement for Grid {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let mut el: Div = div().grid().grid_cols(self.cols);
        if let Some(g) = self.gap {
            el = el.gap(px(g));
        }
        if let Some(bg) = self.bg {
            el = el.bg(bg);
        }
        el.children(self.children).into_any_element()
    }
}
