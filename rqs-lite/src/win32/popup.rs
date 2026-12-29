use anyhow::{Context, Result};
use rqs_lib::channel::ChannelAction;
use tokio::sync::mpsc::UnboundedSender;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetSysColor, GetSysColorBrush, SetBkMode, SetTextColor, COLOR_GRAYTEXT,
    COLOR_WINDOW, COLOR_WINDOWTEXT, HDC, HFONT, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW,
    BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HMENU,
    HWND_TOPMOST, IDC_ARROW, SPI_GETWORKAREA, SWP_SHOWWINDOW, SW_HIDE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW, WS_CAPTION,
    WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::state::{PendingRequest, ServiceCommand};

use super::common::{
    create_ui_font, scale, set_control_font, set_window_text, to_wide, POPUP_WINDOW_CLASS,
    SS_ENDELLIPSIS, SS_LEFT, SS_NOPREFIX,
};

const ID_ACCEPT: isize = 101;
const ID_DECLINE: isize = 102;

const POPUP_CLIENT_W: i32 = 360;
const POPUP_CLIENT_H: i32 = 176;
const MARGIN: i32 = 16;

struct PopupState {
    cmd_tx: UnboundedSender<ServiceCommand>,
    pending_id: Option<String>,
    lbl_sender: HWND,
    lbl_summary: HWND,
    lbl_pin: HWND,
    font_regular: HFONT,
    font_semibold: HFONT,
    dpi: u32,
}

impl PopupState {
    fn respond(&mut self, action: ChannelAction, hwnd: HWND) {
        if let Some(id) = self.pending_id.take() {
            if let Err(e) = self
                .cmd_tx
                .send(ServiceCommand::RespondTransfer { id, action })
            {
                log::warn!("Failed to send transfer response: {e}");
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
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wndproc),
            hInstance: hinstance,
            hCursor: cursor,
            hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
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

        let _lbl_header = make_label("Incoming Quick Share transfer", 14, 22, 0, font_semibold)?;
        let lbl_sender = make_label("", 40, 20, SS_ENDELLIPSIS, font_regular)?;
        let lbl_summary = make_label("", 64, 22, SS_ENDELLIPSIS, font_regular)?;
        let lbl_pin = make_label("", 92, 22, 0, font_semibold)?;

        let btn_w = s(96);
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
            pending_id: None,
            lbl_sender,
            lbl_summary,
            lbl_pin,
            font_regular,
            font_semibold,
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
        self.state.pending_id = Some(req.id);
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
        if self.state.pending_id.as_deref() == Some(id) {
            self.state.pending_id = None;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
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
        if !self.state.font_regular.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.state.font_regular.0));
            }
            self.state.font_regular = HFONT::default();
        }
        if !self.state.font_semibold.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.state.font_semibold.0));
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
    use windows::Win32::UI::WindowsAndMessaging::{WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC};

    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupState };
    match msg {
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            let ctrl = HWND(lparam.0 as *mut core::ffi::c_void);
            unsafe {
                SetBkMode(hdc, TRANSPARENT);
                let color = if !state_ptr.is_null() {
                    let state = &*state_ptr;
                    if ctrl == state.lbl_sender || ctrl == state.lbl_summary {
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
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as isize;
            let code = (wparam.0 >> 16) as u32;
            if code == BN_CLICKED && !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                match id {
                    ID_ACCEPT => {
                        state.respond(ChannelAction::AcceptTransfer, hwnd);
                        return LRESULT(0);
                    }
                    ID_DECLINE => {
                        state.respond(ChannelAction::RejectTransfer, hwnd);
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
                state.respond(ChannelAction::RejectTransfer, hwnd);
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
