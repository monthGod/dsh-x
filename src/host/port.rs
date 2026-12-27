//! 端口：认领本 App 遗留的 dsh、报出占用者、回收进程组。
//!
//! 认领只认数据目录里的 `dsh.pid` + `dsh.port` 这一对记录：记录的 pid 还活着、
//! 且 lsof 显示正是它在监听目标端口，才敢杀。命令行判定（旧 `is_our_dsh`）已删：
//! 正常的 `dsh web` argv 里没有可依赖的标记，既会漏认自己的旧进程（端口上漂），
//! 又会误杀用户手动起的同款进程。
//!
//! **被占就报错，绝不顺延**：反向代理/隧道（frpc 的 `d-site`）写死了「域名 →
//! 本机端口」，壳自己换一个端口等于把公网地址掐断，而且用户看不出发生了什么
//! （2026-12-27 那次就是这样：壳顺延到 3081，frpc 还对着 3080，公网一直 503）。
//! 所以端口选择只有「首选端口」这一个答案，占用者是谁由 `busy_detail` 报出来。
//!
//! 局限（有意接受）：记录文件损坏 / 只写成一个时宁可不回收——那时端口被自己上次
//! 的 dsh 占着，报错页会写明「被 dsh 占用」，用户自己结束它即可。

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

/// 端口被占时给错误页看的一句话：**谁**占着、以及该怎么办。
///
/// 顺序是「能不能回收 → 占用者是谁 → 公网怎么走」，因为这三件事决定了用户
/// 下一步该点重试、还是该去结束那个进程、还是该改 frpc 的 `localPort`。
pub fn busy_detail(port: u16, public_url: Option<&str>) -> String {
    let mut lines = vec![detail_owner(port)];
    match public_url {
        Some(_url) => lines.push(format!(
            "隧道/反向代理通常也写在 {port} 上（例如 frpc 的 localPort），\
             本机换端口公网就打不开了，所以这里不会自动顺延。"
        )),
        None => lines.push(
            "这个端口是启动时定下的（DSH_X_PORT > remote.json 的 port > 默认 3080），\
             本机不会自动换端口。"
                .into(),
        ),
    }
    lines.push(format!(
        "结束占用 {port} 的进程，或把它换到别的端口，再点重试。"
    ));
    lines.join("\n")
}

/// 占用者的身份：本 App 遗留的 dsh 与其他进程分开说，处置方式完全不同。
fn detail_owner(port: u16) -> String {
    if let Some(pid) = recorded_owner_on(port) {
        return format!(
            "端口 {port} 被本 App 上一次拉起的 dsh 占着（pid={pid}），\
             但它没能在回收窗口内退出。"
        );
    }
    match port_listeners(port).first().copied() {
        Some(pid) => format!(
            "端口 {port} 被进程 {pid}{}占用（{}）。",
            command_of(pid)
                .map(|c| format!("（{c}）"))
                .unwrap_or_default(),
            why_not_ours(port)
        ),
        None => format!(
            "端口 {port} 已被占用，但查不到监听者（{}）。",
            why_not_ours(port)
        ),
    }
}

/// 进程的可读命令行（lsof 之外的第二次查询；拿不到就只说 pid）。
fn command_of(pid: i32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return None;
    }
    // 错误页只有 520px 宽，长命令行截断，够认出是哪个进程就行
    const MAX: usize = 96;
    Some(match text.char_indices().nth(MAX) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    })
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
    fn busy_detail_names_the_port_and_the_public_url() {
        // 公网地址在场时要说清「隧道指向这个端口，所以不顺延」
        let with_url = busy_detail(3080, Some("https://d.xfeng.cc"));
        assert!(with_url.contains("3080"), "{with_url}");
        assert!(with_url.contains("隧道"), "{with_url}");
        assert!(with_url.contains("不会自动顺延"), "{with_url}");

        // 没有公网地址时换成「端口是启动时定下的」，同样不许提顺从
        let local = busy_detail(3080, None);
        assert!(local.contains("DSH_X_PORT"), "{local}");
        assert!(!local.contains("隧道"), "{local}");

        // 两种都要有可执行的下一步
        for text in [with_url, local] {
            assert!(text.contains("重试"), "{text}");
        }
    }

    #[test]
    fn command_of_truncates_long_lines() {
        // 自己的命令行一定拿得到，且不超过上限（截断后仍带省略号）
        let me = std::process::id() as i32;
        let line = command_of(me).expect("ps 应能读到自己");
        assert!(!line.is_empty());
        assert!(line.chars().count() <= 97, "{}", line.chars().count());
        // 不存在的 pid 不许 panic
        assert_eq!(command_of(-1), None);
    }
}
