use anyhow::{bail, Context, Result};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

use super::common::to_wide;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "RQuickShareLite";

/// Enable or disable running RQuickShare Lite automatically when the current
/// Windows user signs in.
pub fn set_enabled(enabled: bool) -> Result<()> {
    let subkey_wide = to_wide(RUN_SUBKEY);
    let value_wide = to_wide(VALUE_NAME);
    let mut key = HKEY::default();

    let open_err = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if open_err != ERROR_SUCCESS {
        bail!("RegCreateKeyExW failed with error {}", open_err.0);
    }

    let result = if enabled {
        let exe = std::env::current_exe().context("locating current executable")?;
        let command = format!("\"{}\"", exe.display());
        let data_wide = to_wide(&command);
        let data_bytes = unsafe {
            std::slice::from_raw_parts(
                data_wide.as_ptr() as *const u8,
                data_wide.len() * std::mem::size_of::<u16>(),
            )
        };
        let err = unsafe {
            RegSetValueExW(
                key,
                PCWSTR(value_wide.as_ptr()),
                None,
                REG_SZ,
                Some(data_bytes),
            )
        };
        if err != ERROR_SUCCESS {
            bail!("RegSetValueExW failed with error {}", err.0);
        }
        Ok(())
    } else {
        let err = unsafe { RegDeleteValueW(key, PCWSTR(value_wide.as_ptr())) };
        if err != ERROR_SUCCESS && err != ERROR_FILE_NOT_FOUND {
            bail!("RegDeleteValueW failed with error {}", err.0);
        }
        Ok(())
    };

    let close_err = unsafe { RegCloseKey(key) };
    if close_err != ERROR_SUCCESS {
        log::warn!("RegCloseKey failed with error {}", close_err.0);
    }

    result
}
