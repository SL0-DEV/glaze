# Glaze 0.1.2 for Windows x64

This pre-release focuses on Files, desktop widget editing and performance when switching between a game and the desktop.

## What changed

- **Files** opens with an opaque first frame. On Windows 11, native frost follows the window across displays. Folder icons and two-line names align, and short menu labels stay readable.
- **File operations** include scrolling while dragging near a list edge, opening folders in a new tab or window, and showing Windows Properties with Alt+Enter. The Windows context menu now receives the full selection for search results from multiple folders.
- **Widgets** stay selected after you add them, so you can edit them immediately. Right-clicking a widget opens its options. You can see changes to artwork and system metric colors as you edit.
- **Studio and the shell** respect each top bar design's transparency when you switch designs. The launcher and Control Center follow the selected motion and corner settings.
- **Performance** improvements include fewer full-screen wallpaper passes, a fix for a busy hide timer on hidden bars, and narrower file index updates after a game pause.

## Install or upgrade

1. If you have an earlier version, quit Glaze and uninstall it from Windows Settings. Keep your settings when prompted.
2. Download `Glaze-0.1.2-windows-x64.zip` and compare its SHA-256 with the accompanying `.sha256` file.
3. Extract the entire ZIP and run `install.cmd` as your regular Windows user. Open **Glaze Studio** from Start.

The executables are unsigned. Windows may show a SmartScreen warning. The optional Windows identity package uses a development certificate. Live notification access depends on successful registration and Windows permissions.

**Notification privacy** — Once you grant access, Glaze shows notification titles and messages by default. To hide them, set `notifications.showText` to `false` in `%APPDATA%\glaze\integrations.json`.

Testing covers one Windows PC with two displays at 100% scaling. Mixed scaling and installation on a second PC still need verification.

Press **Ctrl+Alt+Shift+Backspace** to stop Glaze and restore the Windows desktop. See the [installation and recovery guide](https://github.com/Snowy7/glaze/blob/v0.1.2/docs/release.md) for details.
