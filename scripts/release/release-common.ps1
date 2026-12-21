$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$GlazeVersion = '0.1.4'
$GlazeArchiveName = "Glaze-$GlazeVersion-windows-x64"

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

# The single contract with core's recovery command. Failure preserves the install for recovery.
function Invoke-GlazeRestore([string]$Directory) {
    Invoke-GlazeCommand (Join-Path $Directory 'glaze-core.exe') @('--restore') | Out-Host
}

function Stop-InstallProcesses([string]$Directory, [int]$TimeoutSeconds = 10) {
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ($true) {
        $running = @(Get-InstallProcesses $Directory)
        if (-not $running.Count) { return }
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

function Invoke-WithDesktopLock([scriptblock]$Action, [int]$TimeoutSeconds = 60) {
    $root = Join-Path $env:LOCALAPPDATA 'Temp\glaze-tools'
    New-Item -ItemType Directory -Path $root -Force | Out-Null
    $lock = Join-Path $root 'desktop.lock'
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ($true) {
        try { New-Item -ItemType Directory -Path $lock -ErrorAction Stop | Out-Null; break }
        catch {
            if (-not (Test-Path -LiteralPath $lock -PathType Container)) { throw }
            if ([DateTime]::UtcNow -gt $deadline) {
                throw 'Glaze is busy with another desktop operation. Please try again later.'
            }
            Start-Sleep -Milliseconds 500
        }
    }
    try { & $Action }
    finally {
        if (Test-Path -LiteralPath $lock -PathType Container) {
            [IO.Directory]::Delete($lock)
        }
    }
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
