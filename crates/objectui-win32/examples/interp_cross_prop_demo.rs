#![windows_subsystem = "windows"]

//! M6 收尾 Batch 3 interp 跨 prop 只读组件调用 demo。
//!
//! `ItemRow { prop = todo }` 把 for-iter 变量（TodoItem Object）经
//! `controller_stack` 传给子组件 render；子组件 `controller.done` /
//! `controller.text` 经 `emit_controller_member` 读栈顶 Object。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_cross_prop_demo`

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
use objectui_core::SharedString;
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

/// 非标量元素类型（与 interp_items_demo 同款）。`#[bridge] struct` 生成
/// `BridgeObject`；`#[bridge] impl` 块的 getter 进 `BridgeRead::get_member`。
#[derive(Clone)]
#[bridge]
pub struct TodoItem {
    pub id: i32,
    pub text: SharedString,
    pub done: bool,
}

#[bridge]
impl TodoItem {
    #[property(get)]
    pub fn id(&self) -> i32 { self.id }
    #[property(get)]
    pub fn text(&self) -> SharedString { self.text.clone() }
    #[property(get)]
    pub fn done(&self) -> bool { self.done }
}

#[bridge]
pub struct ItemsController {
    pub total: i32,
    pub toggled_id: i32,
}

#[bridge]
impl ItemsController {
    pub fn new() -> Self {
        Self { total: 3, toggled_id: 0 }
    }

    #[property(get)]
    pub fn total(&self) -> i32 {
        self.total
    }

    /// 最近被 toggle 的 todo id（验证跨 prop 写：回调 args 引用 for-iter
    /// 变量 `todo.id`，经 root invoke 传入此方法）。
    #[property(get)]
    pub fn toggled_id(&self) -> i32 {
        self.toggled_id
    }

    /// 返回 `Vec<TodoItem>` → `BridgeValue::List[Object]`，for-iter 解包
    /// 成多个 Object；`ItemRow { prop = todo }` 把每个 Object push 到
    /// controller_stack 供子组件读。
    #[property(get)]
    pub fn todos(&self) -> Vec<TodoItem> {
        vec![
            TodoItem { id: 1, text: SharedString::from("buy milk"), done: false },
            TodoItem { id: 2, text: SharedString::from("walk dog"), done: true },
            TodoItem { id: 3, text: SharedString::from("code"), done: false },
        ]
    }

    #[invokable]
    pub fn add(&mut self, cx: &mut Context<Self>) {
        self.total += 1;
        cx.notify();
    }

    /// 跨 prop 写验证（Part 1）：父 for-iter body 内 Button
    /// `on-click = => controller.toggle_done(todo.id)`——回调 args 求值时
    /// `todo` 从 build_callback_closure 捕获的 locals 快照解析，
    /// `todo.id` 经 emit_member → obj.get_member("id") → I32。
    #[invokable]
    pub fn toggle_done(&mut self, id: i32, cx: &mut Context<Self>) {
        self.toggled_id = id;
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
        .join("interp_cross_prop_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ItemsController> = app.new(|_| ItemsController::new());
        let interp = Interp::new(doc, "CrossPropView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<ItemsController>();
    _assert_bridge_traits::<TodoItem>();
}
