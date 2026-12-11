//! Multi-slot glyph/image atlas: etagere shelf-packed Vulkan images with a
//! CPU-side shadow buffer per slot + whole-buffer `copy_buffer_to_image`
//! upload.
//!
//! Design:
//!   - Three slots indexed by `AtlasTextureKind`:
//!       Monochrome → R8_UNORM     (alpha masks for shaped glyphs)
//!       Polychrome → R8G8B8A8_UNORM (RGBA pixels for images/emoji)
//!       Subpixel    → R8G8B8A8_UNORM (M2.x: shares the RGBA layout; subpixel
//!                                    LCD rendering is not wired yet, so the
//!                                    slot exists only so `AtlasKey` lookups
//!                                    for subpixel glyphs do not panic)
//!   - Each slot is a 1024×1024 image with a CPU-side "shadow" `Vec<u8>`
//!     mirroring its bytes. `upload(w, h, data, kind)` allocates a shelf
//!     rect from the slot's `etagere::BucketedAtlasAllocator`, writes the
//!     pixels into the shadow at the shelf offset, and marks the slot dirty.
//!   - `take_staging()` returns one `(image, staging_buffer)` pair per dirty
//!     slot. The renderer records `copy_buffer_to_image` for each inside the
//!     draw command buffer BEFORE `begin_render_pass` (Vulkan forbids copy
//!     in a render pass instance). vulkano auto-tracks the layout transition
//!     (`Undefined → TransferDstOptimal → ShaderReadOnlyOptimal`).
//!
//! Why whole-buffer copy instead of per-glyph sub-region copy: the vulkano
//! 0.34 `CopyBufferToImageInfo` sub-region struct fields are not all
//! verified yet. A whole-buffer copy via `CopyBufferToImageInfo::buffer_image`
//! is the simplest path that is unambiguously correct, at the cost of
//! uploading ~1–4 MiB per dirty slot per frame.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use anyhow::{Context, Result};
use parking_lot::Mutex;

use vulkano::{
    buffer::{Buffer, BufferCreateInfo, BufferUsage, Subbuffer},
    command_buffer::{AutoCommandBufferBuilder, CommandBufferUsage, PrimaryCommandBufferAbstract},
    device::{Device, Queue},
    format::Format,
    image::{Image, ImageCreateInfo, ImageType, ImageUsage, view::ImageView},
    memory::allocator::{AllocationCreateInfo, MemoryTypeFilter, StandardMemoryAllocator},
    command_buffer::allocator::StandardCommandBufferAllocator,
    sync::GpuFuture,
};

use objectui_core as gpui;
use gpui::{AtlasKey, AtlasTile, AtlasTextureId, AtlasTextureKind, Bounds, DevicePixels, PlatformAtlas, Point, Size, TileId};

/// Atlas image dimension (square). 1024 is comfortable for a screen of Lilex
/// glyphs at ~32px, and for a handful of demo-grade RGBA images.
pub(crate) const ATLAS_DIM: u32 = 1024;

/// One packed atlas image + its CPU shadow. Created lazily on first upload
/// for its `AtlasTextureKind`.
struct AtlasSlot {
    image: Arc<Image>,
    image_view: Arc<ImageView>,
    allocator: etagere::BucketedAtlasAllocator,
    shadow: Vec<u8>,
    dirty: bool,
    bytes_per_pixel: usize,
    /// 持久 staging buffer（跨帧复用）。dirty 时只 write 内容（~1ms memcpy），
    /// 不每帧 Buffer::from_iter 重新 alloc（vma 分配 10ms，DWM 拉伸根因）。
    staging: Option<Subbuffer<[u8]>>,
}

impl AtlasSlot {
    fn new(
        memory_allocator: &Arc<StandardMemoryAllocator>,
        format: Format,
        bytes_per_pixel: usize,
    ) -> Result<Self> {
        let image = Image::new(
            memory_allocator.clone(),
            ImageCreateInfo {
                image_type: ImageType::Dim2d,
                extent: [ATLAS_DIM, ATLAS_DIM, 1],
                array_layers: 1,
                mip_levels: 1,
                format,
                usage: ImageUsage::SAMPLED | ImageUsage::TRANSFER_DST,
                ..Default::default()
            },
            AllocationCreateInfo::default(),
        )
        .context("create atlas image")?;
        let view = ImageView::new_default(image.clone()).context("create atlas image view")?;
        Ok(Self {
            image,
            image_view: view,
            allocator: etagere::BucketedAtlasAllocator::new(etagere::size2(
                ATLAS_DIM as i32,
                ATLAS_DIM as i32,
            )),
            shadow: vec![0u8; ATLAS_DIM as usize * ATLAS_DIM as usize * bytes_per_pixel],
            dirty: false,
            bytes_per_pixel,
            staging: None,
        })
    }
}

pub struct VulkanAtlas {
    memory_allocator: Arc<StandardMemoryAllocator>,
    cmd_alloc: Arc<StandardCommandBufferAllocator>,
    queue: Arc<Queue>,
    queue_family_index: u32,
    // One slot per `AtlasTextureKind`. Created lazily on first upload/lookup.
    slots: Mutex<[Option<AtlasSlot>; 3]>,
    cache: Mutex<HashMap<AtlasKey, AtlasTile>>,
}

impl VulkanAtlas {
    pub fn new(
        memory_allocator: Arc<StandardMemoryAllocator>,
        cmd_alloc: Arc<StandardCommandBufferAllocator>,
        queue: Arc<Queue>,
        queue_family_index: u32,
    ) -> Self {
        Self {
            memory_allocator,
            cmd_alloc,
            queue,
            queue_family_index,
            slots: Mutex::new([None, None, None]),
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn slot_format(kind: AtlasTextureKind) -> (Format, usize) {
        match kind {
            AtlasTextureKind::Monochrome => (Format::R8_UNORM, 1),
            AtlasTextureKind::Polychrome | AtlasTextureKind::Subpixel => {
                (Format::R8G8B8A8_UNORM, 4)
            }
        }
    }

    /// Lazily create the slot for `kind` if it does not yet exist.
    fn ensure_slot(&self, kind: AtlasTextureKind) -> Result<()> {
        let idx = kind as usize;
        let mut slots = self.slots.lock();
        if slots[idx].is_some() {
            return Ok(());
        }
        let (format, bpp) = Self::slot_format(kind);
        let slot = AtlasSlot::new(&self.memory_allocator, format, bpp)?;
        slots[idx] = Some(slot);
        Ok(())
    }

    /// Borrow the image view for `kind` (lazily creating the slot).
    /// Used by the textured/polychrome pipeline descriptor set writer.
    pub fn image_view(&self, kind: AtlasTextureKind) -> Result<Arc<ImageView>> {
        self.ensure_slot(kind)?;
        let idx = kind as usize;
        Ok(self
            .slots
            .lock()
            [idx]
            .as_ref()
            .expect("slot created by ensure_slot")
            .image_view
            .clone())
    }

    /// Borrow the image for `kind` (lazily creating the slot). Used by the
    /// renderer to record `copy_buffer_to_image` into the SAME draw command
    /// buffer (so vulkano auto-tracks the `TransferDstOptimal ->
    /// ShaderReadOnlyOptimal` layout transition across the copy + sample
    /// within one submission).
    pub fn image(&self, kind: AtlasTextureKind) -> Result<Arc<Image>> {
        self.ensure_slot(kind)?;
        let idx = kind as usize;
        Ok(self
            .slots
            .lock()
            [idx]
            .as_ref()
            .expect("slot created by ensure_slot")
            .image
            .clone())
    }

    /// For each dirty slot, build a staging buffer from its shadow bytes,
    /// clear the dirty flag, and return `(image, staging)` pairs so the
    /// renderer can record one `copy_buffer_to_image` per dirty slot into
    /// the draw command buffer. Returning an empty Vec avoids redundant
    /// per-frame copies when nothing changed.
    ///
    /// This REPLACES the old `flush()` (which submitted its own command
    /// buffer and waited). The problem with that approach: after the flush
    /// submission's `wait()`, the image is in `TransferDstOptimal` layout,
    /// but vulkano's per-submission layout tracking doesn't propagate to
    /// the NEXT command buffer (the draw). So the draw may insert an
    /// `Undefined → ShaderReadOnlyOptimal` discard barrier, wiping the
    /// atlas → all-zero alpha → black.
    pub fn take_staging(&self) -> Result<Vec<(Arc<Image>, Subbuffer<[u8]>)>> {
        let _t0 = std::time::Instant::now();
        let mut out = Vec::new();
        let mut dirty_count = 0usize;
        let mut slots = self.slots.lock();
        for slot_opt in slots.iter_mut() {
            let Some(slot) = slot_opt.as_mut() else { continue };
            if !slot.dirty {
                continue;
            }
            dirty_count += 1;
            // 复用持久 staging buffer：首次按 shadow 大小创建一次，之后只 write
            // 内容（~1ms memcpy），不每帧 Buffer::from_iter 重新 alloc（vma 分配
            // ~10ms，DWM 拉伸根因）。
            let staging = if let Some(ref s) = slot.staging {
                let mut writer = s.write().context("write atlas staging (reuse)")?;
                writer.copy_from_slice(&slot.shadow);
                drop(writer);
                s.clone()
            } else {
                let s: Subbuffer<[u8]> = Buffer::from_iter(
                    self.memory_allocator.clone(),
                    BufferCreateInfo {
                        usage: BufferUsage::TRANSFER_SRC,
                        ..Default::default()
                    },
                    AllocationCreateInfo {
                        memory_type_filter: MemoryTypeFilter::HOST_SEQUENTIAL_WRITE,
                        ..Default::default()
                    },
                    slot.shadow.iter().copied(),
                )
                .context("create atlas staging buffer (first)")?;
                slot.staging = Some(s.clone());
                s
            };
            slot.dirty = false;
            out.push((slot.image.clone(), staging));
        }
        Ok(out)
    }

    /// Stage `w × h` pixels into the shadow buffer for `kind` at a freshly
    /// allocated shelf rect. Returns the tile handle. No GPU work happens
    /// here; the renderer must call `take_staging()` before drawing sprites.
    pub fn upload(
        &self,
        kind: AtlasTextureKind,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<AtlasTile> {
        self.ensure_slot(kind)?;
        let (_format, bpp) = Self::slot_format(kind);
        assert_eq!(
            data.len(),
            (width as usize) * (height as usize) * bpp,
            "atlas upload size mismatch for {kind:?}"
        );

        let idx = kind as usize;
        let mut slot = self.slots.lock();
        let slot = slot[idx]
            .as_mut()
            .expect("slot created by ensure_slot");

        let allocation = slot
            .allocator
            .allocate(etagere::size2(width as i32, height as i32))
            .context("atlas shelf allocate (atlas may be full)")?;
        let rect = allocation.rectangle;

        let stride = ATLAS_DIM as usize * bpp;
        let x0 = rect.min.x as usize;
        let y0 = rect.min.y as usize;
        for row in 0..height as usize {
            let src = &data[row * width as usize * bpp..(row + 1) * width as usize * bpp];
            let dst_start = (y0 + row) * stride + x0 * bpp;
            slot.shadow[dst_start..dst_start + width as usize * bpp].copy_from_slice(src);
        }
        slot.dirty = true;

        Ok(AtlasTile {
            texture_id: AtlasTextureId {
                index: idx as u32,
                kind,
            },
            tile_id: TileId(allocation.id.serialize()),
            padding: 0,
            bounds: Bounds {
                origin: Point {
                    x: DevicePixels(rect.min.x),
                    y: DevicePixels(rect.min.y),
                },
                size: Size {
                    width: DevicePixels(rect.width() as i32),
                    height: DevicePixels(rect.height() as i32),
                },
            },
        })
    }

    /// Convenience wrapper kept for the monochrome glyph path (matches the
    /// old M2.3 `upload_glyph` signature so `PlatformAtlas` callers that
    /// hand-rasterize glyphs do not need to know about slots).
    pub fn upload_glyph(&self, width: u32, height: u32, data: &[u8]) -> Result<AtlasTile> {
        self.upload(AtlasTextureKind::Monochrome, width, height, data)
    }
}

impl PlatformAtlas for VulkanAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        // 归一化 key：把 Glyph 的 subpixel_variant 置 0。VulkanTextSystem 的
        // glyph_raster_bounds/rasterize_glyph 忽略 subpixel_variant（swash 按整数
        // 像素光栅化），故所有 subpixel 变体的像素完全相同，可共享 atlas tile。
        // 不归一的话，拉伸时 glyph 位置变 → subpixel_variant 变 → cache miss →
        // 每帧重光栅化 + 重上传到新 atlas slot（prep 10ms+，致 DWM 拉伸）。
        let norm_key = normalize_atlas_key(key);
        let cache_size = self.cache.lock().len();
        let hit = self.cache.lock().contains_key(&norm_key);
        let _ = (cache_size, hit);
        if let Some(tile) = self.cache.lock().get(&norm_key) {
            return Ok(Some(*tile));
        }
        let Some((size, pixels)) = build()? else {
            return Ok(None);
        };
        let kind = key.texture_kind();
        let tile = self.upload(kind, size.width.0 as u32, size.height.0 as u32, &pixels)?;
        self.cache.lock().insert(norm_key, tile);
        Ok(Some(tile))
    }

    fn remove(&self, key: &AtlasKey) {
        let _ = self.cache.lock().remove(&normalize_atlas_key(key));
    }
}

/// `VulkanAtlas` 实现 `objectui-render::ObjectAtlas`（Public 图集抽象）：
/// 显式 glyph/image 上传 + 容量查询。`PlatformAtlas` 的回调式路径保持原样。
impl objectui_render::ObjectAtlas for VulkanAtlas {
    fn upload_glyph(&self, width: u32, height: u32, data: &[u8]) -> Result<AtlasTile> {
        VulkanAtlas::upload_glyph(self, width, height, data)
    }

    fn upload_image(&self, width: u32, height: u32, data: &[u8]) -> Result<AtlasTile> {
        self.upload(AtlasTextureKind::Polychrome, width, height, data)
    }

    fn used_bytes(&self) -> usize {
        // etagere 0.2 无 used_bytes；用各 slot shadow 缓冲区容量（图集字节）估算。
        let slots = self.slots.lock();
        slots.iter().flatten().map(|s| s.shadow.len()).sum()
    }
}

/// 归一化 AtlasKey：Glyph 的 subpixel_variant 置 0（VulkanTextSystem 忽略 subpixel）。
fn normalize_atlas_key(key: &AtlasKey) -> AtlasKey {
    match key {
        AtlasKey::Glyph(params) => {
            let mut p = params.clone();
            p.subpixel_variant = Point::new(0, 0);
            AtlasKey::Glyph(p)
        }
        other => other.clone(),
    }
}
