//! eframe GUI for PicCloak — the cloak controls:
//! presets, basic transforms, advanced techniques, strength/min-dist,
//! format/metadata, output dir, file queue, background worker, results.
//!
//! Look: dark-first two-pane layout — a left controls rail of full-width
//! cards, a center column with the file queue and before/after preview,
//! and a log strip that only appears while there is something to show.
//! A header toggle switches between the dark and light palettes.

use crate::adv::{ADV_FILE_NAMES, ADV_TRANSFORM_NAMES};
use crate::opts::{self, Opts, PRESETS, TRANSFORM_NAMES};
use crate::process::{self, Report};
use crate::{is_image_path, plan_dst};
use eframe::egui;
use eframe::egui::{Color32, ProgressBar, ScrollArea, Ui, Vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

pub const WINDOW_TITLE: &str = "PicCloak — image hash & fingerprint cloak";

const ACCENT: Color32 = Color32::from_rgb(124, 108, 236);
const OK_GREEN: Color32 = Color32::from_rgb(110, 200, 130);
const ERR_RED: Color32 = Color32::from_rgb(232, 120, 120);

fn muted_for(dark: bool) -> Color32 {
    if dark {
        Color32::from_gray(140)
    } else {
        Color32::from_gray(110)
    }
}

/// Apply the PicCloak look to a context.
fn apply_style(ctx: &egui::Context, dark: bool) {
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.selection.bg_fill = ACCENT.linear_multiply(0.35);
    v.selection.stroke.color = ACCENT;
    v.hyperlink_color = ACCENT;
    if dark {
        v.panel_fill = Color32::from_rgb(16, 18, 25);
        v.window_fill = Color32::from_rgb(24, 27, 37);
        v.extreme_bg_color = Color32::from_rgb(10, 11, 16);
        let ni = &mut v.widgets.noninteractive;
        ni.bg_fill = Color32::from_rgb(16, 18, 25);
        ni.weak_bg_fill = Color32::from_rgb(28, 32, 43);
        v.widgets.inactive.bg_fill = Color32::from_rgb(34, 39, 52);
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(34, 39, 52);
        v.widgets.hovered.bg_fill = Color32::from_rgb(48, 55, 74);
        v.widgets.active.bg_fill = Color32::from_rgb(58, 66, 90);
    }
    ctx.set_visuals(v);
    ctx.style_mut(|st| {
        st.spacing.item_spacing = Vec2::new(8.0, 6.0);
        st.spacing.button_padding = Vec2::new(10.0, 5.0);
        st.spacing.slider_width = 220.0;
    });
}

/// Settle on the dark Windows title bar (DWMWA_USE_IMMERSIVE_DARK_MODE).
#[cfg(windows)]
fn dark_titlebar_once() {
    use std::sync::OnceLock;
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn FindWindowW(class: *const u16, title: *const u16) -> isize;
        }
        #[link(name = "dwmapi")]
        unsafe extern "system" {
            fn DwmSetWindowAttribute(hwnd: isize, attr: u32, val: *const u32, size: u32) -> i32;
        }
        let wide: Vec<u16> = WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), wide.as_ptr());
            if hwnd != 0 {
                let on: u32 = 1;
                DwmSetWindowAttribute(hwnd, 20, &on, 4);
            }
        }
    });
}

#[cfg(not(windows))]
fn dark_titlebar_once() {}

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
    // optional: exercise thumbnails/preview for one image (PICCLOAK_SELFTEST_IMG)
    if let Ok(pth) = std::env::var("PICCLOAK_SELFTEST_IMG") {
        let p = PathBuf::from(pth);
        app.files.push(p.clone());
        app.set_preview(&ctx, p.clone(), p);
    }
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0)));
    let _ = ctx.run(raw, |ctx| {
        app.show(ctx);
    });
    for ((path, _), _) in &app.thumbs {
        note_drawn(format!("thumb:{}", path.display()));
    }
    if app.preview.is_some() {
        note_drawn("preview:loaded");
    }
    DRAWN.lock().map(|v| v.clone()).unwrap_or_default()
}

/// Which kind of job is in flight (drives the busy labels).
#[derive(PartialEq, Clone, Copy, Default)]
enum JobMode {
    #[default]
    Cloak,
    NnHash,
}

/// What one finished job produced.
enum JobResult {
    /// Basic cloak (EXIF/dHash/pHash/metadata) — full report for the log.
    Cloak(Report),
    /// NeuralHash break — source, output path, and the helper's stdout.
    NnHash(PathBuf, PathBuf, String),
}

#[derive(Default)]
struct JobState {
    running: bool,
    mode: JobMode,
    total: usize,
    done: usize,
    current: String,
    rx: Option<Receiver<Result<JobResult, String>>>,
    /// Set to false when the job finishes so the repaint thread can exit.
    stop: Option<Arc<AtomicBool>>,
    log: Vec<String>,
    results: Vec<(PathBuf, PathBuf)>,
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
    steer: bool,
    seed: String,
    dark: bool,
    job: JobState,
    thumbs: HashMap<(PathBuf, u32), egui::TextureHandle>,
    preview: Option<(PathBuf, PathBuf, egui::TextureHandle, egui::TextureHandle)>,
    pending_preview: Option<(PathBuf, PathBuf)>,
    rail_init: bool,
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
            steer: o.steer,
            seed: String::new(),
            dark: true,
            job: JobState::default(),
            thumbs: HashMap::new(),
            preview: None,
            pending_preview: None,
            rail_init: false,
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
        self.steer = o.steer;
    }

    fn build_opts(&self) -> Opts {
        Opts {
            enabled: self.enabled.clone(),
            strength: self.strength,
            min_dist: self.min_dist,
            adv: self.adv.clone(),
            steer: self.steer,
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

    /// Default output folder: `<binary_dir>\pics`.
    fn default_out_dir() -> PathBuf {
        crate::default_out_dir()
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
        self.job.mode = JobMode::Cloak;
        self.job.total = files.len();
        self.job.done = 0;
        self.job.current.clear();
        self.job.log.clear();
        self.job.results.clear();
        self.job.rx = Some(rx);
        let stop = Arc::new(AtomicBool::new(true));
        self.job.stop = Some(stop.clone());
        std::thread::spawn(move || {
            let mut rng_seed = seed;
            for src in files {
                let dir = out_dir.clone().unwrap_or_else(Self::default_out_dir);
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
                let _ = tx.send(
                r.map(JobResult::Cloak)
                    .map_err(|e| format!("{}: {e}", src.display())),
            );
            }
        });
        let c = ctx.clone();
        std::thread::spawn(move || {
            // Exit when the job finishes; an immortal loop would leak a
            // thread and keep repainting the GUI forever.
            while stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(120));
                c.request_repaint();
            }
        });
    }

    /// Run the NeuralHash break (torch PGD) on every selected image, one file
    /// per background thread, feeding progress back through the same job state.
    fn run_nnhash(&mut self, ctx: &egui::Context) {
        if self.files.is_empty() || self.job.running {
            return;
        }
        let out_dir = if self.out_dir.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.out_dir.trim()))
        };
        let files = self.files.clone();
        let (tx, rx) = mpsc::channel();
        self.job.running = true;
        self.job.mode = JobMode::NnHash;
        self.job.total = files.len();
        self.job.done = 0;
        self.job.current.clear();
        self.job.log.clear();
        self.job.results.clear();
        self.job.rx = Some(rx);
        let stop = Arc::new(AtomicBool::new(true));
        self.job.stop = Some(stop.clone());
        std::thread::spawn(move || {
            for src in files {
                let name = src
                    .file_name()
                    .map(|n| n.to_os_string())
                    .unwrap_or_default();
                let dir = out_dir.clone().unwrap_or_else(Self::default_out_dir);
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    let _ = tx.send(Err(format!(
                        "{}: cannot create {}: {e}",
                        src.display(),
                        dir.display()
                    )));
                    continue;
                }
                let dst = dir.join(&name);
                let s = src.to_string_lossy().to_string();
                let args = vec![s, dst.to_string_lossy().to_string()];
                match crate::nnhash::run(&args) {
                    Ok(o) => {
                        let _ = tx.send(Ok(JobResult::NnHash(src.clone(), dst, o)));
                    }
                    Err(e) => {
                        let _ = tx.send(Err(format!("{}: {e}", src.display())));
                    }
                }
            }
        });
        let c = ctx.clone();
        std::thread::spawn(move || {
            while stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(120));
                c.request_repaint();
            }
        });
    }

    fn poll(&mut self) {
        if !self.job.running {
            return;
        }
        let Some(rx) = &self.job.rx else { return };
        loop {
            match rx.try_recv() {
                Ok(Ok(JobResult::Cloak(rep))) => {
                    self.job.done += 1;
                    self.job.current = rep.dst.display().to_string();
                    self.job.results.push((rep.src.clone(), rep.dst.clone()));
                    self.pending_preview = Some((rep.src.clone(), rep.dst.clone()));
                    self.job.log.push(format!(
                        "OK  {} -> {}  fmt={} {}B->{}B  dP={} dA={} dD={} dG={} dW={} dQ={} dC={} dB={} c2pa={} tries={}",
                        rep.src.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                        rep.dst.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                        rep.format,
                        rep.in_bytes,
                        rep.out_bytes,
                        rep.dist_p,
                        rep.dist_a,
                        rep.dist_d,
                        rep.dist_g,
                        rep.dist_w,
                        rep.dist_q,
                        rep.dist_c,
                        rep.dist_b,
                        rep.c2pa,
                        rep.tries,
                    ));
                }
                Ok(Ok(JobResult::NnHash(src, dst, msg))) => {
                    self.job.done += 1;
                    self.job.current = dst.display().to_string();
                    self.job.results.push((src.clone(), dst.clone()));
                    self.pending_preview = Some((src.clone(), dst.clone()));
                    for line in msg.lines() {
                        self.job.log.push(format!("NN {line}"));
                    }
                }
                Ok(Err(msg)) => {
                    self.job.done += 1;
                    self.job.log.push(format!("ERR {msg}"));
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.job.running = false;
                    self.job.rx = None;
                    if let Some(f) = &self.job.stop {
                        f.store(false, Ordering::Relaxed);
                    }
                    self.job.stop = None;
                    break;
                }
            }
        }
    }

    /// Decode + upload an image thumbnail texture (cached by path+size).
    fn tex_for(
        ctx: &egui::Context,
        cache: &mut HashMap<(PathBuf, u32), egui::TextureHandle>,
        path: &Path,
        max: u32,
    ) -> Option<egui::TextureHandle> {
        let key = (path.to_path_buf(), max);
        if let Some(t) = cache.get(&key) {
            return Some(t.clone());
        }
        let img = image::ImageReader::open(path)
            .ok()?
            .with_guessed_format()
            .ok()?
            .decode()
            .ok()?;
        let thumb = img.thumbnail(max, max);
        let rgba = thumb.to_rgba8();
        let ci =
            egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
        let t = ctx.load_texture(path.display().to_string(), ci, egui::TextureOptions::LINEAR);
        cache.insert(key, t.clone());
        Some(t)
    }

    fn set_preview(&mut self, ctx: &egui::Context, src: PathBuf, dst: PathBuf) {
        let ts = Self::tex_for(ctx, &mut self.thumbs, &src, 512);
        let td = Self::tex_for(ctx, &mut self.thumbs, &dst, 512);
        if let (Some(ts), Some(td)) = (ts, td) {
            self.preview = Some((src, dst, ts, td));
        }
    }

    fn checkboxes(ui: &mut Ui, names: &[&str], set: &mut Vec<String>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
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

    /// Full-width rounded content card — the basic visual unit of the rail.
    fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
        let fill = ui.visuals().widgets.noninteractive.weak_bg_fill;
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke.color;
        egui::Frame::new()
            .fill(fill)
            .corner_radius(12.0)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .stroke(egui::Stroke::new(1.0_f32, stroke))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                content(ui)
            })
            .inner
    }

    fn section_title(ui: &mut Ui, text: &str) {
        ui.label(
            egui::RichText::new(text)
                .strong()
                .size(11.0)
                .color(muted_for(ui.visuals().dark_mode)),
        );
        ui.add_space(6.0);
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
        apply_style(ctx, self.dark);
        dark_titlebar_once();
        if let Some((s, d)) = self.pending_preview.take() {
            self.set_preview(ctx, s, d);
        }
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

        let muted = muted_for(self.dark);

        // ---- header -----------------------------------------------------
        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("PicCloak").size(22.0).strong().color(ACCENT));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("image hash & fingerprint cloak").size(12.0).color(muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if self.dark { "Dark" } else { "Light" };
                        if ui.button(egui::RichText::new(label).size(12.0)).clicked() {
                            self.dark = !self.dark;
                            ctx.request_repaint();
                        }
                    });
                });
            });

        // ---- footer / run log (only when there is something to show) ----
        let show_log = self.job.running || !self.job.log.is_empty();
        if show_log {
            egui::TopBottomPanel::bottom("footer")
                .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 8)))
                .show(ctx, |ui| {
                    let frac = self.job.done as f32 / (self.job.total.max(1) as f32);
                    ui.add(
                        ProgressBar::new(frac)
                            .text(format!("{}/{} cloaked", self.job.done, self.job.total))
                            .fill(ACCENT),
                    );
                    App::card(ui, |ui| {
                        ScrollArea::vertical()
                            .max_height(110.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for line in &self.job.log {
                                    let col = if line.starts_with("ERR") { ERR_RED } else { OK_GREEN };
                                    ui.label(egui::RichText::new(line).monospace().size(11.0).color(col));
                                }
                            });
                        if !self.job.results.is_empty() {
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new("preview:").size(11.0).color(muted));
                                for (s, d) in self.job.results.iter().take(50) {
                                    let name = d
                                        .file_name()
                                        .map(|x| x.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    if ui.button(egui::RichText::new(name).size(11.0)).clicked() {
                                        self.pending_preview = Some((s.clone(), d.clone()));
                                    }
                                }
                            });
                        }
                    });
                });
        }

        // ---- controls rail (left, bounded width) ------------------------
        egui::SidePanel::left("controls")
            .resizable(true)
            .exact_width(340.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)))
            .show(ctx, |ui| {
                // pinned run button at the bottom of the rail
                egui::TopBottomPanel::bottom("runbar")
                    .frame(
                        egui::Frame::new()
                            .fill(Color32::TRANSPARENT)
                            .inner_margin(egui::Margin::symmetric(0, 8)),
                    )
                    .show_inside(ui, |ui| {
                        note_drawn("button:cloak");
                        let busy = self.job.running;
                        let cloak_busy = busy && self.job.mode == JobMode::Cloak;
                        let nn_busy = busy && self.job.mode == JobMode::NnHash;
                        ui.add_enabled_ui(!busy && !self.files.is_empty(), |ui| {
                            if ui
                                .add_sized(
                                    Vec2::new(ui.available_width(), 42.0),
                                    egui::Button::new(
                                        egui::RichText::new(if cloak_busy { "Cloaking..." } else { "Cloak!" })
                                            .strong()
                                            .size(16.0)
                                            .color(Color32::WHITE),
                                    )
                                    .fill(ACCENT)
                                    .corner_radius(12.0),
                                )
                                .clicked()
                            {
                                self.run(ctx);
                            }
                            ui.add_space(6.0);
                            note_drawn("button:nnhash");
                            if ui
                                .add_sized(
                                    Vec2::new(ui.available_width(), 38.0),
                                    egui::Button::new(
                                        egui::RichText::new(if nn_busy {
                                            "Breaking NeuralHash..."
                                        } else {
                                            "Break NeuralHash (PGD)"
                                        })
                                            .strong()
                                            .size(14.0)
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(74, 124, 186))
                                    .corner_radius(12.0),
                                )
                                .clicked()
                            {
                                self.run_nnhash(ctx);
                            }
                        });
                    });
                let mut sa = ScrollArea::vertical().auto_shrink([false, false]);
                if !self.rail_init {
                    sa = sa.vertical_scroll_offset(0.0);
                    self.rail_init = true;
                }
                sa.show(ui, |ui| {
                      ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;

                        // preset chips
                        App::card(ui, |ui| {
                            App::section_title(ui, "PRESET");
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                for (label, ..) in PRESETS {
                                    note_drawn(format!("preset:{label}"));
                                    let sel = self.preset == label;
                                    let btn = egui::Button::new(
                                        egui::RichText::new(label.to_string())
                                            .size(13.0)
                                            .color(if sel { Color32::WHITE } else { Color32::from_gray(200) }),
                                    )
                                    .corner_radius(9.0)
                                    .min_size(Vec2::new(66.0, 28.0));
                                    let btn = if sel { btn.fill(ACCENT) } else { btn };
                                    if ui.add(btn).clicked() {
                                        self.apply_preset(label);
                                    }
                                }
                                let sel = self.preset == "custom";
                                let btn = egui::Button::new(
                                    egui::RichText::new("custom".to_string())
                                        .size(13.0)
                                        .color(if sel { Color32::WHITE } else { Color32::from_gray(200) }),
                                )
                                .corner_radius(9.0)
                                .min_size(Vec2::new(66.0, 28.0));
                                let btn = if sel { btn.fill(ACCENT) } else { btn };
                                if ui.add(btn).clicked() {
                                    self.preset = "custom".into();
                                }
                            });
                        });

                        // strength + distance
                        App::card(ui, |ui| {
                            App::section_title(ui, "INTENSITY");
                            ui.label("strength");
                            ui.add(egui::Slider::new(&mut self.strength, 0.05..=1.0).show_value(true));
                            if self.strength != self.strength.clamp(0.05, 1.0) {
                                self.preset = "custom".into();
                            }
                            ui.add_space(4.0);
                            ui.label("min pHash distance");
                            let mut d = self.min_dist as i32;
                            if ui.add(egui::Slider::new(&mut d, 0..=16)).changed() {
                                self.min_dist = d.max(0) as u32;
                                self.preset = "custom".into();
                            }
                            ui.add_space(4.0);
                            note_drawn("chk:steer");
                            if ui
                                .checkbox(&mut self.steer, "steer pHash to target (DCT)")
                                .changed()
                            {
                                self.preset = "custom".into();
                            }
                        });

                        // basic transforms
                        App::card(ui, |ui| {
                            App::section_title(ui, "BASIC TRANSFORMS");
                            App::checkboxes(ui, &TRANSFORM_NAMES, &mut self.enabled);
                        });

                        // advanced
                        App::card(ui, |ui| {
                            App::section_title(ui, "ADVANCED TECHNIQUES");
                            App::checkboxes(ui, &ADV_TRANSFORM_NAMES, &mut self.adv);
                            ui.add_space(4.0);
                            App::checkboxes(ui, &ADV_FILE_NAMES, &mut self.adv);
                        });

                        // output options
                        App::card(ui, |ui| {
                            App::section_title(ui, "OUTPUT");
                            ui.horizontal(|ui| {
                                ui.label("format");
                                note_drawn("combo:format");
                                egui::ComboBox::from_id_salt("fmt")
                                    .width(78.0)
                                    .selected_text(self.format.clone())
                                    .show_ui(ui, |ui| {
                                        for f in ["keep", "JPEG", "PNG", "WEBP"] {
                                            ui.selectable_value(&mut self.format, f.to_string(), f);
                                        }
                                    });
                                ui.add_space(6.0);
                                ui.label("metadata");
                                note_drawn("combo:metadata");
                                egui::ComboBox::from_id_salt("meta")
                                    .width(78.0)
                                    .selected_text(self.metadata.clone())
                                    .show_ui(ui, |ui| {
                                        for m in ["strip", "keep", "fake"] {
                                            ui.selectable_value(&mut self.metadata, m.to_string(), m);
                                        }
                                    });
                            });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                note_drawn("cb:pad_bytes");
                                note_drawn("cb:times");
                                ui.checkbox(&mut self.pad_bytes, "pad bytes");
                                ui.checkbox(&mut self.times, "random times");
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label("folder");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.out_dir)
                                        .hint_text("pics/ next to the app")
                                        .desired_width(150.0),
                                );
                                if ui.button("...").clicked() {
                                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                        self.out_dir = d.display().to_string();
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("seed");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.seed)
                                        .hint_text("random")
                                        .desired_width(120.0),
                                );
                            });
                        });
                      });
                    });
            });

        // ---- center: file queue + before/after preview ------------------
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)))
            .show(ctx, |ui| {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                // queue strip across the top
                App::card(ui, |ui| {
                    App::section_title(ui, &format!("FILES ({})", self.files.len()));
                    ui.horizontal(|ui| {
                        if ui.button("+ Add images").clicked() {
                            self.pick_files();
                        }
                        if ui.button("+ Add folder").clicked() {
                            self.pick_folder();
                        }
                        if ui.button("Clear").clicked() {
                            self.files.clear();
                        }
                    });
                    ui.add_space(6.0);
                    if self.files.is_empty() {
                        ui.label(
                            egui::RichText::new("drop images anywhere, or use Add images")
                                .italics()
                                .color(muted),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                            let ctx2 = ui.ctx().clone();
                            for f in self.files.clone() {
                                if let Some(t) = Self::tex_for(&ctx2, &mut self.thumbs, &f, 64) {
                                    let name = f
                                        .file_name()
                                        .map(|x| x.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let mut clicked = false;
                                    ui.vertical(|ui| {
                                        ui.set_width(84.0);
                                        let [tw, th] = t.size();
                                        let (sx, sy) = (tw as f32, th as f32);
                                        let scale = (56.0 / sx.max(1.0)).min(56.0 / sy.max(1.0));
                                        let ir = ui.add(
                                            egui::Image::from_texture(&t)
                                                .max_size(Vec2::new(
                                                    (sx * scale).max(8.0),
                                                    (sy * scale).max(8.0),
                                                ))
                                                .corner_radius(6.0)
                                                .sense(egui::Sense::click()),
                                        );
                                        clicked = ir.clicked();
                                        let disp: String = name.chars().take(13).collect();
                                        ui.label(
                                            egui::RichText::new(disp)
                                                .size(10.0)
                                                .color(muted_for(ui.visuals().dark_mode)),
                                        );
                                    });
                                    if clicked {
                                        self.pending_preview = Some((f.clone(), f.clone()));
                                    }
                                }
                            }
                        });
                    }
                });

                ui.add_space(12.0);

                // before / after preview
                match &self.preview {
                    Some((s, _d, ts, td)) => {
                        App::card(ui, |ui| {
                            App::section_title(
                                ui,
                                &format!(
                                    "PREVIEW — {}",
                                    s.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default()
                                ),
                            );
                            let avail = ui.available_width();
                            let cell_w = ((avail - 24.0) / 2.0).max(120.0);
                            ui.horizontal(|ui| {
                                for (t, tag) in [(ts, "original"), (td, "cloaked")] {
                                    ui.vertical(|ui| {
                                        ui.set_width(cell_w);
                                        ui.label(egui::RichText::new(tag).size(11.0).color(muted));
                                        let [tw, th] = t.size();
                                        let (sx, sy) = (tw as f32, th as f32);
                                        let scale = (cell_w / sx.max(1.0)).min(320.0 / sy.max(1.0)).min(1.0f32);
                                        ui.add(
                                            egui::Image::from_texture(t)
                                                .max_size(Vec2::new(sx * scale, sy * scale))
                                                .corner_radius(8.0),
                                        );
                                    });
                                    ui.add_space(12.0);
                                }
                            });
                        });
                    }
                    None => {
                        App::card(ui, |ui| {
                            App::section_title(ui, "PREVIEW");
                            ui.label(
                                egui::RichText::new("run Cloak!, pick a queued image, or a result to compare")
                                    .italics()
                                    .color(muted),
                            );
                        });
                    }
                }
                });
            });
    }
}

/// Loads the app icon (`piccloak.ico`) from the working directory, if present.
///
/// Returns an [`egui::IconData`], or `None` when the file is missing (eframe
/// then falls back to its default window icon).
fn load_icon() -> Option<egui::IconData> {
    let path = std::path::Path::new("piccloak.ico");
    if !path.exists() {
        return None;
    }
    let img = image::open(path).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(egui::IconData {
        rgba: rgba.as_raw().to_vec(),
        width: w,
        height: h,
    })
}

/// Launch the native window.
///
/// # Errors
/// Propagates eframe run errors as a string.
pub fn run_gui(initial_files: Vec<PathBuf>) -> Result<(), String> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 820.0])
        .with_min_inner_size([860.0, 560.0])
        .with_title(WINDOW_TITLE);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let opts = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "PicCloak",
        opts,
        Box::new(|_cc| {
            let mut app = App::default();
            app.files = initial_files;
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}
