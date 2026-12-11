//! Popconfirm widget — inline confirmation bubble (v0: not floating).
//!
//! v0: renders a small card with message + confirm/cancel buttons. Floating
//! anchor positioning deferred. Use inside a Column near the trigger.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct Popconfirm {
    message: SharedString,
    confirm_label: SharedString,
    cancel_label: SharedString,
    on_confirm: Option<Rc<dyn Fn(&mut App) + 'static>>,
    on_cancel: Option<Rc<dyn Fn(&mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    id: Option<ElementId>,
    /// 主题（确认按钮 primary 色用）。`.themed()` 写入。
    theme: Option<objectui_theme::Theme>,
}

impl Popconfirm {
    pub fn new(message: impl Into<SharedString>) -> Self {
        Self {
            message: message.into(),
            confirm_label: SharedString::from("OK"),
            cancel_label: SharedString::from("Cancel"),
            on_confirm: None,
            on_cancel: None,
            bg: None,
            fg: None,
            border: None,
            id: None,
            theme: None,
        }
    }

    pub fn confirm_label(mut self, l: impl Into<SharedString>) -> Self {
        self.confirm_label = l.into();
        self
    }

    pub fn cancel_label(mut self, l: impl Into<SharedString>) -> Self {
        self.cancel_label = l.into();
        self
    }

    pub fn on_confirm(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_confirm = Some(Rc::new(f));
        self
    }

    pub fn on_cancel(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_cancel = Some(Rc::new(f));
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
        self.theme = Some(theme.clone());
        self
    }
}

impl IntoElement for Popconfirm {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::white());
        let fg = self.fg.unwrap_or(gpui::black());
        let border = self.border.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let mut row: Div = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .rounded(px(4.))
            .px(px(12.))
            .py(px(8.))
            .child(StyledText::new(self.message));
        let _ = Role::Group;
        let id = self.id.unwrap_or_else(|| "kit-popconfirm".into());
        if let Some(cb) = self.on_confirm {
            // 确认按钮：primary 色（theme 解析，跟随 Light/Dark）。
            let confirm_bg = self
                .theme
                .as_ref()
                .map(|t| t.color.primary)
                .unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
            row = row.child(
                div()
                    .id(format!("{:?}-confirm", id))
                    .role(Role::Button)
                    .aria_label(self.confirm_label.clone())
                    .px(px(8.))
                    .py(px(2.))
                    .bg(confirm_bg)
                    .text_color(gpui::white())
                    .cursor_pointer()
                    .child(StyledText::new(self.confirm_label))
                    .on_click(move |_evt, _win, cx| (cb)(cx)),
            );
        }
        if let Some(cb) = self.on_cancel {
            row = row.child(
                div()
                    .id(format!("{:?}-cancel", id))
                    .role(Role::Button)
                    .aria_label(self.cancel_label.clone())
                    .px(px(8.))
                    .py(px(2.))
                    .border_1()
                    .border_color(border)
                    .text_color(fg)
                    .cursor_pointer()
                    .child(StyledText::new(self.cancel_label))
                    .on_click(move |_evt, _win, cx| (cb)(cx)),
            );
        }
        row.into_any_element()
    }
}
