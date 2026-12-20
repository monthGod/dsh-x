//! 原子写：同目录 `.tmp` + `rename`，权限位显式给。
//!
//! 为什么不用 `fs::write`：`url.txt` / `dsh.pid` / 单实例 pid 会被
//! 「菜单读取」「下一个进程启动」并发读到。`fs::write` 不是原子的，
//! 读到半个文件时链接就少一截、pid 就解析失败；进程正好在写时被
//! SIGKILL 还会留下一个空文件。同目录 `rename` 在同一文件系统上才是
//! 原子的：读的人要么看到旧的完整内容，要么看到新的完整内容。

use std::path::{Path, PathBuf};

/// 原子写入 `path`：`<path>.tmp` → `rename`。
///
/// `mode` 给 `Some(0o600)` 时先改临时文件权限再 rename，文件从出现那一刻
/// 就是对的权限（`url.txt` 里有 token，不该让同机其他用户读到）。
/// 失败只打印一行日志、不动原文件——这些都不是关键路径。
pub fn atomic_write(path: &Path, bytes: &[u8], mode: Option<u32>) {
    let Some(dir) = path.parent() else {
        eprintln!("[DSH X] atomic_write: 没有父目录 {}", path.display());
        return;
    };
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("[DSH X] atomic_write: 建目录失败 {}: {e}", dir.display());
        return;
    }
    // 同目录的兄弟文件：url.txt → url.txt.tmp
    let mut tmp_os = path.as_os_str().to_owned();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);

    if let Err(e) = std::fs::write(&tmp, bytes) {
        eprintln!("[DSH X] atomic_write: 写临时文件失败 {}: {e}", tmp.display());
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        eprintln!("[DSH X] atomic_write: rename 失败 {}: {e}", path.display());
        let _ = std::fs::remove_file(&tmp);
    }
}
