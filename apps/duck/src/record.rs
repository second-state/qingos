//! 每个舵机的记录，照 Microduck 的 vet book（robotd/src/vetbook.rs）：用力多久、转了多少圈、最热几度、
//! 60°C 以上待了多久、报过哪些错。存在 app 自己的数据里（`servos.json`），重启还在。
//!
//! 按关节记。舵机没有出厂编号，换了一个同号的看不出来。只有改号（`duck.servo_id`）改成鸭子的号那一下，
//! 才知道这个关节换了新舵机：旧的记录收起来，重新记。Microduck 也是这样。
//! 只有累计的数，没有按时间的曲线。Microduck 还记电流，我们的 MCU 不读电流，不记。

use crate::wire::{Health, JOINTS, SERVO_IDS};
use serde::{Deserialize, Serialize};

/// 多久存一次（周期，50 Hz）：一分钟。有变化才存。
const SAVE_TICKS: u32 = 3000;
/// 60°C 以上算热，和调参里 hot_c 的默认一样（鸭子在这个温度先坐下歇着）。调参改了这里不跟着改：记录要前后能比。
const HOT_C: u8 = 60;
/// 一个关节最多留几份换下来的记录。
const RETIRED_MAX: usize = 10;
/// 热了这么久（秒）就提一句。数照 Microduck。
const WARM_S: u32 = 600;

/// 舵机回话里的错误字节（飞特 STS，和卸载条件同一套位）：1 编码器、2 过热、3 过流、5 过载。0 是电压，电池低时一直亮，不记。
const TRIP_BITS: [(u8, &str); 4] = [(1, "编码器"), (2, "过热"), (3, "过流"), (5, "过载")];

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Wear {
    /// 用力的时间（秒）。
    pub torqued_s: f64,
    /// 关节转过的角度加起来（弧度）。
    pub travel_rad: f64,
    pub hottest_c: u8,
    /// 60°C 以上待了多久（秒）。
    pub hot_s: u32,
    /// 每种错报过几次（TRIP_BITS 的顺序）。一次是这个位从没亮到亮。
    pub trips: [u32; 4],
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Retired {
    pub since: i64,
    pub until: i64,
    pub wear: Wear,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Servo {
    pub id: u8,
    /// 从什么时候开始记（Unix 秒）。
    pub since: i64,
    pub wear: Wear,
    #[serde(default)]
    pub retired: Vec<Retired>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Records {
    pub servos: Vec<Servo>,
    #[serde(skip)]
    dirty: bool,
    #[serde(skip)]
    ticks: u32,
    #[serde(skip)]
    prev: Option<[f32; JOINTS]>,
    #[serde(skip)]
    last_err: [u8; JOINTS],
}

impl Records {
    pub fn new(now: i64) -> Records {
        let servos = SERVO_IDS.iter().map(|&id| Servo { id, since: now, wear: Wear::default(), retired: vec![] }).collect();
        Records { servos, dirty: true, ticks: 0, prev: None, last_err: [0; JOINTS] }
    }

    /// 读存着的。读不懂、关节对不上回 Err：调用的人把旧文件挪开，重新记。
    pub fn load(bytes: &[u8]) -> Result<Records, String> {
        let r: Records = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if r.servos.len() != JOINTS || r.servos.iter().zip(SERVO_IDS).any(|(s, id)| s.id != id) {
            return Err("关节和舵机号对不上".into());
        }
        Ok(r)
    }

    /// 每个周期调一次：用着力就加时间和转过的角度。
    pub fn step(&mut self, on: bool, q: &[f32; JOINTS], dt: f32) {
        self.ticks = self.ticks.saturating_add(1);
        if !on {
            self.prev = None;
            return;
        }
        for (j, s) in self.servos.iter_mut().enumerate() {
            s.wear.torqued_s += dt as f64;
            if let Some(p) = self.prev {
                let d = (q[j] - p[j]).abs();
                if d.is_finite() {
                    s.wear.travel_rad += d as f64;
                }
            }
        }
        self.prev = Some(*q);
        self.dirty = true;
    }

    /// 一秒一帧的体况：最热几度、热了多久、新亮的错。没回话的舵机（温度是 0）不算。
    pub fn health(&mut self, h: &Health) {
        for (j, s) in self.servos.iter_mut().enumerate() {
            let t = h.temp_c[j];
            if t == 0 {
                continue;
            }
            s.wear.hottest_c = s.wear.hottest_c.max(t);
            if t >= HOT_C {
                s.wear.hot_s += 1;
            }
            let new = h.err[j] & !self.last_err[j];
            for (k, (bit, _)) in TRIP_BITS.iter().enumerate() {
                if new & (1 << bit) != 0 {
                    s.wear.trips[k] += 1;
                }
            }
            self.last_err[j] = h.err[j];
        }
        self.dirty = true;
    }

    /// 这个关节换了新舵机：旧的记录收起来，重新记。返回一句给日志。
    pub fn swap(&mut self, joint: usize, now: i64) -> String {
        let s = &mut self.servos[joint];
        let old = std::mem::take(&mut s.wear);
        let say = format!("{} 号换了新舵机，记录重新开始。旧的用力 {:.1} 小时，报错 {} 次", s.id, old.torqued_s / 3600.0, old.trips.iter().sum::<u32>());
        s.retired.push(Retired { since: s.since, until: now, wear: old });
        if s.retired.len() > RETIRED_MAX {
            s.retired.remove(0);
        }
        s.since = now;
        self.last_err[joint] = 0;
        self.dirty = true;
        self.ticks = SAVE_TICKS;
        say
    }

    /// 到点了、有变化：返回要存的字节。
    pub fn due(&mut self) -> Option<Vec<u8>> {
        if self.ticks < SAVE_TICKS || !self.dirty {
            return None;
        }
        self.ticks = 0;
        self.dirty = false;
        serde_json::to_vec(self).ok()
    }

    /// 给人看：每个舵机一行，加一句结论（照 Microduck 的两条：报过错建议检查，热了十分钟以上提一句）。
    pub fn report(&self) -> (serde_json::Value, String) {
        let rows: Vec<_> = self
            .servos
            .iter()
            .map(|s| {
                let w = &s.wear;
                let trips: serde_json::Map<_, _> =
                    TRIP_BITS.iter().zip(w.trips).filter(|(_, n)| *n > 0).map(|((_, name), n)| (name.to_string(), serde_json::json!(n))).collect();
                serde_json::json!({
                    "servo": s.id, "since": s.since, "torqued_h": (w.torqued_s / 360.0).round() / 10.0,
                    "turns": (w.travel_rad / std::f64::consts::TAU * 10.0).round() / 10.0,
                    "hottest_c": w.hottest_c, "hot_s": w.hot_s, "trips": trips, "swaps": s.retired.len(),
                })
            })
            .collect();
        let tripped: Vec<String> = self.servos.iter().filter(|s| s.wear.trips.iter().any(|&n| n > 0)).map(|s| s.id.to_string()).collect();
        let warm = self.servos.iter().filter(|s| s.wear.hot_s > WARM_S).count();
        let most = self.servos.iter().map(|s| s.wear.torqued_s).fold(0.0, f64::max);
        let most = if most >= 3600.0 { format!("{:.1} 小时", most / 3600.0) } else if most >= 60.0 { format!("{:.0} 分钟", most / 60.0) } else { format!("{most:.0} 秒") };
        let say = if !tripped.is_empty() {
            format!("{} 号舵机报过错，建议检查", tripped.join("、"))
        } else if warm > 0 {
            format!("{warm} 个舵机常常发热（60°C 以上过了十分钟）")
        } else {
            format!("15 个舵机都好，用力最久的 {most}")
        };
        (serde_json::json!({ "servos": rows, "verdict": say }), say)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_save_and_swap() {
        let mut r = Records::new(100);
        assert!(r.due().is_none(), "不到一分钟不存");
        let q0 = [0.0; JOINTS];
        let mut q1 = [0.0; JOINTS];
        q1[3] = 0.5;
        r.step(true, &q0, 0.02);
        r.step(true, &q1, 0.02);
        r.step(false, &q0, 0.02);
        r.step(true, &q0, 0.02);
        assert!((r.servos[3].wear.torqued_s - 0.06).abs() < 1e-6, "放松的那个周期不算");
        assert!((r.servos[3].wear.travel_rad - 0.5).abs() < 1e-6, "放松以后不接着算转过的角度");
        let mut h = Health { temp_c: [40; JOINTS], volt_dv: [80; JOINTS], err: [0; JOINTS] };
        h.temp_c[2] = 62;
        h.err[2] = 1 << 2 | 1;
        r.health(&h);
        r.health(&h);
        assert_eq!(r.servos[2].wear.trips, [0, 1, 0, 0], "亮着不算第二次，电压的位不记");
        assert_eq!((r.servos[2].wear.hottest_c, r.servos[2].wear.hot_s), (62, 2));
        assert_eq!(r.report().1, "12 号舵机报过错，建议检查");
        for _ in 0..SAVE_TICKS {
            r.step(false, &q0, 0.02);
        }
        let saved = r.due().expect("一分钟到了");
        assert!(r.due().is_none(), "没变化不再存");
        let back = Records::load(&saved).unwrap();
        assert_eq!(back.servos, r.servos);
        assert!(Records::load(b"{").is_err());
        assert!(Records::load(br#"{"servos":[]}"#).is_err(), "关节对不上");
        let say = r.swap(2, 200);
        assert!(say.starts_with("12 号换了新舵机"), "{say}");
        assert_eq!(r.servos[2].wear, Wear::default());
        assert_eq!((r.servos[2].since, r.servos[2].retired[0].until, r.servos[2].retired[0].wear.hot_s), (200, 200, 2));
        assert!(r.due().is_some(), "换了舵机马上存");
        assert_eq!(r.report().1, "15 个舵机都好，用力最久的 0 秒");
    }
}
