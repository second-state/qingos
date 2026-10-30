//! 通话（docs/adr/0019）：对方的声音排着放，麦克风的声音消掉回声再交出去。
//!
//! 线上的格式：16 kHz、单声道、16 位小端，一帧 20 ms（[`FRAME`] 个样本，640 字节）。
//! 这里只管声音，不管网络：qing 把网上来的帧交给 [`Call::far_in`]，把 [`Call::near_in`] 吐出来的帧发出去。
//!
//! - 放的一头：每要一帧调 [`Call::next_far`]。网上来的帧先攒几帧再放（网络时快时慢），攒太多丢旧的（不然越说越晚）。
//!   放出去的同一帧交给回声消除当参考：它知道喇叭放了什么。
//! - 录的一头：麦克风的样本喂 [`Call::near_in`]，切成帧，过回声消除。喇叭到麦克风的延迟由回声消除自己估。
//! - 回声消除用 `sonora`（WebRTC AEC3 的纯 Rust 移植），10 ms 一块。

use crate::SAMPLE_RATE;
use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};
use std::collections::VecDeque;

/// 线上一帧的样本数：20 ms。
pub const FRAME: usize = 320;
/// 回声消除一块的样本数：10 ms。
const AEC_BLOCK: usize = 160;
/// 攒够几帧才开始放：60 ms。
const PRIME: usize = 3;
/// 排着的超过这么多帧就丢旧的，丢到 [`PRIME`]：200 ms。
const MAX_QUEUED: usize = 10;

pub struct Call {
    apm: AudioProcessing,
    /// 对方的帧，排着等放。
    far: VecDeque<Vec<f32>>,
    /// 攒够了，在放。空了就回到攒。
    playing: bool,
    /// 麦克风的样本，还没凑够一帧的。
    near: Vec<f32>,
    /// 静音：照样出帧，帧里全是 0。对方的声音照放。
    pub muted: bool,
}

impl Default for Call {
    fn default() -> Self {
        Self::new()
    }
}

impl Call {
    pub fn new() -> Self {
        let config = Config {
            echo_canceller: Some(EchoCanceller {
                // 默认会先滤掉低频；人声的低频要留着，交出去的声音自然些。
                enforce_high_pass_filtering: false,
                ..Default::default()
            }),
            ..Default::default()
        };
        let sc = StreamConfig::new(SAMPLE_RATE, 1);
        let apm = AudioProcessing::builder()
            .config(config)
            .capture_config(sc)
            .render_config(sc)
            .build();
        Call {
            apm,
            far: VecDeque::new(),
            playing: false,
            near: Vec::new(),
            muted: false,
        }
    }

    /// 网上来的一帧。长度不对的不要。
    pub fn far_in(&mut self, frame: &[u8]) {
        if frame.len() != FRAME * 2 {
            return;
        }
        self.far.push_back(decode(frame));
        if self.far.len() > MAX_QUEUED {
            let extra = self.far.len() - PRIME;
            self.far.drain(..extra);
        }
    }

    /// 喇叭要放的下一帧（16 kHz）。没有就是静音。
    pub fn next_far(&mut self) -> Vec<f32> {
        if !self.playing && self.far.len() >= PRIME {
            self.playing = true;
        }
        let frame = match self.far.pop_front() {
            Some(f) if self.playing => f,
            other => {
                // 还在攒，或者放空了：放静音，空了重新攒。
                if let Some(f) = other {
                    self.far.push_front(f);
                }
                self.playing = false;
                vec![0.0; FRAME]
            }
        };
        let mut scratch = [0.0f32; AEC_BLOCK];
        for block in frame.chunks(AEC_BLOCK) {
            // 参考信号进不去只是这一块消得差一点，不停。
            let _ = self.apm.process_render_f32(&[block], &mut [&mut scratch]);
        }
        frame
    }

    /// 麦克风的样本（16 kHz）。回凑够的帧，已经消了回声，可以直接发。
    pub fn near_in(&mut self, samples: &[f32]) -> Vec<Vec<u8>> {
        self.near.extend_from_slice(samples);
        let n = self.near.len() / FRAME * FRAME;
        let mut out = Vec::with_capacity(n / FRAME);
        let mut clean = vec![0.0f32; FRAME];
        for raw in self.near[..n].chunks(FRAME) {
            for (a, b) in raw.chunks(AEC_BLOCK).zip(clean.chunks_mut(AEC_BLOCK)) {
                if self.apm.process_capture_f32(&[a], &mut [b]).is_err() {
                    b.copy_from_slice(a);
                }
            }
            if self.muted {
                clean.fill(0.0);
            }
            out.push(encode(&clean));
        }
        self.near.drain(..n);
        out
    }

    /// 排着等放的帧数。
    pub fn queued(&self) -> usize {
        self.far.len()
    }
}

fn decode(frame: &[u8]) -> Vec<f32> {
    frame
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b) as f32 / 32768.0)
        .collect()
}

fn encode(samples: &[f32]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|&s| ((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_of(v: i16) -> Vec<u8> {
        encode(&vec![v as f32 / 32768.0; FRAME])
    }

    fn level(f: &[f32]) -> i16 {
        (f[0] * 32768.0).round() as i16
    }

    #[test]
    fn waits_for_a_few_frames_before_playing() {
        let mut c = Call::new();
        c.far_in(&frame_of(100));
        c.far_in(&frame_of(200));
        assert_eq!(level(&c.next_far()), 0, "两帧还不放");
        assert_eq!(c.queued(), 2);
        c.far_in(&frame_of(300));
        assert_eq!(level(&c.next_far()), 100, "三帧了，按顺序放");
        assert_eq!(level(&c.next_far()), 200);
        assert_eq!(level(&c.next_far()), 300);
        assert_eq!(level(&c.next_far()), 0, "放空了是静音");
        c.far_in(&frame_of(400));
        assert_eq!(level(&c.next_far()), 0, "空过一次，重新攒");
    }

    #[test]
    fn drops_old_frames_when_too_many_queue_up() {
        let mut c = Call::new();
        for i in 1..=11 {
            c.far_in(&frame_of(i * 10));
        }
        assert_eq!(c.queued(), PRIME, "超过 200 ms 丢到 60 ms");
        assert_eq!(level(&c.next_far()), 90, "留下最新的");
    }

    #[test]
    fn ignores_frames_of_the_wrong_size() {
        let mut c = Call::new();
        c.far_in(&[0u8; 100]);
        assert_eq!(c.queued(), 0);
    }

    #[test]
    fn cuts_the_mic_into_frames_and_keeps_the_rest() {
        let mut c = Call::new();
        assert!(
            c.near_in(&vec![0.0; 500]).len() == 1,
            "500 个样本是一帧，留 180"
        );
        let out = c.near_in(&vec![0.0; 140]);
        assert_eq!(out.len(), 1, "180 + 140 = 一帧");
        assert_eq!(out[0].len(), FRAME * 2);
    }

    #[test]
    fn muted_sends_silent_frames() {
        let mut c = Call::new();
        c.muted = true;
        let speech = Speech::new(7).take(FRAME * 10);
        for f in c.near_in(&speech) {
            assert!(f.iter().all(|&b| b == 0));
        }
    }

    /// 合成回声：对方的声音从喇叭出来，延迟 40 ms、小一半，加上这边的人声进麦克风。
    /// 只有回声时要压下去 20 dB 以上；只有这边说话时声音要留着。
    #[test]
    fn cancels_a_synthetic_echo_and_keeps_the_near_voice() {
        let secs = |s: f32| (s * SAMPLE_RATE as f32) as usize;
        let delay = secs(0.04);
        let mut c = Call::new();
        let mut far = Speech::new(1);
        let mut near_voice = Speech::new(2);
        let mut played: Vec<f32> = vec![0.0; delay];
        let (mut mic_power, mut out_power) = ([0.0f64; 2], [0.0f64; 2]);
        let total = secs(16.0) / FRAME;
        for i in 0..total {
            let t = i * FRAME;
            // 0–12 秒对方说话（回声）；12–16 秒对方不说，这边说。
            let far_talks = t < secs(12.0);
            let f = if far_talks {
                far.take(FRAME)
            } else {
                vec![0.0; FRAME]
            };
            c.far_in(&encode(&f));
            played.extend(c.next_far());
            let echo: Vec<f32> = played[t..t + FRAME].iter().map(|s| s * 0.5).collect();
            let near: Vec<f32> = if far_talks {
                vec![0.0; FRAME]
            } else {
                near_voice.take(FRAME)
            };
            let mic: Vec<f32> = echo.iter().zip(&near).map(|(a, b)| a + b).collect();
            let out = decode(&c.near_in(&mic).concat());
            // 前 5 秒滤波器在收敛，不算；对方停了以后的 0.5 秒尾巴也不算。
            let seg = if (secs(5.0)..secs(12.0)).contains(&t) {
                0
            } else if t >= secs(12.5) {
                1
            } else {
                continue;
            };
            mic_power[seg] += power(&mic);
            out_power[seg] += power(&out);
        }
        let erle = 10.0 * (mic_power[0] / out_power[0]).log10();
        let kept = 10.0 * (out_power[1] / mic_power[1]).log10();
        assert!(erle > 20.0, "回声只压下去 {erle:.1} dB");
        assert!(kept > -3.0, "这边的声音小了 {:.1} dB", -kept);
    }

    fn power(s: &[f32]) -> f64 {
        s.iter().map(|&x| (x as f64) * (x as f64)).sum()
    }

    /// 像人声的合成信号：基频慢慢变的几个谐波，按音节一开一合，带一点噪声。固定的种子，每次一样。
    struct Speech {
        seed: u32,
        n: usize,
        phase: f32,
    }

    impl Speech {
        fn new(seed: u32) -> Self {
            Speech {
                seed,
                n: 0,
                phase: 0.0,
            }
        }

        fn noise(&mut self) -> f32 {
            self.seed = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            (self.seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        }

        fn take(&mut self, len: usize) -> Vec<f32> {
            (0..len)
                .map(|_| {
                    let t = self.n as f32 / SAMPLE_RATE as f32;
                    self.n += 1;
                    let pitch = 140.0 + 40.0 * (t * 0.7 + self.seed as f32 % 3.0).sin();
                    self.phase += std::f32::consts::TAU * pitch / SAMPLE_RATE as f32;
                    let voiced: f32 = (1..=8)
                        .map(|k| (self.phase * k as f32).sin() / k as f32)
                        .sum();
                    let syllable = (t * 4.0 * std::f32::consts::PI).sin().max(0.0);
                    0.15 * syllable * (voiced + 0.1 * self.noise())
                })
                .collect()
        }
    }
}
