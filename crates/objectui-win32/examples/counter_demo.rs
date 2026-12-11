#![windows_subsystem = "windows"]

//! M3.0 counter demo —— bridge + DSL codegen + 响应式全链路验收。
//!
//! 链路：`.oui`（`oui::dsl!` 编译期 codegen）→ 生成的 `CounterView` 读
//! `controller.read(cx).count()`（建立 entity 追踪）→ 点击按钮触发
//! `controller.update(cx, |c, cx| c.increment(cx))` → setter 调
//! `cx.notify()` → gpui `WindowInvalidator` 自动 invalidate 关联窗口
//! → 重渲染（§3.10 codegen 路径，无需 interp 的 BridgeRegistry）。
//!
//! 运行：`cargo run -p objectui-win32 --example counter_demo`

use std::rc::Rc;

use objectui::dsl;
use objectui::{bridge, AppBridgeExt, BridgeRef};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, StyledText, Window, WindowOptions, black, div, px, white,
};
use objectui_win32::Win32Platform;

/// 计数器业务对象（bridge）。`#[bridge]` 生成 `BridgeObject` impl +
/// `inventory` 静态注册。M3.0：成员表为空，getter/setter/invokable 都由
/// 手写 impl 提供（codegen 直接调 `c.increment(cx)` 等）。
#[bridge]
pub struct CounterController {
    pub count: i32,
}

impl CounterController {
    pub fn new() -> Self {
        Self { count: 0 }
    }
    /// getter（DSL `{controller.count}` 经 codegen 调 `read(cx).count()`）。
    pub fn count(&self) -> i32 {
        self.count
    }
    /// invokable（DSL `=> controller.increment()` 经 codegen 调
    /// `update(cx, |c, cx| c.increment(cx))`）。内部调 `cx.notify()`
    /// 触发响应式重渲染。
    pub fn increment(&mut self, cx: &mut Context<Self>) {
        self.count += 1;
        cx.notify();
    }
    pub fn decrement(&mut self, cx: &mut Context<Self>) {
        self.count -= 1;
        cx.notify();
    }
}

/// 由 `counter_view.oui` codegen 生成的 view 函数：
/// `pub fn CounterView(cx: &mut App, controller: BridgeRef<CounterController>) -> Div`
dsl!(include = "examples/counter_view.oui", component = CounterView);

struct CounterApp {
    controller: Entity<CounterController>,
}

impl Render for CounterApp {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        // codegen 生成的 CounterView 不设背景/文字色（属 kit/theme 职责，
        // deferred）。这里包一层 chrome 让内容可见：黑底白字 + 满屏。
        div()
            .size_full()
            .bg(black())
            .text_color(white())
            .child(CounterView(cx, BridgeRef::new(self.controller.clone())))
    }
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        // 启动期收集所有 `#[bridge]` 注册（M3.0 仅日志，counter 不依赖 registry）。
        let _metas = objectui::register_bridges();
        let controller: Entity<CounterController> = app.new(|_| CounterController::new());
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| CounterApp { controller: controller.clone() })
        })
        .expect("open window");
    });
}
