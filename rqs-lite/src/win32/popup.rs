use anyhow::{Context, Result};
use rqs_lib::channel::ChannelAction;
use rqs_lib::Visibility;
use tokio::sync::mpsc::UnboundedSender;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, GetSysColorBrush, InvalidateRect, SetBkMode,
    SetTextColor, COLOR_WINDOW, HBRUSH, HDC, HFONT, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, LoadCursorW,
    LoadIconW, LoadImageW, RegisterClassExW, SendMessageW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, SystemParametersInfoW, BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HICON, HMENU, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IDC_ARROW,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED, SPI_GETWORKAREA, SWP_SHOWWINDOW,
    SW_HIDE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE,
    WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_SETICON, WNDCLASSEXW,
    WS_CAPTION, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE,
};

use crate::state::{PendingRequest, ServiceCommand};

use super::common::{
    create_ui_font, is_system_dark_mode, scale, set_control_font, set_window_text, to_wide,
    POPUP_WINDOW_CLASS, SS_ENDELLIPSIS, SS_LEFT, SS_NOPREFIX,
};

const ID_ACCEPT: isize = 101;
const ID_DECLINE: isize = 102;

const POPUP_CLIENT_W: i32 = 380;
const POPUP_CLIENT_H: i32 = 176;
const MARGIN: i32 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
enum PopupMode {
    Hidden,
    Consent(String),
    NearbyAlert,
}

#[derive(Clone, Copy)]
struct ThemePalette {
    bg: COLORREF,
    fg_primary: COLORREF,
    fg_secondary: COLORREF,
}

fn theme_palette(dark: bool) -> ThemePalette {
    if dark {
        // Dark: #1C2026 background, #F0F3F8 primary text, #A8B1BD secondary text
        ThemePalette {
            bg: COLORREF(0x0026_201C),
            fg_primary: COLORREF(0x00F8_F3F0),
            fg_secondary: COLORREF(0x00BD_B1A8),
        }
    } else {
        // Light: #FFFFFF background, #1F2329 primary text, #59636E secondary text
        ThemePalette {
            bg: COLORREF(0x00FF_FFFF),
            fg_primary: COLORREF(0x0029_231F),
            fg_secondary: COLORREF(0x006E_6359),
        }
    }
}

struct PopupState {
    cmd_tx: UnboundedSender<ServiceCommand>,
    mode: PopupMode,
    lbl_header: HWND,
    lbl_sender: HWND,
    lbl_summary: HWND,
    lbl_pin: HWND,
    btn_accept: HWND,
    btn_decline: HWND,
    font_regular: HFONT,
    font_semibold: HFONT,
    bg_brush: HBRUSH,
    dark_mode: bool,
    dpi: u32,
}

impl PopupState {
    fn apply_theme(&mut self, hwnd: HWND) {
        let dark = is_system_dark_mode();
        if self.bg_brush.is_invalid() || dark != self.dark_mode {
            let palette = theme_palette(dark);
            let new_brush = unsafe { CreateSolidBrush(palette.bg) };
            if !new_brush.is_invalid() {
                if !self.bg_brush.is_invalid() {
                    let deleted = unsafe { DeleteObject(HGDIOBJ(self.bg_brush.0)) };
                    if !deleted.as_bool() {
                        log::debug!("DeleteObject failed on old popup background brush");
                    }
                }
                self.bg_brush = new_brush;
                self.dark_mode = dark;
            }
        }
        let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
    }

    fn handle_primary(&mut self, hwnd: HWND) {
        match &self.mode {
            PopupMode::Consent(id) => {
                let id = id.clone();
                self.mode = PopupMode::Hidden;
                if let Err(e) = self.cmd_tx.send(ServiceCommand::RespondTransfer {
                    id,
                    action: ChannelAction::AcceptTransfer,
                }) {
                    log::warn!("Failed to send transfer accept: {e}");
                }
            }
            PopupMode::NearbyAlert => {
                self.mode = PopupMode::Hidden;
                if let Err(e) = self
                    .cmd_tx
                    .send(ServiceCommand::SetVisibility(Visibility::Temporarily))
                {
                    log::warn!("Failed to set temporary visibility: {e}");
                }
            }
            PopupMode::Hidden => {}
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }

    fn handle_secondary(&mut self, hwnd: HWND) {
        match &self.mode {
            PopupMode::Consent(id) => {
                let id = id.clone();
                self.mode = PopupMode::Hidden;
                if let Err(e) = self.cmd_tx.send(ServiceCommand::RespondTransfer {
                    id,
                    action: ChannelAction::RejectTransfer,
                }) {
                    log::warn!("Failed to send transfer response: {e}");
                }
            }
            PopupMode::NearbyAlert | PopupMode::Hidden => {
                self.mode = PopupMode::Hidden;
            }
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub struct ConsentPopup {
    hwnd: HWND,
    state: Box<PopupState>,
}

impl ConsentPopup {
    pub fn new(hinstance: HINSTANCE, cmd_tx: UnboundedSender<ServiceCommand>) -> Result<Self> {
        let class_wide = to_wide(POPUP_WINDOW_CLASS);
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let app_icon = unsafe {
            LoadImageW(
                Some(hinstance),
                PCWSTR(std::ptr::without_provenance(1)),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTSIZE | LR_SHARED,
            )
        }
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_else(|| unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default());

        let dark_mode = is_system_dark_mode();
        let palette = theme_palette(dark_mode);
        let bg_brush = unsafe { CreateSolidBrush(palette.bg) };

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wndproc),
            hInstance: hinstance,
            hIcon: app_icon,
            hIconSm: app_icon,
            hCursor: cursor,
            hbrBackground: if bg_brush.is_invalid() {
                unsafe { GetSysColorBrush(COLOR_WINDOW) }
            } else {
                bg_brush
            },
            lpszClassName: PCWSTR(class_wide.as_ptr()),
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let sys_dpi = unsafe { GetDpiForSystem() }.max(96);
        let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(POPUP_CLIENT_W, sys_dpi),
            bottom: scale(POPUP_CLIENT_H, sys_dpi),
        };
        if let Err(e) =
            unsafe { AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, sys_dpi) }
        {
            log::debug!("AdjustWindowRectExForDpi failed for popup: {e}");
        }

        let title_wide = to_wide("Incoming transfer");
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                style,
                0,
                0,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                Some(hinstance),
                None,
            )
        }
        .context("creating consent popup window")?;

        if !app_icon.is_invalid() {
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(app_icon.0 as isize)),
                );
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(app_icon.0 as isize)),
                );
            }
        }

        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(sys_dpi);
        let s = |px: i32| scale(px, dpi);
        let font_regular = create_ui_font(dpi, 9, false);
        let font_semibold = create_ui_font(dpi, 10, true);

        let w = s(POPUP_CLIENT_W - MARGIN * 2);
        let x = s(MARGIN);

        let static_class = to_wide("STATIC");
        let button_class = to_wide("BUTTON");

        let make_label =
            |text: &str, y: i32, h: i32, extra_style: u32, font: HFONT| -> Result<HWND> {
                let text_wide = to_wide(text);
                let ctrl = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        PCWSTR(static_class.as_ptr()),
                        PCWSTR(text_wide.as_ptr()),
                        WINDOW_STYLE(
                            WS_CHILD.0 | WS_VISIBLE.0 | SS_LEFT | SS_NOPREFIX | extra_style,
                        ),
                        x,
                        s(y),
                        w,
                        s(h),
                        Some(hwnd),
                        None,
                        Some(hinstance),
                        None,
                    )
                }
                .context("creating popup label")?;
                set_control_font(ctrl, font);
                Ok(ctrl)
            };

        let lbl_header = make_label("Incoming Quick Share transfer", 14, 22, 0, font_semibold)?;
        let lbl_sender = make_label("", 40, 20, SS_ENDELLIPSIS, font_regular)?;
        let lbl_summary = make_label("", 64, 22, SS_ENDELLIPSIS, font_regular)?;
        let lbl_pin = make_label("", 92, 22, 0, font_semibold)?;

        let btn_w = s(104);
        let btn_h = s(30);
        let btn_y = s(POPUP_CLIENT_H - 46);
        let btn_decline_x = s(POPUP_CLIENT_W - MARGIN) - btn_w;
        let btn_accept_x = btn_decline_x - s(10) - btn_w;

        let accept_wide = to_wide("Accept");
        let btn_accept = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(button_class.as_ptr()),
                PCWSTR(accept_wide.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32),
                btn_accept_x,
                btn_y,
                btn_w,
                btn_h,
                Some(hwnd),
                Some(HMENU(ID_ACCEPT as *mut core::ffi::c_void)),
                Some(hinstance),
                None,
            )
        }
        .context("creating Accept button")?;
        set_control_font(btn_accept, font_regular);

        let decline_wide = to_wide("Decline");
        let btn_decline = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(button_class.as_ptr()),
                PCWSTR(decline_wide.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_PUSHBUTTON as u32),
                btn_decline_x,
                btn_y,
                btn_w,
                btn_h,
                Some(hwnd),
                Some(HMENU(ID_DECLINE as *mut core::ffi::c_void)),
                Some(hinstance),
                None,
            )
        }
        .context("creating Decline button")?;
        set_control_font(btn_decline, font_regular);

        let mut state = Box::new(PopupState {
            cmd_tx,
            mode: PopupMode::Hidden,
            lbl_header,
            lbl_sender,
            lbl_summary,
            lbl_pin,
            btn_accept,
            btn_decline,
            font_regular,
            font_semibold,
            bg_brush,
            dark_mode,
            dpi,
        });

        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&mut *state as *mut PopupState) as isize,
            );
        }

        Ok(Self { hwnd, state })
    }

    pub fn show(&mut self, req: PendingRequest) {
        self.state.mode = PopupMode::Consent(req.id);
        set_window_text(self.hwnd, "Incoming transfer");
        set_window_text(self.state.lbl_header, "Incoming Quick Share transfer");
        set_window_text(self.state.lbl_sender, &format!("From: {}", req.sender_name));
        set_window_text(self.state.lbl_summary, &req.summary);
        match req.pin_code.as_deref() {
            Some(pin) if !pin.is_empty() => {
                set_window_text(self.state.lbl_pin, &format!("Verification PIN: {pin}"));
            }
            _ => {
                set_window_text(self.state.lbl_pin, "");
            }
        }
        set_window_text(self.state.btn_accept, "Accept");
        set_window_text(self.state.btn_decline, "Decline");
        self.present();
    }

    pub fn show_nearby_alert(&mut self) {
        self.state.mode = PopupMode::NearbyAlert;
        set_window_text(self.hwnd, "Nearby device is sharing");
        set_window_text(self.state.lbl_header, "Nearby device is sharing");
        set_window_text(
            self.state.lbl_sender,
            "A nearby phone opened Quick Share while you are hidden.",
        );
        set_window_text(self.state.lbl_summary, "");
        set_window_text(self.state.lbl_pin, "");
        set_window_text(self.state.btn_accept, "Visible (1m)");
        set_window_text(self.state.btn_decline, "Dismiss");
        self.present();
    }

    fn present(&mut self) {
        self.state.apply_theme(self.hwnd);

        let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(POPUP_CLIENT_W, self.state.dpi),
            bottom: scale(POPUP_CLIENT_H, self.state.dpi),
        };
        if let Err(e) =
            unsafe { AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, self.state.dpi) }
        {
            log::debug!("AdjustWindowRectExForDpi failed: {e}");
        }
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;

        let mut work = RECT::default();
        let got_work = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut work as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        let gap = scale(12, self.state.dpi);
        let (x, y) = if got_work.is_ok() {
            (work.right - win_w - gap, work.bottom - win_h - gap)
        } else {
            (gap, gap)
        };

        if let Err(e) = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                win_w,
                win_h,
                SWP_SHOWWINDOW,
            )
        } {
            log::warn!("SetWindowPos failed for consent popup: {e}");
        }
    }

    pub fn dismiss(&mut self, id: &str) {
        if let PopupMode::Consent(pending_id) = &self.state.mode {
            if pending_id == id {
                self.state.mode = PopupMode::Hidden;
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                if let Err(e) = DestroyWindow(self.hwnd) {
                    log::debug!("DestroyWindow failed for consent popup: {e}");
                }
            }
            self.hwnd = HWND::default();
        }
        if !self.state.bg_brush.is_invalid() {
            let deleted = unsafe { DeleteObject(HGDIOBJ(self.state.bg_brush.0)) };
            if !deleted.as_bool() {
                log::debug!("DeleteObject failed on popup background brush");
            }
            self.state.bg_brush = HBRUSH::default();
        }
        if !self.state.font_regular.is_invalid() {
            let deleted = unsafe { DeleteObject(HGDIOBJ(self.state.font_regular.0)) };
            if !deleted.as_bool() {
                log::debug!("DeleteObject failed on popup regular font");
            }
            self.state.font_regular = HFONT::default();
        }
        if !self.state.font_semibold.is_invalid() {
            let deleted = unsafe { DeleteObject(HGDIOBJ(self.state.font_semibold.0)) };
            if !deleted.as_bool() {
                log::debug!("DeleteObject failed on popup semibold font");
            }
            self.state.font_semibold = HFONT::default();
        }
    }
}

impl Drop for ConsentPopup {
    fn drop(&mut self) {
        self.destroy();
    }
}

unsafe extern "system" fn popup_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupState };
    match msg {
        WM_ERASEBKGND => {
            if !state_ptr.is_null() {
                let state = unsafe { &*state_ptr };
                if !state.bg_brush.is_invalid() {
                    let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                    let mut rc = RECT::default();
                    if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
                        let _ = unsafe { FillRect(hdc, &rc, state.bg_brush) };
                        return LRESULT(1);
                    }
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            let ctrl = HWND(lparam.0 as *mut core::ffi::c_void);
            unsafe {
                SetBkMode(hdc, TRANSPARENT);
                if !state_ptr.is_null() {
                    let state = &*state_ptr;
                    let palette = theme_palette(state.dark_mode);
                    let color = if ctrl == state.lbl_sender || ctrl == state.lbl_summary {
                        palette.fg_secondary
                    } else {
                        palette.fg_primary
                    };
                    SetTextColor(hdc, color);
                    if !state.bg_brush.is_invalid() {
                        return LRESULT(state.bg_brush.0 as isize);
                    }
                }
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
            }
        }
        WM_CTLCOLORBTN => {
            if !state_ptr.is_null() {
                let state = unsafe { &*state_ptr };
                if !state.bg_brush.is_invalid() {
                    return LRESULT(state.bg_brush.0 as isize);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as isize;
            let code = (wparam.0 >> 16) as u32;
            if code == BN_CLICKED && !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                match id {
                    ID_ACCEPT => {
                        state.handle_primary(hwnd);
                        return LRESULT(0);
                    }
                    ID_DECLINE => {
                        state.handle_secondary(hwnd);
                        return LRESULT(0);
                    }
                    _ => {}
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                state.handle_secondary(hwnd);
            } else {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
