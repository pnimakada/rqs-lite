use rqs_lib::channel::{ChannelAction, ChannelDirection, ChannelMessage};
use tokio::sync::broadcast;

#[cfg(target_os = "windows")]
const APP_ID: &str = "rqs-lite";

/// Prompt the user to accept or decline an incoming transfer using a native
/// Windows toast notification. Button clicks send the response directly back
/// into `rqs_lib`'s channel bus.
#[cfg(target_os = "windows")]
pub fn show_transfer_request(
    id: String,
    sender_name: &str,
    summary: &str,
    message_sender: broadcast::Sender<ChannelMessage>,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tauri_winrt_notification::{Duration, Toast};

    let body = if summary.is_empty() {
        format!("{sender_name} wants to send you something.")
    } else {
        format!("{sender_name} wants to send: {summary}")
    };

    let answered = Arc::new(AtomicBool::new(false));
    let answered_action = Arc::clone(&answered);
    let answered_dismiss = answered;
    let tx_action = message_sender.clone();
    let tx_dismiss = message_sender;
    let id_action = id.clone();
    let id_dismiss = id;

    let result = Toast::new(Toast::POWERSHELL_APP_ID)
        .title("RQuickShare Lite")
        .text1(&body)
        .duration(Duration::Long)
        .add_button("Accept", "accept")
        .add_button("Decline", "decline")
        .on_activated(move |action| {
            let reply = match action.as_deref() {
                Some("accept") => ChannelAction::AcceptTransfer,
                Some("decline") => ChannelAction::RejectTransfer,
                _ => return Ok(()),
            };
            if answered_action.swap(true, Ordering::Relaxed) {
                return Ok(());
            }
            if let Err(e) = tx_action.send(ChannelMessage {
                id: id_action.clone(),
                direction: ChannelDirection::FrontToLib,
                action: Some(reply),
                ..Default::default()
            }) {
                log::warn!("Could not send transfer response for {id_action}: {e}");
            }
            Ok(())
        })
        .on_dismissed(move |_reason| {
            if answered_dismiss.swap(true, Ordering::Relaxed) {
                return Ok(());
            }
            if let Err(e) = tx_dismiss.send(ChannelMessage {
                id: id_dismiss.clone(),
                direction: ChannelDirection::FrontToLib,
                action: Some(ChannelAction::RejectTransfer),
                ..Default::default()
            }) {
                log::debug!("Transfer {id_dismiss} toast dismissed after channel closed: {e}");
            }
            Ok(())
        })
        .show();

    if let Err(e) = result {
        log::error!("Failed to show transfer request notification ({APP_ID}): {e}");
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show_transfer_request(
    id: String,
    sender_name: &str,
    summary: &str,
    _message_sender: broadcast::Sender<ChannelMessage>,
) {
    log::info!("Incoming transfer {id} from {sender_name}: {summary}");
}

/// Show a native Windows toast alert when an inbound transfer finishes.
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
        log::error!("Failed to show completion notification ({APP_ID}): {e}");
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show_transfer_complete(sender_name: &str, detail: &str) {
    log::info!("Transfer complete from {sender_name}: {detail}");
}
