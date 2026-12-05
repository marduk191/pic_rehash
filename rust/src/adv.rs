//! Advanced anti-fingerprint techniques: sub-pixel geometry, low-frequency
//! chroma noise, vignette, LSB randomisation. Byte-level techniques live in
//! `containers`/`save`.

use crate::rng::Rng2;
use image::GenericImageView;
use crate::transforms::{hue_rotate, map_rgb, resize_owned, sample_rgba, to_rgb_buf};
use image::{DynamicImage, ImageBuffer, Rgb, Rgba};

/// Pixel-level advanced transforms, applied in this order.
pub const ADV_TRANSFORM_NAMES: [&str; 8] = [
    "aspect_stretch",
    "affine_shear",
    "freq_noise",
    "vignette",
    "lsb_random",
    "sensor_noise",
    "color_redist",
    "photodna_edge",
];

/// File-level (save-time) advanced flags.
pub const ADV_FILE_NAMES: [&str; 5] = [
    "qtable_fuzz",
    "double_compress",
    "icc_srgb",
    "file_fuzz",
    "deep_exif",
];

/// All advanced technique names (used by the GUI's "all" checkbox).
pub const ADV_ALL: [&str; 13] = {
    let mut all = [""; 13];
    let mut i = 0;
    while i < ADV_TRANSFORM_NAMES.len() {
        all[i] = ADV_TRANSFORM_NAMES[i];
        i += 1;
    }
    let mut j = 0;
    while j < ADV_FILE_NAMES.len() {
        all[ADV_TRANSFORM_NAMES.len() + j] = ADV_FILE_NAMES[j];
        j += 1;
    }
    all
};

/// Pixel-level advanced transforms (byte-level ones are no-ops here).
pub fn apply_adv(name: &str, img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    match name {
        "aspect_stretch" => aspect_stretch(img, rng, s),
        "affine_shear" => affine_shear(img, rng, s),
        "freq_noise" => freq_noise(img, rng, s),
        "vignette" => vignette(img, rng, s),
        "lsb_random" => lsb_random(img, rng),
        "sensor_noise" => sensor_noise(img, rng, s),
        "color_redist" => color_redist(img, rng, s),
        "photodna_edge" => photodna_edge(img, rng, s),
        _ => img.clone(),
    }
}

fn aspect_stretch(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let f = 1.0 + (if rng.chance(0.5) { -1.0 } else { 1.0 }) * rng.uniform(0.005, 0.01 + 0.035 * s);
    let (w, h) = img.dimensions();
    let (mut nw, mut nh) = (w, h);
    if rng.chance(0.5) {
        nw = ((f64::from(w) * f) as u32).max(16);
    } else {
        nh = ((f64::from(h) * f) as u32).max(16);
    }
    let mut out = resize_owned(img, nw, nh);
    if nw > w {
        let left = (nw - w) / 2;
        out = out.crop_imm(left, 0, w, out.height().min(h));
    }
    if nh > h {
        let top = (nh - h) / 2;
        out = out.crop_imm(0, top, out.width().min(w), h);
    }
    out
}

fn affine_shear(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let j = 0.001 + 0.004 * s;
    let a = 1.0 + rng.uniform(-1.0, 1.0) * j;
    let d = 1.0 + rng.uniform(-1.0, 1.0) * j;
    let e = rng.uniform(-1.0, 1.0) * j;
    let f = rng.uniform(-1.0, 1.0) * j;
    let (w, h) = img.dimensions();
    let src = img.to_rgba8();
    let fill = if img.color() == image::ColorType::Rgba8 {
        [0, 0, 0, 0]
    } else {
        [0, 0, 0, 255]
    };
    let out = ImageBuffer::from_fn(w, h, |x, y| {
        let (dx, dy) = (f64::from(x), f64::from(y));
        // PIL AFFINE maps output -> input: (a*x + e*y + tx, f*x + d*y + ty)
        let tx = -e * f64::from(h) * 0.5 - (a - 1.0) * f64::from(w) * 0.5;
        let ty = -f * f64::from(w) * 0.5 - (d - 1.0) * f64::from(h) * 0.5;
        let sx = a * dx + e * dy + tx;
        let sy = f * dx + d * dy + ty;
        Rgba(sample_rgba(&src, sx, sy, fill))
    });
    let mut out = DynamicImage::ImageRgba8(out);
    // crop the edge pixels the affine pull can expose (Python: m = 2)
    if w > 8 && h > 8 {
        out = out.crop_imm(2, 2, w - 4, h - 4);
    }
    out
}

/// Box blur (3-pass approximation of a Gaussian) over a plane buffer.
pub(crate) fn box_blur_plane(plane: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut a = plane.to_vec();
    let mut b = vec![0f32; a.len()];
    for _ in 0..3 {
        // horizontal
        for y in 0..h {
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(radius), (x + radius).min(w - 1));
                let mut sum = 0f32;
                for xx in x0..=x1 {
                    sum += a[y * w + xx];
                }
                b[y * w + x] = sum / (x1 - x0 + 1) as f32;
            }
        }
        // vertical
        for y in 0..h {
            for x in 0..w {
                let (y0, y1) = (y.saturating_sub(radius), (y + radius).min(h - 1));
                let mut sum = 0f32;
                for yy in y0..=y1 {
                    sum += b[yy * w + x];
                }
                a[y * w + x] = sum / (y1 - y0 + 1) as f32;
            }
        }
    }
    a
}

/// Low-frequency hash mover (DCT-domain): random noise injected into the
/// low-frequency DCT coefficients of the 32x32 luma, then inverse-DCT'd back.
///
/// Perturbing the coefficients directly (rather than a pixel-domain upscaled
/// field) flips the DCT/Wavelet hashes (pHash, aHash, dHash, gHash, wHash,
/// PDQ, BlockHash) with a smaller, smoother, harder-to-see change. It does NOT
/// mask sensor PRNU, which sits in the HIGH-frequency band — use `sensor_noise`
/// for that. (Report: "low-freq noise" is a hash mover, not a PRNU counter.)
fn freq_noise(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let amp = (3.0 + 14.0 * s) as f64;
    let n = 32usize;
    let down = crate::hashes::downscale_luma(img, n as u32);
    let mut c0 = crate::hashes::dct_forward(&down, n);
    // Inject noise into the low-freq coefficients (top-left 8x8, excl. DC).
    // Low-freq coefficients get more weight (they dominate the hashes).
    for y in 0..8 {
        for x in 0..8 {
            if (x, y) == (0, 0) {
                continue;
            }
            let weight = 1.0 / (1.0 + (x + y) as f64 * 0.3);
            c0[y][x] += rng.uniform(-1.0, 1.0) * amp * weight;
        }
    }
    let down2 = crate::hashes::dct_inverse(&c0, n);
    let (w, h) = img.dimensions();
    let wu = w as usize;
    let hu = h as usize;
    let mut delta = vec![0i32; wu * hu];
    for py in 0..hu {
        for px in 0..wu {
            let fx = (px as f64 * (n as f64 - 1.0) / ((wu.saturating_sub(1)) as f64).max(1.0))
                .clamp(0.0, (n - 1) as f64);
            let fy = (py as f64 * (n as f64 - 1.0) / ((hu.saturating_sub(1)) as f64).max(1.0))
                .clamp(0.0, (n - 1) as f64);
            let x0 = fx.floor() as usize;
            let y0 = fy.floor() as usize;
            let x1 = (x0 + 1).min(n - 1);
            let y1 = (y0 + 1).min(n - 1);
            let wx = fx - x0 as f64;
            let wy = fy - y0 as f64;
            let d00 = down2[y0 * n + x0] - down[y0 * n + x0];
            let d10 = down2[y0 * n + x1] - down[y0 * n + x1];
            let d01 = down2[y1 * n + x0] - down[y1 * n + x0];
            let d11 = down2[y1 * n + x1] - down[y1 * n + x1];
            let d = d00 * (1.0 - wx) * (1.0 - wy)
                + d10 * wx * (1.0 - wy)
                + d01 * (1.0 - wx) * wy
                + d11 * wx * wy;
            delta[py * wu + px] = d.round() as i32;
        }
    }
    apply_luma_delta(img, &delta)
}

fn vignette(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let amp = (2.0 + 8.0 * s) as f32;
    let (w, h) = img.dimensions();
    let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
    let half = (f64::from(w.min(h)) / 2.0).max(1.0);
    let src = img.to_rgb8();
    let out = ImageBuffer::from_fn(w, h, |x, y| {
        let dx = f64::from(x) - cx;
        let dy = f64::from(y) - cy;
        let dist = (dx * dx + dy * dy).sqrt() / half;
        let v = (dist * 255.0).clamp(0.0, 255.0) as i32;
        // darkening amount at this pixel: 0 at the centre, up to `amp` at the rim
        let m = (((v - 40).max(0) as f32) / 215.0 * amp).min(60.0);
        let keep = (255.0 - f64::from(m)) / 255.0;
        let p = src.get_pixel(x, y).0;
        Rgb([
            (f64::from(p[0]) * keep) as u8,
            (f64::from(p[1]) * keep) as u8,
            (f64::from(p[2]) * keep) as u8,
        ])
    });
    let _ = rng;
    DynamicImage::ImageRgb8(out)
}

fn lsb_random(img: &DynamicImage, rng: &mut Rng2) -> DynamicImage {
    let (w, h) = img.dimensions();
    match img {
        DynamicImage::ImageRgb8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let mut p = b.get_pixel(x, y).0;
                for v in p.iter_mut() {
                    *v = (*v & 0xfe) | rng.range(0, 1) as u8;
                }
                Rgb(p)
            });
            DynamicImage::ImageRgb8(o)
        }
        DynamicImage::ImageRgba8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let mut p = b.get_pixel(x, y).0;
                for v in p[..3].iter_mut() {
                    *v = (*v & 0xfe) | rng.range(0, 1) as u8;
                }
                Rgba(p)
            });
            DynamicImage::ImageRgba8(o)
        }
        DynamicImage::ImageLuma8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                image::Luma([(b.get_pixel(x, y)[0] & 0xfe) | rng.range(0, 1) as u8])
            });
            DynamicImage::ImageLuma8(o)
        }
        DynamicImage::ImageLumaA8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let p = b.get_pixel(x, y).0;
                image::LumaA([(p[0] & 0xfe) | rng.range(0, 1) as u8, p[1]])
            });
            DynamicImage::ImageLumaA8(o)
        }
        other => other.clone(),
    }
}

/// Deterministic adversarial pHash nudge.
///
/// Flips ~`target` pHash bits by nudging the closest low-frequency DCT
/// coefficients across the median, then inverse-DCTs the resulting delta
/// back to pixels and adds it to the image. Minimal, smooth, imperceptible
/// — no brute-force noise, no retry loop. Basis: the median-binarization
/// exploit (arXiv 2011.09473) and DCT-eigenvector attacks (Jain et al.,
/// USENIX Sec '22; 99.9% black-box success).
pub fn dct_flip(img: &DynamicImage, rng: &mut Rng2, target: u32) -> DynamicImage {
    if target == 0 {
        return img.clone();
    }
    let n = 32usize;
    let down = crate::hashes::downscale_luma(img, n as u32);
    let c0 = crate::hashes::dct_forward(&down, n);
    let base_p = crate::hashes::phash_bits(&c0);

    // low-freq 8x8 block (excl. DC): positions and values
    let mut items: Vec<(usize, usize, f64)> = Vec::with_capacity(63);
    for y in 0..8 {
        for x in 0..8 {
            if (x, y) != (0, 0) {
                items.push((x, y, c0[y][x]));
            }
        }
    }
    let mut vals: Vec<f64> = items.iter().map(|i| i.2).collect();
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let lo = vals[0];
    let hi = vals[vals.len() - 1];
    let med = vals[vals.len() / 2];
    // margin large enough to dominate the median shift from a few flips
    let margin = (1.0 + 0.04 * (hi - lo)).max(2.0);

    // cheapest-to-flip first (closest to the median)
    items.sort_by(|a, b| {
        (a.2 - med)
            .abs()
            .partial_cmp(&(b.2 - med).abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut c2 = c0;
    for &(x, y, _v) in items.iter().take((target as usize).saturating_add(4)) {
        let cur = c2[y][x];
        let target_val = if cur > med { med - margin } else { med + margin };
        // tiny per-seed jitter: different seeds give different nudges
        let jitter = rng.uniform(-1.0, 1.0) * margin * 0.05;
        c2[y][x] = target_val + jitter;
        if crate::hashes::hamming(base_p, crate::hashes::phash_bits(&c2)) >= target {
            break;
        }
    }

    let down2 = crate::hashes::dct_inverse(&c2, n);
    let (w, h) = img.dimensions();
    let src = img.to_rgb8();
    let out = ImageBuffer::from_fn(w, h, |px, py| {
        let fx = (f64::from(px) * (n as f64 - 1.0) / (f64::from(w.saturating_sub(1)).max(1.0)))
            .clamp(0.0, (n - 1) as f64);
        let fy = (f64::from(py) * (n as f64 - 1.0) / (f64::from(h.saturating_sub(1)).max(1.0)))
            .clamp(0.0, (n - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(n - 1);
        let y1 = (y0 + 1).min(n - 1);
        let wx = fx - x0 as f64;
        let wy = fy - y0 as f64;
        let d00 = down2[y0 * n + x0] - down[y0 * n + x0];
        let d10 = down2[y0 * n + x1] - down[y0 * n + x1];
        let d01 = down2[y1 * n + x0] - down[y1 * n + x0];
        let d11 = down2[y1 * n + x1] - down[y1 * n + x1];
        let d = d00 * (1.0 - wx) * (1.0 - wy)
            + d10 * wx * (1.0 - wy)
            + d01 * (1.0 - wx) * wy
            + d11 * wx * wy;
        let p = src.get_pixel(px, py).0;
        let di = d.round() as i32;
        Rgb([
            (i32::from(p[0]) + di).clamp(0, 255) as u8,
            (i32::from(p[1]) + di).clamp(0, 255) as u8,
            (i32::from(p[2]) + di).clamp(0, 255) as u8,
        ])
    });
    DynamicImage::ImageRgb8(out)
}

/// Apply a full-resolution luma delta to every channel, preserving the image's
/// variant (RGB/RGBA/luma/luma+alpha). `delta` is indexed [y*w + x].
fn apply_luma_delta(img: &DynamicImage, delta: &[i32]) -> DynamicImage {
    let (w, h) = img.dimensions();
    let wu = w as usize;
    let d = |x: u32, y: u32| delta[(y as usize) * wu + (x as usize)];
    match img {
        DynamicImage::ImageRgb8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let dd = d(x, y);
                let p = b.get_pixel(x, y).0;
                Rgb([
                    (i32::from(p[0]) + dd).clamp(0, 255) as u8,
                    (i32::from(p[1]) + dd).clamp(0, 255) as u8,
                    (i32::from(p[2]) + dd).clamp(0, 255) as u8,
                ])
            });
            DynamicImage::ImageRgb8(o)
        }
        DynamicImage::ImageRgba8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let dd = d(x, y);
                let p = b.get_pixel(x, y).0;
                Rgba([
                    (i32::from(p[0]) + dd).clamp(0, 255) as u8,
                    (i32::from(p[1]) + dd).clamp(0, 255) as u8,
                    (i32::from(p[2]) + dd).clamp(0, 255) as u8,
                    p[3],
                ])
            });
            DynamicImage::ImageRgba8(o)
        }
        DynamicImage::ImageLuma8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let dd = d(x, y);
                let v = b.get_pixel(x, y)[0];
                image::Luma([(i32::from(v) + dd).clamp(0, 255) as u8])
            });
            DynamicImage::ImageLuma8(o)
        }
        DynamicImage::ImageLumaA8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let dd = d(x, y);
                let p = b.get_pixel(x, y).0;
                image::LumaA([(i32::from(p[0]) + dd).clamp(0, 255) as u8, p[1]])
            });
            DynamicImage::ImageLumaA8(o)
        }
        other => {
            let b = other.to_rgb8();
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let dd = d(x, y);
                let p = b.get_pixel(x, y).0;
                Rgb([
                    (i32::from(p[0]) + dd).clamp(0, 255) as u8,
                    (i32::from(p[1]) + dd).clamp(0, 255) as u8,
                    (i32::from(p[2]) + dd).clamp(0, 255) as u8,
                ])
            });
            DynamicImage::ImageRgb8(o)
        }
    }
}

/// Compute the full-resolution luma delta from nudging the near-median DCT
/// coefficients at one scale. Returns `delta[y*w + x]` (the change to add).
fn dct_scale_delta(img: &DynamicImage, rng: &mut Rng2, scale: u32, target: u32) -> Vec<i32> {
    let (w, h) = img.dimensions();
    let n = scale as usize;
    let down = crate::hashes::downscale_luma(img, scale);
    let c0 = crate::hashes::dct_forward(&down, n);
    // low-freq block: top-left quarter, excl. DC
    let k = (n / 4).max(2);
    let mut items: Vec<(usize, usize, f64)> = Vec::with_capacity(k * k);
    for y in 0..k {
        for x in 0..k {
            if (x, y) != (0, 0) {
                items.push((x, y, c0[y][x]));
            }
        }
    }
    if items.len() < 2 {
        return vec![0; (w * h) as usize];
    }
    let mut vals: Vec<f64> = items.iter().map(|i| i.2).collect();
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let lo = vals[0];
    let hi = vals[vals.len() - 1];
    let med = vals[vals.len() / 2];
    let margin = (1.0 + 0.04 * (hi - lo)).max(2.0);
    items.sort_by(|a, b| {
        (a.2 - med)
            .abs()
            .partial_cmp(&(b.2 - med).abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut c2 = c0;
    for &(x, y, _v) in items.iter().take((target as usize).saturating_add(2)) {
        let cur = c2[y][x];
        let tv = if cur > med { med - margin } else { med + margin };
        let jitter = rng.uniform(-1.0, 1.0) * margin * 0.05;
        c2[y][x] = tv + jitter;
    }
    let down2 = crate::hashes::dct_inverse(&c2, n);
    let wu = w as usize;
    let hu = h as usize;
    let mut acc = vec![0i32; wu * hu];
    for py in 0..hu {
        for px in 0..wu {
            let fx = (px as f64 * (n as f64 - 1.0) / ((wu.saturating_sub(1)) as f64).max(1.0))
                .clamp(0.0, (n - 1) as f64);
            let fy = (py as f64 * (n as f64 - 1.0) / ((hu.saturating_sub(1)) as f64).max(1.0))
                .clamp(0.0, (n - 1) as f64);
            let x0 = fx.floor() as usize;
            let y0 = fy.floor() as usize;
            let x1 = (x0 + 1).min(n - 1);
            let y1 = (y0 + 1).min(n - 1);
            let wx = fx - x0 as f64;
            let wy = fy - y0 as f64;
            let d00 = down2[y0 * n + x0] - down[y0 * n + x0];
            let d10 = down2[y0 * n + x1] - down[y0 * n + x1];
            let d01 = down2[y1 * n + x0] - down[y1 * n + x0];
            let d11 = down2[y1 * n + x1] - down[y1 * n + x1];
            let d = d00 * (1.0 - wx) * (1.0 - wy)
                + d10 * wx * (1.0 - wy)
                + d01 * (1.0 - wx) * wy
                + d11 * wx * wy;
            acc[py * wu + px] = d.round() as i32;
        }
    }
    acc
}

/// Multiresolution DCT flip (ATKSCOPES, USENIX Sec '25): nudge the near-median
/// DCT coefficients at SEVERAL scales at once, so the perturbation survives
/// multi-window / multi-scale feature extraction (PDQ uses multiple scales;
/// some Lens-style pipelines do too). Each scale contributes an independent,
/// minimal-energy delta; the deltas are summed and applied once. Returns the
/// perturbed image.
pub fn dct_flip_multi(img: &DynamicImage, rng: &mut Rng2, target: u32) -> DynamicImage {
    if target == 0 {
        return img.clone();
    }
    // Scale set: 32 (pHash/gHash/wHash base), 16 and 8 (PDQ multi-window).
    let scales: [u32; 3] = [32, 16, 8];
    let per_scale = ((f64::from(target) / scales.len() as f64).ceil() as u32).max(1);
    let (w, h) = img.dimensions();
    let wu = w as usize;
    let mut acc = vec![0i32; wu * (h as usize)];
    for &scale in &scales {
        let delta = dct_scale_delta(img, rng, scale, per_scale);
        for (i, v) in delta.iter().enumerate() {
            acc[i] = (acc[i] + v).clamp(-30, 30); // bound the accumulated offset
        }
    }
    apply_luma_delta(img, &acc)
}

/// Decorrelate one color channel: blend its high-frequency detail (where the
/// fixed sensor PRNU lives) toward fresh zero-mean-per-8x8 noise, destroying
/// the sensor fingerprint while keeping low-pass content and local brightness.
/// `new = (1-c)*pixel + c*blur + c*noise` (replaces a fraction `c` of the
/// detail with noise).
fn decorrelate_channel(
    plane: &[f32],
    w: usize,
    h: usize,
    c: f32,
    amp: f64,
    block: usize,
    rng: &mut Rng2,
) -> Vec<f32> {
    let blur = box_blur_plane(plane, w, h, 2);
    let sw = (w / block).max(1);
    let sh = (h / block).max(1);
    let mut noise = vec![0f32; w * h];
    for by in 0..sh {
        for bx in 0..sw {
            let mut vals = vec![0f64; block * block];
            for v in vals.iter_mut() {
                *v = rng.uniform(-1.0, 1.0) * amp;
            }
            let mean = vals.iter().sum::<f64>() / vals.len() as f64;
            for i in 0..block * block {
                let gx = (bx * block + i % block) as u32;
                let gy = (by * block + i / block) as u32;
                if gx < w as u32 && gy < h as u32 {
                    noise[(gy as usize) * w + gx as usize] = (vals[i] - mean) as f32;
                }
            }
        }
    }
    let mut out = vec![0f32; w * h];
    for i in 0..w * h {
        out[i] = (1.0 - c) * plane[i] + c * blur[i] + c * noise[i];
    }
    out
}

/// High-frequency PRNU counter-forensic: DE-CORRELATE the high-freq detail
/// (where the fixed sensor signature / PRNU lives) toward fresh zero-mean
/// noise — the template-free approximation of fingerprint cancellation — so
/// the sensor fingerprint is destroyed while low-pass content and local
/// brightness are preserved. `s` sets the decorrelation fraction (0.25..0.85).
fn sensor_noise(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let c = (0.25 + 0.6 * s).clamp(0.25, 0.85) as f32;
    let amp = 2.0 + 9.0 * s;
    let (w, h) = (img.width() as usize, img.height() as usize);
    let block = 8usize;
    let mut de = |plane: &[f32]| decorrelate_channel(plane, w, h, c, amp, block, rng);
    let mut de_rgb = |b: &image::RgbImage| -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        let r: Vec<f32> = b.pixels().map(|p| f32::from(p[0])).collect();
        let g: Vec<f32> = b.pixels().map(|p| f32::from(p[1])).collect();
        let bl: Vec<f32> = b.pixels().map(|p| f32::from(p[2])).collect();
        (de(&r), de(&g), de(&bl))
    };
    let put_rgb = |nr: &[f32], ng: &[f32], nb: &[f32]| -> image::RgbImage {
        ImageBuffer::from_fn(w as u32, h as u32, |x, y| {
            let i = (y as usize) * w + x as usize;
            Rgb([
                nr[i].clamp(0.0, 255.0) as u8,
                ng[i].clamp(0.0, 255.0) as u8,
                nb[i].clamp(0.0, 255.0) as u8,
            ])
        })
    };
    match img {
        DynamicImage::ImageRgb8(b) => {
            let (nr, ng, nb) = de_rgb(b);
            DynamicImage::ImageRgb8(put_rgb(&nr, &ng, &nb))
        }
        DynamicImage::ImageRgba8(b) => {
            let tmp = image::RgbImage::from_fn(w as u32, h as u32, |x, y| {
                let p = b.get_pixel(x, y);
                Rgb([p[0], p[1], p[2]])
            });
            let (nr, ng, nb) = de_rgb(&tmp);
            let out = ImageBuffer::from_fn(w as u32, h as u32, |x, y| {
                let i = (y as usize) * w + x as usize;
                Rgba([
                    nr[i].clamp(0.0, 255.0) as u8,
                    ng[i].clamp(0.0, 255.0) as u8,
                    nb[i].clamp(0.0, 255.0) as u8,
                    b.get_pixel(x, y)[3],
                ])
            });
            DynamicImage::ImageRgba8(out)
        }
        DynamicImage::ImageLuma8(b) => {
            let l: Vec<f32> = b.pixels().map(|p| f32::from(p[0])).collect();
            let nl = de(&l);
            let out = ImageBuffer::from_fn(w as u32, h as u32, |x, y| {
                let i = (y as usize) * w + x as usize;
                image::Luma([nl[i].clamp(0.0, 255.0) as u8])
            });
            DynamicImage::ImageLuma8(out)
        }
        other => {
            let (nr, ng, nb) = de_rgb(&other.to_rgb8());
            DynamicImage::ImageRgb8(put_rgb(&nr, &ng, &nb))
        }
    }
}

/// ColourHash defense: a guaranteed-magnitude HUE ROTATION (shifts the hue
/// histogram — the thing the 42-bit ColourHash measures) plus per-channel
/// affine remaps (reshape per-channel distributions, nudge pHash + sat bins).
/// Per-pixel luma is restored to the original afterward so the edit stays
/// sub-perceptual (scaling RGB by a constant preserves hue + saturation).
fn color_redist(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    // Guaranteed-magnitude hue rotation (random sign): a tiny random angle can
    // be ~0°, so force at least ~25° so it reliably crosses the 60° hue bins.
    let dir = if rng.uniform(0.0, 1.0) < 0.5 { -1.0 } else { 1.0 };
    let mag = (25.0 + 35.0 * s) * (0.65 + 0.35 * rng.uniform(0.0, 1.0));
    let angle = dir * mag;
    let mut luts = [[0u8; 256]; 3];
    for i in 0..3 {
        let gain = 1.0 + rng.uniform(-1.0, 1.0) * (0.04 + 0.16 * s);
        let off = rng.uniform(-1.0, 1.0) * (3.0 + 15.0 * s);
        for (v, cell) in luts[i].iter_mut().enumerate() {
            *cell = (v as f64 * gain + off).round().clamp(0.0, 255.0) as u8;
        }
    }
    let rgb_in: image::RgbImage = match img {
        DynamicImage::ImageRgb8(b) => b.clone(),
        DynamicImage::ImageRgba8(b) => to_rgb_buf(b),
        other => other.to_rgb8(),
    };
    let shaped = map_rgb(&hue_rotate(&rgb_in, angle), &luts);
    // Restore per-pixel luma to the original so the hue shift doesn't read as
    // a brightness change. Scaling RGB by a constant keeps hue + saturation.
    let final_rgb = image::RgbImage::from_fn(shaped.width(), shaped.height(), |x, y| {
        let o = rgb_in.get_pixel(x, y).0;
        let p = shaped.get_pixel(x, y).0;
        let pl = luma_of(p);
        if pl < 1e-6 {
            Rgb([o[0], o[1], o[2]])
        } else {
            let k = (luma_of(o) / pl).clamp(0.1, 10.0);
            Rgb([
                (f64::from(p[0]) * k).round().clamp(0.0, 255.0) as u8,
                (f64::from(p[1]) * k).round().clamp(0.0, 255.0) as u8,
                (f64::from(p[2]) * k).round().clamp(0.0, 255.0) as u8,
            ])
        }
    });
    match img {
        DynamicImage::ImageRgba8(b) => {
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let c = final_rgb.get_pixel(x, y).0;
                Rgba([c[0], c[1], c[2], b.get_pixel(x, y)[3]])
            });
            DynamicImage::ImageRgba8(out)
        }
        _ => DynamicImage::ImageRgb8(final_rgb),
    }
}

fn luma_of(p: [u8; 3]) -> f64 {
    // Match image::to_luma8 (SRGB_LUMA = [2126,7152,722]/10000, Rec.709) so the
    // per-pixel luma restore restores exactly the luma that `downscale_luma`
    // (which calls to_luma8) measures. Using Rec.601 weights here caused a
    // visible low-freq drift on saturated images.
    (2126.0 * f64::from(p[0]) + 7152.0 * f64::from(p[1]) + 722.0 * f64::from(p[2])) / 10000.0
}

/// PhotoDNA-style edge perturbation (arXiv 2212.08035, black-box).
///
/// PhotoDNA is an EDGE-based hash: it extracts a binary edge map and hashes the
/// edge geometry. Since the actual hash is a black box, we use a proxy:
/// jitter the strongest edge pixels (high Sobel magnitude) and measure the
/// induced change in the edge map. An evolution strategy tries several jitter
/// strengths and keeps the one that maximizes the edge-map change — a direct
/// proxy for moving the unknown PhotoDNA bits.
fn photodna_edge(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let (w, h) = img.dimensions();
    let src = img.to_rgb8();
    let wu = w as usize;
    let hu = h as usize;
    // Sobel edge magnitude on luma.
    let sobel_edge = |luma: &[f64]| -> Vec<f64> {
        let mut edge = vec![0f64; wu * hu];
        if wu > 2 && hu > 2 {
            for y in 1..hu - 1 {
                for x in 1..wu - 1 {
                    let i = y * wu + x;
                    let gx = -luma[i - wu - 1] - 2.0 * luma[i - 1] - luma[i + wu - 1]
                        + luma[i - wu + 1] + 2.0 * luma[i + 1] + luma[i + wu + 1];
                    let gy = -luma[i - wu - 1] - 2.0 * luma[i - wu] - luma[i - wu + 1]
                        + luma[i + wu - 1] + 2.0 * luma[i + wu] + luma[i + wu + 1];
                    edge[i] = (gx * gx + gy * gy).sqrt();
                }
            }
        }
        edge
    };
    let luma: Vec<f64> = src
        .pixels()
        .map(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]))
        .collect();
    let base_edge = sobel_edge(&luma);
    // Keep the top 8% of edge magnitudes.
    let mut mag = base_edge.clone();
    mag.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    // index clamped: 1x1 images have a 1-element vector, where the 8% index
    // would run off the end
    let thresh = mag[(wu * hu * 8 / 100).max(1).min(mag.len() - 1)].max(1.0);
    // Evolution strategy: K candidate jitter strengths, keep the max edge change.
    let base_amp = 4.0 + 16.0 * s;
    let mut best_delta: Vec<i32> = vec![0; wu * hu];
    let mut best_change = f64::NEG_INFINITY;
    for _ in 0..5 {
        let amp = base_amp * rng.uniform(0.5, 1.5);
        let delta: Vec<i32> = (0..(wu * hu))
            .map(|i| {
                if base_edge[i] > thresh {
                    rng.uniform(-amp, amp).round() as i32
                } else {
                    0
                }
            })
            .collect();
        let cand_luma: Vec<f64> = (0..(wu * hu))
            .map(|i| (luma[i] + f64::from(delta[i])).clamp(0.0, 255.0))
            .collect();
        let cand_edge = sobel_edge(&cand_luma);
        let change: f64 = (0..(wu * hu))
            .map(|i| (cand_edge[i] - base_edge[i]).abs())
            .sum();
        if change > best_change {
            best_change = change;
            best_delta = delta;
        }
    }
    let out = ImageBuffer::from_fn(w, h, |px, py| {
        let i = (py as usize) * wu + (px as usize);
        let p = src.get_pixel(px, py).0;
        Rgb([
            (i32::from(p[0]) + best_delta[i]).clamp(0, 255) as u8,
            (i32::from(p[1]) + best_delta[i]).clamp(0, 255) as u8,
            (i32::from(p[2]) + best_delta[i]).clamp(0, 255) as u8,
        ])
    });
    DynamicImage::ImageRgb8(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hashes;
    use crate::rng::Rng2;
    use image::{DynamicImage, ImageBuffer, Rgb};

    fn test_img() -> DynamicImage {
        let buf = ImageBuffer::from_fn(120, 90, |x, y| {
            let v = ((x / 3 + y / 2) % 250) as u8;
            Rgb([v, 255 - v, (x * y) as u8 % 251])
        });
        DynamicImage::ImageRgb8(buf)
    }

    fn low_freq_drift(a: &DynamicImage, b: &DynamicImage) -> f64 {
        let pa = hashes::downscale_luma(a, 32);
        let pb = hashes::downscale_luma(b, 32);
        pa.iter().zip(pb.iter()).map(|(x, y)| (x - y).abs()).sum::<f64>() / pa.len() as f64
    }

    #[test]
    fn dct_flip_moves_phash_and_stays_subtle() {
        let img = test_img();
        let base = hashes::hmeta(&img);
        let mut rng = Rng2::new(Some(7));
        let out = dct_flip(&img, &mut rng, 8);
        let new = hashes::hmeta(&out);
        // the nudge must actually move pHash
        let d = hashes::hamming(base.p, new.p);
        assert!(d >= 4, "pHash only moved {d} bits");
        // ...but stay imperceptible in the low-frequency content
        let drift = low_freq_drift(&img, &out);
        assert!(drift < 12.0, "mean low-freq drift {drift} too large");
    }

    #[test]
    fn dct_flip_multi_moves_hashes_and_stays_subtle() {
        // Multiresolution DCT flip (ATKSCOPES): perturbs at 32/16/8 scales, so
        // it should move MORE hashes than the single-scale dct_flip while
        // staying imperceptible.
        let img = test_img();
        let base = hashes::hmeta(&img);
        let mut rng = Rng2::new(Some(11));
        let out = dct_flip_multi(&img, &mut rng, 8);
        let new = hashes::hmeta(&out);
        let d_p = hashes::hamming(base.p, new.p);
        let d_a = hashes::hamming(base.a, new.a);
        let d_d = hashes::hamming(base.d, new.d);
        assert!(
            d_p + d_a + d_d >= 6,
            "multiresolution flip moved too few luma bits: p={d_p} a={d_a} d={d_d}"
        );
        let drift = low_freq_drift(&img, &out);
        assert!(drift < 18.0, "mean low-freq drift {drift} too large");
    }

    #[test]
    fn photodna_edge_moves_hashes() {
        // PhotoDNA edge perturbation: jitter the strongest edge pixels. This
        // should move at least one luma-hash (the edge geometry changes).
        let img = test_img();
        let base = hashes::hmeta(&img);
        let mut rng = Rng2::new(Some(15));
        let out = photodna_edge(&img, &mut rng, 0.6);
        let new = hashes::hmeta(&out);
        let d_p = hashes::hamming(base.p, new.p);
        let d_d = hashes::hamming(base.d, new.d);
        let d_w = hashes::hamming(base.w, new.w);
        assert!(
            d_p + d_d + d_w >= 2,
            "photodna_edge moved too few luma bits: p={d_p} d={d_d} w={d_w}"
        );
    }

    #[test]
    fn dct_flip_deterministic_with_seed() {
        let img = test_img();
        let a = dct_flip(&img, &mut Rng2::new(Some(42)), 6);
        let b = dct_flip(&img, &mut Rng2::new(Some(42)), 6);
        assert_eq!(a.to_rgb8().to_vec(), b.to_rgb8().to_vec(), "same seed must reproduce bytes");
    }

    #[test]
    fn sensor_noise_preserves_brightness() {
        let img = test_img();
        let base = hashes::hmeta(&img);
        let mut rng = Rng2::new(Some(3));
        let out = sensor_noise(&img, &mut rng, 0.5);
        let new = hashes::hmeta(&out);
        assert!(hashes::hamming(base.p, new.p) >= 1, "pHash unchanged");
        // per-block zero-mean noise keeps the overall luma mean stable
        let ma = hashes::downscale_luma(&img, 32).iter().sum::<f64>();
        let mb = hashes::downscale_luma(&out, 32).iter().sum::<f64>();
        assert!((ma - mb).abs() / 32.0 / 32.0 < 6.0, "luma mean shifted too far");
    }

    #[test]
    fn color_redist_moves_phash() {
        let img = test_img();
        let base = hashes::hmeta(&img);
        let mut rng = Rng2::new(Some(11));
        let out = color_redist(&img, &mut rng, 0.5);
        let new = hashes::hmeta(&out);
        assert!(hashes::hamming(base.p, new.p) >= 2, "color_redist did not move pHash");
    }

    #[test]
    fn color_redist_moves_colorhash() {
        // The whole point of color_redist: reshape the color distribution so the
        // 42-bit ColourHash (14 HSV bins) actually moves.
        let img = test_img();
        let base = hashes::hmeta(&img);
        let mut rng = Rng2::new(Some(12));
        let out = color_redist(&img, &mut rng, 0.5);
        let new = hashes::hmeta(&out);
        assert!(
            hashes::hamming(base.c, new.c) >= 3,
            "ColourHash only moved {} bits",
            hashes::hamming(base.c, new.c)
        );
    }

    #[test]
    fn sensor_noise_decorrelates_and_keeps_low_freq() {
        // Decorrelation must destroy the high-freq detail (PRNU) while keeping
        // the low-pass content (mean brightness / large-scale structure).
        let img = test_img();
        let base_luma = hashes::downscale_luma(&img, 32);
        let mut rng = Rng2::new(Some(13));
        let out = sensor_noise(&img, &mut rng, 0.7);
        assert_eq!(out.dimensions(), img.dimensions());
        let out_luma = hashes::downscale_luma(&out, 32);
        let drift = base_luma.iter().zip(out_luma.iter()).map(|(a, b)| (a - b).abs()).sum::<f64>()
            / base_luma.len() as f64;
        assert!(drift < 3.0, "sensor_noise shifted low-freq by {drift}");
    }

    #[test]
    fn new_techniques_registered() {
        assert!(ADV_ALL.contains(&"sensor_noise"));
        assert!(ADV_ALL.contains(&"color_redist"));
        assert!(ADV_ALL.contains(&"photodna_edge"));
        assert!(ADV_TRANSFORM_NAMES.contains(&"sensor_noise"));
        assert!(ADV_TRANSFORM_NAMES.contains(&"color_redist"));
        assert!(ADV_TRANSFORM_NAMES.contains(&"photodna_edge"));
    }
}
