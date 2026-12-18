//! 菜单栏（托盘）图标与它的菜单。
//!
//! 图标本体是 NSStatusItem（见 `mac::install_status_item`），菜单用 muda 建，
//! 因为 muda 的 `MenuEvent` 是个全局通道，主菜单和托盘菜单可以共用一套事件。

use muda::{ContextMenu, Menu, MenuEvent, MenuItem};

pub enum TrayAction {
    Show,
    Quit,
}

pub struct Tray {
    /// 菜单必须活到进程结束（NSStatusItem 只持有指针）
    _menu: Menu,
    show_item: MenuItem,
    quit_item: MenuItem,
    /// NSStatusItem 指针，用来显示/隐藏
    item: Option<usize>,
}

impl Tray {
    pub fn install() -> Self {
        let menu = Menu::new();
        let show_item = MenuItem::new("显示窗口", true, None);
        let quit_item = MenuItem::new("退出 dsh-x", true, None);
        let _ = menu.append_items(&[&show_item, &muda::PredefinedMenuItem::separator(), &quit_item]);

        let item = crate::mac::install_status_item(ContextMenu::ns_menu(&menu));
        if item.is_none() {
            eprintln!("[dsh-x] 菜单栏图标创建失败（不影响主窗口）");
        }

        Self { _menu: menu, show_item, quit_item, item }
    }

    /// 非阻塞取一个托盘动作
    pub fn poll(&self) -> Option<TrayAction> {
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.show_item.id() {
                return Some(TrayAction::Show);
            }
            if ev.id == self.quit_item.id() {
                return Some(TrayAction::Quit);
            }
        }
        None
    }

    pub fn set_visible(&self, visible: bool) {
        if let Some(p) = self.item {
            unsafe {
                use objc2::runtime::AnyObject;
                let obj = p as *mut AnyObject;
                let _: () = objc2::msg_send![obj, setVisible: visible];
            }
        }
    }
}
