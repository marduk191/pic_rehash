//! File hashes (md5/sha1/sha256) and perceptual hashes.
//!
//! Perceptual set (all computed on the decoded image):
//!   a  aHash  64-bit  average-block
//!   d  dHash  64-bit  difference/gradient
//!   p  pHash  64-bit  median-threshold DCT (32x32, low-freq 8x8 excl DC)
//!   g  gHash  64-bit  gradient DCT
//!   w  wHash  64-bit  two-level Haar wavelet
//!   q  PDQ    256-bit DCT (64x64, low-freq 16x16) — Meta's web-scale hash,
//!            same DCT structure (approximation of the official algorithm).
//!
//! The DCT forward/inverse is exposed so `adv::dct_flip` can nudge the exact
//! coefficients that set pHash bits, flipping a chosen number of bits with a
//! minimal, imperceptible spatial perturbation.

use md5::Digest as _;

/// Cryptographic hashes of a file's bytes.
///
/// # Errors
/// Returns an I/O error when the file cannot be read.
pub fn file_hashes(path: &std::path::Path) -> std::io::Result<FileHashes> {
    let bytes = std::fs::read(path)?;
    Ok(file_hashes_bytes(&bytes))
}

/// Cryptographic hashes of an in-memory buffer.
#[must_use]
pub fn file_hashes_bytes(bytes: &[u8]) -> FileHashes {
    FileHashes {
        md5: hex(&md5::Md5::digest(bytes)),
        sha1: hex(&sha1::Sha1::digest(bytes)),
        sha256: hex(&sha2::Sha256::digest(bytes)),
    }
}

fn hex(d: &[u8]) -> String {
    let mut s = String::with_capacity(d.len() * 2);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHashes {
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
}

/// Perceptual fingerprint: aHash, dHash, pHash, gHash, wHash, PDQ,
/// ColourHash, and BlockHash.
#[derive(Debug, Clone, Copy)]
pub struct Perceptual {
    pub a: u64,
    pub d: u64,
    pub p: u64,
    pub g: u64,
    pub w: u64,
    pub q: [u64; 4],
    /// 42-bit ColourHash (imghash / Python imagehash) — 14 HSV distribution bins.
    pub c: u64,
    /// 256-bit BlockHash (Commons Machinery) — 16x16 block means vs median.
    pub b: [u64; 4],
}

/// Hamming distance between two 64-bit hashes.
#[must_use]
pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Hamming distance between two 256-bit (4x64) hashes.
#[must_use]
pub fn hamming256(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    let mut n = 0;
    for i in 0..4 {
        n += (a[i] ^ b[i]).count_ones();
    }
    n
}

fn gray(img: &image::DynamicImage) -> image::GrayImage {
    img.to_luma8()
}

/// Downscale to an n x n luma plane (row-major f64), Triangle filter —
/// the same resize the DCT-based hashes use.
#[must_use]
pub fn downscale_luma(img: &image::DynamicImage, n: u32) -> Vec<f64> {
    let g = image::imageops::resize(&gray(img), n, n, image::imageops::FilterType::Triangle);
    g.pixels().map(|p| f64::from(p[0])).collect()
}

fn dct_table(n: usize) -> Vec<Vec<f64>> {
    let mut c = vec![vec![0.0f64; n]; n];
    for (k, row) in c.iter_mut().enumerate() {
        let s = if k == 0 {
            (1.0 / (2.0 * n as f64)).sqrt()
        } else {
            (1.0 / n as f64).sqrt()
        };
        for (i, cell) in row.iter_mut().enumerate() {
            *cell =
                s * (std::f64::consts::PI * (2 * i + 1) as f64 * k as f64 / (2.0 * n as f64))
                    .cos();
        }
    }
    c
}

/// Orthonormal 2-D DCT of an n x n row-major plane.
///
/// Returns `out` where `out[a][b]` is the (freq_x=a, freq_y=b) coefficient —
/// the same layout the original pHash uses, so results are byte-identical.
#[must_use]
pub fn dct_forward(plane: &[f64], n: usize) -> Vec<Vec<f64>> {
    let c = dct_table(n);
    let mut tmp = vec![vec![0.0f64; n]; n];
    for r in 0..n {
        for k in 0..n {
            let mut acc = 0.0;
            for i in 0..n {
                acc += c[k][i] * plane[r * n + i];
            }
            tmp[r][k] = acc;
        }
    }
    let mut out = vec![vec![0.0f64; n]; n];
    for x in 0..n {
        for k in 0..n {
            let mut acc = 0.0;
            for i in 0..n {
                acc += c[k][i] * tmp[i][x];
            }
            out[x][k] = acc;
        }
    }
    out
}

/// Inverse of `dct_forward`: recovers the n x n row-major plane.
#[must_use]
pub fn dct_inverse(out: &[Vec<f64>], n: usize) -> Vec<f64> {
    let c = dct_table(n);
    let mut g = vec![0.0f64; n * n];
    for i in 0..n {
        for j in 0..n {
            let mut acc = 0.0;
            for k in 0..n {
                for f in 0..n {
                    acc += c[k][i] * out[f][k] * c[f][j];
                }
            }
            g[i * n + j] = 4.0 * acc;
        }
    }
    g
}

/// pHash bits from a 32x32 DCT: median-threshold the low-freq 8x8 block
/// (excluding DC), reading `out[y][x]` exactly as the original did.
#[must_use]
pub fn phash_bits(out: &[Vec<f64>]) -> u64 {
    let mut low: Vec<f64> = Vec::with_capacity(63);
    for y in 0..8 {
        for x in 0..8 {
            if (x, y) != (0, 0) {
                low.push(out[y][x]);
            }
        }
    }
    low.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med = low[low.len() / 2];
    let mut val = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            val <<= 1;
            if (x, y) != (0, 0) && out[y][x] > med {
                val |= 1;
            }
        }
    }
    val
}

fn avg_hash(img: &image::DynamicImage) -> u64 {
    let g = image::imageops::resize(&gray(img), 8, 8, image::imageops::FilterType::Lanczos3);
    let mut sum = 0u32;
    for p in g.pixels() {
        sum += u32::from(p[0]);
    }
    let avg = f64::from(sum) / 64.0;
    let mut val = 0u64;
    for p in g.pixels() {
        val = (val << 1) | u64::from(f64::from(p[0]) > avg);
    }
    val
}

fn diff_hash(img: &image::DynamicImage) -> u64 {
    let g = image::imageops::resize(&gray(img), 9, 8, image::imageops::FilterType::Lanczos3);
    let mut val = 0u64;
    for y in 0..8u32 {
        for x in 0..8u32 {
            let left = u32::from(g.get_pixel(x, y)[0]);
            let right = u32::from(g.get_pixel(x + 1, y)[0]);
            val = (val << 1) | u64::from(left > right);
        }
    }
    val
}

fn dct_hash(img: &image::DynamicImage) -> u64 {
    let plane = downscale_luma(img, 32);
    phash_bits(&dct_forward(&plane, 32))
}

/// gHash: 32x32 luma -> gradient magnitude -> DCT -> low-freq 8x8 median.
fn g_hash(img: &image::DynamicImage) -> u64 {
    let g = image::imageops::resize(&gray(img), 32, 32, image::imageops::FilterType::Triangle);
    let n = 32;
    let mut mag = vec![0.0f64; n * n];
    for y in 0..n {
        for x in 0..n {
            let l = f64::from(g.get_pixel(x.saturating_sub(1) as u32, y as u32)[0]);
            let r = f64::from(g.get_pixel((x + 1).min(n - 1) as u32, y as u32)[0]);
            let u = f64::from(g.get_pixel(x as u32, y.saturating_sub(1) as u32)[0]);
            let d = f64::from(g.get_pixel(x as u32, (y + 1).min(n - 1) as u32)[0]);
            let gx = (r - l) / 2.0;
            let gy = (d - u) / 2.0;
            mag[y * n + x] = (gx * gx + gy * gy).sqrt();
        }
    }
    phash_bits(&dct_forward(&mag, n))
}

/// One-dimensional Haar (orthonormal): even length -> (ll, lh) half length each.
fn haar_1d(x: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let m = x.len() / 2;
    let s = 2.0f64.sqrt();
    let mut ll = vec![0.0f64; m];
    let mut lh = vec![0.0f64; m];
    for i in 0..m {
        ll[i] = (x[2 * i] + x[2 * i + 1]) / s;
        lh[i] = (x[2 * i] - x[2 * i + 1]) / s;
    }
    (ll, lh)
}

/// Two-level 2-D Haar: returns the LL sub-band (n/4 x n/4) of an n x n plane.
fn haar_ll2(plane: &[f64], n: usize) -> Vec<f64> {
    let level = |pl: &[f64], size: usize| -> Vec<f64> {
        let m = size / 2;
        // row-wise LL
        let mut temp = vec![0.0f64; size * m];
        for y in 0..size {
            let (ll, _) = haar_1d(&pl[y * size..(y + 1) * size]);
            temp[y * m..(y + 1) * m].copy_from_slice(&ll);
        }
        // column-wise LL
        let mut ll = vec![0.0f64; m * m];
        for x in 0..m {
            let col: Vec<f64> = (0..size).map(|y| temp[y * m + x]).collect();
            let (llc, _) = haar_1d(&col);
            for y in 0..m {
                ll[y * m + x] = llc[y];
            }
        }
        ll
    };
    let ll1 = level(plane, n); // (n/2) x (n/2)
    level(&ll1, n / 2)         // (n/4) x (n/4)
}

/// wHash: 32x32 luma -> two-level Haar -> LL (8x8) median-threshold, 64-bit.
fn w_hash(img: &image::DynamicImage) -> u64 {
    let plane = downscale_luma(img, 32);
    let ll2 = haar_ll2(&plane, 32); // 64 values
    let mut sorted = ll2.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med = sorted[sorted.len() / 2];
    let mut val = 0u64;
    for i in 0..ll2.len() {
        val <<= 1;
        if i != 0 && ll2[i] > med {
            val |= 1;
        }
    }
    val
}

/// PDQ: 64x64 luma -> DCT -> low-freq 16x16 (256 values) median-threshold.
///
/// Same DCT structure as the official Meta PDQ (256-bit); this is a faithful
/// approximation — steering this moves the image in the PDQ hash space.
fn pdq_hash(img: &image::DynamicImage) -> [u64; 4] {
    let plane = downscale_luma(img, 64);
    let out = dct_forward(&plane, 64);
    let mut block = vec![0.0f64; 256];
    for b in 0..16 {
        for a in 0..16 {
            block[a * 16 + b] = out[a][b];
        }
    }
    let mut sorted = block.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med = sorted[128];
    let mut words = [0u64; 4];
    for bit_index in 0..256 {
        if block[bit_index] > med {
            words[bit_index / 64] |= 1u64 << (bit_index % 64);
        }
    }
    words
}

/// ColourHash (imghash / Python imagehash): 42-bit color-distribution hash.
///
/// 14 bins, each encoded in `binbits=3` bits: 1 black + 1 gray + 6 faint-hue +
/// 6 bright-hue. Black = luma<32; gray = sat<85 (of the rest); the remainder
/// splits into faint/bright at sat=170, each into 6 hue bins. `color_redist`
/// rescales the distribution and moves it. (Report said 44-bit; the canonical
/// imghash/imagehash value is 14*3 = 42 bits.)
#[must_use]
pub fn color_hash(img: &image::DynamicImage) -> u64 {
    let rgb = img.to_rgb8();
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;
    let total = (w * h).max(1) as f64;
    let mut black = 0u64;
    let mut grayc = 0u64;
    let mut colorc = 0u64;
    let mut faint = [0u64; 6];
    let mut bright = [0u64; 6];
    for y in 0..h {
        for x in 0..w {
            let p = rgb.get_pixel(x as u32, y as u32);
            let r = p[0] as u32;
            let g = p[1] as u32;
            let b = p[2] as u32;
            let lum = (r * 299 + g * 587 + b * 114) / 1000; // PIL 'L'
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            let delta = mx.saturating_sub(mn);
            let s = if mx == 0 { 0u32 } else { delta * 255 / mx };
            let hdeg = if delta == 0 {
                0.0
            } else if mx == r {
                let mut v = (g as f64 - b as f64) / delta as f64 * 60.0;
                if v < 0.0 {
                    v += 360.0;
                }
                v
            } else if mx == g {
                ((b as f64 - r as f64) / delta as f64 + 2.0) * 60.0
            } else {
                ((r as f64 - g as f64) / delta as f64 + 4.0) * 60.0
            };
            let hue = (hdeg * 255.0 / 360.0) as u32;
            if lum < 32 {
                black += 1;
            } else if s < 85 {
                grayc += 1;
            } else {
                colorc += 1;
                let bin = ((hue * 6) / 255).min(5) as usize;
                if s < 170 {
                    faint[bin] += 1;
                } else {
                    bright[bin] += 1;
                }
            }
        }
    }
    let c = colorc.max(1) as f64;
    let mut values = [0u64; 14];
    values[0] = ((black as f64 / total) * 8.0).min(7.0) as u64;
    values[1] = ((grayc as f64 / total) * 8.0).min(7.0) as u64;
    for j in 0..6 {
        values[2 + j] = ((faint[j] as f64 / c) * 8.0).min(7.0) as u64;
        values[8 + j] = ((bright[j] as f64 / c) * 8.0).min(7.0) as u64;
    }
    let mut out = 0u64;
    for v in values {
        out = (out << 3) | (v & 7);
    }
    out
}

/// BlockHash (Commons Machinery / Yang et al. 2006): 256-bit block-mean hash.
///
/// Luma to 256x256, a 16x16 grid of 16x16 block means, then each mean
/// thresholded against the median (1 if mean >= median, else 0), read
/// row-major. Steered by low-freq DCT nudges (block means follow low-freq).
#[must_use]
pub fn block_hash(img: &image::DynamicImage) -> [u64; 4] {
    let g = image::imageops::resize(&gray(img), 256, 256, image::imageops::FilterType::Triangle);
    let mut means = [0f64; 256];
    let bs = 16usize;
    let mut k = 0usize;
    for by in 0..16 {
        for bx in 0..16 {
            let mut sum = 0.0f64;
            for y in (by * bs)..(by + 1) * bs {
                for x in (bx * bs)..(bx + 1) * bs {
                    sum += f64::from(g.get_pixel(x as u32, y as u32)[0]);
                }
            }
            means[k] = sum / (bs * bs) as f64;
            k += 1;
        }
    }
    let mut sorted = means;
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med = sorted[128];
    let mut out = [0u64; 4];
    for i in 0..256 {
        if means[i] >= med {
            out[i / 64] |= 1u64 << (i % 64);
        }
    }
    out
}

/// Full perceptual fingerprint of a decoded image (aHash, dHash, pHash,
/// gHash, wHash, PDQ, ColourHash, BlockHash).
#[must_use]
pub fn hmeta(img: &image::DynamicImage) -> Perceptual {
    Perceptual {
        a: avg_hash(img),
        d: diff_hash(img),
        p: dct_hash(img),
        g: g_hash(img),
        w: w_hash(img),
        q: pdq_hash(img),
        c: color_hash(img),
        b: block_hash(img),
    }
}

/// pHash-equivalent nudge target needed to clear EVERY luma-hash floor at
/// `min_dist`. Floors scale with bit length (a 256-bit hash needs 4x a 64-bit
/// one to be "equally far"). Returns 0 when all floors are already met.
///
/// This is what the steering loop uses so the cloak moves PDQ/gHash/wHash/
/// BlockHash too, not just pHash.
#[must_use]
pub fn max_luma_shortfall(base: &Perceptual, h: &Perceptual, min_dist: u32) -> u32 {
    if min_dist == 0 {
        return 0;
    }
    let consider = |dist: u32, bits: u32| -> u32 {
        let floor = min_dist.saturating_mul(bits) / 64;
        let deficit = floor.saturating_sub(dist);
        deficit * 64 / bits // back to pHash-coefficient units
    };
    let mut worst = 0u32;
    worst = worst.max(consider(hamming(base.p, h.p), 64));
    worst = worst.max(consider(hamming(base.a, h.a), 64));
    worst = worst.max(consider(hamming(base.d, h.d), 64));
    worst = worst.max(consider(hamming(base.g, h.g), 64));
    worst = worst.max(consider(hamming(base.w, h.w), 64));
    worst = worst.max(consider(hamming256(&base.q, &h.q), 256));
    worst = worst.max(consider(hamming256(&base.b, &h.b), 256));
    worst
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageBuffer, Rgb};

    fn checker() -> DynamicImage {
        let buf = ImageBuffer::from_fn(64, 64, |x, y| {
            let v = if (x / 8 + y / 8) % 2 == 0 { 20u8 } else { 230u8 };
            Rgb([v, v / 2, 255 - v])
        });
        DynamicImage::ImageRgb8(buf)
    }

    #[test]
    fn identical_images_zero_distance() {
        let a = hmeta(&checker());
        let b = hmeta(&checker());
        assert_eq!(hamming(a.p, b.p), 0);
        assert_eq!(hamming(a.a, b.a), 0);
        assert_eq!(hamming(a.d, b.d), 0);
        assert_eq!(hamming(a.g, b.g), 0);
        assert_eq!(hamming(a.w, b.w), 0);
        assert_eq!(hamming256(&a.q, &b.q), 0);
        assert_eq!(hamming(a.c, b.c), 0);
        assert_eq!(hamming256(&a.b, &b.b), 0);
    }

    #[test]
    fn different_images_far_apart() {
        let a = hmeta(&checker());
        let noise_buf = ImageBuffer::from_fn(64, 64, |x, y| {
            let v = ((x * 7 + y * 13) % 250) as u8;
            Rgb([v, 255 - v, 128])
        });
        let b = hmeta(&DynamicImage::ImageRgb8(noise_buf));
        assert!(hamming(a.p, b.p) > 15);
        assert!(hamming(a.g, b.g) > 8);
        assert!(hamming(a.w, b.w) > 8);
        assert!(hamming256(&a.q, &b.q) > 30);
        assert!(hamming(a.c, b.c) > 4, "ColourHash should differ: {:042b} vs {:042b}", a.c, b.c);
        assert!(hamming256(&a.b, &b.b) > 30, "BlockHash should differ");
    }

    #[test]
    fn hamming_known() {
        assert_eq!(hamming(0b1010, 0b0011), 2);
    }

    #[test]
    fn dct_roundtrip() {
        let img = checker();
        let plane = downscale_luma(&img, 32);
        let out = dct_forward(&plane, 32);
        let back = dct_inverse(&out, 32);
        // orthonormal DCT recovers the plane within rounding
        for i in 0..plane.len() {
            assert!((plane[i] - back[i]).abs() < 0.01, "idx {i}: {} vs {}", plane[i], back[i]);
        }
    }

    #[test]
    fn phash_bits_stable() {
        let img = checker();
        let plane = downscale_luma(&img, 32);
        let p = phash_bits(&dct_forward(&plane, 32));
        assert_eq!(p, dct_hash(&img));
    }
}
