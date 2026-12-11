//! Tile widget — 图标网格里的一格（大图标 + 标题 + 次行信息）。
//!
//! 为什么不是 Card：Card 是"容器 + 内边距"，格子还需要固定的图标位、
//! 标题/次行的字号与颜色、选中与 hover 底色、以及"标题行被输入框替换"
//! 这种局部覆盖。这些都写死在应用 `.oui` 里就会每处各写一遍几何。
//!
//! 交互：`.on_click` / `.on_right_click` 都归 widget 管，外层不用再套壳。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct Tile {
    glyph: SharedString,
    title: SharedString,
    info: Option<SharedString>,
    body: Option<AnyElement>,
    active: bool,
    editing: bool,
    width: Option<gpui::Pixels>,
    height: Option<gpui::Pixels>,
    radius: Option<gpui::Pixels>,
    bg: Option<Hsla>,
    hover: Option<Hsla>,
    active_bg: Option<Hsla>,
    glyph_fg: Option<Hsla>,
    glyph_size: Option<gpui::Pixels>,
    title_fg: Option<Hsla>,
    active_title_fg: Option<Hsla>,
    title_size: Option<gpui::Pixels>,
    info_fg: Option<Hsla>,
    active_info_fg: Option<Hsla>,
    info_size: Option<gpui::Pixels>,
    pad_x: Option<gpui::Pixels>,
    pad_y: Option<gpui::Pixels>,
    gap: Option<gpui::Pixels>,
    on_click: Option<Rc<dyn Fn(&mut App) + 'static>>,
    on_right_click: Option<Rc<dyn Fn(&mut App) + 'static>>,
    id: Option<ElementId>,
}

impl Tile {
    pub fn new(glyph: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            glyph: glyph.into(),
            title: title.into(),
            info: None,
            body: None,
            active: false,
            editing: false,
            width: None,
            height: None,
            radius: None,
            bg: None,
            hover: None,
            active_bg: None,
            glyph_fg: None,
            glyph_size: None,
            title_fg: None,
            active_title_fg: None,
            title_size: None,
            info_fg: None,
            active_info_fg: None,
            info_size: None,
            pad_x: None,
            pad_y: None,
            gap: None,
            on_click: None,
            on_right_click: None,
            id: None,
        }
    }

    /// 次行信息（大小/类型之类的短文本）。
    pub fn info(mut self, s: impl Into<SharedString>) -> Self {
        self.info = Some(s.into());
        self
    }

    /// 局部覆盖：用给定元素替换"标题行"（行内重命名时塞输入框）。
    pub fn body(mut self, el: impl IntoElement) -> Self {
        self.body = Some(el.into_any_element());
        self
    }

    pub fn active(mut self, on: bool) -> Self {
        self.active = on;
        self
    }

    /// 进入行内编辑：标题行换成 `.body(..)` 给的元素。
    pub fn editing(mut self, on: bool) -> Self {
        self.editing = on;
        self
    }

    pub fn width(mut self, w: gpui::Pixels) -> Self {
        self.width = Some(w);
        self
    }

    pub fn height(mut self, h: gpui::Pixels) -> Self {
        self.height = Some(h);
        self
    }

    pub fn radius(mut self, r: gpui::Pixels) -> Self {
        self.radius = Some(r);
        self
    }

    pub fn bg(mut self, c: Hsla) -> Self {
        self.bg = Some(c);
        self
    }

    pub fn hover(mut self, c: Hsla) -> Self {
        self.hover = Some(c);
        self
    }

    pub fn active_bg(mut self, c: Hsla) -> Self {
        self.active_bg = Some(c);
        self
    }

    pub fn glyph_fg(mut self, c: Hsla) -> Self {
        self.glyph_fg = Some(c);
        self
    }

    pub fn glyph_size(mut self, s: gpui::Pixels) -> Self {
        self.glyph_size = Some(s);
        self
    }

    pub fn title_fg(mut self, c: Hsla) -> Self {
        self.title_fg = Some(c);
        self
    }

    /// 选中态的标题色（不给就沿用 `title_fg`）。
    pub fn active_title_fg(mut self, c: Hsla) -> Self {
        self.active_title_fg = Some(c);
        self
    }

    pub fn title_size(mut self, s: gpui::Pixels) -> Self {
        self.title_size = Some(s);
        self
    }

    pub fn info_fg(mut self, c: Hsla) -> Self {
        self.info_fg = Some(c);
        self
    }

    /// 选中态的次行色（不给就沿用 `info_fg`）。
    pub fn active_info_fg(mut self, c: Hsla) -> Self {
        self.active_info_fg = Some(c);
        self
    }

    pub fn info_size(mut self, s: gpui::Pixels) -> Self {
        self.info_size = Some(s);
        self
    }

    pub fn pad_x(mut self, p: gpui::Pixels) -> Self {
        self.pad_x = Some(p);
        self
    }

    pub fn pad_y(mut self, p: gpui::Pixels) -> Self {
        self.pad_y = Some(p);
        self
    }

    pub fn gap(mut self, g: gpui::Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn on_right_click(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_right_click = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl IntoElement for Tile {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let glyph_fg = self.glyph_fg.unwrap_or(gpui::white());
        let title_fg = if self.active {
            self.active_title_fg.or(self.title_fg).unwrap_or(gpui::white())
        } else {
            self.title_fg.unwrap_or(gpui::white())
        };
        let info_fg = if self.active {
            self.active_info_fg.or(self.info_fg).unwrap_or(gpui::hsla(0., 0., 0.6, 1.))
        } else {
            self.info_fg.unwrap_or(gpui::hsla(0., 0., 0.6, 1.))
        };
        let bg = if self.active {
            self.active_bg.or(self.bg).unwrap_or(gpui::hsla(215., 0.3, 0.2, 1.))
        } else {
            self.bg.unwrap_or(gpui::hsla(0., 0., 0.08, 1.))
        };

        let base = div()
            .id(self.id.unwrap_or_else(|| "kit-tile".into()))
            .role(Role::Button)
            .aria_label(self.title.clone())
            .aria_selected(self.active)
            .flex_none()
            .w(self.width.unwrap_or(px(136.)))
            .h(self.height.unwrap_or(px(100.)))
            .flex()
            .flex_col()
            .items_center()
            .gap(self.gap.unwrap_or(px(3.)))
            .px(self.pad_x.unwrap_or(px(8.)))
            .py(self.pad_y.unwrap_or(px(6.)))
            .rounded(self.radius.unwrap_or(px(6.)))
            .bg(bg)
            .cursor_pointer();
        let mut el = match self.hover {
            Some(h) => base.hover(move |s| s.bg(h)),
            None => base,
        };

        el = el
            .child(
                div()
                    .flex_none()
                    .text_size(self.glyph_size.unwrap_or(px(30.)))
                    .text_color(glyph_fg)
                    .child(StyledText::new(self.glyph)),
            )
            .child(match (self.editing, self.body) {
                // 行内编辑：标题行换成输入框（尺寸由 `.oui` 的容器给）。
                (true, Some(b)) => b,
                _ => div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(self.title_size.unwrap_or(px(12.)))
                    .text_color(title_fg)
                    .child(StyledText::new(self.title))
                    .into_any_element(),
            });
        if let Some(info) = self.info {
            el = el.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(self.info_size.unwrap_or(px(10.)))
                    .text_color(info_fg)
                    .child(StyledText::new(info)),
            );
        }

        if let Some(cb) = self.on_click {
            el = el.on_click(move |_evt, _win, cx| (cb)(cx));
        }
        if let Some(cb) = self.on_right_click {
            el = el.on_mouse_down(MouseButton::Right, move |_evt, _win, cx| (cb)(cx));
        }
        el.into_any_element()
    }
}
