//! CUA 授权助手：把 helper 的真实路径交给「系统权限」页，并提供三个动作。
//!
//! 为什么需要它：dsh 的 macOS CUA helper 是一份**带 hash 目录**的 `.app`
//! （`dsh-cua-macos/native/bin/darwin-<arch>/<sha256>/DSH Computer Use.app`）。
//! 系统设置里只显示同名的「DSH Computer Use」，用户既看不到路径、也无从判断
//! 该勾哪一个。这里把路径算出来送到网页，并接住「在 Finder 中显示 / 打开设置
//! 面板 / 重置授权」三个动作。
//!
//! 只做三件不许静默的事：不自动改 TCC、不自动授予权限、不替用户点确认。
//! `reset` 必须由页面上的二次确认触发（见 `chrome.rs` 的 `CUA_JS`）。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 页面通过 `window.ipc.postMessage` 发来的 CUA 动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CuaCmd {
    /// 页面要 helper 路径，回填到 `window.__dshxCuaPath`
    Path,
    /// 在 Finder 中显示 helper
    Reveal,
    /// 打开「屏幕录制」面板
    PaneScreen,
    /// 打开「辅助功能」面板
    PaneAccessibility,
    /// 重置本 app 的 CUA 授权（页面上已二次确认）
    Reset,
}

impl CuaCmd {
    /// 解析 IPC body；不是 CUA 消息就返回 None。
    pub fn parse(body: &str) -> Option<Self> {
        match body.trim() {
            "dshx:cua:path" => Some(CuaCmd::Path),
            "dshx:cua:reveal" => Some(CuaCmd::Reveal),
            "dshx:cua:pane:screen" => Some(CuaCmd::PaneScreen),
            "dshx:cua:pane:accessibility" => Some(CuaCmd::PaneAccessibility),
            "dshx:cua:reset" => Some(CuaCmd::Reset),
            _ => None,
        }
    }
}

/// 处理一条 CUA 动作。`reply` 用来把结果送回页面（仅 Path 需要）。
pub fn handle(webview: &wry::WebView, cmd: CuaCmd) {
    match cmd {
        CuaCmd::Path => {
            let app = helper_app();
            let text = match &app {
                Some(p) => p.display().to_string(),
                None => String::new(),
            };
            let js = format!(
                "window.__dshxCuaPath && window.__dshxCuaPath({});",
                crate::app::chrome::js_str(&text)
            );
            if let Err(e) = webview.evaluate_script(&js) {
                eprintln!("[dsh-x] CUA 路径回填失败: {e}");
            }
        }
        CuaCmd::Reveal => {
            if let Some(app) = helper_app() {
                // `open -R` 是「在 Finder 中显示」，不启动 app
                spawn("open", &["-R", &app.display().to_string()]);
            } else {
                eprintln!("[dsh-x] CUA: 找不到 helper，无法在 Finder 中显示");
            }
        }
        CuaCmd::PaneScreen => {
            spawn("open", &["x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"]);
        }
        CuaCmd::PaneAccessibility => {
            spawn("open", &["x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"]);
        }
        CuaCmd::Reset => {
            // 只撤销本 app 的两项授权；系统设置里由用户再点一次授予。
            // 注意：这会同时清掉同 bundle id 的其它安装（如 DSH NEXT），页面已提示。
            spawn("tccutil", &["reset", "ScreenCapture", BUNDLE_ID]);
            spawn("tccutil", &["reset", "Accessibility", BUNDLE_ID]);
            eprintln!("[dsh-x] CUA: 已请求重置 {BUNDLE_ID} 的授权");
        }
    }
}

const BUNDLE_ID: &str = "com.deepseek.harness.computer-use";

/// 派一个短命令；不等待结果（避免阻塞 UI 线程）。
fn spawn(bin: &str, args: &[&str]) {
    match Command::new(bin).args(args).spawn() {
        Ok(_) => {}
        Err(e) => eprintln!("[dsh-x] CUA: {bin} 启动失败: {e}"),
    }
}

/// 当前平台的 native 目录名（dsh 用 `darwin-arm64` / `darwin-x64`）。
fn platform_dir() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "darwin-arm64"
    } else {
        "darwin-x64"
    }
}

/// 固定目录：`~/Library/Application Support/dsh-x/Computer Use/current`。
///
/// 为什么要复制一份：上游 helper 在 `native/bin/darwin-<arch>/<sha256>/` 里，
/// 每次 dsh 升级目录名就换一个。系统设置只显示同名条目、看不到路径，用户没法
/// 分辨该勾哪个。把 `.app` 整份复制到固定路径后，`helperPath` 永远指向同一处，
/// 授权对象也就唯一了（TCC 记的是签名要求，换路径不影响已授权）。
fn pinned_root() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library/Application Support/dsh-x")
            .join("Computer Use"),
    )
}

/// 把 vendor helper 同步到固定路径，返回固定路径下的 `.app`。
///
/// 用 `ditto` 而不是 `cp -R`：`.app` 里的符号链接、权限位和扩展属性都要留住，
/// 否则签名校验会失败。需要重拷时（vendor 的 bundle hash 变了）先删再拷。
pub fn pin_helper() -> Option<PathBuf> {
    let vendor = helper_from_dsh_bin(&crate::runtime::dsh::resolve_dsh(None)?)?;
    let bundle = current_bundle(&vendor.parent()?.parent()?.join("current.json"))?;

    let root = pinned_root()?;
    let current = root.join("current");
    let app = current.join("DSH Computer Use.app");
    let marker = current.join(".bundle");

    let fresh = app.is_dir()
        && std::fs::read_to_string(&marker)
            .map(|s| s.trim() == bundle)
            .unwrap_or(false);
    if fresh {
        return Some(app);
    }

    if std::fs::remove_dir_all(&current).is_err() && current.exists() {
        eprintln!("[dsh-x] CUA: 清不掉旧的固定副本 {}", current.display());
        return None;
    }
    std::fs::create_dir_all(&current).ok()?;
    let ok = Command::new("ditto")
        .arg(&vendor)
        .arg(&app)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        eprintln!("[dsh-x] CUA: 复制 helper 失败");
        return None;
    }
    let _ = std::fs::write(&marker, &bundle);
    eprintln!("[dsh-x] CUA: helper 已固定到 {}", app.display());
    Some(app)
}

/// 供 dsh 用的叠加配置：把 ui-cua 的 `helperPath` 指到固定副本。
///
/// 走 `--patch` 而不是改用户的 `cordis.patch.yml`：升级/卸载时不留垃圾，
/// 用户自己的配置也永远不被壳偷偷改写。
/// 默认不注入 patch。设 `DSH_X_CUA_PATCH=1` 恢复旧行为（钉固定路径）。
pub fn patch_enabled() -> bool {
    std::env::var("DSH_X_CUA_PATCH").is_ok_and(|v| !v.is_empty() && v != "0")
}

pub fn overlay_patch() -> Option<PathBuf> {
    let app = pin_helper()?;
    let exec = app.join("Contents/MacOS/dsh-cua-native");
    if !exec.is_file() {
        eprintln!("[dsh-x] CUA: 固定副本里没有可执行文件，跳过 patch");
        return None;
    }
    let text = format!(
        "# 由 DSH X 在启动时生成：把 CUA helper 钉到固定路径，勿手改。\n- id: ui-cua\n  name: \"@deepseek-ai/dsh-cua\"\n  config:\n    helperPath: {}\n",
        exec.display()
    );
    let path = pinned_root()?.join("cua-helper.yml");
    std::fs::write(&path, text).ok()?;
    Some(path)
}

/// 算出 helper 的 `.app` 路径（优先返回固定副本，即 dsh 实际会用的那一份）。
///
/// 优先级：`DSH_X_CUA_HELPER` 环境变量 → profile patch 里的 `helperPath`
/// → 从 dsh 可执行文件推包路径再用 `current.json` 的 hash。
pub fn helper_app() -> Option<PathBuf> {
    if let Some(pinned) = pinned_root().map(|r| r.join("current/DSH Computer Use.app")) {
        if pinned.is_dir() {
            return Some(pinned);
        }
    }
    if let Some(explicit) = std::env::var_os("DSH_X_CUA_HELPER") {
        let p = PathBuf::from(explicit);
        return Some(normalize_app(&p));
    }
    if let Some(from_patch) = helper_from_patch() {
        return Some(normalize_app(&from_patch));
    }
    let dsh_bin = crate::runtime::dsh::resolve_dsh(None)?;
    helper_from_dsh_bin(&dsh_bin)
}

/// 用户把 `helperPath` 写进 profile patch 时，以它为准。
fn helper_from_patch() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let home = PathBuf::from(home).join(".dsh").join("profiles");
    // 面板上不关心 profile 名，扫一遍 patch 文件取第一条 helperPath 即可
    for entry in std::fs::read_dir(&home).ok()? {
        let Ok(entry) = entry else { continue };
        let patch = entry.path().join("cordis.patch.yml");
        let Ok(text) = std::fs::read_to_string(&patch) else { continue };
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("helperPath:") {
                let v = rest.trim().trim_matches(|c| c == '"' || c == '\'');
                if !v.is_empty() && Path::new(v).is_absolute() {
                    return Some(PathBuf::from(v));
                }
            }
        }
    }
    None
}

/// `helperPath` 可能指到 `.app`，也可能指到可执行文件；统一成 `.app`。
fn normalize_app(p: &Path) -> PathBuf {
    if p.extension().is_some_and(|e| e == "app") {
        return p.to_path_buf();
    }
    // .../X.app/Contents/MacOS/dsh-cua-native → .../X.app
    for ancestor in p.ancestors() {
        if ancestor.extension().is_some_and(|e| e == "app") {
            return ancestor.to_path_buf();
        }
    }
    p.to_path_buf()
}

/// 从 dsh 可执行文件推 helper 路径。
pub fn helper_from_dsh_bin(dsh_bin: &Path) -> Option<PathBuf> {
    let root = package_root(dsh_bin)?;
    // 两种布局都试：dsh 自己的 node_modules 里（npm 标准），或同级的独立包
    let candidates = [
        root.join("node_modules").join("@deepseek-ai").join("dsh-cua-macos"),
        root.parent()?.join("dsh-cua-macos"),
    ];
    for pkg in candidates {
        let native = pkg.join("native").join("bin").join(platform_dir());
        let Some(bundle) = current_bundle(&native.join("current.json")) else { continue };
        let app = native.join(bundle).join("DSH Computer Use.app");
        if app.is_dir() {
            return Some(app);
        }
    }
    None
}

fn package_root(dsh_bin: &Path) -> Option<PathBuf> {
    let bin = std::fs::canonicalize(dsh_bin).unwrap_or_else(|_| dsh_bin.to_path_buf());
    // 直接就在包内：.../@deepseek-ai/dsh/bin/dsh 或 .../@deepseek-ai/dsh/lib/bin.js
    for ancestor in bin.ancestors().skip(1) {
        if is_dsh_pkg(ancestor) {
            return Some(ancestor.to_path_buf());
        }
    }
    // 否则从 bin 往上找安装根：<install>/bin/dsh → <install>/lib/node_modules/...
    for ancestor in bin.ancestors().skip(1).take(4) {
        let candidate = ancestor.join("lib").join("node_modules").join("@deepseek-ai").join("dsh");
        if is_dsh_pkg(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_dsh_pkg(p: &Path) -> bool {
    p.join("package.json").is_file()
        && p.file_name().is_some_and(|n| n == "dsh")
        && p.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "@deepseek-ai")
}

/// 读 `current.json` 的 `{"bundle":"<sha256>"}`。
fn current_bundle(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("bundle")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipc_bodies() {
        assert_eq!(CuaCmd::parse("dshx:cua:path"), Some(CuaCmd::Path));
        assert_eq!(CuaCmd::parse(" dshx:cua:reveal\n"), Some(CuaCmd::Reveal));
        assert_eq!(CuaCmd::parse("dshx:retry"), None);
    }

    #[test]
    fn normalizes_executable_to_app() {
        let p = Path::new("/x/DSH Computer Use.app/Contents/MacOS/dsh-cua-native");
        assert_eq!(normalize_app(p), PathBuf::from("/x/DSH Computer Use.app"));
        let app = Path::new("/x/DSH Computer Use.app");
        assert_eq!(normalize_app(app), app);
    }

    /// 本机有 dsh 时必须能算出 helper；没有就跳过（CI 上没有 dsh）。
    #[test]
    fn resolves_helper_on_this_machine() {
        let Some(bin) = crate::runtime::dsh::resolve_dsh(None) else {
            eprintln!("跳过：本机没找到 dsh");
            return;
        };
        let app = helper_from_dsh_bin(&bin);
        eprintln!("dsh={} helper={:?}", bin.display(), app);
        if let Some(app) = app {
            assert!(app.is_dir(), "helper 应该是个目录: {}", app.display());
        }
    }
}
