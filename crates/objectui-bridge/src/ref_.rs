//! `BridgeRef<T>`：bridge 实例句柄，view 函数用它读取/更新业务对象。
//!
//! 包装 gpui [`Entity<T>`]。`Entity` 本身 `Clone`（仅是句柄，内部 Rc 引用计数），
//! 故 `BridgeRef<T>` 也 `Clone`（不要求 `T: Clone`）。

use objectui_core::{App, Context, Entity};

/// bridge 实例句柄。由 `#[bridge]` 宏生成的 `register` 构造器或
/// `cx.new(|_| CounterController { ... })` 直接创建后包成 `BridgeRef`。
pub struct BridgeRef<T> {
    entity: Entity<T>,
}

impl<T> BridgeRef<T> {
    pub fn new(entity: Entity<T>) -> Self {
        Self { entity }
    }

    /// 底层 gpui `Entity`。
    pub fn entity(&self) -> &Entity<T> {
        &self.entity
    }

    /// 读快照（不可变）。view 函数里 `controller.read(cx).count()` 即建立
    /// 该 entity 在当前窗口的追踪（gpui `tracked_entities`），后续 setter
    /// 调 `notify` 自动 invalidate 关联窗口（§3.10 codegen 路径）。
    pub fn read<'a>(&self, cx: &'a App) -> &'a T
    where
        T: 'static,
    {
        self.entity.read(cx)
    }

    /// 更新业务对象。`update` 闭包拿到 `&mut T` + `&mut Context<T>`，
    /// 内部调 `cx.notify()` 触发响应式重渲染。
    pub fn update<R, F>(&self, cx: &mut App, update: F) -> R
    where
        T: 'static,
        F: FnOnce(&mut T, &mut Context<T>) -> R,
    {
        self.entity.update(cx, update)
    }
}

impl<T> Clone for BridgeRef<T> {
    fn clone(&self) -> Self {
        Self { entity: self.entity.clone() }
    }
}
