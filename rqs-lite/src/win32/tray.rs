use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rqs_lib::Visibility;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::common::WM_APP_TRAY_EVENT;

#[derive(Debug, Clone)]
pub enum TrayAction {
    OpenWindow,
    SendFiles,
    SetVisibility(Visibility),
    ToggleAutoAccept,
    OpenDownloads,
    OpenLog,
    Quit,
}

pub struct TrayController {
    _icon: TrayIcon,
    vis_visible: CheckMenuItem,
    vis_temp: CheckMenuItem,
    vis_hidden: CheckMenuItem,
    auto_accept: CheckMenuItem,
    queue: Arc<Mutex<VecDeque<TrayAction>>>,
}

fn load_tray_icon() -> Result<tray_icon::Icon> {
    let bytes = include_bytes!("../../assets/icon.png");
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

impl TrayController {
    pub fn new(
        hwnd: HWND,
        initial_visibility: Visibility,
        initial_auto_accept: bool,
    ) -> Result<Self> {
        let open_item = MenuItem::with_id("open", "Open rqs-lite", true, None);
        let send_files_item = MenuItem::with_id("send_files", "Send Files...", true, None);
        let vis_visible = CheckMenuItem::with_id(
            "vis_visible",
            "Always visible",
            true,
            initial_visibility == Visibility::Visible,
            None,
        );
        let vis_temp = CheckMenuItem::with_id(
            "vis_temp",
            "Temporarily visible",
            true,
            initial_visibility == Visibility::Temporarily,
            None,
        );
        let vis_hidden = CheckMenuItem::with_id(
            "vis_hidden",
            "Hidden",
            true,
            initial_visibility == Visibility::Invisible,
            None,
        );
        let visibility_menu = Submenu::with_id("visibility", "Visibility", true);
        visibility_menu.append(&vis_visible)?;
        visibility_menu.append(&vis_temp)?;
        visibility_menu.append(&vis_hidden)?;

        let auto_accept = CheckMenuItem::with_id(
            "auto_accept",
            "Auto-accept transfers",
            true,
            initial_auto_accept,
            None,
        );
        let open_downloads =
            MenuItem::with_id("open_downloads", "Open downloads folder", true, None);
        let open_log = MenuItem::with_id("open_log", "Open log file", true, None);
        let quit_item = MenuItem::with_id("quit", "Quit", true, None);

        let menu = Menu::new();
        menu.append(&open_item)?;
        menu.append(&send_files_item)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&visibility_menu)?;
        menu.append(&auto_accept)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&open_downloads)?;
        menu.append(&open_log)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&quit_item)?;

        let icon = load_tray_icon()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .with_tooltip("rqs-lite")
            .with_icon(icon)
            .build()
            .context("building system tray icon")?;

        let queue: Arc<Mutex<VecDeque<TrayAction>>> = Arc::new(Mutex::new(VecDeque::new()));
        let hwnd_raw = hwnd.0 as isize;

        let menu_queue = Arc::clone(&queue);
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let action = match event.id.0.as_str() {
                "open" => Some(TrayAction::OpenWindow),
                "send_files" => Some(TrayAction::SendFiles),
                "vis_visible" => Some(TrayAction::SetVisibility(Visibility::Visible)),
                "vis_temp" => Some(TrayAction::SetVisibility(Visibility::Temporarily)),
                "vis_hidden" => Some(TrayAction::SetVisibility(Visibility::Invisible)),
                "auto_accept" => Some(TrayAction::ToggleAutoAccept),
                "open_downloads" => Some(TrayAction::OpenDownloads),
                "open_log" => Some(TrayAction::OpenLog),
                "quit" => Some(TrayAction::Quit),
                _ => None,
            };
            if let Some(action) = action {
                menu_queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_back(action);
                let target = HWND(hwnd_raw as *mut core::ffi::c_void);
                if let Err(e) =
                    unsafe { PostMessageW(Some(target), WM_APP_TRAY_EVENT, WPARAM(0), LPARAM(0)) }
                {
                    log::debug!("PostMessageW(WM_APP_TRAY_EVENT) failed: {e}");
                }
            }
        }));

        let click_queue = Arc::clone(&queue);
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let open = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if open {
                click_queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_back(TrayAction::OpenWindow);
                let target = HWND(hwnd_raw as *mut core::ffi::c_void);
                if let Err(e) =
                    unsafe { PostMessageW(Some(target), WM_APP_TRAY_EVENT, WPARAM(0), LPARAM(0)) }
                {
                    log::debug!("PostMessageW(WM_APP_TRAY_EVENT) failed: {e}");
                }
            }
        }));

        Ok(Self {
            _icon: tray,
            vis_visible,
            vis_temp,
            vis_hidden,
            auto_accept,
            queue,
        })
    }

    pub fn set_visibility(&self, vis: Visibility) {
        self.vis_visible.set_checked(vis == Visibility::Visible);
        self.vis_temp.set_checked(vis == Visibility::Temporarily);
        self.vis_hidden.set_checked(vis == Visibility::Invisible);
    }

    pub fn set_auto_accept(&self, enabled: bool) {
        self.auto_accept.set_checked(enabled);
    }

    pub fn is_auto_accept_checked(&self) -> bool {
        self.auto_accept.is_checked()
    }

    pub fn drain_actions(&self) -> Vec<TrayAction> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        MenuEvent::set_event_handler::<fn(MenuEvent)>(None);
        TrayIconEvent::set_event_handler::<fn(TrayIconEvent)>(None);
    }
}
