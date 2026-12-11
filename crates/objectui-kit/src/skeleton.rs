//! Skeleton widget — loading placeholder shimmer block.
//!
//! v0: a static muted block (no shimmer animation). Pulsating animation
//! can be applied via `transition { properties = ["opacity"] }`.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, Styled, div, px};

pub struct Skeleton {
    w: f32,
    h: f32,
    bg: Option<Hsla>,
}

impl Skeleton {
    pub fn new() -> Self {
        Self { w: 120., h: 16., bg: None }
    }

    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.w = w.max(1.);
        self.h = h.max(1.);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.muted);
        self
    }
}

impl Default for Skeleton {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Skeleton {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        div()
            .w(px(self.w))
            .h(px(self.h))
            .bg(bg)
            .rounded(px(4.))
            .into_any_element()
    }
}
