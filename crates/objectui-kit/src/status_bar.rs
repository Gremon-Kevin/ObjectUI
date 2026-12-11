//! StatusBar — 底部状态栏：左段弹性占满、右段靠右贴边。
//!
//! 两段都是可选：只给 `left` 就是左对齐一行字（老 `new(content)` 的行为），
//! 两段都给就是资源管理器那种「项数 · 选中 · 剪贴板 | 排序 ↑ · 列表」。
//! 底色/字色/高度/内边距走 `Skin`，`.oui` 的 `skin-*` 属性直接落进来。

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, Hsla, IntoElement, ParentElement, Pixels, SharedString, Styled, StyledText,
    div, px,
};

use crate::menu::Skin;

pub struct StatusBar {
    left: SharedString,
    right: SharedString,
    skin: Skin,
    /// 右段字色（None = 皮肤 fg 再压暗一档）。
    right_fg: Option<Hsla>,
    /// 字号（None = 11px）。
    font_size: Option<Pixels>,
    /// 段间距（None = 8px）。
    gap: Option<Pixels>,
    theme_fg: Option<Hsla>,
}

impl StatusBar {
    pub fn new(content: impl Into<SharedString>) -> Self {
        Self {
            left: content.into(),
            right: SharedString::default(),
            skin: Skin::default(),
            right_fg: None,
            font_size: None,
            gap: None,
            theme_fg: None,
        }
    }

    /// 右段（靠右贴边）。给了才画。
    pub fn right(mut self, content: impl Into<SharedString>) -> Self {
        self.right = content.into();
        self
    }

    pub fn right_fg(mut self, c: Hsla) -> Self {
        self.right_fg = Some(c);
        self
    }

    pub fn skin(mut self, skin: Skin) -> Self {
        self.skin = skin;
        self
    }

    pub fn font_size(mut self, s: Pixels) -> Self {
        self.font_size = Some(s);
        self
    }

    pub fn gap(mut self, g: Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.skin.bg.get_or_insert(theme.color.bg);
        self.theme_fg.get_or_insert(theme.color.fg);
        self
    }
}

impl IntoElement for StatusBar {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.skin.bg.unwrap_or(gpui::hsla(220., 0.1, 0.15, 1.));
        let fg = self.skin.fg.or(self.theme_fg).unwrap_or(gpui::white());
        let mut right_fg = self.right_fg.unwrap_or(fg);
        if self.right_fg.is_none() {
            right_fg.a *= 0.7;
        }
        let height = self.skin.height.unwrap_or(px(24.));
        let pad_x = self.skin.pad_x.unwrap_or(px(8.));
        let size = self.font_size.unwrap_or(px(11.));
        let gap = self.gap.unwrap_or(px(8.));

        let mut bar: Div = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(gap)
            .px(pad_x)
            .h(height)
            .bg(bg)
            .text_color(fg)
            .text_size(size);
        bar = bar.child(
            div()
                .flex_grow(1.0)
                .min_w_0()
                .text_ellipsis()
                .child(StyledText::new(self.left)),
        );
        if !self.right.is_empty() {
            bar = bar.child(
                div()
                    .flex_none()
                    .text_color(right_fg)
                    .child(StyledText::new(self.right)),
            );
        }
        bar.into_any_element()
    }
}
