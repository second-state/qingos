#!/usr/bin/env python3
"""边界 lint：系统本体不认任何 app 的词（docs/ARCHITECTURE.md「操作系统和 App 的边界」）。

核心 crate 的代码里（注释和测试除外）出现"灯""航班""外卖"这类词就算越界——它们只该出现在 apps/ 里。
CI 跑它；本地：python3 scripts/boundary-lint.py
"""
import re, sys, pathlib, subprocess

CORE = ["qcore", "qmcp", "qapp", "qdevice", "qconsole", "qscreen", "qinit", "qnet", "qaudio", "qbridge"]
WORDS = ["灯", "航班", "机票", "外卖", "天气", "里程", "日程", "发消息", "麻辣烫", "咖啡", "东京", "上海", "计时", "游戏",
         "light.set", "timer.set", "flight.search", "order.place", "miles.check", "weather.get", "message.send", "agenda."]
# 这些词在系统里有别的意思，不算：灯环是脸的一部分，"亮灯"是开机。
ALLOW = re.compile(r"灯环|亮灯|灯光|灯闪|灯 \+|灯和|灯（|灯是|闪一下灯|灯的|灯、|颗灯|画灯|只画灯")

bad = 0
for crate in CORE:
    for path in pathlib.Path("crates", crate, "src").rglob("*.rs"):
        in_tests = False
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            st = line.strip()
            if st.startswith("#[cfg(test)]"):
                in_tests = True
            if in_tests or st.startswith("//"):
                continue
            # 行尾注释去掉
            code = line.split("//")[0]
            for w in WORDS:
                if w in code and not ALLOW.search(code):
                    print(f"{path}:{n}: 系统本体里出现了 app 的词「{w}」：{st}")
                    bad += 1
if bad:
    print(f"\n{bad} 处越界。领域的词只能在 apps/ 里。")
    sys.exit(1)
print("边界干净：核心里没有 app 的词。")
# apps/README.md 的表（哪个机型预装哪个 app）要和配置对得上。
sys.exit(subprocess.run([sys.executable, str(pathlib.Path(__file__).parent / "apps-table.py"), "--check"]).returncode)
