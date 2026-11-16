//! 控制（ADR 0050）：每一拍从传感器和命令算出每个电机的命令。不分配内存，不碰钟，不读写文件。
//!
//! 电机驱动器自己做 PD：力 = kp ×（q − 现在）+ kd ×（dq − 现在的转速）+ tau。
//! 这里每一拍给它 q、kp、kd。安全的几条在这里再查一遍，不靠命令对：
//! - 关节的目标不超出 lo、hi，每拍变化不超过速度上限。
//! - 身体歪过 `max_tilt_deg` 就放软，等下一个「做什么」。
//! - 全部停下就停在现在的样子，不理「目标」，等下一个「做什么」。
//! - 收不到运行时的心跳，慢慢去 `safe` 那个姿势，到了放软。

use crate::robot::{Robot, MAX_JOINTS};
use qbody::{Progress, State};

/// 一个关节现在的样子。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Joint {
    pub q: f32,
    pub dq: f32,
    pub tau: f32,
}

/// 姿态传感器：四元数（w、x、y、z），角速度，加速度。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Imu {
    pub quat: [f32; 4],
    pub gyro: [f32; 3],
    pub acc: [f32; 3],
}

impl Default for Imu {
    fn default() -> Self {
        Imu { quat: [1.0, 0.0, 0.0, 0.0], gyro: [0.0; 3], acc: [0.0, 0.0, 9.81] }
    }
}

impl Imu {
    /// 身体歪了多少度：身体的上方和竖直方向的夹角。
    pub fn tilt_deg(&self) -> f32 {
        let [_, x, y, _] = self.quat;
        (1.0 - 2.0 * (x * x + y * y)).clamp(-1.0, 1.0).acos().to_degrees()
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
        }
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
        if let Mode::Move { id, .. } = self.mode {
            if id != 0 {
                self.emit(Event::Progress { id, progress: Progress::Failed, note });
            }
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
                        self.emit(Event::Progress { id, progress: Progress::Refused, note: "运行时的心跳断着" });
                        continue;
                    }
                    self.drop_task("换成了新的「做什么」");
                    self.halted = false;
                    self.fallen = false;
                    self.emit(Event::Progress { id, progress: Progress::Accepted, note: "" });
                    self.start_move(pose, id);
                }
                Input::Halt => {
                    self.drop_task("全部停下了");
                    self.halted = true;
                    if !self.limp() {
                        self.mode = Mode::Hold;
                    }
                    self.emit(Event::Halted);
                }
                Input::Target { q } => {
                    if self.halted || self.fallen || self.lost {
                        continue;
                    }
                    if !matches!(self.mode, Mode::Stream) {
                        self.drop_task("换成了「目标」");
                    }
                    self.target = q;
                    self.mode = Mode::Stream;
                }
                Input::Lost => {
                    if !self.lost {
                        self.lost = true;
                        self.drop_task("运行时的心跳断了");
                        if !self.limp() {
                            self.start_move(self.safe, 0);
                        }
                    }
                }
                Input::Back => self.lost = false,
                Input::Speed { pct } => {
                    let pct = pct.clamp(1, 100) as f32 / 100.0;
                    self.max_vel = self.robot_vel * pct;
                    self.max_step = self.max_vel * self.dt;
                }
            }
        }

        if !self.limp() && s.imu.tilt_deg() > self.max_tilt {
            self.drop_task("摔了");
            self.fallen = true;
            self.mode = Mode::Limp;
        }

        let mut goal = self.cmd_q;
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
        }
        for i in 0..n {
            let step = (goal[i] - self.cmd_q[i]).clamp(-self.max_step, self.max_step);
            self.cmd_q[i] = (self.cmd_q[i] + step).clamp(self.lo[i], self.hi[i]);
            out[i] = Cmd { q: self.cmd_q[i], dq: 0.0, kp: self.kp[i], kd: self.kd[i], tau: 0.0 };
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
        assert!(r.seen.contains(&Event::Progress { id: 1, progress: Progress::Failed, note: "全部停下了" }));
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
        assert!(r.seen.contains(&Event::Progress { id: 2, progress: Progress::Refused, note: "运行时的心跳断着" }));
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
        assert!(r.seen.contains(&Event::Progress { id: 1, progress: Progress::Failed, note: "摔了" }));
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
