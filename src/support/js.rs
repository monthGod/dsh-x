//! 往页面里注入脚本时的字符串处理。
//!
//! 所有注入都是「Rust 里拼好一段 JS 再 load」，唯一安全的插值方式是先把值
//! 转义成 JS 双引号字符串字面量；手写 `format!("\"{}\"", s)` 会被值里的引号
//! 或换行打断语句。

/// 把已经序列化好的 JSON 当 **JS 对象字面量**注入（不加引号）。
///
/// 和 [`js_str`] 的区别就是这一层：前者把 JSON 包成字符串传进去，
/// 页面里 `cfg.port` 永远是 undefined——用户报「表单没带出配置文件的内容」
/// 就是这个错误（对象要当对象给）。JSON 的字符串转义规则与 JS 字面量相容，
/// 只有 U+2028/U+2029 在旧解析器里会断行，这里一并转掉。
pub fn js_json(json: &str) -> String {
    json.replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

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

#[cfg(test)]
mod tests {
    use super::{js_json, js_str};

    #[test]
    fn str_literal_is_quoted_and_escaped() {
        assert_eq!(js_str(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(js_str("a\nb"), r#""a\nb""#);
    }

    #[test]
    fn json_is_injected_as_an_object_not_a_string() {
        // 对象字面量：外面不能再包一层引号，否则页面拿到的是字符串
        assert_eq!(js_json(r#"{"port":3280}"#), r#"{"port":3280}"#);
        // U+2028/U+2029 在旧解析器里会当行终止符，必须转义
        assert_eq!(js_json("{\"a\":\"\u{2028}\"}"), r#"{"a":"\u2028"}"#);
    }
}
