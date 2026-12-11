#![windows_subsystem = "windows"]

//! M6.2 interp slot + `=> { block }` 多语句回调 demo（运行时解释器路径）。
//!
//! 链路：`Card` 组件声明 `slot children`；`InterpView` 调用 `Card { Text; Button }`
//! 注入默认 slot 子节点（interp 经 `slot_stack` 传递）。Button 的
//! `on-click = => { controller.bump(); controller.bump() }` 经 `run_callback_block`
//! 执行两语句块（method-call → `invoke`）。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_slot_demo`
//! 验收：
//!   a. "bump x2" 按钮每次点击 count +2；"bump x1" 每次 +1
//!   b. 改 interp_slot_view.oui 保存 → UI 变化，count 保留

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui::{BridgeDispatch, BridgeObject};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

/// slot/callback 业务对象。`count` 经 get_member 读；`bump` 经 invoke 调。
#[bridge]
pub struct SlotController {
    pub count: i32,
}

#[bridge]
impl SlotController {
    pub fn new() -> Self {
        Self { count: 0 }
    }

    /// `#[property(get)]` → interp `controller.count` 经 `get_member`（i32）。
    #[property(get)]
    pub fn count(&self) -> i32 {
        self.count
    }

    /// `#[invokable]` → interp `=> controller.bump()` 经 `invoke`。
    #[invokable]
    pub fn bump(&mut self, cx: &mut Context<Self>) {
        self.count += 1;
        cx.notify();
    }
}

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
        if let Some(new_doc) = self.reloader.take_pending() {
            self.interp.swap_doc(new_doc);
            cx.notify();
        }
        let root: gpui::AnyElement = self.interp.compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    let oui_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("interp_slot_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<SlotController> = app.new(|_| SlotController::new());
        let interp = Interp::new(doc, "InterpView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<SlotController>();
}
