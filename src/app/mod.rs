//! 壳自己的 UI 与生命周期：窗口、标题栏、菜单、托盘、三态页面。
//!
//! 这一层只关心「用户看到什么、点了什么」，不碰 dsh 进程和 WebKit。

pub mod chrome;
pub mod live;
pub mod menu;
pub mod pages;
#[cfg(target_os = "macos")]
pub mod preview;
pub mod tray;

mod shell;

pub use shell::{build_webview, hide_titlebar, next_timer, renderer_alive, App, Ui};
