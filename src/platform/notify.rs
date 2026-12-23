//! 桌面提醒：Dock 角标、图标弹跳、系统横幅。
//!
//! 三条通道，按可用性降级：
//!   1. Dock 角标（`NSDockTile setBadgeLabel:`）+ 图标弹跳
//!      （`NSApplication requestUserAttention:`）——任何形态都能用，无权限；
//!   2. 系统横幅（UserNotifications）——**只有打包成 .app 且有 bundle id 才可用**。
//!      `cargo run` 下没有 bundle id，`UNUserNotificationCenter` 直接不可用，
//!      所以这里只做能力探测，不能当唯一通道；
//!   3. 点横幅 → 打开对应会话（横幅点开会把 App 激活，delegate 里记住会话 id，
//!      由主循环转成 `UserEvent::AttentionClick`）。
//!
//! 框架没有静态链接：`UserNotifications` 走 dlopen，类按名字现查。
//! 这样 `cargo run`、没装该框架的老系统都只是「横幅不可用」，不会起不来。

use std::sync::atomic::{AtomicUsize, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{define_class, msg_send, AnyThread};
use objc2_foundation::NSString;
use once_cell::sync::OnceCell;

/// 横幅去重/标识用的自增号
static SERIAL: AtomicUsize = AtomicUsize::new(1);
/// 授权请求过没有（每次进程只问一次）
static ASKED: OnceCell<()> = OnceCell::new();
/// delegate 必须活到进程结束（UNUserNotificationCenter 只弱引用 delegate）
static DELEGATE: OnceCell<Retained<NotifyDelegate>> = OnceCell::new();

// 系统横幅的点击处理。
//
// 方法名与协议 `UNUserNotificationCenterDelegate` 一字不差——协议本身没链接
// 头文件，运行时靠 respondsToSelector 认，所以不用声明 conformance。
define_class!(
    #[unsafe(super(NSObject))]
    #[name = "DshxNotifyDelegate"]
    struct NotifyDelegate;

    impl NotifyDelegate {
        /// 用户点了横幅（默认动作）。取 userInfo 里的会话 id 交给主循环。
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: *mut AnyObject,
            response: *mut AnyObject,
            completion: *mut AnyObject,
        ) {
            unsafe {
                let session = response_session(response);
                // 先回调：系统要求处理完通知时必须调用它
                call_block0(completion);
                if let Some(session) = session {
                    eprintln!("[DSH X] 点了通知横幅 -> 会话 {session}");
                    if let Some(p) = crate::proxy() {
                        let _ = p.send_event(crate::UserEvent::AttentionClick(session));
                    }
                }
            }
        }

        /// App 在前台时系统问「要不要展示」。我们在前台且有窗口时根本不发
        /// 通知，走到这里基本是刚切回来，照常展示不影响用户。
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _center: *mut AnyObject, _notification: *mut AnyObject, completion: *mut AnyObject) {
            unsafe {
                // UNNotificationPresentationOptionBanner(1<<4) | Sound(1<<1)
                call_block1(completion, 16 | 2);
            }
        }
    }
);

// ---------------------------------------------------------------- 能力探测

/// 主 bundle 的 bundle id；`cargo run` 下没有（null），此时横幅不可用。
fn bundle_identifier() -> Option<String> {
    unsafe {
        let cls = AnyClass::get(c"NSBundle")?;
        let bundle: *mut AnyObject = msg_send![cls, mainBundle];
        if bundle.is_null() {
            return None;
        }
        let id: *mut AnyObject = msg_send![bundle, bundleIdentifier];
        if id.is_null() {
            return None;
        }
        let s: &NSString = &*(id as *const NSString);
        Some(s.to_string())
    }
}

/// 把 UserNotifications 框架拉进来（只成功一次）。失败 = 这台系统没有/不让用。
fn load_framework() -> bool {
    static LOADED: OnceCell<bool> = OnceCell::new();
    *LOADED.get_or_init(|| unsafe {
        let path = c"/System/Library/Frameworks/UserNotifications.framework/UserNotifications";
        let handle = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        if handle.is_null() {
            let err = libc::dlerror();
            let detail = if err.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(err).to_string_lossy().into_owned()
            };
            eprintln!("[DSH X] 系统通知框架不可用: {detail}");
            return false;
        }
        // 类真的注册上了才算可用（dlopen 成功但类缺失的情况没见过，防一手）
        AnyClass::get(c"UNUserNotificationCenter").is_some()
    })
}

/// 系统横幅通道是否可用：打包成 .app（有 bundle id）且框架在。
pub fn available() -> bool {
    bundle_identifier().is_some() && load_framework()
}

// ---------------------------------------------------------------- 公开接口

/// 启动时调一次：装上横幅 delegate、问一次通知权限。不可用就静默跳过。
pub fn install() {
    if !available() {
        eprintln!("[DSH X] 系统横幅不可用（需要打包成 .app），提醒只用 Dock 角标 + 弹跳");
        return;
    }

    // 先把 delegate 挂上，再问权限——顺序反了第一次点击会没有处理人
    unsafe {
        let Some(center) = center() else { return };
        let delegate = DELEGATE.get_or_init(|| {
            let delegate = NotifyDelegate::alloc();
            let delegate: Retained<NotifyDelegate> = msg_send![delegate, init];
            delegate
        });
        let ptr: *const NotifyDelegate = &**delegate;
        let _: () = msg_send![center, setDelegate: ptr as *mut AnyObject];
    }

    if ASKED.set(()).is_err() {
        return;
    }
    unsafe {
        let Some(center) = center() else { return };
        // `DSH_X_NOTIFY_NOASK=1`：只查状态不问权限。测试用——不然每跑一次
        // 自测都会弹一个系统授权框，打断人。
        if crate::support::env::flag("DSH_X_NOTIFY_NOASK") {
            let block = block2::RcBlock::new(|settings: *mut AnyObject| {
                if settings.is_null() {
                    return;
                }
                let status: i64 = msg_send![settings, authorizationStatus];
                eprintln!("[DSH X] 系统通知授权状态（未询问）={status}");
            });
            let _: () = msg_send![
                center,
                getNotificationSettingsWithCompletionHandler: handler(block)
            ];
            return;
        }
        let block = block2::RcBlock::new(|granted: i8, error: *mut AnyObject| {
            if !error.is_null() {
                eprintln!("[DSH X] 通知授权失败（有 error 返回）");
            }
            eprintln!("[DSH X] 系统通知授权 granted={}", granted != 0);
        });
        // UNAuthorizationOptionBadge(1<<0) | Sound(1<<1) | Alert(1<<2)
        let _: () = msg_send![center, requestAuthorizationWithOptions: 7usize, completionHandler: handler(block)];
    }
}

/// 发一条横幅。不可用时静默返回（角标/弹跳是另一条路）。
pub fn banner(title: &str, body: &str, session: &str) {
    if !available() {
        return;
    }
    unsafe {
        let Some(center) = center() else { return };
        let Some(content_cls) = AnyClass::get(c"UNMutableNotificationContent") else { return };
        let Some(request_cls) = AnyClass::get(c"UNNotificationRequest") else { return };
        let Some(dict_cls) = AnyClass::get(c"NSMutableDictionary") else { return };

        let content: *mut AnyObject = msg_send![content_cls, new];
        if content.is_null() {
            return;
        }
        let t = NSString::from_str(title);
        let _: () = msg_send![content, setTitle: &*t];
        let b = NSString::from_str(body);
        let _: () = msg_send![content, setBody: &*b];

        let key = NSString::from_str("session");
        let value = NSString::from_str(session);
        let info: *mut AnyObject = msg_send![dict_cls, new];
        let _: () = msg_send![info, setObject: &*value, forKey: &*key];
        let _: () = msg_send![content, setUserInfo: info];

        // 默认提示音；静音/专注模式由系统决定要不要响
        if let Some(sound_cls) = AnyClass::get(c"UNNotificationSound") {
            let sound: *mut AnyObject = msg_send![sound_cls, defaultSound];
            if !sound.is_null() {
                let _: () = msg_send![content, setSound: sound];
            }
        }

        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let ident = NSString::from_str(&format!("dshx-{serial}"));
        let trigger: *mut AnyObject = std::ptr::null_mut();
        let request: *mut AnyObject = msg_send![
            request_cls,
            requestWithIdentifier: &*ident,
            content: content,
            trigger: trigger
        ];
        if request.is_null() {
            return;
        }
        let block = block2::RcBlock::new(|error: *mut AnyObject| {
            if !error.is_null() {
                eprintln!("[DSH X] 横幅投递失败（有 error 返回）");
            }
        });
        let _: () = msg_send![
            center,
            addNotificationRequest: request,
            withCompletionHandler: handler(block)
        ];
    }
}

/// 自测：用**真 delegate 实例**走一遍系统回调入口（response/notification 传 nil）。
///
/// 页内合成的 `AttentionClick` 走不到这条：系统点横幅进的是
/// `userNotificationCenter:didReceiveNotificationResponse:`，completion 是
/// 系统给的块。这里用堆块顶替它，验的正是「拿到 completion → 调它」这一步
/// （曾经因为 block 布局读错偏移崩在 invoke 上）。
pub fn selftest_delegate() {
    if !available() {
        return;
    }
    unsafe {
        let Some(delegate) = DELEGATE.get() else {
            eprintln!("[DSH X] 自测：delegate 未安装");
            return;
        };
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let a = hits.clone();
        let b = hits.clone();
        let completion0 = handler(block2::RcBlock::new(move || {
            a.fetch_add(1, Ordering::SeqCst);
        }));
        let completion1 = handler(block2::RcBlock::new(move |_options: usize| {
            b.fetch_add(1, Ordering::SeqCst);
        }));
        let center: *mut AnyObject = center().unwrap_or(std::ptr::null_mut());
        let d: *const NotifyDelegate = &**delegate;
        let d = d as *mut AnyObject;
        let nil: *mut AnyObject = std::ptr::null_mut();
        let _: () = msg_send![
            d,
            userNotificationCenter: center,
            didReceiveNotificationResponse: nil,
            withCompletionHandler: completion0
        ];
        let _: () = msg_send![
            d,
            userNotificationCenter: center,
            willPresentNotification: nil,
            withCompletionHandler: completion1
        ];
        eprintln!(
            "[DSH X] 自测：delegate 两个回调都走通，completion 共调用 {} 次",
            hits.load(Ordering::SeqCst)
        );
    }
}

/// Dock 角标。`0` 清掉。
pub fn set_badge(count: usize) {
    unsafe {
        let Some(app) = shared_application() else { return };
        let tile: *mut AnyObject = msg_send![app, dockTile];
        if tile.is_null() {
            return;
        }
        if count == 0 {
            let _: () = msg_send![tile, setBadgeLabel: std::ptr::null_mut::<AnyObject>()];
        } else {
            let label = NSString::from_str(&count.to_string());
            let _: () = msg_send![tile, setBadgeLabel: &*label];
        }
    }
}

/// 弹一下 Dock 图标（用户切回前台/点击图标就停）。没有权限，任何形态都能用。
pub fn bounce() {
    unsafe {
        let Some(app) = shared_application() else { return };
        // NSInformationalRequest = 10：温和的一次弹跳
        let _: isize = msg_send![app, requestUserAttention: 10isize];
    }
}

/// App 是不是当前前台应用。
pub fn app_active() -> bool {
    unsafe {
        let Some(app) = shared_application() else { return false };
        msg_send![app, isActive]
    }
}

// ---------------------------------------------------------------- 内部

unsafe fn shared_application() -> Option<*mut AnyObject> {
    let cls = AnyClass::get(c"NSApplication")?;
    let app: *mut AnyObject = msg_send![cls, sharedApplication];
    (!app.is_null()).then_some(app)
}

unsafe fn center() -> Option<*mut AnyObject> {
    let cls = AnyClass::get(c"UNUserNotificationCenter")?;
    let center: *mut AnyObject = msg_send![cls, currentNotificationCenter];
    (!center.is_null()).then_some(center)
}

/// 从 `UNNotificationResponse` 里摸出 `userInfo[@"session"]`。
unsafe fn response_session(response: *mut AnyObject) -> Option<String> {
    if response.is_null() {
        return None;
    }
    let notification: *mut AnyObject = msg_send![response, notification];
    if notification.is_null() {
        return None;
    }
    let request: *mut AnyObject = msg_send![notification, request];
    if request.is_null() {
        return None;
    }
    let content: *mut AnyObject = msg_send![request, content];
    if content.is_null() {
        return None;
    }
    let info: *mut AnyObject = msg_send![content, userInfo];
    if info.is_null() {
        return None;
    }
    let key = NSString::from_str("session");
    let value: *mut AnyObject = msg_send![info, objectForKey: &*key];
    if value.is_null() {
        return None;
    }
    let text: &NSString = &*(value as *const NSString);
    Some(text.to_string())
}

/// 把 completion block 交给 ObjC 之后**不能**让 `RcBlock` 在这里被释放。
///
/// `UNUserNotificationCenter` 不保证把 completion 拷走（`addNotificationRequest`
/// 实测就没有），Block_copy 少一份引用，回调被 libdispatch 从队列里取出来时
/// 已经是野指针——栈上表现是 `EXC_BAD_ACCESS/SIGBUS`，崩在
/// `dispatch_call_block_and_release` 调 invoke 的那一下。
///
/// 一次提醒才几十字节，泄漏到进程结束；为了几个字节换一次崩溃不值。
fn handler<F: ?Sized + 'static>(block: block2::RcBlock<F>) -> *mut block2::Block<F> {
    let pointer = block2::RcBlock::as_ptr(&block);
    std::mem::forget(block);
    pointer
}

// 回调系统给的 completion block。
//
// 不自己解 block 布局：`Block_layout` 是 `isa | int32_t flags | int32_t
// reserved | invoke | descriptor`，`flags` 和 `reserved` 各 **4** 字节，
// `invoke` 在偏移 16。曾按两个 `usize` 写，`invoke` 就读成了偏移 24 的
// **descriptor**——一跳直接进 block 元数据，`EXC_BAD_ACCESS/SIGBUS`。
// block2 的 `Block::call` 用的是同一个头结构，交给它，不再手写偏移。

unsafe fn call_block0(block: *mut AnyObject) {
    if block.is_null() {
        return;
    }
    let f = &*(block as *const block2::Block<dyn Fn()>);
    f.call(());
}

unsafe fn call_block1(block: *mut AnyObject, arg: usize) {
    if block.is_null() {
        return;
    }
    let f = &*(block as *const block2::Block<dyn Fn(usize)>);
    f.call((arg,));
}

#[cfg(test)]
mod tests {
    use super::*;

    // 回归：曾经手写 block 布局（flags/reserved 按 usize 算），invoke 读到的是
    // descriptor，一点就 SIGBUS。这两条按真实布局调用，改坏了立刻红。
    #[test]
    fn call_block0_invokes_the_block() {
        static HITS: AtomicUsize = AtomicUsize::new(0);
        HITS.store(0, Ordering::SeqCst);
        let raw = handler(block2::RcBlock::new(|| {
            HITS.fetch_add(1, Ordering::SeqCst);
        }));
        unsafe { call_block0(raw as *mut AnyObject) };
        assert_eq!(HITS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn call_block1_passes_the_argument() {
        let seen = std::sync::Arc::new(AtomicUsize::new(0));
        let captured = seen.clone();
        let raw = handler(block2::RcBlock::new(move |n: usize| {
            captured.store(n, Ordering::SeqCst);
        }));
        unsafe { call_block1(raw as *mut AnyObject, 18) };
        assert_eq!(seen.load(Ordering::SeqCst), 18);
    }
}
