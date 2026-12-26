# Windows that arrange themselves

Off until somebody chooses it: **Studio → Settings → Desktop → Moving windows**. Every window then has a
place of its own, and none covers another. What the person does is in [desktop-tools.md](desktop-tools.md#windows-that-arrange-themselves);
this is how it works.

## Two styles

| `tiling.style` | |
|---|---|
| `off` | The default. Nothing of this runs: no window is looked at, no hook is longer, no thread waits. |
| `share` | All windows of a workspace share the screen. Each new one makes the others smaller. |
| `scroll` | Windows keep their width in a row that goes on beside the screen, as in niri. The screen follows the one in use. |

A screen has workspaces above one another, with an empty one always at the end. On an upright screen the
row goes down and workspaces are side by side. Several windows can be above one another in a column, or
one at a time as tabs.

## Settings

In `config.json`:

```json
{
  "arrange": { "gap": 8 },
  "tiling": {
    "style": "scroll",
    "default_width": 0.5,
    "preset_widths": [0.3333, 0.5, 0.6667],
    "center_focused_column": "never",
    "float": ["spotify.exe"]
  }
}
```

- `arrange.gap` is the room between windows, for those the person places too. Studio sets it to 8 px with the
  first style that is chosen, if there was no value.
- `default_width` is the part of the screen a new window gets in a row, `preset_widths` the parts that
  **Win+Z** goes through. Each is from 0.05 to 1.
- `center_focused_column` is `never`, `always` or `on-overflow` (only when two neighbours don't fit).
- `float` has the files of programs that are left where they are. The dock's menu writes it: **Arrange its windows**.
- `keybindings` replaces all keys. Each has a `key` (Windows' number of it), `ctrl`, `shift`, `alt` and a
  `command`, such as `{"key": 37, "command": {"action": "focus", "direction": "left"}}`. The Windows key is
  implied. Glaze's own keys and those of Windows that can't be taken (Win+L, Game Bar's) are refused.

An unknown field or a wrong value is refused as everywhere in `config.json`. Versions before 0.7.0 can't
read a file with `tiling` in it.

## Parts

- `crates/tiling` says where each window goes. It knows no Win32 and has no `unsafe`; all rules are tested there.
- `crates/shell/src/tiling` keeps the real windows there:
  - `mod.rs` hears what happens to windows and tells them their places. It works in the shell's loop and only when
    something happened.
  - `platform.rs` asks Windows about them, and `rules.rs` knows programs that need something else
    ([where from](../crates/shell/src/tiling/APPLICATIONS.md)).
  - `parking.rs` is where windows wait that aren't on the screen: beside all displays. Hidden or minimized ones
    would leave the dock and Alt+Tab.
  - `animation.rs` slides them. The real windows are at their new places at once, behind live pictures of them
    that move. Its thread ends with the movement.
  - `overview.rs` is Win+W, made of the same live pictures. While it is still it draws nothing.
  - `indicator.rs` is the small line in the top bar that shows which part of the row is on the screen.
- `crates/desktop/src/tiling_recovery.rs` writes down where every window was before the first one is moved. The
  shell puts them back when it stops or the style is switched off, and core does after a crash. Windows' own
  Snap rests meanwhile and comes back the same way.
- `crates/bars/src/flyouts/winkey.rs` has the keys.

No code gets into another program, and nothing of another window is changed but its place and size.

## What is arranged

Normal windows that can be resized. Dialogs, windows of a fixed size and those that belong to another one float
over the others. These are left alone: windows that are always on top, tool windows, windows of programs that run
as administrator, and Glaze's own Studio, Capture and Setup.

- One that is maximized or in full screen keeps its place among the others and isn't touched until that ends.
- One that can't be as small as its place says so (`WM_GETMINMAXINFO`), or is measured once it is there. The
  others make room.
- One that moves itself three times in three seconds floats from then on.
- Minimizing frees the room, and the window comes back to the same place.
- A program's small windows, such as a browser's questions, leave the screen with their window.
- While a game is in front all of it pauses.
- With Explorer each of Windows' virtual desktops has its own arrangement.
- When a display goes, its workspaces wait on another one and go back with it.
