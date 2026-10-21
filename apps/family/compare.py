#!/usr/bin/env python3
"""家庭时光屏照设计图做的屏，和设计图一个元素一个元素比。

  QING_SHOTS=目录 cargo test -p qscreen family_design      # 先出图：目录/design-*.png
  python3 -I apps/family/compare.py 目录 clock-hub          # 出 目录/compare-clock-hub.png，打每个元素差多少

比的办法：设计图（1501 × 1048）和屏（1280 × 800）比例不一样，元素的位置挪过；所以按 layouts/<名字>.compare.toml
里写的「设计图上这一块 ↔ 屏上那一块」，把设计图那块缩到屏上那块的大小，并排放，算平均色差（0–255）。
"""
import os, sys, tomllib
import numpy as np
from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
PREVIEW = os.path.join(HERE, "..", "..", "docs", "research", "family-display-design-2026-10-10", "preview")
shots, name = sys.argv[1], sys.argv[2]
night = len(sys.argv) > 3 and sys.argv[3] == "night"
spec = tomllib.load(open(os.path.join(HERE, "layouts", name + ".compare.toml"), "rb"))
design = Image.open(os.path.join(PREVIEW, name + ".png")).convert("RGB")
ours = Image.open(os.path.join(shots, "design-%s%s.png" % (name, "-night" if night else ""))).convert("RGB")

def ink_box(img):
    """块里「不是底色」的像素的外框：底色取四边的中位数。"""
    a = np.asarray(img, np.float32)
    edge = np.concatenate([a[0], a[-1], a[:, 0], a[:, -1]])
    bg = np.median(edge, 0)
    m = np.sqrt(((a - bg) ** 2).sum(-1)) > 60
    ys, xs = np.nonzero(m)
    if len(xs) < 20:
        return None
    return (int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1)


rows = []
total = []
for el in spec["el"]:
    dx, dy, dw, dh = el["design"]
    ox, oy, ow, oh = el["ours"]
    d = design.crop((dx, dy, dx + dw, dy + dh)).resize((ow, oh), Image.LANCZOS)
    o = ours.crop((ox, oy, ox + ow, oy + oh))
    diff = np.abs(np.asarray(d, np.float32) - np.asarray(o, np.float32)).mean()
    total.append(diff)
    rows.append((el["name"], d, o, diff))
    bd, bo = ink_box(d), ink_box(o)
    hint = ""
    if bd and bo:
        # 屏上的块和设计那块一样大：外框差多少就是该挪多少、该缩多少。
        k = (bd[3] - bd[1]) / max(bo[3] - bo[1], 1)
        hint = "  外框 设计%s 屏%s → 挪 x%+d y%+d，高按 %.3f 倍" % (bd, bo, bd[0] - bo[0], bd[1] - bo[1], k)
    print("%-14s 差 %5.1f%s" % (el["name"], diff, hint))
print("平均差 %.1f" % (sum(total) / len(total)))

# 图：左边设计图缩到屏宽、右边屏；下面每个元素一行：设计 | 屏 | 差（放大）。
k = 1280 / design.width
top = Image.new("RGB", (2570, max(int(design.height * k), 800)), (40, 40, 40))
top.paste(design.resize((1280, int(design.height * k)), Image.LANCZOS), (0, 0))
top.paste(ours, (1290, 0))
pad = 10
H = sum(max(r[1].height, 40) + pad for r in rows)
W = max(r[1].width for r in rows) * 3 + 40 + 200
sheet = Image.new("RGB", (max(W, top.width), top.height + H + 20), (40, 40, 40))
sheet.paste(top, (0, 0))
y = top.height + 20
draw = ImageDraw.Draw(sheet)
try:
    font = ImageFont.truetype(os.path.join(HERE, "..", "..", "image", "out", "fonts", "NotoSansSC-Regular.otf"), 22)
except Exception:
    font = None
for n, d, o, diff in rows:
    draw.text((8, y + 4), "%s %.1f" % (n, diff), fill=(255, 220, 120), font=font)
    x = 200
    sheet.paste(d, (x, y))
    sheet.paste(o, (x + d.width + 20, y))
    dd = np.clip(np.abs(np.asarray(d, np.float32) - np.asarray(o, np.float32)).mean(-1) * 3, 0, 255).astype(np.uint8)
    sheet.paste(Image.fromarray(dd).convert("RGB"), (x + 2 * d.width + 40, y))
    y += max(d.height, 40) + pad
out = os.path.join(shots, "compare-%s%s.png" % (name, "-night" if night else ""))
sheet.save(out)
print(out)
