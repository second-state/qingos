//! 记忆的真删和整理（ADR 0075）。
//!
//! 真删：每天一次，删掉忘了很久的记忆（`Store::sweep`）。所有产品都做。
//! 整理：每天一次，没人用设备时让系统 agent 整理记忆。agent 包写了 `[memory] tidy = true` 才做。

use crate::bus::{Bus, Event};
use crate::store::Store;
use std::sync::Arc;
use std::time::{Duration, Instant};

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

pub async fn run(bus: Bus, store: Arc<Store>, tidy: bool) {
    let mut rx = bus.subscribe();
    let mut last_person = Instant::now();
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
            // 走表只在时钟对准以后才有：按错的日期删东西会删错。
            Event::Tick(at) => {
                let Ok(now) = chrono::DateTime::parse_from_rfc3339(&at).map(|t| t.naive_local()) else { continue };
                let day = now.format("%Y-%m-%d").to_string();
                if store.setting(SWEPT).ok().flatten().as_deref() != Some(day.as_str()) {
                    match store.sweep(now) {
                        Ok(0) => {}
                        Ok(n) => eprintln!("[memory] deleted {n} forgotten memories for good"),
                        Err(e) => eprintln!("[memory] cannot delete forgotten memories: {e:#}"),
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

    /// 每天真删一次：第一下走表就做，记下是哪天。
    #[tokio::test]
    async fn sweeps_on_the_first_tick_of_the_day() {
        let (bus, store) = (Bus::new(), Arc::new(Store::in_memory().unwrap()));
        store.remember("去年的出差", "user:dragon", "shared", Some("2025-01-01"), "person").unwrap();
        let task = tokio::spawn(run(bus.clone(), store.clone(), false));
        tokio::task::yield_now().await;
        bus.emit(Event::Tick(chrono::Local::now().to_rfc3339()));
        bus.emit(Event::Quit);
        task.await.unwrap();
        assert_eq!(store.setting(SWEPT).unwrap(), Some(chrono::Local::now().format("%Y-%m-%d").to_string()));
        assert_eq!(store.sweep(chrono::Local::now().naive_local()).unwrap(), 0, "已经删过了");
    }
}
