//! 平台字形/图像图集（`PlatformAtlas`）。
//!
//! 不做纹理页打包：每个 key 一张小 `Pixmap`，按 `TileId` 直接索引。
//! Forma 走 CPU 合成，纹理页没有意义；每帧 sprite 数在 dock 量级（几十个
//! 字形），逐个小图查找比维护图集页更简单也更快。

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use objectui_core as gpui;
use gpui::{
    AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, DevicePixels, PlatformAtlas,
    Point, Size, TileId,
};
use parking_lot::Mutex;
use tiny_skia::{IntSize, Pixmap};

pub struct FormaAtlas {
    inner: Mutex<Inner>,
}

struct Inner {
    next: u32,
    keys: HashMap<AtlasKey, AtlasTile>,
    tiles: HashMap<u32, Arc<Pixmap>>,
}

impl Default for FormaAtlas {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                next: 1,
                keys: HashMap::new(),
                tiles: HashMap::new(),
            }),
        }
    }
}

impl FormaAtlas {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, tile: &AtlasTile) -> Option<Arc<Pixmap>> {
        self.inner.lock().tiles.get(&tile.tile_id.0).cloned()
    }

    /// 把 `[u8]` 数据转为 premultiplied RGBA 的 Pixmap。
    /// - 单色字形：alpha mask，白色前景。
    /// - 彩色图像/emoji：直接按 RGBA 读入。
    fn make_pixmap(size: Size<DevicePixels>, kind: AtlasTextureKind, bytes: &[u8]) -> Option<Pixmap> {
        let w = size.width.0 as u32;
        let h = size.height.0 as u32;
        if w == 0 || h == 0 {
            return None;
        }
        let mut pixmap = Pixmap::new(w, h)?;
        let dst = pixmap.data_mut();
        match kind {
            AtlasTextureKind::Monochrome | AtlasTextureKind::Subpixel => {
                let n = (w * h) as usize;
                for i in 0..n.min(bytes.len()) {
                    let a = bytes[i];
                    let p = i * 4;
                    dst[p] = a;
                    dst[p + 1] = a;
                    dst[p + 2] = a;
                    dst[p + 3] = a;
                }
            }
            AtlasTextureKind::Polychrome => {
                let n = (w * h) as usize;
                for i in 0..n {
                    let s = i * 4;
                    if s + 3 >= bytes.len() {
                        break;
                    }
                    let (r, g, b, a) = (bytes[s], bytes[s + 1], bytes[s + 2], bytes[s + 3]);
                    let p = i * 4;
                    if a == 255 {
                        dst[p] = r;
                        dst[p + 1] = g;
                        dst[p + 2] = b;
                        dst[p + 3] = 255;
                    } else {
                        dst[p] = (r as u32 * a as u32 / 255) as u8;
                        dst[p + 1] = (g as u32 * a as u32 / 255) as u8;
                        dst[p + 2] = (b as u32 * a as u32 / 255) as u8;
                        dst[p + 3] = a;
                    }
                }
            }
        }
        Some(pixmap)
    }
}

impl PlatformAtlas for FormaAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, std::borrow::Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        let mut inner = self.inner.lock();
        if let Some(tile) = inner.keys.get(key) {
            return Ok(Some(*tile));
        }
        let Some((size, bytes)) = build()? else {
            return Ok(None);
        };
        let kind = match key {
            AtlasKey::Glyph(_) => AtlasTextureKind::Monochrome,
            AtlasKey::Svg(_) => AtlasTextureKind::Polychrome,
            AtlasKey::Image(_) => AtlasTextureKind::Polychrome,
        };
        let Some(pixmap) = Self::make_pixmap(size, kind, &bytes) else {
            return Ok(None);
        };
        let tile_id = inner.next;
        inner.next += 1;
        inner.tiles.insert(tile_id, Arc::new(pixmap));
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind,
            },
            tile_id: TileId(tile_id),
            padding: 0,
            bounds: Bounds {
                origin: Point {
                    x: DevicePixels(0),
                    y: DevicePixels(0),
                },
                size,
            },
        };
        inner.keys.insert(key.clone(), tile);
        Ok(Some(tile))
    }

    fn remove(&self, key: &AtlasKey) {
        let mut inner = self.inner.lock();
        if let Some(tile) = inner.keys.remove(key) {
            inner.tiles.remove(&tile.tile_id.0);
        }
    }
}

#[allow(dead_code)]
fn _assert_int_size(_: IntSize) {}
