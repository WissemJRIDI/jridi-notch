# JRIDI Notch

**A free, open-source notch + dock for Windows — no paywall, no telemetry.**

[![CI](https://github.com/WissemJRIDI/jridi-notch/actions/workflows/ci.yml/badge.svg)](https://github.com/WissemJRIDI/jridi-notch/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-0078d4.svg)](#quick-start)
[![Rust](https://img.shields.io/badge/Rust-egui%2Feframe-orange.svg)](Cargo.toml)

[Quick start](#quick-start) · [Features](#features) · [Configuration](docs/configuration.md) · [Architecture](docs/architecture.md) · [Changelog](CHANGELOG.md) · [Report a bug](https://github.com/WissemJRIDI/jridi-notch/issues/new/choose)

![JRIDI Notch demo: pill expands into Music panel, dock magnifies](docs/assets/demo.gif)

*Illustration (seeded dummy state, generated — not a screen capture): hover-expand notch and magnifying dock. Real captures welcome via PR.*

## Highlights

- **Notch** — slim click-through pill (clock + status); hover-intent expands a spring-animated panel: Music, Timer, Tasks, file Shelf.
- **Dock** — real Windows shell icons, Gaussian magnification with neighbour displacement, running dots, auto-hide.
- **Widgets + control center** — on-demand glass panels: calendar, Wi-Fi/Bluetooth state, volume, lock, standby.
- **Standby** — fullscreen fading clock + date; `Esc` exits.
- **Private by design** — local JSON settings only, no accounts, no telemetry, MIT.

## Quick start

Requires Rust stable + MSVC toolchain on Windows 10/11.

```powershell
git clone https://github.com/WissemJRIDI/jridi-notch
cd jridi-notch
cargo run --release
```

Hover the top-center pill to expand; push the cursor to the bottom edge for the dock; right-click the tray icon for toggles and **Start with Windows** (per-user HKCU Run key, no admin).

## Features

| Module | What it does |
|---|---|
| Music | Play/pause/next/prev + volume via Windows media keys |
| Timer | Pomodoro-style countdown, progress in pill |
| Tasks | Add/check/delete, persisted locally |
| Shelf | Drag files onto the notch, click to reopen |
| Dock | Shell icons, magnification capped 1.6x, labels, launch bounce |
| Tray | Open/pin notch, toggle modules, autostart, settings, quit |

## How it works

```mermaid
flowchart LR
  Tray[Tray menu] --> App[egui app]
  Poll[Background poller] --> App
  App --> Notch[Notch overlay]
  App --> Dock[Dock overlay]
  App --> Panels[Widgets / control center]
  App --> Settings[(settings.json)]
  Notch --> Win[Win32 / DWM]
  Dock --> Win
```

Fixed-size transparent overlay windows; only the inner rect spring-animates, so there is no per-frame window resize or flicker. Details: [docs/architecture.md](docs/architecture.md).

## Limitations

- **Now-playing metadata is a placeholder** — transport keys work, but title/artwork (SMTC) are not read yet.
- **Primary monitor only** — notch and dock do not follow secondary displays yet.
- Brightness is delegated to Windows (`Win+A`); no public API is used.
- No installer or signed release yet; build from source.
- Windows only; off-Windows builds are type-check stubs.

## Status

| Area | State |
|---|---|
| Notch / dock / tray / standby | Supported (v0.3) |
| Music metadata (SMTC) | Planned |
| Multi-monitor | Planned |
| Installer + signed releases | Planned |

## Contributing

Issues and PRs welcome — see [CONTRIBUTING.md](CONTRIBUTING.md). Please include Windows version, DPI scale, and monitor layout for overlay bugs.

## License

MIT — see [LICENSE](LICENSE). Independent clean-room project; not affiliated with Apple, Microsoft, or any commercial notch utility. No third-party assets or code included.
