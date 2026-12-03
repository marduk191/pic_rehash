# PicCloak

Perturb images so their fingerprints stop matching the original: file hashes
(MD5/SHA1/SHA256), perceptual hashes (a/d/pHash), EXIF metadata, timestamps,
file size — and now Apple's 96-bit **NeuralHash** (a MobileNetV3 neural
embedding that plain perceptual tools don't touch).

The main app is a native single-binary **Rust** port (egui/eframe GUI +
headless CLI) in `rust/`. One Python venv (`.venv`, torch) backs the
NeuralHash breaker — the only Python left in the project.

## Presets
- **Light**: imperceptible; beats exact file-hash matching.
- **Medium**: near-invisible; also breaks perceptual-hash matching
  (targets >=6 of 64 bits pHash distance; most detectors flag <=5-10).
- **Strong**: slight grain; >=10 bits distance, a safe margin.
- **Paranoid** (CLI): enables every advanced trick.

## Run (Rust main app)
Double-click `Start PicCloak.bat`, or build + run it yourself:

    cd rust
    cargo build --release            # -> target\release\piccloak.exe

    piccloak.exe                     # GUI
    piccloak.exe one.jpg two.png --preset paranoid --pad-bytes --seed 7
    piccloak.exe img.jpg --probe     # size / md5 / pHash report
    piccloak.exe img.jpg --nnhash    # show the 96-bit Apple NeuralHash
    piccloak.exe img.jpg --nnhash-break   # break it (PGD) -> ./cloaked
    piccloak.exe --selftest          # offscreen GUI layout check

Output: `<name>_cloaked.<ext>` into a `cloaked` folder next to each image,
or one chosen `--out DIR`. The report shows old->new md5 and the a/d/p hash
distances so you can see how far the copy drifted.

## NeuralHash (Apple)
- `--nnhash` prints an image's 96-bit NeuralHash (fast, ~5s model load).
- `--nnhash-break` runs a gradient attack (PGD/Adam) to flip the embedding's
  bits and writes the evasive copy to `--out` or `./cloaked` (~30-60s on CPU).

Both shell out to `neuralhash/nnhash_break.py` in the `.venv` in this folder
(torch + onnx2pytorch + numpy + pillow). To rebuild that venv from scratch:

    uv pip install --python .venv\Scripts\python.exe torch onnx2pytorch numpy pillow

The model is `neuralhash/nnhash_mobilenet3.pth` (MobileNetV3, 128->96 bits);
`neuralhash_128x96_seed1.dat` is the bit-projection seed.

## Advanced techniques (advanced tab)
- `aspect_stretch` - disproportionate 1-axis scaling: the strongest black-box
  pHash attack in the CCS'21 "Adversarial Robustness of Perceptual Hashing" study.
- `affine_shear` / `freq_noise` / `vignette` - sub-pixel geometry and
  low-frequency light changes: beat resampling-grid and noiseprint /
  sensor-noise-residual forensics, mask PRNU.
- `lsb_random` - randomize lowest pixel bits (PNG/WebP pixel-identity checks).
- `qtable_fuzz` - fuzz the JPEG quantization tables (default-table
  signature identifies encoder + settings).
- `double_compress` - re-encode once: file shows a real compression history
  instead of a suspicious single generation.
- `deep_exif` - full camera EXIF (shutter/f-stop/ISO/lens/GPS via XMP; GPS
  travels as tiff:GPS* XMP, which exiftool reads identically).
- `icc_srgb` - attach the standard sRGB ICC profile most real photos carry.
- `file_fuzz` - chunk reorder/extension + comment bytes: changes file
  structure fingerprints while pixels stay identical.

Presets: Light adds no advanced tricks; Medium adds freq_noise; Strong adds
the scaling/fuzz set; Paranoid enables everything.

## Test
    cd rust && cargo test           # Rust engine tests (32)

## Caveats
- No tool defeats human eyes or neural embeddings (e.g. reverse-image
  search); pHash distance ~10-15 defeats common perceptual dedupe, and
  `--nnhash-break` is the dedicated answer for the NeuralHash detector.
- `Fake camera info` writes plausible Make/Model/DateTime EXIF so a
  stripped-image check does not stand out.
