//! Icon widget — 支持两种内容源：
//! 1. `glyph`（v0 兼容）：渲染一个文字字符（如 "★"）。
//! 2. `svg_bytes`（推荐）：渲染 SVG 图像（走 core 的 resvg 光栅化 + polychrome
//!    管线），替代文字字符图标（用户要求：图标不再用文字字符）。
//!    SVG 位图按 key 进程级缓存（渲染一次，之后零开销复用）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use objectui_core as gpui;
use gpui::{
    img, AnyElement, Div, Hsla, IntoElement, ParentElement, RenderImage, Role, SharedString,
    Styled, StyledText, SvgRenderer, div, px,
};

fn svg_renderer() -> &'static SvgRenderer {
    static R: OnceLock<SvgRenderer> = OnceLock::new();
    // 图标专用渲染器：不加载系统字体库（usvg 的 SYSTEM_FONT_DB ~48MB——
    // 图标 SVG 无 <text>，用不到字体）。
    R.get_or_init(|| SvgRenderer::without_system_fonts(Arc::new(())))
}

/// 进程级 SVG → RenderImage 缓存（key = 资产路径）。
fn svg_image(key: &str, bytes: &[u8]) -> Arc<RenderImage> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<RenderImage>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().unwrap().get(key) {
        return hit.clone();
    }
    let rendered = svg_renderer()
        .render_single_frame(bytes, 1.0)
        .expect("render svg icon");
    cache
        .lock()
        .unwrap()
        .insert(key.to_string(), rendered.clone());
    rendered
}

pub struct Icon {
    glyph: SharedString,
    svg_key: Option<SharedString>,
    svg_bytes: Option<Vec<u8>>,
    size: f32,
    fg: Option<Hsla>,
}

impl Icon {
    pub fn new(glyph: impl Into<SharedString>) -> Self {
        Self { glyph: glyph.into(), svg_key: None, svg_bytes: None, size: 20., fg: None }
    }

/// SVG 内容源：`key` 用于进程级缓存（通常传资产相对路径），`bytes` 是
/// SVG 文件内容（由 interp 按 base_dir 读取后传入）。
pub fn svg_bytes(mut self, key: impl Into<SharedString>, bytes: Vec<u8>) -> Self {
    self.svg_key = Some(key.into());
    self.svg_bytes = Some(bytes);
    self
}

    pub fn size(mut self, s: f32) -> Self {
        self.size = s.max(8.);
        self
    }

    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.fg.get_or_insert(theme.color.fg);
        self
    }
}

impl IntoElement for Icon {
    type Element = AnyElement;

    fn into_element(self) -> Self::Element {
        let fg = self.fg.unwrap_or(gpui::black());
        let s = self.size;
        // SVG 源：渲染为 RenderImage → img 元素（polychrome 管线）。
        if let (Some(key), Some(bytes)) = (self.svg_key, self.svg_bytes) {
            let image = svg_image(&key, &bytes);
            let _ = Role::Image;
            return div()
                .w(px(s))
                .h(px(s))
                .flex()
                .items_center()
                .justify_center()
                .child(img(image).size_full())
                .into_any_element();
        }
        // glyph 兼容分支（v0 文字字符）。
        let _ = Role::Image;
        div()
            .w(px(s))
            .h(px(s))
            .flex()
            .items_center()
            .justify_center()
            .text_color(fg)
            .text_size(px(s))
            .child(StyledText::new(self.glyph))
            .into_any_element()
    }
}

/// 内置 SVG 图标（kit 资产 include_bytes）——控件内部符号（✓/×/箭头等）
/// 不再用文字字符渲染（用户要求）。
pub(crate) fn builtin_icon(key: &'static str, svg: &'static [u8], size: f32) -> AnyElement {
    Icon::new("")
        .svg_bytes(SharedString::from(key), svg.to_vec())
        .size(size)
        .into_element()
}
