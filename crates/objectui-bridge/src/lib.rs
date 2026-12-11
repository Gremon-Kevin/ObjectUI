//! objectui-bridge — 运行时伴随类型 for `#[oui::bridge]` codegen.
//!
//! Bridge 是 ObjectUI 的"业务对象 ↔ 响应式视图"桥层（DESIGN §3.17.7）。
//! 本 crate 提供：
//!   - [`BridgeObject`] trait + [`BridgeMeta`] / [`MemberMeta`]：编译期由
//!     `objectui-codegen` 的 `#[bridge]` 宏生成，登记每个 bridge 类型的属性/
//!     可调用成员。
//!   - [`BridgeRef<T>`]：bridge 实例句柄，包装 gpui `Entity<T>`，view 函数
//!     通过它读取/更新业务对象。
//!   - [`register_bridges`] / [`bridge_meta_iter`]：基于 `inventory` 的静态
//!     分布段注册（方案 A，复用 gpui `action.rs` 的 `MacroActionBuilder` 模式）。
//!   - [`AppBridgeExt`]：`App` 扩展 trait，提供 `dispatch_to_main` /
//!     `spawn_runtime`（M3.0：主线程 defer / 后台 spawn 薄包装；
//!     跨线程回投 + `AsyncTaskHandle::abort` 见 §3.17.7，deferred 至 M3.1）。

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

pub mod ext;
pub mod meta;
pub mod object;
#[doc(hidden)]
pub mod reentrancy;
pub mod ref_;
pub mod registry;
pub mod value;

pub use ext::{AppBridgeExt, AsyncTaskHandle};
pub use meta::{BridgeMeta, BridgeMetaBuilder, MemberKind, MemberMeta};
pub use object::{bridge_handle, BridgeDispatch, BridgeEntity, BridgeHandle, BridgeObject, BridgeRead};
pub use ref_::BridgeRef;
pub use registry::{bridge_meta_iter, register_bridges};
pub use value::BridgeValue;

/// 仅供 `objectui-codegen` 宏内部使用：re-export `inventory`，使宏生成的
/// `inventory::submit!` / `inventory::collect!` 在下游 crate 中可解析。
pub mod private {
    pub use inventory;
}

#[cfg(test)]
mod tests {
    use super::reentrancy;

    /// §9.11 depth 安全网：`enter`/`exit` 配对计数；超 MAX_DEPTH 返 false。
    #[test]
    fn depth_enter_exit_pairs_count() {
        // 起点应为 0（thread-local；该测试线程独立）。
        assert_eq!(reentrancy::depth(), 0);
        assert!(reentrancy::enter());
        assert_eq!(reentrancy::depth(), 1);
        assert!(reentrancy::enter());
        assert_eq!(reentrancy::depth(), 2);
        reentrancy::exit();
        assert_eq!(reentrancy::depth(), 1);
        reentrancy::exit();
        assert_eq!(reentrancy::depth(), 0);
    }

    /// 深度达 MAX_DEPTH 后 `enter` 返 false（调用方应跳过 notify）。
    #[test]
    fn depth_overflow_returns_false() {
        // 起点清零（前一个测试可能残留？— thread_local 独立于本测试线程）。
        while reentrancy::depth() > 0 {
            reentrancy::exit();
        }
        for _ in 0..reentrancy::MAX_DEPTH {
            assert!(reentrancy::enter(), "enter should succeed below MAX_DEPTH");
        }
        assert!(!reentrancy::enter(), "enter at MAX_DEPTH must return false");
        // 不调 exit（false 分支不入栈）；depth 仍为 MAX_DEPTH。
        assert_eq!(reentrancy::depth(), reentrancy::MAX_DEPTH);
        // 清理：exit 回 0（避免泄漏到同线程其他测试）。
        while reentrancy::depth() > 0 {
            reentrancy::exit();
        }
    }
}
