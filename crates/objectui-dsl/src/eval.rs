//! 共享 expression evaluator（dsl_spec §11.6 / DESIGN M6.5）。
//!
//! 两条路径（codegen / interp）共用一个 AST 遍历点 [`walk_expr`]，分派到
//! [`ExprEval`] visitor 的各 `emit_*` 方法。这保证"两路径行为一致"是结构
//! 保证（而非镜像复制），且 §7 严格类型决策单点落地。
//!
//! 设计要点：
//! - `ExprEval::Out` 是各路径的产出类型（codegen: `TokenStream`；interp:
//!   `BridgeValue`）。visitor 持各自上下文（scope / prop / cx）。
//! - `resolve_scope(name)` 返回 [`ScopeKind`]，让 walker 在 `Ident` 与
//!   `Member` 两种位置统一处理"controller 属性成员访问"特殊路径：当
//!   `base` 是 prop 标识（`controller`）时，`controller.field` 走
//!   `emit_controller_member`（interp: `get_member`；codegen:
//!   `prop.read(cx).field()`），而非通用 `emit_member(base_out, field)`
//!   ——interp 的 `BridgeValue` 无方法分发能力，无法在 `emit_member` 里
//!   识别 base 是否源自 controller。
//! - 错误：[`OuiError`]（§10）带 span + 类别（Parse/Type/Binding）。codegen
//!   路径转 `compile_error!`/`syn::Error`；interp 路径返回 `Result`（M6.4
//!   起由 `compile_root` 向上传播，本批 visitor 仍可 panic 兜底）。

use crate::ast::{BinOp, Expr, ExprPart, Span, Unit};

// ===== §10 错误模型 =====

/// Evaluator 产生的错误（§10）。codegen 路径转 `syn::Error`，interp 路径
/// 返回 `Result` 向上传播（Batch 5 起）。span 取自 AST 节点（DSL 源 span）。
#[derive(Debug, Clone)]
pub struct OuiError {
    pub category: ErrorCategory,
    pub message: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
    Parse,
    Type,
    Binding,
}

impl OuiError {
    pub fn new(category: ErrorCategory, message: impl Into<String>, span: Span) -> Self {
        Self { category, message: message.into(), span }
    }
    pub fn parse(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorCategory::Parse, message, span)
    }
    pub fn type_(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorCategory::Type, message, span)
    }
    pub fn binding(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorCategory::Binding, message, span)
    }
}

impl std::fmt::Display for OuiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cat = match self.category {
            ErrorCategory::Parse => "parse",
            ErrorCategory::Type => "type",
            ErrorCategory::Binding => "binding",
        };
        write!(f, "[{}] {} (at {})", cat, self.message, self.span.start)
    }
}

impl std::error::Error for OuiError {}

// ===== 作用域分类 =====

/// 标识符在当前作用域的归属（§11.6 共享 evaluator 统一解析）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// `let` 绑定的局部名（携带名）。
    Let,
    /// `for var in ...` 的循环变量。
    LoopVar,
    /// bridge prop 标识（约定 `controller`）。`controller.field` 走
    /// [`ExprEval::emit_controller_member`]。
    Prop,
    /// 未知名（evaluator 报错）。
    Unknown,
}

/// 模板字符串的一个 part（walk 后）：字面片段或已求值的表达式产出。
#[derive(Debug, Clone)]
pub enum WalkedPart<Out> {
    Lit(String),
    Expr(Out),
}

// ===== visitor trait =====

/// 表达式求值 visitor（§11.6）。两条路径各实现一份，`walk_expr` 单点遍历。
///
/// 方法语义对应 `Expr` 变体；各方法返回 `Result<Out, OuiError>`。默认实现
/// 全部返回 `binding` 类错误"not supported"——visitor 只覆写自己支持的变体，
/// 其余自然报错（而非静默落进 `_ => panic`）。
pub trait ExprEval {
    type Out;

    fn emit_number(&mut self, s: &str, unit: Unit, span: Span) -> Result<Self::Out, OuiError>;
    fn emit_string(&mut self, s: &str, span: Span) -> Result<Self::Out, OuiError>;
    fn emit_bool(&mut self, b: bool, span: Span) -> Result<Self::Out, OuiError>;

    /// 标识符求值。visitor 内部据 `resolve_scope` 分派：
    /// - `Let`/`LoopVar` → 局部名引用；
    /// - `Prop` → 整个 prop 句柄（codegen: `prop.read(cx)`；interp: `None`）。
    fn emit_ident(&mut self, name: &str, span: Span) -> Result<Self::Out, OuiError>;

    /// `controller.<field>` 属性成员访问（§5.2 simple bridge path）。
    /// interp: `BridgeDispatch::get_member(field)`；codegen:
    /// `prop.read(cx).field()`。
    fn emit_controller_member(
        &mut self,
        field: &str,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    /// `base.field` 通用成员访问（非 controller）。codegen: `base.field()`；
    /// interp: `BridgeValue` 无方法分发 → 报错。
    fn emit_member(
        &mut self,
        base: Self::Out,
        field: &str,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    /// `callee(args)` 调用。codegen: `callee(args)`；interp: `BridgeValue`
    /// 无调用能力 → 报错（回调路径由 `extract_controller_method` 单独处理）。
    fn emit_call(
        &mut self,
        callee: Self::Out,
        args: Vec<Self::Out>,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    /// `base.field(args)` 方法调用语法（区别于 [`ExprEval::emit_call`] 的
    /// `callee(args)` 函数调用，也区别于 [`ExprEval::emit_member`] 的
    /// `base.field()` 属性读——后者加 `()`，前者不加）。codegen:
    /// `#base.#field(#(#args),*)`；interp eval_expr 不支持（回调单独处理）。
    /// walker 在 `Call { callee: Member{..} }` 时走此路径。
    fn emit_method_call(
        &mut self,
        base: Self::Out,
        field: &str,
        args: Vec<Self::Out>,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    fn emit_binary(
        &mut self,
        op: BinOp,
        lhs: Self::Out,
        rhs: Self::Out,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    fn emit_unary(
        &mut self,
        op: char,
        expr: Self::Out,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    fn emit_ternary(
        &mut self,
        cond: Self::Out,
        then: Self::Out,
        els: Self::Out,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    /// 模板字符串：walk 已把每个 `ExprPart` 求值成 `WalkedPart<Out>`。
    fn emit_template(
        &mut self,
        parts: Vec<WalkedPart<Self::Out>>,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    fn emit_list(
        &mut self,
        items: Vec<Self::Out>,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    fn emit_named_table(
        &mut self,
        entries: Vec<(String, Self::Out)>,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    /// `#hex` 颜色字面量。codegen: 构造 `Hsla`；interp: `BridgeValue::Color`。
    fn emit_color(&mut self, hex: &str, span: Span) -> Result<Self::Out, OuiError>;

    /// `tr"..."` 国际化字符串（v0 = identity）。
    fn emit_tr_string(&mut self, s: &str, span: Span) -> Result<Self::Out, OuiError>;

    /// `@"path"` 资源引用（M7.0，v0 = identity，传 path 字符串）。
    fn emit_resource(&mut self, s: &str, span: Span) -> Result<Self::Out, OuiError>;

    /// 函数调用 `name(args)`（callee 是裸标识符）。codegen: `::path::name(args)`；
    /// interp: 颜色函数 `lighten`/`darken`/`desaturate` 等在此处理。
    fn emit_function_call(
        &mut self,
        name: &str,
        args: Vec<Self::Out>,
        span: Span,
    ) -> Result<Self::Out, OuiError>;

    /// 解析标识符在当前作用域的归属。walker 在 `Ident` 与 `Member` 两种
    /// 位置都需要它（判断 `base` 是否 prop）。
    fn resolve_scope(&self, name: &str) -> ScopeKind;
}

// ===== 单点遍历 =====

/// 递归遍历 `Expr`，分派到 visitor 的 `emit_*` 方法。**唯一**遍历点——
/// 两条路径都经此，保证变体覆盖一致。
pub fn walk_expr<V: ExprEval>(e: &Expr, v: &mut V) -> Result<V::Out, OuiError> {
    match e {
        Expr::Number(s, unit, span) => v.emit_number(s, *unit, span.clone()),
        Expr::String(s, span) => v.emit_string(s, span.clone()),
        Expr::Bool(b, span) => v.emit_bool(*b, span.clone()),
        Expr::Ident(name, span) => v.emit_ident(name, span.clone()),
        Expr::Template(parts, span) => {
            // 单点遍历 ExprPart：Lit 直取，Expr 递归 walk_expr。
            let mut walked: Vec<WalkedPart<V::Out>> = Vec::with_capacity(parts.len());
            for p in parts {
                match p {
                    ExprPart::Lit(l) => walked.push(WalkedPart::Lit(l.clone())),
                    ExprPart::Expr(inner) => {
                        walked.push(WalkedPart::Expr(walk_expr(inner, v)?));
                    }
                }
            }
            v.emit_template(walked, span.clone())
        }
        Expr::Member { base, field, span } => {
            // `controller.field` 特殊路径：base 是 prop 标识 → 走
            // emit_controller_member（interp 需 get_member 而非方法分发）。
            if let Expr::Ident(name, _) = base.as_ref() {
                if v.resolve_scope(name) == ScopeKind::Prop {
                    return v.emit_controller_member(field, span.clone());
                }
            }
            let b = walk_expr(base, v)?;
            v.emit_member(b, field, span.clone())
        }
        Expr::Call { callee, args, span } => {
            let mut a = Vec::with_capacity(args.len());
            for arg in args {
                a.push(walk_expr(arg, v)?);
            }
            // `name(args)` 函数调用：callee 是裸标识符 → 走 emit_function_call。
            if let Expr::Ident(name, _) = callee.as_ref() {
                return v.emit_function_call(name, a, span.clone());
            }
            // `base.field(args)` 方法调用语法：callee 是 Member → 走
            // emit_method_call（codegen: `#base.#field(args)`，不加额外 `()`）。
            if let Expr::Member { base: mbase, field, .. } = callee.as_ref() {
                let b = walk_expr(mbase, v)?;
                return v.emit_method_call(b, field, a, span.clone());
            }
            let c = walk_expr(callee, v)?;
            v.emit_call(c, a, span.clone())
        }
        Expr::Binary { op, lhs, rhs, span } => {
            let l = walk_expr(lhs, v)?;
            let r = walk_expr(rhs, v)?;
            v.emit_binary(*op, l, r, span.clone())
        }
        Expr::Unary { op, expr, span } => {
            let inner = walk_expr(expr, v)?;
            v.emit_unary(*op, inner, span.clone())
        }
        Expr::Ternary { cond, then, els, span } => {
            let c = walk_expr(cond, v)?;
            let t = walk_expr(then, v)?;
            let e = walk_expr(els, v)?;
            v.emit_ternary(c, t, e, span.clone())
        }
        Expr::List(items, span) => {
            let mut v_items: Vec<V::Out> = Vec::with_capacity(items.len());
            for it in items {
                v_items.push(walk_expr(it, v)?);
            }
            v.emit_list(v_items, span.clone())
        }
        Expr::NamedTable(entries_raw, span) => {
            let mut entries: Vec<(String, V::Out)> = Vec::with_capacity(entries_raw.len());
            for (k, ve) in entries_raw {
                entries.push((k.clone(), walk_expr(ve, v)?));
            }
            v.emit_named_table(entries, span.clone())
        }
        Expr::Color(hex, span) => v.emit_color(hex, span.clone()),
        Expr::TrString(s, span) => v.emit_tr_string(s, span.clone()),
        Expr::Resource(s, span) => v.emit_resource(s, span.clone()),
    }
}

/// 默认 `emit_*` 兜底：返回 `binding` 类"not supported"错误。visitor 只
/// 覆写支持的变体。提供为自由函数而非 trait 默认实现，避免每个 visitor
/// 都要写一堆 `Err(...)`——通过 `default_*` helper 在 impl 里一行调用。
pub mod defaults {
    use super::*;

    pub fn unsupported<V: ExprEval>(what: &str, span: Span) -> Result<V::Out, OuiError> {
        Err(OuiError::binding(format!("{what} not supported by this evaluator"), span))
    }

    /// 默认 `emit_method_call` 兜底：未支持方法调用。
    pub fn unsupported_method_call<V: ExprEval>(
        span: Span,
    ) -> Result<V::Out, OuiError> {
        Err(OuiError::binding(
            "method call `base.field(args)` not supported by this evaluator",
            span,
        ))
    }

    /// 默认 `emit_color` 兜底。
    pub fn unsupported_color<V: ExprEval>(span: Span) -> Result<V::Out, OuiError> {
        Err(OuiError::binding("color literal not supported by this evaluator", span))
    }

    /// 默认 `emit_tr_string` 兜底。
    pub fn unsupported_tr<V: ExprEval>(span: Span) -> Result<V::Out, OuiError> {
        Err(OuiError::binding("tr\"...\" not supported by this evaluator", span))
    }

    /// 默认 `emit_function_call` 兜底。
    pub fn unsupported_function_call<V: ExprEval>(
        span: Span,
    ) -> Result<V::Out, OuiError> {
        Err(OuiError::binding(
            "function call `name(args)` not supported by this evaluator",
            span,
        ))
    }
}
