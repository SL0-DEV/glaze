$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$GlazeVersion = '0.6.17'
$GlazeArchiveName = "Glaze-$GlazeVersion-windows-x64"
# The apps people open. Each program only starts its app from glaze_apps.dll (crates/apps).
$GlazeApps = 'glaze-studio', 'glaze-files', 'glaze-photos', 'glaze-media', 'glaze-capture', 'glaze-tasks', 'glaze-desktop',
    'glaze-settings', 'glaze-notes', 'glaze-calculator', 'glaze-clock', 'glaze-tools'
# What runs from that library: the apps and the shell.
$GlazeLibraryPrograms = $GlazeApps + 'glaze-shell'
# Programs of older versions that this one replaced: Task Manager has the graphs.
$GlazeFormerApps = , 'glaze-performance.exe'

# For Setup's bar (setup\Installer.cs): what happens now, and which part of the whole it takes, in
# hundredths and with about how many milliseconds. Silent for everyone else.
function Write-Step([int]$From, [int]$To, [int]$Milliseconds, [string]$Text) {
    if ($env:GLAZE_SETUP_STEPS) { [Console]::Out.WriteLine("@@ $From $To $Milliseconds $Text") }
}

# Get-FileHash and Assert-ChildPath take longer than the hash itself, and an update does this for
# every file twice. Only for a tree that Assert-PlainTree has seen.
function Get-Sha256([string]$Path) {
    $file = [IO.File]::OpenRead($Path)
    $sha = [Security.Cryptography.SHA256CryptoServiceProvider]::new()
    try { [BitConverter]::ToString($sha.ComputeHash($file)).Replace('-', '') }
    finally { $sha.Dispose(); $file.Dispose() }
}
function Join-PlainPath([string]$Parent, [string]$Relative) {
    $full = [IO.Path]::GetFullPath([IO.Path]::Combine($Parent, $Relative))
    if (-not $full.StartsWith($Parent.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) { throw "Path must be inside ${Parent}: $Relative" }
    $full
}

function Get-FullPath([string]$Path) {
    [IO.Path]::GetFullPath($Path).TrimEnd('\')
}

function Assert-ChildPath([string]$Path, [string]$Parent) {
    $full = Get-FullPath $Path
    $base = (Get-FullPath $Parent) + '\'
    if (-not $full.StartsWith($base, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Path must be inside ${Parent}: $Path"
    }
    # Never copy through, or recursively delete through, a junction/symlink (including dangling links).
    $cursor = $full
    while ($cursor) {
        $item = Get-Item -LiteralPath $cursor -Force -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Reparse points are not supported: $cursor"
        }
        $cursor = Split-Path $cursor -Parent
    }
    $full
}

function Sync-GlazeAppShortcuts([string]$Directory, [string]$Menu, [switch]$Remove) {
    $apps = [ordered]@{
        'Desktop Preview'='desktop'; 'Files'='files'; 'Photos'='photos'; 'Media'='media'; 'Capture'='capture'
        'Task Manager'='tasks'; 'Settings'='settings'; 'Notes'='notes'; 'Calculator'='calculator'; 'Clock'='clock'; 'System Tools'='tools'
    }
    $group = Assert-ChildPath (Join-Path $Menu 'Glaze') $Menu
    if (-not $Remove) { [void][IO.Directory]::CreateDirectory($group) }
    if (-not (Test-Path -LiteralPath $group -PathType Container)) { return }
    $shell = New-Object -ComObject WScript.Shell
    # Retire a former app's shortcut only if it is still the one setup wrote.
    # In 0.4.0 Settings opened Studio.
    foreach ($former in @('Performance','performance',''), @('Settings','studio','--settings')) {
        $name, $exe, $arguments = $former
        $retired = Assert-ChildPath (Join-Path $group "Glaze $name.lnk") $group
        if (Test-Path -LiteralPath $retired -PathType Leaf) {
            $legacy = $shell.CreateShortcut($retired)
            if ($legacy.TargetPath -and (Get-FullPath $legacy.TargetPath) -eq (Join-Path $Directory "glaze-$exe.exe") -and
                $legacy.Arguments -eq $arguments -and $legacy.Description -eq "Glaze $name") {
                Remove-Item -LiteralPath $retired
            }
        }
    }
    foreach ($app in $apps.GetEnumerator()) {
        $label = 'Glaze ' + $app.Key
        $path = Assert-ChildPath (Join-Path $group "$label.lnk") $group
        $target = Join-Path $Directory "glaze-$($app.Value).exe"
        $link = $shell.CreateShortcut($path)
        if (Test-Path -LiteralPath $path) {
            # Keep unrelated shortcuts and user customizations.
            if ($Remove -and $link.TargetPath -and (Get-FullPath $link.TargetPath) -eq $target -and
                -not $link.Arguments -and $link.Description -eq $label) {
                Remove-Item -LiteralPath $path -Force
            }
        } elseif (-not $Remove -and (Test-Path -LiteralPath $target -PathType Leaf)) {
            $link.TargetPath = $target
            $link.WorkingDirectory = $Directory
            $link.Description = $label
            $link.Save()
        }
    }
    if ($Remove -and -not @(Get-ChildItem -LiteralPath $group -Force).Count) {
        [IO.Directory]::Delete($group)
    }
}

function Assert-PlainTree([string]$Path) {
    $root = Get-Item -LiteralPath $Path -Force
    if ($root.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Refusing a tree containing a junction/symlink: $Path"
    }
    if (-not $root.PSIsContainer) { return }
    # Walk manually so Windows PowerShell never descends into a directory junction during the check.
    $pending = [Collections.Generic.Stack[string]]::new()
    $pending.Push($root.FullName)
    while ($pending.Count -gt 0) {
        $current = $pending.Pop()
        foreach ($entry in @(Get-ChildItem -LiteralPath $current -Force)) {
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Refusing a tree containing a junction/symlink: $($entry.FullName)"
            }
            if ($entry.PSIsContainer) { $pending.Push($entry.FullName) }
        }
    }
}

function Assert-OrdinaryUser {
    $principal = New-Object Security.Principal.WindowsPrincipal ([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run this installer/uninstaller normally, not as administrator. Installation is per user.'
    }
}

function Get-InstallProcesses([string]$Directory) {
    $base = (Get-FullPath $Directory) + '\'
    # Legacy weather/rss commands do not have a glaze- prefix. Ownership is their exe path.
    @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and $_.Path.StartsWith($base, [StringComparison]::OrdinalIgnoreCase)
    })
}

# Running copies of Glaze that don't belong to this installation. The program that signs in without
# Explorer isn't one: it runs from a copy beside the settings, so that updates needn't wait for it.
function Get-OtherGlaze([string]$Directory) {
    $own = @(((Get-FullPath $Directory) + '\'), (Join-Path $env:LOCALAPPDATA 'glaze\logon\'))
    @(Get-Process -Name 'glaze-*' -ErrorAction SilentlyContinue | Where-Object {
        $path = $_.Path
        -not $path -or -not @($own | Where-Object { $path.StartsWith($_, [StringComparison]::OrdinalIgnoreCase) }).Count
    })
}

function Invoke-GlazeCommand([string]$Exe, [string[]]$Arguments, [int]$TimeoutSeconds = 120) {
    $stdout = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString('N') + '.out')
    $stderr = $stdout + '.err'
    $process = $null
    try {
        $process = Start-Process -FilePath $Exe -ArgumentList $Arguments -PassThru -WindowStyle Hidden `
            -RedirectStandardOutput $stdout -RedirectStandardError $stderr
        $null = $process.Handle
        if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
            # Terminate only this command, never another Glaze process.
            $process.Kill()
            $null = $process.WaitForExit(5000)
            throw "Timed out: $Exe $Arguments"
        }
        $output = Get-Content -LiteralPath $stdout -Raw
        $errors = Get-Content -LiteralPath $stderr -Raw
        if ($process.ExitCode -ne 0) { throw "$Exe $Arguments failed ($($process.ExitCode)): $errors $output" }
        if ($output) { $output.Trim() }
    } finally {
        if ($process) { $process.Dispose() }
        Remove-Item -LiteralPath $stdout,$stderr -Force -ErrorAction SilentlyContinue
    }
}

# Made for this PC's processor: the bundled WASM is compiled here, a cache from another PC is never
# shipped. Glaze finds it by content, so it can be made before the files are in their place.
function Invoke-WidgetPreparation([string]$Directory) {
    try { Invoke-GlazeCommand (Join-Path $Directory 'glaze-plugins.exe') @('--compile', ('"' + (Join-Path $Directory 'plugins') + '"')) -TimeoutSeconds 300 | Out-Host }
    catch { Write-Warning "Plugin precompile failed; plugins retry on first use: $($_.Exception.Message)" }
}

function Get-OpenGlazeApps([object[]]$Processes) {
    @($Processes | Where-Object { "$($_.ProcessName).exe" -in $GlazeFormerApps -or $_.ProcessName -in $GlazeApps })
}

# Closes the apps people work in the way their own X does it, so each can still protect its work.
# One that stays without a window for a while has nothing left to protect. Setup did this before
# (setup\OpenApps.cs); here it is for what was opened since, and for install.cmd and uninstall.cmd.
function Close-GlazeApps([string]$Directory, [int]$TimeoutSeconds = 15) {
    $until = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    $asked = @{}
    $hidden = @{}
    while ($open = Get-OpenGlazeApps @(Get-InstallProcesses $Directory)) {
        foreach ($app in $open) {
            $window = $app.MainWindowHandle
            if ($window -ne 0) {
                $hidden.Remove($app.Id)
                if (-not $asked[$window]) { $asked[$window] = $true; $null = $app.CloseMainWindow() }
            } elseif (-not $hidden[$app.Id]) { $hidden[$app.Id] = [DateTime]::UtcNow }
            elseif ($hidden[$app.Id].AddSeconds(5) -lt [DateTime]::UtcNow) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
        }
        if ([DateTime]::UtcNow -ge $until) { return }
        Start-Sleep -Milliseconds 200
    }
}

# The single contract with core's recovery command. Failure preserves the install for recovery.
function Assert-GlazeSessionsClosed([object[]]$Processes) {
    $open = @(Get-OpenGlazeApps $Processes)
    if ($open.Count) {
        $names = ($open.ProcessName | Sort-Object -Unique) -join ', '
        throw "Still open: $names. Save your work there, close it and try again."
    }
}

# An update keeps the desktop of a session without Explorer: Glaze is back in a moment.
function Invoke-GlazeRestore([string]$Directory, [switch]$KeepDesktop) {
    Close-GlazeApps $Directory
    Assert-GlazeSessionsClosed @(Get-InstallProcesses $Directory)
    Invoke-GlazeCommand (Join-Path $Directory 'glaze-core.exe') (@('--restore') + @('--keep-desktop' | Where-Object { $KeepDesktop })) | Out-Host
}

function Stop-InstallProcesses([string]$Directory, [int]$TimeoutSeconds = 10) {
    Close-GlazeApps $Directory
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ($true) {
        $running = @(Get-InstallProcesses $Directory)
        if (-not $running.Count) { return }
        Assert-GlazeSessionsClosed $running
        foreach ($process in $running) {
            try {
                if (-not $process.HasExited) {
                    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
                    $null = $process.WaitForExit(5000)
                }
            } catch [System.InvalidOperationException] {
                # Process already exited before we inspected or stopped it.
            } catch [System.ComponentModel.Win32Exception] {
                # Process exited or denied access; verified again below.
            }
        }
        if (-not @(Get-InstallProcesses $Directory).Count) { return }
        if ([DateTime]::UtcNow -ge $deadline) {
            throw 'Glaze processes are still running; files were preserved.'
        }
        Start-Sleep -Milliseconds 200
    }
}

# Retry brief OS/antivirus handle locks during atomic directory swaps and rollbacks.
function Move-DirectoryWithRetry([string]$Source, [string]$Destination, [int]$Attempts = 10, [int]$DelayMs = 200) {
    for ($i = 1; $i -le $Attempts; $i++) {
        try {
            [IO.Directory]::Move($Source, $Destination)
            return
        } catch [System.IO.IOException], [System.UnauthorizedAccessException] {
            if ($i -eq $Attempts -or -not (Test-Path -LiteralPath $Source) -or (Test-Path -LiteralPath $Destination)) { throw }
            Start-Sleep -Milliseconds $DelayMs
        }
    }
}

# An installation's files, in one step where Windows allows it. It doesn't while another program has
# the folder as its own, and everything started from the dock of Glaze 0.5 and older has. What is in
# the folder still moves then, and moves back if a part of it can't.
function Move-Installation([string]$Source, [string]$Destination) {
    if (-not (Test-Path -LiteralPath $Destination)) {
        try { Move-DirectoryWithRetry $Source $Destination 5; return }
        catch { if (-not (Test-Path -LiteralPath $Source) -or (Test-Path -LiteralPath $Destination)) { throw } }
        New-Item -ItemType Directory -Path $Destination | Out-Null
    }
    if (Get-ChildItem -LiteralPath $Destination -Force | Select-Object -First 1) { throw "Not empty: $Destination" }
    $moved = New-Object Collections.Generic.List[string]
    try {
        foreach ($entry in [IO.Directory]::GetFileSystemEntries($Source)) {
            $name = Split-Path $entry -Leaf
            Move-DirectoryWithRetry $entry (Join-Path $Destination $name)
            $moved.Add($name)
        }
    } catch {
        $failure = $_
        foreach ($name in $moved) { Move-DirectoryWithRetry (Join-Path $Destination $name) (Join-Path $Source $name) }
        throw $failure
    }
}

# Every switch took its own values back; the keys that held them go once they are empty.
function Remove-EmptyGlazeKeys {
    foreach ($key in 'HKCU:\Software\Glaze\Apps', 'HKCU:\Software\Glaze') {
        $item = Get-Item -LiteralPath $key -ErrorAction SilentlyContinue
        if ($item -and -not $item.SubKeyCount -and -not $item.ValueCount) { Remove-Item -LiteralPath $key }
    }
}

function Remove-DirectoryWithRetry([string]$Path, [int]$Attempts = 10, [int]$DelayMs = 200) {
    for ($i = 1; $i -le $Attempts; $i++) {
        if (-not (Test-Path -LiteralPath $Path)) { return }
        try {
            Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction Stop
            return
        } catch {
            if ($i -eq $Attempts) { throw }
            Start-Sleep -Milliseconds $DelayMs
        }
    }
}

function Write-JsonFile([string]$Path, $Object, [int]$Depth = 8) {
    $temp = "$Path.$([Guid]::NewGuid().ToString('N')).tmp"
    try {
        $json = $Object | ConvertTo-Json -Depth $Depth
        [IO.File]::WriteAllText($temp, $json + "`r`n", (New-Object Text.UTF8Encoding $false))
        if (Test-Path -LiteralPath $Path -PathType Leaf) {
            # Windows PowerShell 5.1 converts ordinary $null to an empty path here.
            [IO.File]::Replace($temp, $Path, [NullString]::Value)
        } else {
            [IO.File]::Move($temp, $Path)
        }
    } finally {
        if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue }
    }
}

# Whoever held the lock is gone: its window was closed, or the PC lost power. Without a name it is
# another tool's or an older version's, and those take minutes.
function Test-AbandonedLock([string]$Lock) {
    $holder = @(Get-Content -LiteralPath "$Lock\holder" -ErrorAction SilentlyContinue)
    if ($holder.Count -lt 2) {
        return (Test-Path -LiteralPath $Lock) -and [IO.Directory]::GetCreationTimeUtc($Lock) -lt [DateTime]::UtcNow.AddHours(-12)
    }
    $process = Get-Process -Id $holder[0] -ErrorAction SilentlyContinue
    -not $process -or ($process.StartTime -and "$($process.StartTime.ToFileTimeUtc())" -ne $holder[1])
}

function Remove-DesktopLock([string]$Lock) {
    Remove-Item -LiteralPath "$Lock\holder" -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $Lock -PathType Container) { [IO.Directory]::Delete($Lock) }
}

function Invoke-WithDesktopLock([scriptblock]$Action, [int]$TimeoutSeconds = 60) {
    $root = Join-Path $env:LOCALAPPDATA 'Temp\glaze-tools'
    New-Item -ItemType Directory -Path $root -Force | Out-Null
    $lock = Join-Path $root 'desktop.lock'
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ($true) {
        try { New-Item -ItemType Directory -Path $lock -ErrorAction Stop | Out-Null; break }
        catch {
            if (-not (Test-Path -LiteralPath $lock -PathType Container)) { throw }
            if (Test-AbandonedLock $lock) { Remove-DesktopLock $lock; continue }
            $name = Get-Content -LiteralPath "$lock\holder" -TotalCount 1 -ErrorAction SilentlyContinue |
                ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue } | ForEach-Object ProcessName
            if ([DateTime]::UtcNow -gt $deadline) {
                throw "Another program is changing the desktop right now$(if ($name) { " ($name)" }). Wait until it is done, then try again."
            }
            Write-Step 0 0 0 "Waiting for another program$(if ($name) { ", $name," }) that is changing the desktop"
            Start-Sleep -Milliseconds 500
        }
    }
    try {
        [IO.File]::WriteAllLines("$lock\holder", [string[]]@($PID, (Get-Process -Id $PID).StartTime.ToFileTimeUtc()))
        & $Action
    }
    finally { Remove-DesktopLock $lock }
}

function Read-InstallState([string]$Directory) {
    $path = Join-Path $Directory 'glaze-install.json'
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw 'This directory is not a Glaze installation created by this installer.'
    }
    try {
        $state = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
    } catch {
        throw "Glaze installation metadata is damaged ($path): $($_.Exception.Message)"
    }
    if (-not $state -or
        ($state.PSObject.Properties.Name -notcontains 'product') -or $state.product -ne 'Glaze' -or
        ($state.PSObject.Properties.Name -notcontains 'directory') -or -not $state.directory -or
        (Get-FullPath $state.directory) -ne (Get-FullPath $Directory)) {
        throw 'This directory is not a Glaze installation created by this installer.'
    }
    $state
}
