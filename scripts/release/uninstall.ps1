param(
    # Explicit automation keeps data. Interactive removal still requires a separate yes answer.
    [switch]$KeepUserData
)
. "$PSScriptRoot\release-common.ps1"
$directory = Get-FullPath $PSScriptRoot
$state = Read-InstallState $directory
if (-not $state.isolated) { Assert-OrdinaryUser }
$parent = if ($state.isolated) { $state.profileRoot } else { Join-Path $env:LOCALAPPDATA 'Programs' }
$directory = Assert-ChildPath $directory $parent
Assert-PlainTree $directory
if ($state.isolated) {
    $env:APPDATA = $state.roaming
    $env:LOCALAPPDATA = $state.local
}

function Uninstall-Glaze {
    if (-not $state.isolated) {
        $other = @(Get-Process -Name 'glaze-*' -ErrorAction SilentlyContinue | Where-Object {
            -not $_.Path -or -not $_.Path.StartsWith($directory + '\', [StringComparison]::OrdinalIgnoreCase)
        })
        if ($other.Count) { throw 'Another Glaze installation is running. Quit it before uninstalling this copy.' }
        # Restore first. Do not unregister, kill or delete anything if recovery fails.
        Invoke-GlazeRestore $directory
        Invoke-GlazeCommand (Join-Path $directory 'glaze-core.exe') @('--autostart','off') | Out-Host
    }
    Stop-InstallProcesses $directory
    if (-not $state.isolated) {
        $installed = @(Get-AppxPackage -Name 'glaze.Desktop')
        if ($installed.Count) {
            [Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType = WindowsRuntime] | Out-Null
            $manager = New-Object Windows.Management.Deployment.PackageManager
            foreach ($item in $installed) {
                $package = $manager.FindPackageForUser('', $item.PackageFullName)
                if ($package -and $package.EffectiveExternalLocation -and $package.EffectiveExternalLocation.Path -and
                    (Get-FullPath $package.EffectiveExternalLocation.Path) -eq $directory) {
                    & "$directory\identity\unregister.ps1" -AppDirectory $directory -WindowsRestored
                    break
                }
            }
        }
        if ($state.shortcut -and (Test-Path -LiteralPath $state.shortcut)) {
            $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($state.shortcut)
            if ($shortcut.TargetPath -and (Get-FullPath $shortcut.TargetPath) -eq (Join-Path $directory 'glaze-studio.exe')) {
                Remove-Item -LiteralPath $state.shortcut -Force
            }
        }
        if ($state.certificateImported -and $state.certificate) {
            # Remove only the exact leaf this install added, after its package is gone.
            if (-not @(Get-AppxPackage -Name 'glaze.Desktop').Count) {
                Remove-Item -LiteralPath "Cert:\CurrentUser\TrustedPeople\$($state.certificate)" -Force -ErrorAction SilentlyContinue
            }
        }
    }
    $data = Join-Path $env:APPDATA 'glaze'
    if (-not $KeepUserData -and (Test-Path -LiteralPath $data)) {
        $answer = ''
        try {
            $answer = Read-Host "Delete your Glaze settings, themes and plugin data at $data ? [y/N]"
        } catch [System.InvalidOperationException] {
            Write-Host "Non-interactive session: keeping user data at $data."
        }
        if ($answer -ceq 'y' -or $answer -ceq 'yes') {
            $data = Assert-ChildPath $data $env:APPDATA
            Assert-PlainTree $data
            Remove-DirectoryWithRetry $data
        }
    }
    if (-not $state.isolated) {
        $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glaze'
        $entry = Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue
        if ($entry -and ($entry.PSObject.Properties.Name -contains 'InstallLocation') -and
            $entry.InstallLocation -and (Get-FullPath $entry.InstallLocation) -eq $directory) {
            Remove-Item -LiteralPath $key -Recurse -Force
        }
    }
    # Keep local journals/caches too: a failed or interrupted restore must remain recoverable.
    $temp = [IO.Path]::GetTempPath()
    $prefix = $directory + '\'
    $osDir = Get-FullPath ([IO.Directory]::GetCurrentDirectory())
    if ($osDir -ieq $directory -or $osDir.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        [IO.Directory]::SetCurrentDirectory($temp)
    }
    if ($PWD.Provider.Name -eq 'FileSystem') {
        $psDir = Get-FullPath $PWD.ProviderPath
        if ($psDir -ieq $directory -or $psDir.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            Set-Location -LiteralPath $temp
        }
    }
    Remove-DirectoryWithRetry $directory
    Write-Host 'Glaze uninstalled. User data was kept unless you explicitly chose to delete it.'
}

if ($state.isolated) {
    Uninstall-Glaze
} else {
    Invoke-WithDesktopLock { Uninstall-Glaze }
}
