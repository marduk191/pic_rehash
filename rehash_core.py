"""PicCloak core engine: perturb images so file hashes and fingerprinting
(cryptographic + perceptual + metadata) stop matching the original.

Pure Pillow + stdlib. No network, no numpy.
"""

import hashlib
import math
import os
import random
import time
from io import BytesIO

from PIL import (Image, ImageChops, ImageCms, ImageDraw, ImageEnhance,
                 ImageFilter, ImageOps)

IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".webp", ".bmp", ".tif", ".tiff"}

CAMERAS = [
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
]

# ---------------------------------------------------------------- file hashes

def file_hashes(path):
    h = {"md5": hashlib.md5(), "sha1": hashlib.sha1(), "sha256": hashlib.sha256()}
    dig = {}
    with open(path, "rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            for x in h.values():
                x.update(chunk)
    for k, x in h.items():
        dig[k] = x.hexdigest()
    return dig


# ------------------------------------------------------------ perceptual hashes

def _gray_small(img, size, resample=None):
    g = ImageOps.exif_transpose(img).convert("L")
    if resample is None:
        resample = Image.Resampling.LANCZOS
    return g.resize(size, resample)


def ahash(img, bits=8):
    g = _gray_small(img, (bits, bits))
    px = list(g.getdata())
    avg = sum(px) / len(px)
    val = 0
    for p in px:
        val = (val << 1) | (1 if p > avg else 0)
    return val


def dhash(img, bits=8):
    g = _gray_small(img, (bits + 1, bits))
    val = 0
    for y in range(bits):
        row = bits + 1
        for x in range(bits):
            left = g.getpixel((x, y))
            right = g.getpixel((x + 1, y))
            val = (val << 1) | (1 if left > right else 0)
    return val


_DCT_N = 32
_DCT_C = None


def _dct_table():
    global _DCT_C
    if _DCT_C is None:
        n = _DCT_N
        c = [[0.0] * n for _ in range(n)]
        for k in range(n):
            s = math.sqrt(1.0 / n) if k else math.sqrt(1.0 / (2 * n))
            row = c[k]
            for i in range(n):
                row[i] = s * math.cos(math.pi * (2 * i + 1) * k / (2 * n))
        _DCT_C = c
    return _DCT_C


def phash(img):
    """DCT-based perceptual hash, 64-bit int (median threshold, DC excluded)."""
    g = _gray_small(img, (_DCT_N, _DCT_N), Image.Resampling.BILINEAR)
    px = list(g.getdata())
    n = _DCT_N
    rows = [px[r * n:(r + 1) * n] for r in range(n)]
    c = _dct_table()
    # 2D DCT-II: out = C * rows * C^T
    tmp = [[sum(c[k][i] * v for i, v in enumerate(row)) for k in range(n)]
           for row in rows]
    out = [[sum(c[k][i] * v for i, v in enumerate(col)) for k in range(n)]
           for col in zip(*tmp)]
    low = [out[y][x] for y in range(8) for x in range(8) if (x, y) != (0, 0)]
    s = sorted(low)
    med = s[len(s) // 2]
    val = 0
    for y in range(8):
        for x in range(8):
            if (x, y) == (0, 0):
                val <<= 1
            else:
                val = (val << 1) | (1 if out[y][x] > med else 0)
    return val


def hamming(a, b):
    return bin(a ^ b).count("1")


def hmeta(img):
    return {"a": ahash(img), "d": dhash(img), "p": phash(img)}


# ------------------------------------------------------------------ transforms

def _clamp_lut(offset):
    if not offset:
        return None
    return [min(255, max(0, v + offset)) for v in range(256)]


def t_crop_edges(img, rng, s):
    m = rng.randint(1, 2 + int(18 * s))
    w, h = img.size
    if w < 4 * m + 8 or h < 4 * m + 8:
        m = 1
    left = rng.randint(0, m)
    top = rng.randint(0, m)
    right = rng.randint(0, m)
    bot = rng.randint(0, m)
    if left + right >= w - 8 or top + bot >= h - 8:
        return img
    return img.crop((left, top, w - right, h - bot))


def t_micro_rotate(img, rng, s):
    ang = rng.choice((-1, 1)) * rng.uniform(0.15, 0.35 + 1.65 * s)
    fill = (0, 0, 0, 0) if img.mode == "RGBA" else (0 if img.mode in ("L", "LA") else None)
    out = img.rotate(ang, resample=Image.Resampling.BICUBIC, expand=False,
                     fillcolor=fill)
    # crop away the filled corners so no black triangles survive
    rad = math.radians(abs(ang))
    m = int(max(img.size) * math.tan(rad)) + 2
    w, h = out.size
    if w > 4 * m + 8 and h > 4 * m + 8:
        out = out.crop((m, m, w - m, h - m))
    return out


def t_micro_resize(img, rng, s):
    f = 1.0 + rng.uniform(-1, 1) * (0.005 + 0.055 * s)
    w, h = img.size
    nw = max(16, int(w * f))
    nh = max(16, int(h * f))
    return img.resize((nw, nh), Image.Resampling.LANCZOS)


def t_noise(img, rng, s):
    sigma = max(1, int(1 + 6 * s * rng.uniform(0.6, 1.0)))
    n = Image.effect_noise(img.size, sigma).convert("L")
    mode = img.mode
    if mode == "RGB":
        chans = [ImageChops.add(img.getchannel(c), n, 1, -128) for c in "RGB"]
        return Image.merge("RGB", chans)
    if mode == "RGBA":
        chans = [ImageChops.add(img.getchannel(c), n, 1, -128) for c in "RGB"]
        chans.append(img.getchannel("A"))
        return Image.merge("RGBA", chans)
    if mode == "L":
        return ImageChops.add(img, n, 1, -128)
    if mode == "LA":
        lum, alpha = img.split()
        return Image.merge("LA", (ImageChops.add(lum, n, 1, -128), alpha))
    return img


def _on_rgb(img):
    """Call as _on_rgb(img).result for an RGB-safe path; returns (rgb, alpha)."""
    if img.mode == "RGB":
        return img, None
    if img.mode == "RGBA":
        r, g, b, a = img.split()
        return Image.merge("RGB", (r, g, b)), a
    if img.mode == "L":
        return img.convert("RGB"), None
    return img, None


def _back_rgb(rgb, alpha):
    if alpha is None:
        return rgb
    r, g, b = rgb.split()
    return Image.merge("RGBA", (r, g, b, alpha))


def t_color_jitter(img, rng, s):
    body, alpha = _on_rgb(img)
    if body is img and alpha is None and img.mode not in ("RGB", "RGBA", "L"):
        return img
    br = 1.0 + rng.uniform(-1, 1) * (0.003 + 0.012 * s)
    co = 1.0 + rng.uniform(-1, 1) * (0.003 + 0.012 * s)
    out = ImageEnhance.Brightness(body).enhance(br)
    out = ImageEnhance.Contrast(out).enhance(co)
    for i in range(3):
        off = rng.randint(-1, 1) + (rng.choice((-1, 1)) if s > 0.5 and rng.random() < 0.5 else 0)
        lut = _clamp_lut(off)
        if lut:
            name = "RGB"[i]
            chans = [out.getchannel(x) for x in "RGB"]
            chans[i] = chans[i].point(lut)
            out = Image.merge("RGB", chans)
    return _back_rgb(out, alpha)


def t_gamma(img, rng, s):
    g = 1.0 + rng.uniform(-1, 1) * (0.004 + 0.03 * s)
    lut = [min(255, max(0, int(255 * ((v / 255.0) ** g) + 0.5))) for v in range(256)]
    if img.mode == "L":
        return img.point(lut)
    if img.mode == "LA":
        lum, alpha = img.split()
        return Image.merge("LA", (lum.point(lut), alpha))
    body, alpha = _on_rgb(img)
    if body.mode != "RGB":
        return img
    chans = [body.getchannel(c).point(lut) for c in "RGB"]
    return _back_rgb(Image.merge("RGB", chans), alpha)


def t_pixel_jitter(img, rng, s):
    px = img.load()
    w, h = img.size
    k = int(w * h * (0.00004 + 0.0004 * s)) + 4
    mono = img.mode in ("L", "1")
    for _ in range(k):
        x = rng.randrange(w)
        y = rng.randrange(h)
        if mono:
            v = px[x, y]
            px[x, y] = min(255, max(0, v + rng.choice((-2, -1, 1, 2))))
        elif img.mode == "RGB":
            c = rng.randrange(3)
            p = px[x, y]
            ch = list(p)
            ch[c] = min(255, max(0, ch[c] + rng.choice((-2, -1, 1, 2))))
            px[x, y] = tuple(ch)
    return img


TRANSFORMS = [
    ("crop_edges", t_crop_edges),
    ("micro_rotate", t_micro_rotate),
    ("micro_resize", t_micro_resize),
    ("color_jitter", t_color_jitter),
    ("gamma", t_gamma),
    ("noise", t_noise),
    ("pixel_jitter", t_pixel_jitter),
]
TRANSFORM_NAMES = [name for name, _ in TRANSFORMS]
TRANSFORM_BY_NAME = dict(TRANSFORMS)

# ------------------------------------------------------------ advanced layer
# Techniques targeting what the basic layer leaves behind (see README refs):
# disproportionate-scaling pHash attacks, JPEG quant-table signatures,
# single-generation compression history, sensor-noise residual masking,
# LSB/pixel-identity checks, resampling alignment, file-structure tells.

def t_aspect_stretch(img, rng, s):
    """Disproportionate scaling: stretch one axis 0.5-4%, crop back.
    Strongest black-box pHash attack in the CCS'21 study."""
    f = 1.0 + rng.choice((-1, 1)) * rng.uniform(0.005, 0.01 + 0.035 * s)
    w, h = img.size
    if rng.random() < 0.5:
        nw = max(16, int(w * f))
        out = img.resize((nw, h), Image.Resampling.LANCZOS)
        if nw != w:
            d = abs(nw - w)
            left = rng.randint(0, d) if nw > w else 0
            out = out.crop((left, 0, left + w, h)) if nw > w else out
    else:
        nh = max(16, int(h * f))
        out = img.resize((w, nh), Image.Resampling.LANCZOS)
        if nh != h:
            d = abs(nh - h)
            top = rng.randint(0, d) if nh > h else 0
            out = out.crop((0, top, w, top + h)) if nh > h else out
    return out


def t_freq_noise(img, rng, s):
    """Low-frequency (colored) noise: invisible on photos but moves the
    DCT/pHash low bands much more than white noise per unit of amplitude."""
    amp = 3 + 14 * s
    block = rng.choice((4, 8, 16))
    w, h = img.size
    sw, sh = max(4, w // block), max(4, h // block)
    small = Image.frombytes("L", (sw, sh), os.urandom(sw * sh))
    n = small.resize((w, h), Image.Resampling.BILINEAR)
    n = n.filter(ImageFilter.GaussianBlur(max(1, block // 2)))
    n = n.point([min(255, max(0, 128 + int((v - 128) * amp / 127)))
                 for v in range(256)])
    if img.mode == "RGB":
        chans = [ImageChops.add(img.getchannel(c), n, 1, -128) for c in "RGB"]
        return Image.merge("RGB", chans)
    if img.mode == "RGBA":
        chans = [ImageChops.add(img.getchannel(c), n, 1, -128) for c in "RGB"]
        chans.append(img.getchannel("A"))
        return Image.merge("RGBA", chans)
    if img.mode in ("L", "LA"):
        if img.mode == "LA":
            lum, alpha = img.split()
            return Image.merge("LA", (ImageChops.add(lum, n, 1, -128), alpha))
        return ImageChops.add(img, n, 1, -128)
    return img


def t_affine_shear(img, rng, s):
    """Sub-pixel affine shear/scale: defeats template alignment and adds
    resampling traces where the original had none."""
    a = 1.0 + rng.uniform(-1, 1) * (0.001 + 0.004 * s)
    d = 1.0 + rng.uniform(-1, 1) * (0.001 + 0.004 * s)
    e = rng.uniform(-1, 1) * (0.001 + 0.004 * s)
    f = rng.uniform(-1, 1) * (0.001 + 0.004 * s)
    w, h = img.size
    # keep content centered despite the shear
    tx = -e * h * 0.5 - (a - 1) * w * 0.5
    ty = -f * w * 0.5 - (d - 1) * h * 0.5
    fill = (0, 0, 0, 0) if img.mode == "RGBA" else None
    out = img.transform((w, h), Image.Transform.AFFINE, (a, e, tx, f, d, ty),
                        Image.Resampling.BICUBIC, fillcolor=fill)
    m = 2
    return out.crop((m, m, w - m, h - m))


def t_lsb_random(img, rng, s):
    """Overwrite every RGB least-significant bit plane with fresh random
    bits: kills pixel-identity hashes and camera LSB statistics."""
    w, h = img.size
    even = [v - (v & 1) for v in range(256)]
    bit = [v & 1 for v in range(256)]
    def plane():
        return Image.frombytes("L", (w, h), os.urandom(w * h)).point(bit)
    if img.mode in ("RGB", "RGBA"):
        chans = [ImageChops.add(img.getchannel(c).point(even), plane(), 1, 0)
                 for c in "RGB"]
        if img.mode == "RGBA":
            chans.append(img.getchannel("A"))
        return Image.merge(img.mode, chans)
    if img.mode in ("L", "LA"):
        lum = ImageChops.add(img.getchannel(0).point(even), plane(), 1, 0)
        if img.mode == "LA":
            return Image.merge("LA", (lum, img.getchannel("A")))
        return lum
    return img


def t_vignette(img, rng, s):
    """Random low-amplitude radial gain: nudges the radial power spectrum."""
    amp = 2 + 8 * s
    if amp < 1.5:
        return img
    g = Image.radial_gradient("L").resize(img.size)
    flip = rng.randrange(8)
    if flip & 1:
        g = ImageOps.mirror(g)
    if flip & 2:
        g = ImageOps.flip(g)
    lut = [255 - min(60, int(max(0.0, (v - 40)) / 215.0 * amp))
           for v in range(256)]
    m = g.point(lut)
    if img.mode == "RGB":
        chans = [ImageChops.multiply(img.getchannel(c), m) for c in "RGB"]
        return Image.merge("RGB", chans)
    if img.mode == "RGBA":
        chans = [ImageChops.multiply(img.getchannel(c), m) for c in "RGB"]
        chans.append(img.getchannel("A"))
        return Image.merge("RGBA", chans)
    if img.mode == "L":
        return ImageChops.multiply(img, m)
    return img


ADV_TRANSFORMS = [
    ("aspect_stretch", t_aspect_stretch),
    ("affine_shear", t_affine_shear),
    ("freq_noise", t_freq_noise),
    ("vignette", t_vignette),
    ("lsb_random", t_lsb_random),
]
ADV_TRANSFORM_NAMES = [name for name, _ in ADV_TRANSFORMS]
ADV_TRANSFORM_BY_NAME = dict(ADV_TRANSFORMS)

# file-level (save-time) advanced flags
ADV_FILE_NAMES = ["qtable_fuzz", "double_compress", "icc_srgb",
                  "file_fuzz", "deep_exif"]
ADV_ALL = ADV_TRANSFORM_NAMES + ADV_FILE_NAMES

_SRGB_ICC = None


def srgb_icc():
    global _SRGB_ICC
    if _SRGB_ICC is None:
        prof = ImageCms.createProfile("sRGB")
        _SRGB_ICC = ImageCms.ImageCmsProfile(prof).tobytes()
    return _SRGB_ICC


def fuzz_qtables(quant, rng):
    """Scale the source JPEG quantization tables coefficient-wise by random
    factors: breaks the 'quant table = camera model' signature while staying
    JPEG-plausible (Farid 2006 / Kornblum 2008 match tables to models)."""
    tables = []
    for idx in sorted(quant.keys()):
        if idx > 1:
            break
        t = quant[idx]
        if not isinstance(t, (list, tuple)) or len(t) != 64:
            return None
        fuzzed = [min(255, max(1, int(round(v * rng.uniform(0.90, 1.18)))))
                  for v in t]
        tables.append(fuzzed)
    return tables or None

PRESETS = {
    # label: (enabled transforms, strength, min pHash distance target)
    # light: new bytes for sure, imperceptible look; pHash may still be
    # near-identical (only exact-hash / very strict matching is beaten).
    # targets: duplicate detectors usually flag within 5-10 bits of 64
    "light":   (["crop_edges", "noise", "pixel_jitter"], 0.30, 0),
    "medium":  (["crop_edges", "micro_rotate", "noise", "color_jitter",
                 "pixel_jitter"], 0.55, 6),
    "strong":  (TRANSFORM_NAMES, 0.85, 10),
    "paranoid": (TRANSFORM_NAMES, 0.9, 12),
}

# advanced techniques auto-enabled per preset (empty = none)
PRESET_ADV = {
    "light": [],
    "medium": ["freq_noise"],
    "strong": ["aspect_stretch", "affine_shear", "freq_noise",
               "qtable_fuzz", "file_fuzz"],
    "paranoid": ADV_ALL,
}


# --------------------------------------------------------------------- saving

CAMPAIGN_EPOCH = 1735689600  # 2025-01-01, used to spread fake timestamps

def _fake_exif(rng, deep=False):
    make, model = rng.choice(CAMERAS)
    ex = Image.Exif()
    ex[0x010F] = make
    ex[0x110] = model
    when = time.strftime("%Y:%m:%d %H:%M:%S",
                         time.localtime(rng.randrange(CAMPAIGN_EPOCH, 1767225600)))
    ex[0x0132] = when           # DateTime
    ex[0x9003] = when           # DateTimeOriginal
    ex[0x0131] = rng.choice(["PicCloak", "1.0.0", "17.5.1", "Snapseed 3.0"])
    if not deep:
        return ex, None
    # deep fake: exposure triangle + lens + GPS, so the file reads like a
    # real camera JPEG instead of a suspiciously bare one. Rationals are
    # written as scalar (num, den) tuples (Pillow 13 breaks on lists);
    # GPS goes through XMP because Pillow 13's EXIF GPS sub-IFD writer is
    # broken (write_string/write_undefined dispatch bugs). exiftool and
    # photo apps read tiff:GPS* from XMP the same as EXIF GPS.
    ex[0x829A] = (1, rng.choice((60, 125, 250, 500, 1000)))     # ExposureTime
    ex[0x829D] = (rng.choice((16, 18, 20, 22, 25, 28, 35, 40)), 10)  # FNumber
    ex[0x8827] = rng.choice((100, 125, 160, 200, 320, 640, 1250))    # ISO
    ex[0xA434] = rng.choice(["24-70mm f/2.8", "26mm f/1.4", "50mm f/1.8",
                             "12-24mm f/4", "1x f/1.8"])             # LensModel
    ex[0x9208] = rng.choice((0, 1, 5, 7, 9, 13, 14, 16, 24, 25))     # Flash
    lat = (rng.randrange(25, 50), rng.randrange(60), rng.randrange(100))
    lon = (rng.randrange(70, 125), rng.randrange(60), rng.randrange(100))
    xmp = ('<x:xmpmeta xmlns:x="adobe:ns:meta/">'
           '<rdf:RDF xmlns:tiff="http://ns.adobe.com/tiff/1.0/">'
           '<rdf:Description tiff:GPSLatitude="%d:%02d:%02d.00N" '
           'tiff:GPSLongitude="%d:%02d:%02d.00W" tiff:Make="%s" '
           'tiff:Model="%s"/></rdf:RDF></x:xmpmeta>'
           % (lat + lon + (make, model))).encode()
    return ex, xmp


def _prepare(img, out_fmt, rng):
    img = ImageOps.exif_transpose(img)
    if img.mode in ("1", "I", "F"):
        img = img.convert("L")
    elif img.mode in ("P", "PA"):
        img = img.convert("RGBA" if "transparency" in img.info else "RGB")
    if out_fmt == "PNG":
        if img.mode not in ("RGB", "RGBA", "L", "LA"):
            img = img.convert("RGBA")
        return img
    # JPEG/WebP-without-alpha land on RGB; paste transparency on white
    if img.mode in ("RGBA", "LA", "PA"):
        bg = Image.new("RGB", img.size, (255, 255, 255))
        rgba = img.convert("RGBA")
        bg.paste(rgba, mask=rgba.getchannel("A"))
        return bg
    if img.mode != "RGB":
        img = img.convert("RGB")
    return img


def _save(img, dst, out_fmt, rng, opts):
    from PIL import PngImagePlugin
    adv = set(opts.get("adv", ()))
    params = {}
    exif_bytes = None
    if opts.get("metadata") == "fake" and out_fmt in ("JPEG", "TIFF", "PNG"):
        ex, xmp = _fake_exif(rng, deep="deep_exif" in adv)
        exif_bytes = ex.tobytes()
        if xmp and out_fmt in ("JPEG", "PNG", "WEBP"):
            params["xmp"] = xmp
    if "icc_srgb" in adv and out_fmt in ("JPEG", "PNG", "WEBP"):
        params["icc_profile"] = srgb_icc()
    if out_fmt == "JPEG":
        q = int(rng.uniform(80, 96))
        if "double_compress" in adv:
            q = int(rng.uniform(84, 96))
        params.update(quality=q, optimize=rng.random() < 0.5,
                      progressive=rng.random() < 0.5, exif=exif_bytes or b"")
        quant = opts.get("_src_quant")
        if "qtable_fuzz" in adv and quant:
            ft = fuzz_qtables(quant, rng)
            if ft:
                params["qtables"] = ft
                params.pop("quality")
        if "deep_exif" in adv:
            thumb = img.convert("RGB") if img.mode != "RGB" else img.copy()
            thumb.thumbnail((160, 100))
            params["thumbnail"] = thumb
        if "file_fuzz" in adv:
            params["comment"] = bytes(rng.randrange(32, 126)
                                      for _ in range(rng.randint(0, 40)))
            params["dpi"] = (round(rng.uniform(71.9, 96.3), 1),
                             round(rng.uniform(71.9, 96.3), 1))
    elif out_fmt == "PNG":
        params.update(compress_level=rng.randint(6, 9))
        if exif_bytes:
            params["exif"] = exif_bytes
        if "file_fuzz" in adv:
            info = PngImagePlugin.PngInfo()
            info.add_text("Software", rng.choice(
                ["PicCloak", "GIMP 2.10", "Snapseed", "photoshop.js"]))
            if rng.random() < 0.5:
                info.add_text("Comment", "%08x" % rng.randrange(1 << 32))
            params["pnginfo"] = info
            params["dpi"] = (rng.choice((72.0, 96.0, 144.0, 300.1)),
                             rng.choice((72.0, 96.0, 144.0, 300.1)))
    elif out_fmt == "WEBP":
        params.update(quality=int(rng.uniform(82, 96)),
                      method=rng.randint(0, 4), exif=exif_bytes or b"")
    img.save(dst, out_fmt, **params)
    if opts.get("pad_bytes"):
        with open(dst, "ab") as f:
            f.write(bytes(rng.randrange(256) for _ in range(rng.randint(37, 311))))


# -------------------------------------------------------------------- process

def resolve_format(src_fmt, want):
    if want and want != "keep":
        return want
    if src_fmt in ("JPEG", "PNG", "WEBP", "TIFF", "BMP"):
        return src_fmt
    return "PNG"


def out_ext(fmt):
    return {"JPEG": ".jpg", "PNG": ".png", "WEBP": ".webp",
            "TIFF": ".tif", "BMP": ".bmp"}[fmt]


def plan_dst(src, out_dir, opts):
    """Pick the final output path (correct extension for the resolved
    format, no collisions) inside out_dir."""
    with Image.open(src) as im:
        fmt_in = im.format or "PNG"
    fmt = resolve_format(fmt_in, opts.get("format", "keep"))
    os.makedirs(out_dir, exist_ok=True)
    stem = os.path.splitext(os.path.basename(src))[0]
    path = os.path.join(out_dir, stem + "_cloaked" + out_ext(fmt))
    n = 2
    while os.path.exists(path):
        path = os.path.join(out_dir, f"{stem}_cloaked{n}" + out_ext(fmt))
        n += 1
    return path


def process_one(src, dst, opts, seed=None):
    """Perturb one image. opts: dict(enabled=set, strength=0..1, format=keep|...,
    metadata=strip|keep|fake, pad_bytes=bool, times=bool, min_dist=int).
    Returns a report dict."""
    rng = random.Random(seed)
    src_h = file_hashes(src)
    adv = set(opts.get("adv", ()))
    with Image.open(src) as im:
        im.load()
        fmt_in = im.format or "PNG"
        base = hmeta(im)
        quant = getattr(im, "quantization", None)
        fmt = resolve_format(fmt_in, opts.get("format", "keep"))
        img = _prepare(im, fmt, rng).copy()
    if adv & set(ADV_FILE_NAMES):
        opts = dict(opts)
        opts["_src_quant"] = quant if fmt == "JPEG" else None

    enabled = [n for n in TRANSFORM_NAMES if n in opts.get("enabled", ())]
    strength = float(opts.get("strength", 0.5))
    min_dist = int(opts.get("min_dist", 0))

    def build(scale):
        cur = img
        amp = min(1.6, strength * scale)
        for name in enabled:
            cur = TRANSFORM_BY_NAME[name](cur, rng, amp)
        return cur

    work = build(1.0)
    dist = hamming(base["p"], phash(work))
    tries = 0
    while dist < min_dist and tries < 5:
        tries += 1
        work = build(1.0 + 0.7 * tries)
        d2 = hamming(base["p"], phash(work))
        if d2 >= dist:
            dist = d2
        if d2 >= min_dist:
            break
    work = work.copy()

    # advanced pixel layer (after basic transforms; lsb_random runs last
    # so the LSB planes that survive are the fresh random ones)
    for name in ADV_TRANSFORM_NAMES:
        if name in adv:
            work = ADV_TRANSFORM_BY_NAME[name](work, rng, strength)

    # deliberate compression history: encode once at a different quality so
    # the file shows double-compression DCT histograms, like a real camera
    # chain or messaging app that recompressed it
    if "double_compress" in adv and fmt in ("JPEG", "WEBP"):
        buf = BytesIO()
        q1 = rng.randint(52, 72)
        work.save(buf, "JPEG", quality=q1)
        buf.seek(0)
        with Image.open(buf) as twice:
            twice.load()
            work = _prepare(twice, fmt, rng).copy()

    os.makedirs(os.path.dirname(dst) or ".", exist_ok=True)
    _save(work, dst, fmt, rng, opts)
    if opts.get("times"):
        t = rng.randrange(CAMPAIGN_EPOCH, 1767225600)
        os.utime(dst, (t, t))

    with Image.open(dst) as out_im:
        new_h = hmeta(out_im)
    rep = {
        "src": src, "dst": dst,
        "in_bytes": os.path.getsize(src), "out_bytes": os.path.getsize(dst),
        "src_hashes": src_h, "dst_hashes": file_hashes(dst),
        "dist_a": hamming(base["a"], new_h["a"]),
        "dist_d": hamming(base["d"], new_h["d"]),
        "dist_p": hamming(base["p"], new_h["p"]),
        "tries": tries + 1, "format": fmt,
        "ok": None,
    }
    rep["ok"] = (rep["dist_p"] >= min(min_dist, 1)
                 and rep["dst_hashes"]["md5"] != src_h["md5"])
    return rep


def default_opts(preset="medium", overrides=None):
    if preset in PRESETS:
        names, strength, min_dist = PRESETS[preset]
        o = dict(enabled=set(names), strength=strength, min_dist=min_dist,
                 adv=set(PRESET_ADV.get(preset, ())))
    else:
        o = dict(enabled=set(TRANSFORM_NAMES), strength=0.55, min_dist=6,
                 adv=set())
    o.update(format="keep", metadata="strip", pad_bytes=False, times=True)
    if overrides:
        o.update(overrides)
    o["enabled"] = set(o["enabled"])
    o["adv"] = set(o["adv"])
    return o
