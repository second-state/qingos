#!/usr/bin/env python3
"""小黄鸭的现况：要了什么、在做什么、为什么不一样，每个关节要几度、实际几度。照 Microduck 的 robotctl monitor。

从开发机读控制台的 GET /api/watch?app=duck（鸭子 app 一秒交十次），画在终端里。只读，不动鸭子。
口令是控制台的口令（开发者模式下 1234）。板子不叫 qing.local 就设 QING_HOST（可以带端口）。

  QING_CODE=1234 scripts/duck-watch.py                    一直看，一秒刷五次，Ctrl-C 停
  QING_CODE=1234 scripts/duck-watch.py --once             看一次
  QING_CODE=1234 scripts/duck-watch.py --json > run.jsonl 一行一份原样的 JSON，存下来以后看
  QING_HOST=127.0.0.1:8099 QING_CODE=4821 scripts/duck-watch.py   开发机上对着仿真（sim/vibeduck/stick.toml）

站着不动、舵机用力时，关节的差（要的减实际的）过 5° 标「!」：方向反了、零点偏了、舵机没劲都在这里看得出。
走着的时候差 30° 也正常（舵机跟不上），不标。
"""

import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.request

HOST = os.environ.get("QING_HOST", "qing.local")
CODE = os.environ.get("QING_CODE")
JOINT = {10: "左髋转", 11: "左髋侧", 12: "左髋前", 13: "左膝", 14: "左踝",
         30: "脖子", 31: "头俯仰", 32: "头左右", 33: "头侧歪",
         20: "右髋转", 21: "右髋侧", 22: "右髋前", 23: "右膝", 24: "右踝", 34: "嘴"}


def fetch(app):
    req = urllib.request.Request(f"http://{HOST}/api/watch?app={app}", headers={"X-Qing-Code": CODE})
    with urllib.request.urlopen(req, timeout=2) as r:
        return json.load(r)


def vec(v, n=2):
    return "—" if v is None else "(" + ", ".join(f"{x:+.{n}f}" for x in v) + ")"


def draw(r):
    w = r["watch"]
    cmd, doing, body = w["command"], w["doing"], w["body"]
    hot = w.get("hottest")
    hot = f"{hot['servo']} 号 {hot['temp_c']}°C" if hot else "—"
    volts = "—" if w["battery_v"] is None else w["battery_v"]
    out = [
        f"小黄鸭  {HOST}  {r['age_ms']} 毫秒前  回路 {w['hz']['loop']} Hz  传感器 {w['hz']['sensor']} Hz  "
        f"电池 {volts} 伏  最热 {hot}",
        "",
    ]
    a = w["asked"]
    if a:
        out.append(f"要它做的  {a['what']}（{a['ago_s']} 秒前）" + (f"  没做：{a['refused']}" if a["refused"] else ""))
    else:
        out.append("要它做的  —")
    t = cmd["twist"]
    out.append(f"命令      前进 {t[0]:+.2f}  横移 {t[1]:+.2f}  转向 {t[2]:+.2f}  还剩 {cmd['secs_left']} 秒  "
               f"头 {vec(cmd['head'])}  在做 {cmd['task']}  排着 {cmd['queued']}")
    t = doing["twist"]
    out.append(f"实际      {doing['who']}  前进 {t[0]:+.2f}  横移 {t[1]:+.2f}  转向 {t[2]:+.2f}  "
               f"头 {vec(doing['head'])}  舵机{'用力' if doing['servos'] else '放松'}")
    out.append(f"为什么    {w['why'] or '照着做'}")
    out.append(f"身体      {body['phase']}  歪 {body['tilt_deg']}°  重力 {vec(body['gravity'])}  "
               f"角速度 {vec(body['gyro'])}  摔过 {body['falls']} 次{'  被拿着' if body['held'] else ''}")
    still = doing["servos"] and cmd["task"] == "Idle" and not any(doing["twist"])
    out += ["", "  舵机  关节      要      实际    差"]
    num = lambda v: "      —" if v is None else f"{v:>7.1f}°"
    for j in w["joints"]:
        mark = " !" if still and j["err"] is not None and abs(j["err"]) > 5 else ""
        out.append(f"  {j['servo']:>3}   {JOINT.get(j['servo'], ''):<6}{num(j['want'])}{num(j['now'])}{num(j['err'])}{mark}")
    tune = w.get("tune") or {}
    out += ["", "调参改过的  " + ("，".join(f"{k} = {v}" for k, v in tune.items()) or "—")]
    return "\n".join(out)


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--app", default="duck")
    p.add_argument("--hz", type=float, default=5.0, help="一秒读几次（默认 5）")
    p.add_argument("--once", action="store_true", help="看一次就停")
    p.add_argument("--json", action="store_true", help="一行一份原样的 JSON")
    a = p.parse_args()
    if not CODE:
        sys.exit("要控制台的口令：QING_CODE=四位数字 " + sys.argv[0])
    tty = sys.stdout.isatty() and not a.json
    try:
        while True:
            try:
                r = fetch(a.app)
                text = json.dumps(r, ensure_ascii=False) if a.json else draw(r)
            except urllib.error.HTTPError as e:
                text = f"{e.code}：{e.read().decode(errors='replace')}"
            except (urllib.error.URLError, OSError) as e:
                text = f"连不上 {HOST}：{e}"
            print(("\033[H\033[2J" if tty else "") + text, flush=True)
            if a.once:
                return
            time.sleep(1 / a.hz)
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
