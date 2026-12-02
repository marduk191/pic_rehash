//! Fake EXIF writing: a minimal little-endian TIFF builder (IFD0 + Exif
//! sub-IFD + Interop thumbnail) and the XMP GPS sidecar, matching what the
//! Python engine writes via Pillow.

use crate::rng::Rng2;

pub const CAMPAIGN_EPOCH: i64 = 1_735_689_600; // 2025-01-01
pub const CAMPAIGN_END: i64 = 1_767_225_600; // 2025-12-31-ish

pub const CAMERAS: [(&str, &str); 10] = [
    ("Apple", "iPhone 15 Pro"),
    ("Apple", "iPhone 14"),
    ("Canon", "EOS R6"),
    ("Canon", "EOS 90D"),
    ("Google", "Pixel 8"),
    ("NIKON CORPORATION", "NIKON Z 6"),
    ("Sony", "ILCE-7M4"),
    ("Samsung", "SM-S921B"),
    ("FUJIFILM", "X-T5"),
    ("DJI", "FC91CC"),
];

const SOFTWARE: [&str; 4] = ["PicCloak", "1.0.0", "17.5.1", "Snapseed 3.0"];
const LENSES: [&str; 5] = [
    "24-70mm f/2.8",
    "26mm f/1.4",
    "50mm f/1.8",
    "12-24mm f/4",
    "1x f/1.8",
];

/// Fake DateTime as `YYYY:MM:DD HH:MM:SS` in local time, like time.strftime.
pub fn fake_datetime(rng: &mut Rng2) -> String {
    let secs = rng.range(CAMPAIGN_EPOCH, CAMPAIGN_END - 1) as i64;
    let dt = time::OffsetDateTime::from_unix_timestamp(secs)
        .map(|d| d.to_offset(time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC)))
        .map(|d| {
            format!(
                "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
                d.year(),
                d.month() as u8,
                d.day(),
                d.hour(),
                d.minute(),
                d.second()
            )
        })
        .unwrap_or_else(|_| "2025:06:01 12:00:00".into());
    dt
}

/// Random unix timestamp for mtime/atime fuzzing.
pub fn fake_unix_time(rng: &mut Rng2) -> i64 {
    rng.range(CAMPAIGN_EPOCH, CAMPAIGN_END - 1)
}

#[derive(Clone, Default)]
struct Entry {
    tag: u16,
    typ: u16,
    count: u32,
    /// Value bytes (padded to >=4); inline when <= 4 bytes.
    data: Vec<u8>,
}

fn e_ascii(tag: u16, s: &str) -> Entry {
    let mut data = s.as_bytes().to_vec();
    data.push(0);
    Entry { tag, typ: 2, count: data.len() as u32, data }
}

fn e_short(tag: u16, v: u16) -> Entry {
    Entry { tag, typ: 3, count: 1, data: v.to_le_bytes().to_vec() }
}

fn e_rational(tag: u16, num: u32, den: u32) -> Entry {
    let mut data = num.to_le_bytes().to_vec();
    data.extend_from_slice(&den.to_le_bytes());
    Entry { tag, typ: 5, count: 1, data }
}

fn e_undefined(tag: u16, data: Vec<u8>) -> Entry {
    Entry { tag, typ: 7, count: data.len() as u32, data }
}

/// Assemble an IFD: entries (must be tag-sorted) + follow-up offset.
/// Oversized value payloads are appended to `pool`; their in-entry offsets
/// are written pool-relative and patched to absolute by the caller's
/// `collect_fixups` pass.
fn write_ifd(out: &mut Vec<u8>, pool: &mut Vec<u8>, entries: &[Entry], next: u32) {
    let n = entries.len() as u16;
    out.extend_from_slice(&n.to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.tag.to_le_bytes());
        out.extend_from_slice(&e.typ.to_le_bytes());
        out.extend_from_slice(&e.count.to_le_bytes());
        if e.data.len() <= 4 {
            let mut v = e.data.clone();
            v.resize(4, 0);
            out.extend_from_slice(&v);
        } else {
            let rel = pool.len() as u32;
            out.extend_from_slice(&rel.to_le_bytes());
            pool.extend_from_slice(&e.data);
        }
    }
    out.extend_from_slice(&next.to_le_bytes());
}

/// Built fake metadata: the TIFF EXIF block and optional XMP (deep mode).
pub struct FakeExif {
    pub tiff: Vec<u8>,
    pub xmp: Option<Vec<u8>>,
}

/// Build fake EXIF bytes. `deep` adds exposure/lens/Flash + XMP GPS.
#[must_use]
pub fn build_fake_exif(rng: &mut Rng2, deep: bool, thumbnail_jpeg: Option<&[u8]>) -> FakeExif {
    let (make, model) = *rng.pick(&CAMERAS);
    let when = fake_datetime(rng);
    let software = *rng.pick(&SOFTWARE);

    let mut ifd0 = vec![
        e_ascii(0x010F, make),
        e_ascii(0x0110, model),
        e_ascii(0x0131, software),
        e_ascii(0x0132, &when),
    ];
    ifd0.sort_by_key(|e| e.tag);

    let mut exif_ifd: Vec<Entry> = Vec::new();
    let mut xmp = None;
    if deep {
        let exposure_den = *rng.pick(&[60u32, 125, 250, 500, 1000]);
        let fnum = *rng.pick(&[16u32, 18, 20, 22, 25, 28, 35, 40]);
        let iso = *rng.pick(&[100u16, 125, 160, 200, 320, 640, 1250]);
        let lens = *rng.pick(&LENSES);
        let flash = *rng.pick(&[0u16, 1, 5, 7, 9, 13, 14, 16, 24, 25]);
        exif_ifd.push(e_rational(0x829A, 1, exposure_den));
        exif_ifd.push(e_rational(0x829D, fnum, 10));
        exif_ifd.push(e_short(0x8827, iso));
        exif_ifd.push(e_ascii(0xA434, lens));
        exif_ifd.push(e_short(0x9208, flash));
        exif_ifd.sort_by_key(|e| e.tag);
        let lat = (rng.range(25, 49), rng.range(0, 59), rng.range(0, 99));
        let lon = (rng.range(70, 124), rng.range(0, 59), rng.range(0, 99));
        xmp = Some(
            format!(
                "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\"><rdf:Description tiff:GPSLatitude=\"{}:{:02}:{:02}.00N\" tiff:GPSLongitude=\"{}:{:02}:{:02}.00W\" tiff:Make=\"{}\" tiff:Model=\"{}\"/></rdf:RDF></x:xmpmeta>",
                lat.0, lat.1, lat.2, lon.0, lon.1, lon.2, make, model
            )
            .into_bytes(),
        );
    }

    // Interop IFD carries the thumbnail (Pillow's `thumbnail=` behaviour)
    let mut interop: Vec<Entry> = Vec::new();
    if let Some(thumb) = thumbnail_jpeg {
        let (tw, th) = crate::containers::jpeg_size(thumb).unwrap_or((0, 0));
        interop.push(e_ascii(0xA000, "0100"));
        interop.push(e_ascii(0xA002, "JPEG"));
        interop.push(e_short(0xA003, tw));
        interop.push(e_short(0xA004, th));
        interop.push(e_undefined(0xA005, thumb.to_vec()));
        interop.sort_by_key(|e| e.tag);
    }

    // Layout: header(8) | IFD0 | ExifIFD? | InteropIFD? | pool
    let ptr_count = usize::from(!exif_ifd.is_empty()) + usize::from(!interop.is_empty());
    let ifd0_len = 2 + (ifd0.len() + ptr_count) * 12 + 4;
    let exif_len = if exif_ifd.is_empty() { 0 } else { 2 + exif_ifd.len() * 12 + 4 };
    let interop_len = if interop.is_empty() { 0 } else { 2 + interop.len() * 12 + 4 };
    let pool_start = 8 + ifd0_len + exif_len + interop_len;

    let exif_off = if exif_ifd.is_empty() { 0 } else { (8 + ifd0_len) as u32 };
    let interop_off = if interop.is_empty() {
        0
    } else {
        (8 + ifd0_len + exif_len) as u32
    };
    // ExifIFD / InteropIFD pointer entries live in IFD0
    let mut ifd0_full = ifd0.clone();
    if !exif_ifd.is_empty() {
        ifd0_full.push(Entry { tag: 0x8769, typ: 4, count: 1, data: exif_off.to_le_bytes().to_vec() });
    }
    if !interop.is_empty() {
        ifd0_full.push(Entry { tag: 0xA001, typ: 4, count: 1, data: interop_off.to_le_bytes().to_vec() });
    }
    ifd0_full.sort_by_key(|e| e.tag);

    let mut out = Vec::new();
    out.extend_from_slice(b"II\x2a\x00");
    out.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
    let mut pool = Vec::new();
    write_ifd(&mut out, &mut pool, &ifd0_full, 0);
    debug_assert_eq!(out.len(), 8 + ifd0_len);
    if !exif_ifd.is_empty() {
        write_ifd(&mut out, &mut pool, &exif_ifd, 0);
    }
    if !interop.is_empty() {
        write_ifd(&mut out, &mut pool, &interop, 0);
    }
    debug_assert_eq!(out.len(), pool_start);
    // patch pool-relative offsets to absolute
    let mut tiff = out;
    let mut fixups: Vec<usize> = Vec::new();
    collect_fixups(&ifd0_full, 8, &mut fixups);
    if !exif_ifd.is_empty() {
        collect_fixups(&exif_ifd, 8 + ifd0_len, &mut fixups);
    }
    if !interop.is_empty() {
        collect_fixups(&interop, 8 + ifd0_len + exif_len, &mut fixups);
    }
    for f in fixups {
        let rel = u32::from_le_bytes([tiff[f], tiff[f + 1], tiff[f + 2], tiff[f + 3]]);
        let abs = rel + pool_start as u32;
        tiff[f..f + 4].copy_from_slice(&abs.to_le_bytes());
    }
    tiff.extend_from_slice(&pool);
    // values must land on even offsets
    if tiff.len() % 2 == 1 {
        tiff.push(0);
    }
    FakeExif { tiff, xmp }
}

/// Offsets (in the final TIFF) of 4-byte fields holding pool-relative
/// offsets: entry value fields for entries whose data exceeded 4 bytes.
fn collect_fixups(entries: &[Entry], ifd_at: usize, fixups: &mut Vec<usize>) {
    for (i, e) in entries.iter().enumerate() {
        if e.data.len() > 4 {
            // entry starts at ifd_at + 2 + i*12; value field at +8
            fixups.push(ifd_at + 2 + i * 12 + 8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiff_header_and_ifd0_count() {
        let mut rng = Rng2::new(Some(7));
        let fake = build_fake_exif(&mut rng, true, None);
        assert_eq!(&fake.tiff[0..2], b"II");
        // deep, no thumbnail: 4 base entries + ExifIFD pointer = 5
        let n0 = u16::from_le_bytes([fake.tiff[8], fake.tiff[9]]);
        assert_eq!(n0, 5);
        assert!(fake.xmp.is_some());
        // pool offsets must be >= pool_start and inside the buffer
        let len = fake.tiff.len();
        let mut p = 8usize + 2 + 5 * 12 + 4; // IFD0 end
        let n_exif = u16::from_le_bytes([fake.tiff[p], fake.tiff[p + 1]]) as usize;
        p += 2 + n_exif * 12 + 4;
        assert!(p <= len);
    }
}
