//! 拉起 dsh 子进程：参数、环境变量、独立进程组。
//!
//! 参数顺序有个坑：`--patch` / `--profile` 是**启动器**的参数，必须排在
//! `web` 之前。写成 `dsh web --no-open --port P --patch …` 会被 app 当成
//! 未知选项直接退出；`dsh --patch x.yml web` 又会被要求补 `--profile`。
//! 现状是插件可用时用 `--profile web --patch … --no-open --port P`（不给
//! 位置参数，app 由 profile 决定），插件不可用时退回原来的 `web …`。

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// 拉起 `dsh web --no-open --port P`，独立进程组（setsid），stdout/stderr 都接管。
///
/// 独立进程组的唯一目的：退出时 `kill(-pgid)` 能把 dsh 的孙进程（Node worker）一起回收。
pub fn spawn_dsh(
    bin: &PathBuf,
    port: u16,
    host: Option<&str>,
    remote: &crate::host::remote::Remote,
) -> std::io::Result<Child> {
    use std::os::unix::process::CommandExt;

    let mut cmd = Command::new(bin);
    // 拖拽桥：能挂上就用 `--profile web --patch <覆盖层>`，挂不上走原生
    let launcher = crate::host::bridge::launcher_args();
    if launcher.is_empty() {
        cmd.args(["web"]);
    } else {
        cmd.args(&launcher);
    }
    // 不注入 CUA 叠加配置：直接用 dsh 包里自带的
    // native/bin/darwin-<arch>/<hash>/DSH Computer Use.app。
    cmd.args(["--no-open", "--port", &port.to_string()]);
    // 从 Finder / LaunchServices 启动时 PATH 只有 /usr/bin:/bin:/usr/sbin:/sbin，
    // 而 dsh 是 `#!/usr/bin/env node` 的脚本：找不到 node 就 exit 127，
    // 表现就是「双击 App 起不来，终端里跑却正常」。
    cmd.env("PATH", child_path(bin));
    cmd.args(remote_args(port, host, remote));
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

/// 远程访问相关参数（`--host` / `--public-url` / `--trusted-host`）。
///
/// 三个开关对应三件不同的事，缺一个就有一半人打不开：
/// - `--host`：监听哪张网卡。dsh 只接受具体地址，通配地址在加载期就被拒绝。
/// - `--public-url`：launch 链接里写哪个主机名。不传时 dsh 广播回环地址，
///   手机点开必然连到自己身上。
/// - `--trusted-host`：`/api` 的 browser-trust 围栏放行哪些 authority。
///   绑了非回环地址时，那个 `ip:port` 自动进去；公网/反代地址由配置文件给。
pub fn remote_args(
    port: u16,
    host: Option<&str>,
    remote: &crate::host::remote::Remote,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if let Some(h) = host {
        args.push("--host".into());
        args.push(h.to_string());
        if !is_loopback(h) {
            push_trusted(&mut args, &format!("{h}:{port}"));
        }
    }
    if let Some(url) = &remote.public_url {
        args.push("--public-url".into());
        args.push(url.clone());
        // 公网地址的主机名必须进白名单，否则浏览器带着 d.xfeng.cc 的 Host
        // 打进来会被 dsh 当「不受信任的 Host」拒掉。这里现算一遍，不指望
        // 调用方先 normalize（界面保存路径给的就不是 normalize 过的值）。
        if let Some(authority) = crate::host::remote::authority_of(url) {
            push_trusted(&mut args, &authority);
        }
    }
    for authority in &remote.trusted_hosts {
        push_trusted(&mut args, authority);
    }
    args
}

/// 追加一条 `--trusted-host`，同一条不重复加（dsh 接受重复，但命令行会很脏）
fn push_trusted(args: &mut Vec<String>, authority: &str) {
    let already = args
        .windows(2)
        .any(|w| w[0] == "--trusted-host" && w[1] == authority);
    if !already {
        args.push("--trusted-host".into());
        args.push(authority.to_string());
    }
}

/// 回环地址不需要进白名单（dsh 自己就认）
fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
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

#[cfg(test)]
mod tests {
    use super::remote_args;
    use crate::host::remote::Remote;

    #[test]
    fn loopback_needs_no_extra_switches() {
        let args = remote_args(3380, None, &Remote::default());
        assert!(args.is_empty(), "没配远程访问时不能凭空加参数: {args:?}");
        let local = remote_args(3380, Some("127.0.0.1"), &Remote::default());
        assert_eq!(local, vec!["--host", "127.0.0.1"]);
    }

    #[test]
    fn lan_address_is_trusted_without_being_asked() {
        let args = remote_args(3380, Some("192.168.1.5"), &Remote::default());
        assert_eq!(
            args,
            vec![
                "--host",
                "192.168.1.5",
                "--trusted-host",
                "192.168.1.5:3380"
            ]
        );
    }

    #[test]
    fn public_url_carries_its_own_authority() {
        let remote = Remote {
            port: None,
            public_url: Some("https://d.xfeng.cc".into()),
            trusted_hosts: vec!["d.xfeng.cc".into(), "192.168.1.5:3380".into()],
        };
        let args = remote_args(3380, Some("192.168.1.5"), &remote);
        assert_eq!(
            args,
            vec![
                "--host",
                "192.168.1.5",
                "--trusted-host",
                "192.168.1.5:3380",
                "--public-url",
                "https://d.xfeng.cc",
                "--trusted-host",
                "d.xfeng.cc",
            ],
            "同一 authority 不重复，顺序是 host → public-url → 其余白名单"
        );
    }

    /// 界面保存路径给的配置只含字面量（不带派生白名单），公网 authority
    /// 也必须在命令行里出现，否则浏览器带公网 Host 打进来会被拒。
    #[test]
    fn public_url_is_trusted_even_without_derived_entry() {
        let remote = Remote {
            port: Some(3280),
            public_url: Some("https://d.xfeng.cc".into()),
            trusted_hosts: vec![],
        };
        let args = remote_args(3280, Some("127.0.0.1"), &remote);
        assert_eq!(
            args,
            vec![
                "--host",
                "127.0.0.1",
                "--public-url",
                "https://d.xfeng.cc",
                "--trusted-host",
                "d.xfeng.cc",
            ]
        );
    }
}
