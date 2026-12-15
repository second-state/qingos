//! 读写 WAV、重采样。纯 Rust。

use anyhow::{Context, Result};
use std::path::Path;

/// 读一个 WAV，转成单声道 f32，重采样到 `rate`。
pub fn read(path: impl AsRef<Path>, rate: u32) -> Result<Vec<f32>> {
    let mut r = hound::WavReader::open(&path)
        .with_context(|| format!("cannot read {}", path.as_ref().display()))?;
    let spec = r.spec();
    let channels = spec.channels.max(1) as usize;
    let mono: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?
            .chunks(channels)
            .map(|c| c.iter().sum::<f32>() / channels as f32)
            .collect(),
        hound::SampleFormat::Int => {
            let scale = (1u32 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>()
                .collect::<Result<Vec<_>, _>>()?
                .chunks(channels)
                .map(|c| c.iter().map(|&s| s as f32 / scale).sum::<f32>() / channels as f32)
                .collect()
        }
    };
    Ok(resample(&mono, spec.sample_rate, rate))
}

/// 写 16 位单声道 WAV。
pub fn write(path: impl AsRef<Path>, samples: &[f32], rate: u32) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec)
        .with_context(|| format!("cannot write {}", path.as_ref().display()))?;
    for &s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

/// 线性插值重采样。语音够用，不追求音质。
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let n = ((samples.len() as f64) / ratio).floor() as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * ratio;
            let j = pos.floor() as usize;
            let t = (pos - j as f64) as f32;
            let a = samples[j.min(samples.len() - 1)];
            let b = samples[(j + 1).min(samples.len() - 1)];
            a + (b - a) * t
        })
        .collect()
}

/// 一块一块地转（通话时 20 ms 一块）：记着上一块的尾巴，块和块接得上，不像 [`resample`] 每块都从头算。
pub struct Resampler {
    from: u64,
    to: u64,
    /// 下一个输出在输入里的位置，以 1/to 个输入样本为单位（整数，不会越加越偏）。0 是上一块的最后一个样本。
    pos: u64,
    last: f32,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Resampler { from: from as u64, to: to as u64, pos: 0, last: 0.0 }
    }

    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        let end = input.len() as u64 * self.to;
        let mut out = Vec::with_capacity((end / self.from) as usize + 1);
        while self.pos < end {
            let k = (self.pos / self.to) as usize;
            let t = (self.pos % self.to) as f32 / self.to as f32;
            let a = if k == 0 { self.last } else { input[k - 1] };
            out.push(a + (input[k] - a) * t);
            self.pos += self.from;
        }
        self.pos -= end;
        if let Some(&l) = input.last() {
            self.last = l;
        }
        out
    }
}

/// 一段静音。
pub fn silence(secs: f32, rate: u32) -> Vec<f32> {
    vec![0.0; (secs * rate as f32) as usize]
}

/// 16 位小端的声音字节（和写 WAV 时一样换算）。
pub fn pcm16(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes()).collect()
}

/// 标准 base64（带 `=`）。一行 JSON 里放声音用。
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_changes_length_proportionally() {
        let s: Vec<f32> = (0..8000).map(|i| (i as f32 * 0.01).sin()).collect();
        let out = resample(&s, 8000, 16000);
        assert!((out.len() as i64 - 16000).abs() <= 2);
        let back = resample(&out, 16000, 8000);
        assert!((back.len() as i64 - 8000).abs() <= 2);
        assert!((back[100] - s[100]).abs() < 0.01);
    }

    #[test]
    fn resampler_joins_blocks_without_steps() {
        let s: Vec<f32> = (0..3200).map(|i| (i as f32 * 0.05).sin()).collect();
        let mut r = Resampler::new(16_000, 48_000);
        let out: Vec<f32> = s.chunks(320).flat_map(|c| r.push(c)).collect();
        assert_eq!(out.len(), 9600, "一块 320 个出 960 个");
        // 块的交界处和别处一样平：相邻两个样本差不超过一个 16 kHz 样本的步子的三分之一多一点。
        let max_step = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(max_step < 0.05 / 3.0 + 1e-3, "最大的一步 {max_step}");
        // 晚一个输入样本：输出的第 3(m+1) 个正好是输入的第 m 个，跨块也一样（1000 在第 4 块里）。
        assert_eq!(out[3 * 1001], s[1000]);
        assert_eq!(out[3 * 960], s[959], "块的交界");
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(pcm16(&[0.0, 1.0, -1.0]), vec![0, 0, 0xff, 0x7f, 0x01, 0x80]);
    }
}
