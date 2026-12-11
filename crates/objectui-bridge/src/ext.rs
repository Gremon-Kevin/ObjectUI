//! `App` 扩展 trait：`dispatch_to_main` / `spawn_runtime`（§3.17.7）。
//!
//! M3.0 范围声明（见计划"步骤 Step 4"）：不修改 vendored `gpui/src/app.rs`，
//! 改在 bridge crate 加扩展 trait，复用 gpui 已有的 `App::defer` /
//! `App::spawn` / `BackgroundExecutor::spawn`。真正的跨线程回投
//! （`PlatformDispatcher::dispatch_on_main_thread` + `RunnableVariant`
//! 构造 + `App` cell 升级）见 §3.17.7，deferred 至 M3.1。

use std::future::Future;

use objectui_core::{App, Task};

/// `App` 的 bridge 扩展。
pub trait AppBridgeExt {
    /// 在主线程的当前 effect cycle 末尾运行 `f`（拿 `&mut App`）。
    ///
    /// M3.0：薄包 `App::defer`，仅主线程调用语义（`App` `!Send`，本方法
    /// 签名即 `&mut self`，天然主线程）。M3.1 加后台线程回投。
    fn dispatch_to_main(&mut self, f: impl FnOnce(&mut App) + 'static);

    /// 在后台线程跑 `future`，返回 [`AsyncTaskHandle`] 句柄。
    ///
    /// M3.0：薄包 `BackgroundExecutor::spawn`。结果回投到主线程由调用方
    /// `await` `Task` 后自行 `dispatch_to_main`（§3.17.7 自动回投 + abort
    /// + 窗口关闭联动见 M3.1）。
    fn spawn_runtime<F, R>(&self, future: F) -> AsyncTaskHandle<R>
    where
        F: Future<Output = R> + Send + 'static,
        R: Send + 'static;
}

impl AppBridgeExt for App {
    fn dispatch_to_main(&mut self, f: impl FnOnce(&mut App) + 'static) {
        self.defer(f);
    }

    fn spawn_runtime<F, R>(&self, future: F) -> AsyncTaskHandle<R>
    where
        F: Future<Output = R> + Send + 'static,
        R: Send + 'static,
    {
        AsyncTaskHandle(self.background_executor().spawn(future))
    }
}

/// 后台任务句柄。M3.0 包 [`Task<R>`]；`abort` stub（M3.1）。
pub struct AsyncTaskHandle<R>(pub Task<R>);

impl<R> AsyncTaskHandle<R> {
    /// 底层 gpui `Task`。
    pub fn task(&self) -> &Task<R> {
        &self.0
    }

    /// M3.1 实做（§3.17.7）。M3.0 不支持取消。
    pub fn abort(&self) {
        // TODO(M3.1): 真正的 abort（依赖调度器取消语义 + 窗口关闭联动）。
    }
}
