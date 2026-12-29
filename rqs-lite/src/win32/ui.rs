use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily,
    Frame, Id, Key, Layout, Margin, Order, ProgressBar, Rect, RichText, ScrollArea, Sense, Shape,
    Spinner, Stroke, SystemTheme, TextEdit, TextStyle, TextureHandle, Theme, Vec2, ViewportBuilder,
    ViewportCommand, Visuals,
};
use qrcodegen::{QrCode, QrCodeEcc};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rqs_lib::channel::ChannelAction;
use rqs_lib::Visibility;
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::HWND;

use crate::config::{AppConfig, AppTheme};
use crate::state::{
    display_file_name, format_bytes, format_speed, history_push, merge_staged_files, remove_peer,
    text_preview, upsert_peer, ActiveTransfer, DiscoveredPeer, PeerTransport, PendingRequest,
    ServiceCommand, TransferDirection, TransferKind, TransferPhase, TransferRecord, UiEvent,
    UiSnapshot, MAX_HISTORY,
};

use super::autostart;
use super::common;
use super::dialogs;
use super::ipc::{UiHandle, Win32Helper};
use super::shell_menu;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    History,
    Settings,
}

#[derive(Debug, Clone, Copy)]
struct Palette {
    dark: bool,
    window_bg: Color32,
    card_bg: Color32,
    card_hover: Color32,
    border: Color32,
    muted_text: Color32,
    primary_text: Color32,
    accent: Color32,
    accent_hover: Color32,
    success: Color32,
    warning: Color32,
    danger: Color32,
}

impl Palette {
    const DARK: Self = Self {
        dark: true,
        window_bg: Color32::from_rgb(0x12, 0x14, 0x17),
        card_bg: Color32::from_rgb(0x1C, 0x20, 0x26),
        card_hover: Color32::from_rgb(0x23, 0x29, 0x32),
        border: Color32::from_rgb(0x2A, 0x30, 0x3B),
        muted_text: Color32::from_rgb(0x9A, 0xA4, 0xB2),
        primary_text: Color32::from_rgb(0xF0, 0xF3, 0xF8),
        accent: Color32::from_rgb(0x4C, 0x8D, 0xF6),
        accent_hover: Color32::from_rgb(0x62, 0x9D, 0xF8),
        success: Color32::from_rgb(0x34, 0xA8, 0x53),
        warning: Color32::from_rgb(0xF5, 0x9E, 0x0B),
        danger: Color32::from_rgb(0xEF, 0x44, 0x44),
    };

    const LIGHT: Self = Self {
        dark: false,
        window_bg: Color32::from_rgb(0xF5, 0xF7, 0xFB),
        card_bg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        card_hover: Color32::from_rgb(0xEE, 0xF3, 0xFA),
        border: Color32::from_rgb(0xDC, 0xE3, 0xEE),
        muted_text: Color32::from_rgb(0x5F, 0x6B, 0x7A),
        primary_text: Color32::from_rgb(0x1A, 0x1F, 0x27),
        accent: Color32::from_rgb(0x1A, 0x73, 0xE8),
        accent_hover: Color32::from_rgb(0x17, 0x65, 0xCC),
        success: Color32::from_rgb(0x1E, 0x8E, 0x3E),
        warning: Color32::from_rgb(0xD9, 0x77, 0x06),
        danger: Color32::from_rgb(0xD9, 0x30, 0x25),
    };

    fn from_dark(dark: bool) -> Self {
        if dark {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }
}

struct SpeedTracker {
    transfer_id: String,
    last_ack: u64,
    last_time: Instant,
    bytes_per_sec: f64,
}

impl SpeedTracker {
    fn update(&mut self, transfer_id: &str, ack_bytes: u64) {
        let now = Instant::now();
        if self.transfer_id != transfer_id || ack_bytes < self.last_ack {
            self.transfer_id = transfer_id.to_string();
            self.last_ack = ack_bytes;
            self.last_time = now;
            self.bytes_per_sec = 0.0;
            return;
        }
        if ack_bytes > self.last_ack {
            let dt = now.duration_since(self.last_time).as_secs_f64();
            if dt >= 0.15 {
                let inst = (ack_bytes - self.last_ack) as f64 / dt;
                self.bytes_per_sec = if self.bytes_per_sec > 0.0 {
                    self.bytes_per_sec * 0.65 + inst * 0.35
                } else {
                    inst
                };
                self.last_ack = ack_bytes;
                self.last_time = now;
            }
        }
    }
}

struct QrModalState {
    qr: QrCode,
}

struct StatusBanner {
    text: String,
    is_error: bool,
}

#[derive(Clone)]
struct SettingsDraft {
    device_name: String,
    visibility: Visibility,
    auto_accept: bool,
    nearby_alerts: bool,
    download_path: String,
    autostart: bool,
    shell_context_menu: bool,
    start_minimized: bool,
    close_to_tray: bool,
    theme: AppTheme,
    port: String,
}

impl SettingsDraft {
    fn from_config(cfg: &AppConfig) -> Self {
        Self {
            device_name: cfg.device_name.clone().unwrap_or_default(),
            visibility: cfg.visibility,
            auto_accept: cfg.auto_accept,
            nearby_alerts: cfg.nearby_alerts,
            download_path: cfg
                .download_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            autostart: cfg.autostart,
            shell_context_menu: cfg.shell_context_menu,
            start_minimized: cfg.start_minimized,
            close_to_tray: cfg.close_to_tray,
            theme: cfg.theme,
            port: cfg.port.map(|p| p.to_string()).unwrap_or_default(),
        }
    }
}

struct RqsApp {
    base_dir: PathBuf,
    config_file: PathBuf,
    config: AppConfig,
    effective_device_name: String,
    download_dir: PathBuf,
    download_dir_arc: Arc<Mutex<PathBuf>>,
    log_file: PathBuf,

    ui_handle: UiHandle,
    cmd_tx: UnboundedSender<ServiceCommand>,
    helper: Option<Win32Helper>,
    main_hwnd: HWND,

    logo_tex: TextureHandle,
    page: Page,
    is_dark: bool,
    quitting: bool,

    staged_files: Vec<PathBuf>,
    staged_text: Option<String>,
    text_input: String,
    show_text_composer: bool,

    peers: Vec<DiscoveredPeer>,
    discovering: bool,
    qr_code: Option<QrModalState>,

    pending_consent: Option<PendingRequest>,
    nearby_sharing_banner: bool,
    active_transfer: Option<ActiveTransfer>,
    speed_tracker: Option<SpeedTracker>,
    last_completed: Option<TransferRecord>,
    history: Vec<TransferRecord>,

    settings_draft: SettingsDraft,
    status: Option<StatusBanner>,
}

pub fn run_app(
    initial: UiSnapshot,
    base_dir: PathBuf,
    config_file: PathBuf,
    cmd_tx: UnboundedSender<ServiceCommand>,
    on_handle_ready: impl FnOnce(UiHandle),
) -> Result<()> {
    let ui_handle = UiHandle::new(initial.config.auto_accept);

    let (logo_rgba, logo_w, logo_h) = decode_embedded_logo()?;
    let icon_data = egui::IconData {
        rgba: logo_rgba.clone(),
        width: logo_w,
        height: logo_h,
    };
    let logo_image =
        egui::ColorImage::from_rgba_unmultiplied([logo_w as usize, logo_h as usize], &logo_rgba);

    let initially_visible = !initial.config.start_minimized || !initial.launch_files.is_empty();

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        persist_window: false,
        centered: true,
        viewport: ViewportBuilder::default()
            .with_title("rqs-lite")
            .with_inner_size([520.0, 660.0])
            .with_min_inner_size([440.0, 520.0])
            .with_drag_and_drop(true)
            .with_icon(icon_data)
            .with_visible(initially_visible),
        ..Default::default()
    };

    eframe::run_native(
        "rqs-lite",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            configure_visuals(&cc.egui_ctx);

            let logo_tex =
                cc.egui_ctx
                    .load_texture("rqs-logo", logo_image, egui::TextureOptions::LINEAR);

            ui_handle.set_egui_ctx(cc.egui_ctx.clone());

            let mut main_hwnd = HWND::default();
            if let Ok(handle) = cc.window_handle() {
                if let RawWindowHandle::Win32(h) = handle.as_raw() {
                    let raw = h.hwnd.get();
                    ui_handle.set_main_hwnd(raw);
                    main_hwnd = HWND(raw as *mut core::ffi::c_void);
                }
            }

            let download_dir_arc = Arc::new(Mutex::new(initial.download_dir.clone()));
            let helper = Win32Helper::start(
                ui_handle.clone(),
                cmd_tx.clone(),
                initial.config.visibility,
                initial.config.auto_accept,
                Arc::clone(&download_dir_arc),
                initial.log_file.clone(),
            )?;

            on_handle_ready(ui_handle.clone());

            let is_dark = resolve_is_dark(initial.config.theme);
            apply_theme_to_ctx(&cc.egui_ctx, is_dark);

            let mut staged_files = Vec::new();
            if !initial.launch_files.is_empty() {
                merge_staged_files(&mut staged_files, initial.launch_files);
                if let Err(e) = cmd_tx.send(ServiceCommand::StartDiscovery) {
                    log::warn!("Failed to start discovery for launch files: {e}");
                }
            }
            if initially_visible {
                if let Err(e) = cmd_tx.send(ServiceCommand::Reannounce) {
                    log::warn!("Failed to send initial reannounce: {e}");
                }
            }

            let settings_draft = SettingsDraft::from_config(&initial.config);

            Ok(Box::new(RqsApp {
                base_dir,
                config_file,
                config: initial.config,
                effective_device_name: initial.effective_device_name,
                download_dir: initial.download_dir,
                download_dir_arc,
                log_file: initial.log_file,
                ui_handle,
                cmd_tx,
                helper: Some(helper),
                main_hwnd,
                logo_tex,
                page: Page::Home,
                is_dark,
                quitting: false,
                staged_files,
                staged_text: None,
                text_input: String::new(),
                show_text_composer: false,
                peers: Vec::new(),
                discovering: false,
                qr_code: None,
                pending_consent: None,
                nearby_sharing_banner: false,
                active_transfer: initial.active_transfer,
                speed_tracker: None,
                last_completed: None,
                history: initial.history,
                settings_draft,
                status: None,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe exited with error: {e}"))
}

impl RqsApp {
    fn palette(&self) -> Palette {
        Palette::from_dark(self.is_dark)
    }

    fn send_cmd(&self, cmd: ServiceCommand) {
        if let Err(e) = self.cmd_tx.send(cmd) {
            log::warn!("Failed to send service command: {e}");
        }
    }

    fn set_status_info(&mut self, text: impl Into<String>) {
        self.status = Some(StatusBanner {
            text: text.into(),
            is_error: false,
        });
    }

    fn set_status_error(&mut self, text: impl Into<String>) {
        self.status = Some(StatusBanner {
            text: text.into(),
            is_error: true,
        });
    }

    fn save_config_quiet(&mut self, context: &str) {
        if let Err(e) = self.config.save(&self.config_file) {
            log::warn!("Could not save {context} to config.json: {e}");
            self.set_status_error(format!("Failed to save {context}: {e}"));
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context, theme: AppTheme) {
        let dark = resolve_is_dark(theme);
        if self.is_dark != dark {
            self.is_dark = dark;
        }
        apply_theme_to_ctx(ctx, dark);
    }

    fn set_visibility_live(&mut self, vis: Visibility) {
        self.config.visibility = vis;
        self.settings_draft.visibility = vis;
        self.save_config_quiet("visibility");
        self.ui_handle.sync_visibility(vis);
        self.send_cmd(ServiceCommand::SetVisibility(vis));
        if vis != Visibility::Invisible {
            self.nearby_sharing_banner = false;
        }
    }

    fn has_staged_payload(&self) -> bool {
        !self.staged_files.is_empty()
            || self
                .staged_text
                .as_deref()
                .is_some_and(|t| !t.trim().is_empty())
            || !self.text_input.trim().is_empty()
    }

    fn stage_incoming_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        merge_staged_files(&mut self.staged_files, paths);
        self.page = Page::Home;
        if !self.staged_files.is_empty() && !self.discovering {
            self.send_cmd(ServiceCommand::StartDiscovery);
        }
        if !self.staged_files.is_empty() {
            let count = self.staged_files.len();
            self.set_status_info(if count == 1 {
                "1 file staged to send.".to_string()
            } else {
                format!("{count} files staged to send.")
            });
        }
    }

    fn send_to_peer(&mut self, peer: DiscoveredPeer) {
        if !self.staged_files.is_empty() {
            let files = std::mem::take(&mut self.staged_files);
            self.set_status_info(format!("Sending to {}…", peer.name));
            self.send_cmd(ServiceCommand::SendFiles { peer, files });
            return;
        }

        if let Some(text) = self
            .staged_text
            .take()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| {
                let trimmed = self.text_input.trim().to_string();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            })
        {
            self.text_input.clear();
            self.show_text_composer = false;
            self.set_status_info(format!("Sending to {}…", peer.name));
            self.send_cmd(ServiceCommand::SendText { peer, text });
            return;
        }

        self.set_status_error("Select files or enter text to send first.");
    }

    fn handle_ui_event(&mut self, ctx: &egui::Context, event: UiEvent) {
        match event {
            UiEvent::RequestConsent(req) => {
                self.pending_consent = Some(req);
            }
            UiEvent::DismissConsent { id } => {
                if self.pending_consent.as_ref().is_some_and(|r| r.id == id) {
                    self.pending_consent = None;
                }
            }
            UiEvent::TransferProgress(active) => {
                if let Some(ref t) = active {
                    if t.phase == TransferPhase::Transferring {
                        let tracker = self.speed_tracker.get_or_insert_with(|| SpeedTracker {
                            transfer_id: t.id.clone(),
                            last_ack: t.ack_bytes,
                            last_time: Instant::now(),
                            bytes_per_sec: 0.0,
                        });
                        tracker.update(&t.id, t.ack_bytes);
                    } else {
                        self.speed_tracker = None;
                    }
                } else {
                    self.speed_tracker = None;
                }
                self.active_transfer = active;
            }
            UiEvent::TransferFinished(record) => {
                self.active_transfer = None;
                self.speed_tracker = None;
                self.last_completed = Some(record.clone());
                history_push(&mut self.history, record, MAX_HISTORY);
            }
            UiEvent::VisibilityChanged(vis) => {
                if self.config.visibility != vis {
                    self.config.visibility = vis;
                    self.settings_draft.visibility = vis;
                    self.save_config_quiet("visibility");
                }
                self.ui_handle.sync_visibility(vis);
                if vis != Visibility::Invisible {
                    self.nearby_sharing_banner = false;
                }
            }
            UiEvent::PeerDiscovered(peer) => {
                let is_qr = peer.qr_match;
                let peer_for_send = peer.clone();
                upsert_peer(&mut self.peers, peer);
                if is_qr {
                    self.qr_code = None;
                    if self.has_staged_payload() {
                        self.send_to_peer(peer_for_send);
                    }
                }
            }
            UiEvent::PeerRemoved { id } => {
                remove_peer(&mut self.peers, &id);
            }
            UiEvent::DiscoveryStateChanged { active, qr_url } => {
                self.discovering = active;
                if let Some(url) = qr_url {
                    match QrCode::encode_text(&url, QrCodeEcc::Medium) {
                        Ok(qr) => {
                            self.qr_code = Some(QrModalState { qr });
                        }
                        Err(e) => {
                            log::warn!("Failed to encode QR URL: {e}");
                            self.qr_code = None;
                            self.set_status_error(format!("Could not generate QR code: {e}"));
                        }
                    }
                } else if !active {
                    self.qr_code = None;
                }
            }
            UiEvent::NearbyDeviceSharing => {
                if self.config.visibility == Visibility::Invisible {
                    self.nearby_sharing_banner = true;
                }
            }
            UiEvent::ShowWindow => {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                self.send_cmd(ServiceCommand::Reannounce);
            }
            UiEvent::StageFiles(paths) => {
                self.stage_incoming_files(paths);
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            UiEvent::RequestQuit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            UiEvent::SendError(msg) => {
                self.set_status_error(msg);
            }
        }
    }

    fn save_settings(&mut self) {
        let parsed_port = match AppConfig::parse_port(&self.settings_draft.port) {
            Ok(p) => p,
            Err(msg) => {
                self.set_status_error(msg);
                return;
            }
        };

        let trimmed_name = self.settings_draft.device_name.trim();
        let next_name = if trimmed_name.is_empty() {
            None
        } else {
            Some(trimmed_name.to_string())
        };

        let trimmed_dl = self.settings_draft.download_path.trim();
        let next_dl = if trimmed_dl.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed_dl))
        };

        let next_vis = self.settings_draft.visibility;
        let next_auto_accept = self.settings_draft.auto_accept;
        let next_nearby_alerts = self.settings_draft.nearby_alerts;
        let next_autostart = self.settings_draft.autostart;
        let next_shell_menu = self.settings_draft.shell_context_menu;
        let next_start_min = self.settings_draft.start_minimized;
        let next_close_tray = self.settings_draft.close_to_tray;
        let next_theme = self.settings_draft.theme;

        let port_changed = self.config.port != parsed_port;
        let name_changed = self.config.device_name != next_name;
        let vis_changed = self.config.visibility != next_vis;
        let dl_changed = self.config.download_path != next_dl;
        let auto_accept_changed = self.config.auto_accept != next_auto_accept;
        let nearby_alerts_changed = self.config.nearby_alerts != next_nearby_alerts;
        let autostart_changed = self.config.autostart != next_autostart;
        let shell_menu_changed = self.config.shell_context_menu != next_shell_menu;

        self.config.device_name = next_name.clone();
        self.config.visibility = next_vis;
        self.config.auto_accept = next_auto_accept;
        self.config.nearby_alerts = next_nearby_alerts;
        self.config.download_path = next_dl;
        self.config.port = parsed_port;
        self.config.autostart = next_autostart;
        self.config.shell_context_menu = next_shell_menu;
        self.config.start_minimized = next_start_min;
        self.config.close_to_tray = next_close_tray;
        self.config.theme = next_theme;

        self.effective_device_name = self.config.effective_device_name();
        self.download_dir = self.config.resolved_download_dir(&self.base_dir);
        *self
            .download_dir_arc
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = self.download_dir.clone();

        if let Err(e) = self.config.save(&self.config_file) {
            log::warn!("Failed to save config.json: {e}");
            self.set_status_error(format!("Failed to save settings: {e}"));
            return;
        }

        if autostart_changed {
            if let Err(e) = autostart::set_enabled(next_autostart) {
                log::warn!("Failed to update Windows startup entry: {e}");
                self.set_status_error(format!("Saved, but startup registry failed: {e}"));
                return;
            }
        }

        if shell_menu_changed {
            if let Err(e) = shell_menu::set_enabled(next_shell_menu) {
                log::warn!("Failed to update Explorer context menu: {e}");
                self.set_status_error(format!("Saved, but context menu registry failed: {e}"));
                return;
            }
        }

        if name_changed {
            self.send_cmd(ServiceCommand::SetDeviceName(next_name));
        }
        if vis_changed {
            self.ui_handle.sync_visibility(next_vis);
            self.send_cmd(ServiceCommand::SetVisibility(next_vis));
            if next_vis != Visibility::Invisible {
                self.nearby_sharing_banner = false;
            }
        }
        if dl_changed {
            if let Err(e) = std::fs::create_dir_all(&self.download_dir) {
                log::warn!(
                    "Could not create download dir {}: {e}",
                    self.download_dir.display()
                );
            }
            self.send_cmd(ServiceCommand::SetDownloadPath(self.download_dir.clone()));
        }
        if auto_accept_changed {
            self.ui_handle.sync_auto_accept(next_auto_accept);
            self.send_cmd(ServiceCommand::SetAutoAccept(next_auto_accept));
        }
        if nearby_alerts_changed {
            self.send_cmd(ServiceCommand::SetNearbyAlerts(next_nearby_alerts));
            if !next_nearby_alerts {
                self.nearby_sharing_banner = false;
            }
        }

        if port_changed {
            self.set_status_info("Saved. Restart rqs-lite to apply the fixed port.");
        } else {
            self.set_status_info("Settings saved.");
        }
    }

    fn open_downloads_folder(&self, override_path: Option<&str>) {
        let target = override_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.download_dir.clone());
        if let Err(e) = std::fs::create_dir_all(&target) {
            log::warn!("Could not create folder {}: {e}", target.display());
        }
        dialogs::open_path(&target);
    }

    fn copy_text(&mut self, text: &str) {
        match dialogs::copy_text_to_clipboard(self.main_hwnd, text) {
            Ok(()) => self.set_status_info("Copied text to clipboard."),
            Err(e) => {
                log::warn!("Clipboard copy failed: {e}");
                self.set_status_error(format!("Copy failed: {e}"));
            }
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.add(
                egui::Image::new((self.logo_tex.id(), vec2(32.0, 32.0)))
                    .corner_radius(CornerRadius::same(8)),
            );

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                    RichText::new("rqs-lite")
                        .size(15.0)
                        .strong()
                        .color(p.primary_text),
                );
                ui.label(
                    RichText::new(&self.effective_device_name)
                        .size(11.5)
                        .color(p.muted_text),
                );
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                let settings_active = self.page == Page::Settings;
                let settings_btn = nav_pill_button(p, "\u{2699}", settings_active);
                if ui.add(settings_btn).on_hover_text("Settings").clicked() {
                    if self.page == Page::Settings {
                        self.page = Page::Home;
                    } else {
                        self.settings_draft = SettingsDraft::from_config(&self.config);
                        self.page = Page::Settings;
                    }
                }

                let history_active = self.page == Page::History;
                let history_label = if self.history.is_empty() {
                    "History".to_string()
                } else {
                    format!("History ({})", self.history.len())
                };
                let history_btn = nav_pill_button(p, &history_label, history_active);
                if ui.add(history_btn).clicked() {
                    self.page = if self.page == Page::History {
                        Page::Home
                    } else {
                        Page::History
                    };
                }

                let prev_vis = self.config.visibility;
                let mut selected_vis = prev_vis;
                egui::ComboBox::from_id_salt("header_visibility")
                    .width(96.0)
                    .selected_text(
                        RichText::new(visibility_short_label(selected_vis))
                            .size(12.5)
                            .color(p.primary_text),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut selected_vis, Visibility::Visible, "Everyone");
                        ui.selectable_value(&mut selected_vis, Visibility::Temporarily, "1 min");
                        ui.selectable_value(&mut selected_vis, Visibility::Invisible, "Hidden");
                    });
                if selected_vis != prev_vis {
                    self.set_visibility_live(selected_vis);
                }
            });
        });
    }

    fn render_status_strip(&mut self, ui: &mut egui::Ui) {
        let Some(status) = &self.status else {
            return;
        };
        let p = self.palette();
        let text_color = if status.is_error {
            p.danger
        } else {
            p.muted_text
        };
        let text = status.text.clone();
        let mut dismiss = false;

        ui.horizontal(|ui| {
            ui.label(RichText::new(text).size(12.0).color(text_color));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("\u{00D7}").size(13.0).color(p.muted_text))
                            .frame(false),
                    )
                    .clicked()
                {
                    dismiss = true;
                }
            });
        });

        if dismiss {
            self.status = None;
        }
    }

    fn render_home(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let is_dragging_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());

        ScrollArea::vertical()
            .id_salt("home_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                self.render_consent_banner(ui, p);
                self.render_nearby_banner(ui, p);
                self.render_active_transfer_card(ui, p);
                self.render_last_completed_card(ui, p);
                self.render_hero_drop_zone(ui, p, is_dragging_files);
                self.render_nearby_devices_section(ui, p);
            });
    }

    fn render_consent_banner(&mut self, ui: &mut egui::Ui, p: Palette) {
        let Some(req) = self.pending_consent.clone() else {
            return;
        };

        let tint = p.accent.gamma_multiply(if p.dark { 0.14 } else { 0.08 });
        Frame::new()
            .fill(tint)
            .stroke(Stroke::new(1.5, p.accent))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!("{} wants to share", req.sender_name))
                                .size(14.0)
                                .strong()
                                .color(p.primary_text),
                        );
                        if !req.summary.is_empty() {
                            ui.label(RichText::new(&req.summary).size(12.5).color(p.muted_text));
                        }
                    });
                    if let Some(pin) = req.pin_code.as_deref().filter(|s| !s.is_empty()) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            pin_badge(ui, p, pin);
                        });
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary_button(p, "Accept")).clicked() {
                            self.pending_consent = None;
                            self.send_cmd(ServiceCommand::RespondTransfer {
                                id: req.id.clone(),
                                action: ChannelAction::AcceptTransfer,
                            });
                        }
                        if ui.add(secondary_button(p, "Decline")).clicked() {
                            self.pending_consent = None;
                            self.send_cmd(ServiceCommand::RespondTransfer {
                                id: req.id,
                                action: ChannelAction::RejectTransfer,
                            });
                        }
                    });
                });
            });
    }

    fn render_nearby_banner(&mut self, ui: &mut egui::Ui, p: Palette) {
        if !self.nearby_sharing_banner || self.config.visibility != Visibility::Invisible {
            return;
        }

        let tint = p.warning.gamma_multiply(if p.dark { 0.14 } else { 0.09 });
        let border = p.warning.gamma_multiply(0.65);
        Frame::new()
            .fill(tint)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("A nearby device is sharing")
                                .size(13.5)
                                .strong()
                                .color(p.primary_text),
                        );
                        ui.label(
                            RichText::new("Become visible briefly so they can see this PC.")
                                .size(12.0)
                                .color(p.muted_text),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(secondary_button(p, "Dismiss")).clicked() {
                            self.nearby_sharing_banner = false;
                        }
                        if ui.add(primary_button(p, "Make visible (1 min)")).clicked() {
                            self.set_visibility_live(Visibility::Temporarily);
                        }
                    });
                });
            });
    }

    fn render_active_transfer_card(&mut self, ui: &mut egui::Ui, p: Palette) {
        let Some(t) = self.active_transfer.clone() else {
            return;
        };

        let speed_bps = self
            .speed_tracker
            .as_ref()
            .filter(|s| s.transfer_id == t.id)
            .map(|s| s.bytes_per_sec)
            .unwrap_or(0.0);

        card_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                let arrow = match t.direction {
                    TransferDirection::Inbound => "\u{2193} Receiving from",
                    TransferDirection::Outbound => "\u{2191} Sending to",
                };
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("{arrow} {}", t.peer_name))
                            .size(13.5)
                            .strong()
                            .color(p.primary_text),
                    );
                    if !t.summary.is_empty() {
                        ui.label(RichText::new(&t.summary).size(12.5).color(p.muted_text));
                    }
                });

                if t.phase == TransferPhase::WaitingForRemoteAccept {
                    if let Some(pin) = t.pin_code.as_deref().filter(|s| !s.is_empty()) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            pin_badge(ui, p, pin);
                        });
                    }
                }
            });

            ui.add_space(6.0);

            let (fraction, animate) = if t.phase == TransferPhase::WaitingForRemoteAccept {
                (0.0, true)
            } else {
                (
                    (t.percent.min(100) as f32) / 100.0,
                    t.phase == TransferPhase::Transferring,
                )
            };

            ui.add(
                ProgressBar::new(fraction)
                    .desired_height(8.0)
                    .corner_radius(CornerRadius::same(4))
                    .fill(p.accent)
                    .animate(animate),
            );

            ui.add_space(4.0);

            ui.horizontal(|ui| {
                let detail = if t.phase == TransferPhase::WaitingForRemoteAccept {
                    format!("Waiting for {} to accept…", t.peer_name)
                } else if t.total_bytes > 0 {
                    let base = format!(
                        "{} / {}",
                        format_bytes(t.ack_bytes),
                        format_bytes(t.total_bytes)
                    );
                    if speed_bps > 0.0 {
                        format!("{base}  \u{2022}  {}", format_speed(speed_bps))
                    } else {
                        base
                    }
                } else {
                    format!("{}%", t.percent)
                };
                ui.label(RichText::new(detail).size(12.0).color(p.muted_text));

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(secondary_button(p, "Cancel")).clicked() {
                        self.send_cmd(ServiceCommand::CancelTransfer { id: t.id });
                    }
                });
            });
        });
    }

    fn render_last_completed_card(&mut self, ui: &mut egui::Ui, p: Palette) {
        let Some(rec) = self.last_completed.clone() else {
            return;
        };

        let is_ok = rec.status.eq_ignore_ascii_case("finished");
        let badge_color = if is_ok { p.success } else { p.danger };
        let status_label = if is_ok {
            match rec.direction {
                TransferDirection::Inbound => "Received",
                TransferDirection::Outbound => "Sent",
            }
        } else {
            rec.status.as_str()
        };

        card_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                pill_badge(
                    ui,
                    status_label,
                    badge_color.gamma_multiply(0.16),
                    badge_color,
                );
                ui.label(
                    RichText::new(&rec.peer_name)
                        .size(13.5)
                        .strong()
                        .color(p.primary_text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Dismiss").size(12.0).color(p.muted_text),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.last_completed = None;
                    }
                });
            });

            if !rec.summary.is_empty() {
                ui.label(RichText::new(&rec.summary).size(12.5).color(p.muted_text));
            }

            let has_files = matches!(&rec.kind, TransferKind::Files(f) if !f.is_empty());
            let has_text = matches!(&rec.kind, TransferKind::Text(t) if !t.is_empty());
            if has_files || has_text {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    if let TransferKind::Files(files) = &rec.kind {
                        if let Some(first) = files.first() {
                            if ui.add(secondary_button(p, "Open")).clicked() {
                                dialogs::open_path(first);
                            }
                            if ui.add(secondary_button(p, "Show in folder")).clicked() {
                                dialogs::reveal_in_explorer(first);
                            }
                        }
                    } else if let TransferKind::Text(text) = &rec.kind {
                        if ui.add(secondary_button(p, "Copy text")).clicked() {
                            self.copy_text(text);
                        }
                    }
                });
            }
        });
    }

    fn render_hero_drop_zone(&mut self, ui: &mut egui::Ui, p: Palette, is_dragging_files: bool) {
        let has_staged = !self.staged_files.is_empty() || self.staged_text.is_some();

        let outer_fill = if is_dragging_files {
            p.accent.gamma_multiply(if p.dark { 0.14 } else { 0.08 })
        } else {
            p.card_bg
        };
        let outer_stroke = if is_dragging_files {
            Stroke::new(1.5, p.accent)
        } else {
            Stroke::new(1.0, p.border)
        };

        let frame_resp = Frame::new()
            .fill(outer_fill)
            .stroke(outer_stroke)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());

                if !has_staged {
                    ui.vertical_centered(|ui| {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(if is_dragging_files {
                                "Release to stage files"
                            } else {
                                "Drop files or folders here"
                            })
                            .size(16.0)
                            .strong()
                            .color(if is_dragging_files {
                                p.accent
                            } else {
                                p.primary_text
                            }),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(
                                "Send over Wi-Fi or Bluetooth — works even when your phone drops off Wi-Fi",
                            )
                            .size(12.0)
                            .color(p.muted_text),
                        );
                        ui.add_space(12.0);

                        ui.horizontal(|ui| {
                            let approx_row_w = 310.0_f32;
                            let pad = ((ui.available_width() - approx_row_w) * 0.5).max(0.0);
                            ui.add_space(pad);

                            if ui.add(primary_button(p, "Select files")).clicked() {
                                let files = dialogs::pick_files(
                                    self.main_hwnd,
                                    "Select files to send",
                                );
                                self.stage_incoming_files(files);
                            }

                            if ui.add(secondary_button(p, "Paste text / link")).clicked() {
                                if let Some(text) = dialogs::read_clipboard_text(self.main_hwnd) {
                                    let trimmed = text.trim().to_string();
                                    if trimmed.is_empty() {
                                        self.set_status_info("Clipboard text is empty.");
                                    } else {
                                        self.staged_text = Some(trimmed.clone());
                                        self.text_input = trimmed;
                                        self.show_text_composer = false;
                                        if !self.discovering {
                                            self.send_cmd(ServiceCommand::StartDiscovery);
                                        }
                                        self.set_status_info("Staged text from clipboard.");
                                    }
                                } else {
                                    self.set_status_info("Clipboard has no text.");
                                }
                            }

                            let toggle_label = if self.show_text_composer {
                                "Hide text"
                            } else {
                                "Type text"
                            };
                            if ui.add(secondary_button(p, toggle_label)).clicked() {
                                self.show_text_composer = !self.show_text_composer;
                            }
                        });

                        if self.show_text_composer {
                            ui.add_space(10.0);
                            self.render_text_composer_row(ui, p);
                        }

                        ui.add_space(10.0);
                    });
                } else {
                    ui.horizontal(|ui| {
                        let count_label = if !self.staged_files.is_empty() {
                            if self.staged_files.len() == 1 {
                                "1 file ready to send".to_string()
                            } else {
                                format!("{} files ready to send", self.staged_files.len())
                            }
                        } else {
                            "Text ready to send".to_string()
                        };
                        ui.label(
                            RichText::new(count_label)
                                .size(13.5)
                                .strong()
                                .color(p.primary_text),
                        );
                    });

                    ui.add_space(4.0);

                    if !self.staged_files.is_empty() {
                        let mut remove_idx: Option<usize> = None;
                        ScrollArea::vertical()
                            .id_salt("staged_files_scroll")
                            .max_height(132.0)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 6.0;
                                for (idx, path) in self.staged_files.iter().enumerate() {
                                    let name = display_file_name(&path.to_string_lossy());
                                    let size_str = std::fs::metadata(path)
                                        .map(|m| format_bytes(m.len()))
                                        .unwrap_or_else(|_| "—".to_string());
                                    Frame::new()
                                        .fill(p.card_hover)
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(10, 6))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{name}  \u{2022}  {size_str}"
                                                    ))
                                                    .size(12.5)
                                                    .color(p.primary_text),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new("\u{00D7}")
                                                                        .size(13.0)
                                                                        .color(p.muted_text),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .clicked()
                                                        {
                                                            remove_idx = Some(idx);
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                }
                            });
                        if let Some(idx) = remove_idx {
                            if idx < self.staged_files.len() {
                                self.staged_files.remove(idx);
                            }
                        }
                    }

                    if let Some(text) = &self.staged_text {
                        Frame::new()
                            .fill(p.card_hover)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label(
                                    RichText::new(text_preview(text))
                                        .size(12.5)
                                        .color(p.primary_text),
                                );
                            });
                    }

                    if self.show_text_composer {
                        ui.add_space(6.0);
                        self.render_text_composer_row(ui, p);
                    }

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(secondary_button(p, "+ Add files")).clicked() {
                            let files =
                                dialogs::pick_files(self.main_hwnd, "Select files to send");
                            self.stage_incoming_files(files);
                        }

                        if ui.add(secondary_button(p, "Edit text")).clicked() {
                            if !self.show_text_composer {
                                if let Some(existing) = &self.staged_text {
                                    self.text_input = existing.clone();
                                }
                                self.show_text_composer = true;
                            } else {
                                self.show_text_composer = false;
                            }
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(secondary_button(p, "Clear")).clicked() {
                                self.staged_files.clear();
                                self.staged_text = None;
                                self.text_input.clear();
                                self.show_text_composer = false;
                            }
                        });
                    });
                }
            });

        if !has_staged {
            let dash_rect = frame_resp.response.rect.shrink(6.0);
            let dash_color = if is_dragging_files {
                p.accent
            } else {
                p.border
            };
            paint_dashed_rounded_rect(
                ui.painter(),
                dash_rect,
                8.0,
                Stroke::new(1.25, dash_color),
                6.0,
                4.0,
            );
        }
    }

    fn render_text_composer_row(&mut self, ui: &mut egui::Ui, p: Palette) {
        ui.horizontal(|ui| {
            let input_w = (ui.available_width() - 96.0).max(120.0);
            let edit_resp = ui.add(
                TextEdit::singleline(&mut self.text_input)
                    .desired_width(input_w)
                    .hint_text("Type text or paste a URL…"),
            );
            let enter_pressed = edit_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let can_stage = !self.text_input.trim().is_empty();
            let stage_clicked = ui
                .add_enabled(can_stage, primary_button(p, "Stage text"))
                .clicked();
            if (stage_clicked || enter_pressed) && can_stage {
                let trimmed = self.text_input.trim().to_string();
                self.staged_text = Some(trimmed);
                self.show_text_composer = false;
                if !self.discovering {
                    self.send_cmd(ServiceCommand::StartDiscovery);
                }
                self.set_status_info("Staged text to send.");
            }
        });
    }

    fn render_nearby_devices_section(&mut self, ui: &mut egui::Ui, p: Palette) {
        card_frame(p).show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Nearby devices")
                        .size(14.5)
                        .strong()
                        .color(p.primary_text),
                );
                if self.discovering {
                    ui.add(Spinner::new().size(15.0).color(p.accent));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(secondary_button(p, "QR Code")).clicked() {
                        self.send_cmd(ServiceCommand::StartQrDiscovery);
                    }
                    let scan_label = if self.discovering { "Stop" } else { "Scan" };
                    if ui.add(secondary_button(p, scan_label)).clicked() {
                        if self.discovering {
                            self.qr_code = None;
                            self.send_cmd(ServiceCommand::StopDiscovery);
                        } else {
                            self.send_cmd(ServiceCommand::StartDiscovery);
                        }
                    }
                });
            });

            ui.add_space(6.0);

            if !self.peers.is_empty() {
                let peers = self.peers.clone();
                let mut selected_peer: Option<DiscoveredPeer> = None;
                let has_payload = self.has_staged_payload();

                for peer in peers {
                    let mut card_frame = Frame::new()
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 10))
                        .begin(ui);

                    let mut send_btn_clicked = false;
                    {
                        let cui = &mut card_frame.content_ui;
                        cui.set_min_width(cui.available_width());
                        cui.horizontal(|ui| {
                            paint_avatar(ui, p, &peer.name);
                            ui.add_space(4.0);

                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(&peer.name)
                                        .size(13.5)
                                        .strong()
                                        .color(p.primary_text),
                                );
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(
                                        RichText::new(common::device_type_label(
                                            peer.device_type.clone(),
                                        ))
                                        .size(11.5)
                                        .color(p.muted_text),
                                    );
                                    let (t_label, t_color) = match peer.transport {
                                        PeerTransport::Wifi => ("Wi-Fi", p.accent),
                                        PeerTransport::Bluetooth => ("Bluetooth", p.warning),
                                    };
                                    pill_badge(
                                        ui,
                                        t_label,
                                        t_color.gamma_multiply(0.15),
                                        t_color,
                                    );
                                    if peer.qr_match {
                                        pill_badge(
                                            ui,
                                            "QR",
                                            p.success.gamma_multiply(0.15),
                                            p.success,
                                        );
                                    }
                                });
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let btn = if has_payload {
                                    primary_button(p, "Send")
                                } else {
                                    secondary_button(p, "Send")
                                };
                                if ui.add(btn).clicked() {
                                    send_btn_clicked = true;
                                }
                            });
                        });
                    }

                    let card_resp = card_frame.allocate_space(ui);
                    let click_resp = ui.interact(
                        card_resp.rect,
                        ui.make_persistent_id(("peer_row_hit", &peer.id)),
                        Sense::click(),
                    );
                    if click_resp.hovered() {
                        card_frame.frame.fill = p.card_hover;
                        card_frame.frame.stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.65));
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    card_frame.paint(ui);

                    if send_btn_clicked || click_resp.clicked() {
                        selected_peer = Some(peer);
                    }
                }

                if let Some(peer) = selected_peer {
                    self.send_to_peer(peer);
                }
            } else if self.discovering {
                ui.vertical_centered(|ui| {
                    ui.add_space(14.0);
                    ui.label(
                        RichText::new(
                            "Looking for nearby devices over Wi-Fi & Bluetooth…\nOpen Quick Share \u{2192} Receive on your phone, or use QR Code.",
                        )
                        .size(12.5)
                        .color(p.muted_text),
                    );
                    ui.add_space(14.0);
                });
            } else if !self.has_staged_payload() {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!(
                            "Ready to receive as {}",
                            self.effective_device_name
                        ))
                        .size(13.5)
                        .strong()
                        .color(p.primary_text),
                    );
                    ui.label(
                        RichText::new(format!("Saving to {}", self.download_dir.display()))
                            .size(12.0)
                            .color(p.muted_text),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let approx_w = 266.0_f32;
                        let pad = ((ui.available_width() - approx_w) * 0.5).max(0.0);
                        ui.add_space(pad);
                        if ui.add(secondary_button(p, "Open downloads folder")).clicked() {
                            self.open_downloads_folder(None);
                        }
                        if ui.add(secondary_button(p, "Re-announce")).clicked() {
                            self.send_cmd(ServiceCommand::Reannounce);
                            self.set_status_info("Re-announced on local network.");
                        }
                    });
                    ui.add_space(6.0);
                });
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Scan to find nearby devices or generate a QR Code.")
                            .size(12.5)
                            .color(p.muted_text),
                    );
                    ui.add_space(8.0);
                    if ui.add(primary_button(p, "Scan for devices")).clicked() {
                        self.send_cmd(ServiceCommand::StartDiscovery);
                    }
                    ui.add_space(6.0);
                });
            }
        });
    }

    fn render_history(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();

        ui.horizontal(|ui| {
            if ui.add(secondary_button(p, "\u{2190} Back")).clicked() {
                self.page = Page::Home;
            }
            ui.label(
                RichText::new("Transfer History")
                    .size(16.0)
                    .strong()
                    .color(p.primary_text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.history.is_empty(), secondary_button(p, "Clear"))
                    .clicked()
                {
                    self.history.clear();
                }
                if ui
                    .add(secondary_button(p, "Open downloads folder"))
                    .clicked()
                {
                    self.open_downloads_folder(None);
                }
            });
        });

        ui.add_space(10.0);

        ScrollArea::vertical()
            .id_salt("history_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;

                if self.history.is_empty() {
                    card_frame(p).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            ui.add_space(24.0);
                            ui.label(
                                RichText::new("No transfers yet this session.")
                                    .size(13.5)
                                    .color(p.muted_text),
                            );
                            ui.add_space(24.0);
                        });
                    });
                    return;
                }

                let records = self.history.clone();
                let mut text_to_copy: Option<String> = None;

                for rec in records {
                    let is_ok = rec.status.eq_ignore_ascii_case("finished");
                    let status_color = if is_ok { p.success } else { p.danger };
                    let dir_label = match rec.direction {
                        TransferDirection::Inbound => "\u{2193} Received",
                        TransferDirection::Outbound => "\u{2191} Sent",
                    };

                    card_frame(p).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            pill_badge(ui, dir_label, p.accent.gamma_multiply(0.14), p.accent);
                            ui.label(
                                RichText::new(&rec.peer_name)
                                    .size(13.5)
                                    .strong()
                                    .color(p.primary_text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                pill_badge(
                                    ui,
                                    &rec.status,
                                    status_color.gamma_multiply(0.16),
                                    status_color,
                                );
                                ui.label(
                                    RichText::new(&rec.timestamp).size(11.5).color(p.muted_text),
                                );
                            });
                        });

                        if !rec.summary.is_empty() {
                            ui.label(RichText::new(&rec.summary).size(12.5).color(p.primary_text));
                        }

                        match &rec.kind {
                            TransferKind::Files(files) if !files.is_empty() => {
                                if let Some(first) = files.first() {
                                    ui.horizontal(|ui| {
                                        if ui.add(secondary_button(p, "Open")).clicked() {
                                            dialogs::open_path(first);
                                        }
                                        if ui.add(secondary_button(p, "Folder")).clicked() {
                                            dialogs::reveal_in_explorer(first);
                                        }
                                    });
                                }
                            }
                            TransferKind::Text(text) if !text.is_empty() => {
                                ui.horizontal(|ui| {
                                    if ui.add(secondary_button(p, "Copy")).clicked() {
                                        text_to_copy = Some(text.clone());
                                    }
                                });
                            }
                            _ => {}
                        }
                    });
                }

                if let Some(text) = text_to_copy {
                    self.copy_text(&text);
                }
            });
    }

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let ctx = ui.ctx().clone();

        ui.horizontal(|ui| {
            if ui.add(secondary_button(p, "\u{2190} Back")).clicked() {
                self.page = Page::Home;
            }
            ui.label(
                RichText::new("Settings")
                    .size(16.0)
                    .strong()
                    .color(p.primary_text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(primary_button(p, "Save Settings")).clicked() {
                    self.save_settings();
                }
            });
        });

        ui.add_space(10.0);

        ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                // Identity & Receiving
                card_frame(p).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    section_title(ui, p, "Identity & Receiving");

                    ui.label(RichText::new("Device name").size(12.5).color(p.muted_text));
                    ui.add(
                        TextEdit::singleline(&mut self.settings_draft.device_name)
                            .desired_width(f32::INFINITY)
                            .hint_text(rqs_lib::device_name()),
                    );

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Default visibility")
                                .size(12.5)
                                .color(p.muted_text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            egui::ComboBox::from_id_salt("settings_visibility")
                                .width(150.0)
                                .selected_text(visibility_short_label(
                                    self.settings_draft.visibility,
                                ))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.settings_draft.visibility,
                                        Visibility::Visible,
                                        "Everyone",
                                    );
                                    ui.selectable_value(
                                        &mut self.settings_draft.visibility,
                                        Visibility::Temporarily,
                                        "1 min",
                                    );
                                    ui.selectable_value(
                                        &mut self.settings_draft.visibility,
                                        Visibility::Invisible,
                                        "Hidden",
                                    );
                                });
                        });
                    });

                    ui.checkbox(
                        &mut self.settings_draft.auto_accept,
                        "Auto-accept incoming transfers",
                    );
                    ui.checkbox(
                        &mut self.settings_draft.nearby_alerts,
                        "Nearby sharing alerts when hidden",
                    );
                });

                // Storage
                card_frame(p).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    section_title(ui, p, "Storage");

                    ui.label(
                        RichText::new("Download folder")
                            .size(12.5)
                            .color(p.muted_text),
                    );
                    let default_dl = self.base_dir.join("downloads");
                    ui.add(
                        TextEdit::singleline(&mut self.settings_draft.download_path)
                            .desired_width(f32::INFINITY)
                            .hint_text(default_dl.display().to_string()),
                    );

                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        if ui.add(secondary_button(p, "Browse\u{2026}")).clicked() {
                            if let Some(folder) = dialogs::pick_folder(
                                self.main_hwnd,
                                "Select download folder for Quick Share",
                            ) {
                                self.settings_draft.download_path = folder.display().to_string();
                            }
                        }
                        if ui.add(secondary_button(p, "Open")).clicked() {
                            let path_copy = self.settings_draft.download_path.clone();
                            self.open_downloads_folder(Some(&path_copy));
                        }
                        if ui.add(secondary_button(p, "Reset")).clicked() {
                            self.settings_draft.download_path.clear();
                        }
                    });
                });

                // Windows Integration
                card_frame(p).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    section_title(ui, p, "Windows Integration");

                    ui.checkbox(
                        &mut self.settings_draft.autostart,
                        "Run automatically at Windows startup",
                    );
                    ui.checkbox(
                        &mut self.settings_draft.shell_context_menu,
                        "Explorer right-click \"Send to nearby devices\"",
                    );
                    ui.checkbox(
                        &mut self.settings_draft.start_minimized,
                        "Start minimized in the system tray",
                    );
                    ui.checkbox(
                        &mut self.settings_draft.close_to_tray,
                        "Close button hides window to tray",
                    );
                });

                // Appearance & Advanced
                card_frame(p).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    section_title(ui, p, "Appearance & Advanced");

                    let prev_theme = self.settings_draft.theme;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Theme").size(12.5).color(p.muted_text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            egui::ComboBox::from_id_salt("settings_theme")
                                .width(150.0)
                                .selected_text(theme_label(self.settings_draft.theme))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.settings_draft.theme,
                                        AppTheme::System,
                                        "System",
                                    );
                                    ui.selectable_value(
                                        &mut self.settings_draft.theme,
                                        AppTheme::Dark,
                                        "Dark",
                                    );
                                    ui.selectable_value(
                                        &mut self.settings_draft.theme,
                                        AppTheme::Light,
                                        "Light",
                                    );
                                });
                        });
                    });
                    if self.settings_draft.theme != prev_theme {
                        self.config.theme = self.settings_draft.theme;
                        self.apply_theme(&ctx, self.settings_draft.theme);
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Fixed TCP port")
                                .size(12.5)
                                .color(p.muted_text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.settings_draft.port)
                                    .desired_width(142.0)
                                    .hint_text("Random"),
                            );
                        });
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add(secondary_button(p, "Open Log File")).clicked() {
                            dialogs::open_path(&self.log_file);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(primary_button(p, "Save Settings")).clicked() {
                                self.save_settings();
                            }
                        });
                    });
                });
            });
    }

    fn render_qr_modal(&mut self, ctx: &egui::Context) {
        let Some(qr_state) = &self.qr_code else {
            return;
        };

        let p = self.palette();
        let screen_rect = ctx.content_rect();
        let mut close_modal = ctx.input(|i| i.key_pressed(Key::Escape));

        egui::Area::new(Id::unique("qr_scrim"))
            .order(Order::Middle)
            .fixed_pos(screen_rect.min)
            .default_size(screen_rect.size())
            .fade_in(false)
            .sense(Sense::click())
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen_rect.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_black_alpha(150));
                if resp.clicked() {
                    close_modal = true;
                }
            });

        egui::Area::new(Id::unique("qr_modal"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fade_in(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(22))
                    .show(ui, |ui| {
                        ui.set_max_width(290.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("Share via QR Code")
                                    .size(16.0)
                                    .strong()
                                    .color(Color32::from_rgb(0x1A, 0x1F, 0x27)),
                            );
                            ui.add_space(12.0);

                            let modules = qr_state.qr.size();
                            let quiet = 4_i32;
                            let total = modules + quiet * 2;
                            let cell = (216.0_f32 / total as f32).floor().max(3.0);
                            let side = cell * total as f32;

                            let (qr_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
                            let painter = ui.painter();
                            painter.rect_filled(qr_rect, 4.0, Color32::WHITE);

                            for y in 0..modules {
                                for x in 0..modules {
                                    if qr_state.qr.get_module(x, y) {
                                        let min = qr_rect.min
                                            + vec2(
                                                (x + quiet) as f32 * cell,
                                                (y + quiet) as f32 * cell,
                                            );
                                        let cell_rect = Rect::from_min_size(min, Vec2::splat(cell));
                                        painter.rect_filled(cell_rect, 0.0, Color32::BLACK);
                                    }
                                }
                            }

                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(
                                    "Scan with your phone's camera — works even while hidden",
                                )
                                .size(12.5)
                                .color(Color32::from_rgb(0x5F, 0x6B, 0x7A)),
                            );
                            ui.add_space(12.0);

                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Close")
                                            .size(13.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(p.accent)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(8))
                                    .min_size(vec2(110.0, 32.0)),
                                )
                                .clicked()
                            {
                                close_modal = true;
                            }
                        });
                    });
            });

        if close_modal {
            self.qr_code = None;
            self.send_cmd(ServiceCommand::StopDiscovery);
        }
    }
}

impl eframe::App for RqsApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.config.theme == AppTheme::System {
            let sys_dark = common::is_system_dark_mode();
            if sys_dark != self.is_dark {
                self.is_dark = sys_dark;
                apply_theme_to_ctx(ctx, sys_dark);
            }
        }

        if let Some(enabled) = self.ui_handle.take_auto_accept_update() {
            self.config.auto_accept = enabled;
            self.settings_draft.auto_accept = enabled;
            self.save_config_quiet("auto_accept");
        }

        let events = self.ui_handle.drain_events();
        for ev in events {
            self.handle_ui_event(ctx, ev);
        }

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.stage_incoming_files(dropped);
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            if self.config.close_to_tray && !self.quitting {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                self.qr_code = None;
                if self.discovering {
                    self.send_cmd(ServiceCommand::StopDiscovery);
                }
            } else {
                self.send_cmd(ServiceCommand::Shutdown);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let p = self.palette();
        let ctx = ui.ctx().clone();

        egui::Panel::top("rqs_header")
            .show_separator_line(true)
            .frame(
                Frame::new()
                    .fill(p.card_bg)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                self.render_header(ui);
            });

        if self.status.is_some() {
            egui::Panel::bottom("rqs_status")
                .show_separator_line(true)
                .frame(
                    Frame::new()
                        .fill(p.card_bg)
                        .inner_margin(Margin::symmetric(16, 6)),
                )
                .show(ui, |ui| {
                    self.render_status_strip(ui);
                });
        }

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(p.window_bg)
                    .inner_margin(Margin::same(16)),
            )
            .show(ui, |ui| match self.page {
                Page::Home => self.render_home(ui),
                Page::History => self.render_history(ui),
                Page::Settings => self.render_settings(ui),
            });

        self.render_qr_modal(&ctx);
    }

    fn clear_color(&self, _visuals: &Visuals) -> [f32; 4] {
        self.palette().window_bg.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.send_cmd(ServiceCommand::Shutdown);
        self.helper.take();
    }
}

fn decode_embedded_logo() -> Result<(Vec<u8>, u32, u32)> {
    let bytes = include_bytes!("../../assets/logo.png");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().context("reading logo PNG info")?;
    let buf_size = reader
        .output_buffer_size()
        .context("logo PNG buffer size overflow")?;
    let mut buf = vec![0; buf_size];
    let info = reader.next_frame(&mut buf).context("decoding logo PNG")?;
    let rgba = buf[..info.buffer_size()].to_vec();
    Ok((rgba, info.width, info.height))
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
            prop.insert(0, "segoe_ui".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

fn resolve_is_dark(theme: AppTheme) -> bool {
    match theme {
        AppTheme::System => common::is_system_dark_mode(),
        AppTheme::Dark => true,
        AppTheme::Light => false,
    }
}

fn build_visuals(p: Palette) -> Visuals {
    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    v.dark_mode = p.dark;
    v.panel_fill = p.window_bg;
    v.window_fill = p.card_bg;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = if p.dark {
        Color32::from_rgb(0x14, 0x17, 0x1B)
    } else {
        Color32::from_rgb(0xF8, 0xFA, 0xFD)
    };
    v.faint_bg_color = p.card_hover;
    v.override_text_color = Some(p.primary_text);
    v.weak_text_color = Some(p.muted_text);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.danger;
    v.selection.bg_fill = p.accent.gamma_multiply(0.28);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);

    v.widgets.noninteractive.bg_fill = p.card_bg;
    v.widgets.noninteractive.weak_bg_fill = p.card_bg;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.primary_text);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    v.widgets.inactive.weak_bg_fill = p.card_hover;
    v.widgets.inactive.bg_fill = p.border;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.primary_text);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);

    v.widgets.hovered.weak_bg_fill = if p.dark {
        Color32::from_rgb(0x2C, 0x34, 0x40)
    } else {
        Color32::from_rgb(0xE3, 0xEA, 0xF5)
    };
    v.widgets.hovered.bg_fill = p.accent_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, p.primary_text);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);

    v.widgets.active.weak_bg_fill = p.accent;
    v.widgets.active.bg_fill = p.accent;
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    v.widgets.active.corner_radius = CornerRadius::same(8);

    v.widgets.open.weak_bg_fill = p.card_hover;
    v.widgets.open.bg_fill = p.card_hover;
    v.widgets.open.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.open.fg_stroke = Stroke::new(1.0, p.primary_text);
    v.widgets.open.corner_radius = CornerRadius::same(8);

    v
}

fn configure_visuals(ctx: &egui::Context) {
    ctx.set_visuals_of(Theme::Dark, build_visuals(Palette::DARK));
    ctx.set_visuals_of(Theme::Light, build_visuals(Palette::LIGHT));
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.interact_size = vec2(32.0, 30.0);
        style.spacing.window_margin = Margin::same(16);
        style
            .text_styles
            .insert(TextStyle::Body, egui::FontId::proportional(13.5));
        style
            .text_styles
            .insert(TextStyle::Button, egui::FontId::proportional(13.0));
    });
}

fn apply_theme_to_ctx(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(if dark {
        SystemTheme::Dark
    } else {
        SystemTheme::Light
    }));
}

fn card_frame(p: Palette) -> Frame {
    Frame::new()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
}

fn primary_button(p: Palette, label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
        .fill(p.accent)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(vec2(0.0, 30.0))
}

fn secondary_button(p: Palette, label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label).color(p.primary_text))
        .fill(p.card_hover)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .min_size(vec2(0.0, 30.0))
}

fn nav_pill_button(p: Palette, label: &str, active: bool) -> egui::Button<'static> {
    if active {
        egui::Button::new(RichText::new(label).size(12.5).color(p.accent).strong())
            .fill(p.accent.gamma_multiply(if p.dark { 0.18 } else { 0.12 }))
            .stroke(Stroke::new(1.0, p.accent))
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(0.0, 28.0))
    } else {
        egui::Button::new(RichText::new(label).size(12.5).color(p.primary_text))
            .fill(p.card_hover)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(0.0, 28.0))
    }
}

fn pill_badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(fg).strong());
        });
}

fn pin_badge(ui: &mut egui::Ui, p: Palette, pin: &str) {
    Frame::new()
        .fill(p.accent.gamma_multiply(if p.dark { 0.22 } else { 0.14 }))
        .stroke(Stroke::new(1.0, p.accent))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("PIN {pin}"))
                    .size(14.0)
                    .strong()
                    .monospace()
                    .color(p.accent),
            );
        });
}

fn section_title(ui: &mut egui::Ui, p: Palette, title: &str) {
    ui.label(
        RichText::new(title)
            .size(14.0)
            .strong()
            .color(p.primary_text),
    );
    ui.add_space(2.0);
}

fn paint_avatar(ui: &mut egui::Ui, p: Palette, name: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
    let initial = name
        .chars()
        .find(|c| !c.is_whitespace())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "D".to_string());
    ui.painter()
        .circle_filled(rect.center(), 18.0, p.accent.gamma_multiply(0.18));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial,
        egui::FontId::proportional(15.0),
        p.accent,
    );
}

fn paint_dashed_rounded_rect(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let mut pts = Vec::with_capacity(48);
    let steps = 5usize;

    let corners = [
        (
            pos2(rect.max.x - r, rect.min.y + r),
            -std::f32::consts::FRAC_PI_2,
            0.0_f32,
        ),
        (
            pos2(rect.max.x - r, rect.max.y - r),
            0.0_f32,
            std::f32::consts::FRAC_PI_2,
        ),
        (
            pos2(rect.min.x + r, rect.max.y - r),
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            pos2(rect.min.x + r, rect.min.y + r),
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ),
    ];

    for (center, start_a, end_a) in corners {
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let a = start_a + (end_a - start_a) * t;
            pts.push(pos2(center.x + r * a.cos(), center.y + r * a.sin()));
        }
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }

    let shapes = Shape::dashed_line(&pts, stroke, dash, gap);
    painter.extend(shapes);
}

fn visibility_short_label(vis: Visibility) -> &'static str {
    match vis {
        Visibility::Visible => "Everyone",
        Visibility::Temporarily => "1 min",
        Visibility::Invisible => "Hidden",
    }
}

fn theme_label(theme: AppTheme) -> &'static str {
    match theme {
        AppTheme::System => "System",
        AppTheme::Dark => "Dark",
        AppTheme::Light => "Light",
    }
}
