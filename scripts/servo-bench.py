#!/usr/bin/env python3
"""装鸭子之前，在开发机上用调试板查舵机：一个一个插上，看它回不回话、读数对不对，再编号。

调试板是飞特的 URT-2。USB-C 接开发机，USB 的 5 伏直接给舵机供电。舵机线的大头插下面的 TTL 口（G V1 S）。
协议照 firmware/qduck/duck.cpp：飞特 SCS 协议、STS 的寄存器表、1 Mbps。只用 Python 自带的库。

  scripts/servo-bench.py --port /dev/cu.usbserial-XXXX scan            查总线上有哪些号：型号、位置、电压、温度
  scripts/servo-bench.py --port ... set-id 1 12                        把 1 号改成 12 号（存在舵机里）
  scripts/servo-bench.py --port ... wiggle 12                          12 号上力，左右转一点，回到原处，放松

插着 USB 时，蓝色端子不要再接别的电源：两个电源连在一起，电流会倒灌。换舵机前先拔 USB。
改号时总线上只插那一个舵机：同号的两个一起回话，读到的是乱的。
wiggle 只在没装腿时用：装上腿以后关节可能顶住。
"""

import argparse
import fcntl
import glob
import os
import select
import struct
import sys
import termios
import time

BAUD = 1_000_000
IOSSIOSPEED = 0x80085402  # macOS 设任意波特率的 ioctl
PING, READ, WRITE = 0x01, 0x02, 0x03
ADDR_MODEL, ADDR_ID, ADDR_TORQUE, ADDR_GOAL, ADDR_LOCK = 3, 5, 40, 42, 55
ADDR_PRESENT = 56  # 位置 2 + 速度 2 + 负载 2 + 电压 1（0.1 伏）+ 温度 1（°C）
DUCK_IDS = [10, 11, 12, 13, 14, 20, 21, 22, 23, 24, 30, 31, 32, 33, 34]  # 和 duck.cpp 的 IDS 一样
WIGGLE = 300  # 左右各转这么多步（一圈 4096 步，约 26°）


def packet(sid, inst, params=b""):
    body = bytes([sid, len(params) + 2, inst]) + bytes(params)
    return b"\xff\xff" + body + bytes([~sum(body) & 0xFF])


class Bus:
    def __init__(self, fd):
        self.fd = fd

    @classmethod
    def open(cls, port):
        fd = os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        attrs = termios.tcgetattr(fd)
        attrs[0] = 0                                   # iflag
        attrs[1] = 0                                   # oflag
        attrs[2] = termios.CS8 | termios.CREAD | termios.CLOCAL
        attrs[3] = 0                                   # lflag
        attrs[4] = attrs[5] = termios.B115200          # 上次留下的 1 Mbps 不是标准值，tcsetattr 会报错；先填标准值，下面再设
        termios.tcsetattr(fd, termios.TCSANOW, attrs)
        fcntl.ioctl(fd, IOSSIOSPEED, struct.pack("L", BAUD))
        return cls(fd)

    def _drain(self):
        while select.select([self.fd], [], [], 0)[0]:
            if not os.read(self.fd, 256):
                break

    def _read(self, n, timeout):
        buf, end = b"", time.monotonic() + timeout
        while len(buf) < n:
            left = end - time.monotonic()
            if left <= 0 or not select.select([self.fd], [], [], left)[0]:
                break
            buf += os.read(self.fd, n - len(buf))
        return buf

    def send(self, sid, inst, params=b"", want=None, timeout=0.02):
        """发一包。want 是要回的参数个数；None 不等回话。回话不对返回 None。"""
        self._drain()
        os.write(self.fd, packet(sid, inst, params))
        if want is None:
            return b""
        raw = self._read(6 + want, timeout)
        if len(raw) != 6 + want or raw[:3] != bytes([0xFF, 0xFF, sid]) or raw[3] != want + 2:
            return None
        if raw[-1] != ~sum(raw[2:-1]) & 0xFF:
            return None
        return raw[5:-1]

    def ping(self, sid):
        return self.send(sid, PING, want=0) is not None

    def read(self, sid, addr, n):
        return self.send(sid, READ, bytes([addr, n]), want=n)

    def write(self, sid, addr, data):
        self.send(sid, WRITE, bytes([addr]) + bytes(data))
        time.sleep(0.01)  # 写 EEPROM 要时间


def describe(bus, sid):
    model = bus.read(sid, ADDR_MODEL, 2)
    now = bus.read(sid, ADDR_PRESENT, 8)
    if model is None or now is None:
        return f"{sid:3d} 号：回了 ping，读寄存器没回话"
    pos = now[0] | now[1] << 8
    return (f"{sid:3d} 号：型号 {model[0] | model[1] << 8}，位置 {pos}（中位 2048），"
            f"电压 {now[6] / 10:.1f} 伏，温度 {now[7]}°C")


def scan(bus, _):
    found = [sid for sid in range(254) if bus.ping(sid)]
    if not found:
        print("总线上没有舵机回话：看 USB 插好没有，线两头插到底没有，插的是不是 TTL 口。")
        return 1
    for sid in found:
        print(describe(bus, sid))
    if len(found) == 1 and found[0] in DUCK_IDS:
        print(f"它已经是鸭子的号（{found[0]}）。")
    return 0


def set_id(bus, a):
    if not 0 <= a.new <= 253:
        print("新号要在 0 到 253 之间。")
        return 1
    others = [sid for sid in range(254) if sid != a.old and bus.ping(sid)]
    if not bus.ping(a.old):
        print(f"{a.old} 号没回话。")
        return 1
    if others:
        print(f"总线上还有别的舵机（{others}）。改号时只插一个。")
        return 1
    bus.write(a.old, ADDR_LOCK, [0])
    bus.write(a.old, ADDR_ID, [a.new])
    bus.write(a.new, ADDR_LOCK, [1])
    if not bus.ping(a.new):
        print(f"改完 {a.new} 号没回话：再 scan 一遍看它现在是几号。")
        return 1
    print(f"改好了：{describe(bus, a.new).strip()}")
    print("在舵机上贴上号，装腿时照 image/machine/vibeduck/README.md 的舵机号插。")
    return 0


def wiggle(bus, a):
    now = bus.read(a.id, ADDR_PRESENT, 2)
    if now is None:
        print(f"{a.id} 号没回话。")
        return 1
    start = now[0] | now[1] << 8
    try:
        bus.write(a.id, ADDR_TORQUE, [1])
        for goal in (start + WIGGLE, start - WIGGLE, start):
            goal = max(0, min(4095, goal))
            bus.write(a.id, ADDR_GOAL, [goal & 0xFF, goal >> 8, 0, 0, 0xF4, 0x01])  # 速度 500 步/秒
            time.sleep(1.5)
            got = bus.read(a.id, ADDR_PRESENT, 2)
            pos = None if got is None else got[0] | got[1] << 8
            print(f"要 {goal}，到了 {pos}")
    finally:
        bus.write(a.id, ADDR_TORQUE, [0])
    print("放松了。")
    return 0


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--port", help="调试板的串口，比如 /dev/cu.usbserial-XXXX")
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("scan").set_defaults(fn=scan)
    s = sub.add_parser("set-id")
    s.add_argument("old", type=int)
    s.add_argument("new", type=int)
    s.set_defaults(fn=set_id)
    w = sub.add_parser("wiggle")
    w.add_argument("id", type=int)
    w.set_defaults(fn=wiggle)
    a = p.parse_args()
    if not a.port:
        ports = sorted(set(glob.glob("/dev/cu.usbserial*") + glob.glob("/dev/cu.wchusbserial*") + glob.glob("/dev/cu.usbmodem*")))
        print("要给 --port。现在有这些串口：" + ("、".join(ports) or "没有"))
        print("拔掉调试板再看一遍，少了的那个就是它。")
        return 1
    return a.fn(Bus.open(a.port), a)


if __name__ == "__main__":
    sys.exit(main())
