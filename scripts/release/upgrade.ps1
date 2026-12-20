# The existing Start shortcut, startup preference and optional Windows identity
# refer to this exact directory. Preserve them and the user profile across upgrades.
function Update-GlazeInstallation {
    param([string]$Directory, [string]$Payload, $Previous, [bool]$TestOnly)
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glaze'
    if ($Previous.local -ne $env:LOCALAPPDATA -or $Previous.roaming -ne $env:APPDATA -or
        [version]$Previous.version -lt [version]'0.1.0' -or [version]$Previous.version -gt [version]$GlazeVersion) {
        throw 'This installation belongs to a different profile or a newer release.'
    }
    Assert-PlainTree $Directory
    $old = Get-Content -LiteralPath "$Directory\release-files.json" -Raw | ConvertFrom-Json
    if ($old.product -ne 'Glaze' -or $old.architecture -ne 'x64' -or
        -not (Test-Path -LiteralPath "$Directory\glaze-core.exe" -PathType Leaf)) {
        throw 'Cannot identify the existing Glaze installation.'
    }
    if (-not $TestOnly) {
        $entry = Get-ItemProperty -LiteralPath $key
        if ((Get-FullPath $entry.InstallLocation) -ne $Directory) { throw 'Windows lists a different Glaze installation.' }
        $other = @(Get-Process -Name 'glaze-*' -ErrorAction SilentlyContinue | Where-Object {
            ($_.ProcessName -in 'glaze-core','glaze-shell','glaze-wallpaper','glaze-studio') -and
            (-not $_.Path -or -not $_.Path.StartsWith($Directory + '\', [StringComparison]::OrdinalIgnoreCase))
        })
        if ($other.Count) { throw 'Close the other running copy of Glaze before updating.' }
    }

    $parent = Split-Path $Directory -Parent
    $work = Assert-ChildPath (Join-Path $parent ('.glaze-update-' + [guid]::NewGuid().ToString('N'))) $parent
    $next = Join-Path $work 'next'
    $backup = Join-Path $work 'previous'
    $stopped = $false
    $moved = $false
    $swapped = $false
    $cleanup = $true
    try {
        New-Item -ItemType Directory -Path $work | Out-Null
        Copy-Item -LiteralPath $Payload -Destination $next -Recurse -Force
        $Previous.version = $GlazeVersion
        $Previous | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath "$next\glaze-install.json" -Encoding UTF8
        # Do not lose files added locally, or bring obsolete binaries from older releases forward.
        $owned = @{'glaze-install.json'=$true; 'release-files.json'=$true}
        foreach ($file in $old.files) { $owned[$file.path] = $true }
        foreach ($file in Get-ChildItem -LiteralPath $Directory -Recurse -File -Force) {
            $relative = $file.FullName.Substring($Directory.Length + 1)
            if ($owned.ContainsKey($relative)) { continue }
            $dest = Assert-ChildPath (Join-Path $next $relative) $next
            if (Test-Path -LiteralPath $dest) { throw "A local file conflicts with this update: $relative" }
            New-Item -ItemType Directory -Path (Split-Path $dest -Parent) -Force | Out-Null
            Copy-Item -LiteralPath $file.FullName -Destination $dest -Force
        }
        if (-not $TestOnly) {
            $wasRunning = @(Get-InstallProcesses $Directory | Where-Object ProcessName -eq 'glaze-core').Count -gt 0
            Invoke-GlazeRestore $Directory
            $stopped = $wasRunning
        }
        Stop-InstallProcesses $Directory
        # Same-volume directory renames keep the old installation intact until commit.
        [IO.Directory]::Move($Directory, $backup)
        $moved = $true
        [IO.Directory]::Move($next, $Directory)
        $swapped = $true
        if (-not $TestOnly) {
            Set-ItemProperty -LiteralPath $key -Name DisplayVersion -Value $GlazeVersion
        }
    } catch {
        $failure = $_
        try {
            if ($swapped) { [IO.Directory]::Move($Directory, $next) }
            if ($moved) { [IO.Directory]::Move($backup, $Directory) }
        } catch {
            $cleanup = $false
            throw "Could not roll back the update. The previous files were preserved at $backup. $_"
        }
        if ($stopped) {
            Start-Process -FilePath "$Directory\glaze-core.exe" -WorkingDirectory $Directory
        }
        throw $failure
    } finally {
        if ($cleanup -and (Test-Path -LiteralPath $work)) {
            $work = Assert-ChildPath $work $parent
            Assert-PlainTree $work
            Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Continue
        }
    }
}
