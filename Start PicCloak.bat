@echo off
setlocal
cd /d "%~dp0"

if not exist "portable_app\piccloak.exe" (
    echo First run: building everything from scratch - a few minutes ...
    echo   needs: cargo on PATH, Python 3.12 at PYBASE - see README.md
    call build_portable_app.bat
    if errorlevel 1 (
        echo ERROR: build failed - see messages above.
        pause
        exit /b 1
    )
)

call "portable_app\Start PicCloak.bat" %*
