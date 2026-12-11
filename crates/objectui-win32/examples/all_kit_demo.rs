#![windows_subsystem = "windows"]

//! M7.3 全控件画廊 demo（interp 路径 + 主题系统）。
//! 覆盖所有控件 + 动画（@keyframes/transition）+ 标准交互系统
//! （kit_interactive hover/pressed + class 覆盖）+ Light/Dark 主题切换。
//! 运行：`cargo run -p objectui-win32 --example all_kit_demo`

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::{BridgeDispatch, BridgeObject, BridgeValue};
use objectui::dsl::Parser as DslParser;
use objectui_core as gpui;
use objectui_core::SharedString;
use gpui::{
    App, AppContext, Application, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, div,
};
use objectui_interp::{Interp, Reloader};
use objectui_theme::ThemeMode;
use objectui_win32::Win32Platform;

#[bridge]
pub struct GalleryController {
    pub on: bool,
    pub done: bool,
    pub volume: f32,
    pub seg: i64,
    pub dark_mode: bool,
}

#[bridge]
impl GalleryController {
    pub fn new() -> Self {
        Self { on: true, done: false, volume: 0.5, seg: 0, dark_mode: false }
    }

    #[property(get, set)]
    pub fn on(&self) -> bool {
        self.on
    }

    #[property(get, set)]
    pub fn done(&self) -> bool {
        self.done
    }

    #[property(get, set)]
    pub fn volume(&self) -> f32 {
        self.volume
    }

    #[property(get)]
    pub fn seg(&self) -> i64 {
        self.seg
    }

    #[property(get)]
    pub fn progress(&self) -> f32 {
        self.volume
    }

    #[property(get, set)]
    pub fn dark_mode(&self) -> bool {
        self.dark_mode
    }

    /// 当前模式标签（避免 `if/else` 结构切换触发 LiveTree replay OOB）。
    #[property(get)]
    pub fn mode_label(&self) -> gpui::SharedString {
        if self.dark_mode {
            gpui::SharedString::from("Dark mode")
        } else {
            gpui::SharedString::from("Light mode")
        }
    }

    #[invokable]
    pub fn set_seg(&mut self, i: i64, cx: &mut Context<Self>) {
        self.seg = i;
        cx.notify();
    }

    /// 切换 Light/Dark 主题（M7.3）。InterpRoot 读 dark_mode →
    /// `interp.set_theme_mode` → `theme.color.*` + 控件主题色同帧重渲染。
    #[invokable]
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.dark_mode = !self.dark_mode;
        cx.notify();
    }
}

struct InterpRoot {
    interp: Interp,
    reloader: Reloader,
    controller: Entity<GalleryController>,
    theme_watched: bool,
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
        let dark = self.controller.read(cx).dark_mode();
        self.interp.set_theme_mode(if dark { ThemeMode::Dark } else { ThemeMode::Light });
        if !self.theme_watched {
            let paths = self.interp.theme_paths().to_vec();
            if !paths.is_empty() {
                self.reloader.add_theme_watches(&paths);
            }
            self.theme_watched = true;
        }
        let root: gpui::AnyElement = self.interp.compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    let examples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let oui_path = examples_dir.join("all_kit_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(move |app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<GalleryController> = app.new(|_| GalleryController::new());
        let mut interp = Interp::new(
            doc,
            "AllKitView",
            objectui::bridge_handle(controller.clone()),
        );
        // .theme 文件相对路径据此解析（examples/ 下）。
        interp.set_base_dir(examples_dir.clone());
        let reloader = Reloader::new(oui_path);
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| InterpRoot {
                interp,
                reloader,
                controller,
                theme_watched: false,
            })
        })
        .expect("open window");
    });
}

fn _assert_bridge_traits<T: BridgeObject + BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<GalleryController>();
}

#[allow(dead_code)]
fn _unused_bv(_v: BridgeValue, _s: SharedString) {}
