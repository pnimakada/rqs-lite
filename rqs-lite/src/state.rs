use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rqs_lib::channel::{ChannelAction, ChannelMessage, TransferType};
use rqs_lib::{DeviceType, EndpointInfo, State, Visibility};

use crate::config::AppConfig;

pub const MAX_HISTORY: usize = 50;
const TEXT_PREVIEW_CHARS: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Inbound,
    Outbound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferPhase {
    WaitingForRemoteAccept,
    Transferring,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerTransport {
    Wifi,
    Bluetooth,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredPeer {
    pub id: String,
    pub name: String,
    pub addr: String,
    pub device_type: DeviceType,
    pub transport: PeerTransport,
    pub qr_match: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PeerUpdate {
    Upsert(DiscoveredPeer),
    Remove(String),
}

#[derive(Debug, Clone)]
pub struct OutboundContext {
    pub target_name: String,
    pub summary: String,
    pub kind: TransferKind,
}

#[derive(Debug, Clone)]
pub enum ServiceCommand {
    SetVisibility(Visibility),
    SetDeviceName(Option<String>),
    SetDownloadPath(PathBuf),
    SetAutoAccept(bool),
    SetNearbyAlerts(bool),
    Reannounce,
    StartDiscovery,
    StartQrDiscovery,
    StopDiscovery,
    SendFiles {
        peer: DiscoveredPeer,
        files: Vec<PathBuf>,
    },
    SendText {
        peer: DiscoveredPeer,
        text: String,
    },
    RespondTransfer {
        id: String,
        action: ChannelAction,
    },
    CancelTransfer {
        id: String,
    },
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
    pub direction: TransferDirection,
    pub phase: TransferPhase,
    pub peer_name: String,
    pub summary: String,
    pub pin_code: Option<String>,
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
    pub direction: TransferDirection,
    pub peer_name: String,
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
    pub launch_files: Vec<PathBuf>,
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
    PeerDiscovered(DiscoveredPeer),
    PeerRemoved {
        id: String,
    },
    DiscoveryStateChanged {
        active: bool,
        qr_url: Option<String>,
    },
    NearbyDeviceSharing,
    ShowWindow,
    StageFiles(Vec<PathBuf>),
    RequestQuit,
    SendError(String),
    #[cfg(not(target_os = "windows"))]
    ToastComplete {
        title: String,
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

pub fn format_speed(bytes_per_sec: f64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 B/s".to_string();
    }
    if bytes_per_sec < KB {
        format!("{:.0} B/s", bytes_per_sec)
    } else if bytes_per_sec < MB {
        format!("{:.0} KB/s", bytes_per_sec / KB)
    } else if bytes_per_sec < GB {
        format!("{:.1} MB/s", bytes_per_sec / MB)
    } else {
        format!("{:.1} GB/s", bytes_per_sec / GB)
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

pub fn display_file_name(path_or_name: &str) -> String {
    let trimmed = path_or_name.trim_end_matches(['/', '\\']);
    let candidate = trimmed
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or(path_or_name);
    if candidate.len() == 2 && candidate.as_bytes()[1] == b':' {
        return path_or_name.to_string();
    }
    Path::new(candidate)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| candidate.to_string())
}

pub fn text_preview(text: &str) -> String {
    let preview: String = text.chars().take(TEXT_PREVIEW_CHARS).collect();
    if text.chars().count() > TEXT_PREVIEW_CHARS {
        format!("{preview}...")
    } else {
        preview
    }
}

pub fn summarize_request(msg: &ChannelMessage) -> String {
    let Some(meta) = msg.meta.as_ref() else {
        return String::new();
    };
    if let Some(files) = meta.files.as_ref() {
        if files.len() == 1 {
            return display_file_name(&files[0]);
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
            return display_file_name(&files[0]);
        }
        if !files.is_empty() {
            return format!("{} files saved", files.len());
        }
    }
    if let Some(text) = meta.text_payload.as_ref() {
        return text_preview(text);
    }
    "Transfer finished".to_string()
}

fn resolve_peer_name(msg: &ChannelMessage, outbound: Option<&OutboundContext>) -> String {
    msg.meta
        .as_ref()
        .and_then(|meta| meta.source.as_ref())
        .map(|src| src.name.as_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| outbound.map(|ctx| ctx.target_name.clone()))
        .unwrap_or_else(|| "Unknown device".to_string())
}

pub fn active_transfer_from_message(
    msg: &ChannelMessage,
    outbound: Option<&OutboundContext>,
) -> Option<ActiveTransfer> {
    if msg.meta.is_none() && outbound.is_none() {
        return None;
    }

    let direction = if msg.rtype == Some(TransferType::Outbound) || outbound.is_some() {
        TransferDirection::Outbound
    } else {
        TransferDirection::Inbound
    };

    let phase = if msg.state == Some(State::SentIntroduction) {
        TransferPhase::WaitingForRemoteAccept
    } else {
        TransferPhase::Transferring
    };

    let pin_code = msg.meta.as_ref().and_then(|m| m.pin_code.clone());
    let peer_name = resolve_peer_name(msg, outbound);

    let req_summary = summarize_request(msg);
    let summary = if !req_summary.is_empty() {
        req_summary
    } else if let Some(ctx) = outbound {
        ctx.summary.clone()
    } else {
        String::new()
    };

    let ack_bytes = msg.meta.as_ref().map_or(0, |m| m.ack_bytes);
    let total_bytes = msg.meta.as_ref().map_or(0, |m| m.total_bytes);

    Some(ActiveTransfer {
        id: msg.id.clone(),
        direction,
        phase,
        peer_name,
        summary,
        pin_code,
        ack_bytes,
        total_bytes,
        percent: progress_percent(ack_bytes, total_bytes),
    })
}

pub fn transfer_record_from_message(
    msg: &ChannelMessage,
    download_dir: &Path,
    status: &str,
    outbound: Option<&OutboundContext>,
) -> TransferRecord {
    let direction = if msg.rtype == Some(TransferType::Outbound) || outbound.is_some() {
        TransferDirection::Outbound
    } else {
        TransferDirection::Inbound
    };

    let kind = msg
        .meta
        .as_ref()
        .map(|meta| {
            if let Some(files) = meta.files.as_ref() {
                if !files.is_empty() {
                    let paths = if direction == TransferDirection::Outbound {
                        files.iter().map(PathBuf::from).collect()
                    } else {
                        files.iter().map(|name| download_dir.join(name)).collect()
                    };
                    return TransferKind::Files(paths);
                }
            }
            if let Some(text) = meta.text_payload.as_ref() {
                return TransferKind::Text(text.clone());
            }
            if let Some(desc) = meta.text_description.as_ref() {
                return TransferKind::Text(desc.clone());
            }
            if direction == TransferDirection::Outbound {
                if let Some(ctx) = outbound {
                    return ctx.kind.clone();
                }
            }
            TransferKind::Other
        })
        .unwrap_or_else(|| {
            if direction == TransferDirection::Outbound {
                outbound
                    .map(|ctx| ctx.kind.clone())
                    .unwrap_or(TransferKind::Other)
            } else {
                TransferKind::Other
            }
        });

    let summary = if direction == TransferDirection::Outbound {
        let req = summarize_request(msg);
        if !req.is_empty() {
            req
        } else if let Some(ctx) = outbound.filter(|c| !c.summary.is_empty()) {
            ctx.summary.clone()
        } else {
            summarize_completion(msg)
        }
    } else if status.eq_ignore_ascii_case("finished") {
        summarize_completion(msg)
    } else {
        let req = summarize_request(msg);
        if req.is_empty() {
            summarize_completion(msg)
        } else {
            req
        }
    };

    let formatted_status = match msg
        .meta
        .as_ref()
        .and_then(|m| m.error.as_deref())
        .filter(|err| !err.is_empty())
    {
        Some(err) => format!("{status}: {err}"),
        None => status.to_string(),
    };

    TransferRecord {
        #[cfg(test)]
        id: msg.id.clone(),
        direction,
        peer_name: resolve_peer_name(msg, outbound),
        summary,
        status: formatted_status,
        kind,
        timestamp: current_timestamp(),
    }
}

pub fn peer_from_endpoint(info: &EndpointInfo) -> Option<PeerUpdate> {
    if info.id.is_empty() {
        return None;
    }

    if info.present == Some(true) {
        if let (Some(ip), Some(port)) = (info.ip.as_deref(), info.port.as_deref()) {
            let name = info
                .name
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| info.id.clone());
            let transport = if ip == "ble" {
                PeerTransport::Bluetooth
            } else {
                PeerTransport::Wifi
            };
            return Some(PeerUpdate::Upsert(DiscoveredPeer {
                id: info.id.clone(),
                name,
                addr: format!("{ip}:{port}"),
                device_type: info.rtype.clone().unwrap_or(DeviceType::Unknown),
                transport,
                qr_match: info.qr_match == Some(true),
            }));
        }
    }

    Some(PeerUpdate::Remove(info.id.clone()))
}

pub fn upsert_peer(peers: &mut Vec<DiscoveredPeer>, peer: DiscoveredPeer) {
    if let Some(existing) = peers.iter_mut().find(|p| p.id == peer.id) {
        *existing = peer;
    } else {
        peers.push(peer);
    }
}

pub fn remove_peer(peers: &mut Vec<DiscoveredPeer>, id: &str) -> bool {
    let before = peers.len();
    peers.retain(|p| p.id != id);
    peers.len() != before
}

/// Validates a flat list of file paths prior to sending.
///
/// Rejects missing paths and directories strictly; callers that support folder
/// staging should expand directories first via [`expand_send_paths`].
pub fn validate_send_files(paths: &[PathBuf]) -> Result<Vec<String>, String> {
    if paths.is_empty() {
        return Err("Select at least one file to send.".to_string());
    }
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if !path.exists() || !path.is_file() {
            return Err(format!("File not found: {}", path.display()));
        }
        out.push(path.to_string_lossy().into_owned());
    }
    Ok(out)
}

fn dedup_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

const MAX_EXPANDED_SEND_FILES: usize = 500;

fn expand_dir_recursive(dir: &Path, out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>) {
    if out.len() >= MAX_EXPANDED_SEND_FILES {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();

    for path in entries {
        if out.len() >= MAX_EXPANDED_SEND_FILES {
            break;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            if seen.insert(dedup_key(&path)) {
                out.push(path);
            }
        } else if meta.is_dir() {
            expand_dir_recursive(&path, out, seen);
        }
    }
}

/// Recursively expands directories into regular file paths (capped at 500 files),
/// skipping symlinks and unreadable entries, and deduplicating results.
pub fn expand_send_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        if out.len() >= MAX_EXPANDED_SEND_FILES {
            break;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            if seen.insert(dedup_key(path)) {
                out.push(path.clone());
            }
        } else if meta.is_dir() {
            expand_dir_recursive(path, &mut out, &mut seen);
        }
    }
    out
}

pub fn collect_launch_files<I, S>(args: I) -> Vec<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<PathBuf>,
{
    let raw: Vec<PathBuf> = args.into_iter().map(Into::into).collect();
    expand_send_paths(&raw)
}

pub fn merge_staged_files(staged: &mut Vec<PathBuf>, incoming: Vec<PathBuf>) {
    let mut seen: HashSet<PathBuf> = staged.iter().map(|p| dedup_key(p)).collect();
    for path in expand_send_paths(&incoming) {
        if seen.insert(dedup_key(&path)) {
            staged.push(path);
        }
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
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("rqs-lite-state-{name}-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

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

    fn sample_message_full(
        id: &str,
        rtype: Option<&str>,
        state: Option<&str>,
        meta: Option<Value>,
    ) -> ChannelMessage {
        serde_json::from_value(json!({
            "id": id,
            "direction": "LibToFront",
            "action": null,
            "rtype": rtype,
            "state": state,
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
    fn display_file_name_handles_unix_and_windows_paths() {
        assert_eq!(display_file_name(r"C:\Users\me\img.png"), "img.png");
        assert_eq!(display_file_name("/home/me/docs/report.pdf"), "report.pdf");
        assert_eq!(display_file_name("photo.jpg"), "photo.jpg");
        assert_eq!(
            display_file_name(r"\\server\share\dir\file.bin"),
            "file.bin"
        );
        assert_eq!(display_file_name("/tmp/folder/"), "folder");
        assert_eq!(display_file_name(""), "");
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
    fn summarize_request_covers_files_and_text_with_basenames() {
        assert_eq!(summarize_request(&sample_message("0", None)), "");

        let one_file = sample_message(
            "1",
            Some(meta_with(json!({ "files": [r"C:\Users\me\photo.jpg"] }))),
        );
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
    fn summarize_completion_truncates_long_text_and_strips_paths() {
        let long_text = "a".repeat(TEXT_PREVIEW_CHARS + 10);
        let msg = sample_message("1", Some(meta_with(json!({ "text_payload": long_text }))));
        let summary = summarize_completion(&msg);
        assert_eq!(summary.chars().count(), TEXT_PREVIEW_CHARS + 3);
        assert!(summary.ends_with("..."));

        let one = sample_message(
            "1b",
            Some(meta_with(json!({ "files": ["/tmp/export/archive.zip"] }))),
        );
        assert_eq!(summarize_completion(&one), "archive.zip");

        let many = sample_message("2", Some(meta_with(json!({ "files": ["a", "b", "c"] }))));
        assert_eq!(summarize_completion(&many), "3 files saved");
        assert_eq!(
            summarize_completion(&sample_message("3", None)),
            "Transfer finished"
        );
    }

    #[test]
    fn active_transfer_from_message_builds_inbound_and_outbound_progress() {
        assert!(active_transfer_from_message(&sample_message("0", None), None).is_none());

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
        let active = active_transfer_from_message(&msg, None).expect("active transfer");
        assert_eq!(active.id, "tx-1");
        assert_eq!(active.direction, TransferDirection::Inbound);
        assert_eq!(active.phase, TransferPhase::Transferring);
        assert_eq!(active.peer_name, "Laptop");
        assert_eq!(active.summary, "archive.zip");
        assert_eq!(active.pin_code, None);
        assert_eq!(active.ack_bytes, 25);
        assert_eq!(active.total_bytes, 100);
        assert_eq!(active.percent, 25);

        // Outbound waiting for remote accept with PIN and fallback summary/peer_name
        let ctx = OutboundContext {
            target_name: "Pixel 9".to_string(),
            summary: "hello from pc".to_string(),
            kind: TransferKind::Text("hello from pc".to_string()),
        };
        let intro_msg = sample_message_full(
            "peer-1",
            Some("Outbound"),
            Some("SentIntroduction"),
            Some(meta_with(json!({
                "source": {
                    "name": "",
                    "device_type": "Unknown"
                },
                "pin_code": "4829",
                "ack_bytes": 0,
                "total_bytes": 13
            }))),
        );
        let ob_active = active_transfer_from_message(&intro_msg, Some(&ctx)).expect("outbound");
        assert_eq!(ob_active.direction, TransferDirection::Outbound);
        assert_eq!(ob_active.phase, TransferPhase::WaitingForRemoteAccept);
        assert_eq!(ob_active.peer_name, "Pixel 9");
        assert_eq!(ob_active.summary, "hello from pc");
        assert_eq!(ob_active.pin_code.as_deref(), Some("4829"));
        assert_eq!(ob_active.total_bytes, 13);

        // Outbound early message with meta == None still produces ActiveTransfer from context
        let bare = sample_message("peer-1", None);
        let bare_active = active_transfer_from_message(&bare, Some(&ctx)).expect("bare outbound");
        assert_eq!(bare_active.direction, TransferDirection::Outbound);
        assert_eq!(bare_active.peer_name, "Pixel 9");
        assert_eq!(bare_active.summary, "hello from pc");
    }

    #[test]
    fn transfer_record_from_message_resolves_inbound_and_outbound() {
        let dl = Path::new("downloads");

        let files_msg = sample_message(
            "f1",
            Some(meta_with(json!({ "files": ["one.png", "two.png"] }))),
        );
        let rec = transfer_record_from_message(&files_msg, dl, "Finished", None);
        assert_eq!(rec.direction, TransferDirection::Inbound);
        assert_eq!(
            rec.kind,
            TransferKind::Files(vec![dl.join("one.png"), dl.join("two.png")])
        );
        assert_eq!(rec.summary, "2 files saved");
        assert_eq!(rec.status, "Finished");

        let cancelled = transfer_record_from_message(&files_msg, dl, "Cancelled", None);
        assert_eq!(cancelled.summary, "2 files");

        let text_msg = sample_message(
            "t1",
            Some(meta_with(json!({ "text_payload": "hello world" }))),
        );
        let text_rec = transfer_record_from_message(&text_msg, dl, "Finished", None);
        assert_eq!(text_rec.kind, TransferKind::Text("hello world".to_string()));
        assert_eq!(text_rec.summary, "hello world");

        let other_rec =
            transfer_record_from_message(&sample_message("o1", None), dl, "Failed", None);
        assert_eq!(other_rec.kind, TransferKind::Other);

        // Outbound files do NOT prepend download_dir and preserve original paths
        let ob_files_msg = sample_message_full(
            "ob1",
            Some("Outbound"),
            Some("Finished"),
            Some(meta_with(json!({
                "source": { "name": "Pixel 9", "device_type": "Phone" },
                "files": [r"C:\Users\me\one.png", r"C:\Users\me\two.png"]
            }))),
        );
        let ob_rec = transfer_record_from_message(&ob_files_msg, dl, "Finished", None);
        assert_eq!(ob_rec.direction, TransferDirection::Outbound);
        assert_eq!(ob_rec.peer_name, "Pixel 9");
        assert_eq!(
            ob_rec.kind,
            TransferKind::Files(vec![
                PathBuf::from(r"C:\Users\me\one.png"),
                PathBuf::from(r"C:\Users\me\two.png"),
            ])
        );
        assert_eq!(ob_rec.summary, "2 files");

        // Outbound failure with meta.error and Disconnected (meta: None) uses OutboundContext
        let ob_ctx = OutboundContext {
            target_name: "Pixel 9".to_string(),
            summary: "Secret message".to_string(),
            kind: TransferKind::Text("Secret message".to_string()),
        };
        let ob_err_msg = sample_message_full(
            "ob2",
            Some("Outbound"),
            Some("Disconnected"),
            Some(meta_with(json!({
                "error": "Connection reset by peer"
            }))),
        );
        let ob_err_rec =
            transfer_record_from_message(&ob_err_msg, dl, "Disconnected", Some(&ob_ctx));
        assert_eq!(ob_err_rec.direction, TransferDirection::Outbound);
        assert_eq!(ob_err_rec.peer_name, "Pixel 9");
        assert_eq!(ob_err_rec.summary, "Secret message");
        assert_eq!(
            ob_err_rec.kind,
            TransferKind::Text("Secret message".to_string())
        );
        assert_eq!(ob_err_rec.status, "Disconnected: Connection reset by peer");

        let ob_bare_disc = sample_message("ob3", None);
        let ob_bare_rec =
            transfer_record_from_message(&ob_bare_disc, dl, "Disconnected", Some(&ob_ctx));
        assert_eq!(ob_bare_rec.direction, TransferDirection::Outbound);
        assert_eq!(ob_bare_rec.peer_name, "Pixel 9");
        assert_eq!(ob_bare_rec.summary, "Secret message");
        assert_eq!(
            ob_bare_rec.kind,
            TransferKind::Text("Secret message".to_string())
        );
        assert_eq!(ob_bare_rec.status, "Disconnected");
    }

    #[test]
    fn format_speed_scales_units() {
        assert_eq!(format_speed(0.0), "0 B/s");
        assert_eq!(format_speed(-5.0), "0 B/s");
        assert_eq!(format_speed(f64::NAN), "0 B/s");
        assert_eq!(format_speed(512.0), "512 B/s");
        assert_eq!(format_speed(820.0 * 1024.0), "820 KB/s");
        assert_eq!(format_speed(24.5 * 1024.0 * 1024.0), "24.5 MB/s");
        assert_eq!(format_speed(1.5 * 1024.0 * 1024.0 * 1024.0), "1.5 GB/s");
    }

    #[test]
    fn peer_from_endpoint_maps_upsert_remove_and_empty() {
        let up = EndpointInfo {
            fullname: "svc".to_string(),
            id: "192.168.1.50:5555".to_string(),
            name: Some("Pixel 9".to_string()),
            ip: Some("192.168.1.50".to_string()),
            port: Some("5555".to_string()),
            rtype: Some(DeviceType::Phone),
            present: Some(true),
            qr_match: Some(true),
        };
        assert_eq!(
            peer_from_endpoint(&up),
            Some(PeerUpdate::Upsert(DiscoveredPeer {
                id: "192.168.1.50:5555".to_string(),
                name: "Pixel 9".to_string(),
                addr: "192.168.1.50:5555".to_string(),
                device_type: DeviceType::Phone,
                transport: PeerTransport::Wifi,
                qr_match: true,
            }))
        );

        let ble_peer = EndpointInfo {
            fullname: "ble-svc".to_string(),
            id: "ABCD".to_string(),
            name: Some("Galaxy S25".to_string()),
            ip: Some("ble".to_string()),
            port: Some("0".to_string()),
            rtype: Some(DeviceType::Phone),
            present: Some(true),
            qr_match: Some(false),
        };
        assert_eq!(
            peer_from_endpoint(&ble_peer),
            Some(PeerUpdate::Upsert(DiscoveredPeer {
                id: "ABCD".to_string(),
                name: "Galaxy S25".to_string(),
                addr: "ble:0".to_string(),
                device_type: DeviceType::Phone,
                transport: PeerTransport::Bluetooth,
                qr_match: false,
            }))
        );

        let missing_name = EndpointInfo {
            id: "peer-abc".to_string(),
            name: None,
            ip: Some("[fe80::1]".to_string()),
            port: Some("9000".to_string()),
            rtype: None,
            present: Some(true),
            qr_match: None,
            ..Default::default()
        };
        assert_eq!(
            peer_from_endpoint(&missing_name),
            Some(PeerUpdate::Upsert(DiscoveredPeer {
                id: "peer-abc".to_string(),
                name: "peer-abc".to_string(),
                addr: "[fe80::1]:9000".to_string(),
                device_type: DeviceType::Unknown,
                transport: PeerTransport::Wifi,
                qr_match: false,
            }))
        );

        let gone = EndpointInfo {
            id: "peer-abc".to_string(),
            present: Some(false),
            ..Default::default()
        };
        assert_eq!(
            peer_from_endpoint(&gone),
            Some(PeerUpdate::Remove("peer-abc".to_string()))
        );

        let empty = EndpointInfo::default();
        assert_eq!(peer_from_endpoint(&empty), None);
    }

    #[test]
    fn upsert_and_remove_peer_maintain_list() {
        let mut peers = Vec::new();
        let p1 = DiscoveredPeer {
            id: "p1".to_string(),
            name: "Phone".to_string(),
            addr: "10.0.0.2:1234".to_string(),
            device_type: DeviceType::Phone,
            transport: PeerTransport::Wifi,
            qr_match: false,
        };
        upsert_peer(&mut peers, p1.clone());
        assert_eq!(peers.len(), 1);

        let p1_updated = DiscoveredPeer {
            name: "Phone Updated".to_string(),
            qr_match: true,
            ..p1
        };
        upsert_peer(&mut peers, p1_updated.clone());
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0], p1_updated);

        let p2 = DiscoveredPeer {
            id: "p2".to_string(),
            name: "Tablet".to_string(),
            addr: "10.0.0.3:1234".to_string(),
            device_type: DeviceType::Tablet,
            transport: PeerTransport::Bluetooth,
            qr_match: false,
        };
        upsert_peer(&mut peers, p2);
        assert_eq!(peers.len(), 2);

        assert!(remove_peer(&mut peers, "p1"));
        assert!(!remove_peer(&mut peers, "p1"));
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].id, "p2");
    }

    #[test]
    fn validate_launch_and_merge_staged_files() {
        let dir = temp_dir("files");
        let f1 = dir.join("one.txt");
        let f2 = dir.join("two.txt");
        let missing = dir.join("missing.txt");
        let sub = dir.join("subdir");
        fs::write(&f1, b"1").unwrap();
        fs::write(&f2, b"2").unwrap();
        fs::create_dir_all(&sub).unwrap();

        assert!(validate_send_files(&[]).is_err());
        assert!(validate_send_files(std::slice::from_ref(&missing)).is_err());
        assert!(validate_send_files(std::slice::from_ref(&sub)).is_err());
        let ok = validate_send_files(&[f1.clone(), f2.clone()]).expect("valid files");
        assert_eq!(ok.len(), 2);

        let collected = collect_launch_files([
            f1.as_os_str(),
            missing.as_os_str(),
            sub.as_os_str(),
            f1.as_os_str(),
            f2.as_os_str(),
        ]);
        assert_eq!(collected, vec![f1.clone(), f2.clone()]);

        let mut staged = vec![f1.clone()];
        merge_staged_files(&mut staged, vec![f1.clone(), missing, sub, f2.clone()]);
        assert_eq!(staged, vec![f1, f2]);

        fs::remove_dir_all(&dir).expect("clean up temp dir");
    }

    #[test]
    fn expand_send_paths_walks_nested_dirs_and_deduplicates() {
        let dir = temp_dir("expand");
        let top_file = dir.join("a.txt");
        let nested_dir = dir.join("nested");
        let deep_dir = nested_dir.join("deep");
        let nested_file = nested_dir.join("b.txt");
        let deep_file = deep_dir.join("c.txt");
        fs::create_dir_all(&deep_dir).unwrap();
        fs::write(&top_file, b"a").unwrap();
        fs::write(&nested_file, b"b").unwrap();
        fs::write(&deep_file, b"c").unwrap();

        #[cfg(unix)]
        {
            let link_file = dir.join("link.txt");
            let link_dir = dir.join("link_dir");
            std::os::unix::fs::symlink(&top_file, &link_file).unwrap();
            std::os::unix::fs::symlink(&nested_dir, &link_dir).unwrap();
        }

        let expanded = expand_send_paths(&[
            top_file.clone(),
            dir.clone(),
            nested_file.clone(),
            dir.join("does_not_exist.txt"),
        ]);
        assert_eq!(
            expanded,
            vec![top_file.clone(), nested_file.clone(), deep_file.clone()]
        );

        let launch_expanded = collect_launch_files([nested_dir.as_os_str()]);
        assert_eq!(
            launch_expanded,
            vec![nested_file.clone(), deep_file.clone()]
        );

        let mut staged = vec![top_file.clone()];
        merge_staged_files(&mut staged, vec![nested_dir]);
        assert_eq!(staged, vec![top_file, nested_file, deep_file]);

        fs::remove_dir_all(&dir).expect("clean up temp dir");
    }

    #[test]
    fn history_push_orders_newest_first_and_caps() {
        let mut history = Vec::new();
        for i in 0..5 {
            history_push(
                &mut history,
                TransferRecord {
                    id: format!("{i}"),
                    direction: TransferDirection::Inbound,
                    peer_name: "Peer".to_string(),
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
                direction: TransferDirection::Outbound,
                peer_name: "Peer".to_string(),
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
