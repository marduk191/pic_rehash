//! eframe GUI for PicCloak — mirrors the tkinter app's controls:
//! presets, basic transforms, advanced techniques, strength/min-dist,
//! format/metadata, output dir, file queue, background worker, results.

use crate::adv::{ADV_FILE_NAMES, ADV_TRANSFORM_NAMES};
use crate::opts::{self, Opts, PRESETS, TRANSFORM_NAMES};
use crate::process::{self, Report};
use crate::{is_image_path, plan_dst};
use eframe::egui;
use eframe::egui::{Color32, ProgressBar, ScrollArea, Ui, Vec2};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

const MUTED: Color32 = Color32::from_gray(150);

/// Offscreen `--selftest` support: records which widgets a frame rendered.
static DRAWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn note_drawn(name: impl Into<String>) {
    if let Ok(mut v) = DRAWN.lock() {
        v.push(name.into());
    }
}

/// Run one frame of the UI offscreen and return every interactive widget
/// that was laid out (checkboxes, presets, combos, buttons). Used by
/// `piccloak --selftest` to prove the layout without a display or vision.
pub fn selftest() -> Vec<String> {
    if let Ok(mut v) = DRAWN.lock() {
        v.clear();
    }
    let ctx = egui::Context::default();
    let mut app = App::default();
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0)));
    ctx.run(raw, |ctx| {
        app.show(ctx);
    });
    DRAWN.lock().map(|v| v.clone()).unwrap_or_default()
}

#[derive(Default)]
struct JobState {
    running: bool,
    total: usize,
    done: usize,
    current: String,
    rx: Option<Receiver<Result<Report, String>>>,
    log: Vec<String>,
}

pub struct App {
    files: Vec<PathBuf>,
    out_dir: String,
    preset: String,
    strength: f64,
    min_dist: u32,
    enabled: Vec<String>,
    adv: Vec<String>,
    format: String,
    metadata: String,
    pad_bytes: bool,
    times: bool,
    seed: String,
    job: JobState,
}

impl Default for App {
    fn default() -> Self {
        let o = opts::default_opts("medium");
        App {
            files: Vec::new(),
            out_dir: String::new(),
            preset: "medium".into(),
            strength: o.strength,
            min_dist: o.min_dist,
            enabled: o.enabled,
            adv: o.adv,
            format: "keep".into(),
            metadata: "strip".into(),
            pad_bytes: false,
            times: true,
            seed: String::new(),
            job: JobState::default(),
        }
    }
}

impl App {
    fn apply_preset(&mut self, p: &str) {
        self.preset = p.to_string();
        if p == "custom" {
            return;
        }
        let o = opts::default_opts(p);
        self.strength = o.strength;
        self.min_dist = o.min_dist;
        self.enabled = o.enabled;
        self.adv = o.adv;
    }

    fn build_opts(&self) -> Opts {
        Opts {
            enabled: self.enabled.clone(),
            strength: self.strength,
            min_dist: self.min_dist,
            adv: self.adv.clone(),
            format: self.format.clone(),
            metadata: self.metadata.clone(),
            pad_bytes: self.pad_bytes,
            times: self.times,
        }
    }

    fn pick_files(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Images", &["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff"])
            .pick_files()
        {
            self.add_paths(paths);
        }
    }

    fn pick_folder(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            let mut paths = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_file() && is_image_path(&p) {
                        paths.push(p);
                    }
                }
            }
            paths.sort();
            self.add_paths(paths);
        }
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            if p.is_file() && is_image_path(&p) && !self.files.contains(&p) {
                self.files.push(p);
            }
        }
    }

    fn run(&mut self, ctx: &egui::Context) {
        if self.files.is_empty() || self.job.running {
            return;
        }
        let opts = self.build_opts();
        let seed: Option<u64> = self.seed.trim().parse().ok();
        let out_dir = if self.out_dir.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.out_dir.trim()))
        };
        let files = self.files.clone();
        let (tx, rx) = mpsc::channel();
        self.job.running = true;
        self.job.total = files.len();
        self.job.done = 0;
        self.job.current.clear();
        self.job.log.clear();
        self.job.rx = Some(rx);
        std::thread::spawn(move || {
            let mut rng_seed = seed;
            for src in files {
                let dir = out_dir
                    .clone()
                    .unwrap_or_else(|| src.parent().unwrap_or(std::path::Path::new(".")).join("cloaked"));
                let dst = match plan_dst(&src, &dir, &opts) {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = tx.send(Err(format!("{}: {e}", src.display())));
                        continue;
                    }
                };
                let r = process::process_one(&src, &dst, &opts, rng_seed);
                // vary the seed per file when the user left it blank
                if seed.is_none() {
                    rng_seed = None;
                }
                let _ = tx.send(r.map_err(|e| format!("{}: {e}", src.display())));
            }
        });
        let c = ctx.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(120));
            c.request_repaint();
        });
    }

    fn poll(&mut self) {
        if !self.job.running {
            return;
        }
        let Some(rx) = &self.job.rx else { return };
        loop {
            match rx.try_recv() {
                Ok(Ok(rep)) => {
                    self.job.done += 1;
                    self.job.current = rep.dst.display().to_string();
                    self.job.log.push(format!(
                        "OK  {} -> {}  fmt={} {}B->{}B  dP={} dA={} dD={} tries={}",
                        rep.src.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                        rep.dst.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                        rep.format,
                        rep.in_bytes,
                        rep.out_bytes,
                        rep.dist_p,
                        rep.dist_a,
                        rep.dist_d,
                        rep.tries,
                    ));
                }
                Ok(Err(msg)) => {
                    self.job.done += 1;
                    self.job.log.push(format!("ERR {msg}"));
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.job.running = false;
                    self.job.rx = None;
                    break;
                }
            }
        }
    }

    fn checkboxes(ui: &mut Ui, names: &[&str], set: &mut Vec<String>, _columns: usize) {
        ui.horizontal_wrapped(|ui| {
            for name in names {
                note_drawn(format!("cb:{name}"));
                let mut on = set.iter().any(|s| s == name);
                if ui.checkbox(&mut on, *name).changed() {
                    if on {
                        if !set.iter().any(|s| s == name) {
                            set.push((*name).to_string());
                        }
                    } else {
                        set.retain(|s| s != name);
                    }
                }
            }
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.show(ctx);
    }
}

impl App {
    /// Build one frame of the UI. Split out from `update` so `--selftest`
    /// can run the whole layout offscreen and enumerate what was drawn.
    pub fn show(&mut self, ctx: &egui::Context) {
        // drag & drop
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_paths(dropped);
        }

        self.poll();

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading("PicCloak");
                ui.label(
                    egui::RichText::new("defeat file hashes & image fingerprints")
                        .color(MUTED),
                );
            });
            ui.add_space(6.0);
        });

        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            ui.add_space(4.0);
            if self.job.running || self.job.total > 0 {
                ui.add(ProgressBar::new(
                    self.job.done as f32 / (self.job.total.max(1) as f32),
                ));
                ui.label(format!(
                    "{}/{} done{}",
                    self.job.done,
                    self.job.total,
                    if self.job.running { " — running…" } else { "" }
                ));
                ScrollArea::vertical().max_height(140.0).auto_shrink([false, false]).show(ui, |ui| {
                    for line in &self.job.log {
                        let col = if line.starts_with("ERR") {
                            Color32::from_rgb(230, 120, 120)
                        } else {
                            Color32::from_rgb(140, 210, 140)
                        };
                        ui.label(egui::RichText::new(line).monospace().size(11.0).color(col));
                    }
                });
            }
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                // presets
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Preset").strong());
                    for (label, ..) in PRESETS {
                        note_drawn(format!("preset:{label}"));
                        if ui
                            .selectable_label(self.preset == label, label)
                            .clicked()
                        {
                            self.apply_preset(label);
                        }
                    }
                    if ui.selectable_label(self.preset == "custom", "custom").clicked() {
                        self.preset = "custom".into();
                    }
                });
                ui.separator();

                // strength + distance
                ui.horizontal(|ui| {
                    ui.label("strength");
                    ui.add(egui::Slider::new(&mut self.strength, 0.05..=1.0).show_value(true));
                    if self.strength != self.strength.clamp(0.05, 1.0) {
                        self.preset = "custom".into();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("min pHash distance");
                    let mut d = self.min_dist as i32;
                    if ui.add(egui::Slider::new(&mut d, 0..=16)).changed() {
                        self.min_dist = d.max(0) as u32;
                        self.preset = "custom".into();
                    }
                });
                ui.separator();

                // basic transforms
                ui.label(egui::RichText::new("Basic transforms").strong());
                App::checkboxes(ui, &TRANSFORM_NAMES, &mut self.enabled, 4);
                ui.separator();

                // advanced
                ui.label(egui::RichText::new("Advanced techniques").strong());
                ui.label(
                    egui::RichText::new(
                        "geometry jitter, low-freq noise, LSB planes, JPEG quant-table fuzz, \
                         double-compress history, sRGB ICC, comment/dpi fuzz, deep fake EXIF+GPS",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
                App::checkboxes(ui, &ADV_TRANSFORM_NAMES, &mut self.adv, 4);
                App::checkboxes(ui, &ADV_FILE_NAMES, &mut self.adv, 4);
                ui.separator();

                // output options
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Output format").strong());
                    egui::ComboBox::from_id_salt("fmt")
                        .selected_text(self.format.clone())
                        .show_ui(ui, |ui| {
                            for f in ["keep", "JPEG", "PNG", "WEBP"] {
                                ui.selectable_value(&mut self.format, f.to_string(), f);
                            }
                        });
                    ui.label(egui::RichText::new("Metadata").strong());
                    egui::ComboBox::from_id_salt("meta")
                        .selected_text(self.metadata.clone())
                        .show_ui(ui, |ui| {
                            for m in ["strip", "keep", "fake"] {
                                ui.selectable_value(&mut self.metadata, m.to_string(), m);
                            }
                        });
                    note_drawn("combo:format");
                    note_drawn("combo:metadata");
                    note_drawn("cb:pad_bytes");
                    note_drawn("cb:times");
                    ui.checkbox(&mut self.pad_bytes, "pad bytes");
                    ui.checkbox(&mut self.times, "random times");
                });
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Output folder").strong());
                    ui.add(
                        egui::TextEdit::singleline(&mut self.out_dir)
                            .hint_text("(empty = 'cloaked' folder next to each image)")
                            .desired_width(320.0),
                    );
                    if ui.button("...").clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            self.out_dir = d.display().to_string();
                        }
                    }
                    ui.label(egui::RichText::new("seed").strong());
                    ui.add(
                        egui::TextEdit::singleline(&mut self.seed)
                            .hint_text("random")
                            .desired_width(90.0),
                    );
                });
                ui.separator();

                // file queue
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("Files ({})", self.files.len())).strong());
                    if ui.button("Add images").clicked() {
                        self.pick_files();
                    }
                    if ui.button("Add folder").clicked() {
                        self.pick_folder();
                    }
                    if ui.button("Clear").clicked() {
                        self.files.clear();
                    }
                });
                ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    for f in &self.files {
                        let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
                        ui.label(format!("{}  ({size} B)", f.display()));
                    }
                });
                ui.add_space(8.0);

                // run
                note_drawn("button:cloak");
                let busy = self.job.running;
                ui.add_enabled_ui(!busy && !self.files.is_empty(), |ui| {
                    if ui
                        .add_sized(
                            Vec2::new(220.0, 36.0),
                            egui::Button::new(egui::RichText::new("Cloak!").strong().size(16.0)),
                        )
                        .clicked()
                    {
                        self.run(ctx);
                    }
                });
            });
        });
    }
}

/// Launch the native window.
///
/// # Errors
/// Propagates eframe run errors as a string.
pub fn run_gui() -> Result<(), String> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([980.0, 760.0])
            .with_min_inner_size([760.0, 560.0])
            .with_title("PicCloak — image hash & fingerprint cloak"),
        ..Default::default()
    };
    eframe::run_native(
        "PicCloak",
        opts,
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
    .map_err(|e| e.to_string())
}
