@echo off
rem PicCloak launcher - always runs the project venv
setlocal
set "VENV_PY=%~dp0.venv\Scripts\pythonw.exe"
if not exist "%VENV_PY%" (
    echo [PicCloak] venv missing - creating it...
    py -3.12 -m venv "%~dp0.venv" || py -m venv "%~dp0.venv"
    "%~dp0.venv\Scripts\python.exe" -m pip install pillow || uv pip install --python "%~dp0.venv\Scripts\python.exe" --offline pillow
)
start "" "%VENV_PY%" "%~dp0app.py"
