//! 声音的特征：80 维 fbank，一帧 25 ms，10 ms 一帧。照 kaldi 的做法（kaldi-native-fbank），和 sherpa-onnx 一样：
//! 不加抖动、减去直流、预加重 0.97、povey 窗、补到 512 点、功率谱、20 Hz 到 7600 Hz 的 80 个 mel 三角、取对数。
//! 不剪边：第一帧的中心在 5 ms，伸到开头前面的样本照镜子取。样本是 -1 到 1 的浮点。

use std::f32::consts::PI;

const RATE: f32 = 16_000.0;
const LEN: usize = 400; // 25 ms
const SHIFT: usize = 160; // 10 ms
const FFT: usize = 512;
pub const DIM: usize = 80;
const LOW_HZ: f32 = 20.0;
const HIGH_HZ: f32 = RATE / 2.0 - 400.0;
const PREEMPH: f32 = 0.97;

/// 一边收样本一边出帧。
pub struct Fbank {
    window: Vec<f32>,
    /// 每个 mel 三角：从第几个频点起，各频点的权重。
    mel: Vec<(usize, Vec<f32>)>,
    fft: Fft,
    /// 还要用的样本，第 0 个是整段里的第 `offset` 个。
    wave: Vec<f32>,
    offset: usize,
    /// 已经出了几帧。
    frames: usize,
}

impl Default for Fbank {
    fn default() -> Self {
        Self::new()
    }
}

impl Fbank {
    pub fn new() -> Self {
        let a = 2.0 * std::f64::consts::PI / (LEN - 1) as f64;
        let window = (0..LEN).map(|i| (0.5 - 0.5 * (a * i as f64).cos()).powf(0.85) as f32).collect();
        Fbank { window, mel: mel_banks(), fft: Fft::new(FFT), wave: Vec::new(), offset: 0, frames: 0 }
    }

    /// 从头再来：样本从 0 数。
    pub fn reset(&mut self) {
        self.wave.clear();
        self.offset = 0;
        self.frames = 0;
    }

    /// 收一段样本，出这段新凑齐的帧。
    pub fn push(&mut self, samples: &[f32]) -> Vec<[f32; DIM]> {
        self.wave.extend_from_slice(samples);
        let total = self.offset + self.wave.len();
        let mut out = Vec::new();
        // 不剪边、没收完：一帧的末尾到了才出。
        let mut n = (total + SHIFT / 2) / SHIFT;
        while n > 0 && first_sample(n - 1) + LEN as i64 > total as i64 {
            n -= 1;
        }
        let mut buf = vec![0f32; FFT];
        for f in self.frames..n {
            self.window_of(f, &mut buf);
            out.push(self.compute(&mut buf));
        }
        self.frames = self.frames.max(n);
        // 下一帧用不着的样本扔掉。
        let next = first_sample(self.frames).max(0) as usize;
        if next > self.offset {
            let drop = (next - self.offset).min(self.wave.len());
            self.wave.drain(..drop);
            self.offset += drop;
        }
        out
    }

    /// 取第 f 帧的 400 个样本，处理好放进 buf 的前面，后面补零。
    fn window_of(&self, f: usize, buf: &mut [f32]) {
        buf.iter_mut().for_each(|x| *x = 0.0);
        let start = first_sample(f) - self.offset as i64;
        let dim = self.wave.len() as i64;
        for (s, slot) in buf.iter_mut().take(LEN).enumerate() {
            let mut i = start + s as i64;
            // 伸到外面的照镜子取（只有开头会这样）。
            while i < 0 || i >= dim {
                i = if i < 0 { -i - 1 } else { 2 * dim - 1 - i };
            }
            *slot = self.wave[i as usize];
        }
        let w = &mut buf[..LEN];
        let mean = w.iter().sum::<f32>() / LEN as f32;
        w.iter_mut().for_each(|x| *x -= mean);
        for i in (1..LEN).rev() {
            w[i] -= PREEMPH * w[i - 1];
        }
        w[0] -= PREEMPH * w[0];
        for (x, k) in w.iter_mut().zip(&self.window) {
            *x *= k;
        }
    }

    fn compute(&self, buf: &mut [f32]) -> [f32; DIM] {
        let power = self.fft.power(buf);
        let mut out = [0f32; DIM];
        for (o, (first, weights)) in out.iter_mut().zip(&self.mel) {
            let e: f32 = weights.iter().zip(&power[*first..]).map(|(w, p)| w * p).sum();
            *o = e.max(f32::EPSILON).ln();
        }
        out
    }
}

/// 第 f 帧的第一个样本（不剪边：帧的中心在 shift * f + shift / 2）。
fn first_sample(f: usize) -> i64 {
    (SHIFT * f + SHIFT / 2) as i64 - (LEN / 2) as i64
}

fn mel_scale(hz: f32) -> f32 {
    1127.0 * (1.0 + hz / 700.0).ln()
}

/// kaldi 的 mel 三角：在 mel 上等分，频点落在三角里才有权重。
fn mel_banks() -> Vec<(usize, Vec<f32>)> {
    let bins = FFT / 2;
    let width = RATE / FFT as f32;
    let (lo, hi) = (mel_scale(LOW_HZ), mel_scale(HIGH_HZ));
    let delta = (hi - lo) / (DIM + 1) as f32;
    (0..DIM)
        .map(|b| {
            let (left, center, right) = (lo + b as f32 * delta, lo + (b + 1) as f32 * delta, lo + (b + 2) as f32 * delta);
            let w: Vec<(usize, f32)> = (0..bins)
                .filter_map(|i| {
                    let mel = mel_scale(width * i as f32);
                    (mel > left && mel < right).then(|| (i, if mel <= center { (mel - left) / (center - left) } else { (right - mel) / (right - center) }))
                })
                .collect();
            let first = w.first().map_or(0, |x| x.0);
            (first, w.into_iter().map(|x| x.1).collect())
        })
        .collect()
}

/// 实数的 FFT（基 2），只要功率谱的前一半。
struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let cos = (0..n / 2).map(|k| (2.0 * PI * k as f32 / n as f32).cos()).collect();
        let sin = (0..n / 2).map(|k| -(2.0 * PI * k as f32 / n as f32).sin()).collect();
        Fft { n, cos, sin }
    }

    /// 频点 0 到 n/2 - 1 的 |X|²。
    fn power(&self, x: &[f32]) -> Vec<f32> {
        let n = self.n;
        let mut re: Vec<f32> = x.to_vec();
        let mut im = vec![0f32; n];
        let mut j = 0;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + len / 2);
                    let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
        (0..n / 2).map(|k| re[k] * re[k] + im[k] * im[k]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_matches_dft() {
        let x: Vec<f32> = (0..FFT).map(|i| ((i * 7 % 13) as f32 - 6.0) / 7.0).collect();
        let p = Fft::new(FFT).power(&x);
        for k in [0, 1, 5, 100, 255] {
            let (mut r, mut i) = (0f64, 0f64);
            for (t, v) in x.iter().enumerate() {
                let a = -2.0 * std::f64::consts::PI * (k * t) as f64 / FFT as f64;
                r += *v as f64 * a.cos();
                i += *v as f64 * a.sin();
            }
            let want = (r * r + i * i) as f32;
            assert!((p[k] - want).abs() <= 1e-3 * want.max(1.0), "频点 {k}：{} 和 {want}", p[k]);
        }
    }

    #[test]
    fn frames_come_as_samples_arrive() {
        let mut f = Fbank::new();
        // 第一帧要到第 0 帧的末尾（中心 80，起点 -120，末尾 280）。
        assert_eq!(f.push(&vec![0.01; 279]).len(), 0);
        assert_eq!(f.push(&[0.01]).len(), 1);
        // 一秒 100 帧左右：分几次收和一次收出的帧一样多、一样的数。
        let wave: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let mut a = Fbank::new();
        let whole = a.push(&wave);
        let mut b = Fbank::new();
        let pieces: Vec<_> = wave.chunks(333).flat_map(|c| b.push(c)).collect();
        assert_eq!(whole.len(), pieces.len());
        assert_eq!(whole.len(), 99);
        assert!(whole.iter().zip(&pieces).all(|(x, y)| x == y));
    }

    #[test]
    fn mel_banks_cover_the_band() {
        let m = mel_banks();
        assert_eq!(m.len(), DIM);
        assert!(m.iter().all(|(_, w)| !w.is_empty()), "每个三角都有频点");
        assert!(m[0].0 >= 1 && m[DIM - 1].0 + m[DIM - 1].1.len() <= FFT / 2);
    }
}
