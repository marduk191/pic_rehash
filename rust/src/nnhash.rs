//! Apple NeuralHash (96-bit) hash + breaker, bridged to the torch helper.
//!
//! The NeuralHash model is a MobileNetV3 (`neuralhash/nnhash_mobilenet3.pth`).
//! Breaking it needs gradient-based optimization (PGD/Adam), which is a torch
//! job — so we shell out to the portable Python in `portable_app/python`
//! (built by `build_portable_app.bat`) instead of embedding an ONNX runtime in
//! Rust. The helper is `neuralhash/nnhash_break.py`.

use std::path::PathBuf;
use std::process::Command;

/// Locate the project root (the directory that contains `rust/` and `portable_app/`).
///
/// The built exe lives at `<root>/rust/target/{release,debug}/piccloak`, so the
/// root is three levels up from the exe's directory. `PICCLOAK_ROOT` overrides
/// for custom layouts (e.g. a copied exe).
fn project_root() -> Option<PathBuf> {
    if let Ok(r) = std::env::var("PICCLOAK_ROOT") {
        return Some(PathBuf::from(r));
    }
    let exe = std::env::current_exe().ok()?;
    let mut p = exe.parent()?.to_path_buf();
    for _ in 0..3 {
        p = p.parent()?.to_path_buf();
    }
    (p.join("rust").exists() || p.join("neuralhash").exists()).then_some(p)
}

/// Find the interpreter + helper script, with a useful error if missing.
///
/// Two layouts are supported, tried in order:
/// 1. **Distributable** (`portable_app/`): the exe sits next to `python/` and
///    `neuralhash/`, so it looks for `<exe_dir>/python/python.exe` and
///    `<exe_dir>/neuralhash/nnhash_break.py`. This makes the shipped folder
///    self-contained and location-independent.
/// 2. **Source tree**: the exe lives in `rust/target/{release,debug}/`, so it
///    uses the project root's `portable_app/python/` — the dev and shipped
///    apps run the SAME portable python (there is no project `.venv`).
fn helper_paths() -> Result<(PathBuf, PathBuf), String> {
    // Layout 1: distributable (exe + python/ + neuralhash/ in the same dir).
    if let Some(exe) = std::env::current_exe().ok() {
        if let Some(dir) = exe.parent() {
            let python = dir.join("python").join("python.exe");
            let script = dir.join("neuralhash").join("nnhash_break.py");
            if python.exists() && script.exists() {
                return Ok((python, script));
            }
        }
    }
    // Layout 2: source tree (exe in rust/target/{release,debug}/) — the
    // project root's portable python, built by build_portable_app.bat.
    let root = project_root().ok_or_else(|| {
        "cannot find project root (set PICCLOAK_ROOT to the directory containing rust/ and portable_app/)"
            .to_string()
    })?;
    let python = if cfg!(windows) {
        root.join("portable_app").join("python").join("python.exe")
    } else {
        root.join("portable_app").join("python").join("bin").join("python3")
    };
    let script = root.join("neuralhash").join("nnhash_break.py");
    if !python.exists() {
        return Err(format!(
            "portable python not found at {}\n  build it first:\n    build_portable_app.bat",
            python.display()
        ));
    }
    if !script.exists() {
        return Err(format!("helper script not found at {}", script.display()));
    }
    Ok((python, script))
}

/// Run the torch helper with the given CLI args and return its stdout.
///
/// `PYTHONPATH`/`PYTHONHOME` are cleared and `PYTHONNOUSERSITE=1` is set so the
/// host environment's venv or the user's global site-packages can't leak in —
/// the helper must resolve torch from its own bundled/virtual site-packages.
pub fn run(args: &[String]) -> Result<String, String> {
    let (python, script) = helper_paths()?;
    let out = Command::new(&python)
        .arg(&script)
        .args(args)
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .env("PYTHONNOUSERSITE", "1")
        .output()
        .map_err(|e| format!("failed to launch torch helper: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        return Err(format!(
            "helper exited with {}\n--- stdout ---\n{}\n--- stderr ---\n{}",
            out.status,
            stdout.trim(),
            stderr.trim()
        ));
    }
    Ok(stdout.trim().to_string())
}
