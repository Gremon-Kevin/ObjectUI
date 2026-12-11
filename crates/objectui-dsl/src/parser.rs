//! Recursive-descent parser: token stream → `Document` (DESIGN §3.5, DSL v0.3).
//!
//! 覆盖 v0.3 全语法。错误策略：遇首个语法错记入 `ParseError`，尽力恢复
//! （skip 到下一个 `;` / `}` / 同级关键字）后继续，以便单次 parse 报告
//! 多处错。
//!
//! DSL v0.3 关键变化：
//! - import：Rust 风格 `import a::b` / `a::{b, c as d}` / `a as kit`
//! - 修饰符：`Column: center { }`（冒号，非点号）
//! - slot：`<< name` 定义 / `>> name { body }` 注入；`slot name` 别名
//! - 数字单位：`8` / `8px` / `8pt` / `50%`
//! - 泛型类型：`Vec<Todo>`（`<`/`>` 作泛型分隔）
//! - 名字解析器：parse 期规范化 `obj.ty`（别名→真名）

use std::collections::HashMap;

use crate::ast::*;
use crate::token::{TemplatePart, Token, TokenKind};

#[derive(Debug, Clone, PartialEq)]
pub enum ParseError {
    Unexpected { kind: String, span: Span, what: &'static str },
    Missing { expected: &'static str, span: Span },
    InvalidExpr { what: &'static str, span: Span },
    Unsupported { what: &'static str, span: Span },
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unexpected { kind, span, what } => {
                write!(f, "unexpected `{kind}` at {} while parsing {what}", span.start)
            }
            Self::Missing { expected, span } => {
                write!(f, "missing {expected} near {}", span.start)
            }
            Self::InvalidExpr { what, span } => {
                write!(f, "invalid expression ({what}) at {}", span.start)
            }
            Self::Unsupported { what, span } => {
                write!(f, "unsupported {what} at {}", span.start)
            }
        }
    }
}

impl std::error::Error for ParseError {}

pub struct Parser {
    toks: Vec<Token>,
    i: usize,
    errors: Vec<ParseError>,
    ops: u32,
    /// 名字解析器：别名/命名空间 → 规范名。`parse_object` 用它规范化 `obj.ty`。
    /// key = 用户写的名（`Col` / `kit::Column` / `Column`），value = 真名（`Column`）。
    name_resolver: HashMap<String, String>,
    /// 命名空间别名：`import a as kit` → kit → a。`kit::B` 查 a::B。
    ns_aliases: HashMap<String, Vec<String>>,
    /// crate 路径 → {item name → canonical}。`import a::{B as C}` →
    /// path "a" → {"B" → "B", "C" → "B"}；`import a::B` → path "a" → {"B" → "B"}。
    crate_items: HashMap<String, HashMap<String, String>>,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            toks: tokens,
            i: 0,
            errors: Vec::new(),
            ops: 0,
            name_resolver: HashMap::new(),
            ns_aliases: HashMap::new(),
            crate_items: HashMap::new(),
        }
    }

    pub fn parse(&self) -> Document {
        let mut p = Parser {
            toks: self.toks.clone(),
            i: 0,
            errors: Vec::new(),
            ops: 0,
            name_resolver: HashMap::new(),
            ns_aliases: HashMap::new(),
            crate_items: HashMap::new(),
        };
        p.parse_document()
    }

    pub fn parse_strict(src: &str) -> (Document, Vec<ParseError>) {
        let toks = crate::lexer::lex(src).unwrap_or_else(|_| Vec::new());
        let mut p = Parser::new(toks);
        let doc = p.parse_document();
        (doc, p.errors)
    }

    // ── primitive helpers ──

    fn peek(&self) -> &TokenKind {
        self.toks.get(self.i).map(|t| &t.kind).unwrap_or(&TokenKind::Eof)
    }

    fn peek_span(&self) -> Span {
        self.toks
            .get(self.i)
            .map(|t| t.span.clone())
            .unwrap_or(Span { start: 0, end: 0 })
    }

    fn at(&self, k: &TokenKind) -> bool {
        std::mem::discriminant(self.peek()) == std::mem::discriminant(k)
    }

    fn at_ident(&self, s: &str) -> bool {
        matches!(self.peek(), TokenKind::Ident(n) if n == s)
    }

    fn bump(&mut self) -> &TokenKind {
        self.i += 1;
        self.toks
            .get(self.i - 1)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn eat(&mut self, k: &TokenKind) -> bool {
        if self.at(k) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, k: &TokenKind, what: &'static str) -> bool {
        if self.eat(k) {
            true
        } else {
            self.errors.push(ParseError::Missing {
                expected: what,
                span: self.peek_span(),
            });
            false
        }
    }

    fn eat_ident(&mut self) -> Option<String> {
        if let TokenKind::Ident(s) = self.peek() {
            let name = s.clone();
            self.i += 1;
            Some(name)
        } else {
            None
        }
    }

    /// 吃一个带连字符的名称（`on-toggle`、`on-change`）。`-` 后非 ident
    /// 视为减号运算符，回退（不消费 `-`）。
    fn eat_name(&mut self) -> Option<String> {
        let mut s = self.eat_ident()?;
        while self.at(&TokenKind::Minus) {
            self.i += 1;
            if let Some(next) = self.eat_ident() {
                s.push('-');
                s.push_str(&next);
            } else {
                self.i -= 1;
                break;
            }
        }
        Some(s)
    }

    // ── name resolver ──

    /// 用 imports 填充 `name_resolver` / `ns_aliases` / `crate_items`。
    /// 在 `parse_document` 顶层、parse 完所有 imports 后、parse components 前调用。
    fn build_name_resolver(&mut self, imports: &[Import]) {
        for imp in imports {
            let crate_name = imp.path.join("::");
            // item 级别名 + 直接名
            if let Some(items) = &imp.items {
                let map = self
                    .crate_items
                    .entry(crate_name.clone())
                    .or_default();
                for it in items {
                    let canonical = it.name.clone();
                    // 直接名（`Column` → Column）
                    map.insert(it.name.clone(), canonical.clone());
                    self.name_resolver.insert(it.name.clone(), canonical.clone());
                    // 别名（`Col` → Column）
                    if let Some(alias) = &it.alias {
                        map.insert(alias.clone(), canonical.clone());
                        self.name_resolver.insert(alias.clone(), canonical.clone());
                    }
                    // crate-qualified（`objectui_kit::Column` → Column）
                    let qualified = format!("{}::{}", crate_name, it.name);
                    self.name_resolver.insert(qualified.clone(), canonical.clone());
                    if let Some(alias) = &it.alias {
                        let qual_alias = format!("{}::{}", crate_name, alias);
                        self.name_resolver.insert(qual_alias, canonical.clone());
                    }
                }
            }
            // 命名空间别名
            if let Some(ns) = &imp.namespace_alias {
                self.ns_aliases.insert(ns.clone(), imp.path.clone());
            }
        }
    }

    /// 规范化对象类型名：`Col` → `Column`；`kit::Column` → `Column`；
    /// `objectui_kit::Button` → `Button`。未匹配则保留 raw。
    fn resolve_type_name(&self, raw: &str) -> String {
        // 直接命中
        if let Some(canon) = self.name_resolver.get(raw) {
            return canon.clone();
        }
        // `kit::Column` — kit 是命名空间别名
        if let Some((ns, rest)) = raw.split_once("::") {
            if let Some(crate_path) = self.ns_aliases.get(ns) {
                let crate_name = crate_path.join("::");
                let lookup = format!("{}::{}", crate_name, rest);
                if let Some(canon) = self.name_resolver.get(&lookup) {
                    return canon.clone();
                }
                // 也查 crate_items
                if let Some(map) = self.crate_items.get(&crate_name) {
                    if let Some(canon) = map.get(rest) {
                        return canon.clone();
                    }
                }
            }
        }
        raw.to_string()
    }

    // ── document ──

    fn parse_document(&mut self) -> Document {
        let start = self.peek_span().start;
        let mut imports = Vec::new();
        let mut theme_imports = Vec::new();
        let mut components = Vec::new();
        let mut themes = Vec::new();
        let mut classes = Vec::new();
        let mut keyframes = Vec::new();
        let mut window = None;
        loop {
            match self.peek() {
                TokenKind::Eof => break,
                TokenKind::KwImport => {
                    // `import "path.theme"`：字符串字面量 → theme_imports。
                    // `import a::b`：Rust 路径 → imports（现有逻辑）。
                    if matches!(self.toks.get(self.i + 1).map(|t| &t.kind), Some(TokenKind::String(_))) {
                        self.i += 1; // eat `import`
                        if let TokenKind::String(s) = self.bump().clone() {
                            theme_imports.push(s);
                        }
                        self.eat(&TokenKind::Semicolon);
                    } else if let Some(imp) = self.parse_import() {
                        imports.push(imp);
                    }
                }
                TokenKind::KwComponent => {
                    if let Some(c) = self.parse_component() {
                        components.push(c);
                    }
                }
                TokenKind::Ident(s) if s == "theme" && self.toks.get(self.i + 1).map_or(false, |t| matches!(t.kind, TokenKind::Ident(_))) => {
                    if let Some(t) = self.parse_theme_decl() {
                        themes.push(t);
                    }
                }
                TokenKind::Ident(s) if s == "class" && self.toks.get(self.i + 1).map_or(false, |t| matches!(t.kind, TokenKind::Ident(_))) => {
                    if let Some(c) = self.parse_class_decl() {
                        classes.push(c);
                    }
                }
                TokenKind::KwKeyframes => {
                    if let Some(kf) = self.parse_keyframes() {
                        keyframes.push(kf);
                    }
                }
                // v2 §5.2：`window { }` 顶层声明（ident "window" + 紧跟 `{`）。
                TokenKind::Ident(s)
                    if s == "window"
                        && self
                            .toks
                            .get(self.i + 1)
                            .map_or(false, |t| matches!(t.kind, TokenKind::LBrace)) =>
                {
                    if window.is_some() {
                        self.errors.push(ParseError::Unexpected {
                            kind: "window".into(),
                            span: self.peek_span(),
                            what: "second window block (only one allowed)",
                        });
                        self.i += 1;
                        continue;
                    }
                    if let Some(w) = self.parse_window_decl() {
                        window = Some(w);
                    }
                }
                TokenKind::Semicolon => {
                    self.i += 1;
                }
                _ => {
                    self.errors.push(ParseError::Unexpected {
                        kind: format!("{:?}", self.peek()),
                        span: self.peek_span(),
                        what: "top-level item",
                    });
                    self.i += 1;
                }
            }
        }
        // 名字解析器在 parse 完所有 imports 后构建
        self.build_name_resolver(&imports);
        // 重新 parse components（此时 resolver 已就绪）——但 components 已 parse
        // 了（resolver 为空时）。改为：在 parse_component 时 resolver 已就绪
        // 因为 imports 在前。上面的循环已保证顺序。所以 components 的 obj.ty
        // 需要在此处规范化。
        for c in &mut components {
            for m in &mut c.members {
                self.normalize_member_types(m);
            }
        }
        let end = self
            .toks
            .last()
            .map(|t| t.span.end)
            .unwrap_or(start);
        Document {
            imports,
            theme_imports,
            window,
            components,
            themes,
            classes,
            keyframes,
            span: start..end,
        }
    }

    /// 递归规范化 member 树中所有 ObjectNode.ty。
    fn normalize_member_types(&mut self, m: &mut Member) {
        match m {
            Member::Render { body, .. } => self.normalize_stmt_types(body),
            Member::Object { object, .. } => self.normalize_object_types(object),
            _ => {}
        }
    }

    fn normalize_object_types(&mut self, obj: &mut ObjectNode) {
        obj.ty = self.resolve_type_name(&obj.ty);
        self.normalize_stmt_types(&mut obj.members);
    }

    fn normalize_stmt_types(&mut self, stmts: &mut [Stmt]) {
        for s in stmts {
            match s {
                Stmt::Object { object, .. } => self.normalize_object_types(object),
                Stmt::For { body, .. } => self.normalize_stmt_types(body),
                Stmt::If { branches, else_body, .. } => {
                    for (_, b) in branches {
                        self.normalize_stmt_types(b);
                    }
                    if let Some(eb) = else_body {
                        self.normalize_stmt_types(eb);
                    }
                }
                _ => {}
            }
        }
    }

    // ── import ──

    /// Rust 风格 import（DSL v0.3 §3.2）：
    /// ```text
    /// import a::b
    /// import a::{b, c as d}
    /// import a as kit
    /// import a::{b, c} as kit
    /// ```
    fn parse_import(&mut self) -> Option<Import> {
        let start = self.peek_span().start;
        self.expect(&TokenKind::KwImport, "`import`");
        // 收集 path 段：ident (:: ident)*，直到 `::` 后遇 `{` 或无 `::`
        let mut segments = Vec::new();
        let first = self.eat_ident()?;
        segments.push(first);
        loop {
            if !self.eat(&TokenKind::Colon2) {
                break;
            }
            // `::` 后要么是 `{`（items 块），要么是 ident（更多 path 或末段 item）
            if self.at(&TokenKind::LBrace) {
                // items 块：path = segments（不含 `{`），下面 parse items
                let path = segments;
                self.i += 1; // {
                let mut items = Vec::new();
                loop {
                    if self.at(&TokenKind::RBrace) { break; }
                    if self.eat(&TokenKind::Semicolon) { continue; }
                    let item_start = self.peek_span().start;
                    let name = self.eat_ident();
                    let alias = if self.eat(&TokenKind::KwAs) {
                        self.eat_ident()
                    } else {
                        None
                    };
                    if name.is_none() {
                        self.errors.push(ParseError::Missing {
                            expected: "import item name",
                            span: self.peek_span(),
                        });
                        self.i += 1;
                    } else {
                        items.push(ImportItem {
                            name: name.unwrap(),
                            alias,
                            span: item_start..self.peek_span().start,
                        });
                    }
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let namespace_alias = if self.eat(&TokenKind::KwAs) {
                    self.eat_ident()
                } else {
                    None
                };
                let end = self.peek_span().start;
                self.eat(&TokenKind::Semicolon);
                return Some(Import { path, items: Some(items), namespace_alias, span: start..end });
            }
            match self.eat_ident() {
                Some(seg) => segments.push(seg),
                None => {
                    self.errors.push(ParseError::Missing {
                        expected: "path segment or `{` after `::`",
                        span: self.peek_span(),
                    });
                    break;
                }
            }
        }
        // 无 `{`：`import a::b`（末段= item）或 `import a`（整 crate）
        let (path, items) = if segments.len() > 1 {
            let item = segments.pop().unwrap();
            (segments, Some(vec![ImportItem {
                name: item,
                alias: None,
                span: start..self.peek_span().start,
            }]))
        } else {
            (segments, None)
        };
        let namespace_alias = if self.eat(&TokenKind::KwAs) {
            self.eat_ident()
        } else {
            None
        };
        let end = self.peek_span().start;
        self.eat(&TokenKind::Semicolon);
        Some(Import { path, items, namespace_alias, span: start..end })
    }

    // ── component ──

    fn parse_component(&mut self) -> Option<Component> {
        let start = self.peek_span().start;
        self.expect(&TokenKind::KwComponent, "`component`");
        let ty = self.eat_ident()?;
        self.expect(&TokenKind::LBrace, "`{`");
        let mut members = Vec::new();
        loop {
            if self.at(&TokenKind::RBrace) { break; }
            let before = self.i;
            if self.eat(&TokenKind::Semicolon) { continue; }
            match self.parse_member() {
                Some(m) => {
                    members.push(m);
                    if self.i == before {
                        self.errors.push(ParseError::Unexpected {
                            kind: format!("{:?}", self.peek()),
                            span: self.peek_span(),
                            what: "member (stall guard)",
                        });
                        self.i += 1;
                    }
                }
                None => {
                    while !self.at(&TokenKind::Semicolon)
                        && !self.at(&TokenKind::RBrace)
                        && !self.at(&TokenKind::Eof)
                    {
                        self.i += 1;
                    }
                    self.eat(&TokenKind::Semicolon);
                    if self.i == before
                        && !self.at(&TokenKind::RBrace)
                        && !self.at(&TokenKind::Eof)
                    {
                        self.i += 1;
                    }
                }
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        Some(Component { ty, members, span: start..end })
    }

    /// `window { title = ".."; width = 800; height = 600 }` → WindowDecl（v2 §5.2）。
    /// 字段全部可选、顺序任意；未知字段报错。宽/高是逻辑像素（`px` 可省略）。
    fn parse_window_decl(&mut self) -> Option<WindowDecl> {
        let start = self.peek_span().start;
        self.i += 1; // eat `window`
        self.expect(&TokenKind::LBrace, "`{`");
        let mut title = None;
        let mut width = None;
        let mut height = None;
        loop {
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            let key = match self.bump().clone() {
                TokenKind::Ident(s) => s,
                _ => {
                    self.errors.push(ParseError::Unexpected {
                        kind: format!("{:?}", self.peek()),
                        span: self.peek_span(),
                        what: "window field name",
                    });
                    continue;
                }
            };
            self.expect(&TokenKind::Eq, "`=`");
            match key.as_str() {
                "title" => {
                    if let TokenKind::String(s) = self.bump().clone() {
                        title = Some(s);
                    } else {
                        self.errors.push(ParseError::Unexpected {
                            kind: "non-string title".into(),
                            span: self.peek_span(),
                            what: "title = \"...\"",
                        });
                    }
                }
                "width" => width = self.parse_window_dimension(),
                "height" => height = self.parse_window_dimension(),
                other => {
                    self.errors.push(ParseError::Unexpected {
                        kind: format!("window field `{other}`"),
                        span: self.peek_span(),
                        what: "window field (title / width / height)",
                    });
                }
            }
            self.eat(&TokenKind::Semicolon);
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        Some(WindowDecl { title, width, height, span: start..end })
    }

    /// `800` / `800px` → f32（逻辑像素）。数字后可选 `px` 单位。
    fn parse_window_dimension(&mut self) -> Option<f32> {
        match self.bump().clone() {
            TokenKind::Number(s, _) => s.parse().ok(),
            _ => {
                self.errors.push(ParseError::Unexpected {
                    kind: "non-number dimension".into(),
                    span: self.peek_span(),
                    what: "width / height = <number>",
                });
                None
            }
        }
    }

    /// v2 §4.6：`border` 值是否多 token 简写（数字/颜色/solid/dashed 开头）。
    /// `theme.color.border` 等普通表达式（ident 开头）走 `parse_expr`。
    fn border_value_is_multi_token(&self) -> bool {
        match self.peek() {
            TokenKind::Number(..) | TokenKind::Color(..) => true,
            TokenKind::Ident(s) => matches!(s.as_str(), "solid" | "dashed"),
            _ => false,
        }
    }

    /// color 槽位判断：Color/String 字面量，或 ident 后跟 `.`/`(`（表达式延续，
    /// 如 `theme.color.border` / `rgba(...)`）。ident 后跟 `=` 等（如下一行的
    /// `border = ...`）→ 不是颜色，停——避免无分号时吃掉下一行语句的 key。
    fn border_color_like(&self) -> bool {
        match self.peek() {
            TokenKind::Color(..) | TokenKind::String(..) => true,
            TokenKind::Ident(_) => matches!(
                self.toks.get(self.i + 1).map(|t| &t.kind),
                Some(TokenKind::Dot | TokenKind::LParen)
            ),
            _ => false,
        }
    }

    /// v2 §4.6：`border = 1px solid #ccc` → `Expr::List([width?, style?, color?])`。
    /// 成分按 token 类型分类（CSS 顺序：宽度 样式 颜色，各成分可省略、可乱序）：
    ///   数字/长度 → width（`1` / `1px`）；ident `solid`/`dashed` → style；
    ///   其余（`#hex`、字符串、`theme.color.border` 等表达式）→ color。
    /// eval 按数组消费（缺省用控件默认）。
    fn parse_border_value(&mut self) -> Expr {
        let start = self.peek_span().start;
        let mut width: Option<Expr> = None;
        let mut style: Option<Expr> = None;
        let mut color: Option<Expr> = None;
        // 最多读 3 个成分（遇到分号 / 右括号 / Eof 停）。
        for step in 0..3 {
            match self.peek() {
                TokenKind::Number(..) if width.is_none() => {
                    width = Some(self.parse_expr());
                }
                TokenKind::Ident(s) if matches!(s.as_str(), "solid" | "dashed") && style.is_none() => {
                    let name = s.clone();
                    self.i += 1;
                    style = Some(Expr::Ident(name, self.peek_span()));
                }
                TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof => break,
                _ if step == 0 => break,
                _ if self.border_color_like() => {
                    // 第 2/3 个成分的剩余部分：颜色表达式（#hex / rgba() /
                    // theme.color.border 等，CSS 里颜色可来自变量）。
                    color = Some(self.parse_expr());
                    break;
                }
                _ => break,
            }
        }
        let mut items = Vec::new();
        if let Some(w) = width {
            items.push(w);
        }
        if let Some(s) = style {
            items.push(s);
        }
        if let Some(c) = color {
            items.push(c);
        }
        Expr::List(items, start..self.peek_span().start)
    }

    /// `theme Name { color.x = expr; button { .. } }` → ThemeDecl。
    /// v2：`theme` 块内 `ident { ... }`（控件名后紧跟 `{`）解析为**控件模板
    /// 块**（`button { background-color = ..; hover { .. } }`），与普通
    /// token 条目（`color.fg = #hex`）共存。
    fn parse_theme_decl(&mut self) -> Option<ThemeDecl> {
        let start = self.peek_span().start;
        self.i += 1; // eat `theme` (ident, not keyword)
        let name = self.eat_ident()?;
        // `extends Parent` 子句（M7.0，context-sensitive ident）。
        let extends = if self.at_ident("extends") {
            self.i += 1;
            self.eat_ident()
        } else {
            None
        };
        self.expect(&TokenKind::LBrace, "`{`");
        let mut entries = Vec::new();
        let mut control_blocks = Vec::new();
        loop {
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            // v2 控件模板：`button { ... }` / `switch { ... }`。
            // 控件名可能是 Ident（button/card）或关键字（switch→KwSwitch）。
            let ctrl_candidate: Option<String> = match self.peek().clone() {
                TokenKind::Ident(n) => Some(n),
                TokenKind::KwSwitch => Some("switch".to_string()),
                _ => None,
            };
            if let Some(ctrl_name) = ctrl_candidate {
                let next_is_brace = self
                    .toks
                    .get(self.i + 1)
                    .map_or(false, |t| matches!(t.kind, TokenKind::LBrace));
                if next_is_brace {
                    self.i += 1; // eat control name
                    self.expect(&TokenKind::LBrace, "`{`");
                    let mut base: Vec<Stmt> = Vec::new();
                    let mut states: Vec<(String, Vec<Stmt>)> = Vec::new();
                    loop {
                        if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                            break;
                        }
                        // 伪类状态子块：`hover { .. }` / `active { .. }`（同 class 语法）。
                        if let TokenKind::Ident(state_name) = self.peek().clone() {
                            let s_next_brace = self
                                .toks
                                .get(self.i + 1)
                                .map_or(false, |t| matches!(t.kind, TokenKind::LBrace));
                            if s_next_brace {
                                let state = state_name.clone();
                                self.i += 1; // eat state name
                                self.expect(&TokenKind::LBrace, "`{`");
                                let sbody = self.parse_stmts();
                                self.expect(&TokenKind::RBrace, "`}`");
                                states.push((state, sbody));
                                continue;
                            }
                        }
                        // base 样式绑定：`key = expr`。
                        if let Some(stmt) = self.parse_stmt() {
                            base.push(stmt);
                        }
                    }
                    self.expect(&TokenKind::RBrace, "`}`");
                    let cend = self.peek_span().start;
                    control_blocks.push(ControlBlockDecl {
                        control: ctrl_name,
                        base,
                        states,
                        span: start..cend,
                    });
                    continue;
                }
            }
            // `color.x = expr` 或 `color.x.y = expr`
            let path = self.parse_key_path();
            if path.is_empty() {
                self.errors.push(ParseError::Unexpected {
                    kind: format!("{:?}", self.peek()),
                    span: self.peek_span(),
                    what: "theme entry key",
                });
                self.i += 1;
                continue;
            }
            self.expect(&TokenKind::Eq, "`=`");
            let expr = self.parse_expr();
            self.eat(&TokenKind::Semicolon);
            entries.push((path, expr));
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        Some(ThemeDecl { name, extends, entries, control_blocks, span: start..end })
    }

    /// `@keyframes name { 0% { opacity = 0; background-color = #f00 } 50% { .. } 100% { .. } }`
    /// 也支持 `from` (0%) / `to` (100%)。帧内 **所有** OneWay binding 原样保留
    /// （多属性关键帧：opacity / background-color 等，interp 按属性插值）。
    fn parse_keyframes(&mut self) -> Option<KeyframesDecl> {
        let start = self.peek_span().start;
        self.expect(&TokenKind::KwKeyframes, "`@keyframes`");
        let name = self.eat_ident()?;
        self.expect(&TokenKind::LBrace, "`{`");
        let mut frames: Vec<(f32, Vec<Stmt>)> = Vec::new();
        loop {
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            // 位置：`0%`/`50%`/`100%` 或 `from`/`to`。
            let pos = if self.at_ident("from") {
                self.i += 1;
                0.0f32
            } else if self.at_ident("to") {
                self.i += 1;
                1.0f32
            } else {
                // `<number>%`
                let e = self.parse_expr();
                match e {
                    Expr::Number(s, Unit::Percent, _) => s.parse().unwrap_or(0.0) / 100.0,
                    Expr::Number(s, _, _) => s.parse().unwrap_or(0.0),
                    _ => 0.0,
                }
            };
            self.expect(&TokenKind::LBrace, "`{`");
            let body = self.parse_stmts();
            self.expect(&TokenKind::RBrace, "`}`");
            // 帧内全部 OneWay binding 原样保留（多属性关键帧）。
            frames.push((pos, body));
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        // 按位置排序。
        frames.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        Some(KeyframesDecl { name, frames, span: start..end })
    }

    /// `class Name[(params)] { ... }` → ClassDecl。M7.0 mixin 支持可选参数列表。
    fn parse_class_decl(&mut self) -> Option<ClassDecl> {
        let start = self.peek_span().start;
        self.i += 1; // eat `class` (ident, not keyword)
        let name = self.eat_ident()?;
        // 可选参数列表 `(name: Type, ...)`。类型名仅文档用，丢弃。
        let mut params: Vec<String> = Vec::new();
        if self.at(&TokenKind::LParen) {
            self.i += 1;
            loop {
                if self.at(&TokenKind::RParen) || self.at(&TokenKind::Eof) {
                    break;
                }
                let pname = self.eat_ident();
                if let Some(pn) = pname {
                    // 可选 `: Type`
                    if self.at(&TokenKind::Colon) {
                        self.i += 1;
                        let _ty = self.eat_ident();
                    }
                    params.push(pn);
                }
                if self.at(&TokenKind::Comma) {
                    self.i += 1;
                    continue;
                }
                break;
            }
            self.expect(&TokenKind::RParen, "`)`");
        }
        self.expect(&TokenKind::LBrace, "`{`");
        let mut body = Vec::new();
        loop {
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            // state block: `hover { ... }` / `pressed { ... }` / etc.
            // 靠位置识别——class body 内的 `ident { }` = state block。
            if let TokenKind::Ident(state_name) = self.peek().clone() {
                let next_is_brace = self
                    .toks
                    .get(self.i + 1)
                    .map_or(false, |t| matches!(t.kind, TokenKind::LBrace));
                if next_is_brace {
                    let state = state_name.clone();
                    self.i += 1; // eat state name
                    self.expect(&TokenKind::LBrace, "`{`");
                    let sbody = self.parse_stmts();
                    self.expect(&TokenKind::RBrace, "`}`");
                    let send = self.peek_span().start;
                    body.push(ClassStmt::StateBlock {
                        state,
                        body: sbody,
                        span: start..send,
                    });
                    continue;
                }
            }
            // base binding: `dotted_key = expr`
            if let Some(stmt) = self.parse_stmt() {
                match &stmt {
                    Stmt::Binding { .. } => {
                        body.push(ClassStmt::Binding(stmt));
                    }
                    _ => {
                        self.errors.push(ParseError::Unexpected {
                            kind: format!("{:?}", stmt),
                            span: self.peek_span(),
                            what: "class body (expected binding or state block)",
                        });
                    }
                }
            } else {
                self.i += 1; // recover
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        Some(ClassDecl { name, params, body, span: start..end })
    }

    fn parse_member(&mut self) -> Option<Member> {
        let start = self.peek_span().start;
        match self.peek() {
            TokenKind::KwProp => {
                self.i += 1;
                let prop = self.parse_property()?;
                let end = self.peek_span().start;
                self.eat(&TokenKind::Semicolon);
                Some(Member::Property { prop, span: start..end })
            }
            TokenKind::KwRender => {
                self.i += 1;
                self.expect(&TokenKind::LBrace, "`{`");
                let body = self.parse_stmts();
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.peek_span().start;
                Some(Member::Render { body, span: start..end })
            }
            TokenKind::KwSignal => {
                self.i += 1;
                let name = self.eat_ident()?;
                let mut params = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    loop {
                        if self.at(&TokenKind::RParen) { break; }
                        let pn = self.eat_ident();
                        self.expect(&TokenKind::Colon, "`:`");
                        let pt = self.eat_ident().unwrap_or_default();
                        if pn.is_some() {
                            params.push((pn.unwrap(), pt));
                        }
                        if !self.eat(&TokenKind::Comma) { break; }
                    }
                    self.expect(&TokenKind::RParen, "`)`");
                }
                let end = self.peek_span().start;
                self.eat(&TokenKind::Semicolon);
                Some(Member::Signal { name, params, span: start..end })
            }
            TokenKind::Ident(_) => {
                if let Some(obj) = self.parse_object() {
                    let end = self.peek_span().start;
                    Some(Member::Object { object: obj, span: start..end })
                } else {
                    None
                }
            }
            _ => {
                self.errors.push(ParseError::Unexpected {
                    kind: format!("{:?}", self.peek()),
                    span: self.peek_span(),
                    what: "component member",
                });
                None
            }
        }
    }

    fn parse_property(&mut self) -> Option<Property> {
        let start = self.peek_span().start;
        let name = self.parse_ident_hyphen()?;
        self.expect(&TokenKind::Colon, "`:`");
        let ty = self.parse_type()?;
        let init = if self.eat(&TokenKind::Eq) {
            Some(self.parse_expr())
        } else {
            None
        };
        let end = self.peek_span().start;
        Some(Property { ty, name, init, span: start..end })
    }

    fn parse_ident_hyphen(&mut self) -> Option<String> {
        let mut seg = self.eat_ident()?;
        while self.at(&TokenKind::Minus) {
            self.i += 1;
            if let Some(next) = self.eat_ident() {
                seg.push('-');
                seg.push_str(&next);
            } else {
                self.i -= 1;
                break;
            }
        }
        Some(seg)
    }

    fn parse_type(&mut self) -> Option<Type> {
        let name = self.eat_ident()?;
        if name == "Invokable" && self.eat(&TokenKind::LParen) {
            let mut params = Vec::new();
            loop {
                if self.at(&TokenKind::RParen) { break; }
                let pn = self.eat_ident();
                self.expect(&TokenKind::Colon, "`:`");
                let pt = self.parse_type();
                if pn.is_some() && pt.is_some() {
                    params.push((pn.unwrap(), pt.unwrap()));
                }
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen, "`)`");
            return Some(Type::Invokable {
                params,
                ret: Box::new(Type::Named("()".into(), Vec::new())),
            });
        }
        // 泛型参数 `Vec<Todo, ...>`
        let mut args = Vec::new();
        if self.eat(&TokenKind::Lt) {
            loop {
                if self.at(&TokenKind::Gt) { break; }
                if let Some(arg) = self.parse_type() {
                    args.push(arg);
                }
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::Gt, "`>`");
        }
        Some(Type::Named(name, args))
    }

    // ── statements ──

    fn parse_stmts(&mut self) -> Vec<Stmt> {
        let mut out = Vec::new();
        loop {
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) { break; }
            let before = self.i;
            if self.eat(&TokenKind::Semicolon) { continue; }
            match self.parse_stmt() {
                Some(s) => {
                    out.push(s);
                    if self.i == before {
                        self.errors.push(ParseError::Unexpected {
                            kind: format!("{:?}", self.peek()),
                            span: self.peek_span(),
                            what: "statement (stall guard)",
                        });
                        self.i += 1;
                    }
                }
                None => {
                    while !self.at(&TokenKind::Semicolon)
                        && !self.at(&TokenKind::RBrace)
                        && !self.at(&TokenKind::Eof)
                    {
                        self.i += 1;
                    }
                    self.eat(&TokenKind::Semicolon);
                    if self.i == before
                        && !self.at(&TokenKind::RBrace)
                        && !self.at(&TokenKind::Eof)
                    {
                        self.i += 1;
                    }
                }
            }
        }
        out
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        let start = self.peek_span().start;
        match self.peek() {
            TokenKind::KwFor => self.parse_for(start),
            TokenKind::KwIf => self.parse_if(start),
            TokenKind::KwLet => self.parse_let(start),
            TokenKind::KwSwitch => self.parse_switch(start),
            TokenKind::KwTransition => self.parse_transition(start),
            TokenKind::KwSlot => self.parse_slot_keyword(start),
            TokenKind::LShift => self.parse_slot_lshift(start),
            TokenKind::RShift => self.parse_slot_rshift(start),
            // Batch 3: `prop = expr` cross-prop assignment——`prop` 是保留关键字，
            // 但在对象体内允许作 binding 名（path=["prop"]），经 interp
            // compile_component_invocation 推入 controller_stack。
            TokenKind::KwProp => self.parse_binding_or_object(start),
            TokenKind::Ident(_) => {
                self.parse_binding_or_object(start)
            }
            _ => {
                if matches!(
                    self.peek(),
                    TokenKind::Number(_, _)
                        | TokenKind::String(_)
                        | TokenKind::Template(_)
                        | TokenKind::LParen
                ) {
                    let e = self.parse_expr();
                    let end = self.peek_span().start;
                    Some(Stmt::Expr { expr: e, span: start..end })
                } else {
                    self.errors.push(ParseError::Unexpected {
                        kind: format!("{:?}", self.peek()),
                        span: self.peek_span(),
                        what: "statement",
                    });
                    None
                }
            }
        }
    }

    fn parse_for(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::KwFor, "`for`");
        let var = self.eat_ident()?;
        self.expect(&TokenKind::KwIn, "`in`");
        let iter = self.parse_expr();
        let key = if self.at_ident("key") {
            self.i += 1;
            self.expect(&TokenKind::Eq, "`=`");
            Some(self.parse_expr())
        } else {
            None
        };
        // `animate` / `animate = <ms>` —— FLIP 重排动画（可选，跟在 key 之后）。
        let animate = if self.at_ident("animate") {
            let a_span = self.peek_span();
            self.i += 1;
            // 裸 `animate` 用内核默认时长；`animate = <expr>` 自定（毫秒）。
            let duration_ms = if self.at(&TokenKind::Eq) {
                self.i += 1;
                Some(self.parse_expr())
            } else {
                None
            };
            // 无 `key` 时 identity 跟位置走 → 重排后动画 id 与元素不对应，
            // 位移方向会反。这不是"效果差一点"，是明确的错，直接拒。
            if key.is_none() {
                self.errors.push(ParseError::Unsupported {
                    what: "`animate` without `key` (FLIP needs a stable per-item identity; \
                           add `key = <expr>`)",
                    span: a_span.clone(),
                });
            }
            Some(ForAnimate { duration_ms, span: a_span })
        } else {
            None
        };
        self.expect(&TokenKind::LBrace, "`{`");
        let body = self.parse_stmts();
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        Some(Stmt::For { var, iter, body, key, animate, span: start..end })
    }

    fn parse_if(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::KwIf, "`if`");
        let cond = self.parse_expr();
        self.expect(&TokenKind::LBrace, "`{`");
        let body = self.parse_stmts();
        self.expect(&TokenKind::RBrace, "`}`");
        let mut branches = vec![(cond, body)];
        let mut else_body = None;
        loop {
            if self.at(&TokenKind::KwElif) {
                self.i += 1;
                let c = self.parse_expr();
                self.expect(&TokenKind::LBrace, "`{`");
                let b = self.parse_stmts();
                self.expect(&TokenKind::RBrace, "`}`");
                branches.push((c, b));
            } else if self.at(&TokenKind::KwElse) {
                self.i += 1;
                self.expect(&TokenKind::LBrace, "`{`");
                let b = self.parse_stmts();
                self.expect(&TokenKind::RBrace, "`}`");
                else_body = Some(b);
                break;
            } else {
                break;
            }
        }
        let end = self.peek_span().start;
        Some(Stmt::If { branches, else_body, span: start..end })
    }

    fn parse_let(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::KwLet, "`let`");
        let name = self.eat_ident()?;
        self.expect(&TokenKind::Eq, "`=`");
        let expr = self.parse_expr();
        let end = self.peek_span().start;
        self.eat(&TokenKind::Semicolon);
        Some(Stmt::Let { name, expr, span: start..end })
    }

    /// `switch scrutinee { case v1 { } case v2 { } else { } }`（M7.0）。
    fn parse_switch(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::KwSwitch, "`switch`");
        let scrutinee = self.parse_expr();
        self.expect(&TokenKind::LBrace, "`{`");
        let mut cases: Vec<(Expr, Vec<Stmt>)> = Vec::new();
        let mut else_body: Option<Vec<Stmt>> = None;
        loop {
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            if self.at(&TokenKind::KwCase) {
                self.i += 1;
                let val = self.parse_expr();
                self.expect(&TokenKind::LBrace, "`{`");
                let body = self.parse_stmts();
                self.expect(&TokenKind::RBrace, "`}`");
                cases.push((val, body));
            } else if self.at(&TokenKind::KwElse) {
                self.i += 1;
                self.expect(&TokenKind::LBrace, "`{`");
                let body = self.parse_stmts();
                self.expect(&TokenKind::RBrace, "`}`");
                else_body = Some(body);
            } else {
                self.errors.push(ParseError::Unexpected {
                    kind: format!("{:?}", self.peek()),
                    span: self.peek_span(),
                    what: "`case` or `else` in switch body",
                });
                self.i += 1;
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        self.eat(&TokenKind::Semicolon);
        Some(Stmt::Switch { scrutinee, cases, else_body, span: start..end })
    }

    /// `transition { duration = 200; easing = "ease_in_out"; properties = ["opacity"]; repeat = false }`
    /// (M7.2). Bindings inside the block are all optional with sensible defaults.
    fn parse_transition(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::KwTransition, "`transition`");
        self.expect(&TokenKind::LBrace, "`{`");
        let mut duration = 200.0f32;
        let mut easing = String::from("linear");
        let mut properties: Vec<String> = Vec::new();
        let mut repeat = false;
        let mut from: Option<Expr> = None;
        let mut to: Option<Expr> = None;
        loop {
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            let _ = self.eat(&TokenKind::Semicolon);
            if self.at(&TokenKind::RBrace) {
                break;
            }
            let key = match self.eat_ident() {
                Some(s) => s,
                None => {
                    self.errors.push(ParseError::Unexpected {
                        kind: format!("{:?}", self.peek()),
                        span: self.peek_span(),
                        what: "transition binding key",
                    });
                    self.i += 1;
                    continue;
                }
            };
            self.expect(&TokenKind::Eq, "`=`");
            match key.as_str() {
                "duration" => {
                    let e = self.parse_expr();
                    if let Expr::Number(s, _, _) = e {
                        duration = s.parse().unwrap_or(200.0);
                    }
                }
                "easing" => {
                    let e = self.parse_expr();
                    if let Expr::String(s, _) = e {
                        easing = s;
                    }
                }
                "properties" => {
                    let e = self.parse_expr();
                    if let Expr::List(items, _) = e {
                        for it in items {
                            if let Expr::String(s, _) = it {
                                properties.push(s);
                            }
                        }
                    }
                }
                "repeat" => {
                    let e = self.parse_expr();
                    if let Expr::Bool(b, _) = e {
                        repeat = b;
                    }
                }
                "from" => {
                    let e = self.parse_expr();
                    if matches!(e, Expr::Color(..) | Expr::String(..)) {
                        from = Some(e);
                    } else {
                        self.errors.push(ParseError::Unexpected {
                            kind: "non-color".into(),
                            span: self.peek_span(),
                            what: "transition `from` (expected #hex color)",
                        });
                    }
                }
                "to" => {
                    let e = self.parse_expr();
                    if matches!(e, Expr::Color(..) | Expr::String(..)) {
                        to = Some(e);
                    } else {
                        self.errors.push(ParseError::Unexpected {
                            kind: "non-color".into(),
                            span: self.peek_span(),
                            what: "transition `to` (expected #hex color)",
                        });
                    }
                }
                _ => {
                    self.errors.push(ParseError::Unexpected {
                        kind: key.clone(),
                        span: self.peek_span(),
                        what: "transition binding (expected duration/easing/properties/repeat/from/to)",
                    });
                    let _ = self.parse_expr();
                }
            }
            self.eat(&TokenKind::Semicolon);
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        self.eat(&TokenKind::Semicolon);
        Some(Stmt::Transition { duration, easing, properties, repeat, from, to, span: start..end })
    }

    /// `slot name`（无 body）= 定义别名（`<<` 别名）。
    /// `slot name { body }` / `slot { body }` = 已退役，报错。
    fn parse_slot_keyword(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::KwSlot, "`slot`");
        let name = self.eat_ident();
        // `slot { body }` 匿名注入 / `slot name { body }` 注入 — 均退役
        if self.at(&TokenKind::LBrace) {
            self.errors.push(ParseError::Unsupported {
                what: "`slot { body }` / `slot name { body }` — use `>> name { body }` for injection",
                span: self.peek_span(),
            });
            self.i += 1; // 消费 `{`
            let _ = self.parse_stmts(); // 恢复
            self.eat(&TokenKind::RBrace);
            let end = self.peek_span().start;
            self.eat(&TokenKind::Semicolon);
            return Some(Stmt::Slot {
                name,
                body: Vec::new(),
                kind: SlotKind::Inject,
                span: start..end,
            });
        }
        let end = self.peek_span().start;
        self.eat(&TokenKind::Semicolon);
        Some(Stmt::Slot {
            name,
            body: Vec::new(),
            kind: SlotKind::Define,
            span: start..end,
        })
    }

    /// `<< name`（定义，无 body）。
    fn parse_slot_lshift(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::LShift, "`<<`");
        let name = self.eat_ident();
        let end = self.peek_span().start;
        self.eat(&TokenKind::Semicolon);
        Some(Stmt::Slot {
            name,
            body: Vec::new(),
            kind: SlotKind::Define,
            span: start..end,
        })
    }

    /// `>> name { body }`（注入，必有 body）。
    fn parse_slot_rshift(&mut self, start: u32) -> Option<Stmt> {
        self.expect(&TokenKind::RShift, "`>>`");
        let name = self.eat_ident();
        self.expect(&TokenKind::LBrace, "`{`");
        let body = self.parse_stmts();
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        self.eat(&TokenKind::Semicolon);
        Some(Stmt::Slot {
            name,
            body,
            kind: SlotKind::Inject,
            span: start..end,
        })
    }

    /// 解析以 ident 开头的语句：binding / callback / nested object。
    /// lookahead：key-path 后跟 `=` / `<=>` → binding；`=` 后跟 `=>` →
    /// callback；`{` 或 `:` ident `{` → nested object；否则回退为裸表达式。
    fn parse_binding_or_object(&mut self, start: u32) -> Option<Stmt> {
        let save = self.i;
        let path = self.parse_key_path();
        match self.peek() {
            TokenKind::Eq => {
                self.i += 1;
                if self.at(&TokenKind::Arrow) {
                    self.i += 1;
                    let body = if self.at(&TokenKind::LBrace) {
                        self.i += 1;
                        let b = self.parse_stmts();
                        self.expect(&TokenKind::RBrace, "`}`");
                        CallbackBody::Block(b)
                    } else {
                        CallbackBody::Expr(self.parse_expr())
                    };
                    let end = self.peek_span().start;
                    self.eat(&TokenKind::Semicolon);
                    return Some(Stmt::Callback { event: path, body, span: start..end });
                }
                let expr = if path.len() == 1
                    && path[0] == "border"
                    && self.border_value_is_multi_token()
                {
                    // v2 §4.6：`border = 1px solid #ccc`（CSS 顺序，任选子集）
                    // → 解析为 `Expr::List([width?, style?, color?])`，eval 统一消费。
                    // 值是普通表达式（如 `theme.color.border`）时走 parse_expr。
                    self.parse_border_value()
                } else {
                    self.parse_expr()
                };
                let end = self.peek_span().start;
                self.eat(&TokenKind::Semicolon);
                Some(Stmt::Binding { path, op: BindingOp::OneWay, expr, span: start..end })
            }
            TokenKind::DoubleArrow => {
                self.i += 1;
                let expr = self.parse_expr();
                let end = self.peek_span().start;
                self.eat(&TokenKind::Semicolon);
                Some(Stmt::Binding { path, op: BindingOp::TwoWay, expr, span: start..end })
            }
            TokenKind::LBrace => {
                // nested object `Ty { }`
                let ty = path[0].clone();
                self.i += 1;
                let members = self.parse_stmts();
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.peek_span().start;
                Some(Stmt::Object {
                    object: ObjectNode { ty, modifier: None, members, span: start..end },
                    span: start..end,
                })
            }
            TokenKind::Colon => {
                // `Ty: modifier { }`（DSL v0.3 修饰符）
                self.i += 1;
                let modifier = self.eat_ident();
                self.expect(&TokenKind::LBrace, "`{`");
                let members = self.parse_stmts();
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.peek_span().start;
                let ty = path[0].clone();
                Some(Stmt::Object {
                    object: ObjectNode { ty, modifier, members, span: start..end },
                    span: start..end,
                })
            }
            _ => {
                self.i = save;
                let e = self.parse_expr();
                let end = self.peek_span().start;
                self.eat(&TokenKind::Semicolon);
                Some(Stmt::Expr { expr: e, span: start..end })
            }
        }
    }

    /// key-path：`ident ('-' ident)*`。
    /// `-` 当作键名的一部分（`on-click`、`on-change`）。不再用 `.` 分隔
    /// 嵌套属性路径——DSL v0.3 中 `font.size` 改为 `font: size` 修饰符
    /// 风格？不——`font.size` 仍是 dotted 路径（binding 的 key path）。
    fn parse_key_path(&mut self) -> Vec<String> {
        let mut path = Vec::new();
        loop {
            // Batch 3: 允许 `prop` 关键字作 binding 名（path=["prop"]）。
            let mut seg = if path.is_empty() && matches!(self.peek(), TokenKind::KwProp) {
                self.i += 1;
                "prop".to_string()
            } else {
                match self.eat_ident() {
                    Some(s) => s,
                    None => break,
                }
            };
            while self.at(&TokenKind::Minus) {
                self.i += 1;
                if let Some(next) = self.eat_ident() {
                    seg.push('-');
                    seg.push_str(&next);
                } else {
                    self.i -= 1;
                    break;
                }
            }
            path.push(seg);
            if self.at(&TokenKind::Dot) {
                self.i += 1;
                continue;
            } else {
                break;
            }
        }
        path
    }

    fn parse_object(&mut self) -> Option<ObjectNode> {
        let start = self.peek_span().start;
        let ty = self.eat_ident()?;
        let modifier = if self.eat(&TokenKind::Colon) {
            Some(self.eat_ident().unwrap_or_default())
        } else {
            None
        };
        self.expect(&TokenKind::LBrace, "`{`");
        let members = self.parse_stmts();
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.peek_span().start;
        Some(ObjectNode { ty, modifier, members, span: start..end })
    }

    // ── expressions (precedence climbing) ──

    fn parse_expr(&mut self) -> Expr {
        self.ops += 1;
        if self.ops > 50_000 {
            panic!(
                "parse_expr stall: ops={} i={} of {} tok={:?}",
                self.ops,
                self.i,
                self.toks.len(),
                self.peek()
            );
        }
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Expr {
        let start = self.peek_span().start;
        let cond = self.parse_or();
        if self.eat(&TokenKind::Question) {
            let then = self.parse_ternary();
            self.expect(&TokenKind::Colon, "`:`");
            let els = self.parse_ternary();
            return Expr::Ternary {
                cond: Box::new(cond),
                then: Box::new(then),
                els: Box::new(els),
                span: start..self.peek_span().start,
            };
        }
        cond
    }

    fn parse_or(&mut self) -> Expr {
        let start = self.peek_span().start;
        let mut lhs = self.parse_and();
        while self.at(&TokenKind::Or) {
            self.i += 1;
            let rhs = self.parse_and();
            lhs = Expr::Binary { op: BinOp::Or, lhs: Box::new(lhs), rhs: Box::new(rhs), span: start..self.peek_span().start };
        }
        lhs
    }

    fn parse_and(&mut self) -> Expr {
        let start = self.peek_span().start;
        let mut lhs = self.parse_cmp();
        while self.at(&TokenKind::And) {
            self.i += 1;
            let rhs = self.parse_cmp();
            lhs = Expr::Binary { op: BinOp::And, lhs: Box::new(lhs), rhs: Box::new(rhs), span: start..self.peek_span().start };
        }
        lhs
    }

    fn parse_cmp(&mut self) -> Expr {
        let start = self.peek_span().start;
        let mut lhs = self.parse_add();
        loop {
            let op = match self.peek() {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Le => BinOp::Le,
                TokenKind::Ge => BinOp::Ge,
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::NotEq => BinOp::Ne,
                _ => break,
            };
            self.i += 1;
            let rhs = self.parse_add();
            lhs = Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs), span: start..self.peek_span().start };
        }
        lhs
    }

    fn parse_add(&mut self) -> Expr {
        let start = self.peek_span().start;
        let mut lhs = self.parse_mul();
        loop {
            let op = match self.peek() {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.i += 1;
            let rhs = self.parse_mul();
            lhs = Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs), span: start..self.peek_span().start };
        }
        lhs
    }

    fn parse_mul(&mut self) -> Expr {
        let start = self.peek_span().start;
        let mut lhs = self.parse_unary();
        loop {
            let op = match self.peek() {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            self.i += 1;
            let rhs = self.parse_unary();
            lhs = Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs), span: start..self.peek_span().start };
        }
        lhs
    }

    fn parse_unary(&mut self) -> Expr {
        let start = self.peek_span().start;
        match self.peek() {
            TokenKind::Bang => {
                self.i += 1;
                let e = self.parse_unary();
                Expr::Unary { op: '!', expr: Box::new(e), span: start..self.peek_span().start }
            }
            TokenKind::Minus => {
                self.i += 1;
                let e = self.parse_unary();
                Expr::Unary { op: '-', expr: Box::new(e), span: start..self.peek_span().start }
            }
            _ => {
                let prim = self.parse_primary();
                self.parse_postfix(prim, start)
            }
        }
    }

    fn parse_postfix(&mut self, mut e: Expr, start: u32) -> Expr {
        loop {
            match self.peek() {
                TokenKind::Dot => {
                    self.i += 1;
                    let field = self.eat_ident().unwrap_or_default();
                    let s = start..self.peek_span().start;
                    e = Expr::Member { base: Box::new(e), field, span: s };
                }
                TokenKind::Colon2 => {
                    // `base::item` 路径访问（泛型/类型上下文少用，但保留）
                    self.i += 1;
                    let field = self.eat_ident().unwrap_or_default();
                    let s = start..self.peek_span().start;
                    e = Expr::Member { base: Box::new(e), field, span: s };
                }
                TokenKind::LParen => {
                    self.i += 1;
                    let mut args = Vec::new();
                    loop {
                        if self.at(&TokenKind::RParen) { break; }
                        args.push(self.parse_expr());
                        if !self.eat(&TokenKind::Comma) { break; }
                    }
                    self.expect(&TokenKind::RParen, "`)`");
                    let s = start..self.peek_span().start;
                    e = Expr::Call { callee: Box::new(e), args, span: s };
                }
                _ => break,
            }
        }
        e
    }

    fn parse_primary(&mut self) -> Expr {
        let start = self.peek_span().start;
        let tok = self.peek().clone();
        match tok {
            TokenKind::Number(s, unit) => {
                self.i += 1;
                let u = unit.unwrap_or(Unit::Px);
                Expr::Number(s, u, start..self.peek_span().start)
            }
            TokenKind::String(s) => {
                self.i += 1;
                Expr::String(s, start..self.peek_span().start)
            }
            TokenKind::Color(s) => {
                self.i += 1;
                Expr::Color(s, start..self.peek_span().start)
            }
            TokenKind::TrString(s) => {
                self.i += 1;
                Expr::TrString(s, start..self.peek_span().start)
            }
            TokenKind::Resource(s) => {
                self.i += 1;
                Expr::Resource(s, start..self.peek_span().start)
            }
            TokenKind::Template(parts) => {
                self.i += 1;
                let out_parts: Vec<ExprPart> = parts
                    .into_iter()
                    .map(|p| match p {
                        TemplatePart::Lit(l) => ExprPart::Lit(l),
                        TemplatePart::RawExpr(raw) => {
                            let toks = crate::lexer::lex(&raw).unwrap_or_default();
                            let mut sub = Parser::new(toks);
                            let e = sub.parse_expr();
                            if !sub.errors.is_empty() {
                                self.errors.extend(sub.errors);
                            }
                            ExprPart::Expr(e)
                        }
                    })
                    .collect();
                Expr::Template(out_parts, start..self.peek_span().start)
            }
            TokenKind::KwTrue => {
                self.i += 1;
                Expr::Bool(true, start..self.peek_span().start)
            }
            TokenKind::KwFalse => {
                self.i += 1;
                Expr::Bool(false, start..self.peek_span().start)
            }
            TokenKind::Ident(name) => {
                self.i += 1;
                // 路径 `a::b::c` — 收集成单 ident（用 `::` 拼接）
                let mut full = name;
                while self.at(&TokenKind::Colon2) {
                    self.i += 1;
                    if let Some(seg) = self.eat_ident() {
                        full.push_str("::");
                        full.push_str(&seg);
                    } else {
                        self.i -= 1;
                        break;
                    }
                }
                Expr::Ident(full, start..self.peek_span().start)
            }
            TokenKind::LParen => {
                self.i += 1;
                let e = self.parse_expr();
                self.expect(&TokenKind::RParen, "`)`");
                e
            }
            TokenKind::LBracket => {
                self.i += 1;
                let mut items = Vec::new();
                loop {
                    if self.at(&TokenKind::RBracket) { break; }
                    items.push(self.parse_expr());
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RBracket, "`]`");
                Expr::List(items, start..self.peek_span().start)
            }
            TokenKind::LBrace => {
                self.i += 1;
                let mut entries = Vec::new();
                loop {
                    if self.at(&TokenKind::RBrace) { break; }
                    let key = self.eat_ident().unwrap_or_default();
                    self.expect(&TokenKind::Colon, "`:`");
                    let val = self.parse_expr();
                    entries.push((key, val));
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                Expr::NamedTable(entries, start..self.peek_span().start)
            }
            _ => {
                self.errors.push(ParseError::Unexpected {
                    kind: format!("{:?}", self.peek()),
                    span: self.peek_span(),
                    what: "expression",
                });
                self.i += 1;
                Expr::Ident("__error__".into(), start..self.peek_span().start)
            }
        }
    }
}
