//! calloop-backed event loop glue for the Win32 dev stack.
//!
//! `Win32Platform::run` drives a `calloop::EventLoop` whose per-tick callback
//! pumps the Win32 message queue and requests a frame on each live window.
//! The dispatcher's task queue is a `calloop::channel` source (replacing the
//! previous `PostMessageW(WM_DISPATCH)` dual-wake — §3.6 single-host), and
//! `dispatch_after` is a one-shot `calloop::timer::Timer` source.
//!
//! NOTE on the §3.6.1 "MsgWaitForMultipleObjects" ideal: calloop's Windows
//! poller is socket/event-handle based and cannot block on the Win32 message
//! queue. A true `MsgWaitForMultipleObjectsEx` integration would require a
//! custom `EventSource` that bypasses calloop's poller — deferred to the
//! `objectui-wayland` backend, where the wayland socket is a natural fit for
//! calloop's fd-based poller. For the Win32 dev stack, messages are pumped in
//! the per-tick callback at the loop's idle wakeup rate (~60fps), which is
//! ample for the M1 red-screen test.

use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT,
};

/// Pump all pending Win32 messages for the calling thread. Returns `true` if
/// `WM_QUIT` was observed (the loop should stop).
pub fn pump_messages() -> bool {
    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        if msg.message == WM_QUIT {
            return true;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    false
}
