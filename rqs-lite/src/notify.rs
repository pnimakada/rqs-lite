/// Show a native Windows toast alert when an inbound transfer finishes.
///
/// Incoming Accept/Decline prompts now use the always-on-top native Win32
/// popup (`win32::popup`), because unpackaged Windows toasts under
/// `POWERSHELL_APP_ID` can be suppressed or drop button-click callbacks.
#[cfg(target_os = "windows")]
pub fn show_transfer_complete(sender_name: &str, detail: &str) {
    use tauri_winrt_notification::{Duration, Toast};

    let body = format!("Received from {sender_name}: {detail}");
    if let Err(e) = Toast::new(Toast::POWERSHELL_APP_ID)
        .title("RQuickShare Lite")
        .text1(&body)
        .duration(Duration::Short)
        .show()
    {
        log::debug!("Completion toast not shown: {e}");
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show_transfer_complete(sender_name: &str, detail: &str) {
    log::info!("Transfer complete from {sender_name}: {detail}");
}
