use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, ShellExecuteW, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::common::to_wide;

// Standard Win32 clipboard format constant (defined in Win32_System_Ole,
// which is not enabled as a separate windows crate feature).
const CF_UNICODETEXT: u32 = 13;

/// Open the modern Windows folder picker dialog (`IFileOpenDialog`).
pub fn pick_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = hr.is_ok();

    let picked = (|| -> Result<PathBuf> {
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
                .context("creating FileOpenDialog")?;
        let opts = unsafe { dialog.GetOptions() }.context("getting FileOpenDialog options")?;
        unsafe { dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM) }
            .context("setting FOS_PICKFOLDERS")?;

        let title_wide = to_wide(title);
        unsafe { dialog.SetTitle(PCWSTR(title_wide.as_ptr())) }.context("setting dialog title")?;

        unsafe { dialog.Show(Some(owner)) }.context("showing folder picker")?;
        let item = unsafe { dialog.GetResult() }.context("getting selected folder")?;
        let raw_path = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
            .context("getting folder display name")?;
        let path_str = unsafe { raw_path.to_string() }.context("decoding folder UTF-16 path");
        unsafe {
            CoTaskMemFree(Some(raw_path.0.cast()));
        }
        Ok(PathBuf::from(path_str?))
    })();

    if should_uninit {
        unsafe {
            CoUninitialize();
        }
    }

    match picked {
        Ok(path) => Some(path),
        Err(e) => {
            log::debug!("Folder picker closed without selection: {e}");
            None
        }
    }
}

/// Open a file or folder with the default Windows shell handler.
pub fn open_path(path: &Path) {
    let wide = to_wide(&path.display().to_string());
    let ret = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (ret.0 as isize) <= 32 {
        log::warn!(
            "ShellExecuteW(open) failed for {} (code {})",
            path.display(),
            ret.0 as isize
        );
    }
}

/// Open Windows Explorer with the given file highlighted.
pub fn reveal_in_explorer(path: &Path) {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            open_path(parent);
        }
        return;
    }
    let params = format!("/select,\"{}\"", path.display());
    let params_wide = to_wide(&params);
    let ret = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("explorer.exe"),
            PCWSTR(params_wide.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    if (ret.0 as isize) <= 32 {
        log::warn!(
            "ShellExecuteW(explorer /select) failed for {} (code {})",
            path.display(),
            ret.0 as isize
        );
    }
}

/// Copy UTF-8 text to the Windows clipboard as `CF_UNICODETEXT`.
pub fn copy_text_to_clipboard(owner: HWND, text: &str) -> Result<()> {
    let wide = to_wide(text);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe { OpenClipboard(Some(owner)) }.context("opening clipboard")?;

    let result = (|| -> Result<()> {
        unsafe { EmptyClipboard() }.context("emptying clipboard")?;

        let hmem =
            unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }.context("allocating clipboard mem")?;
        let ptr = unsafe { GlobalLock(hmem) } as *mut u16;
        if ptr.is_null() {
            if let Err(e) = unsafe { GlobalFree(Some(hmem)) } {
                log::debug!("GlobalFree after failed GlobalLock: {e}");
            }
            bail!("GlobalLock returned null");
        }

        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        }
        if let Err(e) = unsafe { GlobalUnlock(hmem) } {
            log::debug!("GlobalUnlock returned: {e}");
        }

        if let Err(e) = unsafe { SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0))) } {
            if let Err(free_err) = unsafe { GlobalFree(Some(hmem)) } {
                log::debug!("GlobalFree after failed SetClipboardData: {free_err}");
            }
            return Err(e).context("setting CF_UNICODETEXT clipboard data");
        }
        Ok(())
    })();

    if let Err(e) = unsafe { CloseClipboard() } {
        log::warn!("CloseClipboard failed: {e}");
    }

    result
}
