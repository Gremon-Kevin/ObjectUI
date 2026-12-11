//! Card widget — a rounded rectangular container for grouped content.

use objectui_core as gpui;
use gpui::{AnyElement, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Role, StatefulInteractiveElement, Styled, div, px};

pub struct Card {
    children: Vec<AnyElement>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    padding: Option<f32>,
    radius: Option<f32>,
    width: Option<f32>,
    height: Option<f32>,
    id: Option<ElementId>,
}

impl Card {
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
            bg: None,
            fg: None,
            border: None,
            padding: None,
            radius: None,
            width: None,
            height: None,
            id: None,
        }
    }

    /// 卡片底色（不吃主题）。登录卡片 `#14161C` 用它。
    pub fn bg(mut self, c: impl Into<Hsla>) -> Self {
        self.bg = Some(c.into());
        self
    }

    /// 卡片上的默认文字色（子元素可各自覆盖）。
    pub fn fg(mut self, c: impl Into<Hsla>) -> Self {
        self.fg = Some(c.into());
        self
    }

    pub fn border(mut self, c: impl Into<Hsla>) -> Self {
        self.border = Some(c.into());
        self
    }

    pub fn radius(mut self, r: f32) -> Self {
        self.radius = Some(r);
        self
    }

    pub fn w(mut self, w: Pixels) -> Self {
        self.width = Some(w.as_f32());
        self
    }

    pub fn h(mut self, h: Pixels) -> Self {
        self.height = Some(h.as_f32());
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    pub fn children(mut self, cs: Vec<AnyElement>) -> Self {
        self.children = cs;
        self
    }

    pub fn padding(mut self, p: f32) -> Self {
        self.padding = Some(p);
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self.fg.get_or_insert(theme.color.fg);
        self.border.get_or_insert(theme.color.border);
        self
    }
}

impl Default for Card {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Card {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::white());
        let fg = self.fg.unwrap_or(gpui::black());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let p = self.padding.unwrap_or(12.).max(0.);
        let mut base: Div = div()
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .rounded(px(self.radius.unwrap_or(8.)))
            .p(px(p))
            .children(self.children);
        if let Some(w) = self.width {
            base = base.w(px(w));
        }
        if let Some(h) = self.height {
            base = base.h(px(h));
        }
        match self.id {
            Some(id) => base.id(id).role(Role::Group).aria_label("Card").into_any_element(),
            None => base.into_any_element(),
        }
    }
}
