# Used by deploy-local.ps1. Installation owns the shortcut, startup preference,
# profile and uninstall entry. A development build only replaces its payload.
function Get-GlazeInstallDirectory {
    . "$PSScriptRoot\release-common.ps1"
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glaze'
    if (-not (Test-Path -LiteralPath $key)) { return }
    $entry = Get-ItemProperty -LiteralPath $key -Name InstallLocation
    $directory = Assert-ChildPath $entry.InstallLocation (Join-Path $env:LOCALAPPDATA 'Programs')
    $state = Read-InstallState $directory
    if ($state.isolated -or $state.local -ne $env:LOCALAPPDATA -or
        [version]$state.version -lt [version]'0.1.0' -or [version]$state.version -gt [version]$GlazeVersion) {
        throw "Cannot update this Glaze installation: $directory"
    }
    Assert-PlainTree $directory
    return $directory
}

function New-GlazeUpdate([string]$Directory, [string]$From, [string[]]$Only, [string]$Work) {
    . "$PSScriptRoot\release-common.ps1"
    if (-not $Only) {
        # Reuse the installer layout, including themes, effects, native plugin
        # commands, app-local runtimes and the signed Windows identity.
        $root = & "$PSScriptRoot\build-release.ps1" -From $From -OutputDirectory $Work -ForLocalInstall $Directory -StageOnly
        $payload = Join-Path $root 'payload'
        # A local swap leaves omitted release files in place (for example the SDK
        # demos). Preserve their original hashes so the next installer still knows
        # which files it owns and can recognize any local edits.
        $old = Get-Content -LiteralPath "$Directory\release-files.json" -Raw | ConvertFrom-Json
        $next = Get-Content -LiteralPath "$payload\release-files.json" -Raw | ConvertFrom-Json
        $retained = @($old.files | Where-Object {
            $_.path -notin $next.files.path -and
                (Test-Path -LiteralPath (Assert-ChildPath (Join-Path $Directory $_.path) $Directory) -PathType Leaf)
        })
        if ($retained.Count) {
            $next.files += $retained
            Write-JsonFile "$payload\release-files.json" $next
        }
        # Only a full update advances the installed version. Keep the user's
        # identity ownership, shortcut and profile paths in their local record.
        $state = Read-InstallState $Directory
        if ($state.version -ne $GlazeVersion) {
            $state.version = $GlazeVersion
            $state | ConvertTo-Json | Set-Content -LiteralPath "$payload\glaze-install.json" -Encoding UTF8
        }
        return $payload
    }

    $payload = Join-Path $Work 'payload'
    $inventory = Get-Content -LiteralPath "$Directory\release-files.json" -Raw | ConvertFrom-Json
    foreach ($name in $Only) {
        $files = switch ($name) {
            'weather' { 'plugins\weather\weather.exe' }
            'rss' { 'plugins\rss\rss.exe' }
            'glaze-styler' { 'glaze-styler.exe'; 'glaze_app_styler.dll' }
            default { "$name.exe" }
        }
        foreach ($file in $files) {
            $entry = @($inventory.files | Where-Object path -eq $file)
            if ($entry.Count -ne 1) { throw "Missing or ambiguous installed file: $file. Run a full deployment." }
            $target = Assert-ChildPath (Join-Path $payload $file) $payload
            New-Item -ItemType Directory -Force -Path (Split-Path $target -Parent) | Out-Null
            Copy-Item -LiteralPath (Join-Path $From (Split-Path $file -Leaf)) -Destination $target
            $entry[0].sha256 = (Get-FileHash -LiteralPath $target).Hash
        }
    }
    $inventory | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath "$payload\release-files.json" -Encoding UTF8
    return $payload
}

# Same-volume renames let a running Studio finish on its old image. Keep the
# originals until the entire swap, including any identity change, succeeds.
function Install-GlazeUpdate([string]$Directory, [string]$Payload, [string]$Work) {
    . "$PSScriptRoot\release-common.ps1"
    $backup = Join-Path $Work 'previous'
    $changed = [Collections.Generic.List[string]]::new()
    try {
        foreach ($source in Get-ChildItem -LiteralPath $Payload -File -Recurse) {
            $relative = $source.FullName.Substring($Payload.Length + 1)
            $target = Join-Path $Directory $relative
            $saved = Join-Path $backup $relative
            if (Test-Path -LiteralPath $target -PathType Container) {
                throw "Expected a file but found a directory: $target"
            }
            if (Test-Path -LiteralPath $target -PathType Leaf) {
                if ((Get-FileHash -LiteralPath $source.FullName).Hash -eq (Get-FileHash -LiteralPath $target).Hash) {
                    continue
                }
                New-Item -ItemType Directory -Path (Split-Path $saved -Parent) -Force | Out-Null
                Move-Item -LiteralPath $target -Destination $saved
            } else {
                New-Item -ItemType Directory -Path (Split-Path $target -Parent) -Force | Out-Null
            }
            $changed.Add($relative)
            Move-Item -LiteralPath $source.FullName -Destination $target
        }
        if (Test-Path -LiteralPath "$Payload\identity") {
            & "$PSScriptRoot\..\package\register.ps1" -PackagePath "$Directory\identity\glaze.Desktop.msix" -ExternalLocation $Directory -Development
        }
        if ($changed.Contains('glaze-install.json') -and $Directory -eq (Get-GlazeInstallDirectory)) {
            $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glaze'
            Set-ItemProperty -LiteralPath $key -Name DisplayVersion -Value $GlazeVersion
        }
    } catch {
        foreach ($relative in $changed) {
            $target = Join-Path $Directory $relative
            $saved = Join-Path $backup $relative
            if (Test-Path -LiteralPath $target -PathType Leaf) { Move-Item -LiteralPath $target -Destination (Join-Path $Payload $relative) }
            if (Test-Path -LiteralPath $saved -PathType Leaf) { Move-Item -LiteralPath $saved -Destination $target }
        }
        throw
    }
    Write-Host "Updated $($changed.Count) files in $Directory"
}
