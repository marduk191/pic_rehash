@echo off
setlocal
cd /d "%~dp0"

if not exist "piccloak.exe" (
    echo ERROR: piccloak.exe not found next to this launcher.
    pause
    exit /b 1
)

"piccloak.exe" %*
