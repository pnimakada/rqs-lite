use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rqs_lib::channel::{ChannelAction, ChannelMessage};
use rqs_lib::Visibility;

use crate::config::AppConfig;

pub const MAX_HISTORY: usize = 50;
const TEXT_PREVIEW_CHARS: usize = 120;

#[derive(Debug, Clone)]
pub enum ServiceCommand {
    SetVisibility(Visibility),
    SetDeviceName(Option<String>),
    SetDownloadPath(PathBuf),
    SetAutoAccept(bool),
    Reannounce,
    RespondTransfer { id: String, action: ChannelAction },
    CancelTransfer { id: String },
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct PendingRequest {
    pub id: String,
    pub sender_name: String,
    pub summary: String,
    pub pin_code: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ActiveTransfer {
    pub id: String,
    pub sender_name: String,
    pub summary: String,
    pub ack_bytes: u64,
    pub total_bytes: u64,
    pub percent: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferKind {
    Files(Vec<PathBuf>),
    Text(String),
    Other,
}

#[derive(Debug, Clone)]
pub struct TransferRecord {
    #[cfg(test)]
    pub id: String,
    pub sender_name: String,
    pub summary: String,
    pub status: String,
    pub kind: TransferKind,
    pub timestamp: String,
}

#[derive(Debug, Clone)]
pub struct UiSnapshot {
    pub config: AppConfig,
    pub effective_device_name: String,
    pub download_dir: PathBuf,
    pub log_file: PathBuf,
    pub active_transfer: Option<ActiveTransfer>,
    pub history: Vec<TransferRecord>,
}

#[derive(Debug, Clone)]
pub enum UiEvent {
    RequestConsent(PendingRequest),
    DismissConsent {
        id: String,
    },
    TransferProgress(Option<ActiveTransfer>),
    TransferFinished(TransferRecord),
    VisibilityChanged(Visibility),
    #[cfg(not(target_os = "windows"))]
    ToastComplete {
        sender_name: String,
        detail: String,
    },
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let value = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", value / KB)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", value / MB)
    } else {
        format!("{:.1} GB", value / GB)
    }
}

pub fn progress_percent(ack: u64, total: u64) -> u32 {
    if total == 0 {
        return 0;
    }
    let pct = (u128::from(ack) * 100) / u128::from(total);
    pct.min(100) as u32
}

pub fn sender_name(msg: &ChannelMessage) -> String {
    msg.meta
        .as_ref()
        .and_then(|meta| meta.source.as_ref())
        .map(|src| src.name.clone())
        .unwrap_or_else(|| "Unknown device".to_string())
}

pub fn summarize_request(msg: &ChannelMessage) -> String {
    let Some(meta) = msg.meta.as_ref() else {
        return String::new();
    };
    if let Some(files) = meta.files.as_ref() {
        if files.len() == 1 {
            return files[0].clone();
        }
        if !files.is_empty() {
            return format!("{} files", files.len());
        }
    }
    if let Some(desc) = meta.text_description.as_ref() {
        return desc.clone();
    }
    String::new()
}

pub fn summarize_completion(msg: &ChannelMessage) -> String {
    let Some(meta) = msg.meta.as_ref() else {
        return "Transfer finished".to_string();
    };
    if let Some(files) = meta.files.as_ref() {
        if files.len() == 1 {
            return files[0].clone();
        }
        if !files.is_empty() {
            return format!("{} files saved", files.len());
        }
    }
    if let Some(text) = meta.text_payload.as_ref() {
        let preview: String = text.chars().take(TEXT_PREVIEW_CHARS).collect();
        return if text.chars().count() > TEXT_PREVIEW_CHARS {
            format!("{preview}...")
        } else {
            preview
        };
    }
    "Transfer finished".to_string()
}

pub fn active_transfer_from_message(msg: &ChannelMessage) -> Option<ActiveTransfer> {
    let meta = msg.meta.as_ref()?;
    Some(ActiveTransfer {
        id: msg.id.clone(),
        sender_name: sender_name(msg),
        summary: summarize_request(msg),
        ack_bytes: meta.ack_bytes,
        total_bytes: meta.total_bytes,
        percent: progress_percent(meta.ack_bytes, meta.total_bytes),
    })
}

pub fn transfer_record_from_message(
    msg: &ChannelMessage,
    download_dir: &Path,
    status: &str,
) -> TransferRecord {
    let kind = msg
        .meta
        .as_ref()
        .map(|meta| {
            if let Some(files) = meta.files.as_ref() {
                if !files.is_empty() {
                    let paths = files.iter().map(|name| download_dir.join(name)).collect();
                    return TransferKind::Files(paths);
                }
            }
            if let Some(text) = meta.text_payload.as_ref() {
                return TransferKind::Text(text.clone());
            }
            if let Some(desc) = meta.text_description.as_ref() {
                return TransferKind::Text(desc.clone());
            }
            TransferKind::Other
        })
        .unwrap_or(TransferKind::Other);

    let summary = if status.eq_ignore_ascii_case("finished") {
        summarize_completion(msg)
    } else {
        let req = summarize_request(msg);
        if req.is_empty() {
            summarize_completion(msg)
        } else {
            req
        }
    };

    TransferRecord {
        #[cfg(test)]
        id: msg.id.clone(),
        sender_name: sender_name(msg),
        summary,
        status: status.to_string(),
        kind,
        timestamp: current_timestamp(),
    }
}

pub fn history_push(history: &mut Vec<TransferRecord>, record: TransferRecord, max: usize) {
    if max == 0 {
        history.clear();
        return;
    }
    history.insert(0, record);
    history.truncate(max);
}

pub fn current_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let secs_in_day = secs % 86_400;
    let hours = secs_in_day / 3600;
    let minutes = (secs_in_day % 3600) / 60;
    let seconds = secs_in_day % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn sample_message(id: &str, meta: Option<Value>) -> ChannelMessage {
        serde_json::from_value(json!({
            "id": id,
            "direction": "LibToFront",
            "action": null,
            "rtype": null,
            "state": null,
            "meta": meta,
        }))
        .expect("deserialize sample ChannelMessage")
    }

    fn meta_with(fields: Value) -> Value {
        let mut base = json!({
            "id": "",
            "source": null,
            "pin_code": null,
            "destination": null,
            "files": null,
            "text_type": null,
            "text_description": null,
            "text_payload": null,
            "total_bytes": 0,
            "ack_bytes": 0,
            "error": null,
        });
        if let (Some(dst), Some(src)) = (base.as_object_mut(), fields.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        base
    }

    #[test]
    fn format_bytes_scales_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.0 GB");
    }

    #[test]
    fn progress_percent_handles_zero_and_clamps() {
        assert_eq!(progress_percent(0, 0), 0);
        assert_eq!(progress_percent(50, 0), 0);
        assert_eq!(progress_percent(0, 100), 0);
        assert_eq!(progress_percent(50, 100), 50);
        assert_eq!(progress_percent(100, 100), 100);
        assert_eq!(progress_percent(150, 100), 100);
    }

    #[test]
    fn sender_name_uses_source_or_fallback() {
        let missing = sample_message("1", None);
        assert_eq!(sender_name(&missing), "Unknown device");

        let with_source = sample_message(
            "2",
            Some(meta_with(json!({
                "source": {
                    "name": "Pixel 9",
                    "device_type": "Phone"
                }
            }))),
        );
        assert_eq!(sender_name(&with_source), "Pixel 9");
    }

    #[test]
    fn summarize_request_covers_files_and_text() {
        assert_eq!(summarize_request(&sample_message("0", None)), "");

        let one_file = sample_message("1", Some(meta_with(json!({ "files": ["photo.jpg"] }))));
        assert_eq!(summarize_request(&one_file), "photo.jpg");

        let many_files =
            sample_message("2", Some(meta_with(json!({ "files": ["a.txt", "b.txt"] }))));
        assert_eq!(summarize_request(&many_files), "2 files");

        let text = sample_message(
            "3",
            Some(meta_with(json!({ "text_description": "Shared link" }))),
        );
        assert_eq!(summarize_request(&text), "Shared link");
    }

    #[test]
    fn summarize_completion_truncates_long_text() {
        let long_text = "a".repeat(TEXT_PREVIEW_CHARS + 10);
        let msg = sample_message("1", Some(meta_with(json!({ "text_payload": long_text }))));
        let summary = summarize_completion(&msg);
        assert_eq!(summary.chars().count(), TEXT_PREVIEW_CHARS + 3);
        assert!(summary.ends_with("..."));

        let many = sample_message("2", Some(meta_with(json!({ "files": ["a", "b", "c"] }))));
        assert_eq!(summarize_completion(&many), "3 files saved");
        assert_eq!(
            summarize_completion(&sample_message("3", None)),
            "Transfer finished"
        );
    }

    #[test]
    fn active_transfer_from_message_builds_progress() {
        assert!(active_transfer_from_message(&sample_message("0", None)).is_none());

        let msg = sample_message(
            "tx-1",
            Some(meta_with(json!({
                "source": {
                    "name": "Laptop",
                    "device_type": "Laptop"
                },
                "files": ["archive.zip"],
                "ack_bytes": 25,
                "total_bytes": 100
            }))),
        );
        let active = active_transfer_from_message(&msg).expect("active transfer");
        assert_eq!(active.id, "tx-1");
        assert_eq!(active.sender_name, "Laptop");
        assert_eq!(active.summary, "archive.zip");
        assert_eq!(active.ack_bytes, 25);
        assert_eq!(active.total_bytes, 100);
        assert_eq!(active.percent, 25);
    }

    #[test]
    fn transfer_record_from_message_resolves_kind() {
        let dl = Path::new("downloads");

        let files_msg = sample_message(
            "f1",
            Some(meta_with(json!({ "files": ["one.png", "two.png"] }))),
        );
        let rec = transfer_record_from_message(&files_msg, dl, "Finished");
        assert_eq!(
            rec.kind,
            TransferKind::Files(vec![dl.join("one.png"), dl.join("two.png")])
        );
        assert_eq!(rec.summary, "2 files saved");
        assert_eq!(rec.status, "Finished");

        let cancelled = transfer_record_from_message(&files_msg, dl, "Cancelled");
        assert_eq!(cancelled.summary, "2 files");

        let text_msg = sample_message(
            "t1",
            Some(meta_with(json!({ "text_payload": "hello world" }))),
        );
        let text_rec = transfer_record_from_message(&text_msg, dl, "Finished");
        assert_eq!(text_rec.kind, TransferKind::Text("hello world".to_string()));
        assert_eq!(text_rec.summary, "hello world");

        let other_rec = transfer_record_from_message(&sample_message("o1", None), dl, "Failed");
        assert_eq!(other_rec.kind, TransferKind::Other);
    }

    #[test]
    fn history_push_orders_newest_first_and_caps() {
        let mut history = Vec::new();
        for i in 0..5 {
            history_push(
                &mut history,
                TransferRecord {
                    id: format!("{i}"),
                    sender_name: "Peer".to_string(),
                    summary: "File".to_string(),
                    status: "Finished".to_string(),
                    kind: TransferKind::Other,
                    timestamp: "00:00:00".to_string(),
                },
                3,
            );
        }
        let ids: Vec<&str> = history.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["4", "3", "2"]);

        history_push(
            &mut history,
            TransferRecord {
                id: "9".to_string(),
                sender_name: "Peer".to_string(),
                summary: "File".to_string(),
                status: "Finished".to_string(),
                kind: TransferKind::Other,
                timestamp: "00:00:00".to_string(),
            },
            0,
        );
        assert!(history.is_empty());
    }

    #[test]
    fn current_timestamp_matches_hh_mm_ss() {
        let ts = current_timestamp();
        assert_eq!(ts.len(), 8);
        assert_eq!(&ts[2..3], ":");
        assert_eq!(&ts[5..6], ":");
        assert!(ts[0..2].parse::<u32>().is_ok_and(|h| h < 24));
        assert!(ts[3..5].parse::<u32>().is_ok_and(|m| m < 60));
        assert!(ts[6..8].parse::<u32>().is_ok_and(|s| s < 60));
    }
}
