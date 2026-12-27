# Glaze desktop apps

Open an app from the Glaze folder in Windows Start, or type its name in the Glaze launcher. Each has its own process, window and icon, and closing one leaves the others open. A new installation opens them [in place of Windows' own](#in-place-of-windows); types another program already opens stay with it.

The apps are native and share one window, one set of controls and one theme with Files (`crates/app` over stillkit). Accent, light or dark appearance, wallpaper tint, font and corners apply to open windows when you change them in Studio. Studio wears the same theme; **Settings → General → Appearance** can keep it light or dark. Windows High Contrast takes precedence.

| Search for | What you can do |
| --- | --- |
| [Glaze Photos](#photos) | Browse folders of pictures, look at one, crop, adjust the light and draw on it. |
| [Glaze Capture](#capture) | Take an area, a window, a display or all displays. |
| [Glaze Media](#media) | Play music and video, with a queue, subtitles and a small always-on-top player. |
| [Glaze Task Manager](#task-manager) | Processes, graphs, startup apps, services and what Glaze itself uses. |
| Glaze Files | Tabs, search, previews and archives. See [Files](files.md). |
| [Glaze Settings](#settings) | The settings of Windows: displays, sound, network, Bluetooth, power, apps, updates and more. |
| [Glaze Notes](#notes) | Your notes in Markdown, text and code, and a reader for PDFs, documents, books and tables. |
| [Glaze Calculator](#calculator) | Exact sums, scientific and programmer keys, units, money and dates. |
| [Glaze Clock](#clock) | Alarms, timers, focus rounds, a stopwatch and clocks around the world. |
| [Glaze System Tools](#system-tools) | Registry, event logs, devices and disks. |
| [Glaze Desktop Preview](#desktop-preview) | Experimental: a second Windows desktop with only Glaze on it. |

## Photos

Open a folder or drop pictures onto Photos. `glaze-photos <file or folder>` opens one and `--edit <file>` goes straight to the editor. Windows supplies the decoders for JPEG, PNG, WebP, GIF, HEIC, AVIF, BMP, TIFF, ICO, JPEG XL and camera raw files.

- **Browse** by month or day. Drag the date rail, use Ctrl+wheel to change thumbnail size, and press Ctrl+F to search by name, date, extension, camera or the words inside. Up to 100 pictures that were never read are read right away; **Look inside** does it for more. Each is read once, on this PC. **Everything** shows every picture and video on this PC, found by the [file index](index.md) when it is on, without the pictures that belong to programs. Recent, Screenshots and Videos then look at the whole PC too. Recent shows the 200 newest. **Filter** narrows what is shown by date, file type and size, one of each at a time, and says how many pictures every choice leaves. Favorites stay in Glaze settings. The stack button groups pictures modified within one second.
- **Compare** two selected pictures with linked zoom. Use Ctrl+click, Shift+click or Shift+drag to select, then Enter to compare. Drag selected files to another app. Ctrl+A selects the visible collection.
- **View** with arrows, Home and End. Wheel or + and − zoom, **0** fits, **1** shows actual pixels, **F** or F11 fills the screen, Space runs a slideshow and **I** shows details and a histogram. **T** reads text locally. Drag across words and press Ctrl+C. F2 renames a file and Ctrl+P asks Windows to print. Right-click for Open with, a rotated PNG copy and Set as wallpaper. With the assistant enabled, Describe asks before sending a resized picture.
- **Edit** with **E**. Crop, turn, straighten before adding marks, adjust Auto strength or choose a look. Draw arrows, numbered steps, text or solid covers. Hold Space to compare with the original. Use History or Ctrl+Z and Ctrl+Y to undo and redo. Ctrl+C copies the result.
- **Ctrl+S saves a copy** beside the original, including for multiple selected files. Choose PNG, JPEG or WebP when Windows can encode it. Adjust size and quality and check the estimate for the first picture. Camera and location details are removed by default. JPEG copies of JPEG files can retain selected camera and GPS tags.

## Capture

The screen freezes. Drag an area, or click a window. Enter takes the display, Ctrl+A takes every display, and Esc cancels. The bar at the top has what to take on the left (picture, video, text, a scrolling page, a live window, or live **Board** (`B`)) and that kind's options on the right: for a picture, drawing on it, a 3, 5 or 10 second delay, the pointer and the size. A magnifier shows the exact pixel while you drag.

Use **S** for fixed pixel sizes and aspect ratios. Hold Space while dragging to move the selection. Arrows move it one pixel, Shift+arrows resize, and Ctrl changes the step to ten pixels. Press **C** for the pixel’s hex color or Shift+C for RGB. **R** or `glaze-capture --last` repeats the previous area if it still fits.

To draw on a capture before it is copied, choose **Mark up** (**D**). The area you pick stays bright, with the tools beside it: select & resize (**V**), arrow (**A**), line (**L**), box (**R**), ellipse (**O**), diamond (**D**), pen (**P**), highlighter (**H**), text (**T**), numbered steps (**N**), blur (**U**), solid cover (**K**) and eraser (**E**, or right-click any mark). Newly drawn shapes stay selected with corner, edge and endpoint resize handles so you can drag them right away, toggle translucent interior fill (**F**), or press **Convert** (**C**) to switch a selected shape between box, ellipse, diamond, arrow and line. The wheel makes lines thinner or thicker, Shift keeps lines straight and shapes square, Ctrl+Z / Ctrl+Y undo and redo, Delete removes the selected mark, and the edges of the area can still be moved. **Done** or Enter keeps it, Escape goes back to picking. Capture remembers whether this was on. Blurred words can sometimes be guessed back: use the solid cover for private things.

For a long page, choose **Scroll** (**L** or `glaze-capture --scroll`). Click a window or drag around the part that scrolls. Keep it visible. Capture starts where you are and scrolls down, leaving the page there. If it says **Scroll down yourself**, scroll slowly so each view overlaps the last. Choose **Stop** or invoke Capture again to finish early. The card shows when you reach the limit of 20,000 pixels tall or 48 million pixels in all. Leave full screen first. Windows running as administrator can’t be scrolled.

Choose **View QR code** on the card to see what a code contains. Capture reads codes on this PC. Check the full web address before choosing **Open link**. For Wi-Fi, copy the network name and password separately. Nothing opens or connects automatically.

Choose **Text** (**T**, or `glaze-capture --text`) to copy words off the screen without saving an image. The lines it can read are shown bright. Click one to copy it, or drag over several: the words that will be copied are marked as you drag, and the size next to the area counts them. The card shows the text it copied, and also as one line when it was several. The card of a picture also has **Copy text** and individual copy actions for links, email addresses and codes. The picture is read [on this PC](reading.md). In Photos → Draw, choose **Cover private details**, check each suggestion and apply. It may miss entire lines. Use **Solid cover** over anything it misses. Blur can leave readable information.

Hover over a card to keep it. Double-click the picture to edit it in Photos, drag a saved picture to another app to copy the file, or swipe right to dismiss it. Up to five cards stack with the newest on top. Right-click for more actions, including **Keep on the shelf** ([the shelf](bars.md#the-shelf)) and **Close all** on the top card. Drop pictures or a folder onto a card to open them in Photos. With the assistant enabled, choose Describe for a caption or Suggest a name for a saved capture. Photos asks before sending a resized image, and you can edit the result before copying or renaming.

Press **V** or use `glaze-capture --record` to switch to video. The switches on the right of the bar say what goes into it: **PC sound** (P) and the pointer are on, the **microphone** (M) and a silent **GIF** of the first 15 seconds are off. They stay as you leave them, and **Studio → Settings → Capture** has the same four. Drag an area, click a window or choose Display. A three-second countdown precedes the MP4 recording. The stop control shows how loud the PC and the microphone are, says so when Windows has no device for one of them, and switches either on or off while the recording runs. **Pause** leaves out what happens until you go on. Click Stop or invoke Capture again to finish. Recordings go to the capture folder.

Open **History** on the card or run `glaze-capture --history` for the newest 100 pictures and videos in that folder. Ctrl+F searches names and text inside pictures. The words are kept on this PC as for [Files' search](files.md), so the launcher finds the picture by them too. Right-click a picture to edit, pin, copy the picture or text, rename, reveal or recycle it.

**Studio → Settings → Apps → Capture** controls whether to copy or save a capture and where to put it. The default is `Pictures\Screenshots`.

Choose **Pin on top** to keep a picture above other windows. Drag to move, turn the wheel or drag a corner to resize, or hold Ctrl while turning it to change opacity. Click the pin to use arrows for one-pixel moves or Esc to close. Middle-click also closes. Right-click for actual size, copy, save or click-through. **Unlock** on it turns click-through off.

### Transparency Board

Transparency Board works as a **non-replacing extension to Windows' own capture keys** (`Win+Shift+S` and `Print Screen`):

- **Alongside Windows Snipping Tool (default, when *Use Glaze for screenshots* is off):** pressing **Win+Shift+S** or **Print Screen** passes straight through to Windows Snipping Tool without replacing it. Glaze shows a small, non-activating, capture-excluded **Board → Draw live** pill in the top-right corner so you can jump straight into live drawing, and automatically dismisses it when Snipping Tool closes. If Transparency Board is already open when you press **Win+Shift+S** or **Print Screen**, Glaze temporarily hides the floating toolbar and selection handles while leaving your drawings on screen, so Windows Snipping Tool captures the live screen + your diagram cleanly and restores the toolbar right after.
- **With Glaze Capture or direct launch:** when *Use Glaze for screenshots* is on, choose **Board** (**B**) in Capture's top bar. You can also toggle it directly anytime with **Ctrl+Alt+Shift+B**, from the tray or launcher, via the `"transparency-board"` bar action, or with `glaze-capture --board` (`--board --toggle`).

Transparency Board turns your live screen into a transparent diagramming surface over any fullscreen, borderless or windowed app without freezing what is underneath:

- **Tools & resizing.** Shares Capture's full mark toolset: select & resize (**V**), pen (**P**), uniform highlighter (**H**), line (**L**), arrow (**A**), box (**R**), ellipse (**O**), diamond (**D**), inline text (**T**), numbered steps (**N**) and eraser (**E**, or right-click any mark). Shapes stay selected after drawing so you can immediately resize via handles, toggle translucent fill (**F**), or press **Convert** (**C**) to switch between box, ellipse, diamond, arrow and line.
- **Click-through Pin (Tab).** Collapses the draggable toolbar into a compact pill and makes the drawing surface click-through so you can interact with the underlying app while your notes stay on top.
- **Backdrops & displays.** Press **G** to cycle Clear, Dim, Dark and Light backdrops, and **M** to move the board to the next display.
- **Temporary per-boot boards.** Keep up to 12 boards (**1–9**, **Ctrl+N**). When you close the board (**Esc**), all drawing surfaces are released so it uses zero idle memory; compact vector JSON is stored under `%LOCALAPPDATA%\glaze\board-session\` scoped to the current Windows boot via a volatile registry token (`REG_OPTION_VOLATILE`), so reopening within the same boot restores your boards and shutting down or signing out clears them automatically (`glaze-capture --clear-board-session` wipes them manually).
- **Share & Copy.** Press **Share** (**Ctrl+S**) to save a composited PNG of the live screen behind your board, or **Ctrl+C** to copy it to the clipboard.

### A window on top, live

Choose **Live** (**W** or `glaze-capture --live`), then click a window or drag around the piece of it you want to watch: a build's last lines, a stream, a chat. It floats in the corner as a small live picture, and you go on in other windows. The window can lie behind others while you do. It is moved, resized and closed like a pinned picture; double-click goes to the window. After an ordinary capture of a window, **Keep it live on top** is in the card's menu. The dock's right-click menu and the launcher's actions of a window have it for the whole window, and agents use `window_move` to `live-on-top`.

The picture stands still while the window is minimized, and goes when it closes. Windows draws it, as it draws the taskbar's previews: Glaze reads nothing from the program and puts nothing into it.

**Use Glaze for screenshots** gives it Print Screen and Win+Shift+S, over full-screen programs too. It's off until you turn it on. While the window in front runs as administrator, Windows hides the keys from Glaze and opens its own tool, unless Glaze runs [without Explorer](no-explorer.md). Alt+Print Screen and Win+Print Screen stay with Windows.

`glaze-capture --display` takes the display the pointer is on at once, and `--delay <seconds>` waits first.

## Media

Drop files, folders or local M3U8 playlists to play, or press Ctrl+O. Drop on a queue row to insert before it. Drag a row to reorder. Opening one file brings its neighbors into the queue. Videos over ten minutes resume automatically unless you're near the start or end.

Move near the bottom of a video for controls. Point at the timeline for a preview and chapter name. Drag for a quick seek and release for the exact position. The window takes the shape of the video and keeps it while you drag an edge, so there are no black bars. Open the side panel with Q for the queue, subtitles, sound, picture and file information.

| Keys | Action |
| --- | --- |
| ? or F1 | Keyboard shortcuts |
| Ctrl+L | Open or close the music library |
| Space | Play or pause |
| Hold Space or Right while playing | Temporarily play at 2× |
| Left, Right | Skip 5 seconds, 10 with Shift, 30 with Ctrl |
| 0 to 9 | Jump to a tenth of the length |
| Up, Down, M | Volume, mute |
| N, P, Q | Next, previous, side panel |
| Alt+Up or Alt+Down | Move a focused queue item |
| Enter, Delete | Play or remove a focused queue item |
| Y | Show lyrics |
| [ and ], \ | Slower and faster, normal speed |
| , and . | Step one frame back or forward |
| L | Set loop start, set end, then clear |
| R, A, Z | Rotate, change aspect, fit or fill |
| S | Save a decoded frame to Pictures\Screenshots |
| C, V | Cycle subtitles and audio tracks |
| G, H | Move subtitles earlier or later by 100 ms |
| F, I | Full screen, small player on top |
| Shift+I, D | Cycle small-player sizes, move to the next corner |

Media looks for matching `.srt`, `.vtt` and `.ass` files beside the video. ASS dialogue uses the player's own styling. You can also load several files at once. Subtitle appearance and timing, picture adjustments and sound settings apply across files. Track choice, framing and A–B repeat last for this playback. Windows provides decoding and deinterlacing. The Info tab lists chapters from Matroska and MP4 Nero chapter lists.

When an assistant is enabled, Translate sends the selected subtitle text in batches and your chosen language. Review and edit the result before Save creates a new SRT beside the video. Cancel stops further batches.

**Music** starts with your Music folder. Use Folders to add or remove locations from the index. Search by title, artist, album, year or genre. Choose an album or artist to see the tracks. The arrows and plus on each song play it next or add it to the end. Save the queue as a new `.m3u8` in a music folder and refresh to see it in Playlists.

Media reads matching `.lrc` files and lyric tags. Choose a timed line to jump to it. Sound includes the sleep timer, optional visualizer and crossfade. Media prepares the next song before the end when Windows allows it. A tagged ReplayGain track adjustment applies automatically.

With an assistant enabled, **Make playlist** sends your description and tag details (title, artist, album, year and genre). The result opens as an unsaved queue. Rearrange or remove songs before saving.

## Task Manager

The pages are in a rail at the left: icons only, or with their names after **Ctrl+B**. **Ctrl+M**, or `glaze-tasks --small`, leaves only small graphs. Pin the window to keep it on top.

- **End task** asks an app to close so it can save. A title that suggests unsaved work gets an extra warning. **Force quit** and ending a background process require confirmation. Critical Windows processes, other accounts and Glaze's desktop are protected.
- **Processes** groups apps. Expand a group or press **Ctrl+T** for the parent tree. Choose columns with the controls button. **Details** shows individual processes and their command lines. **Users** adds up each account's processes.
- Type to search or press **Ctrl+F**. In Processes or Details, enter `:8080` to find local TCP listeners or paste a local file path and press Enter to check open files. Choose a folder with at most 512 entries to check the files directly inside it. Repeat with Enter for a fresh snapshot.
- Right-click for **What is this?**, file location, properties, restart, efficiency, priority, processor affinity and diagnostic dumps. **Never make it wait** keeps a program at full speed while the app in front is busy ([Foreground first](system.md#foreground-first)). Names are hints. The embedded signature check uses local information. With the assistant enabled, **Ask** shares only the program name, publisher and folder with the account name removed. Dumps can contain private information. Use **Continue** to resume a frozen process.
- **Performance** (`glaze-tasks --performance`) lists the processor, memory, each disk, network adapter and graphics card with a small graph, and shows the chosen one large with facts about the part itself: its name, speeds, cores, memory slots and drive type where Windows tells them without an administrator. The graphs begin when you signed in, not when you open Task Manager: Glaze keeps the last hour in steps of five seconds and the last day by the minute, and **All** shows everything there is. Point at a graph to inspect a sample, click to pin, step with Left and Right and return to live readings with Escape. Select a top process for details. Disk and network rankings use total process I/O across files, pipes and network traffic. Hardware readings depend on the driver. A fan reading in rpm is the reported speed. On supported NVIDIA cards, a percentage shows the driver’s target speed.
- **Startup apps** lists Run entries, Startup folders and scheduled tasks triggered at boot or sign-in. Dates appear where available. Current memory is a guide to the cost of keeping an app open. Changing a scheduled task affects all of its triggers.
- **App history** adds up the processor time and disk use of each app since you opened Task Manager, with the most memory it held.
- **What's slow** names what is in the way now: windows that don't answer, a busy processor or disk, memory that is nearly full. It also shows how long the last starts of Windows took.
  **Memory of Windows and its drivers** shows what no program's row does, and names the leaks behind it: a version of AMD's display driver that keeps something of every program that starts, programs that have ended but are still held by another, or a driver with more than 2 GB. If no screen uses the leaking display adapter, it can be turned off there, and on again.
- **Services** shows dependencies and the host process. Right-click to change start type after confirmation, start, stop or restart. Windows may ask for permission.

Ctrl+1 through Ctrl+9 open the pages in the rail's order: Processes, Performance, App history, Startup apps, Users, Details, Services, Glaze and What's slow. Ctrl+P pauses, F5 refreshes, Ctrl+N runs a program, Ctrl+C copies details and Delete ends the selected task. Sampling runs once a second while visible.

What Glaze records in between are numbers for the processor, memory, disks, network and graphics cards. They stay in memory, are never written to disk and end with your session. Programs aren't in it, so a graph names the busiest ones only for the time Task Manager was open. A laptop's second graphics card isn't asked, because that could keep it awake. [What it costs](performance.md#the-record-behind-task-managers-graphs).

### What Glaze uses

1. On the **Glaze** page, choose **Measure 10 s** with a steady workload. The measurement counts Task Manager itself. Memory is what each process has for itself, without shared pages, and committed memory includes what's paged out. The service measurement counts each readable shared host once, and can't attribute cost to one service inside it.
2. Change one thing, then measure again to see the difference in committed memory and CPU. Repeat before drawing conclusions.
3. **Review efficiency** proposes a 24 FPS cap, pauses on battery, during games and in full screen, and the efficient power mode. Undo it there, or through the [CLI history](agent-control.md), as long as the values still match.
4. **Reduce indexing** reviews one folder and up to 2,048 files directly in it, then sets the Windows [not-content-indexed attribute](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileattributesw) on them. Their contents may disappear from Windows Search, so use it for generated files. Subfolders, existing exclusions, links and system files are skipped, and the service itself is left alone.
5. **Restore indexing** reads the journal in `%LOCALAPPDATA%\glaze\performance\indexing.json` and restores only files that are still the same ones in the same place. Restore before you move the folder or uninstall. After a failed write the journal stays for another try.

In Studio, **After 1 minute idle** adds a lower wallpaper frame rate while nobody is using the PC. The Glaze file index waits when Windows has less than 384 MiB of memory left to commit, and resumes above 640 MiB. Measurements under Glaze don't compare it to Windows without it.

## Settings

The pages do the everyday jobs of Windows Settings and of the old control panels. Ctrl+F finds a setting by its name or by the word Windows has for it. Win+I opens it once you turn that on under [In place of Windows](#in-place-of-windows).

- A change applies at once, and is written the way Windows' own switch writes it, so both always agree.
- **Display** changes are tried first. Without **Keep it** within 15 seconds, the old layout comes back.
- Glaze has no administrator rights of its own. The few changes that need them (the PC's name, the clock, updates, camera and microphone access for the whole PC) ask through Windows' own prompt, one change at a time.
- A row with an arrow out of its box opens the page of Windows that alone can do it, such as activation.
- **Windows' own apps**, under Apps, lists what came with the PC, what each app takes on the disk, in memory and in processor time, and which start by themselves. Turn off or remove one there, and get it back from the same page. Parts Windows needs aren't listed. [How it works](../crates/settings/WINDOWS-APPS.md).
- `glaze-settings display` opens a page, by our name or by the one after `ms-settings:`.

## Notes

Notes is for whatever is written down: your own notes, text and code to edit, and documents, books, tables and PDFs to read. Open files in tabs, drop them in, or start with `glaze-notes <file>`.

**Your notes** are plain Markdown files in **Documents → Notes**, so they are yours in any app. **More → Notes folder…** chooses another folder, such as an Obsidian vault.

- A note saves itself and takes its name from its first line. Delete one and it goes to the Recycle Bin.
- The sidebar searches every note as you type. Pin the ones you use, or choose a `#tag`. **Ctrl+N** starts a note, **Ctrl+D** opens today's, and **Ctrl+Shift+F** goes to the search.
- Headings, bold, lists and links take shape as you type them, and the text stays exactly what you wrote. Enter goes on with a list, and Tab moves an item in. Click a box to tick it.
- `[[Another note]]` links to a note. Ctrl+click follows a link, and a note you read shows which others link to it.
- Paste from a web page and its formatting comes along as Markdown. **Ctrl+Shift+V** pastes only the words. A picture you paste or drop is kept beside the note.
- **Ctrl+E** turns between writing and reading. Typing in a page you read goes on where you clicked. Arabic and Hebrew paragraphs start from the right.
- Misspelt words get a dotted line, in every language Windows has a dictionary for on your PC. Right-click one for better words, or to add it to your dictionary. **More → Check spelling** turns this off.

**Reading.** Nothing in a document is run, and nothing is fetched from the internet.

| Opens | What you get |
| --- | --- |
| PDF | Pages with zoom, dark pages, and passwords. Search and copy work on scans too, because Windows reads the words off the page on your PC |
| Word, PowerPoint, OpenDocument, rich text, e-books and saved web pages | One clean page with its contents down the side. **Keep as a note** makes it yours to edit |
| CSV and Excel | A table: click a heading to sort, type to filter, drag to choose cells and copy them. The status bar adds up what you chose |
| Text and code | An editor with File, Edit and View menus, colours for common languages, line numbers, go to line, and find and replace with regular expressions. Large logs open a part at a time |

**Printing.** **Ctrl+P** prints anything you can open, and **More → Save as PDF…** turns it into a PDF whose text can still be selected and searched. Headings stay with what follows them, and a table that goes on to the next page repeats its first row.

Text you never saved is kept when you close the window. Notes reads UTF-8, UTF-16 and the older Windows encodings, and saves in the one it found.

Windows can't open PDFs locked with the newest kind of password; Notes says so when it meets one.

## Calculator

Type a sum or use the keys. Decimal sums stay exact, so 0.1 + 0.2 gives 0.3. Use your Windows number format or Arabic digits. Enter saves an answer to History. Click an entry to reuse it. The pin keeps the window above other apps. Programmer shows all four bases together. Click any bit to flip it.

Choose **Sheet** (Alt+7) to calculate a line at a time. Try `rent = 1200`, then `rent * 12`, `20% off 80`, `5 ft 11 in in cm`, `3 h 20 min + 45 min` or `2 weeks from today`. Enter adds a line. Click an answer to copy it. Use `above` for the last number. `sum` and `average` use the plain numbers since a blank line or a `#` heading, excluding earlier totals. Write notes after `//`. Each sheet is saved in Glaze’s sheets folder. The arrows switch sheets and Sheet reopens the last one. Money conversions such as `$40 in EUR` use cached exchange rates or fetch them from Exchange Rate API.

Choose **Graph** (Alt+8) for up to four equations. Try `y = x^2 - 3` and `a*sin(b*x)`. Sliders change the letters. Drag or use the arrow keys to move. Scroll to zoom around the pointer. Point at a curve to read it, or use the arrows below the graph to step through marked points. Click a coordinate to copy it. Markers estimate zeros, crossings and turning points in view. Zoom in to separate nearby points.

Agents can use `calculate` with a sum, multiple sheet lines, or equations beginning with `y =`. Graph answers cover −10 to 10 on both axes with sliders set to one.

## Clock

Type `alarm 7:30` or `stopwatch` in the launcher; `timer 10 tea` counts down on the bar where its live pill or timer is shown, and in Clock otherwise. In Clock, **Alt+1** through **Alt+4** switch pages.

- **Alarms** uses local 24-hour time. Press **Ctrl+N** to choose a time, name, sound and snooze length. Leave the days clear for a single alarm. On a daylight saving change, a missing time is skipped and a repeated hour rings only once.
- **Timers** accepts `10m`, `1:30:00` and `tea 4 min`. Start as many as you need. **Focus** alternates 25 minutes of work with a 5-minute break. Every fourth break lasts 15 minutes. Pause or delete the timer to stop the rounds.
- **Stopwatch** keeps time across window closes. **Space** starts or pauses it, **L** records a lap and **Ctrl+C** copies the times. Pin the stopwatch or a timer above other windows. **Esc** returns to the full window.
- **World clock** lists cities and time zones from Windows. Move the slider in 15-minute steps to compare local times, then choose **Now**.

Closing Clock leaves no background app. Windows Task Scheduler can wake the PC for a reminder while you're signed in, subject to your power settings. Choose **Stop** or **Snooze** on the card. Sound stops after a minute. Clock shows missed reminders the next time you open it. Removing Glaze removes its scheduled reminders.

## System Tools

- **Registry** browses, searches, edits, exports and imports, and reviews an import before it is written.
- **Events** groups what went wrong lately and filters the logs by words, level and time.
- **Devices** lists hardware by kind with its driver, and turns one off or on.
- **Disks** shows partitions and formats, resizes or changes a letter. It checks again that the disk is the same one just before it writes, leaves the partitions Windows starts from alone, and asks you to type the name of what will be erased.
- **Variables** separates your settings from the PC’s. Select Path to reorder folders. Clean up shows missing and repeated folders before removing them from the list. Windows tells running programs about changes. Some programs need to reopen.
- **Hosts** maps names to addresses. Switch entries on or off, or edit a name and address. A dated copy stays beside the hosts file before each change.
- **Scheduled tasks** shows what runs, when it runs and how the last run ended. You can run or stop a task, or switch its schedule off.
- **Connections** shows programs, addresses and listening ports. The list updates every five seconds while open. Choose Look up name to request a name for a remote address.
- **Start-up** shows recent Windows start times and reported delays. If Windows blocks access to full timings, the chart shows how long it took for event logging to start when those records are available. Switches control programs registered in the user and PC Run keys. Some delays have no matching switch.
- **Fonts** previews your sentence in installed families. Drop a TrueType or OpenType file to install it for your account. You can remove personal fonts. Windows fonts stay in place.

Use Ctrl+1 through Ctrl+0 to choose a page in order, Ctrl+F to search, arrows to select a row and F5 to refresh. Review each change before applying it. Changes that need administrator access use Windows’ own prompt.

Agents can read these six pages with `system_list` and request a single change with `system_change`. The page names are `variables`, `hosts`, `scheduled`, `connections`, `startup` and `fonts`. Changes ask for confirmation.

## In place of Windows

**Studio → Settings → Apps → In place of Windows** makes Glaze's apps open where Windows would open its own. A new installation starts with all of it on except **Open and save windows**. One switch turns all of it on or off, or choose:

| Switch | What it takes over |
| --- | --- |
| Folders | Folders and Win+E |
| Open and save windows | [Choose files, folders and save locations in Files](files.md#open-and-save-windows) |
| Settings | Win+I |
| Task Manager | Ctrl+Shift+Esc |
| Search, Run, clipboard history and emoji | Win+S, Win+Q, Win+R, Win+V and Win+. |
| Window switcher | [Alt+Tab](bars.md#window-switcher): type to find a window; Alt and the key above Tab for one app's windows. Without Explorer Win+Tab too |
| Volume and language keys | Small panels over the dock, for Win+Space too, instead of Windows' own |
| Screenshots | Print Screen and Win+Shift+S |
| Calculator | The keyboard's calculator key |
| Clock | Offers Clock for `ms-clock:` links in Windows default apps |
| Text and documents, Pictures, Music and video | What you open in Files, the launcher and the dock opens in Notes, Photos and Media, unless a program you installed opens that type. Other programs ask Windows, and it lets only you change a default it already has: **Choose…** opens its page. Scripts (`.bat`, `.cmd`, `.reg`) keep running |

Turning a switch off gives it back to Windows, and so does removing Glaze. Buttons inside Glaze always open Glaze's own apps.

## Moving windows

**Studio → Settings → Desktop → Moving windows** has two switches and a choice, all off at first. Without them these keys do what they do in Windows.

- **Win and the mouse.** Hold Win and drag a window from anywhere inside it, no title bar needed. The right button changes its size from the nearest side or corner. At a screen's edge a frame shows where the window lands: sides, corners, and the whole screen at the top.
- **Win and the arrows.** A frame shows where the window goes. The same arrow again goes from a half to a third to two thirds, and up or down makes a corner of it. Letting go of Win puts the window there. Add Shift for the screen next to this one. Escape leaves the window where it was.
- **Zones.** Choose one of eight arrangements, or keep your own in `arrange.zones` of `config.json`, each as left, top, width and height between 0 and 1. Hold Shift while dragging, by the title bar or with Win, and the window drops into the zone under the pointer.
- **Room between windows** leaves up to 32 px around windows placed this way.

A window that can't be as small as its place gets the size it needs and stays on the screen. **Put windows back** in the launcher takes back the last move. Full-screen apps and games keep their keys and mouse: Glaze listens to the mouse only while Win is held.

### Windows that arrange themselves

At the top of the same page. **Share the screen** puts all windows side by side, and each new one makes the others smaller. **In a row** keeps their size in a row that goes on beside the screen, and the screen follows the window you use. **Off** puts every window back where it was.

| Keys | |
|---|---|
| Win+W | All windows and workspaces from above. Click one to go there, drag a window to another place or workspace, scroll through the workspaces. The keys below work without Win there, and Escape goes back |
| Win and an arrow | The window on that side |
| Win+Shift and an arrow | Moves the window there |
| Win+Page Up, Win+Page Down | The workspace above or below; with Shift the window comes along |
| Win+Z, Win+Shift+Z | Another width, another height |
| Win+F, Win+Shift+F | Full width, and maximized |
| Win+Y | Lets the window float over the others, or takes it back |
| Win+T | Shows windows that are above one another as tabs |

Dragging works too: by the title bar to another place, or by a side to another size. To leave a program out, right-click it in the dock and switch off **Arrange its windows**. Dialogs float, and games pause all of it. [More about it](tiling.md).

## Your background

New installs leave your wallpaper as it is. **Glaze wallpaper** under **Wallpapers** or **Settings → General** in Studio switches the engine on and off, and applying a wallpaper switches it on. Off stops its process and keeps your choice, with bars and widgets still running. Widgets that use the wallpaper's glass draw their own surface meanwhile.

## Desktop Preview

**Start session** opens a second Windows desktop. Glaze shows open windows and your most-used apps together. Explorer stays on your normal desktop and sign-in stays the same. Both desktops use your account and share access to your files.

- **Ctrl+Alt+End** or **Return to Windows** goes back. **Resume session** returns to your apps. **Ctrl+Alt+Home** brings Glaze forward.
- Type or press **Ctrl+K** to search apps, window titles, indexed files and actions. Try “refresh” or “return”. When the file index is offline, the other matches still work.
- Use arrows, Page Up and Page Down to choose, then Enter to open. Open a group to see its windows. Esc leaves the group or clears search. **F5** refreshes.
- With Glaze in front, hold **Ctrl** and press **Tab** to cycle windows. Add Shift for reverse. Release Ctrl to switch, or use **F6** and Enter. Windows keeps Alt+Tab.
- Hover and choose the close button, or press **Ctrl+W** on a selected window. Apps can still ask you to save. Close the session's apps before returning and choosing **End session**.
- App order uses successful launches in Desktop Preview. It remembers up to 60 apps on this PC.

The switch happens only after the other desktop has drawn, registered both shortcuts and answered a separate watchdog process. The watchdog returns you to Windows if the session stops answering, and the first window does if the session's process exits. A lock screen, both failing at once, or Windows refusing the switch can still prevent the return, so save your work first.

Some apps open their existing window on your normal desktop instead. There is no notification area, no virtual desktops and not every system shortcut.

## For developers

`crates/{photos,capture,media,tasks,settings,notes,calculator,clock,tools,session}` are the apps, and `crates/app` is their shared frame. Every app can draw itself without a window:

```powershell
glaze-tasks.exe --fixture --snap out.png --tree out.json --size 1120x740 --dark --scale 1.5
```

`--script <json>` adds clicks and typing. The fixtures use made-up data and never touch the system. The window flags are described at the top of `crates/app/src/lib.rs`, and each app's fixtures at the top of its `main.rs` or `app.rs`.

The launcher took its stable search surface from the [Tinycast demo](https://tinycast.dev/) ([dimensions](https://github.com/abue-ammar/tinycast/blob/378d70142bfd6e84c3dac3cef09c3e4d57ff5d1a/Tinycast/DesignSystem/Theme.swift#L71), [hover behavior](https://github.com/abue-ammar/tinycast/blob/378d70142bfd6e84c3dac3cef09c3e4d57ff5d1a/Tinycast/Palette/HoverArming.swift#L3)) and its type labels from the [Raycast demos](https://www.raycast.com/windows).
