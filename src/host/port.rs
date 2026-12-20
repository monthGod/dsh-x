//! 端口：挑空闲端口、认领本 App 遗留的 dsh、回收进程组。
//!
//! 认领只认数据目录里的 `dsh.pid` + `dsh.port` 这一对记录：记录的 pid 还活着、
//! 且 lsof 显示正是它在监听目标端口，才敢杀。命令行判定（旧 `is_our_dsh`）已删：
//! 正常的 `dsh web` argv 里没有可依赖的标记，既会漏认自己的旧进程（端口上漂），
//! 又会误杀用户手动起的同款进程。
//!
//! 局限（有意接受）：记录文件损坏 / 只写成一个时宁可不回收——端口被自己上次的
//! dsh 占着时下一次启动会顺延端口，`dsh.pid`/`dsh.port` 下次 spawn 时被覆写。

use std::process::{Command, Stdio};

/// 记下我们拉起的 dsh：pid 与端口成对写入（各自原子写，读时两文件都要对得上）。
pub fn record_owner(pid: i32, port: u16) {
    crate::support::fsx::atomic_write(
        &crate::support::paths::dsh_pid(),
        pid.to_string().as_bytes(),
        Some(0o644),
    );
    crate::support::fsx::atomic_write(
        &crate::support::paths::dsh_port(),
        port.to_string().as_bytes(),
        Some(0o644),
    );
}

/// dsh 正常退出 / 被我们回收后清掉记录。
pub fn clear_record() {
    let _ = std::fs::remove_file(crate::support::paths::dsh_pid());
    let _ = std::fs::remove_file(crate::support::paths::dsh_port());
}

/// 读记录；两个文件缺一个、或解析不了，都当成「没有记录」。
fn read_record() -> Option<(i32, u16)> {
    fn read<T: std::str::FromStr>(p: std::path::PathBuf) -> Option<T> {
        std::fs::read_to_string(p).ok()?.trim().parse().ok()
    }
    let pid: i32 = read(crate::support::paths::dsh_pid())?;
    let port: u16 = read(crate::support::paths::dsh_port())?;
    Some((pid, port))
}

/// 记录指向的 pid 还在、端口对得上、而且确实在监听这个端口 → 就是我们的。
fn recorded_owner_on(port: u16) -> Option<i32> {
    let (pid, recorded_port) = read_record()?;
    if recorded_port != port || !alive(pid) || !listens_on(pid, port) {
        return None;
    }
    Some(pid)
}

/// 端口被占但认不回来时，给出「为什么」，别只报一句「占用」。
fn why_not_ours(port: u16) -> String {
    match read_record() {
        None => "没有 dsh.pid/dsh.port 记录".into(),
        Some((pid, recorded_port)) if recorded_port != port => {
            format!("记录指向端口 {recorded_port}，pid={pid}")
        }
        Some((pid, _)) if !alive(pid) => format!("记录的 pid={pid} 已不存在"),
        Some((pid, _)) if !listens_on(pid, port) => {
            format!("记录的 pid={pid} 没有在监听 {port}")
        }
        Some((pid, _)) => format!("记录 pid={pid} 与监听者不符"),
    }
}

/// 回收本 App 遗留的 dsh：杀进程组并等端口真正释放。
/// 只动记录在案且正在监听该端口的 pid；用户自己的 dsh 不碰。
pub fn reclaim_our_port(port: u16) -> bool {
    let Some(pid) = recorded_owner_on(port) else {
        if !is_free(port) {
            eprintln!(
                "[DSH X] 端口 {port} 被其它进程占用（{}），不回收",
                why_not_ours(port)
            );
        }
        return false;
    };
    eprintln!("[DSH X] 回收本 App 遗留的 dsh pid={pid}（端口 {port}）");
    kill_group(pid);
    for round in 0..2 {
        for _ in 0..60 {
            if is_free(port) {
                clear_record();
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if round == 0 {
            // 6s 还不放开端口：不理会 SIGTERM，直接 SIGKILL 再来一轮
            eprintln!("[DSH X] pid={pid} 未在 6s 内退出，SIGKILL");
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

/// 进程是否还在（0 号信号只做存在性检查，EPERM 也算「不是我们能动的」）。
fn alive(pid: i32) -> bool {
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

/// pid 是否正在监听 port（认领的最后一道确认）。
fn listens_on(pid: i32, port: u16) -> bool {
    port_listeners(port).contains(&pid)
}

/// 监听该端口的 pid 列表（lsof 的 `-t` 只输出 pid）。
fn port_listeners(port: u16) -> Vec<i32> {
    let out = Command::new("lsof")
        .args(["-nP", &format!("-tiTCP:{port}"), "-sTCP:LISTEN"])
        .output();
    let Ok(out) = out else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect()
}

/// 纯选择逻辑：在 `preferred+1..=preferred+40` 里找第一个空闲端口。
/// 抽出来是为了不绑真实监听也能单测（`pick_port` 只负责探测与日志）。
fn scan_free(preferred: u16, free: impl Fn(u16) -> bool) -> Option<u16> {
    let last = preferred.saturating_add(40);
    (preferred.saturating_add(1)..=last).find(|&p| free(p))
}

/// 找一个空闲端口：优先用期望值，被占就顺序往上找，最后退回系统分配的临时端口。
pub fn pick_port(preferred: u16) -> u16 {
    if is_free(preferred) {
        return preferred;
    }
    if let Some(p) = scan_free(preferred, is_free) {
        eprintln!("[DSH X] 端口 {preferred} 已被占用，改用 {p}");
        return p;
    }
    let p = ephemeral_port();
    eprintln!(
        "[DSH X] 端口 {preferred}~{} 都不可用，改用临时端口 {p}",
        preferred.saturating_add(40)
    );
    p
}

pub fn is_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn ephemeral_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(3180)
}

// ---------------------------------------------------------------------------
// 自测入口（`DSH_X_PORT_TEST=1`）：用真实监听进程验证「只认记录」的四条判定。
// 进程是 `nc`，但对我们和不认识的监听者一视同仁：认的是 pid 记录，不是命令行。
// ---------------------------------------------------------------------------

/// 打印 `PORT TEST <case>: PASS|FAIL`；有失败则退出码 2。
pub fn selftest() {
    let port = ephemeral_port();
    let mut ok = true;

    // ① 别人的进程：端口被占、没有记录 → 不杀
    let mut other = spawn_listener(port);
    let r = reclaim_our_port(port);
    let pass = !r && running(&mut other);
    println!("PORT TEST 别人的进程未被杀: {}", verdict(pass));
    ok &= pass;

    // ② 记录在案的自己的进程 → 回收
    record_owner(other.id() as i32, port);
    let r = reclaim_our_port(port);
    let pass = r && !running(&mut other);
    println!("PORT TEST 自己的旧进程被回收: {}", verdict(pass));
    ok &= pass;
    let _ = other.wait();
    clear_record();

    // ③ 记录的 pid 已死（端口上是另一个进程）→ 不杀
    let mut stranger = spawn_listener(port);
    record_owner(2_000_000, port);
    let r = reclaim_our_port(port);
    let pass = !r && running(&mut stranger);
    println!("PORT TEST 记录的 pid 已死时不杀别人: {}", verdict(pass));
    ok &= pass;

    // ④ 记录端口不符 → 不杀
    record_owner(stranger.id() as i32, port.wrapping_add(1));
    let r = reclaim_our_port(port);
    let pass = !r && running(&mut stranger);
    println!("PORT TEST 记录端口不符时不杀: {}", verdict(pass));
    ok &= pass;

    clear_record();
    let _ = stranger.kill();
    let _ = stranger.wait();
    if !ok {
        std::process::exit(2);
    }
}

fn verdict(pass: bool) -> &'static str {
    if pass {
        "PASS"
    } else {
        "FAIL"
    }
}

fn running(child: &mut std::process::Child) -> bool {
    matches!(child.try_wait(), Ok(None))
}

fn spawn_listener(port: u16) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new("nc")
        .args(["-l", "127.0.0.1", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("DSH_X_PORT_TEST 需要 /usr/bin/nc");
    for _ in 0..60 {
        if listens_on(child.id() as i32, port) {
            return child;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // 超时路径也要收尸，否则 Clippy 会按潜在僵尸进程报（selftest 自身故障除外）
    let _ = child.kill();
    let _ = child.wait();
    panic!("nc 没有在 3s 内监听 {port}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_at_most_forty_up() {
        assert_eq!(scan_free(100, |_| false), None);
        assert_eq!(scan_free(100, |p| p == 140), Some(140));
        assert_eq!(scan_free(100, |p| p == 141), None);
        assert_eq!(scan_free(100, |p| p > 100 && p % 7 == 0), Some(105));
    }
}
