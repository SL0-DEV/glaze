# Transparency Board

**Transparency Board** (`glaze-board`) is Glaze's on-demand transparent screen overlay for marking,
annotating and drawing diagrams directly over whatever is on screen — windowed apps, borderless
fullscreen apps, or the desktop — with zero steady-state memory or CPU overhead when closed.

## Opening and closing

| How | What it does |
|---|---|
| **Ctrl+Alt+Shift+B** | Global hotkey (owned by `glaze-core`): toggles Transparency Board open or closed on the monitor under the cursor |
| **Tray › Transparency Board** | Toggles Transparency Board from the Glaze tray icon |
| **Launcher** | Search `Transparency Board` (or `whiteboard`, `draw`, `diagram`) |
| **Bar action** | Bind any module click in `bars.json` to `"transparency-board"` |
| **CLI** | `glaze-board.exe` (`--show`), `glaze-board.exe --toggle`, or `glaze-board.exe --clear-session` |

Press **Esc** (or **Ctrl+Alt+Shift+B** again, or the toolbar's close button) to exit back to normal
desktop interaction. Closing releases all surface bitmaps and exits the process completely.

## Drawing and diagramming

The floating toolbar matches the active Glaze theme and glass style, and can be dragged anywhere on
screen by its grip handle.

| Tool | Shortcut | Notes |
|---|---|---|
| Select & Move | `V` / `0` | Click to select, drag corner/edge/endpoint handles to resize (`Shift` keeps aspect ratio or 45°), drag to move, `C` or **Convert** to change shape, re-style color/width/fill, `Del` to remove; double-click text to edit |
| Pen | `P` / `1` | Smooth freehand strokes, simplified with Ramer-Douglas-Peucker on release |
| Highlighter | `H` / `2` | Uniform translucent marker (sparse tile SDF, no double-blending at bends) |
| Line | `L` / `3` | Straight line; hold `Shift` to snap to 45° increments |
| Arrow | `A` / `4` | Directional diagram arrow; hold `Shift` to snap to 45° increments |
| Rectangle | `R` / `5` | Rounded box; hold `Shift` for 1:1 square; `F` toggles translucent fill |
| Ellipse | `O` / `6` | Circle / oval; hold `Shift` for 1:1 circle; `F` toggles translucent fill |
| Diamond | `D` / `7` | Flowchart decision node; hold `Shift` for 1:1 diamond; `F` toggles translucent fill |
| Text | `T` / `8` | Inline RichEdit label with contrast pill (`Enter` commits, `Esc` cancels) |
| Eraser | `E` / `9` | Click or sweep across items to erase (grouped as one undo step); right-click also quick-erases |

Other shortcuts:

- **Tab**: Pin / click-through mode — keeps your drawings visible on screen while clicks pass straight
  through to the app beneath, collapsing the toolbar to a compact floating pill.
- **Share (`Share` button or `Ctrl+S`)**: Captures the active screen underneath composited with your
  board drawings (without the floating toolbar, selection handles, or eraser cursor) and opens
  Windows' native Save As dialog to export a lossless `.png` (defaulting to `Pictures\Screenshots`).
- **Ctrl+C**: Copies the composited screen + board directly to the Windows clipboard.
- **Ctrl+Z / Ctrl+Y** (or **Ctrl+Shift+Z**): Undo / Redo (bounded per-board history).
- **Ctrl+N** / **Ctrl+1..9**: Create a new board or switch between boards in the current session.
- **B**: Cycle backdrop contrast (`Transparent` → `Dimmed` → `Dark Board` → `Whiteboard`).
- **[ / ]** (or mouse wheel on canvas): Step stroke thickness (and text size) down or up.
- **M**: Move the board to the next monitor on multi-monitor setups.

## Temporary boot-session storage (zero idle RAM)

To preserve your boards across open/close cycles during your current PC session **without** keeping
a background process or bitmaps resident in RAM:

1. Vector strokes, shapes and text (a few KB of compact JSON) are saved atomically under
   `%LOCALAPPDATA%\glaze\board-session\boards-<token>.json` when you pause editing, switch boards,
   or close Transparency Board.
2. `<token>` is stored only in a Windows **volatile registry key** (`REG_OPTION_VOLATILE`) at
   `HKCU\Software\Glaze\BoardSession`. Windows holds volatile keys solely in kernel memory and
   destroys them automatically on shutdown, restart or sign-out.
3. On Windows shutdown or sign-out (`WM_ENDSESSION`), both `glaze-core` and `glaze-board` delete the
   temporary board session files immediately.
4. After an unexpected power loss, the volatile token is gone on the next boot and `glaze-core` /
   `glaze-board` purge any leftover files from previous boots automatically.

## Performance and Glaze rules

- **0 MB RAM and 0% CPU when closed**: `glaze-board` is strictly on demand and exits cleanly when
  closed.
- **Software Direct2D only**: Uses `glaze-ui` on the CPU; no hardware GPU driver DLLs are loaded.
- **Dirty-rect updates**: Committed strokes and shapes are cached in a stable display-list prefix so
  live drawing redraws only the tiny changed segment region. Idle open boards sleep on
  `MsgWaitForMultipleObjectsEx` with no periodic polling timer.
