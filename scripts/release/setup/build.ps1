# Use the Windows .NET Framework toolchain. No bootstrapper or .NET SDK on the user's PC.
function New-GlazeExecutable([string]$Output, [string]$Resource, [string]$Version, [switch]$Updater) {
    $compiler = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
    $meta = Join-Path ([IO.Path]::GetTempPath()) ("glaze-" + [guid]::NewGuid().ToString('N') + '.cs')
    try {
        $title = if ($Updater) { 'Glaze Updates' } else { 'Glaze Setup' }
        @"
using System.Reflection;
[assembly: AssemblyVersion("$Version.0")]
[assembly: AssemblyFileVersion("$Version.0")]
[assembly: AssemblyTitle("$title")]
[assembly: AssemblyProduct("Glaze")]
"@ | Set-Content -LiteralPath $meta -Encoding UTF8
        $options = @('/nologo','/target:winexe','/platform:x64','/optimize+',"/out:$Output",
            "/win32icon:$PSScriptRoot\..\..\..\assets\logo\glaze.ico", "/win32manifest:$PSScriptRoot\app.manifest",
            '/reference:System.Windows.Forms.dll','/reference:System.Drawing.dll')
        if ($Updater) {
            $options += @('/define:UPDATER','/reference:System.Net.Http.dll','/reference:System.Web.Extensions.dll',
                "/resource:$Resource,publisher.cer", "$PSScriptRoot\Updates.cs")
        } else {
            $options += @('/reference:System.IO.Compression.dll','/reference:System.IO.Compression.FileSystem.dll',
                "/resource:$Resource,Glaze.zip", "$PSScriptRoot\Installer.cs")
        }
        & $compiler @options "$PSScriptRoot\Window.cs" $meta | Out-Host
        if ($LASTEXITCODE) { throw "Failed to compile $title" }
    } finally {
        Remove-Item -LiteralPath $meta -Force -ErrorAction SilentlyContinue
    }
}

function New-GlazeSetup([string]$Zip, [string]$Certificate, [string]$Version) {
    $name = "GlazeSetup-$Version-x64.exe"
    $exe = Join-Path (Split-Path $Zip -Parent) $name
    New-GlazeExecutable -Output $exe -Resource $Zip -Version $Version
    $hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    $public = New-Object Security.Cryptography.X509Certificates.X509Certificate2 $Certificate
    $signer = Get-Item -LiteralPath "Cert:\CurrentUser\My\$($public.Thumbprint)"
    $key = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($signer)
    if (-not $key) { throw 'The update signer needs an RSA signing key.' }
    try {
        $message = [Text.Encoding]::ASCII.GetBytes($name + [char]10 + $hash)
        $signature = $key.SignData($message, [Security.Cryptography.HashAlgorithmName]::SHA256,
            [Security.Cryptography.RSASignaturePadding]::Pkcs1)
        [IO.File]::WriteAllBytes("$exe.sig", $signature)
        "$hash  $name" | Set-Content -LiteralPath "$exe.sha256" -Encoding ASCII
    } finally { $key.Dispose() }
    Write-Host "Setup $exe ($((Get-Item -LiteralPath $exe).Length) bytes), SHA256 $hash"
}
