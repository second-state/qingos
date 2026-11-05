//! 行为层：没人管的时候自己东张西望、打盹；开了闲逛，还自己走几步。2026-11-05 dragon 要的。
//!
//! 东张西望照 Microduck 的 idle_head：隔一两秒挑个地方看，缓缓转过去，停一会儿；越久没人管，看得越慢、越小。
//! 再久一点就坐下打盹：头垂下来，慢慢一起一伏。闲逛是 Microduck 没做的：站着时隔一阵原地转一转、往前挪一点。
//! 闲逛默认开（调参 `wander_s` 是 30，2026-11-06 dragon 定的），说「别乱跑」关。前后各有一个测距，只往前走。斜着走到桌边，躯干离边最近约 10 厘米（仿真里）。
//! 走到边上由 control.rs 掉头（`guard_edge`）。
//!
//! 这里只出主意：头往哪看、该不该坐下、走一小段。现在能不能做由 control.rs 定：
//! 有人要它动、摇杆推着、摔了、被拿着、电不够、太热，都不算「没人管」。

use crate::control::DT;
use crate::tune::Tune;

/// 头从交给人到交给行为层（或者反过来）要几秒。
const FADE_S: f32 = 1.0;
/// 打盹时头垂多低（上下 -1 到 1，负的是低头），一起一伏多大、几秒一次。
const NAP_PITCH: f32 = -0.6;
const NAP_BREATH: f32 = 0.06;
const NAP_BREATH_S: f32 = 4.0;
/// 东张西望：左右最多看多远、上下多远（-1 到 1）。刚开始的样子，越久越小。
const LOOK_YAW: f32 = 0.8;
const LOOK_PITCH: f32 = 0.3;
/// 过多少秒，看的幅度和快慢降到一半。
const CALM_S: f32 = 60.0;
/// 闲逛：转多快（弧度/秒）、走多快（米/秒）。都比人叫的慢。
const WANDER_TURN: f32 = 0.6;
const WANDER_VX: f32 = 0.08;

/// 行为层想做的事。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want {
    Nothing,
    /// 坐下打盹。
    Sit,
    /// 走一小段：前进、横移、转向，几秒。
    Walk([f32; 3], f32),
}

pub struct Idle {
    /// 没人管了几秒。
    still: f32,
    /// 这一次东张西望开始了几秒。
    clock: f32,
    /// 头交给行为层多少，0 到 1。
    gain: f32,
    /// 一眼：从哪（左右、上下）、到哪、开始了几秒、转过去要几秒、看到几秒（clock 上的时刻）。
    from: [f32; 2],
    to: [f32; 2],
    t: f32,
    travel: f32,
    until: f32,
    /// 下一次闲逛在 clock 的第几秒。
    next_walk: f32,
    rng: u32,
    pub napping: bool,
    /// 现在这一段走是行为层要的（不算有人要它动）。
    pub wandering: bool,
}

impl Default for Idle {
    fn default() -> Idle {
        Idle { still: 0.0, clock: 0.0, gain: 0.0, from: [0.0; 2], to: [0.0; 2], t: 0.0, travel: 1.0, until: 0.0, next_walk: 0.0, rng: 0x9E37_79B9, napping: false, wandering: false }
    }
}

impl Idle {
    /// 有人管了：从头数，不打盹、不闲逛。头慢慢交回去。
    pub fn wake(&mut self) {
        self.still = 0.0;
        self.clock = 0.0;
        self.napping = false;
        self.wandering = false;
    }

    /// 一个周期。`still`：这个周期没人要它动。`standing`：站着、电够、不热，能闲逛。
    pub fn tick(&mut self, still: bool, standing: bool, k: &Tune) -> Want {
        if !still {
            self.wake();
        } else {
            self.still += DT;
        }
        let on = still && self.still >= k.idle_s;
        self.gain = (self.gain + if on { DT / FADE_S } else { -DT / FADE_S }).clamp(0.0, 1.0);
        if !on {
            return Want::Nothing;
        }
        if self.clock == 0.0 {
            self.until = 0.0;
            self.next_walk = k.wander_s * self.between(0.3, 1.0);
        }
        self.clock += DT;
        if !self.napping && self.still >= k.nap_s {
            self.napping = true;
            self.wandering = false;
            return Want::Sit;
        }
        if self.napping {
            return Want::Nothing;
        }
        self.glance();
        if k.wander_s > 0.0 && standing && !self.wandering && self.clock >= self.next_walk {
            self.next_walk = self.clock + k.wander_s * self.between(0.5, 1.5);
            self.wandering = true;
            let (twist, secs) = if self.between(0.0, 1.0) < 0.6 {
                // 原地转一转：左右随便。
                let turn = if self.between(0.0, 1.0) < 0.5 { WANDER_TURN } else { -WANDER_TURN };
                ([0.0, 0.0, turn], self.between(1.5, 3.0))
            } else {
                // 往前挪一点，边走边偏一点。只往前：往后看不见。
                ([WANDER_VX, 0.0, self.between(-0.2, 0.2)], self.between(2.0, 3.0))
            };
            return Want::Walk(twist, secs);
        }
        Want::Nothing
    }

    /// 东张西望：一眼看完了就挑下一眼。越久没人管，看得越近、转得越慢、停得越久。
    fn glance(&mut self) {
        self.t += DT;
        if self.clock < self.until {
            return;
        }
        let calm = 1.0 / (1.0 + self.clock / CALM_S);
        self.from = self.eye();
        // 多半看左右，偶尔回到中间；不看刚才那边。
        let side = if self.from[0] > 0.1 || (self.from[0] >= -0.1 && self.between(0.0, 1.0) < 0.5) { -1.0 } else { 1.0 };
        self.to = if self.between(0.0, 1.0) < 0.2 {
            [0.0, 0.0]
        } else {
            [side * LOOK_YAW * calm * self.between(0.4, 1.0), LOOK_PITCH * calm * self.between(-1.0, 1.0)]
        };
        self.t = 0.0;
        self.travel = self.between(0.6, 1.0) / calm.sqrt();
        self.until = self.clock + self.travel + self.between(1.0, 3.0) / calm;
    }

    /// 眼睛现在看哪（左右、上下），不算交接。
    fn eye(&self) -> [f32; 2] {
        if self.napping {
            let breath = NAP_BREATH * (self.clock * std::f32::consts::TAU / NAP_BREATH_S).sin();
            return [0.0, NAP_PITCH + breath];
        }
        // 先慢后快再慢（ease-in-ease-out）。
        let u = (self.t / self.travel).clamp(0.0, 1.0);
        let s = 0.5 - 0.5 * (std::f32::consts::PI * u).cos();
        [self.from[0] + s * (self.to[0] - self.from[0]), self.from[1] + s * (self.to[1] - self.from[1])]
    }

    /// 头往哪看：人给的（左右、上下）和行为层的按交接的进度混起来。
    pub fn head(&self, asked: [f32; 2]) -> [f32; 2] {
        let e = self.eye();
        [asked[0] * (1.0 - self.gain) + e[0] * self.gain, asked[1] * (1.0 - self.gain) + e[1] * self.gain]
    }

    /// 现况里给人看：在打盹、在闲逛、在东张西望；有人管时是 None。
    pub fn mood(&self) -> Option<&'static str> {
        if self.gain == 0.0 && !self.napping {
            None
        } else if self.napping {
            Some("打盹")
        } else if self.wandering {
            Some("闲逛")
        } else {
            Some("东张西望")
        }
    }

    /// lo 到 hi 之间的一个数（xorshift）。
    fn between(&mut self, lo: f32, hi: f32) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        lo + (hi - lo) * (self.rng as f32 / u32::MAX as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(idle: &mut Idle, secs: f32, still: bool, standing: bool, k: &Tune) -> Vec<Want> {
        (0..(secs / DT) as usize).map(|_| idle.tick(still, standing, k)).filter(|w| *w != Want::Nothing).collect()
    }

    #[test]
    fn looks_around_then_naps_and_any_command_wakes_it() {
        let mut k = Tune::default();
        k.wander_s = 0.0;
        let mut idle = Idle::default();
        assert!(run(&mut idle, k.idle_s - 1.0, true, true, &k).is_empty());
        assert_eq!(idle.mood(), None, "没到时候不动");
        let mut yaws = vec![];
        for _ in 0..(20.0 / DT) as usize {
            assert_eq!(idle.tick(true, true, &k), Want::Nothing, "闲逛关着：不走");
            yaws.push(idle.head([0.0, 0.0])[0]);
        }
        assert_eq!(idle.mood(), Some("东张西望"));
        assert!(yaws.iter().any(|y| *y > 0.2) && yaws.iter().any(|y| *y < -0.2), "左右都看了");
        assert!(yaws.windows(2).all(|w| (w[1] - w[0]).abs() < 0.05), "头不猛地一跳");
        let wants = run(&mut idle, k.nap_s, true, true, &k);
        assert_eq!(wants, vec![Want::Sit], "到点坐下打盹，只叫一次");
        assert_eq!(idle.mood(), Some("打盹"));
        assert!(idle.head([0.0, 0.0])[1] < -0.4, "打盹低着头");
        idle.tick(false, true, &k);
        assert_eq!(idle.mood(), Some("东张西望"), "头还在交回去");
        assert!(!idle.napping);
        run(&mut idle, FADE_S, false, true, &k);
        assert_eq!((idle.mood(), idle.head([0.5, 0.0])), (None, [0.5, 0.0]), "交回去了：头听人的");
    }

    #[test]
    fn wanders_only_when_switched_on_and_standing() {
        let mut k = Tune::default();
        k.wander_s = 10.0;
        let mut idle = Idle::default();
        assert!(run(&mut idle, 60.0, true, false, &k).iter().all(|w| matches!(w, Want::Nothing)), "坐着、电不够不闲逛");
        idle.wake();
        let walks: Vec<_> = run(&mut idle, 40.0, true, true, &k);
        assert_eq!(walks.len(), 1, "上一段没走完不叫下一段：{walks:?}");
        let Want::Walk(tw, secs) = walks[0] else { panic!() };
        assert!(tw[0] >= 0.0 && tw[0] <= WANDER_VX && tw[2].abs() <= WANDER_TURN && (1.5..=3.0).contains(&secs), "慢、只往前、一小段：{tw:?} {secs}");
        idle.wandering = false;
        assert!(!run(&mut idle, 20.0, true, true, &k).is_empty(), "走完了隔一阵再走");
    }
}
