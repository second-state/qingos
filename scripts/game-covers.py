#!/usr/bin/env python3
"""画游戏的封面：96×80 的像素画，放在 apps/<游戏>/assets/cover.png。

封面是专门画的，不是游戏截图：一张图说清这款游戏是什么、是什么气氛。
像素一个一个用代码画，颜色和精灵照游戏里的，不从网上拿图。

    python3 scripts/game-covers.py            # 画全部
    python3 scripts/game-covers.py ironcamp   # 只画一款
"""

import math
import sys
from pathlib import Path

from PIL import Image

W, H = 96, 80
ROOT = Path(__file__).resolve().parent.parent

# 4×4 的有序抖动表：两种颜色过渡时一格一格交错，像那个年代的画法。
BAYER = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]]


def hexc(s):
    s = s.lstrip("#")
    return tuple(int(s[i : i + 2], 16) for i in (0, 2, 4))


class Canvas:
    def __init__(self, bg="#000000"):
        self.px = [[hexc(bg)] * W for _ in range(H)]

    def set(self, x, y, c):
        if 0 <= x < W and 0 <= y < H and c is not None:
            self.px[y][x] = hexc(c) if isinstance(c, str) else c

    def rect(self, x, y, w, h, c):
        for yy in range(y, y + h):
            for xx in range(x, x + w):
                self.set(xx, yy, c)

    def gradient(self, y0, y1, colors):
        """y0 到 y1 一段竖着的渐变，几种颜色之间用抖动过渡。"""
        n = len(colors) - 1
        for y in range(y0, y1):
            t = (y - y0) / max(1, y1 - y0 - 1) * n
            i = min(int(t), n - 1)
            f = t - i
            for x in range(W):
                c = colors[i + 1] if f * 16 > BAYER[y % 4][x % 4] else colors[i]
                self.set(x, y, c)

    def blit(self, spr, x, y):
        for yy, row in enumerate(spr):
            for xx, c in enumerate(row):
                if c is not None:
                    self.set(x + xx, y + yy, c)

    def save(self, path):
        im = Image.new("RGB", (W, H))
        im.putdata([c for row in self.px for c in row])
        im.save(path)
        return im


def art(rows, keys):
    """字符画变成精灵：一格一个颜色，不在 keys 里的字符是透明。"""
    return [[keys.get(ch) for ch in r] for r in rows]


def rotate(spr):
    """顺时针转 90 度。"""
    h, w = len(spr), len(spr[0])
    return [[spr[h - 1 - x][y] for x in range(h)] for y in range(w)]


def flip(spr):
    return [list(reversed(r)) for r in spr]


def scale(spr, k):
    return [[c for c in r for _ in range(k)] for r in spr for _ in range(k)]


def side_tank(body, hi, lo, accent, gun="#70707a", gun_hi="#b0b0b8"):
    """侧面看的坦克，朝右，44×22：履带、负重轮、车身、炮塔、炮管，外面一圈黑边。"""
    w, h = 46, 24
    s = [[None] * w for _ in range(h)]

    def put(x, y, col):
        if 0 <= x < w and 0 <= y < h:
            s[y][x] = col

    # 炮管：从炮塔伸到右边，头上一节粗的。
    for x in range(26, 44):
        put(x, 6, gun_hi)
        put(x, 7, gun)
        put(x, 8, "#45454c")
    for y in range(5, 10):
        put(43, y, gun)
        put(42, y, gun_hi if y < 7 else gun)
    # 炮塔：上面圆角，左上亮，右下暗。
    for y in range(3, 11):
        for x in range(10, 28):
            if (y == 3 and (x < 13 or x > 24)) or (y == 4 and (x < 11 or x > 26)):
                continue
            col = body
            if y <= 4 or x <= 11:
                col = hi
            if y >= 9 or x >= 26:
                col = lo
            put(x, y, col)
    for x in range(14, 19):
        put(x, 2, "#45454c")  # 舱盖
    put(21, 6, "#08080c")
    put(22, 6, "#08080c")  # 观察窗
    # 车身：前后斜着。
    for y in range(11, 17):
        for x in range(2 + (16 - y) // 2, 42 - (y - 11)):
            col = body
            if y == 11:
                col = hi
            if y == 16:
                col = lo
            if y == 14:
                col = accent
            put(x, y, col)
    # 履带和轮子。
    for y in range(16, 23):
        for x in range(3, 41):
            if (y in (16, 22)) and (x < 5 or x > 38):
                continue
            put(x, y, "#2c2c30" if y not in (16,) else "#707074")
    for x in range(4, 40, 2):
        put(x, 22, "#707074")
    for cx in (8, 15, 22, 29, 35):
        for yy in range(-2, 3):
            for xx in range(-2, 3):
                if xx * xx + yy * yy <= 5:
                    put(cx + xx, 19 + yy, "#5a5a62")
        put(cx, 19, "#b0b0b8")
    # 外面一圈黑边。
    edge = [[None] * w for _ in range(h)]
    for y in range(h):
        for x in range(w):
            if s[y][x] is None and any(0 <= x + dx < w and 0 <= y + dy < h and s[y + dy][x + dx] is not None for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1))):
                edge[y][x] = "#08080c"
    return [[s[y][x] if s[y][x] is not None else edge[y][x] for x in range(w)] for y in range(h)]


# ---------------------------------------------------------------- 铁壳守营

TANK_PLAYER = [
    ".......gg.......",
    ".......gg.......",
    "tt.....gg.....tt",
    "TTbbbbbggbbbbbTT",
    "tthhhbbggbbdddtt",
    "TThbbckkkkcbbdTT",
    "tthbckhhhhkcbdtt",
    "TThbkhhhhhdkbdTT",
    "tthbkhhhhhdkbdtt",
    "TThbkhhhhddkbdTT",
    "tthbckddddkcbdtt",
    "TThbbckkkkcbbdTT",
    "tthbbbbbbbbbbdtt",
    "TTddddddddddddTT",
    "tt............tt",
    "TT............TT",
]
TANK_ENEMY = [
    ".......gg.......",
    ".......gg.......",
    "tttt...gg...tttt",
    "TTTTbbbggbbbTTTT",
    "ttttbhhggddbtttt",
    "TTTTkkkkkkkkTTTT",
    "ttttbhckkcdbtttt",
    "TTTTbhkhhkdbTTTT",
    "ttttbhkhhkdbtttt",
    "TTTTbhckkcdbTTTT",
    "ttttkkkkkkkktttt",
    "TTTTbhhhhddbTTTT",
    "ttttbddddddbtttt",
    "TTTTbbbbbbbbTTTT",
    "tttt........tttt",
    "TTTT........TTTT",
]
BOOM = [
    "...y........y...",
    ".y...yyyyyy...y.",
    "....yoooooooy...",
    "..yyoffffffooyy.",
    ".yooffwwwwffffoy",
    ".yoffwwwwwwwffoy",
    "yoofwwwwwwwwwfooy",
    "yofwwwwwwwwwwwfoy",
    "yofwwwwwwwwwwwfoy",
    "yoofwwwwwwwwwfooy",
    ".yoffwwwwwwwffoy",
    ".yooffwwwwffffoy",
    "..yyoffffffooyy.",
    "....yoooooooy...",
    ".y...yyyyyy...y.",
    "...y........y...",
]
TENT = [
    "......cc......",
    ".....cccC.....",
    "....ccccCc....",
    "...cccc.cCc...",
    "..cccc...cCc..",
    "..ccc.kkk.cCc.",
    ".ccc..kkk..cCc",
    "cccccckkkcccCC",
]


def ironcamp():
    c = Canvas()
    # 黄昏的天：上面深紫，往下到地平线变成橙、金。
    c.gradient(0, 46, ["#1c1030", "#3a1a4c", "#7a2c5c", "#c44c4c", "#f08c3c", "#ffc860"])
    # 太阳：半个，横着切几道（那个年代的海报画法）。
    for y in range(28, 46):
        for x in range(54, 90):
            d = math.hypot(x - 72, y - 46)
            if d <= 15 and not (y > 36 and (y - 36) % 3 == 0):
                c.set(x, y, "#ffe08a" if d < 12 else "#ffb860")
    # 远山两层。
    for x in range(W):
        h1 = 40 + int(3 * math.sin(x / 7.0) + 2 * math.sin(x / 3.1 + 1))
        for y in range(h1, 50):
            c.set(x, y, "#5a2a50")
        h2 = 44 + int(2 * math.sin(x / 5.0 + 2) + math.sin(x / 2.3))
        for y in range(h2, 50):
            c.set(x, y, "#3a1c3c")
    # 地面。
    c.gradient(50, 80, ["#3a2c22", "#2a2018", "#1a140f"])
    # 营地：帐篷、旗杆、风里的红旗（在墙后面，左边）。
    tent = art(TENT, {"c": "#e8d49c", "C": "#a88c58", "k": "#141010"})
    c.blit(tent, 2, 42)
    for y in range(12, 43):
        c.set(9, y, "#2a1a14")
    c.set(9, 11, "#ffd840")
    for x in range(14):
        wave = int(round(1.6 * math.sin(x / 2.2)))
        for y in range(10):
            yy = 13 + y + wave
            col = "#d83030" if y not in (0, 9) else "#801818"
            if y == 2 and 2 < x < 11:
                col = "#ff7868"
            c.set(10 + x, yy, col)
    # 矮砖墙横在营地前面，中间被炸开一个口子。
    brick = art(
        ["hbbmhbbb", "bbbmbbbb", "bddmbddd", "mmmmmmmm", "bbhbbbmh", "bbbbbbmb", "dddbddmd", "mmmmmmmm"],
        {"b": "#a84c24", "h": "#d88048", "d": "#5c2c18", "m": "#5c2c18"},
    )
    gap = set()
    for y in range(50, 66):
        for x in range(54, 74):
            edge = 2.5 * math.sin(y * 1.7) + 1.5 * math.sin(y * 0.9 + 1)
            if 57 + edge < x < 71 - edge and y > 50 + abs(x - 64) // 3:
                gap.add((x, y))
    for by in range(50, 66, 8):
        for bx in range(0, W, 8):
            for yy in range(8):
                for xx in range(8):
                    x, y = bx + xx, by + yy
                    if y < 64 and (x, y) not in gap:
                        c.set(x, y, brick[yy][xx])
    for x in range(W):
        if (x, 50) not in gap:
            c.set(x, 50, "#e8a070")
        c.set(x, 64, "#100c08")
    # 碎砖块。
    for x, y in [(52, 67), (56, 70), (62, 66), (70, 69), (75, 66), (48, 74), (66, 75)]:
        c.rect(x, y, 2, 2, "#a84c24")
        c.set(x, y, "#d88048")
    # 敌车从口子里冲进来，朝左，正被打中炸开。
    enemy = flip(side_tank("#8c5cc8", "#c49cf0", "#50307c", "#ffd840"))
    c.blit(enemy, 58, 50)
    # 我方坦克在前面，朝右开火。
    me = side_tank("#5c9c3c", "#a4d468", "#34602e", "#f09028")
    c.blit(me, 2, 54)
    # 炮口的火光。
    for dx, dy, col in [(0, 0, "#ffffff"), (1, 0, "#ffffff"), (2, 0, "#ffe060"), (3, 0, "#ff9028"), (1, -1, "#ffe060"), (1, 1, "#ffe060"), (2, -2, "#ff9028"), (2, 2, "#ff9028"), (0, -1, "#ffffff"), (0, 1, "#ffffff")]:
        c.set(47 + dx, 61 + dy, col)
    # 炮弹拖着光飞过去。
    for x in range(51, 66):
        t = (x - 51) / 15
        col = "#ff9028" if t < 0.4 else ("#ffe060" if t < 0.85 else "#ffffff")
        c.set(x, 61 - (x - 51) // 6, col)
    boom = art(BOOM, {"w": "#ffffff", "y": "#ffd840", "o": "#f09028", "f": "#ff6c20"})
    c.blit(boom, 64, 48)
    # 烟：灰色的团往上飘。
    for x, y, r in [(78, 42, 4), (83, 35, 3), (76, 33, 2), (88, 30, 2)]:
        for yy in range(-r, r + 1):
            for xx in range(-r, r + 1):
                if xx * xx + yy * yy <= r * r:
                    c.set(x + xx, y + yy, "#9a8a94" if yy < 0 else "#6a5c6c")
    return c


COVERS = {"ironcamp": ironcamp}


def main():
    names = sys.argv[1:] or list(COVERS)
    for n in names:
        out = ROOT / "apps" / n / "assets" / "cover.png"
        COVERS[n]().save(out)
        print(f"{out.relative_to(ROOT)}：{W}×{H}")


if __name__ == "__main__":
    main()
