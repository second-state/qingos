#!/usr/bin/env python3
"""日志 lint：设备上的日志写英文（docs/adr/0085）。

看 crates/ 和 apps/ 的代码里，直接打日志的语句（println!、eprintln!、say、host::log）的第一个字符串有没有中文。
测试和只在开发机上跑的命令行（CLI）不看。变量里带进来的中文查不出来：那是内容，或者报错的地方没写英文。
  python3 scripts/log-lint.py
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# 只在开发机上跑，打给写代码的人看。
CLI = {"crates/qdevice/src/appcmd.rs", "crates/qdevice/src/otacmd.rs", "crates/qmcp/src/bin/compile.rs",
       "crates/qbridge/src/bin/qmcu-sim.rs", "crates/qconsole/src/bin/qdbrun.rs", "crates/qmcp/src/bin/qdbrun.rs"}
CALL = re.compile(r'(?<![.\w])(e?print(?:ln)?!|say|host::log)\(\s*(?:&?format!\(\s*)?"((?:[^"\\]|\\.)*)"')
HAN = re.compile("[一-龥]")

bad = 0
for p in sorted([*ROOT.glob("crates/*/src/**/*.rs"), *ROOT.glob("apps/**/src/**/*.rs")]):
    name = str(p.relative_to(ROOT))
    if name in CLI:
        continue
    text = p.read_text()
    tests = [m.start() for m in re.finditer(r"#\[cfg\((?:all\()?test|#\[(?:tokio::)?test", text)]
    for m in CALL.finditer(text):
        line = text.count("\n", 0, m.start()) + 1
        start = text.rfind("\n", 0, m.start()) + 1
        # say 是 qinit 打日志的函数。别处的 say 是对人说话。
        if m[1] == "say" and not name.startswith("crates/qinit/"):
            continue
        if not HAN.search(m[2]) or text[start:m.start()].lstrip().startswith("//"):
            continue
        # 测试都放在文件后面的测试模块里；测试模块后面又有代码的，看缩进：模块里的语句前面有没有一行顶格的 `}`。
        before = [t for t in tests if t < m.start()]
        if before and "\n}\n" not in text[before[-1]:m.start()]:
            continue
        print(f"{name}:{line}: 日志里有中文：{m[2][:60]}")
        bad += 1
if bad:
    print(f"\n{bad} 处。日志写英文；人在界面上也看得到的错误用 qcore::said::both 写两句。")
    sys.exit(1)
print("日志都是英文。")
