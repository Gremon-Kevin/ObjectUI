//! Clipboard bridge — `#[bridge]` object exposing `copy` / `paste` invokables.
//!
//! DSL usage: `on-click = => clipboard.copy(controller.text)`.
//! Controllers hold an `Entity<ClipboardBridge>` and pass it to interp as a
//! normal bridge object. No new DSL syntax.

use objectui::bridge;
use objectui_core as gpui;
use gpui::{App, ClipboardItem, Context};
use gpui::SharedString;

#[bridge]
pub struct ClipboardBridge;

#[bridge]
impl ClipboardBridge {
    pub fn new() -> Self {
        Self
    }

    /// Write `text` to the system clipboard.
    #[invokable]
    pub fn copy(&self, text: SharedString, cx: &mut Context<Self>) {
        let item = ClipboardItem::new_string(text.to_string());
        cx.write_to_clipboard(item);
    }

    /// Read the current clipboard text (returns "" if empty / non-text).
    #[invokable]
    pub fn paste(&self, cx: &mut Context<Self>) -> SharedString {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .map(SharedString::from)
            .unwrap_or_else(|| SharedString::from(""))
    }
}

impl Default for ClipboardBridge {
    fn default() -> Self {
        Self
    }
}

#[allow(dead_code)]
fn _ctx_anchor(_cx: &mut Context<ClipboardBridge>, _app: &mut App) {}
