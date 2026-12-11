#![windows_subsystem = "windows"]

//! FLIP 重排动画 demo（keyed for + `animate` 子句）。
//!
//! 验证 `for ... key = it.id animate`：点 reverse / rotate / sort 按钮
//! 重排列表时，条目不再瞬时跳变，而是从旧槽位平滑滑到新槽位。
//!
//! 原理（`objectui_core::Flip`）：元素在 prepaint 期比对自己上一帧的
//! bounds，把差量作为补偿位移压进 offset stack（ScrollView 同一套位移
//! 通道），并随时间衰减到 0——First-Last-Invert-Play。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_reorder_demo`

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

#[derive(Clone)]
#[bridge]
pub struct ScoreItem {
    pub id: i32,
    pub text: SharedString,
    pub score: i32,
}

#[bridge]
impl ScoreItem {
    #[property(get)]
    pub fn id(&self) -> i32 { self.id }
    #[property(get)]
    pub fn text(&self) -> SharedString { self.text.clone() }
    #[property(get)]
    pub fn score(&self) -> i32 { self.score }
}

#[bridge]
pub struct ReorderController {
    pub items: Vec<ScoreItem>,
}

#[bridge]
impl ReorderController {
    pub fn new() -> Self {
        Self {
            items: vec![
                ScoreItem { id: 1, text: SharedString::from("alpha"), score: 72 },
                ScoreItem { id: 2, text: SharedString::from("bravo"), score: 15 },
                ScoreItem { id: 3, text: SharedString::from("charlie"), score: 93 },
                ScoreItem { id: 4, text: SharedString::from("delta"), score: 40 },
                ScoreItem { id: 5, text: SharedString::from("echo"), score: 61 },
            ],
        }
    }

    #[property(get)]
    pub fn items(&self) -> Vec<ScoreItem> {
        self.items.clone()
    }

    /// 逆序——最大位移的重排，FLIP 效果最直观。
    #[invokable]
    pub fn reverse(&mut self, cx: &mut Context<Self>) {
        self.items.reverse();
        cx.notify();
    }

    /// 头挪到尾——所有项都滑一格。
    #[invokable]
    pub fn rotate(&mut self, cx: &mut Context<Self>) {
        if !self.items.is_empty() {
            let first = self.items.remove(0);
            self.items.push(first);
        }
        cx.notify();
    }

    /// 按分数排序——每个项滑到各自的新槽位。
    #[invokable]
    pub fn sort_by_score(&mut self, cx: &mut Context<Self>) {
        self.items.sort_by_key(|it| -it.score);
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
        .join("interp_reorder_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ReorderController> = app.new(|_| ReorderController::new());
        let interp = Interp::new(doc, "ReorderView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<ReorderController>();
    _assert_bridge_traits::<ScoreItem>();
}
