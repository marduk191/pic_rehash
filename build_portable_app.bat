@echo off
setlocal
cd /d "%~dp0"

REM ============================================================
REM  build_portable_app.bat - (re)build the distributable folder
REM
REM  After any code change, run this. It rebuilds the Rust app and
REM  refreshes portable_app\ so the folder stays distributable.
REM
REM  First run is slow (~1-2 min): it copies a standalone Python +
REM  torch (~700 MB) into portable_app\python. Later runs are fast
REM  (binary rebuild + copy only).
REM
REM  Config: adjust PYBASE below if your base Python is elsewhere.
REM ============================================================

set "PYBASE=C:\Program Files\Python312"
set "DIST=portable_app"

echo [1/5] Building release binary...
pushd rust
cargo build --release
if errorlevel 1 (
    popd
    echo BUILD FAILED.
    exit /b 1
)
popd

echo [2/5] Standalone Python + torch...
if exist "%DIST%\python\python.exe" (
    echo   Already present - skipping copy.
    goto :after_python
)
if not exist "%PYBASE%\python.exe" (
    echo ERROR: Base Python not found at %PYBASE%.
    echo        Adjust PYBASE at the top, or copy a standalone Python
    echo        into %DIST%\python manually.
    exit /b 1
)
echo   First-time copy - about 700 MB, roughly 1 minute...
call :build_python
:after_python

echo [3/5] Static files...
if not exist "%DIST%\neuralhash" (
    xcopy /E /I /Y /Q neuralhash "%DIST%\neuralhash" >nul
    echo   neuralhash copied.
)
if not exist "%DIST%\piccloak.ico" (
    copy /Y piccloak.ico "%DIST%\" >nul
    echo   icon copied.
)
copy /Y "dist\Start PicCloak.bat" "%DIST%\Start PicCloak.bat" >nul
copy /Y "dist\README.md" "%DIST%\README.md" >nul
echo   launcher + README refreshed.

echo [4/5] Updating binary...
copy /Y rust\target\release\piccloak.exe "%DIST%\" >nul

echo [5/5] Verifying...
set "OK=1"
for %%f in (
    "%DIST%\piccloak.exe"
    "%DIST%\python\python.exe"
    "%DIST%\neuralhash\nnhash_break.py"
    "%DIST%\neuralhash\nnhash_mobilenet3.pth"
    "%DIST%\Start PicCloak.bat"
    "%DIST%\README.md"
) do (
    if not exist "%%f" (
        echo   MISSING: %%f
        set "OK=0"
    )
)
if "%OK%"=="1" (
    echo   All files present.
    echo.
    echo Done.  %DIST%\ is distributable.
    echo   To ship: zip the %DIST% folder.
) else (
    echo   Some files are missing - see above.
    exit /b 1
)
exit /b 0

REM ----------------------------------------------------------
REM  First-time standalone Python + torch copy.
:build_python
if not exist "%DIST%\python" mkdir "%DIST%\python"
copy /Y "%PYBASE%\python.exe" "%DIST%\python\" >nul
copy /Y "%PYBASE%\pythonw.exe" "%DIST%\python\" >nul
copy /Y "%PYBASE%\python3.dll" "%DIST%\python\" >nul
copy /Y "%PYBASE%\python312.dll" "%DIST%\python\" >nul
copy /Y "%PYBASE%\vcruntime140.dll" "%DIST%\python\" >nul
copy /Y "%PYBASE%\vcruntime140_1.dll" "%DIST%\python\" >nul
echo   Copying DLLs (C extensions)...
xcopy /E /I /Y /Q "%PYBASE%\DLLs" "%DIST%\python\DLLs" >nul
echo   Copying standard library...
xcopy /E /I /Y /Q "%PYBASE%\Lib" "%DIST%\python\Lib" >nul
echo   Copying site-packages (torch)...
xcopy /E /I /Y /Q .venv\Lib\site-packages "%DIST%\python\Lib\site-packages" >nul
goto :eof
