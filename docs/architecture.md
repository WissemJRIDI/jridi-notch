# Architecture

JRIDI Notch is a single Rust binary (egui/eframe 0.36, glow renderer).

## Overlay model

- Every surface (notch, dock, widgets, control center, standby) is a
  **fixed-size transparent child viewport**; animation moves an inner
  rect with a damped spring on real `dt`. Windows are never resized
  per frame, which removes the classic overlay flicker.
- Transparency: `transparent: true`, clear color alpha 0, plus DWM
  blur-behind / extend-frame / black class-brush re-asserted on a slow
  timer (egui 0.36 fixed transparent child viewports on Windows, #8423).
- Geometry is in egui logical points; primary-monitor rect and
  effective DPI come from `MonitorFromPoint` / `GetDpiForMonitor`.
- Hover intent: dwell to open, grace period to close, click-outside
  closes, optional pin. Collapsed pill is click-through
  (`mouse_passthrough` toggled only on state change).

## Threading

A background poller thread collects Wi-Fi/Bluetooth/volume/running-app
state and sends it over a channel; the UI thread never shells out.
Repaints are demand-driven (vsync while animating, slow poll at idle).

## Dock icons

Real icons via `SHGetFileInfoW` -> `GetIconInfo` / `GetDIBits` ->
egui textures, with a glyph fallback. Magnification is Gaussian,
capped at 1.6x, and neighbours displace so icons never overlap.

## Settings

JSON at `%APPDATA%\jridi-notch\settings.json`, written atomically.
See [configuration.md](configuration.md).
