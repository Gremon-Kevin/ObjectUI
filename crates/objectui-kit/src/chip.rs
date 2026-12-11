//! Chip widget — a small pill label with an optional close button.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChipVariant {
    #[default]
    Neutral,
    Primary,
    Accent,
}

pub struct Chip {
    label: SharedString,
    variant: ChipVariant,
    on_close: Option<Rc<dyn Fn(&mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
    interaction: Option<objectui_theme::InteractionSet>,
}

impl Chip {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            variant: ChipVariant::default(),
            on_close: None,
            bg: None,
            fg: None,
            id: None,
            interaction: None,
        }
    }

    pub fn variant(mut self, v: ChipVariant) -> Self {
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
        let (bg, fg) = match self.variant {
            ChipVariant::Neutral => (theme.color.muted, theme.color.fg),
            ChipVariant::Primary => (theme.color.primary, theme.color.bg),
            ChipVariant::Accent => (theme.color.accent, theme.color.bg),
        };
        self.bg.get_or_insert(bg);
        self.fg.get_or_insert(fg);
        self.interaction = Some(theme.interaction);
        self
    }
}

impl IntoElement for Chip {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let fg = self.fg.unwrap_or(gpui::black());

        let mut row: Div = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .py(px(2.))
            .rounded(px(12.))
            .bg(bg)
            .text_color(fg)
            .child(StyledText::new(self.label.clone()));

        if let Some(cb) = self.on_close {
            let id = self.id.unwrap_or_else(|| "kit-chip".into());
            let close_btn = div()
                .id("kit-chip-close")
                .role(Role::Button)
                .aria_label("Remove")
                .cursor_pointer()
                .child(crate::builtin_icon(
                    "close",
                    include_bytes!("../assets/icons/close.svg"),
                    10.,
                ))
                .on_click(move |_evt, _win, cx| (cb)(cx));
            let close_btn = if let Some(inter) = self.interaction {
                crate::kit_interactive(close_btn, &inter)
            } else {
                close_btn
            };
            row = row.child(close_btn);
            let _ = id;
        } else {
            let _ = self.id;
        }
        row.into_any_element()
    }
}
