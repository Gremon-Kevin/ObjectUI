//! ObjectAtlas — ObjectUI 图集抽象（DESIGN §3.11 / §3.7 契约）。

use objectui_core::{AtlasTile, PlatformAtlas, Result};

/// ObjectUI 图集抽象：字形/图像上传到 GPU 图集并取 tile。
///
/// `objectui-vulkano` 的 `VulkanAtlas` 实现。**继承** `PlatformAtlas`
/// （core Internal）——不复制其方法，`get_or_insert_with`/`remove` 保持
/// 原语义；本 trait 补 Public 语义的显式上传接口（`upload_glyph` 是
/// DESIGN §3.7 契约）与容量查询。
pub trait ObjectAtlas: PlatformAtlas {
    /// 上传字形位图（RGBA，宽×高），返回图集 tile（含 uv/尺寸/图集索引）。
    fn upload_glyph(&self, width: u32, height: u32, data: &[u8]) -> Result<AtlasTile>;

    /// 上传任意图像（RGBA，宽×高），返回 tile。
    fn upload_image(&self, width: u32, height: u32, data: &[u8]) -> Result<AtlasTile>;

    /// 当前图集已用字节数（调试/容量告警；0 = 未实现）。
    fn used_bytes(&self) -> usize {
        0
    }
}
