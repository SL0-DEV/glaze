# Windows’ own apps

Settings → Windows’ own apps, or `glaze-settings.exe windows-apps`. The second tab also opens with
`--replaced`. F5 refreshes the snapshot. Nothing samples in the background.

## What it costs

A fresh Windows 11 (build 26200, 8 GB of memory, no graphics card), four minutes after signing in, with
nothing opened. Private memory, the median of three sign-ins:

| What starts by itself | Private memory |
|---|---:|
| Web pages inside Search and Widgets (WebView2) | 307 MB |
| Microsoft Edge | 197 MB |
| Start | 53 MB |
| Explorer: taskbar and desktop | 44 MB |
| Search | 39 MB |
| OneDrive | 27 MB |
| Widgets | 12 MB |

They grow with use: on a PC that ran for a week Explorer held 990 MB and Start 610 MB.

The page groups the current session's `Get-Process` entries by executable, using
`PrivateMemorySize64` and `CPU`. Settings also matches package families, folding the proxy into
Phone Link. See [PrivateUsage](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex)
and [GetProcessTimes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes).
The rows of Search and Widgets also count the WebView2 processes they started, when every parent in
the same session is still present and older than its child. Shared Windows hosts are left out. Foreground work counts.
Search features, tips, background permissions and Edge modes have no independent counters.
Some apps appear in more than one list. What turning them off saves is in
[no-explorer.md](../../docs/no-explorer.md#what-you-gain).

### Windows' services

Since 2017 Windows gives nearly every service its own `svchost.exe` on PCs with more than 3.5 GB of
memory. *Run Windows' services together* brings the shared processes back for the whole PC, after a
restart. On the test PC without Explorer, four minutes after signing in, one run each:

| | Processes | In use | Committed |
|---|---:|---:|---:|
| Apart, as Windows comes | 130 | 1,824 MB | 1,565 MB |
| Together | 99 | 1,728 MB | 1,467 MB |

Microsoft [split them](https://learn.microsoft.com/en-us/windows/application-management/svchost-service-refactoring)
for reliability, security and simpler support, and names the higher memory use as its price. So this is a
choice of its own, not one of the safe choices. It sets `SvcHostSplitThresholdInKB` under
`HKLM\SYSTEM\CurrentControlSet\Control`, which that page doesn't name; off writes the 3.5 GB Windows comes
with. Removing Glaze leaves it as it is.

### Size of the app files

| App | Files, MiB |
|---|---:|
| Calculator | 18.4 |
| Notepad | 17.7 |
| Photos | 527.0 |
| Media Player | 36.4 |
| Clock | 24.5 |
| Snipping Tool | 584.6 |
| Weather | 29.4 |
| Solitaire | 75.8 |
| Feedback Hub | 80.9 |
| Get Help | 272.2 |
| Quick Assist | 4.1 |

## What the switches control

All direct settings are values under HKCU that this account may write. On permits the existing
Windows or app preference. Off stops the named action. Turning it back on replays the original,
including absence. A task controlled by policy or an already-disabled item stays alone.

| Control | Location under HKCU | Evidence and scope |
|---|---|---|
| Phone Link at sign-in | `Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData\Microsoft.YourPhone_8wekyb3d8bbwe\YourPhone.Start\State` | Registered [startup task](https://support.microsoft.com/en-us/windows/experience/startup-boot/configure-startup-applications-in-windows). Only [Enabled (2) to DisabledByUser (1)](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptaskstate). |
| Mobile devices at sign-in | Same root, `MicrosoftWindows.CrossDevice_cw5n1h2txyewy\CrossDevice.Start\State` | Same state transition. Affects the cross-device startup task only. |
| Edge at sign-in | `Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run`, Edge's own `MicrosoftEdgeAutoLaunch_…` | The same state [Windows' list of startup apps](https://support.microsoft.com/en-us/windows/experience/startup-boot/configure-startup-applications-in-windows) shows and changes: an odd first byte is off. Edge registers `msedge.exe --no-startup-window --win-session-start` in `Run` for startup boost and background apps. |
| Start suggestions | `Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\Start_IrisRecommendations` = 0 | [Start recommendations](https://learn.microsoft.com/en-us/windows/apps/develop/settings/settings-windows-11#personalization---start---recommendations). Stops suggested apps and tips. |
| Game Bar controller button | `Software\Microsoft\GameBar\UseNexusForGameBarEnabled` = 0 | [Controller activation](https://learn.microsoft.com/en-us/windows/apps/develop/settings/settings-windows-11#gaming-game-bar-game-mode-gaming-shortcuts). Win+G still works. |

Edge's policies (`Software\Policies\Microsoft\Edge`) would switch more, but only an administrator may
write them, uninstalling could not take them back without asking again, and Edge then calls itself
managed by an organization. Startup boost, background apps and preloading therefore stay in Edge's
own settings. The page says where, because Edge opens none of its pages for another program.

The startup task names and package families above were read from both installed Appx manifests.
Both declare enabled startup tasks. Both persisted user choices in SystemAppData read State 1 and
had LastDisabledTime. This registry backing is observed on this build, not a public API. No task is
created when the value is missing. Both apps had processes despite disabled startup tasks.
Windows and other apps can start them for additional reasons.

**Use the safe choices** previews only Edge at sign-in and Start recommendations, skipping
unavailable choices. It never removes packages, changes the shell or stops processes.

Windows owns [per-app background permissions](https://support.microsoft.com/en-us/windows/experience/performance-optimization/manage-background-activity-for-apps-in-windows).
The page opens [the specific app's advanced options](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-settings)
with `appsfeatures-app?<family>`. Windows decides whether to offer Never. The [deny list](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-privacy#letappsruninbackground_forcedenytheseapps)
and [Search policies](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-search)
are device-wide. [Search highlights](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-search#allowsearchhighlights)
and [web results](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-search#donotusewebresults)
stay in Windows. The Search link opens the user controls Windows offers on this device.
[DisableSearchBoxSuggestions](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-admx-windowsexplorer#disablesearchboxsuggestions)
documents File Explorer history only. Hiding the [Widgets button](https://learn.microsoft.com/en-us/windows/apps/develop/settings/settings-windows-11#personalization---taskbar---widgets-button)
does not promise to stop the board. Local Search.admx and NewsAndInterests.admx also put web results, highlights
and the Widgets board under Machine. No verified per-user write was identified for those, the
current [Copilot app](https://learn.microsoft.com/en-us/windows/client-management/manage-windows-copilot),
Snipping Tool preloading, Game Bar as a whole, general tip notifications or OneDrive's signed-out
state. The page links to the relevant Windows or Studio controls where available.
Windows Settings destinations are `mobile-devices`, `startupapps`, `search-permissions`,
`gaming-gamedvr`, `notifications` and `defaultapps`. Choices made in Windows itself are outside
Glaze's journal. Start and Search use the existing explicit [sign-in option](../../docs/no-explorer.md)
in Studio. No service, process or policy for the whole PC is changed.

## Removal and recovery

Only exact package families in [packages.rs](src/pages/windows_apps/packages.rs) qualify. Check
the Store signature, main package type, full name and current running state again before calling
[RemovePackageAsync](https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.removepackageasync).
Windows handles the dependencies. A running app must be closed by its owner. Notepad also needs a
different existing executable for .txt via [AssocQueryStringW](https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-assocquerystringw).
Offer Glaze Notes in Studio and choose it in Default apps. Glaze never writes UserChoice.

App sizes sum installed files under the main package, excluding junctions, resources in other
packages and user data. File sharing and compression affect the actual space recovered.
Removing an app can erase its private data. [PreserveApplicationData](https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.removaloptions)
only works for development deployments. Get it back attempts [registration by family](https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager)
when Glaze removed the app. If Windows discarded the payload, use the [Store product page by family](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-store-app).
No silent download or account-wide provisioning.

Each independent journal lives under `%LOCALAPPDATA%\glaze\windows-apps`. An exclusive file
serializes writes. Packages use a virtual Store with the old full name and a removed sentinel.
On restore a later reinstall wins. A missing payload keeps its journal and reports failure until
the person reinstalls the app. Run `glaze_tweaks::windows_apps::restore` before removing file
associations or the Settings binary. It uses headless `glaze-settings --restore-windows-apps`
only for pending packages. Do not replay on ordinary quit or startup. If Windows cannot register a removed app again,
the uninstaller logs a warning and continues. Reinstall the app from the Store.

## Comparison and tools

Compared the local WinRust README row and Settings picture. No source or wording was reused.
Glaze already supports screen layout, night light, volume mixing, output selection, power,
storage, Wi-Fi, proxy, Bluetooth, installed apps and updates. This pass adds install dates,
[adapter byte counts](https://learn.microsoft.com/en-us/windows/win32/api/netioapi/ns-netioapi-mib_if_row2),
[Bluetooth file transfer](https://learn.microsoft.com/en-us/windows-hardware/drivers/bluetooth/bluetooth-user-interface)
and [hotspot credentials and cleanup review](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-settings).
Glaze hands enterprise Wi-Fi setup and cleanup to Windows. Wallpaper, themes and shortcuts
belong to Studio.

### Network, sound and security

Network lists [Windows VPN profiles](https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rasenumentriesw)
and matches [active connections](https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rasenumconnectionsw)
by entry GUID. [Windows dials](https://learn.microsoft.com/en-us/windows/win32/api/rasdlg/nf-rasdlg-rasdialdlgw)
and handles sign-in. Glaze never asks for a VPN password. Windows also owns adding and editing
profiles. Disconnect uses [RasHangUp](https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rashangupw).

Sound lists per-app output and microphone preferences for running audio sessions. Default
clears the preference. An app can choose a device itself. This uses the undocumented Windows
11 audio policy interface identified by [EarTrumpet](https://github.com/File-New-Project/EarTrumpet/tree/0e647c0fd44654bbff47973d7a4c51f9a1b53bac).
On unrecognized builds or where the interface cannot be read, the controls stay hidden.

Security is read-only. [Security Center](https://learn.microsoft.com/en-us/windows/win32/api/wscapi/nf-wscapi-wscgetsecurityproviderhealth)
reports antivirus, firewall and automatic update settings. This does not scan for missing updates.
[BitLocker protection](https://learn.microsoft.com/en-us/windows/win32/secprov/win32-encryptablevolume)
is for the Windows drive. Off can include suspended protection. The
[Secure Boot state](https://learn.microsoft.com/en-us/windows-hardware/test/hlk/testref/b0ea1e01-f036-4a87-9b8d-bae338e56086)
is read without changing firmware. Missing or inaccessible data appears as Unknown.

Use `windows_settings` with an explicit `query` of `security`, `vpn` or `audio routes`.
With the returned id, `windows_setting_change` takes a boolean for VPN (always asks before
changing connectivity), or a device id or `Default` for sound.

Settings answers `windows_apps` and `windows_network_usage` without arguments.
`windows_app_change` accepts action `safe`, `stop` or `undo` with a choice id for the latter two,
or `remove` or `get_back` with an exact family as id. Removal always asks the person, including
trusted callers. No agent-supplied executable, package path or registry name is accepted.
