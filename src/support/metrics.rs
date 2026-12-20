//! 内存度量（P4 验收用）。
//!
//! 口径与方案 §8 一致：
//!   - 壳：`ps -o rss=` 自己的 RSS（Activity Monitor 的「内存」列更接近 phys_footprint，
//!     但 RSS 对「有没有真的还回去」更敏感，两者都记）
//!   - dsh：按 `--port P` 找 node 进程
//!   - 页面进程：WebKit 的 WebContent 属于系统进程，不在本 App 内存里，
//!     单独记数量，用来确认「隐藏后是否真的挂起/退出」

use std::process::Command;

/// 某进程的 RSS（KB）
pub fn rss_kb(pid: u32) -> Option<u64> {
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// footprint（KB）—— 与活动监视器同源。
/// `footprint -p PID` 的表头形如：`dsh-x [6360]: 64-bit    Footprint: 29 MB`
pub fn footprint_kb(pid: u32) -> Option<u64> {
    let out = Command::new("footprint")
        .args(["-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // "phys_footprint: 24 MB" / "24 KB"
    let line = text.lines().find(|l| l.contains("Footprint:"))?;
    let mut it = line.split_whitespace().skip_while(|w| *w != "Footprint:");
    it.next()?; // 跳过 "Footprint:" 本身（skip_while 会保留第一个不满足谓词的元素）
    let num = it.next()?.parse::<f64>().ok()?;
    let unit = it.next().unwrap_or("MB");
    Some(match unit {
        "KB" => num as u64,
        "GB" => (num * 1024.0 * 1024.0) as u64,
        _ => (num * 1024.0) as u64,
    })
}

/// 按端口找 dsh 的 node 进程 RSS
pub fn dsh_rss_kb(port: u16) -> Option<u64> {
    let out = Command::new("pgrep")
        .args(["-f", &format!("dsh web --no-open --port {port}")])
        .output()
        .ok()?;
    let pids = String::from_utf8_lossy(&out.stdout);
    let mut total = 0;
    let mut found = false;
    for pid in pids.split_whitespace() {
        if let Ok(p) = pid.parse::<u32>() {
            if let Some(kb) = rss_kb(p) {
                total += kb;
                found = true;
            }
        }
    }
    found.then_some(total)
}

/// 启动前的 WebContent PID 集合：用来把我们自己的页面进程和系统里其它 WebKit 应用区分开。
/// （WebContent 由 launchd 代持，argv 里没有 client 信息，只能做差集。）
static BASELINE: std::sync::OnceLock<std::collections::HashSet<u32>> = std::sync::OnceLock::new();

pub fn snapshot_baseline() {
    BASELINE.get_or_init(webcontent_pids);
}

/// 已知的自家页面进程 PID（0 = 未知）。进程会被我们主动杀掉，所以必须可更新。
static PAGE_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_page_pid(pid: u32) {
    PAGE_PID.store(pid, std::sync::atomic::Ordering::Relaxed);
}

pub fn page_pid() -> Option<u32> {
    refresh_page_pid();
    match PAGE_PID.load(std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        pid => Some(pid),
    }
}

/// 杀掉页面进程（深度休眠用）。
///
/// `about:blank` 只把脏页压缩/换出，物理占用不降（实测：RSS 59MB 但 footprint 427MB）。
/// 真正把内存交还系统只能让 WebContent 进程消失；WKWebView 上没有
/// `_killWebProcess*`（已用 respondsToSelector 探过），所以直接对 pid 发 SIGKILL。
/// WebKit 会在下次 load 时自动起一个新的 WebContent —— 这正是我们要的。
pub fn kill_page_process() -> bool {
    let Some(pid) = page_pid() else {
        return false;
    };
    let ok = unsafe { libc::kill(pid as i32, libc::SIGKILL) } == 0;
    if ok {
        PAGE_PID.store(0, std::sync::atomic::Ordering::Relaxed);
        eprintln!("[dsh-x] 已结束页面进程 pid={pid}");
    }
    ok
}

/// webview 原始指针（由 main 填入），用于每次采样时现取页面进程 pid
static WK: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

pub fn set_webview(ptr: *mut std::ffi::c_void) {
    WK.store(ptr, std::sync::atomic::Ordering::Relaxed);
}

/// 宿主 WKWebView 的原始指针（开发者功能要往上挂探针）
pub fn webview() -> *mut std::ffi::c_void {
    WK.load(std::sync::atomic::Ordering::Relaxed)
}

fn refresh_page_pid() {
    let cached = PAGE_PID.load(std::sync::atomic::Ordering::Relaxed);
    if cached > 0 && rss_kb(cached).is_some() {
        return;
    }
    PAGE_PID.store(0, std::sync::atomic::Ordering::Relaxed);
    let wk = WK.load(std::sync::atomic::Ordering::Relaxed);
    if let Some(pid) = page_pid_from_webview(wk) {
        if PAGE_PID.swap(pid, std::sync::atomic::Ordering::Relaxed) != pid {
            eprintln!("[dsh-x] page pid={pid}");
        }
    }
}

fn webcontent_pids() -> std::collections::HashSet<u32> {
    let Ok(out) = Command::new("pgrep")
        .arg("-f")
        .arg("com.apple.WebKit.WebContent")
        .output()
    else {
        return Default::default();
    };
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect()
}

/// 精确取我们 webview 的页面进程 PID（私有 selector，取不到就退回差集）。
/// WKWebView 上有 `_webProcessIdentifier`，比「启动后新出现的进程」可靠得多：
/// 后者会把测试期间别的 WebKit 应用新起的进程也算进来。
pub fn page_pid_from_webview(webview: *mut std::ffi::c_void) -> Option<u32> {
    if webview.is_null() {
        return None;
    }
    unsafe {
        let obj = webview as *const objc2::runtime::AnyObject;
        for sel_name in [c"_webProcessIdentifier", c"webProcessIdentifier"] {
            let s = objc2::runtime::Sel::register(sel_name);
            let responds: bool = objc2::msg_send![obj, respondsToSelector: s];
            if !responds {
                continue;
            }
            let pid: i32 = objc2::msg_send![obj, performSelector: s];
            if pid > 0 {
                return Some(pid as u32);
            }
        }
    }
    None
}

/// 我们自己的页面进程 PID（启动后新出现的那些）
fn own_webcontent_pids() -> Vec<u32> {
    // 最可靠：WKWebView 直接告诉我们页面进程 pid（页面还没起来时下次采样再取）
    if let Some(pid) = page_pid() {
        return vec![pid];
    }
    let base = BASELINE.get();
    webcontent_pids()
        .into_iter()
        .filter(|p| base.map(|b| !b.contains(p)).unwrap_or(true))
        .collect()
}

/// 页面进程数量（WebKit 的 WebContent）
pub fn webcontent_count() -> usize {
    own_webcontent_pids().len()
}

/// 页面进程总 RSS
/// 页面进程内存：优先 footprint（干净，和活动监视器同口径），取不到退回 RSS
pub fn webcontent_rss_kb() -> u64 {
    own_webcontent_pids()
        .into_iter()
        .map(|p| footprint_kb(p).filter(|kb| *kb > 0).unwrap_or_else(|| rss_kb(p).unwrap_or(0)))
        .sum()
}

/// 一行汇总，便于脚本 grep
pub fn sample(port: u16) -> String {
    let me = std::process::id();
    let shell_rss = rss_kb(me).unwrap_or(0);
    let shell_fp = footprint_kb(me).unwrap_or(0);
    let dsh = dsh_rss_kb(port).unwrap_or(0);
    let wc = webcontent_rss_kb();
    let wcn = webcontent_count();
    // total 用 footprint 而不是 RSS：RSS 会把共享库重复计入，虚高约 3 倍
    let shell_honest = if shell_fp > 0 { shell_fp } else { shell_rss };
    format!(
        "METRICS shell_fp={}MB shell_rss={}MB dsh={}MB page={}MB(x{}) total={}MB",
        shell_fp / 1024,
        shell_rss / 1024,
        dsh / 1024,
        wc / 1024,
        wcn,
        (shell_honest + dsh + wc) / 1024
    )
}
