#!/usr/bin/env python3
"""apps/README.md 里的表：每个 app 是什么、哪个机型预装。

表从 app 的清单和机型、产品配置的 [image] apps 生成（docs/adr/0020），不手写：归属只记在配置里一处。
  python3 scripts/apps-table.py           # 重写表
  python3 scripts/apps-table.py --check   # 表和配置对不上就退出 1（boundary-lint 调它）
"""
import pathlib, sys, tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
README = ROOT / "apps" / "README.md"
BEGIN, END = "<!-- 表从这里起，scripts/apps-table.py 生成 -->", "<!-- 表到这里 -->"


def load(p):
    return tomllib.loads(p.read_text(encoding="utf-8"))


def apps(sub):
    out = []
    for m in sorted((ROOT / sub).glob("*/app.toml")):
        a = load(m).get("app", {})
        out.append({"dir": m.parent.relative_to(ROOT / "apps").as_posix(), "name": a.get("name", m.parent.name),
                    "title": a.get("title", ""), "desc": a.get("description", ""), "mcu": a.get("mcu", False)})
    return out


def preinstalled(cfg, all_apps):
    """和 image/build.sh 选 app 的规则一样：[image] apps 没写就是全部；要 MCU 的 app 只进有 MCU 的机型。"""
    only = cfg.get("image", {}).get("apps")
    has_mcu = bool(cfg.get("bridge", {}).get("mcu"))
    return {a["name"] for a in all_apps if (only is None or a["name"] in only) and (has_mcu or not a["mcu"])}


def table():
    real, samples = apps("apps"), apps("apps/samples")
    every = real + samples
    machines = {p.parent.name: preinstalled(load(p), every) for p in sorted((ROOT / "image/machine").glob("*/qing.toml"))}
    lines = []
    for head, group in (("真 app", real), ("样板（演示用，五个是假数据；代码共用 `samples/qcaps`）", samples)):
        lines += ["", f"### {head}", "", "| 目录 | 名字 | 做什么 | 预装它的机型 |", "|---|---|---|---|"]
        for a in group:
            who = "、".join(m for m, s in machines.items() if a["name"] in s) or "没有"
            lines.append(f"| `{a['dir']}` | {a['title']} | {a['desc']} | {who} |")
    lines += ["", "产品："]
    for p in sorted((ROOT / "image/product").glob("*/qing.toml")):
        only = load(p).get("image", {}).get("apps")
        what = "、".join(only) if only is not None else "没写预装清单，跟着机型"
        lines.append(f"- `{p.parent.name}`：{what}")
    return "\n".join(lines) + "\n"


text = README.read_text(encoding="utf-8")
head, rest = text.split(BEGIN, 1)
_, tail = rest.split(END, 1)
new = head + BEGIN + "\n" + table() + END + tail
if "--check" in sys.argv:
    if new != text:
        print("apps/README.md 的表和配置对不上：跑 python3 scripts/apps-table.py")
        sys.exit(1)
    print("apps/README.md 的表和配置对得上。")
else:
    README.write_text(new, encoding="utf-8")
