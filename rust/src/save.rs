//! Saving: encode through pure-Rust encoders, then splice metadata and
//! file-level fuzz segments into the containers.

use crate::containers;
use image::GenericImageView;
use crate::exif::{self, FakeExif};
use crate::rng::Rng2;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use image::{DynamicImage, ImageEncoder};
use std::io::Write;
use std::path::Path;


/// What to do with metadata on save.
#[derive(Debug, Clone)]
pub enum MetadataMode {
    /// No metadata at all (fresh file).
    Strip,
    /// Copy the source file's own EXIF block.
    Keep(Vec<u8>),
    /// Write fabricated camera EXIF (deep variant adds exposure/lens/GPS-XMP).
    Fake,
}

/// Standard JPEG zig-zag scan: natural_index = ZIGZAG[stream_position].
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27,
    20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58,
    59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The littlecms sRGB profile bundled at build time (same bytes Pillow uses).
const SRGB_ICC: &[u8] = include_bytes!("assets/srgb.icc");

/// Encode `img` as `fmt` into `dst` with randomized encoder parameters and
/// advanced file-level flags (see rehash_core._save for the reference).
pub fn save_image(
    img: &DynamicImage,
    dst: &Path,
    fmt: &str,
    adv: &[String],
    metadata: &MetadataMode,
    src_quant: &[(u8, Vec<u8>)],
    rng: &mut Rng2,
    pad_bytes: bool,
) -> std::io::Result<()> {
    if fmt == "TIFF" {
        // image's TIFF encoder needs a seekable sink; save straight to disk
        img.save_with_format(dst, image::ImageFormat::Tiff)
            .map_err(std::io::Error::other)?;
        if pad_bytes {
            use std::io::Write;
            let n = rng.usize_range(37, 311);
            let mut tail = vec![0u8; n];
            rng.fill(&mut tail);
            let mut f = std::fs::OpenOptions::new().append(true).open(dst)?;
            f.write_all(&tail)?;
        }
        return Ok(());
    }
    let mut bytes = encode_image_bytes(img, fmt, adv, metadata, src_quant, rng, pad_bytes)?;
    if pad_bytes {
        let n = rng.usize_range(37, 311);
        let mut tail = vec![0u8; n];
        rng.fill(&mut tail);
        bytes.extend_from_slice(&tail);
    }
    std::fs::write(dst, &bytes)
}

/// Encode to memory (the padding flag is applied by `save_image`).
pub fn encode_image_bytes(
    img: &DynamicImage,
    fmt: &str,
    adv: &[String],
    metadata: &MetadataMode,
    src_quant: &[(u8, Vec<u8>)],
    rng: &mut Rng2,
    _pad_bytes: bool,
) -> std::io::Result<Vec<u8>> {
    match fmt {
        "JPEG" => encode_jpeg(img, adv, metadata, src_quant, rng),
        "PNG" => encode_png(img, adv, metadata, rng),
        "WEBP" => encode_webp(img, adv, metadata, rng),
        "BMP" => encode_plain(img),
        other => Err(std::io::Error::other(format!("unknown format {other}"))),
    }
}

fn has(adv: &[String], name: &str) -> bool {
    adv.iter().any(|a| a == name)
}

/// Fake/keep metadata blocks for this save, honouring deep_exif.
fn metadata_bytes(
    metadata: &MetadataMode,
    adv: &[String],
    thumbnail_jpeg: Option<&[u8]>,
    rng: &mut Rng2,
) -> Option<FakeExif> {
    match metadata {
        MetadataMode::Strip => None,
        MetadataMode::Keep(tiff) => Some(FakeExif { tiff: tiff.clone(), xmp: None }),
        MetadataMode::Fake => Some(exif::build_fake_exif(rng, has(adv, "deep_exif"), thumbnail_jpeg)),
    }
}

fn encode_jpeg(
    img: &DynamicImage,
    adv: &[String],
    metadata: &MetadataMode,
    src_quant: &[(u8, Vec<u8>)],
    rng: &mut Rng2,
) -> std::io::Result<Vec<u8>> {
    let mut quality = rng.range(80, 95) as u8;
    if has(adv, "double_compress") {
        quality = rng.range(84, 95) as u8;
    }
    // deep_exif thumbnail: 160x100 box, encoded like Pillow's exif thumbnail
    let thumbnail = if has(adv, "deep_exif") && matches!(metadata, MetadataMode::Fake) {
        let (w, h) = img.dimensions();
        let scale = (160.0 / f64::from(w)).min(100.0 / f64::from(h)).min(1.0);
        let tw = ((f64::from(w) * scale) as u32).max(1);
        let th = ((f64::from(h) * scale) as u32).max(1);
        let thumb = crate::transforms::resize_owned(img, tw, th).to_rgb8();
        let mut buf = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 75)
            .write_image(&thumb, tw, th, image::ExtendedColorType::Rgb8)
            .map_err(std::io::Error::other)?;
        Some(buf)
    } else {
        None
    };
    let meta = metadata_bytes(metadata, adv, thumbnail.as_deref(), rng);

    let mut buf: Vec<u8> = Vec::new();
    {
        use jpeg_encoder::{ColorType, Encoder, PixelDensity, PixelDensityUnit, QuantizationTableType};
        let mut enc = Encoder::new(&mut buf, quality);
        enc.set_progressive(rng.chance(0.5));
        enc.set_optimized_huffman_tables(rng.chance(0.5));
        if has(adv, "file_fuzz") {
            // dpi with one decimal like the Python engine: round to 0.1 steps
            let dx = (rng.uniform(71.9, 96.3) * 10.0).round() / 10.0;
            let dy = (rng.uniform(71.9, 96.3) * 10.0).round() / 10.0;
            enc.set_density(PixelDensity {
                density: (dx.round() as u16, dy.round() as u16),
                unit: PixelDensityUnit::Inches,
            });
        }
        if has(adv, "qtable_fuzz") && !src_quant.is_empty() {
            let mut tables: Vec<QuantizationTableType> = Vec::new();
            for (_id, zz) in src_quant.iter().take(2) {
                if zz.len() != 64 {
                    return Err(std::io::Error::other("bad dqt"));
                }
                let mut natural = [1u16; 64];
                for (j, &v) in zz.iter().enumerate() {
                    let f = rng.uniform(0.90, 1.18);
                    natural[ZIGZAG[j]] = (v as f64 * f).round().clamp(1.0, 255.0) as u16;
                }
                tables.push(QuantizationTableType::Custom(Box::new(natural)));
            }
            while tables.len() < 2 {
                tables.push(QuantizationTableType::Default);
            }
            enc.set_quantization_tables(tables[0].clone(), tables[1].clone());
        }
        let rgb = img.to_rgb8();
        enc.encode(rgb.as_raw(), rgb.width() as u16, rgb.height() as u16, ColorType::Rgb)
            .map_err(std::io::Error::other)?;
    }

    // container injection: EXIF, ICC, XMP, COM comment
    let mut extra: Vec<(u8, Vec<u8>)> = Vec::new();
    if let Some(m) = &meta {
        let mut payload = b"Exif\x00\x00".to_vec();
        payload.extend_from_slice(&m.tiff);
        extra.push((0xe1, payload));
        if let Some(xmp) = &m.xmp {
            let mut payload = b"http://ns.adobe.com/xap/1.0/\x00".to_vec();
            payload.extend_from_slice(xmp);
            extra.push((0xe2, payload));
        }
    }
    if has(adv, "icc_srgb") {
        let mut payload = b"ICC_PROFILE\x00".to_vec();
        payload.push(1);
        payload.push(1);
        payload.extend_from_slice(SRGB_ICC);
        extra.push((0xe2, payload));
    }
    if has(adv, "file_fuzz") {
        let n = rng.usize_range(0, 40);
        let comment: Vec<u8> = (0..n).map(|_| rng.range(32, 125) as u8).collect();
        extra.push((0xfe, comment));
    }
    if extra.is_empty() {
        Ok(buf)
    } else {
        containers::jpeg_insert_segments(&buf, &extra)
            .ok_or_else(|| std::io::Error::other("jpeg splice failed"))
    }
}

fn encode_png(
    img: &DynamicImage,
    adv: &[String],
    metadata: &MetadataMode,
    rng: &mut Rng2,
) -> std::io::Result<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    {
        use image::codecs::png::{CompressionType, PngEncoder};
        // Python randomizes zlib level 6..=9; image exposes Default/Best/Lowest
        let level = match rng.range(6, 9) {
            9 => CompressionType::Best,
            _ => CompressionType::Default,
        };
        let enc = PngEncoder::new_with_quality(&mut buf, level, image::codecs::png::FilterType::NoFilter);
        match img {
            DynamicImage::ImageRgb8(b) => enc
                .write_image(b.as_raw(), b.width(), b.height(), image::ExtendedColorType::Rgb8)
                .map_err(std::io::Error::other)?,
            DynamicImage::ImageRgba8(b) => enc
                .write_image(b.as_raw(), b.width(), b.height(), image::ExtendedColorType::Rgba8)
                .map_err(std::io::Error::other)?,
            DynamicImage::ImageLuma8(b) => enc
                .write_image(b.as_raw(), b.width(), b.height(), image::ExtendedColorType::L8)
                .map_err(std::io::Error::other)?,
            DynamicImage::ImageLumaA8(b) => enc
                .write_image(b.as_raw(), b.width(), b.height(), image::ExtendedColorType::La8)
                .map_err(std::io::Error::other)?,
            other => {
                let b = other.to_rgba8();
                enc.write_image(b.as_raw(), b.width(), b.height(), image::ExtendedColorType::Rgba8)
                    .map_err(std::io::Error::other)?;
            }
        }
    }
    let mut extra: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    if let Some(m) = metadata_bytes(metadata, adv, None, rng) {
        extra.push((b"eXIf".to_vec(), m.tiff));
        if let Some(xmp) = &m.xmp {
            // XMP in PNG travels in an iTXt chunk
            let mut d = b"XML:com.adobe.xmp\x00\x00\x00\x00\x00".to_vec();
            d.extend_from_slice(xmp);
            extra.push((b"iTXt".to_vec(), d));
        }
    }
    if has(adv, "icc_srgb") {
        let mut d = b"ICC Profile\x00".to_vec();
        d.push(0); // compression method: deflate
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(SRGB_ICC).map_err(std::io::Error::other)?;
        d.extend(z.finish().map_err(std::io::Error::other)?);
        extra.push((b"iCCP".to_vec(), d));
    }
    if has(adv, "file_fuzz") {
        let software = *rng.pick(&["PicCloak", "GIMP 2.10", "Snapseed", "photoshop.js"]);
        let mut d = b"Software\x00".to_vec();
        d.extend_from_slice(software.as_bytes());
        extra.push((b"tEXt".to_vec(), d));
        if rng.chance(0.5) {
            let mut d = b"Comment\x00".to_vec();
            d.extend_from_slice(format!("{:08x}", rng.range(0, i64::MAX)).as_bytes());
            extra.push((b"tEXt".to_vec(), d));
        }
        let dpi = *rng.pick(&[72.0f64, 96.0, 144.0, 300.1]);
        let ppm = (dpi * 39.3701).round() as u32;
        let mut d = Vec::new();
        d.extend_from_slice(&ppm.to_be_bytes());
        d.extend_from_slice(&ppm.to_be_bytes());
        d.push(1); // unit: metres
        extra.push((b"pHYs".to_vec(), d));
    }
    if extra.is_empty() {
        Ok(buf)
    } else {
        containers::png_insert_chunks(&buf, extra)
            .ok_or_else(|| std::io::Error::other("png splice failed"))
    }
}

fn encode_webp(
    img: &DynamicImage,
    adv: &[String],
    metadata: &MetadataMode,
    rng: &mut Rng2,
) -> std::io::Result<Vec<u8>> {
    let quality = rng.range(82, 95) as u32;
    let rgb = img.to_rgb8();
    let (w, h) = (rgb.width(), rgb.height());
    if w > 16383 || h > 16383 {
        return Err(std::io::Error::other("webp dimension limit is 16383"));
    }
    let mut buf: Vec<u8> = Vec::new();
    {
        // image-webp exposes only VP8L lossless; quality noted for parity
        // with the Python engine (see README deviation note).
        let _ = quality;
        let enc = image::codecs::webp::WebPEncoder::new_lossless(&mut buf);
        enc.write_image(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .map_err(std::io::Error::other)?;
    }
    let mut extra: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    if let Some(m) = metadata_bytes(metadata, adv, None, rng) {
        extra.push((*b"EXIF", m.tiff));
        if let Some(xmp) = &m.xmp {
            extra.push((*b"XMP ", xmp.clone()));
        }
    }
    if has(adv, "icc_srgb") {
        extra.push((*b"ICCP", SRGB_ICC.to_vec()));
    }
    if extra.is_empty() {
        Ok(buf)
    } else {
        containers::webp_insert_chunks(&buf, extra)
            .ok_or_else(|| std::io::Error::other("webp splice failed"))
    }
}

fn encode_plain(img: &DynamicImage) -> std::io::Result<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    let rgb = img.to_rgb8();
    image::codecs::bmp::BmpEncoder::new(&mut buf)
        .write_image(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
        .map_err(std::io::Error::other)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DynamicImage {
        DynamicImage::ImageRgb8(image::ImageBuffer::from_fn(64, 48, |x, y| {
            image::Rgb([(x * 4) as u8, (y * 5) as u8, 128])
        }))
    }

    fn check_decode(bytes: &[u8]) {
        let im = image::load_from_memory(bytes).expect("decodes");
        assert_eq!(im.dimensions(), (64, 48));
    }

    #[test]
    fn jpeg_all_flags_roundtrip() {
        let mut rng = Rng2::new(Some(1));
        let adv: Vec<String> = crate::adv::ADV_ALL.iter().map(|s| s.to_string()).collect();
        let quant = vec![(0u8, vec![16u8; 64]), (1u8, vec![32u8; 64])];
        let b = encode_image_bytes(&sample(), "JPEG", &adv, &MetadataMode::Fake, &quant, &mut rng, false).unwrap();
        check_decode(&b);
        assert!(containers::jpeg_extract_exif(&b).is_some());
        assert!(containers::jpeg_dqt_tables(&b).len() >= 1);
    }

    #[test]
    fn png_all_flags_roundtrip() {
        let mut rng = Rng2::new(Some(2));
        let adv: Vec<String> = crate::adv::ADV_ALL.iter().map(|s| s.to_string()).collect();
        let b = encode_image_bytes(&sample(), "PNG", &adv, &MetadataMode::Fake, &[], &mut rng, false).unwrap();
        check_decode(&b);
        assert!(containers::png_extract_exif(&b).is_some());
    }

    #[test]
    fn webp_all_flags_roundtrip() {
        let mut rng = Rng2::new(Some(3));
        let adv: Vec<String> = crate::adv::ADV_ALL.iter().map(|s| s.to_string()).collect();
        let b = encode_image_bytes(&sample(), "WEBP", &adv, &MetadataMode::Fake, &[], &mut rng, false).unwrap();
        check_decode(&b);
        assert!(containers::webp_extract_exif(&b).is_some());
    }

    #[test]
    fn c2pa_jumfb_stripped_on_reencode() {
        // 1) a clean fresh encode has no credentials
        let mut rng = Rng2::new(Some(9));
        let adv: Vec<String> = crate::adv::ADV_ALL.iter().map(|s| s.to_string()).collect();
        let clean = encode_image_bytes(&sample(), "JPEG", &adv, &MetadataMode::Strip, &[], &mut rng, false).unwrap();
        assert!(!containers::has_c2pa(&clean));

        // 2) inject a JUMBF `c2ma` APP14 right after the SOI (a real C2PA
        //    content-credentials manifest lives in exactly this spot)
        let payload: Vec<u8> = b"jumb\x00\x00\x00\x0cc2ma".to_vec();
        let mut inj = Vec::with_capacity(clean.len() + 16);
        inj.extend_from_slice(&clean[0..2]); // SOI
        inj.extend_from_slice(&[0xff, 0x14]); // APP14
        inj.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        inj.extend_from_slice(&payload);
        inj.extend_from_slice(&clean[2..]);
        assert!(containers::has_c2pa(&inj), "injected JPEG carries c2ma");

        // 3) decode (the decoder skips the APP14) and re-encode from pixels
        let im = image::load_from_memory(&inj).expect("decodes despite APP14");
        assert_eq!(im.dimensions(), (64, 48));
        let out = encode_image_bytes(&im, "JPEG", &adv, &MetadataMode::Strip, &[], &mut rng, false).unwrap();

        // 4) the re-encoded file is a fresh JPEG from pixels — no JUMBF box can
        //    survive, so the C2PA credentials are gone
        assert!(!containers::has_c2pa(&out), "re-encoded JPEG must not carry c2ma");
    }

    #[test]
    fn zigzag_is_a_permutation() {
        let mut seen = [false; 64];
        for &z in &ZIGZAG {
            assert!(!seen[z], "ZIGZAG repeats {z}");
            seen[z] = true;
        }
    }
}
