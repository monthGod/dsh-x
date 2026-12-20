//! Electron `<webview>` 能力的原生宿主。
//!
//! DSH 桌面版把「官网网页」交给 Electron 的 `<webview>` 标签；壳里没有 Electron，
//! 所以这里用真正的 WKWebView 子视图顶上：
//!   - 页面里的 `window.dshDesktop` + `<webview>` 元素由 `assets/guest-bridge.js` 提供；
//!   - 两边用 `window.ipc.postMessage`（页面→原生）和 `evaluateJavaScript`（原生→页面）通信；
//!   - guest 自己再注入 `assets/guest-page.js` 把导航/标题/加载状态回传。
//!
//! 所有 ObjC 调用都在 UI 线程（tao 事件循环）上发生，所以状态放在 thread_local 里。

use std::cell::RefCell;
use std::collections::HashMap;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, MainThreadOnly};
use objc2_core_foundation::{CGPoint, CGSize};
use objc2_foundation::{NSRect, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{
    WKScriptMessage, WKScriptMessageHandler, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};

/// 不可见 guest 被挪到的 x 座标：远离任何窗口，保证它不在命中链上。
const OFF_WINDOW_X: f64 = -60000.0;

/// 页面给的矩形（CSS px，视口左上角原点）。
#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub visible: bool,
}

struct Guest {
    view: Retained<WKWebView>,
    /// 已经加载过的地址，避免重复 load
    #[allow(dead_code)]
    loaded: Option<String>,
    /// 页面最近一次给的矩形（CSS px）。浮层让位后要靠它把位置放回来，
    /// 所以必须自己记一份，不能只依赖下一次 IPC。
    rect: Rect,
}

#[derive(Default)]
struct State {
    main: Option<Retained<WKWebView>>,
    /// 脚本消息处理器（页面里所有 guest 共用一个实例）
    handler: Option<Retained<DshxHandler>>,
    guests: HashMap<String, Guest>,
    next_lease: u64,
    /// 页面自己画在最上层的浮层并集矩形（设置对话框、弹出菜单…）。
    /// 和 guest 矩形重叠时必须让位：原生子视图永远盖在页面上，
    /// 不然 Electron 里 z-index 能压住 <webview> 的对话框会被切掉一半。
    overlay: Option<Rect>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

// ---------------- 脚本消息处理器 ----------------

define_class!(
    // SAFETY: NSObject 没有子类化约束；本类不实现 Drop。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DshxGuestHandler"]
    struct DshxHandler;

    unsafe impl NSObjectProtocol for DshxHandler {}

    // 协议方法必须写在协议 impl 里，objc2 的调试断言据此校验
    unsafe impl WKScriptMessageHandler for DshxHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            let body = unsafe { message.body() };
            let name = unsafe { message.name() }.to_string();
            let Some(text) = body.downcast_ref::<NSString>() else {
                return;
            };
            let text = text.to_string();
            // 用「哪个 webview 发来的」认领 guest
            let source = unsafe { message.webView() };

            // 顶部留白带的拖动/双击缩放：必须在这一刻同步做。等回到事件循环时
            // NSApp.currentEvent 已经是 nil，performWindowDragWithEvent: 会空转。
            if name == "dshxDrag" || name == "dshxZoom" {
                if let Some(view) = source.as_deref() {
                    drag_or_zoom(view, &name);
                }
                return;
            }

            let lease = source.as_deref().and_then(lease_of_view);
            if std::env::var_os("DSH_X_GUEST_SMOKE").is_some() {
                eprintln!("[trace] {name} lease={lease:?} {text}");
            }
            let Some(lease) = lease else {
                return;
            };
            if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
                let limit = if text.contains("\"name\":\"probe\"") { 8000 } else if text.contains("unsupported") || text.contains("\"error\"") { 700 } else { 160 };
                let brief: String = text.chars().take(limit).collect();
                let tag = if text.contains("unsupported") { " [UNSUPPORTED]" } else { "" };
                eprintln!("[gte] {name} lease={lease}{tag} {brief}");
            }
            dispatch_message(&lease, &name, &text);
        }
    }
);

impl DshxHandler {
    fn new(mtm: objc2::MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        unsafe { objc2::msg_send![this, init] }
    }
}

fn handler() -> Option<Retained<DshxHandler>> {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if st.handler.is_none() {
            let mtm = objc2::MainThreadMarker::new()?;
            st.handler = Some(DshxHandler::new(mtm));
        }
        st.handler.clone()
    })
}

/// guest 顶部留白带的窗口拖动 / 双击缩放。
///
/// 只在 `WKScriptMessageHandler` 的同栈回调里有效：这里 `msg_send![view, window]`
/// 拿到的是当前窗口，`chrome::drag_now` 再取 `NSApp.currentEvent`（就是这次 mousedown）。
fn drag_or_zoom(view: &WKWebView, name: &str) {
    use objc2::runtime::AnyObject;
    unsafe {
        let win: *mut AnyObject = msg_send![view, window];
        if win.is_null() {
            return;
        }
        if name == "dshxDrag" {
            let r = crate::app::chrome::drag_now(win as usize);
            if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
                eprintln!("[gte] guest 拖动: {r}");
            }
        } else {
            // 双击标题栏的标准行为：zoom，不是最大化
            let _: () = msg_send![win, zoom: std::ptr::null::<AnyObject>()];
        }
    }
}

fn lease_of_view(view: &WKWebView) -> Option<String> {
    let ptr = view as *const WKWebView as usize;
    STATE.with(|s| {
        s.borrow()
            .guests
            .iter()
            .find(|(_, g)| (&*g.view) as *const WKWebView as usize == ptr)
            .map(|(lease, _)| lease.clone())
    })
}

// ---------------- 对外接口 ----------------

/// 主 webview 建好后登记：后面所有「原生→页面」都要用到它。
pub fn register_main(webview: &wry::WebView) {
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS;
        // WryWebView 是 WKWebView 的子类，指针强转安全
        let wk = webview.webview();
        let wk_ptr = Retained::as_ptr(&wk) as *mut AnyObject as *mut WKWebView;
        let retained: Retained<WKWebView> =
            unsafe { Retained::retain(wk_ptr) }.expect("main wkwebview");
        STATE.with(|s| s.borrow_mut().main = Some(retained));
        eprintln!("[dsh-x] guest 宿主就绪（WKWebView 子视图模式）");
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = webview;
    }
}

/// 页面浮层监视器（`assets/overlay-watch.js`）上报的浮层矩形。
///
/// 返回 true 表示这条 IPC 已被消费。载荷：`{"dshxOverlay":{x,y,w,h}}` 或
/// `{"dshxOverlay":null}`（浮层都关掉了）。
pub fn handle_overlay_ipc(body: &str) -> bool {
    // 便宜的先决条件：guest 桥的消息量大，别让每条都走一次 JSON 解析
    if !body.contains("dshxOverlay") {
        thread_local! {
            static SEEN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        // 临时诊断：确认 ipc 通道到底有没有消息进来
        if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
            SEEN.with(|c| c.set(c.get() + 1));
            if SEEN.with(|c| c.get()) <= 3 {
                let head: String = body.chars().take(60).collect();
                eprintln!("[gte] ipc 非浮层: {head}");
            }
        }
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    let Some(field) = value.get("dshxOverlay") else {
        return false;
    };
    if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
        if let Some(dbg) = value.get("dshxOverlayDbg").and_then(|v| v.as_array()) {
            for row in dbg {
                eprintln!("[gte] cand {}", row.as_str().unwrap_or("?"));
            }
        }
    }
    let rect = if field.is_null() {
        None
    } else {
        Some(Rect {
            x: field.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0),
            y: field.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0),
            w: field.get("w").and_then(|v| v.as_f64()).unwrap_or(0.0),
            h: field.get("h").and_then(|v| v.as_f64()).unwrap_or(0.0),
            visible: true,
        })
    };
    if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
        let n = value.get("dshxOverlayN").and_then(|v| v.as_u64()).unwrap_or(0);
        eprintln!("[gte] overlay n={n} {:?}", rect.map(|r| (r.x, r.y, r.w, r.h)));
    }
    set_overlay(rect);
    true
}

/// 记下页面浮层矩形，并让所有和它重叠的 guest 让位/复位。
fn set_overlay(rect: Option<Rect>) {
    let changed = STATE.with(|s| {
        let mut st = s.borrow_mut();
        let same = match (st.overlay, rect) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                (a.x - b.x).abs() < 1.0
                    && (a.y - b.y).abs() < 1.0
                    && (a.w - b.w).abs() < 1.0
                    && (a.h - b.h).abs() < 1.0
            }
            _ => false,
        };
        if same {
            return false;
        }
        st.overlay = rect;
        true
    });
    if !changed {
        return;
    }
    match rect {
        Some(r) => eprintln!(
            "[dsh-x] 页面浮层 {}x{}@{},{}",
            r.w as i64, r.h as i64, r.x as i64, r.y as i64
        ),
        None => eprintln!("[dsh-x] 页面浮层已关闭"),
    }
    // 逐个重算：让位/复位都走 place()，不再依赖下一次 rect IPC
    let (main, targets): (Option<Retained<WKWebView>>, Vec<(Retained<WKWebView>, Rect)>) =
        STATE.with(|s| {
            let st = s.borrow();
            (
                st.main.clone(),
                st.guests.values().map(|g| (g.view.clone(), g.rect)).collect(),
            )
        });
    let Some(main) = main else { return };
    for (view, guest_rect) in targets {
        place(&main, &view, guest_rect, rect);
    }
}

/// 页面来的 IPC：返回 true 表示是我们消费的（调用方不要再当普通 IPC 处理）。
pub fn handle_ipc(body: &str) -> bool {
    // 页面发的是 {"dshx_guest":{...}}：掐掉外层包装，剩下的就是内层对象
    let Some(rest) = body.strip_prefix("{\"dshx_guest\":") else {
        return false;
    };
    let Some(inner) = rest.strip_suffix('}') else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(inner) else {
        eprintln!("[dsh-x] guest ipc 解析失败: {inner}");
        return true;
    };
    let op = value.get("op").and_then(|v| v.as_str()).unwrap_or("");
    let id = value.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
    let args = value.get("args").cloned().unwrap_or(serde_json::Value::Null);

    match op {
        "acquire" => {
            let (lease, partition) = alloc_lease();
            reply(
                id,
                true,
                serde_json::json!({ "lease": lease, "partition": partition }),
                None,
            );
        }
        "release" => {
            destroy_guest(&arg_str(&args, 0));
            reply(id, true, serde_json::Value::Null, None);
        }
        "attach" => {
            let lease = arg_str(&args, 0);
            let rect = arg_rect(&args, 1);
            let src = arg_str(&args, 2);
            attach_guest(&lease, rect, &src);
            reply(id, true, serde_json::Value::Null, None);
        }
        "rect" => {
            update_rect(&arg_str(&args, 0), arg_rect(&args, 1));
            reply(id, true, serde_json::Value::Null, None);
        }
        "load" => {
            load_guest(&arg_str(&args, 0), &arg_str(&args, 1));
            reply(id, true, serde_json::Value::Null, None);
        }
        "eval" => {
            eval_in_guest(&arg_str(&args, 0), &arg_str(&args, 1), id);
        }
        "back" | "forward" | "reload" => {
            navigate_guest(&arg_str(&args, 0), op);
            reply(id, true, serde_json::Value::Null, None);
        }
        "focus" => {
            focus_guest(&arg_str(&args, 0));
            reply(id, true, serde_json::Value::Null, None);
        }
        "clear" => {
            reply(id, true, serde_json::Value::Null, None);
        }
        "detach" => {
            detach_guest(&arg_str(&args, 0));
            reply(id, true, serde_json::Value::Null, None);
        }
        other => {
            eprintln!("[dsh-x] guest ipc 未知操作: {other}");
            reply(id, false, serde_json::Value::Null, Some("unknown op".into()));
        }
    }
    true
}

fn arg_str(args: &serde_json::Value, idx: usize) -> String {
    args.get(idx)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn arg_rect(args: &serde_json::Value, idx: usize) -> Rect {
    let Some(obj) = args.get(idx) else {
        return Rect::default();
    };
    Rect {
        x: obj.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0),
        y: obj.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0),
        w: obj.get("w").and_then(|v| v.as_f64()).unwrap_or(0.0),
        h: obj.get("h").and_then(|v| v.as_f64()).unwrap_or(0.0),
        visible: obj.get("visible").and_then(|v| v.as_bool()).unwrap_or(false),
    }
}

// ---------------- 租约 ----------------

fn alloc_lease() -> (String, String) {
    let n = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.next_lease += 1;
        st.next_lease
    });
    // 所有 guest 共用一个持久 store：官网登录态要跨重启保留
    (format!("dshx-lease-{n}"), "persist:dshx-chat".to_string())
}

// ---------------- guest 生命周期 ----------------

fn attach_guest(lease: &str, rect: Rect, src: &str) {
    if lease.is_empty() {
        return;
    }
    if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
        eprintln!("[gte] attach lease={lease} rect={}x{} at {},{ } src={src}", rect.w, rect.h, rect.x, rect.y);
    }
    let exists = STATE.with(|s| s.borrow().guests.contains_key(lease));
    if !exists {
        let Some(view) = create_guest() else { return };
        STATE.with(|s| {
            s.borrow_mut().guests.insert(
                lease.to_string(),
                Guest {
                    view: view.clone(),
                    loaded: None,
                    rect,
                },
            );
        });
        add_to_main(&view, rect);
        if let Some(url) = normalize_src(src) {
            load_view(&view, &url);
            STATE.with(|s| {
                if let Some(g) = s.borrow_mut().guests.get_mut(lease) {
                    g.loaded = Some(url);
                }
            });
        }
    }
    update_rect(lease, rect);
}

fn create_guest() -> Option<Retained<WKWebView>> {
    let mtm = objc2::MainThreadMarker::new()?;
    let handler = handler()?;
    let config = unsafe { WKWebViewConfiguration::new(mtm) };

    // 持久 store：官网登录态跨重启保留
    let store = unsafe { WKWebsiteDataStore::defaultDataStore(mtm) };
    unsafe { config.setWebsiteDataStore(&store) };

    let ucc = unsafe { config.userContentController() };
    let proto: &ProtocolObject<dyn WKScriptMessageHandler> = ProtocolObject::from_ref(&*handler);
    unsafe {
        ucc.addScriptMessageHandler_name(proto, &NSString::from_str("dshxGuest"));
        ucc.addScriptMessageHandler_name(proto, &NSString::from_str("dshxEval"));
        ucc.addScriptMessageHandler_name(proto, &NSString::from_str("dshxDrag"));
        ucc.addScriptMessageHandler_name(proto, &NSString::from_str("dshxZoom"));
    }

    // guest 顶部留白带的拖动：宿主页面的 chrome-init.js 收不到落在 guest 上的鼠标
    let drag_src = include_str!("../../assets/guest-drag.js");
    unsafe {
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(mtm),
            &NSString::from_str(drag_src),
            WKUserScriptInjectionTime::AtDocumentStart,
            true,
        );
        ucc.addUserScript(&script);
    }

    // guest 内的探针
    let probe_src = include_str!("../../assets/guest-page.js");
    let probe_owned;
    let probe: &str = if std::env::var_os("DSH_X_AUTO_PROBE").is_some() {
        probe_owned = format!("window.__dshxProbe=true;{probe_src}");
        &probe_owned
    } else {
        probe_src
    };
    unsafe {
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(mtm),
            &NSString::from_str(probe),
            WKUserScriptInjectionTime::AtDocumentStart,
            true,
        );
        ucc.addUserScript(&script);
    }

    let view = unsafe {
        WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), NSRect::default(), &config)
    };
    unsafe {
        let _: () = msg_send![&*view, setAllowsBackForwardNavigationGestures: true];
    }
    // 开发者功能开着时，新起的 guest 也要能检查
    crate::platform::devtools::apply_if_enabled(Retained::as_ptr(&view) as *mut AnyObject);
    Some(view)
}

/// 所有活着的 WKWebView 原始指针（宿主 + 各 guest）。
/// 开发者功能开启/关闭时逐个施加，菜单事件本来就在 UI 线程上，拿得到 STATE。
pub fn views() -> Vec<*mut AnyObject> {
    STATE.with(|s| {
        let st = s.borrow();
        let mut out: Vec<*mut AnyObject> = Vec::new();
        if let Some(main) = st.main.as_ref() {
            out.push(Retained::as_ptr(main) as *mut AnyObject);
        }
        for g in st.guests.values() {
            out.push(Retained::as_ptr(&g.view) as *mut AnyObject);
        }
        out
    })
}

fn add_to_main(view: &WKWebView, rect: Rect) {
    let main = STATE.with(|s| s.borrow().main.clone());
    let Some(main) = main else { return };
    let frame = to_view_rect(&main, rect);
    unsafe {
        let _: () = msg_send![&*main, addSubview: &**view];
        let _: () = msg_send![&*view, setFrame: frame];
    }
    let overlay = STATE.with(|s| s.borrow().overlay);
    place(&main, view, rect, overlay);
}

/// 不可见时必须「挪出窗外」，只靠 alpha=0 不够。
///
/// AppKit 的命中测试**不看 alpha**：一块 alpha=0 的视图照样吃掉它覆盖区域里的
/// 所有点击。插件进设置面板时把官网浮层设成不可见，尺寸却回退成整个视口
/// （`client.js` 里 `inSettings` 时 `rect` 的默认值），于是满窗口的透明视图把
/// 每一次点击都截住——弹框关不掉、按钮全无反应，而主线程完全空闲（实测
/// `sample` 全停在 `nextEventMatchingMask`，无死循环、无模态会话）。
///
/// 也不能改用 `setHidden:YES`：插件的准备期本来就把自己那块 div 设成
/// opacity:0，真隐藏会让 WebKit 挂起布局与定时器，官网首页的 React 水合停在
/// 那里，账号行永远长不出来（只能靠重载救回）。所以绘制用 alpha=0、位置挪出
/// 窗口——窗口外的视图不在命中链上，而 WebKit 仍按「可见」对待它。
fn place(main: &WKWebView, view: &WKWebView, rect: Rect, overlay: Option<Rect>) {
    let degenerate = rect.w <= 0.0 || rect.h <= 0.0;
    // 让位：页面上画着和自己重叠的浮层（设置对话框、弹出菜单）。原生子视图
    // 永远盖在页面之上，让位是唯一能让对话框完整显示的办法。
    let yielded = !degenerate && rect.visible && overlay.is_some_and(|o| overlaps(&rect, &o));
    let visible = rect.visible && !yielded;

    // 只在状态切换时打一行，方便从日志核对（含让位）
    thread_local! {
        static LAST: std::cell::Cell<Option<(bool, bool, bool)>> = const { std::cell::Cell::new(None) };
    }
    let now = Some((rect.visible, degenerate, yielded));
    if LAST.with(|l| l.get()) != now {
        LAST.with(|l| l.set(now));
        eprintln!(
            "[dsh-x] guest 显隐 visible={} degenerate={degenerate} yielded={yielded} rect={}x{}@{},{}",
            rect.visible, rect.w as i64, rect.h as i64, rect.x as i64, rect.y as i64
        );
    }

    unsafe {
        let _: () = msg_send![view, setHidden: degenerate];
        // alpha 只跟「插件说是可见吗」走：让位是挪位置，不是变透明，
        // 免得 WebKit 把它当不可见而挂起布局/定时器。
        let alpha: f64 = if rect.visible || degenerate { 1.0 } else { 0.0 };
        let _: () = msg_send![view, setAlphaValue: alpha];

        // 位置每回都按当前状态重算。早先只在「不可见」时挪出窗外、复位却指望
        // 下一次 rect IPC，结果浮层关掉后 guest 留在窗外：聊天区变成一片白底
        // （页面自己的背景），而日志里一切正常——yielded 已回到 false。
        if !degenerate {
            let mut frame = to_view_rect(main, rect);
            if !visible {
                frame.origin.x = OFF_WINDOW_X;
            }
            let _: () = msg_send![view, setFrame: frame];
        }
    }
}

/// 两个矩形是否有实质重叠（纯贴边不算）。
fn overlaps(a: &Rect, b: &Rect) -> bool {
    let x = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let y = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    x > 1.0 && y > 1.0
}

fn update_rect(lease: &str, rect: Rect) {
    if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
        eprintln!("[gte] rect lease={lease} {}x{} at {},{ }", rect.w, rect.h, rect.x, rect.y);
    }
    let main = STATE.with(|s| s.borrow().main.clone());
    let Some(main) = main else { return };
    let (view, overlay) = STATE.with(|s| {
        let mut st = s.borrow_mut();
        let overlay = st.overlay;
        match st.guests.get_mut(lease) {
            Some(g) => {
                g.rect = rect;
                (Some(g.view.clone()), overlay)
            }
            None => (None, overlay),
        }
    });
    let Some(view) = view else { return };
    // frame 由 place() 统一算：退化尺寸（0×0）时它只隐藏、不缩放——页面把浮层
    // 收起来时若真把 WKWebView 缩成 0，innerWidth 会归零，官网按几何校验账号行
    // 的逻辑全部失败，插件就报「识别失败」。
    place(&main, &view, rect, overlay);
}

fn detach_guest(lease: &str) {
    let view = STATE.with(|s| s.borrow().guests.get(lease).map(|g| g.view.clone()));
    let Some(view) = view else { return };
    unsafe {
        let _: () = msg_send![&*view, setHidden: true];
        let _: () = msg_send![&*view, removeFromSuperview];
    }
}

fn destroy_guest(lease: &str) {
    detach_guest(lease);
    STATE.with(|s| s.borrow_mut().guests.remove(lease));
}

fn focus_guest(lease: &str) {
    let view = STATE.with(|s| s.borrow().guests.get(lease).map(|g| g.view.clone()));
    let Some(view) = view else { return };
    let main = STATE.with(|s| s.borrow().main.clone());
    let Some(main) = main else { return };
    unsafe {
        let window: *mut AnyObject = msg_send![&*main, window];
        if !window.is_null() {
            let _: () = msg_send![window, makeFirstResponder: &*view];
        }
    }
}

fn load_guest(lease: &str, url: &str) {
    if url.is_empty() {
        return;
    }
    let view = STATE.with(|s| s.borrow().guests.get(lease).map(|g| g.view.clone()));
    let Some(view) = view else { return };
    load_view(&view, url);
    STATE.with(|s| {
        if let Some(g) = s.borrow_mut().guests.get_mut(lease) {
            g.loaded = Some(url.to_string());
        }
    });
}

fn load_view(view: &WKWebView, url: &str) {
    let Some(nsurl) = NSURL::URLWithString(&NSString::from_str(url)) else {
        eprintln!("[dsh-x] guest 地址非法: {url}");
        return;
    };
    let req = NSURLRequest::requestWithURL(&nsurl);
    unsafe {
        let _: *mut AnyObject = msg_send![view, loadRequest: &*req];
    }
}

fn navigate_guest(lease: &str, op: &str) {
    let view = STATE.with(|s| s.borrow().guests.get(lease).map(|g| g.view.clone()));
    let Some(view) = view else { return };
    unsafe {
        match op {
            "back" => {
                let _: () = msg_send![&*view, goBack];
            }
            "forward" => {
                let _: () = msg_send![&*view, goForward];
            }
            _ => {
                let _: () = msg_send![&*view, reload];
            }
        }
    }
}

fn eval_in_guest(lease: &str, code: &str, rid: u64) {
    let view = STATE.with(|s| s.borrow().guests.get(lease).map(|g| g.view.clone()));
    let Some(view) = view else {
        reply(
            rid,
            false,
            serde_json::Value::Null,
            Some("guest not found".into()),
        );
        return;
    };
    let script = eval_wrapper(code, rid);
    unsafe {
        let js = NSString::from_str(&script);
        let _: () = msg_send![
            &*view,
            evaluateJavaScript: &*js,
            completionHandler: std::ptr::null::<AnyObject>()
        ];
    }
}

/// 把任意表达式包成「结果通过 messageHandler 回传」的脚本。
fn eval_wrapper(code: &str, rid: u64) -> String {
    format!(
        "(function(){{\
           var rid={rid};\
           function send(ok,v,e){{var t;try{{t=JSON.stringify({{rid:rid,ok:ok,v:(ok?v:null),e:(ok?null:String(e))}})}}catch(_){{t=JSON.stringify({{rid:rid,ok:false,e:'unserializable'}})}}\
             try{{window.webkit.messageHandlers.dshxEval.postMessage(t)}}catch(_){{}}}}\
           try{{\
             var v=(function(){{return ({code});}})();\
             if(v&&typeof v.then==='function'){{v.then(function(x){{send(true,x,null)}},function(err){{send(false,null,(err&&err.message)||err)}})}}\
             else send(true,v,null);\
           }}catch(err){{send(false,null,(err&&err.message)||err)}}\
         }})();"
    )
}

// ---------------- 原生 → 页面 ----------------

fn reply(id: u64, ok: bool, value: serde_json::Value, error: Option<String>) {
    let value = serde_json::to_string(&value).unwrap_or_else(|_| "null".into());
    let err = match error {
        Some(e) => serde_json::to_string(&e).unwrap_or_else(|_| "null".into()),
        None => "null".into(),
    };
    main_eval(&format!(
        "window.__dshxGuestReply && window.__dshxGuestReply({id}, {}, {value}, {err});",
        if ok { "true" } else { "false" }
    ));
}

fn main_eval(js: &str) {
    let main = STATE.with(|s| s.borrow().main.clone());
    let Some(main) = main else { return };
    unsafe {
        let script = NSString::from_str(js);
        let _: () = msg_send![
            &*main,
            evaluateJavaScript: &*script,
            completionHandler: std::ptr::null::<AnyObject>()
        ];
    }
}

fn dispatch_message(lease: &str, name: &str, text: &str) {
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    let view = STATE.with(|s| s.borrow().guests.get(lease).map(|g| g.view.clone()));

    if name == "dshxEval" {
        let rid = payload.get("rid").and_then(|v| v.as_u64()).unwrap_or(0);
        let ok = payload.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let v = payload.get("v").cloned().unwrap_or(serde_json::Value::Null);
        let e = payload
            .get("e")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if rid != 0 {
            reply(rid, ok, v, e);
        }
        return;
    }

    // 事件：补上 canGoBack/canGoForward/loading
    let mut out = payload.clone();
    if let (Some(view), Some(obj)) = (view, out.as_object_mut()) {
        unsafe {
            let loading: bool = msg_send![&*view, isLoading];
            let back: bool = msg_send![&*view, canGoBack];
            let fwd: bool = msg_send![&*view, canGoForward];
            obj.insert("loading".into(), serde_json::json!(loading));
            obj.insert("canGoBack".into(), serde_json::json!(back));
            obj.insert("canGoForward".into(), serde_json::json!(fwd));
        }
    }
    if let Some(obj) = out.as_object_mut() {
        obj.insert("lease".into(), serde_json::json!(lease));
    }
    let json = serde_json::to_string(&out).unwrap_or_else(|_| "{}".into());
    if std::env::var_os("DSH_X_TRACE_GUEST").is_some() {
        let brief: String = json.chars().take(200).collect();
        eprintln!("[gte->] {brief}");
    }
    main_eval(&format!(
        "window.__dshxGuestEvent && window.__dshxGuestEvent({json});"
    ));
}

// ---------------- 几何 ----------------

fn normalize_src(src: &str) -> Option<String> {
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    if src.starts_with("about:blank") {
        return Some("about:blank".to_string());
    }
    Some(src.to_string())
}

/// 页面矩形（视口左上角）→ 主 webview 的视图坐标。
fn to_view_rect(main: &WKWebView, rect: Rect) -> NSRect {
    unsafe {
        let bounds: NSRect = msg_send![main, bounds];
        let flipped: bool = msg_send![main, isFlipped];
        let y = if flipped {
            rect.y
        } else {
            bounds.size.height - (rect.y + rect.h)
        };
        NSRect {
            origin: CGPoint { x: rect.x, y },
            size: CGSize {
                width: rect.w,
                height: rect.h,
            },
        }
    }
}

// ---------------- 自检（DSH_X_GUEST_SMOKE=1） ----------------

/// 页面侧自检：造一个 `<webview>`，等它挂上真身，再往返一次 executeJavaScript。
/// 结果通过 IPC 发回原生，`handle_smoke_ipc` 打印后退出。
pub fn smoke_script() -> &'static str {
    r#"(function () {
  function report(text) { try { window.ipc.postMessage('dshx:smoke ' + text); } catch (e) {} }
  window.addEventListener('load', function () {
    setTimeout(function () {
      var el;
      try {
        el = document.createElement('webview');
        el.setAttribute('name', 'smoke-lease');
        el.setAttribute('src', 'about:blank#smoke-lease');
        el.style.cssText = 'position:fixed;left:120px;top:140px;width:420px;height:320px;z-index:99999';
        document.body.appendChild(el);
      } catch (e) {
        report('fail:create ' + String((e && e.message) || e));
        return;
      }
      var started = Date.now();
      var timer = setInterval(function () {
        if (!el.__dshx || !el.__dshx.lease) {
          if (Date.now() - started > 6000) { clearInterval(timer); report('fail:attach-timeout'); }
          return;
        }
        clearInterval(timer);
        // 真实网站：等导航落到 chat.deepseek.com，再读页面状态
        var events = [];
        var prev = window.__dshxGuestEvent;
        window.__dshxGuestEvent = function (p) {
          events.push('hook:' + (p && p.name) + ':' + (p && p.lease));
          if (prev) return prev(p);
        };
        el.addEventListener('dom-ready', function () { events.push('dom-ready'); });
        el.addEventListener('did-navigate', function () { events.push('did-navigate'); });
        el.addEventListener('did-stop-loading', function () { events.push('did-stop-loading'); });
        el.loadURL('https://chat.deepseek.com/');
        var started = Date.now();
        var wait = setInterval(function () {
          // 等真实文档的 dom-ready（不是 about:blank 那一轮）
          if (events.indexOf('dom-ready') < 0 && Date.now() - started < 30000) return;
          clearInterval(wait);
          el.executeJavaScript('({ url: location.href, title: document.title, ready: document.readyState, bodyChars: document.body ? document.body.innerText.length : -1 })')
            .then(function (v) {
              report('ok ' + JSON.stringify({ events: events, value: v, getURL: el.getURL(), hasEventFn: typeof prev, hasLease: !!el.__dshx }));
            })
            .catch(function (e) { report('fail:eval ' + String((e && e.message) || e)); });
        }, 250);
      }, 100);
    }, 400);
  });
})();"#
}

/// 自检回包：打印结果并以进程退出码表示成败。
pub fn handle_smoke_ipc(body: &str) -> bool {
    let Some(line) = body.strip_prefix("dshx:smoke ") else {
        return false;
    };
    println!("[smoke] {line}");
    let ok = line.starts_with("ok ");
    std::process::exit(if ok { 0 } else { 1 });
}
