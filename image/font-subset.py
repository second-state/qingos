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
tool = shutil.which("pyftsubset")
cmd = [tool] if tool else ["uvx", "--from", "fonttools", "pyftsubset"]
with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False, encoding="utf-8") as f:
    f.write("".join(sorted(chars)))
    txt = f.name
try:
    subprocess.run(cmd + [src, f"--text-file={txt}", f"--output-file={out}", "--layout-features=*", "--no-hinting", "--desubroutinize"], check=True)
finally:
    os.remove(txt)
print(out, os.path.getsize(out) // 1024, "KB")
