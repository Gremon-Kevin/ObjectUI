//! objectui-vulkano
//!
//! Vulkan renderer backend for GPUI via `vulkano`. Implements the
//! `PlatformHeadlessRenderer` / atlas / glyph raster surface expected by GPUI,
//! targeting Vulkan directly (no wgpu / Blade / Metal indirection).
//!
//! See DESIGN §3.3.

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

mod atlas;
mod device;
mod path_pipeline;
mod pipeline;
mod platform_text_system;
mod renderer;
mod text_system;
mod textured_pipeline;

pub use device::VulkanDevice;
pub use platform_text_system::VulkanTextSystem;
pub use renderer::VulkanRenderer;
