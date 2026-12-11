//! Setter 重入/深度安全网（DESIGN §9.1 / §9.11）。
//!
//! `#[bridge]` 宏生成的 `set_<name>` 用此模块：
//!   - **§9.6 PartialEq 短路**（在 setter codegen 里直接 `if self.#field == value
//!     { return; }`，不进此模块）。
//!   - **§9.11 跨实例循环安全网**：thread-local setter 嵌套深度计数。若 setter
//!     级联（A→B→A...）深度超 [`MAX_DEPTH`]，本模块让最外层之后的深层 setter
//!     跳过 `cx.notify()`（仅写字段），打断无限 notify 级联。深度计数仅
//!     `enter`/`exit` 配对调用，溢出时 [`depth_overflowed`] 返 true。
//!
//! **deferred**：§9.1 per-property 重入锁（"内层 set 不 notify，外层覆盖"）需
//! per-(object-ptr, property-name) 活跃集 + 顺序保证，留待有 runtime 验收
//! 条件时再做。§9.3 setter 耦合 lint（静态扫描 setter 体找 `self.set_<other>`
//! 调用）proc-macro 难发 warning，deferred。

use std::cell::Cell;

/// setter 级联深度阈值（§9.11 默认 16）。超此深度的 setter 跳过 notify。
pub const MAX_DEPTH: u32 = 16;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// 当前线程的 setter 嵌套深度（0 = 无 setter 在栈上）。
pub fn depth() -> u32 {
    DEPTH.with(|d| d.get())
}

/// 进入一个 setter。深度 +1。返回 `false` 表示已超 [`MAX_DEPTH`]——
/// 调用方应写字段但**跳过 `cx.notify()`**（§9.11 安全网）。
pub fn enter() -> bool {
    DEPTH.with(|d| {
        let n = d.get();
        if n >= MAX_DEPTH {
            false
        } else {
            d.set(n + 1);
            true
        }
    })
}

/// 离开一个 setter。深度 -1（不下溢）。必须与 [`enter`] 配对（仅在 enter
/// 返 true 时调用）。
pub fn exit() {
    DEPTH.with(|d| {
        let n = d.get();
        if n > 0 {
            d.set(n - 1);
        }
    });
}

/// 深度是否已溢出（供调用方分支用，等同 `enter()` 返 false 的查询版）。
pub fn depth_overflowed() -> bool {
    depth() >= MAX_DEPTH
}
