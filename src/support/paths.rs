//! 应用自己的路径：数据目录、日志目录、以及目录下的各个文件名。
//!
//! 全部集中在这里。这些路径以前散在 config/auth/port/main/devtools 五处，
//! 每加一个文件就多一处硬编码，改目录名时必然漏掉一处。

use std::path::{Path, PathBuf};

/// 数据目录名（产品名）。旧名 `dsh-x` 只出现在下面的一次性迁移里。
const DIR_NAME: &str = "DSH X";
/// 旧目录名：历史遗留，仅供 `migrate_legacy_data_dir` 使用。新代码不许再引用。
const LEGACY_DIR_NAME: &str = "dsh-x";

/// 数据目录：`~/Library/Application Support/DSH X`。
///
/// 锁、pid、远程访问链接都在这儿。HOME 拿不到时退回相对路径（保持旧行为，
/// 此时写文件本来也不会成功）。
pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home)
        .join("Library/Application Support")
        .join(DIR_NAME)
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

/// 一次性迁移：`Application Support/dsh-x` → `Application Support/DSH X`。
///
/// 只在「新目录不存在、旧目录存在」时动手：`rename` 是原子的；跨卷
/// （EXDEV）等失败则退化为递归复制，复制成功后再删旧目录。
/// 必须在日志接管之后、任何 `data_dir()` 读写之前调用一次（`main` 里已保证）。
pub fn migrate_legacy_data_dir() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let base = PathBuf::from(home).join("Library/Application Support");
    let old = base.join(LEGACY_DIR_NAME);
    let new = base.join(DIR_NAME);
    if new.exists() || !old.exists() {
        return;
    }
    if std::fs::rename(&old, &new).is_ok() {
        eprintln!(
            "[DSH X] 数据目录已迁移：{} -> {}",
            old.display(),
            new.display()
        );
        return;
    }
    match copy_tree(&old, &new) {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&old);
            eprintln!(
                "[DSH X] 数据目录已复制迁移（跨卷）：{} -> {}",
                old.display(),
                new.display()
            );
        }
        Err(e) => eprintln!(
            "[DSH X] 数据目录迁移失败 {} -> {}: {e}（旧目录保持原样，新目录会重新创建）",
            old.display(),
            new.display()
        ),
    }
}

/// 递归复制（迁移的跨卷兜底）。软链按软链复制，不跟随。
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_tree(&src, &dst)?;
        } else if ty.is_symlink() {
            let target = std::fs::read_link(&src)?;
            std::os::unix::fs::symlink(target, &dst)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}
