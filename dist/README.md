# PicCloak — self-contained build

Image hash/fingerprint cloaker. Everything you need is in this folder — no
Python install, no torch install, no setup.

## Run it
Double-click `Start PicCloak.bat` (or run `piccloak.exe` directly).

If Windows SmartScreen warns (the app is unsigned): click **More info** →
**Run anyway**.

## What's in this folder
| Item | Purpose |
| --- | --- |
| `piccloak.exe` | The app (GUI). |
| `python/` | Standalone Python 3.12 + torch (used by the NeuralHash breaker). Self-contained, no install. |
| `neuralhash/` | NeuralHash breaker script + MobileNet model + hash seed. |
| `Start PicCloak.bat` | Launcher. |
| `piccloak.ico` | App icon. |

## Requirements
- Windows 10/11, 64-bit.
- NeuralHash breaking runs on CPU (slow) or NVIDIA GPU (fast). torch bundles
  its CUDA runtime, so no separate CUDA install is needed. Other features
  (pHash, dCT, EXIF) need nothing but Windows.

## Notes
- `python/` is a full standalone Python (not a venv). It finds its own
  standard library relative to `python.exe`, so the folder can be moved or
  zipped anywhere.
- The NeuralHash breaker flips the 96-bit NeuralHash of a JPEG while keeping
  it visually intact. See the app's advanced tab for eps/steps/margin knobs.
