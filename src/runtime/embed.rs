//! 内置插件：让 .app 自带 dsh-deepseek-chat，不依赖用户先 `dsh plugin install`。
//!
//! 只在**兜底**时出手：profile 里已经装过同名 bundle 就一个字节都不动。
//! 这一点很重要——Cordis 允许同一个 id 出现两次，重复加载会得到两个插件实例。
//!
//! 为什么不用 `--patch` 指向包内目录：patch 里 `name: ./dsh-deepseek-chat` 会被
//! 解析成 `file:///…/dsh-deepseek-chat`，而 ESM 不支持目录导入
//! （`ERR_UNSUPPORTED_DIR_IMPORT`）。走 profile 安装才能保留 bundle 语义
//! （`dsh.bundle.patch` 宿主半 + `dsh.client` 客户端半两处都要生效）。

use std::path::{Path, PathBuf};

/// app 包内的内置插件目录：`Contents/Resources/embed/dsh-deepseek-chat`
pub fn embed_dir() -> Option<PathBuf> {
    // 自检用：直接指到源码树里的插件目录（测试时不必先打包）
    if let Some(d) = std::env::var_os("DSH_X_EMBED_DIR") {
        let dir = PathBuf::from(d);
        if dir.join("package.json").is_file() {
            return Some(dir);
        }
    }
    let exe = std::env::current_exe().ok()?;
    // …/DSH X.app/Contents/MacOS/DSH X → …/DSH X.app/Contents/Resources/embed
    let contents = exe.parent()?.parent()?;
    let dir = contents.join("Resources/embed/dsh-deepseek-chat");
    if dir.join("package.json").is_file() {
        Some(dir)
    } else {
        None
    }
}

/// `$DSH_HOME` → 默认 `~/.dsh`
fn dsh_home() -> PathBuf {
    if let Some(h) = std::env::var_os("DSH_HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join(".dsh")
}

/// profile 里是否已经装了这个 bundle（看 node_modules 里的实体）
pub fn installed(profile_dir: &Path) -> bool {
    profile_dir
        .join("node_modules/dsh-deepseek-chat/package.json")
        .is_file()
}

/// 确保 profile 里有内置插件。返回 `true` 表示这次真的装进去了。
///
/// 不调 pnpm：直接落盘到 node_modules。插件自带的 `node_modules/zod`
/// 一起搬过去，Node 从插件目录往上找就能命中，不需要 profile 顶层有 zod。
pub fn ensure_plugin(profile_dir: &Path) -> Result<bool, String> {
    if installed(profile_dir) {
        return Ok(false);
    }
    let Some(src) = embed_dir() else {
        return Err("app 包里没有内置插件".into());
    };

    let dest = profile_dir.join("node_modules/dsh-deepseek-chat");
    if dest.exists() {
        // 半截残留（没 package.json）：清掉重来
        std::fs::remove_dir_all(&dest).map_err(|e| format!("清理残留 {}: {e}", dest.display()))?;
    }
    copy_tree(&src, &dest).map_err(|e| format!("拷贝插件 {}: {e}", src.display()))?;

    // 光有文件不会加载：还要进 profile 的 bundles 列表
    if let Err(e) = register_bundle(profile_dir) {
        // 注册失败就把刚拷的目录撤掉，避免留下"装了但没启用"的迷惑状态
        let _ = std::fs::remove_dir_all(&dest);
        return Err(e);
    }
    Ok(true)
}

/// 把 `dsh-deepseek-chat` 写进 profile package.json 的 dependencies + bundles。
fn register_bundle(profile_dir: &Path) -> Result<(), String> {
    let path = profile_dir.join("package.json");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("读 {}: {e}", path.display()))?;
    let mut root: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("解析 {}: {e}", path.display()))?;

    let version = bundle_version();
    let Some(obj) = root.as_object_mut() else {
        return Err("package.json 不是对象".into());
    };

    // dependencies
    let deps = obj
        .entry("dependencies")
        .or_insert_with(|| serde_json::json!({}));
    if let Some(deps) = deps.as_object_mut() {
        deps.entry("dsh-deepseek-chat")
            .or_insert_with(|| serde_json::Value::String(version.clone()));
    }

    // dsh.profile.bundles
    let dsh = obj.entry("dsh").or_insert_with(|| serde_json::json!({}));
    let profile = dsh
        .as_object_mut()
        .ok_or("dsh 不是对象")?
        .entry("profile")
        .or_insert_with(|| serde_json::json!({}));
    let bundles = profile
        .as_object_mut()
        .ok_or("dsh.profile 不是对象")?
        .entry("bundles")
        .or_insert_with(|| serde_json::json!([]));
    let Some(arr) = bundles.as_array_mut() else {
        return Err("bundles 不是数组".into());
    };
    if !arr.iter().any(|v| v.as_str() == Some("dsh-deepseek-chat")) {
        arr.push(serde_json::Value::String("dsh-deepseek-chat".into()));
    }

    let out = serde_json::to_string_pretty(&root).map_err(|e| format!("序列化: {e}"))?;
    // 先写临时文件再改名：中途被打断也不会留下半个 package.json
    let tmp = path.with_extension("json.dshx-tmp");
    std::fs::write(&tmp, out + "\n").map_err(|e| format!("写 {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("替换 {}: {e}", path.display()))?;
    Ok(())
}

/// 内置插件的版本号，用来自证"这是 App 带的那份"
fn bundle_version() -> String {
    embed_dir()
        .and_then(|d| std::fs::read_to_string(d.join("package.json")).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("version").and_then(|s| s.as_str()).map(String::from))
        .unwrap_or_else(|| "0.0.0".into())
}

/// 递归拷贝（保留权限位；跳过符号链接目标，只搬实体）
fn copy_tree(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_tree(&from, &to)?;
        } else if ft.is_file() {
            std::fs::copy(&from, &to)?;
        }
        // 符号链接不跟：内置包里没有，跟出去反而可能拷到 node_modules 深处
    }
    Ok(())
}

/// 自检：`DSH_X_EMBED_TEST=<profile 目录>` 时只跑安装逻辑，打印结果后返回退出码。
/// 不启动窗口、不拉 dsh，专门用来验证"装进 profile"这条路径。
pub fn run_self_test(target: &str) -> ! {
    let dir = PathBuf::from(target);
    let embed = embed_dir();
    println!("[embed-test] embed dir = {embed:?}");
    println!("[embed-test] profile   = {}", dir.display());
    println!("[embed-test] 已安装?   = {}", installed(&dir));
    match ensure_plugin(&dir) {
        Ok(true) => println!("[embed-test] 结果: 本次已安装"),
        Ok(false) => println!("[embed-test] 结果: 已存在，跳过"),
        Err(e) => {
            println!("[embed-test] 结果: 失败 {e}");
            std::process::exit(1);
        }
    }
    println!("[embed-test] 现在已安装? = {}", installed(&dir));
    std::process::exit(0);
}

/// 启动时调用：装完 / 已装 / 失败都只打一行日志，绝不挡住启动。
/// 返回给 `supervisor` 用的 profile 名（当前固定 web）。
pub fn prepare(profile: &str) -> Option<String> {
    if embed_dir().is_none() {
        return None;
    }
    let dir = dsh_home().join("profiles").join(profile);
    if !dir.is_dir() {
        return Some(format!("profile 目录不存在，跳过内置插件: {}", dir.display()));
    }
    match ensure_plugin(&dir) {
        Ok(true) => Some(format!("已把内置插件装进 {}", dir.display())),
        Ok(false) => None,
        Err(e) => Some(format!("内置插件安装失败（不影响启动）: {e}")),
    }
}
