use anyhow::{Context, Result};
use qrcodegen::{QrCode, QrCodeEcc};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetStockObject, InvalidateRect,
    SetBkMode, SetTextColor, HBRUSH, HDC, HFONT, HGDIOBJ, PAINTSTRUCT, TRANSPARENT, WHITE_BRUSH,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    GetWindowRect, IsIconic, LoadCursorW, RegisterClassExW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, SystemParametersInfoW, BN_CLICKED, BS_DEFPUSHBUTTON, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HMENU, IDC_ARROW, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW,
    WS_CAPTION, WS_CHILD, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::state::ServiceCommand;

use super::common::{
    create_ui_font, force_foreground, scale, set_control_font, to_wide, QR_WINDOW_CLASS, SS_CENTER,
    SS_NOPREFIX,
};

const ID_CLOSE: isize = 101;

const QR_CLIENT_W: i32 = 300;
const QR_CLIENT_H: i32 = 370;
const QR_AREA_H: i32 = 264;
const MARGIN: i32 = 16;

struct QrState {
    cmd_tx: UnboundedSender<ServiceCommand>,
    qr_size: i32,
    modules: Vec<bool>,
    font_regular: HFONT,
    dpi: u32,
}

impl QrState {
    fn close(&self, hwnd: HWND) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        if let Err(e) = self.cmd_tx.send(ServiceCommand::StopDiscovery) {
            log::warn!("Failed to send StopDiscovery from QR window: {e}");
        }
    }
}

pub struct QrWindow {
    hwnd: HWND,
    owner: HWND,
    state: Box<QrState>,
}

impl QrWindow {
    pub fn new(
        hinstance: HINSTANCE,
        owner: HWND,
        cmd_tx: UnboundedSender<ServiceCommand>,
    ) -> Result<Self> {
        let class_wide = to_wide(QR_WINDOW_CLASS);
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let white_brush = HBRUSH(unsafe { GetStockObject(WHITE_BRUSH) }.0);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(qr_wndproc),
            hInstance: hinstance,
            hCursor: cursor,
            hbrBackground: white_brush,
            lpszClassName: PCWSTR(class_wide.as_ptr()),
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let sys_dpi = unsafe { GetDpiForSystem() }.max(96);
        let ex_style = WINDOW_EX_STYLE(0);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(QR_CLIENT_W, sys_dpi),
            bottom: scale(QR_CLIENT_H, sys_dpi),
        };
        if let Err(e) =
            unsafe { AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, sys_dpi) }
        {
            log::debug!("AdjustWindowRectExForDpi failed for QR window: {e}");
        }

        let title_wide = to_wide("Scan QR code");
        let parent = (!owner.is_invalid()).then_some(owner);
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
                parent,
                None,
                Some(hinstance),
                None,
            )
        }
        .context("creating QR code window")?;

        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(sys_dpi);
        let s = |px: i32| scale(px, dpi);
        let font_regular = create_ui_font(dpi, 9, false);

        let static_class = to_wide("STATIC");
        let caption_wide = to_wide("Scan with your phone's camera (works while hidden)");
        let lbl_caption = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(static_class.as_ptr()),
                PCWSTR(caption_wide.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_CENTER | SS_NOPREFIX),
                s(MARGIN),
                s(280),
                s(QR_CLIENT_W - MARGIN * 2),
                s(36),
                Some(hwnd),
                None,
                Some(hinstance),
                None,
            )
        }
        .context("creating QR caption label")?;
        set_control_font(lbl_caption, font_regular);

        let button_class = to_wide("BUTTON");
        let close_wide = to_wide("Close");
        let btn_w = s(96);
        let btn_h = s(30);
        let btn_x = (s(QR_CLIENT_W) - btn_w) / 2;
        let btn_y = s(QR_CLIENT_H - 44);
        let btn_close = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(button_class.as_ptr()),
                PCWSTR(close_wide.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32),
                btn_x,
                btn_y,
                btn_w,
                btn_h,
                Some(hwnd),
                Some(HMENU(ID_CLOSE as *mut core::ffi::c_void)),
                Some(hinstance),
                None,
            )
        }
        .context("creating QR Close button")?;
        set_control_font(btn_close, font_regular);

        let mut state = Box::new(QrState {
            cmd_tx,
            qr_size: 0,
            modules: Vec::new(),
            font_regular,
            dpi,
        });

        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut QrState) as isize);
        }

        Ok(Self { hwnd, owner, state })
    }

    pub fn show(&mut self, url: &str) {
        match QrCode::encode_text(url, QrCodeEcc::Medium) {
            Ok(qr) => {
                let size = qr.size();
                let mut modules = Vec::with_capacity((size * size) as usize);
                for y in 0..size {
                    for x in 0..size {
                        modules.push(qr.get_module(x, y));
                    }
                }
                self.state.qr_size = size;
                self.state.modules = modules;
            }
            Err(e) => {
                log::warn!("Failed to encode QR code: {e:?}");
                self.state.qr_size = 0;
                self.state.modules.clear();
            }
        }

        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }

        let mut win_rect = RECT::default();
        if unsafe { GetWindowRect(self.hwnd, &mut win_rect) }.is_ok() {
            let win_w = win_rect.right - win_rect.left;
            let win_h = win_rect.bottom - win_rect.top;

            let mut work = RECT::default();
            let has_work = unsafe {
                SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    Some((&mut work as *mut RECT).cast()),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            }
            .is_ok();

            let mut owner_rect = RECT::default();
            let use_owner = !self.owner.is_invalid()
                && !unsafe { IsIconic(self.owner) }.as_bool()
                && unsafe { GetWindowRect(self.owner, &mut owner_rect) }.is_ok()
                && owner_rect.right > owner_rect.left
                && owner_rect.bottom > owner_rect.top;

            let (mut x, mut y) = if use_owner {
                (
                    owner_rect.left + ((owner_rect.right - owner_rect.left) - win_w) / 2,
                    owner_rect.top + ((owner_rect.bottom - owner_rect.top) - win_h) / 2,
                )
            } else if has_work {
                (
                    work.left + ((work.right - work.left) - win_w) / 2,
                    work.top + ((work.bottom - work.top) - win_h) / 2,
                )
            } else {
                (100, 100)
            };

            if has_work {
                let max_x = (work.right - win_w).max(work.left);
                let max_y = (work.bottom - win_h).max(work.top);
                x = x.clamp(work.left, max_x);
                y = y.clamp(work.top, max_y);
            }

            if let Err(e) = unsafe {
                SetWindowPos(
                    self.hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            } {
                log::debug!("SetWindowPos failed for QR window: {e}");
            }
        }

        force_foreground(self.hwnd);
    }

    pub fn hide(&mut self) {
        if !self.hwnd.is_invalid() {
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
                    log::debug!("DestroyWindow failed for QR window: {e}");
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
    }
}

impl Drop for QrWindow {
    fn drop(&mut self) {
        self.destroy();
    }
}

unsafe extern "system" fn qr_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_PAINT,
    };

    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut QrState };
    match msg {
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            unsafe {
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x0033_3333));
                LRESULT(GetStockObject(WHITE_BRUSH).0 as isize)
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_invalid() {
                let mut client = RECT::default();
                if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                    let white_brush = HBRUSH(unsafe { GetStockObject(WHITE_BRUSH) }.0);
                    unsafe {
                        FillRect(hdc, &client, white_brush);
                    }
                    if !state_ptr.is_null() {
                        let state = unsafe { &*state_ptr };
                        let qr_size = state.qr_size;
                        if qr_size > 0
                            && state.modules.len() == (qr_size as usize) * (qr_size as usize)
                        {
                            let pad_x = scale(12, state.dpi);
                            let pad_top = scale(12, state.dpi);
                            let qr_area_h = scale(QR_AREA_H, state.dpi);
                            let avail_w = (client.right - client.left - pad_x * 2).max(1);
                            let avail_h =
                                qr_area_h.min(client.bottom - client.top - pad_top).max(1);
                            let avail = avail_w.min(avail_h);
                            let mod_px = (avail / (qr_size + 8)).max(2);
                            let total_px = qr_size * mod_px;
                            let origin_x =
                                client.left + (client.right - client.left - total_px) / 2;
                            let origin_y = client.top + pad_top + (avail_h - total_px) / 2;

                            let black_brush = unsafe { CreateSolidBrush(COLORREF(0x0000_0000)) };
                            for row in 0..qr_size {
                                for col in 0..qr_size {
                                    if state.modules[(row * qr_size + col) as usize] {
                                        let left = origin_x + col * mod_px;
                                        let top = origin_y + row * mod_px;
                                        let module_rect = RECT {
                                            left,
                                            top,
                                            right: left + mod_px,
                                            bottom: top + mod_px,
                                        };
                                        unsafe {
                                            FillRect(hdc, &module_rect, black_brush);
                                        }
                                    }
                                }
                            }
                            unsafe {
                                let _ = DeleteObject(HGDIOBJ(black_brush.0));
                            }
                        }
                    }
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as isize;
            let code = (wparam.0 >> 16) as u32;
            if code == BN_CLICKED && id == ID_CLOSE {
                if !state_ptr.is_null() {
                    let state = unsafe { &*state_ptr };
                    state.close(hwnd);
                } else {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                let state = unsafe { &*state_ptr };
                state.close(hwnd);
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
