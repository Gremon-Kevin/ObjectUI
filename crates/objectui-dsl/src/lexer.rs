//! Lexer for the `.oui` DSL (DESIGN §3.5 语法契约, DSL v0.3).
//!
//! 手写字符级词法器，产出 `Vec<Token>` 保留 span。裸 `<` / `>` 允许（比较
//! 运算符 + 泛型分隔）；`<<` / `>>` 是 slot 运算符，靠"前面是否有空白"
//! 与泛型闭合 `Vec<Vec<Todo>>` 的两个 `Lt`/`Gt` 区分（slot 运算符前必有
//! 空白/行首；泛型 `>` 紧贴 ident 无空白）。`%` 紧接数字后若后面无内容
//! （行尾/Eof）= 单位；若有内容 = Mod 运算符。

use crate::ast::{Span, Unit};
use crate::token::{TemplatePart, Token, TokenKind};

#[derive(Debug, Clone, PartialEq)]
pub enum LexError {
    UnexpectedChar { ch: char, pos: u32 },
    UnterminatedString { pos: u32 },
    UnterminatedTemplateExpr { pos: u32 },
    InvalidEscape { pos: u32 },
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnexpectedChar { ch, pos } => write!(f, "unexpected char {ch:?} at {pos}"),
            Self::UnterminatedString { pos } => write!(f, "unterminated string at {pos}"),
            Self::UnterminatedTemplateExpr { pos } => {
                write!(f, "unterminated template expr at {pos}")
            }
            Self::InvalidEscape { pos } => write!(f, "invalid escape at {pos}"),
        }
    }
}

impl std::error::Error for LexError {}

pub struct Lexer<'a> {
    src: &'a [u8],
    pos: u32,
    /// 当前 token 前是否有空白/行首。主循环在 `skip_trivia` 后设置；
    /// `lex_op` 用它区分 `<<`/`>>`（slot）vs 两个 `Lt`/`Gt`（泛型闭合）。
    ws_before: bool,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self { src: src.as_bytes(), pos: 0, ws_before: true }
    }

    /// 当前字节（不前进）。
    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos as usize).copied()
    }

    /// 前方第 n 个字节。
    fn peek_at(&self, n: u32) -> Option<u8> {
        self.src.get(self.pos as usize + n as usize).copied()
    }

    /// 推进 1 字节，返回该字节。
    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn is_ws_byte(b: u8) -> bool {
        b == b' ' || b == b'\t' || b == b'\n' || b == b'\r'
    }

    /// 跳过空白与 `//` 行注释（CSS/Rust 风格）。`#` 不再作为注释标记，
    /// 只作为颜色字面量前缀（`#rgb`/`#rrggbb`/`#rrggbbaa`，主循环处理）——
    /// 消除旧 `#` 注释与 `#abc` 3 位 hex 颜色之间的歧义。
    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r') => {
                    self.pos += 1;
                }
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    // `//` 行注释：吃掉到行尾。
                    while let Some(b) = self.peek() {
                        if b == b'\n' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn is_hex_digit(b: Option<u8>) -> bool {
        matches!(b, Some(b'0'..=b'9') | Some(b'a'..=b'f') | Some(b'A'..=b'F'))
    }

    /// 识别关键字，否则返回 `Ident`。
    fn keyword_or_ident(s: &str) -> TokenKind {
        match s {
            "import" => TokenKind::KwImport,
            "component" => TokenKind::KwComponent,
            "prop" => TokenKind::KwProp,
            "render" => TokenKind::KwRender,
            "signal" => TokenKind::KwSignal,
            "if" => TokenKind::KwIf,
            "elif" => TokenKind::KwElif,
            "else" => TokenKind::KwElse,
            "for" => TokenKind::KwFor,
            "in" => TokenKind::KwIn,
            "let" => TokenKind::KwLet,
            "slot" => TokenKind::KwSlot,
            "as" => TokenKind::KwAs,
            "true" => TokenKind::KwTrue,
            "false" => TokenKind::KwFalse,
            "transition" => TokenKind::KwTransition,
            "switch" => TokenKind::KwSwitch,
            "case" => TokenKind::KwCase,
            _ => TokenKind::Ident(s.to_string()),
        }
    }

    fn is_ident_start(b: u8) -> bool {
        b.is_ascii_alphabetic() || b == b'_'
    }

    fn is_ident_cont(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_'
    }

    fn lex_ident(&mut self) -> TokenKind {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if Self::is_ident_cont(b) {
                self.pos += 1;
            } else {
                break;
            }
        }
        let s = std::str::from_utf8(&self.src[start as usize..self.pos as usize])
            .unwrap_or("");
        // `tr"..."`（无空格）→ TrString token。`tr "..."`（有空格）仍走 ident + String。
        if s == "tr" && self.peek() == Some(b'"') {
            self.pos += 1; // 消费 `"`
            return self.lex_tr_string_body(start);
        }
        Self::keyword_or_ident(s)
    }

    /// 词法 `#hex` 颜色字面量（3/6/8 位 hex；8 位含 alpha）。消费 `#` + hex 数字。
    fn lex_color(&mut self) -> TokenKind {
        let start = self.pos;
        self.pos += 1; // 消费 `#`
        let hex_start = self.pos;
        while let Some(b) = self.peek() {
            if Self::is_hex_digit(Some(b)) {
                self.pos += 1;
            } else {
                break;
            }
        }
        let len = (self.pos - hex_start) as usize;
        // 仅接受 3/6/8 位；其余回退为 ident 语义（错误由 parser 报）。
        let _ = len; // 长度校验在 interp/codegen parse 时做
        let s = std::str::from_utf8(&self.src[start as usize..self.pos as usize])
            .unwrap_or("#");
        TokenKind::Color(s.to_string())
    }

    /// 词法 `tr"..."` 的字符串体（开引号已消费）。与 `lex_string` 类似但不支持插值。
    fn lex_tr_string_body(&mut self, start: u32) -> TokenKind {
        let mut lit = String::new();
        loop {
            match self.peek() {
                None => {
                    // 回退：把已读内容当 TrString（未终止——parser 报错）
                    return TokenKind::TrString(lit);
                }
                Some(b'"') => {
                    self.pos += 1;
                    break;
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'n') => { lit.push('\n'); self.pos += 1; }
                        Some(b't') => { lit.push('\t'); self.pos += 1; }
                        Some(b'r') => { lit.push('\r'); self.pos += 1; }
                        Some(b'"') => { lit.push('"'); self.pos += 1; }
                        Some(b'\\') => { lit.push('\\'); self.pos += 1; }
                        _ => { lit.push('\\'); }
                    }
                }
                Some(b) => {
                    if b < 0x80 {
                        lit.push(b as char);
                        self.pos += 1;
                    } else {
                        let len = b.leading_ones().max(1).min(4) as usize;
                        let s = self.pos as usize;
                        let e = (s + len).min(self.src.len());
                        if let Ok(seg) = std::str::from_utf8(&self.src[s..e]) {
                            lit.push_str(seg);
                        }
                        self.pos = e as u32;
                    }
                }
            }
        }
        let _ = start;
        TokenKind::TrString(lit)
    }

    /// 词法数字：读 digit+`.` 后检查单位后缀。
    /// - `px`/`pt`（ident 字符）→ 消费 + `Unit::Px`/`Unit::Pt`。
    /// - `%` 紧接（无空格）→ 若 `%` 后跨过空白遇行尾/Eof = `Unit::Percent`；
    ///   否则 `%` 是 Mod 运算符（不消费，单位 = None → 默认 Px）。
    /// - 无后缀 → `None`（parser 填默认 `Px`）。
    fn lex_number(&mut self) -> TokenKind {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'.' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let s = std::str::from_utf8(&self.src[start as usize..self.pos as usize])
            .unwrap_or("")
            .to_string();

        // 检查单位后缀
        let unit = if self.peek() == Some(b'p') {
            // `px` or `pt`
            if self.peek_at(1) == Some(b'x') {
                self.pos += 2;
                Some(Unit::Px)
            } else if self.peek_at(1) == Some(b't') {
                self.pos += 2;
                Some(Unit::Pt)
            } else {
                None
            }
        } else if self.peek() == Some(b'%') {
            // `%` 紧接数字：判断后面是否有内容。
            // 跨过 `%` 后的空格/tab，若遇 `\n`/`\r`/Eof → 单位；否则 → Mod 运算符。
            let mut j = self.pos + 1;
            loop {
                match self.src.get(j as usize).copied() {
                    Some(b' ') | Some(b'\t') => j += 1,
                    Some(b'\n') | Some(b'\r') | None => {
                        // 行尾/Eof → 百分比单位
                        self.pos += 1;
                        return TokenKind::Number(s, Some(Unit::Percent));
                    }
                    Some(_) => break, // 有内容 → Mod 运算符，不消费 `%`
                }
            }
            None
        } else {
            None
        };
        TokenKind::Number(s, unit)
    }

    /// 词法 `"..."` 字符串。`{{` / `}}` 转义为字面 `{` / `}`；`{expr}` 是
    /// 插值，收集为 `TemplatePart::RawExpr`（parser 二次解析）。若没有任何
    /// 插值片段，返回 `TokenKind::String`；否则 `TokenKind::Template`。
    fn lex_string(&mut self) -> Result<TokenKind, LexError> {
        let quote_start = self.pos;
        self.pos += 1; // 消费开引号
        let mut parts: Vec<TemplatePart> = Vec::new();
        let mut lit = String::new();
        let mut has_expr = false;
        loop {
            match self.peek() {
                None => return Err(LexError::UnterminatedString { pos: quote_start }),
                Some(b'"') => {
                    self.pos += 1;
                    break;
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        None => return Err(LexError::UnterminatedString { pos: quote_start }),
                        Some(b'n') => { lit.push('\n'); self.pos += 1; }
                        Some(b't') => { lit.push('\t'); self.pos += 1; }
                        Some(b'r') => { lit.push('\r'); self.pos += 1; }
                        Some(b'"') => { lit.push('"'); self.pos += 1; }
                        Some(b'\\') => { lit.push('\\'); self.pos += 1; }
                        Some(other) => return Err(LexError::InvalidEscape { pos: self.pos - 1 }),
                    }
                }
                Some(b'{') => {
                    if self.peek_at(1) == Some(b'{') {
                        lit.push('{');
                        self.pos += 2;
                    } else {
                        if !lit.is_empty() {
                            parts.push(TemplatePart::Lit(std::mem::take(&mut lit)));
                        }
                        has_expr = true;
                        self.pos += 1;
                        let expr_start = self.pos;
                        let mut depth = 1u32;
                        let mut raw = String::new();
                        loop {
                            match self.peek() {
                                None => {
                                    return Err(LexError::UnterminatedTemplateExpr {
                                        pos: expr_start - 1,
                                    });
                                }
                                Some(b'}') => {
                                    depth -= 1;
                                    if depth == 0 {
                                        self.pos += 1;
                                        break;
                                    } else {
                                        raw.push('}');
                                        self.pos += 1;
                                    }
                                }
                                Some(b'{') => {
                                    depth += 1;
                                    raw.push('{');
                                    self.pos += 1;
                                }
                                Some(b) => {
                                    raw.push(b as char);
                                    self.pos += 1;
                                }
                            }
                        }
                        parts.push(TemplatePart::RawExpr(raw));
                    }
                }
                Some(b'}') => {
                    if self.peek_at(1) == Some(b'}') {
                        lit.push('}');
                        self.pos += 2;
                    } else {
                        return Err(LexError::UnterminatedString { pos: quote_start });
                    }
                }
                Some(b) => {
                    if b < 0x80 {
                        lit.push(b as char);
                        self.pos += 1;
                    } else {
                        let len = b.leading_ones().max(1).min(4) as usize;
                        let start = self.pos as usize;
                        let end = (start + len).min(self.src.len());
                        if let Ok(seg) = std::str::from_utf8(&self.src[start..end]) {
                            lit.push_str(seg);
                        }
                        self.pos = end as u32;
                    }
                }
            }
        }
        if !lit.is_empty() {
            parts.push(TemplatePart::Lit(lit));
        }
        if has_expr {
            Ok(TokenKind::Template(parts))
        } else {
            let s = match parts.pop() {
                Some(TemplatePart::Lit(s)) => s,
                _ => String::new(),
            };
            Ok(TokenKind::String(s))
        }
    }

    /// 词法操作符。处理 `::` / `<<` / `>>` / `<=>` / `=>` / `==` / `!=`
    /// / `<=` / `>=` / `&&` / `||`，裸 `<`/`>` 产出 `Lt`/`Gt`。
    ///
    /// **`<<`/`>>` vs 两个 `Lt`/`Gt`**：靠 `ws_before` 区分——slot 运算符前
    /// 必有空白/行首（`>> name`）；泛型闭合 `Todo>>` 前紧贴 ident 无空白。
    /// lexer 顺序：`<<` 先于 `<=`/`<=>`；`>>` 先于 `>=`。
    fn lex_op(&mut self, first: u8) -> Result<Option<TokenKind>, LexError> {
        let p = self.pos;
        match first {
            b'=' => {
                if self.peek_at(1) == Some(b'=') {
                    self.pos += 2;
                    Ok(Some(TokenKind::EqEq))
                } else if self.peek_at(1) == Some(b'>') {
                    self.pos += 2;
                    Ok(Some(TokenKind::Arrow))
                } else {
                    self.pos += 1;
                    Ok(Some(TokenKind::Eq))
                }
            }
            b'!' => {
                if self.peek_at(1) == Some(b'=') {
                    self.pos += 2;
                    Ok(Some(TokenKind::NotEq))
                } else {
                    self.pos += 1;
                    Ok(Some(TokenKind::Bang))
                }
            }
            b'<' => {
                if self.peek_at(1) == Some(b'<') {
                    if self.ws_before {
                        self.pos += 2;
                        Ok(Some(TokenKind::LShift))
                    } else {
                        self.pos += 1;
                        Ok(Some(TokenKind::Lt))
                    }
                } else if self.peek_at(1) == Some(b'=') {
                    if self.peek_at(2) == Some(b'>') {
                        self.pos += 3;
                        Ok(Some(TokenKind::DoubleArrow))
                    } else {
                        self.pos += 2;
                        Ok(Some(TokenKind::Le))
                    }
                } else {
                    self.pos += 1;
                    Ok(Some(TokenKind::Lt))
                }
            }
            b'>' => {
                if self.peek_at(1) == Some(b'>') {
                    if self.ws_before {
                        self.pos += 2;
                        Ok(Some(TokenKind::RShift))
                    } else {
                        self.pos += 1;
                        Ok(Some(TokenKind::Gt))
                    }
                } else if self.peek_at(1) == Some(b'=') {
                    self.pos += 2;
                    Ok(Some(TokenKind::Ge))
                } else {
                    self.pos += 1;
                    Ok(Some(TokenKind::Gt))
                }
            }
            b'&' => {
                if self.peek_at(1) == Some(b'&') {
                    self.pos += 2;
                    Ok(Some(TokenKind::And))
                } else {
                    Err(LexError::UnexpectedChar { ch: '&', pos: p })
                }
            }
            b'|' => {
                if self.peek_at(1) == Some(b'|') {
                    self.pos += 2;
                    Ok(Some(TokenKind::Or))
                } else {
                    Err(LexError::UnexpectedChar { ch: '|', pos: p })
                }
            }
            b'?' => { self.pos += 1; Ok(Some(TokenKind::Question)) }
            b'+' => { self.pos += 1; Ok(Some(TokenKind::Plus)) }
            b'-' => { self.pos += 1; Ok(Some(TokenKind::Minus)) }
            b'*' => { self.pos += 1; Ok(Some(TokenKind::Star)) }
            b'/' => { self.pos += 1; Ok(Some(TokenKind::Slash)) }
            b'%' => { self.pos += 1; Ok(Some(TokenKind::Percent)) }
            b'.' => { self.pos += 1; Ok(Some(TokenKind::Dot)) }
            b':' => {
                if self.peek_at(1) == Some(b':') {
                    self.pos += 2;
                    Ok(Some(TokenKind::Colon2))
                } else {
                    self.pos += 1;
                    Ok(Some(TokenKind::Colon))
                }
            }
            b',' => { self.pos += 1; Ok(Some(TokenKind::Comma)) }
            b';' => { self.pos += 1; Ok(Some(TokenKind::Semicolon)) }
            b'{' => { self.pos += 1; Ok(Some(TokenKind::LBrace)) }
            b'}' => { self.pos += 1; Ok(Some(TokenKind::RBrace)) }
            b'(' => { self.pos += 1; Ok(Some(TokenKind::LParen)) }
            b')' => { self.pos += 1; Ok(Some(TokenKind::RParen)) }
            b'[' => { self.pos += 1; Ok(Some(TokenKind::LBracket)) }
            b']' => { self.pos += 1; Ok(Some(TokenKind::RBracket)) }
            _ => Ok(None),
        }
    }

    pub fn tokens(&self) -> Vec<Token> {
        let mut lx = Lexer { src: self.src, pos: 0, ws_before: true };
        match lx.tokens_result() {
            Ok(ts) => ts,
            Err(_) => vec![Token { kind: TokenKind::Eof, span: Span { start: 0, end: 0 } }],
        }
    }

    pub fn tokens_result(&mut self) -> Result<Vec<Token>, LexError> {
        let mut out = Vec::new();
        loop {
            let pre = self.pos;
            self.skip_trivia();
            self.ws_before = pre == 0 || self.pos > pre;
            let start = self.pos;
            match self.peek() {
                None => {
                    out.push(Token { kind: TokenKind::Eof, span: Span { start, end: start } });
                    return Ok(out);
                }
                Some(b'#') if Self::is_hex_digit(self.peek_at(1)) => {
                    let k = self.lex_color();
                    let end = self.pos;
                    out.push(Token { kind: k, span: Span { start, end } });
                }
                Some(b) if Self::is_ident_start(b) => {
                    let k = self.lex_ident();
                    let end = self.pos;
                    out.push(Token { kind: k, span: Span { start, end } });
                }
                Some(b) if b.is_ascii_digit() => {
                    let k = self.lex_number();
                    let end = self.pos;
                    out.push(Token { kind: k, span: Span { start, end } });
                }
                Some(b'"') => {
                    let k = self.lex_string()?;
                    let end = self.pos;
                    out.push(Token { kind: k, span: Span { start, end } });
                }
                Some(b'@') => {
                    // M7.0: `@"path"` resource literal. Consume `@` + lex string body.
                    // M7.2: `@keyframes name { }` animation declaration.
                    self.pos += 1; // consume `@`
                    if self.peek() == Some(b'"') {
                        let k = self.lex_string()?;
                        let end = self.pos;
                        let path = match k {
                            TokenKind::String(s) => s,
                            _ => String::new(),
                        };
                        out.push(Token {
                            kind: TokenKind::Resource(path),
                            span: Span { start, end },
                        });
                    } else if Self::is_ident_start(self.peek().unwrap_or(0)) {
                        // `@keyframes` → KwKeyframes token.
                        let k = self.lex_ident();
                        let end = self.pos;
                        match k {
                            TokenKind::Ident(s) if s == "keyframes" => {
                                out.push(Token {
                                    kind: TokenKind::KwKeyframes,
                                    span: Span { start, end },
                                });
                            }
                            _ => {
                                return Err(LexError::UnexpectedChar { ch: '@', pos: start });
                            }
                        }
                    } else {
                        return Err(LexError::UnexpectedChar { ch: '@', pos: start });
                    }
                }
                Some(b) => match self.lex_op(b)? {
                    Some(k) => {
                        let end = self.pos;
                        out.push(Token { kind: k, span: Span { start, end } });
                    }
                    None => {
                        return Err(LexError::UnexpectedChar { ch: b as char, pos: start });
                    }
                },
            }
        }
    }
}

/// 顶层便捷函数：词法 + 错误返回。
pub fn lex(src: &str) -> Result<Vec<Token>, LexError> {
    let mut lx = Lexer::new(src);
    lx.tokens_result()
}
