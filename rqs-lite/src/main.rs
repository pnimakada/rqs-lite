#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod config;
mod notify;
mod state;
#[cfg(target_os = "windows")]
mod win32;

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use rqs_lib::channel::{
    subscribe_progress, ChannelAction, ChannelDirection, ChannelMessage, ProgressGate, TransferType,
};
use rqs_lib::{State, Visibility, RQS};
use tokio::sync::{broadcast, mpsc};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

use crate::config::{config_path, log_path, portable_base_dir, AppConfig};
#[cfg(target_os = "windows")]
use crate::state::UiSnapshot;
use crate::state::{
    active_transfer_from_message, sender_name, summarize_completion, summarize_request,
    transfer_record_from_message, PendingRequest, ServiceCommand, UiEvent,
};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
struct SharedLogFile(Arc<Mutex<std::fs::File>>);

struct LogWriterGuard(Arc<Mutex<std::fs::File>>);

impl<'a> MakeWriter<'a> for SharedLogFile {
    type Writer = LogWriterGuard;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriterGuard(Arc::clone(&self.0))
    }
}

impl Write for LogWriterGuard {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut file = self.0.lock().unwrap_or_else(|e| e.into_inner());
        file.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut file = self.0.lock().unwrap_or_else(|e| e.into_inner());
        file.flush()
    }
}

fn init_logging(log_file: &Path, custom_level: Option<&str>) {
    // Rotate oversized logs on startup so the portable folder never bloats.
    if let Ok(meta) = std::fs::metadata(log_file) {
        if meta.len() > MAX_LOG_BYTES {
            let backup = log_file.with_extension("log.old");
            if let Err(e) = std::fs::rename(log_file, &backup) {
                eprintln!("Could not rotate log file: {e}");
            }
        }
    }

    let filter = custom_level
        .filter(|s| !s.trim().is_empty())
        .map(EnvFilter::new)
        .unwrap_or_else(|| {
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,mdns_sd=error"))
        });

    match OpenOptions::new().create(true).append(true).open(log_file) {
        Ok(file) => {
            let writer = SharedLogFile(Arc::new(Mutex::new(file)));
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(writer)
                .init();
        }
        Err(_) => {
            tracing_subscriber::fmt().with_env_filter(filter).init();
        }
    }
}

fn emit_ui(
    #[cfg(target_os = "windows")] ui_tx: &Arc<Mutex<Option<win32::UiHandle>>>,
    #[cfg(not(target_os = "windows"))] _ui_tx: &(),
    event: UiEvent,
) {
    #[cfg(target_os = "windows")]
    if let Some(handle) = ui_tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        handle.post(event);
    }
    #[cfg(not(target_os = "windows"))]
    if let UiEvent::ToastComplete {
        sender_name,
        detail,
    } = event
    {
        notify::show_transfer_complete(&sender_name, &detail);
    }
}

async fn run_service_loop(
    rqs: &mut RQS,
    mut event_rx: broadcast::Receiver<ChannelMessage>,
    message_sender: broadcast::Sender<ChannelMessage>,
    mut cmd_rx: mpsc::UnboundedReceiver<ServiceCommand>,
    auto_accept: Arc<AtomicBool>,
    download_dir: Arc<Mutex<std::path::PathBuf>>,
    #[cfg(target_os = "windows")] ui_tx: Arc<Mutex<Option<win32::UiHandle>>>,
    #[cfg(not(target_os = "windows"))] ui_tx: (),
) {
    let mut progress_rx = subscribe_progress();
    let mut gate = ProgressGate::default();

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    break;
                };
                match cmd {
                    ServiceCommand::SetVisibility(vis) => {
                        log::info!("Visibility changed to {vis:?}");
                        rqs.change_visibility(vis);
                        emit_ui(&ui_tx, UiEvent::VisibilityChanged(vis));
                    }
                    ServiceCommand::SetDeviceName(name) => {
                        log::info!("Device name updated to {name:?}");
                        rqs.set_device_name(name);
                    }
                    ServiceCommand::SetDownloadPath(path) => {
                        if let Err(e) = std::fs::create_dir_all(&path) {
                            log::warn!("Could not create download directory {}: {e}", path.display());
                        }
                        *download_dir.lock().unwrap_or_else(|e| e.into_inner()) = path.clone();
                        rqs.set_download_path(Some(path));
                    }
                    ServiceCommand::SetAutoAccept(enabled) => {
                        log::info!("Auto-accept set to {enabled}");
                        auto_accept.store(enabled, Ordering::Relaxed);
                    }
                    ServiceCommand::Reannounce => {
                        log::info!("Re-announcing on local network");
                        rqs.reannounce();
                    }
                    ServiceCommand::RespondTransfer { id, action } => {
                        log::info!("Responding to transfer {id}: {action:?}");
                        if let Err(e) = message_sender.send(ChannelMessage {
                            id: id.clone(),
                            direction: ChannelDirection::FrontToLib,
                            action: Some(action),
                            ..Default::default()
                        }) {
                            log::warn!("Failed to send response for {id}: {e}");
                        }
                    }
                    ServiceCommand::CancelTransfer { id } => {
                        log::info!("Cancelling transfer {id}");
                        if let Err(e) = message_sender.send(ChannelMessage {
                            id: id.clone(),
                            direction: ChannelDirection::FrontToLib,
                            action: Some(ChannelAction::CancelTransfer),
                            ..Default::default()
                        }) {
                            log::warn!("Failed to send cancel for {id}: {e}");
                        }
                    }
                    ServiceCommand::Shutdown => {
                        log::info!("Shutdown requested");
                        break;
                    }
                }
            }
            changed = progress_rx.changed() => {
                if changed.is_err() {
                    continue;
                }
                let fresh = gate.fresh(&progress_rx.borrow_and_update());
                for msg in fresh {
                    if let Some(active) = active_transfer_from_message(&msg) {
                        emit_ui(&ui_tx, UiEvent::TransferProgress(Some(active)));
                    }
                }
            }
            event = event_rx.recv() => {
                let msg = match event {
                    Ok(m) => m,
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        log::warn!("Skipped {skipped} RQS channel messages");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };

                if msg.direction != ChannelDirection::LibToFront {
                    continue;
                }

                gate.saw_state(&msg);

                match msg.state {
                    Some(State::WaitingForUserConsent) => {
                        let name = sender_name(&msg);
                        let summary = summarize_request(&msg);
                        let pin_code = msg.meta.as_ref().and_then(|m| m.pin_code.clone());
                        if auto_accept.load(Ordering::Relaxed) {
                            log::info!("Auto-accepting transfer {} from {name} ({summary})", msg.id);
                            if let Err(e) = message_sender.send(ChannelMessage {
                                id: msg.id,
                                direction: ChannelDirection::FrontToLib,
                                action: Some(ChannelAction::AcceptTransfer),
                                ..Default::default()
                            }) {
                                log::warn!("Could not auto-accept transfer: {e}");
                            }
                        } else {
                            log::info!("Requesting user consent for {} from {name} ({summary})", msg.id);
                            emit_ui(
                                &ui_tx,
                                UiEvent::RequestConsent(PendingRequest {
                                    id: msg.id,
                                    sender_name: name,
                                    summary,
                                    pin_code,
                                }),
                            );
                        }
                    }
                    Some(State::ReceivingFiles) | Some(State::SendingFiles) => {
                        emit_ui(&ui_tx, UiEvent::DismissConsent { id: msg.id.clone() });
                        if let Some(active) = active_transfer_from_message(&msg) {
                            emit_ui(&ui_tx, UiEvent::TransferProgress(Some(active)));
                        }
                    }
                    Some(State::Finished) => {
                        emit_ui(&ui_tx, UiEvent::DismissConsent { id: msg.id.clone() });
                        emit_ui(&ui_tx, UiEvent::TransferProgress(None));
                        let dir = download_dir.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        let record = transfer_record_from_message(&msg, &dir, "Finished");
                        let name = record.sender_name.clone();
                        let detail = summarize_completion(&msg);
                        emit_ui(&ui_tx, UiEvent::TransferFinished(record));
                        if msg.rtype == Some(TransferType::Inbound) {
                            log::info!("Inbound transfer {} finished from {name}: {detail}", msg.id);
                            #[cfg(target_os = "windows")]
                            notify::show_transfer_complete(&name, &detail);
                            #[cfg(not(target_os = "windows"))]
                            emit_ui(
                                &ui_tx,
                                UiEvent::ToastComplete {
                                    sender_name: name,
                                    detail,
                                },
                            );
                        }
                    }
                    Some(State::Rejected) | Some(State::Cancelled) | Some(State::Disconnected) => {
                        let status = match msg.state {
                            Some(State::Rejected) => "Declined",
                            Some(State::Cancelled) => "Cancelled",
                            _ => "Disconnected",
                        };
                        emit_ui(&ui_tx, UiEvent::DismissConsent { id: msg.id.clone() });
                        emit_ui(&ui_tx, UiEvent::TransferProgress(None));
                        let dir = download_dir.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        let record = transfer_record_from_message(&msg, &dir, status);
                        log::info!("Transfer {} ended with status {status}", msg.id);
                        emit_ui(&ui_tx, UiEvent::TransferFinished(record));
                    }
                    _ => {}
                }
            }
        }
    }
}

fn main() -> Result<()> {
    // Enforce a single running instance on Windows so double-clicking the exe
    // focuses the existing window instead of advertising duplicate devices.
    #[cfg(target_os = "windows")]
    let _instance_guard = match win32::SingleInstanceGuard::acquire() {
        Some(guard) => guard,
        None => return Ok(()),
    };

    let base_dir = portable_base_dir()?;
    let cfg_path = config_path(&base_dir);
    let log_file = log_path(&base_dir);
    let mut cfg = AppConfig::load(&cfg_path);
    init_logging(&log_file, cfg.log_level.as_deref());

    let startup_vis = cfg.startup_visibility();
    if startup_vis != cfg.visibility {
        cfg.visibility = Visibility::Invisible;
    }
    let download_dir = cfg.resolved_download_dir(&base_dir);
    if let Err(e) = std::fs::create_dir_all(&download_dir) {
        log::warn!(
            "Could not create downloads folder {}: {e}",
            download_dir.display()
        );
    }

    log::info!(
        "Starting rqs-lite v{} (base: {}, downloads: {}, visibility: {startup_vis:?}, auto_accept: {})",
        env!("CARGO_PKG_VERSION"),
        base_dir.display(),
        download_dir.display(),
        cfg.auto_accept
    );

    let auto_accept = Arc::new(AtomicBool::new(cfg.auto_accept));
    let download_dir_shared = Arc::new(Mutex::new(download_dir.clone()));
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<ServiceCommand>();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let mut rqs = RQS::new(startup_vis, cfg.port, Some(download_dir.clone()));
    if let Some(name) = cfg.device_name.clone() {
        rqs.set_device_name(Some(name));
    }

    let message_sender = rqs.message_sender.clone();
    // Subscribe BEFORE `rqs.run()` so no early transfer event can be missed.
    let event_rx = message_sender.subscribe();

    #[cfg(target_os = "windows")]
    let ui_tx: Arc<Mutex<Option<win32::UiHandle>>> = Arc::new(Mutex::new(None));
    #[cfg(target_os = "windows")]
    let ui_tx_for_loop = Arc::clone(&ui_tx);
    #[cfg(not(target_os = "windows"))]
    let ui_tx_for_loop = ();

    let auto_accept_for_loop = Arc::clone(&auto_accept);
    let download_dir_for_loop = Arc::clone(&download_dir_shared);

    let service_handle = rt.spawn(async move {
        if let Err(e) = rqs.run().await {
            log::error!("RQS failed to start: {e}");
            return;
        }
        log::info!("RQS service started successfully");

        run_service_loop(
            &mut rqs,
            event_rx,
            message_sender,
            cmd_rx,
            auto_accept_for_loop,
            download_dir_for_loop,
            ui_tx_for_loop,
        )
        .await;

        log::info!("Stopping RQS service");
        rqs.stop().await;
    });

    #[cfg(target_os = "windows")]
    {
        let snapshot = UiSnapshot {
            effective_device_name: cfg.effective_device_name(),
            config: cfg,
            download_dir,
            log_file,
            active_transfer: None,
            history: Vec::new(),
        };
        let ui_tx_setter = Arc::clone(&ui_tx);
        if let Err(e) = win32::run_ui_loop(snapshot, base_dir, cfg_path, cmd_tx.clone(), move |h| {
            *ui_tx_setter.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
        }) {
            log::error!("UI loop exited with error: {e}");
        }
        if let Err(e) = cmd_tx.send(ServiceCommand::Shutdown) {
            log::debug!("Service loop already stopped: {e}");
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        rt.block_on(async move {
            let _ctrl_c = tokio::signal::ctrl_c().await;
            if let Err(e) = cmd_tx.send(ServiceCommand::Shutdown) {
                log::debug!("Service loop already stopped: {e}");
            }
        });
    }

    rt.block_on(async move {
        if let Err(e) = service_handle.await {
            log::error!("Service task panicked: {e}");
        }
    });

    Ok(())
}
