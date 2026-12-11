//! objectui-interp
//!
//! DSL interpreter：把 `objectui-dsl` AST 在 runtime 求值成 live GPUI element
//! tree，配合 [`Reloader`] 监视 `.oui` 文件改动 → 整 AST 替换（保留 bridge
//! entity 状态）→ gpui element state cache 复用 → "改 `.oui` 保存即看到 UI
//! 变化，状态不丢"（DESIGN §6.3 / §6.4 / M5 退出标准）。
//!
//! M5 v0 支持子集：div/Column/Row + style 路径绑定（gap/bg/text-color/
//! padding/width/height）+ Text + Button + `on-click = => controller.method()`
//! + 模板插值 `"{expr}"` + 数字/字符串/bool 字面量 + Member 表达式
//! （`controller.count`）。deferred：for/if/let/ternary、`<=>` 双向、
//! `=> {block}` 多语句、slot、全 kit 控件、span-level diff、共享 evaluator。

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

pub mod eval;
pub mod live_tree;
pub mod reload;

pub use eval::Interp;
pub use reload::Reloader;
