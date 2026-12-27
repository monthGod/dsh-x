//! macOS 应用菜单。
//!
//! wry 文档原话：macOS 剪贴板默认可用，但「your app will still need to add
//! menu item accelerators to use the clipboard shortcuts」——所以 ⌘C/⌘V/⌘A
//! 必须由真正的 NSMenu 承载，这里用 muda 建。

use std::cell::RefCell;

use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};

thread_local! {
    /// 「开发者功能」的勾选状态由我们自己维护，要留着句柄才能改；
    /// 检查器那一项跟着一起变灰/可用，所以两个句柄都存下来。
    static DEV_ITEMS: RefCell<Option<(CheckMenuItem, MenuItem)>> = const { RefCell::new(None) };
    /// 「复制远程访问链接」：失败时临时置灰并改写标题，几秒后恢复。
    static COPY_ITEM: RefCell<Option<MenuItem>> = const { RefCell::new(None) };
    /// 「复制公网访问链接」：同样要能临时置灰（还没配公网地址时）。
    static COPY_PUBLIC_ITEM: RefCell<Option<MenuItem>> = const { RefCell::new(None) };
}

/// 正常标题 / 不可用时的标题（失败反馈靠它，几秒后恢复）
const COPY_TITLE: &str = "复制远程访问链接";
const COPY_UNAVAILABLE: &str = "复制远程访问链接（当前不可用）";
const COPY_PUBLIC_TITLE: &str = "复制公网访问链接";
const COPY_PUBLIC_UNAVAILABLE: &str = "复制公网访问链接（未配置）";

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
    let copy_url = MenuItem::with_id(COPY_REMOTE_URL, COPY_TITLE, true, None);
    COPY_ITEM.with(|c| *c.borrow_mut() = Some(copy_url.clone()));
    // 手机在外面用的是公网地址，和上面那条（本机带 token 的链接）不是一回事
    let copy_public = MenuItem::with_id(COPY_PUBLIC_URL, COPY_PUBLIC_TITLE, true, None);
    COPY_PUBLIC_ITEM.with(|c| *c.borrow_mut() = Some(copy_public.clone()));
    let edit_remote = MenuItem::with_id(EDIT_REMOTE_CONFIG, EDIT_REMOTE_TITLE, true, None);
    let open_remote_file = MenuItem::with_id(OPEN_REMOTE_FILE, OPEN_REMOTE_FILE_TITLE, true, None);
    let reload_remote = MenuItem::with_id(RELOAD_REMOTE_CONFIG, RELOAD_REMOTE_TITLE, true, None);

    // 开发者功能：默认关闭（inspector 会常驻对象，和「低内存」目标冲突），
    // 勾选后立刻对宿主页和现存 guest 生效，不用重启。
    // 不另开「开发者」子菜单——这些是排障入口，平铺在「工具」里更好找。
    let dev_on = crate::platform::devtools::enabled();
    let dev_toggle = CheckMenuItem::with_id(DEV_TOGGLE, "开发者功能", true, dev_on, None);
    let dev_inspect = MenuItem::with_id(
        DEV_INSPECT,
        "打开网页检查器",
        dev_on,
        Some(Accelerator::new(Modifiers::ALT | Modifiers::META, Code::KeyI)),
    );
    let dev_log = MenuItem::with_id(DEV_LOG, "打开日志文件", true, None);
    let dev_diag = MenuItem::with_id(DEV_DIAG, "复制诊断信息", true, None);
    DEV_ITEMS.with(|c| *c.borrow_mut() = Some((dev_toggle.clone(), dev_inspect.clone())));

    tools.append_items(&[
        &copy_url,
        &copy_public,
        &edit_remote,
        &open_remote_file,
        &reload_remote,
        &PredefinedMenuItem::separator(),
        &dev_toggle,
        &dev_inspect,
        &PredefinedMenuItem::separator(),
        &dev_log,
        &dev_diag,
    ])?;

    menu.append_items(&[&app, &edit, &view, &tools])?;
    // 挂到 NSApp（macOS 专用）
    menu.init_for_nsapp();

    // 注意：**不要**在这里另起线程消费 muda::MenuEvent。
    // 它是全局通道，谁先 recv 谁拿走事件；这里抢走会连带吞掉托盘项的
    // 「显示/退出」，实测表现就是点托盘退出毫无反应。所有菜单事件统一由
    // 主循环的 dispatch_menu_event 处理。

    eprintln!("[DSH X] menu installed");
    Ok(menu)
}

/// 工具菜单里「复制远程访问链接」的 item id
pub const COPY_REMOTE_URL: &str = "copy-remote-url";
/// 「复制公网访问链接」：配置文件里的 publicUrl
pub const COPY_PUBLIC_URL: &str = "copy-public-url";
/// 「远程配置…」：在页面里打开配置表单（页面没就绪时退回改文件）
pub const EDIT_REMOTE_CONFIG: &str = "edit-remote-config";
/// 「打开配置文件…」：直接拿编辑器改 remote.json
pub const OPEN_REMOTE_FILE: &str = "open-remote-file";
/// 「重新加载远程配置」：重读文件并重启 dsh，让新的 publicUrl 生效
pub const RELOAD_REMOTE_CONFIG: &str = "reload-remote-config";

const EDIT_REMOTE_TITLE: &str = "远程配置…";
const OPEN_REMOTE_FILE_TITLE: &str = "打开配置文件…";
const RELOAD_REMOTE_TITLE: &str = "重新加载远程配置";

/// 勾选/取消「开发者功能」
pub const DEV_TOGGLE: &str = "dev-toggle";
/// ⌥⌘I：打开当前页的网页检查器
pub const DEV_INSPECT: &str = "dev-inspect";
/// 在 Finder 里显示日志文件
pub const DEV_LOG: &str = "dev-log";
/// 把诊断信息（版本、pid、内存）复制到剪贴板
pub const DEV_DIAG: &str = "dev-diag";

/// 同步「开发者功能」的勾选与「打开网页检查器」的可用性
pub fn set_dev_checked(on: bool) {
    DEV_ITEMS.with(|c| {
        if let Some((toggle, inspect)) = c.borrow().as_ref() {
            toggle.set_checked(on);
            inspect.set_enabled(on);
        }
    });
}

/// 复制远程访问链接（由主循环在收到对应菜单事件时调用）
pub fn copy_remote_url() {
    match crate::host::auth::saved_url() {
        Some(url) => {
            copy_to_clipboard(&url);
            eprintln!("[DSH X] 已复制远程访问链接");
        }
        None => {
            eprintln!("[DSH X] 还没有链接可复制（dsh 未起来？）");
            flash_unavailable(&COPY_ITEM, COPY_UNAVAILABLE);
        }
    }
}

/// 复制公网访问链接（配置文件里的 `publicUrl`）。
///
/// 手机在蜂窝网络下用的是这条；本机那条带 token 的链接对它没用——token 每次
/// 启动都换，而且回环地址在手机上是「手机自己」。
pub fn copy_public_url() {
    match crate::host::remote::Remote::load().public_url {
        Some(url) => {
            copy_to_clipboard(&url);
            eprintln!("[DSH X] 已复制公网访问链接 {url}");
        }
        None => {
            eprintln!("[DSH X] 还没配置 publicUrl（工具 → 远程配置…）");
            flash_unavailable(&COPY_PUBLIC_ITEM, COPY_PUBLIC_UNAVAILABLE);
        }
    }
}

/// 打开远程配置：没有就写一份带说明的空模板，再用默认编辑器打开
pub fn edit_remote_config() {
    let path = crate::host::remote::Remote::ensure_file();
    match std::process::Command::new("open").arg("-e").arg(&path).spawn() {
        Ok(_) => eprintln!("[DSH X] 打开远程配置 {}", path.display()),
        Err(e) => eprintln!("[DSH X] 打不开编辑器（配置文件在 {}）: {e}", path.display()),
    }
}

/// 把文本塞进剪贴板
fn copy_to_clipboard(text: &str) {
    let mut child = std::process::Command::new("pbcopy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .ok();
    if let Some(ref mut c) = child {
        use std::io::Write;
        let _ = c.stdin.as_mut().map(|w| w.write_all(text.as_bytes()));
    }
}

/// 失败反馈：置灰 + 标题追加「（当前不可用）」+ 一次系统提示音，3 秒后恢复。
///
/// 不用 NSAlert：这里只是一次「点了没成功」，弹窗要用户再点一下才能消掉，
/// 比菜单项自己说明更打断。恢复由主循环的 `UserEvent::CopyUrlRestore` 做，
/// 不在这里 sleep 阻塞 UI 线程。
fn flash_unavailable(slot: &'static std::thread::LocalKey<RefCell<Option<MenuItem>>>, title: &'static str) {
    let item = slot.with(|c| c.borrow().clone());
    let Some(item) = item else {
        return;
    };
    item.set_text(title);
    item.set_enabled(false);
    eprintln!("[DSH X] 菜单项置灰（3s 后恢复）");
    objc2_app_kit::NSBeep();
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        if let Some(p) = crate::proxy() {
            let _ = p.send_event(crate::UserEvent::CopyUrlRestore);
        }
    });
}

/// 恢复「复制远程访问链接」的标题与可用性（主循环收到延迟事件后调用）。
pub fn restore_copy_item() {
    COPY_ITEM.with(|c| {
        if let Some(item) = c.borrow().as_ref() {
            item.set_text(COPY_TITLE);
            item.set_enabled(true);
        }
    });
    COPY_PUBLIC_ITEM.with(|c| {
        if let Some(item) = c.borrow().as_ref() {
            item.set_text(COPY_PUBLIC_TITLE);
            item.set_enabled(true);
        }
    });
    eprintln!("[DSH X] 复制链接菜单项已恢复");
}
