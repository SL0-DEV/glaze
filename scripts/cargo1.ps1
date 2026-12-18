# One cargo at a time on this PC: runs cargo with the given arguments while holding a
# machine-wide mutex, so builds from different agents and checkouts queue instead of sharing RAM.
#   powershell -NoProfile -File scripts/cargo1.ps1 build --profile live --bin glaze-wallpaper
# Waiting for another build is normal. Never stop someone else's build to jump the queue.
$ErrorActionPreference = "Stop"
# Elevated and ordinary shells share the lock: without this rule an elevated creator shuts
# medium-integrity callers out.
$security = New-Object Security.AccessControl.MutexSecurity
$everyone = New-Object Security.Principal.SecurityIdentifier ([Security.Principal.WellKnownSidType]::WorldSid, $null)
$security.AddAccessRule((New-Object Security.AccessControl.MutexAccessRule ($everyone, 'FullControl', 'Allow')))
$created = $false
$mutex = New-Object Threading.Mutex ($false, 'Global\glaze-one-cargo', [ref]$created, $security)
try {
  # A build killed mid-run abandons the mutex; the next caller still owns it.
  try { [void]$mutex.WaitOne() } catch [Threading.AbandonedMutexException] { }
  # Cargo reports progress on stderr, which is not a failure.
  $ErrorActionPreference = "Continue"
  & cargo @args
  exit $LASTEXITCODE
} finally {
  $mutex.ReleaseMutex()
  $mutex.Dispose()
}
