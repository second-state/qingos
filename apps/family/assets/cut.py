#!/usr/bin/env python3
"""从设计图（docs/research/family-display-design-2026-10-10/preview/）里切家庭时光屏的素材，放进这个目录。

单色图标（日历、两个人、箭头、叶子、列表）按「底色 + 图标色」把每个像素的透明度算回来，换颜色只换图标色。
彩色的（天气、药丸圆章、印章）照形状切，边缘羽化。照片和底图另见 photos()、backdrop()。

  python3 -I apps/family/assets/cut.py
要 numpy 和 Pillow。
"""
import os
import numpy as np
from PIL import Image, ImageFilter

HERE = os.path.dirname(os.path.abspath(__file__))
PREVIEW = os.path.join(HERE, "..", "..", "..", "docs", "research", "family-display-design-2026-10-10", "preview")


def load(name):
    return np.array(Image.open(os.path.join(PREVIEW, name)).convert("RGB")).astype(np.float32)


def border_plane(rgb):
    """一块的底色：拿四条边上的像素拟一个平面（底是渐变的按钮也行）。"""
    h, w, _ = rgb.shape
    ys, xs = np.mgrid[0:h, 0:w]
    edge = np.zeros((h, w), bool)
    edge[:2, :] = edge[-2:, :] = edge[:, :2] = edge[:, -2:] = True
    A = np.stack([xs[edge], ys[edge], np.ones(edge.sum())], 1)
    out = np.zeros_like(rgb)
    for c in range(3):
        coef, *_ = np.linalg.lstsq(A, rgb[..., c][edge], rcond=None)
        out[..., c] = coef[0] * xs + coef[1] * ys + coef[2]
    return out


def unmix(rgb, box, fg=None):
    """单色图标：每个像素 = 底色·(1−a) + 图标色·a，解出 a。图标色不给就取最深的那些像素。"""
    x0, y0, x1, y1 = box
    sub = rgb[y0:y1, x0:x1]
    bg = border_plane(sub)
    diff = np.sqrt(((sub - bg) ** 2).sum(-1))
    if fg is None:
        sel = diff > np.percentile(diff, 97)
        fg = np.median(sub[sel], 0)
    fg = np.array(fg, np.float32)
    d = fg - bg
    a = ((sub - bg) * d).sum(-1) / np.maximum((d * d).sum(-1), 1.0)
    a = np.clip(a, 0, 1)
    a[a < 0.04] = 0
    return a, fg


def save_mask(a, color, name):
    h, w = a.shape
    out = np.zeros((h, w, 4), np.uint8)
    out[..., :3] = np.array(color, np.uint8)
    out[..., 3] = (a * 255 + 0.5).astype(np.uint8)
    Image.fromarray(out, "RGBA").save(os.path.join(HERE, name), optimize=True)
    print(name, w, h)


def color_to_alpha(rgb, box, name):
    """彩色图标在纸上（天气）：把底色去掉，每个像素取最小的透明度，使它盖在底色上还原成原样。"""
    x0, y0, x1, y1 = box
    sub = rgb[y0:y1, x0:x1]
    bg = border_plane(sub)
    up = np.where(sub > bg, (sub - bg) / np.maximum(255 - bg, 1), (bg - sub) / np.maximum(bg, 1))
    a = np.clip(up.max(-1), 0, 1)
    a[a < 0.03] = 0
    col = np.clip(bg + (sub - bg) / np.maximum(a[..., None], 1e-3), 0, 255)
    out = np.dstack([col, a * 255]).astype(np.uint8)
    Image.fromarray(out, "RGBA").save(os.path.join(HERE, name), optimize=True)
    print(name, x1 - x0, y1 - y0)


def save_patch(rgb, box, name, feather=6, shape=None):
    """彩色的：切下来，边缘羽化成透明（shape 给圆：(cx, cy, r) 按圆切）。"""
    x0, y0, x1, y1 = box
    sub = rgb[y0:y1, x0:x1]
    h, w, _ = sub.shape
    ys, xs = np.mgrid[0:h, 0:w] + 0.5
    if shape:
        cx, cy, r = shape
        d = np.sqrt((xs - (cx - x0)) ** 2 + (ys - (cy - y0)) ** 2)
        a = np.clip(r - d + 0.5, 0, 1)
    else:
        e = np.minimum.reduce([xs, ys, w - xs, h - ys])
        a = np.clip(e / feather, 0, 1)
    out = np.dstack([sub, a * 255]).astype(np.uint8)
    Image.fromarray(out, "RGBA").save(os.path.join(HERE, name), optimize=True)
    print(name, w, h)


def icons():
    clock = load("clock-hub.png")
    a, fg = unmix(clock, (95, 848, 205, 952))
    save_mask(a, fg, "icon-calendar-green.png")
    save_mask(a, (255, 255, 255), "icon-calendar-white.png")
    a, fg = unmix(clock, (848, 856, 968, 950))
    save_mask(a, fg, "icon-people-brown.png")
    save_mask(a, (255, 255, 255), "icon-people-white.png")
    a, fg = unmix(clock, (664, 876, 702, 932))
    save_mask(a, fg, "icon-chevron-green.png")
    save_mask(a, (92, 58, 36), "icon-chevron-brown.png")
    save_mask(a, (255, 255, 255), "icon-chevron-white.png")
    a, fg = unmix(clock, (660, 512, 718, 580))
    # 叶子是渐变的绿，透明度按深浅算，颜色用原图的（叶脉自然淡掉）。
    x0, y0, x1, y1 = 660, 512, 718, 580
    sub = clock[y0:y1, x0:x1]
    bg = border_plane(sub)
    col = np.clip((sub - bg * (1 - a[..., None])) / np.maximum(a[..., None], 0.05), 0, 255)
    out = np.dstack([col, a * 255]).astype(np.uint8)
    Image.fromarray(out, "RGBA").save(os.path.join(HERE, "icon-leaf.png"), optimize=True)
    print("icon-leaf.png", x1 - x0, y1 - y0)
    color_to_alpha(clock, (44, 620, 218, 760), "icon-weather-cloudy.png")
    # 手写那句下面的一笔。
    a, fg = unmix(clock, (92, 82, 338, 106))
    save_mask(a, fg, "stroke-hand.png")
    save_patch(clock, (902, 605, 1026, 729), "icon-pill-disc.png", shape=(964, 667, 61))
    # 照片优先的药丸圆章是棕的：把橙色换成棕色，白药丸不动。
    disc = np.array(Image.open(os.path.join(HERE, "icon-pill-disc.png")).convert("RGBA")).astype(np.float32)
    orange, brown = np.array([230, 145, 108]), np.array([140, 110, 84])
    w = np.clip(1 - np.sqrt(((disc[..., :3] - orange) ** 2).sum(-1)) / 120, 0, 1)[..., None]
    disc[..., :3] = disc[..., :3] + (brown - orange) * w
    Image.fromarray(np.clip(disc, 0, 255).astype(np.uint8), "RGBA").save(os.path.join(HERE, "icon-pill-disc-brown.png"), optimize=True)
    a, fg = unmix(clock, (848, 856, 968, 950))
    save_mask(a, (146, 62, 44), "icon-people-red.png")
    # 夜里用的浅色：深底上看得清。
    a, fg = unmix(clock, (95, 848, 205, 952))
    save_mask(a, (174, 187, 156), "icon-calendar-sage.png")
    a, fg = unmix(clock, (664, 876, 702, 932))
    save_mask(a, (174, 187, 156), "icon-chevron-sage.png")
    save_mask(a, (214, 178, 150), "icon-chevron-tan.png")
    a, fg = unmix(clock, (848, 856, 968, 950))
    save_mask(a, (214, 178, 150), "icon-people-tan.png")
    a, fg = unmix(clock, (664, 876, 702, 932))
    save_mask(a, (146, 62, 44), "icon-chevron-red.png")


def box_blur(a, r):
    """沿两个方向各做三遍盒式模糊（近似高斯），a 是 (h, w) 或 (h, w, c)。"""
    if r < 1:
        return a
    out = a.astype(np.float64)
    for axis in (0, 1):
        for _ in range(3):
            c = np.cumsum(np.pad(out, [(r + 1, r) if i == axis else (0, 0) for i in range(out.ndim)], mode="edge"), axis=axis)
            hi = np.take(c, np.arange(2 * r + 1, c.shape[axis]), axis=axis)
            lo = np.take(c, np.arange(0, c.shape[axis] - 2 * r - 1), axis=axis)
            out = (hi - lo) / (2 * r + 1)
    return out


def fill_holes(rgb, hole):
    """把 hole 里的像素从四周补上：先小后大几轮「带权模糊」，每轮只补权重够的。照片上去掉叠的字、底图上去掉卡片用。"""
    out = rgb.copy()
    known = ~hole
    for r in (3, 8, 20, 50, 120, 300):
        w = box_blur(known.astype(np.float64), r)
        v = box_blur(out * known[..., None], r)
        est = v / np.maximum(w[..., None], 1e-6)
        take = (~known) & (w > 0.15)
        out[take] = est[take]
        known = known | take
    return out


def rect_mask(shape, rects, grow=6):
    m = np.zeros(shape[:2], bool)
    for x0, y0, x1, y1 in rects:
        m[max(0, y0 - grow):y1 + grow, max(0, x0 - grow):x1 + grow] = True
    return m


def photos():
    """测试照片：三张设计图里的照片，叠的字去掉。产品里照片是子女传的，这三张只当样板。"""
    clock = load("clock-hub.png")
    Image.fromarray(clock[118:532, 881:1466].astype(np.uint8)).save(os.path.join(HERE, "sample-couple.jpg"), quality=92)
    photo = load("family-photo.png")
    hole = rect_mask(photo.shape, [(78, 112, 352, 150), (78, 162, 352, 192), (58, 262, 492, 412), (78, 448, 452, 498), (78, 526, 364, 574), (78, 596, 298, 630), (70, 668, 494, 676), (64, 704, 136, 776), (152, 704, 346, 778), (52, 838, 416, 966), (434, 838, 810, 966)])
    Image.fromarray(fill_holes(photo, hole).astype(np.uint8)).save(os.path.join(HERE, "sample-family.jpg"), quality=92)
    lunar = load("lunar-calendar.png")
    sub = lunar[531:815, 962:1449]
    hole = rect_mask(sub.shape, [(1268 - 962, 712 - 531, 1442 - 962, 808 - 531)], grow=2)
    Image.fromarray(fill_holes(sub, hole).astype(np.uint8)).save(os.path.join(HERE, "sample-elders.jpg"), quality=92)


def backdrop():
    """农历优先的底图：设计图把字、印章、卡片、照片、按钮都去掉，留下桂花、山水和雾。"""
    lunar = load("lunar-calendar.png")
    hole = rect_mask(lunar.shape, [(52, 32, 722, 88), (58, 145, 566, 304), (600, 190, 616, 296), (640, 190, 900, 300), (58, 345, 114, 475), (152, 325, 706, 422), (158, 434, 346, 490), (374, 436, 392, 488), (420, 434, 516, 490), (554, 436, 568, 488), (594, 430, 860, 502), (1305, 58, 1452, 238), (0, 512, 1501, 1048)], grow=5)
    full = Image.fromarray(fill_holes(lunar, hole).astype(np.uint8))
    # 屏是 1280 × 800，比设计图扁：按宽缩，从上往下留 800（桂花在上面，底下只是纸）。
    full.resize((1280, round(1048 * 1280 / 1501)), Image.LANCZOS).crop((0, 0, 1280, 800)).save(os.path.join(HERE, "backdrop-lunar.jpg"), quality=90)
    color_to_alpha(lunar, (54, 340, 118, 480), "seal-jieqi.png")
    # 农历优先的日历图标是空框加一个点：从这张设计图的红按钮上抠，白的。
    a, fg = unmix(lunar, (190, 878, 270, 956), fg=(255, 255, 255))
    save_mask(a, (255, 255, 255), "icon-calendar-dot-white.png")


def weather():
    """天气图标：设计图只有「多云」那一张（云加太阳）。晴、雨、雪、雾用同一朵云、照原图颜色画的太阳拼。
    夜里的那套不透明（白天那套是半透明的白，深底上发灰）。"""
    from PIL import ImageDraw
    day = Image.open(os.path.join(HERE, "icon-weather-cloudy.png")).convert("RGBA")
    a = np.array(day).astype(np.float32)
    rgb, al = a[..., :3], a[..., 3] / 255
    paper = np.array([244, 241, 233], np.float32)
    on_paper = rgb * al[..., None] + paper * (1 - al[..., None])
    h, w = al.shape
    ys, xs = np.mgrid[0:h, 0:w]
    # 太阳和光晕：右上那块里偏黄的像素。
    sun = ((on_paper[..., 0] - on_paper[..., 2]) > 10) & (xs > w * 0.42) & (ys < h * 0.62)

    def save(arr, name):
        Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGBA").save(os.path.join(HERE, name), optimize=True)
        print(name)

    cloud = a.copy()
    cloud[sun, 3] = 0
    # 晴：照原图太阳的颜色画一个整的：圆盘从亮黄到橙，八道短光芒。
    big = 4
    img = Image.new("RGBA", (w * big, h * big))
    d = ImageDraw.Draw(img)
    cx, cy, r = w * big / 2, h * big / 2, h * big * 0.24
    for k in range(40, 0, -1):
        t = k / 40
        col = (int(250 - 6 * (1 - t)), int(200 - 30 * (1 - t)), int(90 - 30 * (1 - t)), 255)
        d.ellipse([cx - r * t, cy - r * t, cx + r * t, cy + r * t], fill=col)
    import math
    for k in range(8):
        ang = k * math.pi / 4
        x0, y0 = cx + math.cos(ang) * r * 1.35, cy + math.sin(ang) * r * 1.35
        x1, y1 = cx + math.cos(ang) * r * 1.75, cy + math.sin(ang) * r * 1.75
        d.line([(x0, y0), (x1, y1)], fill=(247, 196, 88, 255), width=int(r * 0.2))
    img = img.resize((w, h), Image.LANCZOS)
    save(np.array(img).astype(np.float32), "icon-weather-sunny.png")
    save(a, "icon-weather-cloudy.png")
    # 雨、雪、雾：云在上，底下几笔。
    for kind in ("rain", "snow", "fog"):
        ci = Image.fromarray(cloud.astype(np.uint8), "RGBA").resize((w, int(h * 0.82)), Image.LANCZOS)
        out = Image.new("RGBA", (w, h))
        out.alpha_composite(ci, (0, 0))
        d = ImageDraw.Draw(out)
        for i in range(3):
            x = w * (0.32 + 0.18 * i)
            y = h * 0.84
            if kind == "rain":
                d.line([(x + 6, y), (x - 2, y + 18)], fill=(108, 150, 205, 235), width=6)
            elif kind == "snow":
                d.ellipse([x - 6, y + 2, x + 6, y + 14], fill=(176, 198, 228, 235))
            else:
                d.rounded_rectangle([w * 0.18, h * (0.83 + 0.06 * i), w * 0.82, h * (0.83 + 0.06 * i) + 6], 3, fill=(185, 190, 200, 220))
        save(np.array(out).astype(np.float32), "icon-weather-%s.png" % kind)
    # 夜里：云的形状照白天的透明度（先模糊再取阈值，只留和云中心连着的一块，背景那层雾就没了），
    # 太阳、雨点这些不是白的照原样，颜色盖在纸上取，压暗一点。
    for kind in ("cloudy", "sunny", "rain", "snow", "fog"):
        src = np.array(Image.open(os.path.join(HERE, "icon-weather-%s.png" % kind)).convert("RGBA")).astype(np.float32)
        al = src[..., 3] / 255
        comp = src[..., :3] * al[..., None] + paper * (1 - al[..., None])
        m = box_blur(al, 2)
        body = np.clip((m - 0.15) / 0.05, 0, 1)
        keep = connected(body > 0.5, (int(body.shape[0] * 0.62), int(body.shape[1] * 0.4)))
        body = body * box_blur(keep.astype(np.float64), 1).clip(0, 1)
        colored = (np.abs(comp[..., 0] - comp[..., 2]) > 16) | (al > 0.6)
        na = np.maximum(body, np.where(colored, np.clip((al - 0.08) / 0.2, 0, 1), 0))
        if kind == "sunny":
            na = np.clip(al * 1.0, 0, 1)
        out = np.dstack([comp * 0.82, na * 255])
        save(out, "icon-weather-night-%s.png" % kind)


def connected(mask, seed):
    """mask 里和 seed 连着的那一块（四邻）。"""
    h, w = mask.shape
    out = np.zeros_like(mask)
    if not mask[seed]:
        return mask
    stack = [seed]
    while stack:
        y, x = stack.pop()
        if y < 0 or x < 0 or y >= h or x >= w or out[y, x] or not mask[y, x]:
            continue
        out[y, x] = True
        stack.extend([(y + 1, x), (y - 1, x), (y, x + 1), (y, x - 1)])
    return out


if __name__ == "__main__":
    icons()
    photos()
    backdrop()
    weather()
