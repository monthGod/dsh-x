//! 窗口与生命周期中枢：三态 UI、导航策略、隐藏/休眠、重试。
//!
//! 关键约束（P0 实测得出）：
//!   - **永不重建 webview**：重建必泄漏一个 WebContent 进程（旧进程永不回收）。
//!   - 释放页面内存只有两条路：`about:blank` 卸页面（3–5 分钟后回收）+ 停 dsh 进程组。
//!   - 强调不存在的 selector 会 SIGABRT，任何 objc 调用前先 respondsToSelector。

use std::time::{Duration, Instant};

use tao::event_loop::EventLoopProxy;
use tao::window::Window;
use wry::{NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, WebView, WebViewBuilder};

use crate::host::config::Config;
use crate::support::errors::{Code, Failure};
use crate::app::pages;
use crate::{app::tray, host::{auth, supervisor}, UserEvent};

/// 三态：加载中 / 已就绪（显示 dsh 页面）/ 出错
#[derive(Debug)]
pub enum Ui {
    Loading,
    Ready,
    Error,
}

pub struct App {
    pub window: Window,
    pub webview: WebView,
    pub ui: Ui,
    pub cfg: Config,
    pub tray: tray::Tray,
    /// 上一次成功导航的 URL（唤醒后重放）
    pub last_url: Option<String>,
    /// 深度休眠停了 dsh，唤醒时必须重新拉起
    /// 复用路径：页面已加载但可能在要认证
    pub auth_probe_armed: bool,
    /// 本次是不是走的复用路径（决定要不要做认证探测）
    pub reuse_mode: bool,
    /// 渲染进程看门狗已经报过一次
    pub renderer_retried: bool,
    /// 页面已经被卸载（进程都退了）。只有这种情况下唤醒才需要重新导航；
    /// 只是把窗口藏起来的话原样亮出来就行，不能重载。
    pub hibernated: bool,
    /// 待你处理的会话数（页面报送）：完成未读 + 等你回答。Dock 角标用它。
    pub unread: usize,
    /// 正在跑的会话数（页面报送）：>0 时推迟休眠。
    pub busy: usize,
    /// busy 从 0 变正的时刻：推迟同时长有上限（不能因为有长任务永不休眠）。
    pub busy_since: Option<Instant>,
    /// 唤醒后要打开的会话：页面还没就绪时先记着，桥装好了再回放。
    pub pending_open: Option<String>,
    /// 最近一次「需要你」的会话：点 Dock 图标回到窗口时打开它。
    pub last_attention: Option<String>,
}

impl App {
    pub fn new(window: Window, webview: WebView, cfg: Config, tray: tray::Tray) -> Self {
        Self {
            window,
            webview,
            ui: Ui::Loading,
            cfg,
            tray,
            last_url: None,
            auth_probe_armed: false,
            reuse_mode: false,
            renderer_retried: false,
            hibernated: false,
            unread: 0,
            busy: 0,
            busy_since: None,
            pending_open: None,
            last_attention: None,
        }
    }

    pub fn base(&self) -> String {
        self.cfg.base()
    }

    // ---------- 三态渲染：一律 load_html / load_url 在同一 webview 内完成 ----------

    pub fn show_loading(&mut self) {
        self.ui = Ui::Loading;
        let _ = self.webview.load_html(pages::LOADING);
    }

    pub fn show_error(&mut self, f: Failure) {
        eprintln!("[DSH X] error {} -> {}", f.code.as_str(), f.detail);
        let html = pages::error_page(&f);
        let _ = self.webview.load_html(&html);
        self.ui = Ui::Error;
    }

    // ---------- 导航 ----------

    pub fn navigate(&mut self, url: String) {
        eprintln!("[DSH X] {} navigate -> {}", crate::stamp(), auth::redact(&url));
        self.ui = Ui::Ready;
        self.last_url = Some(url.clone());
        self.hibernated = false;
        // 只有复用路径才探认证：自己拉起的 dsh 会先换 cookie 再把 URL 洗掉 token，
        // 那时候 URL 里也没有 token，但那是正常流程，不该探。
        self.auth_probe_armed = self.reuse_mode && !url.contains("token=");
        if let Err(e) = self.webview.load_url(&url) {
            self.show_error(Failure::new(Code::RendererFailed, format!("load_url: {e}")));
        }
    }

    // ---------- 拖拽文件夹 → 添加工作区 ----------

    /// 把拖进窗口的文件夹交给页面里的「添加工作区」接口。
    ///
    /// 页面里的接口由壳自带的 `dshx-workspace-drop` 插件挂出（见 host/bridge.rs）：
    /// `globalThis.__dshxShell.addWorkspace(path)` → `workspaces.create({path})` +
    /// `uiWorkspace.openWorkspace(workspaceId)`。和界面上点「添加工作区」走同一条路。
    ///
    /// 页面还没起来（占位页/错误页/dsh 没带桥）时接口不存在：只记一行日志，
    /// 不弹错误页——拖拽失败不该打断正常使用。
    pub fn add_workspace(&mut self, path: &str) {
        // 先探一下再调用：没有桥时直接返回状态串，日志里能一眼看出原因
        let js = format!(
            "(function() {{\
               var bridge = globalThis.__dshxShell;\
               if (!bridge || typeof bridge.addWorkspace !== 'function') return 'bridge-missing';\
               try {{\
                 bridge.addWorkspace({path}).then(\
                   function (id) {{ console.log('[DSH X] 已添加工作区', id); }},\
                   function (error) {{ console.error('[DSH X] 添加工作区失败', error); }}\
                 );\
                 return 'ok';\
               }} catch (error) {{ return 'threw: ' + error; }}\
             }})()",
            path = crate::support::js::js_str(path),
        );
        let _ = self.webview
            .evaluate_script_with_callback(&js, move |out| {
                eprintln!("[DSH X] 拖入文件夹 → 添加工作区: {out}");
            });
    }

    /// 调试：打印视图树（类名 + 层级），回答「拖拽落在哪一层」。
    #[cfg(target_os = "macos")]
    pub fn dump_views(&self) {
        use tao::platform::macos::WindowExtMacOS;
        let ns = self.window.ns_window() as *mut objc2::runtime::AnyObject;
        crate::platform::drop::dump_content_view(ns);
    }

    // ---------- 消息提醒 ----------

    /// 页面是不是真的活着。不能只看 `ui`：休眠之后 `ui` 仍是 `Ready`，
    /// 但页面进程已经被杀，此时调 JS 什么也回不来。
    pub fn page_alive(&self) -> bool {
        matches!(self.ui, Ui::Ready) && !self.hibernated
    }

    /// 让页面打开某个会话。
    ///
    /// 走页面里的提醒桥 `globalThis.__dshxNotify.openSession(id)`（见
    /// plugins/dshx-notify/client.js），底层是 `uiWorkspace.openSession`。
    /// 桥不在（页面没起来/插件没挂上）时返回 false，由调用方决定是丢弃
    /// 还是留到 `BridgeReady` 再回放。
    pub fn open_session(&self, session_id: &str) -> bool {
        let js = format!(
            "(function() {{\
               var bridge = globalThis.__dshxNotify;\
               if (!bridge || typeof bridge.openSession !== 'function') return 'bridge-missing';\
               try {{\
                 bridge.openSession({id}).then(\
                   function (ok) {{ console.log('[DSH X] 打开提醒会话', ok); }},\
                   function (error) {{ console.error('[DSH X] 打开提醒会话失败', error); }}\
                 );\
                 return 'ok';\
               }} catch (error) {{ return 'threw: ' + error; }}\
             }})()",
            id = crate::support::js::js_str(session_id),
        );
        match self.webview.evaluate_script_with_callback(&js, move |out| {
            eprintln!("[DSH X] 打开提醒会话: {out}");
        }) {
            Ok(_) => true,
            Err(e) => {
                eprintln!("[DSH X] 打开提醒会话失败: {e}");
                false
            }
        }
    }

    /// 非 macOS 上没有可打印的视图树。
    #[cfg(not(target_os = "macos"))]
    pub fn dump_views(&self) {}

    /// 给窗口里的所有 web 视图装上「拖拽文件夹」拦截（幂等，页面重排后再调一次）。
    #[cfg(target_os = "macos")]
    pub fn rescan_drop(&mut self) -> bool {
        use tao::platform::macos::WindowExtMacOS;

        // 从窗口的 contentView 起往下装，而不是只装 webview 子树：实测
        // webview 的子视图里没有 WKContentView，拖拽可能落在 wry 自己的
        // 容器视图（WryWebViewParent）上——只装 webview 会一行日志都没有。
        let wk: *mut objc2::runtime::AnyObject =
            self.window.ns_window() as *mut objc2::runtime::AnyObject;
        let wk: *mut objc2::runtime::AnyObject = unsafe {
            let content: *mut objc2::runtime::AnyObject = objc2::msg_send![wk, contentView];
            if content.is_null() { wk } else { content }
        };
        // 只给 WebKit 的拖拽目的地包一层，顺手记下路径
        crate::platform::drop::intercept_drag_destination(wk)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn rescan_drop(&mut self) -> bool {
        false
    }

    /// 复用路径的认证探测：页面若停在「authentication required」就回落到自己拉起
    pub fn probe_auth(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        if !self.auth_probe_armed {
            return;
        }
        self.auth_probe_armed = false;
        let js = "document.body ? document.body.innerText.slice(0,200) : ''";
        let p = proxy.clone();
        let _ = self.webview.evaluate_script_with_callback(js, move |out| {
            let hit = out.to_lowercase().contains("authentication required");
            let _ = p.send_event(UserEvent::AuthProbe(hit));
        });
    }

    // ---------- 休眠 ----------

    /// 第一阶段：卸载页面（壳还在，dsh 还在跑）
    pub fn hibernate_page(&mut self) {
        eprintln!("[DSH X] hibernate: 卸载页面 -> about:blank");
        self.hibernated = true;
        let _ = self.webview.load_url("about:blank");
        // 只卸载页面、不换占位页：窗口本身已经藏起来了，再加载一页只会
        // 多留一个渲染进程。2s 是等页面真的卸完——否则物理内存还没还回去，
        // back/forward 里也仍压着上一页的整份快照。
        let p = crate::proxy();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2000));
            // 只有让页面进程消失，物理内存才真的还给系统：
            // about:blank 只把脏页压缩/换出（实测 RSS 59MB 但 footprint 仍 427MB）。
            #[cfg(target_os = "macos")]
            crate::support::metrics::kill_page_process();
            if let Some(p) = p {
                let _ = p.send_event(UserEvent::HibernateClear);
            }
        });
    }

    /// 清 back/forward 缓存：不然后退栈里那份页面仍占着内存
    pub fn clear_bfcache(&mut self) {
        #[cfg(target_os = "macos")]
        unsafe {
            use objc2::runtime::AnyObject;
            use wry::WebViewExtMacOS;
            let wk = self.webview.webview();
            let caught = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                let bfl: *mut AnyObject = objc2::msg_send![&*wk, backForwardList];
                if bfl.is_null() {
                    return;
                }
                let responds: bool = objc2::msg_send![bfl, respondsToSelector: objc2::sel!(_clear)];
                if responds {
                    let _: () = objc2::msg_send![bfl, _clear];
                    eprintln!("[DSH X] backForwardList._clear ok");
                }
            }));
            if let Err(e) = caught {
                eprintln!("[DSH X] _clear raised: {e:?}");
            }
        }
    }

    // ---------- 唤醒 ----------

    pub fn wake(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        // 黄色按钮最小化过的话要先还原，否则点了不出窗口
        if self.window.is_minimized() {
            self.window.set_minimized(false);
        }
        self.window.set_visible(true);
        // 每次显隐都会让 AppKit 重新布局标题栏，红绿灯要跟着摆回去
        #[cfg(target_os = "macos")]
        crate::app::chrome::reposition_silent(&self.window);
        self.window.set_focus();
        self.tray.set_visible(true);

        // dsh 没在跑（崩溃、或被杀）才重拉；否则直接重放上次的带 token 的 URL
        if auth::probe(&self.base()) != auth::Probe::Http {
            self.show_loading();
            // 上一次启动还没结束（还在等 3380 起来）就别再拉一个：
            // 两个抢端口反而两个都起不来（见 supervisor.rs 的 IN_FLIGHT）
            if supervisor::busy() {
                eprintln!("[DSH X] wake: 启动还在进行，等它，不再重复拉起");
                return;
            }
            eprintln!("[DSH X] wake: dsh 不在，重新拉起");
            supervisor::start(
                self.cfg.port,
                self.base(),
                self.cfg.bin.clone(),
                self.cfg.host.clone(),
                self.cfg.remote.clone(),
                proxy.clone(),
            );
            return;
        }
        // 只有页面真的被卸载过才需要重新导航。
        // 关窗后短时间再打开（页面还活着）就只是把窗口亮出来，页面状态原样保留。
        if !self.hibernated {
            eprintln!("[DSH X] wake: 页面还在，直接显示，不重载");
            return;
        }
        self.hibernated = false;
        if let Some(url) = self.last_url.clone() {
            self.navigate(url);
        }
    }

    pub fn hide(&mut self) {
        eprintln!("[DSH X] {} hide()", crate::stamp());
        self.window.set_visible(false);
    }

    // ---------- 渲染进程自愈 ----------

    /// 看门狗报死：只重载一次；再死就上错误页（不重建 webview）
    pub fn on_renderer_dead(&mut self) {
        if self.renderer_retried {
            self.show_error(Failure::new(Code::RendererFailed, "页面进程反复终止"));
            return;
        }
        self.renderer_retried = true;
        eprintln!("[DSH X] 渲染进程终止，静默重载一次");
        if let Some(url) = self.last_url.clone() {
            let _ = self.webview.load_url(&url);
        } else {
            self.show_loading();
        }
    }
}

/// 建 webview：所有 handler 都在这里一次性装好（webview 永不重建）
pub fn build_webview(window: &Window, cfg: &Config, proxy: EventLoopProxy<UserEvent>) -> wry::Result<WebView> {
    let p_nav = proxy.clone();
    let p_ipc = proxy.clone();
    // 拖动要同步调 AppKit，闭包里得拿着窗口指针
    #[cfg(target_os = "macos")]
    let ns_ptr = {
        use tao::platform::macos::WindowExtMacOS;
        window.ns_window() as usize
    };
    let nav_host = cfg.host.clone();
    let nav_host2 = cfg.host.clone();

    let mut builder = WebViewBuilder::new()
        .with_html(pages::LOADING)
        .with_devtools(cfg.devtools)
        // 桌面壳的「启动后注入」：<html data-platform="darwin"> + NEXT 的 window-controls 样式
        .with_initialization_script(crate::app::chrome::init_script())
        .with_initialization_script(crate::app::chrome::cua_script())
        // Electron <webview> 的替代：window.dshDesktop + 自定义元素
        .with_initialization_script(include_str!("../../assets/guest-bridge.js"))
        // 远程访问配置弹层：FIFO 表单，菜单「工具 → 远程配置…」唤起
        .with_initialization_script(include_str!("../../assets/js/remote-settings.js"))
        // 页面浮层监视器：设置对话框/弹出菜单和 guest 重叠时让 guest 让位。
        // 原生子视图永远盖在页面之上，不这么做对话框会被切掉一半（Electron
        // 里 <webview> 是 DOM 元素，z-index 天然能压住它）。
        .with_initialization_script(include_str!("../../assets/overlay-watch.js"))
        // 自检：DSH_X_GUEST_SMOKE=1 时在真页面里跑一遍 <webview> 往返
        .with_initialization_script(if crate::support::env::flag("DSH_X_GUEST_SMOKE") {
            crate::platform::guest::smoke_script()
        } else {
            ""
        })
        // macOS 14+：视图不可见时挂起页面进程（省 CPU，也帮内存）
        .with_background_throttling(wry::BackgroundThrottlingPolicy::Suspend)
        // 外链交给系统浏览器，webview 内一律拒绝
        .with_navigation_handler(move |url: String| {
            if is_internal(&url, nav_host.as_deref()) {
                return true;
            }
            eprintln!("[DSH X] 外链交给系统浏览器: {url}");
            let _ = std::process::Command::new("open").arg(&url).spawn();
            let _ = &p_nav;
            false
        })
        // window.open 一律拒绝并外开
        .with_new_window_req_handler(move |url: String, _features| {
            if is_internal(&url, nav_host2.as_deref()) {
                return NewWindowResponse::Allow;
            }
            let _ = std::process::Command::new("open").arg(&url).spawn();
            NewWindowResponse::Deny
        })
        // 错误页的「重试」按钮走这里
        .with_ipc_handler(move |req| {
            let body = req.body().to_string();
            // 页面浮层监视器：只报矩形，让位逻辑在 guest.rs
            if crate::platform::guest::handle_overlay_ipc(&body) {
                return;
            }
            // guest 桥（<webview> 模拟）的消息在这里分流；探测日志只在 DSH_X_DEBUG=1 时打
            if crate::platform::guest::handle_ipc(&body) || crate::platform::guest::handle_smoke_ipc(&body) {
                if crate::debug() {
                    eprintln!("[DSH X] ipc(guest): {body}");
                }
                return;
            }
            if crate::debug() {
                eprintln!("[DSH X] ipc: {body}");
            }
            // CUA 授权助手（「系统权限」页里的那块面板）
            if let Some(cmd) = crate::cua::helper::CuaCmd::parse(&body) {
                let _ = p_ipc.send_event(UserEvent::Cua(cmd));
                return;
            }
            // CUA 预览：页内插件把会话事件原样送上来（一行一个 JSON，与日志行同形）。
            // 解析失败或不是动作就静静丢掉——页面版本可能比壳新/旧。
            if let Some(rest) = body.trim_start().strip_prefix("dshx:cua:") {
                if let Some(ev) = crate::cua::feed::parse_event(rest) {
                    let _ = p_ipc.send_event(UserEvent::CuaPreview(ev));
                }
                return;
            }
            // 页面 drop 里问「这次拖的是哪个文件夹」：路径由原生拦截记下，
            // 这里只排一个事件回主循环，顺手把它取出来交给工作区。
            if body.contains("dshx:dropfolder") {
                let _ = p_ipc.send_event(UserEvent::DropFromPage);
                return;
            }
            if body.contains("dshx:retry") {
                let _ = p_ipc.send_event(UserEvent::Retry);
            }
            // 消息提醒：页面把「需要你」的时刻、待处理数、在跑数报上来。
            // 前缀必须在这条链里先认，别掉进下面的日志分支。
            if let Some(rest) = body.strip_prefix("dshx:attention:") {
                let _ = p_ipc.send_event(UserEvent::Attention(rest.to_string()));
                return;
            }
            if let Some(rest) = body.strip_prefix("dshx:unread:") {
                if let Ok(n) = rest.trim().parse::<usize>() {
                    let _ = p_ipc.send_event(UserEvent::Unread(n));
                }
                return;
            }
            if let Some(rest) = body.strip_prefix("dshx:busy:") {
                if let Ok(n) = rest.trim().parse::<usize>() {
                    let _ = p_ipc.send_event(UserEvent::Busy(n));
                }
                return;
            }
            // 远程配置表单提交：payload 是 JSON，校验、落盘、重启都交给主循环
            if let Some(rest) = body.strip_prefix("dshx:remote:save ") {
                let _ = p_ipc.send_event(UserEvent::RemoteSave(rest.to_string()));
                return;
            }
            if body.starts_with("dshx:bridge-ready") {
                let _ = p_ipc.send_event(UserEvent::BridgeReady);
                return;
            }
            // 页面侧的探针（目前是刷新按钮落位后的真实矩形），调试时打到日志里。
            else if let Some(note) = body.split("dshx:log:").nth(1) {
                eprintln!("[DSH X] page: {note}");
            }
            // 顶部留白带按下 / 双击：WKWebView 不认 -webkit-app-region，只能回调原生。
            // 拖动必须在这里同步做——转成 UserEvent 之后当前事件已经没了。
            else if body.contains("dshx:drag") {
                #[cfg(target_os = "macos")]
                {
                    let r = crate::platform::window::drag_now(ns_ptr);
                    // 鼠标每移动一次都会到这里（type=mouseMoved），只在调试时打
                    if crate::debug() {
                        eprintln!("[DSH X] 拖动: {r}");
                    }
                }
            } else if body.contains("dshx:zoom") {
                let _ = p_ipc.send_event(UserEvent::ZoomWindow);
            } else if body.contains("dshx:reload") {
                let _ = p_ipc.send_event(UserEvent::Reload);
            }
        })
        // 下载落到 ~/Downloads
        .with_download_started_handler(|url: String, path: &mut std::path::PathBuf| {
            let name = url.rsplit('/').next().unwrap_or("download").split('?').next().unwrap_or("download");
            if let Some(home) = std::env::var_os("HOME") {
                *path = std::path::PathBuf::from(home).join("Downloads").join(name);
            }
            eprintln!("[DSH X] download -> {}", path.display());
            true
        })
        // 摄像头/麦克风/剪贴板放行，其余走默认
        .with_permission_handler(|kind: PermissionKind| match kind {
            PermissionKind::Camera | PermissionKind::Microphone | PermissionKind::ClipboardRead => {
                PermissionResponse::Allow
            }
            _ => PermissionResponse::Default,
        });

    // 页面加载完成：只有「不带 token 的复用路径」需要探认证
    let p_load = proxy.clone();
    builder = builder.with_on_page_load_handler(move |event: PageLoadEvent, url: String| {
        if matches!(event, PageLoadEvent::Finished) {
            let _ = p_load.send_event(UserEvent::PageLoaded(url));
        }
    });

    let webview = builder.build(window)?;

    // guest 宿主：拿到主 WKWebView 才能挂子视图
    crate::platform::guest::register_main(&webview);

    // `<input type="file">`：wry 没暴露 runOpenPanel，这里单独补上（见 filedialog.rs）
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS;
        let wk: *mut objc2::runtime::AnyObject = objc2::rc::Retained::as_ptr(&webview.webview())
            as *const _ as *mut _;
        if crate::platform::filedialog::install(wk) {
            eprintln!("[DSH X] file dialog ok");
        } else {
            eprintln!("[DSH X] file dialog 未能接管（上传不可用，其它正常）");
        }
    }

    Ok(webview)
}

/// 什么算「应用内部」：本地回环、`DSH_X_HOST` 绑的那张网卡的地址，
/// 以及我们自己的占位页。
///
/// 远程模式下页面地址是 `http://<网卡 IP>:<port>`，不认它的话首屏会被
/// 当成外链丢给系统浏览器；认证探测也会漏掉这一整类页面。
pub fn is_internal(url: &str, host: Option<&str>) -> bool {
    url.starts_with("http://127.0.0.1")
        || url.starts_with("http://localhost")
        || url.starts_with("http://[::1]")
        || host.is_some_and(|h| url.starts_with(&format!("http://{h}:")) || url.starts_with(&format!("https://{h}:")))
        || url.starts_with("about:")
        || url.starts_with("data:")
        || url.starts_with("blob:")
}

/// 计算下一个计时器
pub fn next_timer(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

/// 渲染进程看门狗：WebView 不是 Send，只能在 UI 线程上按计时器调用。
/// 返回 true 表示页面进程疑似已终止。
pub fn renderer_alive(app: &App) -> bool {
    // 占位页（加载中/休眠）不参与判断，避免误杀
    match app.webview.url() {
        Ok(u) if u.starts_with("about:") || u.starts_with("data:") => true,
        _ => app.webview.evaluate_script("1").is_ok(),
    }
}

/// 去掉标题栏但保留左侧三个按钮：内容视图铺满整个窗口。
#[cfg(target_os = "macos")]
pub fn hide_titlebar(window: &Window) {
    use tao::platform::macos::WindowExtMacOS;
    unsafe {
        let ns = window.ns_window() as *mut objc2::runtime::AnyObject;
        if ns.is_null() {
            return;
        }
        // NSWindowStyleMaskFullSizeContentView = 1 << 15
        let mask: usize = objc2::msg_send![ns, styleMask];
        let _: () = objc2::msg_send![ns, setStyleMask: mask | (1usize << 15)];
        let _: () = objc2::msg_send![ns, setTitlebarAppearsTransparent: objc2::runtime::Bool::YES];
        // NSWindowTitleHidden = 1
        let _: () = objc2::msg_send![ns, setTitleVisibility: 1isize];
        let _: () = objc2::msg_send![ns, setHasShadow: objc2::runtime::Bool::YES];
        eprintln!("[DSH X] 标题栏已隐藏（保留红绿灯）");
    }
}

#[cfg(test)]
mod tests {
    use super::is_internal;

    #[test]
    fn classifies_internal_urls() {
        assert!(is_internal("http://127.0.0.1:3380/", None));
        assert!(is_internal("http://localhost:3380/", None));
        assert!(is_internal("http://[::1]:3380/", None));
        assert!(is_internal("http://10.0.89.102:3380/", Some("10.0.89.102")));
        assert!(is_internal("https://10.0.89.102:3380/", Some("10.0.89.102")));
        assert!(is_internal("about:blank", None));
        assert!(is_internal("data:text/html,x", None));
        assert!(is_internal("blob:http://127.0.0.1/x", None));
        assert!(!is_internal("https://example.com/", None));
        assert!(!is_internal("http://10.0.89.103:3380/", Some("10.0.89.102")));
        assert!(!is_internal("https://deepseek.com/", None));
    }
}
