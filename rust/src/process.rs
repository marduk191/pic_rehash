//! Orchestration: load -> basic transforms (with pHash-targeted retry) ->
//! advanced pixel layer -> optional double-compress -> save -> rehash report.

use crate::adv;
use image::GenericImageView;
use crate::containers;
use crate::exif;
use crate::hashes::{self, FileHashes};
use crate::opts::Opts;
use crate::rng::Rng2;
use crate::save::{self, MetadataMode};
use crate::transforms;
use image::{DynamicImage, ImageDecoder, ImageFormat};
use std::path::{Path, PathBuf};

/// Per-file outcome, mirroring the Python report dict.
#[derive(Debug, Clone)]
pub struct Report {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub in_bytes: u64,
    pub out_bytes: u64,
    pub src_md5: String,
    pub dst_md5: String,
    pub dist_a: u32,
    pub dist_d: u32,
    pub dist_p: u32,
    pub dist_g: u32,
    pub dist_w: u32,
    pub dist_q: u32,
    pub dist_c: u32,
    pub dist_b: u32,
    pub c2pa: bool,
    pub tries: u32,
    pub format: String,
    pub ok: bool,
}

/// Quick identity info for the GUI probe lines.
pub struct Probe {
    pub size: u64,
    pub md5: String,
    pub phash: String,
    pub dims: (u32, u32),
}

/// Probe a file's size/md5/pHash/dims (fresh read from disk).
///
/// # Errors
/// Propagates I/O and decode errors.
pub fn probe(path: &Path) -> Result<Probe, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let img = decode_bytes(&bytes).map_err(|e| e.to_string())?;
    let p = hashes::hmeta(&img);
    Ok(Probe {
        size: bytes.len() as u64,
        md5: hashes::file_hashes_bytes(&bytes).md5,
        phash: format!("{:016x}", p.p),
        dims: img.dimensions(),
    })
}

/// Decode with EXIF orientation applied.
fn decode_bytes(bytes: &[u8]) -> Result<DynamicImage, String> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// Resolve the output format from the source format + user preference.
#[must_use]
pub fn resolve_format(src_fmt: &str, want: &str) -> String {
    if !want.is_empty() && want != "keep" {
        return want.to_uppercase();
    }
    match src_fmt {
        "JPEG" | "PNG" | "WEBP" | "TIFF" | "BMP" => src_fmt.to_string(),
        _ => "PNG".to_string(),
    }
}

fn out_ext(fmt: &str) -> &'static str {
    match fmt {
        "JPEG" => ".jpg",
        "PNG" => ".png",
        "WEBP" => ".webp",
        "TIFF" => ".tif",
        "BMP" => ".bmp",
        _ => ".png",
    }
}

/// Detect the source format name as PIL would report it.
fn detect_format(src: &Path) -> String {
    if let Ok(bytes) = std::fs::read(src) {
        if let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format() {
            if let Some(fmt) = reader.format() {
                return match fmt {
                    ImageFormat::Jpeg => "JPEG",
                    ImageFormat::Png => "PNG",
                    ImageFormat::WebP => "WEBP",
                    ImageFormat::Tiff => "TIFF",
                    ImageFormat::Bmp => "BMP",
                    _ => "PNG",
                }
                .to_string();
            }
        }
    }
    "PNG".to_string()
}

/// Pick the output path (correct extension, no collisions) inside `out_dir`.
///
/// # Errors
/// Propagates I/O errors from directory creation.
pub fn plan_dst(src: &Path, out_dir: &Path, opts: &Opts) -> std::io::Result<PathBuf> {
    let fmt = resolve_format(&detect_format(src), &opts.format);
    std::fs::create_dir_all(out_dir)?;
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image")
        .to_string();
    let mut path = out_dir.join(format!("{stem}_cloaked{}", out_ext(&fmt)));
    let mut n = 2;
    while path.exists() {
        path = out_dir.join(format!("{stem}_cloaked{n}{}", out_ext(&fmt)));
        n += 1;
    }
    Ok(path)
}

/// Prepare the image for the target format (PIL _prepare port):
/// alpha flattened onto white for opaque formats.
fn prepare(img: &DynamicImage, fmt: &str) -> DynamicImage {
    match fmt {
        "PNG" => {
            if matches!(
                img,
                DynamicImage::ImageRgb8(_)
                    | DynamicImage::ImageRgba8(_)
                    | DynamicImage::ImageLuma8(_)
                    | DynamicImage::ImageLumaA8(_)
            ) {
                img.clone()
            } else {
                DynamicImage::ImageRgba8(img.to_rgba8())
            }
        }
        _ => {
            if let DynamicImage::ImageRgba8(rgba) = img {
                // paste onto white like PIL
                let out = image::ImageBuffer::from_fn(rgba.width(), rgba.height(), |x, y| {
                    let p = rgba.get_pixel(x, y).0;
                    let a = p[3] as f64 / 255.0;
                    let blend = |c: u8| (255.0 * (1.0 - a) + f64::from(c) * a + 0.5) as u8;
                    image::Rgb([blend(p[0]), blend(p[1]), blend(p[2])])
                });
                DynamicImage::ImageRgb8(out)
            } else if let DynamicImage::ImageLumaA8(la) = img {
                let out = image::ImageBuffer::from_fn(la.width(), la.height(), |x, y| {
                    let p = la.get_pixel(x, y).0;
                    let a = p[1] as f64 / 255.0;
                    let v = (255.0 * (1.0 - a) + f64::from(p[0]) * a + 0.5) as u8;
                    image::Rgb([v, v, v])
                });
                DynamicImage::ImageRgb8(out)
            } else {
                DynamicImage::ImageRgb8(img.to_rgb8())
            }
        }
    }
}

/// Perturb one image.
///
/// # Errors
/// Returns a human-readable error when load/save fails.
pub fn process_one(src: &Path, dst: &Path, opts: &Opts, seed: Option<u64>) -> Result<Report, String> {
    let mut rng = Rng2::new(seed);
    let src_bytes = std::fs::read(src).map_err(|e| e.to_string())?;
    let src_h: FileHashes = hashes::file_hashes_bytes(&src_bytes);
    let adv: Vec<String> = opts.adv.clone();
    let img = decode_bytes(&src_bytes)?;
    let base = hashes::hmeta(&img);
    let c2pa = containers::has_c2pa(&src_bytes);
    let fmt_in = detect_format(src);
    let fmt = resolve_format(&fmt_in, &opts.format);
    let src_quant: Vec<(u8, Vec<u8>)> = if fmt == "JPEG" && adv.iter().any(|a| a == "qtable_fuzz") {
        containers::jpeg_dqt_tables(&src_bytes)
    } else {
        Vec::new()
    };
    let metadata = match opts.metadata.as_str() {
        "fake" => MetadataMode::Fake,
        "keep" => {
            let tiff = if fmt_in == "JPEG" {
                containers::jpeg_extract_exif(&src_bytes)
            } else if fmt_in == "PNG" {
                containers::png_extract_exif(&src_bytes)
            } else if fmt_in == "WEBP" {
                containers::webp_extract_exif(&src_bytes)
            } else {
                None
            };
            match tiff {
                Some(t) => MetadataMode::Keep(t),
                None => MetadataMode::Strip,
            }
        }
        _ => MetadataMode::Strip,
    };
    let work0 = prepare(&img, &fmt);

    let enabled: Vec<String> = crate::TRANSFORM_NAMES
        .iter()
        .filter(|n| opts.enabled.iter().any(|e| e == *n))
        .map(|s| s.to_string())
        .collect();
    let strength = opts.strength;
    let min_dist = opts.min_dist;

    let build = |scale: f64, rng: &mut Rng2| -> DynamicImage {
        let mut cur = work0.clone();
        let amp = (strength * scale).min(1.6);
        for name in &enabled {
            cur = transforms::apply(name, &cur, rng, amp);
        }
        cur
    };

    let mut work = build(1.0, &mut rng);
    let mut tries = 0u32;
    // Deterministic DCT steering (arXiv 2011.09473 / Jain et al., USENIX '22):
    // flip the low-freq coefficients nearest the pHash median until the WHOLE
    // luma-hash set (pHash/aHash/dHash/gHash/wHash/PDQ/BlockHash) clears its
    // floor — a 256-bit hash needs 4x the 64-bit distance to count as "far".
    // --no-steer falls back to the old noisy retry loop (same full-set check).
    if min_dist > 0 {
        let mut target = min_dist.max(2);
        loop {
            let h = hashes::hmeta(&work);
            let short = hashes::max_luma_shortfall(&base, &h, min_dist);
            if short == 0 || tries >= (if opts.steer { 4 } else { 5 }) {
                break;
            }
            tries += 1;
            if opts.steer {
                // Multiresolution DCT flip (ATKSCOPES, USENIX Sec '25): nudge
                // near-median coefficients at 32/16/8 scales so the perturbation
                // survives multi-window / multi-scale extraction (PDQ etc.).
                work = adv::dct_flip_multi(&work, &mut rng, target.max(short).min(64));
            } else {
                work = build(1.0 + 0.7 * f64::from(tries), &mut rng);
            }
            target = target.max(short).saturating_add(4).min(64);
        }
    }

    // advanced pixel layer (lsb_random last, like the Python engine)
    for name in adv::ADV_TRANSFORM_NAMES {
        if adv.iter().any(|a| a == name) {
            work = adv::apply_adv(name, &work, &mut rng, strength);
        }
    }

    // deliberate double-compression history for JPEG/WebP output
    if adv.iter().any(|a| a == "double_compress") && (fmt == "JPEG" || fmt == "WEBP") {
        let q1 = rng.range(52, 72) as u8;
        let mut buf: Vec<u8> = Vec::new();
        {
            use jpeg_encoder::{ColorType, Encoder};
            let rgb = work.to_rgb8();
            Encoder::new(&mut buf, q1)
                .encode(rgb.as_raw(), rgb.width() as u16, rgb.height() as u16, ColorType::Rgb)
                .map_err(|e| e.to_string())?;
        }
        work = prepare(&decode_bytes(&buf)?, &fmt);
    }

    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    save::save_image(&work, dst, &fmt, &adv, &metadata, &src_quant, &mut rng, opts.pad_bytes)
        .map_err(|e| e.to_string())?;

    if opts.times {
        let t = exif::fake_unix_time(&mut rng);
        set_times(dst, t).map_err(|e| e.to_string())?;
    }

    let dst_bytes = std::fs::read(dst).map_err(|e| e.to_string())?;
    let dst_h = hashes::file_hashes_bytes(&dst_bytes);
    let out_im = decode_bytes(&dst_bytes)?;
    let new_h = hashes::hmeta(&out_im);

    let md5_changed = dst_h.md5 != src_h.md5;
    let dist_a = hashes::hamming(base.a, new_h.a);
    let dist_d = hashes::hamming(base.d, new_h.d);
    let dist_p = hashes::hamming(base.p, new_h.p);
    let dist_g = hashes::hamming(base.g, new_h.g);
    let dist_w = hashes::hamming(base.w, new_h.w);
    let dist_q = hashes::hamming256(&base.q, &new_h.q);
    let dist_c = hashes::hamming(base.c, new_h.c);
    let dist_b = hashes::hamming256(&base.b, &new_h.b);
    Ok(Report {
        src: src.to_path_buf(),
        dst: dst.to_path_buf(),
        in_bytes: src_bytes.len() as u64,
        out_bytes: dst_bytes.len() as u64,
        src_md5: src_h.md5,
        dst_md5: dst_h.md5,
        dist_a,
        dist_d,
        dist_p,
        dist_g,
        dist_w,
        dist_q,
        dist_c,
        dist_b,
        c2pa,
        tries: tries + 1,
        format: fmt,
        ok: dist_p >= min_dist.max(1) && md5_changed,
    })
}

fn set_times(path: &Path, unix_secs: i64) -> std::io::Result<()> {
    use std::fs::File;
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime};
    let t = SystemTime::UNIX_EPOCH + Duration::from_secs(unix_secs.max(0) as u64);
    let f = File::options().write(true).open(path)?;
    f.set_times(FileTimes::new().set_accessed(t).set_modified(t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn make_src(dir: &Path, name: &str, fmt: &str) -> PathBuf {
        let buf = ImageBuffer::from_fn(120, 90, |x, y| {
            let v = ((x / 3 + y / 2) % 250) as u8;
            Rgb([v, 255 - v, (x * y) as u8 % 251])
        });
        let p = dir.join(format!("{name}.{fmt}"));
        DynamicImage::ImageRgb8(buf).save(&p).unwrap();
        p
    }

    #[test]
    fn medium_preset_beats_exact_hash_and_moves_phash() {
        let dir = std::env::temp_dir().join("piccloak_test_med");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = make_src(&dir, "img", "jpg");
        let opts = crate::opts::default_opts("medium");
        let dst = dir.join("out.jpg");
        let rep = process_one(&src, &dst, &opts, Some(99)).unwrap();
        assert_ne!(rep.src_md5, rep.dst_md5, "md5 must change");
        assert!(rep.dist_p >= 6, "pHash dist {} < 6", rep.dist_p);
        assert!(rep.ok);
    }

    #[test]
    fn deterministic_with_same_seed() {
        let dir = std::env::temp_dir().join("piccloak_test_det");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = make_src(&dir, "img", "png");
        let opts = crate::opts::default_opts("strong");
        let a = dir.join("a.png");
        let b = dir.join("b.png");
        let ra = process_one(&src, &a, &opts, Some(7)).unwrap();
        let rb = process_one(&src, &b, &opts, Some(7)).unwrap();
        assert_eq!(ra.dst_md5, rb.dst_md5, "same seed must reproduce byte-identical output");
    }

    #[test]
    fn different_seed_changes_bytes() {
        let dir = std::env::temp_dir().join("piccloak_test_seed");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = make_src(&dir, "img", "jpg");
        let opts = crate::opts::default_opts("light");
        let a = process_one(&src, &dir.join("a.jpg"), &opts, Some(1)).unwrap();
        let b = process_one(&src, &dir.join("b.jpg"), &opts, Some(2)).unwrap();
        assert_ne!(a.dst_md5, b.dst_md5);
    }

    #[test]
    fn paranoid_all_formats() {
        let dir = std::env::temp_dir().join("piccloak_test_paranoid");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = make_src(&dir, "img", "png");
        for (fmt, want) in [("keep", "PNG"), ("JPEG", "JPEG"), ("WEBP", "WEBP")] {
            let opts = crate::opts::default_opts("paranoid");
            let opts = Opts {
                format: fmt.to_string(),
                pad_bytes: true,
                ..opts
            };
            let dst = dir.join(format!("out_{want}"));
            let rep = process_one(&src, &dst, &opts, Some(5)).unwrap();
            assert_eq!(rep.format, want);
            assert!(rep.ok, "{want}: {rep:?}");
        }
    }

    #[test]
    fn tiny_1x1_paranoid_no_panic() {
        // Regression: 1x1 images used to crash the pipeline - crop_edges
        // underflowed on `w - 8` and photodna_edge indexed past a 1-element
        // magnitude vector. The full paranoid path must survive.
        let dir = std::env::temp_dir().join("piccloak_test_tiny");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("tiny.png");
        DynamicImage::ImageRgb8(ImageBuffer::from_fn(1, 1, |_, _| Rgb([10, 200, 30])))
            .save(&src)
            .unwrap();
        let opts = crate::opts::default_opts("paranoid");
        let dst = dir.join("out.png");
        let rep = process_one(&src, &dst, &opts, Some(3)).unwrap();
        assert_ne!(rep.src_md5, rep.dst_md5, "md5 must change even for 1x1");
    }
}
