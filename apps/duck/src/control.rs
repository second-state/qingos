//! 控制回路：每 20 毫秒拼 61 个输入、选策略、给目标角度。摔了先保持站姿，再爬起来。
//!
//! 照 XGO 的运行时（xgoduck_runtime_arduino 的 controller.py、policy.py、rl_core.py、recovery.py）：
//! 姿态用角速度计预测、加速度计校正；关节角速度和角速度计做平滑；动作做平滑、按策略缩放。
//! 训练里没有这些平滑，仿真里的对照 sim/vibeduck/duck.py 也没有。真机上 XGO 这样跑。

use crate::mlp::{Mlp, IN, OUT};
use crate::wire::{self, target, Health, Sensor, JOINTS, MOUTH};

/// 一个周期（秒）。清单的 rate_hz 是 50。
pub const DT: f32 = 0.02;

// rl_core.py 的数。角速度计、关节角速度的平滑按 10 毫秒一个样本算。
const GYRO_ALPHA: f32 = 0.5;
const VEL_ALPHA: f32 = 0.4;
const GRAVITY_TAU: f32 = 0.3;
const SAMPLE: f32 = 0.01;

// controller.py 的数。
const PICK_S: f32 = 4.0;
const PICK_CLOSE_PHI: f32 = 0.4;
const MOUTH_OPEN: f32 = std::f32::consts::FRAC_PI_6; // 30°
const ROLL_S: f32 = 1.9;
const STAND_S: f32 = 1.0;
const KICK_S: f32 = 0.4;

/// 身体那头多少个周期没消息算断了（0.15 秒）。
const STALE_TICKS: u32 = 7;

/// 中位校准等 MCU 回话最多多少个周期（2 秒；MCU 那头约 0.15 秒做完）。
const CENTER_WAIT_TICKS: u32 = 100;

// 舵机和电池的保护。阈值是先定的，到货后对着真舵机、真电池再调（image/machine/vibeduck/README.md）。
// MCU 固件在 65°C 让舵机放松（firmware/qduck/duck.cpp 的 HOT_C）；这里早一点，先坐下再放松。
// 舵机自己还有过热、过流卸力，开关在舵机的 EEPROM 里。
const HOT_C: u8 = 60;
const COOL_C: u8 = 50;
/// 电池是两节 18650（满电 8.4 伏）。低于这个提醒充电，翻跟头和踢球不做。
const LOW_V: f32 = 7.0;
/// 低于这个坐下、放松，充上电（回到 [`BACK_V`]）之前不动。
const EMPTY_V: f32 = 6.6;
const BACK_V: f32 = 7.2;
/// 电压一秒一个数，走路时会往下掉一点：按 0.3 的权重平滑。
const VOLT_ALPHA: f32 = 0.3;
/// 歇下来时先坐 2 秒，再放松。
const REST_TICKS: u32 = 100;

/// 七个策略。顺序就是 [`Control::new`] 收的顺序。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Walk,
    Getup,
    Sitstand,
    Pick,
    Roulade,
    KickLeft,
    KickRight,
}

pub const NAMES: [&str; 7] = ["walk", "getup", "sitstand", "pick", "roulade", "kick-left", "kick-right"];

impl Which {
    fn scale(self) -> f32 {
        match self {
            Which::Sitstand => 1.1,
            Which::KickLeft | Which::KickRight => 0.8,
            _ => 1.0,
        }
    }
    /// 动作平滑：腿、头。0 是不平滑。
    fn alphas(self) -> (f32, f32) {
        match self {
            Which::KickLeft | Which::KickRight => (0.0, 0.0),
            Which::Roulade => (0.15, 0.15),
            _ => (0.35, 0.45),
        }
    }
}

/// 在做的一件事。走路和转头不算：它们是命令，不是一件事。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Task {
    Idle,
    Sit,
    /// 从坐着站起来，还剩几秒。
    Stand(f32),
    Kick { left: bool, left_s: f32 },
    Roll(f32),
    /// 叼东西，做到第几圈（0–1）。
    Pick(f32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// 照命令做。
    Walk,
    /// 摔了：先保持站姿 1 秒。
    Hold,
    /// 爬起来。
    Getup,
}

/// recovery.py：歪过 55° 满 0.15 秒算摔了；保持站姿 1 秒；爬起来，歪不到 15° 满 1 秒算站好了。
#[derive(Default)]
struct Recovery {
    phase: Option<Phase>,
    ticks: u32,
}

impl Recovery {
    fn phase(&self) -> Phase {
        self.phase.unwrap_or(Phase::Walk)
    }

    fn update(&mut self, tilt_deg: f32) -> bool {
        let before = self.phase();
        let next = match before {
            Phase::Walk => {
                self.ticks = if tilt_deg > 55.0 { self.ticks + 1 } else { 0 };
                (self.ticks >= 8).then_some(Phase::Hold)
            }
            Phase::Hold => {
                self.ticks += 1;
                (self.ticks >= 50).then_some(Phase::Getup)
            }
            Phase::Getup => {
                self.ticks = if tilt_deg < 15.0 { self.ticks + 1 } else { 0 };
                (self.ticks >= 50).then_some(Phase::Walk)
            }
        };
        if let Some(p) = next {
            self.phase = Some(p);
            self.ticks = 0;
        }
        next.is_some()
    }
}

/// rl_core.py 的 ImuFilter：重力方向用角速度计预测，按加速度计的可信程度往它那边拉；角速度计、关节角速度做平滑。
#[derive(Default)]
struct Imu {
    grav: Option<[f32; 3]>,
    gyro: [f32; 3],
    vel: Option<[f32; JOINTS]>,
    last_us: Option<u32>,
}

impl Imu {
    fn update(&mut self, s: &Sensor) {
        let dt = self.last_us.map(|t| s.t_us.wrapping_sub(t) as f32 * 1e-6).unwrap_or(SAMPLE);
        self.last_us = Some(s.t_us);
        let reset = dt > 0.1;
        let dt = dt.clamp(0.001, 0.1);
        match &mut self.vel {
            Some(v) if !reset => {
                let a = VEL_ALPHA.powf(dt / SAMPLE);
                v.iter_mut().zip(&s.dq).for_each(|(o, n)| *o = a * *o + (1.0 - a) * n);
            }
            v => *v = Some(s.dq),
        }
        // 加速度计量的是比力，站着朝上；重力方向是它的反方向。
        let down = [-s.acc[0], -s.acc[1], -s.acc[2]];
        let norm = len(&down);
        let unit = (norm > 1e-6).then(|| down.map(|v| v / norm));
        match self.grav {
            Some([gx, gy, gz]) if !reset => {
                let [wx, wy, wz] = s.gyro;
                // 世界里不动的向量在转着的躯干坐标里：dg/dt = -ω × g。
                let mut p = unitize([gx + (wz * gy - wy * gz) * dt, gy + (wx * gz - wz * gx) * dt, gz + (wy * gx - wx * gy) * dt]);
                if let Some(a) = unit {
                    let trust = (1.0 - (norm / 9.8 - 1.0).abs() / 0.2).max(0.0);
                    let gain = (1.0 - (-dt / GRAVITY_TAU).exp()) * trust;
                    p = unitize([0, 1, 2].map(|i| (1.0 - gain) * p[i] + gain * a[i]));
                }
                self.grav = Some(p);
                let a = GYRO_ALPHA.powf(dt / SAMPLE);
                self.gyro = [0, 1, 2].map(|i| a * self.gyro[i] + (1.0 - a) * s.gyro[i]);
            }
            _ => {
                self.grav = Some(unit.unwrap_or([0.0, 0.0, -1.0]));
                self.gyro = s.gyro;
            }
        }
    }

    fn tilt_deg(&self) -> f32 {
        let g = self.grav.unwrap_or([0.0, 0.0, -1.0]);
        (-g[2] / len(&g)).clamp(-1.0, 1.0).acos().to_degrees()
    }
}

fn len(v: &[f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn unitize(v: [f32; 3]) -> [f32; 3] {
    let n = len(&v);
    v.map(|x| x / n)
}

pub struct Control {
    nets: Vec<Mlp>,
    imu: Imu,
    /// 最近一帧传感器。
    last: Option<Sensor>,
    since: u32,
    /// 舵机归我们用力。断了、人说放松了，就是 false，要下一个动作命令才回来。
    on: bool,
    /// 刚用力的那一个周期：目标就是现在的角度，不让舵机猛地一跳。
    arm: bool,
    rec: Recovery,
    task: Task,
    twist: [f32; 3],
    walk_left: f32,
    head: [f32; 4],
    current: Option<Which>,
    reset: bool,
    prev: [f32; OUT],
    filt: [f32; OUT],
    falls: u32,
    /// 要发给 MCU 的中位校准（关节）。
    center: Option<usize>,
    /// 发出去了、等结果的中位校准：(关节, 还等几个周期)。
    centering: Option<(usize, u32)>,
    /// 要记一行日志的事。
    pub note: Option<String>,
    /// 要告诉人的事：(话, 要不要马上说)。
    pub tell: Option<(String, bool)>,
    /// 最近一次体况。
    health: Option<Health>,
    /// 平滑过的电池电压。
    battery: Option<f32>,
    low: bool,
    empty: bool,
    /// 舵机太热，在歇着。
    hot: bool,
    /// 歇下来：坐着，再过几个周期放松。
    rest: Option<u32>,
}

impl Control {
    /// `nets` 按 [`NAMES`] 的顺序。
    pub fn new(nets: Vec<Mlp>) -> Control {
        assert_eq!(nets.len(), NAMES.len());
        Control {
            nets,
            imu: Imu::default(),
            last: None,
            since: 0,
            on: true,
            arm: true,
            rec: Recovery::default(),
            task: Task::Idle,
            twist: [0.0; 3],
            walk_left: 0.0,
            head: [0.0; 4],
            current: None,
            reset: true,
            prev: [0.0; OUT],
            filt: [0.0; OUT],
            falls: 0,
            center: None,
            centering: None,
            note: None,
            tell: None,
            health: None,
            battery: None,
            low: false,
            empty: false,
            hot: false,
            rest: None,
        }
    }

    /// MCU 来了一帧传感器。
    pub fn feed(&mut self, s: Sensor) {
        if s.hot && !self.hot {
            self.hot = true;
            self.relax_now();
            self.tell = Some(("舵机太热，MCU 让它们放松了。我歇一会儿，凉下来再动".into(), true));
        }
        self.imu.update(&s);
        self.last = Some(s);
        self.since = 0;
    }

    /// MCU 每秒一帧体况：管电池和温度。
    pub fn health(&mut self, h: Health) {
        let mut volts: Vec<f32> = h.volt_dv.iter().filter(|&&v| v > 0).map(|&v| v as f32 / 10.0).collect();
        volts.sort_by(f32::total_cmp);
        if let Some(&mid) = volts.get(volts.len() / 2) {
            let b = self.battery.map_or(mid, |b| b + VOLT_ALPHA * (mid - b));
            self.battery = Some(b);
            if b < EMPTY_V && !self.empty {
                self.empty = true;
                self.tell = Some((format!("电快没了（{b:.1} 伏）。我先坐下歇着，充上电再动"), true));
                self.rest_now();
            } else if b < LOW_V && !self.low {
                self.low = true;
                self.tell = Some((format!("电量低（{b:.1} 伏），该充电了。翻跟头和踢球先不做"), false));
            } else if b >= BACK_V && (self.low || self.empty) {
                self.low = false;
                self.empty = false;
                self.note = Some(format!("电池回到 {b:.1} 伏"));
            }
        }
        let (j, t) = h.temp_c.iter().copied().enumerate().max_by_key(|&(_, t)| t).unwrap_or((0, 0));
        if t >= HOT_C && !self.hot {
            self.hot = true;
            self.tell = Some((format!("{} 号舵机太热（{t}°C）。我先坐下歇一会儿，凉下来再动", wire::SERVO_IDS[j]), true));
            self.rest_now();
        } else if self.hot && t > 0 && t <= COOL_C {
            self.hot = false;
            self.note = Some(format!("舵机凉下来了（最热 {t}°C）"));
        }
        if let Some(old) = &self.health {
            for (i, (&e, &was)) in h.err.iter().zip(&old.err).enumerate() {
                if e != was && e != 0 {
                    self.note = Some(format!("{} 号舵机报错 0x{e:02X}", wire::SERVO_IDS[i]));
                }
            }
        }
        self.health = Some(h);
    }

    /// 歇下来：站着就先坐下，坐 2 秒再放松。翻到一半等翻完。
    fn rest_now(&mut self) {
        if !self.on || self.rec.phase() != Phase::Walk {
            self.relax_now();
            return;
        }
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.rest = Some(REST_TICKS);
    }

    fn connected(&self) -> bool {
        self.last.is_some() && self.since <= STALE_TICKS
    }

    /// 一个周期：返回要发给 MCU 的目标帧。还没见过身体就不发。
    pub fn tick(&mut self) -> Option<Vec<u8>> {
        self.since = self.since.saturating_add(1);
        if let Some((joint, left)) = self.centering {
            self.centering = left.checked_sub(1).map(|l| (joint, l));
            if self.centering.is_none() {
                self.note = Some(format!("{} 号舵机的中位校准两秒没回音", wire::SERVO_IDS[joint]));
            }
        }
        let q_now: [f32; JOINTS] = self.last.as_ref()?.q;
        if self.on && !self.connected() {
            self.relax_now();
            self.note = Some("身体那头 0.15 秒没消息：舵机放松，等下一个命令".into());
        }
        if let Some(n) = self.rest {
            if !matches!(self.task, Task::Roll(_)) {
                self.task = Task::Sit;
                self.rest = n.checked_sub(1);
                if self.rest.is_none() {
                    self.relax_now();
                }
            }
        }
        if !self.on {
            return Some(target(false, &q_now));
        }
        if self.arm {
            self.arm = false;
            return Some(target(true, &q_now));
        }

        if self.walk_left > 0.0 {
            self.walk_left -= DT;
            if self.walk_left <= 1e-6 {
                self.twist = [0.0; 3];
            }
        }
        match self.task {
            Task::Stand(t) => self.task = if t - DT <= 1e-6 { Task::Idle } else { Task::Stand(t - DT) },
            Task::Kick { left, left_s } => self.task = if left_s - DT <= 1e-6 { Task::Idle } else { Task::Kick { left, left_s: left_s - DT } },
            Task::Roll(t) if t - DT <= 1e-6 => {
                // 翻完了：歪着的那段不算摔。
                self.task = Task::Idle;
                self.rec.ticks = 0;
                self.reset = true;
            }
            Task::Roll(t) => self.task = Task::Roll(t - DT),
            _ => {}
        }
        // 翻跟头时一定是歪的，不判摔倒。
        if !matches!(self.task, Task::Roll(_)) && self.rec.update(self.imu.tilt_deg()) {
            self.reset = true;
            if self.rec.phase() != Phase::Walk {
                self.task = Task::Idle;
            }
            if self.rec.phase() == Phase::Hold {
                self.falls += 1;
                self.note = Some(format!("摔了（第 {} 次），爬起来", self.falls));
            }
        }
        let phase = self.rec.phase();
        const Z3: [f32; 3] = [0.0; 3];
        const Z4: [f32; 4] = [0.0; 4];
        let (which, twist, head, mouth) = match (phase, self.task) {
            (Phase::Walk, Task::Kick { left, .. }) => (if left { Which::KickLeft } else { Which::KickRight }, Z3, Z4, 0.0),
            (Phase::Walk, Task::Sit) => (Which::Sitstand, [1.0, 0.0, 0.0], self.head, 0.0),
            (Phase::Walk, Task::Stand(_)) => (Which::Sitstand, Z3, self.head, 0.0),
            (Phase::Walk, Task::Roll(_)) => (Which::Roulade, Z3, Z4, 0.0),
            (Phase::Walk, Task::Pick(phi)) => {
                // 叼东西的相位当成转向命令给：(cos, sin, 0)。前 40% 嘴张着。
                let a = std::f32::consts::TAU * phi;
                (Which::Pick, [a.cos(), a.sin(), 0.0], Z4, if phi < PICK_CLOSE_PHI { MOUTH_OPEN } else { 0.0 })
            }
            (Phase::Walk, Task::Idle) => (Which::Walk, self.twist, self.head, 0.0),
            _ => (Which::Getup, Z3, Z4, 0.0),
        };
        if self.current != Some(which) {
            self.current = Some(which);
            self.reset = true;
        }
        if self.reset || phase == Phase::Hold {
            self.prev = [0.0; OUT];
            self.filt = [0.0; OUT];
            self.reset = false;
        }
        let net = &self.nets[which as usize];
        let home = net.home();
        let mut q = [0.0f32; JOINTS];
        if phase == Phase::Hold {
            q[..OUT].copy_from_slice(home);
        } else {
            let vel = self.imu.vel.unwrap_or([0.0; JOINTS]);
            let mut obs = [0.0f32; IN];
            obs[0..3].copy_from_slice(&self.imu.gyro);
            obs[3..6].copy_from_slice(&self.imu.grav.unwrap_or([0.0, 0.0, -1.0]));
            for i in 0..OUT {
                obs[6 + i] = q_now[i] - home[i];
                obs[20 + i] = vel[i];
            }
            obs[34..48].copy_from_slice(&self.prev);
            obs[48..51].copy_from_slice(&twist);
            obs[51..55].copy_from_slice(&head);
            let raw = net.forward(&obs);
            self.prev = raw;
            let (leg, neck) = which.alphas();
            for i in 0..OUT {
                // 第 5–8 个是脖子和头。
                let a = if (5..9).contains(&i) { neck } else { leg };
                self.filt[i] = a * self.filt[i] + (1.0 - a) * raw[i];
                q[i] = home[i] + which.scale() * self.filt[i];
            }
            if let Task::Pick(phi) = self.task {
                let phi = phi + DT / PICK_S;
                self.task = if phi >= 1.0 { Task::Idle } else { Task::Pick(phi) };
            }
        }
        q[MOUTH] = mouth;
        Some(target(true, &q))
    }

    fn relax_now(&mut self) {
        self.on = false;
        self.task = Task::Idle;
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.rec = Recovery::default();
        self.reset = true;
        self.rest = None;
    }

    /// 动作命令之前：身体要连着；放松着就先用力。
    fn ready(&mut self) -> Result<(), String> {
        if !self.connected() {
            return Err("身体没连上".into());
        }
        if self.centering.is_some() {
            return Err("正在校准舵机，等一下".into());
        }
        if self.empty {
            return Err("电快没了，先充电".into());
        }
        if self.hot {
            return Err("舵机太热，歇一会儿再动".into());
        }
        if self.rest.is_some() {
            return Err("正在坐下歇着".into());
        }
        if !self.on {
            self.on = true;
            self.arm = true;
            self.rec = Recovery::default();
            self.reset = true;
        }
        if self.rec.phase() != Phase::Walk {
            return Err("正在爬起来，等一下".into());
        }
        Ok(())
    }

    fn free(&self) -> Result<(), String> {
        match self.task {
            Task::Idle => Ok(()),
            Task::Sit | Task::Stand(_) => Err("坐着呢，先站起来".into()),
            Task::Kick { .. } => Err("正在踢，等一下".into()),
            Task::Roll(_) => Err("正在翻，等一下".into()),
            Task::Pick(_) => Err("正在叼，等一下".into()),
        }
    }

    /// 走 `secs` 秒。前进 -0.18–0.2 米/秒，横移 ±0.3 米/秒（正是往左），转向 ±1 弧度/秒（正是往左）。
    pub fn walk(&mut self, vx: f32, vy: f32, turn: f32, secs: f32) -> Result<(), String> {
        self.ready()?;
        self.free()?;
        self.twist = [vx.clamp(-0.18, 0.2), vy.clamp(-0.3, 0.3), turn.clamp(-1.0, 1.0)];
        self.walk_left = secs.clamp(0.0, 30.0);
        Ok(())
    }

    /// 头的姿势：左右 ±1（正是往左）、上下 ±1（正是抬头）。走着、坐着都能转。
    pub fn look(&mut self, yaw: f32, pitch: f32) -> Result<(), String> {
        self.ready()?;
        if matches!(self.task, Task::Kick { .. } | Task::Pick(_) | Task::Roll(_)) {
            return self.free();
        }
        self.head = [0.0, -pitch.clamp(-1.0, 1.0), yaw.clamp(-1.0, 1.0), 0.0];
        Ok(())
    }

    pub fn sit(&mut self) -> Result<(), String> {
        self.ready()?;
        if !matches!(self.task, Task::Stand(_)) {
            self.free()?;
        }
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.task = Task::Sit;
        Ok(())
    }

    /// 坐着就站起来；站着什么都不做，回 false。
    pub fn stand(&mut self) -> Result<bool, String> {
        self.ready()?;
        if self.task == Task::Sit {
            self.task = Task::Stand(STAND_S);
            return Ok(true);
        }
        Ok(false)
    }

    /// 翻跟头、踢球用的力最大：电量低不做。
    fn strong(&self) -> Result<(), String> {
        if self.low {
            return Err("电量低，翻跟头和踢球先不做".into());
        }
        Ok(())
    }

    pub fn kick(&mut self, left: bool) -> Result<(), String> {
        self.strong()?;
        self.ready()?;
        self.free()?;
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.task = Task::Kick { left, left_s: KICK_S };
        Ok(())
    }

    pub fn roll(&mut self) -> Result<(), String> {
        self.strong()?;
        self.ready()?;
        self.free()?;
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.task = Task::Roll(ROLL_S);
        Ok(())
    }

    pub fn pick(&mut self) -> Result<(), String> {
        self.ready()?;
        self.free()?;
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.task = Task::Pick(0.0);
        Ok(())
    }

    /// 停下：不走、头回正、踢和叼都停。坐着的还坐着。翻到一半不停：停在半空更容易摔。
    pub fn stop(&mut self) {
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.head = [0.0; 4];
        if matches!(self.task, Task::Kick { .. } | Task::Pick(_)) {
            self.task = Task::Idle;
        }
    }

    /// 舵机放松：不出力。站着的会软下去。
    pub fn relax(&mut self) {
        self.relax_now();
    }

    /// 中位校准一个关节：舵机把现在的位置记成中位。舵机要放松着，人先把关节扳到机械中位。
    /// 结果由 MCU 回（[`Control::centered`]）。
    pub fn center(&mut self, joint: usize) -> Result<(), String> {
        if !self.connected() {
            return Err("身体没连上".into());
        }
        if self.on {
            return Err("舵机在用力：先说「放松」，再把关节扳到中位".into());
        }
        if self.centering.is_some() {
            return Err("上一个还在校准，等一下".into());
        }
        self.center = Some(joint);
        self.centering = Some((joint, CENTER_WAIT_TICKS));
        Ok(())
    }

    /// 这个周期要发的中位校准帧。
    pub fn take_center(&mut self) -> Option<Vec<u8>> {
        self.center.take().map(wire::center)
    }

    /// MCU 回了校准的结果。
    pub fn centered(&mut self, joint: usize, ok: bool) {
        if self.centering.map(|(j, _)| j) != Some(joint) {
            return;
        }
        self.centering = None;
        let id = wire::SERVO_IDS[joint];
        self.note = Some(if ok { format!("{id} 号舵机中位校准好了") } else { format!("{id} 号舵机没校准成：舵机在用力，或者它没回话") });
    }

    pub fn status(&self) -> serde_json::Value {
        serde_json::json!({
            "connected": self.connected(),
            "servos": self.on,
            "phase": format!("{:?}", self.rec.phase()),
            "task": format!("{:?}", self.task),
            "walking": self.walk_left > 0.0,
            "tilt_deg": self.imu.tilt_deg().round(),
            "falls": self.falls,
            "centering": self.centering.map(|(j, _)| wire::SERVO_IDS[j]),
            "battery_v": self.battery.map(|b| (b * 10.0).round() / 10.0),
            "battery_low": self.low || self.empty,
            "hottest": self.health.as_ref().map(|h| {
                let (j, t) = h.temp_c.iter().copied().enumerate().max_by_key(|&(_, t)| t).unwrap_or((0, 0));
                serde_json::json!({ "servo": wire::SERVO_IDS[j], "temp_c": t })
            }),
            "resting": self.hot || self.empty || self.rest.is_some(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standing(seq: u32) -> Sensor {
        Sensor { seq, t_us: seq * 8000, q: [0.0; JOINTS], dq: [0.0; JOINTS], acc: [0.0, 0.0, 9.8], gyro: [0.0; 3], on: true, hot: false }
    }

    #[test]
    fn recovery_waits_hold_then_getup() {
        let mut r = Recovery::default();
        for _ in 0..7 {
            assert!(!r.update(80.0));
        }
        assert!(r.update(80.0), "第 8 个周期算摔了");
        assert_eq!(r.phase(), Phase::Hold);
        for _ in 0..49 {
            assert!(!r.update(80.0));
        }
        assert!(r.update(80.0));
        assert_eq!(r.phase(), Phase::Getup);
        for _ in 0..49 {
            r.update(10.0);
        }
        r.update(20.0); // 又歪了：重新数
        for _ in 0..49 {
            r.update(10.0);
        }
        assert_eq!(r.phase(), Phase::Getup);
        r.update(10.0);
        assert_eq!(r.phase(), Phase::Walk);
    }

    #[test]
    fn imu_follows_gravity_and_resets_after_gap() {
        let mut imu = Imu::default();
        let mut s = standing(1);
        imu.update(&s);
        assert!(imu.tilt_deg() < 0.1);
        // 侧躺：加速度计指向 y。没有角速度，靠加速度计慢慢拉过去（时间常数 0.3 秒）。
        for i in 2..200 {
            s = Sensor { seq: i, t_us: i * 8000, acc: [0.0, 9.8, 0.0], ..s };
            imu.update(&s);
        }
        assert!((imu.tilt_deg() - 90.0).abs() < 1.0, "{}", imu.tilt_deg());
        // 断了 0.5 秒：直接用加速度计。
        s = Sensor { t_us: s.t_us + 500_000, acc: [0.0, 0.0, 9.8], ..s };
        imu.update(&s);
        assert!(imu.tilt_deg() < 0.1);
    }

    #[test]
    fn link_loss_relaxes_until_next_command() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..7).map(|_| Mlp::new(blob).unwrap()).collect());
        assert_eq!(c.tick(), None, "没见过身体不发");
        c.feed(standing(1));
        assert_eq!(c.tick().unwrap()[1], 1, "一开始就用力");
        for _ in 0..8 {
            c.tick();
        }
        assert_eq!(c.tick().unwrap()[1], 0, "断了放松");
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err(), "断着不能走");
        c.feed(standing(2));
        assert_eq!(c.tick().unwrap()[1], 0, "连回来了也先放松着");
        c.walk(0.1, 0.0, 0.0, 1.0).unwrap();
        let first = c.tick().unwrap();
        assert_eq!(first[1], 1);
        assert_eq!(first[2..6], 0.0f32.to_le_bytes(), "用力的第一个周期，目标是现在的角度");
    }

    #[test]
    fn center_only_when_relaxed_and_blocks_moves() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..7).map(|_| Mlp::new(blob).unwrap()).collect());
        assert!(c.center(0).is_err(), "身体没连上");
        c.feed(standing(1));
        c.tick();
        assert!(c.center(0).is_err(), "用着力不校准");
        c.relax();
        c.center(0).unwrap();
        assert_eq!(c.take_center(), Some(vec![3, 0]));
        assert_eq!(c.take_center(), None, "只发一次");
        assert!(c.center(1).is_err(), "一次一个");
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err(), "校准时不能用力");
        c.centered(0, true);
        assert_eq!(c.note.take().as_deref(), Some("10 号舵机中位校准好了"));
        c.walk(0.1, 0.0, 0.0, 1.0).unwrap();
        // MCU 不回话：两秒后不等了。
        c.relax();
        c.center(MOUTH).unwrap();
        for i in 0..CENTER_WAIT_TICKS + 1 {
            c.feed(standing(10 + i));
            c.tick();
        }
        assert!(c.note.take().unwrap().contains("34 号舵机"));
        assert!(c.center(MOUTH).is_ok());
    }

    fn health(temp: u8, volt_dv: u8) -> Health {
        Health { temp_c: [temp; JOINTS], volt_dv: [volt_dv; JOINTS], err: [0; JOINTS] }
    }

    #[test]
    fn battery_low_then_empty_rests_until_charged() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..7).map(|_| Mlp::new(blob).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.health(health(40, 80));
        assert_eq!(c.status()["battery_v"], 8.0);
        c.health(health(40, 69));
        assert!(!c.low, "平滑过：一秒掉一伏不算");
        for _ in 0..6 {
            c.health(health(40, 69));
        }
        assert!(c.low && !c.empty);
        assert!(c.tell.take().unwrap().0.contains("电量低"));
        assert!(c.roll().is_err() && c.kick(true).is_err(), "电量低：翻跟头、踢球不做");
        c.walk(0.1, 0.0, 0.0, 1.0).unwrap();
        for _ in 0..10 {
            c.health(health(40, 62));
        }
        let (said, now) = c.tell.take().unwrap();
        assert!(said.contains("电快没了") && now);
        assert_eq!(c.task, Task::Idle, "还没坐：下一个周期坐下");
        c.tick();
        assert_eq!(c.task, Task::Sit);
        assert_eq!(c.walk_left, 0.0, "不走了");
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err());
        for i in 0..REST_TICKS + 1 {
            c.feed(standing(2 + i));
            c.tick();
        }
        assert_eq!(c.tick().unwrap()[1], 0, "坐了 2 秒，放松");
        c.health(health(40, 70));
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err(), "回到 7.0 伏还不够");
        for _ in 0..10 {
            c.health(health(40, 80));
        }
        c.walk(0.1, 0.0, 0.0, 1.0).unwrap();
        c.roll().unwrap_or_else(|e| panic!("充上电了：{e}"));
    }

    #[test]
    fn hot_servo_rests_until_cool() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..7).map(|_| Mlp::new(blob).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        let mut h = health(45, 80);
        h.temp_c[2] = 61;
        c.health(h.clone());
        let (said, now) = c.tell.take().unwrap();
        assert!(said.starts_with("12 号舵机太热（61°C）") && now, "{said}");
        assert_eq!(c.status()["hottest"]["servo"], 12);
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err());
        for i in 0..REST_TICKS + 2 {
            c.feed(standing(2 + i));
            c.tick();
        }
        h.temp_c[2] = 55;
        c.health(h.clone());
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err(), "55°C 还没凉");
        h.temp_c[2] = 50;
        c.health(h);
        c.walk(0.1, 0.0, 0.0, 1.0).unwrap();
        // MCU 自己嫌热放松了：标记带过来。
        c.feed(Sensor { hot: true, ..standing(200) });
        assert!(c.tell.take().unwrap().0.contains("MCU"));
        assert_eq!(c.tick().unwrap()[1], 0);
    }

    #[test]
    fn tasks_block_each_other_and_stop_cancels() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..7).map(|_| Mlp::new(blob).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.sit().unwrap();
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err());
        assert!(c.stand().unwrap());
        assert!(c.kick(true).is_err(), "站起来要一秒");
        for i in 0..51 {
            c.feed(standing(2 + i));
            c.tick();
        }
        assert_eq!(c.task, Task::Idle);
        c.pick().unwrap();
        c.stop();
        assert_eq!(c.task, Task::Idle);
        c.walk(0.5, 0.0, 0.0, 0.04).unwrap();
        assert_eq!(c.twist[0], 0.2, "前进最快 0.2");
        c.feed(standing(60));
        c.tick();
        c.tick();
        assert_eq!(c.twist, [0.0; 3], "走够了停");
    }
}
