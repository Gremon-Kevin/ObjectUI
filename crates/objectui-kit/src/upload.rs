//! Upload widget — file upload button + filename display (v0: no real upload).
//!
//! v0: a button labeled "Upload" + a filename text. `on_click` fires when
//! the button is pressed; the controller is responsible for the actual
//! file picker / data transfer (deferred to platform integration).

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px};

pub struct Upload {
    filename: SharedString,
    label: SharedString,
    on_click: Option<Rc<dyn Fn(&mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
}

impl Upload {
    pub fn new() -> Self {
        Self {
            filename: SharedString::from(""),
            label: SharedString::from("Upload"),
            on_click: None,
            bg: None,
            fg: None,
            id: None,
        }
    }

    pub fn filename(mut self, f: impl Into<SharedString>) -> Self {
        self.filename = f.into();
        self
    }

    pub fn label(mut self, l: impl Into<SharedString>) -> Self {
        self.label = l.into();
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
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

impl Default for Upload {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Upload {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let id = self.id.unwrap_or_else(|| "kit-upload".into());
        let mut row: Div = div().flex().flex_row().items_center().gap(px(8.));
        if let Some(cb) = self.on_click {
            let label = self.label.clone();
            row = row.child(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .px(px(12.))
                    .py(px(6.))
                    .bg(bg)
                    .text_color(fg)
                    .rounded(px(4.))
                    .cursor_pointer()
                    .child(StyledText::new(label))
                    .on_click(move |_evt, _win, cx| (cb)(cx)),
            );
        } else {
            let label = self.label.clone();
            row = row.child(div().px(px(12.)).py(px(6.)).bg(bg).text_color(fg).child(StyledText::new(label)));
        }
        row.child(StyledText::new(if self.filename.is_empty() { SharedString::from("no file") } else { self.filename }))
            .into_any_element()
    }
}
