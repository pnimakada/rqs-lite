# rqs-lite

> **Unofficial project:** `rqs-lite` is **not** made, endorsed, or supported by [`asulwer/rquickshare`](https://github.com/asulwer/rquickshare). Please report bugs or issues [**here**](https://github.com/pnimakada/rqs-lite/issues), not to the upstream repository.

Lightweight, portable Windows Quick Share **send & receive** tray app (`V1`) with a native Win32 UI — no Tauri, no WebView2, no installer.

It uses [`rqs_lib`](core_lib) from [asulwer/rquickshare](https://github.com/asulwer/rquickshare) over your local **Wi-Fi/LAN only** (Bluetooth and hotspot transfers are disabled — both devices must be on the same network).

## Download

Get the latest portable executable from [**Releases**](https://github.com/pnimakada/rqs-lite/releases/latest):

- **`rqs-lite.exe`** — single portable Windows (`x86_64`) binary. Put it in any folder and run it.

## Features

- **Portable**: `config.json`, `rqs-lite.log`, and `downloads/` stay right next to `rqs-lite.exe`.
- **Two-way LAN Send & Receive**: Transfer files, images, text, and links between Windows and Android/Nearby Share devices.
- **Native 3-Tab Win32 UI & Tray**: Fast, DPI-aware Segoe UI window (**Send**, **Transfers**, **Settings**) with live progress and a system tray icon.
- **QR Code Sending**: Generate a scannable QR code to send files even when your phone is hidden — scanning with your phone's camera skips the phone's Accept prompt.
- **Multiple Ways to Send**: **Drag & Drop** files onto the window, **Clipboard Paste**, **Tray → Send Files...**, or the **Windows right-click menu: "Send to nearby devices"** (toggleable in Settings).
- **Accept / Decline Popup**: Always-on-top native confirmation popup for incoming transfers showing the sender, summary, and PIN code.
- **Single-Instance Guard**: Launching `rqs-lite.exe` with files forwards them straight to the running window's **Send** tab.
- **Full Settings**: Custom device name, visibility mode (Always visible / Temporarily visible / Hidden), auto-accept, download folder picker, optional fixed TCP port, Windows startup, shell context menu toggle, start minimized, close to tray, and built-in log viewer.

## Limitations

- **LAN / Wi-Fi only**: Bluetooth and hotspot transfers are disabled; both devices must be connected to the same local Wi-Fi/LAN network.

## Usage

### Receiving

1. Download `rqs-lite.exe`, place it in any folder, and run it (allow access on **Private** networks if Windows Firewall prompts).
2. Share files, images, text, or links from your phone via **Quick Share** and select your PC.
3. Accept the transfer in the popup (or enable **Auto-accept** in **Settings**). View received items and quick actions in the **Transfers** tab.

### Sending (Normal Scan)

1. Open the **Send** tab (or drag & drop files, paste from clipboard, use **Tray → Send Files...**, or right-click files in Explorer → **Send to nearby devices**).
2. Make sure your phone's Quick Share visibility is open so your PC discovers it on the local network.
3. Select the target device and click **Send**, then confirm on your phone if prompted.

### Sending (QR Code)

1. Add your files, text, or link in the **Send** tab and choose **QR Code** mode.
2. Scan the displayed QR code with your phone's camera — works even when your phone is set to hidden.
3. Confirm opening the Quick Share link on your phone; the transfer starts immediately without an extra Accept prompt.

## Troubleshooting

- Click **Open Log File** in **Settings** (or inspect `rqs-lite.log` next to `rqs-lite.exe`) to diagnose discovery or transfer errors.
- Ensure Windows Firewall allows `rqs-lite.exe` on your **Private** network profile.
- Verify that both your PC and phone are connected to the same Wi-Fi/LAN network (with AP/client isolation disabled on the router).

## Credits & License

Protocol core (`rqs_lib`) from [asulwer/rquickshare](https://github.com/asulwer/rquickshare), licensed under GPL-3.0. This is an independent, unofficial derivative project.

