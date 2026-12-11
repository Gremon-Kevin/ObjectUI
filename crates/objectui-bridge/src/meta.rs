//! Bridge 元数据：编译期由 `#[bridge]` 宏生成，登记属性 / 可调用成员。

use std::any::TypeId;

/// bridge 成员的类别（§3.17.7 member 表）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    /// 单/双向属性（`#[property(get, set)]` 或 `<=>` 双向）。
    Property,
    /// 可调用方法（`#[invokable]`），供 `=> controller.x()` 回调转发。
    Invokable,
    /// 信号（声明式 `signal`）。
    Signal,
}

/// 单个成员的元数据。`&'static` 切片挂在 [`BridgeMeta::members`]。
#[derive(Debug, Clone, Copy)]
pub struct MemberMeta {
    pub(crate) name: &'static str,
    pub(crate) kind: MemberKind,
}

impl MemberMeta {
    pub const fn property(name: &'static str) -> Self {
        Self { name, kind: MemberKind::Property }
    }
    pub const fn invokable(name: &'static str) -> Self {
        Self { name, kind: MemberKind::Invokable }
    }
    pub const fn signal(name: &'static str) -> Self {
        Self { name, kind: MemberKind::Signal }
    }
}

/// bridge 类型的运行时元数据。`#[bridge]` 宏为每个 bridge 生成一个
/// `static BRIDGE_META: BridgeMeta`，并通过 [`inventory::submit!`] 登记一个
/// [`BridgeMetaBuilder`]（包装返回 `BridgeMeta` 的构造函数），仿 gpui
/// `MacroActionBuilder` 模式（`zed/crates/gpui/src/action.rs:267`）。
#[derive(Debug, Clone, Copy)]
pub struct BridgeMeta {
    pub(crate) type_name: &'static str,
    pub(crate) type_id: TypeId,
    pub(crate) members: &'static [MemberMeta],
}

impl BridgeMeta {
    /// codegen 生成 `static BRIDGE_META` 的构造器（字段已收窄 `pub(crate)`）。
    pub fn new(
        type_name: &'static str,
        type_id: TypeId,
        members: &'static [MemberMeta],
    ) -> Self {
        Self { type_name, type_id, members }
    }
}

/// inventory 收集的构造器（方案 A 分布段注册）。包装一个
/// `fn() -> BridgeMeta`，让运行时按需构造元数据（`TypeId::of::<T>()` 非
/// const，不能直接进 static，故沿用 gpui 的 builder-fn 间接层）。
pub struct BridgeMetaBuilder(pub(crate) fn() -> BridgeMeta);

impl BridgeMetaBuilder {
    /// codegen 生成 `inventory::submit!` 的构造器（元组字段已收窄 `pub(crate)`）。
    /// `const fn` 因为 `inventory::submit!` 展开为 static 上下文，非 const 无法
    /// 在 static 中构造（tuple-struct 字面量原本可作 static，字段收窄后改用
    /// const 构造器恢复等价能力）。
    pub const fn new(f: fn() -> BridgeMeta) -> Self {
        Self(f)
    }
}

inventory::collect!(BridgeMetaBuilder);
