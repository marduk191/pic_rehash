"""Stage 2: gradient-ascent (PGD) breaker for Apple NeuralHash.

Perturbs an image with an L-inf-bounded (imperceptible) delta so its 96-bit
NeuralHash flips as many bits as possible vs the original. Verified against the
real public MobileNetV3 model (converted ONNX->PyTorch, hash-matched).

Usage: python nnhash_break.py <input.jpg> <output.jpg> [--eps 0.1] [--steps 200]
"""
import os, sys, argparse
import numpy as np
import torch
import torch.nn.functional as F
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
MODEL = os.path.join(HERE, "nnhash_mobilenet3.pth")
SEED = os.path.join(HERE, "neuralhash_128x96_seed1.dat")
MODEL_SIZE = 360

def load_model():
    m = torch.load(MODEL, map_location="cpu", weights_only=False).eval()
    return m

def load_seed():
    raw = open(SEED, "rb").read()
    return torch.from_numpy(
        np.frombuffer(raw[128:128 + 96 * 128 * 4], dtype="<f4").reshape(96, 128).astype(np.float32))

def to_tensor(img: Image.Image) -> torch.Tensor:
    """Full-resolution (1,3,H,W) in [-1,1]."""
    a = np.array(img.convert("RGB"), dtype=np.float32)
    a = a / 255.0 * 2.0 - 1.0
    return torch.from_numpy(a).permute(2, 0, 1).unsqueeze(0)

def to_image(x: torch.Tensor) -> Image.Image:
    px = ((x[0].permute(1, 2, 0).clamp(-1, 1).numpy() + 1.0) / 2.0 * 255.0)
    return Image.fromarray(px.astype(np.uint8))

def feats_of(model, x_full, seed):
    """Resize full-res input to 360x360 (differentiable), run model, -> 96 values."""
    x360 = F.interpolate(x_full, size=(MODEL_SIZE, MODEL_SIZE),
                         mode="bilinear", align_corners=False)
    f = model(x360)
    if isinstance(f, (list, tuple)):
        f = f[0]
    f = f.reshape(-1)[:128]
    return seed @ f  # (96,)

def bits_to_hex(bits):
    v = 0
    for b in bits:
        v = (v << 1) | int(b)
    return format(v, "024x")

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("input")
    ap.add_argument("output", nargs="?", default="")
    ap.add_argument("--eps", type=float, default=0.1, help="L-inf bound in [-1,1] scale")
    ap.add_argument("--steps", type=int, default=200)
    ap.add_argument("--lr", type=float, default=0.05)
    ap.add_argument("--margin", type=float, default=0.5)
    ap.add_argument("--l2", type=float, default=0.01)
    ap.add_argument("--hash-only", action="store_true", help="print the hash and exit (no breaking)")
    args = ap.parse_args()

    torch.manual_seed(0)
    model = load_model()
    seed = load_seed()
    img = Image.open(args.input)
    x0 = to_tensor(img)  # (1,3,H,W) full res

    with torch.no_grad():
        vals0 = feats_of(model, x0, seed)
    orig_sign = torch.sign(vals0)
    orig_sign[orig_sign == 0] = 1.0
    orig_hex = bits_to_hex(vals0.numpy() > 0)

    if args.hash_only:
        print(orig_hex)
        return
    if not args.output:
        raise SystemExit("output is required unless --hash-only")

    # Adam + L-inf projection: minimize hinge (flip bits) + small L2 (stay small)
    delta = torch.zeros_like(x0, requires_grad=True)
    opt = torch.optim.Adam([delta], lr=args.lr)
    best_delta = delta.clone()
    best_flipped = -1
    for step in range(args.steps):
        opt.zero_grad()
        x = torch.clamp(x0 + delta, -1, 1)
        vals = feats_of(model, x, seed)
        hinge = torch.clamp(orig_sign * vals + args.margin, min=0.0).sum()
        loss = hinge + args.l2 * (delta ** 2).sum()
        loss.backward()
        opt.step()
        with torch.no_grad():
            delta.clamp_(-args.eps, args.eps)
            xc = torch.clamp(x0 + delta, -1, 1)
            vc = feats_of(model, xc, seed)
            flipped = int((torch.sign(vc) != orig_sign).sum().item())
        if flipped > best_flipped:
            best_flipped = flipped
            best_delta = delta.clone()
        if step % 20 == 0 or flipped == 96:
            linf = float(delta.abs().max().item())
            print(f"step {step:3d}  flipped {flipped:2d}/96  hinge {hinge.item():9.3f}  eps_used {linf:.4f}")
        if flipped == 96:
            break

    # use best delta
    with torch.no_grad():
        xc = torch.clamp(x0 + best_delta, -1, 1)
        vc = feats_of(model, xc, seed)
        new_hex = bits_to_hex(vc.numpy() > 0)
        flipped = int((torch.sign(vc) != orig_sign).sum().item())
        linf = float(best_delta.abs().max().item())
    # delta is already at original resolution (resize was inside feats_of)
    out_img = to_image(xc)
    os.makedirs(os.path.dirname(os.path.abspath(args.output)), exist_ok=True)
    out_img.save(args.output)
    print("-" * 50)
    print("orig hash :", orig_hex)
    print("new  hash :", new_hex)
    print("bits flipped:", flipped, "/ 96  (hamming dist)")
    print("L-inf perturbation:", round(linf * 127.5, 2), "levels in [0,255]")
    print("size     :", out_img.size, "(preserved)")
    print("saved     :", args.output)

if __name__ == "__main__":
    main()
