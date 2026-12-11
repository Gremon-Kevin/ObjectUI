//! 全局交互反馈（M7.3 Part E）。
//!
//! `kit_interactive(el, &InteractionSet)` 把主题定义的 hover/pressed
//! 透明度应用到任何 `StatefulInteractiveElement`——控件本身不硬编码任何
//! 交互状态表现。主题是交互视觉的**唯一**来源。
//!
//! 覆盖 5 个标准状态里的 2 个（hover/pressed；focus/disabled/selected 由
//! 控件 a11y 层 / 主题色处理）。控件自己的 `.hover_bg()`/`.pressed_bg()`
//! （class 指定）**优先**——`kit_interactive` 是默认底层，class 覆盖在上。
//!
//! 调用约定：交互控件在 `into_element()` 末尾、得到 stateful element 后调
//! `kit_interactive(el, inter)`（`inter` 来自 `Theme.interaction`，由
//! `.themed()` 存入控件）。未调 `.themed()` 的控件无默认交互反馈（保持原行为）。

use objectui_core as gpui;
use gpui::{StatefulInteractiveElement, StyleRefinement};
use objectui_theme::InteractionSet;

/// 把主题的 hover/pressed 透明度应用到 stateful element。
///
/// 返回值：同一 `E`（链式可用）。`inter` 是 `Copy`，闭包按值捕获 → `'static`。
pub fn kit_interactive<E: StatefulInteractiveElement>(
    mut el: E,
    inter: &InteractionSet,
) -> E {
    let hover_o = inter.hover_opacity;
    let pressed_o = inter.pressed_opacity;
    el = el.hover(move |mut s: StyleRefinement| {
        if hover_o < 1.0 {
            s.opacity = Some(hover_o);
        }
        s
    });
    el = el.active(move |mut s: StyleRefinement| {
        if pressed_o < 1.0 {
            s.opacity = Some(pressed_o);
        }
        s
    });
    el
}
