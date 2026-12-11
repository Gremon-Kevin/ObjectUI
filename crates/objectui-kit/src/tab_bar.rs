//! TabBar widget — horizontal tab list（v0）。
//!
//! `TabBar::new()` builder：`.active(usize)` 当前激活 tab 索引（单向读），
//! `.tab(label)` 追加 tab，`.on_change(Fn(usize, &mut App))` 点击 tab i 时回调。
//! 渲染：Row of tab buttons；激活 tab 高亮。v0：无滑动动画、无 close 按钮。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

/// 单个 tab 描述（label + 是否激活）。
pub struct Tab {
    label: SharedString,
}

impl Tab {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into() }
    }
}

/// TabBar builder。
pub struct TabBar {
    active: usize,
    tabs: Vec<SharedString>,
    on_change: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    id: Option<ElementId>,
    active_bg: Option<Hsla>,
    inactive_bg: Option<Hsla>,
    fg: Option<Hsla>,
}

impl TabBar {
    pub fn new() -> Self {
        Self {
            active: 0,
            tabs: Vec::new(),
            on_change: None,
            id: None,
            active_bg: None,
            inactive_bg: None,
            fg: None,
        }
    }

    /// 当前激活 tab 索引（单向读）。
    pub fn active(mut self, i: usize) -> Self {
        self.active = i;
        self
    }

    /// 追加一个 tab。
    pub fn tab(mut self, label: impl Into<SharedString>) -> Self {
        self.tabs.push(label.into());
        self
    }

    /// 点击 tab i 时回调。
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
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl Default for TabBar {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for TabBar {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let active_bg = self.active_bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let inactive_bg = self.inactive_bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let fg = self.fg.unwrap_or(gpui::black());

        let mut row: Div = div().flex().flex_row();
        for (i, label) in self.tabs.into_iter().enumerate() {
            let is_active = i == self.active;
            let bg = if is_active { active_bg } else { inactive_bg };
            if let Some(cb) = &self.on_change {
                let cb = Rc::clone(cb);
                row = row.child(
                    div()
                        .id(format!("kit-tab-{}", i))
                        .role(Role::Tab)
                        .aria_label(label.clone())
                        .aria_selected(i == self.active)
                        .h(px(32.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(bg)
                        .text_color(fg)
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cb)(i, cx))
                        .child(StyledText::new(label)),
                );
            } else {
                row = row.child(
                    div()
                        .h(px(32.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(bg)
                        .text_color(fg)
                        .child(StyledText::new(label)),
                );
            }
        }
        let _ = self.id;
        row.into_any_element()
    }
}
