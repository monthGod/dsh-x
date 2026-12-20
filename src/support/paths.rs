//! 应用自己的路径：数据目录、日志目录、以及目录下的各个文件名。
//!
//! 全部集中在这里，别处不许再拼路径。

use std::path::{Path, PathBuf};

/// 数据目录名（产品名）
const DIR_NAME: &str = "DSH X";

/// 数据目录：`~/Library/Application Support/DSH X`。
///
/// 锁、pid、远程访问链接都在这儿。HOME 拿不到时退回相对路径（保持旧行为，
/// 此时写文件本来也不会成功）。
pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_default();
    data_dir_in(Path::new(&home))
}

/// `data_dir` 的纯函数部分：给定 home，拼出固定层级（便于单测）。
fn data_dir_in(home: &Path) -> PathBuf {
    home.join("Library/Application Support").join(DIR_NAME)
}

/// 数据目录下的具名路径。
pub fn support_dir(name: &str) -> PathBuf {
    data_dir().join(name)
}

/// 带 token 的远程访问链接（菜单「复制远程访问链接」读它）
pub fn url_txt() -> PathBuf {
    support_dir("url.txt")
}

/// 壳拉起的 dsh 的 pid（回收孤儿时只认这个 pid，不看命令行）
pub fn dsh_pid() -> PathBuf {
    support_dir("dsh.pid")
}

/// 壳拉起的 dsh 监听过的端口，与 `dsh_pid` 成对校验
pub fn dsh_port() -> PathBuf {
    support_dir("dsh.port")
}

/// 单实例锁
pub fn instance_lock() -> PathBuf {
    support_dir("instance.lock")
}

/// 单实例的 pid（后来者用它激活已有窗口）
pub fn instance_pid() -> PathBuf {
    support_dir("instance.pid")
}

/// 日志目录：`~/Library/Logs/DSH X`
pub fn log_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Logs/DSH X"))
}

/// 日志文件；从 Finder 启动时这是唯一的排查入口
pub fn log_file() -> Option<PathBuf> {
    Some(log_dir()?.join("DSH X.log"))
}

/// 轮转后的旧日志（只保留一份）
pub fn log_rotated() -> Option<PathBuf> {
    Some(log_dir()?.join("DSH X.log.1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_is_fixed_under_home() {
        let home = Path::new("/tmp/example-home");
        assert_eq!(
            data_dir_in(home),
            home.join("Library/Application Support").join("DSH X")
        );
        assert!(data_dir_in(home).ends_with("Application Support/DSH X"));
    }
}
