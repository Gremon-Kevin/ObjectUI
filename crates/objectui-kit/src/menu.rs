//! Menu — 竖直菜单列表 + 单项菜单行。
//!
//! 两种用法：
//! - **主题态**（`.themed(&Theme)`）：颜色跟全局主题，给演示/通用页面用；
//! - **皮肤态**（`.skin(Skin)`）：底色/字色/描边/圆角/行高/悬停/按下全部由
//!   调用方给，`.oui` 里的 `skin-bg` / `skin-hover` … 走的就是这条。
//!
//! 皮肤是**显式覆盖**，不是叠加：给了就只画给的值，没给的落回主题；这样
//! 应用不必和控件的硬编码默认值打架（之前 kit 控件把 `hsla(...)` 写死在
//! `div()` 链里，`.oui` 想改只能改源码）。
//!
//! 菜单**不是**浮层：定位由调用方给（`.at(x, y)` 变绝对定位），因为浮层的
//! 层级/paint-order 还没进 `StyleRefinement`（z-index 待架构任务）。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Fill, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

/// 控件皮肤：`None` = 落回主题/内置默认。
#[derive(Default, Clone, Copy)]
pub struct Skin {
    pub bg: Option<Hsla>,
    pub fg: Option<Hsla>,
    pub border: Option<Hsla>,
    pub hover_bg: Option<Hsla>,
    pub pressed_bg: Option<Hsla>,
    pub radius: Option<Pixels>,
    pub height: Option<Pixels>,
    pub pad_x: Option<Pixels>,
}

impl Skin {
    pub fn is_empty(&self) -> bool {
        self.bg.is_none()
            && self.fg.is_none()
            && self.border.is_none()
            && self.hover_bg.is_none()
            && self.pressed_bg.is_none()
            && self.radius.is_none()
            && self.height.is_none()
            && self.pad_x.is_none()
    }
}

/// 一行菜单项：图标（可选）+ 文本 + 点击回调 + 三态皮肤。
pub struct MenuItem {
    label: SharedString,
    /// Material Icons 码位（可选，画在文字左边）。
    icon: Option<SharedString>,
    /// 图标色（None = 跟随皮肤 fg）。
    icon_fg: Option<Hsla>,
    on_select: Option<Rc<dyn Fn(&mut App) + 'static>>,
    /// Element id。多 MenuItem 同级时各传唯一 id（与 Button 同款）。
    id: Option<ElementId>,
    disabled: bool,
    skin: Skin,
    /// 主题兜底（`.themed()`）：皮肤没给值时用它。
    interaction: Option<objectui_theme::InteractionSet>,
    theme_fg: Option<Hsla>,
    theme_hover: Option<Hsla>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            icon_fg: None,
            on_select: None,
            id: None,
            disabled: false,
            skin: Skin::default(),
            interaction: None,
            theme_fg: None,
            theme_hover: None,
        }
    }

    pub fn icon(mut self, glyph: impl Into<SharedString>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    pub fn icon_fg(mut self, c: Hsla) -> Self {
        self.icon_fg = Some(c);
        self
    }

    pub fn on_select(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// 设 element id。多 MenuItem 同级时各传唯一 id。
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// 设禁用态。禁用时不响应点击、文字降为 35% 亮度。
    pub fn disabled(mut self, v: bool) -> Self {
        self.disabled = v;
        self
    }

    /// 皮肤：显式覆盖底色/字色/悬停/按下/行高/内边距/圆角。
    pub fn skin(mut self, skin: Skin) -> Self {
        self.skin = skin;
        self
    }

    /// 应用主题交互反馈（hover/pressed 透明度）+ 文字色（Light/Dark 跟随）。
    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.interaction = Some(theme.interaction);
        self.theme_fg.get_or_insert(theme.color.fg);
        self.theme_hover.get_or_insert(theme.color.muted);
        self
    }
}

impl IntoElement for MenuItem {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let label = self.label.clone();
        let icon = self.icon.clone();
        let skin = self.skin;
        let disabled = self.disabled;

        // 分隔线约定：**空文案 + 无图标** = 分隔线（不是"空白行"）。
        // 注意 `.oui` 侧是 `icon = ctl.menu_glyph(i)` 这种统一表达式，分隔线拿到
        // 的是**空字符串而不是 None**，所以这里要按"空"判断，不能只看 `is_none`。
        let no_icon = icon.as_ref().map_or(true, |s| s.is_empty());
        if label.is_empty() && no_icon {
            let line_h = skin.height.unwrap_or(px(1.));
            let line_c = skin
                .bg
                .or(skin.border)
                .or(skin.fg)
                .unwrap_or(gpui::hsla(0., 0., 0.8, 1.));
            let mut line = div()
                .h(line_h)
                .w_full()
                .flex_none()
                .rounded(px(0.5))
                .bg(line_c);
            if let Some(p) = skin.pad_x {
                line = line.mx(p);
            }
            return line.into_any_element();
        }

        // 字色优先级：皮肤 > 主题 > 内置黑；禁用时压暗（不靠整体 opacity，
        // 免得图标色一起糊掉）。
        let mut fg = skin.fg.or(self.theme_fg).unwrap_or(gpui::black());
        if disabled {
            fg.a *= 0.35;
        }
        let icon_fg = if disabled {
            let mut c = self.icon_fg.or(Some(fg)).unwrap_or(fg);
            c.a *= 0.35;
            c
        } else {
            self.icon_fg.unwrap_or(fg)
        };
        let hover_bg = skin.hover_bg.or(self.theme_hover);
        let pressed_bg = skin.pressed_bg.or(skin.bg);

        let height = skin.height.unwrap_or(px(32.));
        let pad_x = skin.pad_x.unwrap_or(px(12.));
        let radius = skin.radius.unwrap_or(px(5.));

        let mut row: Div = div()
            .h(height)
            .w_full()
            .px(pad_x)
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(radius)
            .text_color(fg);
        if let Some(bg) = skin.bg {
            row = row.bg(bg);
        }
        if let Some(ic) = icon {
            row = row.child(
                div()
                    .w(px(16.))
                    .flex_none()
                    .text_color(icon_fg)
                    .child(StyledText::new(ic)),
            );
        }
        row = row.child(
            div()
                .flex_grow(1.0)
                .min_w_0()
                .child(StyledText::new(label.clone())),
        );

        let id = self.id.unwrap_or_else(|| "kit-menu-item".into());
        let mut element = row
            .id(id)
            .role(Role::MenuItem)
            .aria_label(label);
        if let Some(c) = hover_bg.filter(|_| !disabled) {
            element = element.hover(move |mut s| {
                s.background = Some(Fill::from(c));
                s
            });
        }
        if let Some(c) = pressed_bg.filter(|_| !disabled) {
            element = element.active(move |mut s| {
                s.background = Some(Fill::from(c));
                s
            });
        }

        if disabled {
            element.into_any_element()
        } else if let Some(cb) = self.on_select {
            element
                .cursor_pointer()
                .on_click(move |_evt, _win, cx| (cb)(cx))
                .into_any_element()
        } else {
            element.into_any_element()
        }
    }
}

/// 竖直菜单容器。定位由调用方给（`.at(x, y)`）。
pub struct Menu {
    items: Vec<AnyElement>,
    skin: Skin,
    id: Option<ElementId>,
    label: Option<SharedString>,
    at: Option<(Pixels, Pixels)>,
    width: Option<Pixels>,
    pad: Option<Pixels>,
    gap: Option<Pixels>,
}

impl Menu {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            skin: Skin::default(),
            id: None,
            label: None,
            at: None,
            width: None,
            pad: None,
            gap: None,
        }
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.items.push(item.into_element());
        self
    }

    pub fn skin(mut self, skin: Skin) -> Self {
        self.skin = skin;
        self
    }

    /// 绝对定位落点（窗口内容坐标）。
    pub fn at(mut self, x: Pixels, y: Pixels) -> Self {
        self.at = Some((x, y));
        self
    }

    pub fn width(mut self, w: Pixels) -> Self {
        self.width = Some(w);
        self
    }

    /// 容器内边距 / 项间距（默认 4 / 2）。
    pub fn padding(mut self, p: Pixels) -> Self {
        self.pad = Some(p);
        self
    }

    pub fn gap(mut self, g: Pixels) -> Self {
        self.gap = Some(g);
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

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.skin.bg.get_or_insert(theme.color.bg);
        self.skin.border.get_or_insert(theme.color.border);
        self
    }
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Menu {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let skin = self.skin;
        let bg = skin.bg.unwrap_or(gpui::hsla(0., 0., 1., 0.75));
        let border = skin.border.unwrap_or(gpui::hsla(0., 0., 0.8, 1.));
        let radius = skin.radius.unwrap_or(px(8.));
        let pad = self.pad.unwrap_or(px(4.));
        let gap = self.gap.unwrap_or(px(2.));
        let label = self.label.unwrap_or_else(|| SharedString::from("Menu"));
        let id = self.id.unwrap_or_else(|| "kit-menu".into());

        let mut container = div()
            .flex()
            .flex_col()
            .gap(gap)
            .p(pad)
            .rounded(radius)
            .bg(bg)
            .border_1()
            .border_color(border)
            .id(id)
            .role(Role::Menu)
            .aria_label(label);
        if let Some(w) = self.width {
            container = container.w(w);
        }
        if let Some((x, y)) = self.at {
            container = container.absolute().left(x).top(y);
        }
        for item in self.items {
            container = container.child(item);
        }
        container.into_any_element()
    }
}
