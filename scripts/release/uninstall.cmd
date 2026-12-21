@echo off
setlocal
set "script=%~dp0uninstall.ps1"
cd /d "%SystemRoot%" || exit /b 1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%script%" %*
if errorlevel 1 (
  echo Uninstall stopped. Glaze files were kept for recovery. See the error above.
  pause
  exit /b 1
)
pause
