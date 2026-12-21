# Finite destructive-path/integrity checks against a disposable extracted release.
param(
    [Parameter(Mandatory)][string]$Archive,
    [Parameter(Mandatory)][string]$TestRoot
)
. "$PSScriptRoot\release-common.ps1"
Assert-OrdinaryUser
$TestRoot = Get-FullPath $TestRoot
if (Test-Path -LiteralPath $TestRoot) { throw 'Choose a new test directory.' }
New-Item -ItemType Directory -Path $TestRoot | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path -LiteralPath $Archive).Path, $TestRoot)
$source = Join-Path $TestRoot $GlazeArchiveName
$profile = Join-Path $TestRoot 'profile'
$install = Join-Path $profile 'Local\Programs\Glaze'
function Must-Refuse([scriptblock]$Action, [string]$Name) {
    $refused = $false
    try { & $Action } catch { $refused = $true; Write-Host "PASS $Name : $($_.Exception.Message)" }
    if (-not $refused) { throw "Failed to refuse $Name" }
}
Must-Refuse { & "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $profile } 'profile-root installation'
$file = Join-Path $source 'payload\docs\release-test.md'
$original = [IO.File]::ReadAllBytes($file)
try {
    [IO.File]::AppendAllText($file, 'damaged')
    Must-Refuse { & "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install } 'damaged payload'
    if (Test-Path -LiteralPath $install) { throw 'Damaged payload created an install.' }
} finally { [IO.File]::WriteAllBytes($file, $original) }
$data = Join-Path $profile 'Roaming\glaze'
New-Item -ItemType Directory -Path $data -Force | Out-Null
$config = Join-Path $data 'config.json'
$badConfig = [Text.Encoding]::UTF8.GetBytes('{ malformed user config')
[IO.File]::WriteAllBytes($config, $badConfig)
& "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install
if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($config)) -ne [Convert]::ToBase64String($badConfig)) {
    throw 'Installer overwrote malformed user data.'
}
Write-Host 'PASS malformed configuration kept byte for byte'
Set-Content -LiteralPath "$install\local-test.txt" -Value 'local file'
& "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install
if ((Get-Content -LiteralPath "$install\local-test.txt") -ne 'local file' -or
    [Convert]::ToBase64String([IO.File]::ReadAllBytes($config)) -ne [Convert]::ToBase64String($badConfig)) {
    throw 'In-place repair did not preserve data.'
}
$installedDoc = Join-Path $install 'docs\release-test.md'
$docOriginal = [IO.File]::ReadAllBytes($installedDoc)
$docModified = [Text.Encoding]::UTF8.GetBytes("user edited release doc`n")
try {
    [IO.File]::WriteAllBytes($installedDoc, $docModified)
    Must-Refuse { & "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install } 'locally modified tracked file'
    if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($installedDoc)) -ne [Convert]::ToBase64String($docModified) -or
        [Convert]::ToBase64String([IO.File]::ReadAllBytes($config)) -ne [Convert]::ToBase64String($badConfig)) {
        throw 'Refused upgrade did not preserve locally modified content.'
    }
} finally { [IO.File]::WriteAllBytes($installedDoc, $docOriginal) }
$upgradeLock = [IO.File]::OpenRead($installedDoc)
try {
    Must-Refuse { & "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install } 'locked file during in-place upgrade'
    if ((Get-Content -LiteralPath "$install\local-test.txt") -ne 'local file' -or
        -not (Test-Path -LiteralPath "$install\glaze-core.exe" -PathType Leaf) -or
        [Convert]::ToBase64String([IO.File]::ReadAllBytes($config)) -ne [Convert]::ToBase64String($badConfig)) {
        throw 'Failed in-place upgrade did not preserve the existing installation.'
    }
    if (@(Get-ChildItem -LiteralPath (Split-Path $install -Parent) -Filter '.glaze-update-*' -Force).Count) {
        throw 'Failed in-place upgrade left a temporary staging folder behind.'
    }
} finally { $upgradeLock.Dispose() }
$record = Read-InstallState $install
$record.version = '99.0.0'
$record | ConvertTo-Json | Set-Content -LiteralPath "$install\glaze-install.json" -Encoding UTF8
Must-Refuse { & "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install } 'downgrade'
$record.version = $GlazeVersion
$record | ConvertTo-Json | Set-Content -LiteralPath "$install\glaze-install.json" -Encoding UTF8
Write-Host 'PASS in-place repair preserved settings and local files'
# Exercise the same partial update as live.ps1, entirely inside this fixture.
. "$PSScriptRoot\local-update.ps1"
$build = Join-Path $TestRoot 'build'
New-Item -ItemType Directory -Path $build | Out-Null
foreach ($file in 'glaze-shell.exe','weather.exe') { Set-Content -LiteralPath "$build\$file" -Value "updated $file" }
$work = Join-Path $TestRoot 'swap'
$payload = New-GlazeUpdate -Directory $install -From $build -Only @('glaze-shell','weather') -Work $work
$shellHash = (Get-FileHash -LiteralPath "$install\glaze-shell.exe").Hash
$locked = [IO.File]::OpenRead("$install\plugins\weather\weather.exe")
try {
    Must-Refuse { Install-GlazeUpdate $install $payload $work } 'locked plugin during update'
    if ((Get-FileHash -LiteralPath "$install\glaze-shell.exe").Hash -ne $shellHash) { throw 'Failed update changed the shell.' }
} finally { $locked.Dispose() }
Install-GlazeUpdate $install $payload $work
$updated = Get-Content -LiteralPath "$install\release-files.json" -Raw | ConvertFrom-Json
foreach ($file in 'glaze-shell.exe','plugins\weather\weather.exe') {
    $expected = (Get-FileHash -LiteralPath (Join-Path $build (Split-Path $file -Leaf))).Hash
    if ((Get-FileHash -LiteralPath "$install\$file").Hash -ne $expected -or
        ($updated.files | Where-Object path -eq $file).sha256 -ne $expected) { throw "Update missed $file" }
}
Write-Host 'PASS partial update and rollback preserved the installation'
# Exercise the real recovery gate with a controlled command that exits 1. Hide the real
# process inventory only in this test scope; the fixture never invokes real recovery/registry work.
$core = Join-Path $install 'glaze-core.exe'
$savedCore = Join-Path $install 'glaze-core.original.exe'
Move-Item -LiteralPath $core -Destination $savedCore
Add-Type -TypeDefinition 'public static class GlazeRestoreRefusal { public static int Main(string[] args) { return 1; } }' `
    -OutputAssembly $core -OutputType ConsoleApplication
$statePath = Join-Path $install 'glaze-install.json'
$stateBytes = [IO.File]::ReadAllBytes($statePath)
$state = Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json
$state.isolated = $false
$state | ConvertTo-Json | Set-Content -LiteralPath $statePath -Encoding UTF8
function Get-Process { param($Name, $ErrorAction) @(); }
try {
    Must-Refuse { & "$install\uninstall.ps1" -KeepUserData } 'failed restore command'
    if (-not (Test-Path -LiteralPath $config) -or -not (Test-Path -LiteralPath $core)) { throw 'Restore failure deleted files.' }
    Write-Host 'PASS restore exit 1 kept installation and user data'
} finally {
    Remove-Item Function:Get-Process
    [IO.File]::WriteAllBytes($statePath, $stateBytes)
    Remove-Item -LiteralPath $core -Force
    Move-Item -LiteralPath $savedCore -Destination $core
}
function Read-Host { param($Prompt) ''; }
# Legacy helpers are named weather/rss, so shutdown must use executable location, not a
# glaze-* name filter. This helper has no children and does nothing except wait.
$helperExe = Join-Path $install 'fixture-helper.exe'
Add-Type -TypeDefinition 'public static class GlazeLegacyStopFixture { public static void Main() { System.Threading.Thread.Sleep(60000); } }' `
    -OutputAssembly $helperExe -OutputType ConsoleApplication
$helper = Start-Process -FilePath $helperExe -PassThru -WindowStyle Hidden
$null = $helper.Handle
try { & "$install\uninstall.ps1" }
finally { if (-not $helper.HasExited) { $helper.Kill(); $helper.WaitForExit() } }
if ($helper.ExitCode -eq 0) { throw 'Expected the sleeping legacy helper to be stopped.' }
Write-Host 'PASS helper without glaze name stopped by install path'
if ((Test-Path -LiteralPath $install) -or -not (Test-Path -LiteralPath $config)) { throw 'Default uninstall did not preserve settings.' }
Write-Host 'PASS empty deletion answer retained user data'
& "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install
function Read-Host { param($Prompt) 'y'; }
& "$install\uninstall.ps1"
if ((Test-Path -LiteralPath $install) -or (Test-Path -LiteralPath $data)) { throw 'Confirmed uninstall did not remove only the intended data.' }
if (-not (Test-Path -LiteralPath $source)) { throw 'Uninstall touched the extracted source.' }
Write-Host 'PASS explicit deletion removed only Glaze roaming data'
Write-Host 'PASS installer safety checks'
