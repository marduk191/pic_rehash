# PicCloak

GUI app that modifies images so their fingerprints stop matching the
original: file hashes (MD5/SHA1/SHA256), perceptual hashes (a/d/pHash),
EXIF metadata, timestamps, and file size.

- **Light** preset: imperceptible change; beats exact file-hash matching.
- **Medium**: near-invisible; also breaks perceptual-hash matching
  (targets >=6 of 64 bits pHash distance, most detectors flag <=5-10).
- **Strong**: slight grain; >=10 bits distance, safe margin.
- Settings: per-transform toggles, strength, force JPEG/PNG/WebP,
  strip/keep/fake EXIF camera info, random file timestamps, byte padding.
- **Advanced + tab** (locked to the preset's choice; editable in Custom):
  - `aspect_stretch` - disproportionate 1-axis scaling: strongest black-box
    pHash attack in the CCS'21 "Adversarial Robustness of Perceptual
    Hashing" study.
  - `affine_shear` / `freq_noise` / `vignette` - sub-pixel geometry and
    low-frequency light changes: beat resampling-grid and noiseprint /
    sensor-noise-residual forensics, mask PRNU.
  - `lsb_random` - randomize lowest pixel bits (PNG/WebP pixel-identity checks).
  - `qtable_fuzz` - fuzz the JPEG quantization tables (default-table
    signature identifies encoder + settings).
  - `double_compress` - re-encode once: file shows a real compression
    history instead of a suspicious single generation.
  - `deep_exif` - full camera EXIF (shutter/f-stop/ISO/lens/GPS via XMP,
    needs fake meta; Pillow 13's EXIF GPS sub-IFD writer is broken, so GPS
    travels as tiff:GPS* XMP which exiftool reads identically).
  - `icc_srgb` - attach the standard sRGB ICC profile most real photos carry.
  - `file_fuzz` - chunk reorder/extension + comment bytes: changes file
    structure fingerprints while pixels stay identical.
- Presets: Light adds no advanced tricks; Medium adds freq_noise; Strong
  adds the scaling/fuzz set; Paranoid (CLI) enables everything.
- Output: `<name>_cloaked.<ext>` into a `cloaked` folder next to each
  image (or one chosen output folder). Report shows old->new md5 and the
  a/d/p hash distances so you can see how far the copy drifted.

## Run
Double-click `Start PicCloak.bat` (uses the `.venv` in this folder,
creates it + installs Pillow if missing).

## Test
    .venv\Scripts\python.exe test_core.py        # engine test suite
    .venv\Scripts\python.exe app.py --process one.jpg --out out --preset medium

## Caveats
- No tool defeats human eyes or neural embeddings (e.g. reverse-image
  search); pHash distance ~10-15 defeats common perceptual dedupe.
- `Fake camera info` writes plausible Make/Model/DateTime EXIF so a
  stripped-image check does not stand out.
