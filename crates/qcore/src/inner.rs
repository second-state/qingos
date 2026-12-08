//! 内部信号（ADR 0077）：设备自己的状态变了，告诉订阅了 `inner` 的 app 和 agent。
//!
//! 两种：`battery`（电量低了、又够了）、`alone`（很久没有人用设备）。只在变的时候发，不是每分钟发。
//! 它说的是设备，不是人怎么样：所以和感知信号（ADR 0070）不同，能进大脑。

use crate::bus::{Bus, Event};
use crate::config::{InnerCfg, RhythmCfg};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 读电池：(百分比, 在不在充电)。没有电池是 None。设备进程给（读 /sys 的代码在画屏那边）。
pub type Power = Arc<dyn Fn() -> Option<(u8, bool)> + Send + Sync>;

/// 电量回到「够了」要比「低了」的线高出这么多：在线上来回跳时不一直发。
const BATTERY_BACK: u8 = 5;

/// 这个事件是不是人在用设备：说话、按键、点屏、推摇杆、走近。
pub fn is_person(ev: &Event) -> bool {
    matches!(
        ev,
        Event::Request(_) | Event::Wake(_) | Event::Button(_) | Event::Touch(_) | Event::Tap { .. } | Event::Action { .. } | Event::Stick { .. } | Event::Near(true)
    )
}

/// 说给 agent 听的一句。
pub fn say(v: &Value) -> String {
    match v["what"].as_str() {
        Some("battery") if v["low"] == true => format!("设备的电量低了，还有 {}%，没在充电", v["percent"]),
        Some("battery") => "设备的电量够了".into(),
        Some("alone") => format!("已经 {} 个小时没有人用设备了", v["hours"]),
        _ => v.to_string(),
    }
}

/// 现在的状态。两个判断都是纯的，测试直接调。
#[derive(Default)]
struct State {
    low: bool,
    alone: bool,
}

impl State {
    fn battery(&mut self, cfg: &InnerCfg, power: Option<(u8, bool)>) -> Option<Value> {
        let (percent, charging) = power?;
        if !self.low && !charging && percent <= cfg.battery_low {
            self.low = true;
            return Some(json!({ "what": "battery", "low": true, "percent": percent }));
        }
        if self.low && (charging || percent >= cfg.battery_low.saturating_add(BATTERY_BACK)) {
            self.low = false;
            return Some(json!({ "what": "battery", "low": false, "percent": percent }));
        }
        None
    }

    /// `idle` 是多久没人用了。免打扰时段里不发：夜里没人用不算事。时段过了还没人，再发。
    fn alone(&mut self, cfg: &InnerCfg, idle: Duration, quiet: bool) -> Option<Value> {
        if cfg.alone_hours == 0 || self.alone || quiet || idle < Duration::from_secs(cfg.alone_hours as u64 * 3600) {
            return None;
        }
        self.alone = true;
        Some(json!({ "what": "alone", "hours": idle.as_secs() / 3600 }))
    }
}

/// 每分钟看一次（跟着走表）。时钟没对准时没有走表，也就不看。
pub async fn run(bus: Bus, power: Option<Power>, cfg: InnerCfg, rhythm: RhythmCfg) {
    let mut rx = bus.subscribe();
    let (mut st, mut last) = (State::default(), Instant::now());
    loop {
        match rx.recv().await {
            Ok(Event::Tick(_)) => {
                let quiet = rhythm.is_quiet(chrono::Local::now().time());
                let found = [st.battery(&cfg, power.as_ref().and_then(|p| p())), st.alone(&cfg, last.elapsed(), quiet)];
                for v in found.into_iter().flatten() {
                    eprintln!("[inner] {}", say(&v));
                    bus.emit(Event::Inner(v));
                }
            }
            Ok(ev) if is_person(&ev) => {
                last = Instant::now();
                st.alone = false;
            }
            Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_says_low_once_and_back_once() {
        let cfg = InnerCfg { battery_low: 20, alone_hours: 0 };
        let mut st = State::default();
        assert!(st.battery(&cfg, None).is_none(), "没有电池");
        assert!(st.battery(&cfg, Some((50, false))).is_none());
        assert!(st.battery(&cfg, Some((15, true))).is_none(), "在充电不算低");
        let v = st.battery(&cfg, Some((20, false))).unwrap();
        assert_eq!((v["low"].as_bool(), v["percent"].as_u64()), (Some(true), Some(20)));
        assert!(say(&v).contains("20%"));
        assert!(st.battery(&cfg, Some((18, false))).is_none(), "只说一次");
        assert!(st.battery(&cfg, Some((22, false))).is_none(), "在线上跳不算回来");
        assert_eq!(st.battery(&cfg, Some((19, true))).unwrap()["low"], false, "插上电了");
        assert!(st.battery(&cfg, Some((19, false))).is_some(), "拔了又低了");
        assert_eq!(st.battery(&cfg, Some((25, false))).unwrap()["low"], false);
    }

    #[test]
    fn alone_says_once_and_not_in_quiet_hours() {
        let hours = |h: u64| Duration::from_secs(h * 3600);
        let mut st = State::default();
        assert!(st.alone(&InnerCfg { battery_low: 20, alone_hours: 0 }, hours(100), false).is_none(), "没开");
        let cfg = InnerCfg { battery_low: 20, alone_hours: 4 };
        assert!(st.alone(&cfg, hours(3), false).is_none());
        assert!(st.alone(&cfg, hours(5), true).is_none(), "免打扰时段里不发");
        assert_eq!(st.alone(&cfg, hours(5), false).unwrap()["hours"], 5);
        assert!(st.alone(&cfg, hours(9), false).is_none(), "这一段只说一次");
    }

    #[test]
    fn person_events() {
        assert!(is_person(&Event::Request("开灯".into())) && is_person(&Event::Near(true)));
        assert!(!is_person(&Event::Near(false)) && !is_person(&Event::Tick(String::new())));
    }
}
