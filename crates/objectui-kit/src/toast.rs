//! Toast widget — brief floating notification (v0: inline, not floating).
//!
//! v0: renders as a rounded card with message + optional action. Floating
//! positioning + auto-dismiss timer + stacking queue deferred (needs an
//! overlay/portal mechanism). Use inside a Column to show stacked toasts.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastVariant {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

pub struct Toast {
    message: SharedString,
    variant: ToastVariant,
    action_label: Option<SharedString>,
    on_action: Option<Rc<dyn Fn(&mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
}

impl Toast {
    pub fn new(message: impl Into<SharedString>) -> Self {
        Self {
            message: message.into(),
            variant: ToastVariant::default(),
            action_label: None,
            on_action: None,
            bg: None,
            fg: None,
            border: None,
        }
    }

    pub fn variant(mut self, v: ToastVariant) -> Self {
        self.variant = v;
        self
    }

    pub fn action(mut self, label: impl Into<SharedString>, f: impl Fn(&mut App) + 'static) -> Self {
        self.action_label = Some(label.into());
        self.on_action = Some(Rc::new(f));
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        let (bg, fg, br) = match self.variant {
            ToastVariant::Info => (theme.color.bg, theme.color.fg, theme.color.primary),
            ToastVariant::Success => (theme.color.bg, theme.color.fg, theme.color.accent),
            ToastVariant::Warning => (theme.color.bg, theme.color.fg, theme.color.accent),
            ToastVariant::Error => (theme.color.bg, theme.color.fg, theme.color.error),
        };
        self.bg.get_or_insert(bg);
        self.fg.get_or_insert(fg);
        self.border.get_or_insert(br);
        self
    }
}

impl IntoElement for Toast {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.2, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let border = self.border.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let mut row: Div = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .bg(bg)
            .text_color(fg)
            .border_l_4()
            .border_color(border)
            .rounded(px(4.))
            .px(px(12.))
            .py(px(8.))
            .child(StyledText::new(self.message.clone()));
        if let (Some(label), Some(cb)) = (self.action_label, self.on_action) {
            let _ = Role::Alert;
            row = row.child(
                div()
                    .id("kit-toast-action")
                    .text_color(border)
                    .cursor_pointer()
                    .child(StyledText::new(label))
                    .on_click(move |_evt, _win, cx| (cb)(cx)),
            );
        }
        let _ = Role::Alert;
        row.into_any_element()
    }
}

/// Snackbar — a Toast with a required action button (alias semantics).
pub struct Snackbar {
    inner: Toast,
}

impl Snackbar {
    pub fn new(message: impl Into<SharedString>, action_label: impl Into<SharedString>, f: impl Fn(&mut App) + 'static) -> Self {
        let label: SharedString = action_label.into();
        Self { inner: Toast::new(message).action(label, f) }
    }

    pub fn variant(mut self, v: ToastVariant) -> Self {
        self.inner = self.inner.variant(v);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.inner = self.inner.themed(theme);
        self
    }
}

impl IntoElement for Snackbar {
    type Element = AnyElement;
    fn into_element(self) -> Self::Element {
        self.inner.into_element()
    }
}
