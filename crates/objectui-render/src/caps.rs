//! 后端能力位（caps）——业务层据此决定是否启用某特效/降级。

/// 渲染后端标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RendererBackend {
    #[default]
    /// 未知/未实现（默认构造）。
    Unknown,
    /// Vulkan（当前唯一实现）。
    Vulkan,
    /// Metal（macOS，未来）。
    Metal,
    /// Direct3D 12（Windows，未来）。
    Dx12,
    /// Headless（测试/离屏）。
    Headless,
}

/// 后端能力位。`ObjectRenderer::caps()` 返回；业务层据此启用/降级特效。
#[derive(Clone, Copy, Debug, Default)]
pub struct RendererCaps {
    pub backend: RendererBackend,
    /// 路径填充（圆角矩形等 Path 图元）。
    pub supports_paths: bool,
    /// backdrop-filter 高斯模糊。
    pub supports_backdrop_blur: bool,
    /// 彩色图片/图标（PolychromeSprite）。
    pub supports_polychrome: bool,
    /// 渐变填充（预留——实现后置 true）。
    pub supports_gradients: bool,
    /// 图集纹理上限（bytes；0 = 未知）。
    pub max_texture_size: u32,
    /// 单帧 backdrop 数量上限（当前实现取 8）。
    pub max_backdrop_filters: u32,
}
