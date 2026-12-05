//! 插话（ADR 0024）：设备在说话，人开口了。麦克风的声音先消掉回声，剩下的够响、够长，就是人在说。
//!
//! - 放的一头（音箱线程）：写进声卡的每一段，同样的 16 kHz 样本交给 [`Far::push`]，没话说时交静音。回声消除拿它当参考。
//! - 录的一头（主线程）：麦克风的样本过 [`Barge::clean`]，吐出消过回声的样本，给耳朵断句。
//!   设备在说话时，消过的声音连着响过 [`HEARD_SECS`]，就是人插话了。
//! - 回声消除用 `sonora`，和通话一样（docs/adr/0019）。喇叭到麦克风的延迟它自己估。
//!   刚开始它还没估准，消得不干净：放过 [`WARM_SECS`] 的声音以前不判插话。

use crate::SAMPLE_RATE;
use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// 回声消除一块的样本数：10 ms。
const BLOCK: usize = 160;
/// 判断响不响的一帧：20 ms。
const FRAME: usize = 320;
/// 连着响多久算人插话（秒）。比耳朵的开口长一点：消剩的回声偶尔响一下，不算。
pub const HEARD_SECS: f32 = 0.3;
/// 放过多少秒有声音的参考，回声消除才算估准了。
pub const WARM_SECS: f32 = 1.0;
/// 插话以后交给耳朵的那一段有多长（秒）：判出插话要 0.3 秒，往前多带一点，开头的字不掉。
const RECENT_SECS: f32 = 0.6;
/// 参考攒得太多（主线程卡住了），丢旧的：2 秒。
const MAX_FAR: usize = SAMPLE_RATE as usize * 2;

/// 喇叭放出去的声音，音箱线程往里放，主线程拿走。
#[derive(Clone, Default)]
pub struct Far(Arc<Mutex<VecDeque<f32>>>);

impl Far {
    /// 写进声卡的一段（16 kHz，乘过音量）。
    pub fn push(&self, samples: &[f32]) {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        q.extend(samples.iter().copied());
        if q.len() > MAX_FAR {
            let extra = q.len() - MAX_FAR;
            q.drain(..extra);
        }
    }

    fn take(&self) -> Vec<f32> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect()
    }
}

pub struct Barge {
    apm: AudioProcessing,
    far: Far,
    /// 参考里还没凑够一块的。
    far_rest: Vec<f32>,
    /// 麦克风里还没凑够一块的。
    near_rest: Vec<f32>,
    /// 判响不响还没凑够一帧的（消过回声的）。
    frame: Vec<f32>,
    /// 最近消过回声的一小段：插话时交给耳朵。
    recent: VecDeque<f32>,
    /// 放过多少有声音的参考样本。
    warm: u64,
    /// 连着响了多少样本。
    loud_run: u64,
    /// 多响算有人说话（RMS），和耳朵用同一个门限。
    threshold: f32,
}

impl Barge {
    /// 改门限（控制台调麦克风时）。
    pub fn set_threshold(&mut self, t: f32) {
        self.threshold = t;
    }

    pub fn new(far: Far, threshold: f32) -> Self {
        let config = Config {
            echo_canceller: Some(EchoCanceller { enforce_high_pass_filtering: false, ..Default::default() }),
            ..Default::default()
        };
        let sc = StreamConfig::new(SAMPLE_RATE, 1);
        let apm = AudioProcessing::builder().config(config).capture_config(sc).render_config(sc).build();
        Barge { apm, far, far_rest: Vec::new(), near_rest: Vec::new(), frame: Vec::new(), recent: VecDeque::new(), warm: 0, loud_run: 0, threshold }
    }

    /// 麦克风的一段（16 kHz）。先把这期间放出去的参考喂进去，再消回声。
    /// 回消过回声的样本（凑够 10 ms 才吐，最多晚 10 ms），和设备在说话时人是不是插话了。
    pub fn clean(&mut self, samples: &[f32], speaking: bool) -> (Vec<f32>, bool) {
        self.far_rest.extend(self.far.take());
        let n = self.far_rest.len() / BLOCK * BLOCK;
        let mut scratch = [0.0f32; BLOCK];
        for block in self.far_rest[..n].chunks(BLOCK) {
            if block.iter().any(|s| *s != 0.0) {
                self.warm += BLOCK as u64;
            }
            // 参考进不去只是这一块消得差一点，不停。
            let _ = self.apm.process_render_f32(&[block], &mut [&mut scratch]);
        }
        self.far_rest.drain(..n);

        self.near_rest.extend_from_slice(samples);
        let n = self.near_rest.len() / BLOCK * BLOCK;
        let mut out = vec![0.0f32; n];
        for (a, b) in self.near_rest[..n].chunks(BLOCK).zip(out.chunks_mut(BLOCK)) {
            if self.apm.process_capture_f32(&[a], &mut [b]).is_err() {
                b.copy_from_slice(a);
            }
        }
        self.near_rest.drain(..n);

        let cap = (RECENT_SECS * SAMPLE_RATE as f32) as usize;
        self.recent.extend(out.iter().copied());
        while self.recent.len() > cap {
            self.recent.pop_front();
        }
        let ready = self.warm >= (WARM_SECS * SAMPLE_RATE as f32) as u64;
        let mut heard = false;
        self.frame.extend_from_slice(&out);
        let n = self.frame.len() / FRAME * FRAME;
        for f in self.frame[..n].chunks(FRAME) {
            let rms = (f.iter().map(|s| s * s).sum::<f32>() / FRAME as f32).sqrt();
            self.loud_run = if speaking && ready && rms >= self.threshold { self.loud_run + FRAME as u64 } else { 0 };
            heard |= self.loud_run >= (HEARD_SECS * SAMPLE_RATE as f32) as u64;
        }
        self.frame.drain(..n);
        if heard {
            self.loud_run = 0;
        }
        (out, heard)
    }

    /// 最近消过回声的一小段（[`RECENT_SECS`]）：插话时交给耳朵，人说的开头不掉。
    pub fn recent(&self) -> Vec<f32> {
        self.recent.iter().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一段像说话的声音：几个频率叠起来，响度一起一伏。`seed` 不同，听起来是另一个人。
    fn voice(secs: f32, seed: f32) -> Vec<f32> {
        let n = (secs * SAMPLE_RATE as f32) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                let env = 0.6 + 0.4 * (t * 3.0 * seed).sin().abs();
                let s: f32 = [1.0, 2.3, 3.7, 5.1].iter().map(|k| (t * 2.0 * std::f32::consts::PI * 180.0 * seed * k).sin() / k).sum();
                0.15 * env * s
            })
            .collect()
    }

    /// 一个房间：喇叭放 `far`，麦克风听见晚 `delay` 个样本、小一半的回声，再加上 `near`（人说的）。
    /// 一块 20 ms 地走，像声卡一样。回每一块判没判出插话。
    fn room(far: &[f32], near: &[f32], delay: usize) -> (Barge, Vec<bool>) {
        let line = Far::default();
        let mut b = Barge::new(line.clone(), 0.02);
        let mut heard = vec![];
        for (k, chunk) in far.chunks(FRAME).enumerate() {
            line.push(chunk);
            let at = k * FRAME;
            let mic: Vec<f32> = (at..at + chunk.len())
                .map(|i| {
                    let echo = if i >= delay { 0.5 * far[i - delay] } else { 0.0 };
                    echo + near.get(i).copied().unwrap_or(0.0)
                })
                .collect();
            heard.push(b.clean(&mic, true).1);
        }
        (b, heard)
    }

    #[test]
    fn own_voice_is_not_a_barge() {
        let far = voice(6.0, 1.0);
        let (_, heard) = room(&far, &[], 800);
        assert!(!heard.iter().any(|h| *h), "自己说的话被当成插话");
    }

    #[test]
    fn a_person_speaking_over_it_is_a_barge() {
        let far = voice(6.0, 1.0);
        // 前 4 秒只有回声（回声消除估准），然后人开口。
        let mut near = vec![0.0; 4 * SAMPLE_RATE as usize];
        near.extend(voice(1.0, 1.7));
        let (b, heard) = room(&far, &near, 800);
        let first = heard.iter().position(|h| *h).expect("人说话没判出插话");
        let at = first as f32 * FRAME as f32 / SAMPLE_RATE as f32;
        assert!((4.0..4.8).contains(&at), "判出来的时间不对：{at:.2} 秒");
        assert!(b.recent().len() > SAMPLE_RATE as usize / 2);
    }

    #[test]
    fn nothing_is_judged_before_the_echo_canceller_warms_up() {
        let far = vec![0.0; 2 * SAMPLE_RATE as usize];
        let near = voice(2.0, 1.7);
        let (_, heard) = room(&far, &near, 800);
        assert!(!heard.iter().any(|h| *h), "参考全是静音时也判了");
    }
}
