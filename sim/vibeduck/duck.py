# /// script
# requires-python = ">=3.12,<3.14"
# dependencies = ["mujoco==3.17.0", "numpy", "onnxruntime", "colorama"]
# ///
"""XGO 的八个策略在仿真里跑：走、转头、坐下站起、踢球、翻跟头、叼东西、爬起来、轮滑。

控制回路照 XGO 的运行时（xgoduck_runtime_arduino 的 controller.py、recovery.py）：
拼 61 个输入，选策略，摔了先保持站姿再爬起来。动作不滤波，和训练一样。
这是对照用的：设备上这些事归鸭子 app，用 Rust 写（ADR 0021）。那边要和这里对得上。

  uv run sim/vibeduck/duck.py --check              验收全部动作
  uv run sim/vibeduck/duck.py --check 踢球 翻跟头    只验名字里带这些字的
  uv run sim/vibeduck/duck.py --cmd 0.15,0,0       走 10 秒，每秒打一行位置
  uv run sim/vibeduck/duck.py --video 目录          每个动作录一段，再接成 全部.mp4（要 ffmpeg）
"""

import argparse
import math
import subprocess
import sys

import numpy as np
import onnxruntime as ort

import body as B

POLICY_DIR = B.OUT / "xgoduck_runtime_arduino/python"
POLICIES = {
    "walk": "xgoduck_walk", "getup": "xgoduck_getup", "sitstand": "xgoduck_sitstand",
    "pick": "xgoduck_pick", "roulade": "xgoduck_roulade", "roller": "xgoduck_roller",
    "kick-left": "xgoduck_ballkick_left", "kick-right": "xgoduck_ballkick_right",
}
ZERO3, ZERO4 = (0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 0.0)


class Policy:
    def __init__(self, name):
        self.sess = ort.InferenceSession(str(POLICY_DIR / f"{POLICIES[name]}.onnx"),
                                         providers=["CPUExecutionProvider"])
        meta = self.sess.get_modelmeta().custom_metadata_map
        assert tuple(meta["joint_names"].split(",")) == B.JOINTS, f"{name}：关节顺序变了"
        assert float(meta["action_scale"]) == 1.0
        # 这个策略的站姿。输入和输出都是相对它的弧度。
        self.home = np.array([float(v) for v in meta["default_joint_pos"].split(",")])
        self.input = self.sess.get_inputs()[0].name

    def run(self, obs):
        return self.sess.run(None, {self.input: obs[None].astype(np.float32)})[0][0].astype(float)


class Duck:
    """控制回路：每 20 毫秒拼输入、选策略、给目标角度。摔倒和爬起来照 XGO 的 recovery.py。"""

    FALL_DEG, FALL_S = 55.0, 0.15  # 歪过 55° 满 0.15 秒算摔了
    HOLD_S = 1.0  # 摔了先保持站姿 1 秒
    STAND_DEG, STAND_S = 15.0, 1.0  # 爬起来：歪不到 15° 满 1 秒

    def __init__(self, body):
        self.body = body
        self.policies = {n: Policy(n) for n in POLICIES}

    def reset(self, pose="walk", **at):
        self.body.reset(self.policies[pose].home, **at)
        self.vel = np.zeros(14)
        self.last = np.zeros(14)
        self.current = None
        self.phase, self.timer, self.falls = "walk", 0.0, 0

    def tilt(self):
        return math.degrees(math.acos(max(-1.0, min(1.0, -self.body.gravity()[2]))))

    def recover(self, rolling):
        """返回现在该谁管：walk（照命令）、hold（保持站姿）、getup（爬起来）。"""
        tilt, dt = self.tilt(), 0.02
        if self.phase == "walk":
            self.timer = self.timer + dt if tilt > self.FALL_DEG and not rolling else 0.0
            if self.timer >= self.FALL_S:
                self.phase, self.timer = "hold", 0.0
                self.falls += 1
        elif self.phase == "hold":
            self.timer += dt
            if self.timer >= self.HOLD_S:
                self.phase, self.timer = "getup", 0.0
        elif self.phase == "getup":
            self.timer = self.timer + dt if tilt < self.STAND_DEG else 0.0
            if self.timer >= self.STAND_S:
                self.phase, self.timer = "walk", 0.0
        return self.phase

    def tick(self, name, twist=ZERO3, head=ZERO4):
        phase = self.recover(rolling=name == "roulade")
        if phase != "walk":
            name, twist, head = "getup", ZERO3, ZERO4
        p = self.policies[name]
        if name != self.current:  # 换策略时上一次的动作清零，XGO 的运行时也这样
            self.last = np.zeros(14)
            self.current = name
        if phase == "hold":
            target = p.home
        else:
            q, dq = self.body.joints()
            obs = np.concatenate([
                self.body.gyro_rad(),  # 0–2 躯干角速度
                self.body.gravity(),  # 3–5 重力方向
                q - p.home,  # 6–19 关节角度，减站姿
                self.vel,  # 20–33 关节角速度，晚一个周期（训练这样，舵机报的速度也晚）
                self.last,  # 34–47 上一次的动作
                twist,  # 48–50 走路：前进、横移、转向；坐下：1 是坐；叼东西：相位
                head,  # 51–54 头的姿势：脖子俯仰、头俯仰、头左右、头侧歪
                np.zeros(6),  # 55–60 身体的姿势：这几个策略都没用
            ])
            self.last = p.run(obs)
            target = p.home + self.last
        self.vel = self.body.joints()[1]
        self.body.write(target)
        self.body.tick()


def pick_phase(t):
    """叼东西一圈 4 秒。XGO 的运行时把相位当成转向命令给：(cos, sin, 0)。"""
    a = 2 * math.pi * min(t / 4.0, 1.0)
    return (math.cos(a), math.sin(a), 0.0)


def lying(axis, deg):
    """躺倒的朝向：绕 x（侧躺）或 y（仰面、趴着）转 deg 度。"""
    h = math.radians(deg) / 2
    return (math.cos(h), math.sin(h), 0.0, 0.0) if axis == "x" else (math.cos(h), 0.0, math.sin(h), 0.0)


# 每一项：名字、哪只鸭子、怎么开始、一段一段的命令（策略、秒、命令、头）、过的条件。
# 条件拿到一份记录 r：每 20 毫秒一行，见 record()。
def S(policy, secs, twist=ZERO3, head=ZERO4):
    return (policy, secs, twist, head)


CASES = [
    ("站着", "duck", {}, [S("walk", 5)],
     lambda r: r.dist() < 0.05 and r.upright()),
    ("前进", "duck", {}, [S("walk", 10, (0.15, 0, 0))],
     lambda r: r.x[-1] > 0.6 and abs(r.y[-1]) < 0.3 and r.falls == 0),
    ("后退", "duck", {}, [S("walk", 10, (-0.15, 0, 0))],
     lambda r: r.x[-1] < -0.6 and abs(r.y[-1]) < 0.3 and r.falls == 0),
    ("左转", "duck", {}, [S("walk", 5, (0, 0, 0.8))], lambda r: r.turned > 1.5 and r.falls == 0),
    ("右转", "duck", {}, [S("walk", 5, (0, 0, -0.8))], lambda r: r.turned < -1.5 and r.falls == 0),
    # XGO 11-05 的走路策略横着挪得慢一点：0.31 米变成 0.30 米。线从 0.3 放到 0.25。
    ("横移", "duck", {}, [S("walk", 5, (0, 0.2, 0))], lambda r: r.y[-1] > 0.25 and r.falls == 0),
    ("转头", "duck", {}, [S("walk", 1), S("walk", 2, head=(0, 0, 1, 0)), S("walk", 2, head=(0, 0, -1, 0)),
                          S("walk", 2, head=(1, 0, 0, 0)), S("walk", 1)],
     lambda r: r.head_yaw.max() > 0.5 and r.head_yaw.min() < -0.5 and r.falls == 0),
    ("坐下站起", "duck", {}, [S("walk", 1), S("sitstand", 3, (1, 0, 0)), S("sitstand", 1), S("walk", 2)],
     lambda r: r.z[r.seg == 1].min() < 0.10 and r.upright() and r.falls == 0),
    ("左脚踢球", "duck", {"ball": (0.11, 0.0413)}, [S("walk", 1), S("kick-left", 0.4), S("walk", 3)],
     lambda r: r.ball_x[-1] > 0.4 and r.upright() and r.falls == 0),
    ("右脚踢球", "duck", {"ball": (0.11, -0.0413)}, [S("walk", 1), S("kick-right", 0.4), S("walk", 3)],
     lambda r: r.ball_x[-1] > 0.4 and r.upright() and r.falls == 0),
    ("翻跟头", "duck", {}, [S("walk", 1), S("roulade", 1.7), S("walk", 6)],
     lambda r: r.gz.max() > 0.5 and r.upright()),
    ("叼东西", "duck", {}, [S("walk", 1), S("pick", 4, pick_phase), S("walk", 2)],
     lambda r: r.mouth.min() < 0.03 and r.upright() and r.falls == 0),
    ("仰面爬起来", "duck", {"z": 0.2, "quat": lying("y", -90)}, [S("walk", 8)], lambda r: r.upright()),
    ("趴着爬起来", "duck", {"z": 0.2, "quat": lying("y", 90)}, [S("walk", 8)], lambda r: r.upright()),
    ("侧躺爬起来", "duck", {"z": 0.2, "quat": lying("x", 90)}, [S("walk", 8)], lambda r: r.upright()),
    ("轮滑", "roller", {}, [S("roller", 6, (0.2, 0, 0))], lambda r: r.x[-1] > 0.3 and r.falls == 0),
]


class Record:
    def __init__(self):
        self.rows = []

    def add(self, seg, duck):
        b = duck.body
        x, y, z, yaw = b.where()
        q = b.joints()[0]
        bx = b.ball_xy()[0] if b.ball is not None else 0.0
        self.rows.append((seg, x, y, z, yaw, b.gravity()[2], b.site_z("mouth_tip"),
                          q[7] - duck.policies["walk"].home[7], bx, duck.tilt()))

    def done(self, falls):
        a = np.array(self.rows)
        (self.seg, self.x, self.y, self.z, yaw, self.gz, self.mouth,
         self.head_yaw, self.ball_x, self.tilt) = a.T
        self.turned = np.sum((np.diff(yaw) + math.pi) % (2 * math.pi) - math.pi)
        self.falls = falls
        return self

    def dist(self):
        return math.hypot(self.x[-1], self.y[-1])

    def upright(self):
        """最后一秒一直站着：歪不到 15°。"""
        return bool(self.tilt[-50:].max() < 15)


def play(duck, segments, at, each=None):
    duck.reset("roller" if duck.body.kind is B.KINDS["roller"] else "walk", **at)
    rec = Record()
    for i, (name, secs, twist, head) in enumerate(segments):
        for k in range(int(round(secs * 50))):
            cmd = twist(k * 0.02) if callable(twist) else twist
            duck.tick(name, np.array(cmd, float), np.array(head, float))
            rec.add(i, duck)
            if each:
                each()
    return rec.done(duck.falls)


def ducks():
    cache = {}

    def get(kind, ball):
        key = (kind, ball)
        if key not in cache:
            cache[key] = Duck(B.Body(kind, ball=ball))
        return cache[key]
    return get


def chosen(words):
    return [c for c in CASES if not words or any(w in c[0] for w in words)]


def check(words):
    get, bad = ducks(), 0
    for name, kind, at, segments, ok in chosen(words):
        r = play(get(kind, "ball" in at), segments, at)
        good = ok(r)
        bad += not good
        secs = sum(s[1] for s in segments)
        print(f"{'过' if good else '没过'}  {name} {secs:g} 秒：x={r.x[-1]:+.2f} y={r.y[-1]:+.2f} 米"
              f"  转了 {math.degrees(r.turned):+.0f}°  最低 {r.z.min():.3f} 米  嘴最低 {r.mouth.min():.3f} 米"
              f"  头转 {r.head_yaw.min():+.2f}…{r.head_yaw.max():+.2f}  倒过来 {r.gz.max():+.2f}"
              + (f"  球 {r.ball_x[-1]:.2f} 米" if "ball" in at else "")
              + (f"  摔了 {r.falls} 次" if r.falls else ""))
    sys.exit(1 if bad else 0)


def video(words, out):
    import mujoco
    from pathlib import Path

    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    get, clips = ducks(), []
    for name, kind, at, segments, _ in chosen(words):
        duck = get(kind, "ball" in at)
        r = mujoco.Renderer(duck.body.m, 480, 640)
        cam = mujoco.MjvCamera()
        cam.type = mujoco.mjtCamera.mjCAMERA_TRACKING
        cam.trackbodyid = duck.body.trunk
        cam.distance, cam.azimuth, cam.elevation = 0.7, 135, -20
        path = out / f"{name}.mp4"
        ff = subprocess.Popen(
            ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
             "-s", "640x480", "-r", "50", "-i", "-", "-pix_fmt", "yuv420p", str(path)],
            stdin=subprocess.PIPE)

        def frame():
            r.update_scene(duck.body.d, cam)
            ff.stdin.write(r.render().tobytes())

        play(duck, segments, at, frame)
        ff.stdin.close()
        ff.wait()
        r.close()
        clips.append(path)
        print(f"录好了：{path}")
    if len(clips) > 1:
        lst = out / "clips.txt"
        lst.write_text("".join(f"file '{c.resolve()}'\n" for c in clips))
        subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-f", "concat", "-safe", "0",
                        "-i", str(lst), "-c", "copy", str(out / "全部.mp4")], check=True)
        lst.unlink()
        print(f"接好了：{out / '全部.mp4'}")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--check", nargs="*", metavar="名字")
    p.add_argument("--cmd", help="前进,横移,转向，比如 0.15,0,0")
    p.add_argument("--secs", type=float, default=10)
    p.add_argument("--video", metavar="目录")
    p.add_argument("names", nargs="*", help="--video 只录名字里带这些字的")
    a = p.parse_args()
    if a.check is not None:
        check(a.check)
    elif a.video:
        video(a.names, a.video)
    else:
        duck = Duck(B.Body())
        cmd = [float(v) for v in (a.cmd or "0.15,0,0").split(",")]
        n = [0]

        def each():
            n[0] += 1
            if n[0] % 50 == 0:
                x, y, z, yaw = duck.body.where()
                print(f"{n[0] / 50:4.0f} 秒  x={x:+.2f} m  y={y:+.2f} m  高 {z:.3f} m  朝向 {math.degrees(yaw):+.0f}°")

        play(duck, [S("walk", a.secs, cmd)], {}, each)
        if duck.falls:
            sys.exit(f"摔了 {duck.falls} 次")


if __name__ == "__main__":
    main()
