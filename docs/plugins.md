# Plugins: the platform (WIT `glaze:plugin@0.1.0`)

A Glaze plugin is a **WebAssembly component** (WASI preview 2, the component model). Every
plugin runs in **one helper process**, `glaze-plugins.exe`, which hosts **one Wasmtime engine**
for all of them. Plugin code never runs inside the shell. It never draws pixels, and it never
touches the OS except through the capabilities its manifest declares.

- The interfaces are in `crates/plugin-api/wit/` (`glaze:plugin@0.1.0`). This doc explains
  them, and the WIT is the source of truth.
- The Rust guest SDK is `crates/plugin-sdk` (`glaze_plugin_sdk::guest`, built with
  `--target wasm32-wasip2`).
- The host is `crates/plugins` (the `glaze-plugins` binary). The shell bridge is
  `crates/widgets/src/plugins.rs` (process and protocol) plus `crates/shell/src/widgets/views/plugin.rs`
  (the kit renderer).
- The proof plugins are `plugins/hello` and `plugins/weather/component`.

The SDK v1 native plugins (one exe per plugin, JSON-RPC over stdio: `weather`, `rss`, and `t3`
and `obs` before they're ported) keep working through the same host bridge. See
[Legacy native plugins](#legacy-native-plugins).

## Rules

1. **Plugins describe, Glaze renders.** UI is a declarative tree of kit components. The shell
   draws it with `crates/ui`, so it gets the same look, themes, glass, DPI and accessibility as
   everything else. The kit handles hover, press, focus and scroll locally, and plugins receive
   only **actions**. The host diffs successive trees and sends and repaints only faces that
   changed (`glaze_plugin_api::diff`). Animations are declarative (`animated` nodes use the
   kit's springs). `canvas` is the escape hatch: a list of drawing commands (shapes, paths, text,
   images by id) that the shell still rasterizes natively.
2. **Styling goes through tokens.** A plugin restyles a surface (`top-bar`, `dock`, `panel`,
   `menu`, `widget`, `glass`) with a **style patch** of theme tokens. It never draws the bar
   itself. Patches stack in plugin load order and are removed when the plugin is disabled.
3. **Event-driven.** A plugin runs only inside an event: open, resize, action, a timer, a
   subscribed system event, or an I/O completion. Between events it costs no CPU.
4. **Least privilege.** Every capability is gated by a manifest permission. Permissions are shown
   at install and checked by the host on each call. An undeclared call fails with
   `error::denied`.

## Manifest (`plugin.json`)

```json
{
  "id": "hello", "name": "Hello", "version": "0.1.0",
  "component": "hello.wasm",
  "api": "0.1",
  "faces":  [{ "id": "main", "name": "Hello", "size": { "default": [2, 2], "min": [1, 1] } }],
  "bars":   [{ "id": "clock", "name": "Hello clock", "size": { "default": [1, 1] }, "panel": "details" }],
  "panels": [{ "id": "details", "name": "Hello", "icon": "sparkles", "size": { "default": [7, 5] } }],
  "menu":   [{ "id": "say-hi", "label": "Say hi" }],
  "commands": [{ "id": "say-hi", "label": "Say hi from Hello", "shortcut": "Ctrl+Alt+Shift+H" }],
  "styles": ["top-bar"],
  "permissions": ["network:https://api.open-meteo.com", "storage", "desktop-menu", "shortcuts"],
  "limits": { "memory_mb": 16 }
}
```

- `component` is the `.wasm` component, relative to the folder. A manifest with `component` is a
  WASM plugin, and one with `command` is a [legacy native plugin](#legacy-native-plugins). A
  transitional plugin may have both (the weather plugin keeps its exe for the built-in widget's
  data calls while its faces run as a component).
- `api` is the WIT package major.minor it was built against. The host refuses another major.
- The contributions are `faces` (desktop widgets in the "+" picker, as `<plugin>--<face>`),
  `bars` (top-bar modules), `panels` (flyouts), `menu` (desktop context-menu items) and
  `commands` (palette and shortcuts). They are static, so the shell lists them without
  starting the plugin. A bar module's `panel` names one of `panels`: a click on the module
  opens it as a flyout (see [Panels, menu items and shortcuts](#panels-menu-items-and-shortcuts)).
- `styles` lists the surfaces the plugin may patch. Patching any other surface is refused.
- `limits.memory_mb` may *lower* the host's per-plugin cap, never raise it.

Plugins are installed from `plugins/*` (bundled) and `%APPDATA%\glaze\plugins\*` (user). A
folder's name must be the plugin's id.

## Lifecycle

```
installed ─(face placed / bar module on / command)→ loading → active ─(nothing visible 30 s)→ saved+unloaded
                                                       ↑                                         │
                                                       └──────────── state restored ─────────────┘
```

1. **Install.** The host validates the manifest (known permissions and surfaces, `api` major,
   the component inside the folder) and **AOT-compiles** the component to
   `%LOCALAPPDATA%\glaze\plugins\cache\<id>-<hash>.cwasm` (`glaze-plugins --compile <root>`;
   `deploy-local.ps1` runs it for the bundled plugins).
   The hash covers the component bytes and the engine's compatibility hash. Boot only
   deserializes this file, so there is no JIT at boot. A changed `.wasm` recompiles once.
2. **Load.** The host instantiates the component and calls `lifecycle.init(info)` with the
   plugin's settings and its **saved state** (`option<list<u8>>`, `none` the first time).
3. **Active.** The host delivers events (`lifecycle.on-event`), and the plugin answers through
   imports (`ui.set-view`, `timers.after`, `http.fetch`, …).
4. **Unload.** When nothing of the plugin is visible for 30 s (no face placed, no bar module
   showing, desktop held), the host calls `lifecycle.save() -> list<u8>`, stores the result in
   `%APPDATA%\glaze\plugin-data\<id>\state.bin`, and drops the instance. The next load gets it
   back in `init`.
5. **Runtime.** The helper process starts when the first plugin loads and exits 30 s after the
   last one unloads. With no active plugin, there is no helper process.

A **trap** (panic, out of memory, or exceeding the CPU budget) kills only that plugin's instance.
The host reinstantiates it from its last saved state and keeps its faces on their last view with
a "Restarting…" footer. After 3 traps in 5 minutes the plugin is **stopped**. Its faces then show
"Stopped: <reason>" until it's re-enabled or updated. Other plugins never notice.

## Interfaces (WIT)

`world plugin` imports `ui`, `style`, `timers`, `events`, `http`, `websocket`, `pipes`, `launch`,
`notify`, `secrets`, `storage`, `system`, `native` and `log`. It exports `lifecycle`. The host
links every interface and checks the permission **on each call**, so an undeclared capability
fails with `error::denied` and the plugin keeps running.

| interface | functions | permission |
|---|---|---|
| `lifecycle` (export) | `init(info) -> result<_, string>`, `on-event(event)`, `save() -> list<u8>` | — |
| `ui` | `set-view(instance, face)`, `clear(instance)`, `put-image(width, height, bgra) -> result<u32, error>`, `drop-image(id)` | — |
| `style` | `apply(patch) -> result<_, error>`, `reset(surface)` | the surface in `styles` |
| `timers` | `after(id, ms)`, `every(id, ms)`, `cancel(id)` | — |
| `events` | `subscribe(list<topic>)`, `unsubscribe(list<topic>)` | `windows` for window topics; `notifications` for notification topics |
| `http` | `fetch(request) -> result<u64, error>`, with the reply arriving as `event::http` | `network:<origin>` |
| `websocket` | `connect(url)` or `connect-with({ url, headers, protocols })` `-> result<u64, error>`, `send`, `close`, with `event::socket` | `network:<origin>` |
| `pipes` | `open(name) -> result<u64, error>`, `write`, `close`, with `event::pipe`; `http-request(name, request) -> result<u64, error>` with `event::http` | `pipe:<name>` |
| `launch` | `open(target) -> result<_, error>` (URL, file or app) | `launch` |
| `notify` | `show(notification) -> result<_, error>` | `notifications` |
| `secrets` | `get(key) -> option<string>`, `set(key, value)`, `remove(key)` | `secrets` |
| `storage` | `get(key) -> option<list<u8>>`, `set(key, value)`, `remove(key)` (≤ 1 MiB) | `storage` |
| `system` | `monitors()`, `theme()`, `power()`, `foreground()` | `windows` for `foreground` |
| `native` | `call(module, method, bytes) -> result<u64, error>`, with `event::native` | `native-code` |
| `log` | `write(level, message)` | — |

**I/O is asynchronous.** Calls that can block (`http`, `websocket`, `pipes`, `native`) return a
request id at once, and the result arrives later as an event. A plugin never holds the runtime
while it waits, and the per-event CPU budget measures only the plugin's own code. Fast local
calls (`secrets`, `storage`, `system`) are synchronous.

### Websockets, pipes, notifications, system events and images

- **Websockets** go through WinHTTP, so Windows owns TLS, proxies and certificates.
  `connect-with` adds request headers (`Authorization: Bearer …`, a ticket) and subprotocols
  (`Sec-WebSocket-Protocol`, e.g. obs-websocket 5's `obswebsocket.json`). The URL must be `ws://`
  or `wss://` and covered by a `network:` permission for that exact origin
  (`network:wss://host[:port]`). Events: `opened(id)`, then `message(id, text | binary)` per whole
  message (fragments joined, at most 4 MiB), then `closed(id, reason)` once (`none` after a
  normal close, else the error or the server's close code). `close` sends a close frame and gives
  the peer 3 s.
- **Pipes**: `open` connects to `\\.\pipe\<name>` (manifest `pipe:<name>`). Names may contain `\`
  (Tailscale's is `ProtectedPrefix\Administrators\Tailscale\tailscaled`) but no empty, `.` or `..`
  part, `/` or `:`. Bytes arrive as `data(id, bytes)` chunks in stream order, then `closed(id)`.
  Framing is the plugin's: Discord IPC (`discord-ipc-0`) is `u32 op, u32 len` (LE) and JSON,
  written and parsed as plain bytes. `http-request(name, request)` sends one HTTP/1.1 request over
  the pipe (`Connection: close`, the URL's host as `Host`, its path and query as the target) and
  answers as `event::http` with status, headers and body (`Content-Length`, chunked, or to EOF):
  the Docker engine (`pipe:docker_engine`, `http://docker/v1.43/containers/json`) and Tailscale's
  LocalAPI (`http://local-tailscaled.sock/localapi/v0/status`).
- **Threads and backpressure.** Each open connection has its own host threads, never one per
  plugin: a websocket a reader and a writer (WinHTTP's synchronous receive can't be woken), a pipe
  one thread on overlapped I/O. They sleep in the kernel between messages. `send` and `write`
  queue and return at once, and fail (`failed`, "the send queue is full") while 4 MiB is queued.
  A connection stops reading while 64 of its events wait undelivered, so a slow plugin slows the
  peer instead of growing the helper. A plugin may have 8 websockets and 8 pipes open, and they
  all close when it unloads, traps or is stopped. Request ids are unique across the helper, so a
  late event from a dropped instance never reaches its replacement.
  During a game pause, socket messages and pipe chunks retain arrival order and read credit;
  request/reply messages on one socket are never coalesced. If a paused socket fills its
  64-message backlog, the host closes it and, on resume, delivers the retained messages followed
  by `socket.closed` with a game-pause backlog reason. Plugins should reconnect from that event.
  The worker's later close cannot replace this reason. Pipes keep their existing read backpressure.
  The [pause regressions](../crates/plugins/evidence/ordered-pause/regression.json) reproduced
  the lost first reply, then verified ordered replay, the full-backlog close and its preserved
  reason. A real local echo-server test retains both replies on the same connection across
  pause/resume. All 47 enabled host tests passed. The
  [deployed Hello check](../crates/plugins/evidence/ordered-pause/hello-live.json) uses an isolated
  profile and the deployed helper: four timer views before pause, none while paused, successful
  resume and clean shutdown. Its five-second samples are a behavior check, not a performance gate.
- **Notifications**: `notify.show` raises a Windows toast from Glaze (AppUserModelID
  `glaze.Plugins`, display name "Glaze", registered under HKCU on first use) with the
  plugin's title and body and "via <plugin name>" as the attribution line, from a worker thread.
  When the toast has an `action`, clicking it (while the helper runs) delivers `event::action`
  with `instance` `"toast"` and that `action` to the plugin, loading it if it was unloaded. The
  helper keeps the last 16 such toasts so their click handlers stay registered.
- **Launches**: the hidden helper starts nothing for `launch.open(target)`. It reports
  `HelperMsg::Launched` and the shell, which got the click, opens the target off its thread and
  raises the window of the scheme's handler (`open_and_raise` in `crates/widgets/src/plugins.rs`).
  A URL whose registered handler is already running as a Chromium-based app (T3 Code, VS Code,
  Discord) goes straight to it (`crates/widgets/src/handoff.rs`). The shell sends the
  `WM_COPYDATA` the app's own second instance would send: `START\0<cwd>\0<command line>\0` to the
  running process's ProcessSingleton window (`Chrome_MessageWindow`, titled with its user-data
  dir), with the registered `open` command and the URL in place of `%1`. That takes about 1 ms;
  a second process that only passes the URL on and exits takes ~0.4 s. Everything else goes
  through `ShellExecute` as before: no running instance, several (other user-data dirs), another
  placeholder in the command, or no answer within 200 ms. Each launch logs one info line with its
  timings (`opened <target> N ms after the click, handed to …`).
- **System events**: the shell sends `HostMsg::System(SystemEvent)` frames
  (`Plugins::system_event` in `crates/widgets/src/plugins.rs`). The helper delivers each one only
  to loaded plugins subscribed to its topic, and window events only to those holding `windows`.
  Window moves are coalesced: the latest per window is kept and delivered once a frame (16 ms),
  and an `opened`, `closed` or `focused` for that window replaces its pending move.
  `notification` and `media` carry JSON from the shell's notification listener and media (SMTC)
  provider.

  The shell's sources (`crates/shell/src/widgets/plugin_events.rs`): window `opened` (shown),
  `closed` (hidden or destroyed), `focused` and `moved` from the shared WinEvent hook (top-level,
  visible, titled windows; moves only for the windows that hook follows: Explorer and the
  foreground app); `monitors` on a display change, `power` on a power broadcast and `theme` on a
  settings change (the broadcasts the bars already watch); `media` as
  `{"title","artist","album","app","playing"}` from a lease on the media provider. **The lease:**
  the helper reports `HelperMsg::Demand { topics }`, the topics some loaded plugin with a visible
  contribution subscribes to and may receive (none while the desktop is held). The shell hooks
  windows and holds the media lease only while their topic is demanded, and drops other events
  whose topic isn't, so with no subscriber nothing is hooked or leased.
- **Images**: `ui.put-image(width, height, pixels)` (BGRA8 premultiplied, `width * 4` stride,
  1–4096 px a side) copies the pixels into a pagefile-backed named mapping and returns its id.
  `drop-image(id)` releases it, and unloading releases them all. A plugin holds at most 64 images
  and 16 MiB of pixels. The shell's canvas renderer (`views::plugin::canvas`) opens the mapping
  read-only by name:

  ```text
  name    Local\glaze-image-<helper pid>-<id>    (ids are unique within the helper)
  0..4    "MPI1"
  4..8    width  u32 LE
  8..12   height u32 LE
  12..16  stride u32 LE (width * 4)
  16..    height rows of stride bytes, BGRA8 premultiplied
  ```
- **`system.foreground`** (`windows`): the foreground window's handle as `id`, its title, process
  image name (`code.exe`) and rect.
- **`process.run`** (`process:<name>`): runs an executable with arguments, with no window and empty
  stdin, and kills it at the timeout (default 15 s, at most 60 s). `exe` is a bare name found on
  `PATH` (`.exe`, `.cmd`, `.bat`, `.com`), or an absolute path whose file name without its
  extension is the declared name. The result arrives as `event::http` with the returned id:
  `status` is the exit code (65535 when it doesn't fit), `body` is stdout, and the headers
  `exit-code` and `stderr` carry the rest. Each stream is capped at 1 MiB. T3 issues its background
  key this way (`t3 auth session issue … --json`).
- **`files.read`** (`file:~/<path>`): reads one file under the user's profile that the manifest
  names exactly (no `..`, drives or streams), at most 1 MiB; `none` when it's missing.

The tests in `crates/plugins/src/caps_tests.rs` drive every capability through the probe plugin
(`examples/probe`): a refusal without the permission, a round trip against a local websocket
echo server and named-pipe servers, event routing and coalescing, and a native module call and
event end to end (`examples/native-echo`).

### Events

`event` is a variant. A plugin gets each kind once it opts in: faces, actions, timers and its
own I/O always; system topics after `events.subscribe`.

| case | when |
|---|---|
| `open(face-open)`, `resize(face-open)`, `close(instance)` | a face, bar module or panel was placed, resized or removed |
| `options(face-open)` | the instance's [options](#face-options) changed; `settings` holds all of them |
| `action(action)` | a click on a node's `action`, a submitted field's text, a chosen select value |
| `command(id)` | a `commands`/`menu` contribution was invoked |
| `timer(id)` | a timer fired. Timers are **coalesced**: the host rounds deadlines to a 250 ms grid and wakes once for all due timers, and `every` under 1 s is refused |
| `http(http-reply)`, `socket(socket-event)`, `pipe(pipe-event)`, `native(native-event)` | I/O completions |
| `window(window-event)` | `opened`, `closed`, `focused`, `moved` (topic `windows`) |
| `monitor`, `notification`, `media`, `power`, `theme` | the system topics of the same names |
| `suspend`, `resume` | the desktop is held (fullscreen app or locked) or released |

### Views

WIT has no recursive types, so a face is a **flat pre-order list**: `face { nodes, footer,
refresh }`, where each `node { kind, children }` is followed by its `children` direct children
(each a whole subtree). The SDK builds this from a normal tree. The node kinds are the kit
vocabulary SDK v1 already draws:

`stack`, `row`, `list`, `grid` (layout with `gap`), `card` (one child), `text`, `icon`, `button`,
`icon-button`, `select`, `field`, `list-row`, `stat`, `metric`, `ring`, `limit-bar`,
`segmented-bar`, `sparkline`, `area-chart`, `empty`, `spacer`, plus `animated(spring)`, which
animates its child's appearance and changes with the kit's spring, and `canvas(list<draw>)`.
Added 2026-11-06 (cases at the end): `meter` (a big value, label and note on one line over one
clean bar, an optional faint pace tick) and `item` (a whole-row target: title, quiet detail, a
status pill, `nested` under the row above), then `scroll` (see [Scroll](#scroll)). A kind the WIT lacks never reaches the shell: the
guest SDK lowers it to `spacer`, so a new SDK `View` needs its `node-kind` case too.

Colors are `tone`: a theme **role** (`label`, `secondary`, `tertiary`, `accent`, `warning`,
`destructive`, `positive`) or `hex("#rrggbb")` for brand fills. Sizes are kit points, and the
shell applies DPI. A face describes only its body. The shell adds the integration chrome
(icon and title header, footer, and a refresh button when `refresh` is set).

**Diffing.** The host keeps each instance's last face and sends a face to the shell only when
it changed. `glaze_plugin_api::diff` returns the changed node ranges (a node whose kind or
payload changed replaces its subtree, and unchanged siblings are kept). The shell repaints only
the widgets whose face changed.

### Scroll

`scroll { id, on-reach-end }` (SDK `View::Scroll { id, child, on_reach_end }`, `View::scroll(id,
child)`) wraps one child, a `list` or `stack`, in a clipped viewport that takes the free height,
like a `list`. Everything outside it (the chrome's header, a `text` above it in the same stack)
stays fixed.

```rust
View::stack([
    View::text("3 running", Role::Headline),          // fixed
    View::scroll("running", View::List { children: rows, gap: Some(2.0) }),
])
```

- **The shell scrolls it, not the plugin.** The wheel over a plugin widget goes to the pane
  under the pointer (`views/plugin/scroll.rs`) and moves it with the kit's `Scroll`: a precision
  touchpad's deltas at once, wheel notches gliding on the theme's spring, an overlay scrollbar
  that shows while scrolling and fades. Plugins never get scroll events, so scrolling costs them
  nothing and never counts against their budget.
- **The position is kept** per widget instance and `id`, across every view update, so keep the
  `id` stable (`running`, not one derived from the content). A face that stops showing a scroll
  forgets its position.
- **Rows stay clickable.** Every row keeps its action; hits are cut to the viewport, and rows
  scrolled out have none. Only the viewport repaints while it scrolls.
- **`on-reach-end`** is sent as a plain `action` (no value) when a scroll heads to the end, once;
  it is sent again only after the content has grown (load more, then reach the new end).
- An older shell that doesn't know `scroll` draws nothing there (the view is `unknown`).

### Styling

```wit
record style-patch { surface: surface, tokens: list<token> }
record token { name: string, value: token-value }   // e.g. "background", "tint", "radius", "glass.material"
variant token-value { color(string), number(f32), tone(tone), flag(bool) }
```

The shell applies a patch through the same path as the user's bar and theme settings
(`crates/shell/src/bars/plugin_style.rs`): the bar re-resolves its kit tokens and **restyles in
place** (same window, same appbar band, no flicker), so a patch themes, animates and follows DPI
like a user change. Only geometry tokens (`height`) rebuild the bar, because its band changes.

**Precedence.** The user's explicit fields in `bars.json` (what Studio writes, shared `look` or
the bar's own `top.look`/`dock.look`, and the shared `appearance`) win over a plugin. A plugin
wins over the bar's design, the preset and the theme's defaults. Patches stack in plugin load
order, a later plugin's token over an earlier one's, and `style.reset` or disabling the plugin
removes its patch live.

Token names, per surface (`color` is `#rrggbb` or `#rrggbbaa`; a `tone` names a theme role):

| token | value | `top-bar` | `dock` | `menu` | `glass` | user field that wins |
|---|---|---|---|---|---|---|
| `tint` | color | glass tint colour (a transparent design gets its glass back) | same | via `top-bar` | both bars | `appearance.tint` (`look.transparent` keeps it bare) |
| `tint.opacity`, `glass.tint` | number 0..1 | tint strength | same | via `top-bar` | both bars | `look.glass.tint`, `look.tint` |
| `glass.clarity` | number 0..1 | material clarity | same | via `top-bar` | both bars | `look.glass.clarity` |
| `glass.blur` | number ≥ 0 (DIPs) | blur | same | via `top-bar` | both bars | `look.glass.blur` |
| `glass.refraction`, `glass.highlight` | number | Liquid Glass lens | same | via `top-bar` | both bars | `look.glass.*` |
| `radius` | number 0..64 | bar, island and plate corners | same | via `top-bar` | — | `look.radius`, `appearance.radius` |
| `transparent` | flag | no plate, items on the wallpaper | same | — | — | `look.transparent` |
| `background` | color | solid body (styles without glass) | same | via `top-bar` | — | `look.background` |
| `font.size`, `font.weight` | number | the bar's text | same | via `top-bar` | — | `look.font.*` |
| `height` | number 16..96 | bar height (rebuilds the bar) | — | — | — | `top.height` |
| `label`, `secondary`, `tertiary`, `separator`, `surface`, `elevated`, `hover`, `pressed`, `warning`, `destructive`, `positive` | color or tone | the theme colour role | same | the menu's own | — | — |
| `accent` | color or tone | accent | same | same | — | `appearance.accent` |

The desktop and tray menus take the top bar's tokens, then the `menu` surface's colours. The
flyouts (built-in and plugin panels) take the `panel` surface's glass, radius, tint and font
tokens under the user's fields, plus its `label`, `accent` and `surface`/`background` colours,
read again when the next flyout opens. Unknown names are ignored. The `widget` surface is
accepted but not applied yet (see Status).

## Face options

A face can declare **options**: per-instance values the user changes from the widget itself.
They are the widget settings schema (docs/widgets.md) of the `<plugin>--<face>` widget, declared
on the face:

```json
"faces": [{ "id": "running", "name": "Running now", "size": { "default": [8, 5] },
  "options": [
    { "type": "boolean", "key": "show-subagents", "label": "Show subagents", "default": true },
    { "type": "number", "key": "max-items", "label": "Max items", "min": 3, "max": 50, "step": 1, "default": 20 },
    { "type": "select", "key": "sort", "label": "Sort", "options": ["recent", "name"], "default": "recent" },
    { "type": "string", "key": "filter", "label": "Filter", "default": "" }
  ] }]
```

- **Types**: toggles (`boolean`), choices (`select`), numbers (`number`, optional `min`, `max`,
  `step`) and text (`string`), each with a `key`, a `label` and a `default`. The registry turns
  them into the widget's `settings` (`crates/widgets/src/registry.rs`), so they are validated
  like any widget setting (`Setting`, `deny_unknown_fields`).
- **Stored per instance** in that instance's `settings` in `widgets.json`. The file format and
  its version don't change, so an older running Studio or shell reads the file as before (it
  ignores keys it has no schema for). Option keys follow the setting key rules; widget and
  instance ids stay `[a-z0-9-]`.
- **Delivered** in `face-open.settings` on `open`/`resize`, every option present: the helper
  fills each missing one with its `default` (`Manifest::with_defaults`). When only the options
  change, the shell sends `HostMsg::Options` and the plugin gets **`event::options(face-open)`**
  with all of them, live: the face stays open at its size, and a plugin just redraws it.
- **Edited from the widget**: right-click a plugin widget, and its widget menu (docs/widgets.md,
  "The widget menu") lists rows built from the schema (`crates/shell/src/widgets/plugin_options.rs`):
  toggles are check rows, choices radio rows, numbers a few presets between `min` and `max`.
  Text options are edited in Studio. A choice is checked against the schema, saved to
  `widgets.json` and sent at once.
- **The same options show in Studio › Widgets** for that instance, as the widget's settings
  form.
- Plugin-level settings (`settings`, Studio › Plugins) are separate and unchanged: they apply to
  every face of the plugin.

The T3 plugin's Running now has Show subagents, Show finished until read and Max items; Needs
you has Show subagents and Max items. `plugins/hello`'s demo face has a text `greeting` shown
in its footer, which the helper tests use to check live delivery.

## T3 Code across machines

Glaze includes this PC automatically. To include another T3 environment, open **Studio →
Connections → T3 → Find linked machines**. Discovery uses `t3 environment list --json`.
If the machine is missing, [link it in T3 Code](https://t3.codes/docs/remote-access)
first. It needs a reachable HTTPS address, such as T3 Connect or Tailscale Serve.

1. In T3 Code, open **Settings → Sharing & access**, choose the remote environment and create
   a fresh pairing code. On a headless host, use
   `t3 pair --scope orchestration:read --scope diagnostics:read`.
2. In Studio choose **Pair**, check the machine and address, then paste the one-time
   code or complete pairing link and choose **Connect**. Glaze accepts both web links
   and `t3code://pair` links. If a link uses another route to the same machine, verify
   the destination and use **Copy code only** in T3 Code.
3. Repeat for other machines. Existing widgets and the T3 status module update together.
   No Glaze install is needed on the other machines.

The local T3 server handles new threads and approvals. Remote rows open the corresponding
thread in T3 Code. Usage covers the last 30 UTC days and counts a repeated history source
once. Scroll inside Usage and Limits to see all providers. T3 reports spending by provider
and history source, without a reliable account id. Glaze keeps these totals by provider.
Limits matches accounts by provider, email or a T3 identifier, and workspace. Identical
readings from different accounts remain separate. Each quota window shows the mean remaining
percentage of the accounts that report it, plus their individual balances and reset times.
Accounts without that window do not count toward its average. An exhausted weekly allowance
also blocks the corresponding Claude or Codex session.
Offline machines drop out of live totals. A partial count such as **2/3 machines** means a
report is missing. Use **Find linked machines → Reconnect** after a grant expires or the
address changes. Glaze supports up to seven remote machines alongside this PC.

Glaze checks the server identity before the exchange, requests only the two read scopes
above and stores each grant in Windows Credential Manager, bound to the paired address.
The pairing code is never saved. **Disconnect from Glaze** removes the local grant.
To revoke the session on the remote host, remove **Glaze (read only)** under
**Sharing & access**. A T3 agent's MCP authorization cannot supply usage history.

## Permissions

| permission | grants |
|---|---|
| `network:<scheme>://<host>[:port]` | `http.fetch` and `websocket.connect` to that origin (exact scheme, host and port; `*.` allows subdomains) |
| `network:wss://{settings.machines[].url}` | Secure WebSockets only to exact hosts and ports in the configured list of HTTPS origins. Changes reload the component and close previous connections. |
| `pipe:<name>` | `pipes.open` of `\\.\pipe\<name>` |
| `launch` | `launch.open` |
| `notifications` | `notify.show` |
| `secrets` | the plugin's own namespace in Credential Manager: `glaze/integrations/plugin/<id>/<key>` |
| `storage` | `storage.*` under `%APPDATA%\glaze\plugin-data\<id>\kv\` |
| `windows` | window events and `system.foreground` (titles are personal) |
| `native-code` | `native.call` into the plugin's own native modules (see [Native modules](#native-modules)) |
| `process:<name>` | `process.run` of that executable (see above) |
| `file:~/<path>` | `files.read` of exactly that file under the user's profile |
| `desktop-menu` | its `menu` items in the desktop's right-click menu |
| `shortcuts` | its `commands[].shortcut` as global hotkeys |

Timers, views, styles of declared surfaces, `system.monitors/theme/power` and `log` need no
permission. The WASI preview-2 imports a plugin gets are clocks, random, and stdout/stderr
(sent to the log). There are **no** preopened directories, environment variables, sockets or
arguments. A component that imports something the host doesn't provide fails at install with a
clear message.

## Budgets (enforced by the host)

| budget | value | how |
|---|---|---|
| idle CPU | 0% | no polling. The helper blocks on its channel. The epoch ticker thread runs only while a plugin call is executing, and timers are coalesced |
| runtime memory | ~5–10 MB, only while any plugin is active | one `Engine`. The helper exists only while a plugin is loaded |
| per plugin | ~0.5–2 MB typical, **hard cap 32 MiB** of linear memory | on-demand instances (nothing committed up front, everything returned on unload) plus a `ResourceLimiter` (memories, tables, instances) |
| per-event CPU | soft: **50 ms** for an input event (action, command), **250 ms** for anything else (I/O replies, timers, a big first snapshot); hard: **1 s** | the plugin's own time, blocking host imports excluded. Over the soft budget: the first is a warning in the log, 3 in a minute throttle the plugin for 5 s (its timers wait, system events skip it; input and I/O still arrive), 20 in a minute stop it with the reason in Studio. Over the hard ceiling (epoch interruption, 5 ms ticks) the call traps as a runaway: a strike, and the plugin restarts from its saved state; 3 strikes in 5 minutes stop it. A single slow event never stops a plugin |
| startup | no JIT | AOT `.cwasm` cache, deserialized with `Component::deserialize_file` |
| IPC | binary frames | `u32` LE length + `postcard` message on the helper's stdio. Images go through named shared memory (`image-id`) |
| action → repaint | ≪ one frame (16 ms) | measured by `glaze-plugins --bench` |

Measured 2026-11-05 (release, `glaze-plugins --bench plugins/hello plugins/weather`, and the
live helper with the weather face placed):

| measure | value |
|---|---|
| idle CPU, live helper with weather loaded, 60 s | 0.0 ms (0.000%), 4 threads |
| live helper, weather loaded | 16.4 MB working set / 7.4 MB private |
| engine + linker + ticker | +0.8 MB WS / +3.2 MB private, 0.8 ms |
| per active plugin (hello / weather) | 1.06 MiB linear memory; +1.2 / +1.4 MB private |
| cold load (AOT compile + instantiate + init) | hello 130 ms, weather 213 ms (once, at install) |
| warm load (cached `.cwasm` + instantiate + init) | 0.62 ms |
| action → view frame decoded, the shell's side included except the draw | p50 0.008 ms, p99 0.017 ms |
| infinite loop stopped (then a 50 ms budget; the hard ceiling is 1 s since 2026-11-06) | 49.5 ms |
| weather: IP lookup + forecast, two HTTP round trips | < 1 s; each reply handled in 0.3–0.5 ms |
| component sizes | hello.wasm 107 KB, weather.wasm 196 KB; `.cwasm` 430 / 740 KB |
| per open websocket / pipe, client side (its threads, buffers and WinHTTP state) | ~230–360 KiB / ~45–85 KiB private, 8 of each, noisy across runs (`cargo test --release -p glaze-plugins measure -- --ignored --nocapture`) |

### Memory: peaks are permanent

A plugin's linear memory only grows: WebAssembly can't shrink it, and every page the guest
allocator touched stays committed until the instance is dropped (an idle unload, a restart). A
plugin's cost is therefore its **peak**, not its working set. Decode large payloads once, in
place: route frames with borrowed `&RawValue`s, decode straight into typed structs that keep only
what the faces draw, and never build a `serde_json::Value` tree of a big message (`json!` around
a `Value` serializes a second copy). Measured 2026-11-06:

| measure | before | after |
|---|---|---|
| T3, live linear memory (its biggest frames are `server.getConfig` and the config stream, ~2.6 MiB each; the shell baseline is ~0.2 MiB) | 17.75 MiB | 6.31 MiB |
| T3, slowest live event / a click (`live_t3_event_costs`) | 24 ms / seconds (a redraw scanned every thread per thread) | 6.2 ms / 0.31 ms |
| T3, a synthetic 2.7 MiB shell baseline (3000 threads), heap peak above the frame | +23.8 MiB | +2.4 MiB (1.5 MiB kept) |
| engine + linker + ticker, private (`--bench`) | +3.2 MiB (pooling: 48 table slots committed up front) | +0.2 MiB (on-demand) |
| per plugin on activation, private (`--bench`: weather / tailscale / obs / t3) | +1.18 / +1.15 / +1.13 / +1.30 MiB | +0.07–1.14 / +1.14–1.16 / +1.13–1.14 / +0.55–1.30 MiB |
| live helper, weather + T3 placed, private / working set | 26.1 / 35.8 MiB | 12.4 / 24.2 MiB |
| live helper idle CPU, 30 s | 0 | 0.0 ms |
| warm load (cached `.cwasm` + instantiate + init) | 0.62–0.84 ms | 0.59–1.2 ms |

T3's remaining ~5 MiB above its working set is the free space the two ~2.6 MiB config frames
left behind. Asking the server for the config once (the stream's snapshot instead of a separate
`server.getConfig`) would save about half of it, if that snapshot carries the environment id
the thread links need. Re-instantiating a plugin from `save()` to drop a past peak doesn't pay
off for the current plugins: T3 keeps a websocket whose fresh subscription re-sends the same
frames (the same peak again), and the others peak at ~1.1–1.3 MiB. Pooling's `linear_memory_keep_resident` and
memory protection keys only affect slots after an instance is dropped (and MPK isn't on Windows).
`vmmap.ps1` in `C:\glaze-targets\memprof` breaks a live helper's private commit down by
allocation (each linear memory is one committed run).

## Shell ↔ helper protocol

The bridge starts `glaze-plugins.exe` lazily when the first WASM plugin's face opens. It runs
inside the shell's kill-on-close Job object with the same restart backoff as other plugins, and
it stops when the last plugin unloads. Frames are `[u32 len][postcard(HostMsg|HelperMsg)]`
(`glaze_plugin_api::wire`):

- shell → helper: `Open { plugin, dir, instance, face, size, settings }` (a repeat `Open` of a
  placed instance is a resize), `Close`, `Action { instance, action, value }`,
  `Command { plugin, dir, id }` (`dir` is the folder, so a command loads a plugin nothing has
  opened; only declared `menu`/`commands` ids are delivered), `Held(bool)`, `Stats`, `Shutdown`,
  `System(SystemEvent)`, `Remove`, `Options { instance, settings }` (only the options changed; delivered as `event::options`).
- helper → shell: `View { instance, face, changed }` (the kit tree as JSON inside the frame,
  changed faces only; `changed` counts replaced subtrees), `Status { plugin, Live | Restarting |
  Stopped | Unloaded }`, `Style { plugin, surface, patch? }`, `Stats { plugin, memory, cpu_us,
  events }`, `Notifications { plugins }`, `Demand { topics }`.

The shell reads frames on a thread, queues them, and wakes its loop once per batch through the
existing plugin message (`Msg::Plugin` with the reserved id `HELPER`), so the shell's event loop
didn't change. In the widget layout a component face is the widget `<plugin>--<face>` (the
registry lists one per face, category "Plugins"), so it never collides with a built-in of the
same name: `weather--now` is the component, `weather` the built-in widget (layout widget ids are
`[a-z0-9-]`, so a component plugin id may not contain `--`).

## Packaging

- A plugin folder contains `plugin.json`, the component `.wasm`, and any assets.
- **Glaze ships a DLL only if Glaze itself uses it.** Vendor DLLs (an SDK a native module
  needs) ship inside the plugin that needs them and are loaded only while that plugin is active.
- A future `.mpplugin` is just the folder zipped and signed. The install flow shows the
  permissions and compiles the AOT cache.

## Versioning

The WIT package is semver: `glaze:plugin@0.1.0`.

- **Minor and patch** (`0.1 → 0.2` once we're at `1.x`, and every bump before then) only *add*
  interfaces, functions, variant cases at the end, or optional record fields as new functions.
  The host keeps linking every older world it has shipped (`wit/v0.1/` stays frozen), so older
  plugins keep working unchanged.
- A **major** bump is a new world beside the old one. The host links both for at least one
  major. Older hosts refuse a newer major at install, with "needs a newer Glaze".
- An unknown node kind from a newer guest can't happen (the guest links against the host's
  world), and the shell draws an unknown legacy view kind as nothing.

## Later: Explorer and app interiors

Glaze's opt-in app styler (`docs/` › "own app styler", after the native shell) will load **the
same runtime** (`glaze-plugins` as a library, same WIT world, same budgets) to run style
plugins against Explorer and Settings surfaces. Only the `surface` enum grows (`explorer-*`).
Plugins keep describing and never inject code, and the styler applies their token patches
natively.

## Writing one (Rust)

```rust
use glaze_plugin_sdk::guest::{self, Event, Plugin};
use glaze_plugin_sdk::{Role, View, export};

#[derive(Default)]
struct Hello { clicks: u32 }

impl Plugin for Hello {
    fn on_event(&mut self, event: Event) {
        match event {
            Event::Open(face) | Event::Resize(face) => self.draw(&face.instance),
            Event::Action(a) if a.action == "click" => { self.clicks += 1; self.draw(&a.instance) }
            _ => {}
        }
    }
}
impl Hello {
    fn draw(&self, instance: &str) {
        guest::ui::set_view(instance, View::stack([
            View::text(format!("Clicked {}×", self.clicks), Role::Headline),
            View::button("Click", "click"),
        ]).face());
    }
}
export!(Hello);
```

The crate is a `cdylib` with its own `[workspace]` (the root `Cargo.toml` excludes guests).
Build it with `cargo build --release --target wasm32-wasip2` and put the `.wasm` beside
`plugin.json`. `scripts/build-plugins.ps1` builds the in-repo guests, and `deploy-local.ps1`
bundles `glaze-plugins` and AOT-compiles them. A component that also has native modules lists
them in `"native": ["x.dll"]` with the `native-code` permission. The host activates them when
the plugin loads and deactivates them when it unloads or is stopped.

## TypeScript

`packages/plugin-sdk-ts` is an **experimental** SDK for the same WIT component contract.
The default backend is **QuickJS** (`componentize-qjs`, through jco), chosen after measuring
StarlingMonkey first. JavaScript stays inside the WASM helper, and each plugin keeps its own
engine, linear memory, capability checks, event deadline and saved state.

Build the counter example with pnpm (Node 24 was used for this prototype):

```powershell
pnpm --dir packages/plugin-sdk-ts install --frozen-lockfile
pnpm --dir packages/plugin-sdk-ts typecheck
pnpm --dir packages/plugin-sdk-ts test
pnpm --dir plugins/hello-ts install --frozen-lockfile
pnpm --dir plugins/hello-ts build
target/release/glaze-plugins.exe --bench plugins/hello-ts
```

This produces `plugins/hello-ts/hello-ts.wasm` and a `.cost.json` sidecar naming the backend,
component bytes and experimental status. The example declares a **2 MiB** memory limit.
The sidecar is build metadata; Studio does not consume it yet. WASM and intermediate build
outputs are ignored, as for the Rust guests. `scripts/build-plugins.ps1` still builds only
the Rust guests; build TypeScript explicitly before packaging/deploying.
The root Cargo workspace excludes `plugins/hello-ts`: its `plugins/*` glob would otherwise
treat this non-Cargo folder as a Rust crate. Keep TypeScript guest folders excluded.

```ts
import { definePlugin, Role, ui, View } from '@glaze/plugin-sdk';

export const lifecycle = definePlugin({
  onEvent(event) {
    if (event.tag === 'open' || event.tag === 'resize') {
      ui.setView(event.val.instance, View.stack([
        View.text('Hello from TypeScript', Role.Headline),
        View.button('Refresh', 'refresh'),
      ]).face());
    }
  },
});
```

`definePlugin({ init?, onEvent, save? })` exports the WIT lifecycle. `init(info, state)` gets
the previous `Uint8Array`, and `save()` supplies the next one. `onEvent` receives the generated
discriminated `Event` union (`event.tag`, `event.val`). Handlers are synchronous; returning a
Promise is a type error. Use `http.fetch`, `timers.after/every`, etc., then handle their reply
events. The pure QuickJS build stubs WASI; Node/DOM globals and browser `fetch`/timers are
outside the supported SDK API. Its host calls go through the same manifest permissions as Rust. Throw a string
or an `Error` from `init` to report initialization failure. Imported WIT failures throw a
component error; `capabilityError(error)` safely extracts its typed `denied`, `unsupported`,
`invalid` or `failed` payload. Missing WIT options are normalized to `undefined` on both engines.

`View.text`, `tinted`, `stack`, `row`, `empty`, `button` and `.face()` have the exact Rust
builder arguments and defaults. A face has mutable `footer` and `refresh` fields.
`new View(kind, children?)` accepts the generated `NodeKind` for every other variant, including
grid, card, charts, animated and canvas. `ui.setView` flattens the tree into WIT pre-order nodes
with **direct** child counts. WIT numeric lists use `Float32Array`; bytes use `Uint8Array`.
All capability namespaces are typed and exported, including the host's currently stubbed ones.
The full counter with state and multiple face instances is in `plugins/hello-ts/src/index.ts`.

The SDK carries a tested WIT snapshot from `8dfb5fd`, plus checked-in `jco types` output.
Its build uses that snapshot so concurrent host-interface edits cannot silently change the
component's required imports. `pnpm --dir packages/plugin-sdk-ts generate` copies the current
`crates/plugin-api/wit` and regenerates declarations and host adapters; run it only when the
matching helper is ready, and review the generated diff. Consumers can extend the example's
`tsconfig.json` pattern to resolve the WIT module specifiers. The SDK is a local pnpm package,
not a published registry package.

### Measured cost and recommendation

Measurements and raw samples are in `packages/plugin-sdk-ts/measurements/results.json`.
The headless probe compiles **immutable runtime sources** from `bench/BASELINE`, with the same
Wasmtime 50.0.1 and a 32 MiB memory cap. It raises only the core/component metadata slot limits
from 128 to 512 KiB to let StarlingMonkey instantiate. The production helper is tested separately
and remains unchanged. Cold means AOT compile + instantiate + init; warm means cached AOT
deserialize + instantiate + init, with the engine already created. Each load sample uses a new
process and empty scratch cache, so this does not claim a cold OS disk cache.

Measured 2026-11-05 on Windows 26300 / Ryzen 7 7800X3D, medians of three fresh-process
runs. Other agents were active: load and wall-event timings include shared-machine contention.
Rust hello was rebuilt from the pinned source so another agent's build could not replace the
comparison artifact. The existing 107 KB / 1.06 MiB Rust baseline is reproduced.
The JS toolchain is jco 1.41.0, componentize-js 0.23.0 (StarlingMonkey), and
componentize-qjs 0.5.0 (QuickJS).

| measure | Rust hello | minimal TS / StarlingMonkey | minimal TS / QuickJS | hello-ts / SDK + QuickJS |
|---|---:|---:|---:|---:|
| component | 107.4 KiB | 12.04 MiB | 1.44 MiB | 1.49 MiB |
| AOT cache | 430.2 KiB | 45.63 MiB | 5.64 MiB | 5.70 MiB |
| cold load, ms | 131.20 | 29,818.26 | 2,780.98 | 2,579.28 |
| warm load, ms | 0.60 | 17.52 | 4.03 | 2.72 |
| instance linear memory on open, MiB | 1.06 | 9.06 | 1.38 | 1.44 |
| instance after 11,000 events, MiB | 1.06 | 13.06 | 1.38 | 1.56 |
| second active instance private-memory delta, MiB | 1.07 | 9.21 | 1.38 | 1.52 |
| event CPU mean, microseconds | 3.1 | 85.9 | 23.4 | 54.7 |
| event wall p50 / p99, microseconds | 2.2 / 4.1 | 85.4 / 1,138.5 | 20.0 / 204.2 | 54.5 / 295.2 |
| deliberate infinite loop trapped after, ms | 51.65 | 54.14 | 54.74 | 54.50 |

StarlingMonkey cold loads ranged **18.4–34.8 seconds**; SDK + QuickJS ranged **2.55–2.63 s**.
The **unmodified production helper rejects StarlingMonkey**: its module needs 203,212 bytes of
instance metadata against the 131,072-byte slot. In that helper the QuickJS SDK loads normally:
one additional production run measured **1,831.9 ms cold / 1.88 ms warm**, 1.44 MiB linear memory,
and +1.70 MiB process private memory on activation. The packaged example was separately run
through 11,000 events under its own **2 MiB cap** and stayed at **1.56 MiB**.

A separate fresh-process warm-load check includes the unique component mapping and first host
calls, instead of just a second instance of an already mapped component. Rust added **1.34 MiB
private / 0.43 MiB working set**, StarlingMonkey **10.04 / 19.10 MiB**, minimal QuickJS
**1.91 / 2.31 MiB**, and SDK + QuickJS **1.98 / 2.68 MiB**. These are single supplementary
samples, not three-run medians. Allocated linear memory, private bytes and resident file-backed
code measure different costs: QuickJS fits the example's 2 MiB **linear** cap, while its total
activation working set is above 2 MiB. Keep this a flagged prototype if the product gate means
total resident memory per distinct plugin. Each JS plugin also carries its own AOT code mapping.

Event timings exercise real guest calls and host-decoded view effects, without desktop input.
The probe checks counter save/reload and loop interruption. CPU is current-thread kernel + user
time over 10,000 events; p50/p99 are wall durations over 1,000 events. They include the WIT
boundary and host view conversion, and exclude IPC and shell drawing. Rust hello draws its
richer original face; the two minimal JS backends use identical source. The SDK row includes
its option normalization and view builders. These small counter fixtures do not predict the
peak memory or performance of arbitrary plugins; measure each plugin.

The honest choices are:

- **(a) Ship StarlingMonkey with a cost flag:** possible as an explicit high-memory tier, but it
  exceeds the 0.5–2 MiB target and the current host's metadata pool limit. A Studio warning alone
  cannot make it load. The build CLI requires `--backend starlingmonkey --allow-high-memory`,
  writes the cost warning beside the component, and does not change the host's budgets.
- **(b) Share one JS engine instance:** current jco supports
  [script-only components](https://bytecodealliance.github.io/jco/advanced/script-only-components.html),
  whose scripts share a JS realm. This needs a new host/broker and shares the memory/deadline
  domain; it is not the current per-plugin isolation and capability model. Sharing compiled
  engine code alone does not remove the separate heaps, as the
  [ComponentizeJS explainer](https://github.com/bytecodealliance/ComponentizeJS#spidermonkey-embedding)
  explains. Do not adopt this shortcut for independently trusted plugins.
- **(c) Use a smaller engine: recommended, implemented here with QuickJS.** It keeps ordinary
  TypeScript authoring and the current component/permission model while fitting the measured
  linear-memory target, with the total activation costs above.
  [componentize-qjs](https://github.com/andreiltd/componentize-qjs) is young, so
  keep this SDK experimental and validate larger real plugins before promoting it. AssemblyScript
  is another small-code route, but its [language limitations](https://www.assemblyscript.org/status.html)
  and missing ordinary JS package compatibility require a different SDK/ABI effort; it was not
  measured in this prototype.

To reproduce on Windows with the Rust `wasm32-wasip2` target installed:

```powershell
cd packages/plugin-sdk-ts
node scripts/measure.mjs
```

The command rebuilds Rust hello from the frozen source; `--rust-component <path>` can select
an existing component instead. It builds its isolated release probe and both JS backends,
takes three samples each, checks ABI/error handling,
and probes the production helper. It creates only package-local build artifacts and temporary
runtime data; it does not deploy, click, type, or change the live desktop.

## Legacy native plugins

SDK v1 plugins (`"command": "x.exe"`, JSON-RPC 2.0 lines on stdio) still run, one process each,
through `crates/widgets/src/plugins.rs`, unchanged: `initialize`, `face.open/resize/close`,
`action`, `view`, `secret.get/set`, `launch`, plus protocol-1 data `methods`/`events` (the
built-in weather and RSS widgets use these). They aren't sandboxed. New plugins should be
components, and T3, OBS, Docker, Tailscale, Grok and Discord will be ported (see the status
below). The native SDK types (`View`, `Face`, `Manifest`, `protocol`) stay in
`glaze_plugin_sdk` for them and for the host.

## Built-ins that moved to plugins

Placed built-in integration widgets move onto component faces when the layout loads
(`crates/widgets/src/faces.rs`, `MOVED`: one row per widget and `variant`, e.g. `t3` +
`limits` → `t3--limits`). The instance id (and its storage), cell, size, look and settings stay;
the file keeps its layout version, so older readers still parse it, and the first moved write
keeps the previous file as `widgets.json.faces`. A row applies only while the plugin with that
face is installed. Top-bar modules move the same way in `crates/bars/src/config.rs` (`t3` reads
as `custom:t3--status`), without rewriting `bars.json`.

## Status (2026-11-05)

Working: the runtime (`crates/plugins`) with budgets, AOT cache, traps, unload and reload; the
WIT world; the guest SDK; faces through the shell bridge and picker; HTTP; timers; secrets;
storage; launch; system monitors, theme, power and `foreground`; websockets (headers,
subprotocols), pipes and HTTP over pipes; toasts; system-event routing with move coalescing;
`ui.put-image` shared memory; native modules through `glaze-native-host`; the `hello` and
`weather` components.

Shell side (2026-11-05, late): style patches restyle the top bar, dock and menus in place
(tokens above); top-bar modules from plugins (`custom:<plugin>--<bar>`, below); the `canvas`
renderer with `ui.put-image` images (the shell opens the helper's mappings itself) and
`animated` springs; plugin modules in Studio's Bars "Add a module" sheet.

2026-11-06: commands load a plugin on demand (`Command` carries its folder); panels from bar
modules as flyouts; plugin dock modules; the `panel` style surface; `menu` items in the desktop
menu and `commands` as global shortcuts; the shell's window, monitor, media, power and theme
sources behind the helper's `Demand` lease; toast actions back to the plugin. `plugins/hello`
shows each (a `details` panel from its clock module, "Say hi" in the desktop menu and on
Ctrl+Alt+Shift+H, which raises a toast with an action, and logged focus events).

Not yet: the `widget` style surface; text entry (`field`) inside a plugin panel (its action
fires without a value); shortcuts of plugins installed while the shell runs register at the
next shell start; menu items and shortcuts of a disabled plugin are still shown and registered
(invoking them is refused with a log line).

### Bar modules

A component plugin's `bars` contribution is placed in the top bar's `left`, `center` or `right`
list, or the `taskbar`-style dock's `left` or `right` list, as `custom:<plugin>--<bar>`
(`custom:hello--clock`), the same placement model as every module. The shell opens it as the instance `bar:<plugin>--<bar>` (`event::open` with size
`small`) while it's placed, and closes it when it's removed. The bar draws the view's text as
the module's one line (text nodes joined, a `metric`'s or `stat`'s value) in the bar's own
font and colours, so a plugin module looks like a built-in one under any style. A click sends
the view's first action (a `button`'s, `icon-button`'s or `list-row`'s), or `click` when it has
none. A `custom:<id>` with a `command` in `modules` stays a script module.

### Panels, menu items and shortcuts

- **Panels.** A bar module whose manifest entry names a `panel` opens that panel on a left click
  instead of sending an action (`bars/plugin_modules.rs`, `flyouts/plugin_panel.rs`). The panel is
  a flyout like the built-in ones (one reused popup, glass, spring motion, Escape, focus and a
  click elsewhere close it), drawn from the plugin's view tree with the same renderer as its
  desktop faces, under its `name` and `icon`. Its size is the panel's `size.default` in 48 px
  cells, 300–520 × 160–560 px. While it is on screen the host opens the instance
  `panel:<plugin>--<panel>` (size `large`), and closing the flyout closes it.
- **Desktop-menu items** (`desktop-menu`). The desktop menu ends with one submenu per plugin
  with `menu` items, under the plugin's name and its first face's icon (a Segoe Fluent glyph for
  known kit names, else the app glyph). Choosing an item sends `event::command(id)`.
- **Shortcuts** (`shortcuts`). Each `commands[].shortcut` (`Ctrl`, `Alt`, `Shift`, `Win` and a
  letter, digit or `F1`–`F24`; it needs `Ctrl`, `Alt` or `Win`) is registered as a global hotkey
  on the shell thread when the shell starts. One another program or Glaze already holds is
  refused with a log line (`shortcut … refused: another hotkey already uses it`). Pressing it
  sends `event::command(id)`.
- Either loads the plugin if nothing of it is open (and starts the helper if needed); with
  nothing of it visible it unloads again after 30 s.

### Canvas and animated

`canvas { height, commands }` draws in kit points from the canvas's top left, as wide as its
slot and `height` tall, clipped to it: `rect` (fill or stroke, corner radius), `circle`, `line`,
`path` (SVG `M L H V C Q Z`, absolute and relative; fills are even-odd scanlines with a hairline
edge), `text` (a kit text role) and `image` (by `ui.put-image` id; an id not yet available
draws the theme's well). Damage is the kit's display-list diff, so a moved shape repaints only
around itself. `animated(spring)` springs its child's values to their new ones when they change
(a ring's fraction, a limit bar's level, segmented-bar segments, sparkline points) with the
kit's `Tween`; while a spring moves the widget asks for frames, and at rest nothing ticks.

## Native modules

A component that needs a vendor DLL ships a thin C wrapper and its vendor DLLs in
its own plugin folder. Its manifest adds `"native": ["module.dll"]` and the
`native-code` permission. The platform passes those declarations to
`glaze_native_host::Supervisor`; an undeclared module or missing permission is
refused. Native code has the user's OS privileges: process separation contains
crashes and hangs, and is not an OS security sandbox.

Only `glaze-native-host.exe` loads DLLs. The shell and the WASM helper never do.
Constructing the supervisor starts no process. `activate` starts a host only for
a plugin with a nonempty native list. Shared hosting is the default;
`Isolation::Plugin` puts all of one plugin's modules in a separate process. After
three failures attributed to a module, it moves to its own host automatically.
For a background crash with no call in flight, all modules in the affected host
are suspects and repeated crashes isolate them individually. Isolation persists
for the supervisor's lifetime. Hosts restart automatically with exponential
backoff (200 ms initially, capped at 10 s by default). Each affected module gets
the `native-module-restarted` event after the replacement finishes initialization.
Calls in flight fail and are never replayed automatically.

`deactivate` stops unused hosts immediately. Because the ABI deliberately has no
shutdown entry point, libraries and callback contexts remain loaded for the
process lifetime. Removing a module from a shared host recycles that host and
reinitializes its remaining active modules, which also receive restarted events.
Dropping the supervisor kills and reaps its children; a kill-on-close Windows Job
also kills them if the WASM helper crashes. The host has no UI and starts with
crash dialogs disabled. Init, call and free share a deadline (default 5 s,
configurable up to 60 s); expiry kills that host only. Calls are serialized by the
supervisor; put it on the platform's blocking worker lane, never the UI/WASM event
thread.

### C ABI 1

The authoritative header is `crates/native-host/include/glaze_native.h`.
Wrappers export exactly these three C functions, using the host's architecture:

```c
int mp_native_init(const mp_host *host);
int mp_native_call(const char *method, const uint8_t *in, size_t in_len,
                   uint8_t **out, size_t *out_len);
void mp_native_free(uint8_t *out, size_t out_len);
```

`mp_host` contains `abi_version = 1`, an opaque `context`, and
`emit(context, event_name, bytes, len)`. Init/call/free run serially on the dispatch
thread. Emit is safe from any thread, including during init or call; it copies
borrowed bytes before returning and can block on pipe backpressure. Host table
and context remain valid until process exit. Names are NUL-terminated UTF-8;
payloads are opaque bytes. A null byte pointer requires length zero. Modules
return zero for success and nonzero for errors; no exception or unwind may cross
the boundary. A successful call transfers its output allocation to the host,
which copies it and calls the module's free on the same dispatch thread. Failure
must leave output null/zero. See the header for full ownership rules.

The loader accepts DLL basenames only, canonicalizes the plugin directory and
DLL independently, and refuses traversal, absolute names, alternate streams,
subfolders, and symlinks that resolve outside that directory. The host repeats
the client's checks. `LoadLibraryExW` uses an absolute path with
`LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32`; CWD, PATH and
the executable directory are excluded. Vendor dependencies belong next to the
wrapper; Windows system dependencies may come from System32. Do not modify an
installed plugin folder while active. Native permission holders can themselves
load arbitrary code; these checks constrain the broker's loader.

### Native pipe protocol 1

This pipe connects the WASM helper (server) to a disposable native host (client).
It is local-only, single-instance, uniquely named, and verifies the client's PID
against the spawned process. Overlapped reads and writes permit events while a
call or read is pending. All integers are little-endian:

```text
u32 body_len                         // excludes this length, 16..=8 MiB
u8 version = 1
u8 kind                              // load=1, call=2, shutdown=3, ok=4, error=5, event=6
u64 request_id                       // 0 for unsolicited module events
u16 plugin_len; u8 plugin[plugin_len] // UTF-8
u16 module_len; u8 module[module_len] // UTF-8 DLL basename
u16 name_len;   u8 name[name_len]     // method or event name, UTF-8
u8 bytes[remaining]
```

Load payload: `u32 timeout_ms` followed by the UTF-8 canonical plugin directory.
Call payload: `u32 timeout_ms` followed by opaque input. The host clamps deadlines
to 1..=60000 ms. Ok contains opaque output; error contains a UTF-8 diagnostic.
Replies preserve request/plugin/module/name. Event payload is opaque, without a
timeout prefix. Malformed versions, lengths, kinds and UTF-8 are rejected before
dispatch. The client caps inputs at 8 MiB minus framing headroom. Its public event
vendor-event queue is bounded to 256 items; excess vendor events are dropped.
Restart notifications use a separate priority queue so vendor traffic cannot
hide lifecycle changes. Drain the event pump for the supervisor's lifetime.

### Platform integration

Add `glaze-native-host = { path = "../native-host" }` to `crates/plugins`.
The library uses only Rust std and Win32, with no WASM or vendor dependencies:

```rust,ignore
use glaze_native_host::{Supervisor, HostConfig, PluginSpec, Isolation};

let native = Supervisor::new(sibling_native_host_exe, HostConfig::default());
native.activate(PluginSpec {
    id: manifest.id.clone(), folder: plugin_folder,
    native: manifest.native.clone(), permissions: manifest.permissions.clone(),
    isolation: Isolation::Shared,
})?;
// Run this on a blocking worker, then complete the WIT request id with its result.
let output = native.call(&manifest.id, "module.dll", "method", &input)?;
while let Some(event) = native.try_event() {
    // Deliver only to event.plugin as WIT event::native (name/module/bytes).
}
native.deactivate(&manifest.id)?; // when the WASM instance is unloaded
```

`recv_event_timeout` supports a dedicated event pump. `hosts()` exposes live PIDs,
module membership and isolation for diagnostics. The helper should own one
supervisor, wrapping it in `Arc` if its I/O workers share it. Connect the manifest's
per-plugin isolation option to `Isolation::Plugin`; default to `Shared`.
`HostConfig` exposes `call_timeout`, `startup_timeout`, `initial_backoff`,
`max_backoff`, and `isolate_after`. Treat `WouldBlock` as temporary restart backoff.

`examples/native-echo` is a dependency-free Rust C-ABI wrapper demonstrating echo,
a background-thread event, a deliberate crash, and a deliberate hang. The native
host integration suite uses real DLLs, child processes and named pipes to test
round-trips, events, permission/containment checks, shared and isolated lifecycle,
crash recovery, automatic isolation, and hang deadlines. It never drives the
user's desktop. Measurements and the reproducible harness live in
`crates/native-host/MEASUREMENTS.md`.

## Studio packages and installation (`.glaze-plugin`)

The current Studio package format is **`.glaze-plugin`**, a ZIP archive (the earlier
`.mpplugin` name in Packaging above was a proposal). Put the plugin files directly at the
archive root, without an enclosing folder:

```text
example.glaze-plugin
  plugin.json
  example.wasm
  module.dll          (optional; declare in native)
  vendor.dll          (optional dependency of a native module)
  assets/...         (optional)
```

`plugin.json` uses the manifest described above, with optional `author` and `version`
metadata. `component` names the root `.wasm`; `api` must be compatible with this host's
`0.1` API. If `sdk` is present, its major must also match the supported SDK. Native modules
must appear in `native` and require `native-code`. Settings use the widget settings schema
(`boolean`, `number`, `slider`, `select`, `string`, and the other types in `docs/widgets.md`).

1. In **Studio → Integrations → Plugins**, choose **Install from file…** for a package or
   **Folder…** for an unpacked plugin. The folder's name may differ from its manifest id.
2. Studio validates and stages a private copy, then shows the author, version, network
   origins, local pipes, storage/secrets access, native modules and styling permissions.
   **Cancel installs nothing.** No component or native module executes during this review.
3. Choose **Allow and install**. Only then is the staged copy installed to
   `%APPDATA%\glaze\plugins\<id>\`. Studio invokes
   `glaze-plugins --compile <installed-plugin-folder>` and checks its exit status.
   Compilation validates imports without executing plugin code. A failed compilation removes
   the installed copy and reports the error. An existing user installation must be uninstalled
   before replacing it, so new permissions are always reviewed again.
4. The plugin appears in the list, initially unloaded until a contribution is used. Its
   details list permissions, widgets, bar modules, panels, menu items, commands and settings.

Archives are limited to 128 MiB unpacked and 4096 entries. Absolute paths, parent traversal,
duplicate paths and symlinks are refused; folder installs also refuse junctions and symlinks.
Packages targeting a newer or incompatible SDK/API are refused with an update message.

The list refreshes only while Studio is in front on Plugins. **CPU µs** is the runtime's
cumulative plugin execution time, **Memory** its WebAssembly linear memory, and the detail
view includes its event count. These are plugin counters, not whole-helper working set or
native-module memory. Legacy executable plugins show their lifecycle status and a dash for
counters the component runtime does not provide.

**Disable** stops a plugin and preserves its data; **Enable** permits its placed contributions
to load again. **Uninstall** waits for the runtime and native modules to release the plugin,
then removes its user installation, `%LOCALAPPDATA%\glaze\plugins\cache\<id>-*.cwasm`,
`%APPDATA%\glaze\plugin-data\<id>\` and the complete Credential Manager namespace
`glaze/integrations/plugin/<id>/`. A bundled plugin is hidden and disabled for this user;
its shipped files stay with the application. Plugin preferences live in
`%APPDATA%\glaze\plugin-manager.json`; secrets never go into this file.

## Discord component

`plugins/discord` is an independent WASI workspace built by `scripts/build-plugins.ps1`.
The `discord--main` face replaces the built-in Discord widget, preserving its instance,
position, size and appearance. Existing application ID, channel IDs and RPC options move
from `integrations.json` into that instance's settings; the legacy config fields remain
readable for compatibility but no longer start a Discord provider.

Discord RPC uses raw `pipes.open("discord-ipc-0")` / `write` bytes: little-endian opcode and
length followed by JSON. The component retains partial frames, answers pings, bounds frame
sizes, times out requests and uses Discord's authorization and token exchange for registered
applications and testers. Voice controls require both the configured opt-in and a granted
write scope. Bot REST goes through `http` to `https://discord.com`; it verifies `users/@me`
is a bot before fetching channel history or sending. Sending uses a native `field`, channels
use `select`, and replies disable automatic mentions. No personal account token is accepted.

The four broker keys are `bot`, `client-secret`, `rpc-access` and `rpc-refresh`, under
`glaze/integrations/plugin/discord/`. Setup fields write directly to the broker. Migration
copies the old `discord/*` values, reads them back to verify the copy, then deletes the old
entries; a different existing plugin credential wins and leaves the old entry for recovery.
Credentials and message content never enter the component's saved state. Token expiry and
per-instance UI choices do. Refreshing credentials is automatic while RPC is connected;
bot history refreshes on an explicit refresh or successful send.

The component declares `pipe:discord-ipc-0`, `secrets`, `network:https://discord.com` and
`notifications`. Windows notification previews reuse the shell's listener and its existing
privacy settings. The dock's Discord badge continues to come from core Windows notifications.

### Notification subscribers

Subscribing to the `notifications` topic requires the manifest's `notifications` permission.
The helper reports permitted subscribers to the shell. A shared notification lease exists
only while at least one subscriber has a visible contribution, and is released on hold,
close, unsubscribe, unload or helper exit. The shell forwards retained notification changes
through `Plugins::system_event`; the helper routes them only to permitted subscribers.
`event::notification` contains JSON:

```json
{"kind":"added","id":7,"card":{"id":7,"appId":"chat.app","app":"Chat","title":"Ada","body":"Hello","at":1790000000000}}
{"kind":"removed","id":7}
```

An updated notification is another `added` with the same ID. Initial demand replays retained
cards as additions. Title and body stay empty when the existing listener's privacy settings
hide them. This bridge adds no polling and does not wire the other system-event sources.

### Later: Discord Social SDK

The Social SDK is not bundled or loaded by this component. It requires the user's own Discord
application registration. A future plugin can ship a wrapper DLL and the vendor SDK as a
declared `native` module with `native-code` permission, loaded on demand by
`glaze-native-host`. The WASM component would call that wrapper through `native.call` and
receive callbacks as `native-event`; app configuration stays in plugin settings and secrets
stay in the broker. It needs no SDK DLL in core or the shell.
