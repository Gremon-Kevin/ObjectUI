//! Spacer widget — a flexible empty element that grows to fill available space.
//!
//! v0: `div().flex_1()`。用于 Row/Column 内推开其他子节点。

use objectui_core as gpui;
use gpui::{AnyElement, IntoElement, Styled, div};

pub struct Spacer;

impl Spacer {
    pub fn new() -> Self {
        Self
    }
}

impl Default for Spacer {
    fn default() -> Self {
        Self
    }
}

impl IntoElement for Spacer {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        div().flex_1().into_any_element()
    }
}
