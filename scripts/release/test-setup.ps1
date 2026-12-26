# Exercise the exact embedded release and updater in disposable directories. No desktop changes.
param(
    [Parameter(Mandatory)][string]$TestRoot,
    [string]$Distribution,
    [string]$PreviousArchive,
    [switch]$CheckGitHub
)
. "$PSScriptRoot\release-common.ps1"
Assert-OrdinaryUser
if (-not $Distribution) { $Distribution = Join-Path $PSScriptRoot '..\..\dist' }
$TestRoot = Get-FullPath $TestRoot
New-Item -ItemType Directory -Path $TestRoot -ErrorAction Stop | Out-Null
$exe = (Resolve-Path -LiteralPath "$Distribution\GlazeSetup-$GlazeVersion-x64.exe").Path
$zip = (Resolve-Path -LiteralPath "$Distribution\$GlazeArchiveName.zip").Path
foreach ($asset in $exe, $zip) {
    $sha = (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash
    if ((Get-Content -LiteralPath "$asset.sha256" -Raw).Trim() -ne "$sha  $(Split-Path $asset -Leaf)") {
        throw "Checksum mismatch for $asset"
    }
}
$flags = [Reflection.BindingFlags]'NonPublic,Static'
$assembly = [Reflection.Assembly]::LoadFile($exe)
$root = $assembly.GetType('Glaze.Installer').GetMethod('Extract', $flags).Invoke($null, @("$TestRoot\setup"))
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead($zip)
try {
    foreach ($entry in $archive.Entries) {
        $stream = $entry.Open()
        try { $sha = (Get-FileHash -InputStream $stream).Hash } finally { $stream.Dispose() }
        $unpacked = "$TestRoot\setup\" + $entry.FullName.Replace('/', '\')
        if ((Get-FileHash -LiteralPath $unpacked).Hash -ne $sha) { throw "Setup and the release ZIP differ: $($entry.FullName)" }
    }
    if (@(Get-ChildItem -LiteralPath "$TestRoot\setup" -Recurse -File).Count -ne $archive.Entries.Count) { throw 'Setup and the release ZIP hold different files.' }
} finally { $archive.Dispose() }
if (-not (Test-Path -LiteralPath "$root\install.ps1")) { throw 'Setup did not unpack an installer.' }
$update = [Reflection.Assembly]::LoadFile("$root\payload\GlazeUpdate.exe").GetType('Glaze.Updates')
$verify = $update.GetMethod('Verify', $flags)
$latest = $update.GetMethod('Latest', $flags)
$signature = [IO.File]::ReadAllBytes("$exe.sig")
$file = [IO.File]::OpenRead($exe)
try {
    if (-not $verify.Invoke($null, @($file, [version]$GlazeVersion, $signature))) { throw 'Invalid update signature.' }
    $file.Position = 0
    if ($verify.Invoke($null, @($file, [version]'99.0.0', $signature))) { throw 'Accepted a relabelled installer.' }
    $file.Position = 0
    $signature[0] = $signature[0] -bxor 1
    if ($verify.Invoke($null, @($file, [version]$GlazeVersion, $signature))) { throw 'Accepted a corrupted signature.' }
    $file.Position = 0
    $emptySignature = [byte[]]::new(0)
    if ($verify.Invoke($null, @($file, [version]$GlazeVersion, $emptySignature))) { throw 'Accepted an empty signature.' }
} finally { $file.Dispose() }
if ($latest.Invoke($null, @('null', [version]'0.1.2')) -ne [version]'0.1.2') { throw 'Accepted a null release feed.' }
$assets = @(foreach ($path in $exe, "$exe.sig") {
    @{ name = (Split-Path $path -Leaf); state = 'uploaded'; size = (Get-Item -LiteralPath $path).Length }
})
$release = @{tag_name="v$GlazeVersion"; prerelease=$true; draft=$false; assets=$assets}
function Find-Update([version]$Current) {
    $feed = ConvertTo-Json -InputObject @($release) -Depth 5
    $latest.Invoke($null, @($feed.psobject.BaseObject, $Current))
}
if ((Find-Update '0.1.2') -ne [version]$GlazeVersion -or (Find-Update '0.10.0') -ne [version]'0.10.0') { throw 'Bad update selection.' }
$release.draft = $true
if ((Find-Update '0.1.2') -ne [version]'0.1.2') { throw 'Selected a draft.' }
$release.draft = $false
$release.assets = @($assets[0])
if ((Find-Update '0.1.2') -ne [version]'0.1.2') { throw 'Selected a release without a signature.' }
$failing = "$TestRoot\it's failing"
New-Item -ItemType Directory -Path $failing | Out-Null
[IO.File]::WriteAllText("$failing\install.ps1", "throw 'Plain words.'")
$message = ''
try { $assembly.GetType('Glaze.Installer').GetMethod('Install', $flags).Invoke($null, @($failing.psobject.BaseObject, $null)) }
catch { $message = $_.Exception.GetBaseException().Message }
if ($message -ne 'Plain words.') { throw "Setup shows a failure badly: $message" }
$downloads = "$TestRoot\downloads"
New-Item -ItemType Directory -Path $downloads | Out-Null
foreach ($name in 'GlazeSetup-0.9.0-x64.exe', 'GlazeSetup-1.0.0-x64.exe', 'GlazeSetup-1.1.0-x64.exe', 'GlazeSetup-1.1.0-x64.exe.0a.part', 'later.txt') {
    [IO.File]::WriteAllText("$downloads\$name", '')
}
$update.GetMethod('Tidy', $flags).Invoke($null, @($downloads.psobject.BaseObject, [version]'1.0.0'))
if (((Get-ChildItem -LiteralPath $downloads).Name -join ' ') -ne 'GlazeSetup-1.1.0-x64.exe later.txt') { throw 'The updater must delete the downloads that are done, and only those.' }
$temp = "$TestRoot\temp"
$old, $new = 1..2 | ForEach-Object { "$temp\GlazeSetup-" + [guid]::NewGuid().ToString('N') }
foreach ($folder in $old, $new, "$temp\GlazeSetup-mine") { New-Item -ItemType Directory -Path "$folder\files" -Force | Out-Null }
foreach ($folder in $old, "$temp\GlazeSetup-mine") { [IO.Directory]::SetCreationTimeUtc($folder, [datetime]::UtcNow.AddDays(-2)) }
$assembly.GetType('Glaze.Installer').GetMethod('Tidy', $flags).Invoke($null, @($temp.psobject.BaseObject, [datetime]::UtcNow))
if ((Test-Path -LiteralPath $old) -or -not (Test-Path -LiteralPath $new) -or -not (Test-Path -LiteralPath "$temp\GlazeSetup-mine")) { throw 'Setup must delete its own old folders, and only those.' }
Write-Host 'PASS setup contents, feed selection and signed updates'
# A trial, in a profile that already has caches of an earlier Glaze but no settings.
$trial = Join-Path $TestRoot 'trial'
$caches = "$trial\Local\glaze"
$settings = "$trial\Roaming\glaze"
New-Item -ItemType Directory -Path $caches | Out-Null
[IO.File]::WriteAllText("$caches\old.txt", 'old')
$unpacked = $assembly.GetType('Glaze.Installer').GetMethod('Extract', $flags).Invoke($null, @("$trial\GlazeSetup-test"))
function Invoke-Trial([string[]]$Options) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$unpacked\try.ps1" -Isolated -ProfileRoot $trial @Options
    if ($LASTEXITCODE) { throw "try.ps1 $Options failed." }
}
Invoke-Trial @()
if (-not (Test-Path -LiteralPath "$settings\config.json")) { throw 'A trial must start with settings.' }
Invoke-Trial '-End', '-Keep'
if (-not (Test-Path -LiteralPath "$settings\config.json") -or -not (Test-Path -LiteralPath $unpacked)) { throw 'Keeping a trial deleted it.' }
Invoke-Trial '-End'
if ((Test-Path -LiteralPath $settings) -or (Test-Path -LiteralPath "$trial\GlazeSetup-test") -or
    [IO.File]::ReadAllText("$caches\old.txt") -ne 'old') { throw 'A trial must leave exactly what was there before.' }
Write-Host 'PASS a trial leaves what was there before'
if ($CheckGitHub) {
    # A PowerShell-hosted assembly may negotiate a different protocol than the actual EXE.
    $check = Start-Process -FilePath "$root\payload\GlazeUpdate.exe" -WindowStyle Hidden -Wait -PassThru `
        -ArgumentList '--background','--check-only'
    if ($check.ExitCode -ne 0) { throw "Standalone GitHub update check failed ($($check.ExitCode))." }
    Write-Host 'PASS standalone updater read the GitHub release feed'
}
if ($PreviousArchive) {
    $profile = Join-Path $TestRoot 'profile'
    $install = Join-Path $profile 'Local\Programs\Glaze'
    $old = Join-Path $TestRoot 'old'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path -LiteralPath $PreviousArchive).Path, $old)
    $source = (Get-ChildItem -LiteralPath $old -Directory | Select-Object -First 1).FullName
    & "$source\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install
    $previous = (Read-InstallState $install).version
    # Setup, and then the update itself, close an open app: here the previous version's Calculator,
    # which also starts when the desktop this runs on has one open.
    $apps = [Activator]::CreateInstance($assembly.GetType('Glaze.OpenApps'), [object[]]@($install.psobject.BaseObject))
    function Invoke-Apps([string]$Method, [object[]]$Arguments = @()) { $apps.GetType().GetMethod($Method).Invoke($apps, $Arguments) }
    function Start-Calculator {
        $mine = $env:APPDATA, $env:LOCALAPPDATA
        $env:APPDATA, $env:LOCALAPPDATA = "$profile\Roaming", "$profile\Local"
        try { $app = Start-Process -FilePath "$install\glaze-calculator.exe" -ArgumentList '--inactive' -PassThru }
        finally { $env:APPDATA, $env:LOCALAPPDATA = $mine }
        $null = $app.Handle
        for ($i = 0; $i -lt 150 -and !$app.HasExited -and $app.MainWindowHandle -eq 0; $i++) { Start-Sleep -Milliseconds 200; $app.Refresh() }
        $app
    }
    $app = Start-Calculator
    try {
        if ((Invoke-Apps 'Names') -ne 'Calculator') { throw 'Setup did not see the open app.' }
        if ((Invoke-Apps 'Close' 15000) -ne '' -or !$app.WaitForExit(1000) -or $app.ExitCode -ne 0) { throw 'Setup did not close the app cleanly.' }
    } finally { if (!$app.HasExited) { $app.Kill() } }
    Write-Host 'PASS Setup closes an open app before the update'
    $data = "$profile\Roaming\glaze"
    $settings = @{'studio.json'='{"first_run_done":true}';'bars.json'='{"dock":{"enabled":true}}';'widgets.json'='{"version":2,"instances":[]}'}
    foreach ($name in $settings.Keys) { [IO.File]::WriteAllText("$data\$name", $settings[$name]) }
    $customTheme = "$data\themes\custom\theme.json"
    New-Item -ItemType Directory -Path (Split-Path $customTheme -Parent) -Force | Out-Null
    $customThemeBody = '{"name":"Custom Theme"}'
    [IO.File]::WriteAllText($customTheme, $customThemeBody)
    $localNote = "$install\local-note.txt"
    [IO.File]::WriteAllText($localNote, 'keep local note')
    $installedDoc = "$install\docs\release-test.md"
    $originalDoc = [IO.File]::ReadAllBytes($installedDoc)
    $editedDoc = [Text.Encoding]::UTF8.GetBytes("user edited doc`n")
    try {
        [IO.File]::WriteAllBytes($installedDoc, $editedDoc)
        $refused = $false
        try { & "$root\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install } catch { $refused = $true }
        if (-not $refused) { throw 'Upgrade overwrote a locally modified shipped file.' }
        if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($installedDoc)) -ne [Convert]::ToBase64String($editedDoc)) {
            throw 'Refused upgrade changed the locally modified shipped file.'
        }
    } finally { [IO.File]::WriteAllBytes($installedDoc, $originalDoc) }
    # A program started from an older Glaze's dock has its folder as its own, and the app is open again.
    $holder = Start-Process -FilePath "$env:SystemRoot\System32\ping.exe" -ArgumentList '-n','600','127.0.0.1' -WorkingDirectory $install -WindowStyle Hidden -PassThru
    $app = Start-Calculator
    try {
        & "$root\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install
        if ($holder.HasExited) { throw 'The program that held the folder ended during the test.' }
        if (!$app.WaitForExit(1000) -or $app.ExitCode -ne 0) { throw 'The update did not close the app cleanly.' }
    } finally { foreach ($process in $holder, $app) { if (!$process.HasExited) { $process.Kill() } } }
    if (Get-ChildItem -LiteralPath (Split-Path $install -Parent) -Force -Filter '.glaze-update-*') { throw 'The update left files behind.' }
    Write-Host 'PASS an update closes what is open and replaces a folder that is in use'
    if ((Read-InstallState $install).version -ne $GlazeVersion -or !(Test-Path -LiteralPath "$install\GlazeUpdate.exe")) {
        throw 'Upgrade did not install the expected version.'
    }
    foreach ($name in $GlazeApps.ForEach({ "$_.exe" }) + 'glaze_apps.dll') {
        if ((Get-FileHash -LiteralPath "$install\$name").Hash -ne (Get-FileHash -LiteralPath "$root\payload\$name").Hash) {
            throw "Upgrade did not install $name"
        }
    }
    foreach ($former in $GlazeFormerApps) {
        if (Test-Path -LiteralPath "$install\$former") { throw "The former $former is still installed." }
    }
    foreach ($name in $settings.Keys) {
        if ([IO.File]::ReadAllText("$data\$name") -ne $settings[$name]) { throw "Upgrade changed $name" }
    }
    if ([IO.File]::ReadAllText($customTheme) -ne $customThemeBody -or [IO.File]::ReadAllText($localNote) -ne 'keep local note') {
        throw 'Upgrade did not preserve user theme or local file.'
    }
    Write-Host "PASS upgrade from $previous to $GlazeVersion preserved Studio, widget, bar, theme and local files"
    & "$install\uninstall.ps1" -KeepUserData
}
