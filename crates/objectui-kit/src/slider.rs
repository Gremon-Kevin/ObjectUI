//! Slider widget — horizontal track with a draggable thumb.
//!
//! v1: displays a filled track proportional to `value` (0..1). The fill width
//! and thumb position **spring** toward the value (state keyed by id), so
//! step clicks glide smoothly instead of snapping. Real drag gesture
//! (mouse-down → mouse-move → mouse-up with hitbox-relative positioning) is
//! deferred — TODO: route through a `scroll_handle`-style prepaint state so
//! the listener can resolve element-relative x.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnimationExt, AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement,
    ParentElement, SpringAnimation, StatefulInteractiveElement, Styled, div, px, relative,
};

pub struct Slider {
    value: f32,
    on_change: Option<Rc<dyn Fn(f32, &mut App) + 'static>>,
    track_bg: Option<Hsla>,
    fill_bg: Option<Hsla>,
    thumb_bg: Option<Hsla>,
    /// Element id。多 Slider 同级时各传唯一 id（与 Button/Checkbox 同款）。
    /// 默认 `"kit-slider"`。
    id: Option<ElementId>,
    disabled: bool,
    interaction: Option<objectui_theme::InteractionSet>,
}

impl Slider {
    pub fn new(value: f32) -> Self {
        Self {
            value: value.clamp(0., 1.),
            on_change: None,
            track_bg: None,
            fill_bg: None,
            thumb_bg: None,
            id: None,
            disabled: false,
            interaction: None,
        }
    }

    pub fn on_change(mut self, f: impl Fn(f32, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// 设 element id。多 Slider 同级时各传唯一 id。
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
        self.track_bg.get_or_insert(theme.color.muted);
        self.fill_bg.get_or_insert(theme.color.primary);
        self.thumb_bg.get_or_insert(theme.color.fg);
        self.interaction = Some(theme.interaction);
        self
    }
}

impl IntoElement for Slider {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let track_bg = self.track_bg.unwrap_or(gpui::hsla(0., 0., 0.8, 1.));
        let fill_bg = self.fill_bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let thumb_bg = self.thumb_bg.unwrap_or(gpui::hsla(0., 0., 0.2, 1.));
        let value = self.value;
        let id = self.id.clone().unwrap_or_else(|| "kit-slider".into());
        let cfg = crate::state_spring();

        // 填充宽度 + thumb 位置随 value 弹簧平滑（step 点击 glide，不硬切）。
        let styled: Div = div()
            .h(px(8.))
            .w_full()
            .bg(track_bg)
            .relative()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .bg(fill_bg)
                    .with_spring(
                        format!("{:?}-fill", id),
                        SpringAnimation::new(cfg).to(value),
                        // spring 可能轻微过冲（>1/<0）→ clamp 到 0..1 防 taffy 异常。
                        |el, v| el.w(relative(v.clamp(0.0, 1.0))),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(px(4.))
                    .bg(thumb_bg)
                    .with_spring(
                        format!("{:?}-thumb", id),
                        SpringAnimation::new(cfg).to(value),
                        |el, v| el.left(relative(v.clamp(0.0, 1.0))),
                    ),
            );

        let styled = if self.disabled {
            styled.opacity(0.5)
        } else {
            styled
        };

        if let Some(cb) = self.on_change {
            let step = 0.1_f32;
            let el = styled
                .id(id)
                .role(gpui::Role::Slider)
                .aria_label("Slider")
                .cursor_pointer()
                .aria_value(gpui::SharedString::from(crate::format_short_float(value)))
                .on_click(move |_evt, _win, cx| {
                    if !self.disabled {
                        // TODO(M2+): real drag-to-position via prepaint bounds.
                        // v0: click advances the value by one step, wrapping at 1.0.
                        // snap_step：消除浮点累加噪声（0.5+0.1 → 0.6, 0.7... 而非
                        // 0.7000000000000001）。
                        let next = crate::snap_step(value + step, step).rem_euclid(1.0);
                        (cb)(next, cx);
                    }
                });
            let el = if let Some(inter) = self.interaction {
                crate::kit_interactive(el, &inter)
            } else {
                el
            };
            el.into_any_element()
        } else {
            styled.into_any_element()
        }
    }
}
