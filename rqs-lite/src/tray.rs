#[cfg(target_os = "windows")]
use std::path::PathBuf;
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "windows")]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "windows")]
use anyhow::{Context, Result};
#[cfg(target_os = "windows")]
use rqs_lib::Visibility;
#[cfg(target_os = "windows")]
use tokio::sync::watch;

#[cfg(target_os = "windows")]
use crate::config::AppConfig;

/// Decode the embedded 32x32 PNG into RGBA bytes for the system tray icon.
#[cfg(target_os = "windows")]
fn load_tray_icon() -> Result<tray_icon::Icon> {
    let bytes = include_bytes!("../../app/main/src-tauri/icons/32x32.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().context("reading tray icon PNG info")?;
    let buf_size = reader
        .output_buffer_size()
        .context("tray icon PNG buffer size overflow")?;
    let mut buf = vec![0; buf_size];
    let info = reader
        .next_frame(&mut buf)
        .context("decoding tray icon PNG frame")?;
    let rgba = buf[..info.buffer_size()].to_vec();
    tray_icon::Icon::from_rgba(rgba, info.width, info.height).context("creating tray icon")
}

#[cfg(target_os = "windows")]
fn open_downloads_folder(path: &PathBuf) {
    if let Err(e) = std::fs::create_dir_all(path) {
        log::warn!("Could not create downloads folder {}: {e}", path.display());
    }
    if let Err(e) = std::process::Command::new("explorer.exe").arg(path).spawn() {
        log::error!("Could not open downloads folder {}: {e}", path.display());
    }
}

/// Run the Windows message loop that powers the system tray icon and handles
/// right-click menu actions until the user chooses Quit.
#[cfg(target_os = "windows")]
pub fn run_tray_loop(
    config: Arc<Mutex<AppConfig>>,
    config_file: PathBuf,
    download_dir: PathBuf,
    visibility_sender: Arc<Mutex<watch::Sender<Visibility>>>,
    auto_accept: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
) -> Result<()> {
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::TrayIconBuilder;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, TranslateMessage, MSG,
    };

    let (initial_visible, initial_auto_accept) = {
        let cfg = config.lock().unwrap_or_else(|e| e.into_inner());
        (cfg.visible, cfg.auto_accept)
    };

    let header = MenuItem::with_id("header", "RQuickShare Lite", false, None);
    let visibility_item = CheckMenuItem::with_id(
        "toggle_visibility",
        "Visible to everyone",
        true,
        initial_visible,
        None,
    );
    let auto_accept_item = CheckMenuItem::with_id(
        "toggle_auto_accept",
        "Auto-accept transfers",
        true,
        initial_auto_accept,
        None,
    );
    let open_folder_item = MenuItem::with_id("open_downloads", "Open downloads folder", true, None);
    let quit_item = MenuItem::with_id("quit", "Quit", true, None);

    let menu = Menu::new();
    menu.append(&header)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&visibility_item)?;
    menu.append(&auto_accept_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&open_folder_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&quit_item)?;

    let icon = load_tray_icon()?;
    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("RQuickShare Lite")
        .with_icon(icon)
        .build()
        .context("building system tray icon")?;

    let menu_rx = MenuEvent::receiver();
    let mut msg = MSG::default();

    // Standard Win32 message loop: `GetMessageW` blocks efficiently with zero
    // CPU usage until a tray or menu event arrives.
    loop {
        while let Ok(event) = menu_rx.try_recv() {
            match event.id.0.as_str() {
                "toggle_visibility" => {
                    let visible = visibility_item.is_checked();
                    let next_vis = if visible {
                        Visibility::Visible
                    } else {
                        Visibility::Invisible
                    };
                    if let Ok(sender) = visibility_sender.lock() {
                        sender.send_modify(|s| *s = next_vis);
                    }
                    let mut cfg = config.lock().unwrap_or_else(|e| e.into_inner());
                    cfg.visible = visible;
                    if let Err(e) = cfg.save(&config_file) {
                        log::warn!("Could not save visibility to config.json: {e}");
                    }
                }
                "toggle_auto_accept" => {
                    let enabled = auto_accept_item.is_checked();
                    auto_accept.store(enabled, Ordering::Relaxed);
                    let mut cfg = config.lock().unwrap_or_else(|e| e.into_inner());
                    cfg.auto_accept = enabled;
                    if let Err(e) = cfg.save(&config_file) {
                        log::warn!("Could not save auto_accept to config.json: {e}");
                    }
                }
                "open_downloads" => {
                    open_downloads_folder(&download_dir);
                }
                "quit" => {
                    if let Err(e) = shutdown_tx.send(true) {
                        log::debug!("Shutdown signal receiver already dropped: {e}");
                    }
                    return Ok(());
                }
                _ => {}
            }
        }

        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if !ret.as_bool() {
            break;
        }
        unsafe {
            let _translated = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    if let Err(e) = shutdown_tx.send(true) {
        log::debug!("Shutdown signal receiver already dropped: {e}");
    }
    Ok(())
}
