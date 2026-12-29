# rqs-lite

> **Unofficial project:** `rqs-lite` is **not** made, endorsed, or supported by [`asulwer/rquickshare`](https://github.com/asulwer/rquickshare). Please report bugs or issues [**here**](https://github.com/pnimakada/rqs-lite/issues), not to the upstream repository.

Lightweight, portable Windows Quick Share **receive-only** tray app with a native Win32 UI — no Tauri, no WebView2, no installer.

It uses [`rqs_lib`](core_lib) from [asulwer/rquickshare](https://github.com/asulwer/rquickshare) with Bluetooth and hotspot transfers **disabled**, so it only receives over your local Wi-Fi/LAN network (both devices must be on the same network).

## Download

Get the latest portable executable from [**Releases**](https://github.com/pnimakada/rqs-lite/releases/latest):

- **`rqs-lite.exe`** — single portable Windows (`x86_64`) binary. Put it in any folder and run it.

## Features

- **Portable**: `config.json`, `rqs-lite.log`, and `downloads/` stay right next to `rqs-lite.exe`.
- **Native Windows UI & Tray**: Fast, tiny Win32 window (Segoe UI, DPI-aware) with live transfer progress, recent transfers history, **Open File**, **Show Folder**, and **Copy Text** actions.
- **Reliable Accept / Decline Popup**: Always-on-top native confirmation window showing sender, file summary, and PIN code.
- **Full Settings**:
  - Custom device name
  - Visibility: Always visible / Temporarily visible / Hidden
  - Auto-accept incoming transfers
  - Download folder picker (or reset to portable default)
  - Optional fixed TCP port
  - Run at Windows startup, start minimized to tray, close button hides to tray
  - Built-in log viewer button (`rqs-lite.log`)
- **Single-Instance & Clean LAN Discovery**: Prevents duplicate running copies and advertises cleanly over LAN mDNS (Bluetooth/hotspot disabled).

## Limitations

- **Receive-only**: Sending files from PC to phone is not included.
- **Same network required**: Bluetooth and hotspot transfers are turned off; both devices must be connected to the same Wi-Fi/LAN.

## Usage

1. Download `rqs-lite.exe` and place it in any folder.
2. Run it (if Windows Firewall prompts, allow access on **Private** networks).
3. Send files or images from your Android phone via **Quick Share**.
4. Click the tray icon to open the window, view recent transfers, or adjust settings.

## Troubleshooting

- If a transfer doesn't arrive, click **Open Log File** in the window (or check `rqs-lite.log` next to `rqs-lite.exe`).
- Make sure your phone and PC are on the same Wi-Fi network and Windows Firewall allows `rqs-lite.exe`.

## Credits & License

Protocol and transfer core from [asulwer/rquickshare](https://github.com/asulwer/rquickshare), licensed under GPL-3.0. This is an independent, unofficial derivative project.
