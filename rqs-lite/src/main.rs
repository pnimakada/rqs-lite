#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod config;
mod notify;
mod tray;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(target_os = "windows")]
use std::sync::Mutex;

use anyhow::Result;
use rqs_lib::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use rqs_lib::{State, RQS};
use tokio::sync::{broadcast, watch};

use crate::config::{config_path, portable_base_dir, AppConfig};

const TEXT_PREVIEW_CHARS: usize = 120;

fn summarize_request(msg: &ChannelMessage) -> String {
    let Some(meta) = msg.meta.as_ref() else {
        return String::new();
    };
    if let Some(files) = meta.files.as_ref() {
        if files.len() == 1 {
            return files[0].clone();
        }
        if !files.is_empty() {
            return format!("{} files", files.len());
        }
    }
    if let Some(desc) = meta.text_description.as_ref() {
        return desc.clone();
    }
    String::new()
}

fn summarize_completion(msg: &ChannelMessage) -> String {
    let Some(meta) = msg.meta.as_ref() else {
        return "Transfer finished".to_string();
    };
    if let Some(files) = meta.files.as_ref() {
        if files.len() == 1 {
            return files[0].clone();
        }
        if !files.is_empty() {
            return format!("{} files saved", files.len());
        }
    }
    if let Some(text) = meta.text_payload.as_ref() {
        let preview: String = text.chars().take(TEXT_PREVIEW_CHARS).collect();
        return if text.chars().count() > TEXT_PREVIEW_CHARS {
            format!("{preview}...")
        } else {
            preview
        };
    }
    "Transfer finished".to_string()
}

fn sender_name(msg: &ChannelMessage) -> String {
    msg.meta
        .as_ref()
        .and_then(|meta| meta.source.as_ref())
        .map(|src| src.name.clone())
        .unwrap_or_else(|| "Unknown device".to_string())
}

async fn run_event_loop(
    message_sender: broadcast::Sender<ChannelMessage>,
    auto_accept: Arc<AtomicBool>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut receiver = message_sender.subscribe();
    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            event = receiver.recv() => {
                let msg = match event {
                    Ok(m) => m,
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        log::warn!("Skipped {skipped} RQS messages");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };

                if msg.direction != ChannelDirection::LibToFront {
                    continue;
                }

                match msg.state {
                    Some(State::WaitingForUserConsent) => {
                        let name = sender_name(&msg);
                        let summary = summarize_request(&msg);
                        if auto_accept.load(Ordering::Relaxed) {
                            log::info!("Auto-accepting transfer {} from {name}", msg.id);
                            if let Err(e) = message_sender.send(ChannelMessage {
                                id: msg.id,
                                direction: ChannelDirection::FrontToLib,
                                action: Some(ChannelAction::AcceptTransfer),
                                ..Default::default()
                            }) {
                                log::warn!("Could not auto-accept transfer: {e}");
                            }
                        } else {
                            notify::show_transfer_request(
                                msg.id,
                                &name,
                                &summary,
                                message_sender.clone(),
                            );
                        }
                    }
                    Some(State::Finished) if msg.rtype == Some(TransferType::Inbound) => {
                        let name = sender_name(&msg);
                        let detail = summarize_completion(&msg);
                        notify::show_transfer_complete(&name, &detail);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn main() -> Result<()> {
    if std::env::var("RUST_LOG").is_err() {
        std::env::set_var("RUST_LOG", "info,mdns_sd=error");
    }
    tracing_subscriber::fmt::init();

    let base_dir = portable_base_dir()?;
    let cfg_path = config_path(&base_dir);
    let cfg = AppConfig::load(&cfg_path);
    let download_dir = cfg.resolved_download_dir(&base_dir);
    std::fs::create_dir_all(&download_dir)?;

    let auto_accept = Arc::new(AtomicBool::new(cfg.auto_accept));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let mut rqs = RQS::new(cfg.visibility(), cfg.port, Some(download_dir.clone()));
    if let Some(name) = cfg.device_name.clone() {
        rqs.set_device_name(Some(name));
    }

    let message_sender = rqs.message_sender.clone();
    #[cfg(target_os = "windows")]
    let visibility_sender = rqs.visibility_sender.clone();
    let auto_accept_for_loop = Arc::clone(&auto_accept);

    let service_handle = rt.spawn(async move {
        if let Err(e) = rqs.run().await {
            log::error!("RQS failed to start: {e}");
            return;
        }
        log::info!("rqs-lite running (downloads: {})", download_dir.display());

        run_event_loop(message_sender, auto_accept_for_loop, shutdown_rx).await;

        log::info!("Stopping RQS service");
        rqs.stop().await;
    });

    #[cfg(target_os = "windows")]
    {
        let cfg_shared = Arc::new(Mutex::new(cfg));
        let download_dir_for_tray = cfg_shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resolved_download_dir(&base_dir);
        if let Err(e) = tray::run_tray_loop(
            cfg_shared,
            cfg_path,
            download_dir_for_tray,
            visibility_sender,
            auto_accept,
            shutdown_tx,
        ) {
            log::error!("Tray loop exited with error: {e}");
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        rt.block_on(async move {
            let _ctrl_c = tokio::signal::ctrl_c().await;
            if let Err(e) = shutdown_tx.send(true) {
                log::debug!("Shutdown receiver already dropped: {e}");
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
