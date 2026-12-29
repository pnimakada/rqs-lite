use anyhow::{bail, Context, Result};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

use super::common::to_wide;

const SHELL_SUBKEY: &str = r"Software\Classes\*\shell\rqs-lite";
const SHELL_COMMAND_SUBKEY: &str = r"Software\Classes\*\shell\rqs-lite\command";

fn set_reg_sz(key: HKEY, name: Option<&str>, value: &str) -> Result<()> {
    let name_wide = name.map(to_wide);
    let name_ptr = match name_wide.as_ref() {
        Some(wide) => PCWSTR(wide.as_ptr()),
        None => PCWSTR::null(),
    };
    let data_wide = to_wide(value);
    let data_bytes = unsafe {
        std::slice::from_raw_parts(
            data_wide.as_ptr() as *const u8,
            data_wide.len() * std::mem::size_of::<u16>(),
        )
    };
    let err = unsafe { RegSetValueExW(key, name_ptr, None, REG_SZ, Some(data_bytes)) };
    if err != ERROR_SUCCESS {
        bail!("RegSetValueExW failed with error {}", err.0);
    }
    Ok(())
}

fn create_key(subkey: &str) -> Result<HKEY> {
    let subkey_wide = to_wide(subkey);
    let mut key = HKEY::default();
    let err = unsafe {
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
    if err != ERROR_SUCCESS {
        bail!("RegCreateKeyExW({subkey}) failed with error {}", err.0);
    }
    Ok(key)
}

fn close_key(key: HKEY) {
    let err = unsafe { RegCloseKey(key) };
    if err != ERROR_SUCCESS {
        log::warn!("RegCloseKey failed with error {}", err.0);
    }
}

/// Enable or disable the Explorer file context menu entry for `rqs-lite`.
pub fn set_enabled(enabled: bool) -> Result<()> {
    if !enabled {
        let subkey_wide = to_wide(SHELL_SUBKEY);
        let err = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(subkey_wide.as_ptr())) };
        if err != ERROR_SUCCESS && err != ERROR_FILE_NOT_FOUND {
            bail!("RegDeleteTreeW failed with error {}", err.0);
        }
        return Ok(());
    }

    let exe = std::env::current_exe().context("locating current executable")?;
    let icon_value = format!("\"{}\",0", exe.display());
    let command_value = format!("\"{}\" \"%1\"", exe.display());

    let key = create_key(SHELL_SUBKEY)?;
    let write_res = set_reg_sz(key, None, "Send to nearby devices")
        .and_then(|()| set_reg_sz(key, Some("Icon"), &icon_value));
    close_key(key);
    write_res?;

    let cmd_key = create_key(SHELL_COMMAND_SUBKEY)?;
    let cmd_res = set_reg_sz(cmd_key, None, &command_value);
    close_key(cmd_key);
    cmd_res
}
