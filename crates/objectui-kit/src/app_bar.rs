//! AppBar widget — a 48px-tall horizontal bar with a left title and right actions.

use objectui_core as gpui;
use gpui::{
    AnyElement, Div, ElementId, Hsla, IntoElement, ParentElement, Role, SharedString, Styled,
    StyledText, div, px,
};

pub struct AppBar {
    title: Option<SharedString>,
    actions: Vec<AnyElement>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
}

impl AppBar {
    pub fn new() -> Self {
        Self { title: None, actions: Vec::new(), bg: None, fg: None, id: None }
    }

    pub fn title(mut self, t: impl Into<SharedString>) -> Self {
        self.title = Some(t.into());
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.actions.push(c.into_any_element());
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.primary);
        self.fg.get_or_insert(theme.color.bg);
        self
    }
}

impl Default for AppBar {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for AppBar {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let mut bar: Div = div()
            .w_full()
            .h(px(48.))
            .flex()
            .flex_row()
            .items_center()
            .px(px(12.))
            .gap(px(8.))
            .bg(bg)
            .text_color(fg);
        if let Some(t) = self.title {
            bar = bar.child(StyledText::new(t));
        }
        // Spacer pushes actions to the right.
        bar = bar.child(div().flex_1());
        bar = bar.children(self.actions);
        let _ = self.id;
        let _ = Role::Toolbar;
        bar.into_any_element()
    }
}
