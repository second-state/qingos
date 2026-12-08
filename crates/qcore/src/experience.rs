//! 经历和整理（ADR 0075、0076）。
//!
//! 经历：系统自己记的几件事，什么时候有人走近、走开、有人和设备说话。只记时间和这几句固定的话，
//! 不记人说了什么。模型不写这张表。agent 包写了 `[memory] experience = true` 才记。
//! 真删：每天一次，删掉忘了很久的记忆和旧的经历（`Store::sweep`）。所有产品都做。
//! 整理：每天一次，没人用设备时让系统 agent 整理记忆。agent 包写了 `[memory] tidy = true` 才做。

use crate::bus::{Bus, Event};
use crate::store::Store;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const NEAR: &str = "有人走近了";
pub const AWAY: &str = "人走开了";
pub const TALKED: &str = "有人和设备说话";

/// 隔这么久再说话才算新的一次。
const TALK_GAP: Duration = Duration::from_secs(600);
/// 这么久没人用设备才整理。
const TIDY_IDLE: Duration = Duration::from_secs(1800);
/// 几点以后才整理：设备整夜开着就在凌晨做；白天才开机的，开机后第一次没人用时做。
const TIDY_FROM_HOUR: u32 = 3;

/// 上次哪天真删、哪天整理（设置里）。
const SWEPT: &str = "memory.swept";
const TIDIED: &str = "memory.tidied";

/// 现在该不该整理。
fn tidy_due(now: chrono::NaiveDateTime, tidied: Option<&str>, idle: Duration) -> bool {
    use chrono::Timelike;
    now.hour() >= TIDY_FROM_HOUR && tidied != Some(now.format("%Y-%m-%d").to_string().as_str()) && idle >= TIDY_IDLE
}

pub async fn run(bus: Bus, store: Arc<Store>, experience: bool, tidy: bool) {
    let mut rx = bus.subscribe();
    let mut last_person = Instant::now();
    let mut last_talk: Option<Instant> = None;
    let seen = |what: &str| {
        if experience {
            if let Err(e) = store.experienced(what) {
                eprintln!("[memory] 经历没记上：{e:#}");
            }
        }
    };
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => break,
        };
        if crate::inner::is_person(&ev) {
            last_person = Instant::now();
        }
        match ev {
            Event::Near(on) => seen(if on { NEAR } else { AWAY }),
            Event::Request(_) => {
                if last_talk.is_none_or(|t| t.elapsed() >= TALK_GAP) {
                    seen(TALKED);
                }
                last_talk = Some(Instant::now());
            }
            // 走表只在时钟对准以后才有：按错的日期删东西会删错。
            Event::Tick(at) => {
                let Ok(now) = chrono::DateTime::parse_from_rfc3339(&at).map(|t| t.naive_local()) else { continue };
                let day = now.format("%Y-%m-%d").to_string();
                if store.setting(SWEPT).ok().flatten().as_deref() != Some(day.as_str()) {
                    match store.sweep(now) {
                        Ok((0, 0)) => {}
                        Ok((facts, seen)) => eprintln!("[memory] 真删了 {facts} 条记忆、{seen} 条经历"),
                        Err(e) => eprintln!("[memory] 真删没成：{e:#}"),
                    }
                    let _ = store.set_setting(SWEPT, &day);
                }
                if tidy && tidy_due(now, store.setting(TIDIED).ok().flatten().as_deref(), last_person.elapsed()) {
                    // 先记下再发：整理到一半断电，今天不再来一遍。
                    let _ = store.set_setting(TIDIED, &day);
                    bus.emit(Event::Tidy);
                }
            }
            Event::Quit => break,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> chrono::NaiveDateTime {
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn tidy_once_a_day_when_nobody_is_around() {
        let idle = Duration::from_secs(3600);
        assert!(!tidy_due(at("2026-12-08 02:59"), None, idle), "三点以前不做");
        assert!(tidy_due(at("2026-12-08 03:00"), None, idle));
        assert!(tidy_due(at("2026-12-08 09:30"), Some("2026-12-07"), idle), "白天才开机的也做");
        assert!(!tidy_due(at("2026-12-08 09:30"), Some("2026-12-08"), idle), "今天做过了");
        assert!(!tidy_due(at("2026-12-08 03:00"), None, Duration::from_secs(60)), "刚有人用过");
    }

    /// 走近、走开、说话各记一条；连着说的几句只算一次；没开就不记。每天真删一次。
    #[tokio::test]
    async fn writes_experiences_and_sweeps_daily() {
        for on in [true, false] {
            let (bus, store) = (Bus::new(), Arc::new(Store::in_memory().unwrap()));
            store.experienced_at("2020-01-01 08:00:00", NEAR).unwrap();
            let task = tokio::spawn(run(bus.clone(), store.clone(), on, false));
            tokio::task::yield_now().await;
            for ev in [Event::Near(true), Event::Request("开灯".into()), Event::Request("关灯".into()), Event::Near(false)] {
                bus.emit(ev);
            }
            bus.emit(Event::Tick(chrono::Local::now().to_rfc3339()));
            bus.emit(Event::Quit);
            task.await.unwrap();
            let got: Vec<String> = store.experiences("2000-01-01 00:00:00", 10).unwrap().into_iter().map(|e| e.1).collect();
            if on {
                assert_eq!(got, [NEAR, TALKED, AWAY]);
            } else {
                assert!(got.is_empty(), "没开不记；2020 年的那条被真删了");
            }
            assert!(store.setting(SWEPT).unwrap().is_some());
        }
    }
}
