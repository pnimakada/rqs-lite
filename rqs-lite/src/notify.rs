/// Show a native Windows toast alert when an inbound transfer finishes.
///
/// Incoming Accept/Decline prompts now use the always-on-top native Win32
/// popup (`win32::popup`), because unpackaged Windows toasts under
/// `POWERSHELL_APP_ID` can be suppressed or drop button-click callbacks.
#[cfg(target_os = "windows")]
fn show_toast(body: &str) {
    use tauri_winrt_notification::{Duration, Toast};

    if let Err(e) = Toast::new(Toast::POWERSHELL_APP_ID)
        .title("rqs-lite")
        .text1(body)
        .duration(Duration::Short)
        .show()
    {
        log::debug!("Completion toast not shown: {e}");
    }
}

#[cfg(target_os = "windows")]
pub fn show_transfer_complete(sender_name: &str, detail: &str) {
    show_toast(&format!("Received from {sender_name}: {detail}"));
}

/// Show a native Windows toast alert when an outbound transfer finishes.
#[cfg(target_os = "windows")]
pub fn show_send_complete(target_name: &str, detail: &str) {
    show_toast(&format!("Sent to {target_name}: {detail}"));
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn show_transfer_complete(sender_name: &str, detail: &str) {
    log::info!("Received from {sender_name}: {detail}");
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn show_send_complete(target_name: &str, detail: &str) {
    log::info!("Sent to {target_name}: {detail}");
}
