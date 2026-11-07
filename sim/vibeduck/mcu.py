# /// script
# requires-python = ">=3.12,<3.14"
# dependencies = ["mujoco==3.17.0", "numpy", "onnxruntime", "colorama"]
# ///
"""仿真当 MCU（ADR 0021 第 2 步）：开一个 TCP 口，照真 MCU 的样子收发帧，跟着墙上的钟走。

运行时的 `[bridge] mcu = "tcp:127.0.0.1:7600"` 连上来。鸭子 app 发目标角度，这里给关节和 IMU。
没有策略：这一头只是身体和 MCU 固件。

  uv run sim/vibeduck/mcu.py                    等运行时连上来，一直跑
  uv run sim/vibeduck/mcu.py --secs 30 --trace /tmp/t.jsonl --video /tmp/duck.mp4
  uv run sim/vibeduck/mcu.py --unix image/out/unoq/mcu.sock   连 QEMU 的第二个串口（image/duck-test.sh）
  uv run sim/vibeduck/mcu.py --volts 7.2 --drain 1.5           电池从 7.2 伏起、一分钟掉 1.5 伏
  uv run sim/vibeduck/mcu.py --hot 12                          12 号舵机用着力时一秒热 2°C
  uv run sim/vibeduck/mcu.py --lift 10,14                      第 10 秒一只手把鸭子提起 0.2 米，第 14 秒放回地上
  uv run sim/vibeduck/mcu.py --push 10,6,0                     第 10 秒往前（x）推躯干 6 牛，推 0.15 秒
  uv run sim/vibeduck/mcu.py --swap 12                         12 号舵机换成了一个新的：它是 1 号，鸭子认不出
  uv run sim/vibeduck/mcu.py --swap 12 --swap-at 10            第 10 秒拔掉 12 号，第 13 秒插上一个新的 1 号
  uv run sim/vibeduck/mcu.py --gone 12 --no-range back         12 号舵机没接上、后面的测距没接（开机自查，parts.sh）
  uv run sim/vibeduck/mcu.py --no-imu                          IMU 读不到：不发传感器帧，体况照发（真 MCU 也这样）

帧：A5 5A | 通道 u8 | 长度 u16 | 内容 | CRC-16/CCITT-FALSE u16，小端（crates/qbridge/src/frame.rs）。
通道 1 的内容是鸭子 app 和 MCU 约定的（apps/duck/src/wire.rs）：
  MCU → app，传感器，每 8 毫秒一帧：类型 1 | 序号 u32 | 时间 微秒 u32 | 角度 15×f32 | 角速度 15×f32
                                    | 加速度 3×f32 | 角速度计 3×f32 | 标记 u8（1：舵机在用力）
  app → MCU，目标：类型 2 | 模式 u8（0 放松，1 用力）| 目标角度 15×f32
  app → MCU，中位校准：类型 3 | 关节 u8；MCU → app，结果：类型 4 | 关节 u8 | 结果 u8（1 好了）
  仿真的舵机没有零点可改：放松着就回「好了」，用着力回「没做成」。
  MCU → app，体况，每秒一帧：类型 5 | 温度 15×u8（°C）| 电压 15×u8（0.1 伏）| 错误 15×u8
  舵机到 65°C 就放松（标记的第 2 位），凉到 55°C 以下再听目标（真 MCU 也这样）。
  app → MCU，舵机工具：类型 6 | 操作 u8 | 参数；MCU → app，结果：类型 7 | 操作 u8 | 结果 u8 | 内容（wire.rs 开头）。
  仿真里的舵机只有寄存器：号、型号、增益、保护。改了不影响身体（关节还照原来的动）。
  MCU → app，测距，前后两个各 48 毫秒一帧：类型 8 | 哪个 u8（0 前、1 后）| 距离 u16（毫米）
                                    | 状态 u8（0 量到了，1 没量到）| 回光 u16（9.7 定点 MCPS）。
  app → MCU，后面测距的串扰补偿：类型 9 | 1 | u16。仿真里没有光学盖片，记下来、打一行，不影响读数。
关节的顺序是策略的顺序（左腿 5、脖子和头 4、右腿 5），第 15 个是嘴（仿真里没有嘴，收了只记进 trace、报 0）。
角度是弧度，加速度是比力（米/秒²，站着是 +9.8 朝上），角速度是弧度/秒，都在躯干坐标里。
收到第一个目标之前，舵机按站姿用力。之后 500 毫秒没收到目标，舵机放松（真 MCU 也这样）。
"""

import argparse
import json
import math
import selectors
import socket
import struct
import subprocess
import time

import numpy as np

import body as B

SENSOR = struct.Struct("<BII15f15f3f3fB")
TARGET = struct.Struct("<BB15f")
SENSOR_EVERY = 2  # 物理两步（8 毫秒）报一次
HEALTH_EVERY = 250  # 一秒报一次体况
RANGE_EVERY = 12  # 测距 48 毫秒一次（真 MCU 是 50 毫秒）
RANGE = struct.Struct("<BBHBH")
SERVO_IDS = [10, 11, 12, 13, 14, 30, 31, 32, 33, 20, 21, 22, 23, 24, 34]  # 关节的顺序，apps/duck/src/wire.rs
HOT_C, COOL_C, ROOM_C = 65, 55, 40
STALE_S = 0.5
SYSTEM, APP = 0, 1


def crc16(data):
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) if crc & 0x8000 else crc << 1
            crc &= 0xFFFF
    return crc


def encode(chan, payload):
    body = struct.pack("<BH", chan, len(payload)) + payload
    return b"\xA5\x5A" + body + struct.pack("<H", crc16(body))


class Decoder:
    def __init__(self):
        self.buf = b""
        self.bad = 0

    def push(self, data):
        self.buf += data
        out = []
        while True:
            i = self.buf.find(b"\xA5\x5A")
            if i < 0:
                self.buf = self.buf[-1:] if self.buf.endswith(b"\xA5") else b""
                return out
            self.buf = self.buf[i:]
            if len(self.buf) < 5:
                return out
            chan, n = struct.unpack_from("<BH", self.buf, 2)
            if n > 1024:
                self.bad += 1
                self.buf = self.buf[2:]
                continue
            if len(self.buf) < 7 + n:
                return out
            (crc,) = struct.unpack_from("<H", self.buf, 5 + n)
            if crc != crc16(self.buf[2:5 + n]):
                self.bad += 1
                self.buf = self.buf[2:]
                continue
            out.append((chan, self.buf[5:5 + n]))
            self.buf = self.buf[7 + n:]


class Mcu:
    def __init__(self, a):
        self.body = B.Body(a.kind, ball=a.ball, table=a.table, box=a.box)
        self.rng = np.random.default_rng(7)
        self.home = self.stand_pose(a.kind)
        self.body.reset(self.home)
        self.body.write(self.home)
        self.seq = 0
        self.last_target = None  # 最后一次收到目标的时间（墙上的钟）
        self.targets = 0
        self.mode = 1
        self.volts = a.volts
        self.drain = a.drain / 60.0
        self.temps = [float(ROOM_C)] * 15
        self.heating = SERVO_IDS.index(a.hot) if a.hot else None
        self.hot = False
        self.lifts = a.lift or []
        self.pushes = sorted(a.push or [])
        self.pins = a.pin or []
        self.jolt = self.spin = 0.0
        self.pinning = False
        self.lifted = None  # 手是从哪提起来的（世界坐标）
        self.mouth = 0.0  # app 给嘴的目标（弧度），仿真里没有嘴
        # 总线上的舵机：号 → 寄存器。--swap 的那个换成了出厂的 1 号；给了 --swap-at 就到点再换。
        self.bus = {}
        self.swap_at = a.swap_at
        for j, sid in enumerate(SERVO_IDS):
            if sid == a.gone:
                continue
            now = 1 if sid == a.swap and a.swap_at is None else sid
            self.bus[now] = dict(joint=j, model=777, kp=32, kd=32, kp_ram=32, kd_ram=32, unload=0x2C, ma=0)
        self.swap = a.swap

    def swap_step(self, t):
        """--swap-at：到点拔掉那个舵机，3 秒以后插上新的。"""
        if self.swap_at is None or t < self.swap_at:
            return
        if self.swap in self.bus:
            self.unplugged = self.bus.pop(self.swap)
            print(f"  {t:6.1f} 秒  拔掉 {self.swap} 号舵机", flush=True)
        elif t >= self.swap_at + 3:
            self.bus[1] = self.unplugged
            self.swap_at = None
            print(f"  {t:6.1f} 秒  插上新舵机（1 号）", flush=True)

    def shove(self, t):
        """--push：到点推躯干一下，0.15 秒。"""
        if self.pushes and t >= self.pushes[0][0]:
            _, fx, fy, *fz = self.pushes.pop(0)
            fz = fz[0] if fz else 0.0
            self.body.push([fx, fy, fz], 0.15)
            print(f"  {t:6.1f} 秒  推了一下（{fx:+.0f}, {fy:+.0f}, {fz:+.0f} 牛）", flush=True)

    def pin(self, t):
        """--pin：t0 到 t1 卡住了，整个身体不动，爬不起来。"""
        on = any(t0 <= t < t1 for t0, t1 in self.pins)
        if on != self.pinning:
            self.pinning = on
            self.body.pin(on)
            print(f"  {t:6.1f} 秒  鸭子{'卡住了' if on else '松开了'}", flush=True)

    def lift(self, t):
        """--lift 的手：每段在 t0 抓住躯干，0.5 秒提起 0.2 米，拿着；t1 起 0.5 秒放回原来的高度，放手。"""
        b = self.body
        for t0, t1 in self.lifts:
            if t0 <= t < t1 + 0.5:
                if self.lifted is None:
                    self.lifted = b.d.xpos[b.trunk].copy()
                    print(f"  {t:6.1f} 秒  手把鸭子提起来", flush=True)
                up = min(t - t0, 0.5, max(0.0, t1 + 0.5 - t)) / 0.5 * 0.2
                b.hand(self.lifted + [0.0, 0.0, up])
                return
        if self.lifted is not None:
            self.lifted = None
            b.hand(None)
            print(f"  {t:6.1f} 秒  手放回地上", flush=True)

    @staticmethod
    def stand_pose(kind):
        # 站姿是策略文件里的 default_joint_pos（MCU 固件里也存一份）。
        from duck import Policy
        return Policy("roller" if kind == "roller" else "walk").home

    def sensor(self):
        b = self.body
        q, dq = b.joints()
        flags = (0 if b.relaxed else 1) | (2 if self.hot else 0)
        self.seq += 1
        acc, gyro = b.accel(), b.gyro_rad()
        # 到下一行 --trace 之间，加速度计比重力差得最多的、转得最快的。
        self.jolt = max(self.jolt, abs(float(np.linalg.norm(acc)) - 9.81))
        self.spin = max(self.spin, float(np.linalg.norm(gyro)))
        return SENSOR.pack(1, self.seq, int(b.d.time * 1e6) & 0xFFFFFFFF,
                           *q, 0.0, *dq, 0.0, *acc, *gyro, flags)

    def tool(self, t):
        """舵机工具（类型 6）：照真 MCU 的样子改寄存器，回类型 7。查总线、改号、存增益、设保护要舵机放松着。"""
        relaxed, op = self.body.relaxed, t[0]
        if op == 1:
            if not relaxed:
                print("  查总线：舵机在用力，不做", flush=True)
                return bytes([7, 1, 0, 0])
            ids = sorted(self.bus)
            print(f"  查总线：{len(ids)} 个回了话（{' '.join(map(str, ids))}）", flush=True)
            out = bytes([7, 1, 1, len(ids)])
            for i in ids:
                j = self.bus[i]["joint"]
                out += struct.pack("<BHBB", i, self.bus[i]["model"], max(0, min(255, round(self.volts * 10))), int(self.temps[j]))
            return out
        if op == 2 and len(t) >= 3:
            fr, to = t[1], t[2]
            ok = relaxed and fr in self.bus and to not in self.bus and to < 254
            if ok:
                self.bus[to] = self.bus.pop(fr)
            print(f"  改号 {fr} → {to}：{'好了' if ok else '没做'}", flush=True)
            return bytes([7, 2, int(ok), fr, to])
        if op == 3 and len(t) >= 5 and t[1] < 15:
            j, kp, kd, save = t[1], t[2], t[3], t[4]
            s = next((s for s in self.bus.values() if s["joint"] == j and SERVO_IDS[j] in self.bus and self.bus[SERVO_IDS[j]] is s), None)
            ok = s is not None and not (save and not relaxed)
            if ok:
                s["kp_ram"], s["kd_ram"] = kp, kd
                if save:
                    s["kp"], s["kd"] = kp, kd
            print(f"  {SERVO_IDS[j]} 号的增益 KP {kp} KD {kd}{'（存）' if save else ''}：{'好了' if ok else '没做'}", flush=True)
            return bytes([7, 3, int(ok), j, s["kp_ram"] if ok else 0, s["kd_ram"] if ok else 0, save])
        if op == 4 and len(t) >= 4:
            on, ma = t[1], t[2] | t[3] << 8
            missing = 0
            for j, sid in enumerate(SERVO_IDS):
                s = self.bus.get(sid)
                if not relaxed or s is None:
                    missing |= 1 << j
                    continue
                s["unload"] = 0x0D if on else 0x04
                if ma:
                    s["ma"] = round(ma / 6.5)
            print(f"  保护{'开' if on else '关'}，保护电流 {ma} 毫安：{'好了' if not missing else f'{bin(missing).count(chr(49))} 个没写成'}", flush=True)
            return bytes([7, 4, int(missing == 0), on]) + struct.pack("<H", missing)
        return None

    def range(self, which):
        """一帧测距：0 前、1 后。量到的加一点噪声（±2 毫米上下）。"""
        d = self.body.range_m("front" if which == 0 else "back")
        if d is None:
            return RANGE.pack(8, which, 0, 1, 0)
        mm = int(np.clip(round(d * 1000 + self.rng.normal(0, 2)), 0, 65535))
        return RANGE.pack(8, which, mm, 0, 3 * 128)

    def got(self, payload, now):
        """收一帧 app 的；要回的帧返回出去。"""
        if len(payload) == 4 and payload[0] == 9 and payload[1] == 1:
            print(f"  后面的测距：串扰补偿改成 {payload[2] | payload[3] << 8}（/128 MCPS）", flush=True)
            return None
        if len(payload) >= 2 and payload[0] == 6:
            return self.tool(payload[1:])
        if len(payload) == 2 and payload[0] == 3 and payload[1] < 15:
            ok = self.body.relaxed
            print(f"  中位校准关节 {payload[1]}：{'好了' if ok else '舵机在用力，不做'}", flush=True)
            return bytes([4, payload[1], int(ok)])
        if len(payload) != TARGET.size or payload[0] != 2:
            return
        v = TARGET.unpack(payload)
        if self.mode and not v[1]:
            print(f"  {self.body.d.time:6.2f} 秒  app 让舵机放松（歪 {self.tilt():.0f}°）", flush=True)
        self.mode = v[1]
        self.body.relaxed = self.mode == 0 or self.hot
        if self.mode:
            self.body.write(v[2:16])  # 第 15 个是嘴，仿真里没有：记下来写进 trace
            self.mouth = v[16]
        self.last_target = now
        self.targets += 1

    def warm(self, dt):
        """电池慢慢掉；--hot 的那个舵机用着力时一秒热 2°C，放松时一秒凉 1°C。"""
        self.volts -= self.drain * dt
        if self.heating is not None:
            t = self.temps[self.heating]
            self.temps[self.heating] = t + 2 * dt if not self.body.relaxed else max(ROOM_C, t - dt)
        top = max(self.temps)
        if not self.hot and top >= HOT_C:
            self.hot = True
            self.body.relaxed = True
            print(f"  舵机 {top:.0f}°C，太热：放松", flush=True)
        elif self.hot and top < COOL_C:
            self.hot = False
            print(f"  舵机凉下来了（{top:.0f}°C）", flush=True)

    def health(self):
        # 号不对的舵机，真 MCU 问不到它：三项都是 0。
        here = [sid in self.bus for sid in SERVO_IDS]
        temps = bytes(int(t) if h else 0 for t, h in zip(self.temps, here))
        volts = bytes(max(0, min(255, round(self.volts * 10))) if h else 0 for h in here)
        return b"\x05" + temps + volts + bytes(15)

    def check_stale(self, now):
        if self.last_target is not None and now - self.last_target > STALE_S and not self.body.relaxed:
            self.body.relaxed = True
            print("  目标断了 0.5 秒：舵机放松", flush=True)

    def tilt(self):
        return math.degrees(math.acos(max(-1.0, min(1.0, -self.body.gravity()[2]))))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--port", type=int, default=7600)
    p.add_argument("--unix", help="不开 TCP 口，去连这个 unix socket（QEMU 的串口那头），断了每半秒再连")
    p.add_argument("--kind", default="duck", choices=list(B.KINDS))
    p.add_argument("--ball", action="store_true", help="脚前面放一个球（踢球用）")
    p.add_argument("--table", type=lambda v: tuple(map(float, v.split(","))),
                   help="前,后：鸭子站在桌上，前面、后面这么多米是桌边（桌子 0.5 米高）")
    p.add_argument("--box", type=float, help="前面这么多米放一个 12 厘米高的箱子")
    p.add_argument("--secs", type=float, help="跑这么多秒就停（不给就一直跑）")
    p.add_argument("--trace", help="每 0.1 秒记一行 JSON：时间、位置、高度、朝向、歪多少、舵机")
    p.add_argument("--video", help="录成 mp4（要 ffmpeg），25 帧每秒")
    p.add_argument("--volts", type=float, default=8.0, help="电池开始时几伏（满电 8.4）")
    p.add_argument("--drain", type=float, default=0.0, help="电池一分钟掉几伏")
    p.add_argument("--hot", type=int, help="这个舵机用着力时一秒热 2°C（舵机号）")
    p.add_argument("--swap", type=int, help="这个舵机换成了新的：总线上它是 1 号（舵机号）")
    p.add_argument("--swap-at", type=float, help="--swap 到第几秒才换：这时拔掉，3 秒以后插上新的")
    p.add_argument("--gone", type=int, help="这个舵机没接上：总线上没有它，体况里三项是 0（舵机号）")
    p.add_argument("--no-range", action="append", choices=["front", "back"], default=[], help="这个测距没接：不发它的帧")
    p.add_argument("--no-imu", action="store_true", help="IMU 读不到：不发传感器帧，体况、测距照发")
    p.add_argument("--push", action="append", type=lambda v: tuple(map(float, v.split(","))),
                   help="t,fx,fy[,fz]：第 t 秒推躯干 0.15 秒，力是 fx、fy、fz 牛（x 往前，y 往左，z 往上；可以给几次）")
    p.add_argument("--pin", action="append", type=lambda v: tuple(map(float, v.split(","))),
                   help="t0,t1：第 t0 秒卡住，整个身体不动，第 t1 秒松开（爬不起来；可以给几次）")
    p.add_argument("--lift", action="append", type=lambda v: tuple(map(float, v.split(","))),
                   help="t0,t1：第 t0 秒一只手把鸭子提起 0.2 米，第 t1 秒放回地上（可以给几次）")
    a = p.parse_args()

    mcu = Mcu(a)
    if a.ball:
        mcu.body.reset(mcu.home, ball=(0.11, 0.0413))
        mcu.body.write(mcu.home)
    sel = selectors.DefaultSelector()
    srv = None
    if a.unix:
        print(f"仿真的 MCU 去连 {a.unix}，等运行时连上来", flush=True)
    else:
        srv = socket.create_server(("127.0.0.1", a.port))
        srv.setblocking(False)
        sel.register(srv, selectors.EVENT_READ)
        print(f"仿真的 MCU 在 tcp:127.0.0.1:{a.port}，等运行时连上来", flush=True)
    conn, dec = None, Decoder()
    next_dial = 0.0

    trace = open(a.trace, "w") if a.trace else None
    ff = renderer = cam = None
    if a.video:
        import mujoco
        renderer = mujoco.Renderer(mcu.body.m, 360, 480)
        cam = mujoco.MjvCamera()
        cam.type = mujoco.mjtCamera.mjCAMERA_TRACKING
        cam.trackbodyid = mcu.body.trunk
        cam.distance, cam.azimuth, cam.elevation = 0.7, 135, -20
        ff = subprocess.Popen(
            ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
             "-s", "480x360", "-r", "25", "-i", "-", "-pix_fmt", "yuv420p", a.video],
            stdin=subprocess.PIPE)

    t0 = time.monotonic()
    step, late, last_print, last_targets = 0, 0, 0.0, 0
    try:
        while a.secs is None or step * B.TIMESTEP < a.secs:
            # 跟着墙上的钟：第 step 步在 t0 + step × 4 毫秒。落后超过 0.1 秒就不追了。
            due = t0 + step * B.TIMESTEP
            now = time.monotonic()
            wait = max(0.0, due - now)
            if now - due > 0.1:
                late += 1
                t0 = now - step * B.TIMESTEP
            if a.unix and conn is None and now >= next_dial:
                # QEMU 的串口：socket 一直在，运行时开没开串口这头看不出来。连上就算连着。
                next_dial = now + 0.5
                try:
                    c = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    c.connect(a.unix)
                    c.setblocking(False)
                    sel.register(c, selectors.EVENT_READ)
                    conn, dec = c, Decoder()
                    print(f"  {step * B.TIMESTEP:6.1f} 秒  连上了 {a.unix}", flush=True)
                except OSError:
                    pass
            for key, _ in (sel.select(timeout=wait) if sel.get_map() else []):  # 没有可等的，下面睡到点
                if key.fileobj is srv:
                    c, _ = srv.accept()
                    if conn is not None:
                        sel.unregister(conn)
                        conn.close()
                    c.setblocking(False)
                    c.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                    sel.register(c, selectors.EVENT_READ)
                    conn, dec = c, Decoder()
                    print(f"  {step * B.TIMESTEP:6.1f} 秒  运行时连上了", flush=True)
                    conn.sendall(encode(SYSTEM, "LOG 仿真的 MCU：连上了".encode()))
                else:
                    try:
                        data = conn.recv(65536)
                    except (BlockingIOError, InterruptedError):
                        data = None
                    except OSError:
                        data = b""
                    if data == b"":
                        print(f"  {step * B.TIMESTEP:6.1f} 秒  运行时断了", flush=True)
                        sel.unregister(conn)
                        conn.close()
                        conn = None
                    elif data:
                        for chan, payload in dec.push(data):
                            if chan == APP and (reply := mcu.got(payload, time.monotonic())):
                                conn.sendall(encode(APP, reply))
            while time.monotonic() < due:
                time.sleep(max(0.0, due - time.monotonic()))
            mcu.check_stale(time.monotonic())
            mcu.warm(B.TIMESTEP)
            mcu.lift(step * B.TIMESTEP)
            mcu.shove(step * B.TIMESTEP)
            mcu.pin(step * B.TIMESTEP)
            mcu.swap_step(step * B.TIMESTEP)
            mcu.body.step()
            step += 1
            if step % HEALTH_EVERY == 0 and conn is not None:
                try:
                    conn.sendall(encode(APP, mcu.health()))
                except OSError:
                    pass
            if step % RANGE_EVERY == 0 and conn is not None:
                try:
                    conn.sendall(b"".join(encode(APP, mcu.range(i)) for i, k in enumerate(["front", "back"]) if k not in a.no_range))
                except OSError:
                    pass
            if step % SENSOR_EVERY == 0 and conn is not None and not a.no_imu:
                try:
                    conn.sendall(encode(APP, mcu.sensor()))
                except OSError:
                    pass
            t = step * B.TIMESTEP
            if ff and step % 10 == 0:
                renderer.update_scene(mcu.body.d, cam)
                ff.stdin.write(renderer.render().tobytes())
            if trace and step % 25 == 0:
                x, y, z, yaw = mcu.body.where()
                row = dict(t=round(t, 2), x=round(x, 4), y=round(y, 4), z=round(z, 4),
                           yaw=round(yaw, 4), tilt=round(mcu.tilt(), 1),
                           relaxed=mcu.body.relaxed, targets=mcu.targets,
                           volts=round(mcu.volts, 2), hottest=round(max(mcu.temps), 1),
                           held=mcu.lifted is not None, mouth=round(float(mcu.mouth), 3), effort=round(mcu.body.effort, 2),
                           jolt=round(mcu.jolt, 2), spin=round(mcu.spin, 2),
                           legs_dq=round(float(np.abs(mcu.body.joints()[1][[0, 1, 2, 3, 4, 9, 10, 11, 12, 13]]).mean()), 3))
                mcu.jolt = mcu.spin = 0.0
                for k in ("front", "back"):
                    rm = mcu.body.range_m(k)
                    row[f"{k}_mm"] = None if rm is None else round(rm * 1000)
                if mcu.body.ball is not None:
                    row["ball_x"] = round(float(mcu.body.ball_xy()[0]), 4)
                trace.write(json.dumps(row) + "\n")
            if t - last_print >= 1.0:
                last_print = t
                x, y, z, yaw = mcu.body.where()
                rate = mcu.targets - last_targets
                last_targets = mcu.targets
                print(f"  {t:6.1f} 秒  {'连着' if conn else '没连'}  目标 {rate}/秒"
                      f"  x={x:+.2f} y={y:+.2f} 米  高 {z:.3f}  朝向 {math.degrees(yaw):+.0f}°"
                      f"  歪 {mcu.tilt():.0f}°  舵机{'放松' if mcu.body.relaxed else '用力'}", flush=True)
    except KeyboardInterrupt:
        pass
    finally:
        if trace:
            trace.close()
        if ff:
            ff.stdin.close()
            ff.wait()
            renderer.close()
        if late:
            print(f"有 {late} 次物理落后墙上的钟 0.1 秒以上（这台机器算不过来）")
        if dec.bad:
            print(f"丢了 {dec.bad} 个坏帧")


if __name__ == "__main__":
    main()
