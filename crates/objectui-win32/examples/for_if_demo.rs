#![windows_subsystem = "windows"]

//! M4.1 深化 demo —— for / if-else / let / 表达式求值 codegen 验收。
//!
//! 链路：`.oui`（`oui::dsl!` 编译期 codegen）→ 生成的 `ForIfView` 读
//! `controller.read(cx).items()`（for 循环）+ `controller.show_all()`（if 条件）
//! + 局部 `let summary = controller.show_all ? "all" : "filtered"`（三元）。
//! 点击 toggle 触发 `controller.toggle()` → `cx.notify()` → 重渲染，列表/
//! 条件文本随之变化。
//!
//! 运行：`cargo run -p objectui-win32 --example for_if_demo`

use std::rc::Rc;

use objectui::dsl;
use objectui::{bridge, AppBridgeExt, BridgeRef};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement,
    Render, Styled, Window, WindowOptions, black, div, white,
};
use objectui_win32::Win32Platform;

/// 单个 todo 项。`text()` getter 供 DSL `{item.text}` codegen 调用。
pub struct TodoItem {
    pub text: String,
}

impl TodoItem {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_string() }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// todo 列表业务对象（bridge）。`#[bridge]` 生成 `BridgeObject` impl +
/// `inventory` 静态注册。M4.1：成员表为空，getter/invokable 由手写 impl 提供。
#[bridge]
pub struct TodoController {
    pub items: Vec<TodoItem>,
    pub show_all: bool,
}

impl TodoController {
    pub fn new() -> Self {
        Self {
            items: vec![
                TodoItem::new("Buy milk"),
                TodoItem::new("Walk dog"),
                TodoItem::new("Write code"),
            ],
            show_all: true,
        }
    }
    /// getter（DSL `for item in controller.items` 经 codegen 调
    /// `read(cx).items()` 返回 `&[TodoItem]`，for 循环逐项 `&TodoItem`）。
    pub fn items(&self) -> &[TodoItem] {
        &self.items
    }
    /// getter（DSL `if controller.show_all { ... }` 经 codegen 调
    /// `read(cx).show_all()` 返回 `bool`）。
    pub fn show_all(&self) -> bool {
        self.show_all
    }
    /// invokable（DSL `=> controller.toggle()` 经 codegen 调
    /// `update(cx, |c, cx| c.toggle(cx))`）。切换 show_all → `cx.notify()`
    /// 触发响应式重渲染，演示条件块切换。
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.show_all = !self.show_all;
        cx.notify();
    }
}

/// 由 `for_if_view.oui` codegen 生成的 view 函数：
/// `pub fn ForIfView(cx: &mut App, controller: BridgeRef<TodoController>) -> Div`
dsl!(include = "examples/for_if_view.oui", component = ForIfView);

struct ForIfApp {
    controller: Entity<TodoController>,
}

impl Render for ForIfApp {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        // codegen 生成的 ForIfView 不设背景/文字色（属 kit/theme 职责，
        // deferred）。这里包一层 chrome 让内容可见：黑底白字 + 满屏。
        div()
            .size_full()
            .bg(black())
            .text_color(white())
            .child(ForIfView(cx, BridgeRef::new(self.controller.clone())))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _metas = objectui::register_bridges();
        let controller: Entity<TodoController> = app.new(|_| TodoController::new());
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| ForIfApp { controller: controller.clone() })
        })
        .expect("open window");
    });
}
