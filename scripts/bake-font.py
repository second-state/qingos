#!/usr/bin/env python3
"""把一个整屏 app 用到的字烘成点阵数组（ADR 0030 第 18 条）。

字体是缝合像素字体 12px 等宽（Fusion Pixel Font，TakWolf，OFL-1.1）：
  https://github.com/TakWolf/fusion-pixel-font/releases
  下 fusion-pixel-font-12px-monospaced-bdf-v<版本>.zip。字体文件不进仓库，许可证在 scripts/fonts/fusion-pixel-font/。

  python3 scripts/bake-font.py <字体 .zip 或 .bdf> <app 目录>

扫 <app>/src 下的 .rs（不扫 font.rs）里字符串里的字，加上全部可打印的 ASCII，
写 <app>/src/font.rs：一个 `pub static FONT: qapp::full::Font`。改了画面上的字就重跑。
"""
import pathlib, re, sys, zipfile

if len(sys.argv) != 3:
    sys.exit(__doc__)
src, app = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])

if src.suffix == ".zip":
    with zipfile.ZipFile(src) as z:
        name = next(n for n in z.namelist() if n.endswith("zh_hans.bdf"))
        bdf = z.read(name).decode("utf-8")
        font_name = name
else:
    bdf = src.read_text(encoding="utf-8")
    font_name = src.name


def strings_in(code):
    """Rust 代码里字符串（"..."）里的字。跳过 // 和 /* */ 注释、字符（'x'）。"""
    out, i, n = [], 0, len(code)
    while i < n:
        c = code[i]
        if code.startswith("//", i):
            i = code.find("\n", i)
            i = n if i < 0 else i
        elif code.startswith("/*", i):
            i = code.find("*/", i)
            i = n if i < 0 else i + 2
        elif c == '"':
            j = i + 1
            while j < n and code[j] != '"':
                j += 2 if code[j] == "\\" else 1
            out.append(code[i + 1:j])
            i = j + 1
        elif c == "'" and re.match(r"'(\\.|[^\\'])'", code[i:i + 4]):
            i = code.find("'", i + 1) + 1
        else:
            i += 1
    return "".join(out)


want = {chr(c) for c in range(0x20, 0x7F)}
for f in sorted((app / "src").rglob("*.rs")):
    if f.name != "font.rs":
        want |= {ch for ch in strings_in(f.read_text(encoding="utf-8")) if ch >= " "}

# 读 BDF：FONTBOUNDINGBOX 定 12 行的框，基线在框底往上 descent 行。
m = re.search(r"^FONTBOUNDINGBOX (\d+) (\d+) (-?\d+) (-?\d+)", bdf, re.M)
box_h, descent = int(m.group(2)), -int(m.group(4))
if box_h != 12:
    sys.exit(f"要 12px 的字体，这个是 {box_h}px")
glyphs = {}
for chunk in bdf.split("STARTCHAR")[1:]:
    enc = int(re.search(r"^ENCODING (-?\d+)", chunk, re.M).group(1))
    if enc < 0 or chr(enc) not in want:
        continue
    dw = int(re.search(r"^DWIDTH (\d+)", chunk, re.M).group(1))
    w, h, xo, yo = map(int, re.search(r"^BBX (-?\d+) (-?\d+) (-?\d+) (-?\d+)", chunk, re.M).groups())
    bits = chunk.split("BITMAP")[1].split("ENDCHAR")[0].split()
    rows = [0] * 12
    top = box_h - descent - (yo + h)
    for r, hexrow in enumerate(bits):
        y = top + r
        if not 0 <= y < 12:
            continue
        v = int(hexrow, 16)
        nbits = len(hexrow) * 4
        for x in range(w):
            if v >> (nbits - 1 - x) & 1 and 0 <= xo + x < 16:
                rows[y] |= 0x8000 >> (xo + x)
    glyphs[chr(enc)] = (dw, rows)

missing = sorted(want - set(glyphs))
if missing:
    print("字体里没有：" + "".join(missing), file=sys.stderr)


def lit(ch):
    return {"'": "\\'", "\\": "\\\\"}.get(ch, ch)


lines = [
    "// 由 scripts/bake-font.py 生成，不要手改。改了画面上的字就重跑：",
    f"//   python3 scripts/bake-font.py <字体> {app.as_posix()}",
    f"// 字形来自缝合像素字体 12px 等宽（{font_name}），https://github.com/TakWolf/fusion-pixel-font",
    "// Copyright (c) 2022, TakWolf。SIL Open Font License 1.1，全文和它带的上游许可证在 scripts/fonts/fusion-pixel-font/。",
    "use qapp::full::{Font, Glyph};",
    "",
    "#[rustfmt::skip]",
    "pub static FONT: Font = Font { glyphs: &[",
]
for ch in sorted(glyphs):
    dw, rows = glyphs[ch]
    lines.append(f"    Glyph {{ ch: '{lit(ch)}', w: {dw}, rows: [{', '.join(f'0x{r:04x}' for r in rows)}] }},")
lines.append("] };")
out = app / "src" / "font.rs"
out.write_text("\n".join(lines) + "\n", encoding="utf-8")
print(f"{out}：{len(glyphs)} 个字")
