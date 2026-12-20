use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use once_cell::sync::OnceCell;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, ClassType};

/// 点击目标：**必须**活到进程结束（NSControl 的 target 是弱引用）
static TARGET: OnceCell<Retained<StatusTarget>> = OnceCell::new();
/// 状态栏项 / 下拉菜单：popUpStatusItemMenu: 要用
static STATUS_ITEM: OnceCell<usize> = OnceCell::new();
static STATUS_MENU: OnceCell<usize> = OnceCell::new();
/// 这一次点击要不要在窗口聚焦之后补弹下拉
static PENDING_MENU: AtomicBool = AtomicBool::new(false);

define_class!(
    /// 托盘按钮的点击目标。
    ///
    /// **不挂 menu**：挂了 menu，点图标是 AppKit 自己在 mouseDown 里弹菜单，
    /// 我们既拿不到 target/action，也没法保证「先聚焦窗口、再弹菜单」的顺序。
    /// 现在的顺序是：点击 → 发 Show（还原 + 唤醒 + 聚焦）→ Show 处理完再
    /// popUpStatusItemMenu: 把下拉补上。菜单在窗口已经 key 的情况下弹出，
    /// 就不会被「窗口变 key」这件事顺手关掉。
    #[unsafe(super(NSObject))]
    #[name = "DshxStatusTarget"]
    struct StatusTarget;

    impl StatusTarget {
        #[unsafe(method(statusItemClicked:))]
        fn clicked(&self, _sender: *mut AnyObject) {
            PENDING_MENU.store(true, Ordering::SeqCst);
            // 复用主循环里「托盘 Show」那条路：还原窗口 → 唤醒页面 → 聚焦
            if let Some(p) = crate::proxy() {
                let _ = p.send_event(crate::UserEvent::Show);
            }
        }

    }
);

/// 这次 Show 是不是托盘点击来的（取走标记）
pub fn take_pending_menu() -> bool {
    PENDING_MENU.swap(false, Ordering::SeqCst)
}

/// 真正弹菜单（主线程调用）。会一直阻塞到菜单关闭——这是 AppKit 的追踪循环。
pub fn pop_menu() {
    let (Some(item), Some(menu)) = (STATUS_ITEM.get(), STATUS_MENU.get()) else {
        return;
    };
    unsafe {
        let item = *item as *mut AnyObject;
        let menu = *menu as *mut AnyObject;
        if item.is_null() || menu.is_null() {
            return;
        }
        // 10.14 起标 deprecated，但 macOS 26 上仍在（实测 respondsToSelector = true）
        let ok: bool = objc2::msg_send![item, respondsToSelector: objc2::sel!(popUpStatusItemMenu:) ];
        if ok {
            let t0 = std::time::Instant::now();
            let _: () = objc2::msg_send![item, popUpStatusItemMenu: menu];
            eprintln!("[dsh-x] 下拉菜单关闭，共展示 {}ms", t0.elapsed().as_millis());
        }
    }
}

/// 菜单栏图标：装好并持有（返回后 statusItem 由 NSStatusBar 持有，我们只留指针做可见性切换）
pub fn install_status_item(menu: *mut c_void) -> Option<usize> {
    unsafe {
        let bar_cls = objc2::class!(NSStatusBar);
        let bar: *mut AnyObject = objc2::msg_send![bar_cls, systemStatusBar];
        if bar.is_null() {
            return None;
        }
        // NSVariableStatusItemLength = -1
        let item: *mut AnyObject = objc2::msg_send![bar, statusItemWithLength: -1.0f64];
        if item.is_null() {
            return None;
        }
        // 图标：优先用 App 包里的模板图（TrayIconTemplate.png，自动适配深浅色），
        // 找不到才退回系统符号，保证任何打包形态都不会没有图标。
        let img_cls = objc2::class!(NSImage);
        let template_name = objc2_foundation::NSString::from_str("TrayIconTemplate");
        let mut img: *mut AnyObject = objc2::msg_send![img_cls, imageNamed: &*template_name];
        if !img.is_null() {
            // 模板图：菜单栏按系统语义染色（深色栏里就是白色）
            let _: () = objc2::msg_send![img, setTemplate: true];
        } else {
            let name = objc2_foundation::NSString::from_str("terminal");
            img = objc2::msg_send![
                img_cls,
                imageWithSystemSymbolName: &*name,
                accessibilityDescription: std::ptr::null::<AnyObject>()
            ];
        }
        let button: *mut AnyObject = objc2::msg_send![item, button];
        if !button.is_null() && !img.is_null() {
            let _: () = objc2::msg_send![button, setImage: img];
            // NSImageOnly = 1：只显示图标
            let _: () = objc2::msg_send![button, setImagePosition: 1i64];
        }
        // 不 setMenu：菜单留着，由点击后自己 popUpStatusItemMenu: 弹出。
        if !menu.is_null() {
            let _ = STATUS_MENU.set(menu as usize);
        }
        let _ = STATUS_ITEM.set(item as usize);

        let target: Retained<StatusTarget> = objc2::msg_send![StatusTarget::class(), new];
        let tptr: *mut AnyObject = Retained::as_ptr(&target) as *mut AnyObject;
        if !button.is_null() {
            let _: () = objc2::msg_send![button, setTarget: tptr];
            let _: () = objc2::msg_send![button, setAction: objc2::sel!(statusItemClicked:)];
            // NSEventMaskLeftMouseUp(1<<2) | NSEventMaskRightMouseUp(1<<4)：
            // 左键右键都走同一个入口（右键也是「亮窗口 + 下拉」）
            let mask: usize = (1 << 2) | (1 << 4);
            let _: () = objc2::msg_send![button, sendActionOn: mask];
        }
        let _ = TARGET.set(target);

        // 让图标可见（某些情况下默认隐藏）
        let _: () = objc2::msg_send![item, setVisible: true];
        Some(item as usize)
    }
}
