use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use rqs_lib::Visibility;
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM,
    LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetSysColor, GetSysColorBrush, InvalidateRect, SetBkMode, SetTextColor,
    UpdateWindow, COLOR_GRAYTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, HDC, HFONT, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, BST_UNCHECKED, ICC_LISTVIEW_CLASSES, ICC_PROGRESS_CLASS,
    ICC_TAB_CLASSES, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, LIST_VIEW_ITEM_STATE_FLAGS,
    LVCFMT_LEFT, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_TEXT, LVIS_FOCUSED,
    LVIS_SELECTED, LVITEMW, LVM_DELETEALLITEMS, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE, LVM_SETITEMTEXTW,
    LVNI_SELECTED, LVN_ITEMCHANGED, LVS_EX_FULLROWSELECT, LVS_REPORT, LVS_SHOWSELALWAYS,
    LVS_SINGLESEL, NMHDR, NM_DBLCLK, PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW, TCIF_TEXT,
    TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW, TCM_SETCURSEL, TCN_SELCHANGE, WC_LISTVIEWW,
    WC_TABCONTROLW,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, LoadIconW, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SendMessageW, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON,
    CBN_SELCHANGE, CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CS_HREDRAW,
    CS_VREDRAW, ES_AUTOHSCROLL, ES_NUMBER, GWLP_USERDATA, HMENU, HWND_BOTTOM, IDC_ARROW,
    IDI_APPLICATION, MB_ICONERROR, MB_OK, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_COPYDATA, WM_CTLCOLORBTN,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DROPFILES, WM_NOTIFY, WNDCLASSEXW, WS_BORDER, WS_CAPTION,
    WS_CHILD, WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::config::AppConfig;
use crate::state::{
    display_file_name, format_bytes, history_push, merge_staged_files, remove_peer, upsert_peer,
    ActiveTransfer, DiscoveredPeer, ServiceCommand, TransferDirection, TransferKind, TransferPhase,
    TransferRecord, UiEvent, UiSnapshot, MAX_HISTORY,
};

use super::autostart;
use super::common::{
    create_ui_font, device_type_label, force_foreground, get_window_text, scale, set_control_font,
    set_window_text, to_wide, visibility_label, COPYDATA_TAG_FILES, MAIN_WINDOW_CLASS,
    MAIN_WINDOW_TITLE, SS_ENDELLIPSIS, SS_LEFT, SS_NOPREFIX, WM_APP_SHOW_WINDOW, WM_APP_TRAY_EVENT,
    WM_APP_UI_EVENT,
};
use super::dialogs;
use super::popup::ConsentPopup;
use super::shell_menu;
use super::tray::{TrayAction, TrayController};
use super::QrWindow;

#[link(name = "user32")]
extern "system" {
    fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
}

fn set_enabled(hwnd: HWND, enabled: bool) {
    unsafe {
        EnableWindow(hwnd, i32::from(enabled));
    }
}

const CLIENT_W: i32 = 540;
const CLIENT_H: i32 = 600;
const PAD: i32 = 16;
const CONTENT_W: i32 = CLIENT_W - PAD * 2;
const TAB_X: i32 = PAD + 12;
const TAB_W: i32 = CONTENT_W - 24;
const MAX_COPYDATA_BYTES: usize = 1024 * 1024;

// Top persistent controls
const ID_BTN_REANNOUNCE: isize = 201;
const ID_BTN_CANCEL: isize = 202;

// Tab control
const ID_TAB_CONTROL: isize = 203;

// Tab 0: Send
const ID_LIST_STAGED: isize = 210;
const ID_BTN_ADD_FILES: isize = 211;
const ID_BTN_REMOVE_FILE: isize = 212;
const ID_BTN_CLEAR_FILES: isize = 213;
const ID_EDIT_SEND_TEXT: isize = 214;
const ID_BTN_PASTE_TEXT: isize = 215;
const ID_LIST_PEERS: isize = 216;
const ID_BTN_SCAN: isize = 217;
const ID_BTN_QR: isize = 218;
const ID_BTN_SEND: isize = 219;

// Tab 1: Transfers
const ID_LIST_HISTORY: isize = 230;
const ID_BTN_OPEN_FILE: isize = 231;
const ID_BTN_SHOW_FOLDER: isize = 232;
const ID_BTN_COPY_TEXT: isize = 233;

// Tab 2: Settings
const ID_EDIT_DEVICE_NAME: isize = 250;
const ID_COMBO_VISIBILITY: isize = 251;
const ID_CHK_AUTO_ACCEPT: isize = 252;
const ID_EDIT_DOWNLOAD: isize = 253;
const ID_BTN_BROWSE: isize = 254;
const ID_BTN_OPEN_DL: isize = 255;
const ID_BTN_RESET_DL: isize = 256;
const ID_EDIT_PORT: isize = 257;
const ID_CHK_AUTOSTART: isize = 258;
const ID_CHK_SHELL_MENU: isize = 259;
const ID_CHK_START_MIN: isize = 260;
const ID_CHK_CLOSE_TRAY: isize = 261;
const ID_BTN_SAVE: isize = 262;
const ID_BTN_OPEN_LOG: isize = 263;

/// Holds the named mutex that enforces a single running instance of rqs-lite.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Acquire the single-instance lock. If another instance is already running,
    /// forwards any `launch_files` via `WM_COPYDATA`, signals its main window to
    /// surface, and returns `None`.
    pub fn acquire(launch_files: &[PathBuf]) -> Option<Self> {
        let mutex =
            unsafe { CreateMutexW(None, false, w!("Local\\RQuickShareLite.SingleInstance")) }
                .ok()?;
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            let class_wide = to_wide(MAIN_WINDOW_CLASS);
            let mut existing = None;
            for attempt in 0..20 {
                if let Ok(found) = unsafe { FindWindowW(PCWSTR(class_wide.as_ptr()), None) } {
                    if !found.is_invalid() {
                        existing = Some(found);
                        break;
                    }
                }
                if attempt < 19 {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }

            if let Some(existing_hwnd) = existing {
                if !launch_files.is_empty() {
                    let joined: String = launch_files
                        .iter()
                        .map(|p| p.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let bytes = joined.as_bytes();
                    if let Ok(cb_data) = u32::try_from(bytes.len()) {
                        let cds = COPYDATASTRUCT {
                            dwData: COPYDATA_TAG_FILES,
                            cbData: cb_data,
                            lpData: bytes.as_ptr() as *mut core::ffi::c_void,
                        };
                        unsafe {
                            SendMessageW(
                                existing_hwnd,
                                WM_COPYDATA,
                                Some(WPARAM(0)),
                                Some(LPARAM(&cds as *const COPYDATASTRUCT as isize)),
                            );
                        }
                    }
                }
                if let Err(e) = unsafe {
                    PostMessageW(
                        Some(existing_hwnd),
                        WM_APP_SHOW_WINDOW,
                        WPARAM(0),
                        LPARAM(0),
                    )
                } {
                    log::debug!("Could not signal existing window: {e}");
                }
            }

            if let Err(e) = unsafe { CloseHandle(mutex) } {
                log::debug!("CloseHandle on duplicate mutex failed: {e}");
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
    // Persistent top
    lbl_banner_title: HWND,
    lbl_banner_sub: HWND,
    lbl_transfer: HWND,
    progress_bar: HWND,
    btn_cancel: HWND,

    // Tab control & per-tab HWND lists
    tab_ctrl: HWND,
    tab_send_ctrls: Vec<HWND>,
    tab_transfers_ctrls: Vec<HWND>,
    tab_settings_ctrls: Vec<HWND>,

    // Tab 0: Send
    list_staged: HWND,
    btn_remove_file: HWND,
    btn_clear_files: HWND,
    edit_send_text: HWND,
    list_peers: HWND,
    btn_scan: HWND,
    btn_send: HWND,

    // Tab 1: Transfers
    list_history: HWND,
    btn_open_file: HWND,
    btn_show_folder: HWND,
    btn_copy_text: HWND,

    // Tab 2: Settings
    edit_device_name: HWND,
    combo_visibility: HWND,
    chk_auto_accept: HWND,
    edit_download: HWND,
    edit_port: HWND,
    chk_autostart: HWND,
    chk_shell_menu: HWND,
    chk_start_min: HWND,
    chk_close_tray: HWND,

    // Bottom status bar & muted label registry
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
    staged_files: Vec<PathBuf>,
    peers: Vec<DiscoveredPeer>,
    discovering: bool,
    active_tab: usize,
    cmd_tx: UnboundedSender<ServiceCommand>,
    event_queue: Arc<Mutex<VecDeque<UiEvent>>>,
    controls: Controls,
    popup: ConsentPopup,
    qr_window: QrWindow,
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
            UiEvent::PeerDiscovered(peer) => {
                let is_qr = peer.qr_match;
                let peer_for_send = peer.clone();
                upsert_peer(&mut self.peers, peer);
                self.refresh_peers_list();
                if is_qr {
                    self.qr_window.hide();
                    let has_files = !self.staged_files.is_empty();
                    let has_text = !get_window_text(self.controls.edit_send_text)
                        .trim()
                        .is_empty();
                    if has_files || has_text {
                        self.send_to_peer(peer_for_send);
                    }
                }
            }
            UiEvent::PeerRemoved { id } => {
                if remove_peer(&mut self.peers, &id) {
                    self.refresh_peers_list();
                }
            }
            UiEvent::DiscoveryStateChanged { active, qr_url } => {
                self.discovering = active;
                set_window_text(
                    self.controls.btn_scan,
                    if active { "Stop Scan" } else { "Scan" },
                );
                if let Some(url) = qr_url {
                    self.qr_window.show(&url);
                } else if !active {
                    self.qr_window.hide();
                }
            }
            UiEvent::SendError(msg) => {
                set_window_text(self.controls.lbl_status, &msg);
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
                TrayAction::SendFiles => {
                    let files = dialogs::pick_files(self.hwnd, "Select files to send");
                    if !files.is_empty() {
                        self.stage_incoming_files(files);
                        force_foreground(self.hwnd);
                    }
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
                    self.qr_window.hide();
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

    fn switch_tab(&mut self, idx: usize) {
        let prev = self.active_tab;
        self.active_tab = idx;

        unsafe {
            SendMessageW(
                self.controls.tab_ctrl,
                TCM_SETCURSEL,
                Some(WPARAM(idx)),
                Some(LPARAM(0)),
            );
        }

        let groups = [
            (0usize, &self.controls.tab_send_ctrls),
            (1usize, &self.controls.tab_transfers_ctrls),
            (2usize, &self.controls.tab_settings_ctrls),
        ];
        for (group_idx, ctrls) in groups {
            let cmd = if group_idx == idx { SW_SHOW } else { SW_HIDE };
            for &ctrl in ctrls {
                unsafe {
                    let _ = ShowWindow(ctrl, cmd);
                }
            }
        }

        unsafe {
            let _ = InvalidateRect(Some(self.controls.tab_ctrl), None, true);
        }

        if idx == 0 {
            if !self.discovering {
                self.send_cmd(ServiceCommand::StartDiscovery);
            }
        } else if prev == 0 {
            self.qr_window.hide();
            self.send_cmd(ServiceCommand::StopDiscovery);
        }
    }

    fn stage_incoming_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        merge_staged_files(&mut self.staged_files, files);
        self.switch_tab(0);
        self.refresh_staged_list();
        set_window_text(
            self.controls.lbl_status,
            &format!("{} file(s) staged to send.", self.staged_files.len()),
        );
    }

    fn send_to_peer(&mut self, peer: DiscoveredPeer) {
        if !self.staged_files.is_empty() {
            let files = self.staged_files.clone();
            self.staged_files.clear();
            self.refresh_staged_list();
            set_window_text(
                self.controls.lbl_status,
                &format!("Sending to {}...", peer.name),
            );
            self.send_cmd(ServiceCommand::SendFiles { peer, files });
            return;
        }

        let text = get_window_text(self.controls.edit_send_text);
        if !text.trim().is_empty() {
            set_window_text(self.controls.edit_send_text, "");
            set_window_text(
                self.controls.lbl_status,
                &format!("Sending to {}...", peer.name),
            );
            self.send_cmd(ServiceCommand::SendText { peer, text });
            return;
        }

        set_window_text(
            self.controls.lbl_status,
            "Add files or enter text to send first.",
        );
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
                let text = if t.phase == TransferPhase::WaitingForRemoteAccept {
                    match t.pin_code.as_deref().filter(|p| !p.is_empty()) {
                        Some(pin) => {
                            format!("Waiting for {} to accept (PIN {pin})...", t.peer_name)
                        }
                        None => format!("Waiting for {} to accept...", t.peer_name),
                    }
                } else {
                    let verb = match t.direction {
                        TransferDirection::Inbound => "Receiving from",
                        TransferDirection::Outbound => "Sending to",
                    };
                    if t.total_bytes > 0 {
                        format!(
                            "{verb} {}: {} ({} / {}) — {}%",
                            t.peer_name,
                            t.summary,
                            format_bytes(t.ack_bytes),
                            format_bytes(t.total_bytes),
                            t.percent
                        )
                    } else {
                        format!("{verb} {}: {}", t.peer_name, t.summary)
                    }
                };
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
        set_checkbox(self.controls.chk_shell_menu, self.config.shell_context_menu);
        set_checkbox(self.controls.chk_start_min, self.config.start_minimized);
        set_checkbox(self.controls.chk_close_tray, self.config.close_to_tray);
    }

    fn refresh_staged_list(&self) {
        let lv = self.controls.list_staged;
        unsafe {
            SendMessageW(lv, LVM_DELETEALLITEMS, Some(WPARAM(0)), Some(LPARAM(0)));
        }

        for (i, path) in self.staged_files.iter().enumerate() {
            let name = display_file_name(&path.to_string_lossy());
            let size = std::fs::metadata(path)
                .map(|m| format_bytes(m.len()))
                .unwrap_or_else(|_| "—".to_string());
            let mut name_wide = to_wide(&name);
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: i as i32,
                iSubItem: 0,
                pszText: PWSTR(name_wide.as_mut_ptr()),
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
            set_lv_subitem(lv, i as i32, 1, &size);
        }

        self.update_staged_buttons();
    }

    fn update_staged_buttons(&self) {
        let has_sel = selected_lv_index(self.controls.list_staged).is_some();
        set_enabled(self.controls.btn_remove_file, has_sel);
        set_enabled(self.controls.btn_clear_files, !self.staged_files.is_empty());
    }

    fn refresh_peers_list(&self) {
        let lv = self.controls.list_peers;
        let prev_selected_id = selected_lv_index(lv)
            .and_then(|i| self.peers.get(i))
            .map(|p| p.id.clone());

        unsafe {
            SendMessageW(lv, LVM_DELETEALLITEMS, Some(WPARAM(0)), Some(LPARAM(0)));
        }

        for (i, peer) in self.peers.iter().enumerate() {
            let mut name_wide = to_wide(&peer.name);
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: i as i32,
                iSubItem: 0,
                pszText: PWSTR(name_wide.as_mut_ptr()),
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
            set_lv_subitem(lv, i as i32, 1, device_type_label(peer.device_type.clone()));
            let addr_text = if peer.qr_match {
                format!("{} (QR)", peer.addr)
            } else {
                peer.addr.clone()
            };
            set_lv_subitem(lv, i as i32, 2, &addr_text);

            if prev_selected_id.as_deref() == Some(peer.id.as_str()) {
                let sel_flags = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
                let sel = LVITEMW {
                    state: sel_flags,
                    stateMask: sel_flags,
                    ..Default::default()
                };
                unsafe {
                    SendMessageW(
                        lv,
                        LVM_SETITEMSTATE,
                        Some(WPARAM(i)),
                        Some(LPARAM(&sel as *const LVITEMW as isize)),
                    );
                }
            }
        }

        self.update_peer_buttons();
    }

    fn update_peer_buttons(&self) {
        let has_sel = selected_lv_index(self.controls.list_peers).is_some();
        set_enabled(self.controls.btn_send, has_sel);
    }

    fn refresh_history_list(&self) {
        let lv = self.controls.list_history;
        unsafe {
            SendMessageW(lv, LVM_DELETEALLITEMS, Some(WPARAM(0)), Some(LPARAM(0)));
        }

        for (i, rec) in self.history.iter().enumerate() {
            let dir_str = match rec.direction {
                TransferDirection::Inbound => "↓",
                TransferDirection::Outbound => "↑",
            };
            let mut dir_wide = to_wide(dir_str);
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: i as i32,
                iSubItem: 0,
                pszText: PWSTR(dir_wide.as_mut_ptr()),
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

            set_lv_subitem(lv, i as i32, 1, &rec.timestamp);
            set_lv_subitem(lv, i as i32, 2, &rec.peer_name);
            set_lv_subitem(lv, i as i32, 3, &rec.summary);
            set_lv_subitem(lv, i as i32, 4, &rec.status);
        }

        self.update_history_buttons();
    }

    fn update_history_buttons(&self) {
        let (has_file, has_text) = selected_lv_index(self.controls.list_history)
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
        if let Some(TransferKind::Files(files)) = selected_lv_index(self.controls.list_history)
            .and_then(|i| self.history.get(i))
            .map(|r| &r.kind)
        {
            if let Some(first) = files.first() {
                dialogs::open_path(first);
            }
        }
    }

    fn handle_show_folder(&self) {
        if let Some(TransferKind::Files(files)) = selected_lv_index(self.controls.list_history)
            .and_then(|i| self.history.get(i))
            .map(|r| &r.kind)
        {
            if let Some(first) = files.first() {
                dialogs::reveal_in_explorer(first);
            }
        }
    }

    fn handle_copy_text(&mut self) {
        if let Some(TransferKind::Text(text)) = selected_lv_index(self.controls.list_history)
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
        let next_shell_menu = get_checkbox(self.controls.chk_shell_menu);
        let next_start_min = get_checkbox(self.controls.chk_start_min);
        let next_close_tray = get_checkbox(self.controls.chk_close_tray);

        let port_changed = next_port_changed(self.config.port, parsed_port);
        let name_changed = self.config.device_name != next_name;
        let vis_changed = self.config.visibility != next_vis;
        let dl_changed = self.config.download_path != next_dl;
        let auto_accept_changed = self.config.auto_accept != next_auto_accept;
        let autostart_changed = self.config.autostart != next_autostart;
        let shell_menu_changed = self.config.shell_context_menu != next_shell_menu;

        self.config.device_name = next_name.clone();
        self.config.visibility = next_vis;
        self.config.auto_accept = next_auto_accept;
        self.config.download_path = next_dl;
        self.config.port = parsed_port;
        self.config.autostart = next_autostart;
        self.config.shell_context_menu = next_shell_menu;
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
                    w!("rqs-lite"),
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

        if shell_menu_changed {
            if let Err(e) = shell_menu::set_enabled(next_shell_menu) {
                log::warn!("Failed to update Explorer context menu: {e}");
                set_window_text(
                    self.controls.lbl_status,
                    &format!("Saved (context menu registry error: {e})"),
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
            (ID_BTN_ADD_FILES, BN_CLICKED) => {
                let files = dialogs::pick_files(self.hwnd, "Select files to send");
                if !files.is_empty() {
                    merge_staged_files(&mut self.staged_files, files);
                    self.refresh_staged_list();
                }
            }
            (ID_BTN_REMOVE_FILE, BN_CLICKED) => {
                if let Some(idx) = selected_lv_index(self.controls.list_staged) {
                    if idx < self.staged_files.len() {
                        self.staged_files.remove(idx);
                        self.refresh_staged_list();
                    }
                }
            }
            (ID_BTN_CLEAR_FILES, BN_CLICKED) => {
                self.staged_files.clear();
                self.refresh_staged_list();
            }
            (ID_BTN_PASTE_TEXT, BN_CLICKED) => {
                if let Some(text) = dialogs::read_clipboard_text(self.hwnd) {
                    set_window_text(self.controls.edit_send_text, &text);
                    set_window_text(self.controls.lbl_status, "Pasted text from clipboard.");
                } else {
                    set_window_text(self.controls.lbl_status, "Clipboard has no text.");
                }
            }
            (ID_BTN_SCAN, BN_CLICKED) => {
                if self.discovering {
                    self.qr_window.hide();
                    self.send_cmd(ServiceCommand::StopDiscovery);
                } else {
                    self.send_cmd(ServiceCommand::StartDiscovery);
                }
            }
            (ID_BTN_QR, BN_CLICKED) => {
                self.send_cmd(ServiceCommand::StartQrDiscovery);
            }
            (ID_BTN_SEND, BN_CLICKED) => {
                if let Some(peer) = selected_lv_index(self.controls.list_peers)
                    .and_then(|i| self.peers.get(i).cloned())
                {
                    self.send_to_peer(peer);
                } else {
                    set_window_text(self.controls.lbl_status, "Select a nearby device first.");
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

    fn handle_notify(&mut self, lparam: LPARAM) {
        if lparam.0 == 0 {
            return;
        }
        let nmhdr = unsafe { &*(lparam.0 as *const NMHDR) };
        let id = nmhdr.idFrom as isize;

        match id {
            ID_TAB_CONTROL => {
                if nmhdr.code == TCN_SELCHANGE {
                    let cur = unsafe {
                        SendMessageW(
                            self.controls.tab_ctrl,
                            TCM_GETCURSEL,
                            Some(WPARAM(0)),
                            Some(LPARAM(0)),
                        )
                    };
                    if cur.0 >= 0 {
                        self.switch_tab(cur.0 as usize);
                    }
                }
            }
            ID_LIST_STAGED => {
                if nmhdr.code == LVN_ITEMCHANGED {
                    self.update_staged_buttons();
                }
            }
            ID_LIST_PEERS => {
                if nmhdr.code == LVN_ITEMCHANGED {
                    self.update_peer_buttons();
                } else if nmhdr.code == NM_DBLCLK {
                    if let Some(peer) = selected_lv_index(self.controls.list_peers)
                        .and_then(|i| self.peers.get(i).cloned())
                    {
                        self.send_to_peer(peer);
                    }
                }
            }
            ID_LIST_HISTORY => {
                if nmhdr.code == LVN_ITEMCHANGED {
                    self.update_history_buttons();
                } else if nmhdr.code == NM_DBLCLK {
                    if let Some(rec) = selected_lv_index(self.controls.list_history)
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
                                    set_window_text(
                                        self.controls.lbl_status,
                                        "Copied text to clipboard.",
                                    );
                                }
                            }
                            TransferKind::Other => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_drop_files(&mut self, hdrop: HDROP) {
        let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
        let mut paths = Vec::with_capacity(count as usize);
        for i in 0..count {
            let len = unsafe { DragQueryFileW(hdrop, i, None) };
            if len > 0 {
                let mut buf = vec![0u16; len as usize + 1];
                let copied = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) };
                if copied > 0 {
                    paths.push(PathBuf::from(String::from_utf16_lossy(
                        &buf[..copied as usize],
                    )));
                }
            }
        }
        unsafe {
            DragFinish(hdrop);
        }
        if !paths.is_empty() {
            self.stage_incoming_files(paths);
        }
    }

    fn handle_copy_data(&mut self, lparam: LPARAM) -> bool {
        if lparam.0 == 0 {
            return false;
        }
        let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
        if cds.dwData != COPYDATA_TAG_FILES {
            return false;
        }
        let byte_len = cds.cbData as usize;
        if cds.lpData.is_null() || byte_len == 0 || byte_len > MAX_COPYDATA_BYTES {
            return true;
        }
        let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, byte_len) };
        let text = String::from_utf8_lossy(bytes);
        let paths: Vec<PathBuf> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        self.stage_incoming_files(paths);
        force_foreground(self.hwnd);
        true
    }

    fn cleanup_fonts(&mut self) {
        for font in [
            &mut self.font_regular,
            &mut self.font_semibold,
            &mut self.font_title,
        ] {
            if !font.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(font.0));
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

fn selected_lv_index(lv: HWND) -> Option<usize> {
    let idx = unsafe {
        SendMessageW(
            lv,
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

fn insert_tab(tab: HWND, index: i32, title: &str) {
    let mut wide = to_wide(title);
    let item = TCITEMW {
        mask: TCIF_TEXT,
        pszText: PWSTR(wide.as_mut_ptr()),
        ..Default::default()
    };
    unsafe {
        SendMessageW(
            tab,
            TCM_INSERTITEMW,
            Some(WPARAM(index as usize)),
            Some(LPARAM(&item as *const TCITEMW as isize)),
        );
    }
}

#[allow(clippy::too_many_arguments)]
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

#[allow(clippy::too_many_arguments)]
fn create_listview(
    parent: HWND,
    hinstance: HINSTANCE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: isize,
    font: HFONT,
) -> Result<HWND> {
    let lv = unsafe {
        CreateWindowExW(
            WS_EX_CLIENTEDGE,
            WC_LISTVIEWW,
            PCWSTR::null(),
            WINDOW_STYLE(
                WS_CHILD.0
                    | WS_TABSTOP.0
                    | WS_BORDER.0
                    | LVS_REPORT
                    | LVS_SINGLESEL
                    | LVS_SHOWSELALWAYS,
            ),
            x,
            y,
            w,
            h,
            Some(parent),
            Some(HMENU(id as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        )
    }
    .context("creating list view")?;
    set_control_font(lv, font);
    unsafe {
        SendMessageW(
            lv,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            Some(WPARAM(LVS_EX_FULLROWSELECT as usize)),
            Some(LPARAM(LVS_EX_FULLROWSELECT as isize)),
        );
    }
    Ok(lv)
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

    // Persistent top styles (visible)
    let top_lbl_style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_LEFT | SS_NOPREFIX);
    let top_lbl_ellipsis =
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_LEFT | SS_NOPREFIX | SS_ENDELLIPSIS);
    let top_btn_style =
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_PUSHBUTTON as u32);

    // Tab child styles (visibility toggled by `switch_tab`)
    let lbl_style = WINDOW_STYLE(WS_CHILD.0 | SS_LEFT | SS_NOPREFIX);
    let lbl_ellipsis = WINDOW_STYLE(WS_CHILD.0 | SS_LEFT | SS_NOPREFIX | SS_ENDELLIPSIS);
    let btn_style = WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | BS_PUSHBUTTON as u32);
    let def_btn_style = WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32);
    let chk_style = WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32);
    let edit_style = WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32);

    let mut muted_labels = Vec::new();
    let mut tab_send_ctrls = Vec::new();
    let mut tab_transfers_ctrls = Vec::new();
    let mut tab_settings_ctrls = Vec::new();

    // --- 1. Persistent Top Section (y: 12..64) ---
    let lbl_banner_title = create_child(
        hwnd,
        hinstance,
        "STATIC",
        MAIN_WINDOW_TITLE,
        WINDOW_EX_STYLE(0),
        top_lbl_ellipsis,
        s(PAD),
        s(12),
        s(CONTENT_W - 118),
        s(26),
        0,
        font_title,
    )?;
    let lbl_banner_sub = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "",
        WINDOW_EX_STYLE(0),
        top_lbl_ellipsis,
        s(PAD),
        s(40),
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
        top_btn_style,
        s(CLIENT_W - PAD - 108),
        s(20),
        s(108),
        s(30),
        ID_BTN_REANNOUNCE,
        font_regular,
    )?;

    // --- 2. Persistent Active Transfer Bar (y: 72..132) ---
    let _h_transfer = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Active transfer",
        WINDOW_EX_STYLE(0),
        top_lbl_style,
        s(PAD),
        s(72),
        s(CONTENT_W),
        s(18),
        0,
        font_semibold,
    )?;

    let lbl_transfer = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "No active transfer",
        WINDOW_EX_STYLE(0),
        top_lbl_ellipsis,
        s(PAD),
        s(92),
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
            s(112),
            s(CONTENT_W - 92),
            s(18),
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
        top_btn_style,
        s(CLIENT_W - PAD - 82),
        s(109),
        s(82),
        s(24),
        ID_BTN_CANCEL,
        font_regular,
    )?;
    set_enabled(btn_cancel, false);

    // --- 3. Tab Control (y: 144..560) ---
    let tab_ctrl = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            WC_TABCONTROLW,
            PCWSTR::null(),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0 | WS_TABSTOP.0),
            s(PAD),
            s(144),
            s(CONTENT_W),
            s(416),
            Some(hwnd),
            Some(HMENU(ID_TAB_CONTROL as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        )
    }
    .context("creating tab control")?;
    set_control_font(tab_ctrl, font_regular);
    insert_tab(tab_ctrl, 0, "Send");
    insert_tab(tab_ctrl, 1, "Transfers");
    insert_tab(tab_ctrl, 2, "Settings");

    // --- Tab 0: Send ---
    let lbl_staged_hdr = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Files to send",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(180),
        s(110),
        s(18),
        0,
        font_semibold,
    )?;
    tab_send_ctrls.push(lbl_staged_hdr);

    let lbl_drop_hint = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Drag & drop files anywhere on this window",
        WINDOW_EX_STYLE(0),
        lbl_ellipsis,
        s(TAB_X + 114),
        s(180),
        s(TAB_W - 114),
        s(18),
        0,
        font_regular,
    )?;
    muted_labels.push(lbl_drop_hint);
    tab_send_ctrls.push(lbl_drop_hint);

    let list_staged = create_listview(
        hwnd,
        hinstance,
        s(TAB_X),
        s(200),
        s(TAB_W),
        s(92),
        ID_LIST_STAGED,
        font_regular,
    )?;
    insert_lv_column(list_staged, 0, "File", s(360));
    insert_lv_column(list_staged, 1, "Size", s(100));
    tab_send_ctrls.push(list_staged);

    let btn_add_files = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Add Files...",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X),
        s(298),
        s(96),
        s(26),
        ID_BTN_ADD_FILES,
        font_regular,
    )?;
    tab_send_ctrls.push(btn_add_files);

    let btn_remove_file = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Remove",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + 104),
        s(298),
        s(80),
        s(26),
        ID_BTN_REMOVE_FILE,
        font_regular,
    )?;
    set_enabled(btn_remove_file, false);
    tab_send_ctrls.push(btn_remove_file);

    let btn_clear_files = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Clear",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + 192),
        s(298),
        s(72),
        s(26),
        ID_BTN_CLEAR_FILES,
        font_regular,
    )?;
    set_enabled(btn_clear_files, false);
    tab_send_ctrls.push(btn_clear_files);

    let lbl_send_text = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Text / Link:",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(336),
        s(76),
        s(20),
        0,
        font_regular,
    )?;
    tab_send_ctrls.push(lbl_send_text);

    let edit_send_text = create_child(
        hwnd,
        hinstance,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        edit_style,
        s(TAB_X + 80),
        s(333),
        s(TAB_W - 158),
        s(24),
        ID_EDIT_SEND_TEXT,
        font_regular,
    )?;
    tab_send_ctrls.push(edit_send_text);

    let btn_paste_text = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Paste",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + TAB_W - 70),
        s(332),
        s(70),
        s(26),
        ID_BTN_PASTE_TEXT,
        font_regular,
    )?;
    tab_send_ctrls.push(btn_paste_text);

    let lbl_peers_hdr = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Nearby devices",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(368),
        s(TAB_W),
        s(18),
        0,
        font_semibold,
    )?;
    tab_send_ctrls.push(lbl_peers_hdr);

    let list_peers = create_listview(
        hwnd,
        hinstance,
        s(TAB_X),
        s(388),
        s(TAB_W),
        s(100),
        ID_LIST_PEERS,
        font_regular,
    )?;
    insert_lv_column(list_peers, 0, "Device", s(190));
    insert_lv_column(list_peers, 1, "Type", s(84));
    insert_lv_column(list_peers, 2, "Address", s(186));
    tab_send_ctrls.push(list_peers);

    let btn_scan = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Scan",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X),
        s(494),
        s(96),
        s(28),
        ID_BTN_SCAN,
        font_regular,
    )?;
    tab_send_ctrls.push(btn_scan);

    let btn_qr = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Show QR Code",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + 104),
        s(494),
        s(112),
        s(28),
        ID_BTN_QR,
        font_regular,
    )?;
    tab_send_ctrls.push(btn_qr);

    let btn_send = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Send",
        WINDOW_EX_STYLE(0),
        def_btn_style,
        s(TAB_X + TAB_W - 96),
        s(494),
        s(96),
        s(28),
        ID_BTN_SEND,
        font_regular,
    )?;
    set_enabled(btn_send, false);
    tab_send_ctrls.push(btn_send);

    let lbl_send_tip = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Tip: Open Quick Share → Receive on your phone, or click Show QR Code if hidden.",
        WINDOW_EX_STYLE(0),
        lbl_ellipsis,
        s(TAB_X),
        s(528),
        s(TAB_W),
        s(18),
        0,
        font_regular,
    )?;
    muted_labels.push(lbl_send_tip);
    tab_send_ctrls.push(lbl_send_tip);

    // --- Tab 1: Transfers ---
    let lbl_recent_hdr = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Recent transfers",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(180),
        s(TAB_W),
        s(18),
        0,
        font_semibold,
    )?;
    tab_transfers_ctrls.push(lbl_recent_hdr);

    let list_history = create_listview(
        hwnd,
        hinstance,
        s(TAB_X),
        s(202),
        s(TAB_W),
        s(306),
        ID_LIST_HISTORY,
        font_regular,
    )?;
    insert_lv_column(list_history, 0, "Dir", s(36));
    insert_lv_column(list_history, 1, "Time", s(66));
    insert_lv_column(list_history, 2, "Device", s(108));
    insert_lv_column(list_history, 3, "Item", s(162));
    insert_lv_column(list_history, 4, "Status", s(92));
    tab_transfers_ctrls.push(list_history);

    let btn_open_file = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Open File",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X),
        s(516),
        s(96),
        s(28),
        ID_BTN_OPEN_FILE,
        font_regular,
    )?;
    set_enabled(btn_open_file, false);
    tab_transfers_ctrls.push(btn_open_file);

    let btn_show_folder = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Show Folder",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + 104),
        s(516),
        s(100),
        s(28),
        ID_BTN_SHOW_FOLDER,
        font_regular,
    )?;
    set_enabled(btn_show_folder, false);
    tab_transfers_ctrls.push(btn_show_folder);

    let btn_copy_text = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Copy Text",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + 212),
        s(516),
        s(96),
        s(28),
        ID_BTN_COPY_TEXT,
        font_regular,
    )?;
    set_enabled(btn_copy_text, false);
    tab_transfers_ctrls.push(btn_copy_text);

    // --- Tab 2: Settings ---
    let field_x = s(TAB_X + 128);
    let field_w = s(TAB_W - 128);

    let l_name = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Device name:",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(187),
        s(122),
        s(20),
        0,
        font_regular,
    )?;
    tab_settings_ctrls.push(l_name);

    let edit_device_name = create_child(
        hwnd,
        hinstance,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        edit_style,
        field_x,
        s(184),
        field_w,
        s(24),
        ID_EDIT_DEVICE_NAME,
        font_regular,
    )?;
    tab_settings_ctrls.push(edit_device_name);

    let l_vis = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Visibility:",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(221),
        s(122),
        s(20),
        0,
        font_regular,
    )?;
    tab_settings_ctrls.push(l_vis);

    let combo_visibility = create_child(
        hwnd,
        hinstance,
        "COMBOBOX",
        "",
        WINDOW_EX_STYLE(0),
        WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32),
        field_x,
        s(218),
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
    tab_settings_ctrls.push(combo_visibility);

    let chk_auto_accept = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Auto-accept incoming transfers",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(TAB_X),
        s(252),
        s(TAB_W),
        s(22),
        ID_CHK_AUTO_ACCEPT,
        font_regular,
    )?;
    tab_settings_ctrls.push(chk_auto_accept);

    let l_dl = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Download folder:",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(282),
        s(TAB_W),
        s(18),
        0,
        font_regular,
    )?;
    tab_settings_ctrls.push(l_dl);

    let edit_download = create_child(
        hwnd,
        hinstance,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        edit_style,
        s(TAB_X),
        s(302),
        s(TAB_W - 216),
        s(24),
        ID_EDIT_DOWNLOAD,
        font_regular,
    )?;
    tab_settings_ctrls.push(edit_download);

    let btn_browse = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Browse...",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + TAB_W - 210),
        s(301),
        s(72),
        s(26),
        ID_BTN_BROWSE,
        font_regular,
    )?;
    tab_settings_ctrls.push(btn_browse);

    let btn_open_dl = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Open",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + TAB_W - 132),
        s(301),
        s(62),
        s(26),
        ID_BTN_OPEN_DL,
        font_regular,
    )?;
    tab_settings_ctrls.push(btn_open_dl);

    let btn_reset_dl = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Reset",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + TAB_W - 64),
        s(301),
        s(64),
        s(26),
        ID_BTN_RESET_DL,
        font_regular,
    )?;
    tab_settings_ctrls.push(btn_reset_dl);

    let l_port = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "Fixed port (optional):",
        WINDOW_EX_STYLE(0),
        lbl_style,
        s(TAB_X),
        s(341),
        s(122),
        s(20),
        0,
        font_regular,
    )?;
    tab_settings_ctrls.push(l_port);

    let edit_port = create_child(
        hwnd,
        hinstance,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        WINDOW_STYLE(edit_style.0 | ES_NUMBER as u32),
        field_x,
        s(338),
        s(96),
        s(24),
        ID_EDIT_PORT,
        font_regular,
    )?;
    tab_settings_ctrls.push(edit_port);

    let l_port_hint = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "1-65535 (blank = auto)",
        WINDOW_EX_STYLE(0),
        lbl_style,
        field_x + s(106),
        s(341),
        s(250),
        s(20),
        0,
        font_regular,
    )?;
    muted_labels.push(l_port_hint);
    tab_settings_ctrls.push(l_port_hint);

    let chk_autostart = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Run at Windows startup",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(TAB_X),
        s(374),
        s(226),
        s(22),
        ID_CHK_AUTOSTART,
        font_regular,
    )?;
    tab_settings_ctrls.push(chk_autostart);

    let chk_start_min = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Start minimized to tray",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(TAB_X + 238),
        s(374),
        s(246),
        s(22),
        ID_CHK_START_MIN,
        font_regular,
    )?;
    tab_settings_ctrls.push(chk_start_min);

    let chk_close_tray = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Close button minimizes to tray",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(TAB_X),
        s(400),
        s(TAB_W),
        s(22),
        ID_CHK_CLOSE_TRAY,
        font_regular,
    )?;
    tab_settings_ctrls.push(chk_close_tray);

    let chk_shell_menu = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Right-click menu: Send to nearby devices",
        WINDOW_EX_STYLE(0),
        chk_style,
        s(TAB_X),
        s(426),
        s(TAB_W),
        s(22),
        ID_CHK_SHELL_MENU,
        font_regular,
    )?;
    tab_settings_ctrls.push(chk_shell_menu);

    let btn_save = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Save Settings",
        WINDOW_EX_STYLE(0),
        def_btn_style,
        s(TAB_X),
        s(514),
        s(120),
        s(30),
        ID_BTN_SAVE,
        font_regular,
    )?;
    tab_settings_ctrls.push(btn_save);

    let btn_open_log = create_child(
        hwnd,
        hinstance,
        "BUTTON",
        "Open Log File",
        WINDOW_EX_STYLE(0),
        btn_style,
        s(TAB_X + 130),
        s(514),
        s(116),
        s(30),
        ID_BTN_OPEN_LOG,
        font_regular,
    )?;
    tab_settings_ctrls.push(btn_open_log);

    // Keep the tab control behind all tab-page sibling controls in Z-order.
    if let Err(e) = unsafe {
        SetWindowPos(
            tab_ctrl,
            Some(HWND_BOTTOM),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    } {
        log::debug!("SetWindowPos(HWND_BOTTOM) for tab control failed: {e}");
    }

    // --- 4. Bottom Status Bar (y: 568..592) ---
    let lbl_status = create_child(
        hwnd,
        hinstance,
        "STATIC",
        "",
        WINDOW_EX_STYLE(0),
        top_lbl_ellipsis,
        s(PAD),
        s(570),
        s(CONTENT_W),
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
        tab_ctrl,
        tab_send_ctrls,
        tab_transfers_ctrls,
        tab_settings_ctrls,
        list_staged,
        btn_remove_file,
        btn_clear_files,
        edit_send_text,
        list_peers,
        btn_scan,
        btn_send,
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
        chk_shell_menu,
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
        dwICC: ICC_WIN95_CLASSES | ICC_PROGRESS_CLASS | ICC_LISTVIEW_CLASSES | ICC_TAB_CLASSES,
    };
    let ok = unsafe { InitCommonControlsEx(&icce) };
    if !ok.as_bool() {
        log::warn!("InitCommonControlsEx returned false");
    }

    let hmodule = unsafe { GetModuleHandleW(None) }.context("getting module handle")?;
    let hinstance: HINSTANCE = hmodule.into();

    let class_wide = to_wide(MAIN_WINDOW_CLASS);
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    #[allow(clippy::manual_dangling_ptr)]
    let app_icon = unsafe { LoadIconW(Some(hinstance), PCWSTR(1usize as *const u16)) }
        .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
        .unwrap_or_default();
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

    unsafe {
        DragAcceptFiles(hwnd, true);
    }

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
    let qr_window = QrWindow::new(hinstance, hwnd, cmd_tx.clone())?;
    let tray = TrayController::new(hwnd, initial.config.visibility, initial.config.auto_accept)?;
    let event_queue = Arc::new(Mutex::new(VecDeque::new()));

    let start_minimized = initial.config.start_minimized;
    let has_launch_files = !initial.launch_files.is_empty();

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
        staged_files: Vec::new(),
        peers: Vec::new(),
        discovering: false,
        active_tab: 1,
        cmd_tx,
        event_queue: Arc::clone(&event_queue),
        controls,
        popup,
        qr_window,
        tray,
        font_regular,
        font_semibold,
        font_title,
        shutting_down: false,
    });

    if has_launch_files {
        merge_staged_files(&mut state.staged_files, initial.launch_files);
    }

    state.populate_settings_controls();
    state.update_banner_ui();
    state.update_transfer_ui();
    state.refresh_staged_list();
    state.refresh_peers_list();
    state.refresh_history_list();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut AppState) as isize);
    }

    let handle = UiHandle {
        hwnd_raw: hwnd.0 as isize,
        queue: event_queue,
    };
    on_handle_ready(handle);

    if has_launch_files {
        state.switch_tab(0);
        force_foreground(hwnd);
        unsafe {
            let _ = UpdateWindow(hwnd);
        }
    } else {
        state.switch_tab(1);
        if start_minimized {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        } else {
            force_foreground(hwnd);
            unsafe {
                let _ = UpdateWindow(hwnd);
            }
        }
    }

    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if !ret.as_bool() {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    state.qr_window.destroy();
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
        WM_DROPFILES => {
            if !state_ptr.is_null() {
                let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
                unsafe {
                    (*state_ptr).handle_drop_files(hdrop);
                }
            }
            LRESULT(0)
        }
        WM_COPYDATA => {
            let handled = if !state_ptr.is_null() {
                unsafe { (*state_ptr).handle_copy_data(lparam) }
            } else {
                false
            };
            LRESULT(isize::from(handled))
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
                    state.qr_window.hide();
                    state.send_cmd(ServiceCommand::StopDiscovery);
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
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
