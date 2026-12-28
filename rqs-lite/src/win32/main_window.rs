use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rqs_lib::Visibility;
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM,
    LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetSysColor, GetSysColorBrush, SetBkMode, SetTextColor, UpdateWindow,
    COLOR_GRAYTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, HDC, HFONT, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, BST_UNCHECKED, ICC_LISTVIEW_CLASSES, ICC_PROGRESS_CLASS,
    ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, LVCFMT_LEFT, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH,
    LVCOLUMNW, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMTEXTW, LVNI_SELECTED,
    LVN_ITEMCHANGED, LVS_EX_FULLROWSELECT, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL, NMHDR,
    NM_DBLCLK, PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW, WC_LISTVIEWW,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, LoadIconW, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SendMessageW, SetWindowLongPtrW, ShowWindow, TranslateMessage, BM_GETCHECK,
    BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CBN_SELCHANGE,
    CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CS_HREDRAW, CS_VREDRAW,
    ES_AUTOHSCROLL, ES_NUMBER, GWLP_USERDATA, HMENU, IDC_ARROW, IDI_APPLICATION, MB_ICONERROR,
    MB_OK, MSG, SW_HIDE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_NOTIFY, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::config::AppConfig;
use crate::state::{
    format_bytes, history_push, ActiveTransfer, ServiceCommand, TransferKind, TransferRecord,
    UiEvent, UiSnapshot, MAX_HISTORY,
};

use super::autostart;
use super::common::{
    create_ui_font, force_foreground, get_window_text, scale, set_control_font, set_window_text,
    to_wide, visibility_label, MAIN_WINDOW_CLASS, MAIN_WINDOW_TITLE, SS_ENDELLIPSIS, SS_LEFT,
    SS_NOPREFIX, WM_APP_SHOW_WINDOW, WM_APP_TRAY_EVENT, WM_APP_UI_EVENT,
};
use super::dialogs;
use super::popup::ConsentPopup;
use super::tray::{TrayAction, TrayController};

#[link(name = "user32")]
extern "system" {
    fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
}

fn set_enabled(hwnd: HWND, enabled: bool) {
    unsafe {
        EnableWindow(hwnd, i32::from(enabled));
    }
}

const CLIENT_W: i32 = 520;
const CLIENT_H: i32 = 660;
const PAD: i32 = 16;
const CONTENT_W: i32 = CLIENT_W - PAD * 2;

const ID_BTN_REANNOUNCE: isize = 201;
const ID_BTN_CANCEL: isize = 202;
const ID_LIST_HISTORY: isize = 203;
const ID_BTN_OPEN_FILE: isize = 204;
const ID_BTN_SHOW_FOLDER: isize = 205;
const ID_BTN_COPY_TEXT: isize = 206;
const ID_EDIT_DEVICE_NAME: isize = 207;
const ID_COMBO_VISIBILITY: isize = 208;
const ID_CHK_AUTO_ACCEPT: isize = 209;
const ID_EDIT_DOWNLOAD: isize = 210;
const ID_BTN_BROWSE: isize = 211;
const ID_BTN_OPEN_DL: isize = 212;
const ID_BTN_RESET_DL: isize = 213;
const ID_EDIT_PORT: isize = 214;
const ID_CHK_AUTOSTART: isize = 215;
const ID_CHK_START_MIN: isize = 216;
const ID_CHK_CLOSE_TRAY: isize = 217;
const ID_BTN_SAVE: isize = 218;
const ID_BTN_OPEN_LOG: isize = 219;

/// Holds the named mutex that enforces a single running instance of RQuickShare Lite.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Acquire the single-instance lock. If another instance is already running,
    /// signals its main window to surface and returns `None`.
    pub fn acquire() -> Option<Self> {
        let mutex =
            unsafe { CreateMutexW(None, false, w!("Local\\RQuickShareLite.SingleInstance")) }
                .ok()?;
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            if let Err(e) = unsafe { CloseHandle(mutex) } {
                log::debug!("CloseHandle on duplicate mutex failed: {e}");
            }
            let class_wide = to_wide(MAIN_WINDOW_CLASS);
            if let Ok(existing) = unsafe { FindWindowW(PCWSTR(class_wide.as_ptr()), None) } {
                if let Err(e) = unsafe {
                    PostMessageW(Some(existing), WM_APP_SHOW_WINDOW, WPARAM(0), LPARAM(0))
                } {
                    log::debug!("Could not signal existing window: {e}");
                }
            }
            return None;
        }
        Some(Self { handle: mutex })
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            if let Err(e) = unsafe { CloseHandle(self.handle) } {
                log::debug!("CloseHandle on single-instance mutex failed: {e}");
            }
        }
    }
}

/// Thread-safe handle used by the background service task to push [`UiEvent`]s
/// to the Win32 UI thread.
#[derive(Clone)]
pub struct UiHandle {
    hwnd_raw: isize,
    queue: Arc<Mutex<VecDeque<UiEvent>>>,
}

impl UiHandle {
    pub fn post(&self, event: UiEvent) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(event);
        let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
        if let Err(e) = unsafe { PostMessageW(Some(hwnd), WM_APP_UI_EVENT, WPARAM(0), LPARAM(0)) } {
            log::debug!("PostMessageW(WM_APP_UI_EVENT) failed: {e}");
        }
    }
}

struct Controls {
    lbl_banner_title: HWND,
    lbl_banner_sub: HWND,
    lbl_transfer: HWND,
    progress_bar: HWND,
    btn_cancel: HWND,
    list_history: HWND,
    btn_open_file: HWND,
    btn_show_folder: HWND,
    btn_copy_text: HWND,
    edit_device_name: HWND,
    combo_visibility: HWND,
    chk_auto_accept: HWND,
    edit_download: HWND,
    edit_port: HWND,
    chk_autostart: HWND,
    chk_start_min: HWND,
    chk_close_tray: HWND,
    lbl_status: HWND,
    muted_labels: Vec<HWND>,
}

struct AppState {
    hwnd: HWND,
    base_dir: PathBuf,
    config_file: PathBuf,
    config: AppConfig,
    effective_device_name: String,
    download_dir: PathBuf,
    log_file: PathBuf,
    active_transfer: Option<ActiveTransfer>,
    history: Vec<TransferRecord>,
    cmd_tx: UnboundedSender<ServiceCommand>,
    event_queue: Arc<Mutex<VecDeque<UiEvent>>>,
    controls: Controls,
    popup: ConsentPopup,
    tray: TrayController,
    font_regular: HFONT,
    font_semibold: HFONT,
    font_title: HFONT,
    shutting_down: bool,
}

impl AppState {
    fn drain_ui_events(&mut self) {
        let events: Vec<UiEvent> = self
            .event_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for ev in events {
            self.handle_ui_event(ev);
        }
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        match event {
            UiEvent::RequestConsent(req) => {
                self.popup.show(req);
            }
            UiEvent::DismissConsent { id } => {
                self.popup.dismiss(&id);
            }
            UiEvent::TransferProgress(active) => {
                self.active_transfer = active;
                self.update_transfer_ui();
            }
            UiEvent::TransferFinished(record) => {
                history_push(&mut self.history, record, MAX_HISTORY);
                self.active_transfer = None;
                self.update_transfer_ui();
                self.refresh_history_list();
            }
            UiEvent::VisibilityChanged(vis) => {
                self.config.visibility = vis;
                self.update_banner_ui();
                self.select_visibility_combo(vis);
                self.tray.set_visibility(vis);
            }
            UiEvent::ConfigUpdated(cfg) => {
                self.effective_device_name = cfg.effective_device_name();
                self.download_dir = cfg.resolved_download_dir(&self.base_dir);
                self.config = cfg;
                self.populate_settings_controls();
                self.update_banner_ui();
                self.tray.set_visibility(self.config.visibility);
                self.tray.set_auto_accept(self.config.auto_accept);
            }
            UiEvent::ShowWindow => {
                force_foreground(self.hwnd);
            }
            UiEvent::ToastComplete { .. } => {
                // Toast notifications are dispatched by the service task via notify.rs.
            }
        }
    }

    fn drain_tray_events(&mut self) {
        let actions = self.tray.drain_actions();
        for action in actions {
            match action {
                TrayAction::OpenWindow => {
                    force_foreground(self.hwnd);
                }
                TrayAction::SetVisibility(vis) => {
                    self.config.visibility = vis;
                    self.save_config_quiet("visibility");
                    self.send_cmd(ServiceCommand::SetVisibility(vis));
                    self.update_banner_ui();
                    self.select_visibility_combo(vis);
                    self.tray.set_visibility(vis);
                }
                TrayAction::ToggleAutoAccept => {
                    let enabled = self.tray.is_auto_accept_checked();
                    self.config.auto_accept = enabled;
                    self.save_config_quiet("auto_accept");
                    self.send_cmd(ServiceCommand::SetAutoAccept(enabled));
                    set_checkbox(self.controls.chk_auto_accept, enabled);
                    self.tray.set_auto_accept(enabled);
                }
                TrayAction::OpenDownloads => {
                    if let Err(e) = std::fs::create_dir_all(&self.download_dir) {
                        log::warn!(
                            "Could not create downloads folder {}: {e}",
                            self.download_dir.display()
                        );
                    }
                    dialogs::open_path(&self.download_dir);
                }
                TrayAction::OpenLog => {
                    dialogs::open_path(&self.log_file);
                }
                TrayAction::Quit => {
                    self.shutting_down = true;
                    if let Err(e) = unsafe { DestroyWindow(self.hwnd) } {
                        log::debug!("DestroyWindow failed during Quit: {e}");
                    }
                }
            }
        }
    }

    fn send_cmd(&self, cmd: ServiceCommand) {
        if let Err(e) = self.cmd_tx.send(cmd) {
            log::warn!("Failed to send service command: {e}");
        }
    }

    fn save_config_quiet(&mut self, label: &str) {
        if let Err(e) = self.config.save(&self.config_file) {
            log::warn!("Could not save {label} to config.json: {e}");
            set_window_text(self.controls.lbl_status, &format!("Save failed: {e}"));
        }
    }

    fn update_banner_ui(&self) {
        set_window_text(self.controls.lbl_banner_title, &self.effective_device_name);
        let subtitle = format!(
            "{}  •  Saving to {}",
            visibility_label(self.config.visibility),
            self.download_dir.display()
        );
        set_window_text(self.controls.lbl_banner_sub, &subtitle);
    }

    fn update_transfer_ui(&self) {
        match &self.active_transfer {
            Some(t) => {
                let text = format!(
                    "{}: {} ({} / {}) — {}%",
                    t.sender_name,
                    t.summary,
                    format_bytes(t.ack_bytes),
                    format_bytes(t.total_bytes),
                    t.percent
                );
                set_window_text(self.controls.lbl_transfer, &text);
                unsafe {
                    SendMessageW(
                        self.controls.progress_bar,
                        PBM_SETPOS,
                        Some(WPARAM(t.percent.min(100) as usize)),
                        Some(LPARAM(0)),
                    );
                }
                set_enabled(self.controls.btn_cancel, true);
            }
            None => {
                set_window_text(self.controls.lbl_transfer, "No active transfer");
                unsafe {
                    SendMessageW(
                        self.controls.progress_bar,
                        PBM_SETPOS,
                        Some(WPARAM(0)),
                        Some(LPARAM(0)),
                    );
                }
                set_enabled(self.controls.btn_cancel, false);
            }
        }
    }

    fn select_visibility_combo(&self, vis: Visibility) {
        let idx = match vis {
            Visibility::Visible => 0,
            Visibility::Temporarily => 1,
            Visibility::Invisible => 2,
        };
        unsafe {
            SendMessageW(
                self.controls.combo_visibility,
                CB_SETCURSEL,
                Some(WPARAM(idx)),
                Some(LPARAM(0)),
            );
        }
    }

    fn populate_settings_controls(&self) {
        let name = self.config.device_name.as_deref().unwrap_or("");
        set_window_text(self.controls.edit_device_name, name);
        self.select_visibility_combo(self.config.visibility);
        set_checkbox(self.controls.chk_auto_accept, self.config.auto_accept);
        let dl = self
            .config
            .download_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        set_window_text(self.controls.edit_download, &dl);
        let port = self.config.port.map(|p| p.to_string()).unwrap_or_default();
        set_window_text(self.controls.edit_port, &port);
        set_checkbox(self.controls.chk_autostart, self.config.autostart);
        set_checkbox(self.controls.chk_start_min, self.config.start_minimized);
        set_checkbox(self.controls.chk_close_tray, self.config.close_to_tray);
    }

    fn refresh_history_list(&self) {
        let lv = self.controls.list_history;
        unsafe {
            SendMessageW(lv, LVM_DELETEALLITEMS, Some(WPARAM(0)), Some(LPARAM(0)));
        }

        for (i, rec) in self.history.iter().enumerate() {
            let mut time_wide = to_wide(&rec.timestamp);
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: i as i32,
                iSubItem: 0,
                pszText: PWSTR(time_wide.as_mut_ptr()),
                ..Default::default()
            };
            unsafe {
                SendMessageW(
                    lv,
                    LVM_INSERTITEMW,
                    Some(WPARAM(0)),
                    Some(LPARAM(&item as *const LVITEMW as isize)),
                );
            }

            set_lv_subitem(lv, i as i32, 1, &rec.sender_name);
            set_lv_subitem(lv, i as i32, 2, &rec.summary);
            set_lv_subitem(lv, i as i32, 3, &rec.status);
        }

        self.update_history_buttons();
    }

    fn selected_history_index(&self) -> Option<usize> {
        let idx = unsafe {
            SendMessageW(
                self.controls.list_history,
                LVM_GETNEXTITEM,
                Some(WPARAM(usize::MAX)),
                Some(LPARAM(LVNI_SELECTED as isize)),
            )
        };
        if idx.0 >= 0 {
            Some(idx.0 as usize)
        } else {
            None
        }
    }

    fn update_history_buttons(&self) {
        let (has_file, has_text) = self
            .selected_history_index()
            .and_then(|i| self.history.get(i))
            .map(|rec| match &rec.kind {
                TransferKind::Files(files) => (!files.is_empty(), false),
                TransferKind::Text(t) => (false, !t.is_empty()),
                TransferKind::Other => (false, false),
            })
            .unwrap_or((false, false));

        set_enabled(self.controls.btn_open_file, has_file);
        set_enabled(self.controls.btn_show_folder, has_file);
        set_enabled(self.controls.btn_copy_text, has_text);
    }

    fn handle_open_file(&self) {
        if let Some(TransferKind::Files(files)) = self
            .selected_history_index()
            .and_then(|i| self.history.get(i))
            .map(|r| &r.kind)
        {
            if let Some(first) = files.first() {
                dialogs::open_path(first);
            }
        }
    }

    fn handle_show_folder(&self) {
        if let Some(TransferKind::Files(files)) = self
            .selected_history_index()
            .and_then(|i| self.history.get(i))
            .map(|r| &r.kind)
        {
            if let Some(first) = files.first() {
                dialogs::reveal_in_explorer(first);
            }
        }
    }

    fn handle_copy_text(&mut self) {
        if let Some(TransferKind::Text(text)) = self
            .selected_history_index()
            .and_then(|i| self.history.get(i))
            .map(|r| &r.kind)
        {
            match dialogs::copy_text_to_clipboard(self.hwnd, text) {
                Ok(()) => set_window_text(self.controls.lbl_status, "Copied text to clipboard."),
                Err(e) => {
                    log::warn!("Clipboard copy failed: {e}");
                    set_window_text(self.controls.lbl_status, &format!("Copy failed: {e}"));
                }
            }
        }
    }

    fn handle_save_settings(&mut self) {
        let port_input = get_window_text(self.controls.edit_port);
        let parsed_port = match AppConfig::parse_port(&port_input) {
            Ok(p) => p,
            Err(msg) => {
                let text_wide = to_wide(&msg);
                unsafe {
                    MessageBoxW(
                        Some(self.hwnd),
                        PCWSTR(text_wide.as_ptr()),
                        w!("Invalid Port"),
                        MB_OK | MB_ICONERROR,
                    );
                }
                return;
            }
        };

        let raw_name = get_window_text(self.controls.edit_device_name);
        let trimmed_name = raw_name.trim();
        let next_name = if trimmed_name.is_empty() {
            None
        } else {
            Some(trimmed_name.to_string())
        };

        let vis_idx = unsafe {
            SendMessageW(
                self.controls.combo_visibility,
                CB_GETCURSEL,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        };
        let next_vis = if vis_idx.0 >= 0 {
            AppConfig::visibility_from_index(vis_idx.0 as usize)
        } else {
            self.config.visibility
        };

        let raw_dl = get_window_text(self.controls.edit_download);
        let trimmed_dl = raw_dl.trim();
        let next_dl = if trimmed_dl.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed_dl))
        };

        let next_auto_accept = get_checkbox(self.controls.chk_auto_accept);
        let next_autostart = get_checkbox(self.controls.chk_autostart);
        let next_start_min = get_checkbox(self.controls.chk_start_min);
        let next_close_tray = get_checkbox(self.controls.chk_close_tray);

        let port_changed = next_port_changed(self.config.port, parsed_port);
        let name_changed = self.config.device_name != next_name;
        let vis_changed = self.config.visibility != next_vis;
        let dl_changed = self.config.download_path != next_dl;
        let auto_accept_changed = self.config.auto_accept != next_auto_accept;
        let autostart_changed = self.config.autostart != next_autostart;

        self.config.device_name = next_name.clone();
        self.config.visibility = next_vis;
        self.config.auto_accept = next_auto_accept;
        self.config.download_path = next_dl;
        self.config.port = parsed_port;
        self.config.autostart = next_autostart;
        self.config.start_minimized = next_start_min;
        self.config.close_to_tray = next_close_tray;

        self.effective_device_name = self.config.effective_device_name();
        self.download_dir = self.config.resolved_download_dir(&self.base_dir);

        if let Err(e) = self.config.save(&self.config_file) {
            log::warn!("Failed to save config.json: {e}");
            let msg = format!("Failed to save settings: {e}");
            let msg_wide = to_wide(&msg);
            unsafe {
                MessageBoxW(
                    Some(self.hwnd),
                    PCWSTR(msg_wide.as_ptr()),
                    w!("RQuickShare Lite"),
                    MB_OK | MB_ICONERROR,
                );
            }
            return;
        }

        if autostart_changed {
            if let Err(e) = autostart::set_enabled(next_autostart) {
                log::warn!("Failed to update Windows startup entry: {e}");
                set_window_text(
                    self.controls.lbl_status,
                    &format!("Saved (startup registry error: {e})"),
                );
                return;
            }
        }

        if name_changed {
            self.send_cmd(ServiceCommand::SetDeviceName(next_name));
        }
        if vis_changed {
            self.send_cmd(ServiceCommand::SetVisibility(next_vis));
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
            self.send_cmd(ServiceCommand::SetAutoAccept(next_auto_accept));
        }

        self.update_banner_ui();
        self.tray.set_visibility(next_vis);
        self.tray.set_auto_accept(next_auto_accept);

        if port_changed {
            set_window_text(
                self.controls.lbl_status,
                "Saved. Restart app to apply fixed port change.",
            );
        } else {
            set_window_text(self.controls.lbl_status, "Settings saved.");
        }
    }

    fn handle_command(&mut self, id: isize, code: u32) {
        match (id, code) {
            (ID_BTN_REANNOUNCE, BN_CLICKED) => {
                self.send_cmd(ServiceCommand::Reannounce);
                set_window_text(self.controls.lbl_status, "Re-announced on local network.");
            }
            (ID_BTN_CANCEL, BN_CLICKED) => {
                if let Some(active) = &self.active_transfer {
                    self.send_cmd(ServiceCommand::CancelTransfer {
                        id: active.id.clone(),
                    });
                }
            }
            (ID_BTN_OPEN_FILE, BN_CLICKED) => self.handle_open_file(),
            (ID_BTN_SHOW_FOLDER, BN_CLICKED) => self.handle_show_folder(),
            (ID_BTN_COPY_TEXT, BN_CLICKED) => self.handle_copy_text(),
            (ID_BTN_BROWSE, BN_CLICKED) => {
                if let Some(folder) =
                    dialogs::pick_folder(self.hwnd, "Select download folder for Quick Share")
                {
                    set_window_text(self.controls.edit_download, &folder.display().to_string());
                }
            }
            (ID_BTN_OPEN_DL, BN_CLICKED) => {
                let raw = get_window_text(self.controls.edit_download);
                let target = if raw.trim().is_empty() {
                    self.download_dir.clone()
                } else {
                    PathBuf::from(raw.trim())
                };
                if let Err(e) = std::fs::create_dir_all(&target) {
                    log::warn!("Could not create folder {}: {e}", target.display());
                }
                dialogs::open_path(&target);
            }
            (ID_BTN_RESET_DL, BN_CLICKED) => {
                set_window_text(self.controls.edit_download, "");
                set_window_text(
                    self.controls.lbl_status,
                    "Download folder reset to default (click Save Settings).",
                );
            }
            (ID_BTN_SAVE, BN_CLICKED) => self.handle_save_settings(),
            (ID_BTN_OPEN_LOG, BN_CLICKED) => dialogs::open_path(&self.log_file),
            (ID_COMBO_VISIBILITY, CBN_SELCHANGE) => {
                set_window_text(
                    self.controls.lbl_status,
                    "Click Save Settings to apply visibility change.",
                );
            }
            _ => {}
        }
    }

    fn handle_notify(&self, lparam: LPARAM) {
        if lparam.0 == 0 {
            return;
        }
        let nmhdr = unsafe { &*(lparam.0 as *const NMHDR) };
        if nmhdr.idFrom != ID_LIST_HISTORY as usize {
            return;
        }
        if nmhdr.code == LVN_ITEMCHANGED {
            self.update_history_buttons();
        } else if nmhdr.code == NM_DBLCLK {
            if let Some(rec) = self
                .selected_history_index()
                .and_then(|i| self.history.get(i))
            {
                match &rec.kind {
                    TransferKind::Files(files) => {
                        if let Some(first) = files.first() {
                            dialogs::open_path(first);
                        }
                    }
                    TransferKind::Text(text) => {
                        if let Err(e) = dialogs::copy_text_to_clipboard(self.hwnd, text) {
                            log::warn!("Clipboard copy on double-click failed: {e}");
                        } else {
                            set_window_text(self.controls.lbl_status, "Copied text to clipboard.");
                        }
                    }
                    TransferKind::Other => {}
                }
            }
        }
    }

    fn cleanup_fonts(&mut self) {
        for font in [
            &mut self.font_regular,
            &mut self.font_semibold,
            &mut self.font_title,
        ] {
            if !font.is_invalid() {
                unsafe {
                    DeleteObject(HGDIOBJ(font.0));
                }
                *font = HFONT::default();
            }
        }
    }
}

fn next_port_changed(prev: Option<u32>, next: Option<u32>) -> bool {
    prev != next
}

fn set_checkbox(hwnd: HWND, checked: bool) {
    let state = if checked { BST_CHECKED } else { BST_UNCHECKED };
    unsafe {
        SendMessageW(
            hwnd,
            BM_SETCHECK,
            Some(WPARAM(state.0 as usize)),
            Some(LPARAM(0)),
        );
    }
}

fn get_checkbox(hwnd: HWND) -> bool {
    let state = unsafe { SendMessageW(hwnd, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))) };
    state.0 == BST_CHECKED.0 as isize
}

fn set_lv_subitem(lv: HWND, row: i32, col: i32, text: &str) {
    let mut wide = to_wide(text);
    let item = LVITEMW {
        iSubItem: col,
        pszText: PWSTR(wide.as_mut_ptr()),
        ..Default::default()
    };
    unsafe {
        SendMessageW(
            lv,
            LVM_SETITEMTEXTW,
            Some(WPARAM(row as usize)),
            Some(LPARAM(&item as *const LVITEMW as isize)),
        );
    }
}

fn insert_lv_column(lv: HWND, index: i32, title: &str, width: i32) {
    let mut wide = to_wide(title);
    let col = LVCOLUMNW {
        mask: LVCF_FMT | LVCF_WIDTH | LVCF_TEXT,
        fmt: LVCFMT_LEFT,
        cx: width,
        pszText: PWSTR(wide.as_mut_ptr()),
        ..Default::default()
    };
    unsafe {
        SendMessageW(
            lv,
            LVM_INSERTCOLUMNW,
            Some(WPARAM(index as usize)),
            Some(LPARAM(&col as *const LVCOLUMNW as isize)),
        );
    }
}

fn create_child(
    parent: HWND,
    hinstance: HINSTANCE,
    class: &str,
    text: &str,
    ex_style: WINDOW_EX_STYLE,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: isize,
    font: HFONT,
) -> Result<HWND> {
    let class_wide = to_wide(class);
    let text_wide = to_wide(text);
    let hmenu = if id != 0 {
        Some(HMENU(id as *mut core::ffi::c_void))
    } else {
        None
    };
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_wide.as_ptr()),
            PCWSTR(text_wide.as_ptr()),
            style,
            x,
            y,
            w,
            h,
            Some(parent),
            hmenu,
            Some(hinstance),
            None,
        )
    }
    .with_context(|| format!("creating control {class} ({text})"))?;
    set_control_font(hwnd, font);
    Ok(hwnd)
}

fn build_controls(
    hwnd: HWND,
    hinstance: HINSTANCE,
    dpi: u32,
    font_regular: HFONT,
    font_semibold: HFONT,
    font_title: HFONT,
) -> Result<Controls> {
    let s = |px: i32| scale(px, dpi);
    let lbl_style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_LEFT | SS_NOPREFIX);
    let lbl_ellipsis =
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_LEFT | SS_NOPREFIX | SS_ENDELLIPSIS);
    let btn_style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_PUSHBUTTON as u32);
    let def_btn_style =
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32);
    let chk_style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32);
    let edit_style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32);

    let mut muted_labels = Vec::new();

    // --- 1. Top status banner ---
    let lbl_banner_title = create_child(
        hwnd,
        hinstance,
        "STATIC",
        MAIN_WINDOW_TITLE,
        WINDOW_EX_STYLE(0),
        lbl_ellipsis,
        s(PAD),
        s(12),
        s(CONTENT_W - 118),
        s(28),
        0,
        font_title,
    )?;
    let lbl_banner_sub = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "",
        WINDOW_EX_STYLE(0),
        lbl_ellipsis,
        s(PAD),
        s(42),
        s(CONTENT_W - 118),
        s(20),
        0,
        font_regular,
    )?;
    muted_labels.push(lbl_banner_sub);

    let _btn_reannounce = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Re-announce",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(CLIENT_W - PAD - 108),
        s(22),
        s(108),
        s(30),
        ID_BTN_REANNOUNCE,
        font_regular,
    )?;

    // --- 2. Active transfer progress ---
    let _h_transfer = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Active transfer",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(PAD),
        s(76),
        s(CONTENT_W),
        s(20),
        0,
        font_semibold,
    )?;

    let lbl_transfer = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "No active transfer",
        WINDOW_EX_STYLE(0),
        lbl_ellipsis,
        s(PAD),
        s(98),
        s(CONTENT_W),
        s(18),
        0,
        font_regular,
    )?;
    muted_labels.push(lbl_transfer);

    let progress_bar = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PROGRESS_CLASSW,
            PCWSTR::null(),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0),
            s(PAD),
            s(120),
            s(CONTENT_W - 92),
            s(20),
            Some(hwnd),
            None,
            Some(hinstance),
            None,
        )
    }
    .context("creating progress bar")?;
    unsafe {
        SendMessageW(
            progress_bar,
            PBM_SETRANGE32,
            Some(WPARAM(0)),
            Some(LPARAM(100)),
        );
        SendMessageW(progress_bar, PBM_SETPOS, Some(WPARAM(0)), Some(LPARAM(0)));
    }

    let btn_cancel = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Cancel",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(CLIENT_W - PAD - 82),
        s(117),
        s(82),
        s(26),
        ID_BTN_CANCEL,
        font_regular,
    )?;
    set_enabled(btn_cancel, false);

    // --- 3. Recent transfers ---
    let _h_recent = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Recent transfers",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(PAD),
        s(158),
        s(CONTENT_W),
        s(20),
        0,
        font_semibold,
    )?;

    let list_history = unsafe {
        CreateWindowExW(
            WS_EX_CLIENTEDGE,
            WC_LISTVIEWW,
            PCWSTR::null(),
            WINDOW_STYLE(
                WS_CHILD.0
                    | WS_VISIBLE.0
                    | WS_TABSTOP.0
                    | WS_BORDER.0
                    | LVS_REPORT
                    | LVS_SINGLESEL
                    | LVS_SHOWSELALWAYS,
            ),
            s(PAD),
            s(182),
            s(CONTENT_W),
            s(124),
            Some(hwnd),
            Some(HMENU(ID_LIST_HISTORY as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        )
    }
    .context("creating history list view")?;
    set_control_font(list_history, font_regular);
    unsafe {
        SendMessageW(
            list_history,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            Some(WPARAM(LVS_EX_FULLROWSELECT as usize)),
            Some(LPARAM(LVS_EX_FULLROWSELECT as isize)),
        );
    }
    insert_lv_column(list_history, 0, "Time", s(66));
    insert_lv_column(list_history, 1, "From", s(106));
    insert_lv_column(list_history, 2, "Item", s(202));
    insert_lv_column(list_history, 3, "Status", s(106));

    let btn_open_file = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Open File",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(PAD),
        s(314),
        s(94),
        s(26),
        ID_BTN_OPEN_FILE,
        font_regular,
    )?;
    let btn_show_folder = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Show Folder",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(PAD + 102),
        s(314),
        s(98),
        s(26),
        ID_BTN_SHOW_FOLDER,
        font_regular,
    )?;
    let btn_copy_text = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Copy Text",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(PAD + 208),
        s(314),
        s(94),
        s(26),
        ID_BTN_COPY_TEXT,
        font_regular,
    )?;
    set_enabled(btn_open_file, false);
    set_enabled(btn_show_folder, false);
    set_enabled(btn_copy_text, false);

    // --- 4. Settings section ---
    let _h_settings = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Settings",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(PAD),
        s(356),
        s(CONTENT_W),
        s(20),
        0,
        font_semibold,
    )?;

    let field_x = s(PAD + 128);
    let field_w = s(CONTENT_W - 128);

    // Device name
    let _l_name = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Device name:",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(PAD),
        s(384),
        s(122),
        s(20),
        0,
        font_regular,
    )?;
    let edit_device_name = create_child(
        hwnd,
        hinstance,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        edit_style,
        field_x,
        s(381),
        field_w,
        s(24),
        ID_EDIT_DEVICE_NAME,
        font_regular,
    )?;

    // Visibility combo box
    let _l_vis = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Visibility:",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(PAD),
        s(416),
        s(122),
        s(20),
        0,
        font_regular,
    )?;
    let combo_visibility = create_child(
        hwnd,
        hinstance,
        "COMBOBOX",
        "",
        WINDOW_EX_STYLE(0),
        WINDOW_STYLE(
            WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32,
        ),
        field_x,
        s(413),
        s(210),
        s(120),
        ID_COMBO_VISIBILITY,
        font_regular,
    )?;
    for label in ["Always visible", "Temporarily visible", "Hidden"] {
        let wide = to_wide(label);
        unsafe {
            SendMessageW(
                combo_visibility,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(wide.as_ptr() as isize)),
            );
        }
    }

    // Auto-accept checkbox
    let chk_auto_accept = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Auto-accept incoming transfers",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(PAD),
        s(446),
        s(CONTENT_W),
        s(22),
        ID_CHK_AUTO_ACCEPT,
        font_regular,
    )?;

    // Download folder
    let _l_dl = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Download folder:",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(PAD),
        s(476),
        s(CONTENT_W),
        s(18),
        0,
        font_regular,
    )?;
    let edit_download = create_child(
        hwnd,
        hinstance,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        edit_style,
        s(PAD),
        s(496),
        s(CONTENT_W - 210),
        s(24),
        ID_EDIT_DOWNLOAD,
        font_regular,
    )?;
    let _btn_browse = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Browse",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(CLIENT_W - PAD - 204),
        s(495),
        s(68),
        s(26),
        ID_BTN_BROWSE,
        font_regular,
    )?;
    let _btn_open_dl = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Open",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(CLIENT_W - PAD - 130),
        s(495),
        s(62),
        s(26),
        ID_BTN_OPEN_DL,
        font_regular,
    )?;
    let _btn_reset_dl = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Reset",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(CLIENT_W - PAD - 62),
        s(495),
        s(62),
        s(26),
        ID_BTN_RESET_DL,
        font_regular,
    )?;

    // Fixed port
    let _l_port = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Fixed port (optional):",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(PAD),
        s(532),
        s(122),
        s(20),
        0,
        font_regular,
    )?;
    let edit_port = create_child(
        hwnd,
        hinstance,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        WINDOW_STYLE(edit_style.0 | ES_NUMBER as u32),
        field_x,
        s(529),
        s(100),
        s(24),
        ID_EDIT_PORT,
        font_regular,
    )?;
    let l_port_hint = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "1024-65535 (blank = auto)",
        WINDOW_EX_STYLE(0),
        lbl_style,
        field_x + s(110),
        s(532),
        s(240),
        s(20),
        0,
        font_regular,
    )?;
    muted_labels.push(l_port_hint);

    // Startup / tray checkboxes
    let chk_autostart = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Run at Windows startup",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(PAD),
        s(562),
        s(220),
        s(22),
        ID_CHK_AUTOSTART,
        font_regular,
    )?;
    let chk_start_min = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Start minimized to tray",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(PAD + 236),
        s(562),
        s(240),
        s(22),
        ID_CHK_START_MIN,
        font_regular,
    )?;
    let chk_close_tray = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Close button minimizes to tray",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(PAD),
        s(586),
        s(CONTENT_W),
        s(22),
        ID_CHK_CLOSE_TRAY,
        font_regular,
    )?;

    // Bottom action buttons + feedback label
    let _btn_save = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Save Settings",
        WINDOW_EX_STYLE(0),
        def_btn_style,
        s(PAD),
        s(618),
        s(118),
        s(30),
        ID_BTN_SAVE,
        font_regular,
    )?;
    let _btn_open_log = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Open Log File",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(PAD + 128),
        s(618),
        s(112),
        s(30),
        ID_BTN_OPEN_LOG,
        font_regular,
    )?;
    let lbl_status = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "",
        WINDOW_EX_STYLE(0),
        lbl_ellipsis,
        s(PAD + 250),
        s(624),
        s(CONTENT_W - 250),
        s(20),
        0,
        font_regular,
    )?;
    muted_labels.push(lbl_status);

    Ok(Controls {
        lbl_banner_title,
        lbl_banner_sub,
        lbl_transfer,
        progress_bar,
        btn_cancel,
        list_history,
        btn_open_file,
        btn_show_folder,
        btn_copy_text,
        edit_device_name,
        combo_visibility,
        chk_auto_accept,
        edit_download,
        edit_port,
        chk_autostart,
        chk_start_min,
        chk_close_tray,
        lbl_status,
        muted_labels,
    })
}

/// Run the native Win32 UI message loop on the main thread until the user quits.
pub fn run_ui_loop(
    initial: UiSnapshot,
    base_dir: PathBuf,
    config_file: PathBuf,
    cmd_tx: UnboundedSender<ServiceCommand>,
    on_handle_ready: impl FnOnce(UiHandle),
) -> Result<()> {
    // Enable Per-Monitor V2 DPI awareness before creating any windows.
    if let Err(e) =
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
    {
        log::debug!("SetProcessDpiAwarenessContext returned: {e}");
    }

    let icce = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_WIN95_CLASSES | ICC_PROGRESS_CLASS | ICC_LISTVIEW_CLASSES,
    };
    let ok = unsafe { InitCommonControlsEx(&icce) };
    if !ok.as_bool() {
        log::warn!("InitCommonControlsEx returned false");
    }

    let hmodule = unsafe { GetModuleHandleW(None) }.context("getting module handle")?;
    let hinstance: HINSTANCE = hmodule.into();

    let class_wide = to_wide(MAIN_WINDOW_CLASS);
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let app_icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(main_wndproc),
        hInstance: hinstance,
        hIcon: app_icon,
        hIconSm: app_icon,
        hCursor: cursor,
        hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
        lpszClassName: PCWSTR(class_wide.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let sys_dpi = unsafe { GetDpiForSystem() }.max(96);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let ex_style = WINDOW_EX_STYLE(0);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: scale(CLIENT_W, sys_dpi),
        bottom: scale(CLIENT_H, sys_dpi),
    };
    if let Err(e) = unsafe { AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, sys_dpi) }
    {
        log::debug!("AdjustWindowRectExForDpi failed for main window: {e}");
    }

    let title_wide = to_wide(MAIN_WINDOW_TITLE);
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_wide.as_ptr()),
            PCWSTR(title_wide.as_ptr()),
            style,
            120,
            120,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .context("creating main window")?;

    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(sys_dpi);
    let font_regular = create_ui_font(dpi, 9, false);
    let font_semibold = create_ui_font(dpi, 9, true);
    let font_title = create_ui_font(dpi, 13, true);

    let controls = build_controls(
        hwnd,
        hinstance,
        dpi,
        font_regular,
        font_semibold,
        font_title,
    )?;
    let popup = ConsentPopup::new(hinstance, cmd_tx.clone())?;
    let tray = TrayController::new(hwnd, initial.config.visibility, initial.config.auto_accept)?;
    let event_queue = Arc::new(Mutex::new(VecDeque::new()));

    let start_minimized = initial.config.start_minimized;

    let mut state = Box::new(AppState {
        hwnd,
        base_dir,
        config_file,
        config: initial.config,
        effective_device_name: initial.effective_device_name,
        download_dir: initial.download_dir,
        log_file: initial.log_file,
        active_transfer: initial.active_transfer,
        history: initial.history,
        cmd_tx,
        event_queue: Arc::clone(&event_queue),
        controls,
        popup,
        tray,
        font_regular,
        font_semibold,
        font_title,
        shutting_down: false,
    });

    state.populate_settings_controls();
    state.update_banner_ui();
    state.update_transfer_ui();
    state.refresh_history_list();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut AppState) as isize);
    }

    let handle = UiHandle {
        hwnd_raw: hwnd.0 as isize,
        queue: event_queue,
    };
    on_handle_ready(handle);

    if start_minimized {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    } else {
        force_foreground(hwnd);
        unsafe {
            UpdateWindow(hwnd);
        }
    }

    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if !ret.as_bool() {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    state.popup.destroy();
    state.cleanup_fonts();
    state.send_cmd(ServiceCommand::Shutdown);
    Ok(())
}

unsafe extern "system" fn main_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState };

    match msg {
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            let ctrl = HWND(lparam.0 as *mut core::ffi::c_void);
            unsafe {
                SetBkMode(hdc, TRANSPARENT);
                let color = if !state_ptr.is_null() {
                    let state = &*state_ptr;
                    if state.controls.muted_labels.contains(&ctrl) {
                        GetSysColor(COLOR_GRAYTEXT)
                    } else {
                        GetSysColor(COLOR_WINDOWTEXT)
                    }
                } else {
                    GetSysColor(COLOR_WINDOWTEXT)
                };
                SetTextColor(hdc, COLORREF(color));
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
            }
        }
        WM_APP_UI_EVENT => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).drain_ui_events();
                }
            }
            LRESULT(0)
        }
        WM_APP_TRAY_EVENT => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).drain_tray_events();
                }
            }
            LRESULT(0)
        }
        WM_APP_SHOW_WINDOW => {
            force_foreground(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            if !state_ptr.is_null() {
                let id = (wparam.0 & 0xffff) as isize;
                let code = (wparam.0 >> 16) as u32;
                unsafe {
                    (*state_ptr).handle_command(id, code);
                }
            }
            LRESULT(0)
        }
        WM_NOTIFY => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).handle_notify(lparam);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                if state.config.close_to_tray && !state.shutting_down {
                    unsafe {
                        ShowWindow(hwnd, SW_HIDE);
                    }
                    return LRESULT(0);
                }
            }
            if let Err(e) = unsafe { DestroyWindow(hwnd) } {
                log::debug!("DestroyWindow failed in WM_CLOSE: {e}");
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).send_cmd(ServiceCommand::Shutdown);
                }
            }
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
