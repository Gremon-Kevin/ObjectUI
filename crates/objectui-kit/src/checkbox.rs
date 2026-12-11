//! Checkbox widget — clickable box that toggles a boolean.
//!
//! v1: square with a `✓` glyph when checked. Toggling springs the background
//! color between unchecked/checked and fades the mark in/out (spring state
//! keyed by element id, retargeting on rapid re-toggles). The `on_change`
//! callback receives the next boolean value. Tri-state and keyboard activation
//! are deferred (§3.18).

use std::rc::Rc;

use accesskit::Toggled;
use objectui_core as gpui;
use gpui::{
    AnimationExt, AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, StyledText,
    div, px,
};

pub struct Checkbox {
    checked: bool,
    on_change: Option<Rc<dyn Fn(bool, &mut App) + 'static>>,
    bg_checked: Option<Hsla>,
    bg_unchecked: Option<Hsla>,
    fg: Option<Hsla>,
    border: Option<Hsla>,
    /// Element id。多 Checkbox 同级时各传唯一 id，避免 gpui 交互 state
    /// cache 冲突导致 `on_change` 闭包互相覆盖（与 Button 同款 bug）。
    /// 默认 `"kit-checkbox"`。
    id: Option<ElementId>,
    disabled: bool,
    interaction: Option<objectui_theme::InteractionSet>,
}

impl Checkbox {
    pub fn new(checked: bool) -> Self {
        Self {
            checked,
            on_change: None,
            bg_checked: None,
            bg_unchecked: None,
            fg: None,
            border: None,
            id: None,
            disabled: false,
            interaction: None,
        }
    }

    pub fn on_change(mut self, f: impl Fn(bool, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// 设 element id。多 Checkbox 同级时各传唯一 id。
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// 设为禁用状态。禁用时不响应点击，不透明度降至 0.5。
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg_checked.get_or_insert(theme.color.primary);
        self.bg_unchecked.get_or_insert(theme.color.muted);
        self.fg.get_or_insert(theme.color.bg);
        self.border.get_or_insert(theme.color.border);
        self.interaction = Some(theme.interaction);
        self
    }

    fn fallback(&self) -> (Hsla, Hsla, Hsla, Hsla) {
        (
            gpui::hsla(215., 0.6, 0.55, 1.),
            gpui::transparent_white(),
            gpui::white(),
            gpui::hsla(0., 0., 0.6, 1.),
        )
    }
}

impl IntoElement for Checkbox {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let (fb_bg_c, fb_bg_u, fb_fg, fb_border) = self.fallback();
        let bg_c = self.bg_checked.unwrap_or(fb_bg_c);
        let bg_u = self.bg_unchecked.unwrap_or(fb_bg_u);
        let fg = self.fg.unwrap_or(fb_fg);
        let border = self.border.unwrap_or(fb_border);

        let id = self.id.clone().unwrap_or_else(|| "kit-checkbox".into());
        // spring 进度：1 = 勾选，0 = 未勾选（背景混色 + 勾号淡入共用）。
        let progress = if self.checked { 1.0 } else { 0.0 };
        let cfg = crate::state_spring();

        // 基础框（无 bg——背景由弹簧动画驱动，避免硬切）。
        let mut base: Div = div()
            .w(px(20.))
            .h(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(fg)
            .border_1()
            .border_color(border);

        if self.disabled {
            base = base.opacity(0.5);
        }

        // 交互（id/role/on_click）必须在 Div 上；动画包装在其后。
        // 背景色弹簧过渡（bg_u ↔ bg_c）+ 勾号 opacity 跟随。
        let bg_id = format!("{:?}-bg", id);
        let mark_id = format!("{:?}-mark", id);
        let mark = div()
            .with_spring(
                mark_id,
                SpringAnimation::new(cfg).to(progress),
                |el, v| el.opacity(v),
            )
            // 勾号用内置 SVG 图标（不再渲染文字字符"✓"）；未勾选留空。
            .child(if self.checked {
                crate::builtin_icon(
                    "check",
                    include_bytes!("../assets/icons/check.svg"),
                    12.,
                )
            } else {
                StyledText::new("").into_any_element()
            });
        if let Some(cb) = self.on_change {
            let next = !self.checked;
            let el = base
                .id(id)
                .role(gpui::Role::CheckBox)
                .aria_label("Checkbox")
                .aria_toggled(Toggled::from(self.checked))
                .on_click(move |_evt, _win, cx| {
                    if !self.disabled {
                        (cb)(next, cx);
                    }
                });
            let el = if let Some(inter) = self.interaction {
                crate::kit_interactive(el, &inter)
            } else {
                el
            };
            el.with_spring(
                bg_id,
                SpringAnimation::new(cfg).to(progress),
                move |el, v| el.bg(crate::mix_hsla(bg_u, bg_c, v)),
            )
            .child(mark)
            .into_any_element()
        } else {
            base.with_spring(
                bg_id,
                SpringAnimation::new(cfg).to(progress),
                move |el, v| el.bg(crate::mix_hsla(bg_u, bg_c, v)),
            )
            .child(mark)
            .into_any_element()
        }
    }
}
