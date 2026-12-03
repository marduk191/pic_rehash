@echo off
setlocal
cd /d "%~dp0"

set "EXE=rust\target\release\piccloak.exe"

if not exist "%EXE%" (
    echo First run: building the Rust app with cargo build --release ...
    where cargo >nul 2>nul
    if errorlevel 1 (
        echo ERROR: cargo not found on PATH. Install Rust from https://rustup.rs
        pause
        exit /b 1
    )
    cargo build --release
    if errorlevel 1 (
        echo ERROR: build failed.
        pause
        exit /b 1
    )
)

"%EXE%" %*
