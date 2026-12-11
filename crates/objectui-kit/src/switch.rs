//! Switch widget — a toggle that slides a thumb between two states.
//!
//! v1: 32×20 horizontal track with a circular thumb that **springs** between
//! off (left 2px) and on (left 14px) positions when toggled. The spring state
//! (position + velocity) is keyed by element id and preserved across rebuilds,
//! so rapid re-toggling retargets smoothly instead of jumping.
//! `on_change` receives the next boolean value. Keyboard activation is
//! deferred (§3.18).

use std::rc::Rc;

use accesskit::Toggled;
use objectui_core as gpui;
use gpui::{
    AnimationExt, AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, SpringAnimation, SpringConfig,
    StatefulInteractiveElement, Styled, div, px,
};

pub struct Switch {
    checked: bool,
    on_change: Option<Rc<dyn Fn(bool, &mut App) + 'static>>,
    bg_on: Option<Hsla>,
    bg_off: Option<Hsla>,
    thumb: Option<Hsla>,
    id: Option<ElementId>,
    disabled: bool,
    interaction: Option<objectui_theme::InteractionSet>,
}

impl Switch {
    pub fn new(checked: bool) -> Self {
        Self {
            checked,
            on_change: None,
            bg_on: None,
            bg_off: None,
            thumb: None,
            id: None,
            disabled: false,
            interaction: None,
        }
    }

    pub fn on_change(mut self, f: impl Fn(bool, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg_on.get_or_insert(theme.color.primary);
        self.bg_off.get_or_insert(theme.color.muted);
        self.thumb.get_or_insert(theme.color.bg);
        self.interaction = Some(theme.interaction);
        self
    }
}

impl IntoElement for Switch {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let bg_on = self.bg_on.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let bg_off = self.bg_off.unwrap_or(gpui::hsla(0., 0., 0.8, 1.));
        let thumb_c = self.thumb.unwrap_or(gpui::white());
        let id = self.id.clone().unwrap_or_else(|| "kit-switch".into());
        // Thumb x offset: 2px when off, 14px when on (track 32×20, thumb 16).
        // 弹簧滑动 + 轨道背景色弹簧混色：progress 0..1 对应 off..on；spring
        // state 按 id 缓存跨帧，快速切换时从当前速度续播（不从头跳）。
        // **Switch 专用更柔和的弹簧**（response 380 / damping 18）：共享
        // state_spring（250/22）较硬 → 变色瞬间完成，用户反馈"只能在两个颜色
        // 之间变动"（看不出渐变）。放慢后轨道混色过程清晰可见。
        let progress = if self.checked { 1.0 } else { 0.0 };
        let cfg = SpringConfig::new(380., 18., 1.);
        let thumb_el = div()
            .absolute()
            .left_0()
            .top(px(2.))
            .w(px(16.))
            .h(px(16.))
            .rounded_full()
            .bg(thumb_c)
            .with_spring(
                format!("{:?}-thumb", id),
                SpringAnimation::new(cfg).to(progress),
                // translate（屏幕层位移）而非 left：动画帧不触发 taffy relayout。
                |el, v| el.translate_x(px(2. + 12. * v)),
            );

        // 轨道：无硬编码 bg——背景色由弹簧动画在 bg_off ↔ bg_on 间混色
        // （交互/disabled 必须在 Div 上，动画包装在其后）。
        let track: Div = div()
            .w(px(32.))
            .h(px(20.))
            .rounded_full()
            .relative()
            .child(thumb_el);

        let track = if self.disabled { track.opacity(0.5) } else { track };

        let bg_id = format!("{:?}-bg", id);
        if let Some(cb) = self.on_change {
            let next = !self.checked;
            let el = track
                .id(id)
                .role(Role::Switch)
                .aria_label("Switch")
                .aria_toggled(Toggled::from(self.checked))
                .cursor_pointer()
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
                move |el, v| el.bg(crate::mix_hsla(bg_off, bg_on, v)),
            )
            .into_any_element()
        } else {
            track
                .with_spring(
                    bg_id,
                    SpringAnimation::new(cfg).to(progress),
                    move |el, v| el.bg(crate::mix_hsla(bg_off, bg_on, v)),
                )
                .into_any_element()
        }
    }
}
