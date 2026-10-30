//! 摸底用的测试声：`probe` 放它，`aec` 按同一张时间表量。16 kHz，单声道。
//!
//! 四段（家庭时光屏 `.scratch/voice-call/spec.md`「摸底方案」）：
//! 1. 静音：量底噪。
//! 2. 人声：量回声消除。
//! 3. 人声：人在屏前跟着说，量两边同时说。
//! 4. 人声，响一倍：量喇叭最响时。
//!
//! 第 2 段起每 10 秒一个扫频，用来算两块卡的时钟差。

#![allow(dead_code)] // 两个例子各用一部分

pub const RATE: u32 = 16_000;

pub struct Segment {
    pub name: &'static str,
    pub start: f32,
    pub end: f32,
    /// 人声的增益。
    pub gain: f32,
}

pub const SEGMENTS: &[Segment] = &[
    Segment { name: "静音", start: 0.0, end: 30.0, gain: 0.0 },
    Segment { name: "人声", start: 30.0, end: 150.0, gain: 0.5 },
    Segment { name: "两边说", start: 150.0, end: 210.0, gain: 0.5 },
    Segment { name: "最响", start: 210.0, end: 270.0, gain: 1.0 },
];

pub const CHIRP_EVERY: f32 = 10.0;
pub const CHIRP_SECS: f32 = 0.1;

pub fn total_secs() -> f32 {
    SEGMENTS.last().unwrap().end
}

/// 100 ms，300 Hz 扫到 4 kHz，两头 5 ms 渐入渐出。
pub fn chirp() -> Vec<f32> {
    let n = (CHIRP_SECS * RATE as f32) as usize;
    let (f0, f1) = (300.0f32, 4000.0f32);
    let fade = (0.005 * RATE as f32) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let phase = 2.0 * std::f32::consts::PI * (f0 * t + (f1 - f0) * t * t / (2.0 * CHIRP_SECS));
            let edge = (i.min(n - 1 - i) as f32 / fade as f32).min(1.0);
            0.5 * phase.sin() * edge
        })
        .collect()
}

/// 每个扫频从第几个样本开始：第 2 段起，每段开头加 1 秒，之后每 10 秒一个。
pub fn chirp_starts() -> Vec<usize> {
    let mut v = Vec::new();
    for s in &SEGMENTS[1..] {
        let mut t = s.start + 1.0;
        while t + CHIRP_SECS < s.end {
            v.push((t * RATE as f32) as usize);
            t += CHIRP_EVERY;
        }
    }
    v
}

/// 拿一段人声（16 kHz）铺满各段，再放上扫频。扫频那 100 ms 人声让开，好对。
pub fn build(speech: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0f32; (total_secs() * RATE as f32) as usize];
    if !speech.is_empty() {
        let mut k = 0usize;
        for s in &SEGMENTS[1..] {
            let (a, b) = ((s.start * RATE as f32) as usize, (s.end * RATE as f32) as usize);
            for x in &mut out[a..b] {
                *x = speech[k % speech.len()] * s.gain;
                k += 1;
            }
        }
    }
    let c = chirp();
    for p in chirp_starts() {
        out[p..p + c.len()].copy_from_slice(&c);
    }
    out
}

/// 第几段的样本范围，前面 `skip` 秒不算（滤波器还在收敛）。
pub fn range(seg: &Segment, skip: f32, len: usize) -> std::ops::Range<usize> {
    let a = ((seg.start + skip) * RATE as f32) as usize;
    let b = (seg.end * RATE as f32) as usize;
    a.min(len)..b.min(len)
}
