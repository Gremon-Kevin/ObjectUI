//! SegmentedControl widget — a pill-shaped segmented selector.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct SegmentedControl {
    options: Vec<SharedString>,
    value: usize,
    on_change: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    active_bg: Option<Hsla>,
    inactive_bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
}

impl SegmentedControl {
    pub fn new() -> Self {
        Self {
            options: Vec::new(),
            value: 0,
            on_change: None,
            active_bg: None,
            inactive_bg: None,
            fg: None,
            id: None,
        }
    }

    pub fn option(mut self, label: impl Into<SharedString>) -> Self {
        self.options.push(label.into());
        self
    }

    pub fn value(mut self, i: usize) -> Self {
        self.value = i;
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
        self.fg.get_or_insert(theme.color.bg);
        self
    }
}

impl Default for SegmentedControl {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for SegmentedControl {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let active_bg = self.active_bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let inactive_bg = self.inactive_bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let mut row: Div = div()
            .flex()
            .flex_row()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(16.))
            .bg(inactive_bg);
        for (i, label) in self.options.into_iter().enumerate() {
            let is_active = i == self.value;
            let bg = if is_active { active_bg } else { inactive_bg };
            let text_c = if is_active { fg } else { gpui::black() };
            if let Some(cb) = &self.on_change {
                let cb = Rc::clone(cb);
                let l = label.clone();
                row = row.child(
                    div()
                        .id(format!("kit-seg-{}", i))
                        .role(Role::Tab)
                        .aria_label(l.clone())
                        .aria_selected(is_active)
                        .px(px(12.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(12.))
                        .bg(bg)
                        .text_color(text_c)
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cb)(i, cx))
                        .child(StyledText::new(l)),
                );
            } else {
                row = row.child(
                    div()
                        .px(px(12.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(12.))
                        .bg(bg)
                        .text_color(text_c)
                        .child(StyledText::new(label)),
                );
            }
        }
        let _ = self.id;
        let _ = Role::TabList;
        row.into_any_element()
    }
}
