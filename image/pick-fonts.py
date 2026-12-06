#!/usr/bin/env python3
"""挑出镜像用到的字体：机型和产品的主题、预装 app 的版面用哪几款、多粗，只拷那几个文件。

  python3 -I image/pick-fonts.py <根文件系统> <字体目录> <放到哪>

读根文件系统里的 etc/qing.toml（[screen.theme]、[screen.layout] 的坐标文件）和 apps/*/layouts/*.toml。
选字的规矩照 qui（crates/qui/src/text.rs）：
- 主题 pixel = true：字全用点阵字，只带它。
- 黑体（默认）按粗细换成主题的正文（不到 600）或标题（600 起）字体；等宽换成数字字体。
- 拉丁字母和数字用 Inter，汉字用思源黑体。主题写了 latin = "same" 就都用思源黑体。别的角色缺的汉字也退到思源黑体，所以带同样粗的一款。
- 要的粗细没有文件时，照 CSS 的规矩找最近的（fontdb 也这样找）。
后来装的 app 要的字体镜像里没有，就退到黑体。
"""
import pathlib
import shutil
import sys
import tomllib

root, src, out = map(pathlib.Path, sys.argv[1:4])
WEIGHTS = {"Light": 300, "Regular": 400, "Medium": 500, "SemiBold": 600, "Bold": 700, "ExtraBold": 800, "Black": 900}
# 角色用哪一家的文件（文件名「-」前面那段）。
FAMILY = {"sans": "NotoSansSC", "display": "InterDisplay", "mono": "JetBrainsMono", "serif": "NotoSerifSC",
          "kai": "LXGWWenKai", "hand": "LongCang", "pixel": "FusionPixel12px"}

have = {}  # 家 -> {粗细: 文件}
for f in src.iterdir():
    if f.suffix in (".otf", ".ttf", ".ttc"):
        fam, _, rest = f.stem.partition("-")
        have.setdefault(fam, {})[WEIGHTS.get(rest, 400)] = f  # 点阵字叫 Mono-zhHans，只有一种粗细


def nearest(ws, w):
    """CSS 的找字重：400 到 500 先往上找到 500，再往下，再往上；细的先往下；粗的先往上。"""
    lo = sorted((x for x in ws if x < w), reverse=True)
    hi = sorted(x for x in ws if x > w)
    if w in ws:
        return w
    if 400 <= w <= 500:
        return ([x for x in hi if x <= 500] + lo + [x for x in hi if x > 500])[0]
    return (lo + hi)[0] if w < 400 else (hi + lo)[0]


picked = set()


def take(fam, w, why):
    if fam not in have:
        sys.exit(f"{why}要 {fam} 的字体，可 {src} 里没有：先跑 image/get-fonts.sh 看哪里出错（裁字要 fonttools）")
    picked.add(have[fam][nearest(have[fam], w)])


def need(role, w, why):
    take(FAMILY[role], w, why)
    if role == "sans":
        if theme.get("latin") != "same":  # latin = "same"：数字和字母用汉字那款自带的，不带 Inter
            take("Inter", w, why)
    elif role != "pixel":
        take("NotoSansSC", w, why)


cfg = tomllib.loads((root / "etc/qing.toml").read_text())
theme = cfg.get("screen", {}).get("theme", {})
text, title, number = (theme.get(k, d) for k, d in (("font_text", "sans"), ("font_title", "sans"), ("font_number", "display")))

if theme.get("pixel") is True:
    need("pixel", 400, "主题的像素画法")
else:
    # 系统界面：正文 400、500，标题 600、700，数字什么粗细都有。主题换了字重（weight_text、weight_title）再带那一档。
    for w in {400, 500, int(theme.get("weight_text", 400))}:
        need(text, w, "主题的正文")
    for w in {600, 700, int(theme.get("weight_title", 700)), int(theme.get("weight_big", 700))}:
        need(title, w, "主题的标题")
    for w in (400, 500, 600, 700):
        need(number, w, "主题的数字")

    def walk(node, why):
        if isinstance(node, dict):
            if "text" in node:
                font, w = node.get("font", "sans"), node.get("weight", 400)
                role = {"sans": title if w >= 600 else text, "mono": number}.get(font, font)
                need(role, w, why)
            for v in node.values():
                walk(v, why)
        elif isinstance(node, list):
            for v in node:
                walk(v, why)

    for lay in sorted(root.glob("apps/*/layouts/*.toml")):
        walk(tomllib.loads(lay.read_text()), f"版面 {lay.relative_to(root)} ")
    # 产品 qing.toml 的 [screen.layout] 写的坐标文件（image/build.sh 拷在 etc/ 下），夜里那份也算。
    coords = cfg.get("screen", {}).get("layout", {}).get("coords")
    if isinstance(coords, str):
        first = tomllib.loads((root / "etc" / coords).read_text())
        for f in [coords] + ([first["night"]] if isinstance(first.get("night"), str) else []):
            walk(tomllib.loads((root / "etc" / f).read_text()), f"版面 etc/{f} ")

shutil.rmtree(out, ignore_errors=True)
out.mkdir(parents=True)
for f in sorted(picked):
    shutil.copy2(f, out / f.name)
    print(f.name)
