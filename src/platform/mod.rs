//! macOS 原生能力：wry/tao 没暴露、必须自己用 AppKit/WKWebView 补的部分。
//!
//! 换成别的平台时，这一层就是唯一需要整体替换的地方。

pub mod devtools;
pub mod drop;
pub mod filedialog;
pub mod guest;
pub mod live;
pub mod mac;
pub mod notify;
pub mod window;
