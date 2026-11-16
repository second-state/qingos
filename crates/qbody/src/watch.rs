//! 看对面的心跳（docs/adr/0049）。不碰钟：现在几点由调的人给，运行时和运动进程都能用。

use std::time::{Duration, Instant};

/// 心跳的变化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// 第一次收到心跳，或者断了以后又收到。
    Came,
    /// 超过时限没收到心跳。只报一次，直到又收到。
    Lost,
}

/// 看一个对面的心跳：多久没收到算断了。
#[derive(Debug, Clone)]
pub struct Watch {
    lost: Duration,
    last: Option<Instant>,
    alive: bool,
}

impl Watch {
    pub fn new(lost: Duration) -> Self {
        Watch { lost, last: None, alive: false }
    }

    /// 收到一个心跳。
    pub fn beat(&mut self, now: Instant) -> Option<Change> {
        self.last = Some(now);
        (!std::mem::replace(&mut self.alive, true)).then_some(Change::Came)
    }

    /// 看一眼到没到时限。从来没收到过心跳时不报：那是还没连上，不是断了。
    pub fn check(&mut self, now: Instant) -> Option<Change> {
        let last = self.last?;
        if self.alive && now.saturating_duration_since(last) > self.lost {
            self.alive = false;
            return Some(Change::Lost);
        }
        None
    }

    /// 多久没心跳算断了。
    pub fn lost(&self) -> Duration {
        self.lost
    }

    /// 现在有没有心跳。
    pub fn alive(&self) -> bool {
        self.alive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_once_then_came_back() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut w = Watch::new(ms(100));
        assert_eq!(w.check(t0 + ms(500)), None, "没连上过不算断");
        assert_eq!(w.beat(t0), Some(Change::Came));
        assert_eq!(w.beat(t0 + ms(50)), None);
        assert_eq!(w.check(t0 + ms(150)), None, "正好 100 毫秒还不算");
        assert_eq!(w.check(t0 + ms(151)), Some(Change::Lost));
        assert_eq!(w.check(t0 + ms(400)), None, "只报一次");
        assert!(!w.alive());
        assert_eq!(w.beat(t0 + ms(410)), Some(Change::Came));
        assert!(w.alive());
    }
}
