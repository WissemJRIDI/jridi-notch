use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockApp {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Fallback glyph drawn only when the real shell icon can't be read.
    #[serde(default)]
    pub glyph: String,
    #[serde(default = "default_color")]
    pub color: [u8; 3],
}
fn default_color() -> [u8; 3] {
    [90, 90, 100]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub title: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Schema version, for one-time migrations of older settings files.
    pub version: u32,
    pub notch_enabled: bool,
    pub dock_enabled: bool,
    pub widgets_enabled: bool,
    pub control_center_enabled: bool,
    pub autostart: bool,
    pub dock_magnification: f32,
    pub dock_auto_hide: bool,
    /// Keep the notch expanded until unpinned.
    pub pin_notch: bool,
    /// Hover-intent delay before the notch expands, milliseconds.
    pub hover_delay_ms: u64,
    pub timer_minutes: u32,
    pub tasks: Vec<Task>,
    /// File-shelf entries (absolute paths, local only).
    pub shelf_files: Vec<String>,
    pub dock_apps: Vec<DockApp>,
}

impl Default for Settings {
    fn default() -> Self {
        let app = |name: &str, command: &str, glyph: &str, color: [u8; 3]| DockApp {
            name: name.into(),
            command: command.into(),
            args: vec![],
            glyph: glyph.into(),
            color,
        };
        Self {
            version: 2,
            notch_enabled: true,
            dock_enabled: true,
            // Panels are on-demand (tray / notch), not permanent clutter.
            widgets_enabled: false,
            control_center_enabled: false,
            autostart: false,
            dock_magnification: 1.55,
            dock_auto_hide: true,
            pin_notch: false,
            hover_delay_ms: 130,
            timer_minutes: 25,
            tasks: vec![],
            shelf_files: vec![],
            dock_apps: vec![
                app("Explorer", "explorer.exe", "E", [245, 197, 66]),
                app("Edge", "msedge.exe", "e", [47, 143, 214]),
                app("VS Code", "code", "<>", [35, 120, 200]),
                app("Terminal", "wt.exe", ">_", [40, 40, 48]),
                app("Settings", "ms-settings:", "S", [120, 124, 135]),
            ],
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata)
                .join("jridi-notch")
                .join("settings.json")
        } else if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home)
                .join(".config")
                .join("jridi-notch")
                .join("settings.json")
        } else {
            PathBuf::from("settings.json")
        }
    }

    pub fn load() -> Self {
        let mut s: Self = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if s.version < 2 {
            // v0.1 shipped widgets + control center as always-on floating
            // panels; v0.2 makes them on-demand and the dock auto-hiding.
            s.widgets_enabled = false;
            s.control_center_enabled = false;
            s.dock_auto_hide = true;
            s.version = 2;
            s.save();
        }
        s.dock_magnification = s.dock_magnification.clamp(1.0, 2.2);
        s.hover_delay_ms = s.hover_delay_ms.clamp(0, 800);
        s.timer_minutes = s.timer_minutes.clamp(1, 180);
        s
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            // Write-then-rename so a crash can't leave a truncated file.
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }
}
