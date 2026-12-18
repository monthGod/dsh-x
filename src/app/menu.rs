//! macOS 应用菜单。
//!
//! wry 文档原话：macOS 剪贴板默认可用，但「your app will still need to add
//! menu item accelerators to use the clipboard shortcuts」——所以 ⌘C/⌘V/⌘A
//! 必须由真正的 NSMenu 承载，这里用 muda 建。

use muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};

/// 建菜单并挂到 NSApp，返回值的生命周期要活到进程结束
pub fn install() -> Result<Menu, Box<dyn std::error::Error>> {
    let menu = Menu::new();

    let app = Submenu::new("DSH X", true);
    app.append_items(&[
        &PredefinedMenuItem::about(Some("关于 DSH X"), None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(Some("隐藏 DSH X")),
        &PredefinedMenuItem::hide_others(Some("隐藏其他")),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(Some("退出 DSH X")),
    ])?;

    // 这四项是 DSH 输入框能用的前提
    let edit = Submenu::new("编辑", true);
    edit.append_items(&[
        &PredefinedMenuItem::undo(Some("撤销")),
        &PredefinedMenuItem::redo(Some("重做")),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::cut(Some("剪切")),
        &PredefinedMenuItem::copy(Some("拷贝")),
        &PredefinedMenuItem::paste(Some("粘贴")),
        &PredefinedMenuItem::select_all(Some("全选")),
    ])?;

    let view = Submenu::new("视图", true);
    view.append_items(&[
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::fullscreen(Some("进入全屏幕")),
    ])
    .ok();

    // 远程访问要用带 token 的完整链接，放在这里一键复制
    let tools = Submenu::new("工具", true);
    tools.append_items(&[&MenuItem::with_id(
        COPY_REMOTE_URL,
        "复制远程访问链接",
        true,
        None,
    )])?;

    menu.append_items(&[&app, &edit, &view, &tools])?;
    // 挂到 NSApp（macOS 专用）
    menu.init_for_nsapp();

    // 注意：**不要**在这里另起线程消费 muda::MenuEvent。
    // 它是全局通道，谁先 recv 谁拿走事件；这里抢走会连带吞掉托盘项的
    // 「显示/退出」，实测表现就是点托盘退出毫无反应。所有菜单事件统一由
    // 主循环的 dispatch_menu_event 处理。

    eprintln!("[dsh-x] menu installed");
    Ok(menu)
}

/// 工具菜单里「复制远程访问链接」的 item id
pub const COPY_REMOTE_URL: &str = "copy-remote-url";

/// 复制远程访问链接（由主循环在收到对应菜单事件时调用）
pub fn copy_remote_url() {
    match crate::runtime::dsh::saved_url() {
        Some(url) => {
            let mut c = std::process::Command::new("pbcopy")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .ok();
            if let Some(ref mut child) = c {
                use std::io::Write;
                let _ = child.stdin.as_mut().map(|w| w.write_all(url.as_bytes()));
            }
            eprintln!("[dsh-x] 已复制远程访问链接");
        }
        None => eprintln!("[dsh-x] 还没有链接可复制（dsh 未起来？）"),
    }
}
