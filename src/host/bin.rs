//! 找 dsh 可执行文件：显式指定 → PATH → 常见安装位置 → 登录 shell。
//!
//! 对应参考实现的 resolve-dsh.js。

use std::path::PathBuf;

/// 显式指定的 dsh 可执行文件。
///
/// 先认 `DSH_X_BIN`，再认旧名 `DSH_BIN`（0.5 之前文档里写的是后者，
/// 已经设了旧名的用户不该在升级后突然「找不到 dsh」）。
pub fn explicit_bin() -> Option<String> {
    ["DSH_X_BIN", "DSH_BIN"]
        .iter()
        .find_map(|k| crate::support::env::opt(k))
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
