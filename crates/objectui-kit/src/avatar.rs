//! Avatar widget — a circular badge showing centered initials.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, Styled, StyledText, div, px};
use gpui::SharedString;

pub struct Avatar {
    initials: SharedString,
    size: f32,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    font_size: Option<f32>,
}

impl Avatar {
    pub fn new(initials: impl Into<SharedString>) -> Self {
        Self { initials: initials.into(), size: 32., bg: None, fg: None, font_size: None }
    }

    pub fn size(mut self, s: f32) -> Self {
        self.size = s.max(8.);
        self
    }

    /// 底色（不吃主题）：登录页头像用 `#2A3245`。
    pub fn bg(mut self, c: impl Into<Hsla>) -> Self {
        self.bg = Some(c.into());
        self
    }

    pub fn fg(mut self, c: impl Into<Hsla>) -> Self {
        self.fg = Some(c.into());
        self
    }

    /// 首字母字号。默认按尺寸给（s × 0.4），瓦片 72 / 密码页 96 都需要显式调。
    pub fn font_size(mut self, s: f32) -> Self {
        self.font_size = Some(s);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.accent);
        self.fg.get_or_insert(theme.color.bg);
        self
    }
}

impl IntoElement for Avatar {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(280., 0.55, 0.6, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let s = self.size;
        let font = self.font_size.unwrap_or(s * 0.4);
        // Decorative avatar; role would require a stateful id which callers can
        // add via an outer wrapper. Keep stateless for v0.
        let _ = Role::Image;
        div()
            .w(px(s))
            .h(px(s))
            .rounded_full()
            .bg(bg)
            .text_color(fg)
            .text_size(px(font))
            .flex()
            .items_center()
            .justify_center()
            .child(StyledText::new(self.initials))
            .into_any_element()
    }
}
