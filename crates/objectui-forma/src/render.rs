//! `Scene` → 像素（CPU 光栅）。
//!
//! 覆盖 dock 实际会用到的图元：圆角矩形/边框/渐变底色、阴影、下划线、
//! 单色字形、彩色图像、裁剪层。旋转/子像素渲染暂按轴对齐处理；路径
//! （SVG 图标）用三角面近似填充平均色。

use std::sync::Arc;

use objectui_core as gpui;
use gpui::{PaintOperation, Primitive};
use gpui::{
    Background, Bounds, ContentMask, Corners, DevicePixels, Hsla, ScaledPixels, Scene,
    TransformationMatrix,
};
use tiny_skia::{
    FillRule, FilterQuality, IntSize, LinearGradient, Mask, Paint, Path, PathBuilder, Pattern, Pixmap,
    PixmapPaint, Point as SkPoint, Rect as SkRect, Shader, SpreadMode, Transform,
};

use crate::atlas::FormaAtlas;

/// 窗口底色：compd 的桌面底色（与 desktop 的 `C_BG=0x00101014` 对齐）。
pub const BG: (u8, u8, u8) = (0x10, 0x10, 0x14);

pub struct Renderer {
    atlas: Arc<FormaAtlas>,
    /// 显示列表编码器：同一份 Scene 既能本地光栅，也能交给 compd 画。
    encoder: crate::list::Encoder,
    pixmap: Pixmap,
    size: IntSize,
    /// StartLayer 裁剪的位掩码缓存（key = 裁剪矩形）。
    clip_mask: Option<Mask>,
    clip_mask_key: Option<SkRect>,
}

fn bg_alpha(bg: &Background) -> f32 {
    // 只有 Debug 暴露 alpha: `Solid(Hsla { .. a: x })`。
    let s = format!("{:?}", bg);
    let i = match s.rfind("a: ") { Some(i) => i + 3, None => return 1.0 };
    s[i..s.len().saturating_sub(2)].trim().parse().unwrap_or(1.0)
}

fn primitive_bounds(p: &Primitive) -> Option<(f32, f32, f32, f32)> {
    match p {
        Primitive::Quad(q) => { let b = rect_of(&q.bounds); Some((b.left(), b.top(), b.right(), b.bottom())) }
        _ => None,
    }
}

impl Renderer {
    pub fn new(atlas: Arc<FormaAtlas>, width: u32, height: u32) -> Option<Self> {
        let size = IntSize::from_wh(width, height)?;
        let pixmap = Pixmap::new(width, height)?;
        let encoder = crate::list::Encoder::new(atlas.clone());
        Some(Self {
            atlas,
            encoder,
            pixmap,
            size,
            clip_mask: None,
            clip_mask_key: None,
        })
    }

    /// 编码一帧为显示列表（compd 负责光栅）。None = 有图元不认识/图集缺失。
    pub fn encode(&mut self, scene: &Scene) -> Option<Vec<u8>> {
        self.encoder.encode(scene, self.size.width(), self.size.height())
    }

    /// 最近一次 encode 的 op 分片（偏移/长度/包围盒），用于算 damage。
    pub fn spans(&self) -> &Vec<(u32, u32, [f32; 4])> {
        &self.encoder.spans
    }

    /// 最近一次 encode 里真正带走像素的贴图数（0 = 字形缓存全命中）。
    pub fn uploads(&self) -> usize {
        self.encoder.uploads
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some(size) = IntSize::from_wh(width, height) {
            if let Some(pixmap) = Pixmap::new(width, height) {
                self.pixmap = pixmap;
                self.size = size;
                // compd 侧的光栅器尺寸一变就重建，贴图缓存全丢。
                self.encoder.forget_textures();
            }
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.size.width(), self.size.height())
    }

    /// 把一帧 `Scene` 画进内部缓冲，返回 premultiplied RGBA bytes。
    pub fn draw(&mut self, scene: &Scene) -> &[u8] {
        self.pixmap
            .fill(tiny_skia::Color::from_rgba8(BG.0, BG.1, BG.2, 255));

        let mut clip: Option<SkRect> = SkRect::from_xywh(
            0.0,
            0.0,
            self.size.width() as f32,
            self.size.height() as f32,
        );
        let mut clip_stack: Vec<Option<SkRect>> = Vec::new();

        for op in &scene.paint_operations {

            match op {
                PaintOperation::StartLayer(bounds) => {
                    clip_stack.push(clip);
                    // 亚像素文字：gpui 的 text run 层宽是 shaping 出来的 advance 和，
                    // 可能是小数。直接按整数像素裁会切掉最后一个字的墨迹
                    // （"工作台" 曾被切成 "工作"、terminal 变成 teng）。层裁剪
                    // 往外放 1px 不影响布局，只是不把字形边缘吃掉。
                    let b0 = rect_of(bounds);
                    let b = SkRect::from_ltrb(b0.left() - 1.0, b0.top() - 1.0, b0.right() + 1.0, b0.bottom() + 1.0).unwrap_or(b0);
                    clip = intersect(clip, Some(b));
                }
                PaintOperation::EndLayer => {
                    clip = clip_stack.pop().flatten();
                }
                PaintOperation::PushTransform(_) | PaintOperation::PopTransform => {}
                PaintOperation::Primitive(p) => {

                    if clip.is_some_and(|c| c.width() <= 0.0 || c.height() <= 0.0) {
                        continue;
                    }
                    self.draw_primitive(p, clip);
                }
            }
        }

        self.pixmap.data()
    }

    fn draw_primitive(&mut self, primitive: &Primitive, clip: Option<SkRect>) {
        match primitive {
            Primitive::Quad(q) => {
                let bounds = rect_of(&q.bounds);
                let radii = corner_radii(&q.corner_radii, 1.0);
                // 边框：外圈填 border_color，再内缩填背景。
                let bw = [
                    q.border_widths.top.as_f32(),
                    q.border_widths.right.as_f32(),
                    q.border_widths.bottom.as_f32(),
                    q.border_widths.left.as_f32(),
                ];
                if bw.iter().any(|w| *w > 0.0) && q.border_color.a > 0.0 {
                    // 直边：按四条边带分别填充。绝不能先填整个外框再用透明背景
                    // “盖回来”——透明不会擦除，结果整块都是边框色（dock 曾被
                    // 1px 顶边染成一片）。
                    if radii.iter().all(|r| *r <= 0.5) {
                        let c = color_of(q.border_color);
                        if bw[0] > 0.0 {
                            if let Some(r) = SkRect::from_ltrb(bounds.left(), bounds.top(), bounds.right(), bounds.top() + bw[0]) {
                                self.fill_rect(r, c, clip);
                            }
                        }
                        if bw[2] > 0.0 {
                            if let Some(r) = SkRect::from_ltrb(bounds.left(), bounds.bottom() - bw[2], bounds.right(), bounds.bottom()) {
                                self.fill_rect(r, c, clip);
                            }
                        }
                        if bw[3] > 0.0 {
                            if let Some(r) = SkRect::from_ltrb(bounds.left(), bounds.top() + bw[0], bounds.left() + bw[3], bounds.bottom() - bw[2]) {
                                self.fill_rect(r, c, clip);
                            }
                        }
                        if bw[1] > 0.0 {
                            if let Some(r) = SkRect::from_ltrb(bounds.right() - bw[1], bounds.top() + bw[0], bounds.right(), bounds.bottom() - bw[2]) {
                                self.fill_rect(r, c, clip);
                            }
                        }
                        let Some(inner) = SkRect::from_ltrb(
                            bounds.left() + bw[3],
                            bounds.top() + bw[0],
                            bounds.right() - bw[1],
                            bounds.bottom() - bw[2],
                        ) else {
                            return;
                        };
                        if bg_alpha(&q.background) > 0.0 {
                            if let Some(path) = rounded_path(inner, [0.0; 4]) {
                                self.fill_background(&path, &q.background, inner, clip);
                            }
                        }
                        return;
                    }
                    // gpui 的边框是**内容之后**单独一遍 Quad（四条边各一条，
                    // bounds 都是整块）。圆角时若把整块 path 填成边框色，会把
                    // 子元素（卡片图标/文字）全盖掉——应用卡曾整块变成 0x24262e。
                    // 无背景的纯边框 Quad 必须描边成环，不能实心填充。
                    if bg_alpha(&q.background) <= 0.0 && q.border_color.a > 0.0 {
                        let w = bw[0].max(bw[1]).max(bw[2]).max(bw[3]);
                        if w > 0.0 {
                            if let Some(path) = rounded_path(bounds, radii) {
                                self.stroke_path(&path, color_of(q.border_color), w, clip);
                            }
                        }
                        return;
                    }
                    if let Some(path) = rounded_path(bounds, radii) {
                        self.fill_path(&path, color_of(q.border_color), clip, None);
                    }
                    let Some(inner) = SkRect::from_ltrb(
                        bounds.left() + bw[3],
                        bounds.top() + bw[0],
                        bounds.right() - bw[1],
                        bounds.bottom() - bw[2],
                    ) else {
                        return;
                    };
                    let inner_radii = [
                        (radii[0] - bw[0]).max(0.0),
                        (radii[1] - bw[1]).max(0.0),
                        (radii[2] - bw[2]).max(0.0),
                        (radii[3] - bw[3]).max(0.0),
                    ];
                    if bg_alpha(&q.background) > 0.0 {
                        if let Some(path) = rounded_path(inner, inner_radii) {
                            self.fill_background(&path, &q.background, inner, clip);
                        }
                    }
                    return;
                }
                if let Some(path) = rounded_path(bounds, radii) {
                    self.fill_background(&path, &q.background, bounds, clip);
                }
            }
            Primitive::Shadow(s) => {
                let bounds = rect_of(&s.bounds);
                let radii = corner_radii(&s.element_corner_radii, 1.0);
                let color = color_of(s.color);
                let blur = s.blur_radius.as_f32().max(0.0);
                self.fill_shadow(bounds, radii, color, blur, clip);
            }
            Primitive::Underline(u) => {
                let bounds = rect_of(&u.bounds);
                self.fill_rect(bounds, color_of(u.color), clip);
            }
            Primitive::MonochromeSprite(s) => {
                self.draw_mono_sprite(&s.tile, rect_of(&s.bounds), Some(s.color), clip);
            }
            Primitive::SubpixelSprite(s) => {
                self.draw_mono_sprite(&s.tile, rect_of(&s.bounds), Some(s.color), clip);
            }
            Primitive::PolychromeSprite(s) => {
                self.draw_poly_sprite(&s.tile, rect_of(&s.bounds), s.opacity, clip);
            }
            Primitive::Path(p) => {
                // 三角面近似：按路径底色填充所有三角形并集（SVG 图标在 dock
                // 里面积很小，形状误差可接受；后续换 lyon 做逐三角渐变）。
                let mut builder = PathBuilder::new();
                for t in p.vertices.chunks_exact(3) {
                    for (i, v) in t.iter().enumerate() {
                        let pt = SkPoint::from_xy(
                            v.xy_position.x.as_f32(),
                            v.xy_position.y.as_f32(),
                        );
                        if i == 0 {
                            builder.move_to(pt.x, pt.y);
                        } else {
                            builder.line_to(pt.x, pt.y);
                        }
                    }
                    builder.close();
                }
                if let Some(path) = builder.finish() {
                    let c = to_color(p.color.solid_color())
                        .unwrap_or(tiny_skia::Color::TRANSPARENT);
                    self.fill_path(&path, c, clip, None);
                }
            }
            Primitive::Surface(_) => {}
        }
    }

    fn fill_rect(&mut self, rect: SkRect, color: tiny_skia::Color, clip: Option<SkRect>) {
        let Some(path) = rounded_path(rect, [0.0; 4]) else { return };
        self.fill_path(&path, color, clip, None);
    }

        fn stroke_path(&mut self, path: &Path, color: tiny_skia::Color, width: f32, clip: Option<SkRect>) {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(color);
            if let Some(c) = clip {
                if !self.ensure_clip_mask(c) { return; }
            } else {
                self.clip_mask = None;
                self.clip_mask_key = None;
            }
            let mask = if clip.is_some() { self.clip_mask.as_ref() } else { None };
            let stroke = tiny_skia::Stroke { width, ..Default::default() };
            self.pixmap
                .stroke_path(path, &paint, &stroke, Transform::identity(), mask);
        }

        fn fill_path(
        &mut self,
        path: &Path,
        color: tiny_skia::Color,
        clip: Option<SkRect>,
        shader: Option<Shader>,
    ) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        match shader {
            Some(s) => paint.shader = s,
            None => paint.set_color(color),
        }
        // 真正应用 StartLayer 裁剪：位掩码乘到 alpha 上。
        if let Some(c) = clip {
            if !self.ensure_clip_mask(c) {
                return;
            }
        } else {
            self.clip_mask = None;
            self.clip_mask_key = None;
        }
        let mask = if clip.is_some() { self.clip_mask.as_ref() } else { None };
        self.pixmap
            .fill_path(path, &paint, FillRule::Winding, Transform::identity(), mask);
    }

    /// 重建裁剪掩码；同一矩形复用。
    fn ensure_clip_mask(&mut self, c: SkRect) -> bool {
        if self.clip_mask_key == Some(c) && self.clip_mask.is_some() {
            return true;
        }
        let (w, h) = (self.size.width(), self.size.height());
        let Some(mut mask) = Mask::new(w, h) else { return false };
        let path = match rounded_path(c, [0.0; 4]) {
            Some(p) => p,
            None => return false,
        };
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        self.clip_mask = Some(mask);
        self.clip_mask_key = Some(c);
        true
    }
fn fill_background(
        &mut self,
        path: &Path,
        bg: &Background,
        bounds: SkRect,
        clip: Option<SkRect>,
    ) {
        if bg.is_linear_gradient() {
            let stops = bg.gradient_colors();
            let mut colors: Vec<tiny_skia::GradientStop> = Vec::new();
            for s in stops.iter() {
                if s.percentage < 0.0 {
                    continue;
                }
                if let Some(c) = to_color(s.color) {
                    colors.push(tiny_skia::GradientStop::new(s.percentage, c));
                }
            }
            if colors.len() >= 2 {
                // 角度 0 = to top（CSS）：单位向量 (sin, -cos)。
                let angle = bg.gradient_angle().to_radians();
                let dx = angle.sin();
                let dy = -angle.cos();
                let cx = bounds.left() + bounds.width() / 2.0;
                let cy = bounds.top() + bounds.height() / 2.0;
                let half = (bounds.width().abs() * dx.abs() + bounds.height().abs() * dy.abs()) / 2.0;
                let p0 = SkPoint::from_xy(cx - dx * half, cy - dy * half);
                let p1 = SkPoint::from_xy(cx + dx * half, cy + dy * half);
                if let Some(shader) = LinearGradient::new(p0, p1, colors, SpreadMode::Pad, Transform::identity()) {
                    self.fill_path(path, tiny_skia::Color::TRANSPARENT, clip, Some(shader));
                    return;
                }
            }
        }
        self.fill_path(path, to_color(bg.solid_color()).unwrap_or(tiny_skia::Color::TRANSPARENT), clip, None);
    }

    fn fill_shadow(
        &mut self,
        bounds: SkRect,
        radii: [f32; 4],
        color: tiny_skia::Color,
        blur: f32,
        clip: Option<SkRect>,
    ) {
        let Some(path) = rounded_path(bounds, radii) else { return };
        if blur <= 0.5 {
            self.fill_path(&path, color, clip, None);
            return;
        }
        // 离屏：画实心圆角矩形 → 3 次 box blur → 作为图案叠回画布。
        let (w, h) = (self.size.width(), self.size.height());
        let Some(mut tmp) = Pixmap::new(w, h) else { return };
        {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(color);
            tmp.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
        box_blur(&mut tmp, (blur * 0.5) as usize);
        let paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: tiny_skia::BlendMode::SourceOver,
            quality: FilterQuality::Bilinear,
        };
        let _ = clip;
        self.pixmap
            .draw_pixmap(0, 0, tmp.as_ref(), &paint, Transform::identity(), None);
    }
    fn draw_mono_sprite(
        &mut self,
        tile: &gpui::AtlasTile,
        bounds: SkRect,
        color: Option<Hsla>,
        clip: Option<SkRect>,
    ) {
        let Some(src) = self.atlas.get(tile) else { return };
        let tinted = match color {
            Some(c) => tint(&src, to_color(c).unwrap_or(tiny_skia::Color::BLACK)),
            None => (*src).clone(),
        };
        self.draw_pixmap_scaled(&tinted, bounds, 1.0, clip);
    }

    fn draw_poly_sprite(
        &mut self,
        tile: &gpui::AtlasTile,
        bounds: SkRect,
        opacity: f32,
        clip: Option<SkRect>,
    ) {
        let Some(src) = self.atlas.get(tile) else { return };
        self.draw_pixmap_scaled(&src, bounds, opacity, clip);
    }

    fn draw_pixmap_scaled(&mut self, src: &Pixmap, bounds: SkRect, opacity: f32, clip: Option<SkRect>) {
        let Some(rect) = SkRect::from_xywh(bounds.left(), bounds.top(), bounds.width(), bounds.height())
        else {
            return;
        };
        let sx = bounds.width() / src.width() as f32;
        let sy = bounds.height() / src.height() as f32;
        let transform = Transform::from_translate(bounds.left(), bounds.top())
            .pre_scale(sx, sy)
            .pre_scale(1.0, 1.0);
        let mut paint = Paint::default();
        paint.shader = Pattern::new(
            src.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Nearest,
            opacity,
            transform,
        );
        paint.anti_alias = true;
        if let Some(r) = intersect(clip, Some(rect)) {
            self.pixmap.fill_rect(r, &paint, Transform::identity(), None);
        }
    }
}

fn intersect(a: Option<SkRect>, b: Option<SkRect>) -> Option<SkRect> {
    match (a, b) {
        (Some(a), Some(b)) => a.intersect(&b),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn rect_of(bounds: &Bounds<ScaledPixels>) -> SkRect {
    SkRect::from_xywh(
        bounds.origin.x.as_f32(),
        bounds.origin.y.as_f32(),
        bounds.size.width.as_f32(),
        bounds.size.height.as_f32(),
    )
    .unwrap_or_else(|| SkRect::from_ltrb(0.0, 0.0, 0.0, 0.0).unwrap())
}

fn corner_radii(c: &Corners<ScaledPixels>, scale: f32) -> [f32; 4] {
    [
        c.top_left.as_f32() * scale,
        c.top_right.as_f32() * scale,
        c.bottom_right.as_f32() * scale,
        c.bottom_left.as_f32() * scale,
    ]
}

fn to_color(c: Hsla) -> Option<tiny_skia::Color> {
    let rgba = c.to_rgb();
    tiny_skia::Color::from_rgba(rgba.r, rgba.g, rgba.b, rgba.a)
}

fn color_of(c: Hsla) -> tiny_skia::Color {
    to_color(c).unwrap_or(tiny_skia::Color::TRANSPARENT)
}

/// 圆角矩形路径（逐角半径；四角相同时走快捷分支）。
fn rounded_path(rect: SkRect, radii: [f32; 4]) -> Option<Path> {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    if radii.iter().all(|r| *r <= 0.5) {
        return Some(PathBuilder::from_rect(rect));
    }
    let max_r = (rect.width().min(rect.height()) / 2.0).max(0.0);
    let tl = radii[0].min(max_r);
    let tr = radii[1].min(max_r);
    let br = radii[2].min(max_r);
    let bl = radii[3].min(max_r);

    let mut b = PathBuilder::new();
    b.move_to(rect.left() + tl, rect.top());
    b.line_to(rect.right() - tr, rect.top());
    if tr > 0.0 {
        b.cubic_to(
            rect.right() - tr / 2.0,
            rect.top(),
            rect.right(),
            rect.top() + tr / 2.0,
            rect.right(),
            rect.top() + tr,
        );
    }
    b.line_to(rect.right(), rect.bottom() - br);
    if br > 0.0 {
        b.cubic_to(
            rect.right(),
            rect.bottom() - br / 2.0,
            rect.right() - br / 2.0,
            rect.bottom(),
            rect.right() - br,
            rect.bottom(),
        );
    }
    b.line_to(rect.left() + bl, rect.bottom());
    if bl > 0.0 {
        b.cubic_to(
            rect.left() + bl / 2.0,
            rect.bottom(),
            rect.left(),
            rect.bottom() - bl / 2.0,
            rect.left(),
            rect.bottom() - bl,
        );
    }
    b.line_to(rect.left(), rect.top() + tl);
    if tl > 0.0 {
        b.cubic_to(
            rect.left(),
            rect.top() + tl / 2.0,
            rect.left() + tl / 2.0,
            rect.top(),
            rect.left() + tl,
            rect.top(),
        );
    }
    b.close();
    b.finish()
}

/// 简单盒式模糊（3 次近似高斯），只作用于 alpha 通道。
fn box_blur(pixmap: &mut Pixmap, radius: usize) {
    if radius == 0 {
        return;
    }
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let data = pixmap.data_mut();
    let mut tmp = vec![0u8; w * h * 4];
    for _ in 0..3 {
        // 横向
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0u32; 4];
                let mut n = 0u32;
                for dx in x.saturating_sub(radius)..=(x + radius).min(w - 1) {
                    let p = (y * w + dx) * 4;
                    for k in 0..4 {
                        acc[k] += data[p + k] as u32;
                    }
                    n += 1;
                }
                let p = (y * w + x) * 4;
                for k in 0..4 {
                    tmp[p + k] = (acc[k] / n.max(1)) as u8;
                }
            }
        }
        // 纵向
        for x in 0..w {
            for y in 0..h {
                let mut acc = [0u32; 4];
                let mut n = 0u32;
                for dy in y.saturating_sub(radius)..=(y + radius).min(h - 1) {
                    let p = (dy * w + x) * 4;
                    for k in 0..4 {
                        acc[k] += tmp[p + k] as u32;
                    }
                    n += 1;
                }
                let p = (y * w + x) * 4;
                for k in 0..4 {
                    data[p + k] = (acc[k] / n.max(1)) as u8;
                }
            }
        }
    }
}

/// 用指定颜色乘 alpha 生成 tint 后的 premultiplied 图。
fn tint(src: &Pixmap, color: tiny_skia::Color) -> Pixmap {
    let w = src.width();
    let h = src.height();
    let Some(mut out) = Pixmap::new(w, h) else {
        return src.clone();
    };
    let src_data = src.data();
    let dst = out.data_mut();
    let (r, g, b, a) = (color.red(), color.green(), color.blue(), color.alpha());
    for i in 0..(w * h) as usize {
        let p = i * 4;
        let alpha = src_data[p + 3] as f32 / 255.0 * a;
        dst[p] = (r * alpha * 255.0) as u8;
        dst[p + 1] = (g * alpha * 255.0) as u8;
        dst[p + 2] = (b * alpha * 255.0) as u8;
        dst[p + 3] = (alpha * 255.0) as u8;
    }
    out
}

#[allow(dead_code)]
fn _unused(_: DevicePixels, _: ContentMask<ScaledPixels>, _: TransformationMatrix) {}
