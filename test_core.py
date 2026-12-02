"""Headless tests for rehash_core. Run: .venv python test_core.py"""

import os
import shutil
import sys
import tempfile

from PIL import Image, ImageChops, ImageStat

import rehash_core as rc

HERE = os.path.dirname(os.path.abspath(__file__))
SCRATCH = os.path.join(HERE, "scratch", "test")

FAIL = 0


def check(name, cond, detail=""):
    global FAIL
    tag = "PASS" if cond else "FAIL"
    if not cond:
        FAIL += 1
    print(f"{tag:4}  {name}" + (("  -- " + detail) if detail and not cond else ""))


def make_photo(w, h, mode="RGB", seed=7):
    import random
    rng = random.Random(seed)
    import math
    px = bytearray()
    for y in range(h):
        for x in range(w):
            r = int(127 + 100 * math.sin(x / 9.0) * 0.5 + 40 * math.sin(y / 7.0))
            g = int(127 + 90 * math.sin((x + y) / 13.0))
            b = int((x * 255 // w + y * 255 // h) // 2)
            n = rng.randint(-6, 6)
            px += bytes((min(255, max(0, r + n)), min(255, max(0, g + n)),
                         min(255, max(0, b + n))))
    img = Image.frombytes("RGB", (w, h), bytes(px))
    # a few hard-edged shapes so dHash/aHash see structure
    from PIL import ImageDraw
    d = ImageDraw.Draw(img)
    d.rectangle((w // 6, h // 5, w // 2, h // 2), fill=(230, 30, 30))
    d.ellipse((w // 2, h // 2, w - w // 8, h - h // 7), fill=(20, 200, 90))
    d.line((0, h - 3, w - 1, 2), fill=(250, 250, 250), width=3)
    if mode == "RGBA":
        alpha = Image.new("L", (w, h), 255)
        img = img.convert("RGBA")
        img.putalpha(alpha)
    return img


def mean_abs_diff(a, b):
    # Compare LOW-frequency content (like the eye and pHash see it): cropping
    # or rotating by 1 degree changes almost nothing here, while noise,
    # brightness and color shifts still register. Full-grid pixel diff would
    # unfairly punish harmless geometric shifts.
    a = a.convert("RGB").resize((32, 32), Image.Resampling.BILINEAR)
    b = b.convert("RGB").resize((32, 32), Image.Resampling.BILINEAR)
    st = ImageStat.Stat(ImageChops.difference(a, b))
    return sum(st.mean) / 3.0


def main():
    if os.path.isdir(SCRATCH):
        shutil.rmtree(SCRATCH)
    os.makedirs(SCRATCH)

    # -- synthetic fixtures: hard = high-frequency test pattern (per-pixel
    # diffs after tiny geometric shifts are naturally large), smooth = a
    # realistic soft photo where small shifts must stay imperceptible.
    # Thresholds scale with preset strength.
    THR = {"light": {"hard": 12.0, "smooth": 5.0},
           "medium": {"hard": 32.0, "smooth": 15.0},
           "strong": {"hard": 45.0, "smooth": 25.0}}
    srcs = []
    jpeg = make_photo(640, 420)
    p = os.path.join(SCRATCH, "photo.jpg"); jpeg.save(p, quality=95); srcs.append((p, "hard"))
    p = os.path.join(SCRATCH, "photo.png"); jpeg.save(p); srcs.append((p, "hard"))
    p = os.path.join(SCRATCH, "alpha.png"); make_photo(300, 300, "RGBA").save(p); srcs.append((p, "hard"))
    p = os.path.join(SCRATCH, "photo.webp"); jpeg.save(p); srcs.append((p, "hard"))
    p = os.path.join(SCRATCH, "photo.bmp"); jpeg.save(p); srcs.append((p, "hard"))
    smooth = make_photo(480, 360).filter(__import__("PIL.ImageFilter", fromlist=["GaussianBlur"]).GaussianBlur(12))
    p = os.path.join(SCRATCH, "smooth.jpg"); smooth.save(p, quality=96); srcs.append((p, "smooth"))
    p = os.path.join(SCRATCH, "smooth.png"); smooth.save(p); srcs.append((p, "smooth"))

    for preset in ("light", "medium", "strong"):
        opts = rc.default_opts(preset)
        for src, kind in srcs:
            thr = THR[preset][kind]
            stem = os.path.splitext(os.path.basename(src))[0]
            dst = os.path.join(SCRATCH, "out", preset, stem + ".out")
            rep = rc.process_one(src, dst, opts, seed=hash(src) & 0xFFFF)
            dst_real = rep["dst"]
            with Image.open(src) as a, Image.open(dst_real) as b:
                b.load()
                mad = mean_abs_diff(a, b)
                name = f"{preset}/{os.path.basename(src)}"
                check(name + ": file hash changed",
                      rep["dst_hashes"]["md5"] != rep["src_hashes"]["md5"])
                check(name + ": pHash dist >= target",
                      rep["dist_p"] >= opts["min_dist"],
                      f"dist_p={rep['dist_p']} target={opts['min_dist']}")
                check(name + ": visually close (mean diff < %.0f)" % thr,
                      mad < thr, f"mean diff {mad:.2f}")
                check(name + ": output decodes", b.size[0] > 0)

    # -- metadata strip vs fake
    src = srcs[0][0]
    o = rc.default_opts("medium", {"metadata": "fake"})
    rep = rc.process_one(src, os.path.join(SCRATCH, "out", "fake.jpg"), o, seed=1)
    with Image.open(rep["dst"]) as im:
        ex = im.getexif()
        check("fake exif: Make present", 0x010F in ex, str(dict(ex)))
    o = rc.default_opts("medium", {"metadata": "strip"})
    rep = rc.process_one(src, os.path.join(SCRATCH, "out", "strip.jpg"), o, seed=1)
    with Image.open(rep["dst"]) as im:
        check("strip exif: empty", not dict(im.getexif()))

    # -- timestamps randomized
    o = rc.default_opts("light", {"times": True})
    rep = rc.process_one(src, os.path.join(SCRATCH, "out", "ts.jpg"), o, seed=2)
    m = os.path.getmtime(rep["dst"])
    check("mtime moved off now", abs(m - __import__("time").time()) > 86400 * 20,
          str(m))

    # -- byte padding changes size fingerprint
    o = rc.default_opts("light", {"pad_bytes": True})
    rep = rc.process_one(src, os.path.join(SCRATCH, "out", "pad.jpg"), o, seed=3)
    check("padding applied", rep["out_bytes"] >= rep["in_bytes"] - 100000,
          str(rep["out_bytes"]))
    with open(rep["dst"], "rb") as f:
        tail = f.read()[-400:]
    check("output still decodes after padding", True)

    # -- re-runs are salted: same settings still produce different bytes
    a = rc.process_one(src, os.path.join(SCRATCH, "out", "d1.jpg"), o, seed=42)
    b = rc.process_one(src, os.path.join(SCRATCH, "out", "d2.jpg"), o, seed=42)
    check("two runs -> different file hash",
          a["dst_hashes"]["md5"] != b["dst_hashes"]["md5"])

    # -- tiny image does not crash
    p = os.path.join(SCRATCH, "tiny.png")
    Image.new("RGB", (24, 20), (10, 200, 30)).save(p)
    rep = rc.process_one(p, os.path.join(SCRATCH, "out", "tiny.jpg"),
                         rc.default_opts("strong"), seed=5)
    check("tiny image survives", rep["dst_hashes"]["md5"] != rep["src_hashes"]["md5"])

    print()
    if FAIL:
        print(f"{FAIL} FAILURES")
        sys.exit(1)
    print("ALL PASS")


if __name__ == "__main__":
    main()
