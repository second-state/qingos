#!/usr/bin/env python3
"""在一张 PNG 里找一种颜色，打印这种颜色的那一块的中心：`x y 像素数`。没找到就退出 1。

  png-find.py <图.png> <RRGGBB|red> [最少多少个像素] [top|head]

颜色写 red：认偏红的像素，不管是哪个主题的红。top 只算最上面那一块（状态栏下面）；head 只算最上面八分之一（状态栏那一行）。

验收脚本用它在屏的截图里找该点哪里（image/weblogin-test.sh）。只认 8 位的 RGB、RGBA，不隔行。
"""
import struct, sys, zlib


def read(path):
    d = open(path, "rb").read()
    assert d[:8] == b"\x89PNG\r\n\x1a\n", "不是 PNG"
    i, idat = 8, b""
    while i < len(d):
        n, t = struct.unpack(">I4s", d[i:i + 8])
        if t == b"IHDR":
            w, h, depth, color, _, _, lace = struct.unpack(">IIBBBBB", d[i + 8:i + 21])
        elif t == b"IDAT":
            idat += d[i + 8:i + 8 + n]
        i += 12 + n
    assert depth == 8 and color in (2, 6) and lace == 0, "只认 8 位的 RGB、RGBA，不隔行"
    bpp = 3 if color == 2 else 4
    raw, stride = zlib.decompress(idat), w * bpp
    rows, prev = [], bytearray(stride)
    for y in range(h):
        f = raw[y * (stride + 1)]
        row = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for x in range(stride):
            a = row[x - bpp] if x >= bpp else 0
            b = prev[x]
            c = prev[x - bpp] if x >= bpp else 0
            if f == 1:
                row[x] = (row[x] + a) & 255
            elif f == 2:
                row[x] = (row[x] + b) & 255
            elif f == 3:
                row[x] = (row[x] + (a + b) // 2) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                row[x] = (row[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append(row)
        prev = row
    return w, h, bpp, rows


def main():
    w, h, bpp, rows = read(sys.argv[1])
    reddish = sys.argv[2] == "red"
    want = b"" if reddish else bytes.fromhex(sys.argv[2])
    least = int(sys.argv[3]) if len(sys.argv) > 3 else 50
    # top：只算最上面的那一块（从第一行有这种颜色的地方往下一段）。屏上有几块同色时用。
    top = len(sys.argv) > 4 and sys.argv[4] == "top"
    head = len(sys.argv) > 4 and sys.argv[4] == "head"
    n = sx = sy = 0
    first = None
    for y, row in enumerate(rows):
        if top and y < h // 8:
            continue  # 状态栏里也有红的（「开发者模式」），不算
        if top and first is not None and y > first + h // 12:
            break
        if head and y >= h // 8:
            break
        for x in range(w):
            p = row[x * bpp:x * bpp + 3]
            if (p[0] >= 180 and p[0] - p[1] >= 80 and p[0] - p[2] >= 80) if reddish else \
                    (abs(p[0] - want[0]) < 5 and abs(p[1] - want[1]) < 5 and abs(p[2] - want[2]) < 5):
                n, sx, sy = n + 1, sx + x, sy + y
                if first is None:
                    first = y
    if n < least:
        sys.exit(1)
    print(sx // n, sy // n, n)


main()
