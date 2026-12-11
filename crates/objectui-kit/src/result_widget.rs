//! Result widget — status result page (icon + title + description + action).
//!
//! v0: centered column. Variant picks icon glyph + accent color.

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, Hsla, IntoElement, ParentElement, Role, SharedString, Styled, StyledText,
    div, px,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResultVariant {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

pub struct Result {
    variant: ResultVariant,
    title: SharedString,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    fg: Option<Hsla>,
    accent: Option<Hsla>,
}

impl Result {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            variant: ResultVariant::default(),
            title: title.into(),
            description: None,
            action: None,
            fg: None,
            accent: None,
        }
    }

    pub fn variant(mut self, v: ResultVariant) -> Self {
        self.variant = v;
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

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self.accent.get_or_insert(match self.variant {
            ResultVariant::Info => theme.color.primary,
            ResultVariant::Success => theme.color.accent,
            ResultVariant::Warning => theme.color.accent,
            ResultVariant::Error => theme.color.error,
        });
        self
    }
}

impl IntoElement for Result {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let accent = self.accent.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let _ = Role::Group;
        let mut col: Div = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .py(px(32.))
            .text_color(fg)
            .child(
                // 结果符号用内置 SVG 图标（不再渲染文字字符）。
                match self.variant {
                    ResultVariant::Info => crate::builtin_icon(
                        "info",
                        include_bytes!("../assets/icons/info.svg"),
                        48.,
                    ),
                    ResultVariant::Success => crate::builtin_icon(
                        "check",
                        include_bytes!("../assets/icons/check.svg"),
                        48.,
                    ),
                    ResultVariant::Warning => crate::builtin_icon(
                        "warning",
                        include_bytes!("../assets/icons/warning.svg"),
                        48.,
                    ),
                    ResultVariant::Error => crate::builtin_icon(
                        "close",
                        include_bytes!("../assets/icons/close.svg"),
                        48.,
                    ),
                },
            )
            .child(StyledText::new(self.title));
        if let Some(d) = self.description {
            col = col.child(div().text_color(accent).child(StyledText::new(d)));
        }
        if let Some(a) = self.action {
            col = col.child(a);
        }
        col.into_any_element()
    }
}
