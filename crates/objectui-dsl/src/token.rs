//! Token kinds for the `.oui` DSL lexer (DESIGN §3.5 语法契约, DSL v0.3).
//!
//! 裸 `<` / `>` 允许（用作比较运算符 + 泛型分隔）；`<<` / `>>` 是 slot
//! 运算符（靠"前面是否有空白"与泛型闭合 `Vec<Vec<Todo>>` 的两个 `Lt`/`Gt`
//! 区分）。`::` 是路径分隔。`=` 单向绑定，`<=>` 双向，`=>` 回调箭头。

use crate::ast::{Span, Unit};

/// 模板字符串的一个片段：字面文本或原始表达式文本（未词法分析的 `{...}` 内容，
/// 由 parser 二次 `Lexer::new` + `Parser::parse_expr` 转成 `Expr`）。
#[derive(Debug, Clone, PartialEq)]
pub enum TemplatePart {
    Lit(String),
    RawExpr(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // ── 字面量 / 标识 ──
    Ident(String),
    Number(String, Option<Unit>),
    String(String),                       // 普通字符串（无 `{expr}` 插值）
    Template(Vec<TemplatePart>),           // 含 `{expr}` 插值的字符串
    Color(String),                        // `#hex` 颜色字面量（含 `#`，如 "#ff0066" / "#rgb" / "#rrggbbaa"）
    TrString(String),                     // `tr"..."` 国际化字符串（v0 = identity）
    Resource(String),                     // `@"path"` 资源引用（M7.0，v0 不加载，仅传 path 字符串）
    // ── 标点 ──
    LBrace, RBrace,
    LParen, RParen,
    LBracket, RBracket,
    Comma,
    Semicolon,
    Colon,
    Colon2,        // ::  （路径分隔）
    Dot,
    LShift,        // <<  （slot 定义；前有空白时产出）
    RShift,        // >>  （slot 注入；前有空白时产出）
    // ── 操作符 ──
    Eq,            // =   （单向绑定赋值）
    DoubleArrow,   // <=> （双向绑定）
    Arrow,         // =>  （回调箭头）
    Plus, Minus, Star, Slash, Percent,
    Lt, Gt, Le, Ge, EqEq, NotEq,
    Bang,
    And, Or,        // &&  ||
    Question,       // ?   （三元）
    // ── 关键字（§3.5 保留字） ──
    KwImport,
    KwComponent,
    KwProp,         // prop
    KwRender,       // render
    KwSignal,       // signal
    KwIf, KwElif, KwElse,
    KwFor, KwIn,
    KwLet,
    KwSlot,         // slot — `<<` 别名（定义）
    KwAs,
    KwTrue, KwFalse,
    KwId,           // id  （保留）
    KwTransition,   // transition （M7.2 动画块）
    KwSwitch,      // switch （M7.0 match）
    KwCase,        // case （M7.0 switch 分支）
    KwKeyframes,   // @keyframes （M7.2 关键帧动画）
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}
