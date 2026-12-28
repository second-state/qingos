//! 控制（ADR 0050）：每一拍从传感器和命令算出每个电机的命令。不分配内存，不碰钟，不读写文件。
//!
//! 电机驱动器自己做 PD：力 = kp ×（q − 现在）+ kd ×（dq − 现在的转速）+ tau。
//! 这里每一拍给它 q、kp、kd。安全的几条在这里再查一遍，不靠命令对：
//! - 关节的目标不超出 lo、hi，每拍变化不超过速度上限。
//! - 身体歪过 `max_tilt_deg` 就放软，等下一个「做什么」。
//! - 全部停下就停在现在的样子，不理「目标」，等下一个「做什么」。
//! - 收不到运行时的心跳，慢慢去 `safe` 那个姿势，到了放软。走着的时候先原地站一秒再去。
//!
//! 走路（ADR 0052）：机器人配置写了 `[policy]`，「做什么」是它的 `task` 时，策略网络每秒算 `hz` 次，
//! 输出加上默认姿势就是关节的目标。全部停下时命令变成零，原地站稳，不是一下子停住关节。

use crate::policy::Policy;
use crate::robot::{obs_width, Robot, MAX_JOINTS};
use qbody::{Progress, State};

/// 一个关节现在的样子。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Joint {
    pub q: f32,
    pub dq: f32,
    pub tau: f32,
}

/// 姿态传感器：四元数（w、x、y、z），角速度，加速度，都在身体坐标里。
/// `lin_vel` 是身体的速度：仿真直接给；真机器人要估计（还没做，ADR 0052）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Imu {
    pub quat: [f32; 4],
    pub gyro: [f32; 3],
    pub acc: [f32; 3],
    pub lin_vel: [f32; 3],
}

impl Default for Imu {
    fn default() -> Self {
        Imu { quat: [1.0, 0.0, 0.0, 0.0], gyro: [0.0; 3], acc: [0.0, 0.0, 9.81], lin_vel: [0.0; 3] }
    }
}

impl Imu {
    /// 身体歪了多少度：身体的上方和竖直方向的夹角。
    pub fn tilt_deg(&self) -> f32 {
        let [_, x, y, _] = self.quat;
        (1.0 - 2.0 * (x * x + y * y)).clamp(-1.0, 1.0).acos().to_degrees()
    }

    /// 重力的方向在身体坐标里（向下是 [0, 0, -1]）。
    pub fn gravity(&self) -> [f32; 3] {
        let [w, x, y, z] = self.quat;
        [-2.0 * (x * z - w * y), -2.0 * (y * z + w * x), -(1.0 - 2.0 * (x * x + y * y))]
    }
}

/// 从电机和传感器读到的。
#[derive(Debug, Clone, Copy)]
pub struct Sensed {
    pub joints: [Joint; MAX_JOINTS],
    pub imu: Imu,
}

impl Default for Sensed {
    fn default() -> Self {
        Sensed { joints: [Joint::default(); MAX_JOINTS], imu: Imu::default() }
    }
}

/// 给一个电机的命令。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cmd {
    pub q: f32,
    pub dq: f32,
    pub kp: f32,
    pub kd: f32,
    pub tau: f32,
}

/// 从运行时来的、已经翻译好的命令。
#[derive(Debug, Clone, Copy)]
pub enum Input {
    /// 去一个姿势。`pose` 是 [`Robot::poses`] 的序号。
    Task { id: u32, pose: u8 },
    Halt,
    Target { q: [f32; MAX_JOINTS] },
    /// 运行时的心跳断了、又有了。
    Lost,
    Back,
    /// 系统的速度上限：机器人配置里速度上限的百分之几（ADR 0051）。
    Speed { pct: u8 },
    /// 走（ADR 0052）：速度（米每秒）、转（弧度每秒），走几秒（无穷大是一直走）。
    Walk { id: u32, vx: f32, vy: f32, yaw: f32, secs: f32 },
}

/// 运行时还没发上限时用的速度上限，和运行时的默认值一样。
pub const SPEED_DEFAULT: u8 = 50;

/// 一拍里出的事，交给身体接口那头发出去。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Progress { id: u32, progress: Progress, note: &'static str },
    /// 全部停下做到了：现在停着。
    Halted,
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    /// 不用力，只有一点阻尼。
    Limp,
    /// 去一个姿势。`id` 是 0 时是自己去的（安全姿势）。
    Move { from: [f32; MAX_JOINTS], to: u8, t: f32, dur: f32, id: u32 },
    /// 停在 `cmd_q`。
    Hold,
    /// 跟着「目标」。
    Stream,
    /// 策略网络走路。`left` 是还要走几秒；`id` 是 0 时没有在做的「做什么」。
    /// `then_safe` 不小于 0 时，过这么多秒去安全姿势（运行时的心跳断了）。
    Walk { id: u32, cmd: [f32; 3], left: f32, then_safe: f32 },
}

/// 一项输入。
#[derive(Debug, Clone, Copy)]
enum Obs {
    LinVel,
    AngVel,
    Gravity,
    Command,
    JointPos,
    JointVel,
    LastAction,
}

/// 走路的策略和它要的东西。打开时分好内存。
pub struct Walker {
    policy: Policy,
    /// 策略的第 i 个关节是机器人的第 map[i] 个。
    map: Vec<usize>,
    default: Vec<f32>,
    scale: f32,
    kp: f32,
    kd: f32,
    obs: Vec<Obs>,
    buf: Vec<f32>,
    last: Vec<f32>,
    max: [f32; 3],
    max_step: f32,
    decim: u32,
    tick: u32,
    /// 机器人顺序的关节目标，两次策略之间不变。
    target: [f32; MAX_JOINTS],
}

impl Walker {
    /// 接上一个策略。输入的宽度和策略对不上就不接。
    pub fn new(r: &Robot, policy: Policy) -> Result<Walker, String> {
        let p = r.policy.as_ref().ok_or("the robot configuration has no [policy]")?;
        let m = p.joints.len();
        let width: usize = p.obs.iter().map(|o| obs_width(o, m).unwrap_or(0)).sum();
        if width != policy.n_in {
            return Err(format!("the [policy] inputs add up to {width}, the policy needs {}", policy.n_in));
        }
        if policy.n_out != m {
            return Err(format!("the policy gives {} outputs, [policy] has {m} joints", policy.n_out));
        }
        let obs = p
            .obs
            .iter()
            .map(|o| match o.as_str() {
                "base_lin_vel" => Obs::LinVel,
                "base_ang_vel" => Obs::AngVel,
                "projected_gravity" => Obs::Gravity,
                "command" => Obs::Command,
                "joint_pos_rel" => Obs::JointPos,
                "joint_vel" => Obs::JointVel,
                _ => Obs::LastAction,
            })
            .collect();
        Ok(Walker {
            map: p.joints.iter().map(|j| r.joints.iter().position(|x| x == j).unwrap_or(0)).collect(),
            default: p.default.clone(),
            scale: p.action_scale,
            kp: p.kp,
            kd: p.kd,
            obs,
            buf: vec![0.0; policy.n_in],
            last: vec![0.0; m],
            max: [p.max_vx, p.max_vy, p.max_yaw],
            max_step: p.max_joint_vel / r.rate_hz as f32,
            decim: r.rate_hz / p.hz,
            tick: 0,
            target: [0.0; MAX_JOINTS],
            policy,
        })
    }

    /// 拼输入，算一次，更新关节的目标。
    fn step(&mut self, s: &Sensed, cmd: [f32; 3]) {
        let mut k = 0;
        let g = s.imu.gravity();
        for o in &self.obs {
            match o {
                Obs::LinVel => put3(&mut self.buf, &mut k, s.imu.lin_vel),
                Obs::AngVel => put3(&mut self.buf, &mut k, s.imu.gyro),
                Obs::Gravity => put3(&mut self.buf, &mut k, g),
                Obs::Command => put3(&mut self.buf, &mut k, cmd),
                Obs::JointPos => {
                    for (i, j) in self.map.iter().enumerate() {
                        self.buf[k] = s.joints[*j].q - self.default[i];
                        k += 1;
                    }
                }
                Obs::JointVel => {
                    for j in &self.map {
                        self.buf[k] = s.joints[*j].dq;
                        k += 1;
                    }
                }
                Obs::LastAction => {
                    self.buf[k..k + self.last.len()].copy_from_slice(&self.last);
                    k += self.last.len();
                }
            }
        }
        let a = self.policy.run(&self.buf);
        self.last.copy_from_slice(a);
        for (i, j) in self.map.iter().enumerate() {
            self.target[*j] = self.default[i] + self.scale * self.last[i];
        }
    }
}

fn put3(buf: &mut [f32], k: &mut usize, v: [f32; 3]) {
    buf[*k..*k + 3].copy_from_slice(&v);
    *k += 3;
}

/// 一拍最多出几件事。
pub const MAX_EVENTS: usize = 8;

pub struct Controller {
    n: usize,
    kp: [f32; MAX_JOINTS],
    kd: [f32; MAX_JOINTS],
    damp_kd: f32,
    max_step: f32,
    max_vel: f32,
    /// 机器人配置里的速度上限。`max_vel` 是它乘上系统的百分比。
    robot_vel: f32,
    lo: [f32; MAX_JOINTS],
    hi: [f32; MAX_JOINTS],
    max_tilt: f32,
    safe: u8,
    poses: Vec<([f32; MAX_JOINTS], f32)>,
    dt: f32,

    mode: Mode,
    cmd_q: [f32; MAX_JOINTS],
    target: [f32; MAX_JOINTS],
    started: bool,
    halted: bool,
    lost: bool,
    fallen: bool,
    events: [Option<Event>; MAX_EVENTS],
    walker: Option<Walker>,
    /// 系统的速度上限，0 到 1。走路的命令乘上它。
    pct: f32,
}

fn arr(v: &[f32]) -> [f32; MAX_JOINTS] {
    let mut a = [0.0; MAX_JOINTS];
    a[..v.len()].copy_from_slice(v);
    a
}

impl Controller {
    /// 开机时放软。分配只在这里做。
    pub fn new(r: &Robot) -> Self {
        let dt = 1.0 / r.rate_hz as f32;
        Controller {
            n: r.joints.len(),
            kp: arr(&r.kp),
            kd: arr(&r.kd),
            damp_kd: r.damp_kd,
            max_step: r.max_vel * dt * SPEED_DEFAULT as f32 / 100.0,
            max_vel: r.max_vel * SPEED_DEFAULT as f32 / 100.0,
            robot_vel: r.max_vel,
            lo: arr(&r.lo),
            hi: arr(&r.hi),
            max_tilt: r.max_tilt_deg,
            safe: r.pose(&r.safe).unwrap_or(0),
            poses: r.poses.iter().map(|p| (arr(&p.q), p.secs)).collect(),
            dt,
            mode: Mode::Limp,
            cmd_q: [0.0; MAX_JOINTS],
            target: [0.0; MAX_JOINTS],
            started: false,
            halted: false,
            lost: false,
            fallen: false,
            events: [None; MAX_EVENTS],
            walker: None,
            pct: SPEED_DEFAULT as f32 / 100.0,
        }
    }

    /// 接上走路的策略。
    pub fn with_walker(mut self, w: Walker) -> Self {
        self.walker = Some(w);
        self
    }

    /// 现在的状态，跟着心跳报。
    pub fn state(&self) -> State {
        if self.fallen {
            State::Fault
        } else if self.lost {
            State::Safe
        } else if self.halted {
            State::Halted
        } else {
            State::Ready
        }
    }

    /// 是不是放软着。
    pub fn limp(&self) -> bool {
        matches!(self.mode, Mode::Limp)
    }

    /// 这一拍出的事。
    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.iter().flatten().copied()
    }

    fn emit(&mut self, e: Event) {
        if let Some(slot) = self.events.iter_mut().find(|s| s.is_none()) {
            *slot = Some(e);
        }
    }

    /// 没做完的「做什么」报出错。
    fn drop_task(&mut self, note: &'static str) {
        if let Mode::Move { id, .. } | Mode::Walk { id, .. } = self.mode {
            if id != 0 {
                self.emit(Event::Progress { id, progress: Progress::Failed, note });
            }
        }
    }

    /// 走路的命令：限在策略的最大值里，再乘系统的速度上限。
    fn walk_cmd(&self, v: [f32; 3]) -> [f32; 3] {
        let max = self.walker.as_ref().map(|w| w.max).unwrap_or([0.0; 3]);
        [0, 1, 2].map(|i| v[i].clamp(-max[i], max[i]) * self.pct)
    }

    /// 走着的时候停下：命令变零，原地站稳。
    fn walk_stop(&mut self) {
        if let Mode::Walk { cmd, id, left, .. } = &mut self.mode {
            *cmd = [0.0; 3];
            *id = 0;
            *left = f32::INFINITY;
        }
    }

    fn start_move(&mut self, pose: u8, id: u32) {
        let (to, secs) = self.poses[pose as usize];
        let from = self.cmd_q;
        let far = (0..self.n).map(|i| (to[i] - from[i]).abs()).fold(0.0, f32::max);
        // 平滑的曲线中间最快，是平均速度的 1.5 倍。
        let dur = secs.max(1.5 * far / self.max_vel).max(self.dt);
        self.mode = Mode::Move { from, to: pose, t: 0.0, dur, id };
    }

    /// 算一拍。`out` 的前 n 个是每个电机的命令。
    pub fn tick(&mut self, s: &Sensed, inputs: &[Input], out: &mut [Cmd; MAX_JOINTS]) {
        self.events = [None; MAX_EVENTS];
        let n = self.n;
        if !self.started {
            self.started = true;
            for i in 0..n {
                self.cmd_q[i] = s.joints[i].q;
            }
        }
        // 放软的时候，命令跟着现在的样子走：再用力时从现在开始，不会跳。
        if self.limp() {
            for i in 0..n {
                self.cmd_q[i] = s.joints[i].q.clamp(self.lo[i], self.hi[i]);
            }
        }

        for input in inputs {
            match *input {
                Input::Task { id, pose } => {
                    if self.lost {
                        self.emit(Event::Progress { id, progress: Progress::Refused, note: "no heartbeat from the runtime" });
                        continue;
                    }
                    self.drop_task("a new task replaced it");
                    self.halted = false;
                    self.fallen = false;
                    self.emit(Event::Progress { id, progress: Progress::Accepted, note: "" });
                    self.start_move(pose, id);
                }
                Input::Halt => {
                    self.drop_task("everything is stopped");
                    self.halted = true;
                    if matches!(self.mode, Mode::Walk { .. }) {
                        self.walk_stop();
                    } else if !self.limp() {
                        self.mode = Mode::Hold;
                    }
                    self.emit(Event::Halted);
                }
                Input::Walk { id, vx, vy, yaw, secs } => {
                    let why = if self.lost {
                        Some("no heartbeat from the runtime")
                    } else if self.walker.is_none() {
                        Some("the robot configuration has no walking policy")
                    } else if self.limp() || self.fallen {
                        Some("stand up first")
                    } else {
                        None
                    };
                    if let Some(note) = why {
                        self.emit(Event::Progress { id, progress: Progress::Refused, note });
                        continue;
                    }
                    self.drop_task("a new task replaced it");
                    self.halted = false;
                    self.emit(Event::Progress { id, progress: Progress::Accepted, note: "" });
                    let cmd = self.walk_cmd([vx, vy, yaw]);
                    let left = if secs > 0.0 { secs } else { f32::INFINITY };
                    if !matches!(self.mode, Mode::Walk { .. }) {
                        if let Some(w) = self.walker.as_mut() {
                            w.last.iter_mut().for_each(|x| *x = 0.0);
                            w.tick = 0;
                            w.target = self.cmd_q;
                        }
                    }
                    self.mode = Mode::Walk { id, cmd, left, then_safe: -1.0 };
                }
                Input::Target { q } => {
                    if self.halted || self.fallen || self.lost {
                        continue;
                    }
                    if !matches!(self.mode, Mode::Stream) {
                        self.drop_task("a target replaced it");
                    }
                    self.target = q;
                    self.mode = Mode::Stream;
                }
                Input::Lost => {
                    if !self.lost {
                        self.lost = true;
                        self.drop_task("the heartbeat from the runtime stopped");
                        if matches!(self.mode, Mode::Walk { .. }) {
                            self.walk_stop();
                            if let Mode::Walk { then_safe, .. } = &mut self.mode {
                                *then_safe = 1.0;
                            }
                        } else if !self.limp() {
                            self.start_move(self.safe, 0);
                        }
                    }
                }
                Input::Back => self.lost = false,
                Input::Speed { pct } => {
                    let pct = pct.clamp(1, 100) as f32 / 100.0;
                    self.pct = pct;
                    self.max_vel = self.robot_vel * pct;
                    self.max_step = self.max_vel * self.dt;
                }
            }
        }

        if !self.limp() && s.imu.tilt_deg() > self.max_tilt {
            self.drop_task("it fell");
            self.fallen = true;
            self.mode = Mode::Limp;
        }

        let mut goal = self.cmd_q;
        let (mut max_step, mut kp, mut kd) = (self.max_step, self.kp, self.kd);
        // 走着：走够了秒数就报做完、原地站；心跳断了，等一秒再去安全姿势。
        if let Mode::Walk { mut id, mut cmd, mut left, mut then_safe } = self.mode {
            left -= self.dt;
            if left <= 0.0 {
                if id != 0 {
                    self.emit(Event::Progress { id, progress: Progress::Done, note: "" });
                }
                (cmd, id, left) = ([0.0; 3], 0, f32::INFINITY);
            }
            let mut go_safe = false;
            if then_safe >= 0.0 {
                then_safe -= self.dt;
                go_safe = then_safe < 0.0;
            }
            self.mode = Mode::Walk { id, cmd, left, then_safe };
            if go_safe {
                self.start_move(self.safe, 0);
            }
        }
        match &mut self.mode {
            Mode::Limp => {
                for (i, o) in out.iter_mut().enumerate().take(n) {
                    *o = Cmd { q: s.joints[i].q, dq: 0.0, kp: 0.0, kd: self.damp_kd, tau: 0.0 };
                }
                return;
            }
            Mode::Move { from, to, t, dur, id } => {
                *t += self.dt;
                let x = (*t / *dur).min(1.0);
                let k = x * x * (3.0 - 2.0 * x);
                let to_q = self.poses[*to as usize].0;
                for i in 0..n {
                    goal[i] = from[i] + (to_q[i] - from[i]) * k;
                }
                if x >= 1.0 {
                    let id = *id;
                    self.mode = if id == 0 { Mode::Limp } else { Mode::Hold };
                    if id != 0 {
                        self.emit(Event::Progress { id, progress: Progress::Done, note: "" });
                    }
                }
            }
            Mode::Hold => {}
            Mode::Stream => goal = self.target,
            Mode::Walk { cmd, .. } => {
                let cmd = *cmd;
                if let Some(w) = self.walker.as_mut() {
                    if w.tick % w.decim == 0 {
                        w.step(s, cmd);
                    }
                    w.tick = w.tick.wrapping_add(1);
                    goal = w.target;
                    max_step = w.max_step;
                    kp = [w.kp; MAX_JOINTS];
                    kd = [w.kd; MAX_JOINTS];
                }
            }
        }
        for i in 0..n {
            let step = (goal[i] - self.cmd_q[i]).clamp(-max_step, max_step);
            self.cmd_q[i] = (self.cmd_q[i] + step).clamp(self.lo[i], self.hi[i]);
            out[i] = Cmd { q: self.cmd_q[i], dq: 0.0, kp: kp[i], kd: kd[i], tau: 0.0 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::robot::TWO;

    struct Rig {
        c: Controller,
        s: Sensed,
        out: [Cmd; MAX_JOINTS],
        seen: Vec<Event>,
    }

    impl Rig {
        /// 速度上限给满，下面的数好算。
        fn new() -> Self {
            let mut r = Rig { c: Controller::new(&Robot::parse(TWO).unwrap()), s: Sensed::default(), out: [Cmd::default(); MAX_JOINTS], seen: vec![] };
            r.step(&[Input::Speed { pct: 100 }]);
            r
        }
        /// 走一拍。关节照命令到位（电机理想）。
        fn step(&mut self, inputs: &[Input]) {
            self.c.tick(&self.s, inputs, &mut self.out);
            self.seen.extend(self.c.events());
            for i in 0..2 {
                if self.out[i].kp > 0.0 {
                    self.s.joints[i].q = self.out[i].q;
                }
            }
        }
        fn run(&mut self, ticks: usize) {
            for _ in 0..ticks {
                self.step(&[]);
            }
        }
        fn q(&self) -> [f32; 2] {
            [self.s.joints[0].q, self.s.joints[1].q]
        }
    }

    fn target(a: f32, b: f32) -> Input {
        let mut q = [0.0; MAX_JOINTS];
        q[0] = a;
        q[1] = b;
        Input::Target { q }
    }

    #[test]
    fn starts_limp_and_goes_to_a_pose() {
        let mut r = Rig::new();
        r.step(&[]);
        assert!(r.c.limp());
        assert_eq!(r.out[0].kp, 0.0);
        r.step(&[Input::Task { id: 7, pose: 0 }]);
        assert_eq!(r.seen, vec![Event::Progress { id: 7, progress: Progress::Accepted, note: "" }]);
        // 第二个关节要走 1 弧度，速度上限 2：至少 0.75 秒，就是 75 拍。
        r.run(70);
        assert!(r.q()[1] < 1.0, "还没到");
        r.run(10);
        assert_eq!(r.q(), [0.5, 1.0]);
        assert!(r.seen.contains(&Event::Progress { id: 7, progress: Progress::Done, note: "" }));
    }

    #[test]
    fn targets_are_speed_and_range_limited() {
        let mut r = Rig::new();
        r.step(&[Input::Task { id: 1, pose: 1 }]);
        r.step(&[target(5.0, -5.0)]);
        // 一拍最多 0.02 弧度。
        assert!((r.q()[0] - 0.02).abs() < 1e-6, "{:?}", r.q());
        r.run(200);
        assert_eq!(r.q(), [1.0, -2.0], "到了范围的边就停");
    }

    #[test]
    fn system_speed_limit_scales_the_robot_limit() {
        let mut r = Rig::new();
        r.step(&[Input::Task { id: 1, pose: 1 }, Input::Speed { pct: 50 }]);
        r.step(&[target(5.0, 0.0)]);
        // 速度上限 2 的一半，一拍最多 0.01 弧度。
        assert!((r.q()[0] - 0.01).abs() < 1e-6, "{:?}", r.q());
        // 没收到过上限时是一半。
        let mut c = Controller::new(&Robot::parse(TWO).unwrap());
        let mut out = [Cmd::default(); MAX_JOINTS];
        let s = Sensed::default();
        c.tick(&s, &[Input::Task { id: 1, pose: 1 }], &mut out);
        c.tick(&s, &[target(5.0, 0.0)], &mut out);
        assert!((out[0].q - 0.01).abs() < 1e-6, "{}", out[0].q);
    }

    #[test]
    fn halt_holds_and_ignores_targets_until_a_task() {
        let mut r = Rig::new();
        r.step(&[Input::Task { id: 1, pose: 0 }]);
        r.run(20);
        let at = r.q();
        r.step(&[Input::Halt]);
        assert!(r.seen.contains(&Event::Progress { id: 1, progress: Progress::Failed, note: "everything is stopped" }));
        assert!(r.seen.contains(&Event::Halted));
        assert_eq!(r.c.state(), State::Halted);
        r.step(&[target(-1.0, -1.0)]);
        r.run(50);
        assert_eq!(r.q(), at, "停着不动");
        r.step(&[Input::Task { id: 2, pose: 0 }]);
        assert_eq!(r.c.state(), State::Ready);
        r.run(100);
        assert_eq!(r.q(), [0.5, 1.0]);
    }

    #[test]
    fn lost_runtime_goes_to_the_safe_pose_then_limp() {
        let mut r = Rig::new();
        r.step(&[Input::Task { id: 1, pose: 0 }]);
        r.run(100);
        r.step(&[Input::Lost]);
        assert_eq!(r.c.state(), State::Safe);
        r.step(&[Input::Task { id: 2, pose: 0 }]);
        assert!(r.seen.contains(&Event::Progress { id: 2, progress: Progress::Refused, note: "no heartbeat from the runtime" }));
        r.run(100);
        assert_eq!(r.q(), [0.0, 0.0]);
        assert!(r.c.limp());
        r.step(&[Input::Back]);
        assert_eq!(r.c.state(), State::Ready);
        assert!(r.c.limp(), "回来了也不自己动，等「做什么」");
    }

    #[test]
    fn falling_goes_limp() {
        let mut r = Rig::new();
        r.step(&[Input::Task { id: 1, pose: 0 }]);
        r.run(10);
        // 绕 x 轴转 90°。
        let h = std::f32::consts::FRAC_1_SQRT_2;
        r.s.imu.quat = [h, h, 0.0, 0.0];
        r.step(&[]);
        assert!(r.c.limp());
        assert_eq!(r.c.state(), State::Fault);
        assert!(r.seen.contains(&Event::Progress { id: 1, progress: Progress::Failed, note: "it fell" }));
        r.step(&[target(0.1, 0.1)]);
        assert!(r.c.limp(), "摔了不理「目标」");
    }

    #[test]
    fn tilt() {
        assert!(Imu::default().tilt_deg() < 0.01);
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let imu = Imu { quat: [h, 0.0, h, 0.0], ..Imu::default() };
        assert!((imu.tilt_deg() - 90.0).abs() < 0.01);
    }
}
