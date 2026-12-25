# Configuration

Edit via the Settings window or `%APPDATA%\jridi-notch\settings.json`
(restart to refresh dock icons).

| Key | Default | Meaning |
|---|---|---|
| `notch_enabled` | `true` | Show the notch pill |
| `dock_enabled` | `true` | Show the dock |
| `widgets_enabled` | `false` | Widgets panel on start |
| `control_center_enabled` | `false` | Control center on start |
| `autostart` | `false` | Start with Windows (HKCU Run) |
| `dock_magnification` | `1.55` | Hover scale, capped 1.6 |
| `dock_auto_hide` | `true` | Reveal at bottom edge |
| `pin_notch` | `false` | Keep notch expanded |
| `hover_delay_ms` | `130` | Hover-intent dwell |
| `timer_minutes` | `25` | Default timer length |
| `dock_apps` | see file | `{name, command, args}` entries |

Dock `command` accepts an exe on PATH, a full path, or a URI such as
`ms-settings:`. Tasks and shelf entries live in the same file and
never leave the machine.
