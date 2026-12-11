//! Collapsible widget — a single expandable/collapsible panel with a header.
//!
//! v0: header row (▶/▾ marker + label) toggles body visibility. The
//! controller holds the `expanded` state (OneWay read) and flips it via
//! `on_toggle`. Mirrors Accordion but single-panel (no sibling stacking).

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct Collapsible {
    label: SharedString,
    expanded: bool,
    on_toggle: Option<Rc<dyn Fn(&mut App) + 'static>>,
    children: Vec<AnyElement>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    id: Option<ElementId>,
}

impl Collapsible {
    pub fn new(label: impl Into<SharedString>, expanded: bool) -> Self {
        Self {
            label: label.into(),
            expanded,
            on_toggle: None,
            children: Vec::new(),
            bg: None,
            fg: None,
            border: None,
            id: None,
        }
    }

    pub fn on_toggle(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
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

impl IntoElement for Collapsible {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::white());
        let fg = self.fg.unwrap_or(gpui::black());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let label = self.label.clone();

        let header = match &self.on_toggle {
            Some(cb) => {
                let cbl = Rc::clone(cb);
                let l = label.clone();
                div()
                    .id(self.id.unwrap_or_else(|| "kit-collapsible".into()))
                    .role(Role::Button)
                    .aria_label(l.clone())
                    .aria_expanded(self.expanded)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .bg(bg)
                    .text_color(fg)
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .on_click(move |_evt, _win, cx| (cbl)(cx))
                    .child(if self.expanded {
                        crate::builtin_icon("chevron-down", include_bytes!("../assets/icons/chevron-down.svg"), 12.)
                    } else {
                        crate::builtin_icon("chevron-right", include_bytes!("../assets/icons/chevron-right.svg"), 12.)
                    })
                    .child(StyledText::new(l))
                    .into_any_element()
            }
            None => div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .py(px(6.))
                .bg(bg)
                .text_color(fg)
                .child(if self.expanded {
                    crate::builtin_icon("chevron-down", include_bytes!("../assets/icons/chevron-down.svg"), 12.)
                } else {
                    crate::builtin_icon("chevron-right", include_bytes!("../assets/icons/chevron-right.svg"), 12.)
                })
                .child(StyledText::new(label))
                .into_any_element(),
        };
        let mut col: Div = div().flex().flex_col();
        col = col.child(header);
        if self.expanded {
            col = col.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .border_1()
                    .border_t_0()
                    .border_color(border)
                    .children(self.children),
            );
        }
        col.into_any_element()
    }
}
