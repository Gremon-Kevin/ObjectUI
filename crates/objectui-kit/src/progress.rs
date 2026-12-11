//! Progress indicators (v0).
//!
//! `ProgressBar(value)` renders a horizontal track filled to `value` (0..1).
//! `Spinner` carries a rotating-border animation (M7.2) and reports
//! `Role::ProgressBar` with an "indeterminate" label.

use objectui_core as gpui;
use gpui::{
    Animation, AnimationExt, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, div, px, relative,
};
use std::time::Duration;

pub struct ProgressBar {
    value: f32,
    track_bg: Option<Hsla>,
    fill_bg: Option<Hsla>,
    id: Option<ElementId>,
}

impl ProgressBar {
    pub fn new(value: f32) -> Self {
        Self { value: value.clamp(0., 1.), track_bg: None, fill_bg: None, id: None }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.track_bg.get_or_insert(theme.color.muted);
        self.fill_bg.get_or_insert(theme.color.primary);
        self
    }
}

impl IntoElement for ProgressBar {
    type Element = gpui::AnyElement;

    fn into_element(self) -> Self::Element {
        let track_bg = self.track_bg.unwrap_or(gpui::hsla(0., 0., 0.85, 1.));
        let fill_bg = self.fill_bg.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let value = self.value;

        let base: Div = div()
            .w(px(200.))
            .h(px(8.))
            .bg(track_bg)
            .relative()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(relative(value))
                    .bg(fill_bg),
            );
        match self.id {
            Some(id) => base
                .id(id)
                .role(Role::ProgressIndicator)
                .aria_label("Progress")
                .aria_numeric_value(value as f64)
                .aria_min_numeric_value(0.0)
                .aria_max_numeric_value(1.0)
                .into_any_element(),
            None => base.into_any_element(),
        }
    }
}

/// Indeterminate spinner with a rotating-border animation (M7.2).
/// Respects `App::reduce_motion` automatically (via `AnimationExt`).
pub struct Spinner {
    id: Option<ElementId>,
}

impl Spinner {
    pub fn new() -> Self {
        Self { id: None }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Spinner {
    type Element = gpui::AnyElement;

    fn into_element(self) -> Self::Element {
        let id = self.id.unwrap_or_else(|| "kit-spinner".into());
        // Rotating border: animate opacity of one border segment cycling.
        let anim = Animation::new(Duration::from_millis(1000))
            .repeat()
            .with_easing(gpui::linear);
        div()
            .id(id)
            .role(Role::ProgressIndicator)
            .aria_label("Loading")
            .w(px(32.))
            .h(px(32.))
            .border_4()
            .border_color(gpui::hsla(215., 0.6, 0.55, 1.))
            .rounded_full()
            .with_animation("kit-spinner-spin", anim, |el, t| {
                // Pulse opacity 0.3..1.0 to indicate activity.
                el.opacity(0.3 + 0.7 * t)
            })
            .into_any_element()
    }
}
