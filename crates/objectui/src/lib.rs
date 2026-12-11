//! ObjectUI facade — public entry point (DESIGN §3.3).
//!
//! 主 crate（全称 `objectui`）。业务侧 `use objectui::core::{Entity, View, ...}`
//! 或经别名 `oui`（`use oui::core::{...}`）——两者等价。`.oui` 侧仍只走声明式
//! DSL，不写 `core::div().child(...)`（§3.4 / §3.5 契约）。
//!
//! M3.0 起加入 bridge + codegen：
//!   - `#[oui::bridge]` 属性宏（标在 struct 上）。
//!   - `oui::dsl!(include = "...", component = Name)` codegen 宏。
//!   - bridge 运行时类型 `BridgeRef` / `BridgeObject` / `AppBridgeExt` 等。

pub use objectui_core as core;
pub use objectui_dsl as dsl;

// bridge 运行时类型（trait / 句柄 / App 扩展）。
pub use objectui_bridge::{
    AppBridgeExt, AsyncTaskHandle, bridge_handle, BridgeDispatch, BridgeHandle,
    BridgeObject, BridgeRead, BridgeRef, BridgeValue, register_bridges,
};

// codegen 宏（`#[bridge]` 属性 + `dsl!` 函数式宏）。与上面的 `bridge` 运行时
// 类型分处宏/类型不同命名空间，不冲突。
pub use objectui_codegen::{bridge, dsl};

// §3.3 契约自检：确认 Public 暴露面路径可解析（不构造值，仅验证路径）。
// ```rust,no_run
// use objectui::core::{Entity, View, Render, Window, App, div, red};
// use objectui::dsl::Lexer;
// use objectui::{BridgeRef, AppBridgeExt};
// ```
