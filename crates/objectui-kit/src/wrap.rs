//! Wrap widget — flex-row container that wraps children to the next line.
//!
//! `.child()` 追加；`.gap()` 间距；`.align_start()` 让换行后的行贴顶
//! （默认 flex-wrap 会把每一行按 align-content:stretch 拉满剩余高度，
//! 行与行之间就空出一大块——网格视图必须关掉这个行为），同时铺满宽度。

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Styled, div, px};

pub struct Wrap {
    children: Vec<AnyElement>,
    gap: Option<f32>,
    bg: Option<Hsla>,
    align_start: bool,
}

impl Wrap {
    pub fn new() -> Self {
        Self { children: Vec::new(), gap: None, bg: None, align_start: false }
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    pub fn children(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.children.extend(els);
        self
    }

    pub fn gap(mut self, g: f32) -> Self {
        self.gap = Some(g);
        self
    }

    /// 换行后每行贴顶 + 宽度铺满（网格视图用）。
    pub fn align_start(mut self, on: bool) -> Self {
        self.align_start = on;
        self
    }

    pub fn bg(mut self, c: Hsla) -> Self {
        self.bg = Some(c);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self
    }
}

impl Default for Wrap {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Wrap {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let mut el: Div = div().flex().flex_row().flex_wrap();
        if let Some(g) = self.gap {
            el = el.gap(px(g));
        }
        if self.align_start {
            el = el.content_start().w_full();
        }
        if let Some(bg) = self.bg {
            el = el.bg(bg);
        }
        el.children(self.children).into_any_element()
    }
}
