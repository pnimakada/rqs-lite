# rqs-lite

Lightweight, portable Windows Quick Share receiver with a native system-tray UI — no Tauri, no WebView2, no installer.

Built on [`rqs_lib`](core_lib) from [asulwer/rquickshare](https://github.com/asulwer/rquickshare).

## Download

Get the latest portable executable from [**Releases**](https://github.com/pnimakada/rqs-lite/releases/latest):

- **`rqs-lite.exe`** — single portable Windows (`x86_64`) binary. Put it in any folder and run it.

## Features

- **Portable**: `config.json`, `rqs-lite.log`, and `downloads/` stay right next to `rqs-lite.exe`.
- **Native Windows UI & Tray**: Fast, tiny Win32 window (Segoe UI, DPI-aware) with live transfer progress, recent transfers history, **Open File**, **Show Folder**, and **Copy Text** actions.
- **Reliable Accept / Decline Popup**: Always-on-top native confirmation window showing sender, file summary, and PIN code (no broken Windows toast callbacks).
- **Full Settings**:
  - Custom device name
  - Visibility: Always visible / Temporarily visible / Hidden
  - Auto-accept incoming transfers
  - Download folder picker (or reset to portable default)
  - Optional fixed TCP port
  - Run at Windows startup, start minimized to tray, close button hides to tray
  - Built-in log viewer button (`rqs-lite.log`)
- **Single-Instance & Clean Discovery**: Prevents duplicate running copies and advertises cleanly over LAN mDNS without duplicate BLE entries.

## Usage

1. Download `rqs-lite.exe` and place it in any folder.
2. Run it (if Windows Firewall prompts, allow access on **Private** networks).
3. Send files or images from your Android phone via **Quick Share**.
4. Click the tray icon to open the window, view recent transfers, or adjust settings.

## Troubleshooting

- If a transfer doesn't arrive, click **Open Log File** in the window (or check `rqs-lite.log` next to `rqs-lite.exe`).
- Make sure your phone and PC are on the same Wi-Fi network and Windows Firewall allows `rqs-lite.exe`.

## Credits

Protocol and transfer core from [asulwer/rquickshare](https://github.com/asulwer/rquickshare), licensed under GPL-3.0.
