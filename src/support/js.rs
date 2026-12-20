//! 往页面里注入脚本时的字符串处理。
//!
//! 所有注入都是「Rust 里拼好一段 JS 再 load」，唯一安全的插值方式是先把值
//! 转义成 JS 双引号字符串字面量；手写 `format!("\"{}\"", s)` 会被值里的引号
//! 或换行打断语句。

/// 转义成 JS 双引号字符串字面量（含两侧引号）。
pub fn js_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
