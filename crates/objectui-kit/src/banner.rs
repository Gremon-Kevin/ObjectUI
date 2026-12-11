//! Banner widget — 全宽提示带（拖放落点、全局状态条之类的"横条"）。
//!
//! 与 Alert 的分工：Alert 是圆角卡片 + 左侧 4px 描边，适合嵌在内容里；
//! Banner 通栏、无圆角、可给拟高度（0 = 收起），适合贴在工具栏下面。
//!
//! 结构：`[强调条] 主文案  次文案`

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Styled, StyledText, div, px,
};

pub struct Banner {
    message: SharedString,
    detail: Option<SharedString>,
    height: Option<gpui::Pixels>,
    bg: Option<Hsla>,
    accent: Option<Hsla>,
    accent_w: Option<gpui::Pixels>,
    accent_h: Option<gpui::Pixels>,
    message_fg: Option<Hsla>,
    message_size: Option<gpui::Pixels>,
    detail_fg: Option<Hsla>,
    detail_size: Option<gpui::Pixels>,
    pad_x: Option<gpui::Pixels>,
    gap: Option<gpui::Pixels>,
    id: Option<ElementId>,
}

impl Banner {
    pub fn new(message: impl Into<SharedString>) -> Self {
        Self {
            message: message.into(),
            detail: None,
            height: None,
            bg: None,
            accent: None,
            accent_w: None,
            accent_h: None,
            message_fg: None,
            message_size: None,
            detail_fg: None,
            detail_size: None,
            pad_x: None,
            gap: None,
            id: None,
        }
    }

    pub fn detail(mut self, d: impl Into<SharedString>) -> Self {
        self.detail = Some(d.into());
        self
    }

    /// 拟高度：写 0 时整条收起（比 `if` 生成/销毁子树省事，也不闪）。
    pub fn height(mut self, h: gpui::Pixels) -> Self {
        self.height = Some(h);
        self
    }

    pub fn bg(mut self, c: Hsla) -> Self {
        self.bg = Some(c);
        self
    }

    pub fn accent(mut self, c: Hsla) -> Self {
        self.accent = Some(c);
        self
    }

    pub fn accent_w(mut self, w: gpui::Pixels) -> Self {
        self.accent_w = Some(w);
        self
    }

    pub fn accent_h(mut self, h: gpui::Pixels) -> Self {
        self.accent_h = Some(h);
        self
    }

    pub fn message_fg(mut self, c: Hsla) -> Self {
        self.message_fg = Some(c);
        self
    }

    pub fn message_size(mut self, s: gpui::Pixels) -> Self {
        self.message_size = Some(s);
        self
    }

    pub fn detail_fg(mut self, c: Hsla) -> Self {
        self.detail_fg = Some(c);
        self
    }

    pub fn detail_size(mut self, s: gpui::Pixels) -> Self {
        self.detail_size = Some(s);
        self
    }

    pub fn pad_x(mut self, p: gpui::Pixels) -> Self {
        self.pad_x = Some(p);
        self
    }

    pub fn gap(mut self, g: gpui::Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl IntoElement for Banner {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(160., 0.4, 0.1, 1.));
        let accent = self.accent.unwrap_or(gpui::hsla(160., 0.6, 0.45, 1.));
        let message_fg = self.message_fg.unwrap_or(gpui::hsla(160., 0.5, 0.7, 1.));
        let detail_fg = self.detail_fg.unwrap_or(gpui::hsla(160., 0.2, 0.45, 1.));
        let _ = Role::Status;

        let mut row = div()
            .id(self.id.unwrap_or_else(|| "kit-banner".into()))
            .flex_none()
            .h(self.height.unwrap_or(px(28.)))
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(self.gap.unwrap_or(px(8.)))
            .px(self.pad_x.unwrap_or(px(12.)))
            .overflow_hidden()
            .bg(bg);

        if self.height != Some(px(0.)) {
            row = row.child(
                div()
                    .flex_none()
                    .w(self.accent_w.unwrap_or(px(14.)))
                    .h(self.accent_h.unwrap_or(px(14.)))
                    .bg(accent),
            );
            row = row.child(
                div()
                    .flex_none()
                    .text_size(self.message_size.unwrap_or(px(12.)))
                    .text_color(message_fg)
                    .child(StyledText::new(self.message.clone())),
            );
            if let Some(d) = self.detail {
                row = row.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_size(self.detail_size.unwrap_or(px(11.)))
                        .text_color(detail_fg)
                        .child(StyledText::new(d)),
                );
            }
        }
        row.into_any_element()
    }
}
