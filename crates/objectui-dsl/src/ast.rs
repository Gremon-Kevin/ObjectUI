//! AST nodes for the `.oui` DSL (DESIGN §3.5).
//!
//! Span 保留以供热重载 span-level diff（§3.5b）。结构覆盖 v0.2 全语法
//! （counter.oui + todo_view.oui 全部节点）；codegen 在 M3.0 仅支持子集
//! （import / component / prop / render 块 / 块嵌套 / key=value 单向绑定 /
//! `{expr}` 插值 / `=> expr` 回调），其余节点在 codegen 报"未实现"编译错。

use std::ops::Range;

pub type Span = Range<u32>;

/// 数字字面量的单位（DSL v0.3 §2.5）。
/// 裸数字默认 `Px`；`8pt`/`50%` 显式指定。不支持 rem/em（deferred）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    Px,
    Pt,
    Percent,
}

#[derive(Debug, Clone)]
pub struct Document {
    pub imports: Vec<Import>,
    /// `.theme` 文件路径列表（DSL v0.3 §M7.3）。`import "path.theme"` →
    /// 字符串字面量 import 进此列表（区别于 Rust 路径 `import a::b`）。
    /// interp `compile_root_inner` 读这些文件，parse，合并 themes/classes/keyframes。
    pub theme_imports: Vec<String>,
    /// `window { }` 顶层声明（DSL v2 §5.2）：窗口尺寸/标题，`.rs` 启动时
    /// 注入 `WindowOptions`。每个 `.oui` 至多一个；`None` = 用默认。
    pub window: Option<WindowDecl>,
    pub components: Vec<Component>,
    pub themes: Vec<ThemeDecl>,
    pub classes: Vec<ClassDecl>,
    pub keyframes: Vec<KeyframesDecl>,
    pub span: Span,
}

/// `window { title = ".."; width = 800; height = 600 }` 顶层声明（DSL v2 §5.2）。
/// 只描述窗口初始参数；控件摆放仍在 `component` 的 render 树里。
#[derive(Debug, Clone, Default)]
pub struct WindowDecl {
    pub title: Option<String>,
    /// 逻辑像素（`width = 800`，px 可省略）。
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ImportItem {
    pub name: String,
    pub alias: Option<String>,
    pub span: Span,
}

/// Rust 风格 import（DSL v0.3 §3.2）。四形态：
/// - `import a::b` → path=[a], items=Some([b]), alias=None
/// - `import a::{b, c as d}` → path=[a], items=Some([b, Item{alias:d}]), alias=None
/// - `import a as kit` → path=[a], items=None, alias=Some(kit)
/// - `import a::{b, c} as kit` → path=[a], items=Some([b,c]), alias=Some(kit)
#[derive(Debug, Clone)]
pub struct Import {
    /// crate 路径段（`objectui_kit::Column` → ["objectui_kit"]；仅 crate 名，
    /// 不含被导入项——被导入项在 `items`）。
    pub path: Vec<String>,
    /// `None` = namespace import（`import a as kit`）；`Some` = item list。
    pub items: Option<Vec<ImportItem>>,
    /// 命名空间别名（`as kit`）。
    pub namespace_alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Component {
    /// PascalCase 类型名（如 `TodoListView`）。
    pub ty: String,
    pub members: Vec<Member>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Member {
    /// `prop name: Type [= init]` 属性声明。
    Property { prop: Property, span: Span },
    /// `render { body }` 关键字块。单 component 单 render。
    Render { body: Vec<Stmt>, span: Span },
    /// `signal name(params)` 信号声明。
    Signal { name: String, params: Vec<(String, String)>, span: Span },
    /// `handler { ... }` （保留）。
    Handler { signal: String, body: Vec<Stmt>, span: Span },
    /// 顶层嵌套子对象（成员位上的 child，非 render body 内）。
    Object { object: ObjectNode, span: Span },
}

#[derive(Debug, Clone)]
pub struct Property {
    pub ty: Type,
    pub name: String,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Type {
    /// 命名类型：`CounterController` / `String` / `Todo` / `Uuid`。
    /// 泛型参数（DSL v0.3 #6）：`Vec<Todo>` → Named("Vec", [Named("Todo", [])])。
    Named(String, Vec<Type>),
    /// `Invokable(id: Uuid)` 回调类型（带参数签名 + 返回类型）。
    Invokable {
        params: Vec<(String, Type)>,
        ret: Box<Type>,
    },
}

/// render body / 对象体内的语句。
#[derive(Debug, Clone)]
pub enum Stmt {
    /// 单向绑定 `path = expr`。
    Binding {
        path: Vec<String>,        // dotted key path, e.g. ["font", "size"]
        op: BindingOp,
        expr: Expr,
        span: Span,
    },
    /// 回调 `on-event = => expr` 或 `on-event = => { stmts }`。
    Callback {
        event: Vec<String>,       // dotted, e.g. ["on", "click"]
        body: CallbackBody,
        span: Span,
    },
    /// 嵌套子对象 `Ty[.modifier] { stmts }`。
    Object { object: ObjectNode, span: Span },
    /// `for var in iter { body }`。可选 `key` 子句（§3.6/§19.3）供列表项
    /// 稳定标识（热重载 node diff + 长列表虚拟化用）；可选 `animate` 子句
    /// 开启 FLIP 重排动画。
    For {
        var: String,
        iter: Expr,
        body: Vec<Stmt>,
        /// `key = expr` 子句求值；None 表示按位置键（v0）。
        key: Option<Expr>,
        /// `animate` / `animate = <ms>` 子句。None = 重排瞬时（默认）。
        /// **要求 `key` 存在**——无 key 时 identity 跟位置走，重排后 id 与
        /// 元素不对应，动画方向会反。parser 会拒绝这种组合。
        animate: Option<ForAnimate>,
        span: Span,
    },
    /// `if cond { body } elif cond { body } else { body }`。
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    /// `let name = expr`。
    Let {
        name: String,
        expr: Expr,
        span: Span,
    },
    /// `<< name` / `slot name`（定义，放置点） / `>> name { body }`（注入）。
    /// DSL v0.3：`slot` 是 `<<` 的别名；`slot { body }` 匿名注入已退役
    /// （注入必须 `>> name { body }`）。
    Slot {
        name: Option<String>,
        body: Vec<Stmt>,
        kind: SlotKind,
        span: Span,
    },
    /// 裸表达式语句（罕见；`=> { ... }` 块里方法调用转发）。
    Expr { expr: Expr, span: Span },
    /// `transition { duration = 200; easing = "ease_in_out"; properties = ["opacity"]; repeat = false }`
    /// (M7.2). v0 supports animating `opacity` (0→1 fade-in on mount). Other
    /// properties + bidirectional transitions are deferred.
    ///
    /// **bg 渐变（Phase 1）**：`properties = ["bg"]; from = #aaa; to = #bbb`
    /// → mount 时 bg 色 `from`→`to` 线性插值（HSLA 各分量 lerp）。真
    /// hover-state 色渐变 deferred（需 hover-state Entity + 每帧 lerp）。
    Transition {
        duration: f32,
        easing: String,
        properties: Vec<String>,
        repeat: bool,
        /// `from = #hex`（bg 渐变起点色；仅 `properties` 含 `"bg"` 时生效）。
        from: Option<Expr>,
        /// `to = #hex`（bg 渐变终点色）。
        to: Option<Expr>,
        span: Span,
    },
    /// `switch scrutinee { case v1 { } case v2 { } else { } }`（M7.0）。
    /// v0: scrutinee + 每个 case value 都求值，用 PartialEq 比较
    /// （scalar/string/bool）。`else { }` 是 fallback。
    Switch {
        scrutinee: Expr,
        cases: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
}

/// `for ... key = k animate [= <ms>]` 的 `animate` 子句 —— FLIP 重排动画。
///
/// keyed 列表重排时，存活项从旧槽位平滑滑到新槽位（而非瞬时跳变）。
/// 实现见 `objectui_core::Flip`：元素在 prepaint 期比对自己上一帧的
/// 位置，把差量作为补偿位移压进 offset stack 并随时间衰减到 0。
#[derive(Debug, Clone)]
pub struct ForAnimate {
    /// `animate = <ms>` 的时长表达式（毫秒）。`None` = 用内核默认时长
    /// （`objectui_core::FLIP_DEFAULT_DURATION`，180ms）。
    pub duration_ms: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingOp {
    /// `=`
    OneWay,
    /// `<=>`
    TwoWay,
}

/// Slot 语句的两种语义（DSL v0.3 §3.x）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotKind {
    /// `<< name` / `slot name`（无 body）：声明放置点。
    Define,
    /// `>> name { body }`：向命名 slot 注入子节点。
    Inject,
}

#[derive(Debug, Clone)]
pub enum CallbackBody {
    Expr(Expr),
    Block(Vec<Stmt>),
}

#[derive(Debug, Clone)]
pub struct ObjectNode {
    /// 类型名（`Column` / `Text` / `Button` / `div` ...）。
    pub ty: String,
    /// kit 修饰符（`Column.center { }` 的 `center`）。
    pub modifier: Option<String>,
    pub members: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Number(String, Unit, Span),
    String(String, Span),
    Bool(bool, Span),
    Ident(String, Span),
    /// `"...{expr}..."` 插值模板。
    Template(Vec<ExprPart>, Span),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        span: Span,
    },
    /// `!expr` / `-expr` 一元。
    Unary {
        op: char,
        expr: Box<Expr>,
        span: Span,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        span: Span,
    },
    /// `base.field` 成员访问。
    Member {
        base: Box<Expr>,
        field: String,
        span: Span,
    },
    /// 数组字面量（CSS short 1/2/4 元；3 元在 parser 拒绝；空 `[]` 合法）。
    List(Vec<Expr>, Span),
    /// 命名表 `{ key: val, ... }`。
    NamedTable(Vec<(String, Expr)>, Span),
    /// 三元 `cond ? a : b`。
    Ternary {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Box<Expr>,
        span: Span,
    },
    /// `#hex` 颜色字面量（含 `#`，如 "#ff0066"）。
    Color(String, Span),
    /// `tr"..."` 国际化字符串（v0 = identity）。
    TrString(String, Span),
    /// `@"path"` 资源引用（M7.0，v0 不加载，传 path 字符串）。
    Resource(String, Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add, Sub, Mul, Div, Mod,
    Lt, Gt, Le, Ge, Eq, Ne,
    And, Or,
}

#[derive(Debug, Clone)]
pub enum ExprPart {
    Lit(String),
    Expr(Expr),
}

// ──────────────────────────────────────────────────────────────────────
// theme / class 声明（M7.0 顶层）
// ──────────────────────────────────────────────────────────────────────

/// `theme Name [extends Parent] { color.x = expr ... }` 顶层声明（M7.0 继承）。
#[derive(Debug, Clone)]
pub struct ThemeDecl {
    pub name: String,
    /// `extends Parent` 子句（M7.0）。None = 无父主题。
    pub extends: Option<String>,
    /// `color.fg = #hex` 的 path（"color.fg"）+ expr 对。
    pub entries: Vec<(Vec<String>, Expr)>,
    /// v2 控件模板块：`button { background-color = ..; hover { .. } }`。
    /// 每个块 = 控件名 + base 样式绑定 + 伪类状态子块（hover/active/focus/...）。
    pub control_blocks: Vec<ControlBlockDecl>,
    pub span: Span,
}

/// v2 `.theme` 控件模板：`button { <base styles>; hover { <styles> } }`。
/// 语法与 `class` 块一致（人类可读），由 interp 展开成 `control_styles`
/// 的 dotted-path 条目（`["button","background-color"]` / `["button","hover",..]`）。
#[derive(Debug, Clone)]
pub struct ControlBlockDecl {
    /// 控件名（小写，如 `button` / `switch`）。
    pub control: String,
    /// base 样式绑定（`Stmt::Binding`，如 `background-color = #3366cc`）。
    pub base: Vec<Stmt>,
    /// 伪类状态子块：`hover { .. }` / `active { .. }` / `focus { .. }` 等。
    pub states: Vec<(String, Vec<Stmt>)>,
    pub span: Span,
}

/// `class Name[(params)] { ... }` 顶层声明。M7.0 mixin：带参数的 class。
/// `class card(px: w) { width = w }` + `class = card(120)` 调用时绑定 `w=120`。
#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<ClassStmt>,
    pub span: Span,
}

/// `@keyframes name { 0% { opacity = 0; background-color = #f00 } 100% { .. } }`。
/// frames 是 `(位置 0..1, 帧内 binding stmts)`——支持多属性关键帧
/// （opacity / background-color 等，属性名见 interp 插值表）。
#[derive(Debug, Clone)]
pub struct KeyframesDecl {
    pub name: String,
    pub frames: Vec<(f32, Vec<Stmt>)>,
    pub span: Span,
}

/// class body 内的语句：base 样式绑定或 state 子块。
#[derive(Debug, Clone)]
pub enum ClassStmt {
    /// base 样式绑定（复用 `Stmt::Binding`）。
    Binding(Stmt),
    /// `hover { ... }` / `pressed { ... }` / `focus { ... }` / `disabled { ... }` / `selected { ... }`。
    StateBlock {
        state: String,
        body: Vec<Stmt>,
        span: Span,
    },
}
