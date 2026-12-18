//! `<input type="file">` 支持。
//!
//! wry 没有暴露 WKUIDelegate 的 `runOpenPanelWithParameters:initiatedByFrame:completionHandler:`，
//! 点上传按钮时什么都不会发生。这里不是替换 delegate（那会丢掉 wry 自己实现的
//! alert/confirm 弹窗），而是**给已有的 delegate 实例换一个子类**
//! （isa-swizzling，KVO 用的就是这招）：子类只覆写 runOpenPanel 这一个方法，
//! 其它方法照旧从 wry 的父类继承。
//!
//! 这样做的代价是「依赖 wry 的实现细节」，所以：
//!   - 只在 macOS 上、且 delegate 非 nil 时才动手；
//!   - 装不上就安静跳过（上传不可用，但别的都正常，不会崩）。

use std::ffi::{c_void, CStr};

use objc2::ffi::{self};
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{class, msg_send, sel};

/// NSModalResponseOK
const NS_MODAL_RESPONSE_OK: i64 = 1;

unsafe extern "C-unwind" fn run_open_panel(
    _this: &AnyObject,
    _cmd: Sel,
    _web_view: *mut AnyObject,
    _parameters: *mut AnyObject,
    _frame: *mut AnyObject,
    completion: *mut c_void,
) {
    if completion.is_null() {
        return;
    }

    unsafe {
        let panel: *mut AnyObject = msg_send![class!(NSOpenPanel), openPanel];
        if panel.is_null() {
            return;
        }
        let _: () = msg_send![panel, setCanChooseFiles: true];
        let _: () = msg_send![panel, setCanChooseDirectories: false];
        let _: () = msg_send![panel, setAllowsMultipleSelection: true];

        // 同步模态：用户选完才返回。期间 tao 的事件循环被阻塞，
        // 但这正是原生对话框的预期行为。
        let response: i64 = msg_send![panel, runModal];

        let block: &block2::Block<dyn Fn(*mut AnyObject)> = &*(completion as *const _);
        if response == NS_MODAL_RESPONSE_OK {
            let urls: *mut AnyObject = msg_send![panel, URLs];
            block.call((urls,));
        } else {
            // 取消：传 nil
            block.call((std::ptr::null_mut(),));
        }
    }
}

/// 给 `webview` 当前挂的 UIDelegate 换一个子类，让它支持文件选择。
///
/// 必须在上线程（UI 线程）调用。装不上返回 false，不 panic。
pub fn install(webview: *mut AnyObject) -> bool {
    if webview.is_null() {
        return false;
    }
    unsafe {
        let delegate: *mut AnyObject = msg_send![webview, UIDelegate];
        if delegate.is_null() {
            return false;
        }

        // 已经换过就别重复包装（否则会一直套子类）
        let current: *const AnyClass = ffi::object_getClass(delegate) as *const AnyClass;
        let existing = class_name(current);
        if existing == "DshxUIDelegate" {
            return true;
        }

        let name = c"DshxUIDelegate";
        let sub = ffi::objc_allocateClassPair(current as *mut AnyClass, name.as_ptr(), 0);
        if sub.is_null() {
            return false;
        }

        let sel = sel!(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:);
        // v = void, @ = 对象；self + _cmd + webview + parameters + frame + completion
        let types = c"v@:@@@@";
        let imp_fn: ffi::IMP = std::mem::transmute::<
            unsafe extern "C-unwind" fn(
                &AnyObject,
                Sel,
                *mut AnyObject,
                *mut AnyObject,
                *mut AnyObject,
                *mut c_void,
            ),
            ffi::IMP,
        >(run_open_panel);
        let imp = imp_fn.expect("run_open_panel 不是空指针");
        let added = ffi::class_addMethod(sub, sel, imp, types.as_ptr());
        if !added.as_bool() {
            ffi::objc_disposeClassPair(sub);
            return false;
        }

        ffi::objc_registerClassPair(sub);
        // 只换这一个实例的类，不影响别的 delegate
        let _ = AnyObject::set_class(&*delegate, &*sub);
        true
    }
}

fn class_name(cls: *const AnyClass) -> String {
    unsafe {
        let ptr = ffi::class_getName(cls as *mut AnyClass);
        if ptr.is_null() {
            return String::new();
        }
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}
