//! 一起唱（docs/adr/0029）：几只鸭子在局域网里互相叫，到同一个时刻一起唱，各唱各的声部。
//!
//! 一只当指挥（人对它说「叫大家一起唱」）：广播邀请；开着「一起唱」的鸭子回话；一秒以后指挥定座位，
//! 广播开始（哪首歌、几点开始、座位表）；各自按自己的钟到点唱。设备都用 SNTP 对时，广播晚到不要紧。
//! 包会丢：每条都发三遍（隔 0.1 秒），按指挥和轮次去重。id 是这只鸭子的声音种子。
//!
//! 这里只管谁说了什么、该发什么、该唱什么。发、收、唱、出声在 lib.rs。

use crate::sing::{Song, PARTS};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// 指挥等回话等几秒。
const GATHER_S: f32 = 1.0;
/// 定了座位以后几秒开始唱：留出广播三遍、丢了也能到的时间。
const LEAD_S: i64 = 3;
/// 每条发几遍、隔几秒。
const REPEAT: u32 = 3;
const GAP_S: f32 = 0.1;
/// 开始的时刻离自己的钟差这么多秒以上，不唱：钟没对过，或者是很久以前的包。
const SKEW_S: i64 = 10;

/// 要唱：哪首、第几声部、几点开始（Unix 秒）。
pub struct Sing {
    pub song: &'static Song,
    pub part: u8,
    pub at: i64,
}

/// 一次周期该做的：发出去的、要唱的、要不要叫一声（回邀请时应一声）。
#[derive(Default)]
pub struct Step {
    pub send: Vec<Vec<u8>>,
    pub sing: Option<Sing>,
    pub answered: bool,
    pub log: Vec<String>,
}

struct Lead {
    round: u64,
    song: &'static Song,
    t: f32,
    members: BTreeSet<u32>,
}

#[derive(Default)]
pub struct Choir {
    /// 「一起唱」开着：收邀请、跟着唱。默认关（ADR 0029）。
    pub on: bool,
    /// 这只鸭子的 id（声音种子）。0 是还没有声音，不参加。
    pub me: u32,
    lead: Option<Lead>,
    /// 回过、唱过的最后一轮：（指挥, 轮次）。
    answered: Option<(u32, u64)>,
    started: Option<(u32, u64)>,
    /// 还要再发的：（还有几秒，内容）。
    later: Vec<(f32, Vec<u8>)>,
    /// 收到、还没看的。
    inbox: Vec<Value>,
}

impl Choir {
    /// 当指挥：叫大家唱这首。`round` 用现在的 Unix 秒。
    pub fn call(&mut self, song: &'static Song, round: u64) -> Result<(), String> {
        if self.me == 0 {
            return Err("还没连上 MCU，没定声音，叫不了".into());
        }
        if self.lead.is_some() {
            return Err("正在叫，等一下".into());
        }
        let mut members = BTreeSet::new();
        members.insert(self.me);
        self.lead = Some(Lead { round, song, t: 0.0, members });
        self.say(json!({ "t": "invite", "f": self.me, "r": round, "s": song.name }));
        Ok(())
    }

    /// 不叫了（全部停下）。
    pub fn stop(&mut self) {
        self.lead = None;
        self.later.clear();
    }

    /// 局域网里收到一段。
    pub fn heard(&mut self, b: &[u8]) {
        if let Ok(v) = serde_json::from_slice::<Value>(b) {
            self.inbox.push(v);
        }
    }

    /// 发一条：现在一遍，之后每隔 GAP_S 再一遍。
    fn say(&mut self, v: Value) {
        let b = v.to_string().into_bytes();
        for i in 0..REPEAT {
            self.later.push((i as f32 * GAP_S, b.clone()));
        }
    }

    /// 一个周期。`unix` 是这只鸭子的钟。
    pub fn tick(&mut self, dt: f32, unix: i64) -> Step {
        let mut step = Step::default();
        for v in std::mem::take(&mut self.inbox) {
            self.read(&v, unix, &mut step);
        }
        if let Some(l) = &mut self.lead {
            l.t += dt;
            if l.t >= GATHER_S {
                let l = self.lead.take().unwrap();
                // 指挥第 1 声部，别的按 id 排；超过四只的从第 1 声部再排。
                let mut others: Vec<u32> = l.members.iter().copied().filter(|&m| m != self.me).collect();
                others.sort();
                let seats: Vec<(u32, u8)> = std::iter::once(self.me)
                    .chain(others)
                    .enumerate()
                    .map(|(i, id)| (id, (i as u8 % PARTS) + 1))
                    .collect();
                let at = unix + LEAD_S;
                step.log.push(format!("一起唱《{}》：{} 只，{} 秒后开始", l.song.name, seats.len(), LEAD_S));
                self.say(json!({ "t": "start", "f": self.me, "r": l.round, "s": l.song.name, "at": at, "seats": seats }));
                self.started = Some((self.me, l.round));
                step.sing = Some(Sing { song: l.song, part: 1, at });
            }
        }
        let mut keep = vec![];
        for (left, b) in std::mem::take(&mut self.later) {
            if left <= 0.0 {
                step.send.push(b);
            } else {
                keep.push((left - dt, b));
            }
        }
        self.later = keep;
        step
    }

    fn read(&mut self, v: &Value, unix: i64, step: &mut Step) {
        let (Some(from), Some(round)) = (v["f"].as_u64().map(|f| f as u32), v["r"].as_u64()) else { return };
        if from == self.me || self.me == 0 {
            return;
        }
        match v["t"].as_str() {
            Some("here") => {
                if let Some(l) = &mut self.lead {
                    if l.round == round && v["to"].as_u64() == Some(self.me as u64) {
                        l.members.insert(from);
                    }
                }
            }
            Some("invite") if self.on && self.lead.is_none() => {
                if self.answered == Some((from, round)) {
                    return;
                }
                self.answered = Some((from, round));
                step.answered = true;
                step.log.push(format!("{from} 叫大家一起唱《{}》：应了", v["s"].as_str().unwrap_or("?")));
                self.say(json!({ "t": "here", "f": self.me, "r": round, "to": from }));
            }
            Some("start") if self.on => {
                if self.started == Some((from, round)) {
                    return;
                }
                let seat = v["seats"].as_array().into_iter().flatten().find(|s| s[0].as_u64() == Some(self.me as u64));
                let (Some(part), Some(song), Some(at)) = (
                    seat.and_then(|s| s[1].as_u64()),
                    v["s"].as_str().and_then(Song::find),
                    v["at"].as_i64(),
                ) else {
                    return;
                };
                self.started = Some((from, round));
                if (at - unix).abs() > SKEW_S {
                    step.log.push(format!("一起唱的开始时刻离我的钟差 {} 秒：不唱（钟没对过？）", at - unix));
                    return;
                }
                step.log.push(format!("一起唱《{}》：我第 {part} 声部", song.name));
                step.sing = Some(Sing { song, part: part.clamp(1, PARTS as u64) as u8, at });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 几只鸭子，包互相送到（丢掉第 `drop` 遍）。跑到都定了要唱什么。
    fn run(ducks: &mut [Choir], ticks: u32, drop_first: bool) -> Vec<Option<Sing>> {
        let mut sang: Vec<Option<Sing>> = ducks.iter().map(|_| None).collect();
        let mut sent_count = 0;
        for _ in 0..ticks {
            let mut wire = vec![];
            for (i, d) in ducks.iter_mut().enumerate() {
                let s = d.tick(0.02, 1000);
                for b in s.send {
                    sent_count += 1;
                    if drop_first && sent_count % 3 == 1 {
                        continue;
                    }
                    wire.push((i, b));
                }
                if s.sing.is_some() {
                    sang[i] = s.sing;
                }
            }
            for (from, b) in wire {
                for (j, d) in ducks.iter_mut().enumerate() {
                    if j != from {
                        d.heard(&b);
                    }
                }
            }
        }
        sang
    }

    fn duck(me: u32, on: bool) -> Choir {
        Choir { me, on, ..Default::default() }
    }

    #[test]
    fn one_calls_the_ones_that_opted_in_sing_their_own_parts_at_one_time() {
        let song = Song::find("两只老虎").unwrap();
        let mut ducks = vec![duck(50, false), duck(30, true), duck(10, true), duck(20, false)];
        ducks[0].call(song, 1000).unwrap();
        assert!(ducks[0].call(song, 1000).is_err(), "叫着的时候不再叫");
        let sang = run(&mut ducks, 100, false);
        let s = |i: usize| sang[i].as_ref().map(|s| (s.song.name, s.part, s.at));
        assert_eq!(s(0), Some(("两只老虎", 1, 1003)), "指挥不用开开关，第 1 声部，3 秒后");
        assert_eq!(s(2), Some(("两只老虎", 2, 1003)), "开着的按 id 排：10 第 2 声部");
        assert_eq!(s(1), Some(("两只老虎", 3, 1003)), "30 第 3 声部");
        assert_eq!(s(3), None, "没开的不唱");
    }

    #[test]
    fn lost_packets_and_repeats_still_give_one_seat_each() {
        let song = Song::find("小星星").unwrap();
        let mut ducks = vec![duck(1, false), duck(2, true), duck(3, true)];
        ducks[0].call(song, 7).unwrap();
        let sang = run(&mut ducks, 100, true);
        assert!(sang.iter().all(|s| s.as_ref().is_some_and(|s| s.at == 1003)), "每条丢一遍，都还到了");
        let parts: Vec<u8> = sang.iter().map(|s| s.as_ref().unwrap().part).collect();
        assert_eq!(parts, vec![1, 2, 3]);
    }

    #[test]
    fn five_ducks_wrap_parts_and_a_bad_clock_does_not_sing() {
        let song = Song::find("两只老虎").unwrap();
        let mut ducks: Vec<Choir> = (1..=5).map(|i| duck(i, i != 1)).collect();
        ducks[0].call(song, 1).unwrap();
        let sang = run(&mut ducks, 100, false);
        let parts: Vec<u8> = sang.iter().map(|s| s.as_ref().unwrap().part).collect();
        assert_eq!(parts, vec![1, 2, 3, 4, 1], "第五只从第 1 声部再排");
        // 钟差太多：不唱。
        let mut d = duck(9, true);
        d.heard(json!({ "t": "start", "f": 1, "r": 1, "s": "小星星", "at": 5000, "seats": [[9, 2]] }).to_string().as_bytes());
        let s = d.tick(0.02, 1000);
        assert!(s.sing.is_none() && s.log[0].contains("钟没对过"));
        // 没声音（还没连上 MCU）：不叫、不应。
        assert!(duck(0, true).call(song, 1).is_err());
    }
}
