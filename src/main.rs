//! dsh-x：dsh 的极简 macOS 外壳。
//!
//! 设计目标只有一个：**打包后内存低**。为此：
//!   - 不用 Tauri / Electron，直接 wry + tao，壳进程 24–30MB、二进制 1MB；
//!   - 一个 webview 永不重建（实测重建必泄漏一个 WebContent 进程）；
//!   - 隐藏 → 卸页面（WebKit 随后把 WebContent 从 300–450MB 还到 55–70MB）；
//!   - 再久 → 停掉 dsh 进程组（省 115–350MB），唤醒时重新拉起。
//!
//! 环境变量：DSH_X_PORT / DSH_X_BIN / DSH_X_HIBERNATE_SECS / DSH_X_SUSPEND_SECS
//!          / DSH_X_HEALTH_SECS / DSH_X_DEVTOOLS / DSH_X_STATIC
//!          / DSH_X_LOG（=0 关日志落盘） / DSH_X_DEBUG（=1 打高频调试日志）

mod app;
mod platform;
mod runtime;
mod support;

use std::os::unix::io::AsRawFd;
use std::time::{Duration, Instant};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;

use app::{chrome, menu, tray, App};
use runtime::config::Config;
use runtime::{dsh, embed, supervisor};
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
    /// 认证探测结果
    AuthProbe(bool),
    /// 休眠第二步：清 bfcache
    HibernateClear,
    /// 休眠第二步之后：换成可见的「已休眠」占位页
    Sleeped,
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
    Cua(runtime::cua::CuaCmd),
    /// 托盘/Dock 要求显示
    Show,
    /// 退出
    Quit,
    /// CUA 动作（后台解析会话日志得来的，用于左上角预览浮窗）
    CuaPreview(runtime::cua_feed::CuaEvent),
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
    // 信号处理器里只做 async-signal-safe 的事：kill 进程组
    let pgid = supervisor::pgid();
    if pgid > 0 {
        unsafe {
            libc::kill(-pgid, libc::SIGTERM);
        }
    }
    dsh::remove_pidfile();
    unsafe { libc::_exit(0) };
}

fn install_exit_signal_handlers() {
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe {
            libc::signal(sig, on_exit_signal as *const () as libc::sighandler_t);
        }
    }
}

/// `DSH_X_DEBUG=1` 时把 IPC 探测之类的高频日志也打出来（默认静默，避免刷屏）。
/// 左上角 CUA 预览浮窗开关（`DSH_X_PREVIEW=0` 关掉）。
pub fn preview_enabled() -> bool {
    std::env::var("DSH_X_PREVIEW").map(|v| v != "0").unwrap_or(true)
}

pub fn debug() -> bool {
    std::env::var("DSH_X_DEBUG").map(|v| v != "0").unwrap_or(false)
}

pub fn stamp() -> String {
    let start = START.get_or_init(std::time::Instant::now);
    format!("+{:>6}ms", start.elapsed().as_millis())
}

/// 把 stdout/stderr 落到 `~/Library/Logs/DSH X/dsh-x.log`。
///
/// 从 Finder / Dock 双击启动没有终端，出问题（比如 dsh 找不到 node 直接 127）
/// 只能靠这个文件排查。超过 2MB 轮转成 `dsh-x.log.1`，只保留一份旧的。
/// `DSH_X_LOG=0` 可以关掉。
fn init_logging() {
    use std::os::unix::io::AsRawFd;

    if std::env::var("DSH_X_LOG").map(|v| v == "0").unwrap_or(false) {
        return;
    }
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
        return;
    };
    let dir = home.join("Library/Logs/DSH X");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("dsh-x.log");
    const LIMIT: u64 = 2 * 1024 * 1024;
    let too_big = std::fs::metadata(&path).map(|m| m.len() > LIMIT).unwrap_or(false);
    if too_big {
        let _ = std::fs::rename(&path, dir.join("dsh-x.log.1"));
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 自检入口：只验内置插件的安装逻辑，不开窗口
    if let Some(target) = std::env::var_os("DSH_X_EMBED_TEST") {
        embed::run_self_test(&target.to_string_lossy());
    }
    // 自检入口：只验 dsh 可执行文件的解析（模拟 Finder 的窄 PATH）
    if std::env::var_os("DSH_X_RESOLVE_TEST").is_some() {
        eprintln!("[resolve-test] PATH = {:?}", std::env::var("PATH").unwrap_or_default());
        match dsh::resolve_dsh(None) {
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

    // 自检入口：把会话日志里的 CUA 动作解析出来打一遍（不开窗口）
    if std::env::var_os("DSH_X_PREVIEW_DUMP").is_some() {
        match runtime::cua_feed::newest_session_file() {
            Some(p) => {
                eprintln!("[preview-dump] {}", p.display());
                runtime::cua_feed::dump(&p, 20);
            }
            None => eprintln!("[preview-dump] 没有活跃会话"),
        }
        std::process::exit(0);
    }

    init_logging();

    let mut cfg = Config::from_env();

    // 先记下系统里已有的页面进程，之后只统计我们自己新起的
    metrics::snapshot_baseline();

    // 单实例：拿不到锁就把已有实例叫到前面来，然后退出
    let _lock = match single_instance(&cfg) {
        Some(l) => l,
        None => {
            eprintln!("[dsh-x] 已有实例在运行，激活它");
            activate_existing(&cfg);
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
        .with_title("dsh-x")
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

    let mut shell = App::new(window, webview, Config::from_env(), tray);

    // CUA 预览浮窗：纯 AppKit（NSVisualEffectView + NSTextField），不起第二个 webview，
    // 因此没有额外的 WebContent 进程。数据来自会话日志 + attachment，不碰 TCC。
    #[cfg(target_os = "macos")]
    let mut preview = {
        use tao::platform::macos::WindowExtMacOS;
        let ns = shell.window.ns_window() as *mut objc2::runtime::AnyObject;
        if preview_enabled() {
            app::preview::Preview::new(ns)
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
        if let Some(p) = std::env::var("DSH_X_PREVIEW_PID")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
        {
            pv.set_live(Some(p));
            preview_at = pv.next_tick();
        }
    }

    // 自检：把会话日志里最后一条带图的动作回放进浮窗（不依赖真实 cua 调用）
    #[cfg(target_os = "macos")]
    if preview.is_some() && std::env::var_os("DSH_X_PREVIEW_DEMO").is_some() {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            let Some(path) = runtime::cua_feed::newest_session_file() else {
                return;
            };
            let evs = runtime::cua_feed::replay_last(&path, 400);
            let pick = evs
                .iter()
                .rev()
                .find(|e| e.image.is_some())
                .cloned()
                .or_else(|| evs.last().cloned());
            if let Some(ev) = pick {
                eprintln!("[dsh-x] demo 回放: {}", ev.title);
                let _ = p.send_event(UserEvent::CuaPreview(ev));
            }
        });
    }

    #[cfg(target_os = "macos")]
    if preview.is_some() {
        let p = proxy.clone();
        std::thread::spawn(move || {
            let mut feed = runtime::cua_feed::Feed::new();
            loop {
                std::thread::sleep(Duration::from_millis(300));
                for ev in feed.poll() {
                    if p.send_event(UserEvent::CuaPreview(ev)).is_err() {
                        return;
                    }
                }
            }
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
        eprintln!("[dsh-x] static mode：不启动 dsh");
    } else {
        // 打包成 .app 时自带插件：profile 里没有才装，装不下就算了，不能挡住启动
        if let Some(msg) = embed::prepare("web") {
            eprintln!("[dsh-x] {msg}");
        }
        supervisor::start(
            shell.cfg.port,
            shell.base(),
            shell.cfg.bin.clone(),
            shell.cfg.host.clone(),
            proxy.clone(),
        );
    }

    let hibernate_after = Duration::from_secs(shell.cfg.hibernate_secs);

    // 两个计时器：隐藏多久卸页面 / 隐藏多久停 dsh
    let mut hibernate_at: Option<Instant> = None;
    // 「开发者功能」上次触发时间：辅助功能路径会重复派发，见下方的去抖
    let mut dev_toggle_at: Option<Instant> = None;
    // 渲染进程看门狗：每 20s 摸一下页面进程
    let mut health_started = false;
    let mut watch_at = Some(Instant::now() + Duration::from_secs(20));
    let watch_interval = Duration::from_secs(20);

    println!("[dsh-x] pid={} base={}", std::process::id(), shell.base());

    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS;
        let wk = objc2::rc::Retained::as_ptr(&shell.webview.webview()) as *const _ as *mut std::ffi::c_void;
        metrics::set_webview(wk);
        if let Some(pid) = metrics::page_pid_from_webview(wk) {
            eprintln!("[dsh-x] page pid={pid}");
            metrics::set_page_pid(pid);
        }
        // 环境变量开头的默认值：DSH_X_DEVTOOLS / DSH_X_DEV 给了就先生效，
        // 之后仍可用「工具 → 开发者」随时勾掉。
        if cfg.devtools || std::env::var_os("DSH_X_DEV").is_some() {
            platform::devtools::set_enabled(true);
            menu::set_dev_checked(true);
        }
    }

    // 探针：打印 WKWebView 上哪些私有 selector 可用（研究用，DSH_X_PROBE=1）
    if std::env::var("DSH_X_PROBE").is_ok() {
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
            eprintln!("[dsh-x] auto-hide after {secs}s");
            let _ = p.send_event(UserEvent::AutoHide);
        });
    }
    if let Some(secs) = shell.cfg.autoshow_secs {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            eprintln!("[dsh-x] auto-show after {secs}s");
            let _ = p.send_event(UserEvent::Show);
        });
    }
    if shell.cfg.metrics {
        let port = shell.cfg.port;
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(10));
            eprintln!("[dsh-x] {}", metrics::sample(port));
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
                            shell.cfg.port,
                            Duration::from_secs(shell.cfg.health_secs),
                            proxy.clone(),
                        );
                    }
                }
                UserEvent::Failed(f) => {
                    shell.ui = app::Ui::Error(Failure {
                        code: f.code,
                        detail: f.detail.clone(),
                    });
                    shell.show_error(f);
                }
                UserEvent::Status(s) => eprintln!("[dsh-x] {s}"),
                UserEvent::Reusing => {
                    eprintln!("[dsh-x] 复用已存在的 dsh");
                    shell.reuse_mode = true;
                }
                UserEvent::Spawning => {
                    eprintln!("[dsh-x] 正在拉起 dsh");
                    shell.reuse_mode = false;
                }
                UserEvent::Waiting => eprintln!("[dsh-x] dsh 已监听，等待 token"),
                UserEvent::PageLoaded(url) => {
                    // 只对「真的加载了本地服务页面」的完成事件做认证探测；
                    // 我们自己的占位页（about:/data:）也会触发 PageLoaded。
                    let is_local_http = url.starts_with("http://127.0.0.1")
                        || url.starts_with("http://localhost");
                    if shell.reuse_mode && is_local_http && !url.contains("token=") {
                        shell.probe_auth(&proxy);
                    }
                    // 页面起来之后 WKContentView 才建出来，这时才谈得上改右键菜单
                    #[cfg(target_os = "macos")]
                    if let Some(pv) = preview.as_mut() {
                        // 方案 1：导航完成后 WebView 会重排层级，把预览框重提到最上层
                        pv.reassert();
                    }
                    #[cfg(target_os = "macos")]
                    if is_local_http {
                        use tao::platform::macos::WindowExtMacOS;
                        let ns = shell.window.ns_window() as *mut objc2::runtime::AnyObject;
                        chrome::strip_context_menu_reload(ns);
                    }
                }
                UserEvent::AuthProbe(true) => {
                    eprintln!("[dsh-x] 复用失败（页面要求认证），改为自己拉起 dsh");
                    // 端口上如果蹲着一个孤儿 dsh，先回收（只杀确认是 dsh 的）
                    if dsh::reclaim_port(shell.cfg.port) {
                        eprintln!("[dsh-x] 已回收端口上的旧 dsh");
                    }
                    shell.show_loading();
                    supervisor::start(
                        shell.cfg.port,
                        shell.base(),
                        shell.cfg.bin.clone(),
                        shell.cfg.host.clone(),
                        proxy.clone(),
                    );
                }
                UserEvent::AuthProbe(false) => eprintln!("[dsh-x] 复用成功（无需认证）"),
                #[cfg(target_os = "macos")]
                UserEvent::TrayMenu => crate::platform::mac::pop_menu(),
                UserEvent::HibernateClear => shell.clear_bfcache(),
                UserEvent::Sleeped => shell.show_sleep(),
                UserEvent::RendererDead => shell.on_renderer_dead(),
                // 网页里按下顶部留白带/标题区：交给系统做原生拖动。
                // WKWebView 不实现 -webkit-app-region，只能这样补。
                UserEvent::DragWindow => {
                    if let Err(e) = shell.window.drag_window() {
                        eprintln!("[dsh-x] 拖动窗口失败: {e}");
                    }
                }
                UserEvent::DumpLights => {
                    chrome::dump_traffic_lights(&shell.window, "3s复查");
                    if std::env::var_os("DSH_X_DEBUG_CHROME").is_some() {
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
                    eprintln!("[dsh-x] 用户点重试");
                    shell.renderer_retried = false;
                    shell.show_loading();
                    supervisor::start(
                        shell.cfg.port,
                        shell.base(),
                        shell.cfg.bin.clone(),
                        shell.cfg.host.clone(),
                        proxy.clone(),
                    );
                }
                UserEvent::Reload => {
                    // 页面自己刷新一次就够了，不重建 webview（重建必泄漏 WebContent 进程）
                    eprintln!("[dsh-x] 用户点刷新");
                    if let Err(e) = shell.webview.reload() {
                        eprintln!("[dsh-x] 刷新失败: {e}");
                    }
                }
                UserEvent::Cua(cmd) => {
                    runtime::cua::handle(&shell.webview, cmd);
                }
                UserEvent::Show => {
                    eprintln!("[dsh-x] {} Show 事件", stamp());
                    hibernate_at = None;
                    shell.wake(&proxy);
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
                        // 日志里翻出来的旧事件可能指向已经退出的进程，先探活。
                        if app::preview::live_enabled() {
                            if let Some(pid) = ev.pid.filter(|p| unsafe {
                                libc::kill(*p, 0) == 0
                            }) {
                                pv.set_live(Some(pid));
                            }
                        }
                        preview_at = pv.next_tick();
                    }
                    let _ = &ev;
                }
                UserEvent::AutoHide => {
                    eprintln!("[dsh-x] {} AutoHide 事件", stamp());
                    shell.hide();
                    if let Some(pv) = preview.as_mut() {
                        pv.hide_now();
                    }
                    preview_at = None;
                    let now = Instant::now();
                    hibernate_at = Some(now + hibernate_after);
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
                eprintln!("[dsh-x] {} 关窗 -> 隐藏", stamp());
                shell.hide();
                if let Some(pv) = preview.as_mut() {
                    pv.hide_now();
                }
                preview_at = None;
                hibernate_at = Some(Instant::now() + hibernate_after);
            }
            // 点 Dock 图标 → 恢复
            Event::Reopen { .. } => {
                eprintln!("[dsh-x] {} Reopen 事件", stamp());
                hibernate_at = None;
                shell.wake(&proxy);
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
                                eprintln!("[dsh-x] {} 托盘退出", stamp());
                                // 先收掉 dsh 子进程组再退：直接从菜单退不能
                                // 依赖 tao 的下一次循环，隐藏状态下也保证干净退出
                                supervisor::stop();
                                *control_flow = ControlFlow::Exit;
                                std::process::exit(0);
                            }
                        }
                    } else if ev.id.0 == menu::COPY_REMOTE_URL {
                        menu::copy_remote_url();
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
                        platform::devtools::copy_diagnostics();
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
                        hibernate_at = None;
                        if !shell.window.is_visible() {
                            shell.hibernate_page();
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
                eprintln!("[dsh-x] loop destroyed");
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
    let path = cfg.data_dir.join("instance.lock");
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
    let _ = std::fs::write(cfg.data_dir.join("instance.pid"), std::process::id().to_string());
    Some(file)
}

/// 把已有实例叫到前台（NSRunningApplication activate）
fn activate_existing(cfg: &Config) {
    let Ok(s) = std::fs::read_to_string(cfg.data_dir.join("instance.pid")) else {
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

// ---------------------------------------------------------------- App Nap

static ACTIVITY: once_cell::sync::OnceCell<usize> = once_cell::sync::OnceCell::new();

/// 隐藏后定时器会被系统推迟甚至吞掉（P0 实测），拿一个 activity token 抵消
fn begin_activity() {
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSString;
    ACTIVITY.get_or_init(|| unsafe {
        let cls = objc2::class!(NSProcessInfo);
        let info: *mut AnyObject = objc2::msg_send![cls, processInfo];
        let reason = NSString::from_str("dsh-x lifecycle timers must not be throttled");
        // NSActivityUserInitiatedAllowingIdleSystemSleep
        let opts: usize = 0x00FF_FFFF;
        let token: *mut AnyObject =
            objc2::msg_send![info, beginActivityWithOptions: opts, reason: &*reason];
        token as usize
    });
}

// ---------------------------------------------------------------- 兜底清理

/// ⌘Q 走的是 NSApp terminate，可能绕过 EventLoop；用 atexit + 信号兜住
fn install_cleanup_hooks() {
    extern "C" fn at_exit() {
        supervisor::kill_group();
    }
    extern "C" fn on_signal(sig: libc::c_int) {
        // 信号上下文里只做 async-signal-safe 的事：给 dsh 进程组发 SIGTERM，
        // 然后恢复默认处理并重新抛出，让本进程照常退出。
        let pgid = supervisor::pgid();
        unsafe {
            if pgid > 0 {
                libc::kill(-pgid, libc::SIGTERM);
            }
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }
    unsafe {
        libc::atexit(at_exit);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, on_signal as *const () as libc::sighandler_t);
    }
}
