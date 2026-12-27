//! DSH X：dsh 的极简 macOS 外壳（内部 crate 名 `dshx`）。
//!
//! 设计目标只有一个：**打包后内存低**。为此：
//!   - 不用 Tauri / Electron，直接 wry + tao，壳进程 24–30MB、二进制 1MB；
//!   - 一个 webview 永不重建（实测重建必泄漏一个 WebContent 进程）；
//!   - 隐藏 → 卸页面（WebKit 随后把 WebContent 从 300–450MB 还到 55–70MB）；
//!   - 再久 → 停掉 dsh 进程组（省 115–350MB），唤醒时重新拉起。
//!
//! 环境变量：DSH_X_PORT / DSH_X_BIN（旧名 DSH_BIN）/ DSH_X_HIBERNATE_SECS /
//!          DSH_X_HEALTH_SECS / DSH_X_DEVTOOLS / DSH_X_STATIC / DSH_X_LOG（=0 关日志落盘）
//!          / DSH_X_DEBUG（=1 打高频调试日志）；完整表见 README §10

mod app;
mod platform;
mod cua;
mod host;
mod preview;
mod support;

use std::os::unix::io::AsRawFd;
use std::time::{Duration, Instant};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;

use app::{chrome, menu, tray, App, Ui};
use host::config::Config;
use host::{bin, embed, port, supervisor};
use support::errors::Failure;
use support::metrics;

/// 壳内事件：后台线程 → UI 线程
pub enum UserEvent {
    /// 拿到可用 URL，可以导航
    Navigate(String),
    /// 启动失败
    Failed(Failure),
    /// 状态文本（只进日志）
    Status(String),
    /// 复用已有 dsh
    Reusing,
    /// 正在拉起 dsh
    Spawning,
    /// dsh 已监听端口，等 token
    Waiting,
    /// 页面加载完成（只关心不带 token 的复用路径）
    PageLoaded(String),
    /// 调试：页面稳定后打印一遍视图树（找拖拽落点）
    DebugDumpViews,
    /// 认证探测结果
    AuthProbe(bool),
    /// 休眠第二步：清 bfcache
    HibernateClear,
    /// 渲染进程看门狗报死
    RendererDead,
    /// 网页要求拖动窗口（顶部留白带按下）
    DragWindow,
    /// 3 秒后复查红绿灯有没有被 AppKit 摆回去（只读）
    DumpLights,
    /// 网页要求双击缩放
    ZoomWindow,
    /// 托盘点击之后补弹下拉（等窗口聚焦落定再弹，否则菜单会被激活顺手关掉）
    TrayMenu,
    /// 错误页点了重试
    Retry,
    /// 页面里的刷新按钮 / Cmd+R
    Reload,
    /// 「系统权限」页里的 CUA 授权助手动作
    Cua(cua::helper::CuaCmd),
    /// 托盘/Dock 要求显示
    Show,
    /// 退出
    Quit,
    /// CUA 动作（页内插件 `cua-preview` 从会话事件流送来，用于左上角预览浮窗）
    CuaPreview(cua::feed::CuaEvent),
    /// 「复制远程访问链接」失败后 3 秒恢复菜单项
    CopyUrlRestore,
    /// 拖入窗口的文件夹（原生拖拽拦截转来的绝对路径）→ 添加工作区
    FolderDrop(String),
    /// 页面在 drop 事件里报「这次拖的有文件夹」，路径取拦截时记下的那份
    DropFromPage,
    /// 页面还不肯收文件拖拽时，隔几秒再扫一次拖拽目的地
    RescanDrop,
    /// 页面里出现「需要你」的事（完成/等你审批/等你回答），JSON 见 plugins/dshx-notify/client.js
    Attention(String),
    /// 用户点了系统横幅：唤醒并打开这个会话
    AttentionClick(String),
    /// 待你处理的会话数（Dock 角标）
    Unread(usize),
    /// 正在跑的会话数（有它在跑就推迟休眠）
    Busy(usize),
    /// 页面里的提醒桥装好了：可以回放「唤醒后打开某个会话」
    BridgeReady,
    /// 远程配置表单提交（页面弹层 → 壳）：JSON 载荷，校验、落盘、重启 dsh
    RemoteSave(String),
    /// 仅测试用：自动隐藏
    AutoHide,
}

static PROXY: once_cell::sync::OnceCell<EventLoopProxy<UserEvent>> = once_cell::sync::OnceCell::new();

/// 供各模块安排延迟事件（休眠分两步，必须能延后触发）
pub fn proxy() -> Option<EventLoopProxy<UserEvent>> {
    PROXY.get().cloned()
}

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
extern "C" fn on_exit_signal(_sig: libc::c_int) {
    // 信号处理器里只做 async-signal-safe 的事：kill 进程组。
    // 这里**不清** dsh.pid/dsh.port 记录：SIGTERM 只是发出，dsh 还要几秒才退；
    // 记录是下次启动认领并回收它的唯一凭证，清掉就等于把它变成谁都不认的孤儿
    // （2026-12-27 端口被旧 dsh 占住的根因）。dsh 真退干净了，记录也不再成立：
    // `reclaim_our_port` 要求 pid 还活着且在监听该端口，认不回来自然不杀。
    let pgid = supervisor::pgid();
    if pgid > 0 {
        unsafe {
            libc::kill(-pgid, libc::SIGTERM);
        }
    }
    unsafe { libc::_exit(0) };
}

fn install_exit_signal_handlers() {
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe {
            libc::signal(sig, on_exit_signal as *const () as libc::sighandler_t);
        }
    }
    for sig in [libc::SIGSEGV, libc::SIGBUS, libc::SIGABRT, libc::SIGILL, libc::SIGFPE] {
        unsafe {
            libc::signal(sig, on_fatal_signal as *const () as libc::sighandler_t);
        }
    }
}

/// 壳自己崩了（段错误/总线错误…）时也要把 dsh 子进程带走。
///
/// 不这么做，壳一崩 `dsh web` 就成了孤儿继续占着端口，下次启动只能换新端口——
/// 用户看到的是「App 崩了，但后台还挂着一个服务」。
/// 这里只做 async-signal-safe 的事：SIGKILL 子进程组，恢复默认处理再重发信号，
/// 让系统照常写崩溃报告（调试这几类崩溃全靠它）。
extern "C" fn on_fatal_signal(sig: libc::c_int) {
    let pgid = supervisor::pgid();
    if pgid > 0 {
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

/// `DSH_X_DEBUG=1` 时把 IPC 探测之类的高频日志也打出来（默认静默，避免刷屏）。
/// 左上角 CUA 预览浮窗开关（`DSH_X_PREVIEW=0` 关掉）。
pub fn preview_enabled() -> bool {
    crate::support::env::flag_or("DSH_X_PREVIEW", true)
}

pub fn debug() -> bool {
    crate::support::env::flag("DSH_X_DEBUG")
}

pub fn stamp() -> String {
    let start = START.get_or_init(std::time::Instant::now);
    format!("+{:>6}ms", start.elapsed().as_millis())
}

/// 把 stdout/stderr 落到 `paths::log_file()`（`~/Library/Logs/DSH X/DSH X.log`）。
///
/// 从 Finder / Dock 双击启动没有终端，出问题（比如 dsh 找不到 node 直接 127）
/// 只能靠这个文件排查。超过 2MB 轮转成 `DSH X.log.1`，只保留一份旧的。
/// `DSH_X_LOG=0` 可以关掉。
fn init_logging() {
    use std::os::unix::io::AsRawFd;

    if !crate::support::env::flag_or("DSH_X_LOG", true) {
        return;
    }
    let Some(dir) = crate::support::paths::log_dir() else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Some(path) = crate::support::paths::log_file() else {
        return;
    };
    const LIMIT: u64 = 2 * 1024 * 1024;
    let too_big = std::fs::metadata(&path).map(|m| m.len() > LIMIT).unwrap_or(false);
    if too_big {
        if let Some(rotated) = crate::support::paths::log_rotated() {
            let _ = std::fs::rename(&path, rotated);
        }
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    // 复制 fd 到 1/2：之后所有 eprintln! 和 dsh 子进程的输出都进这个文件。
    unsafe {
        libc::dup2(file.as_raw_fd(), libc::STDOUT_FILENO);
        libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO);
    }
    eprintln!(
        "===== {} pid={} v{} =====",
        stamp(),
        std::process::id(),
        env!("CARGO_PKG_VERSION")
    );
}

/// 打开「远程配置」弹层。页面不在就绪态（启动中/错误页）时退回老办法：
/// 直接用编辑器打开 remote.json，至少有条活路。
fn open_remote_settings(shell: &mut App) {
    if !matches!(shell.ui, Ui::Ready) {
        menu::edit_remote_config();
        return;
    }
    let remote = crate::host::remote::Remote::file();
    let payload = serde_json::json!({
        "publicUrl": remote.public_url.clone().unwrap_or_default(),
        "port": remote.port,
        "trustedHosts": remote.trusted_hosts,
        "filePath": shorten_path(&crate::host::remote::Remote::path()),
        "envOverride": crate::host::remote::Remote::env_override(),
    });
    open_settings_ui(shell, &payload.to_string());
}

/// 把 ~/Library/Application Support/... 缩成 ~/... 再塞给界面
fn shorten_path(path: &std::path::Path) -> String {
    let full = path.display().to_string();
    match std::env::var_os("HOME") {
        Some(home) => {
            let home = std::path::PathBuf::from(home);
            let home = home.display().to_string();
            match full.strip_prefix(&home) {
                Some(rest) => format!("~{rest}"),
                None => full,
            }
        }
        None => full,
    }
}

/// 调页面侧的 open(payload)
fn open_settings_ui(shell: &mut App, payload_json: &str) {
    let script = format!(
        "window.__dshxRemoteSettings&&window.__dshxRemoteSettings.open({})",
        crate::support::js::js_json(payload_json)
    );
    if let Err(e) = shell.webview.evaluate_script(&script) {
        eprintln!("[DSH X] 打开远程配置弹层失败: {e}");
        menu::edit_remote_config();
    }
}

/// 把校验结果回给弹层（ok / error）
fn reply_settings(shell: &mut App, result_json: &str) {
    let script = format!(
        "window.__dshxRemoteSettings&&window.__dshxRemoteSettings.result({})",
        crate::support::js::js_json(result_json)
    );
    let _ = shell.webview.evaluate_script(&script);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 自检入口：只验内置插件的安装逻辑，不开窗口
    if let Some(target) = crate::support::env::opt("DSH_X_EMBED_TEST") {
        embed::run_self_test(&target);
    }
    // 自检入口：只验页内桥覆盖层（找到哪些插件、`--patch` 正文长什么样），不开窗口
    if crate::support::env::flag("DSH_X_BRIDGE_TEST") {
        let dirs = crate::host::bridge::plugin_dirs();
        if dirs.is_empty() {
            eprintln!("[bridge-test] 一个页内插件都没找到");
            std::process::exit(1);
        }
        for dir in &dirs {
            eprintln!("[bridge-test] {}", dir.display());
        }
        println!("{}", crate::host::bridge::patch_text());
        std::process::exit(0);
    }
    // 自检入口：只验 dsh 可执行文件的解析（模拟 Finder 的窄 PATH）
    if crate::support::env::flag("DSH_X_RESOLVE_TEST") {
        eprintln!("[resolve-test] PATH = {:?}", std::env::var("PATH").unwrap_or_default());
        match bin::resolve_dsh(None) {
            Some(p) => {
                println!("[resolve-test] 找到 {}", p.display());
                std::process::exit(0);
            }
            None => {
                println!("[resolve-test] 没找到");
                std::process::exit(1);
            }
        }
    }

    // 自检入口：只验端口认领「只认 dsh.pid/dsh.port 记录」（会起 nc 监听，
    // 用临时 HOME 跑，别指向真实数据目录：见 scripts/port-selftest.sh）
    if crate::support::env::flag("DSH_X_PORT_TEST") {
        port::selftest();
        std::process::exit(0);
    }

    init_logging();

    // CUA helper：清掉早期 pin 路径留下的副本，再把当前状态写进日志
    // （「系统权限」页/诊断读的是同一份 `helper::status()`）。
    cua::helper::cleanup_legacy_pin();
    cua::helper::status().log();

    let mut cfg = Config::from_env();

    // 先记下系统里已有的页面进程，之后只统计我们自己新起的
    metrics::snapshot_baseline();

    // 单实例：拿不到锁就把已有实例叫到前面来，然后退出
    let _lock = match single_instance(&cfg) {
        Some(l) => l,
        None => {
            eprintln!("[DSH X] 已有实例在运行，激活它");
            activate_existing();
            return Ok(());
        }
    };

    // 单实例锁拿到之后再回收：否则第二个实例会把正在服务用户的那个 dsh 杀掉。
    // 遗留 dsh 占着首选端口时认回来，端口就不会每次启动往上漂。
    cfg.reclaim_and_repick();

    // App Nap 会让隐藏态定时器失效（P0 实测），必须显式禁用
    begin_activity();
    install_cleanup_hooks();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let _ = PROXY.set(proxy.clone());

    let window = WindowBuilder::new()
        .with_title("DSH X")
        .with_inner_size(LogicalSize::new(1200.0, 800.0))
        .with_min_inner_size(LogicalSize::new(640.0, 400.0))
        .build(&event_loop)?;

    #[cfg(target_os = "macos")]
    {
        app::hide_titlebar(&window);
        // 红绿灯位置对齐 DSH NEXT 的 trafficLightPosition: { x: 16, y: 18 }（往下挪到留白带中间）
        chrome::position_traffic_lights(&window);
    }

    let webview = app::build_webview(&window, &cfg, proxy.clone())?;

    // 从终端起来时进程默认不激活：窗口是灰的，红绿灯也不响应悬停（悬停高亮只在
    // key window 里有），必须先点一下才活。这里按正常 App 的行为主动激活。
    #[cfg(target_os = "macos")]
    chrome::activate_window(&window);

    // 拖边缘缩放时 AppKit 会把三颗点摆回默认位：这个通知在窗口 setFrame 内部同步发，
    // 监听它比等 tao 的 Resized 事件早，能把位置在重绘前补摆回去，看不见跳动。
    #[cfg(target_os = "macos")]
    chrome::watch_resize(&window);

    // 剪贴板快捷键要真正的 Edit 菜单（wry 文档明确要求）
    // 无论怎么退出（⌘Q、kill、终端 Ctrl-C）都要把自己的 dsh 带走，
    // 否则会留下一个占着端口的孤儿进程。
    install_exit_signal_handlers();

    let _menu = menu::install()?;
    let tray = tray::Tray::install();

    let mut shell = App::new(window, webview, cfg, tray);

    // 拖拽文件夹 → 添加工作区。原生拦截（platform::drop）只在 macOS 上有，
    // 装不上就是「拖拽没反应」，其余功能一概不受影响。
    #[cfg(target_os = "macos")]
    {
        let armed = shell.rescan_drop();
        eprintln!(
            "[DSH X] 拖拽文件夹 → 添加工作区: {}",
            if armed { "已接管" } else { "未能接管（保持原生行为）" }
        );
    }

    // CUA 预览浮窗：纯 AppKit（NSVisualEffectView + NSTextField），不起第二个 webview，
    // 因此没有额外的 WebContent 进程。数据来自会话日志 + attachment，不碰 TCC。
    #[cfg(target_os = "macos")]
    let mut preview = {
        use tao::platform::macos::WindowExtMacOS;
        let ns = shell.window.ns_window() as *mut objc2::runtime::AnyObject;
        if preview_enabled() {
            preview::Preview::new(ns)
        } else {
            None
        }
    };
    #[cfg(not(target_os = "macos"))]
    let mut preview: Option<()> = None;
    // 浮窗下一轮自检时刻（悬停/淡出/跟随都要它）
    let mut preview_at: Option<Instant> = None;

    // 调试用：`DSH_X_PREVIEW_PID=1234` 直接锁定一个进程看实时画面
    #[cfg(target_os = "macos")]
    if let Some(pv) = preview.as_mut() {
        if let Some(p) = crate::support::env::num::<i32>("DSH_X_PREVIEW_PID") {
            pv.set_live(Some(p));
            preview_at = pv.next_tick();
        }
    }

    // 自检：不依赖真实 cua 调用，直接造一条动作喂给浮窗。
    //   DSH_X_PREVIEW_DEMO=1        锁自己的 pid 走实时抓帧（自查解码+绘制）
    //   DSH_X_PREVIEW_DEMO=/a.png   显示那张图（自查图片路径+裁切）
    #[cfg(target_os = "macos")]
    if preview.is_some() && crate::support::env::flag("DSH_X_PREVIEW_DEMO") {
        let p = proxy.clone();
        let image = std::env::var("DSH_X_PREVIEW_DEMO")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| v.starts_with('/'))
            .map(std::path::PathBuf::from);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            let ev = cua::feed::CuaEvent {
                method: "screenshot".into(),
                title: "演示：预览浮窗".into(),
                app: Some("DSH X".into()),
                pid: Some(std::process::id() as i32),
                bundle: None,
                image,
                image_size: None,
                at: 0,
            };
            eprintln!("[DSH X] demo: {}", ev.title);
            let _ = p.send_event(UserEvent::CuaPreview(ev));
        });
    }

    // 3 秒后只读复查一次红绿灯位置（确认 AppKit 没在启动布局里把它摆回去）
    {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            let _ = p.send_event(UserEvent::DumpLights);
        });
    }

    // 启动流程：静态模式下只量基线，不拉 dsh
    if shell.cfg.static_mode {
        eprintln!("[DSH X] static mode：不启动 dsh");
    } else {
        // 打包成 .app 时自带插件：profile 里没有才装，装不下就算了，不能挡住启动
        if let Some(msg) = embed::prepare("web") {
            eprintln!("[DSH X] {msg}");
        }
        supervisor::start(
            shell.cfg.port,
            shell.base(),
            shell.cfg.bin.clone(),
            shell.cfg.host.clone(),
            shell.cfg.remote.clone(),
            proxy.clone(),
        );
    }

    let hibernate_after = Duration::from_secs(shell.cfg.hibernate_secs);

    // 有会话在跑时休眠最多推迟这么久：长任务不能把内存一直占着
    const BUSY_DEFER_MAX: Duration = Duration::from_secs(30 * 60);

    // 两个计时器：隐藏多久卸页面 / 隐藏多久停 dsh
    let mut hibernate_at: Option<Instant> = None;
    // 「开发者功能」上次触发时间：辅助功能路径会重复派发，见下方的去抖
    let mut dev_toggle_at: Option<Instant> = None;
    // 渲染进程看门狗：每 20s 摸一下页面进程
    let mut health_started = false;
    let mut watch_at = Some(Instant::now() + Duration::from_secs(20));
    let watch_interval = Duration::from_secs(20);

    println!("[DSH X] pid={} base={}", std::process::id(), shell.base());

    // 系统横幅：打包成 .app 才有 bundle id，dev 下自动跳过（只剩角标）
    crate::platform::notify::install();
    if crate::support::env::flag("DSH_X_NOTIFY_SELFTEST") {
        crate::platform::notify::selftest_delegate();
    }

    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS;
        let wk = objc2::rc::Retained::as_ptr(&shell.webview.webview()) as *const _ as *mut std::ffi::c_void;
        metrics::set_webview(wk);
        if let Some(pid) = metrics::page_pid_from_webview(wk) {
            eprintln!("[DSH X] page pid={pid}");
            metrics::set_page_pid(pid);
        }
        // 环境变量开头的默认值：DSH_X_DEVTOOLS / DSH_X_DEV 给了就先生效，
        // 之后仍可用「工具 → 开发者」随时勾掉。
        if shell.cfg.devtools || crate::support::env::flag("DSH_X_DEV") {
            platform::devtools::set_enabled(true);
            menu::set_dev_checked(true);
        }
    }

    // 探针：打印 WKWebView 上哪些私有 selector 可用（研究用，DSH_X_PROBE=1）
    if crate::support::env::flag("DSH_X_PROBE") {
        #[cfg(target_os = "macos")]
        unsafe {
            use wry::WebViewExtMacOS;
            let wk = objc2::rc::Retained::as_ptr(&shell.webview.webview()) as *const objc2::runtime::AnyObject;
            let cands = [
                c"_killWebProcess",
                c"_killWebProcessWithCompletionHandler:",
                c"_suspendWebProcess",
                c"_resumeWebProcess",
                c"_setWebProcessSuspended:",
                c"_webProcessIsSuspended",
                c"_setPageActivityState:",
                c"_processIdentifier",
                c"_webProcessIdentifier",
                c"_setThrottleCPUUsage:",
                c"_setIsInWindow:",
                c"_setWindowOcclusionDetectionEnabled:",
            ];
            for c in cands {
                let sel = objc2::runtime::Sel::register(c);
                let ok: bool = objc2::msg_send![wk, respondsToSelector: sel];
                eprintln!("[probe] {} = {ok}", c.to_string_lossy());
            }
        }
    }

    // 仅测试用：自动隐藏 / 自动唤醒（等价于点 ✕ 与点 Dock 图标）
    if let Some(secs) = shell.cfg.autohide_secs {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            eprintln!("[DSH X] auto-hide after {secs}s");
            let _ = p.send_event(UserEvent::AutoHide);
        });
    }
    if let Some(secs) = shell.cfg.autoshow_secs {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            eprintln!("[DSH X] auto-show after {secs}s");
            let _ = p.send_event(UserEvent::Show);
        });
    }
    if shell.cfg.metrics {
        let port = shell.cfg.port;
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(10));
            eprintln!("[DSH X] {}", metrics::sample(port));
        });
    }

    // 原生全屏状态（红绿灯消失时要让页面去掉 48px 留白）
    let mut fullscreen_was = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = match app::next_timer(app::next_timer(hibernate_at, watch_at), preview_at) {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        };

        match event {
            Event::UserEvent(ue) => match ue {
                UserEvent::Navigate(url) => {
                    shell.navigate(url);
                    if !health_started {
                        health_started = true;
                        supervisor::start_health(
                            shell.base(),
                            Duration::from_secs(shell.cfg.health_secs),
                            proxy.clone(),
                        );
                    }
                }
                UserEvent::Failed(f) => {
                    shell.show_error(f);
                }
                UserEvent::Status(s) => eprintln!("[DSH X] {s}"),
                UserEvent::Reusing => {
                    eprintln!("[DSH X] 复用已存在的 dsh");
                    shell.reuse_mode = true;
                }
                UserEvent::Spawning => {
                    eprintln!("[DSH X] 正在拉起 dsh");
                    shell.reuse_mode = false;
                }
                UserEvent::Waiting => eprintln!("[DSH X] dsh 已监听，等待 token"),
                UserEvent::PageLoaded(url) => {
                    // 只对「真的加载了我们自己服务的页面」的完成事件做认证探测；
                    // 占位页（about:/data:）也会触发 PageLoaded，不能拿来当探测对象
                    // （会把待探测的机会白白用掉），所以还要求是 http(s)。
                    let is_internal = app::is_internal(&url, shell.cfg.host.as_deref());
                    let is_http = url.starts_with("http://") || url.starts_with("https://");
                    if shell.reuse_mode && is_internal && is_http && !url.contains("token=") {
                        shell.probe_auth(&proxy);
                    }
                    // 页面起来之后 WKContentView 才建出来，这时才谈得上改右键菜单
                    #[cfg(target_os = "macos")]
                    if let Some(pv) = preview.as_mut() {
                        // 方案 1：导航完成后 WebView 会重排层级，把预览框重提到最上层
                        pv.reassert();
                    }
                    #[cfg(target_os = "macos")]
                    if is_internal {
                        use tao::platform::macos::WindowExtMacOS;
                        let ns = shell.window.ns_window() as *mut objc2::runtime::AnyObject;
                        chrome::strip_context_menu_reload(ns);
                        // 拖拽拦截要在页面真正建出 WKContentView 之后再扫一遍。
                        // 但 WebKit 要等页面自己注册 file-url 拖拽类型之后才实现
                        // `draggingEntered:`，装早了会扫不到——没装上就按退避重试。
                        if !shell.rescan_drop() {
                            let p4 = proxy.clone();
                            std::thread::spawn(move || {
                                for delay in [2_000u64, 4_000, 8_000, 12_000, 20_000] {
                                    std::thread::sleep(Duration::from_millis(delay));
                                    if p4.send_event(UserEvent::RescanDrop).is_err() {
                                        break;
                                    }
                                }
                            });
                        }
                    }
                    // 自检：DSH_X_DROP_TEST=<文件夹绝对路径>，页面起来后当作一次
                    // 拖入处理（只验证「拖进来之后」那半段，不模拟原生拖拽）。
                    if is_internal && is_http && crate::support::env::flag("DSH_X_DEBUG") {
                        let p3 = proxy.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(7000));
                            let _ = p3.send_event(UserEvent::DebugDumpViews);
                        });
                    }
                    if is_internal && is_http {
                        if let Some(dir) = crate::support::env::opt("DSH_X_DROP_TEST") {
                            let p2 = proxy.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(3000));
                                let _ = p2.send_event(UserEvent::FolderDrop(dir));
                            });
                        }
                    }
                }
                UserEvent::FolderDrop(path) => shell.add_workspace(&path),
                UserEvent::DropFromPage => {
                    #[cfg(target_os = "macos")]
                    {
                        let found = match crate::platform::drop::take_drag_folder() {
                            Some(path) => Some((path, "拦截")),
                            None => crate::platform::drop::drag_folder().map(|p| (p, "现场")),
                        };
                        match found {
                            Some((path, from)) => {
                                eprintln!("[DSH X] 页面拖入文件夹({from}) -> {path}");
                                shell.add_workspace(&path);
                            }
                            None => eprintln!("[DSH X] 页面拖入文件夹: 读不到路径"),
                        }
                    }
                }
                UserEvent::RescanDrop => {
                    shell.rescan_drop();
                }
                UserEvent::DebugDumpViews => shell.dump_views(),
                UserEvent::AuthProbe(true) => {
                    eprintln!("[DSH X] 复用失败（页面要求认证），改为自己拉起 dsh");
                    // 端口上如果蹲着一个孤儿 dsh，先回收（只杀 dsh.pid/dsh.port
                    // 记录在案、且正在监听该端口的进程）
                    if port::reclaim_our_port(shell.cfg.port) {
                        eprintln!("[DSH X] 已回收端口上的旧 dsh");
                    }
                    shell.show_loading();
                    supervisor::start(
                        shell.cfg.port,
                        shell.base(),
                        shell.cfg.bin.clone(),
                        shell.cfg.host.clone(),
                        shell.cfg.remote.clone(),
                        proxy.clone(),
                    );
                }
                UserEvent::AuthProbe(false) => eprintln!("[DSH X] 复用成功（无需认证）"),
                #[cfg(target_os = "macos")]
                UserEvent::TrayMenu => crate::platform::mac::pop_menu(),
                UserEvent::HibernateClear => shell.clear_bfcache(),
                UserEvent::RendererDead => shell.on_renderer_dead(),
                // 网页里按下顶部留白带/标题区：交给系统做原生拖动。
                // WKWebView 不实现 -webkit-app-region，只能这样补。
                UserEvent::DragWindow => {
                    if let Err(e) = shell.window.drag_window() {
                        eprintln!("[DSH X] 拖动窗口失败: {e}");
                    }
                }
                UserEvent::DumpLights => {
                    chrome::dump_traffic_lights(&shell.window, "3s复查");
                    if crate::support::env::flag("DSH_X_DEBUG_CHROME") {
                        #[cfg(target_os = "macos")]
                        chrome::dump_hierarchy(&shell.window);
                        #[cfg(target_os = "macos")]
                        chrome::dump_tracking(&shell.window);
                    }
                }
                UserEvent::ZoomWindow => {
                    let maximized = shell.window.is_maximized();
                    shell.window.set_maximized(!maximized);
                }
                UserEvent::Retry => {
                    eprintln!("[DSH X] 用户点重试");
                    shell.renderer_retried = false;
                    shell.show_loading();
                    supervisor::start(
                        shell.cfg.port,
                        shell.base(),
                        shell.cfg.bin.clone(),
                        shell.cfg.host.clone(),
                        shell.cfg.remote.clone(),
                        proxy.clone(),
                    );
                }
                UserEvent::RemoteSave(payload) => {
                    // 页面送来的是 JSON；解析/校验/落盘全在 remote 模块，
                    // 失败只回错误不重启——重启会把刚填的东西全冲掉。
                    let reply = match crate::host::remote::Remote::from_payload(&payload)
                        .and_then(|remote| remote.save())
                    {
                        Ok(_) => {
                            // 重启要拿「文件 + env + 派生白名单」那份，
                            // save() 只回写到文件的字面值，不含派生项
                            let remote = crate::host::remote::Remote::load();
                            eprintln!(
                                "[DSH X] 远程配置已保存: publicUrl={:?} trustedHosts={:?}",
                                remote.public_url, remote.trusted_hosts
                            );
                            shell.cfg.remote = remote.clone();
                            reply_settings(&mut shell, "{\"ok\":true}");
                            // 同「重新加载远程配置」：旧 dsh 拿着旧 --public-url，
                            // 只能换进程。页面会随导航刷新，弹层自然消失。
                            supervisor::stop();
                            supervisor::start(
                                shell.cfg.port,
                                shell.base(),
                                shell.cfg.bin.clone(),
                                shell.cfg.host.clone(),
                                remote,
                                proxy.clone(),
                            );
                            None
                        }
                        Err(e) => Some(e),
                    };
                    if let Some(err) = reply {
                        let js = serde_json::json!({ "ok": false, "error": err });
                        reply_settings(&mut shell, &js.to_string());
                    }
                }
                UserEvent::Reload => {
                    // 页面自己刷新一次就够了，不重建 webview（重建必泄漏 WebContent 进程）
                    eprintln!("[DSH X] 用户点刷新");
                    if let Err(e) = shell.webview.reload() {
                        eprintln!("[DSH X] 刷新失败: {e}");
                    }
                }
                UserEvent::Cua(cmd) => {
                    cua::helper::handle(&shell.webview, cmd);
                }
                UserEvent::Show => {
                    eprintln!("[DSH X] {} Show 事件", stamp());
                    // 点 Dock/托盘把窗口叫回来时，如果藏着没看的提醒，
                    // 顺手打开最近一条——这就是「点一下回到出事的地方」。
                    let was_hidden = !shell.window.is_visible();
                    hibernate_at = None;
                    shell.wake(&proxy);
                    if was_hidden {
                        open_last_attention(&mut shell);
                    }
                    // 托盘点击：窗口聚焦之后再补弹下拉。用「延迟再发一个事件」
                    // 而不是直接调：菜单要在「窗口变 key」这一轮结束之后才弹，
                    // 否则 AppKit 激活窗口时顺手就把菜单收掉了。
                    #[cfg(target_os = "macos")]
                    if crate::platform::mac::take_pending_menu() {
                        let p2 = proxy.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(60));
                            let _ = p2.send_event(UserEvent::TrayMenu);
                        });
                    }
                }
                UserEvent::CuaPreview(ev) => {
                    #[cfg(target_os = "macos")]
                    if let Some(pv) = preview.as_mut() {
                        if let Some(name) = ev.app.as_deref() {
                            pv.set_target_name(name);
                        }
                        pv.on_event(&ev);
                        // B：切到「实时抓这个 pid 的应用画面」。
                        // 日志里翻出来的旧事件可能指向已经退出的进程，先探活；
                        // 会话切换后 pid 可能没学到，用 bundle 问 AppKit 当前进程。
                        if preview::live_enabled() {
                            if let Some(pid) = preview_pid(&ev) {
                                pv.set_live(Some(pid));
                            }
                        }
                        preview_at = pv.next_tick();
                    }
                    let _ = &ev;
                }
                UserEvent::CopyUrlRestore => menu::restore_copy_item(),
                UserEvent::AutoHide => {
                    eprintln!("[DSH X] {} AutoHide 事件", stamp());
                    shell.hide();
                    if let Some(pv) = preview.as_mut() {
                        pv.hide_now();
                    }
                    preview_at = None;
                    let now = Instant::now();
                    hibernate_at = Some(now + hibernate_after);
                }
                // 页面里出现了「需要你」的事：不在前台就提醒（角标/横幅）
                UserEvent::Attention(text) => {
                    let info: serde_json::Value = match serde_json::from_str(&text) {
                        Ok(v) => v,
                        Err(e) => {
                            eprintln!("[DSH X] 提醒 JSON 解析失败: {e}");
                            serde_json::Value::Null
                        }
                    };
                    let field = |key: &str| info.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let kind = field("kind");
                    let session = field("session");
                    let title = field("title");
                    let failed = info.get("failed").and_then(|v| v.as_bool()).unwrap_or(false);
                    if !session.is_empty() {
                        shell.last_attention = Some(session.clone());
                    }
                    // 前台且窗口可见 = 用户正看着，不打扰（横幅也免了）
                    if shell.window.is_visible() && crate::platform::notify::app_active() {
                        eprintln!("[DSH X] {} 提醒({kind}): 前台可见，不打扰", stamp());
                    } else {
                        let headline = match (kind.as_str(), failed) {
                            ("done", true) => "会话失败",
                            ("done", false) => "回答完成",
                            ("approval", _) => "等你批准",
                            ("question", _) => "等你回答",
                            _ => "需要你处理",
                        };
                        let body = if title.is_empty() {
                            format!("会话 {}", session.chars().take(8).collect::<String>())
                        } else {
                            title.clone()
                        };
                        eprintln!("[DSH X] {} 提醒 {headline}: {body}", stamp());
                        crate::platform::notify::banner(headline, &body, &session);
                    }
                }
                // 点了系统横幅：唤醒 → 打开那条会话
                UserEvent::AttentionClick(session) => {
                    eprintln!("[DSH X] {} 横幅点击 → 打开会话 {session}", stamp());
                    hibernate_at = None;
                    shell.pending_open = Some(session);
                    shell.wake(&proxy);
                    if shell.page_alive() {
                        if let Some(id) = shell.pending_open.take() {
                            shell.open_session(&id);
                        }
                    }
                }
                UserEvent::Unread(count) => {
                    shell.unread = count;
                    if debug() {
                        eprintln!("[DSH X] {} 未读角标 = {count}", stamp());
                    }
                    crate::platform::notify::set_badge(count);
                }
                // 页面报送「正在跑几个会话」：>0 就推迟休眠，0 了恢复计时
                UserEvent::Busy(count) => {
                    if count > 0 && shell.busy == 0 {
                        shell.busy_since = Some(Instant::now());
                    } else if count == 0 {
                        shell.busy_since = None;
                        // 跑完了还藏着：重新给一个完整的休眠倒计时，
                        // 让提醒先送到用户眼前，别刚出结果就把页面卸了
                        if !shell.window.is_visible() {
                            hibernate_at = Some(Instant::now() + hibernate_after);
                        }
                    }
                    shell.busy = count;
                    if debug() {
                        eprintln!(
                            "[DSH X] {} 在跑会话 = {count}（休眠{}）",
                            stamp(),
                            if count > 0 { "推迟中" } else { "照常" }
                        );
                    }
                }
                // 页面桥装好了：把「唤醒时要打开哪个会话」补上
                UserEvent::BridgeReady => {
                    if debug() {
                        eprintln!("[DSH X] {} 页内提醒桥就绪", stamp());
                    }
                    if let Some(id) = shell.pending_open.take() {
                        if !shell.open_session(&id) {
                            shell.pending_open = Some(id);
                        }
                    }
                    // 自测：`DSH_X_NOTIFY_TEST=<会话 id>` 在页面桥就绪后走一遍
                    // 真实顺序（先藏窗口 → 提醒 → 点横幅），用来验角标/横幅/
                    // 回跳这一路，不靠真空跑一轮 agent。
                    if let Some(spec) = crate::support::env::opt("DSH_X_NOTIFY_TEST") {
                        eprintln!("[DSH X] 自测：合成提醒流程 session={spec}");
                        let _ = proxy.send_event(UserEvent::AutoHide);
                        let p = proxy.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(1200));
                            let payload = format!(
                                "{{\"kind\":\"done\",\"session\":\"{spec}\",\"title\":\"自测会话\",\"failed\":false}}"
                            );
                            let _ = p.send_event(UserEvent::Attention(payload));
                            let _ = p.send_event(UserEvent::Unread(2));
                            // `DSH_X_NOTIFY_TEST_KEEP=1`：只把横幅摆在那儿，不合成
                            // 「点了横幅」，留给真人在系统横幅上点一下——点横幅走的是
                            // UNUserNotificationCenter delegate，这条路合成事件覆盖不到。
                            if crate::support::env::flag("DSH_X_NOTIFY_TEST_KEEP") {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(1500));
                            // 相当于用户点了横幅：唤醒 + 打开这个会话
                            let _ = p.send_event(UserEvent::AttentionClick(spec.clone()));
                            std::thread::sleep(Duration::from_millis(2500));
                            let _ = p.send_event(UserEvent::Unread(0));
                        });
                    }
                }
                UserEvent::Quit => {
                    supervisor::stop();
                    *control_flow = ControlFlow::Exit;
                }
            },

            // 决策 2：点 ✕ 隐藏，dsh 继续跑
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => {
                let is_fs = shell.window.fullscreen().is_some();
                if is_fs != fullscreen_was {
                    fullscreen_was = is_fs;
                    chrome::sync_fullscreen(&shell.webview, is_fs);
                }
                // 每次改尺寸 AppKit 都会把红绿灯摆回默认位，得跟着重摆
                #[cfg(target_os = "macos")]
                chrome::reposition_silent(&shell.window);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // 已经隐藏了就别再处理：否则每次隐藏又重置 hibernate 计时器，
                // 非活跃状态永远进不去。
                if !shell.window.is_visible() {
                    return;
                }
                eprintln!("[DSH X] {} 关窗 -> 隐藏", stamp());
                shell.hide();
                if let Some(pv) = preview.as_mut() {
                    pv.hide_now();
                }
                preview_at = None;
                hibernate_at = Some(Instant::now() + hibernate_after);
            }
            // 点 Dock 图标 → 恢复
            Event::Reopen { .. } => {
                eprintln!("[DSH X] {} Reopen 事件", stamp());
                let was_hidden = !shell.window.is_visible();
                hibernate_at = None;
                shell.wake(&proxy);
                if was_hidden {
                    open_last_attention(&mut shell);
                }
            }

            Event::MainEventsCleared => {
                // 菜单事件：muda 只有一个全局通道，必须由这里**唯一**消费，
                // 否则托盘项会被其他地方抢走（曾经的「点退出没反应」）。
                while let Ok(ev) = muda::MenuEvent::receiver().try_recv() {
                    if let Some(action) = shell.tray.action_for(&ev.id) {
                        match action {
                            tray::TrayAction::Show => {
                                hibernate_at = None;
                                shell.wake(&proxy);
                            }
                            tray::TrayAction::Quit => {
                                eprintln!("[DSH X] {} 托盘退出", stamp());
                                // 先收掉 dsh 子进程组再退：直接从菜单退不能
                                // 依赖 tao 的下一次循环，隐藏状态下也保证干净退出
                                supervisor::stop();
                                *control_flow = ControlFlow::Exit;
                                std::process::exit(0);
                            }
                        }
                    } else if ev.id.0 == menu::COPY_REMOTE_URL {
                        menu::copy_remote_url();
                    } else if ev.id.0 == menu::COPY_PUBLIC_URL {
                        menu::copy_public_url();
                    } else if ev.id.0 == menu::EDIT_REMOTE_CONFIG {
                        open_remote_settings(&mut shell);
                    } else if ev.id.0 == menu::OPEN_REMOTE_FILE {
                        menu::edit_remote_config();
                    } else if ev.id.0 == menu::RELOAD_REMOTE_CONFIG {
                        // 配置文件改完不用退 App：重读 → 换掉内存里的配置 →
                        // 重启 dsh。旧进程拿的是旧的 --public-url，只能换进程。
                        let remote = crate::host::remote::Remote::load();
                        eprintln!(
                            "[DSH X] 重新加载远程配置: publicUrl={:?} trustedHosts={:?}",
                            remote.public_url, remote.trusted_hosts
                        );
                        shell.cfg.remote = remote.clone();
                        supervisor::stop();
                        supervisor::start(
                            shell.cfg.port,
                            shell.base(),
                            shell.cfg.bin.clone(),
                            shell.cfg.host.clone(),
                            remote,
                            proxy.clone(),
                        );
                    } else if ev.id.0 == menu::DEV_TOGGLE {
                        // 勾选项在辅助功能（VoiceOver / AXPress）路径上会被派发两次，
                        // 中间没有间隔；真实点击与键盘回车只来一次。400ms 内的重复
                        // 直接丢掉，否则开关会瞬间自己抵消回原状。
                        let now = Instant::now();
                        if dev_toggle_at.is_some_and(|t| now.duration_since(t) < Duration::from_millis(400)) {
                            continue;
                        }
                        dev_toggle_at = Some(now);
                        let on = platform::devtools::toggle();
                        menu::set_dev_checked(on);
                    } else if ev.id.0 == menu::DEV_INSPECT {
                        platform::devtools::open_inspector();
                    } else if ev.id.0 == menu::DEV_LOG {
                        platform::devtools::open_log();
                    } else if ev.id.0 == menu::DEV_DIAG {
                        platform::devtools::copy_diagnostics(crate::host::auth::saved_url().as_deref());
                    }
                }

                let now = Instant::now();

                // 看门狗：只在页面真的加载过之后才判定
                if let Some(at) = watch_at {
                    if now >= at {
                        watch_at = Some(now + watch_interval);
                        // 休眠中页面进程本来就被杀了，这不是"渲染进程崩溃"。
                        if matches!(shell.ui, app::Ui::Ready)
                            && !shell.hibernated
                            && !app::renderer_alive(&shell)
                        {
                            watch_at = None;
                            let _ = proxy.send_event(UserEvent::RendererDead);
                        }
                    }
                }

                if let Some(at) = hibernate_at {
                    if now >= at {
                        // 有会话在跑就先别卸页面：WebContent 一卸，结果就没人
                        // 通知你了。推迟有上限（BUSY_DEFER_MAX），长任务不能把
                        // 内存一直占着；到点照样休眠。
                        let busy_recent = shell.busy > 0
                            && shell
                                .busy_since
                                .is_some_and(|since| now.duration_since(since) < BUSY_DEFER_MAX);
                        if busy_recent {
                            hibernate_at = Some(now + Duration::from_secs(15));
                        } else {
                            hibernate_at = None;
                            if !shell.window.is_visible() {
                                shell.hibernate_page();
                            }
                        }
                    }
                }

                // 浮窗自检：悬停、点 ×、淡出、跟随主窗口。没有内容时就 80ms 一轮，
                // 隐藏后 preview_at 变 None，循环回到纯等待，不再空转。
                if let Some(pv) = preview.as_mut() {
                    if preview_at.is_some_and(|at| now >= at) {
                        pv.tick();
                        preview_at = pv.next_tick();
                    }
                }
            }

            Event::LoopDestroyed => {
                eprintln!("[DSH X] loop destroyed");
                supervisor::stop();
            }
            _ => {}
        }
    })
}

// ---------------------------------------------------------------- 单实例

/// flock 一个锁文件。返回 None 表示已有实例。
fn single_instance(cfg: &Config) -> Option<std::fs::File> {
    use std::fs::OpenOptions;

    let _ = std::fs::create_dir_all(&cfg.data_dir);
    let path = crate::support::paths::instance_lock();
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .ok()?;

    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if !locked {
        return None;
    }
    // 记下 pid，供后来者激活我们
    crate::support::fsx::atomic_write(
        &crate::support::paths::instance_pid(),
        std::process::id().to_string().as_bytes(),
        None,
    );
    Some(file)
}

/// 把已有实例叫到前台（NSRunningApplication activate）
/// 从隐藏状态被叫回来时，顺手打开最近一条提醒的会话。
///
/// 有没看的提醒才算数（`unread > 0`）——没有就是普通唤回，不该乱切会话。
/// 页面还活着就直接开；已经休眠就记下来，等页内桥就绪（`BridgeReady`）再补。
fn open_last_attention(shell: &mut App) {
    if shell.unread == 0 {
        return;
    }
    let Some(id) = shell.last_attention.clone() else { return };
    if shell.page_alive() {
        shell.open_session(&id);
    } else {
        shell.pending_open = Some(id);
    }
}

fn activate_existing() {
    let Ok(s) = std::fs::read_to_string(crate::support::paths::instance_pid()) else {
        return;
    };
    let Ok(pid) = s.trim().parse::<i32>() else { return };
    unsafe {
        use objc2::runtime::AnyObject;
        let cls = objc2::class!(NSRunningApplication);
        let app: *mut AnyObject =
            objc2::msg_send![cls, runningApplicationWithProcessIdentifier: pid];
        if app.is_null() {
            return;
        }
        // NSApplicationActivateIgnoringOtherApps = 1 << 1
        let _: bool = objc2::msg_send![app, activateWithOptions: 2usize];
    }
}

/// 会话切换后日志里可能只剩 `getApp`（没有早先 `listApps` 的 pid）。
/// 按 bundle id 问 AppKit 当前进程，避免浮窗拿不到目标、停在上一张截图。
#[cfg(target_os = "macos")]
fn running_pid_for_bundle(bundle: &str) -> Option<i32> {
    unsafe {
        use objc2::runtime::AnyObject;
        use objc2_foundation::NSString;

        let cls = objc2::class!(NSRunningApplication);
        let bid = NSString::from_str(bundle);
        let apps: *mut AnyObject =
            objc2::msg_send![cls, runningApplicationsWithBundleIdentifier: &*bid];
        if apps.is_null() {
            return None;
        }
        let count: usize = objc2::msg_send![apps, count];
        for i in 0..count {
            let app: *mut AnyObject = objc2::msg_send![apps, objectAtIndex: i];
            if app.is_null() {
                continue;
            }
            let pid: i32 = objc2::msg_send![app, processIdentifier];
            if pid > 0 {
                return Some(pid);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn preview_pid(ev: &cua::feed::CuaEvent) -> Option<i32> {
    let alive = |pid: i32| unsafe { libc::kill(pid, 0) == 0 };
    // bundle 比几秒前的 pid 记录更可信：应用可能重启（新 pid）或 pid 被复用。
    ev.bundle
        .as_deref()
        .and_then(running_pid_for_bundle)
        .filter(|pid| alive(*pid))
        .or_else(|| ev.pid.filter(|pid| alive(*pid)))
}

// ---------------------------------------------------------------- App Nap

static ACTIVITY: once_cell::sync::OnceCell<usize> = once_cell::sync::OnceCell::new();

/// 隐藏后定时器会被系统推迟甚至吞掉（P0 实测），拿一个 activity token 抵消
fn begin_activity() {
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSString;
    ACTIVITY.get_or_init(|| unsafe {
        let cls = objc2::class!(NSProcessInfo);
        let info: *mut AnyObject = objc2::msg_send![cls, processInfo];
        let reason = NSString::from_str("DSH X lifecycle timers must not be throttled");
        // NSActivityUserInitiatedAllowingIdleSystemSleep
        let opts: usize = 0x00FF_FFFF;
        let token: *mut AnyObject =
            objc2::msg_send![info, beginActivityWithOptions: opts, reason: &*reason];
        token as usize
    });
}

// ---------------------------------------------------------------- 兜底清理

/// ⌘Q 走的是 NSApp terminate，可能绕过 EventLoop；用 atexit 兜住。
/// 信号（Ctrl-C / kill）统一由 `install_exit_signal_handlers` 注册，这里不重复，
/// 否则后注册的会覆盖前者。
fn install_cleanup_hooks() {
    extern "C" fn at_exit() {
        let _ = supervisor::kill_group();
    }
    unsafe {
        libc::atexit(at_exit);
    }
}
