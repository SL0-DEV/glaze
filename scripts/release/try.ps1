# Glaze from the folder Setup unpacked it to, without installing it: nothing under Apps, no start at
# sign-in, no shortcuts. -End puts the desktop back and deletes what the trial left; with -Keep the
# settings and these files stay, so that Setup can install them.
param(
    [switch]$End,
    [switch]$Keep,
    # A test in a profile of its own: starts, registers and stops nothing.
    [switch]$Isolated,
    [string]$ProfileRoot
)
. "$PSScriptRoot\release-common.ps1"
if ($Isolated) {
    $env:APPDATA = Join-Path $ProfileRoot 'Roaming'
    $env:LOCALAPPDATA = Join-Path $ProfileRoot 'Local'
} else { Assert-OrdinaryUser }
$payload = Get-FullPath (Join-Path $PSScriptRoot 'payload')
$work = Get-FullPath (Split-Path $PSScriptRoot -Parent)
$state = Join-Path $work 'trial.json'
$runOnce = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\RunOnce'

function Start-Trial {
    if (-not $Isolated -and @(Get-Process -Name 'glaze-*' -ErrorAction SilentlyContinue).Count) {
        throw 'Glaze is already running on this PC.'
    }
    # An earlier installation may have left settings: the trial uses them and doesn't delete them.
    $new = @($env:APPDATA, $env:LOCALAPPDATA | ForEach-Object { Join-Path $_ 'glaze' } |
        Where-Object { -not (Test-Path -LiteralPath $_) })
    Write-JsonFile $state @{ new = $new }
    $settings = Join-Path $env:APPDATA 'glaze'
    [void][IO.Directory]::CreateDirectory($settings)
    if (-not (Test-Path -LiteralPath "$settings\config.json")) {
        [IO.File]::WriteAllText("$settings\config.json", '{"wallpaper_enabled":false}' + "`n")
    }
    if ($Isolated) { return }
    # If the PC is turned off meanwhile, the next sign-in ends the trial.
    # -Force on a key that exists would empty it, and other programs have entries there.
    if (-not (Test-Path -LiteralPath $runOnce)) { New-Item -Path $runOnce -Force | Out-Null }
    New-ItemProperty -LiteralPath $runOnce -Name GlazeTrial -PropertyType String -Force -Value (
        'powershell.exe -NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File "' + "$PSScriptRoot\try.ps1" + '" -End') | Out-Null
    foreach ($app in 'glaze-core.exe', 'glaze-studio.exe') {
        Start-Process -FilePath (Join-Path $payload $app) -WorkingDirectory $payload
    }
}

function Stop-Trial {
    if (-not $Isolated) {
        # Restore first: if that fails, everything stays for another try.
        Invoke-GlazeRestore $payload
        # Studio can turn this on, and connect coding agents.
        Invoke-GlazeCommand (Join-Path $payload 'glaze-core.exe') @('--autostart','off') | Out-Host
        Stop-InstallProcesses $payload
        try { Invoke-GlazeCommand (Join-Path $payload 'glaze-ctl.exe') @('disconnect','everything') | Out-Host }
        catch { Write-Warning "Could not disconnect every agent from Glaze. $($_.Exception.Message)" }
        Remove-ItemProperty -LiteralPath $runOnce -Name GlazeTrial -ErrorAction SilentlyContinue
        Remove-EmptyGlazeKeys
    }
    if ($Keep) { return }
    foreach ($folder in (Get-Content -LiteralPath $state -Raw | ConvertFrom-Json).new) {
        $parent = $env:APPDATA, $env:LOCALAPPDATA | Where-Object { (Join-Path $_ 'glaze') -ieq $folder }
        if (-not $parent) { throw "Not a folder of Glaze: $folder" }
        if (Test-Path -LiteralPath $folder) {
            $folder = Assert-ChildPath $folder $parent
            Assert-PlainTree $folder
            Remove-DirectoryWithRetry $folder
        }
    }
    # The folder this script is in, which only Setup makes.
    $temp = [IO.Path]::GetTempPath()
    Set-Location -LiteralPath $temp
    [IO.Directory]::SetCurrentDirectory($temp)
    if ((Split-Path $work -Leaf) -notlike 'GlazeSetup-*') { throw "Not a folder of Setup: $work" }
    Assert-PlainTree $work
    Remove-DirectoryWithRetry $work
}

$action = if ($End) { { Stop-Trial } } else { { Start-Trial } }
if ($Isolated) { & $action } else { Invoke-WithDesktopLock $action }
