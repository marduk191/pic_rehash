@echo off
setlocal
cd /d "%~dp0"

REM ============================================================
REM  build_portable_app.bat - (re)build the distributable folder
REM
REM  After any code change, run this. It rebuilds the Rust app and
REM  refreshes portable_app\ so the folder stays distributable.
REM
REM  First run is slow: it copies a standalone Python into
REM  portable_app\python and installs torch/numpy/pillow into it
REM  (uv if present, pip otherwise). Later runs are fast - everything
REM  is skipped when already present. The project .venv is NOT needed.
REM
REM  Config: adjust PYBASE below if your base Python is elsewhere.
REM ============================================================

set "PYBASE=C:\Program Files\Python312"
set "DIST=portable_app"
REM  NeuralHash model sources (Apple model via the community ONNX mirror).
set "NNURL=https://huggingface.co/spaces/akhaliq/AppleNeuralHash2ONNX/resolve/b8b8a365c2da6a8be3652177bb6760c14cba72fa"

REM  Hermetic portable python: a stray host PYTHONPATH/PYTHONHOME makes the
REM  bundled interpreter import the WRONG site-packages (broken numpy/torch).
set "PYTHONPATH="
set "PYTHONHOME="
set "PYTHONNOUSERSITE=1"

echo [1/6] Building release binary...
pushd rust
cargo build --release
if errorlevel 1 (
    popd
    echo BUILD FAILED.
    exit /b 1
)
popd

echo [2/6] Portable Python + deps...
if not exist "%DIST%\python\python.exe" (
    if not exist "%PYBASE%\python.exe" (
        echo ERROR: Base Python 3.12 not found at %PYBASE%.
        echo        Install it, or set PYBASE at the top of this script.
        exit /b 1
    )
    echo   First-time copy of standalone Python from %PYBASE% ...
    call :build_python
)
if exist "%DIST%\python\Lib\site-packages\torch\version.py" (
    if exist "%DIST%\python\Lib\site-packages\onnx2pytorch" (
        echo   torch + onnx2pytorch already present - skipping install.
        goto :after_python
    )
)
echo   Installing torch + numpy + pillow + onnx2pytorch into the bundled Python...
where uv >nul 2>nul
if errorlevel 1 (
    "%DIST%\python\python.exe" -m pip install --disable-pip-version-check torch numpy pillow onnx2pytorch
) else (
    uv pip install --offline --python "%DIST%\python\python.exe" torch numpy pillow onnx2pytorch 2>nul
    if errorlevel 1 uv pip install --python "%DIST%\python\python.exe" torch numpy pillow onnx2pytorch
)
if not exist "%DIST%\python\Lib\site-packages\torch\version.py" (
    echo ERROR: torch could not be installed into %DIST%\python.
    echo        Check network, or install manually:
    echo          %DIST%\python\python.exe -m pip install torch numpy pillow onnx2pytorch
    exit /b 1
)
:after_python

echo [3/6] NeuralHash model data...
if not exist "neuralhash\neuralhash_128x96_seed1.dat" (
    echo   downloading seed file ...
    curl -sL -o "neuralhash\neuralhash_128x96_seed1.dat" "%NNURL%/neuralhash_128x96_seed1.dat"
    for %%A in ("neuralhash\neuralhash_128x96_seed1.dat") do if not "%%~zA"=="49280" (
        echo ERROR: seed download bad - delete the file and retry.
        exit /b 1
    )
)
if not exist "neuralhash\nnhash_mobilenet3.pth" (
    if not exist "neuralhash\model.onnx" (
        echo   downloading model.onnx ...
        curl -sL -o "neuralhash\model.onnx" "%NNURL%/model.onnx"
        for %%A in ("neuralhash\model.onnx") do if not "%%~zA"=="7270764" (
            echo ERROR: onnx download bad - delete the file and retry.
            exit /b 1
        )
    )
    echo   converting onnx to pytorch - needs the portable python ...
    "%DIST%\python\python.exe" neuralhash\convert_onnx.py
    if not exist "neuralhash\nnhash_mobilenet3.pth" (
        echo ERROR: conversion failed - run: %DIST%\python\python.exe neuralhash\convert_onnx.py
        exit /b 1
    )
)
echo   model data ready.

echo [4/6] Static files...
xcopy /E /I /Y /Q neuralhash "%DIST%\neuralhash" >nul
copy /Y piccloak.ico "%DIST%\" >nul
copy /Y "dist\Start PicCloak.bat" "%DIST%\Start PicCloak.bat" >nul
copy /Y "dist\README.md" "%DIST%\README.md" >nul
echo   neuralhash + icon + launcher + README refreshed.

echo [5/6] Updating binary...
copy /Y rust\target\release\piccloak.exe "%DIST%\" >nul

echo [6/6] Verifying...
set "OK=1"
for %%f in (
    "%DIST%\piccloak.exe"
    "%DIST%\python\python.exe"
    "%DIST%\neuralhash\nnhash_break.py"
    "%DIST%\neuralhash\nnhash_mobilenet3.pth"
    "%DIST%\neuralhash\neuralhash_128x96_seed1.dat"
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
goto :eof
