//! PicCloak — perturb images so file hashes and image fingerprints
//! (cryptographic, perceptual, metadata) stop matching the original.
//!
//! Usage:
//!   piccloak                       launch the GUI
//!   piccloak --gui                 launch the GUI even with args present
//!   piccloak IMG... [options]      headless batch cloak
//!
//! Options:
//!   --out DIR          output folder (default: "cloaked" next to each image)
//!   --preset NAME      light | medium | strong | paranoid (default medium)
//!   --strength S       0.05..=1.0 perturbation strength
//!   --min-dist N       target pHash hamming distance (0..16)
//!   --adv NAMES        comma-separated advanced technique names
//!   --format NAME      keep | JPEG | PNG | WEBP
//!   --metadata NAME    strip | keep | fake
//!   --pad-bytes        append random bytes after the image data
//!   --no-times         keep original mtime/atime
//!   --seed N           deterministic run

use piccloak::{adv, is_image_path, opts, plan_dst, process};
use std::path::PathBuf;

fn print_usage() {
    println!("PicCloak — image hash & fingerprint cloak");
    println!();
    println!("usage: piccloak [images...] [options]     (no images = GUI)");
    println!("  --out DIR            output folder (default: ./cloaked next to image)");
    println!("  --preset NAME        light | medium | strong | paranoid");
    println!("  --strength S         0.05..=1.0 (preset default)");
    println!("  --min-dist N         target pHash distance (0..16)");
    println!("  --adv NAMES          {}", adv::ADV_ALL.join(","));
    println!("  --format NAME        keep | JPEG | PNG | WEBP");
    println!("  --metadata NAME      strip | keep | fake");
    println!("  --pad-bytes          append random trailing bytes");
    println!("  --no-times           do not randomize mtime/atime");
    println!("  --no-steer           use the noisy pHash retry loop (skip DCT steering)");
    println!("  --seed N             deterministic run");
    println!("  --nnhash             show the image's 96-bit Apple NeuralHash (torch helper)");
    println!("  --nnhash-break       break the NeuralHash (PGD), write to --out or ./cloaked");
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        print_usage();
        return;
    }
    let gui_flag = argv.iter().any(|a| a == "--gui");
    if argv.iter().any(|a| a == "--selftest") {
        // lay out one frame offscreen and list every interactive widget
        for w in piccloak::gui::selftest() {
            println!("{w}");
        }
        return;
    }

    let mut files: Vec<PathBuf> = Vec::new();
    let mut out_dir: Option<PathBuf> = None;
    let mut preset = "medium".to_string();
    let mut o = opts::default_opts("medium");
    let mut seed: Option<u64> = None;
    let mut probe_mode = false;
    let mut nnhash_mode = false;
    let mut nnhash_break_mode = false;
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        let val = |i: &mut usize, name: &str| -> String {
            *i += 1;
            argv.get(*i).cloned().unwrap_or_else(|| {
                eprintln!("missing value for {name}");
                std::process::exit(2);
            })
        };
        match a {
            "--gui" => {}
            "--out" => out_dir = Some(PathBuf::from(val(&mut i, "--out"))),
            "--preset" => preset = val(&mut i, "--preset"),
            "--strength" => {
                let v = val(&mut i, "--strength");
                o.strength = v.parse().unwrap_or_else(|_| {
                    eprintln!("bad --strength");
                    std::process::exit(2);
                })
            }
            "--min-dist" => {
                let v = val(&mut i, "--min-dist");
                o.min_dist = v.parse().unwrap_or_else(|_| {
                    eprintln!("bad --min-dist");
                    std::process::exit(2);
                })
            }
            "--adv" => {
                o.adv = val(&mut i, "--adv")
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            }
            "--format" => o.format = val(&mut i, "--format"),
            "--metadata" => o.metadata = val(&mut i, "--metadata"),
            "--pad-bytes" => o.pad_bytes = true,
            "--no-times" => o.times = false,
            "--no-steer" => o.steer = false,
            "--probe" => probe_mode = true,
            "--nnhash" => nnhash_mode = true,
            "--nnhash-break" => nnhash_break_mode = true,
            "--seed" => {
                let v = val(&mut i, "--seed");
                seed = Some(v.parse().unwrap_or_else(|_| {
                    eprintln!("bad --seed");
                    std::process::exit(2);
                }));
            }
            _ => {
                let p = PathBuf::from(a);
                if p.is_file() && is_image_path(&p) {
                    files.push(p);
                } else if !p.exists() {
                    eprintln!("not found: {a}");
                    std::process::exit(2);
                }
            }
        }
        i += 1;
    }

    if probe_mode {
        // print size/md5/pHash for each image (parity with Python hmeta)
        let mut bad = 0;
        for p in &files {
            match process::probe(p) {
                Ok(pr) => println!(
                    "{}  size={} md5={} pphash={} dims={}x{}",
                    p.display(),
                    pr.size,
                    pr.md5,
                    pr.phash,
                    pr.dims.0,
                    pr.dims.1
                ),
                Err(e) => {
                    eprintln!("ERR {}: {e}", p.display());
                    bad += 1;
                }
            }
        }
        std::process::exit(if bad > 0 { 1 } else { 0 });
    }

    // NeuralHash modes (short-circuit; use the torch helper in .venv).
    if nnhash_mode || nnhash_break_mode {
        if files.is_empty() {
            eprintln!("no input files");
            std::process::exit(2);
        }
        let mut bad = 0;
        for p in &files {
            let s = p.to_string_lossy().to_string();
            if nnhash_mode {
                let args = vec![s.clone(), "--hash-only".to_string()];
                match piccloak::nnhash::run(&args) {
                    Ok(h) => println!("{s:50} {h}"),
                    Err(e) => {
                        eprintln!("ERR {s}: {e}");
                        bad += 1;
                    }
                }
            } else {
                let name = p.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                let dir = out_dir.clone().unwrap_or_else(|| {
                    p.parent().unwrap_or(std::path::Path::new(".")).join("cloaked")
                });
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    eprintln!("ERR {s}: cannot create {}: {e}", dir.display());
                    bad += 1;
                    continue;
                }
                let dst = dir.join(name);
                let args = vec![s.clone(), dst.to_string_lossy().to_string()];
                match piccloak::nnhash::run(&args) {
                    Ok(o) => println!("{o}\n"),
                    Err(e) => {
                        eprintln!("ERR {s}: {e}");
                        bad += 1;
                    }
                }
            }
        }
        std::process::exit(if bad > 0 { 1 } else { 0 });
    }

    if files.is_empty() || gui_flag {
        if let Err(e) = piccloak::gui::run_gui(files.clone()) {
            eprintln!("GUI error: {e}");
            std::process::exit(1);
        }
        return;
    }

    // headless batch: preset defaults, but explicit flags win
    let has = |flag: &str| argv.iter().any(|a| a == flag);
    let base = opts::default_opts(&preset);
    o = opts::Opts {
        strength: if has("--strength") { o.strength } else { base.strength },
        min_dist: if has("--min-dist") { o.min_dist } else { base.min_dist },
        adv: if has("--adv") { o.adv } else { base.adv },
        format: if has("--format") { o.format } else { base.format },
        metadata: if has("--metadata") { o.metadata } else { base.metadata },
        pad_bytes: if has("--pad-bytes") { o.pad_bytes } else { base.pad_bytes },
        times: if has("--no-times") { o.times } else { base.times },
        steer: if has("--no-steer") { o.steer } else { base.steer },
        ..base
    };

    let mut failed = 0;
    for src in &files {
        let dir = out_dir
            .clone()
            .unwrap_or_else(|| src.parent().unwrap_or(std::path::Path::new(".")).join("cloaked"));
        let dst = match plan_dst(src, &dir, &o) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("{}: {e}", src.display());
                failed += 1;
                continue;
            }
        };
        match process::process_one(src, &dst, &o, seed) {
            Ok(r) => println!(
                "OK  {} -> {}  fmt={}  {}B->{}B  dP={} dA={} dD={} dG={} dW={} dQ={} dC={} dB={} c2pa={} tries={}",
                src.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                r.dst.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                r.format,
                r.in_bytes,
                r.out_bytes,
                r.dist_p,
                r.dist_a,
                r.dist_d,
                r.dist_g,
                r.dist_w,
                r.dist_q,
                r.dist_c,
                r.dist_b,
                r.c2pa,
                r.tries,
            ),
            Err(e) => {
                eprintln!("ERR {}: {e}", src.display());
                failed += 1;
            }
        }
    }
    if failed > 0 {
        std::process::exit(1);
    }
}
