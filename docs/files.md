# Files

`glaze-files` is an on-demand native file browser built on the Glaze kit. It is its own
process, launched only when a folder is opened in it. Closing its windows releases the process,
workers, thumbnails, OLE registrations and glass requests. It installs no background service.

```powershell
target\release\glaze-files.exe "C:\Projects"
target\release\glaze-files.exe "shell:Downloads"
```

The window follows the active panel style, light/dark scheme, accent, font and material from
`config.json`, `bars.json` and the wallpaper. On Windows 11, Files uses a Windows compositor
backdrop on its own UI thread and a software alpha canvas for the content. Solid styles and
systems without native frost use an opaque surface. `--light` and `--dark` are
run-only appearance overrides, useful when checking a look without changing the desktop.
`--no-activate` opens a test instance without changing keyboard focus.

Files measures its client rectangle after changing the layered window style. The first
frame uses an opaque theme surface. Glass starts once the window is visible. Files checks
that the frost is immediately behind the content and covers the client area before revealing
the glass. If either check fails, the surface stays opaque.

Windows sets the frost radius. Files honors the tint, clarity and zero-blur setting and
paints part of the tint locally for contrast. It omits lens effects. During a move the same
frost follows the client even across displays, without recapturing the desktop. Hiding or
minimizing Files releases the frost and keeps the canvas for restore.

### Historical measurements with wallpaper-engine glass

The input-free [resume comparison](../crates/files/evidence/drive-glass/resume.json) uses three
trials per condition, hiding for 3.8 seconds so the former capture path is cold. Median first
glass was 304.4 ms idle / 534.3 ms with four busy CPU workers; the retained frame appeared in
7.1 / 5.7 ms, and fresh glass in 47.3 / 48.8 ms. These are owned 640×420 overlay measurements
including `DwmFlush`, comparing the former Close/Open lifecycle with Visibility suspension.
The [This PC capture](../crates/files/evidence/drive-glass/this-pc.png) and
[corner detail](../crates/files/evidence/drive-glass/hover-corner.png) use the production view
in a no-activate fixture, verified by PrintWindow and UIA on its own PID.
The [production Files check](../crates/files/evidence/drive-glass/live-resume.json) returned its
retained frame in 9.9 ms after hiding and 7.5 ms after minimizing, without activation and with
the same plate HWND. Plate discovery verifies the engine PID, class and client property;
it tolerates hidden IME helpers between the client and its backdrop.

The final shared release deployment passed the stale-input guard and matched all four deployed
binary hashes. All four config backups were restored byte for byte
([deployment verification](../crates/files/evidence/drive-glass/deployed.json)). Shell private
memory was 20.95 MiB before / 20.69 MiB after. The 30-second CPU samples were 0.16% / 0.36% of one
core amid concurrent dock changes; this does **not** establish the full shell performance gate.
Bar redraw median/p95 and menu-open/startup/wake budgets still need an isolated comparison.

## Browsing

- Press `F11` to enter or leave full screen. Compact rows also tighten the spacing in Places.
- Places includes the current user's registered cloud folders, including OneDrive and
  Google Drive when registered with Windows. WSL names come from the current user's
  `Lxss` registry entries. Opening a distribution visits `\\wsl.localhost\<name>\`.
  Listing the names never connects to the shares or starts a distribution.
- Tabs share the title bar with the window controls. This PC, drives, known folders, pins and
  ordinary folders use the same location symbols as the address bar and Places. These symbols
  are drawn immediately, including for inactive restored tabs. Hover a tab for its path.
  When tabs overflow, the chevron beside the plus button lists every open tab.
- The wheel scrolls as many lines as Windows' mouse settings say, as far as in browsers, and the
  glide is drawn with the display's refresh.
- Tabs have independent history, scroll, selection and search. `Ctrl+T` opens a tab, `Ctrl+W`
  closes it, and `Ctrl+Tab` / `Ctrl+Shift+Tab` switch tabs. `Ctrl+1` through `Ctrl+8` go
  directly to a tab, and `Ctrl+9` goes to the last tab. `Ctrl+N` opens the current folder
  in a new window. Middle-click a folder or press `Ctrl+Enter` on a selected folder to open it in
  a tab; middle-click a tab to close it. Drag a tab out of its strip to make a new window.
  Launching without a path restores up to 32 saved tabs and the active tab; an explicit path
  opens that folder in a fresh window. Only the active tab has a directory watcher.
- Back, Forward, Up, clickable breadcrumbs and an editable address (`Ctrl+L`, `Alt+D`, `F4`). Paths, relative
  paths and shell namespace locations are accepted. Home, Desktop, Downloads, Documents,
  Pictures, Music, Videos, This PC, mounted drives and pinned folders are available in the sidebar.
  Middle-click a breadcrumb or place to open it in a new tab. Ctrl-click also works in Places.
  Refresh sits beside Up. A failed path stays in the address bar for correction or retry.
  Back returns to the last visited folder after a failed address or while a new path loads.
- One row holds the way back and up, the address, the search field and at its end New folder, the
  layouts (**Details**, **Icons**, **Columns**), the second pane and the preview; a narrow window
  keeps the layouts in the **More** menu. What can be done with a selection (cut, copy, rename,
  recycle, and paste while there are files or a picture to paste) stands at the end of the bottom row.
  Switching
  layouts keeps the visible focus or the first visible item in view. **View** also sets the
  size of icons (`Ctrl++`, `Ctrl+-`, `Ctrl+0`), compact or comfortable rows, and hidden items.
- Columns (`Ctrl+Shift+3`) shows the way to the open folder, one column per folder, with the
  contents of a selected folder or a preview of a selected file on the right.
- `F6` opens a second folder beside the first. Click a pane or press Tab to work in it.
  `Shift+F5` copies the selection to the other pane and `Shift+F6` moves it.
- `Ctrl+K` or `Ctrl+Shift+P` opens the command palette: every command with its shortcut, plus
  the folders you opened lately. With an [assistant](assistant.md) on, a sentence that matches
  nothing offers **Ask**. The answer is a search, new names or moves into subfolders of the open
  folder, shown for you to check first.
- Details (`Ctrl+Shift+6`) has Name, Date modified, Type and Size columns. Click a heading to sort
  or drag a heading boundary to resize. The **Sort by** menu works in both views. Choose
  the current column again to reverse the order. Sorted by name or type, folders come first and
  names sort naturally. Sorted by date or size, files and folders mix, so the newest or largest
  is on top. The first click on a date or a size starts with the newest or largest.
- **Group by** cuts the list by date, type, size or first letter, with a heading and a count for
  each group. Click a heading to select its group. Dates read Today, Yesterday, Last 7 days, Last
  30 days, Earlier this year and then the year.
- Drag from an empty spot to select with a box. Hold it past the top or bottom edge, or turn the
  wheel, to go on: rows that scroll out of sight stay selected.
- This PC uses drive tiles with a capacity bar and available/total space. Its row hides
  the layout switch until a search shows regular results.
  Each drive's `GetDiskFreeSpaceExW` query runs on an independent one-shot worker, so a
  slow network mapping or removable device cannot delay other capacities or navigation.
  The accent bar turns red at 90% used; unavailable media says **Space unavailable**.
- Icons (`Ctrl+Shift+2`) centers up to two lines of text under each thumbnail. Images keep
  their proportions in both views. Files requests shell thumbnails through
  `IShellItemImageFactory`. Shell display names, type
  descriptions and icons are also fetched in the background. A bounded 384-entry decoration
  cache, additionally capped at 16 MiB, keeps scrolling from retaining thumbnails for every
  visited file. The cache reserves room for visible rows, reuses the other view's resolution
  during a switch and replaces icons in place when the file's metadata changes.
- Folder enumeration uses `FindFirstFileExW` metadata without opening every child. The first
  128 entries appear before enumeration finishes. Enumeration, sorting, search and shell image
  extraction run off the drawing thread. Both views build paint operations only for visible
  rows, with one extra row at each edge.
- Hidden and protected files follow Explorer's current `Hidden` and `ShowSuperHidden` settings.
  `Ctrl+H` turns hidden items on or off. It is the same Windows setting, so Explorer follows.
- Native directory notifications refresh the open folder after external changes. The watch
  sleeps on kernel events and closes on navigation; there is no polling timer.
- Every row replacement remaps selected items, keyboard focus and the Shift-selection anchor
  by path. Refresh, sorting and search cannot redirect Enter or previews to a shifted row;
  a missing focused path clears focus. Tabs restore selection with their matching snapshot,
  then reconcile paths on refresh. A replacement cancels an item/rubber-band gesture and closes
  the kit context menu, whose hit targets belonged to the old layout. Rename carries its path
  and is dismissed if that path disappears. Thumbnail requests/replies use `(path, size)` keys
  and navigation epochs, and OLE drag sources snapshot paths before entering the drag loop.
  The [focused regression](../crates/files/evidence/selection-refresh/regression.json) first
  reproduced Enter resolving to `b.exe` instead of `c.txt`, then passed insertion, sorting,
  range-anchor and removal cases. All 20 Files tests pass with an isolated scratch profile.
  After the shared release deployment, a live scratch fixture used harmless directories named
  `a.txt`, `b.exe`, `c.txt` and an externally inserted `0setup.msi`. Inspected DPI-aware captures
  show [the original selection](../crates/files/evidence/selection-refresh/select.png),
  [the watcher refresh](../crates/files/evidence/selection-refresh/refreshed.png), and
  [Enter navigating into c.txt](../crates/files/evidence/selection-refresh/enter.png).
  The [deployment hashes](../crates/files/evidence/selection-refresh/deployed.json) match the
  approved `C:\glaze-targets\main` build. The fixture's separate profile leaves the user's
  Files session/preferences untouched; desktop actions hold the lock individually.
  A later shared deployment replaced the on-disk executables after the Enter check. The
  [preserved running image](../crates/files/evidence/selection-refresh/shared-deployment.json)
  hashes exactly to this test's deployed Files executable; the test process then closed normally.
- Use arrows, Home/End, Page Up/Down, type-to-select and Enter to navigate. Backspace
  follows history. `Alt+Up` goes to the parent. `F5` or `Ctrl+R` refreshes.
  `Ctrl+Space` toggles the focused item. `Ctrl+Shift+arrow` extends a selection without
  clearing other ranges. `Ctrl+Shift+C` copies paths.
- `F3`, `Ctrl+E` or `Ctrl+F` selects search. Down moves focus into results. `Esc` exits the
  active search when the search field or results have focus. The × in the field also clears
  the search. Indexed results show the parent folder in Details and the full path on hover.

`Ctrl+C/X/V`, `F2`, `Delete`, `Shift+Delete` and `Ctrl+Shift+N` use Windows' `IFileOperation`.
Rename selects the filename stem and preserves its extension unless the user edits it.
Windows owns conflicts, elevation, recycle behavior and undo records. `Ctrl+Z` puts back the last
thing deleted in this window, until another operation starts. After that undo, `Ctrl+Y`
or `Ctrl+Shift+Z` sends those items to the Recycle Bin again. Redo checks the restored
items' volume, file ID, last write time and size. A changed or unidentifiable item stops
redo. These shortcuts cover deletions in the file list. Storage has its own review and undo.

Copies and moves run side by side, each with a card in the corner that shows the current item,
speed and time left, with Pause and Cancel. A copy that takes less than 0.4 seconds shows none.
Windows still does the copying: the card is its progress dialog in our look.

`F2` with several items selected opens **Rename**: find and replace (with regular expressions),
text before or after, numbers, dates, letter case and a new extension. The list shows every new
name and marks the ones that clash or are not allowed. Apply is one step for Undo.

**New** makes a folder or an empty text file, ready to be named. The clipboard
uses the shell's `IDataObject`, including its standard file-drop formats and preferred drop
effect.

Dragging works like Explorer's. A drop moves within a drive and copies to another; Ctrl copies
and Shift moves. Drop on a folder, a place in the sidebar, a breadcrumb, a tab or the other pane:
the target lights up, and the words under the pointer say what will happen. Hold a drag over a
tab to switch to it, or a little longer over a folder to open it. Hold it inside the top or
bottom edge of the file list to scroll. Files drags with the shell's own picture of the items
(`SHDoDragDrop`) and takes drops with an `IDropTarget`, whose places follow the window even when
it moves between displays.

The Menu key opens the Files menu near the focused item. Right-click a folder to pin it,
open it in a tab or window, or start Terminal there. `Alt+Enter` opens Windows Properties.
**Show in File Explorer** reveals a single item in its parent folder. **Open folder in File
Explorer** opens the current folder directly. **Compress to ZIP** accepts files and folders from
one parent. **Extract to new folder** writes to a fresh directory and preserves existing targets
by adding a numeric suffix. Both operations run on the Files worker with a 50,000-entry and
8 GiB expanded-data limit. Links, junctions and encrypted entries are unsupported. Extraction
propagates the Windows zone marker when present. These operations create new output and
do not add Windows undo entries.

Open ZIP, 7z, RAR, tar, tar.gz, tar.xz and tar.zst archives to browse their folders.
For the non-ZIP formats, extract the archive to open its files. Files calls the copy
of `tar.exe` in the Windows system directory without a shell. Each listing is limited to
12 MiB and 20 seconds. Extraction streams file contents for up to 120 seconds.
Files checks the paths, types and lengths, writes only new files under a staging folder
and publishes the folder only after success. Windows versions differ in the formats
they can read. An unsupported or damaged archive shows an error.

**Show more options** or `Shift+F10` opens the actual shell
`IContextMenu`, with dynamic submenus and owner-drawn extensions. For search results from
different parent folders, the desktop shell folder receives the full selection.

Pins, the chosen view, column widths, tabs, active tab and preview preference are stored in `%APPDATA%\glaze\files.json`:

```json
{
  "pins": ["C:\\Projects"],
  "view": "Details",
  "widths": [400, 190, 170, 110],
  "tabs": ["C:\\Projects", "shell:Downloads"],
  "active_tab": 0,
  "preview": true
}
```

Each folder keeps the sorting and grouping chosen for it, in `%APPDATA%\glaze\files-folders.json`
(the 500 folders ordered last). Every Files window reads it when it opens a folder. A folder
without a choice of its own is sorted as the last one you ordered, and sorting search results
changes no folder.

## Recycle Bin

**Recycle Bin** in the sidebar lists what was deleted on every drive, newest first, with the folder
each item was in and when it was deleted. With **Open folders in Glaze Files** on, the desktop icon
and the dock's bin open it too.

- **Restore** beside the address or on a right click puts the selected items back, and **Restore all**
  everything. Folders that are gone are made again, and Windows asks before anything is replaced.
- **Ctrl+V with something else than files makes a file of it:** a copied picture becomes a PNG named
  by the time, a text a `.txt` named by its first words, a link an internet shortcut named by its
  site. Nothing is ever replaced. The desktop's own menu does the same.
- Drag an item onto a folder, or cut and paste it, to put it somewhere else. Drop anything on the
  bin in the sidebar to delete it.
- Opening a deleted file shows it in Quick Look, where nothing can be saved into the bin by mistake.
  A folder has to be restored first.
- **Delete permanently** (`Delete`) and **Empty Recycle Bin** always show Windows' own question.
- The search field searches the bin instead of every drive.

Everything goes through the bin's own shell items (`src/trash.rs`): restoring runs the shell's
`undelete` command, the one Explorer's Restore runs. Undo finds an item by its old path and by the
exact deletion time in the bin's `$I` note, because the shell rounds that time to seconds.

## Search and folder sizes

**Ctrl+Shift+F** starts a search with `here:` in the current tab. It only filters the listed
folder, even when the global index is available. Combine filename terms with `kind:file`,
`kind:folder`, `ext:pdf` or `*.pdf`. For example, `here: design ext:pdf` finds PDFs
whose names contain design. Ctrl+E selects the query so you can replace it for global search.

Use `text:winter day` to search inside UTF-8 text, DOCX, XLSX, PPTX, ODT, PDF files and pictures
in this folder and its subfolders. The search skips links, offline placeholders and files over
8 MiB (256 MiB for PDFs and pictures). For documents it reads selected XML parts directly from the ZIP, with limits of
4,096 entries, 8 MiB per part and 24 MiB of XML per document. The XML reader rejects DTDs.
This search runs on demand. The index stores no document content.

Words in PDFs and pictures (`glaze_app::words`) are read by Windows on this PC, and nothing leaves it. A PDF
that carries text is read with the component Windows' own search uses, always that one and never
another program's; the first 20 pages of a scan, and pictures, go through Windows' text recognition
in the languages it is set up for. Files that need this come last, the newest first, on at most
three threads below normal priority, and leaving the search ends it. The words read are kept in
`%LOCALAPPDATA%\glaze\words.jsonl` (`glaze_index::words`; at most 64 MiB, the oldest go first), so the
next search only reads what is new or changed; words of files that are gone leave it with the next
search there. Photos and the launcher find pictures by the same words, and Glaze Capture adds those of
a picture as it saves it.
For agents, one call reads new files for 20 seconds, then says how many are left.

The Files tools use the same readers. `files_find` takes `words` and a `folder` for
`text:` searches; without the folder it answers from the words kept. `files_places` lists registered cloud folders and WSL names.
`files_list_zip` accepts a full archive `path` and returns up to 500 entries across
the supported formats. `files_extract` takes the same path and returns the new local folder.

Files calls only the bounded [index pipe client](index.md), from a background worker:
`glaze_index::pipe::request(&Request::Search { query, limit: 2000 }, 250)` and
`Request::Sizes { path, limit: 4096 }`. A running index searches its indexed files; otherwise
search filters the current directory. The status bar says **Indexed files** or **This folder**.
Folder sizes are the index's cached logical sizes, not a recursive scan performed by Files.
Missing index results leave directory sizes blank. No index process is started by Files.
Both calls have a 250 ms deadline. A response with `scanning: true` contains cached results
while the helper reconciles its snapshot. Sizes includes the requested folder followed by
its immediate children; Files associates each logical byte count with the returned path.

Index sizes retain the `Hit.size_unknown` and `Hit.excluded` flags in the browser's entries,
folder cache and inactive tabs. A lower bound reads **≥ 4.2 GB**; an excluded folder reads **—**
with the tooltip **Not indexed (excluded)**. Only exact sizes get a relative size bar. Size
sorting puts exact sizes before unknown sizes in both directions, including when an uncertain
folder would otherwise precede an exact file. Indexed search hits take precedence over older
cached metadata, and local search retains the current folder's size flags.

Selection totals also preserve uncertainty: exact and lower-bound byte counts are added, but
any lower-bound, excluded or unmeasured item makes the total a lower bound. A selection containing
only excluded folders reads **—**. No recursive work is started to fill these gaps.

The internal value is `model::Size::{Exact(u64), LowerBound(u64), Excluded}`; missing index
results remain `None`. Focused pure tests cover flag conversion, labels, exact-only bar inputs,
both sorting directions, metadata precedence and mixed selection totals. The inspected
[capture](../crates/files/evidence/size-flags/exact-lower-excluded.png) shows all three states,
the excluded tooltip, and a lower-bound selection total.

## Storage

Open Storage in Places to measure the system drive. On This PC, use the map button on
a drive. Choose **Show what takes space** on a folder to open a new Storage tab.
The button at the top left of the page names what is measured: press it to change to another
drive, one of your own folders or any folder you choose.

A measurement is kept, so the map is there at once when you come back to it, zoom out or open
Files again, with the time it was made beside its size. One from the last ten minutes is shown
as it is, one from the last day is brought up to date from the file index, and an older one is
measured again while you look at it. A measurement you leave goes on without you. Refresh
measures everything again.
The address bar, breadcrumbs, Back and Forward work in these tabs too.

Area represents logical bytes. Click a folder strip or file, use Ctrl or Shift to
extend the selection, and press Space to add it to the basket. Double-click, press
Enter or wheel up over a folder to zoom. Backspace, Alt+Up and wheel down move up.
Use the arrow keys to move between boxes. Click a legend label to dim other kinds.
Age uses the last access time recorded by Windows, which can be delayed or disabled.
Largest includes files and folders, so adding all the displayed sizes double counts
nested files. The basket counts each subtree once. Exclude hides an item in this
window until Show all. Narrow windows put the side panels behind List.

The map prefers the index. F5, Suggested and Kinds request a fresh local measurement
when needed. Stop cancels background work. The scan skips junctions and symbolic
links. Logical sizes may differ from allocated storage due to compression, sparse
files or shared data. On a drive, Can’t see shows a positive difference between
used and measured space.

Suggestions appear while the scan runs. It reads your own folder first, on up to eight
threads below normal priority, and a drive with 13 million files takes about three
minutes. They are grouped, such as App caches or Large videos: click a group to see its
items, or its plus to put all of it in the basket. **Add all** does that for everything
under Safe to clear: caches that apps and package managers fill again, and temporary
files over a week old. A check mark takes a group or an item out again. Files that programs keep for themselves are never called an
inactive project or untouched. Suggestions are limited to 256 entries. Find duplicates
reads up to 150,000 local files, comparing equal sizes, the first 64 KiB and finally
the full contents. It skips offline files. A matching file can still be important.

Review the paths and remove anything you want to keep. Moving items to the Recycle
Bin requires a separate click in Review. System and running application locations
are protected. Undo uses the last set of recycled items Windows returned in this
window. Empty opens Windows’ confirmation for the **whole** Recycle Bin. Recycling
alone does not reclaim space.

With an assistant enabled, **What is this?** on a folder sends its redacted path
and up to 32 child names and file sizes. No file contents are sent. Its explanation
cannot change the basket.

## Previews

The **Preview** toggle (`Alt+P`) opens a separate right pane. Select one item to see its
name, type, size and modification time where available. Selecting a drive shows free space.
The expand button opens Quick Look for a file. The close button hides the pane.

Images use a bounded 768-pixel shell thumbnail. Text and code
read only the first 64 KiB, recognize UTF-8 and UTF-16 BOMs, and render in Cascadia Mono. Long
lines wrap to the pane and the text scrolls. Preview reading and image extraction run on a lazy
worker, released when the preview closes. No content is executed.

Other formats try the registered `IPreviewHandler` through `CLSCTX_LOCAL_SERVER`, using the
shell's surrogate, read-only initialization and `SetWindow`/`SetRect`. Files never loads a
third-party preview DLL into its own process. A missing or non-surrogated handler leaves an
unavailable-preview message. The PDF handler works on this machine; its Word RTF handler does
not offer this route. The retained handler is unloaded on selection change or close.

`Space` opens a large quick-look overlay. `Space` or `Esc` closes it; arrow keys and the overlay's
buttons move between files, skipping directories. The preview content is shared with the pane.

Toolbar icons use the kit's quiet icon button: no circle or outline at rest, a rounded hover wash,
and tooltips. The menu includes **Copy path** (selected paths, or the current location) and
**Open in Terminal** (Windows Terminal's `-d` argument). Selection count and known bytes appear
in the status bar; selections with uncached directory sizes explicitly say so. Details shows a
subtle relative size bar for the index's cached directory sizes.

A bounded folder cache holds up to eight locations / 120,000 entries using shared row snapshots.
Returning to a cached folder paints its rows immediately, then reconciles directory contents on
the background worker. Failed loads do not enter the cache. Inactive tab snapshots retain their
own rows until that tab closes; images remain bounded by the separate decoration cache.

## Open and save windows

Turn on **Studio → Settings → Apps → In place of Windows → Open and save windows**
to choose files, folders and save locations in Files. It starts off. **Use Glaze for
everything** includes it. You can keep Explorer for opening folders.

- Files keeps the app's title, action and file types. When Open has no specific path,
  **Recent** starts with downloads, screenshots and recently changed files. If the
  current type accepts PNG, **Copied picture** appears when there is a picture on
  the clipboard. Choosing it writes a new PNG under the temporary **Glaze** folder.
- When choosing a folder, **Recent** shows the folders containing recent files and
  folders you've visited in Files.
- Type to search, paste a path, or drop a file to find it. The optional index searches
  other drives. Press Space to preview. Double-click or press Enter to open a folder
  or choose a file. Ctrl and Shift extend the selection when the app allows it.
- When saving, type over the selected name to keep its extension. Change the file
  type to change the extension. **New folder** creates a folder in the current location.
  **Replace** confirms saving over an existing file.
- Esc cancels after closing any preview, menu or search. **More actions → Use the
  Windows window** returns to the app's original dialog. Buttons the app adds of its own,
  as **Upload from mobile** in Edge, stand in the same menu.

The shell watches for standard Windows file dialogs. Elevated programs, full-screen
games and apps with their own pickers keep their windows. Files hands control back
to Windows for extra choices and fields, unreadable file types and unexpected questions.
After **Replace**, Files answers only Windows' own question about that exact name,
in whatever language Windows speaks. Other questions stay with Windows.

The app receives the result through its original dialog. If Files exits early, the
shell restores that dialog. If both exit, the shell checks for abandoned dialogs
when it starts again. Picking leaves Files' saved tabs and folder history alone.

The switch lives at `/replace/file_dialogs` in `studio.json` because older versions
reject unknown keys in `config.json`. It needs no registry changes or background
program beyond the shell.

## Experimental folder routing

Manual launches work independently. This optional flag writes the per-user folder/Win+E
overrides and adds launch points to the launcher and desktop menu:

```json
{ "experimental": { "files_default": true } }
```

The default is `false`. While the existing shell Windows-key hook is installed (native taskbar
hidden and the launcher Windows-key option enabled), Win+E launches Files directly. Its atomic
gate follows config changes and also checks for the Files executable. With the flag off, other
modifiers held, a fullscreen app, a hung shell, or no installed hook, the chord passes to Windows.
The folder registry route remains for folder double-clicks.

"Show in folder" of browsers and other programs ends in Files too (`crates/files/src/listed.rs`).
They call `SHOpenFolderAndSelectItems`, which looks for the folder in Windows' list of shell windows,
opens it if no window has it, and asks the window it found to select the file. While the flag is on,
every Files window is in that list with the folder it shows. A new window took 120 ms and one that had
the folder open 9 ms on the test PC. Without an entry Windows waits 20 s and selects nothing.
Glaze's own programs go the same way, through `glaze_desktop::opening::show_in_folder`.

Core reconciles the flag at startup and on config changes. Enabling
requires `glaze-files.exe` beside core. No Explorer restart or elevation is requested.

The experiment writes the default command and `DelegateExecute` under these HKCU locations:

- `Software\Classes\Folder\shell\open\command`
- `Software\Classes\Folder\shell\explore\command`
- `Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command`

`%LOCALAPPDATA%\glaze\undo-folders.json` records original values, registry types, absent
values, created keys and Glaze's last written values **before** applying changes. Disabling
restores a value only if it is still ours; another application's later change is preserved.
Empty keys created by this experiment are pruned. The journal survives a process restart.

For recovery or before removing an installation:

```powershell
target\release\glaze-files.exe --restore-routing
```

This disables the config flag and restores the journal. `scripts/package/unregister.ps1` runs
it before unregistering, and refuses to proceed with a pending journal if Files is missing.
Pass `-AppDirectory <installed directory>` for an installation outside this checkout.
Windows provides no supported default-file-manager selector: this HKCU workaround does not
replace common file dialogs or applications that explicitly launch `explorer.exe`.

## Verification

The ignored `app::tests::render_files_views` fixture renders the production display list
offscreen with sample rows, tabs and text. In an isolated test profile, set
`GLAZE_FILES_RENDER_DIR` to a scratch output directory, then run
`scripts/cargo1.ps1 test -p glaze-files --bin glaze-files render_files_views -- --ignored`.
Inspect `details-dark.png`, `icons-light.png` and `compact-light.png`. These use the local
fallback symbols without waiting on shell image extraction. The fixture checks control hits
and pane geometry and leaves checked-in goldens unchanged.

Focused tests cover history/selection, virtualization, natural names, path/name validation,
shell copy/move/rename/create/recycle in a private scratch tree, and ownership-aware journal
restoration. The kit's alpha-canvas test checks that native client geometry stays unchanged
across alpha rendering and a return to the opaque path.

Round-one live checks on 6 November 2026 passed create, rename with extension preservation, shell-format
clipboard copy/cut/paste, recycle, external directory notifications, This PC navigation, indexed
search and OLE copy/Shift-move between two Files windows. Operations touched only private scratch
trees under `C:\glaze-targets\files\scratch`. The original nine Files tests, two folder-routing tests and
the alpha-canvas test pass. Files has no clippy warnings; a separate existing bars hook warning
remains in the dependency build.

The routing check briefly enabled the flag, double-clicked a shortcut to a scratch folder and
opened the deployed Files executable. Disabling restored all six registry values, their types
and key absence exactly, removed the journal, and left the flag off. **Win+E still opened
Explorer on this machine**, including after an association-cache notification and a test with
the reference command's expandable-string type. Those round-one observations left the
registry-only Win+E route unresolved; the round-two hook check below closes that issue.

The [interaction record](../crates/files/evidence/verification.json),
[OLE record](../crates/files/evidence/ole.json),
[search record](../crates/files/evidence/search.json),
[routing record](../crates/files/evidence/routing.json) and
[cost record](../crates/files/evidence/cost.json) retain the results.

| Observation | Result |
|---|---:|
| Closed Files processes | 0 |
| 10k-entry folder, 30-second idle CPU, percent of one core | 0.00% |
| Same sample, private memory / working set | 27 / 59 MiB |
| Same sample, Files GPU engines / GPU memory | 0 / 0 MiB |
| 10k folder, first 128 / complete enumeration | 54 / 62 ms |
| 10k folder after UI Automation interaction, private memory | 31.64 MiB |
| 100k folder, first 128 / complete enumeration | 259 / 326 ms |
| 100k Details view, accessible visible file rows | 17 |

These are individual observations on this desktop with warm filesystem caches and other builds
running, not latency percentiles. The idle sample used the night plan's `measure.ps1 -Seconds 30`.
In this earlier sample the GPU counters describe the Files process alone. The wallpaper
engine supplied its glass at the time.
All test instances ran from a private executable copy, and were closed afterward.

DPI-aware captures, inspected against the kit's flat glass treatment:

- [Dark Details](../crates/files/evidence/details-dark.png)
- [Light Details](../crates/files/evidence/details-light.png)
- [Light Icons](../crates/files/evidence/icons-light.png)
- [Dark thumbnail](../crates/files/evidence/thumbnails-dark.png)
- [100k folder at the last row](../crates/files/evidence/100k-end.png)
- [Common context menu](../crates/files/evidence/context-dark.png)
- [Indexed search and cached sizes](../crates/files/evidence/index-search.png)
- [OLE destination after copy and move](../crates/files/evidence/ole-destination.png)

## Round-two verification (6 November 2026)

The focused suite now has **14 Files tests** (including restore defaults/bounds, cache invalidation,
64 KiB decoding and Unicode wrapping) and **8 Windows-key machine tests**. Files checks and clippy
pass. The full workspace release build completed after the other agents' kit edits settled.

Win+E **passed with the flag on** through the installed shell hook; folder-shortcut double-clicks
opened Files through the registry route. With the flag off, Win+E opened Explorer and created no
Files process. All six registry values/types and key absence matched the pre-test snapshot; the
journal was removed and the flag left off. The [routing record](../crates/files/evidence/round2/routing.json)
and [final state](../crates/files/evidence/round2/final-state.json) retain those assertions.

Live scratch-folder checks passed Ctrl+T/W/Tab/Shift+Tab, middle-click folder opening, tab tear-out,
two-folder session restore, text/code and image previews, quick-look arrows/Space/Esc, and the shell's
PDF preview handler. The RTF handler was unavailable through the surrogate and showed the expected
fallback. Copy path was checked against clipboard text (then restored), long previews were scrolled
to their last line, and the nonzero cached folder-size bar was inspected. Terminal menu presence
and alias resolution were checked; launching a terminal was not exercised during UI automation.
Test windows and the preview surrogate were gone after close; preferences were restored.

| Measured observation | Result |
|---|---:|
| 10k entries in each of two tabs, preview open; 30-second idle CPU (one core) | **0.00%** |
| Same sample, private / working set | **31 / 62 MiB** |
| Same sample, Files GPU activity / GPU memory | **0 / 0 MiB** |
| Closed Files processes / preview surrogates | **0 / 0** |
| 10k first visit in an open window, first 128 / full enumeration | 3 / 11 ms |
| 10k first content paint / cached Back paint | **8.2 / 4.3 ms** |
| 100k first visit, first 128 / full enumeration | 202 / 268 ms |
| 100k first content paint / cached Forward paint | **207.1 / 3.4 ms** |
| 100k cached tab switch; visible rows drawn | 7.5 ms; 17 rows |

Paint timestamps run from navigation entry to software display-list presentation, including the
worker and UI queue; they are not enumeration-only timestamps. Cached rows appear before background
reconciliation completes. These are individual desktop observations with uncontrolled filesystem
caches and background builds, not percentiles or a cold-process startup guarantee. The idle sample
used the night plan's 30-second `measure.ps1`. See the [cost](../crates/files/evidence/round2/cost.json),
[latency](../crates/files/evidence/round2/latency.json),
[tear-out](../crates/files/evidence/round2/tear-out.json),
[session](../crates/files/evidence/round2/session-saved.json), and
[closed](../crates/files/evidence/round2/closed.json) records.

DPI-aware captures inspected directly:

- [Dark Details/code preview](../crates/files/evidence/round2/details-preview-dark.png)
- [Dark tabs](../crates/files/evidence/round2/tabs-dark.png)
- [Middle-click folder tab](../crates/files/evidence/round2/middle-folder-tab.png)
- [Dark image preview](../crates/files/evidence/round2/image-preview-dark.png)
- [Light Icons/image preview](../crates/files/evidence/round2/icons-preview-light.png)
- [Light Details/code preview](../crates/files/evidence/round2/details-preview-light.png)
- [Dark Icons](../crates/files/evidence/round2/icons-dark.png)
- [Dark code quick look](../crates/files/evidence/round2/quick-look-code-dark.png)
- [Dark image quick look](../crates/files/evidence/round2/quick-look-image-dark.png)
- [Light quick look](../crates/files/evidence/round2/quick-look-light.png)
- [Wrapped text at the last line](../crates/files/evidence/round2/long-line-end.png)
- [Cached folder-size bar and selected bytes](../crates/files/evidence/round2/folder-size-bar.png)
- [Context menu](../crates/files/evidence/round2/context-dark.png)
- [Shell PDF preview](../crates/files/evidence/round2/shell-handler-pdf.png)
- [10k entries, two tabs and preview](../crates/files/evidence/round2/10k-two-tabs-preview.png)
- [100k Details](../crates/files/evidence/round2/100k-details.png)

## Remaining work

The registry-only Win+E issue recorded above is addressed by the opt-in shell hook.
Further work can add archive views and broader network/cloud testing. Search is by
filename through the index, with current-folder filtering when its pipe is unavailable.

## Implementation commits

The workspace crate is `a2d74f7`; the browser/services are `7dce8b2`; configuration is `046f7a2`;
routing and ownership-aware undo are `e4d8770`; launcher routing is `fad7184` (preserved through
the index agent's `404bd02` formatting); deployment, desktop-menu and the small core config
entry point are `057d7ac`; unregister recovery is `3bed611`.

The opt-in app alpha canvas is `14a9ff9`, glass integration is `4de4f43` and activation handling
is `0630d18`. Follow-up fixes include modifier snapshots `aa7ee2d`, shell path normalization
`139afda`, look/DPI/size sorting `9b239e5`, directory notifications `c5fd09a`, accessibility
`fec2247`, thumbnail bounds `895042b`, extension-preserving rename `d878940` and operation/
navigation ordering `f2c7a50`. The additive RichEdit helpers are `3c48247` and `06eb79d`.

Outside the brief's main crate, the core change only reconciles the routing journal at startup
and config reload; package unregistration restores it before removing identity. Studio was not
edited.


Round two: `cf7214f` adds Win+E to the existing hook in `crates/bars/src/flyouts/winkey.rs` and
its tiny shell dispatch/config gate. `76e7c63` adds the kit's
`Frame::quiet_icon_button(id, rect, icon, label, enabled, selected)` without changing old components.
`8e22dba` adds tabs, restore, the bounded folder cache and image/text previews; `33255b2` adds
surrogated shell previews. Follow-ups are `6b61233` (capture/readability), `1f18b7a` (text wrapping /
failed-cache exclusion), `766e928` (complete snapshots / selected-folder terminal target),
`f11396a` (Terminal alias discovery), and `f6756ad` (unique preview-close accessibility ID).

The hook exposes `WinKey::set_files_enabled(bool)` and the pure
`Machine::on_key_with_files(vk, down, ours, files) -> Action`; `Target::Files` reuses the hook's
mask/release/cancellation path. The only outside-main-crate edit for that route is the existing
provider in `crates/bars`; no core, config or Studio source change was needed in this round.
The 250 ms index pipe deadlines from the coordination change are preserved.

The workspace was deployed before the 06:16 hold. Afterward only the closed, on-demand Files
executable received its final small fixes; core and index were not restarted. The
[installed record](../crates/files/evidence/round2/installed.json) identifies that executable and
confirms unchanged core/index PIDs. All test windows were closed and the user's original Files
preferences were restored exactly.
