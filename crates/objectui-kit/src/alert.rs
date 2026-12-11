//! Alert widget — a rounded card with a colored left border, message, and close.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlertVariant {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

pub struct Alert {
    message: SharedString,
    variant: AlertVariant,
    on_close: Option<Rc<dyn Fn(&mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    id: Option<ElementId>,
}

impl Alert {
    pub fn new(message: impl Into<SharedString>) -> Self {
        Self {
            message: message.into(),
            variant: AlertVariant::default(),
            on_close: None,
            bg: None,
            fg: None,
            border: None,
            id: None,
        }
    }

    pub fn variant(mut self, v: AlertVariant) -> Self {
        self.variant = v;
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        let (b, f, br) = match self.variant {
            AlertVariant::Info => (theme.color.muted, theme.color.fg, theme.color.primary),
            AlertVariant::Success => (theme.color.muted, theme.color.fg, theme.color.accent),
            AlertVariant::Warning => (theme.color.muted, theme.color.fg, theme.color.accent),
            AlertVariant::Error => (theme.color.muted, theme.color.fg, theme.color.error),
        };
        self.bg.get_or_insert(b);
        self.fg.get_or_insert(f);
        self.border.get_or_insert(br);
        self
    }
}

impl IntoElement for Alert {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.95, 1.));
        let fg = self.fg.unwrap_or(gpui::black());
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
        let mut needs_id = false;
        if let Some(cb) = self.on_close {
            row = row.child(
                div()
                    .id("kit-alert-close")
                    .role(Role::Button)
                    .aria_label("Close")
                    .cursor_pointer()
                    .child(crate::builtin_icon(
                        "close",
                        include_bytes!("../assets/icons/close.svg"),
                        12.,
                    ))
                    .on_click(move |_evt, _win, cx| (cb)(cx)),
            );
            needs_id = true;
        }
        let el = match self.id {
            Some(id) => row.id(id).role(Role::Alert).aria_label(self.message).into_any_element(),
            None if needs_id => {
                row.id("kit-alert").role(Role::Alert).aria_label(self.message).into_any_element()
            }
            None => row.into_any_element(),
        };
        el
    }
}
