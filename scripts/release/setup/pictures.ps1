# Pictures of Setup's and the updater's window in each state, without showing one or changing anything.
#   powershell -STA -NoProfile -ExecutionPolicy Bypass -File setup\pictures.ps1 -Setup GlazeSetup-<version>-x64.exe -Output <folder>
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Output, [double]$Scale = 2)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework
$window = [Reflection.Assembly]::LoadFile((Resolve-Path -LiteralPath $Setup).Path).GetType('Glaze.SetupWindow')
[void](New-Item -ItemType Directory -Path $Output -Force)
$any = [Reflection.BindingFlags]'Instance,Public,NonPublic'
$later = [Func[Threading.Tasks.Task]] { $null }
function Save-Card([string]$Name, [bool]$Large, [scriptblock]$Set) {
    $card = $window.GetConstructors($any)[0].Invoke(@($Name, $false, $Large))
    & $Set $card
    $root = $card.Content
    $card.Content = $null
    [Windows.Documents.TextElement]::SetFontFamily($root, $card.FontFamily)
    $root.Measure([Windows.Size]::new($card.Width, [double]::PositiveInfinity))
    $size = [Windows.Size]::new($card.Width, $root.DesiredSize.Height)
    $root.Arrange([Windows.Rect]::new($size))
    $root.UpdateLayout()
    $picture = [Windows.Media.Imaging.RenderTargetBitmap]::new($size.Width * $Scale, $size.Height * $Scale, 96 * $Scale, 96 * $Scale, [Windows.Media.PixelFormats]::Pbgra32)
    $picture.Render($root)
    $png = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $png.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($picture))
    $file = [IO.File]::Create((Join-Path $Output "$Name.png"))
    try { $png.Save($file) } finally { $file.Dispose() }
}
Save-Card 'install' $true { param($w) $w.Stage('Your desktop, the way you like it',
    'A bar, a dock, widgets and apps that belong together, light on your PC. Glaze is for your Windows account only and starts when you sign in.', 'Install', $later); $w.Offer('Try it first', $later) }
Save-Card 'notice' $false { param($w) $w.Stage('Glaze 0.7.0 is here', 'You have 0.6.15. Your settings stay as they are, and it is done in under a minute.', 'Update', $later)
    $w.BeforeClosing('Later', $null); $w.Page("What's new", 'https://example.com') }
Save-Card 'download' $false { param($w) $w.Working('Updating Glaze', 'From 0.6.15 to 0.7.0. You can keep working.', [Action] {}); $w.Step(0, 'Downloading, 8 of 19 MB', 0, 0); $w.From(0.19) }
Save-Card 'updating' $false { param($w) $w.Working('Updating Glaze', 'From 0.6.15 to 0.7.0. At the end the bars go away for a few seconds.', $null)
    $w.Step(0, 'Comparing with what you have', 0, 0); $w.From(0.62) }
Save-Card 'open' $false { param($w) $w.Stage('Files is still open', 'It may have something to save or files to finish copying. Once it is closed, the update goes on by itself.', 'Show it', $later); $w.Offer('Close anyway', $later) }
Save-Card 'failed' $false { param($w) $w.Stage("The update didn't finish", "Another program is changing the desktop right now (powershell). Wait until it is done, then try again.`nNothing was changed: you still have 0.6.15.", 'Try again', $later) }
Save-Card 'ready' $false { param($w) $w.Working('Glaze 0.7.0 is ready', 'Everything is where you left it.', $null); $w.Step(0, 'Done', 0, 0); $w.From(1) }
Save-Card 'latest' $false { param($w) $w.Stage("You're up to date", 'Glaze 0.7.0 is the newest there is.', 'Done', $null) }
