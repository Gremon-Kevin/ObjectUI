//! objectui-win32 — Windows (Win32) platform backend for GPUI.
//!
//! Dev path for Windows 11 (see DESIGN.md §3.9). Target platform remains
//! `objectui-wayland`; this backend exists so M1 (red screen) can be developed
//! and debugged on the user's Windows machine before the wayland port.
//!
//! Implements `gpui::Platform` by wrapping raw Win32 (HWND + message pump)
//! and handing the HWND to `objectui-vulkano` for `VkSurfaceKHR` creation.
//! The Win32 message queue is polled as a `calloop` source (§3.6 single-host).

mod backend;
mod dispatcher;
mod event_loop;
pub mod touch;
mod window;

pub use backend::Win32Platform;
pub use dispatcher::Win32Dispatcher;
pub use window::Win32Window;
