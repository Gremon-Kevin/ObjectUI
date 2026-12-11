#![windows_subsystem = "windows"]

//! M6.3 interp 全 kit 控件 demo（运行时解释器路径，对齐 codegen kit_demo）。
//!
//! 复用 `kit_view.oui`（codegen 路径同款 DSL），用 interp `Interp::<KitController>`
//! 编译渲染。验证 interp 路径支持：Checkbox/Slider `<=>` + `=> {block}` 回调 +
//! slot（TodoRow）+ ProgressBar/ScrollView/Tooltip/Menu/MenuItem 全 kit 控件。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_kit_demo`

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui::{BridgeDispatch, BridgeObject, BridgeValue};
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_core::SharedString;
use objectui_interp::{Interp, Reloader};
use objectui_win32::Win32Platform;

/// kit demo 业务对象。`#[property(get, set)]` 让 `<=>` 写半经 set_member；
/// `counts()` 返回 `Vec<BridgeValue>` 供 interp for-iter（i32 列表）。
#[bridge]
pub struct KitController {
    pub count: i32,
    pub done: bool,
    pub volume: f32,
    pub name: SharedString,
    pub counts: Vec<i32>,
}

#[bridge]
impl KitController {
    pub fn new() -> Self {
        Self {
            count: 0,
            done: false,
            volume: 0.5,
            name: SharedString::from("hello"),
            counts: vec![1, 2, 3, 4, 5],
        }
    }

    #[property(get)]
    pub fn count(&self) -> i32 {
        self.count
    }

    /// `<=>` 写半：Checkbox.checked <=> controller.done（bool）。
    #[property(get, set)]
    pub fn done(&self) -> bool {
        self.done
    }

    /// `<=>` 写半：Slider.value <=> controller.volume（f32）。
    #[property(get, set)]
    pub fn volume(&self) -> f32 {
        self.volume
    }

    #[property(get)]
    pub fn name(&self) -> SharedString {
        self.name.clone()
    }

    /// interp for-iter：`for i in controller.counts` 经 get_member 返
    /// `BridgeValue::List`（i32 项）。
    #[property(get)]
    pub fn counts(&self) -> Vec<BridgeValue> {
        self.counts.iter().map(|&n| BridgeValue::from(n)).collect()
    }

    #[property(get)]
    pub fn progress(&self) -> f32 {
        (self.count as f32).clamp(0., 10.) / 10.0
    }

    /// `=> controller.bump()` / `=> { controller.bump(); controller.bump() }`。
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
        .join("kit_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<KitController> = app.new(|_| KitController::new());
        let interp = Interp::new(doc, "KitView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<KitController>();
}
