//! ComboBox widget — dropdown select（v0）。
//!
//! `ComboBox::new(value)` builder：`.option(label)` 追加选项，`.open(bool)`
//! 控制下拉显隐（controller 驱动，同 Dialog），`.on_change(Fn(usize, &mut App))`
//! 选 option i 时回调，`.on_close(Fn(&mut App))` 关闭时回调（点 option 后或
//! 点外部）。渲染：值按钮 + 下拉 popup（absolute 在值下方）。v0：无定位
//! 计算（popup 绝对定位贴值按钮下方，简化为 left_0 + top_32px）。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct ComboBox {
    value: SharedString,
    options: Vec<SharedString>,
    open: bool,
    on_change: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    on_close: Option<Rc<dyn Fn(&mut App) + 'static>>,
    id: Option<ElementId>,
    fg: Option<Hsla>,
    bg: Option<Hsla>,
    /// 下拉面板色（theme 解析；None = 内置白底）。
    popup_bg: Option<Hsla>,
    popup_fg: Option<Hsla>,
    popup_border: Option<Hsla>,
}

impl ComboBox {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            options: Vec::new(),
            open: false,
            on_change: None,
            on_close: None,
            id: None,
            fg: None,
            bg: None,
            popup_bg: None,
            popup_fg: None,
            popup_border: None,
        }
    }

    pub fn option(mut self, label: impl Into<SharedString>) -> Self {
        self.options.push(label.into());
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn on_change(mut self, f: impl Fn(usize, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self.bg.get_or_insert(theme.color.muted);
        self.popup_bg.get_or_insert(theme.color.bg);
        self.popup_fg.get_or_insert(theme.color.fg);
        self.popup_border.get_or_insert(theme.color.border);
        self
    }
}

impl Default for ComboBox {
    fn default() -> Self {
        Self::new("")
    }
}

impl IntoElement for ComboBox {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.9, 1.));
        let id = self.id.unwrap_or_else(|| "kit-combo-box".into());

        // 值按钮（点击 → toggle 由调用方 controller 控制 open；本控件不持 state）。
        let value_btn = div()
            .id(id)
            .role(Role::ComboBox)
            .aria_label("Combo box")
            .aria_expanded(self.open)
            .h(px(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .bg(bg)
            .text_color(fg)
            .child(StyledText::new(self.value));

        if !self.open {
            return value_btn.into_any_element();
        }

        // 下拉 popup：absolute 贴值按钮下方（top = 值按钮高 32px）。
        // 底色/文字/边框跟随主题（Light/Dark）。
        let (pb, pf, pbd) = (
            self.popup_bg.unwrap_or(gpui::white()),
            self.popup_fg.unwrap_or(gpui::black()),
            self.popup_border.unwrap_or(gpui::hsla(0., 0., 0.8, 1.)),
        );
        let mut popup: Div = div()
            .absolute()
            .top(px(32.))
            .left_0()
            .min_w(px(160.))
            .bg(pb)
            .text_color(pf)
            .border_1()
            .border_color(pbd)
            .flex()
            .flex_col();
        for (i, label) in self.options.iter().enumerate() {
            let label = label.clone();
            let cb = self.on_change.clone();
            let close_cb = self.on_close.clone();
            popup = popup.child(
                div()
                    .id(format!("kit-combo-opt-{}", i))
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_color(fg)
                    .cursor_pointer()
                    .on_click(move |_evt, _win, cx| {
                        if let Some(cb) = &cb {
                            (cb)(i, cx);
                        }
                        if let Some(close_cb) = &close_cb {
                            (close_cb)(cx);
                        }
                    })
                    .child(StyledText::new(label.clone())),
            );
        }
        let _ = self.fg;

        // 容器：relative 包值按钮 + popup（popup absolute 定位相对此容器）。
        div()
            .relative()
            .child(value_btn)
            .child(popup)
            .into_any_element()
    }
}
