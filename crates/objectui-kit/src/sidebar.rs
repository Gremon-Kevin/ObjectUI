//! Sidebar widget — vertical navigation rail.
//!
//! 结构：可选标题 + 一串导航条目（图标 + 文字），点一下触发回调。
//! 皮肤（底色/条目色/选中色/hover/图标色）、宽度、行高、内边距、圆角、
//! 字号全部由调用方给，默认值只做兜底——`.oui` 里不写样式细节。
//!
//! v0 只有 label + on_click；现在补上 icon / active / hover / skin，
//! 让文件管理器的「位置」栏这种真实场景可以直接用，不用在应用里手搭行。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct SidebarItem {
    pub label: SharedString,
    pub icon: Option<SharedString>,
    pub on_click: Option<Rc<dyn Fn(&mut App) + 'static>>,
}

pub struct Sidebar {
    items: Vec<SidebarItem>,
    title: Option<SharedString>,
    active: i64,
    width: Option<gpui::Pixels>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    title_fg: Option<Hsla>,
    item_bg: Option<Hsla>,
    item_fg: Option<Hsla>,
    item_hover: Option<Hsla>,
    active_bg: Option<Hsla>,
    active_fg: Option<Hsla>,
    glyph_fg: Option<Hsla>,
    item_height: Option<gpui::Pixels>,
    pad_x: Option<gpui::Pixels>,
    radius: Option<gpui::Pixels>,
    gap: Option<gpui::Pixels>,
    font_size: Option<gpui::Pixels>,
    icon_size: Option<gpui::Pixels>,
    title_pad: Option<gpui::Pixels>,
    id: Option<ElementId>,
}

impl Sidebar {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            title: None,
            active: -1,
            width: None,
            bg: None,
            fg: None,
            title_fg: None,
            item_bg: None,
            item_fg: None,
            item_hover: None,
            active_bg: None,
            active_fg: None,
            glyph_fg: None,
            item_height: None,
            pad_x: None,
            radius: None,
            gap: None,
            font_size: None,
            icon_size: None,
            title_pad: None,
            id: None,
        }
    }

    pub fn item(
        mut self,
        label: impl Into<SharedString>,
        icon: impl Into<SharedString>,
        f: impl Fn(&mut App) + 'static,
    ) -> Self {
        self.items.push(SidebarItem {
            label: label.into(),
            icon: Some(icon.into()),
            on_click: Some(Rc::new(f)),
        });
        self
    }

    /// 选中项下标；`-1` = 不选中任何条目。
    pub fn active(mut self, i: i64) -> Self {
        self.active = i;
        self
    }

    pub fn title(mut self, t: impl Into<SharedString>) -> Self {
        self.title = Some(t.into());
        self
    }

    pub fn width(mut self, w: gpui::Pixels) -> Self {
        self.width = Some(w);
        self
    }

    pub fn bg(mut self, c: Hsla) -> Self {
        self.bg = Some(c);
        self
    }

    pub fn fg(mut self, c: Hsla) -> Self {
        self.fg = Some(c);
        self
    }

    pub fn title_fg(mut self, c: Hsla) -> Self {
        self.title_fg = Some(c);
        self
    }

    pub fn item_bg(mut self, c: Hsla) -> Self {
        self.item_bg = Some(c);
        self
    }

    pub fn item_fg(mut self, c: Hsla) -> Self {
        self.item_fg = Some(c);
        self
    }

    pub fn item_hover(mut self, c: Hsla) -> Self {
        self.item_hover = Some(c);
        self
    }

    pub fn active_bg(mut self, c: Hsla) -> Self {
        self.active_bg = Some(c);
        self
    }

    pub fn active_fg(mut self, c: Hsla) -> Self {
        self.active_fg = Some(c);
        self
    }

    pub fn glyph_fg(mut self, c: Hsla) -> Self {
        self.glyph_fg = Some(c);
        self
    }

    pub fn item_height(mut self, h: gpui::Pixels) -> Self {
        self.item_height = Some(h);
        self
    }

    pub fn pad_x(mut self, p: gpui::Pixels) -> Self {
        self.pad_x = Some(p);
        self
    }

    pub fn radius(mut self, r: gpui::Pixels) -> Self {
        self.radius = Some(r);
        self
    }

    pub fn gap(mut self, g: gpui::Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    pub fn font_size(mut self, s: gpui::Pixels) -> Self {
        self.font_size = Some(s);
        self
    }

    pub fn icon_size(mut self, s: gpui::Pixels) -> Self {
        self.icon_size = Some(s);
        self
    }

    /// 标题的左右内边距，默认与条目 `pad_x` 对齐（两者文字左沿才齐）。
    pub fn title_pad(mut self, p: gpui::Pixels) -> Self {
        self.title_pad = Some(p);
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self.fg.get_or_insert(theme.color.fg);
        self.active_bg.get_or_insert(theme.color.muted);
        self
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Sidebar {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg = self.bg.unwrap_or(gpui::hsla(220., 0.1, 0.15, 1.));
        let item_bg = self.item_bg.unwrap_or(bg);
        let active_bg = self.active_bg.unwrap_or(gpui::hsla(0., 0., 0.25, 1.));
        let fg = self.item_fg.or(self.fg).unwrap_or(gpui::white());
        let active_fg = self.active_fg.unwrap_or(fg);
        let title_fg = self.title_fg.unwrap_or(fg);
        let glyph_fg = self.glyph_fg.unwrap_or(fg);
        let h = self.item_height.unwrap_or(px(28.));
        let pad_x = self.pad_x.unwrap_or(px(8.));
        let radius = self.radius.unwrap_or(px(4.));
        let gap = self.gap.unwrap_or(px(3.));
        let font_size = self.font_size.unwrap_or(px(12.));
        let icon_size = self.icon_size.unwrap_or(px(16.));

        let _ = Role::Navigation;
        let col_id = format!(
            "{}-col",
            self.id
                .as_ref()
                .map(|s| format!("{:?}", s))
                .unwrap_or_else(|| "kit-sidebar".into())
        );
        let mut col = div()
            .id(col_id)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .flex_none()
            .w(self.width.unwrap_or(px(160.)))
            .bg(bg)
            .p(px(8.))
            .rounded(px(8.))
            .gap(gap);

        if let Some(t) = self.title {
            col = col.child(
                div()
                    .flex_none()
                    .px(self.title_pad.unwrap_or(pad_x))
                    .py(px(4.))
                    .text_size(px(11.))
                    .text_color(title_fg)
                    .child(StyledText::new(t)),
            );
        }

        for (i, item) in self.items.into_iter().enumerate() {
            let is_active = self.active >= 0 && i as i64 == self.active;
            let row_bg = if is_active { active_bg } else { item_bg };
            let row_fg = if is_active { active_fg } else { fg };
            let hover = self.item_hover;
            let base = div()
                .id(format!(
                    "{}-{}",
                    self.id
                        .as_ref()
                        .map(|s| format!("{:?}", s))
                        .unwrap_or_else(|| "kit-sidebar".into()),
                    i
                ))
                .role(Role::Link)
                .aria_label(item.label.clone())
                .aria_selected(is_active)
                .flex_none()
                .h(h)
                .flex()
                .items_center()
                .gap(px(8.))
                .px(pad_x)
                .rounded(radius)
                .bg(row_bg)
                .cursor_pointer();
            let base = match hover {
                Some(hc) => base.hover(move |s| s.bg(hc)),
                None => base,
            };
            let icon = item.icon.unwrap_or_else(|| SharedString::from(""));
            let mut row = base.child(
                div()
                    .w(icon_size)
                    .flex_none()
                    .text_size(font_size + px(1.))
                    .text_color(glyph_fg)
                    .child(StyledText::new(icon)),
            );
            row = row.child(
                div()
                    .flex_grow(1.0)
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(font_size)
                    .text_color(row_fg)
                    .child(StyledText::new(item.label)),
            );
            if let Some(cb) = item.on_click {
                row = row.on_click(move |_evt, _win, cx| (cb)(cx));
            }
            col = col.child(row);
        }
        col.into_any_element()
    }
}
