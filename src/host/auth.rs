//! 认证：极简 HTTP 探测、token URL 提取与落盘、日志脱敏。
//!
//! 对应参考实现的 http-ready.js / dsh-web-url.js。

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_millis(300);
const AUTH_TIMEOUT: Duration = Duration::from_secs(2);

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

/// 统一的 HTTP GET 结果：连接失败、非 HTTP 应答、HTTP 状态码三态。
enum HttpProbe {
    Refused,
    NonHttp,
    Status(u16),
}

/// 唯一的一套 HTTP 探测（`probe` 与 `needs_auth` 共用）。
/// `timeout` 同时用于连接与读写；根路径只读 64 字节，够取状态行。
fn http_get(base: &str, timeout: Duration) -> HttpProbe {
    let rest = base.trim_start_matches("http://");
    let authority = rest.split('/').next().unwrap_or(rest);
    let Some(addr) = authority.to_socket_addrs().ok().and_then(|mut it| it.next()) else {
        return HttpProbe::Refused;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return HttpProbe::Refused;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if write!(
        stream,
        "GET / HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
    )
    .is_err()
    {
        return HttpProbe::NonHttp;
    }
    // 一次 read 可能只拿到半个状态行（例如 "HTTP/1.1 40"），所以循环读到
    // 行尾、连接关闭或读满缓冲为止；分类只看已经拿到的字节。
    let mut buf = [0u8; 256];
    let mut len = 0;
    loop {
        match stream.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => {
                len += n;
                if len >= buf.len() || buf[..len].windows(2).any(|w| w == b"\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    if len < 5 || !buf[..len].starts_with(b"HTTP/") {
        return HttpProbe::NonHttp;
    }
    let line = String::from_utf8_lossy(&buf[..len]);
    let status_line = line.split("\r\n").next().unwrap_or("");
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    HttpProbe::Status(code)
}

/// 无 token 访问根路径是否被要求认证（服务端已存在但 token 拿不到）。
/// 与 `probe` 走同一条 TCP/HTTP 路径，只换更宽的超时；不再依赖 curl。
pub fn needs_auth(base: &str) -> bool {
    matches!(http_get(base, AUTH_TIMEOUT), HttpProbe::Status(401))
}

/// 连一下端口，再发一个极简 HTTP/1.1 请求看有没有 HTTP 应答。
pub fn probe(base: &str) -> Probe {
    match http_get(base, PROBE_TIMEOUT) {
        HttpProbe::Refused => Probe::Refused,
        HttpProbe::NonHttp => Probe::NonHttp,
        HttpProbe::Status(_) => Probe::Http,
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

/// 把 dsh 广播的访问链接改写到本机 base，保留路径与查询串。
///
/// 配了 `--public-url` 之后 dsh 打印的是公网地址；这台机器上那个域名未必解析
/// 得通（家里不走 NAT 回流），而 token 只跟监听器有关、跟 authority 无关，
/// 所以窗口直接用 `base` 打开同一条链接。
pub fn localize(url: &str, base: &str) -> String {
    let rest = match url.find("://") {
        Some(i) => &url[i + 3..],
        None => url,
    };
    let tail = match rest.find(['/', '?', '#']) {
        Some(i) => &rest[i..],
        None => "/",
    };
    format!("{}{}", base.trim_end_matches('/'), tail)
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

    fn one_shot(status: u16) -> (String, std::thread::JoinHandle<()>) {
        use std::io::Read;
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            // probe 与 needs_auth 各连一次，都要应答
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                // 先把请求读干净再回。不读就 close 时接收缓冲区里还有未读字节，
                // 内核会发 RST 而不是 FIN，响应可能被一起丢掉（表现为
                // `needs_auth` 偶发返回 false）。读到空行或超时为止。
                let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                let mut buf = [0u8; 1024];
                let mut seen = Vec::new();
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => seen.extend_from_slice(&buf[..n]),
                    }
                }
                let resp =
                    format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = s.write_all(resp.as_bytes());
            }
        });
        (base, handle)
    }

    #[test]
    fn probe_and_needs_auth_share_http_path() {
        for (code, auth) in [(200, false), (401, true), (404, false)] {
            let (base, server) = one_shot(code);
            assert_eq!(probe(&base), Probe::Http, "code={code}");
            assert_eq!(needs_auth(&base), auth, "code={code}");
            server.join().unwrap();
        }
    }

    #[test]
    fn localize_keeps_path_and_token() {
        assert_eq!(
            localize("https://d.xfeng.cc/?token=abc", "http://127.0.0.1:3380"),
            "http://127.0.0.1:3380/?token=abc"
        );
        assert_eq!(
            localize("https://d.xfeng.cc/ui/?token=abc&x=1", "http://127.0.0.1:3380/"),
            "http://127.0.0.1:3380/ui/?token=abc&x=1"
        );
        // 已经在本机：原样（只补一个 /）
        assert_eq!(
            localize("http://127.0.0.1:3380", "http://127.0.0.1:3380"),
            "http://127.0.0.1:3380/"
        );
    }
}
