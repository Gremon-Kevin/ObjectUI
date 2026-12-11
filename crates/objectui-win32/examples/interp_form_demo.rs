#![windows_subsystem = "windows"]

//! M6.0 interp `<=>` 双向绑定 demo —— Checkbox/Slider/TextField + 热重载。
//!
//! 链路：`#[bridge]` impl 用 `#[property(get, set)]` 让 bridge 宏生成
//! `set_member` 真分派（按 ret_ty 选 BridgeValue 访问器）。interp
//! `compile_kit_control` 把 `Checkbox.checked <=> controller.flag` 的写半
//! 装进 `on_change` 闭包，闭包调 `set_member(field, BridgeValue::Bool(v))`。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_form_demo`
//! 验收：
//!   a. 点 Checkbox → controller.flag 翻转，两个 "flag:"/"mirror:" Text 同帧变
//!   b. 点 Slider → controller.volume 变，"volume:" Text 同帧变
//!   c. 改 interp_form_view.oui（如加 Text { text = "live!" }），保存
//!   d. UI 立即变，flag/volume 状态保留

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

/// 表单业务对象。`#[property(get, set)]` 让 bridge 宏生成
/// `set_member` 真分派（M6.0：bool/f32/SharedString 标量类型）。
#[bridge]
pub struct FormController {
    pub flag: bool,
    pub volume: f32,
    pub draft: SharedString,
}

#[bridge]
impl FormController {
    pub fn new() -> Self {
        Self {
            flag: false,
            volume: 0.3,
            draft: SharedString::from("hello"),
        }
    }

    /// `#[property(get, set)]` → get_member 读 + set_member 写（bool）。
    /// interp `Checkbox { checked <=> controller.flag }` 经
    /// `set_member("flag", BridgeValue::Bool(v))` → `self.set_flag(v, cx)`。
    #[property(get, set)]
    pub fn flag(&self) -> bool {
        self.flag
    }

    /// f32 同款。interp `Slider { value <=> controller.volume }`。
    #[property(get, set)]
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// SharedString 只读（TextField `<=>` deferred 需可编辑 TextInput）。
    /// interp `TextField { value = "draft: {controller.draft}" }` 走 get_member。
    #[property(get)]
    pub fn draft(&self) -> SharedString {
        self.draft.clone()
    }

    /// `#[invokable]` → invoke 分派。interp `=> controller.reset()`。
    #[invokable]
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.flag = false;
        self.volume = 0.3;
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
        .join("interp_form_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<FormController> = app.new(|_| FormController::new());
        let interp = Interp::new(doc, "InterpView", objectui::bridge_handle(controller));
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot { interp, reloader })
        })
        .expect("open window");
    });
}

// 静态断言：FormController impl 了 interp 需要的两个 trait（编译期检查）。
fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<FormController>();
}
