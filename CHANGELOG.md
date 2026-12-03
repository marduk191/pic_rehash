# Changelog

All notable changes to PicCloak are documented here.
Versions follow semver; dates are when the release was cut.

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
