@echo off
rem PicCloak launcher - starts the GUI with no console window.
rem Double-click: relaunches this file in a hidden console so you never see
rem a command window. Set PICLOAK_BG=1 first to run visibly (debugging).
setlocal
if "%PICLOAK_BG%"=="" (
    start "" /min powershell -NoProfile -Command "$env:PICLOAK_BG='1'; Start-Process -FilePath '%~f0' -WindowStyle Hidden"
    exit /b
)
rem PicCloak launcher - always runs the project venv
set "VENV_PY=%~dp0.venv\Scripts\pythonw.exe"
if not exist "%VENV_PY%" (
    echo [PicCloak] venv missing - creating it...
    py -3.12 -m venv "%~dp0.venv" || py -m venv "%~dp0.venv"
    "%~dp0.venv\Scripts\python.exe" -m pip install pillow || uv pip install --python "%~dp0.venv\Scripts\python.exe" --offline pillow
)
start "" "%VENV_PY%" "%~dp0app.py"
