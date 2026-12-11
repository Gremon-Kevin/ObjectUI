#![windows_subsystem = "windows"]

//! M5 interp + hot-reload demo —— 运行时解释器 + `.oui` 文件监听验收。
//!
//! 链路：启动时 `parse_strict(interp_view.oui)` → `Interp::<CounterController>::new`
//! → 每次 render `interp.compile_root_or_placeholder(cx)` 把 AST 求值成 element tree。
//! `Reloader` 后台监听 `.oui` 改动 → 重新 parse 塞 pending → 主线程
//! render 取出 → `interp.swap_doc(new_doc)` + `cx.notify()` → 用新 AST
//! 重新编译。`prop: Entity<CounterController>` 跨 swap 不动 → counter
//! 值不丢。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_demo`
//! 验收：启动后点 + 几次（Counter 涨到 N），用编辑器改
//! `examples/interp_view.oui`（如把 `"Counter: "` 改成 `"Count: "`），
//! 保存 → UI 立即变（看到 `Count: N`），N 不丢；再点 + 继续 N+1。

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui::{BridgeDispatch, BridgeObject};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render,
    Styled, Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

/// 计数器业务对象。`#[bridge] struct` 生成 `BridgeObject` impl；
/// `#[bridge] impl` 块生成 `BridgeDispatch` impl（get_member for `count`，
/// invoke for `increment`/`decrement`）。
#[bridge]
pub struct CounterController {
    pub count: i64,
}

#[bridge]
impl CounterController {
    pub fn new() -> Self {
        Self { count: 0 }
    }

    /// `#[property(get)]` → `BridgeDispatch::get_member("count")` 分派到
    /// `Some(BridgeValue::from(self.count()))`。interp 的
    /// `{controller.count}` 经 `eval_expr` → `prop.read(cx).get_member("count")`。
    #[property(get)]
    pub fn count(&self) -> i64 {
        self.count
    }

    /// `#[invokable]` → `BridgeDispatch::invoke("increment")` 分派到
    /// `self.increment(cx)`。interp 的 `=> controller.increment()` 经
    /// `prop.update(cx, |t, cx| t.invoke("increment", &[], cx))`。
    #[invokable]
    pub fn increment(&mut self, cx: &mut Context<Self>) {
        self.count += 1;
        cx.notify();
    }

    #[invokable]
    pub fn decrement(&mut self, cx: &mut Context<Self>) {
        self.count -= 1;
        cx.notify();
    }
}

/// 窗口 root：持 interp + reloader。render 时先 poll reloader 的 pending
/// AST，若有则 swap + notify，再 compile_root。
struct InterpRoot {
    interp: Interp,
    reloader: Reloader,
}

impl Render for InterpRoot {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        // 后台 watcher 塞的 pending AST 取出 → 整 AST 替换。
        if let Some(new_doc) = self.reloader.take_pending() {
            self.interp.swap_doc(new_doc);
            cx.notify();
        }
        // compile_root 返回 AnyElement；外层包 chrome（黑底白字已在 .oui
        // 里设，这里加 size_full + 防御性 bg）。
        let root: gpui::AnyElement = self.interp.compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    // 用 CARGO_MANIFEST_DIR 解析 `.oui` 绝对路径——`cargo run` 的工作目录
    // 是调用方所在（workspace 根），不是 crate 根，相对路径会找不到。
    let oui_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("interp_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<CounterController> = app.new(|_| CounterController::new());
        let interp = Interp::new(doc, "InterpView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

// 静态断言：CounterController impl 了 interp 需要的两个 trait（编译期检查）。
fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<CounterController>();
}
