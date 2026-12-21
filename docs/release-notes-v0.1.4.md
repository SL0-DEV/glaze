# Glaze 0.1.4 for Windows x64

**[Download Glaze Setup](https://github.com/Snowy7/glaze/releases/download/v0.1.4/GlazeSetup-0.1.4-x64.exe)**

Save your work in Studio and Files, then run Setup as your regular Windows user. **No uninstall is needed.** If you use Glaze 0.1.3, you can also choose **Check for updates** in the tray menu. Glaze waits for you to start the download and approve installation.

## What's changed

- **Dock and displays.** Glaze now tracks which screen owns each dock more reliably and retries taskbar replacement after display changes. A separate recovery process can bring back the Windows taskbar if both Glaze's core and shell exit unexpectedly.
- **Widgets.** Adding the first widget, editing it immediately, and undoing changes work more reliably. Temporary screen or scaling changes preserve the original saved layout.
- **Sliders.** Studio and Sound apply changes during a drag. Delayed volume updates are less likely to move a slider back after release.
- **Files.** Moving the window and switching tabs require less work. Rapid searches and sorts discard stale results, and file operations check for invalid destinations.
- **Wallpapers.** Studio shows why playback paused. Compatible effects share rendering work without changing your chosen resolution or frame rate.
- **Upgrades.** Setup preserves custom files and stops before overwriting locally modified files that shipped with Glaze.

## Before installing

This is a pre-release tested on one Windows PC. Extended use, mixed-DPI display changes and taskbar recovery on other PCs still need verification. If you encounter a desktop issue, **Ctrl+Alt+Shift+Backspace** stops Glaze and restores the Windows desktop.

Windows may show a SmartScreen warning because the installer lacks a publicly trusted Windows signature. The in-app updater checks a separate download signature. See the [installation guide](https://github.com/Snowy7/glaze/blob/v0.1.4/docs/release.md) and [recovery instructions](https://github.com/Snowy7/glaze/blob/v0.1.4/docs/restore.md).
