//! 表情：灯环和嘴。只发事件，谁来点灯、谁来发声是设备的事。

use crate::bus::{Bus, Event};
use crate::types::RingState;

#[derive(Clone)]
pub struct Presence {
    bus: Bus,
}

impl Presence {
    pub fn new(bus: Bus) -> Self {
        Presence { bus }
    }

    pub fn ring(&self, state: RingState) {
        self.bus.emit(Event::Ring(state));
    }

    /// 本地动作做完了：闪一下，不说话。
    pub fn blink(&self) {
        self.bus.emit(Event::Blink);
    }

    pub fn say(&self, text: impl Into<String>) {
        let text = text.into();
        if !text.trim().is_empty() {
            self.bus.emit(Event::Say(text));
        }
    }

    /// 需要人决定：灯变“问”，再把问题说出来。
    pub fn ask(&self, text: impl Into<String>) {
        self.bus.emit(Event::Ring(RingState::NeedsYou));
        self.bus.emit(Event::Ask(text.into()));
    }

    /// 关机信号再发一次：等按键的时候收到了关机，让主循环也能看到。
    pub fn quit(&self) {
        self.bus.emit(Event::Quit);
    }

    /// 账本里多了一条；有小屏的设备把它显示出来。
    pub fn acted(&self, id: i64, summary: &str) {
        self.bus.emit(Event::Acted {
            id,
            summary: summary.to_string(),
        });
    }
}
