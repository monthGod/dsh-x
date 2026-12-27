//! 内置插件：让 .app 自带若干 bundle，不依赖用户先 `dsh plugin install`。
//!
//! 现在带两个：
//! - `dsh-deepseek-chat`：fork 的聊天页插件，装了就影响界面。
//! - `dshx-auth-gate`：账号密码门。装进去**不等于**启用——没有账号时它自己
//!   直通（见插件 README），所以不会把用户锁在自己的窗口外面。
//!
//! 包里的这份是**权威副本**（fork）。判断"要不要动手"靠内容指纹，不靠版本号：
//! 插件的版本线还被它自己的 check-compatibility 约束着，不能随手 bump，所以
//! 每次 fork 重新构建后指纹都会变，profile 里的旧副本据此被替换。
//!
//! 两条边界必须守住：
//! - Cordis 允许同一个 id 出现两次，重复加载会得到两个插件实例，所以同一份内容
//!   绝不能重复安装（指纹相同就一个字节都不动）。
//! - 用户自己 `dsh plugin install` 过**更新**的版本时不动手，不把别人的升级降级。
//!
//! 为什么不用 `--patch` 指向包内目录：patch 里 `name: ./dsh-deepseek-chat` 会被
//! 解析成 `file:///…/dsh-deepseek-chat`，而 ESM 不支持目录导入
//! （`ERR_UNSUPPORTED_DIR_IMPORT`）。走 profile 安装才能保留 bundle 语义
//! （`dsh.bundle.patch` 宿主半 + `dsh.client` 客户端半两处都要生效）。
//!
//! 落在 profile 里的形态（0.5.4 起）：
//!
//! ```text
//! <profile>/dshx-embed/<name>/          ← 真身（我们放的副本 + 指纹标记）
//! <profile>/node_modules/<name> -> ../dshx-embed/<name>
//! <profile>/package.json  dependencies: { "<name>": "link:./dshx-embed/<name>" }
//! ```
//!
//! 为什么要这一层链接，而不是像 0.5.0–0.5.2 那样直接落在 `node_modules/<name>`：
//!
//! - 只要 `dependencies` 里有这个键，pnpm 就认为它归自己管。写成
//!   `link:./node_modules/<name>`（指向自己）会让 pnpm 在 `linkDirectDepsOfProject`
//!   阶段把目录移进 `node_modules/.ignored` 并删掉 → dsh 报
//!   `cannot resolve profile bundle`。
//! - 于是 0.5.3 干脆不写 `dependencies` 条目，目录是保住了，但插件管理界面的
//!   `installed` 标记**只**看 `dependencies` 的键（`dsh-plugin-manager` 的
//!   `readBundles`：`const installed = dependencies.includes(name)`），于是这一行
//!   从「插件」界面消失。
//! - `link:` 指向 `node_modules` 以外的真实目录时是正常写法，pnpm 只建一条符号
//!   链接，`add` / `remove` / `install` / `--frozen-lockfile` 全都保留它。
//!
//! 边界：链接被外部删掉时 `pnpm install` 不会重建（它认为「已经 up to date」），
//! 所以每次启动都由这里自己补链接——`ensure_plugin` 本来就每次启动都跑。

use std::path::{Path, PathBuf};

/// 随 App 分发的内置 bundle（包内 `Resources/embed/<名>`，源码树 `plugins/<名>`）
pub const BUNDLES: &[&str] = &["dsh-deepseek-chat", "dshx-auth-gate"];

/// 标记文件：只有 App 装进去的副本才有，用来认出"这份是我们放的"。
const MARKER: &str = ".dshx-embed.json";

/// profile 内自留的插件目录（在 `node_modules` 之外，pnpm 不接管它）。
const PAYLOAD_DIR: &str = "dshx-embed";

/// app 包内的内置插件目录：`Contents/Resources/embed/dsh-deepseek-chat`
pub fn embed_dir(name: &str) -> Option<PathBuf> {
    // 自检用：直接指到源码树里的插件目录（测试时不必先打包）
    if name == BUNDLES[0] {
        if let Some(d) = std::env::var_os("DSH_X_EMBED_DIR") {
            let dir = PathBuf::from(d);
            if dir.join("package.json").is_file() {
                return Some(dir);
            }
        }
    }
    // …/DSH X.app/Contents/MacOS/DSH X → …/DSH X.app/Contents/Resources/embed
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe
            .parent()
            .and_then(Path::parent)
            .map(|c| c.join("Resources/embed").join(name))
        {
            if dir.join("package.json").is_file() {
                return Some(dir);
            }
        }
    }
    // 源码树（`cargo run`）：没有打包也能装，省得每次手动拷
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join(name);
    src.join("package.json").is_file().then_some(src)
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
pub fn installed(profile_dir: &Path, name: &str) -> bool {
    profile_dir
        .join("node_modules")
        .join(name)
        .join("package.json")
        .is_file()
}

/// 内置插件的真身目录：`<profile>/dshx-embed/<name>`（在 `node_modules` 之外）。
fn payload_dir(profile_dir: &Path, name: &str) -> PathBuf {
    profile_dir.join(PAYLOAD_DIR).join(name)
}

/// `node_modules/<name>` 该指向的位置（相对链接，profile 整个搬走也不坏）。
fn link_target(name: &str) -> PathBuf {
    Path::new("..").join(PAYLOAD_DIR).join(name)
}

/// 写进 `dependencies` 的值。
fn link_spec(name: &str) -> String {
    format!("link:./{PAYLOAD_DIR}/{name}")
}

/// 这个 bundle 是不是用我们自己的「真身 + 链接」布局。
///
/// 只有当 `dependencies` 里**没有**这个键、或者写的是我们自己的写法时才用这套
/// 布局。用户自己 `dsh plugin add <name>@<版本>` 装出来的（版本号 / registry
/// 写法）交给 pnpm 管：那时改写成 `link:` 等于把用户的安装悄悄换成我们的副本。
fn use_payload_layout(profile_dir: &Path, name: &str) -> bool {
    let spec = std::fs::read_to_string(profile_dir.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v.get("dependencies")
                .and_then(|d| d.get(name))
                .and_then(|s| s.as_str())
                .map(String::from)
        });
    match spec {
        None => true,
        Some(spec) => is_self_link(&spec, name) || spec.trim() == link_spec(name),
    }
}

/// 确保 profile 里有内置插件。返回 `true` 表示这次真的装进去了。
///
/// 不调 pnpm：自己落盘 + 自己建链接。插件自带的 `node_modules/zod`
/// 一起搬过去，Node 从插件目录往上找就能命中，不需要 profile 顶层有 zod。
pub fn ensure_plugin(profile_dir: &Path, name: &str) -> Result<bool, String> {
    let Some(src) = embed_dir(name) else {
        return Err(format!("app 包里没有内置插件 {name}"));
    };

    // 先把 profile 里那份自指 link 修掉：内容没变时下面会直接 return，
    // 但 package.json 里的毒条目必须清掉，否则下次 pnpm 又会删掉整个目录。
    repair_manifest(profile_dir, name);
    // 同理，`node_modules/.modules.yaml` 里残留的 hoistedLocations 条目会让
    // pnpm 下次认为"这个位置该放别的包"，把整个 node_modules 重建一遍，
    // 我们落盘的实体目录就跟着没了。
    repair_hoisted_locations(profile_dir, name);

    let managed = use_payload_layout(profile_dir, name);
    let dest = if managed {
        let dest = payload_dir(profile_dir, name);
        // 0.5.3 及以前把实体直接放在 node_modules 里，这里顺手接管过来
        adopt_legacy_install(profile_dir, name, &dest)?;
        dest
    } else {
        profile_dir.join("node_modules").join(name)
    };

    let mut install = !dest.join("package.json").is_file();
    if !install {
        let want = fingerprint(&src).ok_or("算不出内置插件指纹")?;
        match read_marker(&dest).as_deref() {
            // 同一份内容：不重复装（重复加载会得到两个插件实例）
            Some(have) if have == want => {}
            // 我们自己之前放的旧副本：换成包里这份
            Some(_) => {
                eprintln!("[DSH X] 内置插件: profile 里是旧副本，替换为包内版本");
                install = true;
            }
            // 外部安装的（dsh plugin install）：只有不比包里新才接管
            None => {
                let have = read_version(&dest);
                let want_v = read_version(&src);
                if version_gt(&have, &want_v) {
                    eprintln!(
                        "[DSH X] 内置插件: profile 里已装 {have}（比包内的 {want_v} 新），保留用户版本"
                    );
                } else {
                    eprintln!("[DSH X] 内置插件: 用包内 {want_v} 取代 profile 里的 {have}");
                    install = true;
                }
            }
        }
    }

    if install {
        install_copy(&src, &dest)?;
    }

    if managed {
        ensure_link(profile_dir, name)?;
    }

    // 光有文件不会加载：还要进 profile 的 bundles 列表
    if let Err(e) = register_bundle(profile_dir, name, managed) {
        return Err(e);
    }
    Ok(install)
}

/// `spec` 是不是「指向 `node_modules/<name>` 自己」的写法。
///
/// 这种写法（`link:./node_modules/<name>` 等）等于让 pnpm 把一个目录链接到
/// 它自己的位置：pnpm 在 `linkDirectDepsOfProject` 阶段判定「目标不该在这儿」，
/// 于是把实体移进 `node_modules/.ignored` 并删掉，dsh 随即报
/// `cannot resolve profile bundle "<name>"`。
fn is_self_link(spec: &str, name: &str) -> bool {
    let spec = spec.trim();
    let self_link = format!("./node_modules/{name}");
    let variants = [
        format!("link:{self_link}"),
        self_link.clone(),
        format!("file:{self_link}"),
    ];
    variants.iter().any(|v| v == spec)
}

/// 把 profile `package.json` 里指向自己的 link 条目删掉。返回 `true` 表示改过。
///
/// 用户自己 `dsh plugin add <name>@<版本>` 装出来的（版本号 / registry 写法）
/// 不动：那是真的依赖，pnpm 该管。
pub fn repair_manifest(profile_dir: &Path, name: &str) -> bool {
    let path = profile_dir.join("package.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Ok(mut root) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let Some(deps) = root
        .as_object_mut()
        .and_then(|o| o.get_mut("dependencies"))
        .and_then(|d| d.as_object_mut())
    else {
        return false;
    };
    let poisoned = deps
        .get(name)
        .and_then(|v| v.as_str())
        .is_some_and(|spec| is_self_link(spec, name));
    if !poisoned {
        return false;
    }
    deps.remove(name);
    let out = match serde_json::to_string_pretty(&root) {
        Ok(out) => out,
        Err(_) => return false,
    };
    let tmp = path.with_extension("json.dshx-tmp");
    if std::fs::write(&tmp, out + "\n").is_err() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// 清掉 `node_modules/.modules.yaml` 里指向本插件目录的 `hoistedLocations` 条目。
///
/// 这个文件（名字叫 yaml，pnpm 11 实际写的是 JSON）记录了「哪个已解析的包被放在
/// 哪个位置」。我们绕过 pnpm 直接落盘的目录从来没被记进去，一旦里面残留了
/// `"<name>@<旧版本>": ["node_modules/<name>"]`，pnpm 下次就会判定这段记录过期并
/// **重建整个 node_modules**（日志 `Recreating …/node_modules`），我们放的目录
/// 随之消失，dsh 启动即报 `cannot resolve profile bundle`。返回 `true` 表示改过。
pub fn repair_hoisted_locations(profile_dir: &Path, name: &str) -> bool {
    let path = profile_dir.join("node_modules").join(".modules.yaml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    // 只处理 JSON 形态：解析不了就说明不是我们认识的布局，宁可不动
    let Ok(mut root) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let Some(held) = root
        .as_object_mut()
        .and_then(|o| o.get_mut("hoistedLocations"))
        .and_then(|h| h.as_object_mut())
    else {
        return false;
    };
    let prefix = format!("{name}@");
    let stale: Vec<String> = held
        .iter()
        .filter(|(key, value)| {
            if !key.starts_with(&prefix) {
                return false;
            }
            // 只清指向我们这份目录的；同名包在别处（如 .pnpm 里的真依赖）不动
            value.as_array().is_some_and(|list| {
                list.iter()
                    .any(|entry| entry.as_str() == Some(&format!("node_modules/{name}")))
            })
        })
        .map(|(key, _)| key.clone())
        .collect();
    if stale.is_empty() {
        return false;
    }
    for key in &stale {
        held.remove(key);
    }
    let out = match serde_json::to_string_pretty(&root) {
        Ok(out) => out,
        Err(_) => return false,
    };
    let tmp = path.with_extension("yaml.dshx-tmp");
    if std::fs::write(&tmp, out + "\n").is_err() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// 标记文件里的指纹（`None` 表示不是 App 装的）。
fn read_marker(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(MARKER)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("fingerprint")?.as_str().map(String::from)
}

/// `package.json` 的 version，读不到就当 0.0.0。
fn read_version(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("version").and_then(|s| s.as_str()).map(String::from))
        .unwrap_or_else(|| "0.0.0".into())
}

/// `a` 是否严格新于 `b`。只比数字段（忽略 `-rc.1` 之类后缀）：够用且不引依赖。
fn version_gt(a: &str, b: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.split(|c: char| !c.is_ascii_digit())
            .map_while(|s| s.parse::<u64>().ok())
            .collect()
    }
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let (x, y) = (
            pa.get(i).copied().unwrap_or(0),
            pb.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// 内置插件的内容指纹：**整个包**（除 `node_modules`）的路径 + 字节。
///
/// 用内容而不是版本号，是因为插件的版本线受它自己的 check-compatibility 约束，
/// fork 改动不能随手 bump。重新构建后指纹变化，profile 里的旧副本因此被替换。
///
/// 早先只哈希 `package.json`、`cordis.patch.yml`、`lib/index.js`、`lib/client.js`
/// 四个文件：门插件新增的 `lib/remote.js`（移动端注入）和 `lib/vendor/mobile.js`
/// 因此不进指纹，升级后 profile 永远是旧副本，改动在真机上根本不生效。所以
/// 现在递归走整棵树；`node_modules` 是安装时拷过去的依赖、`bin` 里的脚本可执行
/// 位也不影响加载，跳过它们让每次启动只读几百 KB。
fn fingerprint(dir: &Path) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let manifest = std::fs::read(dir.join("package.json")).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    manifest.hash(&mut hasher);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_files(dir, dir, &mut files);
    // 目录遍历顺序由文件系统决定，排序后才与平台无关。
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, bytes) in files {
        rel.hash(&mut hasher);
        bytes.hash(&mut hasher);
    }
    Some(format!("{:016x}", hasher.finish()))
}

/// 收集 `root` 下会被加载的文件（相对路径 + 字节），跳过依赖与安装标记。
/// @param root - 插件包根目录。
/// @param at - 当前遍历目录。
/// @param out - 累计结果。
fn collect_files(root: &Path, at: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(at) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches!(name.as_str(), "node_modules" | ".git" | ".dshx-embed.json") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_files(root, &path, out);
        } else if meta.is_file() {
            if let (Ok(rel), Ok(bytes)) = (path.strip_prefix(root), std::fs::read(&path)) {
                out.push((rel.to_string_lossy().replace('\\', "/"), bytes));
            }
        }
    }
}

/// 把 0.5.3 及以前直接放在 `node_modules/<name>` 的实体接管成真身目录。
///
/// 换布局只做一次：`node_modules/<name>` 是实体目录（不是链接）且真身目录还
/// 不存在时，把实体整体搬到 `<profile>/dshx-embed/<name>`。搬完 `node_modules`
/// 里那个位置就空了，后面 `ensure_link` 会补上符号链接。
fn adopt_legacy_install(profile_dir: &Path, name: &str, dest: &Path) -> Result<(), String> {
    let legacy = profile_dir.join("node_modules").join(name);
    // 符号链接说明已经是新布局（或别人的安装），不动
    if std::fs::symlink_metadata(&legacy).is_err() {
        return Ok(());
    }
    if std::fs::symlink_metadata(&legacy)
        .map(|m| !m.is_dir())
        .unwrap_or(true)
    {
        // 是链接或别的什么：不归我们搬
        return Ok(());
    }
    if dest.join("package.json").is_file() {
        // 真身已经在（上次搬到一半失败？），实体目录只是多余的一份
        let _ = std::fs::remove_dir_all(&legacy);
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("建 {}: {e}", parent.display()))?;
    }
    match std::fs::rename(&legacy, dest) {
        Ok(()) => {
            eprintln!("[DSH X] 内置插件: 把 {name} 搬到 {PAYLOAD_DIR}/ 并改走符号链接");
            Ok(())
        }
        // 跨设备等搬不动的情况：退回"拷一份再删"
        Err(_) => {
            let staging = dest.with_file_name(format!(".{name}.dshx-adopt"));
            let _ = std::fs::remove_dir_all(&staging);
            copy_tree(&legacy, &staging)
                .map_err(|e| format!("接管旧副本 {}: {e}", legacy.display()))?;
            let _ = std::fs::remove_dir_all(dest);
            std::fs::rename(&staging, dest)
                .map_err(|e| format!("接管旧副本 {}: {e}", dest.display()))?;
            let _ = std::fs::remove_dir_all(&legacy);
            eprintln!("[DSH X] 内置插件: 把 {name} 搬到 {PAYLOAD_DIR}/ 并改走符号链接");
            Ok(())
        }
    }
}

/// 整份拷到暂存目录再整体换上去：中途失败不会留下"半个插件"。
fn install_copy(src: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest.parent().ok_or("目标目录没有父目录")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("建 {}: {e}", parent.display()))?;
    let staging = parent.join(format!(
        ".dshx-staging-{}",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)
            .map_err(|e| format!("清理暂存 {}: {e}", staging.display()))?;
    }
    copy_tree(src, &staging).map_err(|e| format!("拷贝插件 {}: {e}", src.display()))?;
    let stamp = fingerprint(src).ok_or("算不出内置插件指纹")?;
    let marker = serde_json::json!({ "fingerprint": stamp, "version": read_version(src) });
    std::fs::write(
        staging.join(MARKER),
        serde_json::to_string_pretty(&marker).unwrap_or_default() + "\n",
    )
    .map_err(|e| format!("写标记 {}: {e}", staging.display()))?;

    // 旧目录整体挪开再删，避免"删到一半"留下残缺副本
    let retired = parent.join(format!(
        ".dshx-retired-{}",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&retired);
    let had_old = dest.exists();
    if had_old {
        std::fs::rename(dest, &retired)
            .map_err(|e| format!("挪走旧副本 {}: {e}", dest.display()))?;
    }
    if let Err(e) = std::fs::rename(&staging, dest) {
        if had_old {
            let _ = std::fs::rename(&retired, dest);
        }
        return Err(format!("换上内置插件 {}: {e}", dest.display()));
    }
    let _ = std::fs::remove_dir_all(&retired);
    Ok(())
}

/// 让 `node_modules/<name>` 指向真身目录。
///
/// 链接被外部删掉时 `pnpm install` 不会重建（它认为「已经 up to date」），所以
/// 每次启动都补一次。已经不是我们这条链接（用户自己装的实体目录 / 别的目标）
/// 就不动。
fn ensure_link(profile_dir: &Path, name: &str) -> Result<(), String> {
    let link = profile_dir.join("node_modules").join(name);
    let want = link_target(name);
    if let Ok(meta) = std::fs::symlink_metadata(&link) {
        if meta.file_type().is_symlink() {
            if std::fs::read_link(&link).map(|p| p == want).unwrap_or(false) {
                return Ok(());
            }
            // 指向别处的链接：不是我们摆的，不猜
            return Ok(());
        }
        // 实体目录：上面 adopt_legacy_install 已经搬走了；还留着说明搬不动，
        // 那就让实体继续用，不硬改成链接
        return Ok(());
    }
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("建 {}: {e}", parent.display()))?;
    }
    std::os::unix::fs::symlink(&want, &link)
        .map_err(|e| format!("建链接 {}: {e}", link.display()))?;
    Ok(())
}

/// 把某个内置 bundle 写进 profile package.json 的 dependencies + bundles。
///
/// `managed` 为真时 dependencies 里写 `link:./dshx-embed/<name>`（我们自己维护
/// 的布局）；为假时保留用户自己的依赖写法，只登记 bundles。
fn register_bundle(profile_dir: &Path, name: &str, managed: bool) -> Result<(), String> {
    let path = profile_dir.join("package.json");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("读 {}: {e}", path.display()))?;
    let mut root: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("解析 {}: {e}", path.display()))?;

    let Some(obj) = root.as_object_mut() else {
        return Err("package.json 不是对象".into());
    };

    // dependencies：这个键决定插件管理界面的 `installed` 标记
    // （`dsh-plugin-manager` 的 `readBundles`：`const installed = dependencies.includes(name)`），
    // 所以**必须**有；但不能写自指 link。
    //
    // - 0.5.0–0.5.2 写的是 `link:./node_modules/<name>`（指向自己），pnpm 在
    //   `linkDirectDepsOfProject` 阶段把目录移进 `.ignored` 并删掉，dsh 随即报
    //   `cannot resolve profile bundle "<name>"`。
    // - 0.5.3 干脆不写这个键，目录是保住了，但「插件」界面里这一行消失。
    // - 现在写 `link:./dshx-embed/<name>`：指向 `node_modules` 之外的实体目录，
    //   pnpm 只建一条符号链接，`add` / `remove` / `install` 后都保留。
    let deps = obj
        .entry("dependencies")
        .or_insert_with(|| serde_json::json!({}));
    if let Some(deps) = deps.as_object_mut() {
        let current = deps.get(name).and_then(|v| v.as_str()).map(String::from);
        let ours = current
            .as_deref()
            .is_some_and(|spec| is_self_link(spec, name));
        if managed {
            // 自指 link 一律改写成新写法；用户自己的版本号写法不覆盖
            if current.is_none() || ours {
                deps.insert(name.to_string(), serde_json::Value::String(link_spec(name)));
            }
        } else if ours {
            deps.remove(name);
        }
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
    if !arr.iter().any(|v| v.as_str() == Some(name)) {
        arr.push(serde_json::Value::String(name.into()));
    }

    let out = serde_json::to_string_pretty(&root).map_err(|e| format!("序列化: {e}"))?;
    // 先写临时文件再改名：中途被打断也不会留下半个 package.json
    let tmp = path.with_extension("json.dshx-tmp");
    std::fs::write(&tmp, out + "\n").map_err(|e| format!("写 {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("替换 {}: {e}", path.display()))?;
    Ok(())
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
    let mut failed = false;
    for name in BUNDLES {
        let embed = embed_dir(name);
        println!("[embed-test] {name}: embed dir = {embed:?}");
        println!("[embed-test] {name}: 已安装? = {}", installed(&dir, name));
        match ensure_plugin(&dir, name) {
            Ok(true) => println!("[embed-test] {name}: 本次已安装"),
            Ok(false) => println!("[embed-test] {name}: 已存在，跳过"),
            Err(e) => {
                println!("[embed-test] {name}: 失败 {e}");
                failed = true;
            }
        }
        println!("[embed-test] {name}: 现在已安装? = {}", installed(&dir, name));
    }
    println!("[embed-test] profile = {}", dir.display());
    std::process::exit(if failed { 1 } else { 0 });
}

/// 启动时调用：装完 / 已装 / 失败都只打一行日志，不影响后续启动。
/// 注意首次安装是**主线程同步复制**（窗口已建、事件循环未转），复制期间会短暂
/// 阻塞；只发生在升级换插件版本那次。返回给 `supervisor` 用的 profile 名（当前固定 web）。
pub fn prepare(profile: &str) -> Option<String> {
    let dir = dsh_home().join("profiles").join(profile);
    if !dir.is_dir() {
        return Some(format!("profile 目录不存在，跳过内置插件: {}", dir.display()));
    }
    let mut notes: Vec<String> = Vec::new();
    for name in BUNDLES {
        if embed_dir(name).is_none() {
            continue;
        }
        match ensure_plugin(&dir, name) {
            Ok(true) => notes.push(format!("已把内置插件 {name} 装进 {}", dir.display())),
            Ok(false) => {}
            Err(e) => notes.push(format!("内置插件 {name} 安装失败（不影响启动）: {e}")),
        }
    }
    (!notes.is_empty()).then(|| notes.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dshx-embed-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_manifest(dir: &Path, text: &str) {
        std::fs::write(dir.join("package.json"), text).unwrap();
    }

    #[test]
    fn self_links_are_recognised_in_every_spelling() {
        assert!(is_self_link("link:./node_modules/foo", "foo"));
        assert!(is_self_link("./node_modules/foo", "foo"));
        assert!(is_self_link("file:./node_modules/foo", "foo"));
        assert!(is_self_link("  link:./node_modules/foo  ", "foo"));
        // 别的目录的 link 是健康写法，不能动
        assert!(!is_self_link("link:./local-plugins/foo", "foo"));
        // 指向 npm 上同名版本也留着（那是用户真装的依赖）
        assert!(!is_self_link("0.2.4", "foo"));
        assert!(!is_self_link("^0.2.4", "foo"));
        assert!(!is_self_link("link:./node_modules/bar", "foo"));
    }

    #[test]
    fn repair_drops_the_poisoned_entry_and_keeps_the_rest() {
        let dir = scratch("repair");
        write_manifest(
            &dir,
            r#"{
  "name": "web",
  "dependencies": {
    "dshx-auth-gate": "link:./node_modules/dshx-auth-gate",
    "other": "^1.2.3"
  },
  "dsh": { "profile": { "bundles": ["dshx-auth-gate"] } }
}"#,
        );
        assert!(repair_manifest(&dir, "dshx-auth-gate"), "毒条目应该被删掉");
        let text = std::fs::read_to_string(dir.join("package.json")).unwrap();
        let root: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(root["dependencies"].get("dshx-auth-gate").is_none());
        assert_eq!(root["dependencies"]["other"], "^1.2.3");
        // bundles 不该被动
        assert_eq!(root["dsh"]["profile"]["bundles"][0], "dshx-auth-gate");
        // 幂等：第二次没有可修的
        assert!(!repair_manifest(&dir, "dshx-auth-gate"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_leaves_a_real_dependency_alone() {
        let dir = scratch("leave");
        write_manifest(
            &dir,
            r#"{ "dependencies": { "dshx-auth-gate": "0.2.4" } }"#,
        );
        assert!(!repair_manifest(&dir, "dshx-auth-gate"));
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(root["dependencies"]["dshx-auth-gate"], "0.2.4");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_hoisted_locations_are_dropped() {
        let dir = scratch("hoisted");
        let nm = dir.join("node_modules");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(
            nm.join(".modules.yaml"),
            r#"{
  "nodeLinker": "hoisted",
  "hoistedLocations": {
    "dshx-auth-gate@0.1.1": ["node_modules/dshx-auth-gate"],
    "left-pad@1.3.0": ["node_modules/left-pad"]
  }
}"#,
        )
        .unwrap();
        assert!(repair_hoisted_locations(&dir, "dshx-auth-gate"));
        let after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(nm.join(".modules.yaml")).unwrap())
                .unwrap();
        assert!(after["hoistedLocations"].get("dshx-auth-gate@0.1.1").is_none());
        // 别的包的记录不能碰
        assert!(after["hoistedLocations"].get("left-pad@1.3.0").is_some());
        assert_eq!(after["nodeLinker"], "hoisted");
        // 幂等
        assert!(!repair_hoisted_locations(&dir, "dshx-auth-gate"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hoisted_repair_leaves_a_foreign_install_alone() {
        let dir = scratch("hoisted-foreign");
        let nm = dir.join("node_modules");
        std::fs::create_dir_all(&nm).unwrap();
        // 同名包真实存在于 .pnpm 里（不是我们那个位置）时不要动记录
        std::fs::write(
            nm.join(".modules.yaml"),
            r#"{"hoistedLocations": {"dshx-auth-gate@0.2.4": ["node_modules/.pnpm/dshx-auth-gate@0.2.4/node_modules/dshx-auth-gate"]}}"#,
        )
        .unwrap();
        assert!(!repair_hoisted_locations(&dir, "dshx-auth-gate"));
        // 文件根本不是 JSON（真 YAML）时也不动
        std::fs::write(nm.join(".modules.yaml"), "hoistedLocations:\n  a: b\n").unwrap();
        assert!(!repair_hoisted_locations(&dir, "dshx-auth-gate"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_is_quiet_when_there_is_no_manifest() {
        let dir = scratch("missing");
        assert!(!repair_manifest(&dir, "dshx-auth-gate"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_keeps_key_order_of_the_user_manifest() {
        let dir = scratch("order");
        write_manifest(
            &dir,
            r#"{
  "name": "web",
  "dependencies": {
    "zeta": "1.0.0",
    "dshx-auth-gate": "link:./node_modules/dshx-auth-gate",
    "alpha": "2.0.0"
  }
}"#,
        );
        assert!(repair_manifest(&dir, "dshx-auth-gate"));
        let text = std::fs::read_to_string(dir.join("package.json")).unwrap();
        let zeta = text.find("\"zeta\"").unwrap();
        let alpha = text.find("\"alpha\"").unwrap();
        assert!(zeta < alpha, "原有键顺序要保持：\n{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 造一个「真身目录 + 链接」的 profile，返回 profile 目录。
    fn payload_profile(tag: &str, name: &str) -> PathBuf {
        let dir = scratch(tag);
        let body = dir.join(PAYLOAD_DIR).join(name);
        std::fs::create_dir_all(body.join("lib")).unwrap();
        std::fs::write(body.join("package.json"), r#"{"name":"x","version":"0.2.4"}"#).unwrap();
        std::fs::write(body.join("lib/index.js"), "export const name = 'x';\n").unwrap();
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::os::unix::fs::symlink(link_target(name), dir.join("node_modules").join(name)).unwrap();
        write_manifest(&dir, r#"{"name":"web"}"#);
        dir
    }

    #[test]
    fn the_link_spec_points_outside_node_modules() {
        // 只要写回 node_modules 自己，pnpm 就会把目录删掉
        assert_eq!(link_spec("foo"), "link:./dshx-embed/foo");
        assert!(!is_self_link(&link_spec("foo"), "foo"));
        assert_eq!(
            link_target("foo"),
            Path::new("..").join("dshx-embed").join("foo")
        );
    }

    #[test]
    fn payload_layout_is_used_unless_the_user_installed_a_version() {
        let dir = scratch("layout");
        // 没有 dependencies 键：归我们管
        write_manifest(&dir, r#"{"name":"web"}"#);
        assert!(use_payload_layout(&dir, "foo"));
        // 我们自己的写法：继续管
        write_manifest(&dir, r#"{"dependencies":{"foo":"link:./dshx-embed/foo"}}"#);
        assert!(use_payload_layout(&dir, "foo"));
        // 旧的自指写法：接管并改写
        write_manifest(&dir, r#"{"dependencies":{"foo":"link:./node_modules/foo"}}"#);
        assert!(use_payload_layout(&dir, "foo"));
        // 用户自己装的版本：放手
        write_manifest(&dir, r#"{"dependencies":{"foo":"0.2.4"}}"#);
        assert!(!use_payload_layout(&dir, "foo"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_legacy_entity_is_adopted_into_the_payload_dir() {
        let dir = scratch("adopt");
        let legacy = dir.join("node_modules").join("foo");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("package.json"), r#"{"version":"0.1.0"}"#).unwrap();
        std::fs::write(legacy.join(MARKER), r#"{"fingerprint":"old"}"#).unwrap();
        let dest = payload_dir(&dir, "foo");

        adopt_legacy_install(&dir, "foo", &dest).unwrap();
        assert!(dest.join("package.json").is_file(), "真身要搬到 payload 目录");
        assert!(dest.join(MARKER).is_file(), "指纹标记要跟着搬");
        assert!(
            std::fs::symlink_metadata(&legacy).is_err(),
            "旧的实体位置要腾空，好让链接上去"
        );
        // 幂等：再调一次什么都不做
        adopt_legacy_install(&dir, "foo", &dest).unwrap();
        assert!(dest.join("package.json").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adopt_leaves_a_foreign_symlink_alone() {
        let dir = scratch("adopt-link");
        let nm = dir.join("node_modules");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::create_dir_all(dir.join("elsewhere/foo")).unwrap();
        std::os::unix::fs::symlink(
            Path::new("..").join("elsewhere").join("foo"),
            nm.join("foo"),
        )
        .unwrap();
        let dest = payload_dir(&dir, "foo");
        adopt_legacy_install(&dir, "foo", &dest).unwrap();
        assert!(!dest.exists(), "别人的链接不该被搬进我们的目录");
        assert!(nm.join("foo").exists(), "别人的链接也不该被删");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_link_is_created_once_and_left_alone_afterwards() {
        let dir = payload_profile("link", "foo");
        let link = dir.join("node_modules").join("foo");
        assert!(link.join("package.json").is_file(), "链接要能透过它读到包");
        ensure_link(&dir, "foo").unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), link_target("foo"));
        // 别人的链接不动
        std::fs::remove_file(&link).unwrap();
        std::fs::create_dir_all(dir.join("elsewhere/bar")).unwrap();
        std::os::unix::fs::symlink(
            Path::new("..").join("elsewhere").join("bar"),
            dir.join("node_modules").join("bar"),
        )
        .unwrap();
        ensure_link(&dir, "bar").unwrap();
        assert_eq!(
            std::fs::read_link(dir.join("node_modules").join("bar")).unwrap(),
            Path::new("..").join("elsewhere").join("bar")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn registering_a_managed_bundle_writes_the_link_spec() {
        let dir = payload_profile("register", "foo");
        register_bundle(&dir, "foo", true).unwrap();
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(root["dependencies"]["foo"], "link:./dshx-embed/foo");
        assert_eq!(root["dsh"]["profile"]["bundles"][0], "foo");
        // 幂等：重复注册不改内容
        register_bundle(&dir, "foo", true).unwrap();
        let again: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(again["dsh"]["profile"]["bundles"].as_array().unwrap().len(), 1);
        // 旧的自指写法被改写，不是删掉
        write_manifest(&dir, r#"{"dependencies":{"foo":"link:./node_modules/foo"}}"#);
        register_bundle(&dir, "foo", true).unwrap();
        let fixed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(fixed["dependencies"]["foo"], "link:./dshx-embed/foo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_user_installed_version_is_not_rewritten() {
        let dir = scratch("user-dep");
        write_manifest(
            &dir,
            r#"{"dependencies":{"foo":"^0.3.0"},"dsh":{"profile":{"bundles":[]}}}"#,
        );
        register_bundle(&dir, "foo", false).unwrap();
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(root["dependencies"]["foo"], "^0.3.0");
        assert_eq!(root["dsh"]["profile"]["bundles"][0], "foo");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
