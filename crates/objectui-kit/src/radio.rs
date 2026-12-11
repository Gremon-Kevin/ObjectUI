//! RadioGroup widget — a column of mutually-exclusive options.
//!
//! v1: vertical list of radio dots + labels. Selecting springs the ring border
//! color and pops the inner dot in/out (spring state keyed by row id,
//! retargeting on rapid selection changes). `on_change` receives the index of
//! the newly selected option. Keyboard navigation deferred.

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnimationExt, AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, SpringAnimation, StatefulInteractiveElement, Styled,
    StyledText, div, px,
};

pub struct RadioGroup {
    selected: usize,
    options: Vec<SharedString>,
    on_change: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    id: Option<ElementId>,
    dot_on: Option<Hsla>,
    dot_off: Option<Hsla>,
    fg: Option<Hsla>,
}

impl RadioGroup {
    pub fn new() -> Self {
        Self {
            selected: 0,
            options: Vec::new(),
            on_change: None,
            id: None,
            dot_on: None,
            dot_off: None,
            fg: None,
        }
    }

    pub fn selected(mut self, i: usize) -> Self {
        self.selected = i;
        self
    }

    pub fn option(mut self, label: impl Into<SharedString>) -> Self {
        self.options.push(label.into());
        self
    }

    pub fn on_change(mut self, f: impl Fn(usize, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.dot_on.get_or_insert(theme.color.primary);
        self.dot_off.get_or_insert(theme.color.border);
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl Default for RadioGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for RadioGroup {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let dot_on = self.dot_on.unwrap_or(gpui::hsla(215., 0.6, 0.55, 1.));
        let dot_off = self.dot_off.unwrap_or(gpui::hsla(0., 0., 0.6, 1.));
        let fg = self.fg.unwrap_or(gpui::black());

        let mut col: Div = div().flex().flex_col().gap(px(4.));
        let cfg = crate::state_spring();
        for (i, label) in self.options.into_iter().enumerate() {
            let is_sel = i == self.selected;
            // 选中进度：1 = 选中。外圈 border 色弹簧过渡（off↔on），内点
            // opacity 弹出——按行 id 缓存 spring state，快速切换选项时
            // 旧行从当前进度退场、新行从当前位置进场（不跳变）。
            let progress = if is_sel { 1.0 } else { 0.0 };
            let row = div().flex().flex_row().items_center().gap(px(8.)).child(
                div()
                    .w(px(16.))
                    .h(px(16.))
                    .rounded_full()
                    .border_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .with_spring(
                        format!("kit-radio-{i}-ring"),
                        SpringAnimation::new(cfg).to(progress),
                        move |el, v| el.border_color(crate::mix_hsla(dot_off, dot_on, v)),
                    )
                    .child(
                        div()
                            .w(px(8.))
                            .h(px(8.))
                            .rounded_full()
                            .bg(dot_on)
                            .with_spring(
                                format!("kit-radio-{i}-dot"),
                                SpringAnimation::new(cfg).to(progress),
                                |el, v| el.opacity(v),
                            ),
                    ),
            );
            if let Some(cb) = &self.on_change {
                let cb = Rc::clone(cb);
                let l = label.clone();
                col = col.child(
                    div()
                        .id(format!("kit-radio-{}", i))
                        .role(Role::RadioButton)
                        .aria_label(l.clone())
                        .aria_selected(is_sel)
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cb)(i, cx))
                        .child(row.child(match self.id.as_ref() {
                            Some(rid) => StyledText::new(l)
                                .with_id(format!("{rid}-{i}-label")),
                            None => StyledText::new(l),
                        })),
                );
            } else {
                col = col.child(row.child(match self.id.as_ref() {
                    Some(rid) => StyledText::new(label).with_id(format!("{rid}-label")),
                    None => StyledText::new(label),
                }));
            }
        }
        let _ = self.id;
        col.into_any_element()
    }
}
