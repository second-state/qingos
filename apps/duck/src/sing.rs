//! 唱歌：几只鸭子一起唱（照 Microduck 的 chorale）。2026-11-06 dragon 要的。
//!
//! 歌是一串音（MIDI 音高、几拍），用鸭子自己的声音唱（sound.rs 的 `Voice::note`），整首合成一段 WAV 交给系统放。
//! 每首歌的调是定的：几只鸭子一起唱才在一个调上。音色各是各的。
//! 一起唱靠两个数：`at` 是一起开始的时刻（Unix 秒），`part` 是第几声部。《两只老虎》是轮唱，第 k 声部晚 2k−2 小节进。
//! 别的歌声部都唱旋律。谁去叫每只鸭子唱、给同一个 `at`，这里不管（几台设备之间的事还没做）。
//! Microduck 的鸭子之间用 BLE 对拍子；这里靠各自的钟（联网对过时），差几十毫秒。

use crate::sound::{self, Voice, RATE};

/// 一首歌。
pub struct Song {
    pub name: &'static str,
    /// 一拍几秒。
    beat_s: f32,
    /// 整首移几个半音：放到鸭子的嗓子里（大约 G4 到 A5）。
    shift: i32,
    /// 轮唱：第 k 声部晚几拍进。0 是不轮唱。
    round_beats: f32,
    /// 音：MIDI 音高（0 是休止）、几拍。
    notes: &'static [(u8, f32)],
}

/// 《两只老虎》（法国童谣 Frère Jacques，公有领域）：C 大调，轮唱。
const TIGERS: &[(u8, f32)] = &[
    (60, 1.0), (62, 1.0), (64, 1.0), (60, 1.0), (60, 1.0), (62, 1.0), (64, 1.0), (60, 1.0),
    (64, 1.0), (65, 1.0), (67, 2.0), (64, 1.0), (65, 1.0), (67, 2.0),
    (67, 0.5), (69, 0.5), (67, 0.5), (65, 0.5), (64, 1.0), (60, 1.0), (67, 0.5), (69, 0.5), (67, 0.5), (65, 0.5), (64, 1.0), (60, 1.0),
    (60, 1.0), (55, 1.0), (60, 2.0), (60, 1.0), (55, 1.0), (60, 2.0),
];

/// 《小星星》（法国民歌，公有领域）：C 大调。
const STAR: &[(u8, f32)] = &[
    (60, 1.0), (60, 1.0), (67, 1.0), (67, 1.0), (69, 1.0), (69, 1.0), (67, 2.0),
    (65, 1.0), (65, 1.0), (64, 1.0), (64, 1.0), (62, 1.0), (62, 1.0), (60, 2.0),
    (67, 1.0), (67, 1.0), (65, 1.0), (65, 1.0), (64, 1.0), (64, 1.0), (62, 2.0),
    (67, 1.0), (67, 1.0), (65, 1.0), (65, 1.0), (64, 1.0), (64, 1.0), (62, 2.0),
    (60, 1.0), (60, 1.0), (67, 1.0), (67, 1.0), (69, 1.0), (69, 1.0), (67, 2.0),
    (65, 1.0), (65, 1.0), (64, 1.0), (64, 1.0), (62, 1.0), (62, 1.0), (60, 2.0),
];

/// 《生日快乐》（Happy Birthday to You，美国 2016 年起公有领域）：C 大调，三拍子。
const BIRTHDAY: &[(u8, f32)] = &[
    (67, 0.75), (67, 0.25), (69, 1.0), (67, 1.0), (72, 1.0), (71, 2.0),
    (67, 0.75), (67, 0.25), (69, 1.0), (67, 1.0), (74, 1.0), (72, 2.0),
    (67, 0.75), (67, 0.25), (79, 1.0), (76, 1.0), (72, 1.0), (71, 1.0), (69, 2.0),
    (77, 0.75), (77, 0.25), (76, 1.0), (72, 1.0), (74, 1.0), (72, 2.0),
];

pub const SONGS: &[Song] = &[
    Song { name: "两只老虎", beat_s: 0.5, shift: 12, round_beats: 8.0, notes: TIGERS },
    Song { name: "小星星", beat_s: 0.5, shift: 12, round_beats: 0.0, notes: STAR },
    Song { name: "生日快乐", beat_s: 0.6, shift: 0, round_beats: 0.0, notes: BIRTHDAY },
];

/// 轮唱最多几个声部。
pub const PARTS: u8 = 4;

impl Song {
    pub fn find(name: &str) -> Option<&'static Song> {
        SONGS.iter().find(|s| s.name == name)
    }

    pub fn names() -> String {
        SONGS.iter().map(|s| s.name).collect::<Vec<_>>().join("、")
    }

    /// 第 `part` 声部（从 1 数）比第一声部晚几秒进。不轮唱的都是 0。
    pub fn lead_in(&self, part: u8) -> f32 {
        (part.max(1) - 1) as f32 * self.round_beats * self.beat_s
    }

    /// 唱一遍多少秒。
    pub fn secs(&self) -> f32 {
        self.notes.iter().map(|n| n.1).sum::<f32>() * self.beat_s
    }

    /// 嘴什么时候张开：每个音从第几秒到第几秒（从唱第一个音算）。
    pub fn mouth(&self) -> Vec<(f32, f32)> {
        let mut t = 0.0;
        let mut out = vec![];
        for (m, beats) in self.notes {
            let d = beats * self.beat_s;
            if *m != 0 {
                out.push((t, t + d * 0.8));
            }
            t += d;
        }
        out
    }

    /// 用这只鸭子的声音唱一遍，整段 WAV。每个音唱八成，留两成换气。
    pub fn render(&self, v: &Voice) -> Vec<u8> {
        let mut pcm = Vec::with_capacity((self.secs() * RATE as f32) as usize + 1);
        for (m, beats) in self.notes {
            let d = beats * self.beat_s;
            if *m == 0 {
                sound::rest(&mut pcm, d);
                continue;
            }
            let hz = 440.0 * 2f32.powf((*m as i32 + self.shift - 69) as f32 / 12.0);
            v.note(&mut pcm, hz, d * 0.8, 1.0);
            sound::rest(&mut pcm, d * 0.2);
        }
        sound::wav(&pcm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_fit_the_voice_and_the_thirty_second_limit() {
        for s in SONGS {
            assert!(s.secs() < 30.0, "{} 唱 {} 秒，系统只放 30 秒（ADR 0027）", s.name, s.secs());
            let (lo, hi) = s.notes.iter().filter(|n| n.0 != 0).fold((u8::MAX, 0), |(lo, hi), n| (lo.min(n.0), hi.max(n.0)));
            let hz = |m: u8| 440.0 * 2f32.powf((m as i32 + s.shift - 69) as f32 / 12.0);
            assert!(hz(lo) > 370.0 && hz(hi) < 900.0, "{} 在鸭子的嗓子里：{:.0} 到 {:.0} 赫兹", s.name, hz(lo), hz(hi));
            let w = s.render(&Voice::new(5, sound::Style::Quack));
            let secs = (w.len() - 44) as f32 / 2.0 / RATE as f32;
            assert!((secs - s.secs()).abs() < 0.05, "{}：{secs} 秒", s.name);
            assert_eq!(s.mouth().len(), s.notes.len(), "一个音张一次嘴");
        }
        assert_eq!(Song::find("两只老虎").unwrap().secs(), 16.0);
    }

    #[test]
    fn the_round_comes_in_two_bars_apart_and_ducks_share_the_key() {
        let t = Song::find("两只老虎").unwrap();
        assert_eq!([t.lead_in(1), t.lead_in(2), t.lead_in(4)], [0.0, 4.0, 12.0]);
        assert_eq!(Song::find("小星星").unwrap().lead_in(3), 0.0, "不轮唱的一起进");
        // 两只鸭子唱的音高一样、声音不一样。
        let (a, b) = (t.render(&Voice::new(1, sound::Style::Beep)), t.render(&Voice::new(2, sound::Style::Quack)));
        assert_eq!(a.len(), b.len());
        assert_ne!(a, b);
    }
}
