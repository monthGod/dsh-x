//! macOS 原生桥：菜单栏图标、渲染进程看门狗。
//!
//! 这些都是 wry 没暴露、必须自己用 objc 补的部分（方案 §5）。
//! 原则：**任何私有/可选 selector 调用前先 respondsToSelector，并用
//! `objc2::exception::catch` 兜住**——P0 实测过，强调一个不存在的 selector
//! 会直接 SIGABRT，Rust 侧无法捕获。

use std::ffi::c_void;

use objc2::runtime::AnyObject;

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
        // 图标：用系统符号（模板图，自动适配深浅色）
        let img_cls = objc2::class!(NSImage);
        let name = objc2_foundation::NSString::from_str("terminal");
        let img: *mut AnyObject = objc2::msg_send![
            img_cls,
            imageWithSystemSymbolName: &*name,
            accessibilityDescription: std::ptr::null::<AnyObject>()
        ];
        let button: *mut AnyObject = objc2::msg_send![item, button];
        if !button.is_null() && !img.is_null() {
            let _: () = objc2::msg_send![button, setImage: img];
            // NSImageOnly = 1：只显示图标
            let _: () = objc2::msg_send![button, setImagePosition: 1i64];
        }
        if !menu.is_null() {
            let _: () = objc2::msg_send![item, setMenu: menu];
        }
        // 让图标可见（某些情况下默认隐藏）
        let _: () = objc2::msg_send![item, setVisible: true];
        Some(item as usize)
    }
}
