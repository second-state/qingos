#!/usr/bin/env python3
"""统一语言检查：文档里不能出现 CONTEXT.md「不用」列出的词。

只查 docs/*.md、docs/adr/*.md、README.md、AGENTS.md、CONTEXT.md。docs/research/ 是历史记录，不查。
CONTEXT.md 里「不用：」那一行本身不算。
CONTEXT.md 里定义过的词（加粗的那个名字）先去掉再查：「许可证」里有「许可」，可它是另一个概念。
"""
import pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent
ctx = (root / "CONTEXT.md").read_text(encoding="utf-8")
banned = []
for line in ctx.splitlines():
    if line.startswith("不用："):
        for w in re.split(r"[、，]", line[len("不用："):]):
            w = re.sub(r"（.*?）", "", w).strip()
            if w and len(w) >= 2:
                banned.append(w)
# 太常见、单独出现并不违规的词不查。
banned = [w for w in banned if w not in ("工具", "界面", "传感器", "日志", "历史", "通知", "消息", "页面", "调度", "规则", "模式", "功能", "效果", "点击", "权限", "应用", "命令")]

# CONTEXT.md 里定义过、又含着不用的词的名字。
terms = [t.strip() for t in re.findall(r"^\*\*([^*（(]+)", ctx, re.M)]
terms = [t for t in terms if any(w in t and w != t for w in banned)]

files = [root / "README.md", root / "AGENTS.md", root / "CONTEXT.md"]
files += sorted((root / "docs").glob("*.md")) + sorted((root / "docs" / "adr").glob("*.md"))
bad = 0
for f in files:
    for n, line in enumerate(f.read_text(encoding="utf-8").splitlines(), 1):
        if line.startswith("不用：") or "不用比喻" in line:
            continue
        for t in terms:
            line = line.replace(t, "")
        for w in banned:
            if re.search(r"(?<![A-Za-z])" + re.escape(w) + r"(?![A-Za-z])", line):
                print(f"{f.relative_to(root)}:{n}: 「{w}」 → {line.strip()[:60]}")
                bad += 1
if bad:
    print(f"\n{bad} 处用了统一语言不用的词。见 CONTEXT.md。")
    sys.exit(1)
print("统一语言干净。")
