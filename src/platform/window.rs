//! 原生窗口动作：wry/tao 在「事件回调」场景下做不到的 AppKit 操作。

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
