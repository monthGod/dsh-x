//! 菜单栏（托盘）图标与它的菜单。
//!
//! 图标本体是 NSStatusItem（见 `mac::install_status_item`），菜单用 muda 建，
//! 因为 muda 的 `MenuEvent` 是个全局通道，应用菜单和托盘菜单共用一套事件，
//! 全部由主循环的 `dispatch_menu_event` 一处消费。

use muda::{ContextMenu, Menu, MenuId, MenuItem};

pub enum TrayAction {
    Show,
    Quit,
}

pub struct Tray {
    /// 菜单必须活到进程结束（NSStatusItem 只持有指针）
    _menu: Menu,
    show_id: MenuId,
    quit_id: MenuId,
    /// NSStatusItem 指针，用来显示/隐藏
    item: Option<usize>,
}

impl Tray {
    pub fn install() -> Self {
        let menu = Menu::new();
        let show_item = MenuItem::new("打开 DSH X", true, None);
        let quit_item = MenuItem::new("退出 DSH X", true, None);
        let _ = menu.append_items(&[&show_item, &muda::PredefinedMenuItem::separator(), &quit_item]);

        let item = crate::platform::mac::install_status_item(ContextMenu::ns_menu(&menu));
        if item.is_none() {
            eprintln!("[dsh-x] 菜单栏图标创建失败（不影响主窗口）");
        }

        Self {
            _menu: menu,
            show_id: show_item.id().clone(),
            quit_id: quit_item.id().clone(),
            item,
        }
    }

    /// 把菜单事件 id 翻译成托盘动作；不是托盘的就返回 None
    pub fn action_for(&self, id: &MenuId) -> Option<TrayAction> {
        if *id == self.show_id {
            Some(TrayAction::Show)
        } else if *id == self.quit_id {
            Some(TrayAction::Quit)
        } else {
            None
        }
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
