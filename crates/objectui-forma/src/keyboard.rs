//! 键盘布局/映射：Forma 的输入是 compd 解码后的字节流（ASCII + 控制字节），
//! 没有 XKB 之类的布局层，所以布局固定为 "forma-us"，键位映射用
//! objectui-core 自带的 `DummyKeyboardMapper`（与 win32 后端同一策略）。

use std::collections::HashMap;
use rustc_hash::FxBuildHasher;
use std::rc::Rc;

use objectui_core as gpui;
use gpui::{KeybindingKeystroke, Keystroke};

pub struct FormaKeyboardLayout;

impl gpui::PlatformKeyboardLayout for FormaKeyboardLayout {
    fn id(&self) -> &str {
        "forma-us"
    }

    fn name(&self) -> &str {
        "Forma US"
    }
}

pub fn mapper() -> Rc<dyn gpui::PlatformKeyboardMapper> {
    Rc::new(DummyMapper)
}

struct DummyMapper;

impl gpui::PlatformKeyboardMapper for DummyMapper {
    fn map_key_equivalent(
        &self,
        keystroke: Keystroke,
        _use_key_equivalents: bool,
    ) -> KeybindingKeystroke {
        KeybindingKeystroke::from_keystroke(keystroke)
    }

    fn get_key_equivalents(&self) -> Option<&HashMap<char, char, FxBuildHasher>> {
        None
    }
}
