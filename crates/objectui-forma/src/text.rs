//! `PlatformTextSystem`：cosmic-text shaping + swash 光栅（纯 CPU）。
//!
//! 与 `objectui-vulkano::VulkanTextSystem` 同源实现，差别只有字体来源：
//! - 拉丁：构建期内嵌 Lilex（`assets/fonts/Lilex-Regular.ttf`）。
//! - 中文：从镜像里的 `/System/fonts/NotoSansMonoCJKsc-Regular.otf`（Noto Sans SC）读取；不存在
//!   时中文会落到缺字方框，但不影响拉丁布局。

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use parking_lot::Mutex;

use cosmic_text::{
    Attrs, AttrsList, Ellipsize, Family, FontSystem, Hinting, LayoutLine, ShapeBuffer, ShapeLine,
    Shaping, Style, Weight, Wrap,
};
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;

use objectui_core as gpui;
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, Pixels,
    PlatformTextSystem, Point, RenderGlyphParams, ShapedGlyph, ShapedRun, Size, TextRenderingMode,
    point, px, size,
};

/// 内嵌拉丁字体（objectui 仓库自带，避免依赖镜像里的字体布局）。
const LILEX_BYTES: &[u8] = include_bytes!("../../../assets/fonts/lilex/Lilex-Regular.ttf");

/// 镜像里的 CJK 字体（Noto Sans SC Regular）。
const CJK_PATHS: &[&str] = &[
    "/System/fonts/NotoSansMonoCJKsc-Regular.otf",
    "/System/fonts/MapleMono-NF-Regular.ttf",
];

fn shape_first_font_id(fs: &mut FontSystem, text: &str) -> Option<cosmic_text::fontdb::ID> {
    shape_family_font_id(fs, text, "Lilex")
}

/// 用指定家族排一个字，返回实际命中的字体 id（fallback 命中别的字体时也不同）。
fn shape_family_font_id(
    fs: &mut FontSystem,
    text: &str,
    family: &str,
) -> Option<cosmic_text::fontdb::ID> {
    let attrs = Attrs::new()
        .family(Family::Name(family))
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

pub struct FormaTextSystem {
    font_system: Mutex<FontSystem>,
    scratch: Mutex<ShapeBuffer>,
    scale_ctx: Mutex<ScaleContext>,
    /// FontId(i) ↔ cosmic 字形库 id。0 恒为构建期内嵌的 Lilex（拉丁兜底）。
    ids: parking_lot::RwLock<Vec<cosmic_text::fontdb::ID>>,
    /// FontId(i) → 家族名（shaping 时要按名字建 Attrs）。
    fams: parking_lot::RwLock<Vec<String>>,
    /// 对外可选的家族名（只列真的能排 Latin 的，符号字体不进这个表）。
    names: parking_lot::RwLock<Vec<String>>,
    metrics_cache: Mutex<HashMap<FontId, FontMetrics>>,
    /// 排版结果缓存：同一行文本 + 同一字号 + 同一组 font run，shaping 结果完全
    /// 可复用。
    ///
    /// 终端一帧要排 33 行、每行几十个 run —— 也就是每帧几百次
    /// `ShapeLine::new + layout_to_buffer`（每次还都要抢 `font_system` 的锁）。
    /// 实测这就是"打字慢、界面卡"的大头：内容没变的行每帧都在重新 shaping。
    /// 键里带字号与 run 边界，命中就复制一份（glyph 数几十个，比 shaping 便宜
    /// 两个数量级）。
    shape_cache: Mutex<HashMap<ShapeKey, LineLayout>>,
}

/// 排版缓存键：文本 + 字号（按位）+ 每个 run 的 (font_id, 字节长度)。
#[derive(PartialEq, Eq, Hash, Clone)]
struct ShapeKey {
    text: String,
    size_bits: u32,
    runs: Vec<(usize, usize)>,
}

/// 家族名比对口径：小写 + 去空格，`Maple Mono NF` 与 `maplemononf` 视为同一个。
fn norm(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

impl FormaTextSystem {
    pub fn new() -> Result<Self> {
        // 冷启动开销分三段记账：CJK 字体（16MB OTF）的读盘 + fontdb 建库
        // 在 QEMU 软件 CPU 上就是"点了卡片好几秒才出窗口"的主嫌疑。
        let t0 = std::time::Instant::now();
        let mut db = cosmic_text::fontdb::Database::new();
        db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(
            LILEX_BYTES,
        )));
        let t_lilex = t0.elapsed().as_millis();

        // 镜像里的字体全部装进 fontdb：每一个都可能是用户选的终端字体，
        // 即使不选，CJK / 符号字体也是 cosmic 的 fallback 来源。
        // 扫目录而不是写死清单——镜像里加一个字体，设置面板里立刻能选到。
        let mut paths: Vec<String> = Vec::new();
        match std::fs::read_dir("/System/fonts") {
            Ok(rd) => {
                for e in rd.flatten() {
                    let p = e.path();
                    let lower = p.to_string_lossy().to_lowercase();
                    if lower.ends_with(".ttf") || lower.ends_with(".otf") {
                        paths.push(p.to_string_lossy().to_string());
                    }
                }
                paths.sort();
            }
            Err(_) => paths.extend(CJK_PATHS.iter().map(|s| s.to_string())),
        }
        if paths.is_empty() {
            log::warn!("[text] no font files under /System/fonts; Chinese will show tofu");
        }

        let mut extra: Vec<(cosmic_text::fontdb::ID, String)> = Vec::new();
        for path in &paths {
            let Ok(bytes) = std::fs::read(path) else { continue };
            let t_one = std::time::Instant::now();
            let leaked: &'static [u8] = Box::leak(bytes.into_boxed_slice());
            let loaded = db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(leaked)));
            // 一个文件可能带多个 face（Regular/Bold…）。家族名 → FontId 是 1:1，
            // 只登记第一个 face；其余 face 仍留在 fontdb 里做 fallback。
            for id in loaded {
                let Some(face) = db.face(id) else { continue };
                let fam = face
                    .families
                    .first()
                    .map(|(n, _)| n.clone())
                    .unwrap_or_else(|| face.post_script_name.clone());
                eprintln!(
                    "[text] font {path} family={fam} parse={}ms",
                    t_one.elapsed().as_millis()
                );
                extra.push((id, fam));
            }
        }

        let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        let lilex_cosmic_id =
            shape_first_font_id(&mut fs, "H").context("shape Lilex 'H' to capture font id")?;

        let mut ids: Vec<cosmic_text::fontdb::ID> = vec![lilex_cosmic_id];
        let mut fams: Vec<String> = vec!["Lilex".to_string()];
        let mut names: Vec<String> = vec!["Lilex".to_string()];
        for (id, fam) in extra {
            if fams.iter().any(|f| norm(f) == norm(&fam)) {
                continue;
            }
            // 能不能排 Latin 决定它进不进"可选字体"表：符号字体（Nerd Font）
            // 只有图标，选它当终端字体会满屏方框，所以只留在 fallback 里。
            let covers = shape_family_font_id(&mut fs, "A", &fam) == Some(id);
            ids.push(id);
            fams.push(fam.clone());
            if covers {
                names.push(fam);
            }
        }
        eprintln!(
            "[text] init total={}ms (lilex={}ms) fonts={:?}",
            t0.elapsed().as_millis(),
            t_lilex,
            names
        );

        Ok(Self {
            font_system: Mutex::new(fs),
            scratch: Mutex::new(ShapeBuffer::default()),
            scale_ctx: Mutex::new(ScaleContext::new()),
            ids: parking_lot::RwLock::new(ids),
            fams: parking_lot::RwLock::new(fams),
            names: parking_lot::RwLock::new(names),
            metrics_cache: Mutex::new(HashMap::new()),
            shape_cache: Mutex::new(HashMap::new()),
        })
    }

    fn font_id_to_cosmic(&self, font_id: FontId) -> cosmic_text::fontdb::ID {
        let ids = self.ids.read();
        ids.get(font_id.0).copied().unwrap_or(ids[0])
    }

    fn family_of(&self, font_id: FontId) -> String {
        let fams = self.fams.read();
        fams.get(font_id.0)
            .cloned()
            .unwrap_or_else(|| fams[0].clone())
    }

    fn font_id_of_cosmic(&self, cosmic_id: cosmic_text::fontdb::ID) -> FontId {
        let ids = self.ids.read();
        match ids.iter().position(|id| *id == cosmic_id) {
            Some(i) => FontId(i),
            None => FontId(0),
        }
    }

    fn lilex_metrics() -> FontMetrics {
        FontMetrics {
            units_per_em: 1000,
            ascent: 1025.0,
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

impl PlatformTextSystem for FormaTextSystem {
    /// 运行时加字体：把字节塞进 fontdb，新家族分配新的 `FontId`。
    ///
    /// 这是"换字体"能成立的那一层——之前这里是空实现，`font_id()` 又永远返回
    /// `FontId(0)`，所以 `.font_family("任何名字")` 都被无声吞掉。
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        if fonts.is_empty() {
            return Ok(());
        }
        let mut fs = self.font_system.lock();
        let mut added = 0usize;
        for bytes in fonts {
            let leaked: &'static [u8] = Box::leak(bytes.into_owned().into_boxed_slice());
            let loaded = fs
                .db_mut()
                .load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(leaked)));
            for id in loaded {
                let Some(face) = fs.db_mut().face(id) else { continue };
                let fam = face
                    .families
                    .first()
                    .map(|(n, _)| n.clone())
                    .unwrap_or_else(|| face.post_script_name.clone());
                if self.fams.read().iter().any(|f| norm(f) == norm(&fam)) {
                    continue;
                }
                let covers = shape_family_font_id(&mut fs, "A", &fam) == Some(id);
                self.ids.write().push(id);
                self.fams.write().push(fam.clone());
                if covers {
                    self.names.write().push(fam);
                }
                self.metrics_cache.lock().clear();
                // FontId 是索引：新装一个字体可能改变既有编号的含义，
                // 排版缓存里的 run 键也就失效了。
                self.shape_cache.lock().clear();
                added += 1;
            }
        }
        eprintln!("[text] add_fonts +{added} families={:?}", self.all_font_names());
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        self.names.read().clone()
    }

    /// 家族名 → FontId。未知名（含 `.SystemUIFont`）统一回落到 Lilex。
    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        let want = norm(&descriptor.family);
        if want.is_empty() || want == ".systemuifont" || want == "systemuifont" {
            return Ok(FontId(0));
        }
        let fams = self.fams.read();
        for (i, f) in fams.iter().enumerate() {
            if norm(f) == want {
                return Ok(FontId(i));
            }
        }
        Ok(FontId(0))
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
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
        self.metrics_cache.lock().insert(font_id, metrics);
        metrics
    }

    fn typographic_bounds(&self, _font_id: FontId, _glyph_id: GlyphId) -> Result<Bounds<f32>> {
        Ok(Default::default())
    }

    fn advance(&self, _font_id: FontId, _glyph_id: GlyphId) -> Result<Size<f32>> {
        Ok(Default::default())
    }

    fn glyph_for_char(&self, _font_id: FontId, _ch: char) -> Option<GlyphId> {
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

    fn layout_line(&self, text: &str, font_size: Pixels, runs_in: &[FontRun]) -> LineLayout {
        // 命中缓存就直接返回：内容是文本 + 字号 + run 切分的纯函数。
        let key = ShapeKey {
            text: text.to_string(),
            size_bits: font_size.as_f32().to_bits(),
            runs: runs_in.iter().map(|r| (r.font_id.0, r.len)).collect(),
        };
        if let Some(hit) = self.shape_cache.lock().get(&key) {
            return hit.clone();
        }
        let layout = layout_line_uncached(self, text, font_size, runs_in);
        {
            let mut c = self.shape_cache.lock();
            // 终端满屏也就几百行×几段；上千条就说明串/字号在来回翻，
            // 直接清空重建比做 LRU 简单且不会有内存泄漏。
            if c.len() > 4096 {
                c.clear();
            }
            c.insert(key, layout.clone());
        }
        layout
    }

    fn recommended_rendering_mode(&self, _font_id: FontId, _font_size: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }
}

fn layout_line_uncached(
    system: &FormaTextSystem,
    text: &str,
    font_size: Pixels,
    runs_in: &[FontRun],
) -> LineLayout {
        let fams = system.fams.read();
        let default_fam = fams.first().cloned().unwrap_or_else(|| "Lilex".to_string());
        let mut fs = system.font_system.lock();
        // 每一段按它自己的 FontId 取家族名：以前这里写死 Lilex，
        // `.font_family()` 无论填什么都等于没填。
        let base = Attrs::new()
            .family(Family::Name(&default_fam))
            .weight(Weight::NORMAL)
            .style(Style::Normal);
        let mut attrs_list = AttrsList::new(&base);
        if !runs_in.is_empty() {
            let mut off = 0usize;
            for r in runs_in {
                let end = (off + r.len).min(text.len());
                if end <= off {
                    continue;
                }
                let fam = fams.get(r.font_id.0).cloned().unwrap_or_else(|| default_fam.clone());
                let a = Attrs::new()
                    .family(Family::Name(&fam))
                    .weight(Weight::NORMAL)
                    .style(Style::Normal);
                attrs_list.add_span(off..end, &a);
                off = end;
            }
        }
        let line = ShapeLine::new(&mut fs, text, &attrs_list, Shaping::Advanced, 4);
        let mut sb = system.scratch.lock();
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
        drop(line);
        // font_metrics 会再次 lock font_system（parking_lot 不可重入）。
        drop(fs);

        let line_glyphs: &[cosmic_text::LayoutGlyph] = layout_lines
            .first()
            .map(|l| l.glyphs.as_slice())
            .unwrap_or(&[]);
        let mut ascent_px = 0.0f32;
        let mut descent_px = 0.0f32;
        let mut cap_px = 0.0f32;
        for g in line_glyphs {
            let fid = system.font_id_of_cosmic(g.font_id);
            let m = system.font_metrics(fid);
            ascent_px = ascent_px.max(font_size.as_f32() * (m.ascent / m.units_per_em as f32));
            descent_px = descent_px.max(font_size.as_f32() * (m.descent / m.units_per_em as f32));
            cap_px = cap_px.max(font_size.as_f32() * (m.cap_height / m.units_per_em as f32));
        }
        if line_glyphs.is_empty() {
            let m = FormaTextSystem::lilex_metrics();
            ascent_px = font_size.as_f32() * (m.ascent / m.units_per_em as f32);
            descent_px = font_size.as_f32() * (m.descent / m.units_per_em as f32);
            cap_px = font_size.as_f32() * (m.cap_height / m.units_per_em as f32);
        }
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
            let fid = system.font_id_of_cosmic(g.font_id);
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

        // 行宽必须是「最后一个字形的 x + 它的步进宽度」。
        // 曾经用 x + 0.6em 估步进：拉丁字母勉强够，CJK 是全角（≈1em），
        // 于是行宽短了 0.4em（14px 下约 5.6px），最后一个汉字的右侧
        // 1/3 被 run 的层裁剪切掉（"工作台"→"工作"、"系统监视器"→"系统监视"）。
        let width = layout.glyphs.last().map_or(px(0.), |g| px(g.x + g.w));

        // 诊断：确认本二进制含上了行宽修复，并打印最后一字的实际步进。
        {
            use core::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            if text.as_bytes().iter().any(|b| *b >= 0x80) && N.fetch_add(1, Ordering::Relaxed) < 6 {
                if let Some(g) = layout.glyphs.last() {
                    eprintln!(
                        "[text] {:?} glyphs={} last=(x={:.2},w={:.2}) width={:.2}",
                        text, layout.glyphs.len(), g.x, g.w, width.as_f32()
                    );
                } else {
                    eprintln!("[text] {:?} glyphs=0", text);
                }
            }
        }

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
