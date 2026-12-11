//! NumberField widget — numeric input with -/+ step buttons (v0).
//!
//! v0: controller drives the value (OneWay read). +/- buttons fire
//! `on_change(value ± step)`. Direct text editing deferred (needs a
//! numeric TextInputState entity).

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct NumberField {
    value: f32,
    step: f32,
    min: Option<f32>,
    max: Option<f32>,
    on_change: Option<Rc<dyn Fn(f32, &mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
}

impl NumberField {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            step: 1.0,
            min: None,
            max: None,
            on_change: None,
            bg: None,
            fg: None,
            id: None,
        }
    }

    pub fn step(mut self, s: f32) -> Self {
        self.step = s;
        self
    }

    pub fn min(mut self, m: f32) -> Self {
        self.min = Some(m);
        self
    }

    pub fn max(mut self, m: f32) -> Self {
        self.max = Some(m);
        self
    }

    pub fn on_change(mut self, f: impl Fn(f32, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.muted);
        self.fg.get_or_insert(theme.color.fg);
        self
    }

    fn clamp(&self, v: f32) -> f32 {
        let mut v = v;
        if let Some(mn) = self.min {
            v = v.max(mn);
        }
        if let Some(mx) = self.max {
            v = v.min(mx);
        }
        v
    }
}

impl IntoElement for NumberField {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.9, 1.));
        let fg = self.fg.unwrap_or(gpui::black());
        let id = self.id.clone().unwrap_or_else(|| "kit-number-field".into());
        let mut row: Div = div().flex().flex_row().items_center().gap(px(4.));
        let step = self.step;
        let clamp = self.value;
        let _ = clamp;
        let on_change = self.on_change.clone();
        // 短格式化：step 浮点累加（0.1 连加）会累积长小数（0.7000000000000001），
        // 显示层 round + trim 尾 0（format_short_float）+ 源头上按 step 精度对齐
        // （snap_step）双保险。
        let val_label: SharedString = SharedString::from(crate::format_short_float(self.value));
        // - button
        if let Some(cb) = &self.on_change {
            let cb = Rc::clone(cb);
            let cur = self.clamp(crate::snap_step(self.value - step, step));
            row = row.child(
                div()
                    .id(format!("{:?}-dec", id))
                    .role(Role::Button)
                    .aria_label("decrement")
                    .w(px(28.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(bg)
                    .text_color(fg)
                    .rounded(px(4.))
                    .cursor_pointer()
                    .child(StyledText::new(SharedString::from("-")))
                    .on_click(move |_evt, _win, cx| (cb)(cur, cx)),
            );
        }
        // value display
        row = row.child(
            div()
                .w(px(48.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .bg(bg)
                .text_color(fg)
                .child(StyledText::new(val_label)),
        );
        // + button
        if let Some(cb) = &self.on_change {
            let cb = Rc::clone(cb);
            let cur = self.clamp(crate::snap_step(self.value + step, step));
            row = row.child(
                div()
                    .id(format!("{:?}-inc", id))
                    .role(Role::Button)
                    .aria_label("increment")
                    .w(px(28.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(bg)
                    .text_color(fg)
                    .rounded(px(4.))
                    .cursor_pointer()
                    .child(StyledText::new(SharedString::from("+")))
                    .on_click(move |_evt, _win, cx| (cb)(cur, cx)),
            );
        }
        let _ = on_change;
        row.into_any_element()
    }
}
