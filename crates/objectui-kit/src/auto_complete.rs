//! AutoComplete widget — text input + dropdown suggestions (v0: read-only display).
//!
//! v0: shows `value` + when `open` lists `options` (clickable). The controller
//! drives open/value; `on_change(i)` fires on option select.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct AutoComplete {
    value: SharedString,
    options: Vec<SharedString>,
    open: bool,
    on_change: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
    /// 下拉面板色（theme 解析；None = 内置白底）。
    popup_bg: Option<Hsla>,
    popup_fg: Option<Hsla>,
    popup_border: Option<Hsla>,
}

impl AutoComplete {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            options: Vec::new(),
            open: false,
            on_change: None,
            bg: None,
            fg: None,
            id: None,
            popup_bg: None,
            popup_fg: None,
            popup_border: None,
        }
    }

    pub fn option(mut self, label: impl Into<SharedString>) -> Self {
        self.options.push(label.into());
        self
    }

    pub fn open(mut self, o: bool) -> Self {
        self.open = o;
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
        self.bg.get_or_insert(theme.color.muted);
        self.fg.get_or_insert(theme.color.fg);
        self.popup_bg.get_or_insert(theme.color.bg);
        self.popup_fg.get_or_insert(theme.color.fg);
        self.popup_border.get_or_insert(theme.color.border);
        self
    }
}

impl IntoElement for AutoComplete {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.9, 1.));
        let fg = self.fg.unwrap_or(gpui::black());
        let id = self.id.unwrap_or_else(|| "kit-autocomplete".into());
        let value_btn = div()
            .id(id)
            .h(px(32.))
            .px(px(8.))
            .flex()
            .items_center()
            .bg(bg)
            .text_color(fg)
            .child(StyledText::new(self.value));
        if !self.open {
            return value_btn.into_any_element();
        }
        let mut popup: Div = div()
            .absolute()
            .top(px(32.))
            .left_0()
            .min_w(px(160.))
            .bg(self.popup_bg.unwrap_or(gpui::white()))
            .text_color(self.popup_fg.unwrap_or(gpui::black()))
            .border_1()
            .border_color(self.popup_border.unwrap_or(gpui::hsla(0., 0., 0.8, 1.)))
            .flex()
            .flex_col();
        for (i, label) in self.options.iter().enumerate() {
            if let Some(cb) = &self.on_change {
                let cb = Rc::clone(cb);
                let l = label.clone();
                popup = popup.child(
                    div()
                        .id(format!("kit-ac-opt-{}", i))
                        .role(Role::Button)
                        .aria_label(l.clone())
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .text_color(fg)
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cb)(i, cx))
                        .child(StyledText::new(l)),
                );
            }
        }
        div().relative().child(value_btn).child(popup).into_any_element()
    }
}
