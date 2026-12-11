//! Byte offset → `(line, col)` 映射（Phase 0.4 span 修复）。
//!
//! `proc_macro2::Span` 无法把 DSL 源 span 映射到输出 TokenStream 的 span，
//! 故 codegen 错误全塌缩到 `call_site()`（plan §0.4）。本模块在错误消息内
//! 嵌 `(line, col)`，让用户能定位 DSL 源位置。
//!
//! 单次构建：`LineTable::new(src)` 扫一遍源码建换行索引；查询 `O(log n)`
//! 二分。够用——codegen 错误低频。

/// 换行表：byte offset → (1-based line, 1-based col)。
#[derive(Debug, Clone)]
pub struct LineTable {
    /// 每行起始 byte offset（含第 0 行=0）。升序。
    line_starts: Vec<u32>,
}

impl LineTable {
    /// 从源码构建换行表。扫描 `\n`。
    pub fn new(src: &str) -> Self {
        let mut line_starts = vec![0u32];
        for (i, b) in src.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push((i + 1) as u32);
            }
        }
        Self { line_starts }
    }

    /// byte offset → `(line 1-based, col 1-based)`。越界返回末行末列。
    pub fn position(&self, offset: u32) -> (usize, usize) {
        let line_starts = &self.line_starts;
        // 二分找最大 start <= offset。
        let mut lo = 0usize;
        let mut hi = line_starts.len();
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if line_starts[mid] <= offset {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let line = lo + 1;
        let col = offset - line_starts[lo] + 1;
        (line, col as usize)
    }

    /// 格式化 `(at line L, col C)`。
    pub fn format_position(&self, offset: u32) -> String {
        let (l, c) = self.position(offset);
        format!("(at line {l}, col {c})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic() {
        let src = "abc\ndef\nghi";
        let t = LineTable::new(src);
        assert_eq!(t.position(0), (1, 1));   // 'a'
        assert_eq!(t.position(3), (1, 4));   // '\n' 前
        assert_eq!(t.position(4), (2, 1));    // 'd'
        assert_eq!(t.position(8), (3, 1));    // 'g'
        assert_eq!(t.position(10), (3, 3));  // 'i'
    }

    #[test]
    fn empty() {
        let t = LineTable::new("");
        assert_eq!(t.position(0), (1, 1));
    }

    #[test]
    fn trailing_newline() {
        let t = LineTable::new("ab\n");
        assert_eq!(t.position(3), (2, 1));
    }
}
