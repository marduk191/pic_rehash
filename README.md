# PicCloak

Perturb images so their fingerprints stop matching the original: file hashes
(MD5/SHA1/SHA256), perceptual hashes (a/d/p/g/wHash, PDQ, BlockHash), EXIF
metadata, timestamps, file size — and now Apple's 96-bit **NeuralHash** (a
MobileNetV3 neural embedding that plain perceptual tools don't touch).

The main app is a native single-binary **Rust** port (egui/eframe GUI +
headless CLI) in `rust/`. The NeuralHash breaker runs on the bundled
**portable Python** in `portable_app/python` (torch, installed by
`build_portable_app.bat`) — the only Python in the project.

![PicCloak GUI](docs/screenshot.png)

## From a fresh clone (build everything)

Prereqs on the build machine: **Rust** (`cargo` on PATH) and **Python 3.12**
(or set `PYBASE` at the top of the script to wherever it lives); `uv` is
used for the Python install when present. The Python packages that get
installed into the bundled interpreter are listed in `requirements.txt`.
Then one command:

    build_portable_app.bat

It builds the release binary, copies a standalone Python into
`portable_app\python`, installs torch + onnx2pytorch + numpy + pillow into
it, downloads the NeuralHash model data (`model.onnx` + seed file from the
AppleNeuralHash2ONNX HuggingFace mirror, converted to `.pth` via
`neuralhash\convert_onnx.py`), refreshes the static files, and ends with
`All files present` / `Done. portable_app\ is distributable.` Everything it
generates (`rust\target`, `portable_app`, the NeuralHash model files) is
fully rebuildable — deleting them and re-running the script is safe and
complete.

Run the finished app: double-click `Start PicCloak.bat` — on a fresh clone
it runs the build above for you first, then launches.

## Presets
- **Light**: imperceptible; beats exact file-hash matching.
- **Medium**: near-invisible; also breaks perceptual-hash matching
  (targets >=6 of 64 bits pHash distance; most detectors flag <=5-10).
- **Strong**: slight grain; >=10 bits distance, a safe margin.
- **Paranoid** (CLI): enables every advanced trick.

## Run (Rust main app)
Double-click `Start PicCloak.bat` (builds from scratch on first run, then
launches the GUI from `portable_app`), or build + drive the CLI yourself:

    cd rust
    cargo build --release            # -> target\release\piccloak.exe

    piccloak.exe                     # GUI
    piccloak.exe one.jpg two.png --preset paranoid --pad-bytes --seed 7
    piccloak.exe img.jpg --probe     # size / md5 / pHash report
    piccloak.exe img.jpg --nnhash    # show the 96-bit Apple NeuralHash
    piccloak.exe img.jpg --nnhash-break   # break it (PGD) -> pics folder next to the exe
    piccloak.exe --selftest          # offscreen GUI layout check

Output: `<name>_cloaked.<ext>` into the `pics` folder next to the exe,
or one chosen `--out DIR`. The report shows old->new md5 and the distances
for all nine fingerprints (a/d/p/g/wHash, PDQ, BlockHash, ColorHash) so you
can see how far the copy drifted.

Formats: JPEG, PNG, WebP, TIFF and BMP input are accepted; output keeps the
source format (PNG fallback for anything exotic). WEBP output is
lossless (VP8L) - the Rust encoder has no lossy WebP, so WebP copies
are larger but byte-fresh.

Reproducible: a fixed `--seed` (or the GUI seed field) reproduces identical
bytes — there is a test for it; blank seed varies the cloak per file.
To check any result yourself: `piccloak.exe img.jpg --probe`, cloak, then
`--probe` the `_cloaked` copy and read the distance footer.

Fully offline: no network calls, no API keys, nothing leaves the machine
(the NeuralHash breaker runs on the bundled portable Python with a vendored
model).

## Hashes this breaks

**File hashes** — every run; `md5_changed` is a hard pass gate:
- MD5, SHA-1, SHA-256 (re-encode + metadata strip + `qtable_fuzz`/`file_fuzz`).

**Perceptual hashes** — the DCT steering loop (`hashes::max_luma_shortfall`)
will not accept a result until *all seven* clear their floor, which scales
with bit length (Medium's min_dist 6 means >=6 of 64 bits and >=24 of 256;
Strong targets >=10). Distances from a real Medium run on a dashboard photo:
- **pHash** (64b) — median-threshold DCT hash, the imagehash/pyimgur family. dP=14
- **aHash** (64b) — average-hash dedupe. dA=7
- **dHash** (64b) — gradient hash, imagehash pipelines. dD=6
- **gHash** (64b) — gradient-magnitude DCT. dG=8
- **wHash** (64b) — two-level Haar wavelet LL band. dW=8
- **PDQ** (256b) — Meta's hash, TCAI/PhotoDNA-adjacent matching. dQ=32
- **BlockHash** (256b) — Wikimedia's block-mean duplicate finder. dB=30

**NOT broken** — deliberately or by scope:
- **ColorHash** (42b, imghash/imagehash) — only `color_redist` ever moved
  it; that transform was dropped from every preset because its hue rotation
  plus per-channel LUTs repainted greys pink and skin olive (dC=1 now, so it
  still matches). A site matching on color histogram can still find you.
- Neural/semantic embeddings (CLIP, CNN vectors, Google/Tineye visual
  similarity) — no hamming-distance trick helps there.
- Real PhotoDNA — the official algorithm is proprietary; our PDQ is a
  faithful approximation, not the detector itself.
- Burned-in text (the "AI GENERATED" watermark) — OCR and humans still read it.
- Apple NeuralHash — untouched by pixel ops; use `--nnhash-break` for it.

## Sites this covers

Map of who consumes the broken hashes (covers = the fingerprint that site
compares is one PicCloak moves):

**Covered by the presets (no flags needed):**
- **Facebook / Instagram / Messenger / WhatsApp** content matching — Meta
  open-sourced PDQ and runs hash blocklists (ThreatExchange/TCAI) on it. dQ.
- **Wikimedia Commons** duplicate finder — BlockHash via CommonsMachinery. dB.
- **Any upload/CDN checksum dedupe** — re-uploading the same bytes returns the
  same asset (Telegram uploads carry an MD5 checksum and documents can be
  looked up by SHA-256, so cloaked bytes land as a fresh file). md5_changed.
- **imagehash-style dedupe pipelines** — the a/d/p/g/wHash family is what
  repost bots, meme/marketplace/NFT duplicate checkers, forum and chat-bot
  dedupe (and Reddit thumbnail dedupe tooling) actually run on. dP/dA/dD/dG/dW.

**Covered only when you turn the extra on:**
- **Apple Messages image scanning** on iPhone/Mac — 96-bit NeuralHash; needs
  `--nnhash-break` (see below), pixel ops alone don't touch it.
- **Forensic "is this edited / AI" checkers** (FotoForensics-style ELA,
  EXIF inspectors) — `double_compress`, `qtable_fuzz`, `deep_exif`, `icc_srgb`
  and `freq_noise` defeat single-generation compression traces, stock JPEG
  quant tables, and absent camera metadata.

**NOT covered (deep-learning matching — cloaking doesn't fool these):**
- **Google Lens / Google reverse image, Bing Visual, Yandex Images** — CNN
  embeddings, not hamming hashes.
- **TinEye** — proprietary multi-feature index.
- **Reddit similar-posts (DeepMatch) and X/Twitter similar images
  (DeepNgram)** — neural embeddings per their engineering posts.
- **NSFW/SafeSearch-type classifiers** — they classify content, not hashes;
  cloaking may flip a borderline score but that is not what it targets.
- **Real PhotoDNA** — proprietary; PDQ is the closest public stand-in.

## NeuralHash (Apple)
- `--nnhash` prints an image's 96-bit NeuralHash (fast, ~5s model load).
- `--nnhash-break` runs a gradient attack (PGD/Adam) to flip the embedding's
  bits and writes the evasive copy to `--out` or the `pics` folder next to
  the exe (~30-60s on CPU).

Both shell out to `neuralhash/nnhash_break.py`, executed by the portable
Python in `portable_app/python` (torch + onnx2pytorch + numpy + pillow).
There is no system-python or venv dependency: `build_portable_app.bat`
copies a standalone Python and installs those four packages into it.

The build script fetches the model data: `build_portable_app.bat` downloads
`model.onnx` + `neuralhash_128x96_seed1.dat` from the community
AppleNeuralHash2ONNX HuggingFace mirror (files extracted from Apple's macOS
Vision framework) and converts the onnx to `nnhash_mobilenet3.pth` with
`neuralhash/convert_onnx.py` (torch + onnx2pytorch, both in the portable
python). The seed is the 128-byte header + (96,128) float32 random-projection
matrix (128-d features -> 96 bits); the model is MobileNetV3 at 360x360 input.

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
the scaling/fuzz set; Paranoid enables everything except `color_redist` (see
"Hashes this breaks" — it repaints colors and is manual-toggle only).

## Test
    cd rust && cargo test           # Rust engine tests (32)

## Caveats
- No tool defeats human eyes or neural embeddings (e.g. reverse-image
  search); pHash distance ~10-15 defeats common perceptual dedupe, and
  `--nnhash-break` is the dedicated answer for the NeuralHash detector.
- `Fake camera info` writes plausible Make/Model/DateTime EXIF so a
  stripped-image check does not stand out.
- TIFF output is pixels-only: the metadata modes (keep/fake EXIF) do not
  apply to TIFF.
- Grayscale+alpha PNGs lose transparency under `sensor_noise` or
  `photodna_edge` (strong/paranoid presets) - those output opaque RGB.

## License & changelog

Released under the Apache License 2.0 — see [LICENSE](LICENSE).
Release history lives in [CHANGELOG.md](CHANGELOG.md).
