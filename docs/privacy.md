# Glaze reports

Sharing starts off. Without a built-in project key, Glaze does not ask, collect, store or send reports. A dismissal postpones the question for 30 days. Share turns on both choices. In Studio's Privacy settings you can change usage and error reporting independently.

Glaze sends batches to PostHog over HTTPS. Every item has an `event` name in snake case and `properties` with the fields below plus `distinct_id` (random per installation after consent), `app_version`, `build` (when the program was linked), `windows_build`, `$geoip_disable` (true) and `$process_person_profile` (false). The batch also contains the project's `api_key`. As with any HTTP request the receiver can see the network address. Glaze requests neither geographic enrichment nor a person profile.

| Event | Fields | Choice and meaning |
| --- | --- | --- |
| Install | upgrade | Usage. First shared version or a change from a previously shared version. |
| Heartbeat | features, widget_count, plugin_count | Usage. Once per UTC day on activity, with enabled feature categories and counts. |
| AppOpened | app | Usage. Files, Photos, Capture, Media, Tasks, Settings, Notes, Calculator, System Tools or Studio. |
| FeatureUsed | feature | Usage. A Glaze feature category, at most once a run. |
| Displays | display_count, displays, primary_index, gpu_vendor, gpu_model, moved_widgets, healed_widgets | Usage. Startup and display changes, including layout recovery counts. |
| Panic | process, message, location, thread, frames | Errors. Glaze process, filtered diagnostic words, Glaze source file and line, known worker name and the places in the code that led there. |
| Crashed | process, code, stack, seen_by | Errors. A Glaze program ended by an exception: its number, the places in the code that led there, and whether Glaze or Windows noticed. |
| Froze | process, milliseconds, over, stack, seen_by | Errors. A Glaze program didn't answer for three seconds or more: how long, whether it went on, what it was doing, and whether Glaze or Windows noticed. |
| Problem | process, error, source, code | Errors. An error or a warning in the local log: the Glaze source file and line that wrote it and the Windows error number, without the text. |
| ChildRestarted | process, code | Errors. Supervised Glaze component restarted, with its exit code. |
| SurfaceFailed | surface, hresult | Errors. Glass, widget, bar or wallpaper and Windows result code. |
| DeviceLost | hresult | Errors. Wallpaper graphics device failure code. |
| PluginTrapped | plugin | Errors. Bundled plugin ID or third-party. |
| ConfigRejected | file, key_class | Errors. Settings category and kind of key, without the value. |
| WidgetHealth | hide_show_count, surface_recreation_count, z_order_fight_count, glass_flip_count, display_rebuild_count, window_seconds, display_count, cause | Errors. Counts of blinks, recreation, stacking problems, glass changes and display rebuilds over a window of time and the suspected cause. |

Each display contains `width`, `height`, `x`, `y` in desktop pixels, `scale_percent`, `refresh_millihz` (from the Windows integer Hz mode), `orientation` and `hdr`. The primary index is zero-based. The graphics model is the primary adapter's numeric device type, never a serial number. Unknown readings may be null. Panic locations contain `file` (relative Glaze source or external) and `line`. A place in the code is the name of a Glaze or Windows program file and an offset in it, like `glaze_apps+0x12ab34`; code of graphics drivers is only `driver` and any other program's only `other`. Feature categories are bars, widgets, wallpaper, Files, Photos, Capture, Media, Tasks, plugins, desktop menu, booby mode, launcher, assistant, agents, themes, wallpapers chosen, added and made, Workshop, rotation, widgets added, edit mode, file search and operations, storage map, screen recording, color picker and Glaze in place of Windows' programs.

Reports exclude personal filenames and paths, account and computer names, network names, titles, other running apps, calendar and notification content, Discord, Steam and T3 content, wallpaper contents, keyboard input and the clipboard. Quotes and unknown words are removed from diagnostic text. Local application logs are separate and are never uploaded.

With or without consent, Glaze asks GitHub for new releases, and for the files of a wallpaper you use for the first time. Those are plain downloads: nothing about you or the PC goes with them.

[Dictation](dictation.md) writes and tidies on the PC what you say. The sound and the words go nowhere, are never saved, and never reach a log or a report. Its files are downloaded once, after you press Download, from GitHub, the Python package index and Hugging Face; as with any website, these see your network address.

[Words in pictures](reading.md) are read on the PC, and neither the picture nor the words leave it. The reader's files come once from Hugging Face, when words in a picture are first wanted; **Settings → Capture → Read words in pictures better** turns that off.

Studio's **Discover** page asks only while it is open. It sends the words you search for to Wikimedia Commons, or to Wallhaven when you choose that source, loads their preview pictures, and downloads the one you pick. The request names the program and its version. As with any website, the site sees your network address. "Workshop" opens Steam's own page in your browser. An agent's `wallpapers_online` search does the same.

The Windows entries come from the Application log on the PC, and only those about programs in Glaze's own folder since sharing was turned on. Core waits two minutes after startup, normally sends at most every 30 minutes, expedites crashes, backs off after failures and defers while a fullscreen app is foreground. There is no idle upload timer. The local queue and up to 20 recent delivered items share a 256 KiB limit under `%LOCALAPPDATA%\glaze\telemetry`. Old history is discarded first, then the oldest queued items. Turning off a category removes its records. Turning off both or using Delete my data removes the local reports and ID. Deletion cannot recall reports already transmitted. If sharing stays enabled the next report creates a new ID.

Reports never include anything you ask the optional [assistant](assistant.md), which has its own page on what it sends and to whom.
