//! Win32 platform root. Implements `gpui::Platform` by wrapping raw Win32
//! (HWND + message pump) and handing the HWND to `objectui-vulkano` for
//! `VkSurfaceKHR` creation.
//!
//! **This is a minimal dev-only test stack for Windows.** The real target
//! platform is `objectui-wayland`; this backend exists only so M1 (red
//! screen) can be developed and debugged on the user's Windows machine.
//! Most `Platform` methods are no-op stubs — just enough to drive a single
//! Vulkan-clear window through GPUI's `Application`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use objectui_core as gpui;
use gpui::{
    AnyWindowHandle, BackgroundExecutor, ClipboardItem, CursorStyle, ForegroundExecutor,
    KeybindingKeystroke, Keystroke, Keymap, Menu, MenuItem, NoopTextSystem, PathPromptOptions,
    Platform, PlatformDisplay, PlatformKeyboardLayout, PlatformKeyboardMapper,
    PlatformTextSystem, PlatformWindow, Task, ThermalState, WindowAppearance, WindowParams,
};
use windows::Win32::Foundation::HWND;

/// 进程级活动窗口计数（open_window +1，WM_DESTROY -1，归零 → PostQuitMessage）。
/// 这是"关闭最后一个窗口即退出进程"的 Win32 原生保证——不依赖消息循环/
/// IsWindow 轮询时序，从根本上杜绝"窗口关了进程残留"的幽灵进程。
pub(crate) static ACTIVE_WINDOWS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// 退出请求标志：WM_DESTROY 归零时置位（PostQuitMessage）；消息循环的
/// tick 里检测到后**在消息循环上下文**（非 wndproc）ExitProcess 兜底——
/// 在 wndproc 内直接 ExitProcess/exit 会因 user32 重入/锁卡住（实测
/// "[exit] 打了但进程残留"）。
pub(crate) static EXITING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, PostQuitMessage, RegisterClassExW,
    WNDCLASSEXW, WINDOW_EX_STYLE,
    CS_HREDRAW, CS_VREDRAW, WS_OVERLAPPEDWINDOW,
    LoadCursorW, IDC_ARROW,
};

use crate::dispatcher::Win32Dispatcher;
use crate::window::{CLASS_NAME, Win32Window, wnd_proc};
use objectui_vulkano::{VulkanDevice, VulkanTextSystem};

/// 主显示器刷新率对应的帧循环 tick 间隔：`EnumDisplaySettingsW` 读
/// `dmDisplayFrequency`（120Hz → ~8.3ms，60Hz → ~16.7ms）。读不到时回退
/// 60Hz（16.7ms）。动画/滚动帧率由此 tick 决定上限（wake_platform 未实现，
/// 动画依赖 tick 轮询唤醒），必须跟显示器刷新率走才能用上 120Hz。
fn primary_refresh_interval() -> Duration {
    let mut devmode = DEVMODEW::default();
    let hz = unsafe {
        if EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut devmode).as_bool() {
            devmode.dmDisplayFrequency
        } else {
            60
        }
    };
    // 常见值：60/75/100/120/144/165/240；兜底 clamp 到 30..=1000。
    let hz = hz.clamp(30, 1000);
    Duration::from_micros(1_000_000 / hz as u64)
}

/// Win32 platform backend: owns the Vulkan device, dispatcher, the HWNDs of
/// currently-open windows (for the frame loop), and the hidden message-only
/// window used to wake the run loop.
pub struct Win32Platform {
    dispatcher: Arc<Win32Dispatcher>,
    device: Rc<VulkanDevice>,
    /// HWNDs of windows returned by `open_window` that are still alive. The
    /// run loop retrieves each window's `Win32Window` via `GWLP_USERDATA` and
    /// calls `request_frame` to drive rendering.
    windows: Rc<RefCell<Vec<HWND>>>,
}

impl Win32Platform {
    /// Construct on the (future) main thread. Captures the thread id for the
    /// dispatcher's `is_main_thread` check, and stands up the Vulkan device.
    pub fn new() -> Result<Self> {
        // Per-monitor V2 DPI awareness — MUST be set before any HWND is
        // created. Without it the process is DPI-unaware: Windows virtualizes
        // to 96 DPI, `GetDpiForWindow` returns 96 → `scale_factor=1.0` → the
        // scene is laid out in logical pixels while the Vulkan swapchain
        // viewport is at physical pixels → the GPU stretches the whole scene
        // (text especially) by the DPI ratio → uniformly blurry glyphs.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let main_thread_id =
            unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let dispatcher = Arc::new(Win32Dispatcher::new(main_thread_id));
        let device = Rc::new(VulkanDevice::new().context("init vulkan device")?);
        Ok(Self {
            dispatcher,
            device,
            windows: Rc::new(RefCell::new(Vec::new())),
        })
    }

    /// Register the window class (idempotent — safe to call each `run`).
    fn register_class() -> Result<()> {
        let wcx = WNDCLASSEXW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            lpszClassName: CLASS_NAME,
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            // Default to IDC_ARROW. If left null, the system does NOT reset
            // the cursor on WM_MOUSEMOVE; since the main thread shows IDC_WAIT
            // (spinner) during the synchronous Vulkan init + window-create
            // stretch, the spinner stays stuck on the client area until
            // something else handles WM_SETCURSOR. A class hCursor makes the
            // DefWindowProcW WM_SETCURSOR path auto-restore the arrow.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        let atom = unsafe { RegisterClassExW(&wcx) };
        if atom == 0 {
            // Class may already be registered from a previous `run`; that's fine.
            log::warn!("RegisterClassExW returned 0 (may already be registered)");
        }
        Ok(())
    }

}

impl Platform for Win32Platform {
    fn background_executor(&self) -> BackgroundExecutor {
        BackgroundExecutor::new(self.dispatcher.clone())
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        ForegroundExecutor::new(self.dispatcher.clone())
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem + 'static> {
        match VulkanTextSystem::new() {
            Ok(ts) => Arc::new(ts),
            Err(e) => {
                log::error!("VulkanTextSystem init failed, falling back to NoopTextSystem: {e:#}");
                Arc::new(NoopTextSystem::new())
            }
        }
    }

    fn run(&self, on_start: Box<dyn FnOnce() + 'static>) {
        let _ = Self::register_class();

        // Stand up the calloop event loop. The dispatcher's task queue becomes
        // a `Channel` source (no more `PostMessageW(WM_DISPATCH)` wake); the
        // hidden message-only window is no longer needed. `dispatch_after`
        // inserts one-shot `Timer` sources on the same loop.
        let mut event_loop = match calloop::EventLoop::<()>::try_new() {
            Ok(el) => el,
            Err(e) => {
                log::error!("failed to create calloop EventLoop: {e:?}");
                return;
            }
        };
        let signal = event_loop.get_signal();
        let handle = event_loop.handle();

        // Dispatcher channel source: runnables sent via
        // `dispatch`/`dispatch_on_main_thread` are run here on the main thread.
        // Channel carries `Option<RunnableVariant>` so the `Event::Msg`
        // callback can `.take()` the owned runnable out of `&mut Event`.
        let (tx, rx) = calloop::channel::channel::<Option<gpui::RunnableVariant>>();
        self.dispatcher.set_sender(tx);
        if let Err(e) = handle.insert_source(rx, |evt, _, _| {
            if let calloop::channel::Event::Msg(mut r) = evt {
                if let Some(runnable) = r.take() {
                    runnable.run();
                }
            }
        }) {
            log::error!("failed to insert dispatcher channel source: {e:?}");
        }

        // Start the application (GPUI sets up windows via `open_window` here).
        // Tasks dispatched during `on_start` are buffered by the channel and
        // drained once the loop begins running.
        on_start();

        // Main loop. Per-tick callback pumps Win32 messages, drains
        // `dispatch_after` scheduled tasks, and requests a frame on each
        // live window. Tick interval follows the **primary monitor refresh
        // rate** (120Hz → ~8.3ms) so animation/present can actually run at
        // high refresh; the core request_frame callback still no-ops for
        // un-invalidated windows, so idle polling cost stays low.
        let frame_tick = primary_refresh_interval();
        let windows = self.windows.clone();
        let quit_signal = signal.clone();
        let dispatcher = self.dispatcher.clone();
        let _ = event_loop.run(Some(frame_tick), &mut (), move |_| {
            if crate::event_loop::pump_messages() {
                quit_signal.stop();
            }
            // 退出兜底：WM_DESTROY 置位 EXITING 后（PostQuitMessage 已发），
            // 在**消息循环上下文** TerminateProcess 强制终止。用 TerminateProcess
            // 而非 ExitProcess/std::process::exit：后者会运行 DLL detach/
            // atexit（GPU 驱动可能卡住 → 实测 [exit] 打了但进程残留）。
            // TerminateProcess 是内核级终止，不运行任何清理，进程必然退。
            if EXITING.load(std::sync::atomic::Ordering::SeqCst) {
                unsafe {
                    let _ = windows::Win32::System::Threading::TerminateProcess(
                        windows::Win32::System::Threading::GetCurrentProcess(),
                        0,
                    );
                }
            }
            // Run scheduled (`dispatch_after`) tasks that are now due.
            for runnable in dispatcher.drain_scheduled() {
                runnable.run();
            }
            // Prune dead windows and request a frame on each live one.
            let mut live = Vec::new();
            for hwnd in windows.borrow().iter() {
                // 窗口已销毁（hwnd 失效）→ 跳过：GetWindowLongPtrW 在销毁后
                // 可能返回**残留指针**（GWLP_USERDATA 未清零）→ live 误判非空
                // → 退出逻辑失效（常驻后台）。IsWindow 才是可靠判活。
                let is_alive = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(*hwnd)).as_bool()
                };
                if !is_alive {
                    continue;
                }
                let ptr = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                        *hwnd,
                        windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                    )
                } as *mut Win32Window;
                if !ptr.is_null() {
                    live.push(*hwnd);
                    unsafe { (*ptr).request_frame() };
                }
            }
            let had_windows = !windows.borrow().is_empty();
            let live_empty = live.is_empty();
            *windows.borrow_mut() = live;
            // 窗口全关 → 退出进程（**不常驻后台**）。had_windows 防启动时序
            // 误退：窗口尚未注册时 windows 为空，不触发 quit。
            if live_empty && had_windows {
                quit_signal.stop();
            }
        });
        // run 返回后兜底：任何原因走到这里而进程还活着（消息循环/清理
        // 卡住），TerminateProcess 内核级强制终止——进程必然退出。
        if EXITING.load(std::sync::atomic::Ordering::SeqCst) {
            unsafe {
                let _ = windows::Win32::System::Threading::TerminateProcess(
                    windows::Win32::System::Threading::GetCurrentProcess(),
                    0,
                );
            }
        }
    }

    fn quit(&self) {
        unsafe {
            PostQuitMessage(0);
        }
    }

    fn open_window(
        &self,
        _handle: AnyWindowHandle,
        _params: WindowParams,
    ) -> Result<Box<dyn PlatformWindow + 'static>> {
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS_NAME,
                windows::core::w!("ObjectUI"),
                WS_OVERLAPPEDWINDOW,
                windows::Win32::UI::WindowsAndMessaging::CW_USEDEFAULT,
                windows::Win32::UI::WindowsAndMessaging::CW_USEDEFAULT,
                800,
                600,
                None,
                None,
                None,
                None,
            )
            .context("CreateWindowExW")?
        };
        let physical = gpui::Size {
            width: gpui::DevicePixels(800),
            height: gpui::DevicePixels(600),
        };
        let window = Win32Window::from_hwnd(hwnd, &self.device, physical)?;
        self.windows.borrow_mut().push(hwnd);
        // 活动窗口计数 +1（配合 WM_DESTROY 归零退出）。
        ACTIVE_WINDOWS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Show and paint.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::SW_SHOW,
            );
        }
        Ok(window)
    }

    // ----- Stubs below: minimal no-ops / defaults for M1 red-screen test. -----

    fn restart(&self, _binary: Option<PathBuf>, _args: Vec<std::ffi::OsString>) {
        log::warn!("Win32Platform::restart: unimplemented");
    }

    fn activate(&self, _ignoring_other_apps: bool) {}
    fn hide(&self) {}
    fn hide_other_apps(&self) {}
    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay + 'static>> {
        Vec::new()
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay + 'static>> {
        None
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }
    fn window_appearance(&self) -> WindowAppearance {
        WindowAppearance::Light
    }

    fn open_url(&self, _url: &str) {}
    fn on_open_urls(&self, _cb: Box<dyn FnMut(Vec<String>) + 'static>) {}
    fn register_url_scheme(&self, _scheme: &str) -> Task<Result<()>> {
        todo!("register_url_scheme")
    }

    fn prompt_for_paths(
        &self,
        _options: PathPromptOptions,
    ) -> futures::channel::oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        todo!("prompt_for_paths")
    }
    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _filename: Option<&str>,
    ) -> futures::channel::oneshot::Receiver<Result<Option<PathBuf>>> {
        todo!("prompt_for_new_path")
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }
    fn reveal_path(&self, _path: &Path) {}
    fn open_with_system(&self, _path: &Path) {}

    fn on_quit(&self, _cb: Box<dyn FnMut() + 'static>) {}
    fn on_reopen(&self, _cb: Box<dyn FnMut() + 'static>) {}
    fn on_system_wake(&self, _cb: Box<dyn FnMut() + 'static>) {}

    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {}
    fn set_dock_menu(&self, _items: Vec<MenuItem>, _keymap: &Keymap) {}
    fn on_app_menu_action(
        &self,
        _cb: Box<dyn for<'a> FnMut(&'a (dyn gpui::Action + 'static)) + 'static>,
    ) {
    }
    fn on_will_open_app_menu(&self, _cb: Box<dyn FnMut() + 'static>) {}
    fn on_validate_app_menu_command(
        &self,
        _cb: Box<dyn for<'a> FnMut(&'a (dyn gpui::Action + 'static)) -> bool + 'static>,
    ) {
    }

    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }
    fn on_thermal_state_change(&self, _cb: Box<dyn FnMut() + 'static>) {}

    fn app_path(&self) -> Result<PathBuf> {
        anyhow::bail!("app_path: unimplemented on win32 dev stack")
    }
    fn path_for_auxiliary_executable(&self, _name: &str) -> Result<PathBuf> {
        anyhow::bail!("path_for_auxiliary_executable: unimplemented on win32 dev stack")
    }

    fn set_cursor_style(&self, _style: CursorStyle) {}
    fn hide_cursor_until_mouse_moves(&self) {}
    fn is_cursor_visible(&self) -> bool {
        true
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        false
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        None
    }
    fn write_to_clipboard(&self, _item: ClipboardItem) {}

    fn write_credentials(
        &self,
        _url: &str,
        _username: &str,
        _password: &[u8],
    ) -> Task<Result<()>> {
        todo!("write_credentials")
    }
    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        todo!("read_credentials")
    }
    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        todo!("delete_credentials")
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout + 'static> {
        Box::new(NoopKeyboardLayout)
    }
    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper + 'static> {
        Rc::new(NoopKeyboardMapper)
    }
    fn on_keyboard_layout_change(&self, _cb: Box<dyn FnMut() + 'static>) {}
}

struct NoopKeyboardLayout;
impl PlatformKeyboardLayout for NoopKeyboardLayout {
    fn id(&self) -> &str {
        "none"
    }
    fn name(&self) -> &str {
        "none"
    }
}

struct NoopKeyboardMapper;
impl PlatformKeyboardMapper for NoopKeyboardMapper {
    fn map_key_equivalent(&self, keystroke: Keystroke, _lower: bool) -> KeybindingKeystroke {
        KeybindingKeystroke::from_keystroke(keystroke)
    }
    fn get_key_equivalents(&self) -> Option<&rustc_hash::FxHashMap<char, char>> {
        None
    }
}

