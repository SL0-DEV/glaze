# Glaze 0.1.3 for Windows x64

**[Download Glaze Setup](https://github.com/Snowy7/glaze/releases/download/v0.1.3/GlazeSetup-0.1.3-x64.exe)**

Save any work in Glaze Studio and Files, then run the installer as your regular Windows user. Existing installations update in place. Keep your settings and startup preference without uninstalling.

## What's new

- **Setup for everyone.** The animated full-screen welcome runs once for this release, including on existing installations. Choose **Skip setup** to keep your desktop as it is.
- **Shared display edits.** Top bar and dock edits apply to all screens by default. To work on a single screen, go to **Bars → Advanced → Edit displays separately**. Widget positions stay specific to each display.
- **A simpler first desktop.** New layouts start with a clock and weather aligned on the right, leaving room for icons. Only cards that fit are placed.
- **Clearer previews.** Compare starter layouts with their actual bars and widgets. Studio shows larger bar samples, widget faces over your wallpaper and a Files view for window styles.
- **Taskbar recovery.** Choosing Glaze's bars replaces the Windows taskbar across displays. You can still explicitly keep Windows' taskbar.
- **Less work during edits.** Bar appearance changes skip unnecessary theme reloads, Windows taskbar changes and widget rearrangement.
- **GitHub updates.** Glaze checks for new releases automatically. You decide when to download and when to install. You can also choose **Check for updates** from Glaze's tray menu.

## Before installing

This is a pre-release. Older builds need this installer once to receive future update notifications. Windows may show a SmartScreen warning because the executables lack a publicly trusted signature. Glaze verifies in-app downloads with a separate update signature.

After you grant notification access, Glaze shows titles and messages by default. To hide them, set `notifications.showText` to `false` in `%APPDATA%\glaze\integrations.json`. Live access depends on Windows identity registration and permissions.

Validation covers one Windows PC. Mixed scaling and a second PC still need verification. **Ctrl+Alt+Shift+Backspace** stops Glaze and restores the Windows desktop. See the [installation and recovery guide](https://github.com/Snowy7/glaze/blob/v0.1.3/docs/release.md).
