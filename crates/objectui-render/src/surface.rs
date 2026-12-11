//! ObjectSurface — 渲染器持有的渲染表面视图（DESIGN §3.11）。

use objectui_core::{DevicePixels, Size};

/// 渲染器持有的渲染表面视图（swapchain 抽象）。
///
/// **范围收敛**：§3.11 明确 surface *构造* 是平台相关的、有意不抽象
/// （`Surface::from_win32` / `Surface::from_wayland` 由平台窗口调用）。本
/// trait 只暴露渲染器对表面的**运行时行为**（尺寸/可绘制态），供调试与
/// 窗口状态判断（如最小化时跳帧）。
pub trait ObjectSurface {
    /// 当前表面物理尺寸（设备像素）。
    fn physical_size(&self) -> Size<DevicePixels>;

    /// 表面是否处于可绘制状态（窗口最小化/隐藏等返回 false；默认 true）。
    fn drawable(&self) -> bool {
        true
    }
}
