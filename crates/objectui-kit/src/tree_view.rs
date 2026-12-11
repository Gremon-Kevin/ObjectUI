//! TreeView widget — recursive node list（v0，扁平化）。
//!
//! v0 策略：**递归树状态由调用方 controller 持有**，控件只渲染当前展开后
//! 的扁平节点列表（`nodes` getter 返 `Vec<BridgeValue>`，每项为节点的
//! label `SharedString`）。点击行 i → `on_toggle(i)` 回调（controller 翻转
//! 该节点展开态 + 重算扁平列表）。这样控件无需 `BridgeValue::Object`
//! （deferred to Batch 8 类型擦除）即可工作。
//!
//! 渲染：Column of rows；每行 indent 由 `depth`（每项 BridgeValue::List
//! `[depth, label]`）决定。若 getter 返纯 String 列表则 depth=0。
//!
//! **deferred**：真递归 BridgeValue::Object 节点 + 控件内自管展开状态
//! （需类型擦除，Batch 8）。

use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};

pub struct TreeView {
    rows: Vec<TreeRow>,
    on_toggle: Option<Rc<dyn Fn(usize, &mut App) + 'static>>,
    id: Option<ElementId>,
    fg: Option<Hsla>,
    bg: Option<Hsla>,
}

/// 单个扁平化行（depth + label）。
pub struct TreeRow {
    pub depth: usize,
    pub label: SharedString,
    pub has_children: bool,
    pub expanded: bool,
}

impl TreeRow {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { depth: 0, label: label.into(), has_children: false, expanded: false }
    }
    pub fn depth(mut self, d: usize) -> Self {
        self.depth = d;
        self
    }
    pub fn has_children(mut self, h: bool) -> Self {
        self.has_children = h;
        self
    }
    pub fn expanded(mut self, e: bool) -> Self {
        self.expanded = e;
        self
    }
}

impl TreeView {
    pub fn new() -> Self {
        Self { rows: Vec::new(), on_toggle: None, id: None, fg: None, bg: None }
    }

    pub fn row(mut self, r: TreeRow) -> Self {
        self.rows.push(r);
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(usize, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.bg.get_or_insert(theme.color.bg);
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl Default for TreeView {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for TreeView {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let bg = self.bg.unwrap_or(gpui::hsla(0., 0., 0.95, 1.));
        let mut col = div()
            .flex()
            .flex_col()
            .id(self.id.unwrap_or_else(|| "kit-tree".into()))
            .role(Role::Tree)
            .aria_label("Tree");
        for (i, row) in self.rows.into_iter().enumerate() {
            let indent = px((row.depth as f32) * 16.);
            let label = row.label.clone();
            let expanded = row.expanded;
            // 展开箭头用内置 SVG 图标（不再渲染文字符号 ▾/▸）；无子节点用
            // 同宽占位保持缩进对齐。
            let arrow: AnyElement = if row.has_children {
                if row.expanded {
                    crate::builtin_icon(
                        "chevron-down",
                        include_bytes!("../assets/icons/chevron-down.svg"),
                        12.,
                    )
                } else {
                    crate::builtin_icon(
                        "chevron-right",
                        include_bytes!("../assets/icons/chevron-right.svg"),
                        12.,
                    )
                }
            } else {
                div().w(px(12.)).h(px(12.)).into_any_element()
            };
            let aria_label = SharedString::from(format!(
                "{} {}",
                if row.has_children { if expanded { "expanded" } else { "collapsed" } } else { "leaf" },
                label
            ));
            if let Some(cb) = &self.on_toggle {
                let cb = Rc::clone(cb);
                col = col.child(
                    div()
                        .id(format!("kit-tree-row-{}", i))
                        .role(Role::TreeItem)
                        .aria_label(aria_label.clone())
                        .aria_expanded(row.has_children && expanded)
                        .h(px(24.))
                        .pl(indent)
                        .pr(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .bg(bg)
                        .text_color(fg)
                        .cursor_pointer()
                        .on_click(move |_evt, _win, cx| (cb)(i, cx))
                        .child(arrow)
                        .child(StyledText::new(SharedString::from(label))),
                );
            } else {
                col = col.child(
                    div()
                        .id(format!("kit-tree-row-{}", i))
                        .role(Role::TreeItem)
                        .aria_label(aria_label.clone())
                        .aria_expanded(row.has_children && expanded)
                        .h(px(24.))
                        .pl(indent)
                        .pr(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .bg(bg)
                        .text_color(fg)
                        .child(arrow)
                        .child(StyledText::new(SharedString::from(label))),
                );
            }
        }
        col.into_any_element()
    }
}
