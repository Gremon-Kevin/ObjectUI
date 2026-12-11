//! Badge widget — small count/label overlay (v0: inline pill, not overlaid).
//!
//! v0: renders as a small colored pill with text content. Overlay positioning
//! on a parent (e.g. unread count on an icon) is deferred.

use objectui_core as gpui;
use gpui::{AnyElement, Div, Hsla, IntoElement, ParentElement, Role, Styled, StyledText, div, px};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeVariant {
    #[default]
    Neutral,
    Primary,
    Accent,
    Error,
}

pub struct Badge {
    content: gpui::SharedString,
    variant: BadgeVariant,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
}

impl Badge {
    pub fn new(content: impl Into<gpui::SharedString>) -> Self {
        Self { content: content.into(), variant: BadgeVariant::default(), bg: None, fg: None }
    }

    pub fn variant(mut self, v: BadgeVariant) -> Self {
        self.variant = v;
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        let (bg, fg) = match self.variant {
            BadgeVariant::Neutral => (theme.color.muted, theme.color.fg),
            BadgeVariant::Primary => (theme.color.primary, theme.color.bg),
            BadgeVariant::Accent => (theme.color.accent, theme.color.bg),
            BadgeVariant::Error => (theme.color.error, theme.color.bg),
        };
        self.bg.get_or_insert(bg);
        self.fg.get_or_insert(fg);
        self
    }
}

impl IntoElement for Badge {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let fg = self.fg.unwrap_or(gpui::black());
        let _ = Role::Image;
        div()
            .flex()
            .items_center()
            .justify_center()
            .min_w(px(16.))
            .h(px(20.))
            .px(px(6.))
            .rounded(px(10.))
            .bg(bg)
            .text_color(fg)
            .text_size(px(12.))
            .child(StyledText::new(self.content))
            .into_any_element()
    }
}
