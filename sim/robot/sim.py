# /// script
# requires-python = ">=3.10"
# dependencies = ["mujoco==4.0.1", "numpy"]
# ///
"""四足的仿真（ADR 0050）：MuJoCo 算物理，这里只当电机驱动器和姿态传感器。控制算法不在这里。

运动进程经 UDP 发命令，每个关节 q、dq、kp、kd、tau。这里每一步照电机驱动器那样算力：
    力 = kp ×（q − 现在）+ kd ×（dq − 现在的转速）+ tau，再限在电机的力矩范围里。
0.1 秒没收到命令，驱动器放软（只有一点阻尼），和真的一样。
电机照走路的策略训练时那样（ADR 0052）：关节没有阻尼和摩擦，力矩随转速降（30 弧度每秒降到零）。
每一步把关节的样子、姿态传感器和身体的速度发回去。格式见 crates/qmotion/src/motors.rs。
身体的速度是仿真直接给的：真机器人要自己估计。

跟着墙上的钟走。开始时机器人趴着，电机放软。

    uv run sim.py --port 7700 --secs 30 --trace out/trace.jsonl --push 12,0,40
"""
import argparse, json, math, pathlib, socket, struct, sys, time

import mujoco
import numpy as np

HERE = pathlib.Path(__file__).resolve().parent
JOINTS = [f"{leg}_{part}_joint" for leg in ("FL", "FR", "RL", "RR") for part in ("hip", "thigh", "calf")]
LIE = [0.0, 1.2, -2.65] * 4
TIMEOUT = 0.1
VLIM = 30.0  # 力矩随转速降到零的转速
LIMP_KD = 1.0

ap = argparse.ArgumentParser()
ap.add_argument("--port", type=int, default=7700)
ap.add_argument("--secs", type=float, default=0, help="跑多久，0 是一直跑")
ap.add_argument("--trace", help="每 20 毫秒记一行：时间、躯干高度、歪了多少度、电机用没用力")
ap.add_argument("--push", action="append", default=[], help="第几秒推一下：秒,x 方向的力,y 方向的力（牛），推 0.2 秒")
ap.add_argument("--push-standing", help="站起来以后第几秒推一下：秒,x 方向的力,y 方向的力（开机要多久不知道时用）")
ap.add_argument("--model", default=str(HERE / "out/mujoco_menagerie/unitree_go2/scene.xml"))
a = ap.parse_args()

if not pathlib.Path(a.model).exists():
    sys.exit(f"没有模型 {a.model}：先跑 sim/robot/get.sh")
spec = mujoco.MjSpec.from_file(a.model)
for j in spec.joints:
    if j.type == mujoco.mjtJoint.mjJNT_HINGE:
        j.damping[:] = 0.0
        j.frictionloss = 0.0
m = spec.compile()
d = mujoco.MjData(m)
qadr = [m.jnt_qposadr[m.joint(j).id] for j in JOINTS]
vadr = [m.jnt_dofadr[m.joint(j).id] for j in JOINTS]
act = [m.actuator(j.replace("_joint", "")).id for j in JOINTS]
lim = np.array([m.actuator_ctrlrange[i][1] for i in act])
base = m.body("base").id
n = len(JOINTS)

# 趴着开始：放好角度，放软着落一会儿。
d.qpos[2] = 0.15
for i, q in zip(qadr, LIE):
    d.qpos[i] = q
mujoco.mj_forward(m, d)
for _ in range(int(1.0 / m.opt.timestep)):
    d.ctrl[act] = -LIMP_KD * d.qvel[vadr]
    mujoco.mj_step(m, d)

sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.bind(("127.0.0.1", a.port))
sock.setblocking(False)
peer = None
cmd = np.zeros((n, 5))  # q dq kp kd tau
cmd_at = -1.0
pushes = [tuple(float(x) for x in p.split(",")) for p in a.push]
stand_push = tuple(float(x) for x in a.push_standing.split(",")) if a.push_standing else None
trace = open(a.trace, "w") if a.trace else None
print(f"仿真：Go2，{n} 个关节，每步 {m.opt.timestep * 1000:.0f} 毫秒，UDP {a.port}，等运动进程", flush=True)


def state():
    out = struct.pack("<2sB", b"QS", n)
    for i in range(n):
        out += struct.pack("<3f", d.qpos[qadr[i]], d.qvel[vadr[i]], d.ctrl[act[i]])
    quat = d.qpos[3:7]
    gyro = d.qvel[3:6]
    inv = np.array([quat[0], -quat[1], -quat[2], -quat[3]])
    up = np.zeros(3)
    mujoco.mju_rotVecQuat(up, np.array([0, 0, 9.81]), inv)
    vel = np.zeros(3)
    mujoco.mju_rotVecQuat(vel, d.qvel[:3].copy(), inv)
    return out + struct.pack("<13f", *quat, *gyro, *up, *vel)


def yaw():
    w, x, y, z = d.qpos[3:7]
    return math.atan2(2 * (w * z + x * y), 1 - 2 * (y * y + z * z))


def tilt():
    w, x, y, z = d.qpos[3:7]
    return math.degrees(math.acos(max(-1.0, min(1.0, 1 - 2 * (x * x + y * y)))))


t0 = time.monotonic()
sim_t = 0.0
next_trace = 0.0
said = False
try:
    while not a.secs or sim_t < a.secs:
        # 收：只留最新的命令。
        while True:
            try:
                buf, addr = sock.recvfrom(2048)
            except BlockingIOError:
                break
            if len(buf) >= 3 and buf[:2] == b"QM" and buf[2] == n and len(buf) == 3 + n * 20:
                cmd = np.array(struct.unpack_from(f"<{n * 5}f", buf, 3)).reshape(n, 5)
                cmd_at = sim_t
                if peer != addr and not said:
                    print(f"  {sim_t:6.2f} 秒  运动进程连上了", flush=True)
                    said = True
                peer = addr
        live = cmd_at >= 0 and sim_t - cmd_at < TIMEOUT
        q = d.qpos[qadr]
        dq = d.qvel[vadr]
        if live:
            tau = cmd[:, 2] * (cmd[:, 0] - q) + cmd[:, 3] * (cmd[:, 1] - dq) + cmd[:, 4]
        else:
            tau = -LIMP_KD * dq
        hi = np.clip(lim * (1 - dq / VLIM), 0, lim)
        lo = np.clip(lim * (-1 - dq / VLIM), -lim, 0)
        d.ctrl[act] = np.clip(tau, lo, hi)
        d.xfrc_applied[base] = 0
        pushing = False
        for (at, fx, fy) in pushes:
            if at <= sim_t < at + 0.2:
                d.xfrc_applied[base][:2] = (fx, fy)
                pushing = True
        mujoco.mj_step(m, d)
        sim_t += m.opt.timestep
        if stand_push and d.qpos[2] > 0.25:
            pushes.append((sim_t + stand_push[0], stand_push[1], stand_push[2]))
            print(f"  {sim_t:6.2f} 秒  站起来了，{stand_push[0]:.0f} 秒后推一下", flush=True)
            stand_push = None
        if peer:
            try:
                sock.sendto(state(), peer)
            except OSError:
                pass
        if trace and sim_t >= next_trace:
            next_trace += 0.02
            strong = bool(live and cmd[:, 2].max() > 0)
            trace.write(json.dumps({"t": round(sim_t, 3), "x": round(float(d.qpos[0]), 3), "y": round(float(d.qpos[1]), 3), "yaw": round(math.degrees(yaw()), 1), "z": round(float(d.qpos[2]), 4), "tilt": round(tilt(), 2), "strong": strong, "push": pushing}) + "\n")
        # 跟着墙上的钟。
        ahead = sim_t - (time.monotonic() - t0)
        if ahead > 0:
            time.sleep(ahead)
except KeyboardInterrupt:
    pass
if trace:
    trace.close()
print(f"仿真：跑了 {sim_t:.1f} 秒", flush=True)
