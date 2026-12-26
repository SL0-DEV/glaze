# The existing Start shortcut, startup preference and optional Windows identity
# refer to this exact directory. Preserve them and the user profile across upgrades.
. "$PSScriptRoot\wallpaper-files.ps1"
function Update-GlazeInstallation {
    param([string]$Directory, [string]$Payload, $Previous, [bool]$TestOnly)
    $Directory = Get-FullPath $Directory
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glaze'
    $prevProps = $Previous.PSObject.Properties.Name
    if (($prevProps -notcontains 'local') -or ($prevProps -notcontains 'roaming') -or ($prevProps -notcontains 'version') -or
        -not $Previous.local -or -not $Previous.roaming -or -not $Previous.version -or
        (Get-FullPath $Previous.local) -ne (Get-FullPath $env:LOCALAPPDATA) -or
        (Get-FullPath $Previous.roaming) -ne (Get-FullPath $env:APPDATA) -or
        [version]$Previous.version -lt [version]'0.1.0' -or [version]$Previous.version -gt [version]$GlazeVersion) {
        throw 'This installation belongs to a different profile or a newer release.'
    }
    Assert-PlainTree $Directory
    $manifestPath = Join-Path $Directory 'release-files.json'
    if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
        throw 'Cannot identify the existing Glaze installation.'
    }
    $old = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    $oldProps = $old.PSObject.Properties.Name
    if (($oldProps -notcontains 'product') -or ($oldProps -notcontains 'architecture') -or ($oldProps -notcontains 'files') -or
        $old.product -ne 'Glaze' -or $old.architecture -ne 'x64' -or
        -not (Test-Path -LiteralPath "$Directory\glaze-core.exe" -PathType Leaf)) {
        throw 'Cannot identify the existing Glaze installation.'
    }
    if (-not $TestOnly) {
        $entry = Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue
        if (-not $entry -or ($entry.PSObject.Properties.Name -notcontains 'InstallLocation') -or
            -not $entry.InstallLocation -or (Get-FullPath $entry.InstallLocation) -ne $Directory) {
            throw 'Windows lists a different Glaze installation.'
        }
        if (@(Get-OtherGlaze $Directory).Count) { throw 'Close the other running copy of Glaze before updating.' }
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
        Write-Step 25 35 500 'Copying the files'
        New-Item -ItemType Directory -Path $work | Out-Null
        Copy-Item -LiteralPath $Payload -Destination $next -Recurse -Force
        $nextState = $Previous.PSObject.Copy()
        $nextState.version = $GlazeVersion
        Write-JsonFile "$next\glaze-install.json" $nextState
        # Do not lose files added or modified locally, or bring unmodified obsolete files forward.
        $owned = @{}
        foreach ($file in @($old.files)) {
            if (-not $file -or ($file.PSObject.Properties.Name -notcontains 'path') -or
                ($file.PSObject.Properties.Name -notcontains 'sha256') -or -not $file.path -or -not $file.sha256) {
                throw 'Cannot identify the existing Glaze installation.'
            }
            $owned[($file.path -replace '/', '\')] = [string]$file.sha256
        }
        # Wallpaper files that came with Glaze or that it fetched: the ones this version still has
        # needn't be fetched again, and the others go.
        $had = Get-WallpaperFiles $Directory
        $has = Get-WallpaperFiles $next
        Write-Step 35 50 2500 'Comparing with what you have'
        foreach ($file in Get-ChildItem -LiteralPath $Directory -Recurse -File -Force) {
            $relative = $file.FullName.Substring($Directory.Length + 1)
            if ($relative -ieq 'glaze-install.json' -or $relative -ieq 'release-files.json') { continue }
            $dest = Join-PlainPath $next $relative
            if ($relative -like 'themes\.getting\*') { continue }
            if ($had.ContainsKey($relative) -and -not (Test-Path -LiteralPath $dest)) {
                $currentHash = Get-Sha256 $file.FullName
                if ($currentHash -ieq $had[$relative]) {
                    if ($currentHash -ieq $has[$relative]) {
                        New-Item -ItemType Directory -Path (Split-Path $dest -Parent) -Force | Out-Null
                        Copy-Item -LiteralPath $file.FullName -Destination $dest
                    }
                    continue
                }
            }
            if ($owned.ContainsKey($relative)) {
                $currentHash = Get-Sha256 $file.FullName
                if ($currentHash -ieq $owned[$relative]) { continue }
                if ((Test-Path -LiteralPath $dest -PathType Leaf) -and
                    ((Get-Sha256 $dest) -ieq $currentHash)) { continue }
                throw "A locally modified file conflicts with this update: $relative. Back up or restore it before updating."
            }
            if (Test-Path -LiteralPath $dest) { throw "A local file conflicts with this update: $relative" }
            $ancestor = Split-Path $dest -Parent
            while ($ancestor -and $ancestor.Length -gt $next.Length) {
                if (Test-Path -LiteralPath $ancestor -PathType Leaf) {
                    throw "A local file conflicts with this update: $relative"
                }
                $ancestor = Split-Path $ancestor -Parent
            }
            New-Item -ItemType Directory -Path (Split-Path $dest -Parent) -Force | Out-Null
            Copy-Item -LiteralPath $file.FullName -Destination $dest -Force
        }
        # While the desktop is still there.
        Write-Step 50 80 4000 'Preparing the widgets'
        Invoke-WidgetPreparation $next
        Write-Step 80 97 2500 'Changing over'
        if (-not $TestOnly) {
            $wasRunning = @(Get-InstallProcesses $Directory | Where-Object ProcessName -eq 'glaze-core').Count -gt 0
            Invoke-GlazeRestore $Directory -KeepDesktop
            $stopped = $wasRunning
        }
        Stop-InstallProcesses $Directory
        # Same-volume renames keep the old installation intact until commit.
        Move-Installation $Directory $backup
        $moved = $true
        Move-Installation $next $Directory
        $swapped = $true
        if (-not $TestOnly) {
            Set-ItemProperty -LiteralPath $key -Name DisplayVersion -Value $GlazeVersion
        }
        # What an earlier update could not remove, because a program was still running from it.
        foreach ($left in Get-ChildItem -LiteralPath $parent -Directory -Force -Filter '.glaze-update-*') {
            if ($left.FullName -eq $work -or (Test-Path -LiteralPath "$($left.FullName)\keep")) { continue }
            try { Assert-PlainTree $left.FullName; Remove-DirectoryWithRetry $left.FullName 1 } catch { }
        }
    } catch {
        $failure = $_
        try {
            if ($swapped) {
                Move-Installation $Directory $next
                $swapped = $false
            }
            if ($moved) {
                Move-Installation $backup $Directory
                $moved = $false
            }
        } catch {
            $cleanup = $false
            New-Item -ItemType File -Path "$work\keep" -Force | Out-Null
            throw "Could not roll back the update. The previous files were preserved at $backup. $_"
        }
        if ($stopped) {
            try { Start-Process -FilePath "$Directory\glaze-core.exe" -WorkingDirectory $Directory }
            catch { Write-Warning "Could not restart Glaze after rollback: $($_.Exception.Message)" }
        }
        throw $failure
    } finally {
        if ($cleanup -and (Test-Path -LiteralPath $work)) {
            $work = Assert-ChildPath $work $parent
            Assert-PlainTree $work
            try { Remove-DirectoryWithRetry $work }
            catch { Write-Warning "Could not remove temporary update folder ${work}: $($_.Exception.Message)" }
        }
    }
}
