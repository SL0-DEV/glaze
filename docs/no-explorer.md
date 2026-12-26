# Signing in without Explorer

Explorer is two things: the file windows, and the program that draws the desktop, the taskbar,
Start and Alt+Tab. With **Studio → Settings → In place of Windows → Sign in without Explorer**
Windows starts `glaze-logon` in place of the second one, and Glaze draws all of it. Experimental and
off by default; it counts from the next sign-in, for your account only, and needs no administrator.

Explorer itself stays installed. Its file windows still open where a program asks for them.

## What you gain

Measured in a fresh Windows 11 (26H2, build 26300, 6 GB of memory, no graphics card),
seven minutes after signing in, with a wallpaper, both bars and six widgets. Each line is the median of three sign-ins:

| | Memory committed | Memory in use | Processes |
|---|---:|---:|---:|
| Windows alone | 1,983 MB | 2,278 MB | 141 |
| Glaze beside Explorer | 2,127 MB | 2,327 MB | 150 |
| Glaze without Explorer | 1,591 MB | 1,865 MB | 133 |
| Glaze without Explorer, with the safe choices for Windows' own apps | 1,496 MB | 1,725 MB | 127 |

Seven minutes, because Windows starts its Widgets board by itself five minutes after you sign in. The
difference is Explorer, Start, Search, Widgets and the programs that serve them. The safe choices are
those of **Settings → Windows' own apps**.

The test PC has no graphics card. With one, Glaze's wallpaper takes about 230 MB on two 2560x1440
screens instead of the 47 MB here, because the card's driver comes with it.

## What does what

| | Without Explorer |
|---|---|
| Desktop icons, wallpaper, file dialogs | Windows' own, hosted by `glaze-logon` |
| Settings and other Store apps | Work |
| Snapping: Win+arrows, dragging to an edge | Windows' own, or [Glaze's](desktop-tools.md#moving-windows) once switched on. Windows' picker for the other half is off |
| Virtual desktops: Win+Ctrl+D, F4, arrows | Windows' own; the top bar shows them |
| More than one monitor, media keys | Work |
| Taskbar, Start, search, tray icons | The dock, the top bar and the launcher |
| Alt+Tab, Win+Tab | The [window switcher](bars.md#window-switcher) |
| Volume keys, input language (Win+Space) | A small panel of Glaze's |
| Notifications | Cards in the upper right corner; a click opens what it is about, their buttons work, and you can reply in those that have a field for it. Do not disturb holds them back |
| Win+D, M, Shift+M, Home, 1 to 9, X, Pause | Glaze's |
| Programs that start with Windows, Store apps too | Started by `glaze-logon`, without those you switched off |

These don't work: Windows' widgets board, the layout picker of Win+Z, and one-time setup steps that an installer leaves for an administrator (`HKLM\…\RunOnce`).

The desktop is entered in Windows' list of shell windows, as Explorer does it. The desktop menu's View,
Sort, New and Paste reach the icons through that entry, and so do installers that start a program
without their own admin rights at the end.

"Show in folder" of a browser or any other program opens Glaze Files with the file selected, while Files
is the chosen file manager: each of its windows is in that list, too. A program that starts
`explorer.exe /select` itself still gets Windows' own window, without the desktop and taskbar.

## The ways back

- **This time only:** hold **Shift** while signing in, for the first seconds after the password. Quitting
  Glaze or **Ctrl+Alt+Shift+Backspace** brings Explorer at any time.
- **For good:** turn the switch off, or run `glaze-core --restore`. Removing Glaze does it too.
- **By itself:** a desktop that ends within two minutes is started again without Store apps, and
  after a second time Explorer takes over, from then on. A new version of Glaze starts over. A session
  that was only cut off that early (a power cut, a reset) goes without Store apps once; the sign-in
  after it has them again, unless that is cut off too. A session without them says so.
- Each of them also puts the taskbar back as it was before Glaze hid it.
- **When a program ends another:** if `glaze-logon` is ended, core starts it again within a second. If core
  and the shell are gone, `glaze-guard` brings Explorer. If Glaze is no longer on the disk,
  `glaze-logon` starts Explorer.

## How it works

Windows starts what the value `Shell` under
`HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon` names. `crates/tweaks/src/sign_in.rs`
writes it, with the few values that would leave dead ends (`AltTabSettings`, `SnapAssist`,
`IsPrelaunchEnabled`), and keeps the originals in `undo-sign-in.json`.

The program runs from a copy in `%LOCALAPPDATA%\glaze\logon`, so that an update doesn't wait for you
to sign out. The running one moves to `before-<n>` there and goes with the next update. It keeps its
name, by which the bars know the process that hosts the desktop.

`crates/logon` is two processes of one program. The first (`start.rs`) starts the second, counts how often
it ends (`logon\state`), and starts core and the startup programs (`startup.rs`). The second hosts:

- `desktop.rs`: the desktop window with its icons, through `SHCreateDesktop`, as Explorer makes it.
- `tray.rs`, `appbars.rs`: a hidden `Shell_TrayWnd`, which programs look for, and the room that bars
  reserve at the screen's edges.
- `store_apps.rs`, `bands.rs`: Windows' immersive shell, without which Store apps don't start, and with which
  snapping, virtual desktops and the volume keys' helper come. Undocumented: it may stop working with an
  update of Windows, and then the rules above apply. Windows sizes these apps' windows with a hidden frame it
  makes in this process, and leaves maximized ones to the shell when a screen's free part changes;
  `store_apps::fit_maximized` does that.

A Store-app host that doesn't say it was tested with Windows 11 gets an older variant of it that crashes with the first
virtual desktop; the `maxversiontested` entry in the manifest is there for that.

New notifications: Windows keeps the list but shows none, and its change event needs a package. `arrivals.rs`
looks twice a second whether Windows wrote to the file it keeps them in, by its size and time (40 µs), and
then reads the list. Windows' own signals (WNF) say nothing of the second message of an app.
