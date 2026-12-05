//! Basic pixel transforms — ported from the Python engine, same
//! distributions and clamping so the presets behave the same.

use crate::rng::Rng2;
use image::GenericImageView;
use image::{DynamicImage, GrayImage, ImageBuffer, Luma, LumaA, Rgb, Rgba};

/// Apply an enabled transform by name (None when the name is unknown).
pub fn apply(name: &str, img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    match name {
        "crop_edges" => crop_edges(img, rng, s),
        "micro_rotate" => micro_rotate(img, rng, s),
        "micro_resize" => micro_resize(img, rng, s),
        "color_jitter" => color_jitter(img, rng, s),
        "gamma" => gamma(img, rng, s),
        "noise" => noise(img, rng, s),
        "pixel_jitter" => pixel_jitter(img, rng, s),
        _ => img.clone(),
    }
}

fn sat(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

pub(crate) fn crop_edges(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        // too small to crop safely: `w - 8` would underflow
        return img.clone();
    }
    let mut m = rng.range(1, 2 + (18.0 * s) as i64) as u32;
    if w < 4 * m + 8 || h < 4 * m + 8 {
        m = 1;
    }
    let (l, t, r, b) = (
        rng.usize_range(0, m as usize) as u32,
        rng.usize_range(0, m as usize) as u32,
        rng.usize_range(0, m as usize) as u32,
        rng.usize_range(0, m as usize) as u32,
    );
    if l + r >= w - 8 || t + b >= h - 8 {
        return img.clone();
    }
    img.crop_imm(l, t, w - r, h - b)
}

/// Bilinear inverse-map rotation around the image center (black fill).
fn rotate_bilinear(img: &DynamicImage, deg: f64, fill: [u8; 4]) -> DynamicImage {
    let (w, h) = img.dimensions();
    let rad = deg.to_radians();
    let (cos, sin) = (rad.cos(), rad.sin());
    let cx = f64::from(w) / 2.0;
    let cy = f64::from(h) / 2.0;
    match img {
        DynamicImage::ImageRgb8(src) => {
            let out = ImageBuffer::from_fn(w, h, |x, y| {
                let (dx, dy) = (f64::from(x) - cx, f64::from(y) - cy);
                // PIL rotate(ang) rotates content CCW: source = R(-ang) * dest
                let sx = cos * dx + sin * dy + cx;
                let sy = -sin * dx + cos * dy + cy;
                let p = sample_rgba(src, sx, sy, fill);
                Rgb([p[0], p[1], p[2]])
            });
            DynamicImage::ImageRgb8(out)
        }
        DynamicImage::ImageRgba8(src) => {
            let out = ImageBuffer::from_fn(w, h, |x, y| {
                let (dx, dy) = (f64::from(x) - cx, f64::from(y) - cy);
                let sx = cos * dx + sin * dy + cx;
                let sy = -sin * dx + cos * dy + cy;
                Rgba(sample_rgba(src, sx, sy, fill))
            });
            DynamicImage::ImageRgba8(out)
        }
        DynamicImage::ImageLuma8(src) => {
            let out = ImageBuffer::from_fn(w, h, |x, y| {
                let (dx, dy) = (f64::from(x) - cx, f64::from(y) - cy);
                let sx = cos * dx + sin * dy + cx;
                let sy = -sin * dx + cos * dy + cy;
                Luma([sample_rgba(src, sx, sy, fill)[0]])
            });
            DynamicImage::ImageLuma8(out)
        }
        other => {
            let src = other.to_rgba8();
            let out = ImageBuffer::from_fn(w, h, |x, y| {
                let (dx, dy) = (f64::from(x) - cx, f64::from(y) - cy);
                let sx = cos * dx + sin * dy + cx;
                let sy = -sin * dx + cos * dy + cy;
                Rgba(sample_rgba(&src, sx, sy, fill))
            });
            DynamicImage::ImageRgba8(out)
        }
    }
}

pub(crate) fn sample_rgba<P>(src: &ImageBuffer<P, Vec<u8>>, sx: f64, sy: f64, fill: [u8; 4]) -> [u8; 4]
where
    P: image::Pixel<Subpixel = u8> + Clone,
{
    let (w, h) = src.dimensions();
    if sx < 0.0 || sy < 0.0 || sx > f64::from(w - 1) || sy > f64::from(h - 1) {
        return fill;
    }
    let x0 = sx.floor() as u32;
    let y0 = sy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = sx - f64::from(x0);
    let fy = sy - f64::from(y0);
    let p00 = src.get_pixel(x0, y0).to_rgba().0;
    let p10 = src.get_pixel(x1, y0).to_rgba().0;
    let p01 = src.get_pixel(x0, y1).to_rgba().0;
    let p11 = src.get_pixel(x1, y1).to_rgba().0;
    let mut out = [0u8; 4];
    for c in 0..4 {
        let top = f64::from(p00[c]) * (1.0 - fx) + f64::from(p10[c]) * fx;
        let bot = f64::from(p01[c]) * (1.0 - fx) + f64::from(p11[c]) * fx;
        out[c] = (top * (1.0 - fy) + bot * fy + 0.5) as u8;
    }
    out
}

pub(crate) fn micro_rotate(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let sign = if rng.chance(0.5) { -1.0 } else { 1.0 };
    let ang = sign * rng.uniform(0.15, 0.35 + 1.65 * s);
    let fill = if img.color() == image::ColorType::Rgba8 {
        [0, 0, 0, 0]
    } else {
        [0, 0, 0, 255]
    };
    let out = rotate_bilinear(img, ang, fill);
    // crop away the filled corners so no black triangles survive
    let rad = ang.abs().to_radians();
    let (w, h) = out.dimensions();
    let m = (f64::from(w.max(h)) * rad.tan()) as u32 + 2;
    if w > 4 * m + 8 && h > 4 * m + 8 {
        out.crop_imm(m, m, w - 2 * m, h - 2 * m)
    } else {
        out
    }
}

pub(crate) fn micro_resize(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let f = 1.0 + rng.uniform(-1.0, 1.0) * (0.005 + 0.055 * s);
    let (w, h) = img.dimensions();
    let nw = ((f64::from(w) * f) as u32).max(16);
    let nh = ((f64::from(h) * f) as u32).max(16);
    resize_owned(img, nw, nh)
}

/// Shared resize with Lanczos3 (matches PIL LANCZOS usage).
pub(crate) fn resize_owned(img: &DynamicImage, nw: u32, nh: u32) -> DynamicImage {
    use image::imageops::FilterType;
    match img {
        DynamicImage::ImageRgb8(b) => DynamicImage::ImageRgb8(image::imageops::resize(b, nw, nh, FilterType::Lanczos3)),
        DynamicImage::ImageRgba8(b) => DynamicImage::ImageRgba8(image::imageops::resize(b, nw, nh, FilterType::Lanczos3)),
        DynamicImage::ImageLuma8(b) => DynamicImage::ImageLuma8(image::imageops::resize(b, nw, nh, FilterType::Lanczos3)),
        DynamicImage::ImageLumaA8(b) => DynamicImage::ImageLumaA8(image::imageops::resize(b, nw, nh, FilterType::Lanczos3)),
        other => {
            let b = other.to_rgba8();
            DynamicImage::ImageRgba8(image::imageops::resize(&b, nw, nh, FilterType::Lanczos3))
        }
    }
}

pub(crate) fn color_jitter(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let br = 1.0 + rng.uniform(-1.0, 1.0) * (0.003 + 0.012 * s);
    let co = 1.0 + rng.uniform(-1.0, 1.0) * (0.003 + 0.012 * s);
    // combined per-channel LUT: brightness then contrast around gray 128
    let mut base = [0u8; 256];
    for (v, cell) in base.iter_mut().enumerate() {
        let b = (v as f64 * br).round().clamp(0.0, 255.0);
        *cell = (128.0 + (b - 128.0) * co).round().clamp(0.0, 255.0) as u8;
    }
    let mut luts = [base, base, base];
    for i in 0..3 {
        let mut off = rng.range(-1, 1) as i32;
        if s > 0.5 && rng.chance(0.5) {
            off += if rng.chance(0.5) { -1 } else { 1 };
        }
        if off != 0 {
            for (v, cell) in luts[i].iter_mut().enumerate() {
                *cell = sat(i32::from(base[v]) + off);
            }
        }
    }
    match img {
        DynamicImage::ImageRgb8(b) => DynamicImage::ImageRgb8(map_rgb(b, &luts)),
        DynamicImage::ImageRgba8(b) => {
            let rgb = map_rgb(&to_rgb_buf(b), &luts);
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let c = rgb.get_pixel(x, y).0;
                Rgba([c[0], c[1], c[2], b.get_pixel(x, y)[3]])
            });
            DynamicImage::ImageRgba8(out)
        }
        DynamicImage::ImageLuma8(b) => {
            // PIL path converts L -> RGB (mode becomes RGB, like Python)
            let rgb8 = to_rgb_from_luma(b);
            DynamicImage::ImageRgb8(map_rgb(&rgb8, &luts))
        }
        DynamicImage::ImageLumaA8(b) => {
            let rgb8 = to_rgb_from_luma(&GrayImage::from_fn(b.width(), b.height(), |x, y| Luma([b.get_pixel(x, y)[0]])));
            let mapped = map_rgb(&rgb8, &luts);
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let c = mapped.get_pixel(x, y).0;
                Rgba([c[0], c[1], c[2], b.get_pixel(x, y)[1]])
            });
            DynamicImage::ImageRgba8(out)
        }
        other => {
            let b = other.to_rgb8();
            DynamicImage::ImageRgb8(map_rgb(&b, &luts))
        }
    }
}

pub(crate) fn to_rgb_buf(src: &image::RgbaImage) -> image::RgbImage {
    ImageBuffer::from_fn(src.width(), src.height(), |x, y| {
        let p = src.get_pixel(x, y).0;
        Rgb([p[0], p[1], p[2]])
    })
}

fn to_rgb_from_luma(src: &GrayImage) -> image::RgbImage {
    ImageBuffer::from_fn(src.width(), src.height(), |x, y| {
        let v = src.get_pixel(x, y)[0];
        Rgb([v, v, v])
    })
}

pub(crate) fn map_rgb(src: &image::RgbImage, luts: &[[u8; 256]; 3]) -> image::RgbImage {
    ImageBuffer::from_fn(src.width(), src.height(), |x, y| {
        let p = src.get_pixel(x, y).0;
        Rgb([luts[0][usize::from(p[0])], luts[1][usize::from(p[1])], luts[2][usize::from(p[2])]])
    })
}

/// Rotate the hue of an RGB image by `angle` degrees. Directly shifts the hue
/// histogram — the thing the 42-bit ColourHash actually measures — where a
/// per-channel affine remap barely moves it.
pub(crate) fn hue_rotate(src: &image::RgbImage, angle: f64) -> image::RgbImage {
    ImageBuffer::from_fn(src.width(), src.height(), |x, y| {
        let p = src.get_pixel(x, y).0;
        let r = f64::from(p[0]) / 255.0;
        let g = f64::from(p[1]) / 255.0;
        let b = f64::from(p[2]) / 255.0;
        let mx = r.max(g).max(b);
        let mn = r.min(g).min(b);
        let delta = mx - mn;
        let (h0, s, v) = if delta == 0.0 {
            (0.0, 0.0, mx)
        } else {
            let h = if mx == r {
                ((g - b) / delta).rem_euclid(6.0) * 60.0
            } else if mx == g {
                ((b - r) / delta + 2.0) * 60.0
            } else {
                ((r - g) / delta + 4.0) * 60.0
            };
            (h, delta / mx, mx)
        };
        let h = (h0 + angle).rem_euclid(360.0);
        let c = v * s;
        let hp = h / 60.0;
        let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
        let m = v - c;
        let (r1, g1, b1) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        Rgb([
            ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ])
    })
}

pub(crate) fn gamma(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let g = 1.0 + rng.uniform(-1.0, 1.0) * (0.004 + 0.03 * s);
    let mut lut = [0u8; 256];
    for (v, cell) in lut.iter_mut().enumerate() {
        *cell = (255.0 * ((v as f64 / 255.0).powf(g)) + 0.5) as u8;
    }
    let luts = [lut, lut, lut];
    match img {
        DynamicImage::ImageRgb8(b) => DynamicImage::ImageRgb8(map_rgb(b, &luts)),
        DynamicImage::ImageRgba8(b) => {
            let rgb = map_rgb(&to_rgb_buf(b), &luts);
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let c = rgb.get_pixel(x, y).0;
                Rgba([c[0], c[1], c[2], b.get_pixel(x, y)[3]])
            });
            DynamicImage::ImageRgba8(out)
        }
        DynamicImage::ImageLuma8(b) => {
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| Luma([lut[usize::from(b.get_pixel(x, y)[0])]]));
            DynamicImage::ImageLuma8(out)
        }
        DynamicImage::ImageLumaA8(b) => {
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let p = b.get_pixel(x, y).0;
                LumaA([lut[usize::from(p[0])], p[1]])
            });
            DynamicImage::ImageLumaA8(out)
        }
        other => {
            let b = other.to_rgb8();
            DynamicImage::ImageRgb8(map_rgb(&b, &luts))
        }
    }
}

/// Add a random plane: each channel += gaussian(sigma), saturated.
pub(crate) fn add_noise_plane(img: &DynamicImage, rng: &mut Rng2, sigma: f64) -> DynamicImage {
    match img {
        DynamicImage::ImageRgb8(b) => {
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let p = b.get_pixel(x, y).0;
                Rgb([
                    sat(i32::from(p[0]) + rng.gauss(sigma).round() as i32),
                    sat(i32::from(p[1]) + rng.gauss(sigma).round() as i32),
                    sat(i32::from(p[2]) + rng.gauss(sigma).round() as i32),
                ])
            });
            DynamicImage::ImageRgb8(out)
        }
        DynamicImage::ImageRgba8(b) => {
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let p = b.get_pixel(x, y).0;
                Rgba([
                    sat(i32::from(p[0]) + rng.gauss(sigma).round() as i32),
                    sat(i32::from(p[1]) + rng.gauss(sigma).round() as i32),
                    sat(i32::from(p[2]) + rng.gauss(sigma).round() as i32),
                    p[3],
                ])
            });
            DynamicImage::ImageRgba8(out)
        }
        DynamicImage::ImageLuma8(b) => {
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                Luma([sat(i32::from(b.get_pixel(x, y)[0]) + rng.gauss(sigma).round() as i32)])
            });
            DynamicImage::ImageLuma8(out)
        }
        DynamicImage::ImageLumaA8(b) => {
            let out = ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let p = b.get_pixel(x, y).0;
                LumaA([sat(i32::from(p[0]) + rng.gauss(sigma).round() as i32), p[1]])
            });
            DynamicImage::ImageLumaA8(out)
        }
        other => {
            let b = other.to_rgb8();
            DynamicImage::ImageRgb8(ImageBuffer::from_fn(b.width(), b.height(), |x, y| {
                let p = b.get_pixel(x, y).0;
                Rgb([
                    sat(i32::from(p[0]) + rng.gauss(sigma).round() as i32),
                    sat(i32::from(p[1]) + rng.gauss(sigma).round() as i32),
                    sat(i32::from(p[2]) + rng.gauss(sigma).round() as i32),
                ])
            }))
        }
    }
}

pub(crate) fn noise(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let sigma = (1 + (1.0 + 6.0 * s * rng.uniform(0.6, 1.0)) as i64).max(1) as f64;
    add_noise_plane(img, rng, sigma)
}

pub(crate) fn pixel_jitter(img: &DynamicImage, rng: &mut Rng2, s: f64) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return img.clone();
    }
    let k = (f64::from(w) * f64::from(h) * (0.00004 + 0.0004 * s)) as usize + 4;
    match img {
        DynamicImage::ImageLuma8(b) => {
            let mut out = b.clone();
            for _ in 0..k {
                let x = rng.usize_range(0, (w - 1) as usize) as u32;
                let y = rng.usize_range(0, (h - 1) as usize) as u32;
                let p = out.get_pixel_mut(x, y);
                let d = *rng.pick(&[-2i32, -1, 1, 2]);
                p[0] = sat(i32::from(p[0]) + d);
            }
            DynamicImage::ImageLuma8(out)
        }
        DynamicImage::ImageRgb8(b) => {
            let mut out = b.clone();
            for _ in 0..k {
                let x = rng.usize_range(0, (w - 1) as usize) as u32;
                let y = rng.usize_range(0, (h - 1) as usize) as u32;
                let c = rng.usize_range(0, 2);
                let p = out.get_pixel_mut(x, y);
                let d = *rng.pick(&[-2i32, -1, 1, 2]);
                p[c] = sat(i32::from(p[c]) + d);
            }
            DynamicImage::ImageRgb8(out)
        }
        // RGBA/LA/other: no-op in the Python engine too
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_rotate_shifts_red_to_green() {
        // pure red -> rotate 120deg -> should be green-dominant
        let img = ImageBuffer::from_fn(4, 4, |_, _| Rgb([255, 0, 0]));
        let out = hue_rotate(&img, 120.0);
        let p = out.get_pixel(0, 0).0;
        // green channel should now be the max and far above red
        assert!(p[1] > 200, "green={}", p[1]);
        assert!(p[0] < 40, "red={}", p[0]);
        assert!(p[2] < 40, "blue={}", p[2]);
    }

    #[test]
    fn hue_rotate_zero_is_identity() {
        let img = ImageBuffer::from_fn(4, 4, |_, _| Rgb([200, 120, 60]));
        let out = hue_rotate(&img, 0.0);
        let p = out.get_pixel(0, 0).0;
        // within rounding tolerance
        assert!((p[0] as i32 - 200).abs() <= 1);
        assert!((p[1] as i32 - 120).abs() <= 1);
        assert!((p[2] as i32 - 60).abs() <= 1);
    }
}
