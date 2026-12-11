#![windows_subsystem = "windows"]

//! 极简画廊 demo：Rust 控制器 + .oui DSL 声明式视图。
//!
//! 架构一句话讲清：
//!   - `gallery_view.oui` 声明"界面长什么样"（控件树 + 绑定）；
//!   - 本文件的 `GalleryController` 持有全部**状态**和**行为**；
//!   - `#[bridge]` 宏把 Rust 结构体暴露给 DSL：`#[property]` 字段/方法
//!     供 `.oui` 读写（如 `checked <=> controller.dark_mode`），
//!     `#[invokable]` 方法供 `.oui` 调用（如 `on-click = => controller.toggle()`）。
//!   - `InterpRoot` 只是"把 .oui 编译成控件树再塞进窗口"的管道。
//!
//! 运行：`cargo run -p objectui-win32 --example gallery_demo`

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use objectui::bridge;
use objectui::dsl::Parser as DslParser;
use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, Bounds, Context, Entity, IntoElement, ParentElement, Point,
    Render, Size, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions, div, px,
};
use objectui_interp::{Interp, Reloader};
use objectui_theme::ThemeMode;
use objectui_win32::Win32Platform;

// ── 状态 + 行为（.oui 里所有绑定都指向这里）──

#[bridge]
pub struct GalleryController {
    /// 开关 1（Switch 绑定）
    pub on: bool,
    /// 勾选（Checkbox 绑定）
    pub done: bool,
    /// 滑杆值 0..1（Slider 双向绑定）
    pub volume: f32,
    /// 亮 / 暗主题
    pub dark_mode: bool,
    /// 下拉菜单是否展开（DropdownButton open + on-toggle）
    pub menu_open: bool,
    /// 进度条 0..1（ProgressBar 单向绑定）
    pub progress: f32,
    /// 对话框是否打开（Dialog open + on-close）
    pub dialog_open: bool,
    /// 抽屉是否打开（Drawer open + on-close）
    pub drawer_open: bool,
    /// 下拉选择框是否展开（ComboBox open + on-close）
    pub combo_open: bool,
    /// 悬浮按钮组是否展开（SpeedDial open + on-toggle）
    pub speed_open: bool,
    /// 分段选择当前索引（SegmentedControl on-change）
    pub seg: i64,
    /// 文本框内容（TextField value <=> 双向绑定）
    pub text: gpui::SharedString,
    /// 多行文本框内容（TextArea value <=> 双向绑定，支持 \n）
    pub text_area: gpui::SharedString,
}

#[bridge]
impl GalleryController {
    pub fn new() -> Self {
        Self {
            on: true,
            done: false,
            volume: 0.5,
            dark_mode: false,
            menu_open: false,
            progress: 0.65,
            dialog_open: false,
            drawer_open: false,
            combo_open: false,
            speed_open: false,
            seg: 0,
            text: "可编辑文本".into(),
            text_area: "多行\n文本".into(),
        }
    }

    /// 只读 + 可写属性：`.oui` 里 `checked <=> controller.on` 双向绑定。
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

    #[property(get, set)]
    pub fn dark_mode(&self) -> bool {
        self.dark_mode
    }

    /// 下拉菜单展开状态：`DropdownButton` 的 `open = controller.menu_open`
    /// 单向读取；`on-toggle = => controller.toggle_menu()` 点击按钮翻转。
    #[property(get, set)]
    pub fn menu_open(&self) -> bool {
        self.menu_open
    }

    /// 进度 0..1（ProgressBar `value = controller.progress`）。
    #[property(get, set)]
    pub fn progress(&self) -> f32 {
        self.progress
    }

    #[property(get, set)]
    pub fn dialog_open(&self) -> bool {
        self.dialog_open
    }

    #[property(get, set)]
    pub fn drawer_open(&self) -> bool {
        self.drawer_open
    }

    #[property(get, set)]
    pub fn combo_open(&self) -> bool {
        self.combo_open
    }

    #[property(get, set)]
    pub fn speed_open(&self) -> bool {
        self.speed_open
    }

    /// 分段选择索引（SegmentedControl `on-change = => controller.set_seg(i)`）。
    #[property(get)]
    pub fn seg(&self) -> i64 {
        self.seg
    }

    /// 文本框内容（TextField `value <=> controller.text` 双向绑定）。
    #[property(get, set)]
    pub fn text(&self) -> gpui::SharedString {
        self.text.clone()
    }

    /// 多行文本框内容（TextArea `value <=> controller.text_area`）。
    #[property(get, set)]
    pub fn text_area(&self) -> gpui::SharedString {
        self.text_area.clone()
    }

    /// 计算属性（只读）：把主题布尔值转成可显示的文本。
    #[property(get)]
    pub fn mode_label(&self) -> gpui::SharedString {
        if self.dark_mode {
            gpui::SharedString::from("Dark mode")
        } else {
            gpui::SharedString::from("Light mode")
        }
    }

    /// 可调用方法：切换亮 / 暗主题，并通知 UI 重绘。
    /// `.oui` 里 `on-click = => controller.toggle()` 触发。
    #[invokable]
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.dark_mode = !self.dark_mode;
        cx.notify();
    }

    /// 可调用方法：展开/收起下拉菜单。
    /// `.oui` 里 `on-toggle = => controller.toggle_menu()` 触发。
    #[invokable]
    pub fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_open = !self.menu_open;
        cx.notify();
    }

    /// 打开/关闭对话框（Dialog `on-close = => controller.toggle_dialog()`）。
    #[invokable]
    pub fn toggle_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog_open = !self.dialog_open;
        cx.notify();
    }

    /// 打开/关闭抽屉（Drawer `on-close = => controller.toggle_drawer()`）。
    #[invokable]
    pub fn toggle_drawer(&mut self, cx: &mut Context<Self>) {
        self.drawer_open = !self.drawer_open;
        cx.notify();
    }

    /// 展开/收起下拉选择框（ComboBox `on-close = => controller.toggle_combo()`）。
    #[invokable]
    pub fn toggle_combo(&mut self, cx: &mut Context<Self>) {
        self.combo_open = !self.combo_open;
        cx.notify();
    }

    /// 展开/收起悬浮按钮组（SpeedDial `on-toggle = => controller.toggle_speed()`）。
    #[invokable]
    pub fn toggle_speed(&mut self, cx: &mut Context<Self>) {
        self.speed_open = !self.speed_open;
        cx.notify();
    }

    /// 分段选择回调（SegmentedControl 事件带选中索引参数）。
    #[invokable]
    pub fn set_seg(&mut self, i: i64, cx: &mut Context<Self>) {
        self.seg = i;
        cx.notify();
    }
}

// ── 管道：把 .oui 编译成控件树，挂进窗口 ──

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
        // 热重载：.oui 文件改了自动换文档（开发期友好）。
        if let Some(new_doc) = self.reloader.take_pending() {
            self.interp.swap_doc(new_doc);
            cx.notify();
        }
        // 主题模式跟随控制器状态。
        let dark = self.controller.read(cx).dark_mode();
        self.interp.set_theme_mode(if dark { ThemeMode::Dark } else { ThemeMode::Light });
        if !self.theme_watched {
            let paths = self.interp.theme_paths().to_vec();
            if !paths.is_empty() {
                self.reloader.add_theme_watches(&paths);
            }
            self.theme_watched = true;
        }
        // 编译 .oui → 控件树（出错时给占位，不崩）。
        let root: gpui::AnyElement = self.interp.compile_root_or_placeholder(cx);
        div().size_full().child(root)
    }
}

fn main() {
    // 崩溃诊断：panic 写文件（panic.log 位于 exe 工作目录），复现后读取定位。
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("panicked at {}", info);
        let _ = std::fs::write(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/panic.log"),
            &msg,
        );
        eprintln!("{msg}");
    }));
    let examples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let oui_path = examples_dir.join("gallery_view.oui");
    let src = fs::read_to_string(&oui_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", oui_path.display()));
    // 严格解析：.oui 有任何语法错误都在这里报出来（而不是静默坏掉）。
    let (doc, errs) = DslParser::parse_strict(&src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");

    let platform = Win32Platform::new().expect("init win32 platform");
    Application::with_platform(Rc::new(platform)).run(move |app: &mut App| {
        let _ = objectui::register_bridges();
        let controller: Entity<GalleryController> = app.new(|_| GalleryController::new());
        let mut interp = Interp::new(
            doc,
            "GalleryView",
            objectui::bridge_handle(controller.clone()),
        );
        interp.set_base_dir(examples_dir.clone());
        let reloader = Reloader::new(oui_path);

        // v2 §5.2：`.oui` 里 `window { title = ..; width = ..; height = .. }`
        // 声明窗口初始参数；没写就用 `WindowOptions::default()`。
        let mut window_options = WindowOptions::default();
        if let Some(w) = interp.window_decl() {
            if w.width.is_some() || w.height.is_some() {
                let size = Size::new(
                    px(w.width.unwrap_or(800.)),
                    px(w.height.unwrap_or(600.)),
                );
                window_options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(
                    Point::new(px(100.), px(100.)),
                    size,
                )));
            }
            if let Some(title) = &w.title {
                window_options.titlebar = Some(TitlebarOptions {
                    title: Some(title.clone().into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                });
            }
        }

        app.open_window(window_options, |_window, cx| {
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

fn _assert_bridge_traits<T: objectui::BridgeObject + objectui::BridgeDispatch>() {}
fn _assert_traits() {
    _assert_bridge_traits::<GalleryController>();
}
