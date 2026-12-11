//! BottomNav widget — bottom navigation bar (v0).
//!
//! v0: horizontal row of nav items. `active` marks current. Badges deferred.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct BottomNavItem {
    pub label: SharedString,
    pub on_click: Option<Rc<dyn Fn(&mut App) + 'static>>,
}

pub struct BottomNav {
    items: Vec<BottomNavItem>,
    active: usize,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
}

impl BottomNav {
    pub fn new() -> Self {
        Self { items: Vec::new(), active: 0, bg: None, fg: None, id: None }
    }

    pub fn item(mut self, label: impl Into<SharedString>, f: impl Fn(&mut App) + 'static) -> Self {
        self.items.push(BottomNavItem { label: label.into(), on_click: Some(Rc::new(f)) });
        self
    }

    pub fn active(mut self, i: usize) -> Self {
        self.active = i;
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl Default for BottomNav {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for BottomNav {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(220., 0.1, 0.15, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let _ = Role::Navigation;
        let mut row: Div = div().flex().flex_row().bg(bg).text_color(fg).h(px(56.));
        for (i, item) in self.items.into_iter().enumerate() {
            let is_active = i == self.active;
            if let Some(cb) = item.on_click {
                let l = item.label.clone();
                row = row.child(
                    div()
                        .id(format!("{}-{}", self.id.as_ref().map(|s| format!("{:?}", s)).unwrap_or_else(|| "kit-bottom-nav".into()), i))
                        .role(Role::Link)
                        .aria_label(l.clone())
                        .aria_selected(is_active)
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(StyledText::new(l))
                        .on_click(move |_evt, _win, cx| (cb)(cx)),
                );
            }
        }
        row.into_any_element()
    }
}
