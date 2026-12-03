/// Settings for one cloak run, mirroring the Python engine's opts dict.
#[derive(Debug, Clone, PartialEq)]
pub struct Opts {
    /// Basic transforms to apply, in canonical order.
    pub enabled: Vec<String>,
    /// 0.05..=1.0 perturbation strength.
    pub strength: f64,
    /// Target pHash hamming distance (retry loop kicks in below it).
    pub min_dist: u32,
    /// Advanced technique names (see `adv::ADV_ALL`).
    pub adv: Vec<String>,
    /// Deterministic DCT steering (replaces the noisy pHash retry loop).
    pub steer: bool,
    /// Output format: "keep" | "JPEG" | "PNG" | "WEBP".
    pub format: String,
    /// Metadata handling: "strip" | "keep" | "fake".
    pub metadata: String,
    /// Append random bytes after the image data.
    pub pad_bytes: bool,
    /// Randomize file mtime/atime.
    pub times: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            enabled: TRANSFORM_NAMES.iter().map(|s| s.to_string()).collect(),
            strength: 0.55,
            min_dist: 6,
            adv: Vec::new(),
            steer: true,
            format: "keep".into(),
            metadata: "strip".into(),
            pad_bytes: false,
            times: true,
        }
    }
}

pub const TRANSFORM_NAMES: [&str; 7] = [
    "crop_edges",
    "micro_rotate",
    "micro_resize",
    "color_jitter",
    "gamma",
    "noise",
    "pixel_jitter",
];

/// preset label: (enabled transforms, strength, min pHash distance target)
///
/// Duplicate detectors usually flag within 5-10 bits of 64.
pub const PRESETS: [(&str, &[&str], f64, u32); 4] = [
    ("light", &["crop_edges", "noise", "pixel_jitter"], 0.30, 0),
    (
        "medium",
        &["crop_edges", "micro_rotate", "noise", "color_jitter", "pixel_jitter"],
        0.55,
        6,
    ),
    ("strong", &TRANSFORM_NAMES, 0.85, 10),
    ("paranoid", &TRANSFORM_NAMES, 0.9, 12),
];

/// advanced techniques auto-enabled per preset
///
/// NOTE: `color_redist` is deliberately in NO preset — its ±25-60° hue
/// rotation plus independent per-channel gain/offset LUTs repaint neutrals
/// (grey walls go pink, skin goes olive) and users judged that to visibly
/// destroy photos. It stays available as a manual toggle in custom mode.
pub fn preset_adv(preset: &str) -> Vec<String> {
    let names: &[&str] = match preset {
        "light" => &[],
        "medium" => &["freq_noise"],
        "strong" => &[
            "aspect_stretch",
            "affine_shear",
            "freq_noise",
            "sensor_noise",
            "photodna_edge",
            "qtable_fuzz",
            "file_fuzz",
        ],
        "paranoid" => &crate::adv::ADV_ALL,
        _ => &[],
    };
    names
        .iter()
        .filter(|n| **n != "color_redist")
        .map(|s| s.to_string())
        .collect()
}

/// Build opts for a preset label; unknown labels fall back to the
/// custom defaults (all basic transforms, medium strength).
#[must_use]
pub fn default_opts(preset: &str) -> Opts {
    if let Some((_, names, strength, min_dist)) =
        PRESETS.iter().find(|(label, ..)| *label == preset)
    {
        Opts {
            enabled: names.iter().map(|s| s.to_string()).collect(),
            strength: *strength,
            min_dist: *min_dist,
            adv: preset_adv(preset),
            ..Opts::default()
        }
    } else {
        Opts::default()
    }
}
