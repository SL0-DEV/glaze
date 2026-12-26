# Native desktop widgets

N4 hosts all 17 built-in widget ids in `glaze-shell`, using `glaze_ui`. `crates/widgets` is a
services library. There is no widget executable, HTML entry point, widget WebView environment,
SDK, shell page, CSS plate renderer, backdrop file request or HTML-widget fallback. Web and app
wallpapers retain their own WebViews/capture path (D-W).

## Windows and glass

Each desktop widget is a top-level `Kind::DesktopChild { parent: progman }` surface. The historic enum name
means desktop layer; it is **not** a `WS_CHILD`. A Windows 8+ / PerMonitorV2 shell manifest is embedded.
N0.2 measured that ULW/GDI children of raised Progman are invisible and WGC cannot exclude children.
The selected order is ordinary app > widget > engine glass > Progman. Top-level widgets can be
excluded from the web/app wallpaper desktop overlay. See [ui.md](ui.md#desktop-windows-n4) for the
surface contract and [engine-notes.md](engine-notes.md#glass-overlays) for the measured engine result.

Activation cannot raise a widget through app windows. Window-event reconciliation repairs the
contiguous desktop band, restores widgets after Show Desktop, and recreates windows after Explorer
restarts. No idle z-order timer runs. Every rounded surface body is filled at `Rgba::HIT` so transparent
glass content receives pointer input. Corners remain click-through. Monitor work areas and grid
cells are stored logically, then converted to physical pixels with each monitor's DPI; a monitor
change rebuilds text, images and surface geometry.

Glaze remembers each monitor's Windows device path. If a monitor temporarily takes another
monitor's display number during wake, Glaze keeps both saved layouts intact. Once Windows
reports an unambiguous mapping, widgets follow their monitors, including a swap of display numbers.

Widget geometry is published through `crate::glass::publish(Source::Widgets, &Monitor, &[Plate])`.
`Plate { id, rect, radius, material: Material { clarity, blur, refraction, highlight, tint } }`
uses monitor-local physical pixels; `id` is the client HWND as `u64`. The merger keeps bar and widget
plates independent. The engine draws the wallpaper and frosted plates; widgets draw transparent
content. Default blur is **12 px at 96 DPI**. Geometry/material changes publish once; dragging
publishes each active frame. Widgets never capture the desktop. Frosted glass over this worktree's
rain-city engine was inspected live; the final README screenshot is pending the next desktop window.

The overlay preset (including media-pill) uses an activating topmost `Kind::Popup` surface and follows `overlay`. While arranging it moves into the desktop band, then returns to its configured layer on exit.
Desktop presets stay in the desktop band below ordinary apps. Live glass over an app behind a topmost
widget still needs the engine's overlay consumer; the wallpaper plate seam does not capture apps.

## Edit mode

Ctrl+Alt+Shift+W toggles edit mode; so do the desktop menu's and the tray's "Edit widgets", and
"Edit widgets" in any widget's menu (which also selects that widget). The registered
`glaze.widgets.edit` message to the message-only `glaze.widgets.host` window still works for
Studio/core callers (wParam: 0 off, 1 on, 2 toggle). Edit mode is refused during a hold (it
exits when a hold begins); asking for it then puts "Resume Glaze to arrange widgets" on each
visible widget until the hold ends.

**What you see.** A faint dot marks each grid corner on every monitor, and a pill floats on the
primary one, top centre (bottom when widgets block the top): Add widget, Undo, Redo and Done,
over one status line. The status line gives a hint for the mouse and keyboard, the outcome of the
last action ("Removed Weather. Ctrl+Z brings it back."), why an edit was refused ("Not enough room
there…"), or what blocks arranging: an unreadable `widgets.json`, or instances it lists under
an invalid id ("skipped “Clock.Main”. Ids use only a–z, 0–9 and -…"; `layout::invalid_instances`
names them; the parser skips them so the rest stay editable). Problems take two lines in the
palette's warning colour. Nothing outlines the glass.

**Selection.** One widget at a time is selected: a press selects it and starts a drag, Tab and
Shift+Tab step through widgets in reading order (display by display), a click on empty desktop
or Escape deselects. Only the selected widget shows controls, macOS-style: remove (×) at the top
left, "…" (its menu) at the top right and a grip in the bottom-right corner. Every edge and
corner resizes.

**Moving and sizing.** Drag and all eight resize edges/corners snap to the per-monitor grid, one
cell at a time, with a ghost under the pointer showing the target (a soft wash; the palette's
destructive tone where the drop would be refused) and a spring on drop. Moves first try to swap
a single neighbour into the original cell; otherwise overlapping neighbours shift down, then
right in reading order. If they cannot fit, the whole edit is refused, the widget springs back
and the pill says why. Dragging across displays moves a widget between monitors. The widget
menu's Small, Medium and Large are two thirds, all and four thirds of the default size, fitted to
the manifest and the room left (`edit::size_presets`).

**Keyboard.** The pill takes the keyboard when edit mode opens, and every edit surface routes
keys to the selection: arrows move it one cell (past the grid's edge onto the display on that
side, `edit::beyond`), Shift+arrows resize it (the opposite edge stays put from the top/left),
Delete or Backspace removes it, Ctrl+D duplicates it, Enter, the menu key or Shift+F10 opens its
menu, Ctrl+Z undoes and Ctrl+Y or Ctrl+Shift+Z redoes. With nothing selected Enter opens the
picker. Escape deselects, then leaves edit mode.

**Undo.** Every committed edit of the session (move, resize, add, duplicate, remove, a menu size
or option) can be undone and redone, up to 100 steps; leaving edit mode or another writer's
change to `widgets.json` clears the history. A removed instance keeps its `widget-data` until
the session ends, so undo brings it back whole; its id is not reused meanwhile. Data is deleted
only for instances still removed when edit mode ends (or the shell stops).

**Duplicate** copies settings and data (owned files rebased, as below) to the nearest free spot
beside the original (right, below, left, above, else the first free spot) and selects the copy.
Instance limits apply. The display-frame ticker is armed only during dragging/resizing,
crossfades, flip transitions or finite launch feedback. Ctrl+Alt+Shift+O and the legacy overlay
message remain accepted by the native host.

**Writing in a widget.** Everything typed on the desktop goes into one kind of field, a windowless
RichEdit whose caret the renderer draws (a layered window never shows the system's).

- A note is written where it is read: the same letters, sizes and marks, with the caret where the
  click was. Lists go on with Enter and move with Tab, a click on a box ticks it, Ctrl+B and Ctrl+I
  mark, and pasting takes plain text (`widgets/writing.rs`, on the `glaze-writing` crate that Notes
  uses too).
- A task is edited in place too, over up to four lines, with its words standing still. It keeps what
  was typed when the focus goes elsewhere, a new one as well; Escape takes it back. Enter on a new
  task starts the next one. Long tasks read on two lines, and the menu has Clear completed.
- An event has its title, day and time in three fields. A day is typed as `25`, `25/12`, `fri` or
  `tomorrow`, a time as `9:30` or `5pm` (nothing: all day), or stepped with the arrows. Tab goes
  round, Enter saves, Escape cancels, the bin deletes an existing event, and a click elsewhere
  leaves the event open. Days say their year only when it is another one. Where the month
  has no room for a list, a click on a day with events shows them in its place.
- A timer's length is typed on the dial while it stands still: `25`, `1:30`, `90s`, `1h 20m`.
- While something is typed, the widget's menu begins with Cut, Copy, Paste and Select all.

With the pointer on a day of Activity, the total's place says that day's count and date.

**The widget menu.** Right-click any widget, in edit mode or not (or use "…", Enter or the menu
key on the selected one), for a kit menu: the widget's name, its quick sizes, its quick options
(switches for booleans, a submenu of choices for selects, presets for numbers, from the
manifest's settings schema and its `when` conditions; options a widget no longer draws, such as
weather's `animate`, are left out), Edit widgets (outside edit mode), Duplicate, Remove widget
and "More settings…", which opens this widget's page in Studio (`glaze-studio --widget <instance>`)
for text, lists, pictures and everything else. Remove
and Duplicate from outside edit mode open edit mode first, so the pill can offer the undo.
A plugin's options use the same rows and reach it as `event::options`.

Add widget (or Enter with nothing selected) opens the widget picker under the pill;
right-clicking empty desktop opens it at the pointer, and a pick lands in that cell when it is
free. The picker (kit popover) has a search field (name, category or id), a list grouped by the
manifest's `category` (Time, Info, Media, Productivity, System, Integrations, then others, then
Other), and a preview of the selected widget at its default size with Add. Up/Down move the
selection, Enter adds (and selects the new widget), Escape or a click outside closes it. Any
number of instances can be added unless the manifest's `instances` rule says otherwise; a
refusal shows in the picker.

**Grid.** The grid fills each monitor's usable area (the monitor less the top bar's band and a
fixed dock's band; an autohiding dock reserves nothing, so widgets reach the bottom edge) inside
`grid.margin`: as many whole icon cells as fit, stretched edge to edge, each split in two
(`layout::SUBDIVISION`). So whole cells always fill the area exactly, at about half the icon cell.

**Sizes.** A manifest's `size` (`default`, `min`, `max`, in fine cells) allows every size from
`min` to `max`; there is no `allowed` list. Views pick their layout from their box
(`SizeClass` and their own breakpoints); `every_widget_renders_inside_its_frame_at_every_size`
renders every widget at every size on 96 and 75 DIP icon grids and fails on paint outside the frame.

## Hours and calendars

Set `time.hours` in `config.json` to `"12"`, `"24"` or `"auto"`. Automatic mode follows the
clock in the bar, or Windows' regional one without any, and honors a clock widget’s own `format24` setting. The event editor
accepts either style, including `9pm`, `9.30` and `21:30`. Saved event times stay in 24-hour
format and event dates stay Gregorian.

`time.hijri` takes `"off"`, `"beside"` (Gregorian months) or `"primary"` (Hijri months).
`time.hijri_method` defaults to `"umm-al-qura"` for AH 1318–1500 and uses the tabular
calculation outside that range. Choose `"civil"` for tabular dates throughout. A positive
`time.hijri_offset` advances the displayed Hijri date. The range is −2 to +2 days.

`time.first_day` accepts `"auto"`, `"saturday"`, `"sunday"` or `"monday"`. A specific
`weekStart` on a widget takes precedence. Enable `time.week_numbers` for a leading column
in calendars. Monday starts use ISO weeks. Other weeks begin with the week containing January 1.

## Look and layouts by size

Views lay themselves out by the card's own box, as the old container queries did, at any DPI
(sheets at 100%: [media](media/native/polish-sizes-media.jpg),
[calendar](media/native/polish-sizes-calendar.jpg), [weather](media/native/polish-sizes-weather.jpg),
[system rings](media/native/polish-sizes-system-rings.jpg) and
[bars](media/native/polish-sizes-system-bars.jpg), [clock](media/native/polish-sizes-clock.jpg);
[media at 150%](media/native/polish-sizes-media-150.jpg)):

| Widget | Layouts |
|---|---|
| now playing | tile under 150 px wide (play on the cover); compact under ~130 px tall; row from 1.3:1 (cover left, source, title, artist, scrubber with times, transport); column otherwise |
| calendar | today tile under 150 px wide; week strip in short cards; month with + ‹ › in the header, today on a filled disc, the selected day ringed |
| weather | tile; one line in short cards; regular (place, temperature, condition, H/L); plus hours and a daily list with range bars when tall |
| system | rings on the grid that makes them largest; bars and sparklines as rows, side by side in short cards |
| clock | numerals fitted to the card, a smaller AM/PM, a date that shortens to fit |

Shared drawing: the `Ink` contrast steps (secondary text at 74%), the Segoe UI Variable ramp with
a 10.5 px floor, Segoe Fluent icons, round icon buttons with hover and press washes, a primary disc
tinted by the cover, and one hover/press wash for other clickable rows and cells (never the card
body). A click gives no focus ring; the keyboard does.

## Paused

While the host holds widgets (Glaze paused from the tray or `"paused": true`, battery, a
fullscreen app or a game), they keep their last content and fetch nothing. A widget that has no
data yet (weather before its first forecast, system before its first sample, media with no
session, headlines and prices before their first fetch, a plugin that has not started) shows
"Paused" under a pause icon with the reason ("Glaze is paused. Resume it from the tray.",
"Resumes when your PC is plugged in", "Resumes after your game", "Resumes when you leave full
screen") instead of a loading message that would never end (`Ctx::waiting`, `Model::paused`).
Each widget repaints once when a hold starts or ends; an unchanged list presents nothing.

## Views and scheduling

| Widget ids | Native behavior |
|---|---|
| `clock` | digital, dial, flip, greeting and world clocks; minute default, optional seconds |
| `calendar` | reusable `glaze_ui::calendar::MonthGrid`, month navigation, day/agenda and local event entry |
| `now-playing`, `media-pill` | one media view, session metadata/artwork and transport controls; ids retained. The pill over the windows and its glass go away while nothing plays |
| `quick-toggles` | Control Center's switches (`widgets/switches.rs`), read when shown, when the pointer comes, after a change and once a minute; Display, Battery and a tile with nothing to switch open their page, and the menu opens any tile's |
| `launcher` | real app icons, launches, editable web search; starts with Glaze's own apps |
| `weather` | linked weather service, cached Open-Meteo data, WinHTTP worker |
| `system-monitor` | CPU, memory, GPU and network snapshots; visible-only 2 s samples |
| `timer` | focus/break/custom modes, start/pause/reset/skip and shared activity counts |
| `countdown` | wall-clock remaining digits at the displayed resolution |
| `photo` | bounded WIC decode, cover/contain and finite crossfade |
| `notes` | native reading view and windowless RichEdit editing |
| `todo` | check, edit, remove and add with the same native text component |
| `rss` | parsed feeds, cached items and native link actions |
| `crypto` | cached prices/changes fetched on a worker |
| `heatmap` | shared todo/timer activity counts |
| `quote` | deterministic daily/hourly selection or click to change |

There is no ambient animation. Media spectrum capture is opt-in (`variant = "viz"`); otherwise
there is no audio capture worker. Media uses the [shared integration provider](integrations.md);
the provider changes on SMTC events. Visible playing widgets interpolate their displayed timeline
once per second; paused media has no progress tick. Legacy photo motion, weather animation and
media glow settings remain readable data but
produce no ambient animation. A default clock schedules the next minute boundary, calendars the
next day, running timers the next displayed second, and paused timers nothing. Photo fades last
350 ms. Network workers block on a channel between requests; HTTP never blocks the UI thread.
Cover, display and hold facts stop subscriptions, timers and transient text fields and release
hidden surface bitmaps. Stats subscriptions request only fields actually shown; hidden disks and
connection details incur no query. Waits round up to whole milliseconds, avoiding early-wake spins.
No scheduled redraw occurs when a display list is unchanged. CPU/RAM/GPU percentages and meter
fills use the same rounded precision; undisplayed raw counter changes do not dirty the view.
Network counters cache physical interface identities and invalidate through Windows interface-change
notifications; traffic and link state are still sampled each interval. Zero-valued GPU engine rows
skip name parsing/hashing. Stats request only visible fields; `interval` retains the manifest's
string values `"1000"`, `"2000"` (default) and `"5000"` milliseconds. Histories use stable metric ids,
including network and each drive, so disabling a preceding metric never swaps traces.

Scrollable notes, tasks, feeds, event lists, world clocks, forecasts and app lists expose all content.
Wheel, arrows, Page Up/Down and Home/End move the viewport; Tab/Shift+Tab traverse visible actions,
and Enter/Space invoke them. Task rows also accept F2 and Delete. A launcher query's first Escape clears it and its second Escape exits the field.
Focus has a visible outline. Hover reveals full media metadata and heatmap date/count descriptions.
Launcher hover magnification and finite launch feedback run only in response to input.

`Op::Clipped { rect, ops: Arc<[Op]> }` clips retained rendering; widget viewports separately clip their hit geometry. Studio's existing `Op::Clip { rect }` / `Op::Unclip` markers remain supported. Retained damage remains local to
the changed children. Widgets use `Surface::present_sparse` to draw disjoint changed meter bounds
with one layered-window present. Text bounds follow measured glyphs rather than their layout cells.
`Op::Emphasis { rect, text, style, color, italic, strike }` supports the notes Markdown subset without
changing the shared `TextStyle` contract. RichEdit remains responsible for editing, selection,
clipboard, IME and undo; wheel coordinates are converted to client pixels for its hit testing.

`glaze-shell` initializes `Widgets` after `Bars::new` has presented and after a message-loop turn.
The initialization cannot run ahead of the first visible bar. Facts arriving before it are applied
before the first widget paint or provider request.
`widgets_init_ms` and `widgets_ready_ms` are separate startup markers; they can be compared with the
bar's `first_paint_ms`. Widget surfaces use the deferred-accessibility constructor. Desktop-band
repair follows window events, coalesced by a one-shot 50 ms deadline, with a final repair 250 ms
after foreground changes to settle Explorer's animation. Two ordered passes converge paired glass
windows. There is no idle z-order timer. Coverage location hooks follow only the foreground process
and Explorer; a cached top-level set distinguishes destroyed apps from child-window churn. The
hooks run on the shell's `win-events` thread, which wakes the UI loop once per 25 ms batch that
changed something (cursor moves over the foreground app never reach it).

## Layout and existing data

`%APPDATA%\glaze\widgets.json` (version 2): `grid`, `appearance`, and `instances`, with each
instance's `instance`, `widget`, `monitor`, `cell`, `size`, `appearance`, and `settings`. Instance ids
are stable. `now-playing` and `media-pill` are not renamed. The library's `layout.rs` owns grid
conversion, placement, migration and atomic saves. Missing files get six widgets: clock, calendar,
media, weather, monitor and notes. An intentionally empty or invalid existing file is never reseeded.
Version 1 files (cells of the icon grid) are upgraded once by the shell (`Layout::upgrade`: cells
and sizes double, which keeps every rectangle exactly, since the fine grid subdivides the icon
grid) and saved; parsing alone never upgrades, so Studio's raw edits stay in the file's own units.
The version-1 file is kept byte for byte as `widgets.json.v1` before the first version-2 write.
A layout from a newer Glaze is never "unreadable": Studio says "This layout was saved by a newer
glaze. Restart Studio to update." with only Restart (no Start over, no edits), and the write
guard refuses to write over a newer file or to write an older version over a newer one. If an
older Glaze still writes a version-1 layout over the upgraded one, the shell keeps that file
beside it and puts its own layout back. Start over always asks first and keeps
`<file>.<YYYYMMDD-HHMMSS>.bak`. Deploys swap an open Studio's exe so a restart updates it.
Invalid live reloads retain the last valid layout. Every layout save also parses the current file
at the write boundary, including edits arriving before a watcher notification. Unreadable or invalid
files refuse the write; invalid bytes are preserved in a non-overwritten `widgets.json.bak` (then
`.bak.1`, etc. for different contents). `widgets.json.previous` holds the prior valid version.
The picker displays the error; writes resume only after a valid reload. Layout changes are
committed in memory only after their save succeeds. Removal cleans data/picked files only after that
commit. Duplication rebases owned URLs recursively in settings and stored data, copies private files,
and refuses conflicting destination data instead of replacing it. A failed copy/save rolls back only
newly created duplicate data. Storage writes likewise refuse malformed existing JSON.

`widget-data/<instance>.json` stays a JSON object (1 MB limit), with the existing keys: notes `text`,
todo `items`, timer `state`, and feed/crypto/weather caches. Shared activity lives
under `widget-data/_shared/`. Unknown settings keys and unrecognized widget instances survive layout writes; unknown structural
fields are rejected by the existing layout validator. Picked local URLs
and existing crypto cache shapes are read without rewriting the user's data. Notes/todo changes
save after 400 ms or on blur, hide and exit. Goldens and migration tests use old-format data.

The 17 original settings schemas are compiled under `crates/widgets/src/catalog/`. The library's
`registry::builtins() -> Registry` returns them. Studio reads these same files for its existing
settings forms; its layout stage uses name placeholders until N7 provides native previews. CSS
appearance paths are retained as data but are not loaded. Native views use theme tokens/materials.

## Services API

The `glaze-widgets` library exports `layout`, `storage`, `registry`, `manifest`, `look`, `media`,
`stats`, `audio`, `appicon`, `plugins`, `rpc`, `wake`, `display`, `files`, `pick`, `userinfo` and feed
parsing. `bridge` contains typed service replies/errors, not a web message bridge.
`Waker::for_window(Sender<Msg>, HWND, message: u32)` posts service completions to the UI inbox;
thread-message wakeups remain available for other hosts. All UI and RichEdit objects stay on one
thread. External JSON-RPC plugins remain separate trusted processes.

## Plugins

A plugin is data/service code, not a widget renderer. Native views must explicitly call its declared
methods or subscribe to its declared events. Installing a plugin does not load HTML, JavaScript or
arbitrary UI. The supported consumers are Studio's declared setting-search calls and explicit Rust host/view
integrations through `Plugins::call`/`subscribe`; there is no generic desktop provider renderer or
user-configurable arbitrary plugin view. Built-in weather/RSS/crypto use their linked native worker.
Retaining plugin manifests does not promise an HTML or automatic provider UI. See
[writing-widgets.md](writing-widgets.md) for the JSON-RPC contract and examples.

## Validation

`src/widgets/check.ps1` runs the widget goldens (one per widget, plus edit mode's pill, selected
widget and grid, and the paused states), semantic hit targets, scheduling, old-format
storage, drag collision/snap and desktop activation checks under the desktop lock. UI checks
include exact sparse/full meter pixels, calendar and RichEdit drawing/selection/undo. `src/widgets/live.rs` is a release
fixture with six actual widgets and a warmed native menu, and can exercise activation, Show Desktop,
Explorer restart, hit-testing and Unicode keyboard entry. The follow-up validation commands below use isolated data and the shared desktop lock.
`artifacts/n4/` retains the original N4 measurements; current follow-up evidence lives under
`src/widgets/evidence/`. The performance gate is separate from source parity status.

## Studio settings and persisted content

The catalog is the authoritative typed data model: defaults, ranges, allowed selections, list item
fields, groups, file types, size/instance limits and replacement aliases remain compiled unchanged.
Studio owns settings forms; native widgets consume these keys. Unknown saved settings survive layout
writes. Empty file selections are retained, and private image URLs keep their existing wire format.

| Widget | Settings (complete key inventory) | Catalog |
|---|---|---|
| `calendar` | `variant` (select), `weekStart` (select), `weekNumbers` (boolean) | [schema](../crates/widgets/src/catalog/calendar.json) |
| `clock` | `variant` (select), `format24` (boolean), `showSeconds` (boolean), `showDate` (boolean), `zones` (list), `name` (string), `font` (font) | [schema](../crates/widgets/src/catalog/clock.json) |
| `countdown` | `style` (select), `title` (string), `date` (string), `time` (string), `afterwards` (select), `showSeconds` (boolean), `startDate` (string) | [schema](../crates/widgets/src/catalog/countdown.json) |
| `crypto` | `coins` (list), `currency` (select), `showChange` (boolean), `refreshMinutes` (number) | [schema](../crates/widgets/src/catalog/crypto.json) |
| `heatmap` | `variant` (select), `source` (select), `weekStart` (select), `labels` (boolean), `legend` (boolean) | [schema](../crates/widgets/src/catalog/heatmap.json) |
| `launcher` | `variant` (select), `shortcuts` (list), `labels` (boolean), `iconSize` (slider), `search` (boolean), `engine` (select), `customUrl` (string) | [schema](../crates/widgets/src/catalog/launcher.json) |
| `media-pill` | `variant` (select), `progress` (boolean) | [schema](../crates/widgets/src/catalog/media-pill.json) |
| `notes` | `fontScale` (slider) | [schema](../crates/widgets/src/catalog/notes.json) |
| `now-playing` | `variant` (select), `tint` (boolean), `glow` (slider), `viz` (select), `sensitivity` (slider) | [schema](../crates/widgets/src/catalog/now-playing.json) |
| `photo` | `variant` (select), `image1` (image), `image2` (image), `image3` (image), `image4` (image), `image5` (image), `image6` (image), `interval` (slider), `motion` (slider), `shuffle` (boolean), `fit` (select), `caption` (string) | [schema](../crates/widgets/src/catalog/photo.json) |
| `quick-toggles` | `variant` (select), `wifi` (boolean), `bluetooth` (boolean), `focus` (boolean), `airplane` (boolean), `nightlight` (boolean), `sound` (boolean), `display` (boolean), `battery` (boolean) | [schema](../crates/widgets/src/catalog/quick-toggles.json) |
| `quote` | `mode` (select), `source` (select), `custom` (list) | [schema](../crates/widgets/src/catalog/quote.json) |
| `rss` | `feeds` (list), `variant` (select), `maxItems` (number), `showSource` (boolean), `showTime` (boolean), `refreshMinutes` (number) | [schema](../crates/widgets/src/catalog/rss.json) |
| `system-monitor` | `variant` (select), `cpu` (boolean), `ram` (boolean), `gpu` (boolean), `net` (boolean), `disk` (boolean), `battery` (boolean), `drives` (string), `interval` (select), `vary` (boolean) | [schema](../crates/widgets/src/catalog/system-monitor.json) |
| `timer` | `focusMinutes` (number), `shortMinutes` (number), `longMinutes` (number), `customMinutes` (number), `sessionsBeforeLong` (number), `autoAdvance` (boolean) | [schema](../crates/widgets/src/catalog/timer.json) |
| `todo` | `title` (string), `addPosition` (select), `list` (select), `hideDone` (boolean) | [schema](../crates/widgets/src/catalog/todo.json) |
| `weather` | `variant` (select), `city` (place), `units` (select), `animate` (boolean) | [schema](../crates/widgets/src/catalog/weather.json) |

Per-instance files remain JSON objects at `widget-data/<instance>.json`. Notes store `text`; tasks
store `items: [{ text, done }]` (300 maximum), unless their `list` is `shared`. Calendars and shared
to-dos live in `agenda.json` (`glaze_config::agenda`: events `{ id, title, date, time, color }` with
`YYYY-MM-DD`, optional `HH:MM` and a color index 0–5), which the launcher, the home panel and agents
use too. `events` in a calendar's file is what it kept for itself up to 0.6.15: it is taken over
once and stays there for an older Glaze. Timer `state` retains
`mode`, `total`, `remaining`, `endsAt`, `finishedAt`, `sessions` in milliseconds. Exiting a long break
resets its session cycle; delayed focus completion credits its actual local finish date. Session task
credits move with list insertions/deletions so unchecking reverses the right day's completion.

RSS/crypto `cache` keeps source identity, `at` (epoch ms), items and per-feed errors or quotes. Old
coin-id keyed crypto caches are read without rewriting on load. Current-price precision follows the
currency/value. RSS merges newest first with global deduplication and keeps cached content on failure.
Weather's ten-minute cache remains owned by the linked service under `plugin-data/weather`. Photo
settings own `image1`–`image6`; broken files advance/retry on bounded deadlines and keep a good image
visible. Heatmap history remains in `widget-data/_shared/activity.json` under `todo` and `timer`.

Notes render headings, both bullet kinds, indented task boxes, quotes, rules, bold, italics, code and
strike as text operations; no HTML is evaluated. Material/text settings retain layering and resets,
active-palette auto accent, opaque solid fill, optional text shadow and distinct minimal/depth/paper/
aero/liquid native treatments. Deliberately removed CSS, noise, gradients, glow and ambient motion
remain readable data and do not regain renderers.

## Widget parity follow-up validation

`src/widgets/check.ps1 [-Bless] [-Studio] [-BlessStudio]` runs widget goldens/click targets and UI checks under the shared
desktop lock. `src/widgets/validate-live.ps1 [-Samples 3]` runs this worktree's release engine
and actual shell with rain-city, production bars/dock and six production widgets, captures
`docs/media/`, and uses the official 60-second measurement tool. A sleeping fixture helper seeds
the layout and holds paused-media, display-awake and visible-desktop guards; it creates no product
surfaces. The measured CPU/RAM row is `glaze-shell`. The script then launches the shell three
times with those six configured instances and records spawn/first-bar/widget-init markers. Original
processes, arguments and desktop state are restored in `finally`. Raw evidence lives under
`crates/shell/src/widgets/evidence/production/`; `-Interactions -Samples 0` records interaction checks separately
in `evidence/interactions/`. `-Debug -Samples 0` is diagnostic only; measurements require release.
`-HostFixture` runs the component host for counters, not the full-shell CPU/RAM qualification.
No dev server is needed. Production checks require six actual hit-testable widgets before and
after sampling, and both shell and helper must exit successfully. The helper wakes an already-idle
display with a zero-distance mouse move and restores its execution-state requirements on exit;
saved power-plan settings are untouched.
Idle samples start after a full minute of warm-up with all six widgets visible; cold startup is
measured separately. The earlier 18-second warm-up results remain in `evidence/before-full-warmup/`.
The gate fixture prints hit/counter/cost checkpoints before and after external sampling. Its own
periodic CPU/thread/window diagnostics run only in `-Profile`, so they do not pollute idle gates.
GPU sampling uses raw busy-time/timestamp deltas, with owned counter identities preserved across
reordering and process churn. A live comparison against Windows' formatter checks identical values;
the sampler opens no graphics device or vendor driver. Widget file watches use native directory
signals and indefinite waits instead of the generic Windows backend's 100 ms worker tick. The
shared integration configuration watch uses this same helper; bar watches are unchanged.
Cancellation is nonblocking, with the stop handle shared until the worker exits. This also permits
service watches owned by thread-local state: Windows terminates other workers before process-exit
TLS destruction, so joining them from that destructor is invalid. A subprocess regression exercises
that Windows shutdown ordering.
`-Profile -Samples 0` is a separate diagnostic: it compares the six-widget fixture, the same fixture
without system-monitor, and bars alone, including UI/worker CPU and sampling/painting costs. These
different phases are not combined into a gate result.
`-ProductionProfile` separately compares six instances, no instances, and no desktop menu;
`-StatsProfile` compares all metrics, no GPU metric, and no GPU/network metrics. These are
diagnostic reductions, never idle-gate qualifications. `-WithoutDesktopMenu -Samples 1` keeps
the six widgets and isolates the menu. The failed and diagnostic sets remain in their own folders.

Additional public services for Studio/native callers:

```rust
// Existing guarded API (signature unchanged):
Layout::save(&self, path: &Path) -> anyhow::Result<()>;
// Studio's raw JSON follows the same validation, backup and refusal at the write boundary:
Layout::save_value(value: &serde_json::Value, path: &Path) -> anyhow::Result<()>;
// New duplicate/storage helpers:
Storage::duplicate(&mut self, from: &str, to: &str) -> anyhow::Result<()>;
Storage::remove(&mut self, instance: &str) -> anyhow::Result<()>;
pick::rebase_value(value: &mut serde_json::Value, from: &str, to: &str);
pick::copy_instance_checked(root: &Path, from: &str, to: &str) -> anyhow::Result<()>;
// Shared sampler fields are all bool: gpu, disks, net, battery, network.
Stats::subscribe_fields(&mut self, instance: &str, sub: &str,
    interval: Duration, now: Instant, fields: SampleFields);
Stats::refresh_devices(&mut self);
// Deferred host startup applies buffered facts before its first widget frame:
Widgets::new(ui: &mut Ui, window: HWND, initial_facts: &[(usize, isize)])
    -> anyhow::Result<Widgets>;
// Additive UI APIs:
DisplayList::damage_regions(&self, old: &DisplayList) -> Vec<Rect>;
Surface::present_sparse(&mut self, ui: &mut Ui, origin: (i32, i32),
    size: (u32, u32), list: DisplayList) -> anyhow::Result<bool>;
// A sleeping worker; changed runs on that worker after the watched file's bytes change.
glaze_ui::FileWatch::new(path: &Path, changed: impl Fn() + Send + 'static)
    -> anyhow::Result<FileWatch>;
```

Existing edit/overlay/layout/data inbox message values and registered Studio/core messages are
unchanged. No engine protocol or engine source changed. The startup seam is in `shell/src/main.rs`,
outside widget directories because the shell owns the order of its hosts. Studio's `stage.rs`
translates/fades the two new rendering operations; its widget duplication action uses owned-file
copying with rollback, and `docs.rs` routes widget saves through the guarded raw JSON API. Ten Studio
goldens and their README copies reflect the completed widget previews. The live runner writes
`docs/media/widgets-native-glass.png` after confirming all six widgets are visible. The last attempt
had T3 covering one monitor, so that screenshot was rejected and is not included as README evidence.
Studio's explicit "Start over" action also retains immutable widget recovery copies; resetting
another malformed layout never replaces an earlier backup.

`shell/build.rs` delay-loads `pdh.dll` and `winhttp.dll` until their first service calls. Startup
evidence checks that PDH is absent at the first bar and records private memory after widgets are
ready. The native shell's application manifest remains executable-only so Studio can link its
view library. Native Studio previews exposed an order-dependent WinRT `Package::Current` factory
crash in notification identity checking; `integrations/src/notifications.rs` now probes the same
identity with `GetCurrentPackageFamilyName`, without retaining a COM factory between test threads.
This also adds `Win32_Storage_Packaging_Appx` to that crate's Windows features.

The shared SMTC snapshot now exposes `position_ms`, `duration_ms` and `position_at_ms`
(`Option<i64>`, Unix milliseconds for the last field), with timeline-change notifications.
The adapter emits seconds plus `_at` for the existing widget view; unsupported/live timelines
remain null. Timeline notifications read only the timeline; they do not reread track metadata.
Decoded album art and its blurred/tinted material are retained until the artwork value changes.
The provider has no sampling timer. Necessary shared-media edits outside widget
ownership are `crates/integrations/src/media.rs` and
`crates/shell/src/integrations/media.rs`, so the shared adapter retains elapsed/duration parity.
Desktop surfaces also emit `Event::Activated`; normal mouse activation permits keyboard editing
while the existing desktop position guard prevents automatic raising over apps.

Sparse updates acquire one WIC read lock for all dirty regions and omit unchanged position/size
from the layered-window update. Each canvas retains at most 64 immutable arc geometries so repeated
displayed values reuse their paths. Retaining only one value rebuilt too much geometry in live
measurements, so that experiment was discarded.
Thirty seconds after widget startup, one heap-cache optimization asks Windows to decommit unused
LFH memory. Live widget data and render caches stay allocated; this adds no periodic idle task.
Its effect on the final memory gate has not been measured. This uses the documented
[HeapOptimizeResources operation](https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapsetinformation).

The additional read-only inbox message `WM_DIAGNOSTICS = WM_APP + 104` (payload zero) logs widget
present counters, visibility/rectangles and `WorkCosts`; the host never schedules it. Existing
`WM_EDIT`/`WM_OVERLAY`/`WM_LAYOUT`/`WM_DATA` remain `WM_APP + 100` through `+103`; edit/overlay
payloads in `lParam` are 0 off, 1 on, 2 toggle. Registered control names remain
`glaze.widgets.edit` and `glaze.widgets.overlay` on `glaze.widgets.host`.

The additive rendering operations have these exact fields (existing `Clip`/`Unclip` remain supported):

```rust
Op::Clipped { rect: Rect, ops: std::sync::Arc<[Op]> }
Op::Emphasis {
    rect: Rect, text: std::sync::Arc<str>, style: TextStyle, color: Rgba,
    italic: bool, strike: bool,
}
Event::Activated
```

## Implementation handoff, 2026-11-05

Source parity is closed for every retained widget/host row in `plans/native/parity.md`: all 17
widgets, edit mode, settings data, scrolling, keyboard controls and error/empty states. Settings
forms remain in Studio. P0 regression coverage includes malformed files at startup and during a
warm session, storage corruption behind a populated cache, immutable recovery copies, owned-photo
URL rebasing, destination refusal and duplicate rollback. Studio retains the shell preview exports
`widgets::{model,time,view,tokens}` and its 27 tests pass.

The final live qualification is **pending**, explicitly deferred by the user. No further desktop
runs were made after that instruction. The last attempt was rejected before measurement because
T3 covered the second monitor (three of six widgets were visible). Earlier display-off attempts
were also rejected. Their partial folders cannot qualify the current source.

The last valid full-shell set before the discarded geometry-cache experiment is retained in
`evidence/production-before-current-geometry/`. Both visibility checks were six of six, the shell
and seed helper exited with code zero, and the release wallpaper engine was built from this
worktree. These are historical measurements, not certification of the final tree:

| Gate | Measured evidence | Result / remaining work |
|---|---|---|
| Shell idle CPU ≤0.1% of one core | 0.05%, 0.16%, 0.08%; median **0.08%** | Historical median passes; final source needs rerun. |
| Shell private memory ≤40 MB | 42, 41, 41 MB; median **41 MB** | Historical result fails; final startup heap release is unqualified. |
| Spawn → first bar ≈73 ms | 263.251, 255.440, 221.090 ms; median **255.440 ms** | Target not met. |
| Widgets start after first bar | All three starts; widget init at 2013.6, 1742.6, 1852.1 ms; PDH absent at first bar | Deferred startup verified on the historical set. |
| Clock one present/minute; zero unscheduled widget presents | Component trace: 202.942 seconds, four minute boundaries, 101 nonclock presents at the visible 2-second sampling cadence | No extra presents in that trace; production scheduling still needs final qualification. |
| Widget goldens and click targets | All 17 widget images and hit maps; shell widget checks **18 passed**, two explicit probes ignored | Pass. |
| Shared UI, Studio and data/service tests | UI **33 + 1**, Studio **27**, widgets **124** (three probes ignored), integrations **10** passed | Pass; strict clippy passes on changed production targets. |
| Real desktop interactions | Twelve app activations, transparent-body hit, Arabic keyboard and committed CJK text, Show Desktop, Explorer recovery, drag/resize persistence and overlay transitions passed | Previous live set; CJK IME composition was not available. |
| Frosted widget glass over worktree rain-city | Inspected live; engine rendered wallpaper/plates on both monitors | Final saved README screenshot pending. |
| Crash → bars ≤300 ms | Not remeasured in this slice | Pending; no recovery-time claim. |

The initial component fixture omitted parts of the production shell. Its low CPU/RAM results
remain in the root evidence folder for diagnosis and must not be used as shell gates. The runner
now defaults to the actual production shell; `-HostFixture` is explicitly diagnostic. Disabling
metrics or removing instances was used only in named profile folders, never to qualify idle.
The discarded single-value arc-cache experiment is archived in
`evidence/production-current-geometry-experiment/`; it measured median 0.18% and 42 MB, so the
final source retains historical geometries in a bounded 64-entry cache instead. Final changes to
that bound and the one-time heap optimization still require the deferred desktop window.

Necessary edits outside widget ownership are limited to these consumers and startup seams:

- `crates/shell/src/main.rs`, `crates/shell/build.rs`, `crates/shell/Cargo.toml`: post-first-present
  initialization, lazy service DLL imports, executable-only manifest and Win32 APIs for safe file
  writes and the one-time unused-heap-cache release.
- `crates/integrations/src/media.rs`, `crates/shell/src/integrations/media.rs`: optional timeline
  fields and event-driven reads/artwork reuse shared with bars.
- `crates/shell/src/integrations/mod.rs`: reuse the signal-driven `glaze_ui::FileWatch` for
  shared configuration so it adds no 100 ms idle worker.
- `crates/integrations/src/notifications.rs`, `crates/integrations/Cargo.toml`: native package
  identity probing fixes the Studio-test COM factory lifetime crash after the native merge.
- `crates/studio/src/docs.rs`, `crates/studio/src/pages/widgets.rs`,
  `crates/studio/src/stage.rs`: guarded layout writes/reset copies, safe owned-file duplication
  and rendering of the additive UI operations. Ten Studio preview goldens and their copies in
  `docs/media/studio/` were updated for the completed widget views.

No engine, bar, flyout, core or glass-publisher source was changed by this slice. Native changes
through `9cc02b1` are merged into the widget branch; the orchestrator performs the eventual merge
back. Machine-readable handoff details and raw logs are in
`crates/shell/src/widgets/evidence/verification.json`.
