# Glaze 0.1.1 for Windows x64

This pre-release improves the dock, notifications and multi-monitor widget layouts. Testing so far covers one Windows PC.

## What changed

- The dock uses Windows application IDs to match pinned shortcuts to open windows. Browser profiles with separate IDs keep their own icons. Right-click menus include **End task** when enabled in Windows.
- Live badges count notifications retained by Windows. Split windows share a badge, and clearing the last notification brings back the optional window counter. An app's unread total can differ.
- The clock opens its own calendar. Tray icons start in the overflow menu, where you can choose which ones to pin.
- Widget editing adds keyboard controls, undo and cross-display moves. Layouts retain their monitor assignments when screens reconnect in a different order.
- Studio adds setup import and export. The launcher adds a calculator and clipboard filtering.
- Developers can update an installed copy with `scripts/live.ps1`. The desktop does not download updates in the background.

**Notification privacy** — After you grant notification access, Glaze shows titles and messages by default. Set `notifications.showText` to `false` in `%APPDATA%\glaze\integrations.json` to hide them.

## Install or upgrade

1. If you installed 0.1.0, quit Glaze and uninstall it from Windows Settings. Keep your settings when prompted.
2. Download `Glaze-0.1.1-windows-x64.zip` and compare its SHA-256 with the accompanying `.sha256` file.
3. Extract the entire ZIP and run `install.cmd` as your regular Windows user. Search for **Glaze Studio** in Start.

The executables are unsigned and Windows may show a SmartScreen warning. The optional Windows identity package uses a development certificate. If registration is unavailable, Glaze can still run, but live notification badges require a working Windows listener.

Press **Ctrl+Alt+Shift+Backspace** to stop Glaze and restore the Windows desktop. See the [installation and recovery guide](https://github.com/Snowy7/glaze/blob/v0.1.1/docs/release.md) for details.
