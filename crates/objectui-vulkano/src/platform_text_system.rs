//! M3 `PlatformTextSystem` impl: wires cosmic-text shaping + swash
//! rasterization into gpui's `PlatformTextSystem` trait so gpui text
//! elements (`StyledText` etc.) produce real `MonochromeSprite`s that the
//! renderer consumes from `scene.monochrome_sprites`.
//!
//! Single-font (Lilex) for M3. `font_id` always returns `FontId(0)`; Lilex's
//! cosmic-text `FontId` is captured at construction (by shaping "H") and
//! used to fetch the swash `FontRef` in `glyph_raster_bounds` /
//! `rasterize_glyph`. `layout_line` shapes with Lilex and maps cosmic glyph
//! ids (u16) → gpui `GlyphId(u32)`.
//!
//! `font_metrics`/`typographic_bounds`/`advance`/`glyph_for_char` return
//! static/zero values: per the M3 plan these are NOT on the critical paint
//! path — `paint_glyph` uses `LineLayout.runs[].glyphs[].id` (from
//! `layout_line`) then calls `raster_bounds` + `rasterize_glyph`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use parking_lot::Mutex;

use cosmic_text::{
    Attrs, AttrsList, Ellipsize, Family, FontSystem, Hinting, LayoutLine, ShapeBuffer,
    ShapeLine, Shaping, Style, Weight, Wrap,
};
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;

use objectui_core as gpui;
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, Pixels,
    PlatformTextSystem, Point, RenderGlyphParams, ShapedGlyph, ShapedRun, Size,
    TextRenderingMode, point, px, size,
};

/// Shape `text` with the Lilex family and return the cosmic-text font id of
/// the first glyph (if any). Used at construction to capture Lilex's id
/// (for "H") and the CJK fallback id (for "中", where cosmic-text falls back
/// from Lilex to a CJK face).
fn shape_first_font_id(fs: &mut FontSystem, text: &str) -> Option<cosmic_text::fontdb::ID> {
    let attrs = Attrs::new()
        .family(Family::Name("Lilex"))
        .weight(Weight::NORMAL)
        .style(Style::Normal);
    let attrs_list = AttrsList::new(&attrs);
    let line = ShapeLine::new(fs, text, &attrs_list, Shaping::Advanced, 4);
    let mut scratch = ShapeBuffer::default();
    let mut layout_lines: Vec<LayoutLine> = Vec::new();
    line.layout_to_buffer(
        &mut scratch,
        32.0,
        None,
        Wrap::None,
        Ellipsize::None,
        None,
        &mut layout_lines,
        None,
        Hinting::Disabled,
    );
    layout_lines
        .first()
        .and_then(|l| l.glyphs.first())
        .map(|g| g.font_id)
}

pub struct VulkanTextSystem {
    font_system: Mutex<FontSystem>,
    scratch: Mutex<ShapeBuffer>,
    scale_ctx: Mutex<ScaleContext>,
    /// Lilex's cosmic-text `FontId` (captured at construction by shaping
    /// "H"). Latin glyphs carry this id.
    lilex_cosmic_id: cosmic_text::fontdb::ID,
    /// CJK fallback font's cosmic-text `FontId`, captured by shaping a CJK
    /// char ("中"). When cosmic-text's shaper falls back from Lilex (which
    /// lacks CJK glyphs) to a system CJK face, the resulting glyphs carry
    /// this id. `None` if no CJK font was available.
    cjk_cosmic_id: Option<cosmic_text::fontdb::ID>,
    all_names: Vec<String>,
    /// 每字体的真实 metrics 缓存（`font_metrics` 布局期每帧调用——按字体
    /// 读一次 swash metrics 后缓存，避免每帧解析字体表）。
    metrics_cache: Mutex<HashMap<FontId, FontMetrics>>,
}

impl VulkanTextSystem {
    pub fn new() -> Result<Self> {
        let bytes: &'static [u8] = include_bytes!("../assets/fonts/Lilex-Regular.ttf");
        let mut db = cosmic_text::fontdb::Database::new();
        db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(bytes)));
        // 显式 CJK face（msyh）供 fallback。**不加载整个系统字体库**
        // （load_system_fonts——几百字体索引 + swash 字体集合，内存大头之一；
        // gallery 只用 Lilex（拉丁）+ msyh（中文），无需系统字体）。
        for path in [
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\msyhbd.ttc",
            "C:\\Windows\\Fonts\\simsun.ttc",
            "C:\\Windows\\Fonts\\simhei.ttf",
        ] {
            if let Ok(file_bytes) = std::fs::read(path) {
                let leaked: &'static [u8] = Box::leak(file_bytes.into_boxed_slice());
                db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(leaked)));
                break;
            }
        }
        let face_count = db.faces().count();
        let _ = face_count; // available for debugging
        let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);

        // Capture Lilex's cosmic FontId by shaping a single char.
        let lilex_cosmic_id =
            shape_first_font_id(&mut fs, "H").context("shape Lilex 'H' to capture font id")?;
        // Capture the CJK fallback font id by shaping a CJK char with the
        // Lilex family — cosmic-text should fall back to a CJK face.
        let cjk_cosmic_id = shape_first_font_id(&mut fs, "中");

        Ok(Self {
            font_system: Mutex::new(fs),
            scratch: Mutex::new(ShapeBuffer::default()),
            scale_ctx: Mutex::new(ScaleContext::new()),
            lilex_cosmic_id,
            cjk_cosmic_id: cjk_cosmic_id.filter(|id| *id != lilex_cosmic_id),
            all_names: vec!["Lilex".to_string()],
            metrics_cache: Mutex::new(HashMap::new()),
        })
    }

    /// Map a gpui `FontId` to the cosmic-text font id used for rasterization.
    /// `FontId(0)` = Lilex (Latin); `FontId(1)` = CJK fallback face.
    fn font_id_to_cosmic(&self, font_id: FontId) -> cosmic_text::fontdb::ID {
        match font_id.0 {
            1 if self.cjk_cosmic_id.is_some() => self.cjk_cosmic_id.unwrap(),
            _ => self.lilex_cosmic_id,
        }
    }

    /// Static Lilex-ish metrics (M3 simplification). Not on the critical
    /// raster path; `layout_line` uses these for line ascent/descent.
    fn lilex_metrics() -> FontMetrics {
        FontMetrics {
            units_per_em: 1000,
            ascent: 1025.0,
            // descent 为**正值**（基线到字形底的距离——gpui 约定；负值会让
            // paint_line 的 padding_top = (line_height - ascent - descent)/2
            // 算出偏大值 → 基线被推低 → 文字下移/不落基线）。
            descent: 275.0,
            line_gap: 0.0,
            underline_position: -95.0,
            underline_thickness: 60.0,
            cap_height: 698.0,
            x_height: 516.0,
            bounding_box: Bounds {
                origin: Point { x: -260.0, y: -245.0 },
                size: size(1501.0, 1364.0),
            },
        }
    }
}

impl PlatformTextSystem for VulkanTextSystem {
    fn add_fonts(&self, _fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        // M3: Lilex is bundled; runtime font loading is M4+.
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        self.all_names.clone()
    }

    fn font_id(&self, _descriptor: &Font) -> Result<FontId> {
        // Single-font M3: every font descriptor resolves to Lilex → FontId(0).
        Ok(FontId(0))
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        // 按**字体**返回真实 metrics（swash 优先 OpenType typo metrics——
        // USE_TYPO_METRICS 标志；否则回退 hhea）。此前对所有字体返回写死的
        // Lilex metrics → 中文字形更高却按拉丁 metrics 摆位 → 中文下移。
        if let Some(m) = self.metrics_cache.lock().get(&font_id) {
            return *m;
        }
        let cosmic_id = self.font_id_to_cosmic(font_id);
        let mut fs = self.font_system.lock();
        let metrics = match fs.get_font(cosmic_id, Weight::NORMAL) {
            Some(font) => {
                let sm = font.as_swash().metrics(&[]);
                let fallback = Self::lilex_metrics();
                FontMetrics {
                    units_per_em: sm.units_per_em as u32,
                    ascent: sm.ascent,
                    // swash 的 descent 是"基线以下为正"——gpui 约定同为正值。
                    descent: sm.descent,
                    line_gap: sm.leading,
                    underline_position: fallback.underline_position,
                    underline_thickness: fallback.underline_thickness,
                    cap_height: sm.cap_height,
                    x_height: sm.x_height,
                    bounding_box: fallback.bounding_box,
                }
            }
            None => Self::lilex_metrics(),
        };
        self.metrics_cache
            .lock()
            .insert(font_id, metrics);
        metrics
    }

    fn typographic_bounds(&self, _font_id: FontId, _glyph_id: GlyphId) -> Result<Bounds<f32>> {
        Ok(Default::default())
    }

    fn advance(&self, _font_id: FontId, _glyph_id: GlyphId) -> Result<Size<f32>> {
        Ok(Default::default())
    }

    fn glyph_for_char(&self, _font_id: FontId, _ch: char) -> Option<GlyphId> {
        // M3: not on the critical paint path — `paint_glyph` uses glyph ids
        // from `layout_line` (cosmic shaping), not from this method. Returns
        // None; gpui falls back to layout-driven glyph ids.
        None
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let mut fs = self.font_system.lock();
        let cosmic_id = self.font_id_to_cosmic(params.font_id);
        let font = fs
            .get_font(cosmic_id, Weight::NORMAL)
            .context("get font for raster_bounds")?;
        let font_ref = font.as_swash();
        let mut scale_ctx = self.scale_ctx.lock();
        let mut scaler = scale_ctx
            .builder(font_ref)
            .size(params.font_size.as_f32() * params.scale_factor)
            .hint(true)
            .build();
        let mut renderer = Render::new(&[Source::Outline]);
        renderer.format(Format::Alpha);
        match renderer.render(&mut scaler, params.glyph_id.0 as u16) {
            Some(image) => Ok(Bounds {
                origin: Point {
                    x: DevicePixels(image.placement.left),
                    y: DevicePixels(-image.placement.top),
                },
                size: Size {
                    width: DevicePixels(image.placement.width as i32),
                    height: DevicePixels(image.placement.height as i32),
                },
            }),
            None => Ok(Default::default()),
        }
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        let mut fs = self.font_system.lock();
        let cosmic_id = self.font_id_to_cosmic(params.font_id);
        let font = fs
            .get_font(cosmic_id, Weight::NORMAL)
            .context("get font for rasterize_glyph")?;
        let font_ref = font.as_swash();
        let mut scale_ctx = self.scale_ctx.lock();
        let mut scaler = scale_ctx
            .builder(font_ref)
            .size(params.font_size.as_f32() * params.scale_factor)
            .hint(true)
            .build();
        let mut renderer = Render::new(&[Source::Outline]);
        renderer.format(Format::Alpha);
        let mask = match renderer.render(&mut scaler, params.glyph_id.0 as u16) {
            Some(image) => image.data,
            None => Vec::new(),
        };
        Ok((raster_bounds.size, mask))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, _runs: &[FontRun]) -> LineLayout {
        let mut fs = self.font_system.lock();
        let attrs = Attrs::new()
            .family(Family::Name("Lilex"))
            .weight(Weight::NORMAL)
            .style(Style::Normal);
        let attrs_list = AttrsList::new(&attrs);
        let line = ShapeLine::new(&mut fs, text, &attrs_list, Shaping::Advanced, 4);
        let mut sb = self.scratch.lock();
        let mut layout_lines: Vec<LayoutLine> = Vec::new();
        line.layout_to_buffer(
            &mut sb,
            font_size.as_f32(),
            None,
            Wrap::None,
            Ellipsize::None,
            None,
            &mut layout_lines,
            None,
            Hinting::Disabled,
        );
        drop(sb);
        // `line` borrows `&mut fs`; ensure it drops before we use `fs` below.
        drop(line);
        // 释放 font_system 锁：下面的 font_metrics 内部会再次 lock font_system
        // （不可重入——同线程重入 parking_lot Mutex 会死锁→窗口"未响应"）。
        drop(fs);

        // 行盒 metrics：按行内**所有字体**的 max ascent + max descent（CSS
        // line box 标准）——中文（msyh）与拉丁（Lilex）混排时用各自的真实
        // metrics（font_metrics 已按字体读 swash typo metrics），避免再按
        // 单一 Lilex metrics 摆位导致中文下移。
        let line_glyphs: &[cosmic_text::LayoutGlyph] = layout_lines
            .first()
            .map(|l| l.glyphs.as_slice())
            .unwrap_or(&[]);
        let mut ascent_px = 0.0f32;
        let mut descent_px = 0.0f32;
        let mut cap_px = 0.0f32;
        for g in line_glyphs {
            let fid = if g.font_id == self.lilex_cosmic_id {
                FontId(0)
            } else {
                FontId(1)
            };
            let m = self.font_metrics(fid);
            let a = font_size.as_f32() * (m.ascent / m.units_per_em as f32);
            let d = font_size.as_f32() * (m.descent / m.units_per_em as f32);
            let c = font_size.as_f32() * (m.cap_height / m.units_per_em as f32);
            ascent_px = ascent_px.max(a);
            // descent 为正值：取大（字形向下延伸更多者决定行盒底部）。
            descent_px = descent_px.max(d);
            cap_px = cap_px.max(c);
        }
        if line_glyphs.is_empty() {
            let m = Self::lilex_metrics();
            ascent_px = font_size.as_f32() * (m.ascent / m.units_per_em as f32);
            descent_px = font_size.as_f32() * (m.descent / m.units_per_em as f32);
            cap_px = font_size.as_f32() * (m.cap_height / m.units_per_em as f32);
        }
        // 视觉居中（optical centering，成熟框架做法）：paint_line 的
        // baseline = (L + A - D)/2；把 ascent 设为 (cap + descent) 后
        // baseline = (L + cap)/2 —— cap-height 居中。汉字只用 ascent 区域、
        // 拉丁 cap 远小于 ascent，按 ascent+descent 居中会让文字视觉偏移。
        let ascent = px(if cap_px > 0.0 { cap_px + descent_px } else { ascent_px });
        let descent = px(descent_px);

        let layout = match layout_lines.first() {
            Some(l) => l,
            None => {
                return LineLayout {
                    font_size,
                    width: px(0.),
                    ascent,
                    descent,
                    runs: Vec::new(),
                    len: text.len(),
                };
            }
        };

        let mut glyphs: Vec<(ShapedGlyph, FontId)> = Vec::with_capacity(layout.glyphs.len());
        for g in &layout.glyphs {
            // Map cosmic font id → gpui FontId. Lilex = 0; the CJK fallback
            // (or any non-Lilex face) = 1. `rasterize_glyph` dispatches on this.
            let fid = if g.font_id == self.lilex_cosmic_id {
                FontId(0)
            } else {
                FontId(1)
            };
            glyphs.push((
                ShapedGlyph {
                    id: GlyphId(g.glyph_id as u32),
                    position: point(px(g.x), px(g.y)),
                    index: g.start,
                    is_emoji: false,
                },
                fid,
            ));
        }

        // Line width: last glyph's pen x plus a rough advance, or 0 if empty.
        let width = layout.glyphs.last().map_or(px(0.), |g| px(g.x + font_size.as_f32() * 0.6));

        // Split into runs by font id so each run references a single font.
        let mut runs: Vec<ShapedRun> = Vec::new();
        for (glyph, fid) in glyphs {
            match runs.last_mut() {
                Some(run) if run.font_id == fid => run.glyphs.push(glyph),
                _ => runs.push(ShapedRun {
                    font_id: fid,
                    glyphs: vec![glyph],
                }),
            }
        }

        LineLayout {
            font_size,
            width,
            ascent,
            descent,
            runs,
            len: text.len(),
        }
    }

    fn recommended_rendering_mode(&self, _font_id: FontId, _font_size: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }
}
