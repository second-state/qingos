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

    /// 一段回答先说出来的一句：后面还有。
    pub fn say_part(&self, text: impl Into<String>) {
        self.bus.emit(Event::SayPart(text.into()));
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

/// 试音用的一秒 440 Hz：16 kHz、单声道、16 位的 WAV，头尾各 20 毫秒渐入渐出，不咔哒。
pub fn beep_wav() -> Vec<u8> {
    const RATE: u32 = 16_000;
    let n = RATE as usize;
    let fade = RATE as usize / 50;
    let mut pcm = Vec::with_capacity(n * 2);
    for i in 0..n {
        let env = (i.min(n - 1 - i) as f32 / fade as f32).min(1.0);
        let v = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / RATE as f32).sin() * 0.3 * env;
        pcm.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
    }
    wav(RATE, &pcm)
}

/// 几个音连着，每个 0.2 秒（没屏的设备报结果：升上去是成了，降下来是没成）。
pub fn tones_wav(hz: &[f32]) -> Vec<u8> {
    const RATE: u32 = 16_000;
    let n = RATE as usize / 5;
    let fade = RATE as usize / 100;
    let mut pcm = Vec::with_capacity(n * 2 * hz.len());
    for f in hz {
        for i in 0..n {
            let env = (i.min(n - 1 - i) as f32 / fade as f32).min(1.0);
            let v = (2.0 * std::f32::consts::PI * f * i as f32 / RATE as f32).sin() * 0.3 * env;
            pcm.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
        }
    }
    wav(RATE, &pcm)
}

/// 16 位单声道 PCM 包成 WAV。
fn wav(rate: u32, pcm: &[u8]) -> Vec<u8> {
    let mut w = Vec::with_capacity(44 + pcm.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // 单声道
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    w.extend_from_slice(pcm);
    w
}
