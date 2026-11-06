"""小黄鸭的身体：MuJoCo 里的 XGO-Duck，舵机照训练时的 BAM 模型算力矩。

身体只管物理：收 14 个关节的目标角度，给关节角度、角速度和姿态。不认策略。
设备上这些事归 MCU（ADR 0021）。
"""

import sys
from pathlib import Path

import mujoco
import numpy as np

OUT = Path(__file__).resolve().parents[2] / "image/out/vibeduck"
RL = OUT / "xgoduck_rl"
ROBOTS = RL / "src/mjlab_microduck/robot"

# 策略的关节顺序，和策略文件里 joint_names 一样：左腿 5 个、脖子和头 4 个、右腿 5 个。嘴不在里面。
JOINTS = (
    "left_hip_yaw", "left_hip_roll", "left_hip_pitch", "left_knee", "left_ankle",
    "neck_pitch", "head_pitch", "head_yaw", "head_roll",
    "right_hip_yaw", "right_hip_roll", "right_hip_pitch", "right_knee", "right_ankle",
)

# 训练时的数（xgoduck_rl：xgoduck_constants.py、xgoduck_physics.py）：
TIMESTEP = 0.004  # 物理一步 4 毫秒
STEPS_PER_TICK = 5  # 策略 20 毫秒算一次
DELAY_STEPS = 3  # 目标角度晚 12 毫秒到舵机。训练里走路是 15–30 毫秒，别的动作是 4 毫秒
VIN = 7.7  # 电池电压。训练里是 7.4–8.0 V 随机
KP_FW = 5.0  # 舵机固件的 P

# 两只鸭子：脚是平的，或者脚上装轮子（轮滑）。
KINDS = {
    "duck": dict(xml=ROBOTS / "xgoduck/scene.xml", servo=ROBOTS / "xgoduck/params/1910_m6.json",
                 stand_z=0.139158),
    "roller": dict(xml=ROBOTS / "xgoduck_roller/scene.xml", servo=ROBOTS / "xgoduck_roller/1910_m6.json",
                   stand_z=0.151707),
}

BALL_R = 0.035  # 球：直径 70 毫米，15 克，训练踢球时用的

# 两个测距（躯干坐标，米）：装在哪、朝前（1）还是朝后（-1）、朝下斜几度、多远以外算没量到。站着时都离地约 0.10 米。
# 前面 VL53L1X（TOF400C）：斜 30°，量到地约 0.2 米，短距离模式到 1.3 米。后面 VL6180X（TOF050C）：斜 60°，量到地约 0.11 米。
RANGES = {
    "front": dict(pos=(0.049, 0.0, -0.04), way=1.0, down_deg=30.0, max=1.3),
    "back": dict(pos=(-0.047, 0.0, -0.04), way=-1.0, down_deg=60.0, max=0.20),
}
TABLE_DROP = 0.5  # 桌子多高：桌面是 z = 0，地在下面这么深
BOX = (0.05, 0.15, 0.06)  # 箱子的半长、半宽、半高（米）：12 厘米高


def missing():
    if not RL.is_dir():
        sys.exit("没有 XGO 的模型文件。先跑 sim/vibeduck/get.sh")


def _collisions(spec):
    """照训练时的碰撞设置（xgoduck_constants.py 的 XGODUCK_COLLISION）：
    身体每一块都碰地；躯干和头互相碰；脚有摩擦，别的只有法向力。没名字的碰撞体关掉。"""
    for g in spec.geoms:
        if not g.name:
            g.contype = 0
            g.conaffinity = 0
        elif g.name.endswith("_collision"):
            feet = g.name in ("left_foot_collision", "right_foot_collision")
            both = g.name in ("trunk_collision", "head_collision")
            g.contype = 3 if both else 1
            g.conaffinity = 2 if both else 0
            g.condim = 3 if feet else 1
            g.priority = 1 if feet else 0
            if feet:
                g.friction[0] = 1.0


class Body:
    def __init__(self, kind="duck", ball=False, table=None, box=None):
        missing()
        sys.path.insert(0, str(RL / "vendor/bam"))
        from bam.model import load_model
        from bam.mujoco import MujocoController

        self.kind = KINDS[kind]
        spec = mujoco.MjSpec.from_file(str(self.kind["xml"]))
        if kind == "duck":
            _collisions(spec)  # 轮滑那只的碰撞写在模型文件里
        if ball:
            b = spec.worldbody.add_body(name="ball", pos=[0.3, 0, BALL_R])
            b.add_freejoint(name="ball")
            b.add_geom(type=mujoco.mjtGeom.mjGEOM_SPHERE, size=[BALL_R, 0, 0], mass=0.015,
                       friction=[0.5, 0.005, 0.0001], rgba=[1, 0.55, 0, 1])
        if table is not None:
            # 鸭子站在桌上：桌面在 z = 0，前面 table[0] 米、后面 table[1] 米是桌边；地挪到下面 TABLE_DROP 米。
            for g in spec.geoms:
                if g.name == "floor":
                    g.pos = [0.0, 0.0, -TABLE_DROP]
            ahead, behind = table
            half = (ahead + behind) / 2
            spec.worldbody.add_geom(name="table", type=mujoco.mjtGeom.mjGEOM_BOX, size=[half, 1.0, TABLE_DROP / 2],
                                    pos=[ahead - half, 0.0, -TABLE_DROP / 2], rgba=[0.55, 0.4, 0.25, 1],
                                    friction=[1.0, 0.005, 0.0001])
        if box is not None:
            # 前面 box 米放一个箱子（它朝着鸭子的那面在 box 米）。
            spec.worldbody.add_geom(name="box", type=mujoco.mjtGeom.mjGEOM_BOX, size=list(BOX),
                                    pos=[box + BOX[0], 0.0, BOX[2]], rgba=[0.3, 0.5, 0.8, 1])
        # 舵机的力矩由 BAM 算，MuJoCo 只照着加。舵机关节的摩擦和阻尼也由 BAM 每一步改。
        self.bam = load_model(str(self.kind["servo"]))
        self.bam.actuator.kp = KP_FW
        self.bam.actuator.vin = VIN
        limit = VIN * self.bam.kt.value / self.bam.R.value
        for a in spec.actuators:
            a.set_to_motor()
            a.ctrlrange = [-limit, limit]
            a.forcerange = [-limit, limit]
        for j in spec.joints:
            if j.name in JOINTS:
                j.frictionloss = 0.0
                j.damping = [0.0, 0.0, 0.0]
        spec.option.timestep = TIMESTEP
        self.m = spec.compile()
        self.d = mujoco.MjData(self.m)
        self.servo = MujocoController(self.bam, list(JOINTS), self.m, self.d)

        ids = [self.m.joint(n).id for n in JOINTS]
        self.qadr = self.m.jnt_qposadr[ids]
        self.vadr = self.m.jnt_dofadr[ids]
        self.trunk = self.m.body("trunk_base").id
        self.gyro = self.m.sensor_adr[self.m.sensor("imu_ang_vel").id]
        self.acc = self.m.sensor_adr[self.m.sensor("imu_accel").id]
        self.ball = self.m.jnt_qposadr[self.m.joint("ball").id] if ball else None
        self.pending = []
        self.steps = 0
        self.relaxed = False
        self.goal = None  # 一只手要把躯干拿到哪（世界坐标，米）；None 是没拿
        self.shove = None  # 推躯干：(力，世界坐标的牛, 推到第几步)
        self.pinned = False  # 卡住了：整个身体不动（--pin）
        self.effort = 0.0  # 舵机出的力矩，按时间加起来（牛·米·秒），比两种做法哪个让舵机少受累

    def reset(self, pose, z=None, quat=(1.0, 0.0, 0.0, 0.0), ball=None):
        """关节摆成 pose（弧度，策略的顺序），舵机目标也是 pose。
        躯干在原点上方 z 米（不给就是站着的高度），朝向 quat。ball 是球心在地上的 (x, y)。"""
        mujoco.mj_resetData(self.m, self.d)
        self.d.qpos[:3] = [0.0, 0.0, self.kind["stand_z"] if z is None else z]
        self.d.qpos[3:7] = quat
        self.d.qpos[self.qadr] = pose
        if self.ball is not None and ball is not None:
            self.d.qpos[self.ball:self.ball + 7] = [ball[0], ball[1], BALL_R, 1, 0, 0, 0]
        mujoco.mj_forward(self.m, self.d)
        self.servo.reset(self.d.qpos)
        self.servo.last_ts = self.d.time
        self.bam.actuator.q_target_smooth = np.array(pose, dtype=float)
        self.pending = []
        self.steps = 0

    def write(self, targets):
        """14 个目标角度（弧度）。DELAY_STEPS 步之后才到舵机。"""
        self.pending.append((self.steps + DELAY_STEPS, np.array(targets, dtype=float)))

    def hand(self, goal):
        """一只手拿着躯干：拉向 goal（世界坐标的 x、y、z，米），托住它的重量，让它别转太多。None 是放手。"""
        self.goal = None if goal is None else np.array(goal, dtype=float)
        if self.goal is None:
            self.d.xfrc_applied[self.trunk] = 0.0

    def _hold(self):
        # 弹簧加阻尼拉向 goal，再托住整个身体的重量；转动只加一点回正和阻尼，手里的鸭子会晃。
        f = 300.0 * (self.goal - self.d.xpos[self.trunk]) - 15.0 * self.d.qvel[:3]
        f[2] += self.m.body_subtreemass[self.trunk] * 9.81
        up = self.d.xmat[self.trunk].reshape(3, 3)[:, 2]
        tau = 1.5 * np.cross(up, [0.0, 0.0, 1.0]) - 0.08 * self.d.qvel[3:6]
        self.d.xfrc_applied[self.trunk] = np.concatenate([f, tau])

    def pin(self, on):
        """卡住了（卡在沙发底下那样）：整个身体停在现在的样子，舵机出力也不动。False 是松开。
        卡着时物理不往前算，只走钟；角速度计是 0，加速度计只有重力。
        拿弹簧拉躯干会算飞；焊到世界上，放软的腿和地一直顶着，加速度计抖到 20 米/秒²，真卡住时不会这样。"""
        self.pinned = on
        self.d.qvel[:] = 0.0

    def push(self, force, secs):
        """推躯干一下：force 是世界坐标的力（牛），推 secs 秒。"""
        self.shove = (np.array(force, dtype=float), self.steps + round(secs / TIMESTEP))

    def step(self):
        if self.goal is not None:
            self._hold()
        elif self.shove is not None:
            if self.steps < self.shove[1]:
                self.d.xfrc_applied[self.trunk, :3] = self.shove[0]
            else:
                self.d.xfrc_applied[self.trunk] = 0.0
                self.shove = None
        while self.pending and self.pending[0][0] <= self.steps:
            self.servo.q_target[:] = self.pending.pop(0)[1]
        self.servo.update()
        if self.relaxed:  # 舵机放松：不出力，只剩齿轮的摩擦
            self.d.ctrl[self.servo.act_indexes] = 0.0
        if self.pinned:
            self.d.time += TIMESTEP
        else:
            mujoco.mj_step(self.m, self.d)
        self.effort += float(np.abs(self.d.ctrl[self.servo.act_indexes]).sum()) * TIMESTEP
        self.steps += 1

    def tick(self):
        """走一个策略周期（20 毫秒）。"""
        for _ in range(STEPS_PER_TICK):
            self.step()

    def joints(self):
        """关节角度（弧度）和角速度（弧度/秒），策略的顺序。"""
        return self.d.qpos[self.qadr].copy(), self.d.qvel[self.vadr].copy()

    def gravity(self):
        """重力方向在躯干坐标里的单位向量。站直时是 (0, 0, -1)。"""
        return self.d.xmat[self.trunk].reshape(3, 3).T @ np.array([0.0, 0.0, -1.0])

    def accel(self):
        """加速度计（米/秒²），躯干坐标。量的是比力：站着不动时是 (0, 0, +9.8)。"""
        if self.pinned:
            return -9.81 * self.gravity()
        return self.d.sensordata[self.acc:self.acc + 3].copy()

    def gyro_rad(self):
        """躯干的角速度（弧度/秒），躯干坐标。"""
        if self.pinned:
            return np.zeros(3)
        return self.d.sensordata[self.gyro:self.gyro + 3].copy()

    def where(self):
        """躯干在地上的位置（米）、高度（米）、朝向（弧度）。"""
        x, y, z = self.d.qpos[:3]
        w, qx, qy, qz = self.d.qpos[3:7]
        yaw = np.arctan2(2 * (w * qz + qx * qy), 1 - 2 * (qy * qy + qz * qz))
        return x, y, z, yaw

    def site_z(self, name):
        """一个标记点离地多高（米），比如嘴尖 mouth_tip。"""
        return self.d.site(name).xpos[2]

    def range_m(self, which="front"):
        """一个测距量到多远（米）：打一条线。打到鸭子自己身上的不算，接着往前找。没打到、超过量程是 None。
        真的测距是一个 25° 左右的锥，这里只算中间那条线。"""
        r = RANGES[which]
        rot = self.d.xmat[self.trunk].reshape(3, 3)
        a = np.radians(r["down_deg"])
        start = self.d.xpos[self.trunk] + rot @ np.array(r["pos"])
        way = rot @ np.array([r["way"] * np.cos(a), 0.0, -np.sin(a)])
        root = self.m.body_rootid[self.trunk]
        gone, hit = 0.0, np.array([-1], dtype=np.int32)
        while gone < r["max"]:
            d = mujoco.mj_ray(self.m, self.d, start + way * gone, way, None, 1, -1, hit)
            if hit[0] < 0:
                return None
            if self.m.body_rootid[self.m.geom_bodyid[hit[0]]] != root:
                return gone + d if gone + d <= r["max"] else None
            gone += d + 1e-4
        return None

    def ball_xy(self):
        return self.d.qpos[self.ball:self.ball + 2].copy()
