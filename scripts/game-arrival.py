#!/usr/bin/env python3
"""游戏机（RG 34XXSP）到货那天：在出厂换上的 ROCKNIX 里收一遍硬件的样子，对 ADR 0030「验证结果」。

image/machine/game/README.md「到货」第 1 步做完再跑：卡上装好 ROCKNIX，开了 SSH，和开发机在同一个 Wi‑Fi 里。
SSH 用你自己的密钥或口令，脚本不存口令。

  scripts/game-arrival.py                    收一遍、录键码、写报告
  scripts/game-arrival.py --no-keys          不录键码（不用人按）
  scripts/game-arrival.py --report 文件      不连机器，只对一份收好的原文出报告
  scripts/game-arrival.py --selftest         用脚本里带的一份样子验解析

机器不叫 rocknix.local 就设 GAME_HOST（user@host 也行，默认用户 root）。
原文和报告写进 image/out/arrival/game-日期-时分/：raw.txt、keys.toml、report.md。
keys.toml 是 image/machine/game/qing.toml 的 [screen.keys]，对了就抄过去。
"""

import argparse
import os
import re
import subprocess
import sys
import time
from pathlib import Path

HOST = os.environ.get("GAME_HOST", "rocknix.local")

# 在机器上跑的：一节一个 === 名字 ===。没有的命令不报错，那一节空着。
COLLECT = r"""
s() { echo "=== $1 ==="; shift; "$@" 2>/dev/null; }
s uname uname -a
s cpuinfo cat /proc/cpuinfo
s meminfo head -3 /proc/meminfo
s compatible tr '\0' '\n' < /proc/device-tree/compatible
s model tr -d '\0' < /proc/device-tree/model
s lsmod lsmod
s dmesg dmesg
s cards cat /proc/asound/cards
s pcm cat /proc/asound/pcm
s input cat /proc/bus/input/devices
s power sh -c 'for d in /sys/class/power_supply/*; do echo "$d $(cat $d/type) $(cat $d/capacity 2>/dev/null) $(cat $d/voltage_now 2>/dev/null)"; done'
s backlight sh -c 'for d in /sys/class/backlight/*; do echo "$d $(cat $d/max_brightness) $(cat $d/brightness)"; done'
s drm sh -c 'for d in /sys/class/drm/card*-*; do echo "$d $(cat $d/status) $(head -1 $d/modes)"; done'
s net sh -c 'for d in /sys/class/net/*; do echo "$d $(basename $(readlink -f $d/device/driver) 2>/dev/null)"; done'
s mmc sh -c 'for d in /sys/bus/mmc/devices/*; do echo "$d $(cat $d/type) $(cat $d/name 2>/dev/null) $(cat $d/vendor 2>/dev/null):$(cat $d/device 2>/dev/null)"; done'
s panel sh -c 'for f in $(find /proc/device-tree -path "*panel*" -name compatible); do echo "$f $(tr "\0" " " < $f)"; done'
s cmdline cat /proc/cmdline
s partitions cat /proc/partitions
"""

# 在机器上读一个键：按下的第一个 EV_KEY 或 EV_SW，打印「类型 键码 设备」。读满 20 秒没按就空着。
READ_KEY = r"""
import glob, os, select, struct, time
fds = {}
for p in glob.glob('/dev/input/event*'):
    try: fds[os.open(p, os.O_RDONLY | os.O_NONBLOCK)] = p
    except OSError: pass
for fd in fds:
    try:
        while os.read(fd, 24 * 64): pass
    except OSError: pass
end = time.time() + 20
while time.time() < end:
    r, _, _ = select.select(list(fds), [], [], 0.5)
    for fd in r:
        try: d = os.read(fd, 24 * 64)
        except OSError: continue
        for i in range(0, len(d) - 23, 24):
            ty, code, val = struct.unpack_from('HHi', d, i + 16)
            if (ty == 1 and val == 1) or ty == 5:
                print(ty, code, fds[fd]); raise SystemExit
"""

# 要录的键：名字（[screen.keys] 认的）和跟人说的话。音量、电源、合盖不进 [screen.keys]，只记下来。
KEYS = [
    ("up", "十字键上"), ("down", "十字键下"), ("left", "十字键左"), ("right", "十字键右"),
    ("a", "A"), ("b", "B"), ("x", "X"), ("y", "Y"),
    ("l1", "L1"), ("r1", "R1"), ("start", "START"), ("select", "SELECT"),
    ("menu", "菜单键（MENU，或者叫 FUNCTION）"),
    ("-l2", "L2"), ("-r2", "R2"), ("-volup", "音量加"), ("-voldown", "音量减"),
    ("-power", "电源键（短按一下）"), ("-lid", "合上盖子，再打开"),
]

# qscreen 的默认表（docs/research/rg34xxsp-bringup-2026-11-10.md 的键码和它一样）；到手的不一样就写进 [screen.keys]。
DEFAULT = {"up": 0x220, "down": 0x221, "left": 0x222, "right": 0x223, "a": 0x131, "b": 0x130,
           "x": 0x133, "y": 0x134, "l1": 0x136, "r1": 0x137, "start": 0x13B, "select": 0x13A, "menu": 0x13C}


def sections(raw):
    out, name = {}, None
    for line in raw.splitlines():
        m = re.fullmatch(r"=== (\S+) ===", line)
        if m:
            name = m.group(1)
            out[name] = []
        elif name:
            out[name].append(line)
    return {k: "\n".join(v) for k, v in out.items()}


def input_devices(text):
    """/proc/bus/input/devices → [(名字, {类型: 位图的整数})]"""
    devs = []
    for block in text.strip().split("\n\n"):
        name = re.search(r'N: Name="([^"]*)"', block)
        bits = {}
        for kind, val in re.findall(r"B: (\w+)=([0-9a-f ]+)", block):
            n = 0
            for word in val.split():
                n = (n << 64) | int(word, 16)
            bits[kind] = n
        if name:
            devs.append((name.group(1), bits))
    return devs


def check(raw):
    """对 ADR 0030「验证结果」。回 [(项, 过没过 True/False/None, 看到的)]，None 是没收到。"""
    s = sections(raw)
    get = lambda k: s.get(k, "")
    rows = []

    def row(what, ok, saw):
        rows.append((what, ok, saw.strip() or "（空）"))

    cores = get("cpuinfo").count("processor")
    a53 = "0xd03" in get("cpuinfo")
    row("CPU 是四个 A53", (cores == 4 and a53) if get("cpuinfo") else None, f"{cores} 核，{'A53' if a53 else '不是 A53'}")
    m = re.search(r"MemTotal:\s+(\d+)", get("meminfo"))
    mb = int(m.group(1)) // 1024 if m else 0
    row("内存约 1 GB", (900 <= mb <= 1024) if m else None, f"{mb} MB")
    row("设备树是 H700（sun50i-h700）", ("h700" in get("compatible")) if get("compatible") else None, get("compatible").replace("\n", " "))

    lsmod, dmesg = get("lsmod"), get("dmesg")
    # ROCKNIX 把驱动编进内核（=y），lsmod 里常没有：也看 dmesg 和网卡绑的驱动。
    wifi = re.search(r"rtw88?_8821cs|rtw_8821cs", lsmod + dmesg + get("net"))
    row("Wi‑Fi 是 RTL8821CS，走 rtw88", bool(wifi) if (lsmod or dmesg or get("net")) else None, wifi.group(0) if wifi else "lsmod、dmesg 里没有 8821cs")
    net = [l for l in get("net").splitlines() if "wlan" in l]
    row("有无线网卡", bool(net) if get("net") else None, "; ".join(net))

    panel = re.search(r"panel[-_]mipi[-_]dpi[-_]spi[^\n]*", dmesg)
    row("面板驱动是 panel-mipi-dpi-spi", bool(panel) if dmesg else None, panel.group(0) if panel else "dmesg 里没有")
    modes = [l for l in get("drm").splitlines() if "connected" in l and "disconnected" not in l]
    row("屏 720×480", any("720x480" in l for l in modes) if get("drm") else None, "; ".join(modes))
    # 屏有两版，设备树里写的就是 ROCKNIX 用的那版（固件编在内核里，文件系统里看不到）。我们的镜像照它挑 dtb。
    pn = get("panel")
    ver = "v2" if "rg34xx-sp-v2-panel" in pn else "v1" if "rg34xx-sp-panel" in pn else ""
    row("屏是 rg34xx-sp 的哪一版", bool(ver) if pn else None, f"{ver}：{pn}" if ver else pn)

    cards = get("cards")
    row("有声卡（H616 自带的 codec）", bool(cards.strip()) and "no soundcards" not in cards if cards else None, cards)
    pcm = get("pcm")
    row("声卡没有录音（没有麦克风）", ("capture" not in pcm) if pcm else None, pcm)

    power = get("power")
    row("电池（AXP717）", ("Battery" in power) if power else None, power)
    row("背光", bool(get("backlight").strip()) if "backlight" in s else None, get("backlight"))

    devs = input_devices(get("input"))
    lid = [n for n, b in devs if b.get("EV", 0) & (1 << 5) and b.get("SW", 0) & 1]
    row("合盖开关 SW_LID", bool(lid) if devs else None, ", ".join(lid) or "没有带 SW_LID 的设备")
    pads = [n for n, b in devs if b.get("KEY", 0) >> 0x130 & 1 or b.get("KEY", 0) >> 0x220 & 1]
    row("手柄键（BTN_SOUTH 或 BTN_DPAD_UP）", bool(pads) if devs else None, ", ".join(pads) or "没有")
    stick = [n for n, b in devs if b.get("ABS", 0) & 0b11]
    row("摇杆（ABS_X、ABS_Y）", bool(stick) if devs else None, ", ".join(stick) or "没有")
    return rows


def ssh(script, stdin=None, timeout=60):
    target = HOST if "@" in HOST else f"root@{HOST}"
    r = subprocess.run(["ssh", "-o", "ConnectTimeout=10", target, script], input=stdin, capture_output=True, text=True, timeout=timeout)
    return r.stdout


def record_keys():
    """一个一个让人按，回 {名字: (类型, 键码, 设备)}。"""
    got = {}
    print("\n== 录键码：说按哪个就按哪个，20 秒内。没有这个键就等它过去。")
    for name, say in KEYS:
        print(f"  按 {say} … ", end="", flush=True)
        out = ssh("python3 -", stdin=READ_KEY, timeout=40).split()
        if len(out) >= 3:
            got[name] = (int(out[0]), int(out[1]), out[2])
            print(f"{'开关' if out[0] == '5' else '键'} {out[1]}（{hex(int(out[1]))}） {out[2]}")
        else:
            print("没按到")
        time.sleep(0.8)
    return got


def keys_toml(got):
    lines = ["[screen.keys]   # 照 scripts/game-arrival.py 录的；和默认一样的不用写"]
    for name, _ in KEYS:
        if name.startswith("-") or name not in got or got[name][0] != 1:
            continue
        code = got[name][1]
        same = "  # 和默认一样" if DEFAULT.get(name) == code else ""
        lines.append(f"{name} = [{code}]{same}")
    others = [f"#   {say}: {'开关' if got[n][0] == 5 else '键'} {got[n][1]}" for n, say in KEYS if n.startswith("-") and n in got]
    if others:
        lines += ["# 不进 [screen.keys] 的（运行时自己认音量键 114/115、电源键 116、SW_LID）："] + others
    return "\n".join(lines) + "\n"


def report(rows, keys=None):
    mark = {True: "过", False: "**不对**", None: "没收到"}
    md = ["# 游戏机到货：ROCKNIX 里看到的", "", f"{time.strftime('%Y-%m-%d %H:%M')}，对 ADR 0030「验证结果」。", "",
          "| 项 | 结果 | 看到的 |", "|---|---|---|"]
    for what, ok, saw in rows:
        md.append(f"| {what} | {mark[ok]} | {saw.splitlines()[0][:120] if saw else ''} |")
    if keys is not None:
        md += ["", "## 键码", "", "```toml", keys.rstrip(), "```"]
    return "\n".join(md) + "\n"


SAMPLE = """=== cpuinfo ===
processor\t: 0
CPU part\t: 0xd03
processor\t: 1
CPU part\t: 0xd03
processor\t: 2
CPU part\t: 0xd03
processor\t: 3
CPU part\t: 0xd03
=== meminfo ===
MemTotal:        1003520 kB
=== compatible ===
anbernic,rg34xx-sp
allwinner,sun50i-h700
=== lsmod ===
rtw88_8821cs           12288  0
=== dmesg ===
[    2.1] panel-mipi-dpi-spi spi0.0: supply power not found
=== cards ===
 0 [audiocodec     ]: sun4i-codec - H616 Audio Codec
=== pcm ===
00-00: CDC PCM Codec-0 :  : playback 1
=== power ===
/sys/class/power_supply/axp20x-battery Battery 87 3950000
/sys/class/power_supply/axp20x-usb USB
=== backlight ===
/sys/class/backlight/backlight 255 128
=== drm ===
/sys/class/drm/card0-DPI-1 connected 720x480
=== net ===
/sys/class/net/wlan0 rtw88_8821cs
=== panel ===
/proc/device-tree/spi/panel@0/compatible anbernic,rg34xx-sp-panel panel-mipi-dpi-spi 
=== input ===
I: Bus=0019 Vendor=0001 Product=0001 Version=0100
N: Name="gpio-keys-lid"
B: EV=21
B: SW=1

I: Bus=0019 Vendor=0001 Product=0001 Version=0100
N: Name="retrogame_joypad"
B: EV=b
B: KEY=1f 7fdb000000000000 0 0 0 0
B: ABS=1b
"""


def selftest():
    rows = check(SAMPLE)
    bad = [r for r in rows if r[1] is not True]
    for r in bad:
        print("  没过：", r)
    rows2 = check(SAMPLE.replace("rtw88_8821cs", "8189fs").replace("B: SW=1", "B: SW=0"))
    flipped = {w for w, ok, _ in rows2 if ok is False}
    assert any("v1" in saw for w, _, saw in rows if w.startswith("屏是")), "该认出 v1 屏"
    want = {"Wi‑Fi 是 RTL8821CS，走 rtw88", "合盖开关 SW_LID"}
    assert not bad, "样子里的都该过"
    assert want <= flipped, f"换了网卡、去了盖子，这两项该不对：{want - flipped}"
    assert all(ok is None for _, ok, _ in check("")), "什么都没收到，都该是没收到"
    toml = keys_toml({"a": (1, 0x130, "e1"), "menu": (1, 0x13C, "e1"), "-lid": (5, 0, "e2")})
    assert "a = [304]" in toml and "menu = [316]  # 和默认一样" in toml and "开关 0" in toml
    print(f"selftest 过：{len(rows)} 项")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--no-keys", action="store_true")
    ap.add_argument("--report")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.report:
        print(report(check(Path(a.report).read_text())))
        return
    out = Path(__file__).resolve().parent.parent / "image/out/arrival" / time.strftime("game-%Y%m%d-%H%M")
    out.mkdir(parents=True, exist_ok=True)
    print(f"== 连 {HOST}，收一遍")
    raw = ssh(COLLECT, timeout=120)
    if not raw.strip():
        sys.exit(f"没收到东西：ssh {HOST} 通不通？")
    (out / "raw.txt").write_text(raw)
    keys = None
    if not a.no_keys:
        keys = keys_toml(record_keys())
        (out / "keys.toml").write_text(keys)
    md = report(check(raw), keys)
    (out / "report.md").write_text(md)
    print("\n" + md + f"\n写在 {out}")


if __name__ == "__main__":
    main()
