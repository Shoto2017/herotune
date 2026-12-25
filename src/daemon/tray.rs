use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayAction {
    ShowWindow,
    Quit,
}

pub struct TrayController {
    _tray: TrayIcon,
    open_id: tray_icon::menu::MenuId,
    quit_id: tray_icon::menu::MenuId,
}

impl TrayController {
    pub fn new() -> Result<Self, String> {
        let menu = Menu::new();
        let open_item = MenuItem::new("Открыть HeroTune", true, None);
        let quit_item = MenuItem::new("Выход", true, None);
        let open_id = open_item.id().clone();
        let quit_id = quit_item.id().clone();

        let _ = menu.append(&open_item);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&quit_item);

        let icon = build_procedural_icon()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("HeroTune — Logitech G703 HERO")
            .with_icon(icon)
            .build()
            .map_err(|e| format!("Tray build error: {}", e))?;

        Ok(Self {
            _tray: tray,
            open_id,
            quit_id,
        })
    }

    pub fn update_tooltip(&self, text: &str) {
        let _ = self._tray.set_tooltip(Some(text));
    }

    pub fn poll_action(&self) -> Option<TrayAction> {
        if let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == self.open_id {
                return Some(TrayAction::ShowWindow);
            }
            if event.id == self.quit_id {
                return Some(TrayAction::Quit);
            }
        }
        if let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if matches!(ev, TrayIconEvent::DoubleClick { .. } | TrayIconEvent::Click { .. }) {
                return Some(TrayAction::ShowWindow);
            }
        }
        None
    }
}

/// Uses the unified HeroTune mouse emblem icon for the Windows system tray.
fn build_procedural_icon() -> Result<Icon, String> {
    let size = 32u32;
    let rgba = crate::icon::render_herotune_rgba(size);
    Icon::from_rgba(rgba, size, size).map_err(|e| e.to_string())
}
