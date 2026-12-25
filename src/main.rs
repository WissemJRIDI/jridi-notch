//! JRIDI Notch — free, open-source, macOS-inspired desktop enhancement
//! for Windows. Clean-room implementation: notch overlay, dock, widgets,
//! control center and standby mode, all in Rust + egui.
//!
//! v0.3: transparency fixed (eframe 0.36.2 upstream child-viewport
//! fix + DWM blur-behind re-asserted on every overlay, see platform.rs).
//! v0.2 UX architecture (the anti-jank rules):
//! * Every overlay is a FIXED-SIZE transparent window whose builder never
//!   changes frame to frame. Animation happens on the inner rect only —
//!   resizing an OS window per frame is what made v0.1 flicker.
//! * Expand/collapse, dock slide and icon magnification are spring /
//!   critically-damped motions integrated with real dt, not toggles.
//! * Hover has intent: a short dwell to open, a grace period to close,
//!   click-outside closes immediately. No edge flicker.
//! * Mouse-passthrough and always-on-top are re-asserted only on state
//!   change / a slow timer, never spammed per frame.
//! * All coordinates are logical points (physical / DPI scale), so
//!   overlays center correctly on scaled and multi-monitor setups.
//! * Slow system probes (netsh, PowerShell, tasklist) run on a
//!   background thread; the UI thread never blocks on them.
//! * Repaints are demand-driven: vsync while animating, a slow poll
//!   otherwise. The root window is a 2x2 transparent keeper (no taskbar
//!   presence) so the event loop — and tray menu — never stalls.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod platform;
mod settings;
mod tray;

use chrono::{Datelike, Local};
use eframe::egui;
use settings::Settings;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

// Fixed overlay window sizes (logical points). Inner rects animate inside.
const NOTCH_WIN: egui::Vec2 = egui::vec2(600.0, 292.0);
const PILL: egui::Vec2 = egui::vec2(196.0, 34.0);
const PANEL: egui::Vec2 = egui::vec2(472.0, 252.0);
const DOCK_H: f32 = 140.0;
const SLOT: f32 = 56.0;
const ICON: f32 = 48.0;

const INK: egui::Color32 = egui::Color32::from_rgb(10, 10, 13);
const TEXT: egui::Color32 = egui::Color32::WHITE;
const DIM: egui::Color32 = egui::Color32::from_rgb(168, 168, 178);
const FAINT: egui::Color32 = egui::Color32::from_rgb(110, 110, 122);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(96, 200, 140);

/// Damped spring, semi-implicit Euler with substeps. Slight overshoot
/// (zeta ~0.82) gives the notch its soft "settle" without wobble.
#[derive(Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
}
impl Spring {
    fn new(x: f32) -> Self {
        Self { x, v: 0.0 }
    }
    fn step(&mut self, target: f32, dt: f32, stiffness: f32, damping: f32) {
        let mut remaining = dt.clamp(0.0, 0.05);
        while remaining > 0.0 {
            let h = remaining.min(1.0 / 240.0);
            let a = stiffness * (target - self.x) - damping * self.v;
            self.v += a * h;
            self.x += self.v * h;
            remaining -= h;
        }
        if (self.x - target).abs() < 0.0005 && self.v.abs() < 0.0005 {
            self.x = target;
            self.v = 0.0;
        }
    }
    fn moving(&self, target: f32) -> bool {
        (self.x - target).abs() > 0.001 || self.v.abs() > 0.001
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Music,
    Timer,
    Tasks,
    Shelf,
}

struct PollData {
    wifi: String,
    bluetooth: String,
    running: Vec<String>,
}

fn spawn_poller() -> Receiver<PollData> {
    let (tx, rx): (Sender<PollData>, Receiver<PollData>) = std::sync::mpsc::channel();
    std::thread::spawn(move || loop {
        let data = PollData {
            wifi: platform::wifi_state(),
            bluetooth: platform::bluetooth_state(),
            running: platform::running_processes(),
        };
        if tx.send(data).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_secs(15));
    });
    rx
}

struct App {
    settings: Settings,
    tray: Option<tray::Tray>,
    poll_rx: Receiver<PollData>,
    wifi: String,
    bluetooth: String,
    running: Vec<String>,

    monitor: platform::Monitor,
    last_monitor_check: Instant,
    last_frame: Instant,
    last_top_assert: Instant,

    // Notch state
    notch_t: Spring,
    notch_open: bool,
    hover_since: Option<Instant>,
    leave_since: Option<Instant>,
    open_grace_until: Option<Instant>,
    notch_passthrough_sent: Option<bool>,
    page: Page,
    new_task: String,

    // Timer state
    timer_left: f32,
    timer_running: bool,

    // Dock state
    dock_t: Spring,
    dock_shown: bool,
    dock_leave_since: Option<Instant>,
    dock_passthrough_sent: Option<bool>,
    icon_scales: Vec<f32>,
    icon_textures: Vec<Option<egui::TextureHandle>>,
    icons_loaded: bool,
    bounce: Vec<Option<Instant>>,

    standby: bool,
    standby_since: Option<Instant>,
    standby_t: Spring,
    show_settings: bool,
    quitting: bool,
    prev_left_down: bool,
}

impl App {
    fn new() -> Self {
        let settings = Settings::load();
        let n = settings.dock_apps.len();
        Self {
            tray: tray::Tray::new(&settings),
            timer_left: settings.timer_minutes as f32 * 60.0,
            settings,
            poll_rx: spawn_poller(),
            wifi: "…".into(),
            bluetooth: "…".into(),
            running: vec![],
            monitor: platform::primary_monitor(),
            last_monitor_check: Instant::now(),
            last_frame: Instant::now(),
            last_top_assert: Instant::now() - Duration::from_secs(10),
            notch_t: Spring::new(0.0),
            notch_open: false,
            hover_since: None,
            leave_since: None,
            open_grace_until: None,
            notch_passthrough_sent: None,
            page: Page::Music,
            new_task: String::new(),
            timer_running: false,
            dock_t: Spring::new(0.0),
            dock_shown: false,
            dock_leave_since: None,
            dock_passthrough_sent: None,
            icon_scales: vec![1.0; n],
            icon_textures: (0..n).map(|_| None).collect(),
            icons_loaded: false,
            bounce: vec![None; n],
            standby: false,
            standby_since: None,
            standby_t: Spring::new(0.0),
            show_settings: false,
            quitting: false,
            prev_left_down: false,
        }
    }

    fn persist(&mut self) {
        self.settings.save();
        platform::set_autostart(self.settings.autostart);
        if let Some(tray) = &self.tray {
            tray.sync(&self.settings);
        }
    }

    fn handle_tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = &self.tray else { return };
        for action in tray.poll() {
            match action {
                tray::Action::OpenNotch => {
                    self.settings.notch_enabled = true;
                    self.notch_open = true;
                    self.open_grace_until = Some(Instant::now() + Duration::from_secs(5));
                }
                tray::Action::ToggleNotch => {
                    self.settings.notch_enabled = !self.settings.notch_enabled;
                    if !self.settings.notch_enabled {
                        self.notch_open = false;
                        self.notch_t = Spring::new(0.0);
                        self.notch_passthrough_sent = None;
                    }
                }
                tray::Action::PinNotch => {
                    self.settings.pin_notch = !self.settings.pin_notch;
                    if self.settings.pin_notch {
                        self.notch_open = true;
                    }
                }
                tray::Action::ToggleDock => {
                    self.settings.dock_enabled = !self.settings.dock_enabled;
                    self.dock_passthrough_sent = None;
                }
                tray::Action::ToggleDockAutoHide => {
                    self.settings.dock_auto_hide = !self.settings.dock_auto_hide
                }
                tray::Action::ToggleWidgets => {
                    self.settings.widgets_enabled = !self.settings.widgets_enabled
                }
                tray::Action::ToggleControlCenter => {
                    self.settings.control_center_enabled = !self.settings.control_center_enabled
                }
                tray::Action::Standby => self.standby = true,
                tray::Action::Settings => self.show_settings = true,
                tray::Action::Autostart => self.settings.autostart = !self.settings.autostart,
                tray::Action::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            self.persist();
        }
    }

    fn drain_poller(&mut self) {
        while let Ok(data) = self.poll_rx.try_recv() {
            self.wifi = data.wifi;
            self.bluetooth = data.bluetooth;
            self.running = data.running;
        }
    }

    fn load_icons(&mut self, ctx: &egui::Context) {
        if self.icons_loaded {
            return;
        }
        self.icons_loaded = true;
        for (i, app) in self.settings.dock_apps.iter().enumerate() {
            if let Some((w, h, rgba)) = platform::icon_rgba(&app.command) {
                let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                self.icon_textures[i] = Some(ctx.load_texture(
                    format!("dock-icon-{i}"),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
    }
}

fn overlay_builder(
    title: &'static str,
    size: egui::Vec2,
    pos: egui::Pos2,
    passthrough: bool,
) -> egui::ViewportBuilder {
    // Identical every frame for a given monitor: egui diffs builders and
    // only sends commands for changed fields, so a constant builder means
    // zero window churn.
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_position(pos)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_resizable(false)
        .with_taskbar(false)
        .with_active(false)
        .with_mouse_passthrough(passthrough)
}

fn glass_rect(painter: &egui::Painter, rect: egui::Rect, rounding: egui::CornerRadius, alpha: u8) {
    // Soft layered shadow (AA comes from multisampling: 4).
    for (dy, spread, a) in [(10.0, 6.0, 18u8), (6.0, 3.0, 28), (3.0, 1.0, 38)] {
        painter.rect_filled(
            rect.translate(egui::vec2(0.0, dy)).expand(spread),
            rounding,
            egui::Color32::from_rgba_unmultiplied(0, 0, 0, a.min(alpha / 4)),
        );
    }
    painter.rect_filled(
        rect,
        rounding,
        egui::Color32::from_rgba_unmultiplied(INK.r(), INK.g(), INK.b(), alpha),
    );
    painter.rect_stroke(
        rect,
        rounding,
        egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26),
        ),
        egui::StrokeKind::Inside,
    );
}

fn style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = egui::Color32::TRANSPARENT;
    visuals.window_fill = egui::Color32::from_rgb(22, 22, 27);
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(
        1.0_f32,
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 22),
    );
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(10);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(10);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(10);
    ctx.set_visuals(visuals);
}

struct NotchOut {
    standby: bool,
    changed: bool,
}

#[allow(clippy::too_many_arguments)]
fn notch_ui(
    root: &mut egui::Ui,
    t: f32,
    page: &mut Page,
    settings: &mut Settings,
    new_task: &mut String,
    timer_left: &mut f32,
    timer_running: &mut bool,
    wifi: &str,
    bluetooth: &str,
) -> NotchOut {
    let ctx_owned = root.ctx().clone();
    let ctx = &ctx_owned;
    let mut out = NotchOut {
        standby: false,
        changed: false,
    };
    let now = Local::now();
    // Dropped files land on the shelf (and open the shelf page).
    let dropped: Vec<String> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_string_lossy().into_owned())
            .collect()
    });
    if !dropped.is_empty() {
        for path in dropped {
            if !settings.shelf_files.contains(&path) {
                settings.shelf_files.push(path);
            }
        }
        *page = Page::Shelf;
        out.changed = true;
    }

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            let win = ui.max_rect();
            let tc = t.clamp(0.0, 1.04);
            let size = egui::vec2(
                PILL.x + (PANEL.x - PILL.x) * tc,
                PILL.y + (PANEL.y - PILL.y) * tc,
            );
            let rect =
                egui::Rect::from_min_size(egui::pos2(win.center().x - size.x / 2.0, 0.0), size);
            let r = (16.0 + 10.0 * tc) as u8;
            let rounding = egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: r,
                se: r,
            };
            glass_rect(ui.painter(), rect, rounding, 242);

            // Collapsed pill: clock left, status dot right. Fades out
            // as the panel takes over.
            let pill_alpha = (1.0 - t * 2.4).clamp(0.0, 1.0);
            if pill_alpha > 0.01 {
                let c = egui::Color32::from_rgba_unmultiplied(
                    255,
                    255,
                    255,
                    (255.0 * pill_alpha) as u8,
                );
                ui.painter().text(
                    egui::pos2(rect.min.x + 18.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    now.format("%H:%M").to_string(),
                    egui::FontId::proportional(14.0),
                    c,
                );
                let dot = egui::Color32::from_rgba_unmultiplied(
                    ACCENT.r(),
                    ACCENT.g(),
                    ACCENT.b(),
                    (255.0 * pill_alpha) as u8,
                );
                ui.painter().circle_filled(
                    egui::pos2(rect.max.x - 20.0, rect.center().y),
                    3.5,
                    dot,
                );
                if *timer_running {
                    ui.painter().text(
                        egui::pos2(rect.center().x, rect.center().y),
                        egui::Align2::CENTER_CENTER,
                        format!(
                            "{:02}:{:02}",
                            (*timer_left as u32) / 60,
                            (*timer_left as u32) % 60
                        ),
                        egui::FontId::monospace(12.0),
                        c,
                    );
                }
            }

            // Expanded content fades/slides in once the panel is mostly open.
            let alpha = ((t - 0.42) / 0.5).clamp(0.0, 1.0);
            if alpha <= 0.01 {
                return;
            }
            let inner = rect.shrink2(egui::vec2(16.0, 10.0));
            let inner = inner.translate(egui::vec2(0.0, (1.0 - alpha) * 10.0));
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.set_opacity(alpha);
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);

                    // Header: clock + date left, pin / standby right.
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(now.format("%H:%M").to_string())
                                .size(30.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.vertical(|ui| {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(now.format("%A").to_string())
                                    .color(TEXT)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(now.format("%d %B %Y").to_string())
                                    .color(DIM)
                                    .small(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .selectable_label(settings.pin_notch, "Pin")
                                .on_hover_text("Keep open")
                                .clicked()
                            {
                                settings.pin_notch = !settings.pin_notch;
                                out.changed = true;
                            }
                            if ui.button("Standby").clicked() {
                                out.standby = true;
                            }
                        });
                    });

                    // Page tabs.
                    ui.horizontal(|ui| {
                        for (p, label) in [
                            (Page::Music, "Music"),
                            (Page::Timer, "Timer"),
                            (Page::Tasks, "Tasks"),
                            (Page::Shelf, "Shelf"),
                        ] {
                            if ui.selectable_label(*page == p, label).clicked() {
                                *page = p;
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(format!("Wi-Fi {wifi}"))
                                    .small()
                                    .color(FAINT),
                            );
                        });
                    });
                    ui.separator();

                    match *page {
                        Page::Music => {
                            ui.horizontal(|ui| {
                                // Disc glyph.
                                let (disc, _) = ui.allocate_exact_size(
                                    egui::vec2(64.0, 64.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(
                                    disc.center(),
                                    30.0,
                                    egui::Color32::from_rgb(34, 34, 42),
                                );
                                ui.painter().circle_stroke(
                                    disc.center(),
                                    30.0,
                                    egui::Stroke::new(1.0_f32, FAINT),
                                );
                                ui.painter().circle_filled(disc.center(), 9.0, ACCENT);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new("Now playing").small().color(FAINT),
                                    );
                                    ui.label(
                                        egui::RichText::new("Media controls").strong().color(TEXT),
                                    );
                                    ui.label(
                                        egui::RichText::new("Controls whatever app is playing.")
                                            .small()
                                            .color(DIM),
                                    );
                                });
                            });
                            ui.horizontal(|ui| {
                                if ui.button("  |<<  ").clicked() {
                                    platform::media_prev();
                                }
                                if ui.button("  Play / Pause  ").clicked() {
                                    platform::media_play_pause();
                                }
                                if ui.button("  >>|  ").clicked() {
                                    platform::media_next();
                                }
                                ui.separator();
                                if ui.button("Vol -").clicked() {
                                    platform::volume_down();
                                }
                                if ui.button("Mute").clicked() {
                                    platform::volume_mute();
                                }
                                if ui.button("Vol +").clicked() {
                                    platform::volume_up();
                                }
                            });
                            ui.label(
                                egui::RichText::new(format!("Bluetooth  {bluetooth}"))
                                    .small()
                                    .color(FAINT),
                            );
                        }
                        Page::Timer => {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{:02}:{:02}",
                                        (*timer_left as u32) / 60,
                                        (*timer_left as u32) % 60
                                    ))
                                    .size(44.0)
                                    .strong()
                                    .color(TEXT),
                                );
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        if ui.button("-5m").clicked() {
                                            settings.timer_minutes =
                                                settings.timer_minutes.saturating_sub(5).max(1);
                                            if !*timer_running {
                                                *timer_left = settings.timer_minutes as f32 * 60.0;
                                            }
                                            out.changed = true;
                                        }
                                        if ui.button("+5m").clicked() {
                                            settings.timer_minutes =
                                                (settings.timer_minutes + 5).min(180);
                                            if !*timer_running {
                                                *timer_left = settings.timer_minutes as f32 * 60.0;
                                            }
                                            out.changed = true;
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        let label = if *timer_running { "Pause" } else { "Start" };
                                        if ui.button(label).clicked() {
                                            if *timer_left <= 0.0 {
                                                *timer_left = settings.timer_minutes as f32 * 60.0;
                                            }
                                            *timer_running = !*timer_running;
                                        }
                                        if ui.button("Reset").clicked() {
                                            *timer_running = false;
                                            *timer_left = settings.timer_minutes as f32 * 60.0;
                                        }
                                    });
                                });
                            });
                            let total = settings.timer_minutes as f32 * 60.0;
                            let frac = if total > 0.0 {
                                (1.0 - *timer_left / total).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(inner.width())
                                    .fill(ACCENT),
                            );
                        }
                        Page::Tasks => {
                            let mut remove: Option<usize> = None;
                            egui::ScrollArea::vertical()
                                .max_height(96.0)
                                .show(ui, |ui| {
                                    if settings.tasks.is_empty() {
                                        ui.label(egui::RichText::new("No tasks yet.").color(DIM));
                                    }
                                    for (i, task) in settings.tasks.iter_mut().enumerate() {
                                        ui.horizontal(|ui| {
                                            if ui.checkbox(&mut task.done, "").changed() {
                                                out.changed = true;
                                            }
                                            let mut text = egui::RichText::new(&task.title)
                                                .color(if task.done { FAINT } else { TEXT });
                                            if task.done {
                                                text = text.strikethrough();
                                            }
                                            ui.label(text);
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("x").clicked() {
                                                        remove = Some(i);
                                                    }
                                                },
                                            );
                                        });
                                    }
                                });
                            if let Some(i) = remove {
                                settings.tasks.remove(i);
                                out.changed = true;
                            }
                            ui.horizontal(|ui| {
                                let edit = ui.add(
                                    egui::TextEdit::singleline(new_task)
                                        .hint_text("New task…")
                                        .desired_width(inner.width() - 70.0),
                                );
                                let submit = ui.button("Add").clicked()
                                    || (edit.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                                if submit && !new_task.trim().is_empty() {
                                    settings.tasks.push(settings::Task {
                                        title: new_task.trim().to_string(),
                                        done: false,
                                    });
                                    new_task.clear();
                                    out.changed = true;
                                }
                            });
                        }
                        Page::Shelf => {
                            let mut remove: Option<usize> = None;
                            egui::ScrollArea::vertical()
                                .max_height(110.0)
                                .show(ui, |ui| {
                                    if settings.shelf_files.is_empty() {
                                        ui.label(
                                            egui::RichText::new(
                                                "Drop files onto the notch to shelve them here.",
                                            )
                                            .color(DIM),
                                        );
                                    }
                                    for (i, path) in settings.shelf_files.iter().enumerate() {
                                        let name = std::path::Path::new(path)
                                            .file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| path.clone());
                                        ui.horizontal(|ui| {
                                            if ui.button(&name).on_hover_text(path).clicked() {
                                                platform::open_path(path);
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("x").clicked() {
                                                        remove = Some(i);
                                                    }
                                                },
                                            );
                                        });
                                    }
                                });
                            if let Some(i) = remove {
                                settings.shelf_files.remove(i);
                                out.changed = true;
                            }
                            ui.label(
                                egui::RichText::new("Click a file to open it. Stored locally.")
                                    .small()
                                    .color(FAINT),
                            );
                        }
                    }
                },
            );
        });
    out
}

#[allow(clippy::too_many_arguments)]
fn dock_ui(
    root: &mut egui::Ui,
    t: f32,
    dt: f32,
    apps: &[settings::DockApp],
    textures: &[Option<egui::TextureHandle>],
    scales: &mut [f32],
    bounce: &mut [Option<Instant>],
    running: &[String],
    magnification: f32,
) {
    let ctx_owned = root.ctx().clone();
    let ctx = &ctx_owned;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            let win = ui.max_rect();
            let n = apps.len() as f32;
            let pill_h = 68.0;
            // macOS-style magnification: scale capped at 1.6x and every
            // icon claims displaced width, so neighbours slide apart
            // smoothly instead of being overlapped. Gaussian falloff is
            // measured from the *resting* centers (stable, no feedback).
            let magnification = magnification.clamp(1.0, 1.6);
            let pointer = ctx.pointer_hover_pos();
            let smooth = 1.0 - (-dt * 16.0).exp();
            let rest_w = n * SLOT + 20.0;
            let rest_left = win.center().x - rest_w / 2.0 + 10.0;
            let mut widths = Vec::with_capacity(apps.len());
            for i in 0..apps.len() {
                let rest_cx = rest_left + SLOT * i as f32 + SLOT / 2.0;
                let target = match pointer {
                    Some(pt) if t > 0.6 && pt.y > win.max.y - DOCK_H => {
                        let d = (pt.x - rest_cx) / 72.0;
                        1.0 + (magnification - 1.0) * (-d * d).exp()
                    }
                    _ => 1.0,
                };
                if i < scales.len() {
                    scales[i] += (target - scales[i]) * smooth;
                    scales[i] = scales[i].clamp(1.0, 1.6);
                }
                let scale = scales.get(i).copied().unwrap_or(1.0);
                // Displaced slot width grows with the icon.
                widths.push(SLOT + (ICON * scale - ICON) * 0.85);
            }
            let pill_w = (widths.iter().sum::<f32>() + 20.0).min(win.width() - 8.0);
            // Slide: t=0 pill fully below the window's visible band,
            // t=1 resting with a 10pt bottom margin. A 3pt reveal strip
            // remains so the dock is discoverable.
            let hidden_y = win.max.y - 3.0;
            let shown_y = win.max.y - 10.0 - pill_h;
            let pill_y = hidden_y + (shown_y - hidden_y) * t.clamp(0.0, 1.03);
            let pill = egui::Rect::from_min_size(
                egui::pos2(win.center().x - pill_w / 2.0, pill_y),
                egui::vec2(pill_w, pill_h),
            );
            glass_rect(ui.painter(), pill, egui::CornerRadius::same(20), 225);

            let mut cursor_x = pill.min.x + 10.0;
            for (i, app) in apps.iter().enumerate() {
                let slot_w = widths.get(i).copied().unwrap_or(SLOT);
                let slot_cx = cursor_x + slot_w / 2.0;
                cursor_x += slot_w;
                let slot = egui::Rect::from_min_size(
                    egui::pos2(slot_cx - slot_w / 2.0, pill.min.y),
                    egui::vec2(slot_w, pill_h),
                );
                let scale = scales.get(i).copied().unwrap_or(1.0);
                let size = ICON * scale;

                let mut bounce_off = 0.0;
                if let Some(start) = bounce.get(i).copied().flatten() {
                    let p = start.elapsed().as_secs_f32() / 0.55;
                    if p >= 1.0 {
                        bounce[i] = None;
                    } else {
                        bounce_off = -(p * std::f32::consts::PI).sin() * 13.0 * (1.0 - p);
                    }
                }
                // Icons grow upward from a shared baseline.
                let baseline = pill.max.y - 12.0;
                let icon_rect = egui::Rect::from_min_size(
                    egui::pos2(slot_cx - size / 2.0, baseline - size + bounce_off),
                    egui::vec2(size, size),
                );

                let resp = ui.interact(slot, ui.id().with(("dock", i)), egui::Sense::click());
                if resp.clicked() && t > 0.6 {
                    platform::launch(&app.command, &app.args);
                    if i < bounce.len() {
                        bounce[i] = Some(Instant::now());
                    }
                }
                match textures.get(i).and_then(|t| t.as_ref()) {
                    Some(tex) => {
                        ui.painter().image(
                            tex.id(),
                            icon_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                    None => {
                        ui.painter().rect_filled(
                            icon_rect,
                            egui::CornerRadius::same((size * 0.24) as u8),
                            egui::Color32::from_rgb(app.color[0], app.color[1], app.color[2]),
                        );
                        ui.painter().text(
                            icon_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            &app.glyph,
                            egui::FontId::proportional(size * 0.4),
                            TEXT,
                        );
                    }
                }
                let image_name = std::path::Path::new(&app.command)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if running.contains(&image_name) {
                    ui.painter()
                        .circle_filled(egui::pos2(slot_cx, pill.max.y - 5.5), 2.2, TEXT);
                }
                // Label above the hovered icon.
                if resp.hovered() && t > 0.6 {
                    let label_pos = egui::pos2(
                        slot_cx.clamp(win.min.x + 40.0, win.max.x - 40.0),
                        icon_rect.min.y - 14.0,
                    );
                    let galley = ui.painter().layout_no_wrap(
                        app.name.clone(),
                        egui::FontId::proportional(12.0),
                        TEXT,
                    );
                    let bg = egui::Rect::from_center_size(
                        label_pos,
                        galley.size() + egui::vec2(14.0, 8.0),
                    );
                    ui.painter().rect_filled(
                        bg,
                        egui::CornerRadius::same(8),
                        egui::Color32::from_rgba_unmultiplied(16, 16, 20, 235),
                    );
                    ui.painter()
                        .galley(label_pos - galley.size() / 2.0, galley, TEXT);
                }
            }
        });
}

fn widgets_ui(root: &mut egui::Ui, wifi: &str, bluetooth: &str, tasks_open: usize) -> bool {
    let mut close = false;
    let now = Local::now();
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            let rect = ui.max_rect().shrink(6.0);
            glass_rect(ui.painter(), rect, egui::CornerRadius::same(22), 232);
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(rect.shrink(16.0))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(now.format("%A").to_string())
                                .color(egui::Color32::from_rgb(255, 96, 96))
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("x").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(now.format("%d").to_string())
                                .size(42.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.vertical(|ui| {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(now.format("%B %Y").to_string()).color(DIM),
                            );
                            ui.label(
                                egui::RichText::new(format!("Week {}", now.iso_week().week()))
                                    .color(FAINT)
                                    .small(),
                            );
                        });
                    });
                    ui.separator();
                    ui.label(egui::RichText::new(format!("Wi-Fi  {wifi}")).color(TEXT));
                    ui.label(egui::RichText::new(format!("Bluetooth  {bluetooth}")).color(TEXT));
                    ui.label(egui::RichText::new(format!("Open tasks  {tasks_open}")).color(DIM));
                },
            );
        });
    close
}

fn control_ui(root: &mut egui::Ui, wifi: &str, bluetooth: &str) -> (bool, bool) {
    let (mut close, mut standby) = (false, false);
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            let rect = ui.max_rect().shrink(6.0);
            glass_rect(ui.painter(), rect, egui::CornerRadius::same(22), 232);
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(rect.shrink(16.0))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Control Center").strong().color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("x").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(format!("Wi-Fi\n{wifi}")).color(DIM));
                    ui.label(egui::RichText::new(format!("Bluetooth\n{bluetooth}")).color(DIM));
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Volume").color(TEXT));
                        if ui.button("-").clicked() {
                            platform::volume_down();
                        }
                        if ui.button("Mute").clicked() {
                            platform::volume_mute();
                        }
                        if ui.button("+").clicked() {
                            platform::volume_up();
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Standby").clicked() {
                            standby = true;
                        }
                        if ui.button("Lock").clicked() {
                            platform::lock();
                        }
                    });
                    ui.label(
                        egui::RichText::new("Brightness: Win+A (no public per-monitor API).")
                            .small()
                            .color(FAINT),
                    );
                },
            );
        });
    (close, standby)
}

fn standby_ui(root: &mut egui::Ui, t: f32, timer_left: f32, timer_running: bool) -> bool {
    let ctx_owned = root.ctx().clone();
    let ctx = &ctx_owned;
    let mut exit = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.any_click()) {
        exit = true;
    }
    let now = Local::now();
    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE.fill(egui::Color32::from_rgba_unmultiplied(
                0,
                0,
                0,
                (255.0 * t.clamp(0.0, 1.0)) as u8,
            )),
        )
        .show(root, |ui| {
            ui.set_opacity(t.clamp(0.0, 1.0));
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.32);
                ui.label(
                    egui::RichText::new(now.format("%H:%M").to_string())
                        .size(150.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    egui::RichText::new(now.format("%A, %d %B %Y").to_string())
                        .size(26.0)
                        .color(DIM),
                );
                if timer_running {
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Timer {:02}:{:02}",
                            (timer_left as u32) / 60,
                            (timer_left as u32) % 60
                        ))
                        .size(20.0)
                        .color(ACCENT),
                    );
                }
                ui.add_space(18.0);
                ui.label(
                    egui::RichText::new("Esc or click to exit")
                        .small()
                        .color(FAINT),
                );
            });
        });
    exit
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, root_ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx_owned = root_ui.ctx().clone();
        let ctx = &ctx_owned;
        style(ctx);
        let now_i = Instant::now();
        let dt = (now_i - self.last_frame).as_secs_f32().clamp(0.0, 0.1);
        self.last_frame = now_i;

        self.handle_tray(ctx);
        self.drain_poller();
        self.load_icons(ctx);

        if self.last_monitor_check.elapsed() > Duration::from_secs(2) {
            self.last_monitor_check = now_i;
            self.monitor = platform::primary_monitor();
        }
        let mon = self.monitor;
        let cursor = platform::cursor_pos(mon.scale);
        let assert_top = self.last_top_assert.elapsed() > Duration::from_secs(3);
        if assert_top {
            self.last_top_assert = now_i;
            // Child viewports are created lazily; re-assert DWM alpha
            // compositing on every overlay (notch/dock/widgets/control).
            platform::fix_overlay_transparency();
        }

        // Timer tick.
        if self.timer_running {
            self.timer_left = (self.timer_left - dt).max(0.0);
            if self.timer_left <= 0.0 {
                self.timer_running = false;
                self.notch_open = true;
                self.page = Page::Timer;
                self.open_grace_until = Some(now_i + Duration::from_secs(6));
            }
        }

        let center_x = mon.x + mon.w / 2.0;
        let mut animating = false;

        // ---- Notch hover intent -----------------------------------------
        if self.settings.notch_enabled && !self.standby {
            let pill_zone = egui::Rect::from_min_size(
                egui::pos2(center_x - PILL.x / 2.0 - 10.0, mon.y),
                egui::vec2(PILL.x + 20.0, PILL.y + 12.0),
            );
            let panel_zone = egui::Rect::from_min_size(
                egui::pos2(center_x - PANEL.x / 2.0 - 20.0, mon.y),
                egui::vec2(PANEL.x + 40.0, PANEL.y + 26.0),
            );
            let in_pill = cursor
                .map(|(x, y)| pill_zone.contains(egui::pos2(x, y)))
                .unwrap_or(false);
            let in_panel = cursor
                .map(|(x, y)| panel_zone.contains(egui::pos2(x, y)))
                .unwrap_or(false);

            // Click-outside closes immediately (Aya-style manners).
            let left_down = platform::left_button_down();
            let clicked = left_down && !self.prev_left_down;
            self.prev_left_down = left_down;
            if clicked && self.notch_open && !in_panel && !self.settings.pin_notch {
                self.notch_open = false;
                self.open_grace_until = None;
            }

            let grace = self
                .open_grace_until
                .map(|until| now_i < until)
                .unwrap_or(false);
            if self.settings.pin_notch || grace {
                self.notch_open = true;
                self.leave_since = None;
            } else if !self.notch_open {
                if in_pill {
                    let since = *self.hover_since.get_or_insert(now_i);
                    if since.elapsed() >= Duration::from_millis(self.settings.hover_delay_ms) {
                        self.notch_open = true;
                        self.hover_since = None;
                    }
                } else {
                    self.hover_since = None;
                }
            } else if in_panel {
                self.leave_since = None;
            } else {
                let since = *self.leave_since.get_or_insert(now_i);
                if since.elapsed() >= Duration::from_millis(380) {
                    self.notch_open = false;
                    self.leave_since = None;
                }
            }

            let target = if self.notch_open { 1.0 } else { 0.0 };
            self.notch_t.step(target, dt, 170.0, 23.0);
            animating |= self.notch_t.moving(target);

            // Passthrough only while (nearly) collapsed; toggled once
            // per state change, never per frame.
            let passthrough = self.notch_t.x < 0.25 && !self.notch_open;
            let send_passthrough = self.notch_passthrough_sent != Some(passthrough);
            if send_passthrough {
                self.notch_passthrough_sent = Some(passthrough);
            }

            let pos = egui::pos2(center_x - NOTCH_WIN.x / 2.0, mon.y);
            let t = self.notch_t.x;
            let (wifi, bt) = (self.wifi.clone(), self.bluetooth.clone());
            let mut page = self.page;
            let mut settings = std::mem::take(&mut self.settings);
            let mut new_task = std::mem::take(&mut self.new_task);
            let (mut timer_left, mut timer_running) = (self.timer_left, self.timer_running);
            let mut out = NotchOut {
                standby: false,
                changed: false,
            };
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("notch"),
                overlay_builder("JRIDI Notch — Notch", NOTCH_WIN, pos, true),
                |root, _class| {
                    if send_passthrough {
                        root.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::MousePassthrough(
                                passthrough,
                            ));
                    }
                    if assert_top {
                        root.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                                egui::WindowLevel::AlwaysOnTop,
                            ));
                    }
                    out = notch_ui(
                        root,
                        t,
                        &mut page,
                        &mut settings,
                        &mut new_task,
                        &mut timer_left,
                        &mut timer_running,
                        &wifi,
                        &bt,
                    );
                },
            );
            self.page = page;
            self.settings = settings;
            self.new_task = new_task;
            self.timer_left = timer_left;
            self.timer_running = timer_running;
            if out.standby {
                self.standby = true;
                self.notch_open = false;
            }
            if out.changed {
                self.persist();
            }
        } else {
            self.prev_left_down = platform::left_button_down();
            if !self.settings.notch_enabled {
                self.notch_open = false;
                self.notch_t = Spring::new(0.0);
                self.notch_passthrough_sent = None;
            }
        }

        // ---- Dock auto-hide ---------------------------------------------
        if self.settings.dock_enabled && !self.standby {
            let n = self.settings.dock_apps.len() as f32;
            let dock_w = n * SLOT + 20.0;
            let reveal_zone = egui::Rect::from_min_size(
                egui::pos2(center_x - dock_w / 2.0, mon.work_bottom - 6.0),
                egui::vec2(dock_w, 6.0 + (mon.y + mon.h - mon.work_bottom).max(0.0)),
            );
            let dock_zone = egui::Rect::from_min_size(
                egui::pos2(center_x - dock_w / 2.0 - 16.0, mon.work_bottom - DOCK_H),
                egui::vec2(dock_w + 32.0, DOCK_H + 8.0),
            );
            let in_reveal = cursor
                .map(|(x, y)| reveal_zone.contains(egui::pos2(x, y)))
                .unwrap_or(false);
            let in_dock = cursor
                .map(|(x, y)| dock_zone.contains(egui::pos2(x, y)))
                .unwrap_or(false);

            if !self.settings.dock_auto_hide || in_reveal || (self.dock_shown && in_dock) {
                self.dock_shown = true;
                self.dock_leave_since = None;
            } else if self.dock_shown {
                let since = *self.dock_leave_since.get_or_insert(now_i);
                if since.elapsed() >= Duration::from_millis(650) {
                    self.dock_shown = false;
                    self.dock_leave_since = None;
                }
            }

            let target = if self.dock_shown { 1.0 } else { 0.0 };
            self.dock_t.step(target, dt, 190.0, 26.0);
            animating |= self.dock_t.moving(target);
            animating |= self.bounce.iter().any(|b| b.is_some());

            let passthrough = self.dock_t.x < 0.35 && !self.dock_shown;
            let send_passthrough = self.dock_passthrough_sent != Some(passthrough);
            if send_passthrough {
                self.dock_passthrough_sent = Some(passthrough);
            }

            let win_w = dock_w + 80.0;
            let pos = egui::pos2(center_x - win_w / 2.0, mon.work_bottom - DOCK_H);
            let t = self.dock_t.x;
            let apps = self.settings.dock_apps.clone();
            let running = self.running.clone();
            let magnification = self.settings.dock_magnification;
            let textures = std::mem::take(&mut self.icon_textures);
            let mut scales = std::mem::take(&mut self.icon_scales);
            let mut bounce = std::mem::take(&mut self.bounce);
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("dock"),
                overlay_builder("JRIDI Notch — Dock", egui::vec2(win_w, DOCK_H), pos, true),
                |root, _class| {
                    if send_passthrough {
                        root.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::MousePassthrough(
                                passthrough,
                            ));
                    }
                    if assert_top {
                        root.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                                egui::WindowLevel::AlwaysOnTop,
                            ));
                    }
                    dock_ui(
                        root,
                        t,
                        dt,
                        &apps,
                        &textures,
                        &mut scales,
                        &mut bounce,
                        &running,
                        magnification,
                    );
                },
            );
            self.icon_textures = textures;
            self.icon_scales = scales;
            self.bounce = bounce;
        }

        if !self.settings.dock_enabled {
            self.dock_shown = false;
            self.dock_t = Spring::new(0.0);
            self.dock_passthrough_sent = None;
        }

        // ---- Widgets / control center (on-demand panels) ----------------
        if self.settings.widgets_enabled && !self.standby {
            let pos = egui::pos2(mon.x + mon.w - 292.0, mon.y + 48.0);
            let (wifi, bt) = (self.wifi.clone(), self.bluetooth.clone());
            let open_tasks = self.settings.tasks.iter().filter(|t| !t.done).count();
            let mut close = false;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("widgets"),
                overlay_builder(
                    "JRIDI Notch — Widgets",
                    egui::vec2(280.0, 224.0),
                    pos,
                    false,
                ),
                |root, _class| {
                    if assert_top {
                        root.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                                egui::WindowLevel::AlwaysOnTop,
                            ));
                    }
                    close = widgets_ui(root, &wifi, &bt, open_tasks);
                },
            );
            if close {
                self.settings.widgets_enabled = false;
                self.persist();
            }
        }
        if self.settings.control_center_enabled && !self.standby {
            let y = if self.settings.widgets_enabled {
                284.0
            } else {
                48.0
            };
            let pos = egui::pos2(mon.x + mon.w - 292.0, mon.y + y);
            let (wifi, bt) = (self.wifi.clone(), self.bluetooth.clone());
            let (mut close, mut standby) = (false, false);
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("control-center"),
                overlay_builder(
                    "JRIDI Notch — Control Center",
                    egui::vec2(280.0, 252.0),
                    pos,
                    false,
                ),
                |root, _class| {
                    if assert_top {
                        root.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                                egui::WindowLevel::AlwaysOnTop,
                            ));
                    }
                    let r = control_ui(root, &wifi, &bt);
                    close = r.0;
                    standby = r.1;
                },
            );
            if close {
                self.settings.control_center_enabled = false;
                self.persist();
            }
            if standby {
                self.standby = true;
            }
        }

        // ---- Standby ------------------------------------------------------
        if self.standby && self.standby_since.is_none() {
            self.standby_since = Some(now_i);
        }
        if !self.standby {
            self.standby_since = None;
        }
        let standby_target = if self.standby { 1.0 } else { 0.0 };
        self.standby_t.step(standby_target, dt, 60.0, 15.0);
        if self.standby || self.standby_t.x > 0.01 {
            animating |= self.standby_t.moving(standby_target);
            let pos = egui::pos2(mon.x, mon.y);
            let size = egui::vec2(mon.w, mon.h);
            let t = self.standby_t.x;
            let (timer_left, timer_running) = (self.timer_left, self.timer_running);
            let mut exit = false;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("standby"),
                egui::ViewportBuilder::default()
                    .with_title("JRIDI Notch — Standby")
                    .with_inner_size(size)
                    .with_position(pos)
                    .with_decorations(false)
                    .with_transparent(true)
                    .with_always_on_top()
                    .with_resizable(false)
                    .with_taskbar(false)
                    .with_active(true),
                |root, _class| {
                    exit = standby_ui(root, t, timer_left, timer_running);
                },
            );
            let settled = self
                .standby_since
                .map(|since| since.elapsed() > Duration::from_millis(400))
                .unwrap_or(false);
            if exit && self.standby && settled {
                self.standby = false;
            }
        }

        // ---- Settings window (on demand) ---------------------------------
        if self.show_settings {
            let mut settings = std::mem::take(&mut self.settings);
            let mut changed = false;
            let mut close = false;
            let mut standby = false;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("settings"),
                egui::ViewportBuilder::default()
                    .with_inner_size([460.0, 560.0])
                    .with_title("JRIDI Notch — Settings")
                    .with_taskbar(false),
                |root, _class| {
                    if root.ctx().input(|i| i.viewport().close_requested()) {
                        root.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                        close = true;
                    }
                    egui::CentralPanel::default().show(root, |ui| {
                        ui.heading("JRIDI Notch");
                        ui.label(
                            egui::RichText::new(
                                "Hover the pill at the top of the screen. \
                                 Push the cursor to the bottom edge for the dock.",
                            )
                            .color(DIM),
                        );
                        ui.separator();
                        changed |= ui
                            .checkbox(&mut settings.notch_enabled, "Notch overlay")
                            .changed();
                        changed |= ui
                            .checkbox(&mut settings.pin_notch, "Pin notch open")
                            .changed();
                        changed |= ui.checkbox(&mut settings.dock_enabled, "Dock").changed();
                        changed |= ui
                            .checkbox(&mut settings.dock_auto_hide, "Dock auto-hide")
                            .changed();
                        changed |= ui
                            .checkbox(&mut settings.widgets_enabled, "Widgets panel")
                            .changed();
                        changed |= ui
                            .checkbox(&mut settings.control_center_enabled, "Control center")
                            .changed();
                        changed |= ui
                            .checkbox(&mut settings.autostart, "Start with Windows")
                            .changed();
                        ui.horizontal(|ui| {
                            ui.label("Dock magnification");
                            changed |= ui
                                .add(egui::Slider::new(
                                    &mut settings.dock_magnification,
                                    1.0..=1.6,
                                ))
                                .changed();
                        });
                        ui.horizontal(|ui| {
                            ui.label("Notch hover delay (ms)");
                            let mut delay = settings.hover_delay_ms as f32;
                            if ui.add(egui::Slider::new(&mut delay, 0.0..=600.0)).changed() {
                                settings.hover_delay_ms = delay as u64;
                                changed = true;
                            }
                        });
                        ui.separator();
                        ui.label(egui::RichText::new("Dock apps").strong());
                        ui.label(
                            egui::RichText::new(
                                "Name + command (exe name, full path, or ms-settings: URI). \
                                 Icons refresh on restart.",
                            )
                            .small()
                            .color(FAINT),
                        );
                        let mut remove_app: Option<usize> = None;
                        for (i, app) in settings.dock_apps.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut app.name)
                                            .desired_width(110.0),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut app.command)
                                            .desired_width(220.0),
                                    )
                                    .changed();
                                if ui.small_button("x").clicked() {
                                    remove_app = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove_app {
                            settings.dock_apps.remove(i);
                            changed = true;
                        }
                        if ui.button("Add app").clicked() {
                            settings.dock_apps.push(settings::DockApp {
                                name: "App".into(),
                                command: "notepad.exe".into(),
                                args: vec![],
                                glyph: "A".into(),
                                color: [90, 90, 100],
                            });
                            changed = true;
                        }
                        ui.separator();
                        if ui.button("Standby mode").clicked() {
                            standby = true;
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "Settings file: {}",
                                Settings::path().display()
                            ))
                            .small()
                            .color(FAINT),
                        );
                    });
                },
            );
            self.settings = settings;
            if close {
                self.show_settings = false;
            }
            if standby {
                self.standby = true;
                self.show_settings = false;
            }
            if changed {
                // Keep per-icon state vectors in sync with app count.
                let n = self.settings.dock_apps.len();
                self.icon_scales.resize(n, 1.0);
                self.bounce.resize(n, None);
                self.icon_textures.resize_with(n, || None);
                self.icons_loaded = false;
                self.persist();
            }
        }

        // ---- Repaint policy ----------------------------------------------
        // Vsync while anything moves; otherwise a slow poll for cursor /
        // tray / clock. Near an interaction zone, poll faster so hover
        // intent feels instant; far away, idle cheaply.
        let near_zone = cursor
            .map(|(x, y)| {
                (y < mon.y + 90.0 && (x - center_x).abs() < 340.0) || y > mon.work_bottom - 90.0
            })
            .unwrap_or(false);
        if animating || self.timer_running || self.standby {
            ctx.request_repaint();
        } else if near_zone || self.notch_open || self.dock_shown {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            ctx.request_repaint_after(Duration::from_millis(160));
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // 2x2 transparent keeper: keeps the event loop (and tray)
            // alive with no taskbar presence and no visible window.
            .with_inner_size([2.0, 2.0])
            .with_position([0.0, 0.0])
            .with_decorations(false)
            .with_transparent(true)
            .with_taskbar(false)
            .with_active(false)
            .with_mouse_passthrough(true)
            .with_title("JRIDI Notch"),
        // Never restore v0.1's settings-window geometry onto the keeper.
        persist_window: false,
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native(
        "JRIDI Notch",
        options,
        Box::new(|_cc| Ok(Box::new(App::new()))),
    )
}
