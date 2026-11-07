#!/usr/bin/env python3
"""小黄鸭到货那天，按顺序验一遍：image/machine/vibeduck/README.md「到货那天」第 3 到 5 步，排成一项一项。

先做完 README 的第 1、2 步（出厂系统上走一遍、装上擎、连上 Wi‑Fi），装上腿，开发机和鸭子在同一个 Wi‑Fi 里。
能看状态判的，脚本自己判；要人动手、要人看的，脚本说做什么，人答 y 或 n。
一项没过就停下来问：接着走，还是先修。修好了用 --from 从那一项接着走。

  QING_CODE=口令 scripts/duck-arrival.py              从头走一遍
  QING_CODE=口令 scripts/duck-arrival.py --from 7     从第 7 项接着走
  QING_CODE=口令 scripts/duck-arrival.py --list       只列出有哪几项
  QING_CODE=口令 scripts/duck-arrival.py --auto       只走不用人动手的，不停（sim/vibeduck/arrival.sh 对着仿真验这个脚本）

鸭子不叫 qing.local 就设 QING_HOST（可以带端口）。组播那一项照运行时的 QING_LAN_PORT、QING_LAN_IF。
结果一项一行，写进 image/out/arrival/日期-时分.md。轮滑、两只一起唱、测距的串扰校准不在这里，照 README 那几节做。
"""

import argparse
import json
import os
import socket
import struct
import sys
import threading
import time
import urllib.request
from pathlib import Path

HOST = os.environ.get("QING_HOST", "qing.local")
CODE = os.environ.get("QING_CODE")
LAN_GROUP = "239.255.81.81"
LAN_PORT = int(os.environ.get("QING_LAN_PORT", "7681"))
LAN_IF = os.environ.get("QING_LAN_IF", "0.0.0.0")


def api(path, body=None, timeout=10):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(f"http://{HOST}/api/{path}", data=data, headers={"X-Qing-Code": CODE})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.load(r)


def call(tool, **args):
    return api("call", {"tool": tool, "args": args}, timeout=200)


def status():
    return call("duck.status")["result"]


def watch():
    return api("watch?app=duck")["watch"]


def until(ok, secs, every=0.1):
    """等到 ok(现况) 为真，最多 secs 秒。回最后一次的现况和等到没有。"""
    end = time.time() + secs
    while True:
        w = watch()
        if ok(w):
            return w, True
        if time.time() >= end:
            return w, False
        time.sleep(every)


class Run:
    def __init__(self, auto):
        self.auto = auto

    def ask(self, what):
        """人答 y 或 n。--auto 时不问，回 None（这一项跳过）。"""
        if self.auto:
            return None
        while True:
            a = input(f"    {what} [y/n] ").strip().lower()
            if a in ("y", "n"):
                return a == "y"

    def do(self, what, then=False):
        """要人动手：说做什么，等人回车。then 是回车以后才做（脚本要从那时开始看）。"""
        if not self.auto:
            input(f"    {what}（{'按回车，然后马上做' if then else '做好了按回车'}）")

    def number(self, what):
        if self.auto:
            return None
        a = input(f"    {what}（不量直接回车）").strip()
        try:
            return float(a)
        except ValueError:
            return None


# 每一项：名字、要不要人动手、做法。做法回 (结果, 一句话)。结果是 ok、warn（能用，记下来）、fail、skip。


def linked(r):
    w = watch()
    hz = w["hz"]
    n = len(w["joints"] or [])
    if not status()["connected"]:
        return "fail", "MCU 没连上：看日志里的 [mcu]、[bridge]（README 第 3 步的表）"
    bad = []
    if not 45 <= hz["loop"] <= 55:
        bad.append(f"回路 {hz['loop']} Hz（该 50）")
    if hz["sensor"] < 80:
        bad.append(f"传感器 {hz['sensor']} Hz（该 100 左右）")
    if n != 15:
        bad.append(f"关节 {n} 个（该 15）")
    return ("fail", "，".join(bad)) if bad else ("ok", f"回路 {hz['loop']} Hz，传感器 {hz['sensor']} Hz，15 个关节")


def clock(r):
    t = api("state").get("time") or ""
    if not t.startswith("对过时"):
        return "fail", f"{t}：一起唱要对过时。看能不能上网、[net] ntp 配了没"
    if "时钟没拨" in t:
        return "fail", t
    try:
        off = abs(float(t.split("差 ")[1].split(" 秒")[0]))
    except (IndexError, ValueError):
        return "warn", t
    return ("ok" if off < 0.5 else "warn"), t


def servos(r):
    call("duck.relax")
    time.sleep(1.5)
    call("duck.servos")
    time.sleep(1.5)
    bus = status()["bus"] or []
    ids = sorted(b["id"] for b in bus)
    want = [10, 11, 12, 13, 14, 20, 21, 22, 23, 24, 30, 31, 32, 33, 34]
    if ids == want:
        volts = sorted({b["volts"] for b in bus})
        return "ok", f"15 个都回话，舵机读到的电压 {volts[0]} 到 {volts[-1]} 伏"
    lack = [i for i in want if i not in ids]
    more = [i for i in ids if i not in want]
    return "fail", f"少了 {lack}，多了 {more}。查线；新换的照 README「换舵机」"


def body(r):
    s = status()
    v, hot = s["battery_v"], s["hottest"]
    if v is None:
        return "fail", "读不到电池电压：对 duck.cpp 的 ADDR_PRESENT、PRESENT_LEN（README 第 4 步）"
    bad = []
    if not 6.0 <= v <= 8.6:
        bad.append(f"电池 {v} 伏，不在 6.0 到 8.6")
    if hot and hot["temp_c"] >= 50:
        bad.append(f"{hot['servo']} 号舵机 {hot['temp_c']}°C，还没走就热")
    meter = r.number(f"鸭子读到电池 {v} 伏。万用表量一下，几伏？")
    if meter is not None and abs(meter - v) > 0.2:
        bad.append(f"鸭子读 {v} 伏，万用表 {meter} 伏，差过 0.2")
    if bad:
        return "fail", "，".join(bad)
    return "ok", f"电池 {v} 伏" + (f"（万用表 {meter}）" if meter is not None else "") + (f"，最热 {hot['temp_c']}°C" if hot else "")


def gyro(r):
    # 放松着躺在桌上，20 秒不动：角速度计的平均值就是零偏。轮滑转向靠它积分（README「轮滑」）。
    call("duck.relax")
    r.do("鸭子放松着躺在桌上，别碰它，也别碰桌子，等 20 秒")
    time.sleep(3)
    xs = []
    end = time.time() + 20
    while time.time() < end:
        xs.append(watch()["body"]["gyro"])
        time.sleep(0.1)
    mean = [sum(x[i] for x in xs) / len(xs) for i in range(3)]
    spread = max(abs(x[i] - mean[i]) for x in xs for i in range(3))
    deg = [m * 57.2958 for m in mean]
    if spread > 0.05:
        return "fail", f"20 秒里晃了 {spread:.3f} 弧度/秒：没放稳，重来"
    line = f"零偏 x {deg[0]:+.2f}、y {deg[1]:+.2f}、z {deg[2]:+.2f} °/秒；轮滑转 1.5 秒航向多偏 {abs(deg[2]) * 1.5:.1f}°"
    return ("ok" if abs(deg[2]) < 0.5 else "warn"), line


IMU = ["imu_acc_x", "imu_acc_y", "imu_acc_z", "imu_gyro_x", "imu_gyro_y", "imu_gyro_z"]


def imu(r):
    # 扶正不动 1.5 秒，补加速度计的偏差和角速度计的零点（duck.imu_cal）。走直线、走的推力补偿靠它。
    def now():
        rows = {k["name"]: k["now"] for k in call("duck.tune")["result"]["tune"]}
        return [rows[n] for n in IMU]

    call("duck.relax")
    was = now()
    r.do("鸭子放松着。扶正它，像站着时一样朝上，别动", then=True)
    res = call("duck.imu_cal")
    if not res.get("ok"):
        return "fail", f"没开始校准：{res.get('error') or res.get('summary')}"
    # 现况晚一点才看到在校准：先等它在校准，再等它做完。
    seen = set()
    w, ok = until(lambda w: seen.add(w["body"]["imu_calibrating"]) or (True in seen and not w["body"]["imu_calibrating"]), 10)
    if not ok:
        return "fail", "10 秒没校准完"
    got = now()
    if got == was:
        return "fail", "没校准成：动了或没扶正，重来这一项"
    return "ok", f"加速度补 {got[0]:+.2f}、{got[1]:+.2f}、{got[2]:+.2f} 米/秒²；角速度零点 {got[3]:+.2f}、{got[4]:+.2f}、{got[5]:+.2f} °/秒"


def direction(r):
    call("duck.dry", on=True)
    r.do("「只转不用力」开了。扶着鸭子，另开一个窗口跑 scripts/duck-watch.py，一个一个扳关节，看 now 往哪边变，和 XGO 的图对")
    same = r.ask("15 个关节的方向都和 XGO 的图一样？")
    call("duck.dry", on=False)
    if same is None:
        return "skip", "要人扳"
    return ("ok", "方向都对") if same else ("fail", "方向反了的改 duck.cpp 的 SIGN（README 第 4 步）")


def stand(r):
    call("duck.stand")
    w, ok = until(lambda w: w["body"]["phase"] == "Walk" and w["body"]["tilt_deg"] < 10 and w["doing"]["servos"], 20)
    if not ok:
        return "fail", f"20 秒没站好：{w['body']['phase']}，歪 {w['body']['tilt_deg']}°，{w['why'] or ''}"
    time.sleep(2)
    worst = {}
    for _ in range(10):
        for j in watch()["joints"] or []:
            if abs(j["err"]) > abs(worst.get(j["servo"], 0)):
                worst[j["servo"]] = j["err"]
        time.sleep(0.1)
    bad = {k: v for k, v in worst.items() if abs(v) > 5}
    top = max(worst.items(), key=lambda kv: abs(kv[1])) if worst else (None, 0)
    if bad:
        return "fail", "站着差过 5° 的关节：" + "，".join(f"{k} 号 {v:+.1f}°" for k, v in sorted(bad.items())) + "。零点照 README「零点」"
    return "ok", f"站好了，差得最多的 {top[0]} 号 {top[1]:+.1f}°"


def ranges(r):
    s = status()
    f, b = s["front_mm"], s["back_mm"]
    bad, warn = [], []
    if f is None:
        bad.append("前面的测距没读到地：看 MCU 日志「前面的测距」")
    elif not 170 <= f <= 210:
        bad.append(f"前面量到地 {f} 毫米，该 170 到 210：量一下装的角度")
    if b is None:
        warn.append("后面的测距没读到地（TOF050C 11-08 到，没装就是这样）")
    elif not 100 <= b <= 120:
        bad.append(f"后面量到地 {b} 毫米，该 100 到 120")
    line = f"前面 {f}，后面 {b} 毫米"
    if bad:
        return "fail", line + "。" + "；".join(bad)
    return ("warn", line + "。" + "；".join(warn)) if warn else ("ok", line)


def quack(r):
    call("duck.quack")
    heard = r.ask("听到叫了一声？音量合适？")
    if heard is None:
        return "skip", "要人听"
    return ("ok", "听到了") if heard else ("fail", "没听到：看 /proc/asound/cards 里有没有 qatom，Atom 的电（README 第 2 步）")


def walk(r):
    falls = status()["falls"]
    r.do("前面空出 1 米")
    call("duck.walk", vx=0.15, vy=0.0, turn=0.0, secs=3)
    time.sleep(4)
    if status()["falls"] != falls:
        return "fail", "走着摔了"
    straight = r.ask("往前走了，没怎么偏？")
    if straight is None:
        return "skip", "要人看"
    return ("ok", "走了 3 秒，没摔") if straight else ("warn", "走偏了：照 README 第 5 步调增益，和仿真比")


def push(r):
    falls = status()["falls"]
    r.do("鸭子站着。从侧面推倒它", then=True)
    seen = set()

    def fell(w):
        seen.add(w["body"]["phase"])
        return w["body"]["falls"] > falls

    _, ok = until(fell, 30, 0.05)
    if not ok:
        return "fail", "30 秒里没判出摔了"
    w, ok = until(lambda w: seen.add(w["body"]["phase"]) or (w["body"]["phase"] == "Walk" and w["body"]["tilt_deg"] < 15), 15, 0.05)
    limp = "Limp" in seen
    if not ok:
        return "fail", f"15 秒没爬起来：{w['body']['phase']}，歪 {w['body']['tilt_deg']}°"
    return ("ok", "先放软，爬起来了") if limp else ("warn", "爬起来了，但没先放软：倒得太快？照 README 调 FALL_PREDICT_Z")


def stuck(r):
    r.do("推倒它，用手按住躯干，别让它爬起来", then=True)
    w, ok = until(lambda w: w["body"]["phase"] == "Stuck", 60, 0.1)
    if not ok:
        return "fail", f"60 秒没放弃：{w['body']['phase']}。真推倒后爬得慢，就调大 GETUP_TRY_TICKS"
    r.do("它放软、喊了一声人。手拿开，不碰它。脚本等 20 秒", then=True)
    w, ok = until(lambda w: w["body"]["phase"] != "Stuck", 20, 0.1)
    if ok:
        return "fail", "没人碰它也又爬了：日志里看那时的加速度，调大 JOLT"
    r.do("拿起来，放回地上", then=True)
    w, ok = until(lambda w: w["body"]["phase"] == "Walk" and w["body"]["tilt_deg"] < 15, 30, 0.1)
    if not ok:
        return "fail", f"放下 30 秒没站起来：{w['body']['phase']}"
    return "ok", "爬三次放弃、喊人、等着；放下以后站起来了"


def lan(r):
    # 开发机进组播的组，叫鸭子当指挥叫一次：收到它发的邀请就是组播通。没别的鸭子，它会自己唱一段，唱完叫停。
    got = []
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    if hasattr(socket, "SO_REUSEPORT"):
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
    sock.bind(("", LAN_PORT))
    sock.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, socket.inet_aton(LAN_GROUP) + socket.inet_aton(LAN_IF))
    sock.settimeout(0.5)

    def listen():
        end = time.time() + 5
        while time.time() < end and not got:
            try:
                b, _ = sock.recvfrom(2048)
            except OSError:
                continue
            if b[:3] == b"QL1" and len(b) > 12:
                n = b[11]
                if b[12:12 + n] == b"duck":
                    got.append(b[12 + n:])

    t = threading.Thread(target=listen)
    t.start()
    time.sleep(0.3)
    res = call("duck.choir_call", song="小星星")
    t.join()
    sock.close()
    time.sleep(2)
    call("duck.hush")
    if not res.get("ok"):
        return "fail", f"叫不了：{res.get('error') or res}"
    if not got:
        return "fail", "开发机 5 秒没收到鸭子发的组播：路由器可能挡了 Wi‑Fi 之间的组播（README「叫声和唱歌」）"
    return "ok", f"收到了鸭子的组播（{len(got[0])} 字节）"


def done(r):
    call("duck.stop")
    return "ok", "全部停下"


STEPS = [
    ("连上", False, linked),
    ("对时", False, clock),
    ("舵机都在", False, servos),
    ("电池和温度", False, body),
    ("陀螺仪的零偏", False, gyro),
    ("IMU 校准", True, imu),
    ("关节方向", True, direction),
    ("站起来", False, stand),
    ("测距", False, ranges),
    ("叫一声", True, quack),
    ("走", True, walk),
    ("推倒、爬起来", True, push),
    ("爬不起来时放软、喊人", True, stuck),
    ("组播", False, lan),
    ("停下", False, done),
]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--from", dest="start", type=int, default=1, help="从第几项开始")
    p.add_argument("--list", action="store_true", help="只列出有哪几项")
    p.add_argument("--auto", action="store_true", help="只走不用人动手的，不停")
    a = p.parse_args()
    if a.list:
        for i, (name, hand, _) in enumerate(STEPS, 1):
            print(f"{i:2}. {name}{'（要人动手）' if hand else ''}")
        return 0
    if not CODE:
        print("要 QING_CODE（控制台口令）")
        return 2
    r = Run(a.auto)
    out = Path(__file__).resolve().parent.parent / "image/out/arrival"
    out.mkdir(parents=True, exist_ok=True)
    report = out / time.strftime("%Y-%m-%d-%H%M.md")
    lines = [f"# 小黄鸭到货验收 {time.strftime('%Y-%m-%d %H:%M')}（{HOST}）", ""]
    mark = {"ok": "过", "warn": "记下", "fail": "没过", "skip": "跳过"}
    failed = 0
    for i, (name, hand, step) in enumerate(STEPS, 1):
        if i < a.start or (a.auto and hand):
            continue
        print(f"\n{i:2}. {name}")
        try:
            res, why = step(r)
            print(f"    {mark[res]}：{why}")
            lines.append(f"- {i}. {name}：{mark[res]}。{why}")
            report.write_text("\n".join(lines) + "\n")
            if res == "fail":
                failed += 1
                if not a.auto and not r.ask("接着走下一项？"):
                    print(f"\n修好了从这一项接着走：scripts/duck-arrival.py --from {i}")
                    break
        except (EOFError, KeyboardInterrupt):
            print(f"\n停了。接着走：scripts/duck-arrival.py --from {i}")
            failed += 1
            break
        except Exception as e:  # 连不上、超时：这一项没过，接着走
            failed += 1
            print(f"    没过：出错：{e}")
            lines.append(f"- {i}. {name}：没过。出错：{e}")
            report.write_text("\n".join(lines) + "\n")
    print(f"\n结果在 {report}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
