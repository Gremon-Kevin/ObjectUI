#![windows_subsystem = "windows"]

//! M6 收尾 interp non-scalar for-iter demo（Object 读路径类型擦除）。
//!
//! `for todo in controller.todos { Text { text = "{todo.text}" } }`
//! controller.todos() returns `Vec<TodoItem>` —— bridge 宏自动把
//! `Vec<非标量>` getter 包装成 `BridgeValue::List[Object]`，interp
//! `emit_member` 经 `obj.get_member("text")` 读取（无需手工 Map 序列化）。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_items_demo`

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

/// 非标量 for-iter 的元素类型。`#[bridge] struct` 生成 `BridgeObject` impl；
/// `#[bridge] impl` 块的 `#[property(get)]` 方法进入 `BridgeRead::get_member`
/// 分派（Batch 2：classify_ret_ty 把 i32/SharedString/bool 标为 Scalar）。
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
    pub todos: Vec<TodoItem>,
}

#[bridge]
impl ItemsController {
    pub fn new() -> Self {
        Self {
            total: 3,
            todos: vec![
                TodoItem { id: 1, text: SharedString::from("buy milk"), done: false },
                TodoItem { id: 2, text: SharedString::from("walk dog"), done: true },
                TodoItem { id: 3, text: SharedString::from("code"), done: false },
            ],
        }
    }

    #[property(get)]
    pub fn total(&self) -> i32 {
        self.total
    }

    /// 返回 `Vec<TodoItem>` —— bridge 宏按 `classify_ret_ty` 标为
    /// `ObjectList`，`get_member` 包装成 `List[Object]`，interp for-iter
    /// 解包成多个 `BridgeValue::Object`，`todo.text` 经读路径 trait object
    /// 的 `get_member("text")` 读取。
    #[property(get)]
    pub fn todos(&self) -> Vec<TodoItem> {
        self.todos.clone()
    }

    #[invokable]
    pub fn add(&mut self, cx: &mut Context<Self>) {
        self.total += 1;
        cx.notify();
    }

    /// 切换指定 id 的 todo 完成状态。`on-change = => controller.toggle_done(todo.id)`
    /// 的回调 args 引用 for-iter 变量 `todo`（build_callback_closure 捕获 locals
    /// 快照），`todo.id` 经 `emit_member` → `obj.get_member("id")` → I32 传入。
    #[invokable]
    pub fn toggle_done(&mut self, id: i32, cx: &mut Context<Self>) {
        if let Some(t) = self.todos.iter_mut().find(|t| t.id == id) {
            t.done = !t.done;
        }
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
        .join("interp_items_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ItemsController> = app.new(|_| ItemsController::new());
        let interp = Interp::new(doc, "ItemsView", objectui::bridge_handle(controller));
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
