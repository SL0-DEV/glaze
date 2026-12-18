# The fast loop for changes judged on the real desktop: builds the `live` profile (Cargo.toml)
# through the one-build lock, then swaps the result in with deploy-local.ps1.
#   powershell -NoProfile -File scripts/live.ps1                         # everything
#   powershell -NoProfile -File scripts/live.ps1 -Only glaze-wallpaper   # one program
#   powershell -NoProfile -File scripts/live.ps1 -Only glaze-shell,glaze-studio
# -Only takes the names deploy-local.ps1 knows. The first deploy on a machine must be a full one.
# $Target is kept between runs: a wiped target directory is a cold build of every dependency.
# Shipped builds and performance measurements use the `release` profile instead.
param(
  [string[]]$Only,
  [string]$Target = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "C:\glaze-targets\main" }),
  [switch]$NoDeploy
)
$ErrorActionPreference = "Stop"
# `powershell -File` passes "a,b" as one string.
$Only = @($Only | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
# Programs whose package is named differently.
$packages = @{ "glaze-styler" = "glaze-app-styler"; "weather" = "glaze-plugin-weather"; "rss" = "glaze-plugin-rss" }
# Always an array: splatting a lone string would pass it one character at a time.
$selection = @(if ($Only) {
  foreach ($name in $Only) { "-p"; if ($packages[$name]) { $packages[$name] } else { $name } }
} else { "--workspace" })

$env:CARGO_TARGET_DIR = $Target
$started = Get-Date
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
  & "$PSScriptRoot\cargo1.ps1" build --profile live @selection
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
} finally { Pop-Location }
Write-Host ("Built in {0:N0} s" -f ((Get-Date) - $started).TotalSeconds)
if ($NoDeploy) { return }
& "$PSScriptRoot\deploy-local.ps1" -From (Join-Path $Target "live") -Only $Only
