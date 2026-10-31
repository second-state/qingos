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
ROBOT = RL / "src/mjlab_microduck/robot/xgoduck"

# 策略的关节顺序，和策略文件里 joint_names 一样：左腿 5 个、脖子和头 4 个、右腿 5 个。嘴不在里面。
JOINTS = (
    "left_hip_yaw", "left_hip_roll", "left_hip_pitch", "left_knee", "left_ankle",
    "neck_pitch", "head_pitch", "head_yaw", "head_roll",
    "right_hip_yaw", "right_hip_roll", "right_hip_pitch", "right_knee", "right_ankle",
)

# 训练走路时的数（xgoduck_rl：xgoduck_constants.py、xgoduck_physics.py）：
TIMESTEP = 0.005  # 物理一步 5 毫秒
STEPS_PER_TICK = 4  # 策略 20 毫秒算一次
DELAY_STEPS = 4  # 目标角度晚 20 毫秒到舵机。训练里是 15–30 毫秒随机
VIN = 7.7  # 电池电压。训练里是 7.4–8.0 V 随机
KP_FW = 5.0  # 舵机固件的 P
STAND_Z = 0.139158  # 站着时躯干的高度，脚底离地 1 毫米


def missing():
    if not RL.is_dir():
        sys.exit("没有 XGO 的模型文件。先跑 sim/vibeduck/get.sh")


class Body:
    def __init__(self):
        missing()
        sys.path.insert(0, str(RL / "vendor/bam"))
        from bam.model import load_model
        from bam.mujoco import MujocoController

        spec = mujoco.MjSpec.from_file(str(ROBOT / "scene_walk.xml"))
        # 训练时没名字的碰撞体都关掉（xgoduck_constants.py 的 _disable_unnamed_geoms）。
        for g in spec.geoms:
            if not g.name:
                g.contype = 0
                g.conaffinity = 0
        # 舵机的力矩由 BAM 算，MuJoCo 只照着加。关节的摩擦和阻尼也由 BAM 每一步改。
        self.bam = load_model(str(ROBOT / "params/1910_m6.json"))
        self.bam.actuator.kp = KP_FW
        self.bam.actuator.vin = VIN
        limit = VIN * self.bam.kt.value / self.bam.R.value
        for a in spec.actuators:
            a.set_to_motor()
            a.ctrlrange = [-limit, limit]
            a.forcerange = [-limit, limit]
        for j in spec.joints:
            if j.type == mujoco.mjtJoint.mjJNT_HINGE:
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
        self.pending = []
        self.steps = 0

    def reset(self, pose):
        """站在原点，关节摆成 pose（弧度，策略的顺序），舵机目标也是 pose。"""
        mujoco.mj_resetData(self.m, self.d)
        self.d.qpos[:3] = [0.0, 0.0, STAND_Z]
        self.d.qpos[3:7] = [1.0, 0.0, 0.0, 0.0]
        self.d.qpos[self.qadr] = pose
        mujoco.mj_forward(self.m, self.d)
        self.servo.reset(self.d.qpos)
        self.servo.last_ts = self.d.time
        self.bam.actuator.q_target_smooth = np.array(pose, dtype=float)
        self.pending = []
        self.steps = 0

    def write(self, targets):
        """14 个目标角度（弧度）。DELAY_STEPS 步之后才到舵机。"""
        self.pending.append((self.steps + DELAY_STEPS, np.array(targets, dtype=float)))

    def step(self):
        while self.pending and self.pending[0][0] <= self.steps:
            self.servo.q_target[:] = self.pending.pop(0)[1]
        self.servo.update()
        mujoco.mj_step(self.m, self.d)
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

    def gyro_rad(self):
        """躯干的角速度（弧度/秒），躯干坐标。"""
        return self.d.sensordata[self.gyro:self.gyro + 3].copy()

    def where(self):
        """躯干在地上的位置（米）、高度（米）、朝向（弧度）。"""
        x, y, z = self.d.qpos[:3]
        w, _, _, qz = self.d.qpos[3:7]
        qx, qy = self.d.qpos[4:6]
        yaw = np.arctan2(2 * (w * qz + qx * qy), 1 - 2 * (qy * qy + qz * qz))
        return x, y, z, yaw
