#[cfg(target_os = "windows")]
pub mod autostart;
#[cfg(target_os = "windows")]
pub mod dialogs;
#[cfg(target_os = "windows")]
pub mod ipc;
#[cfg(target_os = "windows")]
pub mod popup;
#[cfg(target_os = "windows")]
pub mod shell_menu;
#[cfg(target_os = "windows")]
pub mod tray;
#[cfg(target_os = "windows")]
mod ui;

#[cfg(target_os = "windows")]
pub use ipc::{SingleInstanceGuard, UiHandle};
#[cfg(target_os = "windows")]
pub use ui::run_app;

#[cfg(target_os = "windows")]
pub(crate) mod common {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateFontW, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
        FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HFONT, OUT_DEFAULT_PRECIS,
    };
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, SendMessageW, SetForegroundWindow, SetWindowTextW,
        ShowWindow, SW_RESTORE, SW_SHOW, WM_APP, WM_SETFONT,
    };

    pub const MAIN_WINDOW_CLASS: &str = "RQuickShareLiteMainWindow";
    pub const MAIN_WINDOW_TITLE: &str = "rqs-lite";
    pub const POPUP_WINDOW_CLASS: &str = "RQuickShareLiteConsentPopup";
    pub const COPYDATA_TAG_FILES: usize = 0x5251_5346;

    #[allow(dead_code)]
    pub const WM_APP_UI_EVENT: u32 = WM_APP + 1;
    pub const WM_APP_TRAY_EVENT: u32 = WM_APP + 2;
    pub const WM_APP_SHOW_WINDOW: u32 = WM_APP + 3;
    pub const WM_APP_HELPER_EVENT: u32 = WM_APP + 4;
    pub const WM_APP_HELPER_QUIT: u32 = WM_APP + 5;

    // Win32 static control styles (defined in Win32_System_SystemServices,
    // which is not enabled as a separate windows crate feature).
    pub const SS_LEFT: u32 = 0x0;
    #[allow(dead_code)]
    pub const SS_CENTER: u32 = 0x1;
    pub const SS_NOPREFIX: u32 = 0x80;
    pub const SS_ENDELLIPSIS: u32 = 0x4000;

    pub fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn scale(px: i32, dpi: u32) -> i32 {
        (px * dpi as i32 + 48) / 96
    }

    pub fn create_ui_font(dpi: u32, point_size: i32, semibold: bool) -> HFONT {
        // Negative height selects character height matched to logical point size.
        let height = -((point_size * dpi as i32 + 36) / 72);
        let weight = if semibold { FW_SEMIBOLD } else { FW_NORMAL };
        let face = to_wide("Segoe UI");
        unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                weight.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        }
    }

    pub fn set_control_font(hwnd: HWND, font: HFONT) {
        if !font.is_invalid() {
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
    }

    pub fn set_window_text(hwnd: HWND, text: &str) {
        let wide = to_wide(text);
        if let Err(e) = unsafe { SetWindowTextW(hwnd, PCWSTR(wide.as_ptr())) } {
            log::debug!("SetWindowTextW failed: {e}");
        }
    }

    #[allow(dead_code)]
    pub fn get_window_text(hwnd: HWND) -> String {
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }

    pub fn force_foreground(hwnd: HWND) {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }

            let fg = GetForegroundWindow();
            let fg_thread = if !fg.is_invalid() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let cur_thread = GetCurrentThreadId();
            let attached = fg_thread != 0
                && fg_thread != cur_thread
                && AttachThreadInput(cur_thread, fg_thread, true).as_bool();

            if let Err(e) = BringWindowToTop(hwnd) {
                log::debug!("BringWindowToTop failed: {e}");
            }
            let _ = SetForegroundWindow(hwnd);

            if attached {
                let _ = AttachThreadInput(cur_thread, fg_thread, false);
            }
        }
    }

    #[allow(dead_code)]
    pub fn visibility_label(vis: rqs_lib::Visibility) -> &'static str {
        match vis {
            rqs_lib::Visibility::Visible => "Always visible",
            rqs_lib::Visibility::Temporarily => "Temporarily visible",
            rqs_lib::Visibility::Invisible => "Hidden",
        }
    }

    #[allow(dead_code)]
    pub fn device_type_label(dt: rqs_lib::DeviceType) -> &'static str {
        match dt {
            rqs_lib::DeviceType::Phone => "Phone",
            rqs_lib::DeviceType::Tablet => "Tablet",
            rqs_lib::DeviceType::Laptop => "Laptop",
            rqs_lib::DeviceType::Unknown => "Device",
        }
    }

    pub fn is_system_dark_mode() -> bool {
        let mut val: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        let err = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut val as *mut u32).cast()),
                Some(&mut size),
            )
        };
        if err != ERROR_SUCCESS || size != std::mem::size_of::<u32>() as u32 {
            return false;
        }
        val == 0
    }
}
