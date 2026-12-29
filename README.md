# rqs-lite

> **Unofficial project:** `rqs-lite` is **not** made, endorsed, or supported by [`asulwer/rquickshare`](https://github.com/asulwer/rquickshare). Please report bugs or issues [**here**](https://github.com/pnimakada/rqs-lite/issues), not to the upstream repository.

Lightweight, portable Windows Quick Share **send & receive** app (`V2`) with a modern native UI built on `eframe`/`egui` — zero WebView2, zero Tauri, no installer, and a single portable `.exe` well under 20 MB.

Powered by [`rqs_lib`](core_lib) from [asulwer/rquickshare](https://github.com/asulwer/rquickshare), `rqs-lite` V2 supports two-way Quick Share over **Wi-Fi LAN + Bluetooth LE + Windows Hotspot / Wi-Fi Direct** — no longer LAN-only, so transfers keep working even when your phone drops off Wi-Fi.

## Download

Get the latest portable executable from [**Latest Release**](https://github.com/pnimakada/rqs-lite/releases/latest) (past versions such as `V1` remain permanently archived under [**Releases**](https://github.com/pnimakada/rqs-lite/releases)):

- **`rqs-lite.exe`** — single portable Windows (`x86_64`) binary under 20 MB. Drop it in any folder and run it.

## Features

- **Wi-Fi LAN + Bluetooth LE + Hotspot / Wi-Fi Direct**: Two-way Quick Share discovery and high-speed transfers between Windows and Android/Quick Share devices — works seamlessly even when your phone is not on the same Wi-Fi network.
- **Modern Native Windows UI**: Fast, lightweight `eframe`/`egui` interface with automatic **Dark/Light theme** following your Windows preference, zero WebView2 or Tauri overhead, and a system tray icon.
- **100% Portable**: `config.json`, `rqs-lite.log`, and `downloads/` live right next to `rqs-lite.exe` with no installer required.
- **Drag & Drop Files & Folders**: Drop files or entire folders directly onto the window, paste text/links/images from clipboard, use **Tray → Send Files...**, or right-click items in File Explorer → **"Send to nearby devices"**.
- **Live Speed & PIN Verification**: Real-time transfer speed (`MB/s`), progress bars, and clear **4-digit PIN** display for confirming incoming and outgoing transfers.
- **QR Code for Hidden Phones**: Generate a built-in scannable QR code to send files even when your phone is set to hidden — scanning skips the phone's extra Accept prompt.
- **"A nearby device is sharing" Alert**: When your PC is hidden, get an instant nearby-sharing alert so you can make yourself temporarily visible with one click.
- **Single-Instance & Full Settings**: Launching `rqs-lite.exe` with file arguments forwards them straight to the running window, alongside device name, visibility mode, auto-accept, download folder picker, Windows startup, Explorer context menu toggle, and log access.

## Usage

### Receiving

1. Download `rqs-lite.exe`, place it in any folder, and run it (allow access on **Private** networks if Windows Firewall prompts).
2. Share files, folders, images, text, or links from your phone via **Quick Share** and choose your PC (if your PC is hidden, click the **"A nearby device is sharing"** alert to become visible).
3. Verify the **4-digit PIN** and accept the transfer (or enable **Auto-accept** in settings).

### Sending (Nearby Scan)

1. Drag and drop **files or folders** onto the window (or use **Tray → Send Files...** or Windows Explorer right-click → **"Send to nearby devices"**).
2. Select your target device discovered over Wi-Fi LAN or Bluetooth LE and click **Send**, confirming the PIN if prompted.

### Sending (QR Code)

1. Add your files, folders, text, or link and display the built-in **QR code**.
2. Scan the QR code with your phone's camera — works even when your phone is hidden and starts the transfer immediately over Wi-Fi / Hotspot / Wi-Fi Direct.

## Troubleshooting

- Inspect `rqs-lite.log` next to `rqs-lite.exe` (or open it from Settings) to diagnose discovery or transfer issues.
- Ensure Windows Firewall allows `rqs-lite.exe` on your **Private** network profile, and verify Bluetooth / Wi-Fi are enabled for nearby discovery and Hotspot/Wi-Fi Direct fallback.

## Credits & License

Protocol core (`rqs_lib`) from [asulwer/rquickshare](https://github.com/asulwer/rquickshare), licensed under GPL-3.0. This is an independent, unofficial derivative project.
