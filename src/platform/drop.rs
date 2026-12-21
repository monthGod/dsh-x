//! 拖拽文件夹进窗口：不交给页面，直接走「添加工作区」。
//!
//! 路径只有**拖拽目的地自己**读得到：页面里 `DataTransfer` 的 `text/uri-list`
//! 在 WKWebView 下是空的，壳作为第三方进程读 `NSDragPboard` 也读到空
//! （系统只让这次拖拽的源和目的地读那块 pasteboard）。而 WebKit 的视图本来就
//! 实现了 `NSDraggingDestination`，所以给它的 `draggingEntered:` 和
//! `draggingUpdated:` 各换一层实现：从 `NSDraggingInfo` 里记下
//! `public.file-url`，然后**立刻调用原实现、原样返回**。
//!
//! 只换这两个方法、不改返回值，页面的拖拽/粘贴行为与改动前一模一样
//! （整类 isa-swizzling 会把页面的拖拽和 Ctrl+V 一起搞坏，那条路已删）。
//! 两个方法都挂是有原因的：`draggingEntered:` 只在进窗口时打一次，
//! `draggingUpdated:` 在拖拽期间一直打，路径快过期时能续上。
//!
//! 装不上（WebKit 实现变动）就安静返回 false，拖拽回到原生行为，不会崩。

use std::ffi::{c_void, CStr};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use objc2::ffi;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{class, msg_send, sel};
use objc2_foundation::NSString;

/// NSDragOperationCopy
const DRAG_OPERATION_COPY: usize = 1;

/// 一次拖拽最多看这么多 pasteboard item（正常人拖一两个；设上限只是防御）
const MAX_ITEMS: usize = 16;

/// 路径有效期。`draggingUpdated:` 每帧续期，所以只兜「拖进来又没松手」的残留。
const DRAG_PATH_TTL_SECS: u64 = 5;

fn imp_of(f: *const c_void) -> Imp {
    // 函数指针和 Imp 在 macOS 上是同一种东西（都指向 Objective-C 方法体）
    unsafe { std::mem::transmute::<*const c_void, Imp>(f) }
}

// ---------------------------------------------------------------------------
// 给拖拽目的地包一层
// ---------------------------------------------------------------------------

/// `draggingEntered:` 的原实现。只允许装一次。
static ORIGINAL_DRAGGING_ENTERED: OnceLock<Imp> = OnceLock::new();

/// `draggingUpdated:` 的原实现。
static ORIGINAL_DRAGGING_UPDATED: OnceLock<Imp> = OnceLock::new();

/// NSDraggingDestination 这几个方法的真实签名（NSDragOperation 是 NSUInteger）
type DraggingFn =
    unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;

/// 记下这次拖拽里的文件夹。
///
/// 日志只在路径变化时打，免得 `draggingUpdated:` 每帧刷屏。
unsafe fn record_dragging_info(info: *mut AnyObject) {
    unsafe {
        let Some(path) = dragged_folders(info)
            .into_iter()
            .next()
            .and_then(|p| p.to_str().map(str::to_owned))
        else {
            return;
        };
        let mut slot = match LAST_DRAG.lock() {
            Ok(slot) => slot,
            Err(_) => return,
        };
        let changed = slot.as_ref().map(|(known, _)| known != &path).unwrap_or(true);
        if changed && crate::support::env::flag("DSH_X_DEBUG") {
            eprintln!("[DSH X] 拖拽目的地: 拿到文件夹 {path}");
        }
        *slot = Some((path, std::time::Instant::now()));
    }
}

/// 我们的包装：先把这次拖拽的文件夹记下来，再把控制权原样交回 WebKit。
unsafe extern "C" fn dshx_dragging_entered(
    this: *mut AnyObject,
    cmd: Sel,
    info: *mut AnyObject,
) -> usize {
    unsafe {
        record_dragging_info(info);
        match ORIGINAL_DRAGGING_ENTERED.get() {
            // 原实现不能省：拖拽的视觉反馈和后续事件都靠它
            Some(original) => {
                let original: DraggingFn = std::mem::transmute::<Imp, DraggingFn>(*original);
                original(this, cmd, info)
            }
            None => DRAG_OPERATION_COPY,
        }
    }
}

/// 同上：拖拽在窗口里移动的每一帧都刷新一次时间戳。
unsafe extern "C" fn dshx_dragging_updated(
    this: *mut AnyObject,
    cmd: Sel,
    info: *mut AnyObject,
) -> usize {
    unsafe {
        record_dragging_info(info);
        match ORIGINAL_DRAGGING_UPDATED.get() {
            Some(original) => {
                let original: DraggingFn = std::mem::transmute::<Imp, DraggingFn>(*original);
                original(this, cmd, info)
            }
            None => DRAG_OPERATION_COPY,
        }
    }
}

/// 这个视图类自己认不认「文件拖拽」（`registeredDraggedTypes` 里有没有 file-url）。
unsafe fn accepts_file_drops(view: *mut AnyObject) -> bool {
    unsafe {
        let responds: bool = msg_send![view, respondsToSelector: sel!(registeredDraggedTypes)];
        if !responds {
            return false;
        }
        let types: *mut AnyObject = msg_send![view, registeredDraggedTypes];
        if types.is_null() {
            return false;
        }
        let count: usize = msg_send![types, count];
        for i in 0..count.min(MAX_ITEMS) {
            let item: *mut AnyObject = msg_send![types, objectAtIndex: i];
            if item.is_null() {
                continue;
            }
            // 认这几种名字：新式 UTI（file-url / public.folder）和老式的
            // NSFilenamesPboardType。实测 WKWebView 报的是老的
            // `NSFilenamesPboardType`，所以必须按包含匹配，不能等值比。
            let name = (&*(item as *const NSString)).to_string();
            if name.contains("file-url")
                || name.contains("Filenames")
                || name.contains("public.folder")
            {
                return true;
            }
        }
        false
    }
}

/// 换掉一个方法的实现，返回原实现（换不到返回 `None`）。
unsafe fn patch_method(
    cls: *const AnyClass,
    name: Sel,
    replacement: *const c_void,
) -> Option<Imp> {
    unsafe {
        let method = ffi::class_getInstanceMethod(cls, name);
        if method.is_null() {
            return None;
        }
        ffi::method_setImplementation(method, imp_of(replacement))
    }
}

/// 在视图树里找到真正接收拖拽的那个视图，包上它。
///
/// 顶层是 WKWebView，但拖拽可能落在它内部任何一层子视图上，所以按视图树
/// 逐个问「你注册了文件拖拽吗」，第一个答是的就装。装不上返回 false。
/// 重复调用安全：已经装过就直接判定成功。
pub fn intercept_drag_destination(webview: *mut AnyObject) -> bool {
    if webview.is_null() {
        return false;
    }
    // 逃生阀：万一这层包装又踩到 WebKit 的坑，一个环境变量就能关掉
    if crate::support::env::flag("DSH_X_DROP_OFF") {
        return false;
    }

    let mut views = vec![webview];
    let mut i = 0;
    while i < views.len() && views.len() < 64 {
        let view = views[i];
        i += 1;
        unsafe {
            let subviews: *mut AnyObject = msg_send![view, subviews];
            if subviews.is_null() {
                continue;
            }
            let count: usize = msg_send![subviews, count];
            for j in 0..count.min(32) {
                let child: *mut AnyObject = msg_send![subviews, objectAtIndex: j];
                if !child.is_null() {
                    views.push(child);
                }
            }
        }
    }

    let debug = crate::support::env::flag("DSH_X_DEBUG");
    let mut patched = None;
    for view in &views {
        unsafe {
            if !accepts_file_drops(*view) {
                continue;
            }
            let cls = ffi::object_getClass(*view);
            if cls.is_null() {
                continue;
            }
            // 已经是我们装的（第二次扫描）：不用再装
            if ORIGINAL_DRAGGING_ENTERED.get().is_some() {
                patched = Some(class_name(cls));
                break;
            }
            // 两个方法各包一层：entered 打头，updated 每帧续期
            let entered = patch_method(
                cls,
                sel!(draggingEntered:),
                dshx_dragging_entered as *const c_void,
            );
            let Some(entered) = entered else {
                continue;
            };
            let _ = ORIGINAL_DRAGGING_ENTERED.set(entered);
            // updated 装不上不算失败：entered 已经能把路径记下来
            if let Some(updated) = patch_method(
                cls,
                sel!(draggingUpdated:),
                dshx_dragging_updated as *const c_void,
            ) {
                let _ = ORIGINAL_DRAGGING_UPDATED.set(updated);
            }
            patched = Some(class_name(cls));
            break;
        }
    }

    if debug {
        // 扫不到时把每个视图注册的拖拽类型打出来：到底是「没注册」还是
        // 「注册了别的名字」，这两种情况的修法完全不同。
        if patched.is_none() {
            for view in &views {
                unsafe {
                    let types: *mut AnyObject = msg_send![*view, registeredDraggedTypes];
                    let list = if types.is_null() {
                        "(无)".to_owned()
                    } else {
                        let n: usize = msg_send![types, count];
                        (0..n.min(8))
                            .map(|i| {
                                let it: *mut AnyObject = msg_send![types, objectAtIndex: i];
                                if it.is_null() {
                                    "?".to_owned()
                                } else {
                                    (&*(it as *const NSString)).to_string()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    };
                    eprintln!(
                        "[DSH X] 拖拽目的地: {} 注册类型={list}",
                        class_name(ffi::object_getClass(*view))
                    );
                }
            }
        }
        match &patched {
            Some(name) => eprintln!("[DSH X] 拖拽目的地: 已包 {name} 的拖拽方法"),
            None => {
                eprintln!("[DSH X] 拖拽目的地: 没找到注册文件拖拽的视图，视图树={:?}",
                    views.iter().map(|v| unsafe { class_name(ffi::object_getClass(*v)) }).collect::<Vec<_>>()
                );
            }
        }
    }
    patched.is_some()
}

/// 调试用：把整个视图树连同类名打印出来（回答「拖拽到底落在哪个视图上」）。
pub fn dump_content_view(root: *mut AnyObject) {
    unsafe {
        if root.is_null() {
            return;
        }
        let content: *mut AnyObject = msg_send![root, contentView];
        eprintln!("[DSH X] 视图树:");
        walk(content, 0);
    }
}

unsafe fn walk(view: *mut AnyObject, depth: usize) {
    unsafe {
        if view.is_null() || depth > 24 {
            return;
        }
        let cls = class_name(ffi::object_getClass(view));
        eprintln!("[DSH X]   {:width$}{cls}", "", width = depth * 2);
        let subviews: *mut AnyObject = msg_send![view, subviews];
        if subviews.is_null() {
            return;
        }
        let count: usize = msg_send![subviews, count];
        for j in 0..count.min(64) {
            let child: *mut AnyObject = msg_send![subviews, objectAtIndex: j];
            walk(child, depth + 1);
        }
    }
}

fn class_name(cls: *const AnyClass) -> String {
    unsafe {
        let ptr = ffi::class_getName(cls);
        if ptr.is_null() {
            return String::new();
        }
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

// ---------------------------------------------------------------------------
// 拖拽内容
// ---------------------------------------------------------------------------

/// 从拖拽 session 的 pasteboard 里取出文件夹路径。
///
/// Finder 给的是 `public.file-url`（`file:///…`）；这里只认这一种，再按
/// NSURL.path 解出真实路径（百分号转义、中文都交给 NSURL）。
unsafe fn dragged_folders(sender: *mut AnyObject) -> Vec<PathBuf> {
    unsafe {
        if sender.is_null() {
            return Vec::new();
        }
        let pasteboard: *mut AnyObject = msg_send![sender, draggingPasteboard];
        folders_of_pasteboard(pasteboard)
    }
}

/// 从一块 pasteboard 里取出文件夹路径（拖拽 session 里就是这么一块）。
unsafe fn folders_of_pasteboard(pasteboard: *mut AnyObject) -> Vec<PathBuf> {
    let mut out = Vec::new();
    unsafe {
        if pasteboard.is_null() {
            return out;
        }
        let kind = NSString::from_str("public.file-url");
        // 有的拖拽源不给 pasteboardItems，只在 pasteboard 自己身上答 stringForType:
        let direct: *mut AnyObject = msg_send![pasteboard, stringForType: &*kind];
        if !direct.is_null() {
            let url = &*(direct as *const NSString);
            if let Some(path) = url_to_path(&url.to_string()) {
                if path.is_dir() {
                    out.push(path);
                }
            }
        }
        let items: *mut AnyObject = msg_send![pasteboard, pasteboardItems];
        if items.is_null() {
            return out;
        }
        let count: usize = msg_send![items, count];
        for i in 0..count.min(MAX_ITEMS) {
            let item: *mut AnyObject = msg_send![items, objectAtIndex: i];
            if item.is_null() {
                continue;
            }
            let value: *mut AnyObject = msg_send![item, stringForType: &*kind];
            if value.is_null() {
                continue;
            }
            let url = &*(value as *const NSString);
            if let Some(path) = url_to_path(&url.to_string()) {
                if path.is_dir() {
                    out.push(path);
                }
            }
        }
    }
    out
}

/// 包一层之后记下的路径，等页面 `drop` 时来取。
static LAST_DRAG: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);

/// 取这次拖拽的文件夹路径。超过 [`DRAG_PATH_TTL_SECS`] 视为上一次的残留。
pub fn take_drag_folder() -> Option<String> {
    let mut slot = LAST_DRAG.lock().ok()?;
    match slot.take() {
        Some((path, at)) if at.elapsed().as_secs() < DRAG_PATH_TTL_SECS => Some(path),
        _ => None,
    }
}

/// 现场兜底：直接问系统那块拖拽 pasteboard。
///
/// 包装装不上（或已经过期）时还有这一条；拿不到就是拿不到，返回 `None`。
pub fn drag_folder() -> Option<String> {
    unsafe {
        // NSDragPboard 是历史常量，值就是字符串 "NSDragPboard"
        let name = NSString::from_str("NSDragPboard");
        let pasteboard: *mut AnyObject =
            msg_send![class!(NSPasteboard), pasteboardWithName: &*name];
        if pasteboard.is_null() {
            return None;
        }
        folders_of_pasteboard(pasteboard)
            .into_iter()
            .next()
            .and_then(|p| p.to_str().map(str::to_owned))
    }
}

/// `file:///Users/…` → 本地路径。优先用 NSURL 解析，解析不出来再自己剥前缀。
fn url_to_path(text: &str) -> Option<PathBuf> {
    unsafe {
        let ns = NSString::from_str(text);
        let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: &*ns];
        if !url.is_null() {
            let path: *mut AnyObject = msg_send![url, path];
            if !path.is_null() {
                let text = (*(path as *const NSString)).to_string();
                if !text.is_empty() {
                    return Some(PathBuf::from(text));
                }
            }
        }
    }
    let rest = text.strip_prefix("file://")?;
    Some(PathBuf::from(percent_decode(rest)))
}

/// 只处理 %XX；拖拽 URL 里不会有多字节原始字符。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::percent_decode;

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("/a/My%20Folder"), "/a/My Folder");
        assert_eq!(percent_decode("/a/%E4%B8%AD%E6%96%87"), "/a/中文");
        assert_eq!(percent_decode("/a/100%"), "/a/100%");
    }
}
