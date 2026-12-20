//! 开发者功能：网页检查器（Web Inspector）与排障工具。
//!
//! 为什么不用 wry 的 `with_devtools`：它在 **release 构建里是空操作**
//! （`#[cfg(any(debug_assertions, feature = "devtools"))]`），打包后的 app
//! 右键菜单根本没有「检查元素」。所以这里自己在运行期动手，勾选即生效，
//! 不需要重启，也不需要重新打包。
//!
//! 两条开关分别管两件事：
//!   - `setInspectable:`（macOS 13.3+，公开 API）→ Safari「开发」菜单能看到这个 app；
//!   - `WKPreferences.developerExtrasEnabled`（私有 KVC，wry 同款）→ 右键出现「检查元素」。
//!
//! 默认关闭：开发者功能会常驻 inspector 相关对象，跟「低内存」的目标冲突，
//! 所以只在用户显式勾选后才打开。

use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::msg_send;
use objc2::runtime::{AnyObject, Sel};
use objc2_foundation::NSNumber;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// 当前是否开启（菜单勾选状态、guest 创建时都看这个）
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// 切换开关，返回切换后的状态
pub fn toggle() -> bool {
    let on = !enabled();
    set_enabled(on);
    on
}

/// 设置开关并立刻作用到已有的宿主页 / guest 页
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    let applied = apply_to_all(on);
    eprintln!(
        "[DSH X] 开发者功能{}（已作用 {} 个 webview）",
        if on { "已开启" } else { "已关闭" },
        applied
    );
}

/// 新 webview 建好后调用：开关开着就顺手打开
pub fn apply_if_enabled(view: *mut AnyObject) {
    if enabled() && !view.is_null() {
        apply_view(view, true);
    }
}

fn apply_to_all(on: bool) -> usize {
    let mut n = 0;
    let host = crate::support::metrics::webview() as *mut AnyObject;
    if !host.is_null() {
        apply_view(host, on);
        n += 1;
    }
    for view in crate::platform::guest::views() {
        if !view.is_null() {
            apply_view(view, on);
            n += 1;
        }
    }
    n
}

fn responds(obj: *mut AnyObject, name: &CStr) -> bool {
    let sel = Sel::register(name);
    unsafe { msg_send![obj, respondsToSelector: sel] }
}

/// 对单个 webview 施加开关。返回是否动到了 inspectable。
fn apply_view(view: *mut AnyObject, on: bool) -> bool {
    // 1) 右键「检查元素」：WKConfiguration.preferences 的私有键
    let conf: *mut AnyObject = unsafe { msg_send![view, configuration] };
    if !conf.is_null() {
        let prefs: *mut AnyObject = unsafe { msg_send![conf, preferences] };
        if !prefs.is_null() {
            let key = objc2_foundation::NSString::from_str("developerExtrasEnabled");
            let value = NSNumber::numberWithBool(on);
            let _: () = unsafe { msg_send![prefs, setValue: &*value, forKey: &*key] };
        }
    }

    // 2) Safari「开发」菜单可见性（macOS 13.3+）
    if !responds(view, c"setInspectable:") {
        return false;
    }
    let _: () = unsafe { msg_send![view, setInspectable: on] };
    true
}

/// 读回单个 webview 的真实开关状态：(右键「检查元素」, `setInspectable`)。
/// 诊断信息里带上它，就不必靠肉眼判断勾选有没有真落到 WebKit 上。
fn read_state(view: *mut AnyObject) -> (Option<bool>, Option<bool>) {
    let mut extras = None;
    let conf: *mut AnyObject = unsafe { msg_send![view, configuration] };
    if !conf.is_null() {
        let prefs: *mut AnyObject = unsafe { msg_send![conf, preferences] };
        if !prefs.is_null() {
            let key = objc2_foundation::NSString::from_str("developerExtrasEnabled");
            let value: *mut AnyObject = unsafe { msg_send![prefs, valueForKey: &*key] };
            if responds(value, c"boolValue") {
                extras = Some(unsafe { msg_send![value, boolValue] });
            }
        }
    }
    let inspectable = if responds(view, c"isInspectable") {
        Some(unsafe { msg_send![view, isInspectable] })
    } else {
        None
    };
    (extras, inspectable)
}

/// 打开网页检查器。优先宿主页，没有就找 guest。
/// `_inspector` 是 WebKit 私有 selector，取不到就只提示右键。
pub fn open_inspector() {
    let mut views = vec![crate::support::metrics::webview() as *mut AnyObject];
    views.extend(crate::platform::guest::views());
    views.retain(|v| !v.is_null());

    for view in views {
        if show_inspector(view) {
            eprintln!("[DSH X] 已打开网页检查器");
            return;
        }
    }
    eprintln!("[DSH X] 打不开检查器：先勾选「开发者功能」，或右键页面选「检查元素」");
}

fn show_inspector(view: *mut AnyObject) -> bool {
    if !enabled() || !responds(view, c"_inspector") {
        return false;
    }
    let inspector: *mut AnyObject = unsafe { msg_send![view, _inspector] };
    if inspector.is_null() || !responds(inspector, c"show") {
        return false;
    }
    let _: () = unsafe { msg_send![inspector, show] };
    true
}

/// 日志文件路径（run() 里把 stdout/stderr 落到这里）
pub fn log_path() -> std::path::PathBuf {
    crate::support::paths::log_file().unwrap_or_default()
}

/// 在 Finder 里显示日志文件（不打开编辑器，避免又拉一个进程）
pub fn open_log() {
    let path = log_path();
    if !path.exists() {
        eprintln!("[DSH X] 日志文件还不存在: {}", path.display());
        return;
    }
    let _ = std::process::Command::new("open")
        .arg("-R")
        .arg(&path)
        .spawn();
}

/// 把一段诊断信息塞进剪贴板，方便贴给模型/issue。
///
/// `remote_url` 由调用方（main）传入：读 `url.txt` 属于 host 层的事，
/// platform 不能反向依赖 host。
pub fn copy_diagnostics(remote_url: Option<&str>) -> String {
    let text = diagnostics(remote_url);
    let mut child = std::process::Command::new("pbcopy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .ok();
    if let Some(ref mut c) = child {
        use std::io::Write;
        let _ = c.stdin.as_mut().map(|w| w.write_all(text.as_bytes()));
    }
    eprintln!("[DSH X] 诊断信息已复制（{} 字节）", text.len());
    text
}

fn diagnostics(remote_url: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "DSH X {}（crate dshx）\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(&format!(
        "CUA helper: {}\n",
        crate::cua::helper::status().summary()
    ));
    out.push_str(&format!(
        "macOS {}.{}.{}\n",
        macos_version().0,
        macos_version().1,
        macos_version().2
    ));
    out.push_str(&format!(
        "开发者功能: {}\n",
        if enabled() { "开" } else { "关" }
    ));
    out.push_str(&format!("日志: {}\n", log_path().display()));

    let host = crate::support::metrics::webview() as *mut AnyObject;
    if !host.is_null() {
        if let Some(pid) = crate::support::metrics::page_pid_from_webview(host as *mut _) {
            out.push_str(&format!("页面进程 pid: {pid}\n"));
        }
    }
    let guests = crate::platform::guest::views();
    out.push_str(&format!("guest webview: {} 个\n", guests.len()));
    for (i, view) in std::iter::once(host).chain(guests).enumerate() {
        if view.is_null() {
            continue;
        }
        let (extras, inspectable) = read_state(view);
        let show = |v: Option<bool>| match v {
            Some(true) => "开",
            Some(false) => "关",
            None => "不支持",
        };
        out.push_str(&format!(
            "webview[{i}]: 检查元素={} inspectable={}\n",
            show(extras),
            show(inspectable)
        ));
    }
    if let Some(url) = remote_url {
        // token 是访问凭证，贴到 issue 里等于把本机 dsh 交出去，只留地址
        let shown = match url.split_once("?") {
            Some((base, _)) => format!("{base}?token=***"),
            None => url.to_string(),
        };
        out.push_str(&format!("dsh: {shown}\n"));
    }
    if let Ok(out_ps) = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
    {
        if let Ok(kb) = String::from_utf8_lossy(&out_ps.stdout)
            .trim()
            .parse::<f64>()
        {
            out.push_str(&format!("主进程 RSS: {:.0} MB\n", kb / 1024.0));
        }
    }
    out
}

fn macos_version() -> (u32, u32, u32) {
    // `sw_vers -productVersion`，失败就报 0
    if let Ok(o) = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
    {
        let s = String::from_utf8_lossy(&o.stdout);
        let mut it = s.trim().split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        return (
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
        );
    }
    (0, 0, 0)
}
