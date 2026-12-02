"""PicCloak - cloak images against hash / fingerprint matching.

Adds images, applies light random perturbations (crop/noise/color/rotate/
resize/pixel jitter + metadata & timestamp changes), writes copies whose
file hashes, perceptual hashes, metadata and timestamps no longer match
the originals. Engine: rehash_core.py; this file is UI + CLI.

CLI (end-to-end test without the GUI):
    python app.py --process FILE [FILE...] --out DIR --preset medium
"""

import os
import sys
import queue
import threading
import traceback
import datetime

import tkinter as tk
from tkinter import ttk, filedialog
from tkinter import font as tkfont

from PIL import Image, ImageTk, ImageDraw

import rehash_core as rc

APP = "PicCloak"
HERE = os.path.dirname(os.path.abspath(__file__))

BG, SURF, RAISED = "#0b1020", "#141a2e", "#1e2745"
HOVER, LINE, TEXT = "#19213b", "#252e4d", "#eef1f8"
MUTED, DIM = "#8f98b8", "#5d6688"
ACCENT, ACCENT_TXT = "#7c9cff", "#0b1020"
OKC, WARNC, ERRC = "#5ad48f", "#ffb45a", "#ff7a85"

MONO = ("Cascadia Mono", 8)


def F(size=13, bold=False):
    fam = "Segoe UI Variable Text" + (" Semibold" if bold else "")
    try:
        return tkfont.Font(family=fam, size=size)
    except tk.TclError:
        return tkfont.Font(size=size, weight="bold" if bold else "normal")


def rrect(cv, x1, y1, x2, y2, r, **kw):
    r = max(0, min(r, (x2 - x1) / 2, (y2 - y1) / 2))
    pts = (x1 + r, y1, x1 + r, y1, x2 - r, y1, x2 - r, y1, x2, y1, x2, y1,
           x2, y1 + r, x2, y1 + r, x2, y2 - r, x2, y2 - r, x2, y2, x2, y2,
           x2 - r, y2, x2 - r, y2, x1 + r, y2, x1 + r, y2, x1, y2, x1, y2,
           x1, y2 - r, x1, y2 - r, x1, y1 + r, x1, y1 + r, x1, y1)
    return cv.create_polygon(pts, smooth=True, **kw)


class Card(tk.Canvas):
    """Rounded dark panel. Child widgets are positioned in painter()."""

    def __init__(self, master, title, **kw):
        super().__init__(master, bg=BG, highlightthickness=0, bd=0, **kw)
        self.card_title = title
        self._last = (0, 0)
        self.bind("<Configure>", self._redraw)

    def painter(self, w, h):
        pass

    def _redraw(self, e=None):
        w, h = self.winfo_width(), self.winfo_height()
        if w < 40 or h < 30 or (w, h) == self._last:
            return
        self._last = (w, h)
        self.delete("all")
        rrect(self, 1, 1, w - 2, h - 2, 14, fill=SURF, outline=LINE, tags="bg")
        self.create_text(18, 21, text=self.card_title, font=F(14, True),
                         fill=TEXT, anchor="w", tags="bg")
        self.tag_lower("bg")
        self.painter(w, h)

    def refresh(self):
        self._last = (0, 0)
        self._redraw()


class Pill(tk.Canvas):
    """Pill button."""

    def __init__(self, master, text, cmd, accent=False, big=False, fg=None):
        self.cmd, self.enabled = cmd, True
        self.accent, self.big = accent, big
        self._f = F(13 if big else 11, True)
        w = self._f.measure(text) + (48 if big else 30)
        h = 40 if big else 30
        super().__init__(master, width=w, height=h, bg=master["bg"],
                         highlightthickness=0, bd=0)
        self.text = text
        self.fg = fg
        self._hover = False
        self.bind("<Enter>", self._on_enter)
        self.bind("<Leave>", self._on_leave)
        self.bind("<Button-1>", self._click)
        self._draw()

    def _on_enter(self, e):
        self._hover = True
        self._draw()

    def _on_leave(self, e):
        self._hover = False
        self._draw()

    def _draw(self):
        self.delete("all")
        w, h = int(self["width"]), int(self["height"])
        if not self.enabled:
            fill, tcol = RAISED, DIM
        elif self.accent:
            fill, tcol = (HOVER if False else ACCENT), ACCENT_TXT
        else:
            fill, tcol = (HOVER if self._hover else RAISED), (self.fg or TEXT)
        rrect(self, 1, 1, w - 2, h - 2, (h - 2) / 2, fill=fill, outline=LINE)
        self.create_text(w // 2, h // 2, text=self.text, font=self._f, fill=tcol)

    def _click(self, e):
        if self.enabled and self.cmd:
            self.cmd()

    def set_enabled(self, v):
        self.enabled = v
        self._draw()

    def set_text(self, t):
        self.text = t
        self["width"] = self._f.measure(t) + (48 if self.big else 30)
        self._draw()


class Toggle(tk.Canvas):
    """Pill checkbox."""

    def __init__(self, master, label, var, cmd=None):
        self.label, self.var, self.cmd = label, var, cmd
        self.enabled = True
        f = F(11)
        w = f.measure(label) + 52
        super().__init__(master, width=w, height=28, bg=master["bg"],
                         highlightthickness=0, bd=0)
        self._f = f
        self.bind("<Button-1>", self._tog)
        self._draw()

    def _tog(self, e):
        if not self.enabled:
            return
        self.var.set(not self.var.get())
        if self.cmd:
            self.cmd()
        self._draw()

    def set_enabled(self, v):
        self.enabled = v
        self._draw()

    def _draw(self):
        self.delete("all")
        w, h = int(self["width"]), int(self["height"])
        on = bool(self.var.get()) and self.enabled
        fill = HOVER if on else SURF
        rrect(self, 1, 1, w - 2, h - 2, (h - 2) / 2, fill=fill,
              outline=ACCENT if on else LINE)
        cx = 17
        rrect(self, cx - 6, h // 2 - 6, cx + 6, h // 2 + 6, 4,
              fill=ACCENT if on else DIM, outline="")
        tcol = TEXT if self.enabled else DIM
        if not on and self.enabled:
            tcol = MUTED
        self.create_text(cx + 16, h // 2, text=self.label, font=self._f,
                         fill=tcol, anchor="w")


class PresetPill(tk.Canvas):
    def __init__(self, master, label, key, app):
        self.label, self.key, self.app = label, key, app
        f = F(12, True)
        w = f.measure(label) + 30
        super().__init__(master, width=w, height=32, bg=SURF,
                         highlightthickness=0, bd=0)
        self._f = f
        self.bind("<Button-1>", lambda e: app.set_preset(key))
        self.sync()

    def sync(self):
        self.delete("all")
        w, h = int(self["width"]), int(self["height"])
        sel = self.app.preset == self.key
        rrect(self, 1, 1, w - 2, h - 2, (h - 2) / 2,
              fill=ACCENT if sel else SURF,
              outline=ACCENT if sel else LINE)
        self.create_text(w // 2, h // 2, text=self.label, font=self._f,
                         fill=ACCENT_TXT if sel else MUTED)


# ------------------------------------------------------------------- cards

class FileCard(Card):
    ROWH = 46

    def __init__(self, master, app):
        super().__init__(master, "Images")
        self.app = app
        self.bar = tk.Frame(self, bg=SURF)
        self.add_btn = Pill(self.bar, "+ Add images", app.add_files, accent=True)
        self.del_btn = Pill(self.bar, "Remove", app.remove_selected)
        self.add_btn.pack(side="left", padx=(0, 6))
        self.del_btn.pack(side="left")
        self.lw = tk.Canvas(self, bg=SURF, highlightthickness=0, bd=0)
        self.lw.bind("<MouseWheel>", self._wheel)
        self.bind("<MouseWheel>", self._wheel)
        self.lw.bind("<Configure>", lambda e: self._rows())
        self.hint = self.create_text(0, 0, text="")

    def _wheel(self, e):
        self.lw.yview_scroll(int(-e.delta / 120), "units")

    def painter(self, w, h):
        self.bar.place(x=w - 240, y=8)
        self.lw.place(x=10, y=48, width=w - 20, height=h - 58)
        self._rows()

    def _rows(self):
        c = self.lw
        c.delete("all")
        app = self.app
        if not app.files:
            c.create_text(c.winfo_width() // 2 if c.winfo_width() > 60 else 300,
                          34, text="No images yet - click Add images",
                          font=F(12), fill=DIM)
        for i, f in enumerate(app.files):
            y = i * self.ROWH
            name = os.path.basename(f["path"])
            try:
                kb = os.path.getsize(f["path"]) // 1024
            except OSError:
                kb = 0
            done = f["rep"] is not None
            tag = f"row{i}"
            sel = i == app.sel
            rrect(c, 4, y, max(300, c.winfo_width() - 12), y + self.ROWH - 6, 9,
                  fill=RAISED if sel else SURF,
                  outline=ACCENT if sel else "#1a2140", tags=tag)
            c.create_text(16, y + 13, text=name, font=F(12),
                          fill=TEXT if sel else MUTED, anchor="w", tags=tag)
            info = f"{kb} KB"
            if done:
                d = f["rep"]
                info += f"    cloaked: dp {d['dist_p']}  md5 {d['dst_hashes']['md5'][:8]}"
            c.create_text(16, y + 31, text=info, font=F(9),
                          fill=OKC if done else DIM, anchor="w", tags=tag)
            c.tag_bind(tag, "<Button-1>", lambda e, i=i: app.select(i))
        c.configure(scrollregion=(0, 0, 0, max(len(app.files) * self.ROWH, 10)))

    def refresh(self):
        self._rows()


class OptionCard(Card):
    FORMATS = {"format: keep": "keep", "format: JPEG": "JPEG",
               "format: PNG": "PNG", "format: WebP": "WEBP"}
    META = {"meta: strip": "strip", "meta: keep": "keep",
            "meta: fake camera": "fake"}
    PRESET_INFO = {"light": "imperceptible - beats exact hashes",
                   "medium": "near-invisible - beats pHash matching",
                   "strong": "slight grain - safe margin",
                   "custom": "your own mix below"}

    def __init__(self, master, app):
        super().__init__(master, "Settings")
        self.app = app
        self.checks = {}
        self.adv_checks = {}
        self.toggles = []
        self.pills = {}
        self._holder = tk.Frame(self, bg=SURF)
        self.strength_var = tk.DoubleVar(value=0.55)
        self.fmt_var = tk.StringVar(value=list(self.FORMATS)[0])
        self.meta_var = tk.StringVar(value=list(self.META)[0])
        self.times_var = tk.BooleanVar(value=True)
        self.pad_var = tk.BooleanVar(value=False)
        self.out_var = tk.StringVar(value="")
        self._fill()

    ADV_LABELS = {
        "aspect_stretch": "axis stretch 0.5-4% (top pHash attack)",
        "affine_shear": "sub-pixel shear, breaks resample grids",
        "freq_noise": "low-freq noise, masks sensor-noise residual",
        "vignette": "gentle corner darkening (visible at max)",
        "lsb_random": "randomize LSBs (PNG/WebP pixel identity)",
        "qtable_fuzz": "fuzz JPEG quant tables (camera signature)",
        "double_compress": "re-encode: real compression history",
        "deep_exif": "full camera EXIF + GPS + thumbnail (needs fake meta)",
        "icc_srgb": "attach standard sRGB ICC profile",
        "file_fuzz": "reorder/extend file chunks, comment bytes",
    }
    ADV_DEFAULT = {"vignette"}  # off by default (visible at high strength)

    def _fill(self):
        bar = tk.Frame(self._holder, bg=SURF)
        bar.pack(anchor="w")
        self.tab_lbls = {}
        for key, txt in (("basics", "basics"), ("advanced", "advanced +")):
            lbl = tk.Label(bar, text=txt, bg=SURF, fg=ACCENT, font=F(11, True),
                           cursor="hand2")
            lbl.pack(side="left", padx=(0, 14))
            lbl.bind("<Button-1>", lambda e, k=key: self._show_page(k))
            self.tab_lbls[key] = lbl
        self.page_basic = tk.Frame(self._holder, bg=SURF)
        self.page_adv = tk.Frame(self._holder, bg=SURF)
        self._fill_basics(self.page_basic)
        self._fill_advanced(self.page_adv)
        self._show_page("basics")
        self.sync_preset()

    def _show_page(self, key):
        self.page_adv.pack_forget()
        self.page_basic.pack_forget()
        (self.page_adv if key == "advanced" else self.page_basic).pack(
            fill="both", expand=True)
        for k, lbl in self.tab_lbls.items():
            lbl.configure(fg=ACCENT if k == key else MUTED,
                          font=F(11, k == key))

    def _fill_basics(self, h):
        self._toggles_widgets = []
        # arrange transform toggles in 2 rows
        cols = 4
        for i, name in enumerate(rc.TRANSFORM_NAMES):
            var = tk.BooleanVar(value=name in rc.PRESETS["medium"][0])
            self.checks[name] = var
            t = Toggle(h, name.replace("_", " "), var)
            t.grid(row=i // cols, column=i % cols, sticky="w",
                   padx=(0, 8), pady=2)
            self._toggles_widgets.append(t)
        self.transform_toggles = self._toggles_widgets

        r = 2
        row = tk.Frame(h, bg=SURF)
        row.grid(row=r, column=0, columnspan=cols, sticky="ew", pady=(8, 0))
        tk.Label(row, text="strength", bg=SURF, fg=MUTED, font=F(10)).pack(side="left")
        self.scale = ttk.Scale(row, from_=0.05, to=1.0,
                               variable=self.strength_var, length=200)
        self.scale.pack(side="left", padx=(8, 0))
        self.strength_lbl = tk.Label(row, text="", bg=SURF, fg=DIM, font=F(10))
        self.strength_lbl.pack(side="left", padx=6)
        self.scale.configure(command=lambda v: self.strength_lbl.configure(
            text=f"{float(v) * 100:.0f}%"))

        r += 1
        self.fmt_cb = ttk.Combobox(h, textvariable=self.fmt_var,
                                   values=list(self.FORMATS), state="readonly",
                                   style="Dark.TCombobox", width=15)
        self.fmt_cb.grid(row=r, column=0, columnspan=2, sticky="w",
                         padx=0, pady=(8, 0))
        self.meta_cb = ttk.Combobox(h, textvariable=self.meta_var,
                                    values=list(self.META), state="readonly",
                                    style="Dark.TCombobox", width=15)
        self.meta_cb.grid(row=r, column=2, columnspan=2, sticky="w",
                          padx=0, pady=(8, 0))
        r += 1
        t1 = Toggle(h, "random timestamps", self.times_var)
        t1.grid(row=r, column=0, columnspan=2, sticky="w", pady=(6, 0))
        t2 = Toggle(h, "byte padding", self.pad_var)
        t2.grid(row=r, column=2, columnspan=2, sticky="w", pady=(6, 0))
        r += 1
        of = tk.Frame(h, bg=SURF)
        of.grid(row=r, column=0, columnspan=cols, sticky="ew", pady=(10, 0))
        self.out_entry = tk.Entry(of, textvariable=self.out_var, bg=RAISED,
                                  fg=TEXT, insertbackground=TEXT, bd=0,
                                  relief="flat", highlightthickness=1,
                                  highlightbackground=LINE, font=F(11))
        self.out_entry.pack(side="left", fill="x", expand=True, ipady=4)
        tk.Button(of, text="...", command=self._browse, bg=RAISED, fg=TEXT,
                  bd=0, activebackground=HOVER, activeforeground=TEXT,
                  width=4).pack(side="left", padx=(6, 0))
        tk.Label(h, text="empty = writes to a 'cloaked' folder next to each image",
                 bg=SURF, fg=DIM, font=F(9)).grid(row=r + 1, column=0,
                                                  columnspan=cols, sticky="w",
                                                  pady=(3, 0))

    def _fill_advanced(self, h):
        cols = 2
        self._adv_toggles = []
        for i, name in enumerate(rc.ADV_ALL):
            var = tk.BooleanVar(value=name not in self.ADV_DEFAULT)
            self.adv_checks[name] = var
            row = tk.Frame(h, bg=SURF)
            row.grid(row=i // cols, column=i % cols, sticky="w",
                     padx=(0, 14), pady=2)
            t = Toggle(row, name.replace("_", " "), var)
            t.pack(anchor="w")
            tk.Label(row, text=self.ADV_LABELS.get(name, ""), bg=SURF,
                     fg=DIM, font=F(8)).pack(anchor="w")
            self._adv_toggles.append(t)
        n = (len(rc.ADV_ALL) + cols - 1) // cols
        tk.Label(h, text=("advanced layer: beats perceptual-hash matching, JPEG "
                          "quant-table signatures, noiseprint and pixel-identity "
                          "checks. Presets pick these for you; edit only in "
                          "Custom."),
                 bg=SURF, fg=DIM, font=F(9), wraplength=460,
                 justify="left").grid(row=n, column=0, columnspan=cols,
                                      sticky="w", pady=(8, 0))

    def painter(self, w, h):
        x = 120
        for key, label in (("light", "Light"), ("medium", "Medium"),
                           ("strong", "Strong"), ("custom", "Custom")):
            if key not in self.pills:
                self.pills[key] = PresetPill(self, label, key, self.app)
            p = self.pills[key]
            p.place(x=x, y=10)
            x += int(p["width"]) + 8
        x0 = x + 10
        f10 = F(10)
        info = self.PRESET_INFO[self.app.preset]
        while info and x0 + f10.measure(info) > w - 10:
            info = info[:-4]
        if info:
            self.info_txt = self.create_text(x0, 26, anchor="w", text=info,
                                             font=F(10), fill=DIM, tags="bg")
        else:
            self.info_txt = None
        self._holder.place(x=14, y=52, width=max(300, w - 28), height=h - 60)

    def _browse(self):
        d = filedialog.askdirectory(title="Output folder", parent=self.app.root)
        if d:
            self.out_var.set(os.path.normpath(d))

    def sync_preset(self):
        for p in self.pills.values():
            p.sync()
        custom = self.app.preset == "custom"
        names = rc.PRESETS.get(self.app.preset)
        if names:
            names, strength, _ = names
            self.strength_var.set(strength)
            for key, var in self.checks.items():
                var.set(key in names)
        adv_names = rc.PRESET_ADV.get(self.app.preset)
        if adv_names is not None:
            for key, var in self.adv_checks.items():
                var.set(key in adv_names)
        for t in self.transform_toggles + self._adv_toggles:
            t.set_enabled(custom)
        self.strength_lbl.configure(text=f"{self.strength_var.get() * 100:.0f}%")
        info = getattr(self, "info_txt", None)
        if info is not None:
            self.delete(info)
            self.info_txt = None
            self._last = (0, 0)
            self._redraw()


class PreviewCard(Card):
    def __init__(self, master, app):
        super().__init__(master, "Preview")
        self.app = app
        self.src_im = None    # PIL image of selected original
        self.out_im = None    # PIL image of cloaked output
        self._cache = {}

    def load_original(self):
        self.out_im = None
        self.src_im = None
        app = self.app
        if 0 <= app.sel < len(app.files):
            try:
                self.src_im = Image.open(app.files[app.sel]["path"])
                self.src_im.load()
            except Exception:
                self.src_im = None
        self.refresh()

    def show_cloaked(self, path):
        try:
            self.out_im = Image.open(path)
            self.out_im.load()
        except Exception:
            self.out_im = None
        self.refresh()

    def _fitted(self, key, im, pw, ph):
        ck = (key, pw, ph)
        tkimg = self._cache.get(ck)
        if tkimg is None:
            iw, ih = im.size
            s = min(pw / iw, ph / ih, 1.0)
            size = (max(1, int(iw * s)), max(1, int(ih * s)))
            tkimg = ImageTk.PhotoImage(im.convert("RGB").resize(size))
            self._cache = {k: v for k, v in self._cache.items() if k[0] == key}
            self._cache[ck] = tkimg
        return tkimg

    def painter(self, w, h):
        pw = max(80, (w - 48) // 2)
        ph = max(60, h - 92)
        for i, (label, im) in enumerate((("Original", self.src_im),
                                         ("Cloaked", self.out_im))):
            x = 16 + i * (pw + 16)
            y = 44
            rrect(self, x, y, x + pw, y + ph, 10, fill="#0d1226", outline=LINE,
                  tags="bg")
            self.create_text(x + pw // 2, y + 14, text=label, font=F(10, True),
                             fill=MUTED, tags="bg")
            if im is not None:
                tkimg = self._fitted(label, im, pw - 20, ph - 34)
                self.create_image(x + pw // 2, y + 26 + (ph - 34) // 2,
                                  image=tkimg, tags="bg")


class ReportCard(Card):
    COLS = (24, 8, 8)
    HEAD = ("%-*s %8s-%-8s %2s %2s %2s  %5s-%5s KB" %
            (COLS[0], "image", "md5old", "md5new", "da", "dd", "dp", "old", "new"))

    def __init__(self, master, app):
        super().__init__(master, "Report")
        self.lines = []

    def add_line(self, text, color=TEXT):
        self.lines.append((text, color))

    def painter(self, w, h):
        self.create_text(18, 46, text=self.HEAD, font=MONO, fill=DIM,
                         anchor="nw", tags="bg")
        y = 64
        for text, color in self.lines[-26:]:
            self.create_text(18, y, text=text, font=MONO, fill=color,
                             anchor="nw", tags="bg")
            y += 16
            if y > h - 14:
                break


# --------------------------------------------------------------------- app

class App:
    def __init__(self, root):
        self.root = root
        self.q = queue.Queue()
        self.files = []
        self.sel = -1
        self.busy = False
        self.preset = "medium"

        try:
            import ctypes
            ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID(
                "PicCloak.app")
        except Exception:
            pass

        root.title(APP)
        root.geometry("1180x760")
        root.minsize(1050, 680)
        root.configure(bg=BG)
        self._dark_title()
        self._icon()

        style = ttk.Style(root)
        style.theme_use("clam")
        style.configure("Dark.TCombobox", fieldbackground=RAISED,
                        background=RAISED, foreground=TEXT, arrowcolor=TEXT,
                        bordercolor=LINE, lightcolor=RAISED,
                        darkcolor=RAISED, padding=6)
        style.map("Dark.TCombobox",
                  fieldbackground=[("readonly", RAISED)],
                  foreground=[("readonly", TEXT)])
        style.configure("Dark.Horizontal.TScale", background=SURF,
                        troughcolor=RAISED, backgrounddark=SURF)
        root.option_add("*TCombobox*Listbox.background", RAISED)
        root.option_add("*TCombobox*Listbox.foreground", TEXT)
        root.option_add("*TCombobox*Listbox.selectBackground", ACCENT)
        root.option_add("*TCombobox*Listbox.selectForeground", ACCENT_TXT)

        self._build()
        root.bind("<Delete>", lambda e: self.remove_selected())
        root.bind("<Return>", lambda e: self.process_all())
        self.root.after(80, self._poll)
        root.protocol("WM_DELETE_WINDOW", self._quit)

    # chrome ----------------------------------------------------------------
    def _dark_title(self):
        try:
            import ctypes
            self.root.update_idletasks()
            hwnd = int(self.root.wm_frame(), 0)
            ctypes.windll.dwmapi.DwmSetWindowAttribute(
                hwnd, 20, ctypes.byref(ctypes.c_int(1)), 4)
        except Exception:
            pass

    def _icon(self):
        ico = os.path.join(HERE, "piccloak.ico")
        if not os.path.exists(ico):
            try:
                self._make_icon(ico)
            except OSError:
                return
        try:
            self.root.iconbitmap(ico)
            self.root.iconbitmap(default=ico)
        except tk.TclError:
            pass

    @staticmethod
    def _make_icon(path):
        S = 256
        img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
        d = ImageDraw.Draw(img)
        d.rounded_rectangle((8, 8, S - 8, S - 8), 56, fill=(20, 26, 46, 255),
                            outline=(124, 156, 255, 255), width=10)
        d.ellipse((64, 64, S - 64, S - 64), outline=(124, 156, 255, 255),
                  width=16)
        d.ellipse((104, 104, S - 104, S - 104), fill=(124, 156, 255, 255))
        d.line((44, S - 44, S - 44, 44), fill=(255, 122, 133, 255), width=20)
        img.save(path, sizes=[(16, 16), (24, 24), (32, 32), (48, 48),
                              (64, 64), (128, 128), (256, 256)])

    # layout ----------------------------------------------------------------
    def _build(self):
        r = self.root
        r.grid_rowconfigure(1, weight=1)
        r.grid_columnconfigure(0, weight=13)
        r.grid_columnconfigure(1, weight=10)

        hdr = tk.Frame(r, bg=BG)
        hdr.grid(row=0, column=0, columnspan=2, sticky="ew",
                 padx=16, pady=(12, 2))
        tk.Label(hdr, text=APP, bg=BG, fg=TEXT, font=F(21, True)).pack(side="left")
        try:
            stamp = datetime.date.fromtimestamp(
                os.path.getmtime(os.path.join(HERE, "app.py"))).isoformat()
        except OSError:
            stamp = "?"
        tk.Label(hdr, text="image hash & fingerprint cloak   -   build " + stamp,
                 bg=BG, fg=MUTED, font=F(11)).pack(side="left", padx=(14, 0),
                                                   pady=(7, 0))

        left = tk.Frame(r, bg=BG)
        left.grid(row=1, column=0, sticky="nsew", padx=(16, 8), pady=4)
        left.grid_rowconfigure(0, weight=2)
        left.grid_rowconfigure(1, weight=3)
        left.grid_columnconfigure(0, weight=1)
        self.file_card = FileCard(left, self)
        self.file_card.grid(row=0, column=0, sticky="nsew", pady=(0, 8))
        self.opt_card = OptionCard(left, self)
        self.opt_card.grid(row=1, column=0, sticky="nsew")

        right = tk.Frame(r, bg=BG)
        right.grid(row=1, column=1, sticky="nsew", padx=(8, 16), pady=4)
        right.grid_rowconfigure(0, weight=11)
        right.grid_rowconfigure(1, weight=9)
        right.grid_columnconfigure(0, weight=1)
        self.preview = PreviewCard(right, self)
        self.preview.grid(row=0, column=0, sticky="nsew", pady=(0, 8))
        self.report = ReportCard(right, self)
        self.report.grid(row=1, column=0, sticky="nsew")

        foot = tk.Frame(r, bg=BG)
        foot.grid(row=2, column=0, columnspan=2, sticky="ew",
                  padx=16, pady=(2, 10))
        self.status = tk.Label(foot, text="Add images to begin.  "
                               "Light = exact-hash evasion.  "
                               "Medium/Strong = also break perceptual hashes.",
                               bg=BG, fg=MUTED, font=F(11), anchor="w")
        self.status.pack(side="left")
        self.go_btn = Pill(foot, "Cloak all", self.process_all,
                           accent=True, big=True)
        self.go_btn.pack(side="right")

    # files -----------------------------------------------------------------
    def add_files(self, paths=None):
        if not paths:
            exts = ["*" + e for e in sorted(rc.IMAGE_EXTS)]
            paths = filedialog.askopenfilenames(
                title="Add images", parent=self.root,
                filetypes=[("Images", " ".join(exts)), ("All files", "*.*")])
            if not paths:
                return
        n = 0
        have = {f["path"] for f in self.files}
        for p in paths:
            p = os.path.abspath(p)
            if os.path.splitext(p)[1].lower() in rc.IMAGE_EXTS and p not in have:
                self.files.append({"path": p, "rep": None})
                have.add(p)
                n += 1
        if n:
            self.sel = len(self.files) - n
            self.preview.load_original()
        self.file_card.refresh()
        self.set_status(f"{n} added - {len(self.files)} total", MUTED)

    def remove_selected(self):
        if 0 <= self.sel < len(self.files):
            self.files.pop(self.sel)
            self.sel = min(self.sel, len(self.files) - 1)
            self.file_card.refresh()
            self.preview.load_original()

    def select(self, idx):
        self.sel = idx
        self.file_card.refresh()
        self.preview.load_original()

    def set_preset(self, key):
        self.preset = key
        self.opt_card.sync_preset()

    def set_status(self, text, color=MUTED):
        self.status.config(text=text, fg=color)

    # processing ------------------------------------------------------------
    def build_opts(self):
        p = self.preset
        oc = self.opt_card
        if p in rc.PRESETS:
            names, strength, min_dist = rc.PRESETS[p]
            adv = set(rc.PRESET_ADV.get(p, ()))
        else:
            names = [k for k, v in self.opt_card.checks.items() if v.get()]
            strength = self.opt_card.strength_var.get()
            min_dist = 6
            adv = {k for k, v in oc.adv_checks.items() if v.get()}
        return rc.default_opts("custom", {
            "enabled": set(names),
            "strength": strength,
            "min_dist": min_dist,
            "adv": adv,
            "format": oc.FORMATS[oc.fmt_var.get()],
            "metadata": oc.META[oc.meta_var.get()],
            "pad_bytes": oc.pad_var.get(),
            "times": oc.times_var.get(),
        })

    def process_all(self):
        if self.busy or not self.files:
            return
        try:
            opts = self.build_opts()
        except Exception as e:
            self.set_status(f"Settings error: {e}", ERRC)
            return
        out_dir = self.opt_card.out_var.get().strip() or None
        self.busy = True
        self.go_btn.set_enabled(False)
        self.set_status("Working...", WARNC)
        threading.Thread(target=self._worker,
                         args=(list(self.files), opts, out_dir),
                         daemon=True).start()

    def _worker(self, files, opts, out_dir):
        for f in files:
            src = f["path"]
            try:
                base = out_dir or os.path.join(os.path.dirname(src), "cloaked")
                dst = rc.plan_dst(src, base, opts)
                rep = rc.process_one(src, dst, opts)
                self.q.put(("file", src, rep))
            except Exception:
                self.q.put(("err", src, traceback.format_exc(limit=4)))
        self.q.put(("done",))

    def _poll(self):
        try:
            if not self.root.winfo_exists():
                return
        except tk.TclError:
            return
        try:
            while True:
                msg = self.q.get_nowait()
                if msg[0] == "file":
                    _, src, rep = msg
                    for f in self.files:
                        if f["path"] == src:
                            f["rep"] = rep
                            break
                    name = os.path.basename(src)
                    line = ("%-*s %8s-%-8s %2d %2d %2d  %5d-%5d KB" %
                            (self.report.COLS[0], name[:24],
                             rep["src_hashes"]["md5"][:8],
                             rep["dst_hashes"]["md5"][:8],
                             rep["dist_a"], rep["dist_d"], rep["dist_p"],
                             rep["in_bytes"] // 1024, rep["out_bytes"] // 1024)
                            + ("" if rep["ok"] else "  LOW DISTANCE"))
                    self.report.add_line(line, TEXT if rep["ok"] else WARNC)
                    self.file_card.refresh()
                    if self.sel >= 0 and self.files[self.sel]["path"] == src:
                        self.preview.show_cloaked(rep["dst"])
                    self.set_status(f"Cloaked {name}", OKC)
                elif msg[0] == "err":
                    _, src, tb = msg
                    self.report.add_line(f"{os.path.basename(src)[:28]:28} ERROR "
                                         f"{tb.splitlines()[-1][:50]}", ERRC)
                elif msg[0] == "done":
                    self.busy = False
                    self.go_btn.set_enabled(True)
                    self.set_status("Ready", MUTED)
        except queue.Empty:
            pass
        self.root.after(80, self._poll)

    def _quit(self):
        self.root.destroy()


# ---------------------------------------------------------------------- CLI

def cli(argv):
    import argparse
    p = argparse.ArgumentParser(prog=APP)
    p.add_argument("--process", nargs="+", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--preset", default="medium", choices=list(rc.PRESETS))
    a = p.parse_args(argv)
    opts = rc.default_opts(a.preset)
    ok = True
    for src in a.process:
        dst = rc.plan_dst(src, a.out, opts)
        rep = rc.process_one(src, dst, opts)
        print(f"{os.path.basename(src)} -> {os.path.basename(rep['dst'])}  "
              f"md5 {rep['src_hashes']['md5'][:8]}->{rep['dst_hashes']['md5'][:8]}  "
              f"da={rep['dist_a']} dd={rep['dist_d']} dp={rep['dist_p']}  "
              f"{rep['in_bytes']} -> {rep['out_bytes']} bytes  ok={rep['ok']}")
        ok = ok and bool(rep["ok"])
    print("ALL OK" if ok else "SOME FAILED")
    return 0 if ok else 1


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--process":
        sys.exit(cli(sys.argv[1:]))
    _single_instance()
    if sys.stderr is None:
        try:
            f = open(os.path.join(HERE, "app.log"), "w", buffering=1,
                     encoding="utf-8")
            sys.stdout, sys.stderr = f, f
        except OSError:
            pass
    root = tk.Tk()

    def hook(exc_type, exc, tb):
        traceback.print_exception(exc_type, exc, tb)
    root.report_callback_exception = hook
    App(root)
    root.mainloop()


def _single_instance():
    pidfile = os.path.join(HERE, "app.pid")
    import subprocess
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)  # no console flash
    try:
        if os.path.exists(pidfile):
            old = int(open(pidfile).read().strip())
            out = subprocess.run(
                ["tasklist", "/fi", f"PID eq {old}"],
                capture_output=True, text=True,
                creationflags=flags).stdout
            if "python" in out.lower():
                subprocess.run(["taskkill", "/PID", str(old), "/F"],
                               capture_output=True, creationflags=flags)
    except (ValueError, OSError):
        pass
    try:
        open(pidfile, "w").write(str(os.getpid()))
    except OSError:
        pass


if __name__ == "__main__":
    main()
