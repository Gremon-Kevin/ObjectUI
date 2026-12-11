//! `BridgeObject` / `BridgeRead` / `BridgeDispatch` trait 层。
//!
//! 设计取舍见模块历史：struct 宏 + impl 块宏两次独立宏调用，跨 item static
//! 不可在编译期读 → dispatch 单独成 trait。M5 用单一 `BridgeDispatch`；本批
//! （M6 收尾）把读路径拆出 `BridgeRead`——对象安全（`get_member` 无
//! `where Self: Sized`），允许 `dyn BridgeRead`，从而支持 `BridgeValue::Object`
//! + 跨 prop 只读 + for-iter 自动包装（getter 返回 `Vec<X>` → `List[Object]`）。
//! 写路径 `set_member`/`invoke` 需 `Context<Self>`，不可擦除，仍留 `BridgeDispatch`。
//!
//! trait 层级：`BridgeObject`（meta）← `BridgeRead`（对象安全读）←
//! `BridgeDispatch`（写 + invoke，`Self: Sized`）。

use std::rc::Rc;

use crate::meta::BridgeMeta;
use crate::value::BridgeValue;
use objectui_core::{App, Context, Entity};

/// 业务对象的运行时 trait。`#[oui::bridge]` 标在 struct 上时自动生成实现，
/// 返回该类型编译期生成的 `&'static BridgeMeta`。
pub trait BridgeObject: 'static {
    fn bridge_meta(&self) -> &'static BridgeMeta;
}

/// 对象安全读路径。`#[bridge] impl X { ... }` 块宏生成。`dyn BridgeRead`
/// 可用——interp 把 getter 返回的非标量值包装成 `BridgeValue::Object
/// (Box<dyn BridgeRead>)`，使 `for item in controller.todos { item.text }`
/// 经 `obj.get_member("text")` 读取（无需手工序列化成 Map）。
///
/// 与 [`BridgeDispatch`] 分拆：`get_member` 无 `where Self: Sized`，
/// trait object 安全。写路径需 `Context<Self>`，留 `BridgeDispatch`。
pub trait BridgeRead: BridgeObject {
    /// 名分发读取。`#[bridge]` 宏生成 `match name { "count" =>
    /// Some(BridgeValue::from(self.count())), _ => None }`。getter 返回
    /// 非标量类型时宏按 `classify_ret_ty` 自动包装成 `Object`/`List[Object]`。
    fn get_member(&self, name: &str) -> Option<BridgeValue>;
}

/// 写 + invoke 名分发 trait。`#[bridge] impl X { ... }` 块宏生成。
/// interp 持 `Entity<T: BridgeDispatch>`，`<=>` 写半经 `set_member`，
/// `=> controller.m()` 回调经 `invoke`。
///
/// 方法上 `where Self: Sized` 让 `Context<Self>` 合法（`Context<T>: T: Sized`），
/// 同时把方法排除出 trait object 分发——interp 走泛型 `Interp<T>`，不用
/// `dyn BridgeDispatch`，无碍。读路径经 supertrait `BridgeRead`。
pub trait BridgeDispatch: BridgeRead {
    /// 名分发写入（双向绑定用）。按 ret_ty 选 `BridgeValue` 访问器调
    /// `self.set_<name>(v, cx)`（宏生成的 auto-setter）。
    fn set_member(
        &mut self,
        name: &str,
        value: BridgeValue,
        cx: &mut Context<Self>,
    ) where
        Self: Sized;

    /// 名分发 invokable 调用。`#[bridge]` 宏生成 `match name {
    /// "increment" => self.increment(cx), _ => {} }`。按方法签名解码 args。
    fn invoke(
        &mut self,
        name: &str,
        args: &[BridgeValue],
        cx: &mut Context<Self>,
    ) where
        Self: Sized;
}

/// 对象安全 entity 句柄：把 `Entity<T: BridgeDispatch>` 擦除成 `dyn BridgeHandle`，
/// 使 `Interp` 不再需要泛型 `T`。读/写都经 `cx`（entity 内部经 `EntityMap` 锁）。
///
/// `BridgeEntity<T>` generic impl 内部 monomorphize 调 `Entity<T>::read`/`update`，
/// 再委托 `BridgeRead::get_member` / `BridgeDispatch::set_member`/`invoke`——
/// 故 `dyn BridgeHandle` vtable 指向单态化方法，绕过 `Context<Self>: Self: Sized`
/// 屏障（不在 trait object 层做 dispatch，而是经具体 `T` 的 update 闭包）。
///
/// interp 持 `Rc<dyn BridgeHandle>`（**非 Box**）：kit `on_change` 闭包是
/// `Rc<dyn Fn(...) + 'static>` 载体（非 Send），`Rc` 克隆句柄与之一致；
/// 闭包克隆句柄后 `invoke`/`set_member` 经 `EntityMap` 内部 `RwLock` 写，
/// `Rc` 共享不影响写。
pub trait BridgeHandle: 'static {
    /// 名分发读取。委托 `BridgeRead::get_member(&self, name)`。
    fn get_member(&self, name: &str, cx: &App) -> Option<BridgeValue>;
    /// 名分发写入。经 `entity.update(cx, |t, cx| BridgeDispatch::set_member(t, name, value, cx))`。
    fn set_member(&self, name: &str, value: BridgeValue, cx: &mut App);
    /// 名分发 invokable 调用。经 `entity.update(cx, |t, cx| BridgeDispatch::invoke(t, name, args, cx))`。
    fn invoke(&self, name: &str, args: &[BridgeValue], cx: &mut App);
    /// 可迁移属性名（plan §动态编译 状态迁移）。返回 `Property` 成员名列表，
    /// 供热重载 swap 时 `get_member` 全字段读出 → 新 `set_member` 灌入。
    /// `BridgeEntity<T>` 委托 `bridge_meta().members`（Property kind）。
    /// `DylibController` v0 返空（需 cdylib 导出 `member_names` ABI，deferred）。
    fn member_names(&self, _cx: &App) -> Vec<String> {
        Vec::new()
    }
}

/// `Entity<T: BridgeDispatch>` → `dyn BridgeHandle` 包装。interp 构造时
/// `Rc::new(BridgeEntity::new(entity)) as Rc<dyn BridgeHandle>`。
pub struct BridgeEntity<T: BridgeDispatch> {
    entity: Entity<T>,
}

impl<T: BridgeDispatch> BridgeEntity<T> {
    pub fn new(entity: Entity<T>) -> Self {
        Self { entity }
    }
}

impl<T: BridgeDispatch> BridgeHandle for BridgeEntity<T> {
    fn get_member(&self, name: &str, cx: &App) -> Option<BridgeValue> {
        let t = self.entity.read(cx);
        <T as BridgeRead>::get_member(t, name)
    }

    fn set_member(&self, name: &str, value: BridgeValue, cx: &mut App) {
        self.entity
            .update(cx, |t, cx| <T as BridgeDispatch>::set_member(t, name, value, cx));
    }

    fn invoke(&self, name: &str, args: &[BridgeValue], cx: &mut App) {
        self.entity
            .update(cx, |t, cx| <T as BridgeDispatch>::invoke(t, name, args, cx));
    }

    fn member_names(&self, cx: &App) -> Vec<String> {
        use crate::meta::MemberKind;
        self.entity.read(cx).bridge_meta()
            .members
            .iter()
            .filter(|m| m.kind == MemberKind::Property)
            .map(|m| m.name.to_string())
            .collect()
    }
}

/// `Rc<dyn BridgeHandle>` 便捷构造（demos 用：`bridge_handle(entity)`）。
pub fn bridge_handle<T: BridgeDispatch>(entity: Entity<T>) -> Rc<dyn BridgeHandle> {
    Rc::new(BridgeEntity::new(entity))
}
