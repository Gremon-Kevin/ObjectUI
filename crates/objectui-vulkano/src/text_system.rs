//! M2.3 text system: cosmic-text shaping + swash rasterization, producing
//! per-glyph alpha masks ready for upload into the `VulkanAtlas`.
//!
//! The API surface is intentionally minimal — `layout_text(text, font_size)`
//! returns a `Vec<GlyphInfo>` with each glyph's top-left position (px),
//! bitmap size, and R8 alpha mask. The renderer turns each glyph into a
//! textured quad (6 vertices) and uploads its mask into the atlas.
//!
//! Versions mirror `gpui_wgpu` (cosmic-text = "0.19.0", swash = "0.2.6"),
//! and the call shapes are lifted from
//! `zed/crates/gpui_wgpu/src/cosmic_text_system.rs`.

use std::sync::Arc;
use anyhow::{Context, Result};
use parking_lot::Mutex;

use cosmic_text::{
    Attrs, AttrsList, Ellipsize, Family, FontSystem, Hinting, LayoutLine, ShapeBuffer,
    ShapeLine, Shaping, Style, Weight, Wrap,
};
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;

/// One rasterized glyph: top-left position (px), bitmap size, and R8 alpha mask.
pub struct GlyphInfo {
    /// Top-left x in px (pen x + glyph left side bearing).
    pub x: f32,
    /// Top-left y in px (baseline y − glyph ascent).
    pub y: f32,
    pub width: u32,
    pub height: u32,
    /// Alpha mask bytes (width * height, R8_UNORM).
    pub mask: Vec<u8>,
}

pub struct TextSystem {
    font_system: Mutex<FontSystem>,
    scratch: Mutex<ShapeBuffer>,
}

impl TextSystem {
    pub fn new() -> Result<Self> {
        // Bundle Lilex into the binary (gpui does the same with its fonts).
        let bytes: &'static [u8] = include_bytes!("../assets/fonts/Lilex-Regular.ttf");
        let mut db = cosmic_text::fontdb::Database::new();
        db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(bytes)));
        let font_system = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        Ok(Self {
            font_system: Mutex::new(font_system),
            scratch: Mutex::new(ShapeBuffer::default()),
        })
    }

    /// Shape + rasterize `text` at `font_size` px. Returns one `GlyphInfo`
    /// per rasterized glyph (glyphs with empty bitmaps are dropped).
    pub fn layout_text(&self, text: &str, font_size: f32) -> Result<Vec<GlyphInfo>> {
        let mut fs = self.font_system.lock();
        let attrs = Attrs::new()
            .family(Family::Name("Lilex"))
            .weight(Weight::NORMAL)
            .style(Style::Normal);
        let attrs_list = AttrsList::new(&attrs);

        // ShapeLine::new: (&mut FontSystem, &str, &AttrsList, Shaping, tab_width: u16).
        let line = ShapeLine::new(&mut fs, text, &attrs_list, Shaping::Advanced, 4);

        // layout_to_buffer: 9 args — scratch, font_size, max_width, wrap,
        // ellipsize, break_lines, &mut layout_lines, break_points, hinting.
        let mut sb = self.scratch.lock();
        let mut layout_lines: Vec<LayoutLine> = Vec::new();
        line.layout_to_buffer(
            &mut sb,
            font_size,
            None,
            Wrap::None,
            Ellipsize::None,
            None,
            &mut layout_lines,
            None,
            Hinting::Disabled,
        );
        drop(sb);

        let mut out = Vec::new();
        let mut scale_ctx = ScaleContext::new();
        let layout = match layout_lines.first() {
            Some(l) => l,
            None => return Ok(out),
        };
        for glyph in &layout.glyphs {
            let font = fs
                .get_font(glyph.font_id, Weight::NORMAL)
                .context("get font for glyph")?;
            let font_ref = font.as_swash();

            let mut scaler = scale_ctx
                .builder(font_ref)
                .size(font_size)
                .hint(true)
                .build();

            let mut renderer = Render::new(&[Source::Outline]);
            renderer.format(Format::Alpha);
            if let Some(image) = renderer.render(&mut scaler, glyph.glyph_id) {
                // Only emit glyphs with non-empty bitmaps; whitespace glyphs
                // (space, etc.) produce zero-area images and are skipped.
                if image.placement.width == 0 || image.placement.height == 0 {
                    continue;
                }
                out.push(GlyphInfo {
                    // cosmic-text glyph.{x,y} is the pen baseline position;
                    // swash placement.{left,top} offsets the bitmap from there.
                    x: glyph.x + image.placement.left as f32,
                    y: glyph.y - image.placement.top as f32,
                    width: image.placement.width,
                    height: image.placement.height,
                    mask: image.data.clone(),
                });
            }
        }
        Ok(out)
    }
}
