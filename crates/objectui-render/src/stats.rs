//! 单帧渲染统计（FrameStats）——HUD/日志/性能分析用。

/// 单帧渲染统计（`ObjectRenderer::take_frame_stats()` 消费，取出后清零）。
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    /// 矩形图元数。
    pub quads: u32,
    /// 阴影图元数。
    pub shadows: u32,
    /// 路径图元数。
    pub paths: u32,
    /// 文字 sprite 数（单色）。
    pub mono_sprites: u32,
    /// 彩色 sprite 数（图片/图标）。
    pub polychrome_sprites: u32,
    /// backdrop 模糊数。
    pub backdrop_filters: u32,
    /// GPU draw call 数。
    pub draw_calls: u32,
    /// 渲染器 draw 耗时（微秒，不含 UI 构建/布局）。
    pub frame_time_us: u32,
}
