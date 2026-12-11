//! EmptyState widget — centered title + description + optional action.

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, ElementId, Hsla, IntoElement, ParentElement, Role, SharedString, Styled,
    StyledText, div, px,
};

pub struct EmptyState {
    title: Option<SharedString>,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    fg: Option<Hsla>,
    muted: Option<Hsla>,
    title_size: Option<gpui::Pixels>,
    desc_size: Option<gpui::Pixels>,
    pad_y: Option<gpui::Pixels>,
    gap: Option<gpui::Pixels>,
    start: bool,
    fill: bool,
    id: Option<ElementId>,
}

impl EmptyState {
    pub fn new() -> Self {
        Self {
            title: None,
            description: None,
            action: None,
            fg: None,
            muted: None,
            title_size: None,
            desc_size: None,
            pad_y: None,
            gap: None,
            start: false,
            fill: false,
            id: None,
        }
    }

    pub fn title(mut self, t: impl Into<SharedString>) -> Self {
        self.title = Some(t.into());
        self
    }

    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }

    pub fn action(mut self, c: impl IntoElement) -> Self {
        self.action = Some(c.into_any_element());
        self
    }

    /// 标题颜色（默认取 `fg`）。
    pub fn fg(mut self, c: Hsla) -> Self {
        self.fg = Some(c);
        self
    }

    /// 说明文字颜色（默认取 `muted`）。
    pub fn muted(mut self, c: Hsla) -> Self {
        self.muted = Some(c);
        self
    }

    pub fn title_size(mut self, s: gpui::Pixels) -> Self {
        self.title_size = Some(s);
        self
    }

    pub fn desc_size(mut self, s: gpui::Pixels) -> Self {
        self.desc_size = Some(s);
        self
    }

    pub fn pad_y(mut self, p: gpui::Pixels) -> Self {
        self.pad_y = Some(p);
        self
    }

    pub fn gap(mut self, g: gpui::Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    /// 左对齐（默认居中）。列表/网格里的空态常常要贴左上。
    pub fn align_start(mut self, on: bool) -> Self {
        self.start = on;
        self
    }

    /// 吃掉父容器剩余高度并垂直居中（空态铺满内容区时用）。
    pub fn fill(mut self, on: bool) -> Self {
        self.fill = on;
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self.muted.get_or_insert(theme.color.muted);
        self
    }
}

impl Default for EmptyState {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for EmptyState {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let muted = self.muted.unwrap_or(gpui::hsla(0., 0., 0.5, 1.));
        let mut col: Div = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(self.gap.unwrap_or(px(4.)))
            .py(self.pad_y.unwrap_or(px(24.)))
            .text_color(fg);
        if self.start {
            col = col.items_start();
        }
        if self.fill {
            col = col.w_full().flex_grow(1.0);
        }
        if let Some(t) = self.title {
            let mut el = div().text_color(fg).child(StyledText::new(t));
            if let Some(s) = self.title_size {
                el = el.text_size(s);
            }
            col = col.child(el);
        }
        if let Some(d) = self.description {
            let mut el = div().text_color(muted).child(StyledText::new(d));
            if let Some(s) = self.desc_size {
                el = el.text_size(s);
            }
            col = col.child(el);
        }
        if let Some(a) = self.action {
            col = col.child(a);
        }
        let _ = self.id;
        let _ = Role::Group;
        col.into_any_element()
    }
}
