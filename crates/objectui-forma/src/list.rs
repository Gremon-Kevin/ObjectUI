//! Scene → 编码上下文（原来是 `surface::SUBMIT_SCENE` 的显示列表载荷）。
//!
//! 现在的分工是 Windows DWM / macOS WindowServer 那一套：**客户端自己**把
//! `scene::Op` 序列用本地 `scene::Raster` 光栅进自己的后备缓冲（redirection
//! surface，就是窗口那张 shm），只把 `surface::DAMAGE` + `surface::COMMIT`
//! 发给 compd；compd 只做「每窗一张纹理 = 一个 quad」的合成。
//!
//! 所以这个模块现在只负责两件事：
//!   1. 把 UI 绘制原语翻成 `scene::Op` 序列（`Encoder::encode`）；
//!   2. 记下每条 op 的 (偏移, 长度, 包围盒)，供 `present()` 与上一帧比对
//!      算出真正的 damage（`spans` / `op_key` 指纹）。
//!
//! 光线等价于 render.rs：边框拆边带、圆角纯边框描边成环、层裁剪外扩 1px，
//! 这些"踩过的坑"在这里都以数据形式保真表达，光栅器只需照做。

use std::sync::Arc;

use objectui_core as gpui;
use gpui::{
    Background, Bounds, Corners, Hsla, PaintOperation, Primitive, Scene, ScaledPixels,
};

use scene::{Color, Grad, Op};

use crate::atlas::FormaAtlas;

pub struct Encoder {
    atlas: Arc<FormaAtlas>,
    /// 已下发过像素的贴图：key -> 最后一次发送的帧号。
    /// 列表里同一个字形只在需要时带一次像素，其余帧只带 key——终端的
    /// 滚动缓冲一屏几千个字形，逐个带像素会把列表撑爆。
    sent: std::collections::HashMap<u32, u64>,
    frame: u64,
    /// 本帧每个 op 的 (起始偏移, 长度, 包围盒)。present 用它跟上一帧比对，
    /// 只把真正变了的图元的包围盒合并成 damage 下发。
    pub spans: Vec<(u32, u32, [f32; 4])>,
    /// 本帧真正带走像素的贴图数（诊断：字形缓存是否稳定命中）。
    pub uploads: usize,
}

impl Encoder {
    pub fn new(atlas: Arc<FormaAtlas>) -> Self {
        Encoder {
            atlas,
            sent: std::collections::HashMap::new(),
            frame: 0,
            spans: Vec::new(),
            uploads: 0,
        }
    }

    /// 编码一整帧。返回 `None` = 撞到不认识的图元，调用方退回 CPU 光栅。
    pub fn encode(&mut self, scene: &Scene, width: u32, height: u32) -> Option<Vec<u8>> {
        let _ = (width, height);
        self.frame += 1;
        if self.frame % 256 == 0 {
            let now = self.frame;
            self.sent.retain(|_, f| now - *f < 240);
        }
        let mut out: Vec<u8> = Vec::with_capacity(4096);
        self.spans.clear();
        self.uploads = 0;
        for op in &scene.paint_operations {
            let start = out.len() as u32;
            let mut bb = [0.0f32; 4];
            match op {
                PaintOperation::StartLayer(b) => {
                    let r = rect_of(b);
                    bb = [r.0, r.1, r.2, r.3];
                    // 与 render.rs 同一条：层裁剪外扩 1px，别切掉最后一字的墨迹。
                    Op::Clip { x: r.0 - 1.0, y: r.1 - 1.0, w: r.2 + 2.0, h: r.3 + 2.0 }
                        .encode(&mut out);
                }
                PaintOperation::EndLayer => Op::Unclip.encode(&mut out),
                PaintOperation::PushTransform(_) | PaintOperation::PopTransform => {}
                PaintOperation::Primitive(p) => {
                    let b = rect_of(p.bounds());
                    bb = [b.0, b.1, b.2, b.3];
                    self.primitive(p, &mut out)?;
                }
            }
            if out.len() as u32 > start {
                self.spans.push((start, out.len() as u32 - start, bb));
            }
        }
        Some(out)
    }

    /// 让所有贴图重新下发（surface 重建/尺寸变化后 compd 的贴图缓存是空的）。
    pub fn forget_textures(&mut self) {
        self.sent.clear();
    }

    fn primitive(&mut self, p: &Primitive, out: &mut Vec<u8>) -> Option<()> {
        match p {
            Primitive::Quad(q) => {
                let (x, y, w, h) = rect_of(&q.bounds);
                let radii = corner_radii(&q.corner_radii);
                let bw = [
                    q.border_widths.top.as_f32(),
                    q.border_widths.right.as_f32(),
                    q.border_widths.bottom.as_f32(),
                    q.border_widths.left.as_f32(),
                ];
                let bc = col(q.border_color);
                let bg = bg_of(&q.background);
                Op::Quad { x, y, w, h, radii, bg: bg.0, grad: bg.1, bw, bc }.encode(out);
            }
            Primitive::Shadow(s) => {
                let (x, y, w, h) = rect_of(&s.bounds);
                Op::Shadow {
                    x,
                    y,
                    w,
                    h,
                    radii: corner_radii(&s.element_corner_radii),
                    color: col(s.color),
                    blur: s.blur_radius.as_f32().max(0.0),
                }
                .encode(out);
            }
            Primitive::Underline(u) => {
                let (x, y, w, h) = rect_of(&u.bounds);
                Op::Quad {
                    x,
                    y,
                    w,
                    h,
                    radii: [0.0; 4],
                    bg: Some(col(u.color)),
                    grad: None,
                    bw: [0.0; 4],
                    bc: 0,
                }
                .encode(out);
            }
            Primitive::MonochromeSprite(s) => {
                self.sprite(&s.tile, &s.bounds, col(s.color), 1.0, true, out)?;
            }
            Primitive::SubpixelSprite(s) => {
                self.sprite(&s.tile, &s.bounds, col(s.color), 1.0, true, out)?;
            }
            Primitive::PolychromeSprite(s) => {
                self.sprite(&s.tile, &s.bounds, 0xFFFF_FFFF, s.opacity, false, out)?;
            }
            Primitive::Path(p) => {
                let mut pts: Vec<[f32; 2]> = Vec::with_capacity(p.vertices.len());
                for v in &p.vertices {
                    pts.push([v.xy_position.x.as_f32(), v.xy_position.y.as_f32()]);
                }
                Op::Tris { color: col(p.color.solid_color()), pts }.encode(out);
            }
            Primitive::Surface(_) => {}
        }
        Some(())
    }

    fn sprite(
        &mut self,
        tile: &gpui::AtlasTile,
        bounds: &Bounds<ScaledPixels>,
        color: Color,
        opacity: f32,
        tint: bool,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        let pm = self.atlas.get(tile)?;
        let (x, y, w, h) = rect_of(bounds);
        // key 用 tile_id：图集里一个 tile 的 ID 单调递增且永不复用，跨帧稳定。
        // 早前用内容哈希，字形每帧被重新光栅化成不同亚像素变体时 key 就变，
        // 55 张字形轮流重传 → 列表长度来回变 → damage 永远算成整窗。
        let key = tile.tile_id.0;
        let mut tex: Vec<u8> = Vec::new();
        let fresh = match self.sent.get(&key) {
            Some(f) => self.frame - *f >= 600,
            None => true,
        };
        if fresh {
            tex.extend_from_slice(pm.data());
            self.sent.insert(key, self.frame);
            self.uploads += 1;
        }
        Op::Sprite {
            key,
            x,
            y,
            w,
            h,
            color,
            opacity,
            tint,
            tex_w: pm.width() as u16,
            tex_h: pm.height() as u16,
            tex,
        }
        .encode(out);
        Some(())
    }
}

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in bytes {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn rect_of(b: &Bounds<ScaledPixels>) -> (f32, f32, f32, f32) {
    (
        b.origin.x.as_f32(),
        b.origin.y.as_f32(),
        b.size.width.as_f32(),
        b.size.height.as_f32(),
    )
}

fn corner_radii(c: &Corners<ScaledPixels>) -> [f32; 4] {
    [
        c.top_left.as_f32(),
        c.top_right.as_f32(),
        c.bottom_right.as_f32(),
        c.bottom_left.as_f32(),
    ]
}

fn col(c: Hsla) -> Color {
    let rgba = c.to_rgb();
    let ch = |v: f32| -> u32 { (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32 };
    (ch(rgba.a) << 24) | (ch(rgba.r) << 16) | (ch(rgba.g) << 8) | ch(rgba.b)
}

/// 背景：实心走 `bg`，线性渐变走 `grad`（最多 4 个 stop）。
fn bg_of(bg: &Background) -> (Option<Color>, Option<Grad>) {
    if bg.is_linear_gradient() {
        let stops = bg.gradient_colors();
        let mut s = [(0.0f32, 0u32); 4];
        let mut n = 0u8;
        for st in stops.iter() {
            if st.percentage < 0.0 || n as usize >= 4 {
                continue;
            }
            s[n as usize] = (st.percentage, col(st.color));
            n += 1;
        }
        if n >= 2 {
            return (None, Some(Grad { angle: bg.gradient_angle() as f32, stops: s, n }));
        }
    }
    (Some(col(bg.solid_color())), None)
}
