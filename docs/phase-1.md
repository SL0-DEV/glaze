# Phase 1 desktop verification

Run these checks against a release build. Keep the build hash and Windows version with each result.
A passing development machine covers one configuration. Record observations from two other
PCs, including the PC that retained the Windows taskbar, and seven consecutive days of normal use
before signing off.

## Measuring the desktop

Let first-run indexing and plugin compilation settle. Close Studio and Files for the idle samples.
Use the same wallpaper, screen layout, refresh rates and power mode for both measurements.

```powershell
# Cover each desktop with ordinary maximized windows and wait for drawing to stop.
& "$env:LOCALAPPDATA\Programs\Glaze\glaze-index.exe" --status
powershell -NoProfile -ExecutionPolicy Bypass -File tools/perf/measure-desktop.ps1 -Seconds 30 > covered.json

# Leave both desktops visible until the command restores the windows.
powershell -NoProfile -ExecutionPolicy Bypass -File tools/perf/measure-desktop.ps1 -ShowDesktop -Seconds 25 > visible.json
```

Check the playback reports at both ends. The covered run should report zero uncovered screens
and the visible run should report every screen uncovered. Discard comparisons if a process
restarted, the number of uncovered screens changed, or a game, lock or power policy paused playback.
A missing GPU value means the driver supplied no comparable engine counters. It does not mean zero usage.
Record index status before and after each run. A delayed startup scan can start two minutes after
launch. Keep scanning and idle samples separate. Verify that `windowsStillMinimized` is zero.

Sum CPU percentages and private working sets across the components. CPU is a percentage of
machine capacity. Working set includes shared pages, which can be counted more than once.
Private working set measures resident private memory. Commit includes allocations that may be
paged out. GPU reports the busiest engine per process over the sample. Do not sum GPU percentages.
The script records no screenshots, active window names, file paths or stable device identifiers.

Use the proposed targets of under 0.1% CPU with all screens covered, negligible wallpaper GPU
while covered, under 1% CPU with both desktops idle and visible, and under 300 MiB of private
working memory in ordinary use. Compare repeated samples after warm-up and again after 24 hours.
Report the theme and workload for any miss. Measure interaction latency separately from idle CPU.

## Daily checks

| Scenario | Expected result |
| --- | --- |
| Log in, lock, unlock, sleep and resume | One working dock and top bar on each enabled display. The native taskbar stays hidden when replacement is enabled. Wallpaper resumes when the last pause reason clears. |
| Toggle fullscreen, play a game and return | Studio identifies the pause reason. Playback follows the game and fullscreen settings independently. |
| Switch primary display, unplug and reconnect, change scale | Bars follow the intended display. Temporary widget positions do not overwrite the original layout. Check a mixed-DPI pair with a monitor left of the primary. |
| Add a first widget, edit immediately, move, resize, undo and redo | Selection follows the edit. Widget settings survive a restart. No invisible widget blocks a free cell. |
| Change dock settings repeatedly, then enable a per-display override | Shared settings reach both displays until split. No prolonged desktop stalls. Time edits against the 50 ms response target. |
| Drag a bar or widget slider, pause twice, then release at a third position | Both intermediate previews appear. The final value holds after release. Undo restores the start in one step. Dragging back to the starting value also restores the saved setting. |
| Move the Sound panel's master and per-app sliders, then switch apps | Verify volume during movement and after release. A delayed session update must never change another row's value. Try a partly scrolled row and rapid wheel input. |
| Open two browser profiles and a pinned app | Separate profile identities survive. Running apps match their pins. Check badge changes and clearing, flyouts, tray menus and repeated toggles. |
| Move Files across both screens during navigation | Contents remain visible. A stale sort or search cannot replace the current folder. Test rename, copy, paste and undo on disposable files only. |
| Install into a clean account and upgrade a previous version | Verify shortcuts, onboarding, startup, profile contents and the notification-first updater. Declining the download leaves the install untouched. |

## Recovery checks

Use an isolated Windows session or disposable VM for live crash scenarios. Run the packaged
clean-profile test to verify clean and broken guard pipes. Unit tests cover journal replay with a
fake taskbar. In a disposable session also confirm Explorer is usable after ending core and shell
together, after Explorer restarts, and after uninstall. Record the actual visible taskbar state.
See [restore.md](restore.md) for recovery limits and the manual restore command.

## Audio check

On a machine with an output device, run the opt-in mixer test from the checkout root.
It opens a silent, nonpersistent Windows session, writes 126 values to that session,
and reads them back through the client. It leaves the endpoint volume alone.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo1.ps1 test -p glaze-bars --lib isolated_audio_session_tracks_live_edits -- --ignored --nocapture
```
