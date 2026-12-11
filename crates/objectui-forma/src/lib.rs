//! FormaOS platform backend for ObjectUI.
//!
//! 唯一职责：把 `objectui-core::platform` 的三个 trait（`Platform` /
//! `PlatformDisplay` / `PlatformWindow`）落到 Forma 的原生主干上：
//!
//! - `PlatformWindow` → `libwire`（`surface::CREATE/ATTACH/COMMIT` +
//!   `seat` 输入事件）；窗口像素由本 crate 的 CPU 光栅器（`render`）把
//!   `Scene` 画进 ShmRegion，再 `COMMIT` 交给 compd 合成。
//! - `PlatformDisplay` → compd 的输出枚举（当前单输出 1920×1080）。
//! - 文本 → cosmic-text shaping + swash 光栅（纯 CPU），与
//!   `objectui-vulkano::VulkanTextSystem` 同源，但不需要 Vulkan。
//!
//! 目标平台之外的构建（宿主 `cargo check`）不参与：整个实现只在
//! `target_os = "forma"` 下编译，避免把 libwire/libsystem 的链接要求
//! 带进宿主工具链。

#[cfg(target_os = "forma")]
mod atlas;
#[cfg(target_os = "forma")]
mod display;
#[cfg(target_os = "forma")]
mod keyboard;
#[cfg(target_os = "forma")]
mod list;
#[cfg(target_os = "forma")]
mod platform;
#[cfg(target_os = "forma")]
mod render;
#[cfg(target_os = "forma")]
mod text;
#[cfg(target_os = "forma")]
mod window;

#[cfg(target_os = "forma")]
pub use platform::FormaPlatform;
pub use platform::GreetOp;
pub use platform::{GreetPhase, GreetState};
/// 输出缩放（1.0 / 1.25 / 1.5 …，§4.1）：合成器 `output::INFO` 报的值。
#[cfg(target_os = "forma")]
pub use platform::scale as output_scale;
pub use platform::WinInfo;
#[cfg(target_os = "forma")]
pub use text::FormaTextSystem;
#[cfg(target_os = "forma")]
pub use window::set_raw_key_sink;
pub use window::set_drop_sink;
pub use window::set_drag_end_sink;
/// 落点侧：指针当下是否正拖着东西悬在本窗上（`EV_DRAG_OVER`）。
/// 高亮层由应用自己的 ObjectUI 视图画，见 `window.rs` 的 `DRAG_OVER`。
pub use window::drag_over;
/// 最近一次指针位置（窗口局部坐标）：右键菜单落点、按指针算 hover 行。
pub use window::pointer_pos;

/// 非 Forma 目标：本 crate 不提供服务，保留一个空导出避免 workspace
/// 成员在宿主上编译失败。
#[cfg(not(target_os = "forma"))]
pub fn unsupported_platform() {}
