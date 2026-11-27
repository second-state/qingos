#!/usr/bin/env python3
"""给设计稿用的字体裁成常用字：GB2312 的六千多个汉字、ASCII、常用标点。数据盘小，原版一个十几 MB。

  python3 image/font-subset.py <原字体> <输出> [latin]     # latin：只留拉丁字母、数字和符号（数字字体）
要 fonttools（pyftsubset）。
"""
import subprocess, sys, tempfile, shutil, os

src, out = sys.argv[1], sys.argv[2]
latin = len(sys.argv) > 3 and sys.argv[3] == "latin"
chars = set(chr(c) for c in range(0x20, 0x7F))
chars |= set("°℃·•—–…‘’“”、。，；：？！（）《》〈〉【】「」『』｜～¥　")
if not latin:
    for hi in range(0xB0, 0xF8):
        for lo in range(0xA1, 0xFF):
            try:
                chars.add(bytes([hi, lo]).decode("gb2312"))
            except UnicodeDecodeError:
                pass
    for hi in range(0xA1, 0xAA):
        for lo in range(0xA1, 0xFF):
            try:
                chars.add(bytes([hi, lo]).decode("gb2312"))
            except UnicodeDecodeError:
                pass
# 有 pyftsubset 命令用它；只装了库（Ubuntu 的 python3-fonttools，出镜像的容器里）走 python3 -m；都没有用 uvx 临时拉。
tool = shutil.which("pyftsubset")
try:
    import fontTools  # noqa: F401
    has_lib = True
except ImportError:
    has_lib = False
cmd = [tool] if tool else [sys.executable, "-m", "fontTools.subset"] if has_lib else ["uvx", "--from", "fonttools", "pyftsubset"]
with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False, encoding="utf-8") as f:
    f.write("".join(sorted(chars)))
    txt = f.name
try:
    # --name-IDs=*：留下全部名字。pyftsubset 默认只留 0–6，丢了 16（字族名），
    # Inter-Medium 就成了另一个字族「Inter Medium」，要 500 粗的字找不到它（2026-11-27 上板）。
    subprocess.run(cmd + [src, f"--text-file={txt}", f"--output-file={out}", "--layout-features=*", "--name-IDs=*", "--no-hinting", "--desubroutinize"], check=True)
finally:
    os.remove(txt)
print(out, os.path.getsize(out) // 1024, "KB")
