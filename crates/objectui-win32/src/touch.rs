//! Touchscreen support for the Win32 platform backend (M7.1).
//!
//! Injected as a module: the main `wnd_proc` forwards `WM_POINTER*` messages
//! here, which synthesize gpui `PlatformInput::Touch(TouchEvent)` events and
//! feed them to the same `on_input` callback used by mouse/keyboard.
//!
//! # Why WM_POINTER (not WM_TOUCH)
//!
//! `WM_POINTER` (0x0245..0x0247) is the modern Win32 pointer API: it covers
//! touch, pen, and trackpad uniformly, needs no `RegisterTouchWindow`, and
//! `GetPointerInfo` returns screen-space pixel coordinates directly. The
//! legacy `WM_TOUCH` (0x0240) path requires registration and gives 0.01px
//! quantized coordinates; it is deferred.
//!
//! # Coordinate pipeline
//!
//! `GetPointerInfo` → `POINTER_INFO.ptPixelLocation` (screen px) →
//! `ScreenToClient(hwnd, &mut pt)` (client px) → divide by `scale_factor`
//! (DPI-aware logical px) → `Point<Pixels>` → `TouchEvent`.

use objectui_core as gpui;
use gpui::{PlatformInput, Point, TouchEvent, TouchId, TouchPhase, px};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::Pointer::{GetPointerInfo, POINTER_INFO};

use crate::window::Win32Window;

// WM_POINTER message constants (Win32, not all exported by windows 0.61).
const WM_POINTERUPDATE: u32 = 0x0245;
const WM_POINTERDOWN: u32 = 0x0246;
const WM_POINTERUP: u32 = 0x0247;

/// Returns `true` if `msg` is a pointer message this module handles.
pub fn is_pointer_message(msg: u32) -> bool {
    matches!(msg, WM_POINTERUPDATE | WM_POINTERDOWN | WM_POINTERUP)
}

/// Handle a `WM_POINTER*` message. Returns `Some(LRESULT(0))` when handled
/// (message consumed); `None` to let `DefWindowProc` run.
///
/// `wparam` low word = pointer id (per Win32 pointer message contract).
pub unsafe fn handle_pointer(ptr: *mut Win32Window, msg: u32, wparam: usize) -> Option<isize> {
    if ptr.is_null() {
        return None;
    }
    let win = &*ptr;
    let pointer_id = (wparam & 0xFFFF) as u32;

    let mut info: POINTER_INFO = Default::default();
    // windows 0.61: GetPointerInfo returns Result<()>.
    let ok = unsafe { GetPointerInfo(pointer_id, &mut info) };
    if ok.is_err() {
        return Some(0);
    }

    // Screen → client coordinates. ScreenToClient lives in the Gdi module
    // in windows 0.61 (relocated out of WindowsAndMessaging).
    let mut pt = info.ptPixelLocation;
    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(win.hwnd, &mut pt) };
    let scale = win.scale_factor.max(0.0001);
    let position = Point::new(px(pt.x as f32 / scale), px(pt.y as f32 / scale));

    let phase = match msg {
        WM_POINTERDOWN => TouchPhase::Started,
        WM_POINTERUP => TouchPhase::Ended,
        _ => TouchPhase::Moved,
    };
    let event = TouchEvent {
        id: TouchId(pointer_id as u64),
        phase,
        position,
        force: None,
    };
    if let Some(cb) = win.on_input.borrow_mut().as_mut() {
        cb(PlatformInput::Touch(event));
    }
    Some(0)
}
