use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use rqs_lib::Visibility;
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowLongPtrW, IsWindowVisible, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetWindowLongPtrW, TranslateMessage, CW_USEDEFAULT, GWLP_USERDATA, MSG,
    WINDOW_EX_STYLE, WM_COPYDATA, WM_DESTROY, WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::state::{PendingRequest, ServiceCommand, UiEvent};

use super::common::{
    force_foreground, to_wide, COPYDATA_TAG_FILES, MAIN_WINDOW_CLASS, MAIN_WINDOW_TITLE,
    WM_APP_HELPER_EVENT, WM_APP_HELPER_QUIT, WM_APP_SHOW_WINDOW, WM_APP_TRAY_EVENT,
};
use super::dialogs;
use super::popup::ConsentPopup;
use super::tray::{TrayAction, TrayController};

const MAX_COPYDATA_BYTES: usize = 1024 * 1024;

/// Holds the named mutex that enforces a single running instance of rqs-lite.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Acquire the single-instance lock. If another instance is already running,
    /// forwards any `launch_files` via `WM_COPYDATA`, signals its helper window to
    /// surface the main window, and returns `None`.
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
                    if bytes.len() <= MAX_COPYDATA_BYTES {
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

#[derive(Debug, Clone)]
enum HelperEvent {
    RequestConsent(PendingRequest),
    DismissConsent(String),
    NearbyDeviceSharing,
    SyncVisibility(Visibility),
    SyncAutoAccept(bool),
}

/// Thread-safe handle bridging the Tokio service loop, the eframe UI, and the
/// background Win32 helper thread (tray icon, consent popup, single-instance IPC).
#[derive(Clone)]
pub struct UiHandle {
    queue: Arc<Mutex<VecDeque<UiEvent>>>,
    helper_queue: Arc<Mutex<VecDeque<HelperEvent>>>,
    egui_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
    main_hwnd: Arc<AtomicIsize>,
    helper_hwnd: Arc<AtomicIsize>,
    auto_accept: Arc<AtomicBool>,
    pub pending_auto_accept: Arc<Mutex<Option<bool>>>,
}

impl UiHandle {
    pub fn new(initial_auto_accept: bool) -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            helper_queue: Arc::new(Mutex::new(VecDeque::new())),
            egui_ctx: Arc::new(Mutex::new(None)),
            main_hwnd: Arc::new(AtomicIsize::new(0)),
            helper_hwnd: Arc::new(AtomicIsize::new(0)),
            auto_accept: Arc::new(AtomicBool::new(initial_auto_accept)),
            pending_auto_accept: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_egui_ctx(&self, ctx: eframe::egui::Context) {
        *self.egui_ctx.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx);
    }

    pub fn set_main_hwnd(&self, raw_hwnd: isize) {
        self.main_hwnd.store(raw_hwnd, Ordering::Release);
    }

    pub fn sync_visibility(&self, vis: Visibility) {
        self.post_helper(HelperEvent::SyncVisibility(vis));
    }

    pub fn sync_auto_accept(&self, enabled: bool) {
        self.auto_accept.store(enabled, Ordering::Relaxed);
        self.post_helper(HelperEvent::SyncAutoAccept(enabled));
    }

    pub fn post(&self, event: UiEvent) {
        let helper_evt = match &event {
            UiEvent::RequestConsent(req) => Some(HelperEvent::RequestConsent(req.clone())),
            UiEvent::DismissConsent { id } => Some(HelperEvent::DismissConsent(id.clone())),
            UiEvent::VisibilityChanged(vis) => Some(HelperEvent::SyncVisibility(*vis)),
            UiEvent::NearbyDeviceSharing => Some(HelperEvent::NearbyDeviceSharing),
            _ => None,
        };
        if let Some(evt) = helper_evt {
            self.post_helper(evt);
        }
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(event);
        self.request_egui_repaint();
    }

    pub fn drain_events(&self) -> Vec<UiEvent> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub fn take_auto_accept_update(&self) -> Option<bool> {
        self.pending_auto_accept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn wake_main_window(&self) {
        let raw = self.main_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            force_foreground(HWND(raw as *mut core::ffi::c_void));
        }
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(UiEvent::ShowWindow);
        self.request_egui_repaint();
    }

    fn post_helper(&self, event: HelperEvent) {
        self.helper_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(event);
        self.notify_helper();
    }

    fn notify_helper(&self) {
        let raw = self.helper_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut core::ffi::c_void);
            if let Err(e) =
                unsafe { PostMessageW(Some(hwnd), WM_APP_HELPER_EVENT, WPARAM(0), LPARAM(0)) }
            {
                log::debug!("PostMessageW(WM_APP_HELPER_EVENT) failed: {e}");
            }
        }
    }

    fn request_egui_repaint(&self) {
        let ctx = self
            .egui_ctx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    fn is_main_window_hidden(&self) -> bool {
        let raw = self.main_hwnd.load(Ordering::Acquire);
        raw == 0 || !unsafe { IsWindowVisible(HWND(raw as *mut core::ffi::c_void)).as_bool() }
    }
}

struct HelperState {
    ui_handle: UiHandle,
    cmd_tx: UnboundedSender<ServiceCommand>,
    tray: TrayController,
    popup: ConsentPopup,
    download_dir: Arc<Mutex<PathBuf>>,
    log_file: PathBuf,
}

/// Owns the dedicated Win32 thread running the hidden IPC window, system tray
/// controller, and background consent/nearby-alert popup.
pub struct Win32Helper {
    helper_hwnd: Arc<AtomicIsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Win32Helper {
    pub fn start(
        ui_handle: UiHandle,
        cmd_tx: UnboundedSender<ServiceCommand>,
        initial_vis: Visibility,
        initial_auto_accept: bool,
        download_dir: Arc<Mutex<PathBuf>>,
        log_file: PathBuf,
    ) -> Result<Self> {
        let helper_hwnd = Arc::clone(&ui_handle.helper_hwnd);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<()>>(1);

        let thread = std::thread::Builder::new()
            .name("rqs-win32-helper".to_string())
            .spawn(move || {
                let init = (|| -> Result<(HWND, *mut HelperState)> {
                    let hmodule = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW")?;
                    let hinstance = HINSTANCE(hmodule.0);

                    let class_wide = to_wide(MAIN_WINDOW_CLASS);
                    let wc = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(helper_wndproc),
                        hInstance: hinstance,
                        lpszClassName: PCWSTR(class_wide.as_ptr()),
                        ..Default::default()
                    };
                    unsafe {
                        RegisterClassExW(&wc);
                    }

                    let title_wide = to_wide(MAIN_WINDOW_TITLE);
                    let hwnd = unsafe {
                        CreateWindowExW(
                            WINDOW_EX_STYLE(0),
                            PCWSTR(class_wide.as_ptr()),
                            PCWSTR(title_wide.as_ptr()),
                            WS_OVERLAPPED,
                            CW_USEDEFAULT,
                            CW_USEDEFAULT,
                            0,
                            0,
                            None,
                            None,
                            Some(hinstance),
                            None,
                        )
                    }
                    .context("creating Win32 helper window")?;

                    let tray = match TrayController::new(hwnd, initial_vis, initial_auto_accept) {
                        Ok(t) => t,
                        Err(e) => {
                            let _ = unsafe { DestroyWindow(hwnd) };
                            return Err(e);
                        }
                    };

                    let popup = match ConsentPopup::new(hinstance, cmd_tx.clone()) {
                        Ok(p) => p,
                        Err(e) => {
                            drop(tray);
                            let _ = unsafe { DestroyWindow(hwnd) };
                            return Err(e);
                        }
                    };

                    let state = Box::new(HelperState {
                        ui_handle: ui_handle.clone(),
                        cmd_tx,
                        tray,
                        popup,
                        download_dir,
                        log_file,
                    });
                    let state_ptr = Box::into_raw(state);
                    unsafe {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
                    }

                    ui_handle
                        .helper_hwnd
                        .store(hwnd.0 as isize, Ordering::Release);
                    Ok((hwnd, state_ptr))
                })();

                let (hwnd, state_ptr) = match init {
                    Ok(v) => {
                        let _ = ready_tx.send(Ok(()));
                        v
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };

                // Flush any helper events queued before `helper_hwnd` was published.
                let has_pending = !ui_handle
                    .helper_queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_empty();
                if has_pending {
                    let _ = unsafe {
                        PostMessageW(Some(hwnd), WM_APP_HELPER_EVENT, WPARAM(0), LPARAM(0))
                    };
                }

                let mut msg = MSG::default();
                loop {
                    let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
                    if ret <= 0 {
                        if ret < 0 {
                            log::warn!("GetMessageW returned -1 in Win32 helper loop");
                        }
                        break;
                    }
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                ui_handle.helper_hwnd.store(0, Ordering::Release);
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(state_ptr));
                }
            })
            .context("spawning Win32 helper thread")?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                helper_hwnd,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(e) => {
                let _ = thread.join();
                Err(anyhow::anyhow!(
                    "Win32 helper thread exited prematurely: {e}"
                ))
            }
        }
    }
}

impl Drop for Win32Helper {
    fn drop(&mut self) {
        let raw = self.helper_hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            let hwnd = HWND(raw as *mut core::ffi::c_void);
            if let Err(e) =
                unsafe { PostMessageW(Some(hwnd), WM_APP_HELPER_QUIT, WPARAM(0), LPARAM(0)) }
            {
                log::debug!("PostMessageW(WM_APP_HELPER_QUIT) failed: {e}");
            }
        }
        if let Some(handle) = self.thread.take() {
            if let Err(e) = handle.join() {
                log::warn!("Win32 helper thread panicked during shutdown: {e:?}");
            }
        }
    }
}

unsafe extern "system" fn helper_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HelperState };
    match msg {
        WM_APP_TRAY_EVENT => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                let actions = state.tray.drain_actions();
                for action in actions {
                    match action {
                        TrayAction::OpenWindow => {
                            state.ui_handle.wake_main_window();
                            let _ = state.cmd_tx.send(ServiceCommand::Reannounce);
                        }
                        TrayAction::SendFiles => {
                            let files = dialogs::pick_files(hwnd, "Select files to send");
                            if !files.is_empty() {
                                state.ui_handle.post(UiEvent::StageFiles(files));
                                state.ui_handle.wake_main_window();
                            }
                        }
                        TrayAction::SetVisibility(v) => {
                            state.tray.set_visibility(v);
                            let _ = state.cmd_tx.send(ServiceCommand::SetVisibility(v));
                            state.ui_handle.post(UiEvent::VisibilityChanged(v));
                        }
                        TrayAction::ToggleAutoAccept => {
                            let enabled = state.tray.is_auto_accept_checked();
                            state
                                .ui_handle
                                .auto_accept
                                .store(enabled, Ordering::Relaxed);
                            *state
                                .ui_handle
                                .pending_auto_accept
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = Some(enabled);
                            state.ui_handle.request_egui_repaint();
                            let _ = state.cmd_tx.send(ServiceCommand::SetAutoAccept(enabled));
                            state.tray.set_auto_accept(enabled);
                        }
                        TrayAction::OpenDownloads => {
                            let dir = state
                                .download_dir
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            if let Err(e) = std::fs::create_dir_all(&dir) {
                                log::warn!(
                                    "Could not create downloads folder {}: {e}",
                                    dir.display()
                                );
                            }
                            dialogs::open_path(&dir);
                        }
                        TrayAction::OpenLog => {
                            dialogs::open_path(&state.log_file);
                        }
                        TrayAction::Quit => {
                            state.ui_handle.post(UiEvent::RequestQuit);
                            let _ = state.cmd_tx.send(ServiceCommand::Shutdown);
                            if unsafe { DestroyWindow(hwnd) }.is_err() {
                                unsafe {
                                    PostQuitMessage(0);
                                }
                            }
                            break;
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_COPYDATA => {
            if state_ptr.is_null() || lparam.0 == 0 {
                return LRESULT(0);
            }
            let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            if cds.dwData != COPYDATA_TAG_FILES {
                return LRESULT(0);
            }
            let byte_len = cds.cbData as usize;
            if !cds.lpData.is_null() && byte_len > 0 && byte_len <= MAX_COPYDATA_BYTES {
                let bytes =
                    unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, byte_len) };
                let text = String::from_utf8_lossy(bytes);
                let paths: Vec<PathBuf> = text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(PathBuf::from)
                    .collect();
                let state = unsafe { &mut *state_ptr };
                if !paths.is_empty() {
                    state.ui_handle.post(UiEvent::StageFiles(paths));
                }
                state.ui_handle.wake_main_window();
            }
            LRESULT(1)
        }
        WM_APP_SHOW_WINDOW => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                state.ui_handle.wake_main_window();
                let _ = state.cmd_tx.send(ServiceCommand::Reannounce);
            }
            LRESULT(0)
        }
        WM_APP_HELPER_EVENT => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                let events: Vec<HelperEvent> = state
                    .ui_handle
                    .helper_queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .drain(..)
                    .collect();
                for evt in events {
                    match evt {
                        HelperEvent::RequestConsent(req) => {
                            if state.ui_handle.is_main_window_hidden() {
                                state.popup.show(req);
                            }
                        }
                        HelperEvent::DismissConsent(id) => {
                            state.popup.dismiss(&id);
                        }
                        HelperEvent::NearbyDeviceSharing => {
                            if state.ui_handle.is_main_window_hidden() {
                                state.popup.show_nearby_alert();
                            }
                        }
                        HelperEvent::SyncVisibility(vis) => {
                            state.tray.set_visibility(vis);
                        }
                        HelperEvent::SyncAutoAccept(enabled) => {
                            state.tray.set_auto_accept(enabled);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_HELPER_QUIT => {
            if let Err(e) = unsafe { DestroyWindow(hwnd) } {
                log::debug!("DestroyWindow failed on WM_APP_HELPER_QUIT: {e}");
                unsafe {
                    PostQuitMessage(0);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
