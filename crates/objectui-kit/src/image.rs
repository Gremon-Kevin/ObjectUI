//! Image widget — v0 placeholder div (no real image loading yet).

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Styled, div, px};

pub struct Image {
    path: gpui::SharedString,
    width: Option<f32>,
    height: Option<f32>,
    bg: Option<Hsla>,
}

impl Image {
    pub fn new(path: impl Into<gpui::SharedString>) -> Self {
        Self { path: path.into(), width: None, height: None, bg: None }
    }

    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.width = Some(w.max(1.));
        self.height = Some(h.max(1.));
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.muted);
        self
    }
}

impl IntoElement for Image {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let w = self.width.unwrap_or(96.);
        let h = self.height.unwrap_or(96.);
        let _ = self.path; // v0: no real decode; future: gpui::Img + RenderImage.
        div()
            .w(px(w))
            .h(px(h))
            .bg(bg)
            .rounded(px(4.))
            .into_any_element()
    }
}
