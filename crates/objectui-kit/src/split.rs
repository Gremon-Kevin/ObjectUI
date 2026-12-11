//! Split widget — draggable two-pane divider（v0）。
//!
//! `Split::new()` builder：`.first(child)` / `.second(child)` /
//! `.ratio(f32)`（0..1，OneWay 读，第一 pane 占比） / `.on_resize(Fn(f32, &mut App))`
//! （拖动结束/中更新 ratio）。v0 仅 Horizontal（左/右）；Vertical deferred。
//!
//! 实现：相对容器，第一 pane `w(relative(ratio))`，分隔条 4px 宽 on_drag，
//! 第二 pane flex_1。容器 `on_drag_move::<SplitDrag>` 据鼠标 x 相对容器宽度
//! 算新 ratio → `on_resize(new_ratio, cx)`（controller 更新 + notify）。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, AppContext, Div, ElementId, Empty, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, div, px, relative,
};

/// 拖动载荷类型（on_drag_move 泛型分派键）。
pub struct SplitDrag;

/// 分隔方向（v0 仅 Horizontal）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SplitDirection {
    #[default]
    Horizontal,
    Vertical,
}

pub struct Split {
    first: Option<AnyElement>,
    second: Option<AnyElement>,
    ratio: f32,
    on_resize: Option<Rc<dyn Fn(f32, &mut App) + 'static>>,
    id: Option<ElementId>,
    direction: SplitDirection,
    divider_color: Option<Hsla>,
}

impl Split {
    pub fn new() -> Self {
        Self {
            first: None,
            second: None,
            ratio: 0.5,
            on_resize: None,
            id: None,
            direction: SplitDirection::Horizontal,
            divider_color: None,
        }
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.divider_color.get_or_insert(theme.color.border);
        self
    }

    pub fn first(mut self, c: impl IntoElement) -> Self {
        self.first = Some(c.into_any_element());
        self
    }

    pub fn second(mut self, c: impl IntoElement) -> Self {
        self.second = Some(c.into_any_element());
        self
    }

    /// 便捷：first pane 多子节点（codegen `first { ... }` 块）。
    pub fn children_first(mut self, ch: Vec<AnyElement>) -> Self {
        self.first = Some(div().children(ch).into_any_element());
        self
    }

    /// 便捷：second pane 多子节点（codegen `second { ... }` 块）。
    pub fn children_second(mut self, ch: Vec<AnyElement>) -> Self {
        self.second = Some(div().children(ch).into_any_element());
        self
    }

    pub fn ratio(mut self, r: f32) -> Self {
        self.ratio = r.clamp(0., 1.);
        self
    }

    pub fn on_resize(mut self, f: impl Fn(f32, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn direction(mut self, d: SplitDirection) -> Self {
        self.direction = d;
        self
    }
}

impl Default for Split {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Split {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let ratio = self.ratio;
        let first = self.first.unwrap_or_else(|| div().into_any_element());
        let second = self.second.unwrap_or_else(|| div().into_any_element());
        let on_resize = self.on_resize.clone();
        let id = self.id.unwrap_or_else(|| "kit-split".into());

        // 分隔条：可拖动（on_drag 启动 SplitDrag 载荷）。
        let divider = div()
            .id("kit-split-handle")
            .role(Role::Splitter)
            .aria_label("Split divider")
            .aria_numeric_value(ratio as f64)
            .aria_min_numeric_value(0.0)
            .aria_max_numeric_value(1.0)
            .w(px(4.))
            .h_full()
            .bg(self.divider_color.unwrap_or(gpui::hsla(0., 0., 0.7, 1.)))
            .cursor_col_resize()
            .on_drag(
                SplitDrag,
                move |_v: &SplitDrag, _offset, _win, cx: &mut App| {
                    cx.new(|_| Empty)
                },
            );

        // 容器：relative + flex_row；on_drag_move 据鼠标 x 算新 ratio。
        let container = div()
            .id(id)
            .relative()
            .flex()
            .flex_row()
            .on_drag_move::<SplitDrag>(move |evt, _win, cx| {
                if let Some(cb) = &on_resize {
                    let bounds = evt.bounds;
                    let pos = evt.event.position;
                    let width = bounds.size.width.as_f32();
                    if width > 0. {
                        let new_ratio = ((pos.x.as_f32() - bounds.origin.x.as_f32()) / width)
                            .max(0.)
                            .min(1.) as f32;
                        (cb)(new_ratio, cx);
                    }
                }
            })
            .child(
                div()
                    .h_full()
                    .w(relative(ratio))
                    .overflow_hidden()
                    .child(first),
            )
            .child(divider)
            .child(
                div()
                    .h_full()
                    .flex_1()
                    .overflow_hidden()
                    .child(second),
            );
        let _ = self.direction; // v0 Horizontal only
        container.into_any_element()
    }
}
