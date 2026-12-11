#![windows_subsystem = "windows"]

//! M7.3 主题系统验收 demo（interp 路径）。
//!
//! 链路：`import "themes/default.theme"` → interp 加载 .theme 文件 →
//! `resolve_theme()` 构建 Theme → compile_<control> 应用 `.themed()` +
//! control_styles 覆盖。Light/Dark 切换经 controller.toggle() →
//! InterpRoot 读 controller.dark_mode → `interp.set_theme_mode` →
//! `theme.color.*` + 控件主题色同帧重渲染。
//!
//! 运行：`cargo run -p objectui-win32 --example interp_theme_demo`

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
use objectui_theme::ThemeMode;
use objectui_win32::Win32Platform;

#[bridge]
pub struct ThemeController {
    pub dark_mode: bool,
    pub flagged: bool,
    pub volume: f32,
}

#[bridge]
impl ThemeController {
    pub fn new() -> Self {
        Self { dark_mode: false, flagged: false, volume: 0.5 }
    }

    #[property(get, set)]
    pub fn dark_mode(&self) -> bool {
        self.dark_mode
    }

    #[property(get, set)]
    pub fn flagged(&self) -> bool {
        self.flagged
    }

    #[property(get, set)]
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// 切换 Light/Dark。由 .oui Button on-click 调用。
    #[invokable]
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.dark_mode = !self.dark_mode;
        cx.notify();
    }
}

struct InterpRoot {
    interp: Interp,
    reloader: Reloader,
    controller: Entity<ThemeController>,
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
        // 读 controller.dark_mode → 同步 interp 主题模式（每帧）。
        let dark = self.controller.read(cx).dark_mode();
        self.interp.set_theme_mode(if dark { ThemeMode::Dark } else { ThemeMode::Light });
        // 首帧后把 interp 解析出的 .theme 路径交给 Reloader 监视。
        if !self.theme_watched {
            let paths = self.interp.theme_paths().to_vec();
            if !paths.is_empty() {
                self.reloader.add_theme_watches(&paths);
            }
            // 标记已监视（即便无 .theme 也只跑一次）。
            self.theme_watched = true;
        }
        let root: gpui::AnyElement = self.interp.compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    let examples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let oui_path = examples_dir.join("interp_theme_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(move |app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<ThemeController> = app.new(|_| ThemeController::new());
        let mut interp = Interp::new(doc, "ThemeDemoView", objectui::bridge_handle(controller.clone()));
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
    _assert_bridge_traits::<ThemeController>();
}
