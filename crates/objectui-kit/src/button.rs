//! Button widget — builder struct mapping to a `gpui::Div`.
//!
//! v0: primary / ghost / danger variants with hardcoded color presets. The
//! `on_click` callback receives `&mut App` (kit-level sugar over gpui's
//! `Fn(&ClickEvent, &mut Window, &mut App)`). Drag / keyboard activation
//! (§3.18) is deferred.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Fill, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, Role, SharedString, StatefulInteractiveElement, Styled, StyledText, StyleRefinement,
    div, px,
};

/// Visual variant. Colors are resolved against a `Theme` when one is supplied
/// via [`Button::themed`]; otherwise built-in defaults apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    #[default]
    Primary,
    Ghost,
    Danger,
}

/// Button builder. Construct with [`Button::new`], chain setters, then pass
/// the value into `.child(...)` (it impls `IntoElement`).
pub struct Button {
    label: SharedString,
    variant: ButtonVariant,
    on_click: Option<Rc<dyn Fn(&mut App) + 'static>>,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    hover_bg: Option<Hsla>,
    pressed_bg: Option<Hsla>,
    disabled: bool,
    /// 主题交互集（hover/pressed 透明度）。`.themed()` 写入；
    /// `into_element()` 经 `kit_interactive` 应用。None = 无默认交互反馈。
    interaction: Option<objectui_theme::InteractionSet>,
    /// Element id（gpui 用它做交互 state cache 索引）。多个 Button 作为
    /// sibling 时**必须**各传唯一 id——否则 `on_click` 闭包按 id 索引会
    /// 互相覆盖（同名 state entry），导致只有一个回调生效。
    /// 默认 `"kit-button"` 适合单 Button 场景。
    id: Option<ElementId>,
    /// 图标（Material Icons 码位）：文字左边的字形。None = 纯文字按钮。
    icon: Option<SharedString>,
    /// 图标色（None = 跟随字色）。
    icon_fg: Option<Hsla>,
    /// 尺寸覆盖（None = 36 高 / 12 内边距 / 6 间距 / 跟随全局字号）。
    height: Option<Pixels>,
    pad_x: Option<Pixels>,
    radius: Option<Pixels>,
    font_size: Option<Pixels>,
    gap: Option<Pixels>,
    /// 宽度（None = 内容宽）。登录页主按钮要铺满卡片内宽。
    width: Option<Pixels>,
}

impl Button {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            variant: ButtonVariant::default(),
            on_click: None,
            bg: None,
            fg: None,
            hover_bg: None,
            pressed_bg: None,
            disabled: false,
            id: None,
            interaction: None,
            icon: None,
            icon_fg: None,
            height: None,
            pad_x: None,
            radius: None,
            font_size: None,
            gap: None,
            width: None,
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// 设 element id。多 Button 同级时各传唯一 id，避免 gpui 交互
    /// state cache 冲突导致 `on_click` 闭包互相覆盖。
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Override the background color (wins over variant default).
    pub fn bg(mut self, color: impl Into<Hsla>) -> Self {
        self.bg = Some(color.into());
        self
    }

    /// Override the label / foreground color.
    pub fn text_color(mut self, color: impl Into<Hsla>) -> Self {
        self.fg = Some(color.into());
        self
    }

    /// Apply theme-resolved colors for the chosen variant.
    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        let (bg, fg) = match self.variant {
            ButtonVariant::Primary => (theme.color.primary, theme.color.bg),
            ButtonVariant::Ghost => (theme.color.muted, theme.color.fg),
            ButtonVariant::Danger => (theme.color.error, theme.color.fg),
        };
        self.bg.get_or_insert(bg);
        self.fg.get_or_insert(fg);
        self.interaction = Some(theme.interaction);
        self
    }

    /// Set hover background color (M7.0 class state block support).
    pub fn hover_bg(mut self, color: impl Into<Hsla>) -> Self {
        self.hover_bg = Some(color.into());
        self
    }

    /// Set pressed background color (M7.0 class state block support).
    pub fn pressed_bg(mut self, color: impl Into<Hsla>) -> Self {
        self.pressed_bg = Some(color.into());
        self
    }

    /// Disable the button (skip on_click, dim visual).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 图标（Material Icons 码位），画在文字左边。
    pub fn icon(mut self, glyph: impl Into<SharedString>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    /// 图标色（None = 跟随字色）。
    pub fn icon_fg(mut self, c: Hsla) -> Self {
        self.icon_fg = Some(c);
        self
    }

    /// 高度（默认 36）。
    pub fn height(mut self, h: Pixels) -> Self {
        self.height = Some(h);
        self
    }

    /// 左右内边距（默认 12）。
    pub fn pad_x(mut self, p: Pixels) -> Self {
        self.pad_x = Some(p);
        self
    }

    /// 固定宽度（默认按内容撑开）。铺满卡片内宽的按钮用它。
    pub fn width(mut self, w: Pixels) -> Self {
        self.width = Some(w);
        self
    }

    /// 圆角（默认直角）。
    pub fn radius(mut self, r: Pixels) -> Self {
        self.radius = Some(r);
        self
    }

    /// 字号（默认跟随全局）。
    pub fn font_size(mut self, s: Pixels) -> Self {
        self.font_size = Some(s);
        self
    }

    /// 图标与文字的间距（默认 6）。
    pub fn gap(mut self, g: Pixels) -> Self {
        self.gap = Some(g);
        self
    }

    /// Variant defaults when no theme was supplied.
    fn fallback_colors(&self) -> (Hsla, Hsla) {
        match self.variant {
            ButtonVariant::Primary => (gpui::hsla(215., 0.6, 0.55, 1.), gpui::white()),
            ButtonVariant::Ghost => (gpui::hsla(0., 0., 0.85, 1.), gpui::black()),
            ButtonVariant::Danger => (gpui::red(), gpui::white()),
        }
    }
}

impl IntoElement for Button {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let (fb_bg, fb_fg) = self.fallback_colors();
        let bg = self.bg.unwrap_or(fb_bg);
        let fg = self.fg.unwrap_or(fb_fg);

        let label = self.label.clone();
        // label 派生稳定 id（TextLayout 跨帧缓存 → 动画帧不全树 dirty）。
        // 仅显式设 id 时派生（默认 "kit-button" 多实例同 id → 缓存冲突，
        // 但 core 侧已有防御兜底不 panic；interp 编译的控件 id 全局唯一）。
        let label_id = self.id.as_ref().map(|id| {
            ElementId::Name(SharedString::from(format!("{id}-label")))
        });
        let height = self.height.unwrap_or(px(36.));
        let pad_x = self.pad_x.unwrap_or(px(12.));
        let gap = self.gap.unwrap_or(px(6.));
        let mut base: Div = div()
            .h(height)
            .px(pad_x)
            .flex()
            .items_center()
            .justify_center()
            .gap(gap)
            .bg(bg)
            .text_color(fg);
        if let Some(w) = self.width {
            base = base.w(w);
        }
        if let Some(r) = self.radius {
            base = base.rounded(r);
        }
        if let Some(fs) = self.font_size {
            base = base.text_size(fs);
        }
        if let Some(icon) = self.icon.clone() {
            // 图标比文字大两像素（Material Icons 在 12px 下笔画会糊）。
            let icon_size = self.font_size.map(|f| f + px(2.)).unwrap_or(px(14.));
            let icon_color = self.icon_fg.unwrap_or(fg);
            base = base.child(
                div()
                    .flex_none()
                    .text_size(icon_size)
                    .text_color(icon_color)
                    .child(StyledText::new(icon)),
            );
        }
        let base = base.child(match label_id {
            Some(lid) => StyledText::new(self.label).with_id(lid),
            None => StyledText::new(self.label),
        });

        // Always make stateful (for a11y + hover/pressed tracking).
        let id = self.id.unwrap_or_else(|| "kit-button".into());
        let mut el = base.id(id).role(Role::Button).aria_label(label);

        if self.disabled {
            el = el.opacity(0.5);
        } else if let Some(cb) = self.on_click {
            el = el.cursor_pointer().on_click(move |_evt, _win, cx| (cb)(cx));
        }

        // Hover state style. gpui panics if `.hover()` called twice, so apply
        // **exactly one**: class `hover_bg` wins, else theme interaction opacity
        // (kit_interactive default), else none.
        if let Some(hbg) = self.hover_bg {
            el = el.hover(move |mut s: StyleRefinement| {
                s.background = Some(Fill::from(hbg));
                s
            });
        } else if let Some(inter) = self.interaction {
            let h = inter.hover_opacity;
            if h < 1.0 {
                el = el.hover(move |mut s: StyleRefinement| {
                    s.opacity = Some(h);
                    s
                });
            }
        }
        // Pressed state style（同上：class pressed_bg 优先，else interaction）。
        if let Some(pbg) = self.pressed_bg {
            el = el.active(move |mut s: StyleRefinement| {
                s.background = Some(Fill::from(pbg));
                s
            });
        } else if let Some(inter) = self.interaction {
            let p = inter.pressed_opacity;
            if p < 1.0 {
                el = el.active(move |mut s: StyleRefinement| {
                    s.opacity = Some(p);
                    s
                });
            }
        }

        el.into_any_element()
    }
}
