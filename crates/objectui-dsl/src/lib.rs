//! objectui-dsl
//!
//! CSS/TOML-like declarative UI language (`.oui` files): lexer, parser,
//! lossless AST. Uses `{ }` blocks (CSS rules) + `key = value` (TOML
//! assignments) + `#` line comments. Syntax contract in DESIGN §3.5.
//! DSL v0.3: Rust-style imports, `<<`/`>>` slots, `:` modifiers, number units.
//!
//! Lossless (span-preserving) AST so the interpreter can do span-level diff
//! for hot reload (DESIGN §3.5b).

#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

pub mod ast;
pub mod content_hash;
pub mod control_spec;
pub mod eval;
pub mod lexer;
pub mod line_table;
pub mod parser;
pub mod semantic;
pub mod token;

pub use ast::*;
pub use content_hash::{hash_expr, hash_import, hash_member, hash_object, hash_property, hash_stmt, hash_type};
pub use control_spec::{
    extract_bindings, find_spec, find_spec_by_kind, lower_control, expr_kind_name,
    A11yRole, Bindings, BindingMode, ChildrenKind, ControlSpec, EventSpec, ExtractedBinding,
    ExtractedEvent, LoweredControl, PropKind, PropSpec, KIT_CONTROLS,
};
pub use eval::{walk_expr, ErrorCategory, ExprEval, OuiError, ScopeKind, WalkedPart};
pub use lexer::{lex, LexError, Lexer};
pub use semantic::{
    classify_div_binding, classify_style_path, extract_controller_field,
    extract_controller_method, validate_two_way_binding,
    AriaKind, BindingClass, StyleKind,
};
pub use line_table::LineTable;
pub use parser::{ParseError, Parser};
pub use token::{Token, TokenKind};

#[cfg(test)]
mod tests {
    use super::*;
    use token::TemplatePart;

    /// M3.0 验收：parser 能完整 parse todo_view.oui（v0.2 全语法）不 panic。
    /// codegen 支持与否不在此验收；仅要求 AST 结构完整。
    #[test]
    fn parse_todo_view_no_panic() {
        let src = include_str!("../../../docs/examples/todo_view.oui");
        let (doc, errs) = Parser::parse_strict(src);
        eprintln!("LEX+PARSE done: {} components, {} errors", doc.components.len(), errs.len());
        assert!(
            errs.is_empty(),
            "parse errors: {:#?}",
            errs
        );
        assert!(!doc.components.is_empty(), "expected at least one component");
        assert!(doc.components.iter().any(|c| c.ty == "TodoListView"));
        assert!(doc.components.iter().any(|c| c.ty == "TodoRow"));
        assert!(doc.components.iter().any(|c| c.ty == "Card"));
        assert!(doc.components.iter().any(|c| c.ty == "Modal"));
        assert_eq!(doc.imports.len(), 2);
    }

    /// 仅词法 todo_view 不挂起（隔离 lex 层）。
    #[test]
    fn lex_todo_view_no_panic() {
        let src = include_str!("../../../docs/examples/todo_view.oui");
        let _ = lex(src).expect("lex todo_view");
    }

    /// counter_view.oui（M3.0 demo 源文件）parse 通过。
    #[test]
    fn parse_counter_view() {
        let src = include_str!("../../../crates/objectui-win32/examples/counter_view.oui");
        let (doc, errs) = Parser::parse_strict(src);
        assert!(errs.is_empty(), "parse errors: {:#?}", errs);
        assert!(doc.components.iter().any(|c| c.ty == "CounterView"));
    }

    /// 词法层允许裸 `<` / `>`（DSL v0.3：比较运算符 + 泛型分隔）。
    /// `<<`/`>>` 是 slot 运算符（前有空白时）。
    #[test]
    fn lexer_allows_bare_angle_brackets() {
        assert!(lex("a < b").is_ok());
        assert!(lex("a > b").is_ok());
        assert!(lex("a <= b").is_ok());
        assert!(lex("a >= b").is_ok());
        assert!(lex("a <=> b").is_ok());
    }

    /// `<<`/`>>` slot 运算符靠前面有空白区分（vs 泛型闭合）。
    #[test]
    fn lexer_slot_vs_generic() {
        // `<< children`（行首空白）→ LShift
        let toks = lex("<< children").unwrap();
        assert!(matches!(toks[0].kind, TokenKind::LShift));
        // `Vec<Vec<Todo>>` → 最后 `>>` 前紧贴 ident → 两个 Gt
        let toks = lex("Vec<Vec<Todo>>").unwrap();
        // 找到 `>>` 位置——应该是两个连续 Gt
        let gts: Vec<_> = toks.iter()
            .filter(|t| matches!(t.kind, TokenKind::Gt))
            .collect();
        assert_eq!(gts.len(), 2, "expected 2 Gt tokens for generic close");
    }

    /// 数字单位：`8`（None→parser 填 Px）/`8px`/`8pt`/`50%`。
    #[test]
    fn lexer_number_units() {
        let toks = lex("8").unwrap();
        assert!(matches!(&toks[0].kind, TokenKind::Number(s, None) if s == "8"));
        let toks = lex("8px").unwrap();
        assert!(matches!(&toks[0].kind, TokenKind::Number(s, Some(Unit::Px)) if s == "8"));
        let toks = lex("8pt").unwrap();
        assert!(matches!(&toks[0].kind, TokenKind::Number(s, Some(Unit::Pt)) if s == "8"));
        // `50%` 行尾 → 单位
        let toks = lex("width = 50%\n").unwrap();
        assert!(matches!(&toks[2].kind, TokenKind::Number(s, Some(Unit::Percent)) if s == "50"));
        // `50 % 2`（空格）→ Mod 运算符
        let toks = lex("50 % 2").unwrap();
        assert!(matches!(&toks[0].kind, TokenKind::Number(s, None) if s == "50"));
        assert!(matches!(toks[1].kind, TokenKind::Percent));
    }

    /// 模板插值与 `{{`/`}}` 转义。
    #[test]
    fn lex_template_string() {
        // `{{controller.x}}` 字面 `{controller.x}`；`{controller.y}` 插值。
        let toks = lex(r#""{{controller.x}} / {controller.y} remaining""#).unwrap();
        let k = &toks[0].kind;
        match k {
            TokenKind::Template(parts) => {
                // [Lit("{controller.x} / "), RawExpr("controller.y"), Lit(" remaining")]
                assert_eq!(parts.len(), 3, "{:?}", parts);
                assert!(
                    matches!(&parts[0], TemplatePart::Lit(l) if l == "{controller.x} / "),
                    "{:?}", parts
                );
                assert!(
                    matches!(&parts[1], TemplatePart::RawExpr(e) if e == "controller.y"),
                    "{:?}", parts
                );
                assert!(
                    matches!(&parts[2], TemplatePart::Lit(l) if l == " remaining"),
                    "{:?}", parts
                );
            }
            _ => panic!("expected Template, got {k:?}"),
        }
    }
}
