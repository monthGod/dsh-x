//! 把壳自带的页内桥插件挂进**这一次** dsh 启动。
//!
//! 不改用户的 profile、不碰 bundles 列表：每次拉起 dsh 前写一份只含
//! `insert:` 的补丁覆盖层，用 `dsh --patch <yml>` 把插件挂进本次插件树。
//! `--patch` 只影响这个进程，dsh 退出后什么也不留下；`--profile web`
//! 与 `embed` 装内置插件时用的 profile 名一致。
//!
//! 两个必须守住的点（都是踩过的）：
//! - patch 里的 `name` 必须是**文件**：目录会被规范成 `file:///…/dir` 后直接
//!   import，而 ESM 不支持目录导入（ERR_UNSUPPORTED_DIR_IMPORT）。
//! - 客户端半能不能被服务，取决于 dsh 从 `name` 往上找到的 package.json
//!   （`dsh.client.platform` + `exports["./client"]`），所以目录结构必须完整。

use std::path::{Path, PathBuf};

use crate::support::paths;

/// 插件目录名列表（源码树 `plugins/<名字>`，App 包 `Resources/embed/<名字>`）。
///
/// 每个都是独立的包：拖拽桥（添加工作区）、消息提醒（会话状态 → 壳）、
/// CUA 预览（会话事件流 → 浮窗）。
/// 按顺序插进补丁，互不依赖；缺哪个就跳过哪个，不拖累别的。
const PLUGIN_DIRS: &[&str] = &["dshx-workspace-drop", "dshx-notify", "cua-preview"];
/// 宿主半入口；客户端半由它所在包的 `exports["./client"]` 决定
const ENTRY: &str = "index.js";
/// 覆盖层文件名（放数据目录，随时可覆盖重写）
const PATCH_NAME: &str = "boot.patch.yml";

/// 找某个插件目录：环境变量覆盖 → App 包内置 → 源码树（`cargo run`）。
fn find_plugin(name: &str) -> Option<PathBuf> {
    let candidate = |p: PathBuf| {
        let ok = p.join("package.json").is_file() && p.join(ENTRY).is_file();
        ok.then_some(p)
    };

    // 环境变量只在单插件时代有意义，保持对拖拽桥的兼容；新插件不吃它
    if name == PLUGIN_DIRS[0] {
        if let Some(d) = std::env::var_os("DSH_X_DROP_PLUGIN_DIR") {
            if !d.is_empty() {
                return candidate(PathBuf::from(d));
            }
        }
    }

    // …/DSH X.app/Contents/MacOS/dshx → …/DSH X.app/Contents/Resources/embed/<名>
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe
            .parent()
            .and_then(Path::parent)
            .map(|c| c.join("Resources/embed").join(name))
        {
            if let Some(hit) = candidate(dir) {
                return Some(hit);
            }
        }
    }

    // 源码树：cargo 编译期就把绝对路径写进来，dev 下总能命中
    candidate(Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins").join(name))
}

/// 找到的插件目录（按 `PLUGIN_DIRS` 顺序，缺的跳过）。
pub fn plugin_dirs() -> Vec<PathBuf> {
    PLUGIN_DIRS.iter().filter_map(|name| find_plugin(name)).collect()
}

/// 写覆盖层，返回它的路径；插件一个都不在或写不出来返回 `None`（退回原生启动）。
pub fn patch_file() -> Option<PathBuf> {
    let dirs = plugin_dirs();
    if dirs.is_empty() {
        return None;
    }

    let yml = patch_yaml(&dirs);

    let path = paths::support_dir(PATCH_NAME);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(&path, yml) {
        eprintln!("[DSH X] 写页内桥覆盖层失败 {}: {e}", path.display());
        return None;
    }
    Some(path)
}

/// 当前这台机器上会生成的覆盖层正文（自检 `DSH_X_BRIDGE_TEST` 用）。
pub fn patch_text() -> String {
    patch_yaml(&plugin_dirs())
}

/// 覆盖层正文：每个插件一条 `id` + `file://` 入口，顺序即 `PLUGIN_DIRS`。
fn patch_yaml(dirs: &[PathBuf]) -> String {
    let mut yml = String::from(
        "# 由 DSH X 生成：把壳自带的页内桥挂进本次 dsh 启动（--patch 只对这次进程生效）。\n\
         # 别手改：每次拉起 dsh 都会覆盖。\n\
         - insert:\n",
    );
    for dir in dirs {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let url = file_url(&dir.join(ENTRY));
        yml.push_str(&format!("    - id: {name}\n      name: '{url}'\n"));
    }
    yml
}

/// 拉起 dsh 的前置参数；插件不可用时返回空表（行为与改造前完全一致）。
pub fn launcher_args() -> Vec<String> {
    match patch_file() {
        Some(patch) => vec![
            "--profile".into(),
            "web".into(),
            "--patch".into(),
            patch.to_string_lossy().into_owned(),
        ],
        None => Vec::new(),
    }
}

/// `file://` URL，逐字节百分号编码：路径里的空格/中文/YAML 敏感字符都安全。
fn file_url(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_' | b'~' | b'+');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{file_url, patch_yaml, ENTRY, PLUGIN_DIRS};
    use std::path::{Path, PathBuf};

    #[test]
    fn file_url_encodes_spaces_and_unicode() {
        assert_eq!(
            file_url(Path::new("/Users/a b/DSH X/中文/index.js")),
            "file:///Users/a%20b/DSH%20X/%E4%B8%AD%E6%96%87/index.js"
        );
        assert_eq!(file_url(Path::new("/a/b.js")), "file:///a/b.js");
    }

    #[test]
    fn patch_lists_every_plugin_in_order() {
        // 三个页内桥都要挂上，顺序就是 PLUGIN_DIRS 的顺序（后插的覆盖前面的同名服务）。
        let dirs: Vec<PathBuf> = PLUGIN_DIRS
            .iter()
            .map(|name| PathBuf::from(format!("/App/Contents/Resources/embed/{name}")))
            .collect();
        let yml = patch_yaml(&dirs);
        assert!(yml.starts_with("# 由 DSH X 生成"), "开头是给人看的那段说明");
        assert!(yml.contains("- insert:"), "要插进插入列表");
        let mut at = 0;
        for name in PLUGIN_DIRS {
            let needle = format!("    - id: {name}\n      name: 'file:///App/Contents/Resources/embed/{name}/{ENTRY}'\n");
            let found = yml[at..].find(&needle).expect("缺插件或缺入口行");
            at += found + needle.len();
        }
        assert_eq!(yml.matches("    - id: ").count(), PLUGIN_DIRS.len());
    }
}
