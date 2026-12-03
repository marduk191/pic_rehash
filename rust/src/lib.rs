//! PicCloak engine: perturb images so file hashes and fingerprinting
//! (cryptographic + perceptual + metadata) stop matching the original.

pub mod adv;
pub mod containers;
pub mod exif;
pub mod gui;
pub mod hashes;
pub mod opts;
pub mod process;
pub mod rng;
pub mod save;
pub mod transforms;
pub mod nnhash;

pub use opts::{Opts, PRESETS, TRANSFORM_NAMES};
pub use process::{Report, plan_dst, process_one};

/// Formats whose files the app accepts as input.
pub const IMAGE_EXTS: &[&str] = &[".jpg", ".jpeg", ".png", ".webp", ".bmp", ".tif", ".tiff"];

/// True when the path has a loadable image extension (case-insensitive).
pub fn is_image_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMAGE_EXTS.contains(&format!(".{}", e.to_lowercase()).as_str()))
        .unwrap_or(false)
}
