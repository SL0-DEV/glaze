# Glaze Phase 3 compatibility runner (docs/compatibility.md).
#
# Read-only (`-Mode observe`) by default: inspects only Glaze's public local status
# (game-activity.json, Local\glaze.wallpaper.status.v1, and glaze-shell bar windows).
#
# Opt-in synthetic test (`-Mode synthetic`): acquires %LOCALAPPDATA%\Temp\glaze-tools\desktop.lock,
# opens one harmless owned native window (ordinary windowed -> foreground borderless fullscreen
# -> ordinary windowed -> exit), restores prior foreground focus, and emits machine-readable JSON.
#
# Safety contract:
# - Never simulates mouse/keyboard input.
# - Never modifies Windows settings, Glaze config, services, security, or other apps.
# - Never inspects or interacts with third-party or anti-cheat protected processes.
#
# Exit codes: 0=pass, 1=fail, 2=inconclusive, 3=error.

param(
    [ValidateSet('observe', 'synthetic')]
    [string]$Mode = 'observe',

    [ValidateSet('game-fullscreen', 'ordinary-app', 'snapshot')]
    [string]$Scenario = 'game-fullscreen',

    [ValidateRange(0, 600)]
    [int]$DurationSeconds = 30,

    [ValidateRange(100, 2000)]
    [int]$IntervalMs = 250,

    [ValidateRange(0, 12)]
    [int]$HoldSeconds = 0,

    [int]$Monitor = -1,

    [ValidatePattern('^[a-zA-Z0-9._-]*$')]
    [string]$Label = '',

    [string]$Output = '',

    [string]$Executable = '',

    [switch]$Build,

    [ValidateSet('debug', 'live', 'release')]
    [string]$Profile = 'debug',

    [string]$Target = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'C:\glaze-targets\main' }),

    [ValidateRange(1, 300)]
    [int]$LockTimeoutSeconds = 30
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent

function Resolve-CompatibilityExecutable {
    param(
        [string]$ExplicitPath,
        [string]$TargetDir,
        [string]$BuildProfile,
        [bool]$ShouldBuild
    )

    if ($ExplicitPath) {
        if (-not (Test-Path -LiteralPath $ExplicitPath)) {
            throw "Compatibility executable not found: $ExplicitPath"
        }
        return (Resolve-Path -LiteralPath $ExplicitPath).Path
    }

    $profileDir = switch ($BuildProfile) {
        'debug' { 'debug' }
        'live' { 'live' }
        'release' { 'release' }
    }
    $resolvedTarget = [IO.Path]::GetFullPath($TargetDir)
    $candidate = Join-Path $resolvedTarget "$profileDir\examples\compatibility.exe"

    if ($ShouldBuild) {
        $cargo1 = Join-Path $repoRoot 'scripts\cargo1.ps1'
        if (-not (Test-Path -LiteralPath $cargo1)) {
            throw "Missing workspace cargo wrapper: $cargo1"
        }
        $buildArgs = @('build', '-p', 'glaze-core', '--example', 'compatibility')
        if ($BuildProfile -eq 'release') {
            $buildArgs += '--release'
        } elseif ($BuildProfile -eq 'live') {
            $buildArgs += @('--profile', 'live')
        }
        $oldTarget = $env:CARGO_TARGET_DIR
        Push-Location -LiteralPath $repoRoot
        try {
            $env:CARGO_TARGET_DIR = $resolvedTarget
            $oldPref = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            try {
                & $cargo1 @buildArgs
                $buildCode = $LASTEXITCODE
            } finally {
                $ErrorActionPreference = $oldPref
            }
            if ($buildCode -ne 0) {
                throw "Failed to build compatibility example (exit $buildCode)"
            }
        } finally {
            $env:CARGO_TARGET_DIR = $oldTarget
            Pop-Location
        }
    }

    if (Test-Path -LiteralPath $candidate) {
        return $candidate
    }

    $fallback = Join-Path $repoRoot "target\$profileDir\examples\compatibility.exe"
    if (Test-Path -LiteralPath $fallback) {
        return $fallback
    }

    throw "Compatibility executable not found at '$candidate' or '$fallback'. Pass -Build or build with: powershell -NoProfile -File scripts/cargo1.ps1 build -p glaze-core --example compatibility"
}

$exePath = Resolve-CompatibilityExecutable -ExplicitPath $Executable -TargetDir $Target -BuildProfile $Profile -ShouldBuild:$Build.IsPresent

$cliArgs = [Collections.Generic.List[string]]::new()
$cliArgs.Add($Mode)

if ($Mode -eq 'synthetic') {
    $cliArgs.Add('--lock-held')
    if ($Monitor -ge 0) {
        $cliArgs.Add('--monitor')
        $cliArgs.Add([string]$Monitor)
    }
    if ($HoldSeconds -gt 0) {
        $cliArgs.Add('--hold-secs')
        $cliArgs.Add([string]$HoldSeconds)
    }
} else {
    $cliArgs.Add('--scenario')
    $cliArgs.Add($Scenario)
    if ($Scenario -ne 'snapshot') {
        $cliArgs.Add('--duration-secs')
        $cliArgs.Add([string]$DurationSeconds)
        $cliArgs.Add('--interval-ms')
        $cliArgs.Add([string]$IntervalMs)
    }
}

if ($Label) {
    $cliArgs.Add('--label')
    $cliArgs.Add($Label)
}
if ($Output) {
    $cliArgs.Add('--output')
    $cliArgs.Add([IO.Path]::GetFullPath($Output))
}

$lockPath = Join-Path $env:LOCALAPPDATA 'Temp\glaze-tools\desktop.lock'
$lockAcquired = $false

try {
    if ($Mode -eq 'synthetic') {
        $lockParent = Split-Path -Parent $lockPath
        New-Item -ItemType Directory -Path $lockParent -Force | Out-Null
        $deadline = (Get-Date).AddSeconds($LockTimeoutSeconds)
        while (-not $lockAcquired) {
            try {
                New-Item -ItemType Directory -Path $lockPath -ErrorAction Stop | Out-Null
                $lockAcquired = $true
            } catch {
                if (-not (Test-Path -LiteralPath $lockPath) -or (Get-Date) -gt $deadline) {
                    throw "Timed out waiting for desktop lock: $lockPath"
                }
                Start-Sleep -Milliseconds 250
            }
        }
    }

    $oldPref = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $exePath @cliArgs
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $oldPref
    }
} finally {
    if ($lockAcquired) {
        # Delete only our empty lock directory; never recursively delete desktop files.
        try {
            [IO.Directory]::Delete($lockPath)
        } catch {
            [Console]::Error.WriteLine("Warning: could not remove desktop lock '$lockPath': $_")
        }
    }
}

exit $exitCode
