// 一次性探针：枚举 WKWebView 的实例方法，看有哪些"释放/暂停"相关 API 可用。
// 运行：cargo run --release --example probe_close

use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{class, msg_send, ClassType};
use std::ffi::{CStr, CString};

extern "C" {
    fn class_copyMethodList(cls: *const AnyClass, out_count: *mut u32) -> *mut *const AnyObject;
    fn method_getName(m: *const AnyObject) -> Sel;
    fn sel_getName(s: Sel) -> *const std::os::raw::c_char;
    fn free(p: *mut std::os::raw::c_void);
}

fn dump_class(name: &str) {
    let cname = CString::new(name).unwrap();
    let cls = AnyClass::get(&cname);
    let Some(cls) = cls else {
        println!("{name}: 找不到类");
        return;
    };
    let mut count: u32 = 0;
    unsafe {
        let list = class_copyMethodList(&*cls as *const AnyClass, &mut count);
        if list.is_null() {
            println!("{name}: 无实例方法");
            return;
        }
        let mut hits = Vec::new();
        for i in 0..count as usize {
            let m = *list.add(i);
            let sel = method_getName(m);
            let c = CStr::from_ptr(sel_getName(sel));
            let s = c.to_string_lossy();
            let low = s.to_lowercase();
            if low.contains("close")
                || low.contains("suspend")
                || low.contains("pause")
                || low.contains("active")
                || low.contains("throttle")
                || low.contains("snapshot")
            {
                hits.push(s.to_string());
            }
        }
        free(list as *mut std::os::raw::c_void);
        println!("{name}: 共 {} 个实例方法，命中 {} 个：", count, hits.len());
        for h in hits {
            println!("    {h}");
        }
    }
}

fn main() {
    println!("== WKWebView 实例方法探针 ==");
    // 必须先让 WebKit 框架真正加载（否则类未注册）。
    let wk_cls = objc2_web_kit::WKWebView::class();
    println!("WKWebView 类指针 = {:p}", &*wk_cls as *const AnyClass);
    dump_class("WKWebView");
    println!("\n== 父类链上是否有 close ==");
    let mut cls: *const AnyClass = &*objc2_web_kit::WKWebView::class() as *const AnyClass;
    while !cls.is_null() {
        unsafe {
            let name = CStr::from_ptr(objc2::ffi::class_getName(cls)).to_string_lossy().to_string();
            let has_close: bool = msg_send![cls, respondsToSelector: objc2::sel!(close)];
            let has_suspend: bool = msg_send![cls, respondsToSelector: objc2::sel!(setAllMediaPlaybackSuspended:completionHandler:)];
            println!("  {name}: close={has_close} setAllMediaPlaybackSuspended={has_suspend}");
            cls = objc2::ffi::class_getSuperclass(cls);
        }
    }
    let _ = class!(NSObject);
    let _: *mut AnyObject = std::ptr::null_mut();
}
