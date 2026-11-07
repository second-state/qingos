//! 控制回路：每 20 毫秒拼 61 个输入、选策略、给目标角度。摔了先保持站姿，再爬起来。
//! 看得出要摔时先放软（照 Microduck 的 limp_fall），落了地再挪到站姿、爬起来。
//!
//! 照 XGO 的运行时（xgoduck_runtime_arduino 的 controller.py、policy.py、rl_core.py、recovery.py）：
//! 姿态用角速度计预测、加速度计校正；关节角速度和角速度计做平滑；动作做平滑、按策略缩放。
//! 训练里没有这些平滑，仿真里的对照 sim/vibeduck/duck.py 也没有。真机上 XGO 这样跑。

use crate::idle::{Idle, Want};
use crate::mlp::{Mlp, IN, OUT};
use crate::record::Records;
use crate::tune::Tune;
use crate::sing::Song;
use crate::sound::Sfx;
use crate::wire::{self, target, Done, Found, Ground, Health, Range, Sensor, Side, Tool, JOINTS, MOUTH};

/// 一个周期（秒）。清单的 rate_hz 是 50。
pub const DT: f32 = 0.02;

// rl_core.py 的数。角速度计、关节角速度的平滑按 10 毫秒一个样本算。
// 平滑的权重和姿态的时间常数在调参里（tune.rs 的 gyro_alpha、vel_alpha、gravity_tau）。
const SAMPLE: f32 = 0.01;

// controller.py 的数。
const PICK_S: f32 = 4.0;
const PICK_CLOSE_PHI: f32 = 0.4;
const MOUTH_OPEN: f32 = std::f32::consts::FRAC_PI_6; // 30°
/// 翻跟头多久：XGO 11-05 在真鸭子上从 1.9 改成 1.7。
const ROLL_S: f32 = 1.7;
const STAND_S: f32 = 1.0;
const KICK_S: f32 = 0.4;
/// 坐下、转头要多久（排着的下一个动作等它）。
const SIT_S: f32 = 1.0;
const LOOK_S: f32 = 1.0;
/// 最多排几个动作。
const QUEUE_MAX: usize = 8;

/// 走路时保持航向（照 XGO 11-06 的 heading.py）：往前、横着走，没要转的时候，记下这时的航向，偏了就给一点转向拉回来。
/// 每偏 1 弧度给 1.5 弧度/秒，最多 0.3 弧度/秒；偏不到 3° 不管。歪过 5° 时不开始记航向。
const HOLD_KP: f32 = 1.5;
const HOLD_MAX: f32 = 0.3;
const HOLD_DEAD_DEG: f32 = 3.0;
const HOLD_LEVEL_DEG: f32 = 5.0;

/// IMU 校准（照 XGO 11-05 的 standing_imu.py）：放松着，人把鸭子扶正（和站着时一样朝上），不动 1.5 秒，至少 90 个读数。
/// 加速度计的读数补到「正好 9.8 朝上」，角速度计记下零点。动了、没扶正就不存，原来的留着。
const IMU_CAL_S: f32 = 1.5;
const IMU_CAL_MIN: usize = 90;
/// 摇杆多久没新值算这次驾驶完了：2 秒，和运行时记日志的一样（docs/PHONE.md）。
const DRIVE_TICKS: u32 = 100;

/// 身体那头多少个周期没消息算断了（0.15 秒）。
const STALE_TICKS: u32 = 7;

/// 中位校准等 MCU 回话最多多少个周期（2 秒；MCU 那头约 0.15 秒做完）。
const CENTER_WAIT_TICKS: u32 = 100;
/// 舵机工具等 MCU 回话最多几个周期。查总线最慢：254 个号，八个一个周期（100 Hz），约 0.3 秒。
const TOOL_WAIT_TICKS: u32 = 150;
/// 改号要先查过总线，查完多久以内算数：一分钟。
const SCAN_FRESH_TICKS: u32 = 3000;
/// 换舵机自己认：体况里有舵机没回话，放松着过 3 秒自己查一遍总线；还没认上就 10 秒再查。
const ADOPT_FIRST_TICKS: u32 = 150;
const ADOPT_TICKS: u32 = 500;

// 舵机和电池的保护。阈值是先定的，到货后对着真舵机、真电池再调（image/machine/vibeduck/README.md）。
// MCU 固件在 65°C 让舵机放松（firmware/qduck/duck.cpp 的 HOT_C）；这里早一点，先坐下再放松。
// 舵机自己还有过热、过流卸力，开关在舵机的 EEPROM 里。
// 几条线在调参里（tune.rs）：太热 hot_c 60°C、凉下来 cool_c 50°C；
// 电池是两节 18650（满电 8.4 伏），电量低 low_v 7.0（提醒充电，翻跟头和踢球不做）、
// 电快没了 empty_v 6.6（坐下、放松，充上电回到 back_v 7.2 之前不动）。
/// 电压一秒一个数，走路时会往下掉一点：按 0.3 的权重平滑。
const VOLT_ALPHA: f32 = 0.3;
/// 歇下来时先坐 2 秒，再放松。
const REST_TICKS: u32 = 100;

// 被人拿起来（照 Microduck 的 pickup，判断换成两条看得懂的规则，数是仿真里量的）：
// - 拿起来：脚下没有地，策略还在迈步，腿空甩。腿的目标和实际角度平均差过 LIFT_RAD，满 0.2 秒。
//   仿真里走路时差 0.11–0.21 弧度，手里 0.5–1.0 弧度。
// - 放回地上：停在站姿时膝盖撑着身体，实际比目标弯一点。两个膝盖平均差过 DOWN_RAD，满 0.1 秒，身体也站直了。
//   仿真里地上 0.04–0.07 弧度，手里 0.004 弧度。
// LIFT_RAD 0.35、DOWN_RAD 0.02 在调参里（tune.rs 的 lift_rad、down_rad）。
const LIFT_TICKS: usize = 10;
const DOWN_TICKS: usize = 5;
const UPRIGHT_DEG: f32 = 20.0;
/// 腿从最后的目标挪到站姿用几个周期（0.3 秒）。挪完才看放没放下。
const PAUSE_TICKS: u32 = 15;
/// 刚开始看、刚交还策略的这段时间不判拿起来（0.5 秒）：策略刚接手时腿也会差得多。
const QUIET_TICKS: u32 = 25;
/// 腿的关节：左腿 0–4、右腿 9–13。膝盖是 3 和 12。
/// 测距（前面 VL53L1X、后面 VL6180X）：这么多个周期没来新的，就当没有这个测距。
const RANGE_STALE_TICKS: u32 = 10;
/// 体况一秒一帧：这么多个周期没来，当 MCU 没连上（3 秒）。
const HEALTH_STALE_TICKS: u32 = 150;
/// 开机自查：MCU 连上以后等这么多个周期再查（3 秒）。体况、测距这时都该来了。
const CHECK_TICKS: u32 = 150;
/// 轮滑（XGO 的 Roller mode，策略会往前滑、刹、跟着航向转）：蹬最多多大、一次最多蹬几秒（仿真里 0.2 蹬 2 秒到 0.15 米/秒；
/// 桌上蹬 2 秒，看到桌边以后还滑 8 厘米，改成 1.5 秒）、
/// 不蹬了刹多大、刹几秒（0.15 米/秒时 0.11 米停住；刹久了会往后倒着滑）、前面没地的线放远多少毫米。
const ROLLER_PUSH: f32 = 0.2;
const ROLLER_PUSH_S: f32 = 1.5;
const ROLLER_BRAKE: f32 = -0.2;
const ROLLER_BRAKE_S: f32 = 1.0;
const ROLLER_EDGE_MM: f32 = 100.0;
/// 轮滑的转向那一格是「目标航向减现在的航向」（弧度），训练时限在 ±0.5（xgoduck_velocity_swizzle_env_cfg.py）。
/// 一直给同一个数它会原地打转（仿真里一秒约 110°）：要跟着航向变小。仿真里转 90° 约 1 秒，多转少转约 10°。
const ROLLER_AIM: f32 = 0.5;

/// 角度放回 -π 到 π。
fn wrap(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (a + PI).rem_euclid(TAU) - PI
}
/// 歪过这么多度，测距不算：刚站起来时躯干还仰着，前面的线打得太远（仿真里 9° 到 14° 时量到 236、308 毫米）。
/// 平地上走着 99% 的时候不过 4°。
const RANGE_TILT_DEG: f32 = 8.0;
/// 连着几次看到没地、有东西才算：一次是噪声。测距 50 毫秒一次。
const EDGE_TIMES: u8 = 2;
/// 校准串扰：先等几次（补偿刚改成 0），再收几次取平均。卡片要在 10 厘米左右。
const CAL_SKIP: u32 = 4;
const CAL_TAKE: usize = 20;
const CAL_MM: std::ops::RangeInclusive<f32> = 70.0..=130.0;
const LEGS: [usize; 10] = [0, 1, 2, 3, 4, 9, 10, 11, 12, 13];

/// 被拿着：腿从 `from` 挪到站姿，停着。
struct Held {
    from: [f32; JOINTS],
    ticks: u32,
    load: std::collections::VecDeque<f32>,
}

// 要摔了（照 Microduck 的 duck_control::fall，数也照它）：重力方向在躯干里怎么转，角速度计直接给（dg/dt = -ω × g）。
// 已经歪过 FALL_TILT_Z、还在往下倒、0.3 秒后会歪过 FALL_PREDICT_Z，连着 3 个周期，就放软。
// 只从站着的时候算：歪不到 FALL_TILT_Z 满 0.2 秒才开始看，放软一次要再站好才看下一次。
const FALL_TILT_Z: f32 = -0.90; // 约 26°
const FALL_PREDICT_Z: f32 = -0.5; // 60°
const FALL_LOOKAHEAD: f32 = 0.3;
const FALL_TICKS: u32 = 3;
const FALL_ARM_TICKS: u32 = 10;
/// 放软以后身体不转了（角速度计不到这个，弧度/秒）满 0.2 秒，算落了地；最多等 2 秒。
const LIMP_STILL: f32 = 0.5;
const LIMP_STILL_TICKS: u32 = 10;
const LIMP_MAX_TICKS: u32 = 100;
// 爬不起来（卡住了、被压着、舵机没劲）：一直照着爬的策略出力，舵机会热、会坏。
// 一次最多爬 GETUP_TRY_TICKS（8 秒；仿真里推倒后 2 到 4 秒站好），没站好放软歇 GETUP_REST_TICKS（3 秒）再爬。
// 连着 GETUP_TRIES 次没站好就不爬了：放软，喊一声人，等人动它。
// 有人动过（转得比 MOVED 快，或者加速度计比重力差过 JOLT：推着滑、不转也算）、放下不动满 1 秒，再爬。
// 人还拿着、一直在晃，就一直等。仿真里卡着不动时是 0，拨一下是 30 以上。
const GETUP_TRY_TICKS: u32 = 400;
const GETUP_REST_TICKS: u32 = 150;
const GETUP_TRIES: u32 = 3;
const MOVED: f32 = 1.5;
const JOLT: f32 = 8.0;

/// 躯干往歪里倒得多快：重力方向的 z 每秒变多少。正的是越来越歪。
fn tip_rate(g: [f32; 3], w: [f32; 3]) -> f32 {
    -(w[0] * g[1] - w[1] * g[0])
}

/// 正在往下倒时不判拿起来：被推倒时腿也乱甩，停了腿更站不住。
const TIP_RATE: f32 = 0.3;

/// 要摔了吗。
#[derive(Default)]
struct FallSoon {
    upright: u32,
    falling: u32,
    armed: bool,
}

impl FallSoon {
    /// `g` 是重力方向（站直是 0, 0, -1），`w` 是角速度。要放软的那一个周期回 true。
    fn update(&mut self, g: [f32; 3], w: [f32; 3]) -> bool {
        if g[2] <= FALL_TILT_Z {
            self.upright += 1;
            self.armed |= self.upright >= FALL_ARM_TICKS;
        } else {
            self.upright = 0;
        }
        let rate = tip_rate(g, w);
        let going = g[2] > FALL_TILT_Z && rate > 0.0 && g[2] + rate * FALL_LOOKAHEAD > FALL_PREDICT_Z;
        if !going || !self.armed {
            self.falling = 0;
            return false;
        }
        self.falling += 1;
        if self.falling >= FALL_TICKS {
            *self = FallSoon::default();
            return true;
        }
        false
    }
}

/// 八个策略。顺序就是 [`Control::new`] 收的顺序。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Walk,
    Getup,
    Sitstand,
    Pick,
    Roulade,
    KickLeft,
    KickRight,
    /// 轮滑（XGO 的 Roller mode）：要换带轮子的脚。
    Roller,
}

pub const NAMES: [&str; 8] = ["walk", "getup", "sitstand", "pick", "roulade", "kick-left", "kick-right", "roller"];
/// 给人看的名字，和 [`NAMES`] 一一对应。
pub const TITLES: [&str; 8] = ["走路", "爬起来", "坐下站起", "叼东西", "翻跟头", "左脚踢", "右脚踢", "轮滑"];

impl Which {
    fn scale(self) -> f32 {
        match self {
            // XGO 11-05 去掉了坐下站起的 1.1；11-06 轮滑从 0.7 改成 0.8。都是在真鸭子上调的。
            Which::KickLeft | Which::KickRight => 0.8,
            Which::Roller => 0.8,
            _ => 1.0,
        }
    }
    /// 动作平滑：腿、头。0 是不平滑。别的策略用调参里的 leg_smooth、head_smooth。
    fn alphas(self, t: &Tune) -> (f32, f32) {
        match self {
            Which::KickLeft | Which::KickRight => (0.0, 0.0),
            // XGO 11-05 从 0.15 改成 0.05。
            Which::Roulade => (0.05, 0.05),
            Which::Roller => (0.4, 0.5),
            _ => (t.leg_smooth, t.head_smooth),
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

/// 坐着时来的动作：先站起来，站好了再做。
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    /// 往哪走、走几秒。
    Walk([f32; 3], f32),
    Do(Task),
}

/// 一个动作命令。排在后面的等前面的做完（[`Control::later`]）。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    /// 前进、横移、转向、几秒。
    Walk(f32, f32, f32, f32),
    Sit,
    Stand,
    /// 左脚？
    Kick(bool),
    Roll,
    Pick,
    /// 左右、上下。
    Look(f32, f32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// 照命令做。
    Walk,
    /// 要摔了：舵机放松，等身体落地不转了。
    Limp,
    /// 摔了：先保持站姿 1 秒。
    Hold,
    /// 爬起来。
    Getup,
    /// 这次没爬起来：放软歇一下，再爬。
    Rest,
    /// 几次都没爬起来：放软，等人动它。
    Stuck,
}

/// recovery.py：歪过 55° 满 0.15 秒算摔了；保持站姿 1 秒；爬起来，歪不到 15° 满 1 秒算站好了。
/// 爬不起来的（GETUP_TRY_TICKS 那几条）是我们加的。
#[derive(Default)]
struct Recovery {
    phase: Option<Phase>,
    ticks: u32,
    /// 放软以后身体不转了几个周期。
    still: u32,
    /// 这次爬了几个周期。
    tried: u32,
    /// 这回摔了以后，爬了几次没站好。
    tries: u32,
    /// 起不来以后，有人动过它。
    moved: bool,
}

impl Recovery {
    fn phase(&self) -> Phase {
        self.phase.unwrap_or(Phase::Walk)
    }

    /// 舵机放软着：要摔了、没爬起来歇着、起不来等人。
    fn soft(&self) -> bool {
        matches!(self.phase(), Phase::Limp | Phase::Rest | Phase::Stuck)
    }

    /// `spin` 是转得多快（弧度/秒），`jolt` 是加速度计比重力差多少（米/秒²）。
    fn update(&mut self, tilt_deg: f32, spin: f32, jolt: f32) -> bool {
        let before = self.phase();
        let next = match before {
            Phase::Limp => {
                self.ticks += 1;
                self.still = if spin < LIMP_STILL { self.still + 1 } else { 0 };
                (self.still >= LIMP_STILL_TICKS || self.ticks >= LIMP_MAX_TICKS).then_some(Phase::Hold)
            }
            Phase::Walk => {
                self.ticks = if tilt_deg > 55.0 { self.ticks + 1 } else { 0 };
                (self.ticks >= 8).then_some(Phase::Hold)
            }
            Phase::Hold => {
                self.ticks += 1;
                (self.ticks >= 50).then_some(Phase::Getup)
            }
            Phase::Getup => {
                self.tried += 1;
                self.ticks = if tilt_deg < 15.0 { self.ticks + 1 } else { 0 };
                if self.ticks >= 50 {
                    Some(Phase::Walk)
                } else if self.tried >= GETUP_TRY_TICKS {
                    self.tries += 1;
                    Some(if self.tries >= GETUP_TRIES { Phase::Stuck } else { Phase::Rest })
                } else {
                    None
                }
            }
            Phase::Rest => {
                self.ticks += 1;
                (self.ticks >= GETUP_REST_TICKS).then_some(Phase::Hold)
            }
            Phase::Stuck => {
                let calm = spin < LIMP_STILL;
                if !self.moved {
                    // 先等身体不转了满 1 秒，再看有没有人动它：刚放软时身体自己会塌一下。
                    if self.ticks < 50 {
                        self.ticks = if calm { self.ticks + 1 } else { 0 };
                    } else {
                        self.moved = spin > MOVED || jolt > JOLT;
                    }
                    None
                } else {
                    self.still = if calm { self.still + 1 } else { 0 };
                    (self.still >= 50).then_some(Phase::Hold)
                }
            }
        };
        if let Some(p) = next {
            if p == Phase::Walk || before == Phase::Stuck {
                self.tries = 0;
            }
            self.phase = Some(p);
            self.ticks = 0;
            self.still = 0;
            self.tried = 0;
            self.moved = false;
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
    /// 加速度计量到的比重力差多少（米/秒²）：被人碰了一下。
    jolt: f32,
    /// 走路时前后加速度补多少（米/秒²，Control::steer 定）。IMU 校准过才不是 0。
    push_x: f32,
}

impl Imu {
    fn update(&mut self, s: &Sensor, k: &Tune) {
        let dt = self.last_us.map(|t| s.t_us.wrapping_sub(t) as f32 * 1e-6).unwrap_or(SAMPLE);
        self.last_us = Some(s.t_us);
        let reset = dt > 0.1;
        let dt = dt.clamp(0.001, 0.1);
        match &mut self.vel {
            Some(v) if !reset => {
                let a = k.vel_alpha.powf(dt / SAMPLE);
                v.iter_mut().zip(&s.dq).for_each(|(o, n)| *o = a * *o + (1.0 - a) * n);
            }
            v => *v = Some(s.dq),
        }
        // IMU 校准过：加速度加上补的，角速度减掉零点（tune.rs 的 imu_*）。
        let (acc, gyro) = if k.imu_fixed() {
            let d = std::f32::consts::PI / 180.0;
            (
                [s.acc[0] + k.imu_acc_x + self.push_x, s.acc[1] + k.imu_acc_y, s.acc[2] + k.imu_acc_z],
                [s.gyro[0] - k.imu_gyro_x * d, s.gyro[1] - k.imu_gyro_y * d, s.gyro[2] - k.imu_gyro_z * d],
            )
        } else {
            (s.acc, s.gyro)
        };
        // 加速度计量的是比力，站着朝上；重力方向是它的反方向。
        let down = [-acc[0], -acc[1], -acc[2]];
        let norm = len(&down);
        self.jolt = (norm - 9.8).abs();
        let unit = (norm > 1e-6).then(|| down.map(|v| v / norm));
        match self.grav {
            Some([gx, gy, gz]) if !reset => {
                let [wx, wy, wz] = gyro;
                // 世界里不动的向量在转着的躯干坐标里：dg/dt = -ω × g。
                let mut p = unitize([gx + (wz * gy - wy * gz) * dt, gy + (wx * gz - wz * gx) * dt, gz + (wy * gx - wx * gy) * dt]);
                if let Some(a) = unit {
                    let trust = (1.0 - (norm / 9.8 - 1.0).abs() / 0.2).max(0.0);
                    let gain = (1.0 - (-dt / k.gravity_tau).exp()) * trust;
                    p = unitize([0, 1, 2].map(|i| (1.0 - gain) * p[i] + gain * a[i]));
                }
                self.grav = Some(p);
                let a = k.gyro_alpha.powf(dt / SAMPLE);
                self.gyro = [0, 1, 2].map(|i| a * self.gyro[i] + (1.0 - a) * gyro[i]);
            }
            _ => {
                self.grav = Some(unit.unwrap_or([0.0, 0.0, -1.0]));
                self.gyro = gyro;
            }
        }
    }

    fn tilt_deg(&self) -> f32 {
        let g = self.grav.unwrap_or([0.0, 0.0, -1.0]);
        (-g[2] / len(&g)).clamp(-1.0, 1.0).acos().to_degrees()
    }
}

/// IMU 的一个原始读数：MCU 的时刻（微秒）、加速度（米/秒²）、角速度（弧度/秒）。
type ImuRow = (u32, [f32; 3], [f32; 3]);

/// 扶正了没有：加速度 7–12.5 米/秒²，朝上偏不过 45°（加速度计量的是比力，站着 z 是 +9.8）。
fn standing(acc: &[f32; 3]) -> Result<f32, String> {
    let n = len(acc);
    if !(7.0..=12.5).contains(&n) {
        return Err(format!("加速度 {n:.1} 米/秒²，不对：扶稳别动"));
    }
    if acc[2] / n < std::f32::consts::FRAC_1_SQRT_2 {
        return Err("没扶正：鸭子要和站着时一样朝上".into());
    }
    Ok(n)
}

/// IMU 校准的算法（standing_imu.py 的 estimate）：1.5 秒不动的原始读数 (微秒, 加速度 米/秒², 角速度 弧度/秒)。
/// 回 (加速度补多少 米/秒², 角速度零点 °/秒)。动了、断了、没扶正，回 Err。
fn imu_fix(rows: &[ImuRow]) -> Result<([f32; 3], [f32; 3]), String> {
    let span = |a: u32, b: u32| b.wrapping_sub(a) as f32 * 1e-6;
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return Err("没有读数".into()) };
    if rows.len() < IMU_CAL_MIN || span(first.0, last.0) < IMU_CAL_S - 0.02 {
        return Err("读数不够".into());
    }
    if rows.windows(2).any(|w| !(0.0 < span(w[0].0, w[1].0) && span(w[0].0, w[1].0) <= 0.1)) {
        return Err("读数断了".into());
    }
    let deg = 180.0 / std::f32::consts::PI;
    let n = rows.len() as f32;
    let acc: Vec<[f32; 3]> = rows.iter().map(|r| r.1).collect();
    let gyro: Vec<[f32; 3]> = rows.iter().map(|r| r.2.map(|v| v * deg)).collect();
    let mean = |v: &[[f32; 3]]| [0, 1, 2].map(|i| v.iter().map(|r| r[i]).sum::<f32>() / n);
    let std = |v: &[[f32; 3]], m: [f32; 3]| len(&[0, 1, 2].map(|i| (v.iter().map(|r| (r[i] - m[i]).powi(2)).sum::<f32>() / n).sqrt()));
    let peak = |v: &[[f32; 3]], m: [f32; 3]| v.iter().map(|r| len(&[r[0] - m[0], r[1] - m[1], r[2] - m[2]])).fold(0.0, f32::max);
    let (ma, mg) = (mean(&acc), mean(&gyro));
    if std(&acc, ma) > 0.30 || std(&gyro, mg) > 1.125 || peak(&acc, ma) > 1.0 || peak(&gyro, mg) > 4.5 || mg.iter().any(|v| v.abs() > 12.0) {
        return Err("动了：扶稳别动，再来一次".into());
    }
    standing(&ma)?;
    Ok(([-ma[0], -ma[1], 9.8 - ma[2]], mg))
}

fn len(v: &[f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn unitize(v: [f32; 3]) -> [f32; 3] {
    let n = len(&v);
    v.map(|x| x / n)
}

/// 体况里没回话的舵机号（「12、13」），都回了是空的。没回话的三项都是 0。
/// 舵机自己报的错，照飞特 STS 回话里的状态字节：每一位一种。
fn servo_error(e: u8) -> String {
    const BITS: [(u8, &str); 6] = [(0x01, "电压不对"), (0x02, "角度传感器坏了"), (0x04, "太热"), (0x08, "电流太大"), (0x10, "角度超限"), (0x20, "过载")];
    let said: Vec<&str> = BITS.iter().filter(|(b, _)| e & b != 0).map(|(_, s)| *s).collect();
    if said.is_empty() { format!("0x{e:02X}") } else { said.join("、") }
}

fn lost(h: &Health) -> String {
    (0..JOINTS).filter(|&j| h.temp_c[j] == 0).map(|j| wire::SERVO_IDS[j].to_string()).collect::<Vec<_>>().join("、")
}

/// 查总线的结果，一句话：几个、少了谁、多了谁。
fn bus_summary(found: &[Found]) -> String {
    let missing: Vec<String> = wire::SERVO_IDS.iter().filter(|id| !found.iter().any(|f| f.id == **id)).map(|id| id.to_string()).collect();
    let extra: Vec<String> = found.iter().filter(|f| !wire::SERVO_IDS.contains(&f.id)).map(|f| f.id.to_string()).collect();
    let mut say = format!("总线上有 {} 个舵机", found.len());
    if missing.is_empty() && extra.is_empty() {
        say += "，15 个都对";
    }
    if !missing.is_empty() {
        say += &format!("；少了 {} 号", missing.join("、"));
    }
    if !extra.is_empty() {
        say += &format!("；多了 {} 号（不是鸭子的号，新换的舵机多半是 1 号）", extra.join("、"));
    }
    say
}

/// 能自己认的样子：正好少一个鸭子的号，正好多一个号，是出厂的 1 号。返回少的那个号。
fn adoptable(found: &[Found]) -> Option<u8> {
    let mut missing = wire::SERVO_IDS.iter().filter(|id| !found.iter().any(|f| f.id == **id));
    let mut extra = found.iter().filter(|f| !wire::SERVO_IDS.contains(&f.id));
    match (missing.next(), missing.next(), extra.next(), extra.next()) {
        (Some(&to), None, Some(f), None) if f.id == 1 => Some(to),
        _ => None,
    }
}

/// 在唱的歌：等到哪一秒（Unix）、再等几秒（轮唱晚进的）、唱了几秒、每个音张嘴的时段。
struct Singing {
    song: &'static Song,
    at: Option<i64>,
    wait: f32,
    t: f32,
    mouth: Vec<(f32, f32)>,
}

/// 一个测距：最近一帧和它来了几个周期，连着几次看到没地、看到有东西。没接是 `last` 为 None。
#[derive(Default)]
struct Ranger {
    last: Option<(Range, u32)>,
    edge: u8,
    near: u8,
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
    /// 只转不用力：回路照算，发给 MCU 的目标都是放松。到货第一天对方向用（照 XGO 的 Inference only）。
    dry: bool,
    /// 这个周期算出来的目标角度。
    want: [f32; JOINTS],
    /// 被人拿着。
    held: Option<Held>,
    fall_soon: FallSoon,
    /// 放软落地以后，保持站姿从哪挪过去（落地时的关节角度）。
    limp_from: Option<[f32; JOINTS]>,
    /// 最近几个周期腿的目标和实际差多少。
    swing: std::collections::VecDeque<f32>,
    /// 还有几个周期不判拿起来。
    quiet: u32,
    /// 最近一次要它做的：(说的是什么, 没做的话为什么, 过了几个周期)。现况里看。
    asked: Option<(String, Option<String>, u32)>,
    /// 这个周期实际在做什么：(谁在管, 给策略的命令, 头)。现况里看。
    doing: (&'static str, [f32; 3], [f32; 4]),
    /// 实际频率：这一秒数到几个周期、几帧传感器，从哪个传感器时间（微秒）数起；上一秒的数。
    count: (u32, u32, Option<u32>),
    hz: (u32, u32),
    /// 人用摇杆开着：还剩几个周期。推一下记满，松手清零。这期间模型的动作不做（人说了算）。
    drive: u32,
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
    /// 舵机工具：要发给 MCU 的；发出去了、等结果的（还等几个周期）。
    tool: Option<Tool>,
    tooling: Option<(Tool, u32)>,
    /// 最近一次查总线：回了话的舵机，查完过了几个周期。
    scanned: Option<(Vec<Found>, u32)>,
    /// 换舵机自己认：还有几个周期自己查总线；这次查总线是不是自己查的；上次自己查到的那句话。
    adopt: u32,
    auto_scan: bool,
    bus_said: Option<String>,
    /// 这次开机改过的增益：每个关节 (KP, KD)。
    gains: [Option<(u8, u8)>; JOINTS],
    /// 每个舵机的记录（record.rs）。lib.rs 开机时读、到点存。
    pub records: Records,
    /// 调参（tune.rs）。lib.rs 开机时读，改了马上存。
    pub tune: Tune,
    /// 现在（Unix 秒），lib.rs 每个周期填。换舵机时记日子用。
    pub unix: i64,
    /// 要记一行日志的事。
    pub note: Option<String>,
    /// 要告诉人的事：(话, 要不要马上说)。
    pub tell: Option<(String, bool)>,
    /// 最近一次体况；它来了以后过了几个周期。
    health: Option<Health>,
    health_age: u32,
    /// 开机自查还要等几个周期。None 是查过了。
    check_left: Option<u32>,
    /// 平滑过的电池电压。
    battery: Option<f32>,
    low: bool,
    empty: bool,
    /// 舵机太热，在歇着。
    hot: bool,
    /// 歇下来：坐着，再过几个周期放松。
    rest: Option<u32>,
    /// 站起来以后要做的。
    then: Option<Then>,
    /// 排着的下一个动作还要等几秒：坐稳、头转过去。
    wait: f32,
    /// 排着的动作。
    queue: std::collections::VecDeque<Cmd>,
    /// 行为层：没人管时东张西望、打盹、闲逛（idle.rs）。
    idle: Idle,
    /// 两个测距：前面、后面（下标是 `Side`）。
    ranges: [Ranger; 2],
    /// 发给 MCU 的后面测距的串扰补偿（MCPS）。None 是还没发：刚连上，或者测距断过。
    xtalk_sent: Option<f32>,
    /// 正在校准串扰：(还要跳过几次, 收到的 (毫米, MCPS))。
    cal: Option<(u32, Vec<(f32, f32)>)>,
    /// 调参改了要存（校准串扰改的）。lib.rs 取走去存。
    pub tune_dirty: bool,
    /// 要叫一声（sound.rs）。lib.rs 拿走、合成、交给系统放。
    pub sfx: Option<Sfx>,
    /// 轮滑模式：脚换成了带轮子的（人说的，app 看不出来）。走用轮滑的策略，不坐、不踢、不翻、不叼、不闲逛。
    pub roller: bool,
    /// 说过用传来的、开机时没查过、用了原来的策略（lib.rs 填）。部件里算不好。
    pub refused: Vec<&'static str>,
    /// 轮滑时给策略的命令（蹬，平滑过；0；航向差）。
    glide: [f32; 3],
    /// 轮滑：陀螺仪积分出来的航向、要朝的航向（弧度，往左是正）。转向命令挪要朝的航向。
    yaw: f32,
    aim: f32,
    /// 走路保持航向：积分出来的航向（弧度，往左是正，不绕回）、要保持的航向。上一次算航向是第几个周期：
    /// 中间有周期没算（拿起来、放软、做别的动作），航向就作废，重新记。
    walk_yaw: Option<f32>,
    walk_aim: Option<f32>,
    steer_n: u32,
    /// 第几个周期。
    tick_n: u32,
    /// 正在校准 IMU：收到的原始读数 (MCU 的时刻微秒, 加速度, 角速度)。
    imu_cal: Option<Vec<ImuRow>>,
    /// 轮滑：刚才在蹬、这一下蹬了几秒、还要刹几秒。
    pushed: bool,
    push_s: f32,
    brake_left: f32,
    /// 在唱的歌（sing.rs）：等到点再唱，唱的时候跟着音张嘴。
    singing: Option<Singing>,
    /// 到点了，要唱这首：lib.rs 拿走、合成、交给系统放。
    pub sing_now: Option<&'static Song>,
    /// 唱到一半不唱了：lib.rs 叫系统停掉在放的那段。
    pub hush_now: bool,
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
            dry: false,
            want: [0.0; JOINTS],
            held: None,
            fall_soon: FallSoon::default(),
            limp_from: None,
            swing: Default::default(),
            quiet: QUIET_TICKS,
            asked: None,
            doing: ("没连上", [0.0; 3], [0.0; 4]),
            count: (0, 0, None),
            hz: (0, 0),
            drive: 0,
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
            tool: None,
            tooling: None,
            scanned: None,
            adopt: ADOPT_FIRST_TICKS,
            auto_scan: false,
            bus_said: None,
            gains: [None; JOINTS],
            records: Records::new(0),
            tune: Tune::default(),
            unix: 0,
            note: None,
            tell: None,
            health: None,
            health_age: 0,
            check_left: Some(CHECK_TICKS),
            battery: None,
            low: false,
            empty: false,
            hot: false,
            rest: None,
            then: None,
            wait: 0.0,
            queue: Default::default(),
            idle: Idle::default(),
            ranges: Default::default(),
            xtalk_sent: None,
            cal: None,
            tune_dirty: false,
            sfx: None,
            singing: None,
            roller: false,
            refused: Vec::new(),
            glide: [0.0; 3],
            yaw: 0.0,
            aim: 0.0,
            walk_yaw: None,
            walk_aim: None,
            steer_n: 0,
            tick_n: 0,
            imu_cal: None,
            pushed: false,
            push_s: 0.0,
            brake_left: 0.0,
            sing_now: None,
            hush_now: false,
        }
    }

    /// MCU 来了一帧传感器。
    pub fn feed(&mut self, s: Sensor) {
        if s.hot && !self.hot {
            self.hot = true;
            self.relax_now();
            self.tell = Some(("舵机太热，MCU 让它们放松了。我歇一会儿，凉下来再动".into(), true));
        }
        self.imu.update(&s, &self.tune);
        self.imu_sample(&s);
        self.count.1 += 1;
        let from = *self.count.2.get_or_insert(s.t_us);
        if s.t_us.wrapping_sub(from) >= 1_000_000 {
            self.hz = (self.count.0, self.count.1);
            self.count = (0, 0, Some(s.t_us));
        }
        self.last = Some(s);
        self.since = 0;
    }

    /// MCU 每秒一帧体况：管电池和温度。
    pub fn health(&mut self, h: Health) {
        self.records.health(&h);
        let mut volts: Vec<f32> = h.volt_dv.iter().filter(|&&v| v > 0).map(|&v| v as f32 / 10.0).collect();
        volts.sort_by(f32::total_cmp);
        if let Some(&mid) = volts.get(volts.len() / 2) {
            let b = self.battery.map_or(mid, |b| b + VOLT_ALPHA * (mid - b));
            self.battery = Some(b);
            if b < self.tune.empty_v && !self.empty {
                self.empty = true;
                self.tell = Some((format!("电快没了（{b:.1} 伏）。我先坐下歇着，充上电再动"), true));
                self.rest_now();
            } else if b < self.tune.low_v && !self.low {
                self.low = true;
                self.tell = Some((format!("电量低（{b:.1} 伏），该充电了。翻跟头和踢球先不做"), false));
            } else if b >= self.tune.back_v && (self.low || self.empty) {
                self.low = false;
                self.empty = false;
                self.note = Some(format!("电池回到 {b:.1} 伏"));
            }
        }
        let (j, t) = h.temp_c.iter().copied().enumerate().max_by_key(|&(_, t)| t).unwrap_or((0, 0));
        if t as f32 >= self.tune.hot_c && !self.hot {
            self.hot = true;
            self.tell = Some((format!("{} 号舵机太热（{t}°C）。我先坐下歇一会儿，凉下来再动", wire::SERVO_IDS[j]), true));
            self.rest_now();
        } else if self.hot && t > 0 && t as f32 <= self.tune.cool_c {
            self.hot = false;
            self.note = Some(format!("舵机凉下来了（最热 {t}°C）"));
        }
        // 开机后第一帧体况就有舵机没回话：多半刚换了舵机。不用力，好自己认（look_for_new_servo）。
        if self.health.is_none() && self.on {
            let lost = lost(&h);
            if !lost.is_empty() {
                self.relax_now();
                self.note = Some(format!("开机时 {lost} 号舵机没回话：先不用力"));
            }
        }
        if let Some(old) = &self.health {
            for (i, (&e, &was)) in h.err.iter().zip(&old.err).enumerate() {
                if e != was && e != 0 {
                    self.note = Some(format!("{} 号舵机报错：{}（0x{e:02X}）", wire::SERVO_IDS[i], servo_error(e)));
                }
            }
        }
        self.health = Some(h);
        self.health_age = 0;
    }

    /// 体况是新的：MCU 连着。IMU 读不到时 MCU 不发传感器帧，体况照发。
    fn health_fresh(&self) -> bool {
        self.health.is_some() && self.health_age <= HEALTH_STALE_TICKS
    }

    /// 没回话的舵机号（「12、13」）。体况不是新的就不知道：空的。
    fn lost_now(&self) -> String {
        match &self.health {
            Some(h) if self.health_fresh() => lost(h),
            _ => String::new(),
        }
    }

    /// 每个部件好不好：(名字, 好不好, 一句话)。好不好是 None：还不知道（MCU 没连上、还没读到）。
    /// 现况、duck.status 里给，开机自查也看它。
    pub fn parts(&self) -> Vec<(&'static str, Option<bool>, String)> {
        let up = self.connected() || self.health_fresh();
        let unknown = || (None, if up { "体况 3 秒没来，不知道" } else { "MCU 没连上，不知道" }.to_string());
        let servos = match &self.health {
            Some(h) if self.health_fresh() => self.servo_part(h),
            _ => unknown(),
        };
        let imu = if self.connected() {
            (Some(true), if self.tune.imu_fixed() { "有数，校准过" } else { "有数，没校准" }.into())
        } else if self.health_fresh() {
            (Some(false), "没数：MCU 读不到 IMU，查 IMU 的线".into())
        } else {
            unknown()
        };
        let battery = match self.battery {
            _ if !self.health_fresh() => unknown(),
            None => (None, "还没读到".into()),
            Some(b) if self.empty => (Some(false), format!("{b:.1} 伏，电快没了")),
            Some(b) if self.low => (Some(false), format!("{b:.1} 伏，电量低")),
            Some(b) => (Some(true), format!("{b:.1} 伏")),
        };
        let range = |side: Side| match &self.ranges[side as usize].last {
            _ if !up => unknown(),
            Some((r, _)) if r.ground() == wire::Ground::Broken => (Some(false), "芯片报错：查线，不行就换一个".to_string()),
            Some(_) => (Some(true), "有数".to_string()),
            None => (Some(false), "没数：查线。没有它也能动，只是看不见有没有地".into()),
        };
        let mcu = if up { (Some(true), "连着".to_string()) } else { (Some(false), "没连上：查 UNO Q 和扩展板之间的线".into()) };
        let policy = if self.refused.is_empty() {
            (Some(true), format!("{} 个都在", self.nets.len()))
        } else {
            (Some(false), {
            let names: Vec<&str> = self.refused.iter().map(|n| NAMES.iter().position(|m| m == n).map_or(*n, |i| TITLES[i])).collect();
            format!("{}：传来的没查过，在用原来的。重新传一个，或者在「策略」换回原来的", names.join("、"))
        })
        };
        [("MCU", mcu), ("舵机", servos), ("IMU", imu), ("电池", battery), ("前面的测距", range(Side::Front)), ("后面的测距", range(Side::Back)), ("策略", policy)]
            .into_iter()
            .map(|(name, (ok, what))| (name, ok, what))
            .collect()
    }

    /// 舵机那张卡：没回话的、自己报错的、太热的，都写出号和原因。都好写最热的那个。
    fn servo_part(&self, h: &Health) -> (Option<bool>, String) {
        let mut bad = Vec::new();
        let lost = lost(h);
        if !lost.is_empty() {
            bad.push(format!("{lost} 号没回话：查线，或者号不对"));
        }
        for j in 0..JOINTS {
            let id = wire::SERVO_IDS[j];
            if h.err[j] != 0 {
                bad.push(format!("{id} 号报错：{}", servo_error(h.err[j])));
            }
            if h.temp_c[j] as f32 >= self.tune.hot_c {
                bad.push(format!("{id} 号 {}°C，太热", h.temp_c[j]));
            }
        }
        if !bad.is_empty() {
            return (Some(false), bad.join("；"));
        }
        let (j, t) = h.temp_c.iter().copied().enumerate().max_by_key(|&(_, t)| t).unwrap_or((0, 0));
        (Some(true), format!("15 个都回话，最热 {} 号 {t}°C", wire::SERVO_IDS[j]))
    }

    /// 每个舵机一行：号、温度、电压、好不好、不好的原因。体况不是新的就是 null。
    fn servos(&self) -> serde_json::Value {
        let Some(h) = self.health.as_ref().filter(|_| self.health_fresh()) else { return serde_json::Value::Null };
        (0..JOINTS)
            .map(|j| {
                let mut bad = Vec::new();
                if h.temp_c[j] == 0 {
                    bad.push("没回话".to_string());
                }
                if h.err[j] != 0 {
                    bad.push(format!("报错：{}", servo_error(h.err[j])));
                }
                if h.temp_c[j] as f32 >= self.tune.hot_c {
                    bad.push("太热".to_string());
                }
                serde_json::json!({ "id": wire::SERVO_IDS[j], "temp_c": h.temp_c[j], "volts": h.volt_dv[j] as f64 / 10.0, "ok": bad.is_empty(), "what": bad.join("，") })
            })
            .collect()
    }

    /// 开机自查：MCU 连上 3 秒以后查一遍。都好记一行日志；有不好的告诉人。
    /// 少了舵机不站（ready），IMU 没数 MCU 不用力，电快没了歇着：这些各自管，这里只说出来。
    fn self_check(&mut self) {
        let bad: Vec<String> = self.parts().into_iter().filter(|p| p.1 == Some(false)).map(|(name, _, what)| format!("{name}：{what}")).collect();
        if bad.is_empty() {
            self.note = Some("开机自查：都好".into());
        } else {
            self.tell = Some((format!("开机自查有问题。{}", bad.join("；")), true));
        }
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
        self.tick_n = self.tick_n.wrapping_add(1);
        for side in [Side::Front, Side::Back] {
            let r = &mut self.ranges[side as usize];
            let Some((_, age)) = &mut r.last else { continue };
            *age = age.saturating_add(1);
            if *age > RANGE_STALE_TICKS {
                *r = Ranger::default();
                self.note = Some(format!("{}的测距 0.2 秒没来新的：当没有这个测距", side.name()));
                if side == Side::Back {
                    self.xtalk_sent = None;
                    if self.cal.take().is_some() {
                        self.tell = Some(("后面的测距没数了，串扰没校准成".into(), false));
                    }
                }
            }
        }
        self.count.0 += 1;
        self.drive = self.drive.saturating_sub(1);
        if let Some(a) = &mut self.asked {
            a.2 = a.2.saturating_add(1);
        }
        if let Some((t, left)) = self.tooling {
            self.tooling = left.checked_sub(1).map(|l| (t, l));
            if self.tooling.is_none() {
                self.auto_scan = false;
                self.note = Some("舵机工具：MCU 三秒没回音".into());
            }
        }
        if let Some((_, age)) = &mut self.scanned {
            *age = age.saturating_add(1);
        }
        self.look_for_new_servo();
        self.health_age = self.health_age.saturating_add(1);
        if self.connected() || self.health_fresh() {
            match self.check_left {
                Some(0) => {
                    self.check_left = None;
                    self.self_check();
                }
                Some(n) => self.check_left = Some(n - 1),
                None => {}
            }
        }
        if let Some((joint, left)) = self.centering {
            self.centering = left.checked_sub(1).map(|l| (joint, l));
            if self.centering.is_none() {
                self.note = Some(format!("{} 号舵机的中位校准两秒没回音", wire::SERVO_IDS[joint]));
            }
        }
        let q_now: [f32; JOINTS] = self.last.as_ref()?.q;
        // 记录按 MCU 说的算：MCU 嫌太热放松了，就不算用力。
        let torqued = self.last.as_ref().is_some_and(|s| s.on);
        self.records.step(torqued, &q_now, DT);
        if self.on && !self.connected() {
            self.relax_now();
            self.note = Some("身体那头 0.15 秒没消息：舵机放松，等下一个命令".into());
        }
        if !self.connected() && self.imu_cal.take().is_some() {
            self.tell = Some(("身体那头没消息了，IMU 没校准成，原来的留着".into(), false));
        }
        if let Some(n) = self.rest {
            if !matches!(self.task, Task::Roll(_)) {
                self.task = Task::Sit;
                self.then = None;
                self.queue.clear();
                self.rest = n.checked_sub(1);
                if self.rest.is_none() {
                    self.relax_now();
                }
            }
        }
        if !self.on {
            self.doing = ("放松", [0.0; 3], [0.0; 4]);
            return Some(target(false, &q_now));
        }
        if self.arm {
            self.arm = false;
            self.want = q_now;
            self.doing = ("用力，停在现在的角度", [0.0; 3], [0.0; 4]);
            return Some(target(!self.dry, &q_now));
        }

        if self.walk_left > 0.0 {
            self.walk_left -= DT;
            if self.walk_left <= 1e-6 {
                self.twist = [0.0; 3];
                self.idle.wandering = false;
            }
        }
        match self.task {
            Task::Stand(t) if t - DT <= 1e-6 => {
                self.task = Task::Idle;
                if let Some(then) = self.then.take() {
                    self.apply(then);
                }
            }
            Task::Stand(t) => self.task = Task::Stand(t - DT),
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
        // 翻跟头时一定是歪的，不判摔倒。只转不用力时身体是软的，人拿在手里，也不判。
        // 被拿着时照样判，摔倒优先：误判成拿着、其实倒在地上时，不能一直停着不爬起来。
        let watch = !matches!(self.task, Task::Roll(_)) && !self.dry;
        let was = self.rec.phase();
        let soon = watch && was == Phase::Walk && self.fall_soon.update(self.imu.grav.unwrap_or([0.0, 0.0, -1.0]), self.imu.gyro);
        if soon {
            self.rec = Recovery { phase: Some(Phase::Limp), ..Recovery::default() };
        }
        if soon || (watch && self.rec.update(self.imu.tilt_deg(), len(&self.imu.gyro), self.imu.jolt)) {
            self.reset = true;
            if self.rec.phase() != Phase::Walk {
                self.task = Task::Idle;
                self.then = None;
                self.queue.clear();
            }
            match (was, self.rec.phase()) {
                (_, Phase::Rest) => self.note = Some(format!("第 {} 次没爬起来：放软歇 3 秒，再爬", self.rec.tries)),
                (_, Phase::Stuck) => {
                    self.sfx = Some(Sfx::Help);
                    self.note = Some(format!("爬了 {GETUP_TRIES} 次没起来：放软等着，扶我一下"));
                }
                (Phase::Stuck, _) => self.note = Some("有人动了我：再爬一次".into()),
                _ => {}
            }
            if was == Phase::Walk && self.rec.phase() != Phase::Walk {
                self.falls += 1;
                self.sfx = Some(Sfx::Ouch);
                self.note = Some(if soon {
                    format!("要摔了（第 {} 次）：先放软，落了地再爬起来", self.falls)
                } else {
                    format!("摔了（第 {} 次），爬起来", self.falls)
                });
            }
            let soft = matches!(was, Phase::Limp | Phase::Rest | Phase::Stuck);
            self.limp_from = (soft && self.rec.phase() == Phase::Hold).then_some(q_now);
        }
        if self.rec.soft() {
            self.want = q_now;
            self.doing = (if self.rec.phase() == Phase::Stuck { "等人扶" } else { "放软" }, [0.0; 3], [0.0; 4]);
            return Some(target(false, &q_now));
        }
        self.wait = (self.wait - DT).max(0.0);
        if self.rec.phase() == Phase::Walk && !self.moving() {
            if let Some(cmd) = self.queue.pop_front() {
                if let Err(e) = self.run(cmd) {
                    self.queue.clear();
                    self.tell = Some((format!("排着的动作没做：{e}"), false));
                }
            }
        }
        self.guard_edge();
        self.behave();
        self.sing_tick();
        if let Some(q) = self.pickup(&q_now) {
            self.want = q;
            self.doing = ("停在站姿", [0.0; 3], [0.0; 4]);
            return Some(target(true, &q));
        }
        let phase = self.rec.phase();
        const Z3: [f32; 3] = [0.0; 3];
        const Z4: [f32; 4] = [0.0; 4];
        self.imu.push_x = 0.0;
        let (which, twist, head, mouth) = match (phase, self.task) {
            (Phase::Walk, Task::Kick { left, .. }) => (if left { Which::KickLeft } else { Which::KickRight }, Z3, Z4, 0.0),
            (Phase::Walk, Task::Sit) => (Which::Sitstand, [1.0, 0.0, 0.0], self.looking(), 0.0),
            (Phase::Walk, Task::Stand(_)) => (Which::Sitstand, Z3, self.looking(), 0.0),
            (Phase::Walk, Task::Roll(_)) => (Which::Roulade, Z3, Z4, 0.0),
            (Phase::Walk, Task::Pick(phi)) => {
                // 叼东西的相位当成转向命令给：(cos, sin, 0)。前 40% 嘴张着。
                let a = std::f32::consts::TAU * phi;
                (Which::Pick, [a.cos(), a.sin(), 0.0], Z4, if phi < PICK_CLOSE_PHI { MOUTH_OPEN } else { 0.0 })
            }
            (Phase::Walk, Task::Idle) if self.roller => {
                // 轮滑策略的前进是蹬：正的是蹬、加速，0 是滑，负的是刹（XGO 训练的配置）。一直蹬就一直加速，量不到速度：
                // 一次最多蹬 ROLLER_PUSH_S 秒，不蹬了刹一下，不然滑出去好远。摇杆一直推着就是蹬、刹、蹬、刹。
                let want = if self.twist[0] > 0.0 && self.push_s < ROLLER_PUSH_S && self.brake_left <= 0.0 {
                    self.pushed = true;
                    self.push_s += DT;
                    self.twist[0]
                } else {
                    if self.twist[0] > 0.0 && self.push_s >= ROLLER_PUSH_S {
                        self.twist = [0.0; 3];
                        self.walk_left = 0.0;
                    }
                    if std::mem::take(&mut self.pushed) {
                        self.brake_left = ROLLER_BRAKE_S;
                    }
                    if self.brake_left > 0.0 {
                        self.brake_left -= DT;
                        ROLLER_BRAKE
                    } else {
                        self.push_s = 0.0;
                        0.0
                    }
                };
                // XGO 的轮滑：命令每次只走四分之一（0.75 × 上次 + 0.25 × 要的），轮子不猛地一冲。
                self.glide[0] = 0.75 * self.glide[0] + 0.25 * want;
                // 航向：只在蹬着、或者要转的时候管。刹着、滑着、停着，没要转时，要朝的就是现在朝的：
                // 被人拿起来转过、刚换脚都不往回转；刹车直着刹（刹的时候还给航向差，桌上五次掉下去两次，不给五次都没掉）。
                // 要朝的最多领先 ROLLER_AIM：差过半圈会往反方向转。
                self.yaw = wrap(self.yaw + self.imu.gyro[2] * DT);
                if want <= 0.0 && self.twist[2] == 0.0 {
                    self.aim = self.yaw;
                }
                let ahead = wrap(self.aim + self.twist[2] * DT - self.yaw).clamp(-ROLLER_AIM, ROLLER_AIM);
                self.aim = wrap(self.yaw + ahead);
                self.glide[2] = ahead;
                // XGO 11-05：滑的时候头的命令都给 0。
                (Which::Roller, self.glide, Z4, 0.0)
            }
            (Phase::Walk, Task::Idle) => (Which::Walk, self.steer(), self.looking(), 0.0),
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
            // 放软落的地：舵机刚用力，从落地的样子用 1 秒挪到站姿，不猛地一拧。
            if let Some(from) = self.limp_from {
                let k = (self.rec.ticks + 1) as f32 / 50.0;
                for i in 0..OUT {
                    q[i] = from[i] + k.min(1.0) * (home[i] - from[i]);
                }
            }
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
            let (leg, neck) = which.alphas(&self.tune);
            for i in 0..OUT {
                // 第 5–8 个是脖子和头。
                let a = if (5..9).contains(&i) { neck } else { leg };
                self.filt[i] = a * self.filt[i] + (1.0 - a) * raw[i];
                q[i] = home[i] + self.tune.action_scale * which.scale() * self.filt[i];
            }
            if let Task::Pick(phi) = self.task {
                let phi = phi + DT / PICK_S;
                self.task = if phi >= 1.0 { Task::Idle } else { Task::Pick(phi) };
            }
        }
        q[MOUTH] = if mouth == 0.0 && phase == Phase::Walk { self.sing_mouth() } else { mouth };
        self.want = q;
        self.doing = if phase == Phase::Hold { ("保持站姿", Z3, Z4) } else { (NAMES[which as usize], twist, head) };
        Some(target(!self.dry, &q))
    }

    /// 唱一首歌，第 `part` 声部。`at` 是一起开始的那一秒（Unix），None 是现在。在唱的换成这首。
    /// 钟只给到秒：等到「秒变成 at」的那个周期才算到点，差不过一个周期（20 毫秒）。几只鸭子才对得齐。
    pub fn sing(&mut self, song: &'static Song, part: u8, at: Option<i64>) {
        let wait = song.lead_in(part);
        self.singing = Some(Singing { song, at, wait, t: 0.0, mouth: song.mouth() });
        // 现在就唱、不用等进：这一下就放。以前要等 sing_tick，可它只在到点、等完时放（11-06 没给 at 的从来不唱）。
        self.sing_now = (at.is_none() && wait <= 0.0).then_some(song);
        let when = at.map(|a| format!("{} 秒后", a - self.unix)).unwrap_or_else(|| "现在".into());
        self.note = Some(format!("{when}唱《{}》第 {part} 声部，再晚 {wait} 秒进", song.name));
    }

    /// 不唱了：在等进的直接收起来，已经唱出去的叫系统停掉。回有没有在唱。
    pub fn hush(&mut self) -> bool {
        let Some(s) = self.singing.take() else { return false };
        self.sing_now = None;
        self.hush_now = s.at.is_none() && s.wait <= 0.0;
        self.note = Some(format!("《{}》不唱了", s.song.name));
        true
    }

    /// 唱歌的一个周期：到点叫 lib.rs 放声音，唱完了收起来。
    fn sing_tick(&mut self) {
        let Some(s) = &mut self.singing else { return };
        if let Some(at) = s.at {
            if self.unix < at {
                return;
            }
            s.at = None;
            if s.wait <= 0.0 {
                self.sing_now = Some(s.song);
                return;
            }
        }
        if s.wait > 0.0 {
            s.wait -= DT;
            if s.wait <= 0.0 {
                self.sing_now = Some(s.song);
            }
            return;
        }
        s.t += DT;
        if s.t > s.song.secs() {
            self.note = Some(format!("《{}》唱完了", s.song.name));
            self.singing = None;
        }
    }

    /// 唱的时候嘴张多大：在一个音里张开，音和音之间合上。
    fn sing_mouth(&self) -> f32 {
        match &self.singing {
            Some(s) if s.at.is_none() && s.wait <= 0.0 && s.mouth.iter().any(|(a, b)| (*a..*b).contains(&s.t)) => MOUTH_OPEN * 0.7,
            _ => 0.0,
        }
    }

    /// MCU 来了一帧测距。
    pub fn range(&mut self, r: Range) {
        let side = r.side;
        if self.ranges[side as usize].last.is_none() {
            // 两个测距常在同一个周期里来：接着上一句记，不盖掉。
            let new = format!("{}的测距来了：{:?}", side.name(), r.ground());
            self.note = Some(match self.note.take() {
                Some(n) => format!("{n}；{new}"),
                None => new,
            });
        }
        // 只在站稳、走着时看：坐下、翻、踢、歪着的时候，测距打到的不是脚边的地。
        let looking = self.rec.phase() == Phase::Walk && self.task == Task::Idle && self.held.is_none() && self.imu.tilt_deg() < RANGE_TILT_DEG;
        let (edge_mm, near_mm) = match side {
            // 轮滑的站姿身子仰一点，平地上量到 230 毫米左右，滑的时候还晃：没地的线放远一些。
            Side::Front => (self.tune.front_edge_mm + if self.roller { ROLLER_EDGE_MM } else { 0.0 }, self.tune.front_near_mm),
            Side::Back => (self.tune.back_edge_mm, 0.0),
        };
        let (no_floor, near) = match r.ground() {
            Ground::At(mm) => (mm as f32 > edge_mm, (mm as f32) < near_mm),
            Ground::Nothing => (true, false),
            Ground::Broken => (false, false),
        };
        let g = &mut self.ranges[side as usize];
        g.last = Some((r, 0));
        g.edge = if looking && no_floor { g.edge.saturating_add(1) } else { 0 };
        g.near = if looking && near { g.near.saturating_add(1) } else { 0 };
        if side != Side::Back {
            return;
        }
        if let Some((skip, got)) = &mut self.cal {
            if *skip > 0 {
                *skip -= 1;
            } else if r.ground() != Ground::Broken && r.status == 0 {
                got.push((r.mm as f32, r.mcps()));
            }
            if got.len() >= CAL_TAKE {
                let n = got.len() as f32;
                let mm = got.iter().map(|g| g.0).sum::<f32>() / n;
                let mcps = got.iter().map(|g| g.1).sum::<f32>() / n;
                self.cal = None;
                self.calibrated(mm, mcps);
            }
        }
    }

    /// 校准串扰的结果。ST 的做法：卡片在 100 毫米，串扰 = 回光 ×（1 − 量到的 / 100）。
    fn calibrated(&mut self, mm: f32, mcps: f32) {
        if !CAL_MM.contains(&mm) {
            self.tell = Some((format!("量到 {mm:.0} 毫米：卡片要在后面的测距前 10 厘米左右，再来一次"), false));
            return;
        }
        let x = (mcps * (1.0 - mm / 100.0)).max(0.0);
        let x = (x * 100.0).round() / 100.0;
        let mut t = self.tune;
        if let Err(e) = t.set("range_xtalk", x) {
            self.tell = Some((format!("算出来 {x}，没改成：{e}"), false));
            return;
        }
        self.tune = t;
        self.tune_dirty = true;
        self.tell = Some((format!("后面的测距校准好了：量到 {mm:.0} 毫米，串扰补偿 {x}"), false));
    }

    /// 校准后面测距（VL6180X）的串扰：人拿一张黑色、不反光的卡片挡在它前面 10 厘米。约两秒，结果用 tell 说。
    pub fn calibrate_range(&mut self) -> Result<(), String> {
        if self.ranges[Side::Back as usize].last.is_none() {
            return Err("没有后面的测距：IMU 那条线上接 VL6180X".into());
        }
        if self.cal.is_some() {
            return Err("正在校准测距".into());
        }
        self.cal = Some((CAL_SKIP, vec![]));
        Ok(())
    }

    /// 校准 IMU（照 XGO 11-05）：舵机放松着，人把鸭子扶正（和站着时一样朝上），不动 1.5 秒。结果用 tell 说，存进调参。
    pub fn calibrate_imu(&mut self) -> Result<(), String> {
        if !self.connected() {
            return Err("身体没连上".into());
        }
        if self.on && !self.dry {
            return Err("舵机在用力：先说「放松」，再把鸭子扶正，别动".into());
        }
        if self.imu_cal.is_some() {
            return Err("正在校准 IMU".into());
        }
        let acc = self.last.as_ref().map(|s| s.acc).ok_or("还没收到 IMU 的读数")?;
        standing(&acc)?;
        self.imu_cal = Some(vec![]);
        Ok(())
    }

    /// 清掉 IMU 校准：六个数改回 0，不再补。
    pub fn reset_imu(&mut self) -> Result<(), String> {
        if self.imu_cal.is_some() {
            return Err("正在校准 IMU，等它做完".into());
        }
        for k in ["imu_acc_x", "imu_acc_y", "imu_acc_z", "imu_gyro_x", "imu_gyro_y", "imu_gyro_z"] {
            self.tune.reset(k)?;
        }
        self.tune_dirty = true;
        Ok(())
    }

    /// 校准 IMU 时收一个原始读数；够 1.5 秒就算。舵机用力了就停。
    fn imu_sample(&mut self, s: &Sensor) {
        let Some(rows) = &mut self.imu_cal else { return };
        if self.on && !self.dry {
            self.imu_cal = None;
            self.tell = Some(("舵机用力了，IMU 没校准成，原来的留着".into(), false));
            return;
        }
        if rows.last().is_some_and(|r| r.0 == s.t_us) {
            return;
        }
        rows.push((s.t_us, s.acc, s.gyro));
        if (s.t_us.wrapping_sub(rows[0].0) as f32) * 1e-6 < IMU_CAL_S {
            return;
        }
        let rows = self.imu_cal.take().unwrap_or_default();
        let fix = imu_fix(&rows).and_then(|(acc, gyro)| {
            let mut t = self.tune;
            for (k, v) in ["imu_acc_x", "imu_acc_y", "imu_acc_z"].iter().zip(acc).chain(["imu_gyro_x", "imu_gyro_y", "imu_gyro_z"].iter().zip(gyro)) {
                t.set(k, (v * 1000.0).round() / 1000.0)?;
            }
            Ok((t, acc, gyro))
        });
        self.tell = Some(match fix {
            Ok((t, acc, gyro)) => {
                self.tune = t;
                self.tune_dirty = true;
                self.imu = Imu::default();
                (
                    format!(
                        "IMU 校准好了：加速度补 {:.2}、{:.2}、{:.2} 米/秒²，角速度零点 {:.2}、{:.2}、{:.2} °/秒",
                        acc[0], acc[1], acc[2], gyro[0], gyro[1], gyro[2]
                    ),
                    false,
                )
            }
            Err(e) => (format!("IMU 没校准成：{e}。原来的留着"), false),
        });
    }

    /// 要发给 MCU 的后面测距的串扰补偿：刚有测距、改过、校准时（先改成 0）。
    pub fn take_xtalk(&mut self) -> Option<Vec<u8>> {
        self.ranges[Side::Back as usize].last.as_ref()?;
        let want = if self.cal.is_some() { 0.0 } else { self.tune.range_xtalk };
        // 芯片开机就是 0：刚连上、要的是 0，不用发。
        let was = self.xtalk_sent.replace(want).unwrap_or(0.0);
        (was != want).then(|| wire::xtalk(want))
    }

    /// 这边没地了：有这个测距、连着几次看到。
    fn no_floor(&self, side: Side) -> bool {
        let g = &self.ranges[side as usize];
        g.last.is_some() && g.edge >= EDGE_TIMES
    }

    /// 前面不能去：没地了，或者有东西挡着。
    fn blocked_ahead(&self) -> Option<&'static str> {
        let g = &self.ranges[Side::Front as usize];
        if self.no_floor(Side::Front) {
            Some("前面没地了")
        } else if g.last.is_some() && g.near >= EDGE_TIMES {
            Some("前面有东西")
        } else {
            None
        }
    }

    /// 走着、要去的那边不能去了：停下。闲逛的掉头转回去。横着挪没有测距管。
    fn guard_edge(&mut self) {
        if self.walk_left <= 0.0 {
            return;
        }
        let why = if self.twist[0] > 0.0 {
            self.blocked_ahead()
        } else if self.twist[0] < 0.0 && self.no_floor(Side::Back) {
            Some("后面没地了")
        } else {
            None
        };
        let Some(why) = why else { return };
        if self.idle.wandering && self.twist[0] > 0.0 {
            // 原地转半圈，左右随便：转的时候前面的测距扫过去，转过来前面能去就接着闲逛。
            let turn = if self.twist[2] >= 0.0 { 0.6 } else { -0.6 };
            self.twist = [0.0, 0.0, turn];
            self.walk_left = std::f32::consts::PI / 0.6;
            self.note = Some(format!("闲逛时{why}：掉头"));
            return;
        }
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.queue.clear();
        self.note = Some(format!("{why}：停下"));
        self.tell = Some((format!("{why}，停下"), false));
    }

    /// 往前去的动作之前：前面不能去就不做。
    fn ahead(&self, what: &str) -> Result<(), String> {
        match self.blocked_ahead() {
            Some(why) => Err(format!("{why}，不{what}")),
            None => Ok(()),
        }
    }

    /// 行为层的一个周期：没人管就让它出主意，照着做。
    fn behave(&mut self) {
        let still = self.on
            && !self.dry
            && self.connected()
            && self.rec.phase() == Phase::Walk
            && matches!(self.task, Task::Idle | Task::Sit)
            && self.then.is_none()
            && self.queue.is_empty()
            && self.wait <= 0.0
            && self.drive == 0
            && self.held.is_none()
            && self.rest.is_none()
            && self.centering.is_none()
            && self.tooling.is_none()
            && (self.walk_left <= 0.0 || self.idle.wandering);
        // 轮滑不闲逛：滑得快，自己滑走没人看着。
        let standing = self.task == Task::Idle && !self.low && !self.hot && !self.empty && !self.roller;
        let was = self.idle.wandering;
        match self.idle.tick(still, standing, &self.tune) {
            Want::Nothing => {}
            // 坐下打盹不算「刚坐下」（不设 wait）：设了就不算没人管，又醒了。
            // 轮滑的脚坐不下：站着打盹，头垂下来。
            Want::Sit if self.roller => self.note = Some("没人管，站着打盹".into()),
            Want::Sit => {
                self.twist = [0.0; 3];
                self.walk_left = 0.0;
                self.task = Task::Sit;
                self.note = Some("没人管，坐下打盹".into());
            }
            Want::Walk(twist, secs) => {
                self.twist = twist;
                self.walk_left = secs;
            }
        }
        if was && !self.idle.wandering && self.walk_left > 0.0 {
            self.twist = [0.0; 3];
            self.walk_left = 0.0;
        }
    }

    /// 走路给策略的命令：人要的，没要转时加上保持航向的转向（HOLD_KP）。
    /// 也定走路时前后加速度补多少（IMU 校准过才补，tune.walk_acc_x）。
    fn steer(&mut self) -> [f32; 3] {
        // XGO 的加速度是重力的方向，我们的是比力，正负相反：它往前推加 1.5，我们减 1.5。
        let k = self.tune.walk_acc_x;
        let t = self.twist;
        self.imu.push_x = if !self.tune.imu_fixed() {
            0.0
        } else if t[0] > 0.0 {
            -k
        } else if t[0] < 0.0 || t[2] != 0.0 {
            k
        } else {
            0.0
        };
        if self.steer_n.wrapping_add(1) != self.tick_n {
            self.walk_yaw = None;
            self.walk_aim = None;
        }
        self.steer_n = self.tick_n;
        let g = self.imu.grav.unwrap_or([0.0, 0.0, -1.0]);
        let w = self.imu.gyro;
        let d = g[1] * g[1] + g[2] * g[2];
        self.walk_yaw = match self.walk_yaw {
            None => (-g[2] >= HOLD_LEVEL_DEG.to_radians().cos()).then_some(0.0),
            // 躯干上的角速度换成绕竖直轴转的快慢（欧拉角的航向变化率），整圈也照样累加。
            Some(y) if d >= 0.01 => Some(y - (w[1] * g[1] + w[2] * g[2]) / d * DT),
            Some(_) => None,
        };
        let Some(yaw) = self.walk_yaw else {
            self.walk_aim = None;
            return t;
        };
        if t[2] != 0.0 || (t[0] == 0.0 && t[1] == 0.0) {
            self.walk_aim = None;
            return t;
        }
        let e = *self.walk_aim.get_or_insert(yaw) - yaw;
        let turn = if e.abs() > HOLD_DEAD_DEG.to_radians() { (HOLD_KP * e).clamp(-HOLD_MAX, HOLD_MAX) } else { 0.0 };
        [t[0], t[1], turn]
    }

    /// 给策略的头：人要的和行为层的混起来。
    fn looking(&self) -> [f32; 4] {
        let [yaw, pitch] = self.idle.head([self.head[2], -self.head[1]]);
        [0.0, -pitch, yaw, 0.0]
    }

    /// 有人管了：行为层从头数；它自己在走的那段停下，不让人的命令排在后面。
    fn wake(&mut self) {
        if self.idle.wandering {
            self.twist = [0.0; 3];
            self.walk_left = 0.0;
        }
        self.idle.wake();
    }

    /// 被人拿起来了吗：拿起来了，腿挪到站姿停着，返回这个周期的目标；放回地上，交还策略。
    /// 只在走路、站着时看；摔了归爬起来管。None 是策略照常算。
    fn pickup(&mut self, q_now: &[f32; JOINTS]) -> Option<[f32; JOINTS]> {
        if self.rec.phase() != Phase::Walk || self.task != Task::Idle || self.dry {
            self.held = None;
            self.swing.clear();
            self.quiet = QUIET_TICKS;
            return None;
        }
        let home = self.nets[if self.roller { Which::Roller } else { Which::Walk } as usize].home();
        let Some(h) = self.held.as_mut() else {
            // 歪着的时候腿也差得多：躺着重新用力，策略把身体翻起来那一下就是。身体站直满 0.5 秒再数。
            // 正在往下倒的不重新等：手提起来时身体也晃，角速度会过线，重新等就判晚了。
            if self.imu.tilt_deg() > UPRIGHT_DEG {
                self.swing.clear();
                self.quiet = QUIET_TICKS;
                return None;
            }
            self.quiet = self.quiet.saturating_sub(1);
            let e = LEGS.iter().map(|&i| (self.want[i] - q_now[i]).abs()).sum::<f32>() / LEGS.len() as f32;
            self.swing.push_back(e);
            if self.swing.len() > LIFT_TICKS {
                self.swing.pop_front();
            }
            // 算出 NaN 时不算拿起来。
            let mean = self.swing.iter().sum::<f32>() / LIFT_TICKS as f32;
            if self.quiet > 0 || self.swing.len() < LIFT_TICKS || mean.is_nan() || mean < self.tune.lift_rad {
                return None;
            }
            if tip_rate(self.imu.grav.unwrap_or([0.0, 0.0, -1.0]), self.imu.gyro) > TIP_RATE {
                return None;
            }
            self.held = Some(Held { from: self.want, ticks: 0, load: Default::default() });
            self.swing.clear();
            self.twist = [0.0; 3];
            self.walk_left = 0.0;
            self.queue.clear();
            self.note = Some("被拿起来了：腿停下，放回地上站着".into());
            self.sfx = Some(Sfx::Wheee);
            return self.pickup(q_now);
        };
        h.ticks += 1;
        let k = (h.ticks as f32 / PAUSE_TICKS as f32).min(1.0);
        let mut q = [0.0f32; JOINTS];
        for i in 0..OUT {
            q[i] = h.from[i] + k * (home[i] - h.from[i]);
        }
        if h.ticks > PAUSE_TICKS {
            // 左膝撑着时实际比目标大（target - q 是负的），右膝反过来。
            h.load.push_back(((q_now[3] - self.want[3]) + (self.want[12] - q_now[12])) / 2.0);
            if h.load.len() > DOWN_TICKS {
                h.load.pop_front();
            }
            let down = h.load.len() == DOWN_TICKS && h.load.iter().all(|&l| l > self.tune.down_rad);
            if down && self.imu.tilt_deg() < UPRIGHT_DEG {
                self.held = None;
                self.reset = true;
                self.quiet = QUIET_TICKS;
                self.note = Some("放回地上了".into());
                self.sfx = Some(Sfx::Settle);
                return None;
            }
        }
        Some(q)
    }

    /// 只转不用力（`on`），或者回到用力。回到用力的第一个周期，目标是现在的角度。
    /// 只转不用力时不判摔倒（身体是软的）：进去时从照命令做开始，回到用力后照常判。
    pub fn dry(&mut self, on: bool) {
        self.wake();
        if on {
            self.rec = Recovery::default();
        }
        if self.dry && !on {
            self.arm = true;
            self.reset = true;
        }
        self.dry = on;
    }

    fn relax_now(&mut self) {
        self.idle.wake();
        self.on = false;
        self.task = Task::Idle;
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.rec = Recovery::default();
        self.fall_soon = FallSoon::default();
        self.reset = true;
        self.rest = None;
        self.then = None;
        self.queue.clear();
        self.held = None;
        // 放松时会软下去：再用力时腿也差得多，重新开始数。
        self.swing.clear();
        self.quiet = QUIET_TICKS;
    }

    /// 动作命令之前：身体要连着；放松着就先用力。
    fn ready(&mut self) -> Result<(), String> {
        if !self.connected() {
            return Err(if self.health_fresh() { "MCU 读不到 IMU，不能动" } else { "身体没连上" }.into());
        }
        let lost = self.lost_now();
        if !lost.is_empty() {
            return Err(format!("{lost} 号舵机没回话，先不动：查一下线"));
        }
        if self.centering.is_some() {
            return Err("正在校准舵机，等一下".into());
        }
        if self.tooling.is_some_and(|(t, _)| !matches!(t, Tool::Gain { save: false, .. })) {
            return Err("正在弄舵机，等一下".into());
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
        if self.held.is_some() {
            return Err("被拿着，放回地上再动".into());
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

    /// 正在做的动作还要几秒做完（排着的不算）。
    pub fn busy_secs(&self) -> f32 {
        let task = match self.task {
            Task::Stand(t) | Task::Roll(t) => t,
            Task::Kick { left_s, .. } => left_s,
            Task::Pick(phi) => (1.0 - phi) * PICK_S,
            _ => 0.0,
        };
        let then = match self.then {
            Some(Then::Walk(_, secs)) => secs,
            Some(Then::Do(Task::Roll(_))) => ROLL_S,
            Some(Then::Do(Task::Kick { .. })) => KICK_S,
            Some(Then::Do(Task::Pick(_))) => PICK_S,
            _ => 0.0,
        };
        task + then + self.walk_left.max(0.0) + self.wait
    }

    pub fn sitting(&self) -> bool {
        matches!(self.task, Task::Sit | Task::Stand(_))
    }

    /// 还在动：走着、站起来、刚坐下、刚转头、踢、翻、叼。排着的动作等它。
    fn moving(&self) -> bool {
        self.walk_left > 0.0 || self.wait > 0.0 || self.then.is_some() || !matches!(self.task, Task::Idle | Task::Sit)
    }

    /// 人推了摇杆：现在就做，这次驾驶期间模型的动作都不做。做不了（在踢、在爬起来）也算人在开。
    pub fn drive(&mut self, cmd: Cmd) -> Result<bool, String> {
        self.drive = DRIVE_TICKS;
        self.now(cmd)
    }

    /// 人松开摇杆：只停摇杆开的那段走。头、排着的动作不动。
    pub fn release(&mut self) {
        self.wake();
        self.drive = 0;
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        if matches!(self.then, Some(Then::Walk(..))) {
            self.then = None;
        }
    }

    /// 模型（能力）要动之前问一下：人正用摇杆开着就不做。
    pub fn not_driving(&self) -> Result<(), String> {
        if self.drive > 0 {
            return Err("人正在用摇杆开，松手以后再做".into());
        }
        Ok(())
    }

    /// 现在就做：排着的都不要了。返回先站起来没有。
    pub fn now(&mut self, cmd: Cmd) -> Result<bool, String> {
        self.wake();
        self.queue.clear();
        self.run(cmd)
    }

    /// 等前面的动作做完再做。前面没在动就现在做：返回 Some(先站起来没有)；排上了返回 None。
    pub fn later(&mut self, cmd: Cmd) -> Result<Option<bool>, String> {
        self.wake();
        if !self.moving() && self.queue.is_empty() {
            return self.run(cmd).map(Some);
        }
        if self.queue.len() >= QUEUE_MAX {
            return Err(format!("最多排 {QUEUE_MAX} 个动作"));
        }
        self.queue.push_back(cmd);
        Ok(None)
    }

    fn run(&mut self, cmd: Cmd) -> Result<bool, String> {
        match cmd {
            Cmd::Walk(vx, vy, turn, secs) => self.walk(vx, vy, turn, secs),
            Cmd::Sit => self.sit().map(|_| false),
            Cmd::Stand => self.stand().map(|_| false),
            Cmd::Kick(left) => self.kick(left),
            Cmd::Roll => self.roll(),
            Cmd::Pick => self.pick(),
            Cmd::Look(yaw, pitch) => {
                self.look(yaw, pitch)?;
                self.wait = self.wait.max(LOOK_S);
                Ok(false)
            }
        }
    }

    /// 在做一件不能打断的事：踢、翻、叼。
    fn busy(&self) -> Result<(), String> {
        match self.task {
            Task::Kick { .. } => Err("正在踢，等一下".into()),
            Task::Roll(_) => Err("正在翻，等一下".into()),
            Task::Pick(_) => Err("正在叼，等一下".into()),
            _ => Ok(()),
        }
    }

    /// 开始一个动作。坐着的先站起来，站好了再做：返回 true。
    fn begin(&mut self, then: Then) -> Result<bool, String> {
        self.busy()?;
        match self.task {
            Task::Sit => self.task = Task::Stand(STAND_S),
            Task::Stand(_) => {}
            _ => {
                self.apply(then);
                return Ok(false);
            }
        }
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.then = Some(then);
        Ok(true)
    }

    fn apply(&mut self, then: Then) {
        match then {
            Then::Walk(twist, secs) => {
                self.twist = twist;
                self.walk_left = secs;
            }
            Then::Do(task) => {
                self.twist = [0.0; 3];
                self.walk_left = 0.0;
                self.task = task;
            }
        }
    }

    /// 走 `secs` 秒。前进 -0.2–0.2 米/秒，横移 ±0.3 米/秒（正是往左），转向 ±1 弧度/秒（正是往左）。
    /// 坐着的先站起来：返回 true。
    /// 轮滑模式：前进是蹬多大劲，最多 [`ROLLER_PUSH`]；`secs` 秒以后刹住。边滑边转，转向和走路一样。
    /// 不退、不横着挪；不蹬只转也不行（仿真里站着只转得动三分之一）。
    pub fn walk(&mut self, vx: f32, vy: f32, turn: f32, secs: f32) -> Result<bool, String> {
        self.ready()?;
        if self.roller {
            if vx <= 0.0 || vy != 0.0 {
                return Err("轮滑只会往前滑、边滑边转：不退、不横着挪、不原地转".into());
            }
            self.ahead("往前滑")?;
            return self.begin(Then::Walk([vx.min(ROLLER_PUSH), 0.0, turn.clamp(-1.0, 1.0)], secs.clamp(0.0, 30.0)));
        }
        if vx > 0.0 {
            self.ahead("往前走")?;
        }
        if vx < 0.0 && self.no_floor(Side::Back) {
            return Err("后面没地了，不往后退".into());
        }
        self.begin(Then::Walk([vx.clamp(-0.2, 0.2), vy.clamp(-0.3, 0.3), turn.clamp(-1.0, 1.0)], secs.clamp(0.0, 30.0)))
    }

    /// 头的姿势：左右 ±1（正是往左）、上下 ±1（正是抬头）。走着、坐着都能转。
    pub fn look(&mut self, yaw: f32, pitch: f32) -> Result<(), String> {
        self.ready()?;
        self.busy()?;
        self.head = [0.0, -pitch.clamp(-1.0, 1.0), yaw.clamp(-1.0, 1.0), 0.0];
        Ok(())
    }

    /// 轮滑模式不做的动作：XGO 的轮滑策略只会滑，别的策略是照走路的脚训的。
    fn on_feet(&self, what: &str) -> Result<(), String> {
        if self.roller {
            return Err(format!("轮滑的时候不{what}：先换回走路的脚，说「走路模式」"));
        }
        Ok(())
    }

    /// 换脚：`on` 是换上了带轮子的脚。只在站着、没在做事时换；换了先停下。
    pub fn skate(&mut self, on: bool) -> Result<(), String> {
        if self.roller == on {
            return Ok(());
        }
        if self.task != Task::Idle || self.rec.phase() != Phase::Walk {
            return Err("先站好再换".into());
        }
        self.stop();
        self.roller = on;
        self.glide = [0.0; 3];
        (self.yaw, self.aim) = (0.0, 0.0);
        (self.pushed, self.push_s, self.brake_left) = (false, 0.0, 0.0);
        self.sfx = Some(if on { Sfx::Hello } else { Sfx::Quack });
        self.note = Some(if on { "轮滑模式".into() } else { "走路模式".into() });
        Ok(())
    }

    /// 换一个策略（ADR 0028）：站好、没在做别的时才换，先停下。回换下来的那个。
    pub fn swap(&mut self, which: usize, net: Mlp) -> Result<Mlp, String> {
        if self.task != Task::Idle || self.rec.phase() != Phase::Walk {
            return Err("先站好、停下再换".into());
        }
        self.stop();
        Ok(std::mem::replace(&mut self.nets[which], net))
    }

    pub fn sit(&mut self) -> Result<(), String> {
        self.on_feet("坐")?;
        self.ready()?;
        self.busy()?;
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.then = None;
        if self.task != Task::Sit {
            self.wait = SIT_S;
        }
        self.task = Task::Sit;
        Ok(())
    }

    /// 坐着就站起来；站着什么都不做，回 false。
    pub fn stand(&mut self) -> Result<bool, String> {
        self.ready()?;
        match self.task {
            Task::Sit => self.task = Task::Stand(STAND_S),
            Task::Stand(_) => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// 翻跟头、踢球用的力最大：电量低不做。
    fn strong(&self) -> Result<(), String> {
        if self.low {
            return Err("电量低，翻跟头和踢球先不做".into());
        }
        Ok(())
    }

    pub fn kick(&mut self, left: bool) -> Result<bool, String> {
        self.on_feet("踢")?;
        self.strong()?;
        self.ready()?;
        self.begin(Then::Do(Task::Kick { left, left_s: KICK_S }))
    }

    pub fn roll(&mut self) -> Result<bool, String> {
        self.on_feet("翻")?;
        self.strong()?;
        self.ready()?;
        self.ahead("翻")?;
        self.begin(Then::Do(Task::Roll(ROLL_S)))
    }

    pub fn pick(&mut self) -> Result<bool, String> {
        self.on_feet("叼")?;
        self.ready()?;
        self.begin(Then::Do(Task::Pick(0.0)))
    }

    /// 停下：不走、头回正、踢和叼都停。坐着的还坐着。翻到一半不停：停在半空更容易摔。
    pub fn stop(&mut self) {
        self.idle.wake();
        self.twist = [0.0; 3];
        self.walk_left = 0.0;
        self.then = None;
        self.queue.clear();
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
        self.can_center()?;
        self.center = Some(joint);
        self.centering = Some((joint, CENTER_WAIT_TICKS));
        Ok(())
    }

    /// 现在能不能校准：身体连着、舵机放松着、没有别的在校准。
    pub fn can_center(&self) -> Result<(), String> {
        if !self.connected() {
            return Err("身体没连上".into());
        }
        if self.on && !self.dry {
            return Err("舵机在用力：先说「放松」，再把关节扳到中位".into());
        }
        if self.centering.is_some() {
            return Err("上一个还在校准，等一下".into());
        }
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

    /// 舵机工具做一件事。结果由 MCU 回（[`Control::tool_done`]）。
    pub fn tool(&mut self, t: Tool) -> Result<(), String> {
        self.can_tool(t)?;
        self.tool = Some(t);
        self.tooling = Some((t, TOOL_WAIT_TICKS));
        // 人在弄舵机：10 秒以内不自己查总线，免得撞上人的下一句。
        self.adopt = ADOPT_TICKS;
        Ok(())
    }

    /// 换舵机自己认，照 Microduck：放松着、体况里有舵机没回话，就隔一阵自己查总线。
    /// 正好少一个鸭子的号、多一个出厂的 1 号，就把它改成少的那个号（[`adoptable`]）。别的样子只告诉人，不改。
    fn look_for_new_servo(&mut self) {
        let lost = self.health.as_ref().is_some_and(|h| h.temp_c.contains(&0));
        if !lost {
            self.adopt = ADOPT_FIRST_TICKS;
            self.bus_said = None;
            return;
        }
        if self.can_tool(Tool::Scan).is_err() {
            return;
        }
        self.adopt = self.adopt.saturating_sub(1);
        if self.adopt == 0 {
            self.adopt = ADOPT_TICKS;
            self.auto_scan = true;
            self.tool = Some(Tool::Scan);
            self.tooling = Some((Tool::Scan, TOOL_WAIT_TICKS));
        }
    }

    /// 现在能不能做：身体连着、没有别的舵机的事在做。查总线、改号、设保护要舵机放松着。
    /// 改号要一分钟内查过总线：原来的号在、新号没人用。
    pub fn can_tool(&self, t: Tool) -> Result<(), String> {
        if !self.connected() {
            return Err("身体没连上".into());
        }
        if self.centering.is_some() || self.tooling.is_some() {
            return Err("上一件舵机的事还没做完，等一下".into());
        }
        if self.on && !self.dry && !matches!(t, Tool::Gain { save: false, .. }) {
            return Err("舵机在用力：先说「放松」".into());
        }
        match t {
            Tool::SetId { from, to } => {
                if !(1..=253).contains(&to) || from == to {
                    return Err("新号要在 1 到 253 之间，和原来的不一样".into());
                }
                let Some((found, age)) = &self.scanned else { return Err("先查一遍总线（说「查舵机」）".into()) };
                if *age > SCAN_FRESH_TICKS {
                    return Err("上次查总线是一分钟以前了，再查一遍".into());
                }
                if !found.iter().any(|f| f.id == from) {
                    return Err(format!("总线上没有 {from} 号"));
                }
                if found.iter().any(|f| f.id == to) {
                    return Err(format!("{to} 号已经有舵机了：两个同号的，回话会撞在一起"));
                }
            }
            Tool::Gain { kp, kd, .. } if kp == 0 || kp == 255 || kd == 255 => return Err("KP 要在 1 到 254 之间，KD 在 0 到 254 之间".into()),
            Tool::Protect { ma, .. } if ma > 0 && !(100..=3000).contains(&ma) => return Err("保护电流要在 0.1 到 3 安之间".into()),
            _ => {}
        }
        Ok(())
    }

    /// 这个周期要发的舵机工具帧。
    pub fn take_tool(&mut self) -> Option<Vec<u8>> {
        self.tool.take().map(|t| t.encode())
    }

    /// MCU 回了舵机工具的结果。
    pub fn tool_done(&mut self, d: Done) {
        if self.tooling.map(|(t, _)| t.op()) != Some(d.op()) {
            return;
        }
        self.tooling = None;
        let auto = std::mem::take(&mut self.auto_scan);
        let say = match d {
            Done::Scan(None) => "没查成：舵机在用力".to_string(),
            Done::Scan(Some(found)) if auto => {
                let say = bus_summary(&found);
                let new = adoptable(&found);
                let extra = found.iter().any(|f| !wire::SERVO_IDS.contains(&f.id));
                self.scanned = Some((found, 0));
                if self.bus_said.as_deref() == Some(&say) {
                    return;
                }
                self.bus_said = Some(say.clone());
                if let Some(to) = new {
                    // 刚查过，can_tool 不会拦。改号的结果照常走下面 SetId 那条。
                    let _ = self.tool(Tool::SetId { from: 1, to });
                    self.tell = Some((format!("{to} 号舵机换了新的，我把它从 1 号改成 {to} 号"), false));
                } else if extra {
                    // 少了两个以上，或者多出来的不是 1 号：猜不准是哪个，人来改。
                    self.tell = Some((format!("{say}。我不自己改号：说「把 N 号舵机改成 M 号」"), false));
                }
                format!("自己查了总线：{say}")
            }
            Done::Scan(Some(found)) => {
                let say = bus_summary(&found);
                self.scanned = Some((found, 0));
                self.tell = Some((say.clone(), false));
                say
            }
            Done::SetId { from, to, ok: true } => {
                if let Some((found, _)) = &mut self.scanned {
                    found.iter_mut().filter(|f| f.id == from).for_each(|f| f.id = to);
                }
                // 改成鸭子的号：这个关节换了新舵机。
                match wire::SERVO_IDS.iter().position(|&id| id == to) {
                    Some(j) => format!(
                        "{from} 号舵机改成了 {to} 号。{}。零点不对就放松着把这个关节扳到机械中位，说「校准 {to} 号舵机」",
                        self.records.swap(j, self.unix)
                    ),
                    None => format!("{from} 号舵机改成了 {to} 号"),
                }
            }
            Done::SetId { from, to, .. } => format!("{from} 号没改成 {to} 号：改完 {to} 号没回话"),
            Done::Gain { joint, kp, kd, save, ok } => {
                let id = wire::SERVO_IDS[joint];
                if ok {
                    self.gains[joint] = Some((kp, kd));
                    format!("{id} 号舵机的增益改成 KP {kp}、KD {kd}（{}）", if save { "存进舵机了，断电也在" } else { "这次开机有效" })
                } else {
                    format!("{id} 号舵机的增益没改成：它没回话，或者读回来的不对")
                }
            }
            Done::Protect { on, ok, missing } => {
                let what = if on { "开" } else { "关" };
                if ok {
                    format!("舵机保护{what}了，15 个都写进去了")
                } else {
                    let ids: Vec<String> = (0..JOINTS).filter(|j| missing & (1 << j) != 0).map(|j| wire::SERVO_IDS[j].to_string()).collect();
                    format!("舵机保护没全{what}：{} 号没回话", ids.join("、"))
                }
            }
        };
        self.note = Some(say);
    }

    /// 状态的一句话：日志里记这个。
    pub fn said(&self) -> String {
        if !self.connected() {
            return "身体没连上".into();
        }
        let doing = match (self.rec.phase(), self.task) {
            _ if self.held.is_some() => "被拿着",
            (Phase::Stuck, _) => "起不来了，等人扶",
            (Phase::Limp | Phase::Hold | Phase::Getup | Phase::Rest, _) => "正在爬起来",
            (_, Task::Sit) => "坐着",
            (_, Task::Stand(_)) => "正在站起来",
            (_, Task::Kick { .. }) => "正在踢",
            (_, Task::Roll(_)) => "正在翻",
            (_, Task::Pick(_)) => "正在叼",
            _ if !self.on => "放松着",
            _ if self.walk_left > 0.0 => "在走",
            _ => "站着",
        };
        let mut s = if self.dry { format!("只转不用力，{doing}") } else { doing.to_string() };
        if let Some(m) = self.idle.mood() {
            s += &format!("，在{m}");
        }
        if let Some(why) = self.blocked_ahead() {
            s += &format!("，{why}");
        }
        if self.no_floor(Side::Back) {
            s += "，后面没地了";
        }
        if let Some(b) = self.battery {
            s += &format!("，电池 {b:.1} 伏");
        }
        if let Some(h) = &self.health {
            s += &format!("，最热 {}°C", h.temp_c.iter().max().copied().unwrap_or(0));
        }
        s
    }

    /// 记一次要它做的：`what` 是说的什么，`refused` 是没做的原因。现况里看。
    pub fn ask(&mut self, what: String, refused: Option<String>) {
        self.asked = Some((what, refused, 0));
    }

    /// 没照要的做：为什么。照着做了回 None。
    fn why(&self) -> Option<String> {
        let why = if !self.connected() {
            "身体没连上"
        } else if self.dry {
            "只转不用力"
        } else if self.centering.is_some() {
            "在校准舵机"
        } else if !self.on {
            "放松着，下一个动作命令再用力"
        } else if self.rec.phase() == Phase::Limp {
            "要摔了，先放软"
        } else if self.rec.phase() == Phase::Stuck {
            "起不来了，等人扶一下"
        } else if self.rec.phase() != Phase::Walk {
            "摔了，在爬起来"
        } else if self.held.is_some() {
            "被拿着，放回地上再动"
        } else if self.empty {
            "电快没了，歇着"
        } else if self.hot {
            "舵机太热，歇着"
        } else if self.rest.is_some() {
            "先坐下，再放松"
        } else if self.then.is_some() {
            "先站起来，再做"
        } else {
            return None;
        };
        Some(why.into())
    }

    /// 现况：要了什么、在做什么、为什么不一样，每个关节要几度、实际几度，实际频率，身体和电。
    /// 给开发机上的人看（scripts/duck-watch.py），不给模型。角度是度。
    pub fn watch(&self) -> serde_json::Value {
        // 在 f64 里取整：f32 取整后转成 JSON 会多出一串尾数（2.2999999）。
        let r1 = |v: f32| (v as f64 * 10.0).round() / 10.0;
        let r2 = |v: f32| (v as f64 * 100.0).round() / 100.0;
        // 角速度计给到千分之一：到货量漂移（scripts/duck-arrival.py）要平均它，0.01 弧度/秒是 0.6°/秒，太粗。
        let r3 = |v: f32| (v as f64 * 1000.0).round() / 1000.0;
        let deg = |v: f32| r1(v.to_degrees());
        let now = self.last.as_ref().map(|s| s.q);
        let joints: Vec<_> = (0..JOINTS)
            .map(|i| {
                let n = now.map(|q| q[i]).unwrap_or(f32::NAN);
                serde_json::json!({ "servo": wire::SERVO_IDS[i], "want": deg(self.want[i]), "now": deg(n), "err": deg(self.want[i] - n) })
            })
            .collect();
        let (who, twist, head) = self.doing;
        serde_json::json!({
            "asked": self.asked.as_ref().map(|(what, refused, ticks)| serde_json::json!({
                "what": what, "refused": refused, "ago_s": r1(*ticks as f32 * DT),
            })),
            "idle": self.idle.mood(),
            "roller": self.roller,
            "range": {
                "front": self.ranges[0].last.map(|(r, _)| serde_json::json!({ "mm": r.mm, "status": r.status, "mcps": r2(r.mcps()) })),
                "back": self.ranges[1].last.map(|(r, _)| serde_json::json!({ "mm": r.mm, "status": r.status, "mcps": r2(r.mcps()) })),
                "ahead": self.blocked_ahead(),
                "behind": self.no_floor(Side::Back).then_some("后面没地了"),
                "calibrating": self.cal.is_some(),
            },
            "command": { "twist": self.twist.map(r2), "secs_left": r2(self.walk_left.max(0.0)), "head": self.head.map(r2), "task": format!("{:?}", self.task), "queued": self.queue.len() },
            "doing": { "who": who, "twist": twist.map(r2), "head": head.map(r2), "servos": self.on && !self.dry && !self.rec.soft() },
            "why": self.why(),
            "body": {
                "phase": format!("{:?}", self.rec.phase()), "tilt_deg": r1(self.imu.tilt_deg()),
                "gravity": self.imu.grav.map(|g| g.map(r2)), "gyro": self.imu.gyro.map(r3),
                "imu_fixed": self.tune.imu_fixed(), "imu_calibrating": self.imu_cal.is_some(),
                "held": self.held.is_some(), "falls": self.falls,
            },
            "joints": joints,
            "hz": { "loop": self.hz.0, "sensor": self.hz.1 },
            "battery_v": self.battery.map(r1),
            // 手机开车页看它提醒充电：电量低或快没了。
            "battery_low": self.low || self.empty,
            "hottest": self.health.as_ref().map(|h| {
                let (j, t) = h.temp_c.iter().copied().enumerate().max_by_key(|&(_, t)| t).unwrap_or((0, 0));
                serde_json::json!({ "servo": wire::SERVO_IDS[j], "temp_c": t })
            }),
            // 每个部件好不好（parts）：手机设置页的「部件」。
            "parts": self.parts().into_iter().map(|(name, ok, what)| serde_json::json!({ "name": name, "ok": ok, "what": what })).collect::<Vec<_>>(),
            // 每个舵机的明细：手机「部件」点舵机看。体况不是新的就没有。
            "servos": self.servos(),
            // 调参里改过的（和默认不一样的）。
            "tune": self.tune.changed(),
        })
    }

    pub fn status(&self) -> serde_json::Value {
        serde_json::json!({
            "connected": self.connected(),
            "servos": self.on,
            "phase": format!("{:?}", self.rec.phase()),
            "task": format!("{:?}", self.task),
            "walking": self.walk_left > 0.0,
            "idle": self.idle.mood(),
            "roller": self.roller,
            "front_mm": self.ranges[0].last.and_then(|(r, _)| match r.ground() { Ground::At(mm) => Some(mm), _ => None }),
            "back_mm": self.ranges[1].last.and_then(|(r, _)| match r.ground() { Ground::At(mm) => Some(mm), _ => None }),
            "ahead": self.blocked_ahead(),
            "behind": self.no_floor(Side::Back).then_some("后面没地了"),
            "tilt_deg": self.imu.tilt_deg().round(),
            "falls": self.falls,
            "centering": self.centering.map(|(j, _)| wire::SERVO_IDS[j]),
            // 最近一次查总线（说「查舵机」）：每个回了话的舵机。
            "bus": self.scanned.as_ref().map(|(found, _)| found.iter().map(|f| serde_json::json!({ "id": f.id, "model": f.model, "volts": f.volt_dv as f64 / 10.0, "temp_c": f.temp_c })).collect::<Vec<_>>()),
            "gains": (0..JOINTS).filter_map(|j| self.gains[j].map(|(kp, kd)| serde_json::json!({ "servo": wire::SERVO_IDS[j], "kp": kp, "kd": kd }))).collect::<Vec<_>>(),
            "battery_v": self.battery.map(|b| (b * 10.0).round() / 10.0),
            "battery_low": self.low || self.empty,
            "hottest": self.health.as_ref().map(|h| {
                let (j, t) = h.temp_c.iter().copied().enumerate().max_by_key(|&(_, t)| t).unwrap_or((0, 0));
                serde_json::json!({ "servo": wire::SERVO_IDS[j], "temp_c": t })
            }),
            "resting": self.hot || self.empty || self.rest.is_some(),
            "parts": self.parts().into_iter().map(|(name, ok, what)| serde_json::json!({ "name": name, "ok": ok, "what": what })).collect::<Vec<_>>(),
            "queued": self.queue.len(),
            "dry": self.dry,
            "held": self.held.is_some(),
            "driving": self.drive > 0,
            // 只转不用力时：每个舵机现在几度、回路要它几度。对方向用。
            "joints": self.dry.then(|| {
                let now = self.last.as_ref().map_or([0.0; JOINTS], |s| s.q);
                (0..JOINTS)
                    .map(|i| serde_json::json!({ "servo": wire::SERVO_IDS[i], "now_deg": now[i].to_degrees().round(), "want_deg": self.want[i].to_degrees().round() }))
                    .collect::<Vec<_>>()
            }),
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
            assert!(!r.update(80.0, 0.0, 0.0));
        }
        assert!(r.update(80.0, 0.0, 0.0), "第 8 个周期算摔了");
        assert_eq!(r.phase(), Phase::Hold);
        for _ in 0..49 {
            assert!(!r.update(80.0, 0.0, 0.0));
        }
        assert!(r.update(80.0, 0.0, 0.0));
        assert_eq!(r.phase(), Phase::Getup);
        for _ in 0..49 {
            r.update(10.0, 0.0, 0.0);
        }
        r.update(20.0, 0.0, 0.0); // 又歪了：重新数
        for _ in 0..49 {
            r.update(10.0, 0.0, 0.0);
        }
        assert_eq!(r.phase(), Phase::Getup);
        r.update(10.0, 0.0, 0.0);
        assert_eq!(r.phase(), Phase::Walk);
    }

    #[test]
    fn getup_gives_up_after_three_tries_and_waits_for_a_hand() {
        let mut r = Recovery { phase: Some(Phase::Getup), ..Recovery::default() };
        for n in 1..GETUP_TRIES {
            for _ in 0..GETUP_TRY_TICKS - 1 {
                assert!(!r.update(80.0, 0.0, 0.0));
            }
            assert!(r.update(80.0, 0.0, 0.0), "爬满 8 秒没站好");
            assert_eq!((r.phase(), r.tries), (Phase::Rest, n), "歇一下");
            assert!(r.soft());
            for _ in 0..GETUP_REST_TICKS {
                r.update(80.0, 0.0, 0.0);
            }
            assert_eq!(r.phase(), Phase::Hold, "歇完再爬");
            for _ in 0..50 {
                r.update(80.0, 0.0, 0.0);
            }
            assert_eq!(r.phase(), Phase::Getup);
        }
        for _ in 0..GETUP_TRY_TICKS {
            r.update(80.0, 0.0, 0.0);
        }
        assert_eq!(r.phase(), Phase::Stuck, "第三次也没站好：不爬了");
        // 刚放软，身体自己塌一下：不算有人动。
        for _ in 0..20 {
            r.update(80.0, 3.0, 0.0);
        }
        for _ in 0..500 {
            assert!(!r.update(80.0, 0.0, 0.0), "没人动就一直等");
        }
        r.update(60.0, 0.0, 12.0); // 有人推着它滑了一下：不转，加速度计晃了
        for _ in 0..49 {
            r.update(10.0, 0.0, 0.0);
        }
        assert_eq!(r.phase(), Phase::Stuck, "放下不动还不满 1 秒");
        r.update(10.0, 0.0, 0.0);
        assert_eq!((r.phase(), r.tries), (Phase::Hold, 0), "有人扶了：重新数，再爬");
        // 人还拿着、一直晃：不爬。
        let mut r = Recovery { phase: Some(Phase::Stuck), ticks: 50, ..Recovery::default() };
        for _ in 0..500 {
            assert!(!r.update(80.0, 3.0, 0.0));
        }
    }

    #[test]
    fn getup_that_stands_in_time_counts_from_zero_next_time() {
        let mut r = Recovery { phase: Some(Phase::Getup), tries: 2, ..Recovery::default() };
        for _ in 0..50 {
            r.update(5.0, 0.0, 0.0);
        }
        assert_eq!((r.phase(), r.tries), (Phase::Walk, 0));
    }

    /// 往前歪 `deg` 度、往前倒的角速度 `rate`（弧度/秒）。
    fn tipping(deg: f32, rate: f32) -> ([f32; 3], [f32; 3]) {
        let a = deg.to_radians();
        ([a.sin(), 0.0, -a.cos()], [0.0, rate, 0.0])
    }

    fn standing_up() -> FallSoon {
        let mut f = FallSoon::default();
        for _ in 0..FALL_ARM_TICKS {
            let (g, w) = tipping(0.0, 0.0);
            assert!(!f.update(g, w));
        }
        f
    }

    #[test]
    fn fall_soon_fires_once_when_tipping_past_the_point() {
        let (g, w) = tipping(34.0, 3.0);
        let mut f = standing_up();
        assert!(!f.update(g, w) && !f.update(g, w));
        assert!(f.update(g, w), "第 3 个周期放软");
        for _ in 0..20 {
            assert!(!f.update(g, w), "一次摔倒只放软一次");
        }
        let mut f = FallSoon::default();
        for _ in 0..10 {
            assert!(!f.update(g, w), "没站好过就不看");
        }
    }

    #[test]
    fn fall_soon_ignores_footfalls_leans_and_recovery() {
        let mut f = standing_up();
        for _ in 0..10 {
            let (g, w) = tipping(8.0, 3.0);
            assert!(!f.update(g, w), "站直时踩一脚，转得快也不算");
        }
        let mut f = standing_up();
        for _ in 0..50 {
            let (g, w) = tipping(50.0, -4.0);
            assert!(!f.update(g, w), "歪着但在往回站");
        }
        let mut f = standing_up();
        for _ in 0..50 {
            let (g, w) = tipping(34.0, 0.0);
            assert!(!f.update(g, w), "斜着不动不算");
        }
    }

    #[test]
    fn limp_relaxes_until_still_then_eases_to_home() {
        let mut w = vec![0.0f32; crate::mlp::LEN];
        w[OUT + IN..OUT + 2 * IN].fill(1.0);
        let blob: &'static [f32] = Box::leak(w.into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let mut seq = 0;
        let mut feed = |c: &mut Control, acc: [f32; 3], gyro: [f32; 3], q: f32| {
            seq += 1;
            c.feed(Sensor { acc, gyro, q: [q; JOINTS], ..standing(seq) });
            c.tick().unwrap()
        };
        for _ in 0..FALL_ARM_TICKS + 2 {
            feed(&mut c, [0.0, 0.0, 9.8], [0.0; 3], 0.0);
        }
        // 往前倒：躯干里的加速度计从朝上转到朝前。一直往前转，角速度 4 弧度/秒。
        let mut t = None;
        for i in 0..60 {
            let a = (i as f32 * 0.08).min(1.4);
            let f = feed(&mut c, [-9.8 * a.sin(), 0.0, 9.8 * a.cos()], [0.0, 4.0, 0.0], 0.0);
            if c.rec.phase() == Phase::Limp {
                t = Some(i);
                assert_eq!(f[1], 0, "放软：舵机放松");
                break;
            }
        }
        assert!(t.is_some(), "看出要摔了");
        assert!(c.note.take().unwrap().contains("先放软"));
        assert_eq!(c.falls, 1);
        // 落了地，身体还在晃：一直放松。
        for _ in 0..20 {
            assert_eq!(feed(&mut c, [-9.8, 0.0, 0.0], [0.0, 2.0, 0.0], 0.4)[1], 0);
        }
        assert_eq!(c.rec.phase(), Phase::Limp);
        // 不转了 0.2 秒：用力，从落地的样子挪到站姿。角速度计平滑过，要几个周期才降下来。
        let mut n = 0;
        while c.rec.phase() == Phase::Limp && n < LIMP_STILL_TICKS + 5 {
            feed(&mut c, [-9.8, 0.0, 0.0], [0.0; 3], 0.4);
            n += 1;
        }
        assert_eq!(c.rec.phase(), Phase::Hold, "不转了 {n} 个周期");
        assert!(n >= LIMP_STILL_TICKS, "不转了满 0.2 秒才用力：{n}");
        let f = feed(&mut c, [-9.8, 0.0, 0.0], [0.0; 3], 0.4);
        assert_eq!(f[1], 1, "用力了");
        let first = f32::from_le_bytes(f[2..6].try_into().unwrap());
        assert!(first > 0.35 && first < 0.4, "第一个周期从落地的角度起：{first}");
        assert_eq!(c.falls, 1, "放软到保持站姿算一次");
    }

    #[test]
    fn imu_follows_gravity_and_resets_after_gap() {
        let mut imu = Imu::default();
        let mut s = standing(1);
        imu.update(&s, &Tune::default());
        assert!(imu.tilt_deg() < 0.1);
        // 侧躺：加速度计指向 y。没有角速度，靠加速度计慢慢拉过去（时间常数 0.3 秒）。
        for i in 2..200 {
            s = Sensor { seq: i, t_us: i * 8000, acc: [0.0, 9.8, 0.0], ..s };
            imu.update(&s, &Tune::default());
        }
        assert!((imu.tilt_deg() - 90.0).abs() < 1.0, "{}", imu.tilt_deg());
        // 断了 0.5 秒：直接用加速度计。
        s = Sensor { t_us: s.t_us + 500_000, acc: [0.0, 0.0, 9.8], ..s };
        imu.update(&s, &Tune::default());
        assert!(imu.tilt_deg() < 0.1);
    }

    #[test]
    fn link_loss_relaxes_until_next_command() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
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
    fn dry_computes_but_never_powers() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.dry(true);
        c.feed(standing(1));
        c.walk(0.1, 0.0, 0.0, 1.0).unwrap();
        for i in 0..20 {
            // 软的，躺在桌上：不判摔倒。
            c.feed(Sensor { acc: [0.0, 9.8, 0.0], ..standing(2 + i) });
            assert_eq!(c.tick().unwrap()[1], 0, "只转不用力：目标都是放松");
        }
        assert_eq!(c.rec.phase(), Phase::Walk, "不判摔倒");
        assert!(c.walk_left > 0.0, "回路照走");
        let st = c.status();
        assert_eq!(st["dry"], true);
        assert_eq!(st["joints"].as_array().unwrap().len(), JOINTS);
        assert_eq!(st["joints"][0]["servo"], 10);
        assert!(c.said().starts_with("只转不用力"));
        c.center(0).unwrap();
        c.centered(0, true);
        c.dry(false);
        c.feed(Sensor { q: [0.3; JOINTS], ..standing(30) });
        let first = c.tick().unwrap();
        assert_eq!(first[1], 1, "回到用力");
        assert_eq!(first[2..6], 0.3f32.to_le_bytes(), "用力的第一个周期，目标是现在的角度");
        assert_eq!(c.status()["joints"], serde_json::Value::Null);
    }

    #[test]
    fn lifted_legs_pause_until_knees_take_weight() {
        // 权重全是 0、归一化除以 1：策略总说「站姿」，目标是 0。全是 0 的话除以 0，目标是 NaN。
        let mut w = vec![0.0f32; crate::mlp::LEN];
        w[OUT + IN..OUT + 2 * IN].fill(1.0);
        let blob: &'static [f32] = Box::leak(w.into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let mut seq = 0;
        let mut feed = |c: &mut Control, q: [f32; JOINTS]| {
            seq += 1;
            c.feed(Sensor { q, ..standing(seq) });
            c.tick().unwrap()
        };
        c.walk(0.1, 0.0, 0.0, 30.0).ok();
        feed(&mut c, [0.0; JOINTS]);
        c.walk(0.1, 0.0, 0.0, 30.0).unwrap();
        // 腿离目标 0.5 弧度：刚开始看的 0.5 秒里不算。
        for _ in 1..QUIET_TICKS {
            feed(&mut c, [0.5; JOINTS]);
        }
        assert!(c.held.is_none(), "刚开始不判");
        feed(&mut c, [0.5; JOINTS]);
        assert!(c.held.is_some(), "腿一直离目标远：拿起来了");
        assert_eq!(c.walk_left, 0.0, "不走了");
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err(), "拿着不走");
        assert_eq!(c.status()["held"], true);
        // 挪到站姿，膝盖不吃力（实际就是目标）：一直拿着。
        for _ in 0..PAUSE_TICKS + 20 {
            let w = c.want;
            let t = feed(&mut c, w);
            assert_eq!(t[1], 1);
        }
        assert!(c.held.is_some(), "膝盖不吃力：还拿着");
        // 放回地上：左膝比目标大，右膝比目标小。
        let mut q = c.want;
        q[3] += 0.05;
        q[12] -= 0.05;
        for _ in 0..DOWN_TICKS {
            feed(&mut c, q);
        }
        assert!(c.held.is_none(), "膝盖撑着身体：放回地上了");
        assert_eq!(c.note.take().as_deref(), Some("放回地上了"));
    }

    #[test]
    fn imu_calibration_offsets_still_readings_and_refuses_movement() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        assert!(c.calibrate_imu().is_err(), "身体没连上");
        c.feed(standing(1));
        c.tick();
        assert!(c.calibrate_imu().is_err(), "用着力不校准");
        c.relax();
        // 扶正了，板子有点斜，角速度计有零点。
        let raw = |seq| Sensor { acc: [0.3, -0.2, 9.6], gyro: [0.01, 0.0, -0.02], ..standing(seq) };
        c.feed(raw(2));
        c.tick();
        c.calibrate_imu().unwrap();
        assert!(c.calibrate_imu().is_err(), "一次一个");
        let mut seq = 3;
        while c.imu_cal.is_some() && seq < 400 {
            c.feed(raw(seq));
            c.tick();
            seq += 1;
        }
        assert!(c.tell.take().unwrap().0.contains("校准好了"));
        assert!(c.tune.imu_fixed() && c.tune_dirty);
        assert!((c.tune.imu_acc_x + 0.3).abs() < 1e-3 && (c.tune.imu_acc_y - 0.2).abs() < 1e-3 && (c.tune.imu_acc_z - 0.2).abs() < 1e-3);
        assert!((c.tune.imu_gyro_z - (-0.02f32).to_degrees()).abs() < 1e-2);
        // 校准过：同样的读数，重力正朝下，角速度是 0。
        for _ in 0..100 {
            c.feed(raw(seq));
            c.tick();
            seq += 1;
        }
        let g = c.imu.grav.unwrap();
        assert!(g[0].abs() < 1e-3 && g[1].abs() < 1e-3, "{g:?}");
        assert!(c.imu.gyro.iter().all(|w| w.abs() < 1e-4), "{:?}", c.imu.gyro);
        // 动了：不存，原来的留着。
        let before = c.tune;
        c.calibrate_imu().unwrap();
        while c.imu_cal.is_some() && seq < 800 {
            let wobble = if seq % 2 == 0 { 1.5 } else { -1.5 };
            c.feed(Sensor { acc: [wobble, 0.0, 9.8], ..standing(seq) });
            c.tick();
            seq += 1;
        }
        assert!(c.tell.take().unwrap().0.contains("动了"));
        assert_eq!(c.tune, before);
        // 躺着：不开始。
        c.feed(Sensor { acc: [9.8, 0.0, 0.0], ..standing(seq) });
        assert!(c.calibrate_imu().unwrap_err().contains("没扶正"));
        c.reset_imu().unwrap();
        assert!(!c.tune.imu_fixed());
    }

    #[test]
    fn walking_straight_holds_heading_and_a_turn_command_wins() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.walk(0.15, 0.0, 0.0, 10.0).unwrap();
        // 走着往左偏：绕上下轴 0.5 弧度/秒。
        let mut seq = 2;
        let mut drift = |c: &mut Control, n: u32, wz: f32| {
            for _ in 0..n {
                c.feed(Sensor { gyro: [0.0, 0.0, wz], ..standing(seq) });
                c.tick();
                seq += 1;
            }
        };
        drift(&mut c, 3, 0.5);
        assert_eq!(c.doing.1[2], 0.0, "偏不到 3° 不管");
        drift(&mut c, 30, 0.5);
        assert!(c.doing.1[2] < 0.0 && c.doing.1[2] >= -HOLD_MAX, "往右拉回来：{:?}", c.doing.1);
        assert_eq!(c.doing.1[0], 0.15);
        assert_eq!(c.imu.push_x, 0.0, "没校准 IMU 不补加速度");
        // 人要转：照人的，不拉回来。
        c.walk(0.15, 0.0, 0.5, 10.0).unwrap();
        drift(&mut c, 5, 0.5);
        assert_eq!(c.doing.1[2], 0.5);
        // 校准过 IMU：往前补负的，往后、转向补正的（我们的加速度是比力，和 XGO 正负相反）。
        c.tune.set("imu_gyro_z", 0.01).unwrap();
        c.walk(0.15, 0.0, 0.0, 10.0).unwrap();
        drift(&mut c, 2, 0.0);
        assert_eq!(c.imu.push_x, -c.tune.walk_acc_x);
        c.walk(-0.1, 0.0, 0.0, 10.0).unwrap();
        drift(&mut c, 2, 0.0);
        assert_eq!(c.imu.push_x, c.tune.walk_acc_x);
        c.sit().unwrap();
        drift(&mut c, 2, 0.0);
        assert_eq!(c.imu.push_x, 0.0, "坐下不补");
    }

    #[test]
    fn center_only_when_relaxed_and_blocks_moves() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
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

    #[test]
    fn moves_from_sitting_stand_up_first() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.sit().unwrap();
        c.sit().unwrap();
        assert!(c.walk(0.1, 0.0, 0.0, 2.0).unwrap(), "坐着：先站起来");
        assert!(matches!(c.task, Task::Stand(_)) && c.walk_left == 0.0, "站的时候不走");
        assert!(c.kick(true).unwrap(), "站到一半来的换成新的");
        let ticks = (STAND_S / DT).round() as u32;
        for i in 0..ticks {
            c.feed(standing(2 + i));
            c.tick();
        }
        assert!(matches!(c.task, Task::Kick { left: true, .. }), "站好了踢：{:?}", c.task);
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err(), "踢的时候不走");
        c.stop();
        c.sit().unwrap();
        c.walk(0.1, 0.0, 0.0, 2.0).unwrap();
        c.sit().unwrap();
        for i in 0..ticks + 5 {
            c.feed(standing(100 + i));
            c.tick();
        }
        assert_eq!((c.task, c.walk_left), (Task::Sit, 0.0), "又说坐下：不站了");
        assert!(c.said().starts_with("坐着"));
    }

    #[test]
    fn later_waits_for_the_move_before() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        assert_eq!(c.later(Cmd::Walk(0.0, 0.0, 1.0, 0.5)), Ok(Some(false)), "前面没事：现在做");
        assert_eq!(c.later(Cmd::Sit), Ok(None));
        assert_eq!(c.later(Cmd::Kick(true)), Ok(None));
        let mut seen = vec![];
        for i in 0..200 {
            c.feed(standing(2 + i));
            c.tick();
            let now = match c.task {
                Task::Idle if c.walk_left > 0.0 => "走",
                Task::Sit => "坐",
                Task::Stand(_) => "站",
                Task::Kick { .. } => "踢",
                _ => continue,
            };
            if seen.last() != Some(&now) {
                seen.push(now);
            }
        }
        assert_eq!(seen, ["走", "坐", "站", "踢"], "一个做完再做下一个；坐着踢先站起来");
        c.later(Cmd::Walk(0.1, 0.0, 0.0, 5.0)).unwrap();
        c.later(Cmd::Roll).unwrap();
        c.now(Cmd::Sit).unwrap();
        for i in 0..400 {
            c.feed(standing(300 + i));
            c.tick();
        }
        assert_eq!(c.task, Task::Sit, "现在做的把排着的都去掉");
    }

    #[test]
    fn idle_looks_wanders_naps_and_any_command_wakes_it() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        (c.tune.idle_s, c.tune.nap_s, c.tune.wander_s) = (3.0, 40.0, 4.0);
        let mut seq = 0;
        let mut run = |c: &mut Control, secs: f32| {
            for _ in 0..(secs / DT) as u32 {
                seq += 1;
                c.feed(standing(seq));
                c.tick();
            }
        };
        run(&mut c, 2.0);
        assert_eq!((c.idle.mood(), c.doing.2), (None, [0.0; 4]), "没到时候，头听人的");
        run(&mut c, 4.0);
        assert!(matches!(c.idle.mood(), Some("东张西望" | "闲逛")), "{:?}", c.idle.mood());
        assert_ne!(c.doing.2, [0.0; 4], "头自己在转");
        let mut walked = false;
        for _ in 0..(15.0 / DT) as u32 {
            run(&mut c, DT);
            if c.idle.wandering && c.walk_left > 0.0 {
                walked = true;
                break;
            }
        }
        assert!(walked, "开了闲逛：自己走一小段");
        assert_eq!(c.later(Cmd::Look(0.5, 0.0)), Ok(Some(false)), "人的命令不排在闲逛后面");
        assert_eq!((c.walk_left, c.idle.wandering, c.idle.mood()), (0.0, false, Some("东张西望")), "闲逛停了，头在交回去");
        run(&mut c, 1.5);
        assert_eq!((c.idle.mood(), c.doing.2), (None, [0.0, 0.0, 0.5, 0.0]), "交回去了");
        c.tune.wander_s = 0.0;
        run(&mut c, 41.0);
        assert_eq!((c.task, c.idle.mood()), (Task::Sit, Some("打盹")), "到点坐下打盹");
        assert!(c.said().contains("在打盹"), "{}", c.said());
        assert_eq!(c.later(Cmd::Walk(0.1, 0.0, 0.0, 1.0)), Ok(Some(true)), "叫它走：先站起来");
        assert_eq!(c.idle.mood(), Some("东张西望"), "醒了，头还在交回去");
        assert!(!c.idle.napping);
    }

    #[test]
    fn sings_its_part_on_time_and_moves_the_mouth() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let song = Song::find("两只老虎").unwrap();
        // 叫它的时候已经过了这一秒的 0.3 秒：到点要按秒变的那一刻算，不按叫它的时候算。
        c.unix = 1000;
        c.sing(song, 2, Some(1001));
        let (mut started, mut mouths) = (None, vec![]);
        for i in 0..((1.0 + 4.0 + song.secs() + 1.0) / DT) as u32 {
            c.unix = 1000 + ((i as f32 * DT + 0.3) as i64);
            c.feed(standing(i + 1));
            c.tick();
            if c.sing_now.take().is_some() {
                started = Some(i as f32 * DT);
            }
            mouths.push(c.want[MOUTH]);
        }
        let at = started.expect("到点唱了");
        assert!((at - 4.7).abs() < 0.05, "到点（0.7 秒后）再晚两小节（4 秒）进：{at}");
        let before = &mouths[..(4.6 / DT) as usize];
        assert!(before.iter().all(|m| *m == 0.0), "没唱的时候不张嘴");
        let during = &mouths[(4.7 / DT) as usize..((4.7 + song.secs()) / DT) as usize];
        let open = during.iter().filter(|m| **m > 0.0).count() as f32 / during.len() as f32;
        assert!((0.7..0.9).contains(&open), "唱的时候八成时间张着嘴：{open}");
        assert!(c.singing.is_none() && mouths.last() == Some(&0.0), "唱完了收起来");
    }

    #[test]
    fn hush_stops_a_song_and_does_not_stop_what_was_not_sent() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let song = Song::find("两只老虎").unwrap();
        assert!(!c.hush(), "没在唱");
        c.sing(song, 2, None);
        c.feed(standing(1));
        c.tick();
        assert!(c.hush() && !c.hush_now, "还在等着进：收起来，没放出去的不用停");
        c.sing(song, 1, None);
        assert!(c.sing_now.take().is_some(), "没给 at、第 1 声部：马上唱");
        for i in 0..50 {
            c.feed(standing(i + 2));
            c.tick();
        }
        assert!(c.hush() && c.hush_now, "唱出去了：叫系统停");
        assert!(c.singing.is_none() && c.sing_mouth() == 0.0, "嘴合上");
    }

    #[test]
    fn skating_only_glides_and_turns() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.skate(true).unwrap();
        assert_eq!((c.roller, c.sfx.take()), (true, Some(Sfx::Hello)), "换成轮滑叫两声");
        assert_eq!(c.now(Cmd::Sit), Err("轮滑的时候不坐：先换回走路的脚，说「走路模式」".into()));
        assert!(c.now(Cmd::Roll).is_err() && c.now(Cmd::Kick(true)).is_err() && c.now(Cmd::Pick).is_err());
        for bad in [Cmd::Walk(0.0, 0.2, 0.0, 2.0), Cmd::Walk(-0.1, 0.0, 0.0, 2.0), Cmd::Walk(0.0, 0.0, 0.5, 2.0)] {
            assert_eq!(c.now(bad), Err("轮滑只会往前滑、边滑边转：不退、不横着挪、不原地转".into()));
        }
        c.now(Cmd::Walk(1.0, 0.0, 0.0, 10.0)).unwrap();
        assert_eq!(c.twist, [ROLLER_PUSH, 0.0, 0.0], "蹬的劲有上限");
        let mut cmds = vec![];
        for i in 0..200 {
            c.feed(standing(2 + i));
            c.tick();
            cmds.push(c.glide[0]);
        }
        assert_eq!(c.doing.0, "roller");
        assert!(cmds[10] > 0.18 && cmds[10] < ROLLER_PUSH, "蹬的劲慢慢加上去：{}", cmds[10]);
        assert!(cmds[74] > 0.18 && cmds[85] < 0.0, "要走十秒也只蹬 1.5 秒：{} {}", cmds[74], cmds[85]);
        let low = cmds.iter().cloned().fold(f32::MAX, f32::min);
        assert!(low < -0.18 && c.walk_left == 0.0, "蹬完了刹一下，这一段走完了：{low}");
        assert!(cmds[199].abs() < 0.01, "刹一秒就松开，不往后倒着滑：{}", cmds[199]);
        c.skate(false).unwrap();
        assert_eq!((c.roller, c.sfx.take(), c.walk_left), (false, Some(Sfx::Quack), 0.0), "换回走路叫一声，先停下");
        assert!(c.now(Cmd::Sit).is_ok());
    }

    #[test]
    fn skating_turns_toward_an_aim_and_holds_it() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.skate(true).unwrap();
        let mut seq = 2;
        let mut run = |c: &mut Control, n: u32, wz: f32| {
            for _ in 0..n {
                c.feed(Sensor { gyro: [0.0, 0.0, wz], ..standing(seq) });
                c.tick();
                seq += 1;
            }
        };
        // 往左转 1 弧度/秒，身体没转：航向差一点点加上去，最多 0.5。
        c.now(Cmd::Walk(0.2, 0.0, 1.0, 3.0)).unwrap();
        run(&mut c, 10, 0.0);
        assert!(c.glide[2] > 0.15 && c.glide[2] < 0.25, "航向差跟着转向加：{}", c.glide[2]);
        run(&mut c, 40, 0.0);
        assert_eq!(c.glide[2], ROLLER_AIM, "最多领先 0.5，不过半圈");
        // 身体往左转得比要的快：航向差变小。
        run(&mut c, 20, 2.0);
        assert!(c.glide[2] < 0.3, "转过来了，航向差变小：{}", c.glide[2]);
        // 直着蹬，有人把它往左拧：往右转回来。
        c.now(Cmd::Walk(0.2, 0.0, 0.0, 3.0)).unwrap();
        run(&mut c, 5, 0.0);
        let before = c.glide[2];
        run(&mut c, 10, 1.0);
        assert!(c.glide[2] < before - 0.1, "被拧了，往回转：{} → {}", before, c.glide[2]);
        // 蹬完（最多 1.5 秒）刹着、停着：要朝的跟着现在朝的，直着刹，不往回转。
        run(&mut c, 80, 0.0);
        run(&mut c, 5, 1.0);
        assert!(c.glide[2].abs() < 1e-6, "刹着被拧：直着刹，不转：{}", c.glide[2]);
        run(&mut c, 100, 0.0);
        run(&mut c, 20, 1.0);
        assert!(c.glide[2].abs() < 1e-6, "停着被拿起来转：不往回转：{}", c.glide[2]);
    }

    fn front(mm: u16, status: u8) -> Range {
        Range { side: Side::Front, mm, status, rate: 3 * 128 }
    }

    fn back(mm: u16, status: u8) -> Range {
        Range { side: Side::Back, mm, status, rate: 3 * 128 }
    }

    /// 地上站着：前面 188、后面 114 毫米（仿真里量到的）。
    const FLOOR: (u16, u16) = (188, 114);

    #[test]
    fn stops_at_the_edge_or_an_obstacle_and_wander_turns_back() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let mut seq = 0;
        let mut run = |c: &mut Control, ticks: u32, f: Range, b: Range| {
            for i in 0..ticks {
                seq += 1;
                c.feed(standing(seq));
                if i % 2 == 0 {
                    c.range(f);
                    c.range(b);
                }
                c.tick();
            }
        };
        let (ff, bf) = (front(FLOOR.0, 0), back(FLOOR.1, 0));
        run(&mut c, 5, ff, bf);
        assert_eq!(c.take_xtalk(), None, "补偿是 0：不用发");
        c.now(Cmd::Walk(0.15, 0.0, 0.0, 5.0)).unwrap();
        run(&mut c, 10, front(195, 0), bf);
        assert!(c.walk_left > 0.0, "地在：照走");
        run(&mut c, 2, front(0, 1), bf);
        assert!(c.walk_left > 0.0, "一次没量到不算");
        run(&mut c, 4, front(0, 1), bf);
        assert_eq!((c.walk_left, c.twist), (0.0, [0.0; 3]), "连着没量到：停下");
        assert_eq!(c.tell.take().map(|t| t.0), Some("前面没地了，停下".into()));
        assert!(c.said().contains("前面没地了"));
        assert_eq!(c.now(Cmd::Walk(0.1, 0.0, 0.0, 2.0)), Err("前面没地了，不往前走".into()));
        assert_eq!(c.now(Cmd::Roll), Err("前面没地了，不翻".into()));
        assert_eq!(c.now(Cmd::Walk(-0.1, 0.0, 0.0, 1.0)), Ok(false), "往后退可以");
        c.now(Cmd::Walk(0.0, 0.0, 0.8, 1.0)).unwrap();
        run(&mut c, 4, front(400, 0), bf);
        assert!(c.walk_left > 0.0, "原地转可以：前面没地也照样转");
        // 闲逛着走到边上：掉头，还算闲逛。
        c.idle.wandering = true;
        (c.twist, c.walk_left) = ([0.08, 0.0, 0.1], 2.0);
        run(&mut c, 2, front(0, 1), bf);
        assert!(c.idle.wandering && c.twist[0] == 0.0 && c.twist[2] > 0.0 && c.walk_left > 3.0, "掉头：{:?} {}", c.twist, c.walk_left);
        // 前面有东西挡着：近了也停。
        c.now(Cmd::Stand).unwrap();
        run(&mut c, 4, ff, bf);
        c.now(Cmd::Walk(0.1, 0.0, 0.0, 5.0)).unwrap();
        run(&mut c, 4, front(110, 0), bf);
        assert_eq!(c.walk_left, 0.0, "前面有东西：停下");
        assert_eq!(c.tell.take().map(|t| t.0), Some("前面有东西，停下".into()));
        assert_eq!(c.now(Cmd::Walk(0.1, 0.0, 0.0, 2.0)), Err("前面有东西，不往前走".into()));
        run(&mut c, 4, front(0, 2), bf);
        assert_eq!(c.now(Cmd::Walk(0.1, 0.0, 0.0, 2.0)), Err("前面有东西，不往前走".into()), "贴得太近量不了：也算有东西");
        // 往后退到后面的边：停下。
        run(&mut c, 4, ff, bf);
        c.now(Cmd::Walk(-0.1, 0.0, 0.0, 5.0)).unwrap();
        run(&mut c, 4, ff, back(0, 1));
        assert_eq!(c.walk_left, 0.0, "后面没地：停下");
        assert_eq!(c.tell.take().map(|t| t.0), Some("后面没地了，停下".into()));
        assert_eq!(c.now(Cmd::Walk(-0.1, 0.0, 0.0, 2.0)), Err("后面没地了，不往后退".into()));
        assert!(c.now(Cmd::Walk(0.1, 0.0, 0.0, 1.0)).is_ok(), "往前可以");
        assert!(c.said().contains("后面没地了"));
        // 芯片出错不算没地；测距断了，当没有测距，能走。
        c.now(Cmd::Stand).unwrap();
        run(&mut c, 4, front(0, 3), back(0, 3));
        assert!(c.blocked_ahead().is_none() && !c.no_floor(Side::Back));
        run(&mut c, 4, front(0, 1), back(0, 1));
        assert!(c.blocked_ahead().is_some() && c.no_floor(Side::Back));
        for _ in 0..12 {
            seq += 1;
            c.feed(standing(seq));
            c.tick();
        }
        assert!(c.ranges.iter().all(|r| r.last.is_none()), "测距断了");
        assert!(c.now(Cmd::Walk(0.1, 0.0, 0.0, 1.0)).is_ok() && c.now(Cmd::Walk(-0.1, 0.0, 0.0, 1.0)).is_ok(), "没有测距：照旧走");
    }

    #[test]
    fn calibrates_back_crosstalk_with_a_card_at_ten_centimetres() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.range(front(FLOOR.0, 0));
        assert!(c.calibrate_range().is_err(), "只接了前面：没有后面的测距");
        c.tune.range_xtalk = 0.3;
        assert_eq!(c.take_xtalk(), None, "前面的不收补偿");
        c.range(back(110, 0));
        assert_eq!(c.take_xtalk(), Some(wire::xtalk(0.3)), "后面刚连上：补偿不是 0 就发");
        assert_eq!(c.take_xtalk(), None);
        c.calibrate_range().unwrap();
        assert_eq!(c.take_xtalk(), Some(wire::xtalk(0.0)), "校准时先改成 0");
        for _ in 0..CAL_SKIP + CAL_TAKE as u32 {
            c.range(front(50, 0));
            c.range(Range { side: Side::Back, mm: 90, status: 0, rate: 2 * 128 });
        }
        // 2 ×（1 − 90/100）= 0.2；前面的数不掺进来。
        assert_eq!((c.tune.range_xtalk, c.tune_dirty), (0.2, true));
        assert_eq!(c.tell.take().map(|t| t.0), Some("后面的测距校准好了：量到 90 毫米，串扰补偿 0.2".into()));
        assert_eq!(c.take_xtalk(), Some(wire::xtalk(0.2)));
        c.calibrate_range().unwrap();
        for _ in 0..CAL_SKIP + CAL_TAKE as u32 {
            c.range(back(40, 0));
        }
        assert!(c.tell.take().unwrap().0.contains("10 厘米左右"), "卡片太近：不改");
        assert_eq!(c.tune.range_xtalk, 0.2);
    }

    fn health(temp: u8, volt_dv: u8) -> Health {
        Health { temp_c: [temp; JOINTS], volt_dv: [volt_dv; JOINTS], err: [0; JOINTS] }
    }

    /// 部件写出细节：舵机报错和太热写号和原因，测距芯片报错算坏，传来的策略没查过算坏。
    #[test]
    fn parts_say_which_servo_and_why() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let part = |c: &Control, name: &str| c.parts().into_iter().find(|p| p.0 == name).map(|p| (p.1, p.2)).unwrap();
        let mut h = health(40, 80);
        h.temp_c[3] = 45;
        c.health(h.clone());
        c.feed(standing(1));
        c.range(front(FLOOR.0, 0));
        c.range(back(FLOOR.1, 3));
        assert_eq!(part(&c, "舵机"), (Some(true), "15 个都回话，最热 13 号 45°C".into()));
        assert_eq!(part(&c, "前面的测距").0, Some(true));
        assert_eq!(part(&c, "后面的测距"), (Some(false), "芯片报错：查线，不行就换一个".into()));
        assert_eq!(part(&c, "策略"), (Some(true), "8 个都在".into()));
        h.err[0] = 0x24;
        h.temp_c[3] = 61;
        c.health(h);
        assert_eq!(part(&c, "舵机"), (Some(false), "10 号报错：太热、过载；13 号 61°C，太热".into()));
        assert_eq!(servo_error(0x40), "0x40");
        let row = &c.watch()["servos"][0];
        assert_eq!((row["id"].as_u64(), row["ok"].as_bool(), row["what"].as_str()), (Some(10), Some(false), Some("报错：太热、过载")));
        assert_eq!(c.watch()["servos"][1]["ok"], true);
        c.refused = vec!["walk"];
        assert_eq!(part(&c, "策略"), (Some(false), "走路：传来的没查过，在用原来的。重新传一个，或者在「策略」换回原来的".into()));
    }

    /// 开机自查：都好只记一行；少了舵机、IMU 没数、测距没数都说出来，少了舵机不站。
    #[test]
    fn checks_the_parts_after_boot() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let new = || Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let ok = |c: &Control, name: &str| c.parts().into_iter().find(|p| p.0 == name).unwrap().1;
        // 都好。
        let mut c = new();
        for i in 0..CHECK_TICKS + 1 {
            if i % 50 == 0 {
                c.health(health(40, 80));
            }
            c.feed(standing(i + 1));
            c.range(front(FLOOR.0, 0));
            c.range(back(FLOOR.1, 0));
            assert!(c.tell.is_none(), "{:?}", c.tell);
            c.tick();
        }
        assert_eq!(c.note.as_deref(), Some("开机自查：都好"));
        assert!(c.parts().iter().all(|p| p.1 == Some(true)), "{:?}", c.parts());
        // 少了 12 号，后面的测距没接：说出来；少了舵机不站。
        let mut c = new();
        let mut h = health(40, 80);
        h.temp_c[2] = 0;
        for i in 0..CHECK_TICKS + 1 {
            if i % 50 == 0 {
                c.health(h.clone());
            }
            c.feed(standing(i + 1));
            c.range(front(FLOOR.0, 0));
            c.tick();
        }
        assert_eq!(c.tell.take().unwrap().0, "开机自查有问题。舵机：12 号没回话：查线，或者号不对；后面的测距：没数：查线。没有它也能动，只是看不见有没有地");
        assert_eq!(c.stand(), Err("12 号舵机没回话，先不动：查一下线".into()));
        assert_eq!(ok(&c, "IMU"), Some(true));
        // IMU 读不到：MCU 不发传感器帧，体况照发。
        let mut c = new();
        for _ in 0..CHECK_TICKS + 1 {
            if c.health_age % 50 == 0 {
                c.health(health(40, 80));
            }
            c.tick();
        }
        assert!(c.tell.take().unwrap().0.contains("IMU：没数：MCU 读不到 IMU"));
        assert_eq!(c.stand(), Err("MCU 读不到 IMU，不能动".into()));
        // 什么都没连上：不知道，不说。
        let mut c = new();
        for _ in 0..CHECK_TICKS + 1 {
            c.tick();
        }
        assert!(c.tell.is_none() && c.note.is_none());
        assert_eq!((ok(&c, "MCU"), ok(&c, "舵机"), ok(&c, "IMU")), (Some(false), None, None));
    }

    #[test]
    fn battery_low_then_empty_rests_until_charged() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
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
        assert_eq!(c.watch()["battery_low"], true, "手机开车页看现况里的这一项");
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
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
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
    fn stop_cancels_and_walk_is_clamped() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.sit().unwrap();
        assert!(c.stand().unwrap());
        assert!(c.stand().unwrap(), "站到一半还算在站");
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

    #[test]
    fn stick_wins_while_driving() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        c.feed(standing(1));
        c.tick();
        c.not_driving().unwrap();
        c.look(1.0, 0.0).unwrap();
        c.drive(Cmd::Walk(0.2, 0.0, 0.0, 0.5)).unwrap();
        assert!(c.not_driving().is_err(), "推着摇杆：模型的动作不做");
        assert_eq!(c.twist[0], 0.2);
        c.release();
        assert_eq!(c.twist, [0.0; 3], "松手：摇杆开的那段走停下");
        assert_eq!(c.head[2], 1.0, "松手：头不动");
        c.not_driving().unwrap();
        // 手机断了网：2 秒没新值也算开完了。
        c.drive(Cmd::Walk(0.2, 0.0, 0.0, 0.5)).unwrap();
        for i in 0..DRIVE_TICKS {
            assert!(c.not_driving().is_err());
            c.feed(standing(2 + i));
            c.tick();
        }
        c.not_driving().unwrap();
    }

    #[test]
    fn servo_tools_check_before_they_send() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        assert!(c.tool(Tool::Scan).is_err(), "身体没连上");
        c.feed(standing(1));
        c.tick();
        c.walk(0.1, 0.0, 0.0, 1.0).unwrap();
        assert!(c.tool(Tool::Scan).is_err(), "用着力不查总线");
        assert!(c.can_tool(Tool::Gain { joint: 3, kp: 0, kd: 8, save: false }).is_err(), "KP 是 0");
        c.tool(Tool::Gain { joint: 3, kp: 32, kd: 8, save: false }).unwrap();
        assert_eq!(c.take_tool(), Some(vec![6, 3, 3, 32, 8, 0]), "这次开机的增益用着力也能改");
        c.tool_done(Done::Gain { joint: 3, kp: 32, kd: 8, save: false, ok: true });
        assert_eq!(c.gains[3], Some((32, 8)));
        assert!(c.tool(Tool::Gain { joint: 3, kp: 32, kd: 8, save: true }).is_err(), "存进舵机要放松");
        c.relax();
        assert!(c.tool(Tool::SetId { from: 1, to: 12 }).is_err(), "没查过总线不改号");
        c.tool(Tool::Scan).unwrap();
        assert!(c.walk(0.1, 0.0, 0.0, 1.0).is_err(), "查总线时不动");
        assert!(c.tool(Tool::Scan).is_err(), "上一件没做完");
        assert_eq!(c.take_tool(), Some(vec![6, 1]));
        let f = |id| Found { id, model: 777, volt_dv: 80, temp_c: 40 };
        let mut bus: Vec<Found> = wire::SERVO_IDS.iter().copied().filter(|&id| id != 12).map(f).collect();
        bus.push(f(1));
        c.tool_done(Done::Scan(Some(bus)));
        assert_eq!(c.note.as_deref(), Some("总线上有 15 个舵机；少了 12 号；多了 1 号（不是鸭子的号，新换的舵机多半是 1 号）"));
        assert!(c.tool(Tool::SetId { from: 2, to: 12 }).is_err(), "总线上没有 2 号");
        assert!(c.tool(Tool::SetId { from: 1, to: 13 }).is_err(), "13 号有人用");
        c.tool(Tool::SetId { from: 1, to: 12 }).unwrap();
        c.tool_done(Done::SetId { from: 1, to: 12, ok: true });
        assert_eq!(bus_summary(&c.scanned.as_ref().unwrap().0), "总线上有 15 个舵机，15 个都对");
        // MCU 不回话：三秒以后放开，能做下一件。
        c.tool(Tool::Protect { on: true, ma: 1500 }).unwrap();
        for i in 0..TOOL_WAIT_TICKS + 1 {
            c.feed(standing(2 + i));
            c.tick();
        }
        assert_eq!(c.note.as_deref(), Some("舵机工具：MCU 三秒没回音"));
        c.can_tool(Tool::Scan).unwrap();
    }

    #[test]
    fn adopts_a_new_servo_by_itself() {
        let blob: &'static [f32] = Box::leak(vec![0.0f32; crate::mlp::LEN].into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let mut seq = 0;
        let mut run = |c: &mut Control, n: u32| {
            for _ in 0..n {
                seq += 1;
                c.feed(standing(seq));
                c.tick();
            }
        };
        let f = |id| Found { id, model: 777, volt_dv: 80, temp_c: 40 };
        let bus = |gone: &[u8], new: &[u8]| -> Vec<Found> {
            wire::SERVO_IDS.iter().copied().filter(|id| !gone.contains(id)).chain(new.iter().copied()).map(f).collect()
        };
        run(&mut c, 1);
        let mut h = health(40, 80);
        h.temp_c[2] = 0;
        c.health(h);
        assert!(!c.on, "开机时少了舵机：不用力");
        run(&mut c, ADOPT_FIRST_TICKS - 1);
        assert_eq!(c.take_tool(), None, "没回话 3 秒以后才查");
        run(&mut c, 1);
        assert_eq!(c.take_tool(), Some(vec![6, 1]), "自己查总线");
        // 同一个周期开机自查也查完了：说出少了 12 号。
        let said = c.tell.take().unwrap().0;
        assert!(said.starts_with("开机自查有问题。舵机：12 号没回话"), "{said}");
        // 人还没插上新的：只记一行，不说。
        c.tool_done(Done::Scan(Some(bus(&[12], &[]))));
        assert!(c.tell.is_none() && c.take_tool().is_none());
        run(&mut c, ADOPT_TICKS);
        assert_eq!(c.take_tool(), Some(vec![6, 1]), "10 秒以后再查");
        c.tool_done(Done::Scan(Some(bus(&[12], &[1]))));
        assert_eq!(c.take_tool(), Some(vec![6, 2, 1, 12]), "少 12 号、多一个 1 号：改成 12 号");
        assert_eq!(c.tell.take().unwrap().0, "12 号舵机换了新的，我把它从 1 号改成 12 号");
        c.tool_done(Done::SetId { from: 1, to: 12, ok: true });
        assert_eq!(c.records.servos[2].retired.len(), 1, "12 号的记录重新开始");
        c.health(health(40, 80));
        run(&mut c, ADOPT_TICKS + 1);
        assert_eq!(c.take_tool(), None, "都回话了，不再查");
        // 少了两个：只告诉人，同样的话不说第二遍。
        let mut h = health(40, 80);
        h.temp_c[2] = 0;
        h.temp_c[3] = 0;
        c.health(h);
        run(&mut c, ADOPT_FIRST_TICKS);
        assert_eq!(c.take_tool(), Some(vec![6, 1]));
        c.tool_done(Done::Scan(Some(bus(&[12, 13], &[1]))));
        assert!(c.take_tool().is_none(), "猜不准，不改");
        assert!(c.tell.take().unwrap().0.ends_with("我不自己改号：说「把 N 号舵机改成 M 号」"));
        run(&mut c, ADOPT_TICKS);
        c.take_tool();
        c.tool_done(Done::Scan(Some(bus(&[12, 13], &[1]))));
        assert!(c.tell.is_none(), "一样的不再说");
        // 用着力不查。
        c.walk(0.1, 0.0, 0.0, 30.0).unwrap();
        run(&mut c, ADOPT_TICKS + 1);
        assert_eq!(c.take_tool(), None, "用着力不自己查");
    }

    #[test]
    fn no_pickup_until_upright_for_a_while() {
        let mut w = vec![0.0f32; crate::mlp::LEN];
        w[OUT + IN..OUT + 2 * IN].fill(1.0);
        let blob: &'static [f32] = Box::leak(w.into_boxed_slice());
        let mut c = Control::new((0..NAMES.len()).map(|_| Mlp::new(blob.to_vec()).unwrap()).collect());
        let mut seq = 0;
        let mut feed = |c: &mut Control, acc: [f32; 3]| {
            seq += 1;
            c.feed(Sensor { q: [0.5; JOINTS], acc, ..standing(seq) });
            c.tick();
        };
        // 放松着歪 30°（不到摔倒的 55°），再用力走。腿离目标 0.5 弧度：不算拿起来。
        let (s, k) = 30f32.to_radians().sin_cos();
        let tilted = [9.8 * s, 0.0, 9.8 * k];
        for _ in 0..200 {
            feed(&mut c, tilted);
        }
        c.walk(0.1, 0.0, 0.0, 30.0).unwrap();
        for _ in 0..500 {
            feed(&mut c, tilted);
        }
        assert!(c.held.is_none(), "歪着不判");
        // 站直了：先等 0.5 秒，再数。
        let mut n = 0;
        while c.held.is_none() && n < 500 {
            feed(&mut c, [0.0, 0.0, 9.8]);
            n += 1;
        }
        assert!(c.held.is_some() && n > QUIET_TICKS, "站直 {n} 个周期以后才判");
    }
}
