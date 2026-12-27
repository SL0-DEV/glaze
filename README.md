<p align="center">
  <img src="assets/logo/mark.svg" width="104" alt="Glaze logo">
</p>

<h1 align="center">Glaze</h1>

<p align="center">
  <b>Your Windows desktop, rebuilt: live wallpapers, glass, a dock and top bar, a launcher, widgets,<br>and small native apps in place of Windows' own. Written in Rust, without a web view.</b>
</p>

<p align="center">
  <a href="https://github.com/Snowy7/glaze/releases/latest"><b>Download for Windows 10 and 11</b></a> ·
  <a href="#one-desktop-many-looks">Looks</a> ·
  <a href="#apps-in-place-of-windows-own">Apps</a> ·
  <a href="#less-windows">Less Windows</a> ·
  <a href="#performance">Performance</a> ·
  <a href="docs/README.md">Docs</a>
</p>

<p align="center">
  <img src="docs/media/readme/desktop.webp" alt="A starry mountain wallpaper with Glaze's top bar, dock and glass widgets: clock, weather, music, calendar, to-do and a countdown" width="100%">
</p>

- **One program for the whole desktop.** Wallpapers, bars, launcher, widgets and ten apps share one
  look, one settings app and one small library.
- **Light.** Signed in without Explorer, and with Windows' own background apps off, a fresh Windows 11 needs
  550 MB less memory with Glaze than without it, wallpaper, bars and widgets included. [Measured](#performance).
- **Yours to undo.** Every change to Windows is written down first. Quitting, removing Glaze or
  **Ctrl+Alt+Shift+Backspace** puts it back.
- **Free and open source**, MIT.

## One desktop, many looks

<p align="center">
  <img src="docs/media/readme/look-clear-day.webp" alt="Clear Day: light glass over a low-poly lake, with Files open" width="32.5%">
  <img src="docs/media/readme/look-catppuccin.webp" alt="Catppuccin Mocha, with a note open in Notes" width="32.5%">
  <img src="docs/media/readme/look-kanagawa.webp" alt="Kanagawa Wave over Hokusai's Great Wave, with Photos open" width="32.5%">
</p>
<p align="center">
  <img src="docs/media/readme/look-gruvbox.webp" alt="Gruvbox Dark, with the Task Manager open" width="32.5%">
  <img src="docs/media/readme/look-everforest.webp" alt="Everforest Dark, with music playing in Media" width="32.5%">
  <img src="docs/media/readme/look-rose-pine-dawn.webp" alt="Rosé Pine Dawn, with the Calculator open" width="32.5%">
</p>

One click changes the wallpaper, bars, widgets, windows and apps together: Catppuccin, Tokyo Night,
Nord, Dracula, Gruvbox, Rosé Pine, Everforest, Solarized and more, clear glass ones, and two made
from your own wallpaper. Point at one in Studio to see it on your desktop first, then change any color.
Your pinned apps stay where they are.

## Apps in place of Windows' own

<p align="center">
  <img src="docs/media/readme/app-files.webp" alt="Files: a folder of pictures with a preview beside it" width="49%">
  <img src="docs/media/readme/app-tasks.webp" alt="Tasks: the processor's graph since sign-in, with memory, disk and network beside it" width="49%">
</p>
<p align="center">
  <img src="docs/media/readme/app-photos.webp" alt="Photos: a month of pictures as a grid" width="49%">
  <img src="docs/media/readme/app-notes.webp" alt="Notes: a packing list written in Markdown" width="49%">
</p>
<p align="center">
  <img src="docs/media/readme/app-settings.webp" alt="Settings: what Windows' own apps take, with switches to turn them off" width="49%">
  <img src="docs/media/readme/app-media.webp" alt="Media: a song with its cover and controls" width="49%">
</p>

| Glaze | In place of | What it does |
|---|---|---|
| **Files** | Explorer's windows | Tabs, two panes, previews, archives, batch rename, search over every drive, and a map of what fills the disk |
| **Tasks** | Task Manager | Processes, graphs, startup programs, services, and what slows this PC down right now |
| **Settings** | Settings | Displays, sound, network, Bluetooth, power, updates, and Windows' own apps |
| **Notes** | Notepad | Markdown, text and code; reads PDF, Word, Excel and e-books |
| **Photos** | Photos | Every picture on the PC, by date, type or the words in it; compare, crop, draw |
| **Media** | Media Player | Video and music with a queue, subtitles, lyrics and a small player on top |
| **Capture** | Snipping Tool | Areas, windows, long pages, markup with resizable/convertible shapes, live Transparency Board (also extends Windows `Win+Shift+S` / `Print Screen` without replacing Snipping Tool), text in many languages, QR codes, recordings with sound |
| **Calculator** · **Clock** | The same | Sums you can read back, units, money and dates; alarms, timers, focus rounds |
| **System Tools** | Registry Editor, Event Viewer, Device and Disk Management | One window for all of them |

They open by themselves once you switch on **Studio → Settings → In place of Windows**, and one switch
gives everything back. A program you chose for a type of file keeps it. [More about the apps](docs/desktop-tools.md)
and [Files](docs/files.md).

## The desktop

### Wallpapers

One engine draws every screen behind the desktop icons: shaders, pictures, slideshows, hardware-decoded
video, 3D scenes, web pages, and any renderer that takes a window. It pauses on covered screens, in
full-screen games and while the PC is locked.

- **Built in:** rainy city windows, snow, a fireplace, forests, the Milky Way, soft gradients. All are
  openly licensed, with credit in [themes/CREDITS.md](themes/CREDITS.md). The download holds a picture
  of each; big films come the first time you use one.
- **Discover** finds more online: Wikimedia Commons' featured photographs and Wallhaven, each with
  its author and licence.
- **Wallpaper Engine:** videos, web wallpapers and flat scenes from
  [your own library](docs/wallpaper-engine.md), with their settings.
- **Make your own** from a picture, a video, layers and effects, or one shader function.

Every screen can have its own, and they can change by themselves.

### Liquid Glass

<p align="center">
  <img src="docs/media/readme/glass-before-after.jpg" alt="The same clock and weather widgets over rain-city: on the left a flat tint, on the right the engine's Liquid Glass at clear clarity, refracting the raindrops behind it" width="80%"><br>
  <sub>Left: a flat tint. Right: the engine's Liquid Glass, clarity set to clear.</sub>
</p>

Bars, dock, widgets, panels and menus can sit on glass that bends the live wallpaper behind it
([liquid-rust](https://github.com/al1h3n/liquid-rust), in stillkit). Clarity, blur, highlight and
tint are yours to set. If you prefer something calmer: frosted (**oneui**), acrylic (**fluent**), or no
glass at all (**solid**, **mono**). [How the glass works](docs/glass.md).

### Dock and top bar

- 21 ready designs for each, or your own: size, color, corners, magnification, modules, clicks. Or one
  row with everything at the bottom.
- **The live pill** shows what matters now: a message, a sign-in code, the next plan, the song, a timer.
  A click opens your day.
- Live window previews, folders that open as a panel, tray icons, Show Desktop, the Recycle Bin, and a
  shelf that keeps files while you go somewhere else.
- Modules for the clock, media, network, battery, processor, memory, graphics card, weather, timers,
  a sound visualizer, OBS, Docker, Tailscale and buttons of your own.
- Over a window that fills the screen a bar can hide, stay, turn solid or take that window's color.

You can also keep Windows' taskbar. [More about bars](docs/bars.md).

### Launcher and panels

<p align="center">
  <img src="docs/media/readme/panels.webp" alt="Control Center, the launcher's themes, and notifications above a calendar" width="100%">
</p>

- **Launcher** (Win): apps, windows, settings, files, clipboard history, emoji and commands in one
  field. It answers sums, units, money, times and dates as you type, finds pictures by the words in
  them, and turns "dentist fri 3pm" into a plan. [More](docs/launcher.md)
- **Search over every drive** as you type, from Glaze's own [index](docs/index.md).
- **Control Center**, notifications you answer in place, a calendar, a volume mixer, Wi-Fi, power and the tray.
- **Window switcher** with live pictures on Alt+Tab.
- **Desktop menu** with every entry Windows has, drawn by Glaze.

### Windows and words

- **Windows that find their place:** halves, thirds and corners with Win and the arrows, zones, saved
  layouts, or windows that arrange themselves, side by side or in a row that scrolls.
  [More](docs/desktop-tools.md#moving-windows)
- **Dictation:** hold **Ctrl+Win** and speak into any program. Your PC writes it down by itself, without
  the ums, with the last thing you meant, and with lists where you count. English, Arabic as it is
  spoken, and more.
- **Snippets:** `;addr` becomes your address in any program.

The first two stay off until you switch them on.

### Widgets

17 native widgets, each drawn for every size: clock, calendar, countdown, timer, now playing, a media
pill, weather, news, crypto, system monitor, quick toggles, launcher, photos, notes, to-do, activity and quote. Others
show T3 Code, Discord, Docker, OBS, Tailscale, Steam and Epic Games. They talk to an app only while you
can see them.

<p align="center">
  <img src="docs/media/readme/edit-mode.webp" alt="Widgets in edit mode on the desktop, with Add widget, undo and Done above them" width="60%"><br>
  <sub><b>Edit mode</b> (Ctrl+Alt+Shift+W): drag and resize on the grid; <b>+</b> opens the widget picker.</sub>
</p>

[Widgets](docs/widgets.md) · [connected apps](docs/integrations.md) · [plugins](docs/plugins.md)

### Studio

<p align="center">
  <img src="docs/media/readme/app-studio.webp" alt="Glaze Studio: a live preview of the desktop beside quick switches and themes" width="85%">
</p>

One app sets everything, with a live preview, undo and redo. **Ctrl+K** finds any setting. It runs only
while it is open.

## Less Windows

- **Windows' own apps** (in Glaze Settings) shows what came with the PC, what each app takes, and
  which start by themselves. Turn off or remove what you don't use, and put it back from the same page.
- **Sign in without Explorer** (experimental) lets Windows start Glaze as the desktop. Explorer's
  taskbar, Start and Search never run. Hold Shift while signing in to get them back.
  [What works and what doesn't](docs/no-explorer.md).

On a fresh Windows 11, both together bring the memory in use after signing in from 2,278 MB to
**1,725 MB**, and 14 fewer programs run.

## Your agent can use it

Connect Claude Code, Codex, OpenCode, Gemini CLI, Cursor or VS Code in **Settings → AI & agents**. Your
agent can then change settings, make wallpapers, arrange widgets, find what fills a drive or slows the PC
down, and look at the result. It works over MCP and as the [glaze-ctl](docs/agent-control.md) command
line. Glaze asks you before files go to the Recycle Bin or a program ends.

## Performance

**After signing in.** A fresh Windows 11 (26H2, 6 GB of memory, no graphics card), seven minutes after signing
in, with a wallpaper, both bars and six widgets. The median of three sign-ins, 26 December 2026:

| | Memory committed | Memory in use | Processes |
|---|---:|---:|---:|
| Windows alone | 1,983 MB | 2,278 MB | 141 |
| Glaze beside Explorer | 2,127 MB | 2,327 MB | 150 |
| Glaze without Explorer | 1,591 MB | 1,865 MB | 133 |
| Glaze without Explorer, with the safe choices for Windows' own apps | 1,496 MB | 1,725 MB | 127 |

The test PC has no graphics card. With one, Glaze's wallpaper takes about 230 MB on two 2560x1440
screens instead of the 47 MB here, because the card's driver comes with it.
The safe choices are one button in **Settings → Windows' own apps**, and one switch each to go back.

**The apps.** Private memory of each one's own processes, 12 seconds after opening it, on the same PC. Both
show the same folder, text or picture, and both screenshot tools are choosing an area. The median of three:

| Glaze | | In place of | |
|---|---:|---|---:|
| Files | **14 MB** | Explorer window | 77 MB |
| Tasks | **32 MB** | Task Manager | 50 MB |
| Settings | **13 MB** | Settings | 66 MB |
| Notes | **10 MB** | Notepad | 40 MB |
| Photos | **19 MB** | Photos | 114 MB |
| Media | **8 MB** | Media Player | 36 MB |
| Calculator | **10 MB** | Calculator | 24 MB |
| Clock | **10 MB** | Clock | 32 MB |
| Capture | **34 MB** | Snipping Tool | 52 MB |

**On a PC in daily use** Windows' parts grow and Glaze's hardly do. On the development PC (two 2560x1440
screens, RTX 4070 SUPER) Explorer had 991 MB and Start 610 MB after a week. Glaze 0.6.1 had 385 MB after a
day: a moving wallpaper on both screens, bars, widgets, plugins and the names of every file on every drive.

**While it runs**, on the same PC in November, in percent of **one core**:

| What | Measured |
|---|---:|
| Bars, dock and widgets over maximized apps | **0.05%** |
| The same with six widgets in sight | 0.18% |
| The core: supervisor, tray, undo journal | 0.00% |
| Graphics time of all 16 glass surfaces together, AMD integrated graphics | **0.275 ms** per frame |
| WebView2 processes of Glaze | **0** |

**How it's measured.** `tools/perf` (`glaze-perf --native`) takes the desktop lock, launches the
engine with a fixed plate fixture in isolated settings, and samples private bytes and process CPU
time: median of 3×60 s runs. `--timestamps` adds wgpu GPU timestamp queries per pass. The shell gates
use `measure.ps1 -Seconds 60` on the live desktop. Budgets live in
[perf/budget.toml](perf/budget.toml); the method, every before/after, and the gates still open are in
[docs/performance.md](docs/performance.md), [docs/bars.md](docs/bars.md) and
[docs/glass.md](docs/glass.md).

**Why it stays small:**
- **One hardware GPU device for the whole product.** A process with one pays about 240 MB for the
  driver stack, so only the engine has one. The shell and Studio draw with software Direct2D and
  DirectWrite into layered windows. A test checks that no vendor driver DLL loads into the shell.
- **If nothing changes, nothing is drawn.** Surfaces redraw only changed regions; timers run only
  while something moves; glass redraws only when the pixels behind it change.
- **Event-driven.** Every process sleeps on its message queue. Integrations subscribe only while a
  widget or panel shows them, and cancel when it closes.

## Architecture

```text
glaze-core         supervisor · tray · panic hotkey · Windows styling + undo journal
 ├─ glaze-wallpaper  the engine (wgpu): wallpapers, glass plates, glass overlays. The only GPU device.
 ├─ glaze-shell      software Direct2D: top bar, dock, flyouts, menus, launcher, widgets, tray host
 │    └─ glaze-plugins  on demand: WebAssembly integrations
 ├─ glaze-index      optional: file names and folder sizes of every drive
 └─ glaze-styler     experimental, off by default: app interiors
glaze-files, -tasks, -settings, -notes, -photos, -media, -capture, …
                   the apps; each runs only while open. They and the shell share one library, glaze_apps.dll
glaze-studio       sets everything; runs only while open
```

| Rule | What it means |
|---|---|
| One GPU device | The engine draws the wallpaper **and all glass**. The shell publishes plate geometry; it never captures the desktop. |
| Nothing changes, nothing drawn | Display lists diff; only changed bounds redraw; still wallpaper and still plates cost 0 GPU. |
| Windows integration | Frame styling uses public APIs. The separate, opt-in App styler loads code into allowlisted apps; it stays experimental. |
| Journaled undo | Every change to Windows (taskbar, styling, menus) is journaled and replayed on quit, panic (**Ctrl+Alt+Shift+Backspace**) and crash. If the shell dies, core restores the taskbar and restarts it. |

| Crate | Owns |
|---|---|
| `crates/core` | Supervisor, tray, panic hotkey, styling lifecycle |
| `crates/wallpaper` | The engine: sources, frame pacing, glass passes, overlays |
| `crates/workshop` | Reads a [Wallpaper Engine library](docs/wallpaper-engine.md) and makes its wallpapers themes |
| `crates/sound` | What is playing, as a spectrum, for widgets, bars and web wallpapers |
| [stillkit](https://github.com/Snowy7/stillkit) | The UI library (as `glaze-ui`) and its Liquid Glass renderer, `stillkit-glass` |
| `crates/shell` | Bars, dock, flyouts, desktop menu, widget views, integrations views |
| `crates/widgets` · `crates/bars` · `crates/integrations` | Services: catalog, layout, storage, plugins; app bars and tray; integration providers |
| `crates/studio` | Glaze Studio |
| `crates/files` · `crates/index` | The file browser; the index of names and folder sizes |
| `crates/app` · `crates/apps` | The frame every [app](docs/desktop-tools.md) shares, and the library that holds them all |
| `crates/{tasks,settings,notes,photos,media,capture,clock,calculator,tools,session}` | The apps |
| `crates/writing` | Writing Markdown and code, for Notes and the note on the desktop |
| `crates/agent` | What a [coding agent](docs/agent-control.md) can do with Glaze |
| `crates/logon` | Signing in [without Explorer](docs/no-explorer.md) |
| `crates/assist` · `crates/assistant` | What apps ask the optional [assistant](docs/assistant.md) with, and the program that answers. A workspace of its own |
| `crates/app-styler` | Experimental helper and XAML styling DLL for app interiors |
| `crates/fswatch` | Shared native directory notifications, with no idle polling |
| `crates/desktop` · `crates/config` · `crates/theme` · `crates/tweaks` · `crates/inject` | Win32 plumbing, settings, theme format, Windows styling with undo, which windows may be styled |
| `crates/glass-ipc` | Plate and overlay protocol between the shell and the engine |

More in [docs/ui.md](docs/ui.md) and the [native plan](plans/council/native-plan.md).

## Install

Download `GlazeSetup-*-x64.exe` from [Releases](https://github.com/Snowy7/glaze/releases).
Save any open work in Studio and Files, then run Setup as your regular Windows user.
Setup updates an existing installation in place and keeps your settings. It holds a picture of every
wallpaper; the films and big photos come from this repository the first time you use one.
**Try it first** in Setup runs Glaze for 15 minutes without installing it, then puts your desktop back.
Glaze alerts you when a new release is available and waits for you to choose **Update**.
You can also use **Check for updates** in the tray menu. See the
[installation guide](docs/release.md) for signing, the ZIP option and removal, and
[compatibility](docs/compatibility.md) for how to watch Glaze beside full-screen games. Real games and
anti-cheat environments still need more testing.

## Build from source

You need Windows 10 or 11 and [rustup](https://rustup.rs); the pinned nightly toolchain installs
itself.

```powershell
powershell -NoProfile -File scripts/cargo1.ps1 build --release --workspace
powershell -NoProfile -File scripts/cargo1.ps1 build --release --manifest-path crates/assistant/Cargo.toml   # optional: the assistant
target\release\glaze-core.exe      # engine + shell + tray icon
target\release\glaze-studio.exe    # Studio (also: tray › Open Studio, or the desktop menu)
```

To swap a fresh build into a running desktop (build elsewhere, then deploy; Glaze is down only
for the copy):

```powershell
$env:CARGO_TARGET_DIR = "C:\glaze-targets\main"; cargo build --release --workspace
powershell -NoProfile -File scripts/deploy-local.ps1
```

For local builds, `scripts/live.ps1` builds and deploys in one step. Both it and
`deploy-local.ps1` update the per-user installation recorded by the Glaze installer.
Without an installation, deployment uses the checkout's `target\release` directory.
The default `live` profile uses incremental compilation and skips LTO.

```powershell
powershell -NoProfile -File scripts/live.ps1                         # everything
powershell -NoProfile -File scripts/live.ps1 -Only glaze-wallpaper   # one program
powershell -NoProfile -File scripts/live.ps1 -Release                # full release and update
powershell -NoProfile -File scripts/live.ps1 -NoDeploy               # compile only
```

Full deployments refresh bundled assets and plugins. An open Studio picks up its new
executable on its next launch. Plain Cargo commands leave the desktop alone.
Performance numbers and shipped builds come from `release`, never from `live`.

| Shortcut | Does |
|---|---|
| **Ctrl+Alt+Shift+Backspace** | Panic: stop everything and restore the stock desktop and taskbar |
| **Ctrl+Alt+Shift+W** | Widget edit mode |
| **Win** | The launcher (optional) |

Settings live in `%APPDATA%\glaze\` (`config.json`, `widgets.json`, `bars.json`,
`integrations.json`). Every process watches them and applies changes live. Logs go to
`%LOCALAPPDATA%\glaze\glaze.log`.

## Make your own

- **A custom widget** is one JSON file in `%APPDATA%\glaze\widgets\`. It shows up in the **+**
  picker and in Studio as a native widget, with a `stat`, `list`, `text`, `image` or `gauge`
  layout, fed by a static value, an HTTPS URL (with a JSON path), a file or a command. Its work runs
  only while it's visible:

  ```json
  {
    "title": "Rust release",
    "layout": "stat",
    "source": { "type": "url", "url": "https://api.github.com/repos/rust-lang/rust/releases/latest", "path": "$.tag_name" },
    "refreshSeconds": 3600,
    "size": [3, 2]
  }
  ```

  More examples: [crates/widgets/src/custom_examples](crates/widgets/src/custom_examples).
- **A plugin** is a WebAssembly component with native widget faces, running in the on-demand
  helper. The SDK, examples and lifecycle are in [docs/plugins.md](docs/plugins.md).
- **A theme** is a folder with a `theme.json` (wallpaper, plus optional Windows styling). A shader
  wallpaper is one WGSL function; the rest is in
  [prelude.wgsl](crates/wallpaper/src/prelude.wgsl). Saving reloads it live.
- **A built-in view** is Rust in `crates/shell/src/widgets/` on the kit ([docs/ui.md](docs/ui.md)).

## Roadmap

- **Plugin ecosystem.** More downloadable integrations on the [WebAssembly SDK](docs/plugins.md).
- **Open performance gates:** shell CPU with widgets visible, Liquid Glass on integrated GPUs (2 ms
  per screen), and crash-to-bars recovery under 300 ms.
- **Experimental:** stabilize the App styler and bring the new native services into Studio.

## Credits and licences

- **[liquid-rust](https://github.com/al1h3n/liquid-rust)** by al1h3n, MIT OR Apache-2.0, carried in
  stillkit as [stillkit-glass](https://github.com/Snowy7/stillkit/tree/main/crates/stillkit-glass)
  with both licence texts and the few marked changes (`UPSTREAM-CHANGES.md`). Its look is calibrated against Apple's Liquid
  Glass kit.
- **Wallpapers:** each bundled theme's author, source and licence is in
  [themes/CREDITS.md](themes/CREDITS.md), with the source audit in
  [docs/research/wallpaper-sources.md](docs/research/wallpaper-sources.md). Some are
  **non-commercial** and marked so there.
- **Icons:** [Lucide](https://lucide.dev) outlines, ISC (licence in
  [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md#icons-and-fonts)), and Windows' Segoe Fluent Icons
  for the Fluent style.
- **Everything else:** [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) summarizes every
  third-party licence. [THIRD-PARTY-NOTICES-crates.md](THIRD-PARTY-NOTICES-crates.md) has the full
  licence text of every Rust crate in the programs and bundled plugins.

Glaze itself is MIT licensed; see [LICENSE](LICENSE).

## Documentation

Every doc, with a line on each: [docs/README.md](docs/README.md).
