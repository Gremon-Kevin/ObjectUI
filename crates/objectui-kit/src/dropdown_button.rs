//! DropdownButton widget — a button that toggles a dropdown menu.
//!
//! v1: the caller controls `open` (OneWay read, controller flips it).
//! When open, renders children (typically a Menu) in a **窗口级浮层**（Popover）
//! anchored right below the button. Click outside handling deferred (controller
//! closes on menu-item select).
//!
//! 修复说明：v0 用 `absolute` popup 定位在滚动容器（ScrollView）内 → taffy
//! 把 containing block 解析为滚动内容坐标系 → 菜单出现在内容坐标（视口外/
//! 被滚动裁剪/跟随内容滚动）——"菜单打不开/呼出失败"。v1 用 [`gpui::Popover`]
//! 把 popup 提升到窗口浮层槽：锚定按钮正下方、盖住滚动条、不随内容滚动。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Popover,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct DropdownButton {
    label: SharedString,
    open: bool,
    on_toggle: Option<Rc<dyn Fn(&mut App) + 'static>>,
    children: Vec<AnyElement>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
    /// 菜单 popup 色（theme 解析；None = 内置白底）。
    popup_bg: Option<Hsla>,
    popup_fg: Option<Hsla>,
    popup_border: Option<Hsla>,
}

impl DropdownButton {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            open: false,
            on_toggle: None,
            children: Vec::new(),
            bg: None,
            fg: None,
            id: None,
            popup_bg: None,
            popup_fg: None,
            popup_border: None,
        }
    }

    pub fn open(mut self, o: bool) -> Self {
        self.open = o;
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.primary);
        self.fg.get_or_insert(theme.color.bg);
        self.popup_bg.get_or_insert(theme.color.bg);
        self.popup_fg.get_or_insert(theme.color.fg);
        self.popup_border.get_or_insert(theme.color.border);
        self
    }
}

impl IntoElement for DropdownButton {
    type Element = Popover;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let label = self.label.clone();
        // ASCII 箭头（Unicode ▾/▸ 不在字体 atlas → 乱码）。
        let arrow: SharedString = if self.open { "v".into() } else { ">".into() };
        let id = self.id.unwrap_or_else(|| "kit-dropdown".into());
        let base: Div = div()
            .h(px(32.))
            .px(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .bg(bg)
            .text_color(fg)
            .child(StyledText::new(label))
            .child(StyledText::new(arrow));
        let btn = match &self.on_toggle {
            Some(cb) => {
                let cb = std::rc::Rc::clone(cb);
                base.id(id.clone())
                    .role(Role::Button)
                    .aria_label("Dropdown")
                    .aria_expanded(self.open)
                    .cursor_pointer()
                    .on_click(move |_evt, _win, cx| (cb)(cx))
                    .into_any_element()
            }
            None => base.into_any_element(),
        };
        let popup = if self.open {
            // 弹出内容：普通流内 div（尺寸由内容决定），由 Popover 锚定在
            // 按钮正下方（窗口坐标）。不加 absolute（否则又进滚动内容坐标系）。
            // 注意：以窗口根 prepaint 时 available_space=视口 → div 默认 stretch
            // 撑满 → 必须显式限制宽度（w）否则菜单变成整屏宽。
            // 底色/文字/边框跟随主题（Light/Dark）。
            let (pb, pf, pbd) = (
                self.popup_bg.unwrap_or(gpui::white()),
                self.popup_fg.unwrap_or(gpui::black()),
                self.popup_border.unwrap_or(gpui::hsla(0., 0., 0.8, 1.)),
            );
            Some(
                div()
                    .w(px(200.))
                    .bg(pb)
                    .text_color(pf)
                    .border_1()
                    .border_color(pbd)
                    .children(self.children)
                    .into_any_element(),
            )
        } else {
            None
        };
        Popover::new(id, btn, popup)
    }
}
