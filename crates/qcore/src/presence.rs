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
    pub fn blink(&self, what: impl Into<String>) {
        self.bus.emit(Event::Blink(what.into()));
    }

    pub fn say(&self, text: impl Into<String>) {
        let text = text.into();
        if !text.trim().is_empty() {
            self.bus.emit(Event::Say(text));
        }
    }

    /// 需要人决定：灯变“问”，把问话卡发出去，再把问题说出来。
    pub fn ask(&self, card: crate::card::Card) {
        self.bus.emit(Event::Ring(RingState::NeedsYou));
        self.bus.emit(Event::Ask(card.spoken.clone()));
        self.bus.emit(Event::Card(card));
    }

    /// 一张卡：能力给人看的结果。先发卡，再把它念出来。
    pub fn card(&self, card: crate::card::Card) {
        let spoken = card.spoken.clone();
        let sound = card.sound.clone();
        self.bus.emit(Event::Card(card));
        if let Some(s) = sound.filter(|_| !spoken.trim().is_empty()) {
            self.bus.emit(Event::Sound(s));
        }
        self.say(spoken);
    }

    /// app 推的卡再发一次：等按键的时候守门人替大脑读着总线，推卡攒下了，等完放回去，大脑按节奏放。
    pub fn repush(&self, card: crate::card::Card) {
        self.bus.emit(Event::Pushed(card));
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
