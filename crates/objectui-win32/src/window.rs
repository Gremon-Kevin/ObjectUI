//! Win32 window wrapper. Implements `gpui::PlatformWindow` by wrapping an
//! HWND and delegating rendering to `objectui_vulkano::VulkanRenderer`.
//!
//! The `WndProc` retrieves the `Win32Window` pointer from `GWLP_USERDATA`
//! (set after `CreateWindowExW` returns) and forwards `WM_SIZE`/`WM_CLOSE`/
//! `WM_DESTROY` to the stored callbacks. The platform's run loop triggers
//! `on_request_frame` for each live window.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::io::Write;
use std::num::NonZeroIsize;
use std::rc::Rc;

use anyhow::{Context as _, Result};
use futures::channel::oneshot;
use objectui_core as gpui;
use gpui::{
    Bounds, Capslock, DevicePixels, DispatchEventResult, GpuSpecs, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformAtlas, PlatformDisplay, PlatformInput,
    PlatformInputHandler, Pixels, Point, PromptButton, PromptLevel, RequestFrameOptions, Scene,
    ScrollDelta, ScrollWheelEvent, TouchPhase,
    Size, WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowControlArea,
};
use objectui_vulkano::VulkanRenderer;
use objectui_render::ObjectRenderer;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
};
use vulkano::swapchain::Surface;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{
    COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR, ImmGetContext, ImmReleaseContext,
    ImmSetCompositionWindow,
};
use windows::Win32::Foundation::{POINT, RECT};

/// `CFS_POINT` = 0x02：`ImmSetCompositionWindow` 用 `ptCurrentPos` 定位
/// 组合窗（windows 0.61 未导出该常量名）。
const CFS_POINT: u32 = 0x02;

/// 从 IME 上下文读 `GCS_RESULTSTR` / `GCS_COMPSTR` 字符串（UTF-16 → String）。
/// `flag` = `GCS_RESULTSTR`（commit 结果串）或 `GCS_COMPSTR`（composition 候选串）。
/// 调用方负责 `ImmGetContext` / `ImmReleaseContext` 配对。
fn read_ime_string(himc: windows::Win32::UI::Input::Ime::HIMC, flag: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING) -> String {
    use windows::Win32::UI::Input::Ime::{ImmGetCompositionStringW};
    use std::ffi::c_void;
    let bytes = unsafe { ImmGetCompositionStringW(himc, flag, None, 0) };
    if bytes <= 0 {
        return String::new();
    }
    let len = bytes as usize / 2;
    let mut buf = vec![0u16; len];
    let written = unsafe {
        ImmGetCompositionStringW(
            himc,
            flag,
            Some(buf.as_mut_ptr() as *mut c_void),
            (len * 2) as u32,
        )
    };
    if written <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf)
}
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE,
    VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetWindowLongPtrW, SetWindowLongPtrW, GWLP_USERDATA,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_IME_COMPOSITION,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_SIZE, WM_SYSKEYDOWN,
};

/// Window class name registered by the platform backend.
pub const CLASS_NAME: PCWSTR = windows::core::w!("ObjectUIWin32Window");

/// A Win32 top-level window backed by a Vulkan swapchain.
pub struct Win32Window {
    pub(crate) hwnd: HWND,
    pub(crate) renderer: RefCell<Box<dyn ObjectRenderer>>,
    pub(crate) scale_factor: f32,
    title: RefCell<String>,
    active: RefCell<bool>,
    pub(crate) on_input: RefCell<Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>>,
    // Cached client size in physical pixels, updated on every WM_SIZE from
    // the message's lParam (LOWORD=width, HIWORD=height). Avoids calling
    // `GetClientRect` (whose module path is unstable across `windows` crate
    // versions).
    physical_size: RefCell<Size<DevicePixels>>,
    // 用户正在拖动调整窗口大小（WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE 之间）。
    // 期间 surface extent 异步变化 + Win32 caps min==max==current → recreate
    // swapchain 时给第 2 个 image 建 framebuffer 会 segfault（vulkano/驱动 bug）。
    // 故拖动期间不 recreate，用旧 swapchain + DWM 拉伸；WM_EXITSIZEMOVE 才 recreate。
    in_sizemove: std::cell::Cell<bool>,
    // 追踪鼠标真实位置（设备无关 px）。mouse_position() 原先硬编码 (0,0)，会让 gpui
    // 的 hover 命中全部算到窗口原点，导致 hover 交互失效。每次 WM_MOUSEMOVE /
    // WM_LBUTTONDOWN 都更新本字段。
    last_mouse_position: std::cell::Cell<Point<Pixels>>,
    // resize 后需强制重渲染（force_render）。gpui on_resize→bounds_changed 异步
    // 投递，仅 set_dirty 不够及时；由 per-tick request_frame（calloop timeout
    // 回调上下文，与点击同）读到本标志后 force_render=true 重建 scene。
    needs_redraw: std::cell::Cell<bool>,
    // Callbacks stored as `RefCell<Option<Box<...>>>`. The `&self`-taking
    // `on_*` trait methods store here; the run loop / WndProc reads here.
    on_request_frame: RefCell<Option<Box<dyn FnMut(RequestFrameOptions)>>>,
    on_active_status_change: RefCell<Option<Box<dyn FnMut(bool)>>>,
    on_hover_status_change: RefCell<Option<Box<dyn FnMut(bool)>>>,
    on_resize: RefCell<Option<Box<dyn FnMut(Size<Pixels>, f32)>>>,
    on_moved: RefCell<Option<Box<dyn FnMut()>>>,
    on_should_close: RefCell<Option<Box<dyn FnMut() -> bool>>>,
    on_hit_test_window_control: RefCell<Option<Box<dyn FnMut() -> Option<WindowControlArea>>>>,
    on_close: RefCell<Option<Box<dyn FnOnce()>>>,
    on_appearance_changed: RefCell<Option<Box<dyn FnMut()>>>,
    /// 平台输入处理器（IME 文本输入路径）。`set_input_handler` 存，
    /// `take_input_handler` 取（dispatch_keystroke 内部调）。
    input_handler: RefCell<Option<PlatformInputHandler>>,
    /// 当前修饰键状态（shift/control/alt/platform）。
    current_modifiers: Cell<Modifiers>,
    /// IME 组合结果待消费字符（防双插）。
    ///
    /// `WM_IME_COMPOSITION`(GCS_RESULTSTR) 与紧随其后的 `WM_CHAR` 都会触发
    /// `replace_text_in_range`，导致中文输入插两遍。`handle_ime_composition`
    /// 插入后把结果串存这里；`handle_char` 若首字符匹配则消费并跳过（多
    /// 字符结果会逐个匹配 `WM_CHAR` 序列）。
    ime_pending_chars: RefCell<String>,
}

impl Win32Window {
    /// Build the window after `CreateWindowExW` has already produced `hwnd`.
    /// The renderer is created from the HWND via `Surface::from_win32`.
    pub(crate) fn from_hwnd(
        hwnd: HWND,
        device: &Rc<objectui_vulkano::VulkanDevice>,
        physical_size: Size<DevicePixels>,
    ) -> Result<Box<Self>> {
        let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
        let scale_factor = if dpi > 0.0 { dpi / 96.0 } else { 1.0 };

        // Build the Vulkan surface from the HWND.
        let hinstance = unsafe { GetModuleHandleW(None) }
            .context("GetModuleHandleW")?
            .0 as *const c_void;
        let hwnd_ptr = hwnd.0 as *const c_void;
        let surface = unsafe {
            Surface::from_win32::<c_void, c_void>(
                device.instance().clone(),
                hinstance,
                hwnd_ptr,
                None,
            )
        }
        .context("Surface::from_win32")?;
        let renderer = VulkanRenderer::new(device.clone(), surface, physical_size)
            .context("create vulkan renderer")?;

        let mut window = Box::new(Self {
            hwnd,
            renderer: RefCell::new(Box::new(renderer)),
            scale_factor,
            title: RefCell::new(String::new()),
            active: RefCell::new(true),
            physical_size: RefCell::new(physical_size),
            in_sizemove: std::cell::Cell::new(false),
            last_mouse_position: std::cell::Cell::new(Point::default()),
            needs_redraw: std::cell::Cell::new(false),
            on_request_frame: RefCell::new(None),
            on_input: RefCell::new(None),
            on_active_status_change: RefCell::new(None),
            on_hover_status_change: RefCell::new(None),
            on_resize: RefCell::new(None),
            on_moved: RefCell::new(None),
            on_should_close: RefCell::new(None),
            on_hit_test_window_control: RefCell::new(None),
            on_close: RefCell::new(None),
            on_appearance_changed: RefCell::new(None),
            input_handler: RefCell::new(None),
            current_modifiers: Cell::new(Modifiers::default()),
            ime_pending_chars: RefCell::new(String::new()),
        });

        // Store the window pointer so WndProc can find us for later messages.
        let ptr: *mut Self = &mut *window as *mut Self;
        unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        }

        Ok(window)
    }

    /// Borrow the HWND (platform backends use it for surface recreation).
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Drive one frame: call the `on_request_frame` callback registered by
    /// gpui's `Window`, which in turn calls `draw` on this window.
    pub(crate) fn request_frame(&self) {
        if let Some(cb) = self.on_request_frame.borrow_mut().as_mut() {
            let force = self.needs_redraw.replace(false);
            cb(RequestFrameOptions {
                require_presentation: false,
                force_render: force,
            });
        }
    }

    /// Current cached client size in physical pixels (updated on WM_SIZE).
    pub fn physical_content_size(&self) -> Size<DevicePixels> {
        *self.physical_size.borrow()
    }

    /// Called from WndProc on WM_SIZE: parse the new client size from the
    /// message's lParam (LOWORD=width, HIWORD=height), cache it, update the
    /// renderer extent, and fire the `on_resize` callback.
    pub(crate) fn handle_resize(&self, lparam: LPARAM) {
        let lp = lparam.0 as usize;
        let w = (lp & 0xFFFF) as i32;
        let h = ((lp >> 16) & 0xFFFF) as i32;
        let physical = Size {
            width: DevicePixels(w.max(1)),
            height: DevicePixels(h.max(1)),
        };
        *self.physical_size.borrow_mut() = physical;
        self.renderer.borrow_mut().resize(physical);
        let logical = Size {
            width: gpui::px(physical.width.0 as f32 / self.scale_factor),
            height: gpui::px(physical.height.0 as f32 / self.scale_factor),
        };
        if let Some(cb) = self.on_resize.borrow_mut().as_mut() {
            cb(logical, self.scale_factor);
        }
        // 标记下个 per-tick request_frame 强制重渲染。bounds_changed 异步投递，
        // 仅 set_dirty 不够及时；per-tick request_frame（calloop timeout 回调上下文）
        // 读到本标志后 force_render=true 重建 scene。
        self.needs_redraw.set(true);
    }

    /// Called from WndProc on WM_CLOSE: ask gpui whether to proceed.
    pub(crate) fn handle_should_close(&self) -> bool {
        if let Some(cb) = self.on_should_close.borrow_mut().as_mut() {
            cb()
        } else {
            true
        }
    }

    /// 从鼠标消息的 `wparam` 解析「当前按下的键 + 修饰键」。
    /// Win32 MK_* 标志位：LBUTTON=0x1 RBUTTON=0x2 SHIFT=0x4 CONTROL=0x8
    /// MBUTTON=0x10。WM_MOUSEMOVE / WM_?BUTTONDOWN / WM_?BUTTONUP 的 wparam
    /// 都按此编码，是判断「是否正在拖拽」的唯一可靠来源。
    fn mouse_state_from_wparam(wparam: WPARAM) -> (Option<MouseButton>, Modifiers) {
        let w = wparam.0 as u32;
        let pressed_button = if w & 0x0001 != 0 {
            Some(MouseButton::Left)
        } else if w & 0x0002 != 0 {
            Some(MouseButton::Right)
        } else if w & 0x0010 != 0 {
            Some(MouseButton::Middle)
        } else {
            None
        };
        let modifiers = Modifiers {
            shift: w & 0x0004 != 0,
            control: w & 0x0008 != 0,
            ..Modifiers::default()
        };
        (pressed_button, modifiers)
    }

    /// Called from WndProc on `WM_LBUTTONDOWN` / `WM_LBUTTONUP`: synthesize a
    /// gpui `PlatformInput::MouseDown`/`MouseUp` (Left button) and feed it to
    /// the `on_input` callback. gpui's `Window` does hit-testing + synthesizes
    /// `ClickEvent` from down/up pairs → fires `on_click` handlers.
    /// `first_mouse` = true on down to allow focus on first click.
    pub(crate) fn handle_left_button(&self, down: bool, wparam: WPARAM, lparam: LPARAM) {
        let lp = lparam.0 as usize;
        let x_phys = (lp & 0xFFFF) as i16 as f32;
        let y_phys = ((lp >> 16) & 0xFFFF) as i16 as f32;
        let scale = self.scale_factor;
        let position = Point::new(gpui::px(x_phys / scale), gpui::px(y_phys / scale));
        self.last_mouse_position.set(position);
        let (_, modifiers) = Self::mouse_state_from_wparam(wparam);
        if let Some(cb) = self.on_input.borrow_mut().as_mut() {
            let input = if down {
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: true,
                })
            } else {
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                })
            };
            cb(input);
        }
    }

    /// Called from WndProc on `WM_MOUSEMOVE`: feed gpui a `MouseMove` so hover
    /// tracking + hit-test on click works.
    pub(crate) fn handle_mouse_move(&self, wparam: WPARAM, lparam: LPARAM) {
        let lp = lparam.0 as usize;
        let x_phys = (lp & 0xFFFF) as i16 as f32;
        let y_phys = ((lp >> 16) & 0xFFFF) as i16 as f32;
        let scale = self.scale_factor;
        let position = Point::new(gpui::px(x_phys / scale), gpui::px(y_phys / scale));
        self.last_mouse_position.set(position);
        // pressed_button / modifiers 必须来自 wparam 的 MK_* 标志位——原先恒填
        // None + default()，导致**所有**依赖"拖拽中"判断的交互失效（拖拽旋转、
        // Slider 拖动、文本拖选都收不到按键状态）。
        let (pressed_button, modifiers) = Self::mouse_state_from_wparam(wparam);
        if let Some(cb) = self.on_input.borrow_mut().as_mut() {
            cb(PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button,
                modifiers,
            }));
        }
    }

    /// Called from WndProc on `WM_MOUSEWHEEL`: feed gpui a `ScrollWheel`
    /// event so `overflow_y_scroll` containers scroll. wparam high word =
    /// wheel delta (WHEEL_DELTA=120 = one notch); lparam = screen-space
    /// cursor position (needs ScreenToClient).
    pub(crate) fn handle_mouse_wheel(&self, wparam: WPARAM, lparam: LPARAM) {
        let wp = wparam.0 as usize;
        let delta_lines = ((wp >> 16) & 0xFFFF) as i16 as f32 / 120.0;
        // WM_MOUSEWHEEL lparam is screen coords; convert to client.
        let lp = lparam.0 as usize;
        let sx = (lp & 0xFFFF) as i16 as f32;
        let sy = ((lp >> 16) & 0xFFFF) as i16 as f32;
        let mut pt = windows::Win32::Foundation::POINT { x: sx as i32, y: sy as i32 };
        let _ = unsafe {
            windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt)
        };
        let scale = self.scale_factor.max(0.0001);
        let position = Point::new(gpui::px(pt.x as f32 / scale), gpui::px(pt.y as f32 / scale));
        if let Some(cb) = self.on_input.borrow_mut().as_mut() {
            cb(PlatformInput::ScrollWheel(ScrollWheelEvent {
                position,
                // gpui convention: scroll_offset.y ∈ [-max, 0]（0=top, -max=bottom）。
                // wheel up（delta_lines>0）应让 offset 增（向 0/top）→ delta.y 正；
                // wheel down 应让 offset 减（向 -max/bottom）→ delta.y 负。
                // 故 delta.y = +delta_lines*100（符号与"content 移动方向"一致）。
                delta: ScrollDelta::Pixels(Point::new(gpui::px(0.), gpui::px(delta_lines * 100.0))),
                modifiers: self.current_modifiers.get(),
                touch_phase: TouchPhase::Moved,
            }));
        }
    }

    /// Dispatch a `PlatformInput` to the gpui `on_input` callback. For
    /// `KeyDown` events carrying a `key_char` (IME composition text), after
    /// gpui's dispatch returns with `propagate`, manually take the platform
    /// input handler and call `replace_text_in_range` — mirroring the wayland
    /// backend's `handle_input`. gpui's `dispatch_event` (the `on_input`
    /// target) only checks `accepts_text_input` to skip bindings; the actual
    /// text insertion is the platform's responsibility (only
    /// `dispatch_keystroke`, a separate API, does it end-to-end).
    fn dispatch_platform_input(&self, input: PlatformInput) {
        // Extract key_char before moving the event into the callback.
        let key_char = match &input {
            PlatformInput::KeyDown(e) => e.keystroke.key_char.clone(),
            _ => None,
        };

        let mut propagate = true;
        {
            let mut borrow = self.on_input.borrow_mut();
            if let Some(cb) = borrow.as_mut() {
                let result = cb(input);
                propagate = result.propagate;
            }
        }

        if propagate
            && let Some(text) = key_char
        {
            let mut handler_opt = self.input_handler.borrow_mut().take();
            if let Some(h) = handler_opt.as_mut() {
                h.replace_text_in_range(None, &text);
            }
            *self.input_handler.borrow_mut() = handler_opt;
        }
    }

    /// Map a Win32 virtual-key code to a gpui keystroke `key` string.
    /// Returns `None` for modifier keys (handled separately) and for keys
    /// without a stable ASCII mapping.
    fn vk_to_key_string(vk: VIRTUAL_KEY) -> Option<String> {
        match vk {
            VK_BACK => Some("backspace".into()),
            VK_RETURN => Some("enter".into()),
            VK_TAB => Some("tab".into()),
            VK_ESCAPE => Some("escape".into()),
            VK_LEFT => Some("left".into()),
            VK_RIGHT => Some("right".into()),
            VK_UP => Some("up".into()),
            VK_DOWN => Some("down".into()),
            VK_DELETE => Some("delete".into()),
            VK_HOME => Some("home".into()),
            VK_END => Some("end".into()),
            VK_PRIOR => Some("pageup".into()),
            VK_NEXT => Some("pagedown".into()),
            VK_SHIFT | VK_CONTROL | VK_MENU => None,
            _ => {
                // Letters A-Z and digits 0-9: NOT dispatched via WM_KEYDOWN.
                // TranslateMessage generates WM_CHAR for these, which carries
                // the actual typed character (respecting shift/IME). WM_CHAR
                // → handle_char → replace_text_in_range is the single text
                // insertion path; dispatching WM_KEYDOWN too would
                // double-insert.
                None
            }
        }
    }

    /// Called from WndProc on `WM_KEYDOWN` / `WM_SYSKEYDOWN`: update modifier
    /// state (dispatching `ModifiersChanged` for shift/control/alt) or
    /// synthesize a `PlatformInput::KeyDown` for non-modifier keys.
    pub(crate) fn handle_key_down(&self, wparam: WPARAM, lparam: LPARAM) {
        let vk = VIRTUAL_KEY(wparam.0 as u16);
        let is_held = ((lparam.0 as usize) >> 30) & 1 == 1;
        let modifiers = self.current_modifiers.get();

        // Modifier keys: set the corresponding bit and dispatch ModifiersChanged.
        let mod_changed = match vk {
            VK_SHIFT => Some(Modifiers { shift: true, ..modifiers }),
            VK_CONTROL => Some(Modifiers { control: true, ..modifiers }),
            VK_MENU => Some(Modifiers { alt: true, ..modifiers }),
            _ => None,
        };
        if let Some(new_mods) = mod_changed {
            self.current_modifiers.set(new_mods);
            self.dispatch_platform_input(PlatformInput::ModifiersChanged(
                ModifiersChangedEvent {
                    modifiers: new_mods,
                    capslock: Capslock::default(),
                },
            ));
            return;
        }

        let Some(key) = Self::vk_to_key_string(vk) else {
            // Unknown VK (function keys, punctuation, etc.) — let DefWindowProc
            // keep the default; no gpui dispatch for v0.
            return;
        };
        self.dispatch_platform_input(PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                key,
                key_char: None,
                modifiers,
            },
            is_held,
            prefer_character_input: false,
        }));
    }

    /// Called from WndProc on `WM_KEYUP`: clear modifier bits or dispatch a
    /// `PlatformInput::KeyUp`.
    pub(crate) fn handle_key_up(&self, wparam: WPARAM) {
        let vk = VIRTUAL_KEY(wparam.0 as u16);
        let modifiers = self.current_modifiers.get();

        let mod_changed = match vk {
            VK_SHIFT => Some(Modifiers { shift: false, ..modifiers }),
            VK_CONTROL => Some(Modifiers { control: false, ..modifiers }),
            VK_MENU => Some(Modifiers { alt: false, ..modifiers }),
            _ => None,
        };
        if let Some(new_mods) = mod_changed {
            self.current_modifiers.set(new_mods);
            self.dispatch_platform_input(PlatformInput::ModifiersChanged(
                ModifiersChangedEvent {
                    modifiers: new_mods,
                    capslock: Capslock::default(),
                },
            ));
            return;
        }

        let Some(key) = Self::vk_to_key_string(vk) else {
            return;
        };
        self.dispatch_platform_input(PlatformInput::KeyUp(KeyUpEvent {
            keystroke: Keystroke {
                key,
                key_char: None,
                modifiers,
            },
        }));
    }

    /// Called from WndProc on `WM_CHAR`: the wparam is a UTF-16 code unit
    /// produced by `TranslateMessage` (for ASCII) or by a TSF-based IME (for
    /// Chinese/Japanese — modern Windows IMEs deliver final composed text via
    /// WM_CHAR, NOT `WM_IME_COMPOSITION`). Dispatch a `KeyDown` carrying
    /// `key_char` so `dispatch_platform_input` → `replace_text_in_range`
    /// inserts the character. Control chars (\b, \r, \t, \u{1b}) are skipped —
    /// they're handled by `on_key_down` via `WM_KEYDOWN`.
    pub(crate) fn handle_char(&self, wparam: WPARAM) {
        let unit = wparam.0 as u16;
        let ch = match char::from_u32(unit as u32) {
            Some(c) => c,
            None => return,
        };
        if ch.is_control() {
            return;
        }
        // 防双插：若该 WM_CHAR 是紧随 WM_IME_COMPOSITION 的结果串的一部分，
        // 消费并跳过（IME 路径已 replace_text_in_range 插入过）。
        {
            let mut pending = self.ime_pending_chars.borrow_mut();
            if pending.starts_with(ch) {
                pending.remove(0);
                return;
            }
            // 不匹配 → 不是 IME 残余，正常插入。清空避免 stale。
            pending.clear();
        }
        let text = ch.to_string();
        let modifiers = self.current_modifiers.get();
        self.dispatch_platform_input(PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                key: text.clone(),
                key_char: Some(text),
                modifiers,
            },
            is_held: false,
            prefer_character_input: true,
        }));
    }

    /// Called from WndProc on `WM_IME_COMPOSITION`:
    /// - `GCS_RESULTSTR` flag → composition finalizing (commit)：读结果串 →
    ///   `replace_text_in_range`（经 `dispatch_platform_input` 走 key_char 路径）。
    /// - `GCS_COMPSTR` flag（无 RESULTSTR）→ composition 进行中：读候选串 →
    ///   `replace_and_mark_text_in_range`（标记为未 commit，TextField 显示
    ///   下划线）。候选窗仍靠 DefWindowProc。
    pub(crate) fn handle_ime_composition(&self, lparam: LPARAM) {
        let lp = lparam.0 as usize;
        let has_result = (lp & (GCS_RESULTSTR.0 as usize)) != 0;
        let has_comp = (lp & (GCS_COMPSTR.0 as usize)) != 0;

        // 1) Commit 路径（结果串）——优先处理。
        if has_result {
            self.handle_ime_result_string();
            return;
        }

        // 2) Composition 进行中（候选串）。
        if !has_comp {
            return;
        }
        let himc = unsafe { ImmGetContext(self.hwnd) };
        if himc.is_invalid() {
            return;
        }
        let comp = read_ime_string(himc, GCS_COMPSTR);
        unsafe { let _ = ImmReleaseContext(self.hwnd, himc); }
        if comp.is_empty() {
            return;
        }
        // 候选串 → replace_and_mark_text_in_range（标记，不 commit）。
        let mut handler_opt = self.input_handler.borrow_mut().take();
        if let Some(h) = handler_opt.as_mut() {
            h.replace_and_mark_text_in_range(None, &comp, None);
        }
        *self.input_handler.borrow_mut() = handler_opt;
    }

    /// Commit 路径：读 GCS_RESULTSTR 结果串 → dispatch_platform_input 走
    /// key_char → replace_text_in_range（commit，清 marked）。记录结果串
    /// 防紧随 WM_CHAR 双插。
    fn handle_ime_result_string(&self) {
        let himc = unsafe { ImmGetContext(self.hwnd) };
        if himc.is_invalid() {
            return;
        }
        let text = read_ime_string(himc, GCS_RESULTSTR);
        unsafe { let _ = ImmReleaseContext(self.hwnd, himc); }
        if text.is_empty() {
            return;
        }
        *self.ime_pending_chars.borrow_mut() = text.clone();
        let modifiers = self.current_modifiers.get();
        self.dispatch_platform_input(PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                key: String::new(),
                key_char: Some(text),
                modifiers,
            },
            is_held: false,
            prefer_character_input: true,
        }));
    }

    /// Called from WndProc on `WM_IME_STARTCOMPOSITION`: position the IME
    /// composition window at the caret (so the candidate/composition popup
    /// hugs the text cursor instead of defaulting to the window origin).
    ///
    /// Queries the gpui input handler's `selected_text_range` →
    /// `bounds_for_range(caret..caret)` → caret bounds (logical px) →
    /// scale to physical → `ImmSetCompositionWindow(CPS_POSITION)`.
    pub(crate) fn handle_ime_start_composition(&self) {
        let himc = unsafe { ImmGetContext(self.hwnd) };
        if himc.is_invalid() {
            return;
        }
        let mut handler_opt = self.input_handler.borrow_mut().take();
        let pt = if let Some(h) = handler_opt.as_mut() {
            h.selected_text_range(true)
                .map(|sel| sel.range.end)
                .and_then(|caret| h.bounds_for_range(caret..caret))
                .map(|b| {
                    let scale = self.scale_factor;
                    POINT {
                        x: (b.origin.x.as_f32() * scale) as i32,
                        y: (b.origin.y.as_f32() * scale) as i32,
                    }
                })
        } else {
            None
        };
        *self.input_handler.borrow_mut() = handler_opt;
        if let Some(pt) = pt {
            let cf = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: pt,
                rcArea: RECT::default(),
            };
            unsafe {
                let _ = ImmSetCompositionWindow(himc, &cf);
            }
        }
        unsafe {
            let _ = ImmReleaseContext(self.hwnd, himc);
        }
    }

    /// Called from WndProc on WM_DESTROY: fire the one-shot `on_close`.
    ///
    /// Extract the callback into a local *before* calling it: the `RefMut`
    /// from `borrow_mut()` must be released at the `;` so that when `cb()`
    /// runs and may drop this `Win32Window` (→ `Drop::drop` → reentrant
    /// `borrow_mut`), the cell isn't still borrowed. The scrutinee-temporary
    /// form `if let Some(cb) = cell.borrow_mut().take() { cb(); }` keeps the
    /// `RefMut` alive across `cb()` and panics with "already borrowed".
    pub(crate) fn fire_close(&self) {
        let cb = self.on_close.borrow_mut().take();
        if let Some(cb) = cb {
            cb();
        }
    }
}

impl HasWindowHandle for Win32Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.hwnd.0 as isize)
            .unwrap_or(NonZeroIsize::new(1).unwrap());
        let handle = Win32WindowHandle::new(hwnd);
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

impl HasDisplayHandle for Win32Window {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(unsafe {
            DisplayHandle::borrow_raw(RawDisplayHandle::Windows(WindowsDisplayHandle::new()))
        })
    }
}

impl gpui::PlatformWindow for Win32Window {
    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::default()
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(Bounds::default())
    }

    fn content_size(&self) -> Size<Pixels> {
        let physical = self.physical_content_size();
        Size {
            width: gpui::px(physical.width.0 as f32 / self.scale_factor),
            height: gpui::px(physical.height.0 as f32 / self.scale_factor),
        }
    }

    fn resize(&mut self, _size: Size<Pixels>) {}

    fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::default()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        None
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.last_mouse_position.get()
    }

    fn modifiers(&self) -> Modifiers {
        self.current_modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        Capslock::default()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        *self.input_handler.borrow_mut() = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.input_handler.borrow_mut().take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        None
    }

    fn activate(&self) {
        *self.active.borrow_mut() = true;
    }

    fn is_active(&self) -> bool {
        *self.active.borrow()
    }

    fn is_hovered(&self) -> bool {
        false
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::default()
    }

    fn set_title(&mut self, title: &str) {
        *self.title.borrow_mut() = title.to_string();
    }

    fn set_background_appearance(&self, _appearance: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {}

    fn is_fullscreen(&self) -> bool {
        false
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        *self.on_request_frame.borrow_mut() = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        *self.on_input.borrow_mut() = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.on_active_status_change.borrow_mut() = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.on_hover_status_change.borrow_mut() = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        *self.on_resize.borrow_mut() = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        *self.on_moved.borrow_mut() = Some(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        *self.on_should_close.borrow_mut() = Some(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        *self.on_hit_test_window_control.borrow_mut() = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        *self.on_close.borrow_mut() = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        *self.on_appearance_changed.borrow_mut() = Some(callback);
    }

    fn draw(&self, scene: &Scene) {
        let size = self.physical_content_size();
        let in_sizemove = self.in_sizemove.get();
        let draw_start = std::time::Instant::now();
        // catch_unwind：拉伸时若 renderer.draw panic（如 RefCell 重入 borrow、
        // 或 vulkano 内部 panic），不让它 unwind 杀死进程，而是记录后标 recreate
        // 下帧重试。把崩溃变成可诊断的日志。
        let mut renderer = self.renderer.borrow_mut();
        renderer.set_sizemove(in_sizemove);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            renderer.draw(scene, size)
        }));
        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                log::error!("vulkan draw failed: {e:?}");
                // 标 recreate 让下帧重建 swapchain。
                renderer.resize(self.physical_content_size());
            }
            Err(p) => {
                log::error!(
                    "vulkan draw panicked: {}",
                    p.downcast_ref::<&'static str>().copied().unwrap_or("<unknown>")
                );
                renderer.resize(self.physical_content_size());
            }
        }
        // 关键：renderer 内部若标了 recreate（如 present flush 因 surface 变化失败）
        // 或有 pending 防抖尺寸，必须再触发一帧去消费它——否则用户停手后无 WM_SIZE
        // → needs_redraw 不被 handle_resize 置位 → gpui 不 dirty 不 needs_present →
        // 不调 present → recreate 永不消费（"得点按钮才更新界面"的真因）。这里 draw
        // 后检查 renderer 是否还要再来一帧，若是则置 needs_redraw，下个 per-tick
        // request_frame 见 force_render=true → draw+present → 消费 recreate。
        if renderer.needs_another_frame() {
            self.needs_redraw.set(true);
        }
    }

    fn sprite_atlas(&self) -> std::sync::Arc<dyn PlatformAtlas> {
        self.renderer.borrow().atlas()
    }


    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    #[cfg(target_os = "windows")]
    fn get_raw_handle(&self) -> HWND {
        self.hwnd
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}
}

impl Drop for Win32Window {
    fn drop(&mut self) {
        // Clear the user-data pointer so WndProc stops forwarding to us.
        unsafe {
            let _ = SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
        }
        // Fire one-shot close callback if not already fired. Extract into a
        // local first so the `RefMut` is released before calling `cb` (which
        // could re-enter `Drop` / `fire_close` on nested windows).
        let cb = self.on_close.borrow_mut().take();
        if let Some(cb) = cb {
            cb();
        }
    }
}

/// Module-level WndProc: looks up the window via `GWLP_USERDATA` and forwards
/// size/close/destroy messages; everything else goes to `DefWindowProcW`.
pub unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Retrieve the window pointer (null for messages before we set it).
    let ptr =
        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Win32Window;

    match msg {
        WM_SIZE => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_resize(lparam) };
            }
            LRESULT(0)
        }
        WM_ENTERSIZEMOVE => {
            if !ptr.is_null() {
                unsafe { (*ptr).in_sizemove.set(true) };
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_EXITSIZEMOVE => {
            if !ptr.is_null() {
                let w = unsafe { &*ptr };
                w.in_sizemove.set(false);
                // 拖动结束：强制 recreate 到最终尺寸（surface 稳定，不会 segfault）。
                w.renderer.borrow_mut().resize(w.physical_content_size());
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            let proceed = if !ptr.is_null() {
                unsafe { (*ptr).handle_should_close() }
            } else {
                true
            };
            if proceed {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                unsafe { (*ptr).fire_close() };
            }
            // 最后一个窗口销毁：置退出标志 + PostQuitMessage。**不在 wndproc
            // 里 ExitProcess**——user32 重入/锁会卡住（实测执行了但进程残留）。
            // 消息循环的 tick 检测到 EXITING 后在循环上下文 ExitProcess 兜底。
            let remaining = crate::backend::ACTIVE_WINDOWS.fetch_sub(
                1,
                std::sync::atomic::Ordering::SeqCst,
            );
            if remaining == 1 {
                crate::backend::EXITING.store(true, std::sync::atomic::Ordering::SeqCst);
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_left_button(true, wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_left_button(false, wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_mouse_move(wparam, lparam) };
            }
            LRESULT(0)
        }
        // WM_MOUSEWHEEL (0x020A): feed gpui a `ScrollWheel` event so
        // `overflow_y_scroll` containers (ScrollView) actually scroll and
        // their scrollbar thumbs move. Without this arm the wheel was
        // silently dropped by DefWindowProc and scrolling never happened.
        WM_MOUSEWHEEL => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_mouse_wheel(wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_key_down(wparam, lparam) };
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYUP => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_key_up(wparam) };
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // WM_CHAR carries the actual typed character (from TranslateMessage
        // for ASCII, or from TSF-based IMEs for CJK). This is the single text
        // insertion path → handle_char → replace_text_in_range.
        // control keys with no key_char are dispatched via WM_KEYDOWN only.
        WM_CHAR => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_char(wparam) };
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_IME_COMPOSITION => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_ime_composition(lparam) };
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // 0x010D = WM_IME_STARTCOMPOSITION：定位 IME 组合窗到光标处。
        // （windows crate 0.61 未导出该常量名，用数值。）
        0x010D => {
            if !ptr.is_null() {
                unsafe { (*ptr).handle_ime_start_composition() };
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // WM_POINTER* (touch/pen): forward to the touch module, which
        // synthesizes `PlatformInput::Touch` events. Module is injected so
        // touch logic stays out of the main WndProc.
        _ if crate::touch::is_pointer_message(msg) => {
            if !ptr.is_null() {
                if let Some(result) = unsafe { crate::touch::handle_pointer(ptr, msg, wparam.0 as usize) } {
                    return LRESULT(result);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // WM_SETFOCUS / WM_KILLFOCUS / WM_IME_ENDCOMPOSITION: gpui manages
        // focus via FocusHandle::focus(); let DefWindowProc do default IME
        // bookkeeping.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
