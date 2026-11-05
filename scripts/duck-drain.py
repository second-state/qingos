#!/usr/bin/env python3
"""小黄鸭跑到没电：随机走、转、坐、站，一直到鸭子说「电快没了」，定时记一行。照 Microduck 的跑到没电的测试。

用来定 apps/duck/src/control.rs 开头的「电量低」7.0 伏、「电快没了」6.6 伏：看电压怎么掉、走路时比站着低多少、
从满电到这两条线各要多久、舵机最热几度。电池先充满。地上要空，鸭子会乱走；不翻跟头、不踢球。

从开发机经控制台说话（POST /api/say），读现况（GET /api/watch?app=duck）。口令、地址和 scripts/duck-watch.py 一样。

  QING_CODE=1234 scripts/duck-drain.py                         默认十秒一行，写到 image/out/drain.csv
  QING_CODE=1234 scripts/duck-drain.py --max-min 30            最多跑三十分钟
  QING_HOST=127.0.0.1:8099 QING_CODE=4821 scripts/duck-drain.py --every 2 --act 3   对着仿真（sim/vibeduck/drain.sh）

停下的条件：现况里的「为什么」说电快没了（鸭子自己坐下歇了），或者到了 --max-min，或者连不上 30 秒。
"""

import argparse
import csv
import json
import os
import random
import sys
import time
import urllib.error
import urllib.request

HOST = os.environ.get("QING_HOST", "qing.local")
CODE = os.environ.get("QING_CODE")
# 要它做的。会摔的（翻跟头、踢球）不要：摔了也耗电，但这里量的是走路和站着。
ACTS = ["往前走 {n} 秒", "往前走 {n} 秒", "后退", "左转", "右转", "往左挪", "往右挪", "坐下", "站起来", "转一圈"]
LOW_V, EMPTY_V = 7.0, 6.6


def call(method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(f"http://{HOST}{path}", data=data, method=method,
                                 headers={"X-Qing-Code": CODE, "Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=3) as r:
        return json.load(r)


def summary(rows):
    """跑完的几句：多久、电压从几到几、过两条线的时刻、走路比站着低多少、最热几度、摔了几次。"""
    volts = [r for r in rows if r["电池伏"] != ""]
    if not volts:
        return ["没读到电池电压"]
    out = [f"跑了 {rows[-1]['秒'] / 60:.1f} 分钟，{len(rows)} 行；电池 {volts[0]['电池伏']} 伏 → {volts[-1]['电池伏']} 伏"]
    for line, name in ((LOW_V, "电量低"), (EMPTY_V, "电快没了")):
        # 现况里的电压是一位小数，鸭子 app 用的是没取整的：到了这个数就算到线。
        hit = next((r["秒"] for r in volts if float(r["电池伏"]) <= line), None)
        out.append(f"第一次到 {line} 伏（{name}）：" + (f"第 {hit / 60:.1f} 分钟" if hit is not None else "没到"))
    # 走路时比站着低多少：电池一直在掉，所以每一行走着的只和前后 30 秒里最近的一行没走的比。
    still = [r for r in volts if r["在走"] == 0]
    sags = []
    for r in volts:
        if r["在走"] == 1 and still:
            near = min(still, key=lambda s: abs(s["秒"] - r["秒"]))
            if abs(near["秒"] - r["秒"]) <= 30:
                sags.append(float(near["电池伏"]) - float(r["电池伏"]))
    if sags:
        out.append(f"走路时比旁边站着坐着的低 {sum(sags) / len(sags):.2f} 伏（{len(sags)} 对，最多 {max(sags):.2f} 伏）")
    hot = [r for r in rows if r["最热度"] != ""]
    if hot:
        top = max(hot, key=lambda r: int(r["最热度"]))
        out.append(f"最热：{top['最热舵机']} 号 {top['最热度']}°C（第 {top['秒'] / 60:.1f} 分钟）")
    out.append(f"摔了 {rows[-1]['摔过']} 次")
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--every", type=float, default=10.0, help="几秒记一行（默认 10）")
    p.add_argument("--act", type=float, default=8.0, help="几秒换一个动作（默认 8）")
    p.add_argument("--max-min", type=float, default=240.0, help="最多跑几分钟（默认 240）")
    p.add_argument("--out", default="image/out/drain.csv")
    p.add_argument("--seed", type=int, help="随机数的种子：给了每次的动作都一样")
    a = p.parse_args()
    if not CODE:
        sys.exit("要控制台的口令：QING_CODE=四位数字 " + sys.argv[0])
    rnd = random.Random(a.seed)
    os.makedirs(os.path.dirname(a.out) or ".", exist_ok=True)
    cols = ["秒", "电池伏", "在做", "在走", "最热舵机", "最热度", "歪", "摔过", "为什么", "要它做的"]
    rows, t0, next_act, next_row, lost = [], time.monotonic(), 0.0, 0.0, None
    why = ""
    with open(a.out, "w", newline="") as f:
        w = csv.DictWriter(f, cols)
        w.writeheader()
        try:
            while True:
                now = time.monotonic() - t0
                if now >= a.max_min * 60:
                    print("到了最长的时间，停")
                    break
                said = ""
                if now >= next_act:
                    said = rnd.choice(ACTS).format(n=rnd.randint(3, 6))
                    try:
                        call("POST", "/api/say", {"text": said})
                    except (urllib.error.URLError, OSError):
                        pass
                    next_act = now + a.act
                if now >= next_row:
                    next_row = now + a.every
                    try:
                        v = call("GET", "/api/watch?app=duck")["watch"]
                        lost = None
                    except (urllib.error.URLError, OSError, KeyError, ValueError) as e:
                        lost = lost or now
                        print(f"{now:7.0f} 秒  读不到现况：{e}", flush=True)
                        if now - lost > 30:
                            print("连不上 30 秒，停")
                            break
                        time.sleep(0.2)
                        continue
                    hot = v.get("hottest") or {}
                    why = v.get("why") or ""
                    row = {"秒": round(now, 1), "电池伏": "" if v["battery_v"] is None else v["battery_v"],
                           "在做": v["doing"]["who"], "在走": int(v["doing"]["who"] == "walk" and any(v["doing"]["twist"])),
                           "最热舵机": hot.get("servo", ""), "最热度": hot.get("temp_c", ""),
                           "歪": v["body"]["tilt_deg"], "摔过": v["body"]["falls"], "为什么": why,
                           "要它做的": (v.get("asked") or {}).get("what", "")}
                    rows.append(row)
                    w.writerow(row)
                    f.flush()
                    print(f"{now:7.0f} 秒  {row['电池伏']} 伏  {row['在做']}  最热 {row['最热度']}°C  {why}", flush=True)
                    if "电快没了" in why:
                        print("鸭子说电快没了，停")
                        break
                time.sleep(0.2)
        except KeyboardInterrupt:
            print("停了")
    if rows:
        print("\n".join(["== 跑到没电"] + summary(rows) + [f"每一行在 {a.out}"]))


if __name__ == "__main__":
    main()
