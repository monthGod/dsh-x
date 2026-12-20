//! 与 dsh 进程打交道的一切：找可执行文件、探测端口、拉起进程组、解析 token URL、回收端口。
//!
//! 对应参考实现的 resolve-dsh.js / http-ready.js / port-reclaim.js / dsh-web-url.js。
//! 这里只放纯函数与小工具，状态推进在 `supervisor.rs`。

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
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

/// 连一下端口，再发一个极简 HTTP/1.1 请求看有没有 HTTP 应答。
fn data_dir() -> std::path::PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_default();
    std::path::PathBuf::from(home).join("Library/Application Support/dsh-x")
}

/// 记下自己拉起的 dsh pid + 端口。崩溃/强杀之后壳没了、dsh 还在（setsid），
/// 这时 port 上是个要 token 的 HTTP 服务，得能认回来（见 our_dsh_on_port）。
pub fn write_pidfile(pid: i32, port: u16) {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("dsh.pid"), format!("{pid} {port}"));
}

pub fn remove_pidfile() {
    let _ = std::fs::remove_file(data_dir().join("dsh.pid"));
}

/// 端口上的监听者是不是「本 App 拉起的」dsh：`--patch` 指向本 App 数据目录。
/// 只比 `dsh` + `--port` 不够——用户自己 `dsh web --port 3380` 的话，
/// 杀掉它是越权；而本 App 起的必须能认回来，否则就留下占端口的孤儿。
fn is_our_dsh(cmdline: &str, port: u16) -> bool {
    cmdline.contains("dsh")
        && cmdline.contains(&format!("--port {port}"))
        && cmdline.contains("dsh-x")
}

/// 找占用端口的、本 App 遗留的 dsh（崩溃 / 强杀后 setsid 的进程还在）
pub fn our_dsh_on_port(port: u16) -> Option<i32> {
    let out = Command::new("lsof")
        .args(["-nP", &format!("-tiTCP:{port}"), "-sTCP:LISTEN"])
        .output()
        .ok()?;
    for pid in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        let pid: i32 = pid.parse().ok()?;
        let cmdline = Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        if is_our_dsh(&cmdline, port) {
            return Some(pid);
        }
    }
    None
}

/// 回收本 App 遗留的 dsh：杀进程组并等端口真正释放。
/// 只动确认是本 App 起的那个（见 `is_our_dsh`），用户自己的 dsh 不碰。
pub fn reclaim_our_port(port: u16) -> bool {
    let Some(pid) = our_dsh_on_port(port) else {
        return false;
    };
    eprintln!("[dsh-x] 回收本 App 遗留的 dsh pid={pid}（端口 {port}）");
    kill_group(pid);
    for round in 0..2 {
        for _ in 0..60 {
            if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                remove_pidfile();
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if round == 0 {
            // 6s 还不放开端口：不理会 SIGTERM，直接 SIGKILL 再来一轮
            eprintln!("[dsh-x] pid={pid} 未在 6s 内退出，SIGKILL");
            unsafe {
                if libc::kill(-pid, libc::SIGKILL) != 0 {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }
    false
}

/// 杀掉整个进程组（我们 spawn 时 setsid，pgid = pid）
pub fn kill_group(pid: i32) {
    unsafe {
        // 我们 spawn 时 setsid，pgid == pid；但如果是别的途径留下的（setsid 失败
        // 过、或终端里手动起的），进程组就不存在，此时退回单杀，否则「回收」只
        // 是打了条日志、孤儿照样占着端口。
        if libc::kill(-pid, libc::SIGTERM) != 0 {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

/// 把带 token 的访问链接写到数据目录，供「复制远程访问链接」菜单读。
/// token 每次启动都换，所以每次成功抓到就覆盖一次。
pub fn save_url(url: &str) {
    let home = std::env::var_os("HOME").unwrap_or_default();
    let dir = std::path::PathBuf::from(home).join("Library/Application Support/dsh-x");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("url.txt"), url);
}

/// 读回上次写入的访问链接
pub fn saved_url() -> Option<String> {
    let home = std::env::var_os("HOME").unwrap_or_default();
    let p = std::path::PathBuf::from(home)
        .join("Library/Application Support/dsh-x/url.txt");
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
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

/// 找 dsh：显式指定 → PATH → nvm 里版本号最大的一处
pub fn resolve_dsh(explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        let pb = PathBuf::from(p);
        if is_executable(&pb) {
            return Some(pb);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("dsh");
            if is_executable(&cand) {
                return Some(cand);
            }
        }
    }
    // 从 Finder 双击启动时 PATH 只有 /usr/bin:/bin:/usr/sbin:/sbin，
    // 版本管理器装的 node 一概看不见。按已知安装位置逐个探（顺序＝优先级）。
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let fixed = [
        // 版本管理器：fnm / volta / nodenv 的 shim 或 default 别名
        ".local/share/fnm/aliases/default/bin/dsh",
        ".fnm/aliases/default/bin/dsh",
        ".volta/bin/dsh",
        ".local/bin/dsh",
        ".bun/bin/dsh",
        // Homebrew（Apple Silicon / Intel）与官方 pkg 安装位置
        "/opt/homebrew/bin/dsh",
        "/usr/local/bin/dsh",
    ];
    for rel in fixed {
        let cand = if rel.starts_with('/') {
            PathBuf::from(rel)
        } else {
            home.join(rel)
        };
        if is_executable(&cand) {
            return Some(cand);
        }
    }

    // nvm / fnm 的 node-versions 目录：vX.Y.Z/bin/dsh，取最大版本
    for root in [
        home.join(".nvm/versions/node"),
        home.join(".local/share/fnm/node-versions"),
    ] {
        if let Some(p) = newest_under(&root) {
            return Some(p);
        }
    }

    // 最后兜底：问一次登录 shell（会读 .zprofile，nvm/fnm 在这里初始化）。
    // 慢（~200–500ms）且只在上面全落空时才走，所以允许。
    if let Some(p) = ask_login_shell() {
        return Some(p);
    }
    None
}

/// 在 `<root>/vX.Y.Z/bin/dsh` 里挑版本号最大的一个
fn newest_under(root: &std::path::Path) -> Option<PathBuf> {
    let mut found: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let cand = e.path().join("bin/dsh");
            if !is_executable(&cand) {
                return None;
            }
            let ver = e
                .file_name()
                .to_string_lossy()
                .trim_start_matches('v')
                .split('.')
                .map(|s| s.parse().unwrap_or(0))
                .collect::<Vec<u32>>();
            Some((ver, cand))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.pop().map(|(_, p)| p)
}

/// `$SHELL -lic 'command -v dsh'`——读交互式登录配置，把 nvm/fnm/asdf 的初始化跑一遍
fn ask_login_shell() -> Option<PathBuf> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let out = std::process::Command::new(shell)
        .args(["-lic", "command -v dsh"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    // 交互式 shell 可能先吐几行提示，取最后一行像绝对路径的
    let path = text
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('/'))
        .next_back()?;
    let pb = PathBuf::from(path);
    if is_executable(&pb) && pb.is_file() {
        Some(pb)
    } else {
        None
    }
}

pub fn is_executable(p: &PathBuf) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// 拉起 `dsh web --no-open --port P`，独立进程组（setsid），stdout/stderr 都接管。
///
/// 独立进程组的唯一目的：退出时 `kill(-pgid)` 能把 dsh 的孙进程（Node worker）一起回收。
pub fn spawn_dsh(bin: &PathBuf, port: u16, host: Option<&str>) -> std::io::Result<Child> {
    use std::os::unix::process::CommandExt;

    let mut cmd = Command::new(bin);
    cmd.args(["web"]);
    // 不再注入 CUA patch：patch 层会把 ui-cua 的整个 config 顶掉，
    // 插件设置页读写都会被覆盖（「设置未保存，请重试」/ 回显为关）。
    // 现在直接用 dsh 包里自带的 native/bin/darwin-<arch>/<hash>/DSH Computer Use.app。
    // 需要旧行为时设 DSH_X_CUA_PATCH=1。
    if crate::runtime::cua::patch_enabled() {
        if let Some(patch) = crate::runtime::cua::overlay_patch() {
            cmd.args(["--patch", &patch.display().to_string()]);
        }
    }
    cmd.args(["--no-open", "--port", &port.to_string()]);
    // 从 Finder / LaunchServices 启动时 PATH 只有 /usr/bin:/bin:/usr/sbin:/sbin，
    // 而 dsh 是 `#!/usr/bin/env node` 的脚本：找不到 node 就 exit 127，
    // 表现就是「双击 App 起不来，终端里跑却正常」。
    cmd.env("PATH", child_path(bin));
    // 远程访问：dsh 只接受具体网卡地址，通配地址会被拒绝；
    // 绑了非回环地址还要把它放进 browser-trust 白名单，否则 /api 会被拦。
    if let Some(h) = host {
        cmd.args(["--host", h]);
        if h != "127.0.0.1" && h != "localhost" && h != "::1" {
            cmd.args(["--trusted-host", &format!("{h}:{port}")]);
        }
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

/// 给 dsh 子进程准备一份「能在 GUI 启动环境里找到 node」的 PATH。
///
/// 顺序：dsh 自己所在目录（fnm/nvm 的 node 就在旁边）→ 常见安装目录 →
/// 继承来的 PATH。只保留真实存在的目录，避免 PATH 里堆一堆死路径。
fn child_path(bin: &PathBuf) -> std::ffi::OsString {
    use std::path::PathBuf;

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = bin.parent() {
        dirs.push(dir.to_path_buf());
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin"] {
        dirs.push(PathBuf::from(d));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in [
            ".local/bin",
            ".local/share/fnm/aliases/default/bin",
            ".fnm/aliases/default/bin",
            ".volta/bin",
            ".bun/bin",
        ] {
            dirs.push(home.join(rel));
        }
        // nvm 不维护固定 alias，取版本号最大的那个
        let nvm = home.join(".nvm/versions/node");
        if let Ok(rd) = std::fs::read_dir(&nvm) {
            let mut versions: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path().join("bin"))
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            if let Some(last) = versions.pop() {
                dirs.push(last);
            }
        }
    }
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }

    let mut seen = std::collections::HashSet::new();
    let kept: Vec<PathBuf> = dirs
        .into_iter()
        .filter(|d| d.is_dir() && seen.insert(d.clone()))
        .collect();
    std::env::join_paths(kept).unwrap_or_default()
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

/// 端口上的监听者是不是 dsh（回收前必须确认，别误杀别人的服务）
pub fn port_owner_is_dsh(port: u16) -> bool {
    let out = Command::new("lsof")
        .args(["-nP", &format!("-tiTCP:{port}"), "-sTCP:LISTEN"])
        .output();
    let Ok(out) = out else { return false };
    let pids = String::from_utf8_lossy(&out.stdout);
    for pid in pids.split_whitespace() {
        let cmdline = Command::new("ps")
            .args(["-o", "command=", "-p", pid])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        if cmdline.contains("dsh") && cmdline.contains("--port") {
            return true;
        }
    }
    false
}

/// 杀掉占用端口的 dsh（仅在确认是 dsh 后）
pub fn reclaim_port(port: u16) -> bool {
    if !port_owner_is_dsh(port) {
        return false;
    }
    let Ok(out) = Command::new("lsof")
        .args(["-nP", &format!("-tiTCP:{port}"), "-sTCP:LISTEN"])
        .output()
    else {
        return false;
    };
    let mut killed = false;
    for pid in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        if let Ok(p) = pid.parse::<i32>() {
            unsafe {
                if libc::kill(p, libc::SIGTERM) == 0 {
                    killed = true;
                }
            }
        }
    }
    killed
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
