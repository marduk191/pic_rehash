//! Advanced anti-fingerprint techniques: sub-pixel geometry, low-frequency
//! chroma noise, vignette, LSB randomisation. Byte-level techniques live in
//! `containers`/`save`.

use crate::rng::Rng2;
use image::GenericImageView;
use crate::transforms::{add_noise_plane, resize_owned, sample_rgba};
use image::{DynamicImage, ImageBuffer, Rgb, Rgba};

/// Pixel-level advanced transforms, applied in this order.
pub const ADV_TRANSFORM_NAMES: [&str; 5] = [
    "aspect_stretch",
    "affine_shear",
    "freq_noise",
    "vignette",
    "lsb_random",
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
pub const ADV_ALL: [&str; 10] = {
    let mut all = [""; 10];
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
    let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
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

fn freq_noise(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let amp = (3.0 + 14.0 * s) as f32;
    let block = *rng.pick(&[4usize, 8, 16]);
    let (w, h) = img.dimensions();
    let sw = ((w as usize) / block).max(4);
    let sh = ((h as usize) / block).max(4);
    let mut small = vec![0u8; sw * sh];
    rng.fill(&mut small);
    // bilinear upsample small -> (w,h)
    let mut plane = vec![0f32; w as usize * h as usize];
    for y in 0..h as usize {
        let fy = ((y as f64) * (sh as f64 - 1.0) / ((h as usize - 1).max(1)) as f64)
            .clamp(0.0, (sh - 1) as f64);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f64;
        for x in 0..w as usize {
            let fx = ((x as f64) * (sw as f64 - 1.0) / ((w as usize - 1).max(1)) as f64)
                .clamp(0.0, (sw - 1) as f64);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f64;
            let p00 = f32::from(small[y0 * sw + x0]);
            let p10 = f32::from(small[y0 * sw + x1]);
            let p01 = f32::from(small[y1 * sw + x0]);
            let p11 = f32::from(small[y1 * sw + x1]);
            let top = p00 * (1.0 - wx as f32) + p10 * wx as f32;
            let bot = p01 * (1.0 - wx as f32) + p11 * wx as f32;
            plane[y * w as usize + x] = top * (1.0 - wy as f32) + bot * wy as f32;
        }
    }
    let radius = (block / 2).max(1);
    let blurred = box_blur_plane(&plane, w as usize, h as usize, radius);
    // (v - 128) * amp / 127 + 128  -> noise centred on 128, scaled by amp
    let mut out = img.clone();
    macro_rules! bump {
        ($buf:expr, $channels:expr) => {{
            let b = $buf;
            ImageBuffer::from_fn(w, h, |x, y| {
                let n = (blurred[y as usize * w as usize + x as usize] - 128.0) * amp / 127.0;
                let p = b.get_pixel(x, y);
                let mut c = p.0;
                for ch in $channels {
                    c[ch] = (i32::from(c[ch]) + n.round() as i32).clamp(0, 255) as u8;
                }
                *p
            })
        }};
    }
    // macro can't write through get_pixel; do it explicitly instead
    out = match img {
        DynamicImage::ImageRgb8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let n = (blurred[y as usize * w as usize + x as usize] - 128.0) * amp / 127.0;
                let p = b.get_pixel(x, y).0;
                Rgb([
                    (i32::from(p[0]) + n.round() as i32).clamp(0, 255) as u8,
                    (i32::from(p[1]) + n.round() as i32).clamp(0, 255) as u8,
                    (i32::from(p[2]) + n.round() as i32).clamp(0, 255) as u8,
                ])
            });
            DynamicImage::ImageRgb8(o)
        }
        DynamicImage::ImageRgba8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let n = (blurred[y as usize * w as usize + x as usize] - 128.0) * amp / 127.0;
                let p = b.get_pixel(x, y).0;
                Rgba([
                    (i32::from(p[0]) + n.round() as i32).clamp(0, 255) as u8,
                    (i32::from(p[1]) + n.round() as i32).clamp(0, 255) as u8,
                    (i32::from(p[2]) + n.round() as i32).clamp(0, 255) as u8,
                    p[3],
                ])
            });
            DynamicImage::ImageRgba8(o)
        }
        DynamicImage::ImageLuma8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let n = (blurred[y as usize * w as usize + x as usize] - 128.0) * amp / 127.0;
                image::Luma([(i32::from(b.get_pixel(x, y)[0]) + n.round() as i32).clamp(0, 255) as u8])
            });
            DynamicImage::ImageLuma8(o)
        }
        DynamicImage::ImageLumaA8(b) => {
            let o = ImageBuffer::from_fn(w, h, |x, y| {
                let n = (blurred[y as usize * w as usize + x as usize] - 128.0) * amp / 127.0;
                let p = b.get_pixel(x, y).0;
                image::LumaA([
                    (i32::from(p[0]) + n.round() as i32).clamp(0, 255) as u8,
                    p[1],
                ])
            });
            DynamicImage::ImageLumaA8(o)
        }
        other => {
            let b = other.to_rgb8();
            DynamicImage::ImageRgb8(bump!(b, [0usize, 1, 2]))
        }
    };
    let _ = add_noise_plane; // keep the import used across cfgs
    out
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
        let m = (((v - 40).max(0) as f32) / 215.0 * amp).min(60.0);
        let p = src.get_pixel(x, y).0;
        Rgb([
            (f32::from(p[0]) * m / 255.0) as u8,
            (f32::from(p[1]) * m / 255.0) as u8,
            (f32::from(p[2]) * m / 255.0) as u8,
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
