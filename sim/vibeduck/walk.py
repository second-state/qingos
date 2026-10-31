# /// script
# requires-python = ">=3.12,<3.14"
# dependencies = ["mujoco==3.17.0", "numpy", "onnxruntime", "colorama"]
# ///
"""XGO 的走路策略在仿真里走。拼输入的办法照训练（xgoduck_rl 的 velocity 任务）。

这是对照用的：设备上策略在鸭子 app 里跑，用 Rust 写（ADR 0021）。
那边拼出来的输入、算出来的动作，要和这里的对得上。

  uv run sim/vibeduck/walk.py --check            验收：站、前进、后退、转弯，都不能摔
  uv run sim/vibeduck/walk.py --cmd 0.15,0,0     走 10 秒，每秒打一行位置
  uv run sim/vibeduck/walk.py --video a.mp4      走一圈（站、前进、左转、后退、停），录成视频，要 ffmpeg
"""

import argparse
import math
import subprocess
import sys

import numpy as np
import onnxruntime as ort

import body as B

POLICY = B.OUT / "xgoduck_runtime_arduino/python/xgoduck_walk.onnx"

# 一圈：（秒，前进 m/s，横移 m/s，转向 rad/s）
TOUR = ((2, 0, 0, 0), (5, 0.15, 0, 0), (4, 0, 0, 0.8), (4, -0.15, 0, 0), (3, 0, 0, 0))


class Control:
    """拼 61 个输入，跑策略，给 14 个目标角度。"""

    def __init__(self):
        self.sess = ort.InferenceSession(str(POLICY), providers=["CPUExecutionProvider"])
        meta = self.sess.get_modelmeta().custom_metadata_map
        assert tuple(meta["joint_names"].split(",")) == B.JOINTS, "策略的关节顺序变了"
        assert float(meta["action_scale"]) == 1.0
        # 站姿：髋、踝 ±22°，脖子和头 20°。策略的输入和输出都是相对它的弧度。
        self.home = np.array([float(v) for v in meta["default_joint_pos"].split(",")])
        self.input = self.sess.get_inputs()[0].name
        self.reset()

    def reset(self):
        self.last = np.zeros(14)
        self.vel = np.zeros(14)

    def act(self, body, cmd):
        q, dq = body.joints()
        obs = np.concatenate([
            body.gyro_rad(),  # 0–2 躯干角速度
            body.gravity(),  # 3–5 重力方向
            q - self.home,  # 6–19 关节角度，减站姿
            self.vel,  # 20–33 关节角速度，晚一个周期（训练这样，舵机报的速度也晚）
            self.last,  # 34–47 上一次的动作
            cmd,  # 48–50 前进、横移、转向
            np.zeros(4),  # 51–54 头的姿势命令：不动
            np.zeros(6),  # 55–60 身体的姿势命令：走路策略没用
        ]).astype(np.float32)
        self.vel = dq
        self.last = self.sess.run(None, {self.input: obs[None]})[0][0].astype(float)
        return self.home + self.last


def run(body, ctl, cmd, secs, each=None):
    """从站姿开始，按命令走 secs 秒。返回 (摔了没有, 转过的角度)。"""
    body.reset(ctl.home)
    ctl.reset()
    turned, yaw0 = 0.0, body.where()[3]
    for k in range(int(secs * 50)):
        body.write(ctl.act(body, np.array(cmd, dtype=float)))
        body.tick()
        if body.gravity()[2] > -0.5:
            return True, turned
        yaw = body.where()[3]
        turned += (yaw - yaw0 + math.pi) % (2 * math.pi) - math.pi
        yaw0 = yaw
        if each:
            each(k)
    return False, turned


def check(body, ctl):
    """每一项：名字、命令、秒数、过的条件。"""
    cases = (
        ("站着", (0, 0, 0), 5, lambda x, y, t: math.hypot(x, y) < 0.05),
        ("前进", (0.15, 0, 0), 10, lambda x, y, t: x > 0.6 and abs(y) < 0.3),
        ("后退", (-0.15, 0, 0), 10, lambda x, y, t: x < -0.6 and abs(y) < 0.3),
        ("左转", (0, 0, 0.8), 5, lambda x, y, t: t > 1.5),
        ("右转", (0, 0, -0.8), 5, lambda x, y, t: t < -1.5),
        ("横移", (0, 0.2, 0), 5, lambda x, y, t: y > 0.3),
    )
    bad = 0
    for name, cmd, secs, ok in cases:
        fell, turned = run(body, ctl, cmd, secs)
        x, y, _, _ = body.where()
        good = not fell and ok(x, y, turned)
        bad += not good
        print(f"{'过' if good else '没过'}  {name} {cmd} {secs} 秒：x={x:+.2f} m  y={y:+.2f} m"
              f"  转了 {math.degrees(turned):+.0f}°{'  摔了' if fell else ''}")
    sys.exit(1 if bad else 0)


def tour(body, ctl, each):
    """走一圈，不从头站起：每段接着上一段。"""
    body.reset(ctl.home)
    ctl.reset()
    for secs, *cmd in TOUR:
        for _ in range(int(secs * 50)):
            body.write(ctl.act(body, np.array(cmd, dtype=float)))
            body.tick()
            each()



def video(body, ctl, path):
    import mujoco

    r = mujoco.Renderer(body.m, 480, 640)
    cam = mujoco.MjvCamera()
    cam.type = mujoco.mjtCamera.mjCAMERA_TRACKING
    cam.trackbodyid = body.trunk
    cam.distance, cam.azimuth, cam.elevation = 0.8, 135, -20
    ff = subprocess.Popen(
        ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
         "-s", "640x480", "-r", "50", "-i", "-", "-pix_fmt", "yuv420p", path],
        stdin=subprocess.PIPE)

    def frame():
        r.update_scene(body.d, cam)
        ff.stdin.write(r.render().tobytes())

    tour(body, ctl, frame)
    ff.stdin.close()
    ff.wait()
    print(f"录好了：{path}")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--check", action="store_true")
    p.add_argument("--cmd", help="前进,横移,转向，比如 0.15,0,0")
    p.add_argument("--secs", type=float, default=10)
    p.add_argument("--video")
    a = p.parse_args()
    body, ctl = B.Body(), Control()
    if a.check:
        check(body, ctl)
    elif a.video:
        video(body, ctl, a.video)
    else:
        cmd = [float(v) for v in (a.cmd or "0.15,0,0").split(",")]

        def each(k):
            if k % 50 == 49:
                x, y, z, yaw = body.where()
                print(f"{(k + 1) / 50:4.0f} 秒  x={x:+.2f} m  y={y:+.2f} m  高 {z:.3f} m  朝向 {math.degrees(yaw):+.0f}°")

        fell, _ = run(body, ctl, cmd, a.secs, each)
        if fell:
            sys.exit("摔了")


if __name__ == "__main__":
    main()
