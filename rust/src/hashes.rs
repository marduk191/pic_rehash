//! File hashes (md5/sha1/sha256) and perceptual hashes (a/d/pHash),
//! same definitions as the Python engine: 64-bit, median-threshold DCT pHash.

use md5::Digest as _;
use image::GenericImageView;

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

/// Perceptual fingerprint: average, difference and DCT hashes (64-bit).
#[derive(Debug, Clone, Copy)]
pub struct Perceptual {
    pub a: u64,
    pub d: u64,
    pub p: u64,
}

/// Hamming distance between two 64-bit hashes.
#[must_use]
pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

fn gray(img: &image::DynamicImage) -> image::GrayImage {
    img.to_luma8()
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

const N: usize = 32;

fn dct_table() -> Vec<[f64; N]> {
    let mut c = vec![[0.0f64; N]; N];
    for (k, row) in c.iter_mut().enumerate() {
        let s = if k == 0 {
            (1.0 / (2.0 * N as f64)).sqrt()
        } else {
            (1.0 / N as f64).sqrt()
        };
        for (i, cell) in row.iter_mut().enumerate() {
            *cell = s * (std::f64::consts::PI * (2 * i + 1) as f64 * k as f64 / (2.0 * N as f64)).cos();
        }
    }
    c
}

fn dct_hash(img: &image::DynamicImage) -> u64 {
    let g = image::imageops::resize(&gray(img), N as u32, N as u32, image::imageops::FilterType::Triangle);
    let c = dct_table();
    // tmp = rows * C^T   (row-wise), out = C * tmp (column-wise)
    let mut tmp = [[0.0f64; N]; N];
    for (r, row) in tmp.iter_mut().enumerate() {
        for (k, cell) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            for i in 0..N {
                acc += c[k][i] * f64::from(g.get_pixel(i as u32, r as u32)[0]);
            }
            *cell = acc;
        }
    }
    let mut out = [[0.0f64; N]; N];
    for (x, col_out) in out.iter_mut().enumerate() {
        for (k, cell) in col_out.iter_mut().enumerate() {
            let mut acc = 0.0;
            for i in 0..N {
                acc += c[k][i] * tmp[i][x];
            }
            *cell = acc;
        }
    }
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

/// Full perceptual fingerprint of a decoded image.
#[must_use]
pub fn hmeta(img: &image::DynamicImage) -> Perceptual {
    Perceptual {
        a: avg_hash(img),
        d: diff_hash(img),
        p: dct_hash(img),
    }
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
    }

    #[test]
    fn hamming_known() {
        assert_eq!(hamming(0b1010, 0b0011), 2);
    }
}
