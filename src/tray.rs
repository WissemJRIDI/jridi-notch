//! System-tray icon + menu (tray-icon crate; Windows/macOS/Linux).
//! The tray is the control surface: everything switchable lives here,
//! check states are kept in sync with the app settings.

use crate::settings::Settings;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub enum Action {
    OpenNotch,
    ToggleNotch,
    PinNotch,
    ToggleDock,
    ToggleDockAutoHide,
    ToggleWidgets,
    ToggleControlCenter,
    Standby,
    Settings,
    Autostart,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    ids: Vec<(tray_icon::menu::MenuId, &'static str)>,
    checks: Vec<(&'static str, CheckMenuItem)>,
}

fn icon_rgba() -> Icon {
    // 32x32 dark pill with a white dot — generated, no assets.
    let mut rgba = vec![0u8; 32 * 32 * 4];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let i = ((y * 32 + x) * 4) as usize;
            // Pill: rounded rect x 3..29, y 10..22.
            let in_pill = (6..26).contains(&x) && (10..22).contains(&y)
                || (x - 6).pow(2) + (y - 16).pow(2) <= 36
                || (x - 25).pow(2) + (y - 16).pow(2) <= 36;
            if in_pill {
                rgba[i] = 14;
                rgba[i + 1] = 14;
                rgba[i + 2] = 18;
                rgba[i + 3] = 255;
            }
            if (x - 21).pow(2) + (y - 16).pow(2) <= 9 {
                rgba[i] = 255;
                rgba[i + 1] = 255;
                rgba[i + 2] = 255;
                rgba[i + 3] = 255;
            }
        }
    }
    Icon::from_rgba(rgba, 32, 32).expect("valid icon")
}

impl Tray {
    pub fn new(settings: &Settings) -> Option<Self> {
        let menu = Menu::new();
        let mut ids: Vec<(tray_icon::menu::MenuId, &'static str)> = Vec::new();
        let mut checks: Vec<(&'static str, CheckMenuItem)> = Vec::new();
        fn add_item(
            menu: &Menu,
            ids: &mut Vec<(tray_icon::menu::MenuId, &'static str)>,
            key: &'static str,
            item: MenuItem,
        ) {
            ids.push((item.id().clone(), key));
            let _ = menu.append(&item);
        }
        fn add_check(
            menu: &Menu,
            ids: &mut Vec<(tray_icon::menu::MenuId, &'static str)>,
            checks: &mut Vec<(&'static str, CheckMenuItem)>,
            key: &'static str,
            label: &str,
            on: bool,
        ) {
            let item = CheckMenuItem::new(label, true, on, None);
            ids.push((item.id().clone(), key));
            let _ = menu.append(&item);
            checks.push((key, item));
        }

        add_item(
            &menu,
            &mut ids,
            "open",
            MenuItem::new("Open notch", true, None),
        );
        add_check(
            &menu,
            &mut ids,
            &mut checks,
            "pin",
            "Pin notch open",
            settings.pin_notch,
        );
        let _ = menu.append(&PredefinedMenuItem::separator());
        add_check(
            &menu,
            &mut ids,
            &mut checks,
            "notch",
            "Notch overlay",
            settings.notch_enabled,
        );
        add_check(
            &menu,
            &mut ids,
            &mut checks,
            "dock",
            "Dock",
            settings.dock_enabled,
        );
        add_check(
            &menu,
            &mut ids,
            &mut checks,
            "dock_hide",
            "Dock auto-hide",
            settings.dock_auto_hide,
        );
        add_check(
            &menu,
            &mut ids,
            &mut checks,
            "widgets",
            "Widgets panel",
            settings.widgets_enabled,
        );
        add_check(
            &menu,
            &mut ids,
            &mut checks,
            "control",
            "Control center",
            settings.control_center_enabled,
        );
        add_check(
            &menu,
            &mut ids,
            &mut checks,
            "autostart",
            "Start with Windows",
            settings.autostart,
        );
        let _ = menu.append(&PredefinedMenuItem::separator());
        add_item(
            &menu,
            &mut ids,
            "standby",
            MenuItem::new("Standby mode", true, None),
        );
        add_item(
            &menu,
            &mut ids,
            "settings",
            MenuItem::new("Settings\u{2026}", true, None),
        );
        add_item(&menu, &mut ids, "quit", MenuItem::new("Quit", true, None));

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("JRIDI Notch")
            .with_icon(icon_rgba())
            .build()
            .ok()?;
        Some(Self {
            _icon: icon,
            ids,
            checks,
        })
    }

    /// Reflect settings changed elsewhere (settings window, notch pin)
    /// in the menu checkmarks.
    pub fn sync(&self, s: &Settings) {
        for (key, item) in &self.checks {
            item.set_checked(match *key {
                "pin" => s.pin_notch,
                "notch" => s.notch_enabled,
                "dock" => s.dock_enabled,
                "dock_hide" => s.dock_auto_hide,
                "widgets" => s.widgets_enabled,
                "control" => s.control_center_enabled,
                "autostart" => s.autostart,
                _ => false,
            });
        }
    }

    pub fn poll(&self) -> Vec<Action> {
        let mut out = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some((_, key)) = self.ids.iter().find(|(id, _)| *id == event.id) {
                out.push(match *key {
                    "open" => Action::OpenNotch,
                    "pin" => Action::PinNotch,
                    "notch" => Action::ToggleNotch,
                    "dock" => Action::ToggleDock,
                    "dock_hide" => Action::ToggleDockAutoHide,
                    "widgets" => Action::ToggleWidgets,
                    "control" => Action::ToggleControlCenter,
                    "autostart" => Action::Autostart,
                    "standby" => Action::Standby,
                    "settings" => Action::Settings,
                    _ => Action::Quit,
                });
            }
        }
        out
    }
}
