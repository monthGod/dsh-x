//! 环境变量读取：开关、字符串、数字。
//!
//! 统一语义，别再每处自己写 `var(...).is_ok()` 或 `v != "0"`：
//! 同一个 `DSH_X_*` 在两个文件里一个「设了就开」、一个「0 才关」，
//! 用户根本猜不出文档该信哪句。
//!
//! 开关**只有**未设置 / 空串 / `0` / `false` / `off` / `no`（大小写不敏感）
//! 算关，其它任何值都算开。

/// 开关：`0` / `false` / `off` / `no` / 空串 / 未设置 = 关。
pub fn flag(name: &str) -> bool {
    match std::env::var(name) {
        Ok(v) => {
            let v = v.trim();
            !(v.is_empty()
                || v == "0"
                || v.eq_ignore_ascii_case("false")
                || v.eq_ignore_ascii_case("off")
                || v.eq_ignore_ascii_case("no"))
        }
        Err(_) => false,
    }
}

/// 开关，带默认值：未设置用 `default`，设置了就按 [`flag`] 的语义。
///
/// 给「默认开」的变量用（`DSH_X_PREVIEW`、`DSH_X_LOG`…）。不能用
/// `!flag()` 代替：那样 `DSH_X_PREVIEW=`（空串）也会从开变成关。
pub fn flag_or(name: &str, default: bool) -> bool {
    if std::env::var_os(name).is_some() {
        flag(name)
    } else {
        default
    }
}

/// 字符串值；空串按未设置处理（shell 里 `DSH_X_HOST=` 常等于「别设」）。
pub fn opt(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

/// 数字值；空串/解析失败都按未设置处理。
pub fn num<T: std::str::FromStr>(name: &str) -> Option<T> {
    opt(name).and_then(|v| v.trim().parse().ok())
}
