# Read-only by default. -ShowDesktop briefly minimizes windows, restoring them in finally.
# Emits one JSON document with no window titles, file names, display IDs or screen contents.
param(
    [ValidateRange(5, 86400)][int]$Seconds = 30,
    [switch]$ShowDesktop,
    [string]$Install = (Join-Path $env:LOCALAPPDATA 'Programs\Glaze')
)
$ErrorActionPreference = 'Stop'
if ($ShowDesktop -and $Seconds -gt 60) { throw 'Limit a visible desktop sample to 60 seconds.' }
$Install = (Resolve-Path -LiteralPath $Install).Path
Add-Type -AssemblyName System.Windows.Forms
if (-not ('GlazeSample' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class GlazeSample {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string name, string title);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint owner);
    delegate bool EachWindow(IntPtr hwnd, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(EachWindow callback, IntPtr data);
    [DllImport("user32.dll")] static extern bool ShowWindowAsync(IntPtr hwnd, int command);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);

    public static List<KeyValuePair<IntPtr,uint>> OpenWindows() {
        var result = new List<KeyValuePair<IntPtr,uint>>();
        EnumWindows((hwnd, data) => {
            uint pid;
            if (IsWindowVisible(hwnd) && !IsIconic(hwnd) && GetWindowThreadProcessId(hwnd, out pid) != 0)
                result.Add(new KeyValuePair<IntPtr,uint>(hwnd, pid));
            return true;
        }, IntPtr.Zero);
        result.Reverse();
        return result;
    }
    public static int StillMinimized(List<KeyValuePair<IntPtr,uint>> before, bool restore) {
        int count = 0;
        foreach (var window in before) {
            uint owner;
            if (GetWindowThreadProcessId(window.Key, out owner) != 0 &&
                owner == window.Value && IsIconic(window.Key)) {
                count++;
                if (restore) ShowWindowAsync(window.Key, 9);
            }
        }
        return count;
    }
}
'@
    [void][GlazeSample]::SetProcessDPIAware()
}
function Get-GlazeDisplays {
    $trays = foreach ($class in 'Shell_TrayWnd', 'Shell_SecondaryTrayWnd') {
        $handle = [IntPtr]::Zero
        while (($handle = [GlazeSample]::FindWindowEx([IntPtr]::Zero,$handle,$class,$null)) -ne [IntPtr]::Zero) {
            [uint32]$owner = 0
            [void][GlazeSample]::GetWindowThreadProcessId($handle,[ref]$owner)
            if ((Get-Process -Id $owner -ErrorAction SilentlyContinue).Name -eq 'explorer') {
                [pscustomobject]@{ screen = [Windows.Forms.Screen]::FromHandle($handle); visible = [GlazeSample]::IsWindowVisible($handle) }
            }
        }
    }
    foreach ($screen in [Windows.Forms.Screen]::AllScreens) {
        $native = @($trays | Where-Object { $_.screen -eq $screen })
        [pscustomobject]@{
            width = $screen.Bounds.Width
            height = $screen.Bounds.Height
            primary = $screen.Primary
            windowsTaskbars = $native.Count
            windowsTaskbarsVisible = @($native | Where-Object visible).Count
        }
    }
}
function Get-GlazePlayback($apps) {
    # Read one v1 status sample and close it immediately so a restart can retire the mapping.
    $map = $null
    $view = $null
    try {
        $map = [IO.MemoryMappedFiles.MemoryMappedFile]::OpenExisting('Local\glaze.wallpaper.status.v1',
            [IO.MemoryMappedFiles.MemoryMappedFileRights]::Read)
        $view = $map.CreateViewAccessor(0,16,[IO.MemoryMappedFiles.MemoryMappedFileAccess]::Read)
        if ($view.ReadInt64(0) -ne 0x154535057) { return $null }
        $word = $view.ReadUInt64(8)
        $owner = [int]($word -band 0xffffffffL)
        if ($apps[$owner].name -ne 'glaze-wallpaper') { return $null }
        $reasons = 'user','battery','display off','locked','fullscreen','game'
        $states = 'covered','GPU lost','desktop lost','stopped','released','no display'
        return [ordered]@{
            screens = ($word -shr 48) -band 255
            uncovered = ($word -shr 56) -band 255
            pausedBy = @(foreach ($bit in 0..5) { if (($word -shr 32) -band (1 -shl $bit)) { $reasons[$bit] } })
            states = @(foreach ($bit in 0..5) { if (($word -shr 40) -band (1 -shl $bit)) { $states[$bit] } })
        }
    } catch [IO.FileNotFoundException] { return $null }
      catch [UnauthorizedAccessException] { return $null }
    finally {
        if ($view) { $view.Dispose() }
        if ($map) { $map.Dispose() }
    }
}
function Get-GlazeCounters {
    $apps = @(Get-Process -Name 'glaze-*','weather','rss' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith("$Install\",[StringComparison]::OrdinalIgnoreCase) })
    if (!$apps) { throw 'No Glaze processes found in the selected installation.' }
    $memory = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "Name like 'glaze%' or Name='weather' or Name='rss'"
    $engines = @{}
    try {
        $filter = ($apps | ForEach-Object { "Name like 'pid_$($_.Id)_%'" }) -join ' OR '
        foreach ($gpu in (Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUEngine -Filter $filter)) {
            $engines[$gpu.Name] = $gpu
        }
    } catch { [Console]::Error.WriteLine('GPU counters unavailable. Reporting null.') }
    $values = @{}
    foreach ($app in $apps) {
        $app.Refresh()
        if ($app.HasExited) { continue }
        $mem = $memory | Where-Object IDProcess -eq $app.Id
        $values[$app.Id] = @{
            name = $app.Name
            cpu = $app.TotalProcessorTime.TotalSeconds
            working = $app.WorkingSet64
            privateWS = $mem.WorkingSetPrivate
            commit = $app.PrivateMemorySize64
        }
    }
    return @{ at = [Diagnostics.Stopwatch]::GetTimestamp(); apps = $values; gpu = $engines; playback = Get-GlazePlayback $values }
}
function Get-GlazeGpuPercent($first, $last, $id) {
    # Each engine has its own timeline. Summing 3D, copy and video would double-count work.
    $rates = foreach ($name in $last.Keys) {
        if ($name -notlike "pid_$($id)_*" -or !$first.ContainsKey($name)) { continue }
        # WMI exposes unsigned 64-bit counters, sometimes above Int64.MaxValue.
        # Subtract exactly and discard resets rather than reporting impossible usage.
        $ticks = [decimal]$last[$name].Timestamp_Sys100NS - [decimal]$first[$name].Timestamp_Sys100NS
        $busy = [decimal]$last[$name].RunningTime - [decimal]$first[$name].RunningTime
        if ($ticks -gt 0 -and $busy -ge 0 -and $busy -le $ticks) { 100.0 * $busy / $ticks }
    }
    if ($null -eq $rates) { return $null }
    [Math]::Round(($rates | Measure-Object -Maximum).Maximum,3)
}

$lock = Join-Path $env:LOCALAPPDATA 'Temp\glaze-tools\desktop.lock'
$locked = $false
$restore = $false
$unrestored = 0
try {
    if ($ShowDesktop) {
        New-Item -ItemType Directory -Path (Split-Path -Parent $lock) -Force | Out-Null
        $deadline = (Get-Date).AddSeconds(45)
        while (!$locked) {
            try { New-Item -ItemType Directory -Path $lock | Out-Null; $locked = $true }
            catch {
                if (!(Test-Path -LiteralPath $lock) -or (Get-Date) -gt $deadline) { throw }
                Start-Sleep -Milliseconds 300
            }
        }
        $windows = [GlazeSample]::OpenWindows()
        $shell = New-Object -ComObject Shell.Application
        $restore = $true
        $shell.MinimizeAll()
        Start-Sleep -Seconds 2
    }
    $screens = @(Get-GlazeDisplays)
    $a = Get-GlazeCounters
    Start-Sleep -Seconds $Seconds
    $b = Get-GlazeCounters
} finally {
    try {
        if ($restore) {
            try { $shell.UndoMinimizeAll() } finally {
                Start-Sleep -Milliseconds 800
                # Windows can forget the undo list if another window opens mid-sample.
                # Match both HWND and PID and leave previously minimized windows alone.
                $active = [GlazeSample]::GetForegroundWindow()
                if ([GlazeSample]::StillMinimized($windows, $true)) {
                    Start-Sleep -Milliseconds 800
                    [void][GlazeSample]::SetForegroundWindow($active)
                }
                $unrestored = [GlazeSample]::StillMinimized($windows, $false)
                if ($unrestored) { [Console]::Error.WriteLine("$unrestored previously open windows remain minimized.") }
            }
        }
    } finally { if ($locked) { Remove-Item -LiteralPath $lock } }
}
$elapsed = ($b.at - $a.at) / [double][Diagnostics.Stopwatch]::Frequency
$changed = @(Compare-Object @($a.apps.Keys) @($b.apps.Keys)).Count
$rows = foreach ($id in $b.apps.Keys) {
    $first = $a.apps[$id]
    $last = $b.apps[$id]
    if (!$first) { continue }
    [pscustomobject]@{
        component = $last.name
        cpuPct = [Math]::Round(100 * ($last.cpu - $first.cpu) / $elapsed / [Environment]::ProcessorCount,4)
        busiestGpuEnginePct = Get-GlazeGpuPercent $a.gpu $b.gpu $id
        workingMiB = [Math]::Round($last.working / 1MB,2)
        privateWorkingMiB = $(if ($null -ne $last.privateWS) { [Math]::Round($last.privateWS / 1MB,2) })
        commitMiB = [Math]::Round($last.commit / 1MB,2)
        commitChangeMiB = [Math]::Round(($last.commit - $first.commit) / 1MB,2)
    }
}
[ordered]@{
    measuredUtc = [DateTime]::UtcNow.ToString('o')
    seconds = [Math]::Round($elapsed,2)
    showDesktop = $ShowDesktop.IsPresent
    windowsStillMinimized = $unrestored
    screens = $screens
    playbackStart = $a.playback
    playbackEnd = $b.playback
    changedProcesses = $changed
    components = @($rows | Sort-Object component)
} | ConvertTo-Json -Depth 4
