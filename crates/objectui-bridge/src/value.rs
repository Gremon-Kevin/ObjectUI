//! `BridgeValue` — 动态值类型，供 interp 运行时按字段名读取 bridge 状态。
//!
//! interp 在 runtime 只有 AST 里的字段名字符串——Rust 没有反射，没法凭字符串
//! 调 `field()` getter。`#[bridge]` 宏生成的 `BridgeDispatch` impl 把每个
//! `#[property]` / `#[invokable]` 映射成 match 分派，返回/接收 `BridgeValue`。
//! interp 拿 `Entity<T: BridgeDispatch>` + 字段名串走这条动态分发路径。
//!
//! 覆盖范围：bool / i32 / i64 / f32 / f64 / SharedString / List / Map。
//! Map 用于非标量 for-iter（`item.text` 字段访问）。

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::object::BridgeRead;
use objectui_core::{Hsla, SharedString};

/// f64 → 短字符串：消除二进制浮点噪声（`0.7000000000000001` → `"0.7"`），
/// 整数去小数点（`3.0` → `"3"`）。round 到 6 位小数后 trim 尾 0。
///
/// 用途：`{controller.volume}` 模板插值 / NumberField 标签——避免 step
/// 浮点累加（0.1 连加）在显示层越变越长。
fn fmt_float_short(v: f64) -> String {
    if !v.is_finite() {
        return format!("{v}");
    }
    let r = (v * 1e6).round() / 1e6;
    if r == r.trunc() {
        return format!("{}", r as i64);
    }
    let mut s = format!("{r}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

/// 动态值类型。`#[bridge]` 宏生成 `BridgeValue::from(self.field())` 形式的分派。
pub enum BridgeValue {
    None,
    Bool(bool),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    String(SharedString),
    /// 列表：供 interp `for var in controller.list_prop` 迭代。
    List(Vec<BridgeValue>),
    /// 命名表（M6.8）：供非标量 for-iter 的手工序列化路径。业务对象 getter
    /// 把 `Vec<T>` 映射成 `Vec<BridgeValue::Map>`，interp 的 `emit_member`
    /// 按字段名查 Map。`{ item.text }` → `item.as_map().get("text")`。
    /// **遗留**：新代码应优先用 `Object`（自动包装路径，Batch 2）。
    Map(BTreeMap<String, BridgeValue>),
    /// 类型擦除的对象（读路径）：`#[bridge]` 宏把返回非标量类型的 getter
    /// 自动包装成 `BridgeValue::Object(Rc::new(self.field()))`，interp 的
    /// `emit_member` 经 `obj.get_member(field)` 读取（无需手工 Map 序列化）。
    /// 用 `Rc<dyn BridgeRead>` 而非 `Box`：locals 栈 / emit_ident 需克隆
    /// BridgeValue，Rc 克隆保对象身份（Box<dyn> 非 Clone）。
    Object(Rc<dyn BridgeRead>),
    /// 颜色值（M7.0）：`#hex` 字面量 + 颜色函数结果。
    Color(Hsla),
}

impl Clone for BridgeValue {
    fn clone(&self) -> Self {
        match self {
            BridgeValue::None => BridgeValue::None,
            BridgeValue::Bool(v) => BridgeValue::Bool(*v),
            BridgeValue::I32(v) => BridgeValue::I32(*v),
            BridgeValue::I64(v) => BridgeValue::I64(*v),
            BridgeValue::F32(v) => BridgeValue::F32(*v),
            BridgeValue::F64(v) => BridgeValue::F64(*v),
            BridgeValue::String(s) => BridgeValue::String(s.clone()),
            BridgeValue::List(v) => BridgeValue::List(v.clone()),
            BridgeValue::Map(m) => BridgeValue::Map(m.clone()),
            // Object 用 Rc 克隆（保对象身份），interp locals 栈持跨迭代。
            BridgeValue::Object(o) => BridgeValue::Object(::std::rc::Rc::clone(o)),
            BridgeValue::Color(c) => BridgeValue::Color(*c),
        }
    }
}

impl std::fmt::Debug for BridgeValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeValue::None => f.debug_struct("BridgeValue::None").finish(),
            BridgeValue::Bool(v) => f.debug_tuple("Bool").field(v).finish(),
            BridgeValue::I32(v) => f.debug_tuple("I32").field(v).finish(),
            BridgeValue::I64(v) => f.debug_tuple("I64").field(v).finish(),
            BridgeValue::F32(v) => f.debug_tuple("F32").field(v).finish(),
            BridgeValue::F64(v) => f.debug_tuple("F64").field(v).finish(),
            BridgeValue::String(s) => f.debug_tuple("String").field(s).finish(),
            BridgeValue::List(v) => f.debug_tuple("List").field(v).finish(),
            BridgeValue::Map(m) => f.debug_tuple("Map").field(m).finish(),
            // Box<dyn BridgeRead> 不可 Debug——打印占位。
            BridgeValue::Object(_) => f.debug_tuple("Object").field(&"[dyn BridgeRead]").finish(),
            BridgeValue::Color(c) => f.debug_tuple("Color").field(c).finish(),
        }
    }
}

impl BridgeValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            BridgeValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            BridgeValue::I32(v) => Some(*v),
            BridgeValue::I64(v) => Some(*v as i32),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            BridgeValue::I64(v) => Some(*v),
            BridgeValue::I32(v) => Some(*v as i64),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match self {
            BridgeValue::F32(v) => Some(*v),
            BridgeValue::F64(v) => Some(*v as f32),
            BridgeValue::I32(v) => Some(*v as f32),
            BridgeValue::I64(v) => Some(*v as f32),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            BridgeValue::F64(v) => Some(*v),
            BridgeValue::F32(v) => Some(*v as f64),
            BridgeValue::I32(v) => Some(*v as f64),
            BridgeValue::I64(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn as_string(&self) -> Option<SharedString> {
        match self {
            BridgeValue::String(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// Map 字段访问（`item.text` → `item.as_map().get("text").cloned()`）。
    pub fn as_map(&self) -> Option<&BTreeMap<String, BridgeValue>> {
        match self {
            BridgeValue::Map(m) => Some(m),
            _ => None,
        }
    }

    /// Object 读路径访问（`item.text` → `obj.get_member("text")`）。
    /// 返回 `&dyn BridgeRead` 供调用方 `get_member`。
    pub fn as_object(&self) -> Option<&dyn BridgeRead> {
        match self {
            BridgeValue::Object(o) => Some(Rc::as_ref(o)),
            _ => None,
        }
    }

    /// 颜色访问（`#hex` 字面量 / 颜色函数结果）。
    pub fn as_color(&self) -> Option<Hsla> {
        match self {
            BridgeValue::Color(c) => Some(*c),
            _ => None,
        }
    }

    /// 模板插值用：把任意变体转成 `SharedString`。
    pub fn to_string_value(&self) -> SharedString {
        match self {
            BridgeValue::None => SharedString::from(""),
            BridgeValue::Bool(b) => SharedString::from(b.to_string()),
            BridgeValue::I32(v) => SharedString::from(v.to_string()),
            BridgeValue::I64(v) => SharedString::from(v.to_string()),
            BridgeValue::F32(v) => SharedString::from(fmt_float_short(*v as f64)),
            BridgeValue::F64(v) => SharedString::from(fmt_float_short(*v)),
            BridgeValue::String(s) => s.clone(),
            BridgeValue::List(_) => SharedString::from("[list]"),
            BridgeValue::Map(_) => SharedString::from("{map}"),
            BridgeValue::Object(_) => SharedString::from("[object]"),
            BridgeValue::Color(_) => SharedString::from("[color]"),
        }
    }

    /// interp `for var in expr` 迭代用：List → 返回内部 Vec；标量 → 单元
    /// Vec 含自身（便于 `for x in controller.flag` 容错）；None → 空。
    /// Object → 单元素 Vec（`List[Object]` 解包为多个 Object 由 List 路径处理）。
    pub fn into_iter_items(self) -> Vec<BridgeValue> {
        match self {
            BridgeValue::List(v) => v,
            BridgeValue::None => Vec::new(),
            other => vec![other],
        }
    }
}

impl From<bool> for BridgeValue {
    fn from(v: bool) -> Self { BridgeValue::Bool(v) }
}
impl From<i32> for BridgeValue {
    fn from(v: i32) -> Self { BridgeValue::I32(v) }
}
impl From<i64> for BridgeValue {
    fn from(v: i64) -> Self { BridgeValue::I64(v) }
}
impl From<usize> for BridgeValue {
    fn from(v: usize) -> Self { BridgeValue::I64(v as i64) }
}
impl From<u32> for BridgeValue {
    fn from(v: u32) -> Self { BridgeValue::I64(v as i64) }
}
impl From<f32> for BridgeValue {
    fn from(v: f32) -> Self { BridgeValue::F32(v) }
}
impl From<f64> for BridgeValue {
    fn from(v: f64) -> Self { BridgeValue::F64(v) }
}
impl From<&str> for BridgeValue {
    fn from(v: &str) -> Self { BridgeValue::String(SharedString::from(v)) }
}
impl From<String> for BridgeValue {
    fn from(v: String) -> Self { BridgeValue::String(SharedString::from(v)) }
}
impl From<SharedString> for BridgeValue {
    fn from(v: SharedString) -> Self { BridgeValue::String(v) }
}
impl From<&SharedString> for BridgeValue {
    fn from(v: &SharedString) -> Self { BridgeValue::String(v.clone()) }
}
impl From<Vec<BridgeValue>> for BridgeValue {
    fn from(v: Vec<BridgeValue>) -> Self { BridgeValue::List(v) }
}
impl From<BTreeMap<String, BridgeValue>> for BridgeValue {
    fn from(v: BTreeMap<String, BridgeValue>) -> Self { BridgeValue::Map(v) }
}
impl From<Hsla> for BridgeValue {
    fn from(v: Hsla) -> Self { BridgeValue::Color(v) }
}

impl Default for BridgeValue {
    fn default() -> Self { BridgeValue::None }
}
