//! macOS 窗口外观：把网页当原生窗口用。
//!
//! 对齐 DSH NEXT（Electron `titleBarStyle: "hiddenInset"`）的观感，三件事：
//!
//! 1. 给 `<html>` 打 `data-platform="darwin"` —— 官方 Web UI 自己会补 48px 顶部留白
//!    （`--dsh-frame-top-clearance: 48px`）、调整 leading 座标、把 frame 背景设成透明。
//!    DSH NEXT 也是在 preload 里干这一件事（`preload-app.cjs` 的 `markDocumentPlatform()`）。
//! 2. 注入 DSH NEXT 的 window-controls 样式（见 `assets/desktop-next-window-controls.css`），
//!    保持与上游一致，升级时可直接替换文件对照。
//! 3. 红绿灯挪到 (16,12)。
//!
//! 另外 WKWebView **不认** `-webkit-app-region`（那是 Chromium 的），所以拖动窗口和
//! 双击缩放得自己接：JS 命中拖动区 → IPC → Rust 调 `tao::Window::drag_window()`。

/// 官方 UI 在 darwin 下的顶部留白，和 `--dsh-frame-top-clearance` 保持一致。
pub const TOP_CLEARANCE: f64 = 48.0;

/// 红绿灯位置（DSH NEXT 用 Electron 的 `trafficLightPosition: { x: 16, y: 12 }`）。
pub const LIGHT_X: f64 = 16.0;
pub const LIGHT_Y: f64 = 18.0;

const INIT_JS: &str = r#"
(function () {
  var CSS = __DSHX_CSS__;

  // 样式先注入：它的选择器都挂在 html[data-platform='darwin'] 上，属性没打之前是空转。
  function injectStyle() {
    var root = document.documentElement;
    if (!root) return false;
    if (!document.getElementById('dshx-chrome')) {
      var style = document.createElement('style');
      style.id = 'dshx-chrome';
      style.dataset.plugin = 'dsh-x/window-controls';
      style.dataset.pluginCss = 'dsh-x/desktop-next-window-controls';
      style.textContent = CSS;
      (document.head || root).appendChild(style);
    }
    return true;
  }
  if (!injectStyle()) document.addEventListener('DOMContentLoaded', injectStyle, { once: true });

  // data-platform 必须等官方 UI 启动完再打。
  // dsh-client-shortcuts 的 detectEnvironment() 只看这个属性：一旦是 'darwin'，
  // 它就认定自己在 Electron 桌面壳里，要求 window.dshDesktop.keyboard，
  // 否则抛 "Desktop keyboard bridge unavailable"，layout/sidebar/chat 全部 pending，
  // 页面直接变成 "Failed to load plugins"。等布局挂载后再打属性，插件已经按 web
  // 模式初始化（键盘走 DOM 事件），CSS 侧照样拿到 darwin 的 48px 留白和 leading 座标。
  function mounted() {
    return document.readyState === 'complete'
      && document.body !== null
      && document.body.childElementCount > 0;
  }
  var tries = 0;
  function markPlatform() {
    var root = document.documentElement;
    if (!root) return schedule();
    tries += 1;
    // 布局一挂载就翻（约 200ms），翻太早会撞上插件初始化；最多等 15 秒兜底
    if (mounted() && tries >= 2) {
      root.dataset.platform = 'darwin';
      injectStyle();
      report();
      return;
    }
    if (tries > 150) {
      root.dataset.platform = 'darwin';
      report();
      return;
    }
    schedule();
  }
  // 把真实生效值回传给 Rust 日志，方便核对（不参与任何逻辑）
  // 200ms 时官方样式块可能还没到，所以 1s / 3s 再各报一次，看最终值。
  function report() {
    try {
      var root = document.documentElement;
      var cs = getComputedStyle(root);
      var el = document.elementFromPoint(8, 8);
      var hit = el === null ? 'none' : (el.tagName.toLowerCase()
        + (el.dataset && el.dataset.shellLeading !== undefined ? '[shell-leading]' : '')
        + '.' + String(el.className || '').split(' ').slice(0, 2).join('.'));
      var r = el === null ? null : el.getBoundingClientRect();
      var msg = 'dshx:platform ' + root.dataset.platform
        + ' clearance=' + (cs.getPropertyValue('--dsh-frame-top-clearance') || 'none')
        + ' innerH=' + window.innerHeight
        + ' at(8,8)=' + hit
        + ' top=' + (r === null ? 'none' : Math.round(r.top))
        + ' style=' + (document.getElementById('dshx-chrome') === null ? 'missing' : 'ok');
      // 顺带探一下留白带里到底有没有可点的控件（决定能不能用原生拖拽条盖住）
      var pts = [[40,24],[150,24],[300,24],[560,24],[860,24],[1060,24],[1180,24],[40,60]];
      var hits = [];
      for (var i = 0; i < pts.length; i++) {
        var e2 = document.elementFromPoint(pts[i][0], pts[i][1]);
        var nm = e2 === null ? 'null' : e2.tagName.toLowerCase() + '.' + String(e2.className || '').split(' ')[0];
        var inter = e2 === null ? false : !!(e2.closest && e2.closest('button,a,input,[role=button],summary'));
        hits.push(pts[i][0] + ',' + pts[i][1] + '=' + nm + (inter ? '!' : ''));
      }
      msg += ' band[' + hits.join(' | ') + ']';
      if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(msg);
    } catch (e) {}
  }
  setTimeout(report, 1000);
  setTimeout(report, 3000);
  function schedule() {
    setTimeout(markPlatform, 100);
  }
  if (document.readyState === 'complete') schedule();
  else window.addEventListener('load', schedule, { once: true });


  // 全屏时官方 UI 会去掉留白，需要跟着原生全屏状态翻这个标记
  window.__dshxFullscreen = function (on) {
    var root = document.documentElement;
    if (!root) return;
    if (on === true || on === 'true') root.dataset.fullscreen = 'true';
    else delete root.dataset.fullscreen;
  };

  function post(msg) {
    try {
      if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(msg);
    } catch (e) {}
  }

  // 按钮/输入框/链接上不要抢鼠标
  function interactive(el) {
    return !!(el && el.closest && el.closest(
      'button, a, input, textarea, select, label, summary,' +
      '[contenteditable="true"], [role="button"], [role="tab"], [role="menuitem"],' +
      '[role="switch"], [role="checkbox"], [data-no-drag]'
    ));
  }

  // 拖动区：优先看 CSS 的 app-region（NEXT 用 [data-window-drag]），
  // 兜底用顶部 48px 留白带——那块本来就是给红绿灯留的，点空白就该能拖窗口。
  function draggable(target, y) {
    var el = target;
    while (el && el !== document.documentElement) {
      var cs = getComputedStyle(el);
      var ar = cs.getPropertyValue('-webkit-app-region') || cs.getPropertyValue('app-region');
      if (ar) {
        ar = ar.trim();
        if (ar === 'drag') return !interactive(target);
        if (ar === 'no-drag') return false;
      }
      el = el.parentElement;
    }
    if (y <= __DSHX_TOP__) return !interactive(target);
    return false;
  }

  // 顶部留白带是“窗口标题栏”，不是文档：在这里按下不该触发文字选中，
  // 否则双击缩放会把整页文字选成蓝底白字。
  function unselect(node) {
    try {
      var sel = window.getSelection();
      if (sel && sel.rangeCount > 0) sel.removeAllRanges();
    } catch (e) {}
  }

  window.addEventListener('mousedown', function (e) {
    if (e.button !== 0 || e.defaultPrevented) return;
    if (!draggable(e.target, e.clientY)) return;
    e.preventDefault();          // 挡住 WebKit 的“按下即开始选词”
    unselect();
    // 双击的第二下不要再起拖动，否则原生拖动循环会吃掉 mouseup，dblclick 就丢了
    if (e.detail <= 1) post('dshx:drag');
  }, true);

  window.addEventListener('dblclick', function (e) {
    if (!draggable(e.target, e.clientY)) return;
    e.preventDefault();
    unselect();
    post('dshx:zoom');
  }, true);

  // 拖拽/双击之后残留的选区也清掉（比如从上方一路拖进内容区）
  window.addEventListener('mouseup', function (e) {
    if (e.clientY <= __DSHX_TOP__) unselect();
  }, true);

  // ── 页面刷新按钮 ────────────────────────────────────────────────
  // 官方 Web UI 没有刷新入口（DSH NEXT 是靠 View 菜单的 role:"reload"），
  // 这里在侧栏折叠键左边补一个同款图标按钮，点击走 IPC → 原生 reload()。
  // 类名不硬编码：CSS Modules 的名字是构建期哈希，直接从活的折叠键上克隆。
  var RELOAD_ICON = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none"'
    + ' stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"'
    + ' aria-hidden="true" focusable="false">'
    + '<path d="M20.5 12a8.5 8.5 0 1 1-2.49-6.01"/>'
    + '<path d="M20.6 3.9v5.2h-5.2"/></svg>';

  function ensureReloadButton() {
    var toggle = document.querySelector('button[data-sidebar-toggle]');
    if (toggle === null || toggle.parentElement === null) return;
    var mine = document.getElementById('dshx-reload');
    if (mine !== null && mine.isConnected && mine.nextElementSibling === toggle) return;
    if (mine !== null) mine.remove();
    var btn = document.createElement('button');
    btn.id = 'dshx-reload';
    btn.type = 'button';
    btn.className = toggle.className;   // 与折叠键完全同款（iconButton + 尺寸）
    btn.setAttribute('aria-label', '刷新页面');
    btn.title = '刷新页面';
    btn.dataset.dshx = 'reload';
    btn.innerHTML = RELOAD_ICON;
    btn.addEventListener('click', function (e) {
      e.preventDefault();
      e.stopPropagation();
      btn.blur();
      post('dshx:reload');
    });
    toggle.parentElement.insertBefore(btn, toggle);
  }

  // 侧栏会随折叠/主题重渲染，节点被 React 摘掉后补回去。
  // 防抖到下一帧，避免 observer 回调里同步再触发自己。
  var reloadPending = false;
  function scheduleReloadButton() {
    if (reloadPending) return;
    reloadPending = true;
    requestAnimationFrame(function () {
      reloadPending = false;
      try { ensureReloadButton(); } catch (e) {}
    });
  }
  function watchReloadButton() {
    scheduleReloadButton();
    if (document.body === null) return;
    new MutationObserver(scheduleReloadButton).observe(document.body, {
      childList: true,
      subtree: true
    });
  }
  if (document.body !== null) watchReloadButton();
  else document.addEventListener('DOMContentLoaded', watchReloadButton, { once: true });

  // Cmd+R / Ctrl+R 与 NEXT 的 View→重新加载 对齐（页面自己处理过就不抢）
  window.addEventListener('keydown', function (e) {
    if (e.defaultPrevented) return;
    if (e.key !== 'r' && e.key !== 'R') return;
    if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
    e.preventDefault();
    post('dshx:reload');
  });
})();
"#;

/// 启动时注入页面的脚本（CSS 与常量都内联进去，避免页面里再发一次请求）。
pub fn init_script() -> String {
    let css = include_str!("../assets/desktop-next-window-controls.css");
    INIT_JS
        .replace("__DSHX_CSS__", &js_string(css))
        .replace("__DSHX_TOP__", &TOP_CLEARANCE.to_string())
}

/// 转义成 JS 双引号字符串字面量。
fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 全屏状态变化时通知页面（对应 NEXT 的 `syncWindowFullscreen()`）。
pub fn sync_fullscreen(webview: &wry::WebView, on: bool) {
    let js = format!("window.__dshxFullscreen && window.__dshxFullscreen({on});");
    if let Err(e) = webview.evaluate_script(&js) {
        eprintln!("[dsh-x] 全屏标记同步失败: {e}");
    }
}

/// 摘掉菜单里所有「重新加载」项（按 action 名判断，标题兜底）。
#[cfg(target_os = "macos")]
unsafe fn remove_reload_items(menu: *mut objc2::runtime::AnyObject) {
    use objc2::runtime::{AnyObject, Sel};
    use objc2::msg_send;
    if menu.is_null() {
        return;
    }
    let items: *mut AnyObject = unsafe { msg_send![menu, itemArray] };
    if items.is_null() {
        return;
    }
    let count: usize = unsafe { msg_send![items, count] };
    // 倒着删，省得下标错位
    for i in (0..count).rev() {
        let item: *mut AnyObject = unsafe { msg_send![items, objectAtIndex: i] };
        if item.is_null() {
            continue;
        }
        let action: Option<Sel> = unsafe { msg_send![item, action] };
        let by_action = action.is_some_and(|s| {
            s.name().to_string_lossy().to_ascii_lowercase().contains("reload")
        });
        let by_title = unsafe {
            let title: *mut AnyObject = msg_send![item, title];
            !title.is_null() && title_says_reload(title)
        };
        if by_action || by_title {
            let title: *mut AnyObject = unsafe { msg_send![item, title] };
            eprintln!(
                "[dsh-x] 右键菜单摘下: {} (action={:?})",
                unsafe { ns_string(title) },
                action.map(|s| s.name().to_string_lossy().to_string())
            );
            let _: () = unsafe { msg_send![menu, removeItemAtIndex: i] };
        }
    }
}

unsafe fn title_says_reload(title: *mut objc2::runtime::AnyObject) -> bool {
    let s = unsafe { ns_string(title) }.to_ascii_lowercase();
    s.contains("重新载入") || s.contains("重新加载") || s.contains("reload")
}

unsafe fn ns_string(s: *mut objc2::runtime::AnyObject) -> String {
    use objc2::msg_send;
    if s.is_null() {
        return String::new();
    }
    let c: *const std::ffi::c_char = unsafe { msg_send![s, UTF8String] };
    if c.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(c) }.to_string_lossy().into_owned()
}

/// 右键菜单里去掉「重新加载」。
///
/// WKWebView 的原生菜单由 WebKit 自己拼，WebKit 没开这个口子；但它走的是标准
/// `-[NSView willOpenMenu:withEvent:]`，所以在那层把条目摘掉最省事：
///
/// - 换掉 `WKContentView` 上的 IMP，先调原实现让 WebKit 把菜单拼好，再删条目；
/// - 只删 action 里带 `reload` 的项（标题兜底匹配），拷贝/粘贴/查找/翻译等原样保留；
/// - 如果 `WKContentView` 自己没声明这个方法（继承自 NSView），就 `class_addMethod`
///   补一个，避免把超类的方法一起换掉。
///
/// 注意：`WKContentView` 是上了首页之后才建出来的，所以调用点放在页面加载完成之后，
/// 并且只会真正生效一次（内部去重）。
#[cfg(target_os = "macos")]
pub fn strip_context_menu_reload(window: *mut objc2::runtime::AnyObject) {
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::sel;
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::sync::OnceLock;

    static ORIG: OnceLock<Imp> = OnceLock::new();
    static CLASS_PTR: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
    /// 装过一次就不再找（页面刷新会重建内容视图，IMP 是打在类上的，仍然有效）
    static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if INSTALLED.load(Ordering::Relaxed) {
        return;
    }

    unsafe extern "C-unwind" fn will_open_menu(
        this: *mut AnyObject,
        cmd: Sel,
        menu: *mut AnyObject,
        event: *mut AnyObject,
    ) {
        if let Some(orig) = ORIG.get() {
            let call: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) =
                unsafe { std::mem::transmute(*orig) };
            unsafe { call(this, cmd, menu, event) };
        }
        unsafe { remove_reload_items(menu) };
    }

    /// 在视图树里找 WKContentView 的类（WebKit 私有类，按名字认）。
    /// 从窗口 contentView 往下走，深度放宽——WKCursorView/WKScrollView 那几层不好预测。
    unsafe fn find_content_view(view: *mut AnyObject, depth: usize) -> Option<&'static AnyClass> {
        use objc2::msg_send;
        if view.is_null() || depth > 24 {
            return None;
        }
        let cls = unsafe { &*(view as *const AnyObject) }.class();
        if cls.name().to_string_lossy().contains("ContentView") {
            return Some(unsafe { std::mem::transmute::<&AnyClass, &'static AnyClass>(cls) });
        }
        let subs: *mut AnyObject = unsafe { msg_send![view, subviews] };
        if subs.is_null() {
            return None;
        }
        let n: usize = unsafe { msg_send![subs, count] };
        for i in 0..n {
            let sub: *mut AnyObject = unsafe { msg_send![subs, objectAtIndex: i] };
            if let Some(found) = unsafe { find_content_view(sub, depth + 1) } {
                return Some(found);
            }
        }
        None
    }

    /// 调试：把视图树里的类名打一遍（只在 DSH_X_DEBUG_VIEWS 下用）
    unsafe fn dump_view_tree(view: *mut AnyObject, depth: usize) {
        use objc2::msg_send;
        if view.is_null() || depth > 24 {
            return;
        }
        let cls = unsafe { &*(view as *const AnyObject) }.class();
        eprintln!("[views] {}{}", "  ".repeat(depth), cls.name().to_string_lossy());
        let subs: *mut AnyObject = unsafe { msg_send![view, subviews] };
        if subs.is_null() {
            return;
        }
        let n: usize = unsafe { msg_send![subs, count] };
        for i in 0..n {
            let sub: *mut AnyObject = unsafe { msg_send![subs, objectAtIndex: i] };
            unsafe { dump_view_tree(sub, depth + 1) };
        }
    }

    unsafe {
        use objc2::msg_send;
        // 类直接从 WebKit 里查，不需要实例：macOS 上真正接输入/右键的是 `WKView`
        // （不在 subviews 里，靠 layer 托管），`WKContentView` 是别的平台的叫法。
        let cls = ["WKView", "WKContentView"]
            .iter()
            .find_map(|n| {
                let c = std::ffi::CString::new(*n).ok()?;
                objc2::runtime::AnyClass::get(&c)
            })
            .or_else(|| {
                let content: *mut AnyObject = msg_send![window, contentView];
                if std::env::var_os("DSH_X_DEBUG_VIEWS").is_some() {
                    unsafe { dump_view_tree(content, 0) };
                }
                unsafe { find_content_view(content, 0) }
            });
        let Some(cls) = cls else {
            eprintln!("[dsh-x] 没找到 WKView，右键菜单保持原样");
            return;
        };
        let sel_will = sel!(willOpenMenu:withEvent:);
        let imp: Imp = std::mem::transmute::<
            unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            Imp,
        >(will_open_menu);

        // 只看「这个类自己声明的」方法：class_getInstanceMethod 会顺着继承往上找，
        // 拿到 NSView 的那份就成全局替换了。
        let own = cls.instance_methods().iter().any(|m| m.name() == sel_will);
        if own {
            let Some(method) = cls.instance_method(sel_will) else {
                eprintln!("[dsh-x] 取 willOpenMenu: 失败，右键菜单保持原样");
                return;
            };
            let prev = method.set_implementation(imp);
            let _ = ORIG.set(prev);
        } else {
            // 没声明就补一个，原实现从 NSView 那份拿
            let Some(super_method) = objc2::runtime::AnyClass::get(c"NSView")
                .and_then(|c| c.instance_method(sel_will))
            else {
                eprintln!("[dsh-x] NSView 上也没有 willOpenMenu:，跳过");
                return;
            };
            let prev = super_method.implementation();
            let types = objc2::ffi::method_getTypeEncoding(
                super_method as *const objc2::runtime::Method,
            );
            let added = objc2::ffi::class_addMethod(
                cls as *const AnyClass as *mut AnyClass,
                sel_will,
                imp,
                types,
            );
            if !added.as_bool() {
                eprintln!("[dsh-x] class_addMethod(willOpenMenu:) 失败，跳过");
                return;
            }
            let _ = ORIG.set(prev);
        }
        let _ = CLASS_PTR.swap(cls as *const _ as *mut std::ffi::c_void, Ordering::Relaxed);
        INSTALLED.store(true, Ordering::Relaxed);
        eprintln!(
            "[dsh-x] 右键菜单已接管: {} (声明于自身={own})",
            cls.name().to_string_lossy()
        );
    }
}

#[cfg(target_os = "macos")]
mod geom {
    //! AppKit 的 CGRect/CGPoint/CGSize。只是给 msg_send 传参用，
    //! 自己声明一份省得为一个结构体去开 objc2-foundation 的 NSGeometry feature。
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CGSize {
        pub width: f64,
        pub height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }

    unsafe impl objc2::Encode for CGPoint {
        const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
            "CGPoint",
            &[objc2::Encoding::Double, objc2::Encoding::Double],
        );
    }

    unsafe impl objc2::Encode for CGSize {
        const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
            "CGSize",
            &[objc2::Encoding::Double, objc2::Encoding::Double],
        );
    }

    unsafe impl objc2::Encode for CGRect {
        const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
            "CGRect",
            &[
                <CGPoint as objc2::Encode>::ENCODING,
                <CGSize as objc2::Encode>::ENCODING,
            ],
        );
    }
}

/// 把三颗红绿灯挪到留白带里（默认位置）。
#[cfg(target_os = "macos")]
pub fn position_traffic_lights(window: &tao::window::Window) {
    reposition(window, Some("摆位"));
}

/// 尺寸变化时用这个：不打印日志，否则拖一下窗口刷出几百行。
#[cfg(target_os = "macos")]
pub fn reposition_silent(window: &tao::window::Window) {
    reposition(window, None);
}

/// 只读一次三颗按钮的位置，用来确认 AppKit 有没有把位置摆回去。
#[cfg(target_os = "macos")]
pub fn dump_traffic_lights(window: &tao::window::Window, tag: &str) {
    use geom::CGRect;
    use objc2::runtime::AnyObject;
    use tao::platform::macos::WindowExtMacOS;

    unsafe {
        let ns = window.ns_window() as *mut AnyObject;
        if ns.is_null() {
            return;
        }
        let btn: *mut AnyObject = objc2::msg_send![ns, standardWindowButton: 0isize];
        if btn.is_null() {
            return;
        }
        let f: CGRect = objc2::msg_send![btn, frame];
        let sv: *mut AnyObject = objc2::msg_send![btn, superview];
        let h: f64 = if sv.is_null() {
            0.0
        } else {
            let b: CGRect = objc2::msg_send![sv, bounds];
            b.size.height
        };
        eprintln!(
            "[dsh-x] 红绿灯 {} 距顶 {:.1}pt 距左 {:.1}pt (frame {:.1},{:.1})",
            tag,
            h - f.origin.y - f.size.height,
            f.origin.x,
            f.origin.x,
            f.origin.y
        );
    }
}

/// 把三颗按钮摆到 (LIGHT_X, LIGHT_Y)，并刷新悬停跟踪区。调用方负责同步时机。
#[cfg(target_os = "macos")]
pub unsafe fn apply_traffic_lights(ns: *mut objc2::runtime::AnyObject) {
    use geom::{CGPoint, CGRect, CGSize};
    use objc2::runtime::AnyObject;

    if ns.is_null() {
        return;
    }
    // 关闭/最小化/缩放 = 0/1/2；以关闭键的原始 x 为基准整体平移，保持系统间距。
    let mut base_x: Option<f64> = None;
    for idx in 0..3isize {
        let btn: *mut AnyObject = objc2::msg_send![ns, standardWindowButton: idx];
        if btn.is_null() {
            continue;
        }
        let frame: CGRect = objc2::msg_send![btn, frame];
        let base = *base_x.get_or_insert(frame.origin.x);
        let superview: *mut AnyObject = objc2::msg_send![btn, superview];
        if superview.is_null() {
            continue;
        }
        // 标题栏容器视图的高度，用来把 y 从“距顶”换成 AppKit 的“距底”
        let bounds: CGRect = objc2::msg_send![superview, bounds];
        let moved = CGRect {
            origin: CGPoint {
                x: frame.origin.x + (LIGHT_X - base),
                y: bounds.size.height - LIGHT_Y - frame.size.height,
            },
            size: CGSize {
                width: frame.size.width,
                height: frame.size.height,
            },
        };
        let _: () = objc2::msg_send![btn, setFrame: moved];
        // 手动改 frame 不会让 AppKit 重算悬停跟踪区：不刷新的话鼠标移上去没有高亮，
        // 只有点击（命中测试用的是新 frame）才有反应。
        let _: () = objc2::msg_send![btn, updateTrackingAreas];
        let _: () = objc2::msg_send![superview, updateTrackingAreas];
        let _: () = objc2::msg_send![btn, setNeedsDisplay: true];
    }
}

/// 监听 `NSWindowDidResizeNotification`，在 AppKit 布局把按钮摆回默认位**之后、
/// 重绘之前**同步补摆一次。
///
/// 为什么不能等 tao 的 `Event::WindowEvent::Resized`：那个事件经事件循环排队，
/// 等到手时窗口已经画过一帧，于是拖边缘缩放的瞬间能看到三颗点先跳回默认位再跳回来。
/// `addObserverForName:object:queue:usingBlock:` 传 queue=nil 时 block 在发通知的线程上同步执行，
/// 正好落在 `-[NSWindow setFrame:]` 内部，赶在绘制之前。
#[cfg(target_os = "macos")]
pub fn watch_resize(window: &tao::window::Window) {
    use objc2::runtime::AnyObject;
    use tao::platform::macos::WindowExtMacOS;

    unsafe {
        let ns = window.ns_window() as *mut AnyObject;
        if ns.is_null() {
            return;
        }
        let center: *mut AnyObject = objc2::msg_send![objc2::class!(NSNotificationCenter), defaultCenter];
        if center.is_null() {
            return;
        }
        let name = objc2_foundation::NSString::from_str("NSWindowDidResizeNotification");
        let win_addr = ns as usize;
        let block = block2::RcBlock::new(move |_note: *mut AnyObject| {
            apply_traffic_lights(win_addr as *mut AnyObject);
        });
        let token: *mut AnyObject = objc2::msg_send![
            center,
            addObserverForName: &*name,
            object: ns,
            queue: std::ptr::null_mut::<AnyObject>(),
            usingBlock: &*block
        ];
        if token.is_null() {
            eprintln!("[dsh-x] 尺寸监听失败：addObserver 返回 nil");
            return;
        }
        // 观察者与 block 都要活到进程结束（NSNotificationCenter 会持有 block，这里再钉住 block 本体）
        std::mem::forget(block);
    }
}

/// AppKit 每次布局都会把按钮摆回默认位（它们是 autolayout 管的），
/// 所以尺寸变化 / 显隐 / 切全屏之后都要再摆一次。
#[cfg(target_os = "macos")]
pub fn reposition(window: &tao::window::Window, tag: Option<&str>) {
    use geom::CGRect;
    use objc2::runtime::AnyObject;
    use tao::platform::macos::WindowExtMacOS;

    unsafe {
        let ns = window.ns_window() as *mut AnyObject;
        if ns.is_null() {
            return;
        }
        apply_traffic_lights(ns);
        // 回读一次，确认 AppKit 没有把位置又摆回去
        if let Some(btn) = {
            let b: *mut AnyObject = objc2::msg_send![ns, standardWindowButton: 0isize];
            (!b.is_null()).then_some(b)
        } {
            let f: CGRect = objc2::msg_send![btn, frame];
            let sv: *mut AnyObject = objc2::msg_send![btn, superview];
            let h: f64 = if sv.is_null() {
                0.0
            } else {
                let b: CGRect = objc2::msg_send![sv, bounds];
                b.size.height
            };
            if let Some(tag) = tag {
                eprintln!(
                    "[dsh-x] 红绿灯 {tag} frame=({:.1},{:.1}) 距顶 {:.1}pt 距左 {:.1}pt",
                    f.origin.x,
                    f.origin.y,
                    h - f.origin.y - f.size.height,
                    f.origin.x
                );
            }
        }
    }
}

/// 用当前正在派发的 AppKit 事件立刻开始窗口拖动。
///
/// 为什么不在事件循环里调 `tao::Window::drag_window()`：`postMessage` 虽然是同步回调，
/// 但我们把拖动请求转成了 `UserEvent`，等事件循环处理时 `NSApp.currentEvent` 已经是 nil，
/// tao 只会打一行 `Cannot drag the window: there is no current event` 然后什么都不做。
#[cfg(target_os = "macos")]
pub fn drag_now(ns_window: usize) -> String {
    use objc2::runtime::AnyObject;

    unsafe {
        let app: *mut AnyObject =
            objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
        if app.is_null() {
            return "拿不到 NSApplication".to_string();
        }
        let event: *mut AnyObject = objc2::msg_send![app, currentEvent];
        if event.is_null() {
            return "currentEvent=nil（拖动会失败）".to_string();
        }
        let kind: i64 = objc2::msg_send![event, type];
        // 1 = leftMouseDown，6 = leftMouseDragged；别的事件（比如 AppKit 定义事件）不去碰
        if kind != 1 && kind != 6 {
            return format!("跳过：currentEvent type={kind}");
        }
        let ns = ns_window as *mut AnyObject;
        if ns.is_null() {
            return "窗口指针为空".to_string();
        }
        let _: () = objc2::msg_send![ns, performWindowDragWithEvent: event];
        format!("已开始拖动（event type={kind}）")
    }
}

/// 诊断：打印窗口/视图层级与鼠标跟踪状态。
///
/// 背景：`DSH_X_DEBUG_CHROME=1` 时调用。红绿灯悬停不亮通常是鼠标跟踪区没覆盖到
/// 按钮（视图被 WebView 盖住、或在 superview 的 bounds 之外），光看 frame 看不出来。
#[cfg(target_os = "macos")]
pub fn dump_hierarchy(window: &tao::window::Window) {
    use geom::CGRect;
    use objc2::runtime::AnyObject;
    use tao::platform::macos::WindowExtMacOS;

    unsafe {
        let ns = window.ns_window() as *mut AnyObject;
        if ns.is_null() {
            return;
        }
        let key: bool = objc2::msg_send![ns, isKeyWindow];
        let main: bool = objc2::msg_send![ns, isMainWindow];
        let app: *mut AnyObject =
            objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
        let active: bool = objc2::msg_send![app, isActive];
        let moved: bool = objc2::msg_send![ns, acceptsMouseMovedEvents];
        eprintln!(
            "[dsh-x] 诊断 key={key} main={main} appActive={active} acceptsMouseMoved={moved}"
        );

        let btn: *mut AnyObject = objc2::msg_send![ns, standardWindowButton: 0isize];
        if !btn.is_null() {
            let ta: *mut AnyObject = objc2::msg_send![btn, trackingAreas];
            let n_track: usize = if ta.is_null() {
                0
            } else {
                objc2::msg_send![ta, count]
            };
            let hidden: bool = objc2::msg_send![btn, isHidden];
            let bsv: *mut AnyObject = objc2::msg_send![btn, superview];
            let (sv_track, sv_cls) = if bsv.is_null() {
                (0usize, "nil".to_string())
            } else {
                let ta2: *mut AnyObject = objc2::msg_send![bsv, trackingAreas];
                let c = if ta2.is_null() { 0 } else { objc2::msg_send![ta2, count] };
                let c2: *mut AnyObject = objc2::msg_send![bsv, class];
                let d2: *mut AnyObject = objc2::msg_send![c2, description];
                let nm: *const std::os::raw::c_char = objc2::msg_send![d2, UTF8String];
                let nm = if nm.is_null() { "?".to_string() } else { std::ffi::CStr::from_ptr(nm).to_string_lossy().into_owned() };
                (c, nm)
            };
            eprintln!("[dsh-x] 关闭键 hidden={hidden} trackingAreas={n_track} 父视图={sv_cls} 父 trackingAreas={sv_track}");
        }

        // theme frame 的子视图顺序：index 越大越靠上（后加的在上层）
        let v: *mut AnyObject = objc2::msg_send![ns, contentView];
        let frame_view: *mut AnyObject = if v.is_null() {
            std::ptr::null_mut()
        } else {
            objc2::msg_send![v, superview]
        };
        if frame_view.is_null() {
            return;
        }
        let vcls: *mut AnyObject = objc2::msg_send![v, class];
        let vdesc: *mut AnyObject = objc2::msg_send![vcls, description];
        let vname: *const std::os::raw::c_char = objc2::msg_send![vdesc, UTF8String];
        let vname = if vname.is_null() {
            "?".to_string()
        } else {
            std::ffi::CStr::from_ptr(vname).to_string_lossy().into_owned()
        };
        let policy: i64 = objc2::msg_send![app, activationPolicy];
        eprintln!("[dsh-x] contentView={vname} activationPolicy={policy}");

        let subs: *mut AnyObject = objc2::msg_send![frame_view, subviews];
        let n: usize = if subs.is_null() { 0 } else { objc2::msg_send![subs, count] };
        eprintln!("[dsh-x] theme 子视图数={n}");
        for i in 0..n {
            let sv: *mut AnyObject = objc2::msg_send![subs, objectAtIndex: i];
            if sv.is_null() {
                continue;
            }
            let cls: *mut AnyObject = objc2::msg_send![sv, class];
            let desc: *mut AnyObject = objc2::msg_send![cls, description];
            let name: *const std::os::raw::c_char = objc2::msg_send![desc, UTF8String];
            let name = if name.is_null() {
                "?".to_string()
            } else {
                std::ffi::CStr::from_ptr(name).to_string_lossy().into_owned()
            };
            let f: CGRect = objc2::msg_send![sv, frame];
            eprintln!(
                "[dsh-x] theme[{}] {name} frame=({:.0},{:.0},{:.0},{:.0})",
                i, f.origin.x, f.origin.y, f.size.width, f.size.height
            );
        }
    }
}

/// 诊断：打印父视图的悬停跟踪区域矩形，看它有没有盖住挪动后的按钮。
#[cfg(target_os = "macos")]
pub fn dump_tracking(window: &tao::window::Window) {
    use geom::CGRect;
    use objc2::runtime::AnyObject;
    use tao::platform::macos::WindowExtMacOS;

    unsafe {
        let ns = window.ns_window() as *mut AnyObject;
        if ns.is_null() {
            return;
        }
        let btn: *mut AnyObject = objc2::msg_send![ns, standardWindowButton: 0isize];
        if btn.is_null() {
            return;
        }
        let f: CGRect = objc2::msg_send![btn, frame];
        let sv: *mut AnyObject = objc2::msg_send![btn, superview];
        let b: CGRect = objc2::msg_send![sv, bounds];
        eprintln!(
            "[dsh-x] 关闭键 frame=({:.1},{:.1},{:.1},{:.1}) 父 bounds=({:.1},{:.1})",
            f.origin.x, f.origin.y, f.size.width, f.size.height, b.size.width, b.size.height
        );
        let ta: *mut AnyObject = objc2::msg_send![sv, trackingAreas];
        let n: usize = if ta.is_null() { 0 } else { objc2::msg_send![ta, count] };
        for i in 0..n {
            let area: *mut AnyObject = objc2::msg_send![ta, objectAtIndex: i];
            if area.is_null() {
                continue;
            }
            let r: CGRect = objc2::msg_send![area, rect];
            eprintln!(
                "[dsh-x] 跟踪区[{i}] rect=({:.1},{:.1},{:.1},{:.1})",
                r.origin.x, r.origin.y, r.size.width, r.size.height
            );
        }
    }
}

/// 启动时把窗口变成 key 并激活 App，像正常双击打开的应用那样。
///
/// 从终端 / 后台拉起来的进程默认是“非激活”状态：窗口是灰的，红绿灯不响应悬停
/// （悬停高亮只在 key window 里有），用户必须先点一下。这里主动激活一次。
#[cfg(target_os = "macos")]
pub fn activate_window(window: &tao::window::Window) {
    use objc2::runtime::AnyObject;
    use tao::platform::macos::WindowExtMacOS;

    unsafe {
        let ns = window.ns_window() as *mut AnyObject;
        if ns.is_null() {
            return;
        }
        let app: *mut AnyObject =
            objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        // Regular=0：有 Dock 图标、能成为前台 App
        let policy: i64 = objc2::msg_send![app, activationPolicy];
        if policy != 0 {
            let _: bool = objc2::msg_send![app, setActivationPolicy: 0isize];
        }
        let _: () = objc2::msg_send![ns, makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()];
        let _: () = objc2::msg_send![app, activateIgnoringOtherApps: true];
    }
}
