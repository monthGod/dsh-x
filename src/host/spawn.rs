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
pub fn spawn_dsh(bin: &PathBuf, port: u16, host: Option<&str>) -> std::io::Result<Child> {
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
