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
                crate::support::js::js_str(&text)
            );
            if let Err(e) = webview.evaluate_script(&js) {
                eprintln!("[DSH X] CUA 路径回填失败: {e}");
            }
        }
        CuaCmd::Reveal => {
            if let Some(app) = helper_app() {
                // `open -R` 是「在 Finder 中显示」，不启动 app
                spawn("open", &["-R", &app.display().to_string()]);
            } else {
                eprintln!("[DSH X] CUA: 找不到 helper，无法在 Finder 中显示");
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
            eprintln!("[DSH X] CUA: 已请求重置 {BUNDLE_ID} 的授权");
        }
    }
}

const BUNDLE_ID: &str = "com.deepseek.harness.computer-use";

/// 派一个短命令；不等待结果（避免阻塞 UI 线程）。
fn spawn(bin: &str, args: &[&str]) {
    match Command::new(bin).args(args).spawn() {
        Ok(_) => {}
        Err(e) => eprintln!("[DSH X] CUA: {bin} 启动失败: {e}"),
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

/// 算出 dsh 实际会用的 helper `.app` 路径。
///
/// 优先级：`DSH_X_CUA_HELPER` 环境变量 → profile patch 里的 `helperPath`
/// → 从 dsh 可执行文件推包路径再用 `current.json` 的 hash。
pub fn helper_app() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("DSH_X_CUA_HELPER") {
        let p = PathBuf::from(explicit);
        return Some(normalize_app(&p));
    }
    if let Some(from_patch) = helper_from_patch() {
        return Some(normalize_app(&from_patch));
    }
    let dsh_bin = crate::host::bin::resolve_dsh(None)?;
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

/// helper 的当前状态，供「系统权限」页、菜单和诊断使用。
///
/// `authorized` 无法真正查询：TCC 没有「只读授权位、不弹窗」的公开接口，
/// 读 TCC.db 又要完全磁盘访问。这里用「`.app` 里确实有一个可执行的二进制」
/// 作为代理——不可执行时，就算系统设置里勾了授权也跑不起来；反过来可执行
/// 不代表用户勾了，页面/菜单文案只说「可执行」，不替系统下结论。
#[derive(Debug, Clone)]
pub struct HelperStatus {
    /// 算出来的 helper `.app`；找不到是 None
    pub path: Option<PathBuf>,
    /// `.app/Contents/MacOS/` 里至少有一个带执行位的普通文件
    pub executable: bool,
    /// 以「可执行」代替「已授权」（原因见上）
    pub authorized: bool,
}

impl HelperStatus {
    pub fn query() -> Self {
        let path = helper_app();
        let executable = path.as_deref().map(executable_app).unwrap_or(false);
        Self {
            path,
            executable,
            authorized: executable,
        }
    }

    /// 单行状态（菜单/诊断同源）。
    pub fn summary(&self) -> String {
        match &self.path {
            Some(p) if self.executable => {
                format!("{}（可执行，系统设置里应已出现同名条目）", p.display())
            }
            Some(p) => format!(
                "{}（不可执行：重装 dsh，或检查包内 native/bin/{}/current.json）",
                p.display(),
                platform_dir()
            ),
            None => format!(
                "未找到 —— 重装 dsh（npm i -g @deepseek-ai/dsh），或检查 dsh 包内 native/bin/{}/current.json",
                platform_dir()
            ),
        }
    }

    /// 启动时打一行；找不到时这条就是唯一的排障线索。
    pub fn log(&self) {
        if self.path.is_some() && self.authorized {
            eprintln!("[DSH X] CUA helper: {}", self.summary());
        } else {
            eprintln!("[DSH X] CUA helper 不可用: {}", self.summary());
        }
    }
}

/// 当前 helper 状态（等价 `HelperStatus::query()`）。
pub fn status() -> HelperStatus {
    HelperStatus::query()
}

/// `.app` 里是否有可执行的二进制。
fn executable_app(app: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let macos = app.join("Contents").join("MacOS");
    let Ok(dir) = std::fs::read_dir(macos) else {
        return false;
    };
    dir.filter_map(|e| e.ok()).any(|e| {
        let p = e.path();
        p.is_file()
            && std::fs::metadata(&p)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    })
}

/// 启动时清理早期版本 pin 路径留下的副本（只删我们自己生成过的两样）。
///
/// 旧做法：把 helper 复制到数据目录，再写 `cua-helper.yml` 让 dsh 用固定路径。
/// 但 helper 是 ad-hoc 签名，TCC 记的是 cdhash，不是路径：升级换掉 helper 后
/// 旧授权对不上，pin 保不住授权；更糟的是 patch 会整份替换插件配置。现在改为
/// 每次按 `current.json` 现算真实路径（见 `helper_app`），不再 pin。
pub fn cleanup_legacy_pin() {
    let dir = crate::support::paths::support_dir("Computer Use");
    let current = dir.join("current");
    if current.exists() {
        match std::fs::remove_dir_all(&current) {
            Ok(()) => eprintln!(
                "[DSH X] CUA: 已清理历史遗留的 helper pin 目录 {}",
                current.display()
            ),
            Err(e) => eprintln!(
                "[DSH X] CUA: 清理 {} 失败: {e}（可手动删除）",
                current.display()
            ),
        }
    }
    // 旧实现把 patch 文件放在 `Computer Use/cua-helper.yml`（早期还有过数据目录根下
    // 一份）；两个位置都只删我们生成过的这个文件。
    let mut ymls = vec![dir.join("cua-helper.yml")];
    let root_yml = crate::support::paths::support_dir("cua-helper.yml");
    if root_yml != ymls[0] {
        ymls.push(root_yml);
    }
    for yml in ymls.iter().filter(|p| p.exists()) {
        match std::fs::remove_file(yml) {
            Ok(()) => eprintln!("[DSH X] CUA: 已清理历史遗留的 {}", yml.display()),
            Err(e) => eprintln!(
                "[DSH X] CUA: 清理 {} 失败: {e}（可手动删除）",
                yml.display()
            ),
        }
    }
    // 目录空了才顺手删；用户若在里头放了别的东西就留着
    if dir.is_dir() {
        let empty = std::fs::read_dir(&dir)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if empty {
            let _ = std::fs::remove_dir(&dir);
        }
    }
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

    #[test]
    fn detects_executable_helper() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("dshx-helper-test-{}", std::process::id()));
        let macos = dir.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let bin = macos.join("dsh-cua-native");
        std::fs::write(&bin, b"x").unwrap();
        assert!(!executable_app(&dir), "没有执行位不算可执行");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(executable_app(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 本机有 dsh 时必须能算出 helper；没有就跳过（CI 上没有 dsh）。
    #[test]
    fn resolves_helper_on_this_machine() {
        let Some(bin) = crate::host::bin::resolve_dsh(None) else {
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
