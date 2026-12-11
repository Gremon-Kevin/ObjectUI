#![windows_subsystem = "windows"]

//! VirtualList interp demo —— 真虚拟化（uniform_list，O(visible)）。
//!
//! `Interp::into_shared()` 包裹自身进 `Rc<RefCell<Interp>>`，设 `self_ref`
//! 弱指针。`compile_virtual_list` upgrade 得 `Rc`，克隆进 `uniform_list`
//! 闭包 → prepaint 期 `borrow_mut()` 懒编译可见项。10k 项不卡（只编译可见 ~20 项）。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_virtual_list_demo`

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui::{BridgeDispatch, BridgeObject};
use objectui_core as gpui;
use objectui_core::SharedString;
use gpui::{
    App, AppContext, Application, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

/// 列表项。`#[bridge] struct` 生成 `BridgeObject` impl；`#[property(get)]`
/// 方法进入 `BridgeRead::get_member` 分派。interp `item.label` 经读路径
/// trait object 的 `get_member("label")` 读取。
#[derive(Clone)]
#[bridge]
pub struct RowItem {
    pub label: SharedString,
}

#[bridge]
impl RowItem {
    #[property(get)]
    pub fn label(&self) -> SharedString {
        self.label.clone()
    }
}

#[bridge]
pub struct ListController {
    pub rows: Vec<RowItem>,
}

#[bridge]
impl ListController {
    pub fn new() -> Self {
        // 10k 项——真虚拟化（uniform_list）只编译可见 ~20 项，不卡。
        let rows = (0..10_000)
            .map(|i| RowItem { label: SharedString::from(format!("Row {i}")) })
            .collect();
        Self { rows }
    }

    /// `items = controller.rows` → interp `get_member("rows")` 返
    /// `BridgeValue::List[Object]`，`into_iter_items` 解包成多个
    /// `BridgeValue::Object`，`item.label` 经 `obj.get_member("label")` 读。
    #[property(get)]
    pub fn rows(&self) -> Vec<RowItem> {
        self.rows.clone()
    }
}

struct InterpRoot {
    interp: Rc<RefCell<Interp>>,
    reloader: Reloader,
}

impl Render for InterpRoot {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        if let Some(new_doc) = self.reloader.take_pending() {
            self.interp.borrow_mut().swap_doc(new_doc);
            cx.notify();
        }
        // borrow_mut 在 compile_root 返回后释放（RefMut 在分号处 drop）。
        // uniform_list 闭包在 prepaint 期调 borrow_mut——无活跃 borrow → 安全。
        let root: gpui::AnyElement = self.interp.borrow_mut().compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    let oui_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("virtual_list_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ListController> = app.new(|_| ListController::new());
        // into_shared: 包裹 Interp 进 Rc<RefCell<Interp>> + 设 self_ref 弱指针。
        // → compile_virtual_list 走 uniform_list 真虚拟化路径。
        let interp = Interp::new(doc, "VirtualListView", objectui::bridge_handle(controller))
            .into_shared();
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<ListController>();
    _assert_bridge_traits::<RowItem>();
}
