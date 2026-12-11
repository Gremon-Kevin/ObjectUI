//! Form widget — vertical field container + submit（v0）。
//!
//! `Form::new()` builder：`.child(...)` 追加字段；`.on_submit(Fn(&mut App))`
//! 渲染时在末尾加一个 Submit 按钮。v0：无 label/error 槽 API、无校验。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui::SharedString;

pub struct Form {
    on_submit: Option<Rc<dyn Fn(&mut App) + 'static>>,
    children: Vec<AnyElement>,
    submit_label: SharedString,
    id: Option<ElementId>,
    label: Option<SharedString>,
}

impl Form {
    pub fn new() -> Self {
        Self {
            on_submit: None,
            children: Vec::new(),
            submit_label: SharedString::from("Submit"),
            id: None,
            label: None,
        }
    }

    pub fn on_submit(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_submit = Some(Rc::new(f));
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    pub fn submit_label(mut self, l: impl Into<SharedString>) -> Self {
        self.submit_label = l.into();
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn aria_label(mut self, l: impl Into<SharedString>) -> Self {
        self.label = Some(l.into());
        self
    }
}

impl Default for Form {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Form {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let mut col: Div = div().flex().flex_col().gap(px(8.));
        for c in self.children {
            col = col.child(c);
        }
        if let Some(cb) = self.on_submit {
            col = col.child(crate::Button::new(self.submit_label.clone()).on_click(move |cx| (cb)(cx)));
        }
        let label = self.label.unwrap_or_else(|| SharedString::from("Form"));
        col.id(self.id.unwrap_or_else(|| "kit-form".into()))
            .role(Role::Form)
            .aria_label(label)
            .into_any_element()
    }
}
