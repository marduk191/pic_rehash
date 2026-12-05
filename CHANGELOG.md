# Changelog

All notable changes to PicCloak are documented here.
Versions follow semver; dates are when the release was cut.

## [1.0.1] - 2026-12-04

Correctness audit over the Rust engine + GUI.

### Fixed
- 1x1 (and sub-8px) images no longer crash the pipeline: `crop_edges`
  underflowed on `w - 8`, and `photodna_edge` indexed past a 1-element
  magnitude vector. The full paranoid path now survives tiny images.
- GUI background jobs no longer leak a repaint thread per run: the 8 fps
  repaint loop now stops when the job channel closes.
- `jpeg_size` no longer misreads DHT/JPG/DAC markers (0xC4/0xC8/0xCC) as
  a SOF0 frame header.
- README: output folder is the `pics` dir next to the exe (was documented
  as `cloaked/`); pHash described as the median-threshold DCT family
  (same family as imagehash, not byte-identical); documented WEBP
  lossless output, TIFF pixels-only, and grayscale+alpha transparency
  caveats.

### Added
- `onnx` declared in requirements.txt (`convert_onnx.py` imports it
  directly; it was only present transitively).
- Regression test `tiny_1x1_paranoid_no_panic` — 33 tests total.

## [1.0.0] - 2026-12-02

The Rust app became the main app (the Python/tkinter prototype was removed).

### Added
- NeuralHash breaker integrated into the Rust app: multiresolution DCT flip
  via the bundled `.venv` (torch MobileNet, vendored seed file), flips the
  96-bit hash; `--nnhash-break` / GUI "Break NeuralHash" checkbox
- PhotoDNA-style edge perturbation and DCT-domain frequency noise
- Full fingerprint probe: 3 file hashes (md5/sha1/sha256) + 7 perceptual
  hashes (a/d/p/g/wHash, PDQ, BlockHash, ColorHash) with old->new distances
- `--preset` one-token recipes (discord/x/twitter/facebook, instagram/reddit)
  and `--max-kb` jpeg-quality search
- GUI: Break NeuralHash button; all output saved to `<binary_dir>/pics`
- GUI: custom PicCloak window icon; modern two-pane dark layout with
  before/after preview and queue thumbnails
- Self-contained dist build: `build_portable_app.bat` produces `portable_app/`
  (exe + launcher + bundled Python + neuralhash assets) — no installation

### Fixed
- Grey/corrupted cloak output on some inputs
- `color_redist` preset technique dropped from all presets: it repainted
  neutrals (pink walls, olive skin) — still available as a manual toggle

## [0.1.0] - 2026-12-01

### Added
- Rust port: native CLI + eframe GUI (engine, containers, EXIF stripping,
  advanced techniques, offscreen selftest)
- Dark-first design system with light/dark toggle and dark title bar
- Image previews: queue thumbnails, original-vs-cloaked preview pane,
  GUI queue seeded from CLI args

## [0.0.1] - 2026-12-01

### Added
- First version: Python/tkinter hash-cloak GUI with an advanced
  anti-forensics tab (probes and tests)
