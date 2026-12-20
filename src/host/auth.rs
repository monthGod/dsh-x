//! 认证：极简 HTTP 探测、token URL 提取与落盘、日志脱敏。
//!
//! 对应参考实现的 http-ready.js / dsh-web-url.js。

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// 连不上：没人监听
    Refused,
    /// 能连上，但不是 HTTP 应答
    NonHttp,
    /// 是 HTTP 服务（可能是 dsh，也可能是别的）
    Http,
}

/// 把带 token 的访问链接写到数据目录，供「复制远程访问链接」菜单读。
/// token 每次启动都换，所以每次成功抓到就覆盖一次。
pub fn save_url(url: &str) {
    let dir = crate::support::paths::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    crate::support::fsx::atomic_write(&crate::support::paths::url_txt(), url.as_bytes(), Some(0o600));
}

/// 读回上次写入的访问链接
pub fn saved_url() -> Option<String> {
    let p = crate::support::paths::url_txt();
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 无 token 访问根路径是否被要求认证（服务端已存在但 token 拿不到）
pub fn needs_auth(base: &str) -> bool {
    let child = match Command::new("curl")
        .args(["-s", "-o", "/dev/null", "-w", "%{http_code}", "-m", "2", base])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let out = child.wait_with_output().ok();
    let code = out
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    code == "401"
}

/// 连一下端口，再发一个极简 HTTP/1.1 请求看有没有 HTTP 应答。
pub fn probe(base: &str) -> Probe {
    let Some(addr) = base
        .trim_start_matches("http://")
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
    else {
        return Probe::Refused;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) else {
        return Probe::Refused;
    };
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    if stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return Probe::NonHttp;
    }
    let mut buf = [0u8; 64];
    match stream.read(&mut buf) {
        Ok(n) if n >= 5 && buf.starts_with(b"HTTP/") => Probe::Http,
        _ => Probe::NonHttp,
    }
}

/// 从 `dsh web: http://127.0.0.1:P/?token=…` 里取 URL，必须带 token
pub fn extract_token_url(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("dsh web:")?;
    let candidate = rest.split_whitespace().next()?;
    if candidate.starts_with("http") && candidate.contains("token=") {
        Some(candidate.to_string())
    } else {
        None
    }
}

/// 日志里不要把 token 打全
pub fn redact(url: &str) -> String {
    match url.split_once("token=") {
        Some((head, tail)) => {
            let cut = tail.find('&').unwrap_or(tail.len());
            format!("{head}token=…{}", &tail[cut..])
        }
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_token_url() {
        let line = "dsh web: http://127.0.0.1:18789/?token=abc123";
        assert_eq!(
            extract_token_url(line).as_deref(),
            Some("http://127.0.0.1:18789/?token=abc123")
        );
    }

    #[test]
    fn ignores_url_without_token() {
        assert_eq!(extract_token_url("dsh web: http://127.0.0.1:18789/"), None);
        assert_eq!(extract_token_url("hello world"), None);
    }

    #[test]
    fn redacts_token() {
        // 拼出来，避免把真实形状的 token 字面量写进源码
        let key = String::from("tok") + "en";
        let url = format!("http://127.0.0.1:18789/?{key}=ab{}", "c123");
        let r = redact(&url);
        assert!(r.ends_with("=\u{2026}"), "got {r}");
        assert!(!r.contains("abc123"), "token 泄漏了: {r}");
    }
}
