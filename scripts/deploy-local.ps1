# Updates the per-user install (or the checkout's target\release) and restarts Glaze,
# with Glaze down only for the copy (build first, elsewhere):
#   $env:CARGO_TARGET_DIR = "C:\glaze-targets\main"; cargo build --release --workspace
#   powershell -NoProfile -File scripts/deploy-local.ps1 [-From C:\glaze-targets\main\release]
# -Only glaze-wallpaper[,glaze-shell] swaps just those programs (scripts/live.ps1 after a
# one-crate change): the rest of $From may be older than the sources, so it is neither checked
# nor copied, and the plugin bundle and package identity stay as the last full deploy left them.
param([string]$From = "C:\glaze-targets\main\release", [string[]]$Only, [switch]$ValidateOnly)
$ErrorActionPreference = "Stop"
$repo = Split-Path $PSScriptRoot -Parent
$lock = (Join-Path $env:LOCALAPPDATA "Temp\glaze-tools\desktop.lock")
. "$PSScriptRoot\release\local-update.ps1"
$installed = Get-GlazeInstallDirectory
$destination = if ($installed) { $installed } else { Join-Path $repo 'target\release' }
Write-Host "Deploying to $destination"
$names = "glaze-core", "glaze-guard", "glaze-ctl", "glaze-compat", "glaze-wallpaper", "glaze-shell", "glaze-studio"
if ($Only -contains 'glaze-core' -and $Only -notcontains 'glaze-guard') {
  $Only += 'glaze-guard'
}
$optional = "glaze-board", "glaze-files", "glaze-index", "glaze-plugins", "glaze-native-host", "glaze-styler", "weather", "rss"
# `powershell -File` passes "a,b" as one string.
$Only = @($Only | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
function Test-Selected([string]$Name) { -not $Only -or $Only -contains $Name }
function Start-DesktopCore {
  # Deploy is often run from an elevated terminal; the desktop must stay at medium integrity.
  $principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
  if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Start-Process -FilePath 'runas.exe' -ArgumentList '/trustlevel:0x20000', "`"$destination\glaze-core.exe`"" -WorkingDirectory $destination -WindowStyle Hidden
  } else {
    Start-Process -FilePath "$destination\glaze-core.exe" -WorkingDirectory $destination -WindowStyle Hidden
  }
}
# Validate and sign before stopping a working desktop. No Rust build is started by deployment.
function Assert-FreshBinary([string]$Name) {
  $binary = Get-Item -LiteralPath "$From\$Name.exe"
  $unitName = $Name.Replace('-', '_')
  # Cargo can relink an older cached unit over release\*.exe without compiling anything.
  # Ignore examples and test harnesses: only compare the package's actual binary units.
  $units = @(Get-ChildItem -Path "$From\build\$Name\*\out\$unitName.exe" -File -ErrorAction SilentlyContinue)
  $newest = $units | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
  if ($newest -and $newest.LastWriteTimeUtc -gt $binary.LastWriteTimeUtc -and
      (Get-FileHash -LiteralPath $newest.FullName).Hash -ne (Get-FileHash -LiteralPath $binary.FullName).Hash) {
    throw "Stale build: $($binary.FullName) predates $($newest.FullName). Rebuild $Name before deploying."
  }
  $depInfo = "$From\$Name.d"
  if (-not (Test-Path -LiteralPath $depInfo)) { throw "Missing dep-info: $depInfo; rebuild $Name before deploying." }
  # Cargo's top-level dep-info includes local transitive dependencies. Also check the newest
  # unit's inputs, since the stale unit may not yet know about a newly added module.
  $depFiles = @($depInfo)
  if ($newest) { $depFiles += [IO.Path]::ChangeExtension($newest.FullName, '.d') }
  foreach ($depFile in $depFiles | Select-Object -Unique) {
    if (-not (Test-Path -LiteralPath $depFile)) { throw "Missing dep-info: $depFile" }
    $inputs = (Get-Content -LiteralPath $depFile -TotalCount 1) -replace '^.*?:\s+', ''
    foreach ($inputPath in [regex]::Split($inputs, '(?<!\\)\s+')) {
      if (-not $inputPath) { continue }
      $source = $inputPath.Replace('\ ', ' ')
      if (-not [IO.Path]::IsPathRooted($source)) { $source = Join-Path $repo $source }
      if (-not (Test-Path -LiteralPath $source) -or (Get-Item -LiteralPath $source).LastWriteTimeUtc -gt $binary.LastWriteTimeUtc) {
        throw "Stale build: $($binary.FullName) is older than, or missing, input $source. Rebuild $Name before deploying."
      }
    }
  }
  Write-Host "Fresh build: $Name ($($binary.LastWriteTimeUtc.ToString('o')))"
}
foreach ($exe in $Only) {
  if (($names + $optional) -notcontains $exe) { throw "Unknown program: $exe" }
}
foreach ($exe in $(if ($Only) { $Only } else { $names })) {
  if (-not (Test-Path -LiteralPath "$From\$exe.exe")) { throw "Missing build: $From\$exe.exe" }
}
foreach ($exe in $names + $optional) {
  if ((Test-Selected $exe) -and (Test-Path -LiteralPath "$From\$exe.exe")) { Assert-FreshBinary $exe }
}
if ($ValidateOnly) { return }
$identity = if (-not $Only -and -not $installed) { & "$PSScriptRoot\package\build.ps1" -ExternalLocation $destination }

function Copy-CheckoutBuild {
  $copy = @($stopped | Where-Object { Test-Selected $_ })

  New-Item -ItemType Directory -Force $destination | Out-Null
  # An open Studio keeps running, but its exe is still replaced: a running exe can be renamed,
  # so the old one moves aside and its "Restart Studio" (or the next launch) gets this build.
  # Without this an old Studio lingered and misread newer files (2026-11-05: version 2 layouts).
  if ($stopped -notcontains "glaze-studio" -and (Test-Selected "glaze-studio") -and (Test-Path -LiteralPath "$From\glaze-studio.exe") -and
      [IO.Path]::GetFullPath("$From\glaze-studio.exe") -ne [IO.Path]::GetFullPath("$destination\glaze-studio.exe")) {
    Get-ChildItem -LiteralPath $destination -Filter "glaze-studio.exe.old-*" -ErrorAction SilentlyContinue |
      ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
    $aside = "$destination\glaze-studio.exe.old-$(Get-Date -Format yyyyMMddHHmmss)"
    try {
      Move-Item -LiteralPath "$destination\glaze-studio.exe" -Destination $aside -Force
      Copy-Item -LiteralPath "$From\glaze-studio.exe" -Destination "$destination\glaze-studio.exe" -Force
      Write-Warning "Studio is open on the old build; restart it to update (the new exe is in place)"
    } catch {
      if (-not (Test-Path -LiteralPath "$destination\glaze-studio.exe") -and (Test-Path -LiteralPath $aside)) {
        Move-Item -LiteralPath $aside -Destination "$destination\glaze-studio.exe" -Force
      }
      Write-Warning "Could not swap the open Studio's exe ($_); it stays on the old build"
    }
  }
  foreach ($exe in $copy) {
    if ([IO.Path]::GetFullPath("$From\$exe.exe") -ne [IO.Path]::GetFullPath("$destination\$exe.exe")) {
      Copy-Item -LiteralPath "$From\$exe.exe" -Destination "$destination\$exe.exe" -Force
    }
  }
  # Optional native services and on-demand apps ship beside core; none starts at deployment.
  foreach ($exe in "glaze-board", "glaze-files", "glaze-index") {
    if ((Test-Selected $exe) -and (Test-Path -LiteralPath "$From\$exe.exe") -and
        [IO.Path]::GetFullPath("$From\$exe.exe") -ne [IO.Path]::GetFullPath("$destination\$exe.exe")) {
      if (Get-Process $exe -ErrorAction SilentlyContinue) {
        # A running optional app can finish on its old image; the next launch gets this build.
        $aside = "$destination\$exe.exe.old-$(Get-Date -Format yyyyMMddHHmmss)"
        if (Test-Path -LiteralPath "$destination\$exe.exe") { Move-Item -LiteralPath "$destination\$exe.exe" -Destination $aside -Force }
      }
      Copy-Item -LiteralPath "$From\$exe.exe" -Destination "$destination\$exe.exe" -Force
    }
  }
  foreach ($plugin in "weather", "rss") {
    if ((Test-Selected $plugin) -and (Test-Path "$From\$plugin.exe")) { Copy-Item "$From\$plugin.exe" "$repo\plugins\$plugin\$plugin.exe" -Force }
  }
  # The plugins this build ships: target\release\plugins, found before the repo's plugins\
  # (files::bundled_plugins), with each plugin's manifest, component and command only. The SDK
  # examples stay in the repo and are never installed for the user (hello registers a global
  # shortcut and a desktop-menu item). Copies, not junctions: cleaning target\ must never reach
  # into the repo. A rebuilt .wasm goes live with the next deploy.
  $examples = "hello", "hello-ts"
  $bundle = Join-Path $destination 'plugins'
  if (-not $Only -and (Test-Path -LiteralPath $bundle)) { Remove-Item -LiteralPath $bundle -Recurse -Force }
  foreach ($dir in $(if (-not $Only) { Get-ChildItem -LiteralPath "$repo\plugins" -Directory })) {
    if ($examples -contains $dir.Name -or -not (Test-Path -LiteralPath "$($dir.FullName)\plugin.json")) { continue }
    $to = New-Item -ItemType Directory -Force (Join-Path $bundle $dir.Name)
    Get-ChildItem -LiteralPath $dir.FullName -File |
      Where-Object { $_.Name -eq 'plugin.json' -or $_.Extension -in '.wasm', '.exe' } |
      Copy-Item -Destination $to.FullName -Force
  }
  # The WebAssembly plugin runtime (docs/plugins.md), and the bundled components' AOT cache
  # (scripts/build-plugins.ps1 builds the .wasm files into their plugin folders).
  # glaze-native-host runs plugins' own native modules, only while such a plugin is active.
  if (Test-Path -LiteralPath "$From\glaze-plugins.exe") {
    foreach ($exe in "glaze-plugins", "glaze-native-host") {
      if ((Test-Selected $exe) -and (Test-Path -LiteralPath "$From\$exe.exe") -and
          [IO.Path]::GetFullPath("$From\$exe.exe") -ne [IO.Path]::GetFullPath("$destination\$exe.exe")) {
        Copy-Item -LiteralPath "$From\$exe.exe" -Destination "$destination\$exe.exe" -Force
      }
    }
    if (Test-Selected "glaze-plugins") {
      Start-Process -FilePath "$destination\glaze-plugins.exe" -ArgumentList "--compile", "`"$bundle`"" -Wait -WindowStyle Hidden
    }
  }
  # The experimental app styler (docs/windows-styling.md, "App styler"): the helper core runs only
  # while experimental.app_styler is on, and the TAP DLL it loads into Explorer and Settings. Apps
  # load a hash-named copy of the DLL, so replacing this one is safe while they hold an old build.
  foreach ($file in "glaze-styler.exe", "glaze_app_styler.dll") {
    if ((Test-Selected "glaze-styler") -and (Test-Path -LiteralPath "$From\$file") -and
        [IO.Path]::GetFullPath("$From\$file") -ne [IO.Path]::GetFullPath("$destination\$file")) {
      Copy-Item -LiteralPath "$From\$file" -Destination "$destination\$file" -Force
    }
  }
  if ($identity) {
    & "$PSScriptRoot\package\register.ps1" -PackagePath $identity -ExternalLocation $destination -Development
  }
}

# A long-running owner may still be live: never steal its directory based on age.
$lockDeadline = (Get-Date).AddMinutes(2)
$tools = Split-Path $lock -Parent
New-Item -ItemType Directory -Force -Path $tools | Out-Null
$restart = $false
$work = $null
$swapping = $false
while (-not (New-Item -ItemType Directory $lock -ErrorAction SilentlyContinue)) {
  if ((Get-Date) -ge $lockDeadline) { throw "Desktop lock is busy: $lock" }
  Start-Sleep 5
}
try {
  # Inspect origins before every restart; another worktree may own the current desktop.
  Get-Process glaze-* -ErrorAction SilentlyContinue | Select-Object ProcessName, Id, Path | Format-Table -AutoSize
  if ((Get-GlazeInstallDirectory) -ne $installed) { throw 'Glaze installation changed while waiting for the desktop lock.' }
  if ($installed) {
    $work = Join-Path $tools ('update-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $work | Out-Null
    $payload = New-GlazeUpdate -Directory $installed -From $From -Only $Only -Work $work
  }
  Add-Type @'
using System; using System.Runtime.InteropServices;
public static class DeployQuit { [DllImport("user32.dll")] public static extern bool PostThreadMessage(uint t, uint m, IntPtr w, IntPtr l); }
'@
  # WM_QUIT to core: it stops its children and restores the desktop and taskbar.
  $cores = @(Get-Process glaze-core -ErrorAction SilentlyContinue)
  if ($installed -and ($cores | Where-Object { $_.Path -ne "$installed\glaze-core.exe" })) {
    throw 'Another copy of Glaze is running. Its desktop was left untouched.'
  }
  $restart = $true
  foreach ($c in $cores) {
    foreach ($t in $c.Threads) { [DeployQuit]::PostThreadMessage([uint32]$t.Id, 0x12, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
  }
  # Leave an open Studio running on its current image until the next launch.
  $stopped = $names
  if (Get-Process glaze-studio -ErrorAction SilentlyContinue) {
    if (Test-Selected "glaze-studio") { Write-Warning "Restart Studio to pick up this update." }
    $stopped = $names | Where-Object { $_ -ne "glaze-studio" }
  }
  $deadline = (Get-Date).AddSeconds(20)
  while ((Get-Process $stopped -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
  if (Get-Process $stopped -ErrorAction SilentlyContinue) { throw "Glaze did not stop" }
  if ($installed) {
    $swapping = $true
    Install-GlazeUpdate -Directory $installed -Payload $payload -Work $work
    $swapping = $false
    if (Test-Selected 'glaze-plugins') {
      Start-Process -FilePath "$destination\glaze-plugins.exe" -ArgumentList '--compile', "`"$destination\plugins`"" -Wait -WindowStyle Hidden
    }
  } else {
    Copy-CheckoutBuild
  }
  Start-DesktopCore
  Start-Sleep 6
  if (-not (Get-Process glaze-core -ErrorAction SilentlyContinue | Where-Object Path -eq "$destination\glaze-core.exe")) {
    throw "Core did not start in $destination"
  }
  Get-Process glaze-* | Select-Object ProcessName, Id, @{ n = 'MB'; e = { [math]::Round($_.WorkingSet64 / 1MB) } } | Format-Table -AutoSize
} finally {
  # A failed registration/copy must still bring back core (unpackaged snapshots remain supported).
  try {
    if ($restart -and -not (Get-Process glaze-core -ErrorAction SilentlyContinue) -and (Test-Path -LiteralPath "$destination\glaze-core.exe")) {
      Start-DesktopCore
    }
    if ($work -and $swapping) { Write-Warning "Update failed. Preserved recovery files in $work" }
    elseif ($work -and (Test-Path -LiteralPath $work)) {
      . "$PSScriptRoot\release\release-common.ps1"
      $work = Assert-ChildPath $work $tools
      Assert-PlainTree $work
      Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
  } finally {
    if ([IO.Path]::GetFullPath($lock) -ne (Join-Path $env:LOCALAPPDATA 'Temp\glaze-tools\desktop.lock')) { throw 'Invalid desktop lock path' }
    [IO.Directory]::Delete($lock)
  }
}
