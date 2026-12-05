//! Byte-level container surgery: JPEG marker segments, PNG chunks,
//! WebP RIFF chunks. Used to inject EXIF/ICC/XMP/comment segments the
//! encoders cannot write themselves.

/// Base name (marker, payload) of every JPEG marker segment with a payload,
/// plus the tail (SOS..EOI) as one opaque chunk.
#[derive(Debug, Clone)]
pub struct Seg {
    pub marker: u8,
    pub data: Vec<u8>,
    /// True for the opaque SOS..EOF tail chunk.
    pub tail: bool,
}

/// Detect a C2PA content-credentials manifest in the raw bytes.
///
/// C2PA stores its manifest as a JUMBF box whose type is `c2ma`
/// (manifest store) containing `c2cl` (manifest) / `c2cs` (content
/// signature). The ASCII box types are a reliable marker across
/// JPEG/PNG/WebP/TIFF, so a byte scan finds the credentials without a
/// full XMP parse. Detection only — the bytes are left untouched.
#[must_use]
pub fn has_c2pa(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    let has = |n: &[u8]| bytes.windows(n.len()).any(|w| w == n);
    has(b"c2ma") || has(b"c2cl") || has(b"c2cs")
}

/// Split JPEG bytes into segments. Returns None for non-JPEG input.
#[must_use]
pub fn jpeg_split(bytes: &[u8]) -> Option<Vec<Seg>> {
    if bytes.len() < 4 || bytes[0..2] != [0xff, 0xd8] {
        return None;
    }
    let mut segs = Vec::new();
    let mut i = 2usize;
    while i + 1 < bytes.len() {
        if bytes[i] != 0xff {
            return None;
        }
        let marker = bytes[i + 1];
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xd9 {
            break;
        }
        if i + 3 >= bytes.len() {
            return None;
        }
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if len < 2 || i + 2 + len > bytes.len() {
            return None;
        }
        if marker == 0xda {
            // SOS: the length+header, entropy data, and EOI are one opaque tail unit.
            // `data` holds everything after the marker, so assemble re-emits a single
            // `FF DA <len> <header> <entropy> <EOI>` with no duplicate SOS marker.
            let hdr_end = i + 2 + len;
            let mut j = hdr_end;
            while j + 1 < bytes.len() {
                if bytes[j] == 0xff && bytes[j + 1] == 0xd9 {
                    break;
                }
                j += 1;
            }
            let tail_end = if j + 1 < bytes.len() { j + 2 } else { bytes.len() };
            segs.push(Seg { marker: 0xda, data: bytes[i + 2..tail_end].to_vec(), tail: true });
            break;
        }
        let data = bytes[i + 4..i + 2 + len].to_vec();
        segs.push(Seg { marker, data, tail: false });
        i += 2 + len;
    }
    Some(segs)
}

/// Serialize segments back to JPEG bytes.
#[must_use]
pub fn jpeg_assemble(segs: &[Seg]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0xff, 0xd8]);
    for s in segs {
        out.push(0xff);
        out.push(s.marker);
        if !s.tail {
            out.extend_from_slice(&((s.data.len() + 2) as u16).to_be_bytes());
        }
        out.extend_from_slice(&s.data);
    }
    if !out.ends_with(&[0xff, 0xd9]) {
        out.extend_from_slice(&[0xff, 0xd9]);
    }
    out
}

/// Insert marker segments right after SOI (+APP0 if present).
pub fn jpeg_insert_segments(bytes: &[u8], extra: &[(u8, Vec<u8>)]) -> Option<Vec<u8>> {
    let mut segs = jpeg_split(bytes)?;
    let mut insert_at = 0usize;
    for (idx, s) in segs.iter().enumerate() {
        if s.marker == 0xe0 {
            insert_at = idx + 1;
            break;
        }
    }
    for (k, (marker, data)) in extra.iter().enumerate() {
        segs.insert(insert_at + k, Seg { marker: *marker, data: data.clone(), tail: false });
    }
    Some(jpeg_assemble(&segs))
}

/// Read DQT tables (id, 64 bytes in zigzag order) from a JPEG.
#[must_use]
pub fn jpeg_dqt_tables(bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    let Some(segs) = jpeg_split(bytes) else { return out };
    for s in segs {
        if s.marker == 0xdb && !s.tail {
            let mut d = s.data.as_slice();
            while !d.is_empty() {
                let pq = d[0] >> 4;
                let id = d[0] & 0x0f;
                let step = if pq == 0 { 65 } else { 129 };
                if d.len() < step {
                    break;
                }
                if pq == 0 {
                    out.push((id, d[1..65].to_vec()));
                }
                d = &d[step..];
            }
        }
    }
    out
}

/// Basic SOF dimension sniff (width, height) for the thumbnail IFD.
#[must_use]
pub fn jpeg_size(bytes: &[u8]) -> Option<(u16, u16)> {
    let segs = jpeg_split(bytes)?;
    for s in segs {
        // SOF0..SOF13/C1..C3 only — exclude DHT (0xC4), JPG (0xC8), DAC (0xCC),
        // whose payloads are not dimensions
        if matches!(s.marker, 0xc0..=0xcf)
            && !matches!(s.marker, 0xc4 | 0xc8 | 0xcc)
            && !s.tail
            && s.data.len() >= 7
        {
            let h = u16::from_be_bytes([s.data[1], s.data[2]]);
            let w = u16::from_be_bytes([s.data[3], s.data[4]]);
            return Some((w, h));
        }
    }
    None
}

/// EXIF TIFF block from a JPEG (APP1 "Exif\0\0" payload).
#[must_use]
pub fn jpeg_extract_exif(bytes: &[u8]) -> Option<Vec<u8>> {
    let segs = jpeg_split(bytes)?;
    for s in segs {
        if s.marker == 0xe1 && !s.tail && s.data.starts_with(b"Exif\x00\x00") {
            return Some(s.data[6..].to_vec());
        }
    }
    None
}

// ---------------------------------------------------------------------- PNG

/// PNG magic bytes.
pub const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

#[derive(Debug, Clone)]
pub struct Chunk {
    pub kind: [u8; 4],
    pub data: Vec<u8>,
}

/// Split PNG into chunks (without signature). None when not a PNG.
#[must_use]
pub fn png_split(bytes: &[u8]) -> Option<Vec<Chunk>> {
    if bytes.len() < 8 || bytes[0..8] != PNG_SIG {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 8usize;
    while i + 8 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
        let kind = [bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]];
        if i + 12 + len > bytes.len() {
            return None;
        }
        let data = bytes[i + 8..i + 8 + len].to_vec();
        out.push(Chunk { kind, data });
        i += 12 + len;
        if kind == *b"IEND" {
            break;
        }
    }
    Some(out)
}

/// Serialize chunks back into a PNG file.
#[must_use]
pub fn png_assemble(chunks: &[Chunk]) -> Vec<u8> {
    let mut out = PNG_SIG.to_vec();
    for c in chunks {
        out.extend_from_slice(&(c.data.len() as u32).to_be_bytes());
        out.extend_from_slice(&c.kind);
        out.extend_from_slice(&c.data);
        let mut crc_input = Vec::with_capacity(4 + c.data.len());
        crc_input.extend_from_slice(&c.kind);
        crc_input.extend_from_slice(&c.data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }
    out
}

/// Insert ancillary chunks after the leading critical chunks
/// (IHDR/PLTE/tRNS) so ordering stays legal.
pub fn png_insert_chunks(bytes: &[u8], extra: Vec<(Vec<u8>, Vec<u8>)>) -> Option<Vec<u8>> {
    let mut chunks = png_split(bytes)?;
    let mut insert_at = 1usize; // after IHDR
    for (idx, c) in chunks.iter().enumerate() {
        if matches!(&c.kind, b"IHDR" | b"PLTE" | b"tRNS" | b"gAMA" | b"cHRM" | b"sRGB" | b"iCCP" | b"bKGD") {
            insert_at = idx + 1;
        } else {
            break;
        }
    }
    for (k, (kind, data)) in extra.into_iter().enumerate() {
        let mut k4 = [0u8; 4];
        k4.copy_from_slice(&kind[..4]);
        chunks.insert(insert_at + k, Chunk { kind: k4, data });
    }
    Some(png_assemble(&chunks))
}

/// EXIF TIFF block from a PNG eXIf chunk.
#[must_use]
pub fn png_extract_exif(bytes: &[u8]) -> Option<Vec<u8>> {
    let chunks = png_split(bytes)?;
    chunks.into_iter().find(|c| c.kind == *b"eXIf").map(|c| c.data)
}

/// CRC-32 (PNG variant, no pre/post inversion beyond the standard).
#[must_use]
pub fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, cell) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *cell = c;
    }
    let mut crc = 0xffff_ffffu32;
    for b in data {
        crc = table[((crc ^ u32::from(*b)) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^ 0xffff_ffff
}

// --------------------------------------------------------------------- WebP

/// Insert extended chunks into a WebP RIFF container. WebP requires even
/// chunk sizes; padding is added. Returns None for non-WebP input.
pub fn webp_insert_chunks(bytes: &[u8], extra: Vec<([u8; 4], Vec<u8>)>) -> Option<Vec<u8>> {
    if bytes.len() < 12 || bytes[0..4] != *b"RIFF" || bytes[8..12] != *b"WEBP" {
        return None;
    }
    // walk to the end of the first chunk list, keep everything, append ours
    let mut out = bytes.to_vec();
    // strip trailing odd pad byte handling: RIFF size = len-8
    for (fourcc, data) in extra {
        let mut chunk = Vec::with_capacity(8 + data.len() + 1);
        chunk.extend_from_slice(&fourcc);
        chunk.extend_from_slice(&(data.len() as u32).to_le_bytes());
        chunk.extend_from_slice(&data);
        if data.len() % 2 == 1 {
            chunk.push(0);
        }
        out.extend_from_slice(&chunk);
    }
    let new_size = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&new_size.to_le_bytes());
    Some(out)
}

/// EXIF block from a WebP EXIF chunk.
#[must_use]
pub fn webp_extract_exif(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 12 || bytes[0..4] != *b"RIFF" || bytes[8..12] != *b"WEBP" {
        return None;
    }
    let mut i = 12usize;
    while i + 8 <= bytes.len() {
        let fourcc = [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]];
        let len = u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        if fourcc == *b"EXIF" && i + 8 + len <= bytes.len() {
            return Some(bytes[i + 8..i + 8 + len].to_vec());
        }
        i += 8 + len + (len % 2);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png() -> Vec<u8> {
        // 1x1 white pixel, hand-built
        let ihdr = {
            let mut d = Vec::new();
            d.extend_from_slice(&1u32.to_be_bytes());
            d.extend_from_slice(&1u32.to_be_bytes());
            d.extend_from_slice(&[8, 2, 0, 0, 0]);
            d
        };
        let idat = {
            use flate2::write::ZlibEncoder;
            use flate2::Compression;
            use std::io::Write;
            let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
            e.write_all(&[0, 255, 255, 255]).unwrap();
            e.finish().unwrap()
        };
        png_assemble(&[
            Chunk { kind: *b"IHDR", data: ihdr },
            Chunk { kind: *b"IDAT", data: idat },
            Chunk { kind: *b"IEND", data: vec![] },
        ])
    }

    #[test]
    fn png_roundtrip_and_insert() {
        let png = tiny_png();
        let chunks = png_split(&png).unwrap();
        assert_eq!(chunks.len(), 3);
        let with = png_insert_chunks(&png, vec![(b"eXIf".to_vec(), b"II\x2a\x00".to_vec())]).unwrap();
        let chunks2 = png_split(&with).unwrap();
        assert_eq!(chunks2.len(), 4);
        assert_eq!(chunks2[1].kind, *b"eXIf");
        // image crate must still decode the patched file
        image::load_from_memory(&with).unwrap();
    }

    #[test]
    fn webp_riff_insert_fixes_size() {
        // minimal RIFF/WEBP with a VP8L chunk (content irrelevant for splice test)
        let body = b"VP8L".to_vec();
        let mut f = Vec::new();
        f.extend_from_slice(b"RIFF");
        f.extend_from_slice(&0u32.to_le_bytes());
        f.extend_from_slice(b"WEBP");
        f.extend_from_slice(&body);
        f.extend_from_slice(&1u32.to_le_bytes());
        f.extend_from_slice(&[0u8; 1]); // one data byte
        f.extend_from_slice(&[0u8; 1]); // even-size chunk pad
        let n = (f.len() - 8) as u32;
        f[4..8].copy_from_slice(&n.to_le_bytes());
        let out = webp_insert_chunks(&f, vec![(*b"EXIF", b"II\x2a\x00".to_vec())]).unwrap();
        assert_eq!(&out[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes([out[4], out[5], out[6], out[7]]) as usize, out.len() - 8);
        assert!(webp_extract_exif(&out).is_some());
    }

    #[test]
    fn c2pa_manifest_detected() {
        // a real C2PA manifest box carries the ASCII type "c2ma"
        let with = b"....c2ma\x00\x01fake-credentials....";
        assert!(has_c2pa(with));
        // "c2cs" (content signature) and "c2cl" (manifest) are also markers
        assert!(has_c2pa(b"xxxx c2cs yyy"));
        assert!(has_c2pa(b"xxxx c2cl yyy"));
        // no manifest -> false
        assert!(!has_c2pa(b"plain jpeg bytes, no credentials"));
        assert!(!has_c2pa(b"c2")); // too short to contain a 4-byte box type
    }

    /// Build a valid JPEG with a C2PA marker sitting in an APP2 segment
    /// (real C2PA manifests ride in the file bytes; decoders stop at EOI).
    fn jpeg_with_c2pa() -> Vec<u8> {
        use image::{ImageBuffer, Rgb};
        let rgb = ImageBuffer::from_fn(16, 16, |x, y| {
            Rgb([(x as u8).wrapping_mul(3), (y as u8).wrapping_mul(5), (x ^ y) as u8])
        });
        let mut buf: Vec<u8> = Vec::new();
        {
            use jpeg_encoder::{ColorType, Encoder};
            Encoder::new(&mut buf, 90)
                .encode(rgb.as_raw(), 16, 16, ColorType::Rgb)
                .unwrap();
        }
        // Insert an APP2 segment carrying the c2ma marker just before the EOI.
        let data = b"c2ma content-credentials manifest";
        let len = (2 + data.len()) as u16;
        let eoi = buf.len() - 2; // FF D9
        buf.splice(eoi..eoi, [0xFF, 0xE2, (len >> 8) as u8, len as u8]);
        buf.splice(eoi + 4..eoi + 4, data.to_vec());
        buf
    }

    #[test]
    fn c2pa_stripped_on_reencode() {
        // Report: "verify once on a C2PA-tagged source" — the fresh re-encode
        // must drop the manifest so the content binding is invalidated.
        let src = jpeg_with_c2pa();
        assert!(has_c2pa(&src), "source must carry the C2PA marker");
        // decode -> pixels -> fresh encode: the manifest must be gone
        let img = image::load_from_memory(&src).expect("decode C2PA-tagged JPEG").to_rgb8();
        let mut out: Vec<u8> = Vec::new();
        {
            use jpeg_encoder::{ColorType, Encoder};
            Encoder::new(&mut out, 90)
                .encode(img.as_raw(), img.width() as u16, img.height() as u16, ColorType::Rgb)
                .unwrap();
        }
        assert!(!has_c2pa(&out), "re-encoded output must not carry the C2PA marker");
        // and the pixels must survive intact (16x16, same dimensions)
        assert_eq!((img.width(), img.height()), (16, 16));
    }
}
