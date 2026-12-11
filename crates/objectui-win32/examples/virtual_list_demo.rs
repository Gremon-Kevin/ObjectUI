#![windows_subsystem = "windows"]

//! VirtualList codegen demo —— 10k 行虚拟化列表（真虚拟化）。
//!
//! codegen 路径生成 `UniformList::new(count, |range, win, cx| ...)` 闭包，
//! prepaint 期只编译/layout/paint 可见 ~20 项。10k 项滚动流畅。
//!
//! 运行：`cargo run -p objectui-win32 --example virtual_list_demo`

use std::rc::Rc;

use objectui::dsl;
use objectui::{bridge, BridgeRef};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Entity, IntoElement, ParentElement,
    Render, Styled, Window, WindowOptions, black, div, white,
};
use objectui_win32::Win32Platform;

/// 单行数据。Clone 供 `.to_vec()` + 闭包内 `.clone()`。
#[derive(Clone)]
pub struct RowItem {
    pub label: String,
}

impl RowItem {
    pub fn label(&self) -> &str {
        &self.label
    }
}

#[bridge]
pub struct ListController {
    pub rows: Vec<RowItem>,
}

impl ListController {
    pub fn new() -> Self {
        let rows = (0..10_000)
            .map(|i| RowItem { label: format!("Row {i}") })
            .collect();
        Self { rows }
    }
    /// codegen `items = controller.rows` → `read(cx).rows()` 返回 `&[RowItem]`。
    pub fn rows(&self) -> &[RowItem] {
        &self.rows
    }
}

dsl!(include = "examples/virtual_list_view.oui", component = VirtualListView);

struct VirtualListApp {
    controller: Entity<ListController>,
}

impl Render for VirtualListApp {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .bg(black())
            .text_color(white())
            .child(VirtualListView(cx, BridgeRef::new(self.controller.clone())))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _metas = objectui::register_bridges();
        let controller: Entity<ListController> = app.new(|_| ListController::new());
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| VirtualListApp { controller: controller.clone() })
        })
        .expect("open window");
    });
}
