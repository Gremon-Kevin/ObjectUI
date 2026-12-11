//! `PlatformDisplay`：Forma 目前单输出（匹配 compd 的 `display` 默认输出）。

use std::fmt;

use anyhow::{Result, anyhow};
use objectui_core as gpui;
use gpui::{Bounds, DisplayId, Pixels, Point, Size, px};
use uuid::Uuid;

/// compd 的默认输出尺寸（`display` 模块：1920×1080，底部 dock 40px
/// 由 panel 覆盖，窗口可用区域是全屏）。
pub const OUTPUT_W: f32 = 1920.0;
pub const OUTPUT_H: f32 = 1080.0;

pub struct FormaDisplay {
    id: DisplayId,
}

impl FormaDisplay {
    pub fn new(id: u64) -> Self {
        Self {
            id: DisplayId::new(id),
        }
    }
}

impl fmt::Debug for FormaDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormaDisplay")
            .field("id", &self.id)
            .field("size", &(OUTPUT_W, OUTPUT_H))
            .finish()
    }
}

impl gpui::PlatformDisplay for FormaDisplay {
    fn id(&self) -> DisplayId {
        self.id
    }

    fn uuid(&self) -> Result<Uuid> {
        // 稳定 id：输出是固定的，没有热插拔。
        Err(anyhow!("forma: display uuid is not persisted"))
    }

    fn bounds(&self) -> Bounds<Pixels> {
        // §4.1：输出是**物理** 1920×1080；gpui 要逻辑尺寸，所以按 scale 除。
        // 150% 下桌面就是 1280×720 逻辑，面板/dock 按逻辑铺满，屏上仍铺满。
        let k = crate::platform::scale();
        Bounds {
            origin: Point { x: px(0.), y: px(0.) },
            size: Size {
                width: px(OUTPUT_W / k),
                height: px(OUTPUT_H / k),
            },
        }
    }
}
