//! objectui-wayland
//!
//! Wayland-rs client platform backend for GPUI — implements the
//! `Platform` / `PlatformWindow` / `PlatformDisplay` traits from GPUI
//! against a Wayland client connection (wl_surface / xdg_toplevel),
//! connecting to any compositor.
//!
//! This crate is **melted** from `zed/crates/gpui_linux/src/linux/wayland/`
//! (§3.3.1 "平台后端 melt 优先"). The adaptation points are:
//!   - `use objectui_core as gpui;` alias bridge (replaces `use gpui::*`)
//!   - Renderer: `objectui_vulkano` (replaces `gpui_wgpu` / blade)
//!   - zed-internal non-core deps (collections, gpui_util) kept as vendored
//!     workspace deps; portal/clipboard/DnD paths stubbed `// TODO(M2)`
//!
//! See DESIGN §3.1 (wayland-rs client path) and §3.3.1 (melt-first policy).

#![cfg(target_os = "linux")]
// NOTE: On non-Linux, this entire crate compiles to nothing (no source
// processed). All wayland deps are [target.'cfg(target_os = "linux")']-gated
// in Cargo.toml, so `cargo check --workspace` on Windows skips this crate.

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

mod client;
mod clipboard;
mod cursor;
mod display;
mod dispatcher;
mod keyboard;
mod layer_shell;
mod platform;
mod popup;
mod serial;
mod window;

// Re-export wayland client + platform items at crate root, matching the
// flat module structure (replaces gpui_linux's `pub(crate) use wayland::*` +
// `pub(crate) use platform::*` at the `crate::` level).
pub(crate) use client::*;
pub(crate) use dispatcher::*;
pub(crate) use platform::*;
pub(crate) use keyboard::*;

// 融化遗留：原 gpui_linux 的 `wayland::` 命名空间包装已展平——client.rs 直接
// 用 `crate::clipboard` / `crate::cursor` / `crate::serial` / `crate::window`
// 扁平路径，不再需要 `mod wayland` shim。

/// The public platform type: `LinuxPlatform<WaylandClient>` re-exported as
/// `WaylandPlatform` (mirrors `objectui_win32::Win32Platform`).
pub type WaylandPlatform = LinuxPlatform<WaylandClient>;

pub use client::WaylandClient;
pub use platform::LinuxPlatform;
