//! objectui-render — ObjectUI Rendering API (Public 稳定抽象边界，DESIGN §3.11)。
//!
//! 定义平台窗口调用的运行时渲染抽象：
//! - [`ObjectRenderer`]：渲染器主干（draw/resize/能力/统计/图集/表面）；
//! - [`ObjectAtlas`]：字形/图像图集上传抽象（§3.7 契约，`upload_glyph`）；
//! - [`ObjectSurface`]：渲染器持有的渲染表面视图（构造不抽象，§3.11）；
//! - [`RendererCaps`] / [`FrameStats`]：后端能力位 + 单帧渲染统计。
//!
//! `objectui-vulkano` 是当前唯一实现；未来 Metal / DX12 / objectui-myos
//! 后端实现同一组 trait，业务/UI/kit 零改动。`PlatformAtlas` /
//! `PlatformTextSystem` 从 `objectui-core` re-export，消费者只依赖本 crate
//! 即可获得完整渲染 API 面。
//!
//! Surface *构造*（`Surface::from_win32` / `Surface::from_wayland`）是平台
//! 相关的，**有意不抽象**（§3.11）——平台窗口具体构造 `VulkanRenderer` 后
//! box 成 `Box<dyn ObjectRenderer>`。

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

mod atlas;
mod caps;
mod stats;
mod surface;

pub use atlas::*;
pub use caps::*;
pub use stats::*;
pub use surface::*;

use objectui_core::{DevicePixels, Scene, Size};
use std::sync::Arc;

// Re-export the core rendering traits so `objectui-render` is the one-stop
// crate for rendering API. Consumers don't need to directly depend on
// `objectui-core`'s platform module.
pub use objectui_core::{PlatformAtlas, PlatformTextSystem};

/// Runtime renderer trait — abstracts `VulkanRenderer`'s draw-path.
///
/// Platform windows hold `RefCell<Box<dyn ObjectRenderer>>` and call
/// `draw`/`resize`/`needs_another_frame`/`set_sizemove`/`atlas` through the
/// trait. Construction (`VulkanRenderer::new(device, surface, size)`) stays
/// concrete — surface creation is platform-specific and cannot be abstracted.
///
/// `objectui-vulkano` impls this trait; future Metal / DX12 / objectui-myos
/// backends impl the same trait. The trait carries no `Send`/`Sync` bound:
/// `VulkanRenderer` holds `Rc<VulkanDevice>` and platform windows are
/// single-threaded.
///
/// 新增方法（`caps`/`take_frame_stats`/`surface`）均带默认实现——旧后端
/// 无需改动即可编译，能力/统计按需覆盖。
pub trait ObjectRenderer {
    /// Render one frame. `scene` is the gpui element tree reduced to draw
    /// instructions; `size` is the physical pixel extent.
    fn draw(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()>;

    /// Mark the swapchain for recreation (resize / draw-error recovery).
    fn resize(&mut self, size: Size<DevicePixels>);

    /// Whether another frame is needed after the last one (Mailbox present
    /// mode / settle-debounce).
    fn needs_another_frame(&self) -> bool;

    /// Win32-only: suppress presentation during the border-drag modal loop.
    /// Wayland has no modal loop; default no-op.
    fn set_sizemove(&mut self, _v: bool) {}

    /// The glyph atlas (`PlatformAtlas` trait, already abstracted in core).
    fn atlas(&self) -> Arc<dyn PlatformAtlas>;

    /// 后端能力（默认：最小编制——调用方据此降级特效，不探测不出错）。
    fn caps(&self) -> RendererCaps {
        RendererCaps::default()
    }

    /// 取并清零本帧渲染统计（默认 None = 未实现，调用方自行降级）。
    fn take_frame_stats(&mut self) -> Option<FrameStats> {
        None
    }

    /// 渲染器持有的表面视图（默认 None = 无表面信息，如 headless）。
    fn surface(&self) -> Option<&dyn ObjectSurface> {
        None
    }
}
