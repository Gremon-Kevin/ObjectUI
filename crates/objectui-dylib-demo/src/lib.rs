//! dylib 热重载 demo 控制器（plan §动态编译 = Rust dylib 热重载）。
//!
//! `#[bridge]` 标在 `CounterController` 上。启用 `dylib_export` feature 时，
//! `#[bridge]` 宏（`objectui-codegen/src/bridge.rs::gen_dylib_exports`）额外
//! 生成 5 个 `#[no_mangle] extern "C"` fn（符号 `oui_controller_*<CounterController>`），
//! 委托已生成的 `BridgeRead`/`BridgeDispatch` impl。
//!
//! ## 运行流程（host 侧 `objectui-win32/examples/dylib_demo.rs`）
//! 1. `cargo build -p objectui-dylib-demo --features dylib_export`
//!    → 产 `target/debug/objectui_dylib_demo.dll`（Win）/ `.so`（Linux）。
//! 2. host binary `DylibController::load(path, "CounterController", cx)`
//!    → dlopen + 取 5 符号 + construct（`Entity<CounterController>::new(T::default())`）。
//! 3. interp `swap_root(Rc::new(dc) as Rc<dyn BridgeHandle>)` → 渲染 .oui
//!    （`controller.count` 经 `get_member` 读）。
//! 4. 改 `src/lib.rs`（如 `increment` 改成 +2）→ Reloader `pending_rebuild`
//!    → host 调 `rebuild_cdylib` + `DylibController::load` + `swap_root_with_cx`
//!    （状态迁移：count 值旧 get_member → 新 set_member 灌入，v0 需 member_names
//!    ABI，当前 DylibController 返空 = 重置）。
//!
//! v0 限制：状态迁移需 cdylib 导出 `member_names` ABI（deferred）→ swap 后
//! count 重置为 0。完整迁移见 `dylib-host-design.md`。

use objectui::bridge;

/// 简单计数器控制器。`count` 是可读可写属性；`increment`/`decrement` 可调用。
#[bridge]
pub struct CounterController {
    count: i64,
}

#[bridge]
impl CounterController {
    #[property(get)]
    fn count(&self) -> i64 {
        self.count
    }

    #[invokable]
    fn increment(&mut self, cx: &mut objectui_core::Context<Self>) {
        self.count += 1;
        let _ = cx;
    }

    #[invokable]
    fn decrement(&mut self, cx: &mut objectui_core::Context<Self>) {
        self.count -= 1;
        let _ = cx;
    }
}

impl Default for CounterController {
    fn default() -> Self {
        Self { count: 0 }
    }
}
