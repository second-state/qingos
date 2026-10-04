//! 读写 WAV、重采样。纯 Rust。

use anyhow::{Context, Result};
use std::path::Path;

/// 读一个 WAV，转成单声道 f32，重采样到 `rate`。
pub fn read(path: impl AsRef<Path>, rate: u32) -> Result<Vec<f32>> {
    let mut r = hound::WavReader::open(&path)
        .with_context(|| format!("读不了 {}", path.as_ref().display()))?;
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
        .with_context(|| format!("写不了 {}", path.as_ref().display()))?;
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

/// 一段静音。
pub fn silence(secs: f32, rate: u32) -> Vec<f32> {
    vec![0.0; (secs * rate as f32) as usize]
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
}
