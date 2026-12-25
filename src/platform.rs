//! Platform glue. Real implementations on Windows; documented stubs elsewhere
//! so the crate type-checks and runs (UI-only) on Linux/macOS dev machines.
//!
//! Coordinate contract: everything returned here that the UI consumes is in
//! *logical points* (physical pixels / monitor scale), matching egui
//! viewport coordinates. v0.1 mixed physical pixels with egui points, which
//! put every overlay off-center on scaled displays.

/// Primary monitor in logical points, plus its DPI scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Work-area bottom (above the taskbar), logical points.
    pub work_bottom: f32,
    pub scale: f32,
}

#[cfg(windows)]
pub fn primary_monitor() -> Monitor {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut scale = 1.0f32;
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
            scale = dpi_x as f32 / 96.0;
        }
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            return Monitor {
                x: r.left as f32 / scale,
                y: r.top as f32 / scale,
                w: (r.right - r.left) as f32 / scale,
                h: (r.bottom - r.top) as f32 / scale,
                work_bottom: info.rcWork.bottom as f32 / scale,
                scale,
            };
        }
    }
    Monitor {
        x: 0.0,
        y: 0.0,
        w: 1920.0,
        h: 1080.0,
        work_bottom: 1080.0,
        scale: 1.0,
    }
}
#[cfg(not(windows))]
pub fn primary_monitor() -> Monitor {
    Monitor {
        x: 0.0,
        y: 0.0,
        w: 1920.0,
        h: 1080.0,
        work_bottom: 1040.0,
        scale: 1.0,
    }
}

/// Global cursor position in logical points (same space as `Monitor`).
#[cfg(windows)]
pub fn cursor_pos(scale: f32) -> Option<(f32, f32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p).ok()? };
    let s = if scale > 0.0 { scale } else { 1.0 };
    Some((p.x as f32 / s, p.y as f32 / s))
}
#[cfg(not(windows))]
pub fn cursor_pos(_scale: f32) -> Option<(f32, f32)> {
    None
}

#[cfg(windows)]
fn send_key(vk: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP};
    unsafe {
        keybd_event(vk as u8, 0, Default::default(), 0);
        keybd_event(vk as u8, 0, KEYEVENTF_KEYUP, 0);
    }
}

/// Volume / media steps via the media keys every Windows install honours.
pub fn volume_up() {
    #[cfg(windows)]
    send_key(0xAF);
}
pub fn volume_down() {
    #[cfg(windows)]
    send_key(0xAE);
}
pub fn volume_mute() {
    #[cfg(windows)]
    send_key(0xAD);
}
pub fn media_play_pause() {
    #[cfg(windows)]
    send_key(0xB3);
}
pub fn media_next() {
    #[cfg(windows)]
    send_key(0xB0);
}
pub fn media_prev() {
    #[cfg(windows)]
    send_key(0xB1);
}

/// Wi-Fi state line, parsed from `netsh` (Windows) — display only.
/// Slow: call from the background poller, never the UI thread.
pub fn wifi_state() -> String {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("netsh");
        cmd.args(["wlan", "show", "interfaces"]);
        hide_console(&mut cmd);
        if let Ok(out) = cmd.output() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut ssid = None;
            let mut signal = None;
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with("SSID") && !line.starts_with("BSSID") {
                    ssid = line.split(':').nth(1).map(|s| s.trim().to_string());
                }
                if line.starts_with("Signal") {
                    signal = line.split(':').nth(1).map(|s| s.trim().to_string());
                }
            }
            return match (ssid, signal) {
                (Some(s), Some(sig)) if !s.is_empty() => format!("{s} · {sig}"),
                (Some(s), _) if !s.is_empty() => s,
                _ => "Not connected".into(),
            };
        }
        "Unknown".into()
    }
    #[cfg(not(windows))]
    {
        "Unknown (dev build)".into()
    }
}

/// Bluetooth radio presence, best-effort display only. Slow (PowerShell):
/// background poller only.
pub fn bluetooth_state() -> String {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-Command",
            "Get-PnpDevice -Class Bluetooth -Status OK | Select-Object -First 1 -ExpandProperty FriendlyName",
        ]);
        hide_console(&mut cmd);
        if let Ok(out) = cmd.output() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !name.is_empty() {
                return format!("On · {name}");
            }
        }
        "Off / not found".into()
    }
    #[cfg(not(windows))]
    {
        "Unknown (dev build)".into()
    }
}

/// All running process image names (lowercase), one `tasklist` call total.
/// Background poller only.
pub fn running_processes() -> Vec<String> {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("tasklist");
        cmd.args(["/NH", "/FO", "CSV"]);
        hide_console(&mut cmd);
        if let Ok(out) = cmd.output() {
            return String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| l.split('"').nth(1))
                .map(|s| s.to_lowercase())
                .collect();
        }
        vec![]
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

#[cfg(windows)]
fn hide_console(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// Resolve a dock command to a real file path for icon extraction:
/// as-is if it has a path, else search PATH (+ PATHEXT), else System32.
pub fn resolve_command(command: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(command);
    if command.contains('\\') || command.contains('/') {
        return p.exists().then(|| p.to_path_buf());
    }
    if command.contains(':') {
        // URI scheme (ms-settings: etc.) — icon from the shell host.
        #[cfg(windows)]
        {
            let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
            let candidate = std::path::PathBuf::from(sys)
                .join("System32")
                .join("control.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
        return None;
    }
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
        .split(';')
        .map(|e| e.to_lowercase())
        .collect();
    let mut dirs: Vec<std::path::PathBuf> = std::env::var("PATH")
        .unwrap_or_default()
        .split(';')
        .filter(|d| !d.is_empty())
        .map(std::path::PathBuf::from)
        .collect();
    if let Ok(sys) = std::env::var("SystemRoot") {
        dirs.push(std::path::PathBuf::from(&sys).join("System32"));
        dirs.push(std::path::PathBuf::from(sys));
    }
    for dir in dirs {
        let direct = dir.join(command);
        if direct.is_file() {
            return Some(direct);
        }
        for ext in &exts {
            let with_ext = dir.join(format!("{command}{ext}"));
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
    }
    None
}

/// Real app icon as RGBA pixels via the Windows shell (SHGetFileInfo),
/// large-icon size. `None` off-Windows or when the shell has no icon;
/// the UI falls back to a glyph tile.
#[cfg(windows)]
pub fn icon_rgba(command: &str) -> Option<(usize, usize, Vec<u8>)> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC,
        BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

    let path = resolve_command(command)?;
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut info = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let result = (|| {
            let mut icon_info = ICONINFO::default();
            GetIconInfo(info.hIcon, &mut icon_info).ok()?;
            let color: HBITMAP = icon_info.hbmColor;
            let mask: HBITMAP = icon_info.hbmMask;
            let cleanup = |c: HBITMAP, m: HBITMAP| {
                if !c.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(c.0));
                }
                if !m.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(m.0));
                }
            };
            if color.is_invalid() {
                cleanup(color, mask);
                return None;
            }
            let mut bmp = BITMAP::default();
            if GetObjectW(
                HGDIOBJ(color.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut _ as *mut core::ffi::c_void),
            ) == 0
            {
                cleanup(color, mask);
                return None;
            }
            let (w, h) = (bmp.bmWidth.max(0) as usize, bmp.bmHeight.max(0) as usize);
            if w == 0 || h == 0 || w > 512 || h > 512 {
                cleanup(color, mask);
                return None;
            }
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen_dc);
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: 0, // BI_RGB
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; w * h * 4];
            let lines = GetDIBits(
                mem_dc,
                color,
                0,
                h as u32,
                Some(bgra.as_mut_ptr() as *mut core::ffi::c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);
            cleanup(color, mask);
            if lines == 0 {
                return None;
            }
            // BGRA -> RGBA. Old icons may carry no alpha: if every alpha
            // byte is 0, treat the icon as fully opaque.
            let any_alpha = bgra.iter().skip(3).step_by(4).any(|&a| a != 0);
            let mut rgba = vec![0u8; w * h * 4];
            for i in 0..w * h {
                rgba[i * 4] = bgra[i * 4 + 2];
                rgba[i * 4 + 1] = bgra[i * 4 + 1];
                rgba[i * 4 + 2] = bgra[i * 4];
                rgba[i * 4 + 3] = if any_alpha { bgra[i * 4 + 3] } else { 255 };
            }
            Some((w, h, rgba))
        })();
        let _ = DestroyIcon(info.hIcon);
        result
    }
}
#[cfg(not(windows))]
pub fn icon_rgba(_command: &str) -> Option<(usize, usize, Vec<u8>)> {
    None
}

/// Launch a dock app. `ms-settings:`-style URIs go through explorer.
pub fn launch(command: &str, args: &[String]) {
    if command.contains(':') && !command.contains('\\') && !command.contains('/') {
        let _ = std::process::Command::new("explorer.exe")
            .arg(command)
            .spawn();
        return;
    }
    // Prefer the resolved path so PATH-only entries (code, wt) launch
    // even when our own PATH differs from the shell's.
    match resolve_command(command) {
        Some(path) => {
            let _ = std::process::Command::new(path).args(args).spawn();
        }
        None => {
            let _ = std::process::Command::new(command).args(args).spawn();
        }
    }
}

/// Open a shelf file with its default app.
pub fn open_path(path: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

/// Register/unregister autostart in HKCU\...\Run (Windows only).
#[cfg(windows)]
pub fn set_autostart(enabled: bool) {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let name: Vec<u16> = "JRIDINotch\0".encode_utf16().collect();
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
        .is_err()
        {
            return;
        }
        if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let value: Vec<u16> = format!("\"{}\" --tray\0", exe.display())
                    .encode_utf16()
                    .collect();
                let bytes: &[u8] =
                    std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
                let _ = RegSetValueExW(key, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(key, PCWSTR(name.as_ptr()));
        }
        let _ = RegCloseKey(key);
    }
}
#[cfg(not(windows))]
pub fn set_autostart(_enabled: bool) {}

/// Global left mouse button state (click-outside-to-close for the notch).
#[cfg(windows)]
pub fn left_button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { GetAsyncKeyState(0x01) as u16 & 0x8000 != 0 }
}
#[cfg(not(windows))]
pub fn left_button_down() -> bool {
    false
}

/// Lock the workstation (control center tile).
pub fn lock() {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("rundll32.exe")
            .args(["user32.dll,LockWorkStation"])
            .spawn();
    }
}

/// v0.3 transparency fix for ALL overlay windows (notch, dock, widgets,
/// control center, standby, root keeper).
///
/// egui 0.31 + glow on Windows rendered child viewports as solid black
/// rectangles: the GL framebuffer alpha was cleared to 0 correctly, but
/// DWM never composited it (upstream fix landed in eframe 0.36.2,
/// "Fix transparent child viewports on Windows with glow" #8423, which
/// we now also take). Belt-and-braces, re-asserted periodically because
/// viewport creation / builder diffs can reset it:
///   * window-class background brush = black — on a blur-behind window
///     DWM treats GDI-painted black as transparent, so the redirection
///     surface stops showing as a black box;
///   * DwmEnableBlurBehindWindow with an empty blur region — honors
///     per-pixel alpha, blurs nothing;
///   * DwmExtendFrameIntoClientArea with -1 margins — whole client area
///     is glass, alpha composited by DWM;
///   * no DWM border color / corner rounding fighting our own corners.
///
/// Deliberately NOT WS_EX_LAYERED: layered + OpenGL breaks per-pixel
/// alpha unless every frame goes through UpdateLayeredWindow.
#[cfg(windows)]
pub fn fix_overlay_transparency() {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateRectRgn, DeleteObject, GetStockObject, BLACK_BRUSH, HGDIOBJ,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Controls::MARGINS;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, SetClassLongPtrW, GCLP_HBRBACKGROUND,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let own_pid = lparam.0 as u32;
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != own_pid {
                return BOOL(1);
            }
            let mut buf = [0u16; 128];
            let len = GetWindowTextW(hwnd, &mut buf);
            if len <= 0 {
                return BOOL(1);
            }
            let title = String::from_utf16_lossy(&buf[..len as usize]);
            // Every overlay carries a "JRIDI Notch …" title; the settings
            // window is deliberately opaque and excluded.
            if !title.starts_with("JRIDI Notch") || title.contains("Settings") {
                return BOOL(1);
            }
            let brush = GetStockObject(BLACK_BRUSH);
            SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush.0 as isize);
            let region = CreateRectRgn(0, 0, -1, -1);
            let bb = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
                fEnable: BOOL(1),
                hRgnBlur: region,
                fTransitionOnMaximized: BOOL(0),
            };
            let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
            let _ = DeleteObject(HGDIOBJ(region.0));
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            let none = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &none as *const u32 as *const core::ffi::c_void,
                4,
            );
            let corner = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const core::ffi::c_void,
                4,
            );
            BOOL(1)
        }
    }

    unsafe {
        let pid = GetCurrentProcessId();
        let _ = EnumWindows(Some(enum_proc), LPARAM(pid as isize));
    }
}
#[cfg(not(windows))]
pub fn fix_overlay_transparency() {}
