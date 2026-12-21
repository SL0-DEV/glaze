# Exercise the exact embedded ZIP and updater in disposable directories. No desktop changes.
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
$embedded = $assembly.GetManifestResourceStream('Glaze.zip')
try {
    if ((Get-FileHash -InputStream $embedded).Hash -ne (Get-FileHash -LiteralPath $zip).Hash) {
        throw 'Setup payload and release ZIP differ.'
    }
} finally { $embedded.Dispose() }
$root = $assembly.GetType('Glaze.Installer').GetMethod('Extract', $flags).Invoke($null, @("$TestRoot\setup"))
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
Write-Host 'PASS setup contents, feed selection and signed updates'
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
    & "$root\install.ps1" -Isolated -ProfileRoot $profile -InstallDirectory $install
    if ((Read-InstallState $install).version -ne $GlazeVersion -or !(Test-Path -LiteralPath "$install\GlazeUpdate.exe")) {
        throw 'Upgrade did not install the expected version.'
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
