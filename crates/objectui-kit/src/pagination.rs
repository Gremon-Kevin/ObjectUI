//! Pagination widget — a row of page-number buttons.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct Pagination {
    total: usize,
    current: usize,
    on_change: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    active_bg: Option<Hsla>,
    inactive_bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
}

impl Pagination {
    pub fn new() -> Self {
        Self {
            total: 1,
            current: 0,
            on_change: None,
            active_bg: None,
            inactive_bg: None,
            fg: None,
            id: None,
        }
    }

    pub fn total(mut self, n: usize) -> Self {
        self.total = n.max(1);
        self
    }

    pub fn current(mut self, i: usize) -> Self {
        self.current = i;
        self
    }

    pub fn on_change(mut self, f: impl Fn(usize, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.active_bg.get_or_insert(theme.color.primary);
        self.inactive_bg.get_or_insert(theme.color.muted);
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl Default for Pagination {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Pagination {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let active_bg = self.active_bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let inactive_bg = self.inactive_bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let fg = self.fg.unwrap_or(gpui::black());

        let mut row: Div = div().flex().flex_row().gap(px(4.));
        for i in 0..self.total {
            let is_current = i == self.current;
            let bg = if is_current { active_bg } else { inactive_bg };
            let label: SharedString = SharedString::from(format!("{}", i + 1));
            if let Some(cb) = &self.on_change {
                let cb = Rc::clone(cb);
                let l = label.clone();
                row = row.child(
                    div()
                        .id(format!("kit-page-{}", i))
                        .role(Role::Button)
                        .aria_label(l.clone())
                        .aria_selected(is_current)
                        .w(px(32.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(bg)
                        .text_color(fg)
                        .rounded(px(4.))
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cb)(i, cx))
                        .child(StyledText::new(l)),
                );
            } else {
                row = row.child(
                    div()
                        .w(px(32.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(bg)
                        .text_color(fg)
                        .rounded(px(4.))
                        .child(StyledText::new(label)),
                );
            }
        }
        let _ = self.id;
        row.into_any_element()
    }
}
