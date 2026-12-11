//! ColorPicker widget — preset color swatch palette (v0).
//!
//! v0: renders a row of preset color swatches. `on_change(color)` fires on
//! swatch click. Custom hex input + HSV picker deferred.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, div, hsla, px};

pub struct ColorPicker {
    swatches: Vec<Hsla>,
    on_change: Option<Rc<dyn Fn(Hsla, &mut App) + 'static>>,
    id: Option<ElementId>,
}

impl ColorPicker {
    pub fn new() -> Self {
        // default palette
        let swatches = vec![
            hsla(0., 0.75, 0.55, 1.),   // red
            hsla(30., 0.8, 0.5, 1.),    // orange
            hsla(60., 0.8, 0.5, 1.),    // yellow
            hsla(120., 0.6, 0.45, 1.),  // green
            hsla(215., 0.7, 0.55, 1.),  // blue
            hsla(280., 0.55, 0.6, 1.),  // purple
            hsla(0., 0., 0., 1.),       // black
            hsla(0., 0., 1., 1.),       // white
        ];
        Self { swatches, on_change: None, id: None }
    }

    pub fn swatch(mut self, c: Hsla) -> Self {
        self.swatches.push(c);
        self
    }

    pub fn on_change(mut self, f: impl Fn(Hsla, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl Default for ColorPicker {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for ColorPicker {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let id = self.id.unwrap_or_else(|| "kit-color-picker".into());
        let _ = Role::Group;
        let mut row: Div = div().flex().flex_row().gap(px(4.));
        for (i, c) in self.swatches.iter().enumerate() {
            if let Some(cb) = &self.on_change {
                let cb = Rc::clone(cb);
                let color = *c;
                row = row.child(
                    div()
                        .id(format!("{:?}-{}", id, i))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!("color {}", i)))
                        .w(px(24.))
                        .h(px(24.))
                        .rounded(px(4.))
                        .bg(*c)
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cb)(color, cx)),
                );
            } else {
                row = row.child(div().w(px(24.)).h(px(24.)).rounded(px(4.)).bg(*c));
            }
        }
        row.into_any_element()
    }
}
