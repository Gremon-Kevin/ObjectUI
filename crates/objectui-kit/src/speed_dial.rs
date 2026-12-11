//! SpeedDial widget — a FAB that expands into a stack of action buttons.
//!
//! v0: `open` is controller-driven. Closed = single round FAB button;
//! open = vertical stack of action children above the FAB.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct SpeedDial {
    icon: SharedString,
    /// SVG 内容源（替代文字 icon）——由 interp 按 base_dir 读取后传入。
    svg_key: Option<SharedString>,
    svg_bytes: Option<Vec<u8>>,
    open: bool,
    on_toggle: Option<Rc<dyn Fn(&mut App) + 'static>>,
    actions: Vec<AnyElement>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    id: Option<ElementId>,
}

impl SpeedDial {
    pub fn new(icon: impl Into<SharedString>) -> Self {
        Self {
            icon: icon.into(),
            svg_key: None,
            svg_bytes: None,
            open: false,
            on_toggle: None,
            actions: Vec::new(),
            bg: None,
            fg: None,
            id: None,
        }
    }

    /// SVG 图标源（`key` 用于进程级缓存，通常传资产相对路径）。
    pub fn svg_bytes(mut self, key: impl Into<SharedString>, bytes: Vec<u8>) -> Self {
        self.svg_key = Some(key.into());
        self.svg_bytes = Some(bytes);
        self
    }

    pub fn open(mut self, o: bool) -> Self {
        self.open = o;
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }

    pub fn action(mut self, c: impl IntoElement) -> Self {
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

impl IntoElement for SpeedDial {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let fg = self.fg.unwrap_or(gpui::white());
        let icon = self.icon.clone();
        let icon_content: AnyElement = match (self.svg_key, self.svg_bytes) {
            (Some(key), Some(bytes)) => crate::Icon::new("")
                .svg_bytes(key, bytes)
                .size(24.)
                .into_element(),
            _ => StyledText::new(icon).into_any_element(),
        };
        let mut col: Div = div().flex().flex_col().items_end().gap(px(8.));
        // Expanded actions above the FAB.
        if self.open {
            for a in self.actions {
                col = col.child(a);
            }
        }
        // FAB itself.
        let base: Div = div()
            .w(px(48.))
            .h(px(48.))
            .rounded_full()
            .bg(bg)
            .text_color(fg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon_content);
        let fab = match &self.on_toggle {
            Some(cb) => {
                let cb = std::rc::Rc::clone(cb);
                let id = self.id.unwrap_or_else(|| "kit-speed-dial".into());
                base.id(id)
                    .role(Role::Button)
                    .aria_label("Speed dial")
                    .aria_expanded(self.open)
                    .cursor_pointer()
                    .on_click(move |_evt, _win, cx| (cb)(cx))
                    .into_any_element()
            }
            None => base.into_any_element(),
        };
        col.child(fab).into_any_element()
    }
}
