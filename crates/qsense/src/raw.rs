//! 一帧原始数据（12 位 Bayer，每点 2 字节）变成小的灰度图和几个统计数；按亮度调曝光。
//!
//! 没有 ISP（ADR 0074）：去马赛克、白平衡这些都不做。认脸只要灰度，所以每个 2×2 的 Bayer 格子取平均当一个灰点。
//! 只取每块左上角的那个格子，宽缩到 640 以内。

use std::sync::OnceLock;

/// 灰度图的宽不超过这个。
const MAX_WIDTH: usize = 640;
/// 12 位的满值。
const FULL: u32 = 4095;

/// 缩小的灰度图，一点一字节，已经过了伽马（人眼的亮度）。
pub struct Gray {
    pub width: usize,
    pub height: usize,
    /// 给认脸用，还没做（ADR 0066「还没做」）。
    #[allow(dead_code)]
    pub px: Vec<u8>,
}

/// 一帧的统计：都按 12 位算。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    /// 平均亮度，0 到 1（线性，没过伽马）。
    pub mean: f32,
    /// 过曝（有一个点到了满值的 98%）的格子占几分之几。
    pub clipped: f32,
    /// 数据放在 16 位的高 12 位（低 4 位总是 0）。
    pub msb: bool,
    /// 最大的值（对齐以后，12 位）。
    pub max: u16,
}

/// 每隔几个点取一个格子：偶数，Bayer 的四种颜色才都在格子里。
fn block(width: usize) -> usize {
    let b = width.div_ceil(MAX_WIDTH).max(2);
    b + b % 2
}

/// 线性的 12 位到过了伽马的 8 位：查表。
fn gamma() -> &'static [u8; 4096] {
    static T: OnceLock<[u8; 4096]> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u8; 4096];
        for (v, out) in t.iter_mut().enumerate() {
            *out = (255.0 * (v as f32 / FULL as f32).powf(1.0 / 2.2)).round() as u8;
        }
        t
    })
}

/// 算一帧。`stride` 是一行的字节数。数据短了（驱动给的不满一帧）只算有的那几行。
pub fn analyze(buf: &[u8], width: usize, height: usize, stride: usize) -> (Gray, Stats) {
    let b = block(width);
    let (gw, gh) = (width / b, height / b);
    let rows = buf.len().checked_div(stride).unwrap_or(0).min(height);
    let at = |x: usize, y: usize| -> u32 {
        let i = y * stride + x * 2;
        u16::from_le_bytes([buf[i], buf[i + 1]]) as u32
    };
    let mut cells = Vec::with_capacity(gw * gh);
    let (mut or, mut max, mut peak) = (0u32, 0u32, Vec::with_capacity(gw * gh));
    for gy in 0..gh {
        let y = gy * b;
        if y + 1 >= rows {
            break;
        }
        for gx in 0..gw {
            let x = gx * b;
            let p = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
            let m = p.iter().copied().max().unwrap_or(0);
            or |= p[0] | p[1] | p[2] | p[3];
            max = max.max(m);
            cells.push(p.iter().sum::<u32>() / 4);
            peak.push(m);
        }
    }
    // 低 4 位一直是 0、又不全黑：数据在高 12 位。有噪声的画面低位不会总是 0。
    let msb = or != 0 && or & 0xf == 0;
    let shift = if msb { 4 } else { 0 };
    let clip = FULL * 98 / 100;
    let g = gamma();
    let n = cells.len().max(1) as f32;
    let mut sum = 0u64;
    let mut clipped = 0usize;
    let px: Vec<u8> = cells
        .iter()
        .zip(&peak)
        .map(|(&c, &m)| {
            let v = (c >> shift).min(FULL);
            sum += v as u64;
            if (m >> shift) >= clip {
                clipped += 1;
            }
            g[v as usize]
        })
        .collect();
    let height_done = px.len() / gw.max(1);
    (
        Gray { width: gw, height: height_done, px },
        Stats { mean: sum as f32 / n / FULL as f32, clipped: clipped as f32 / n, msb, max: (max >> shift).min(FULL) as u16 },
    )
}

/// 曝光：曝光的行数和模拟增益（一格 0.3 dB，传感器驱动的单位）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exposure {
    pub lines: i32,
    pub gain: i32,
}

/// 传感器给的范围。
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub lines: (i32, i32),
    pub gain: (i32, i32),
}

/// 想要的平均亮度（线性）：灰卡的 18%。
const TARGET: f32 = 0.18;

/// 按这一帧的亮度算下一个曝光：先加减行数，行数到头了再动增益（增益加噪声）。
/// 差 15% 以内不动；一次最多调一倍，免得来回跳。过曝的格子多了，当它更亮。
pub fn next_exposure(cur: Exposure, lim: Limits, s: Stats) -> Exposure {
    let seen = if s.clipped > 0.02 { s.mean.max(TARGET * 1.5) } else { s.mean }.max(1.0 / FULL as f32);
    let ratio = (TARGET / seen).clamp(0.5, 2.0);
    if (0.87..=1.15).contains(&ratio) {
        return cur;
    }
    let gain_lin = |g: i32| 10f32.powf(g as f32 * 0.3 / 20.0);
    let want = cur.lines.max(1) as f32 * gain_lin(cur.gain) * ratio;
    let lines = (want.round() as i32).clamp(lim.lines.0, lim.lines.1);
    let rest = want / lines.max(1) as f32;
    let gain = if rest > 1.0 { (20.0 * rest.log10() / 0.3).round() as i32 } else { 0 };
    Exposure { lines, gain: gain.clamp(lim.gain.0, lim.gain.1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一帧：每个点的值由 f(x, y) 给，按 `shift` 放到 16 位里。
    fn frame(w: usize, h: usize, shift: u32, f: impl Fn(usize, usize) -> u16) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 2);
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&((f(x, y) as u32) << shift).to_le_bytes()[..2]);
            }
        }
        v
    }

    #[test]
    fn shrinks_to_640_wide() {
        let buf = frame(1920, 1080, 0, |x, y| ((x + y) % 4096) as u16 | 1);
        let (g, _) = analyze(&buf, 1920, 1080, 3840);
        assert_eq!((g.width, g.height), (480, 270));
        assert_eq!(g.px.len(), 480 * 270);
    }

    #[test]
    fn finds_the_alignment() {
        // 有噪声的画面：低位有 1。
        let low = frame(64, 32, 0, |x, y| (1000 + (x * 7 + y * 3) % 13) as u16);
        let (_, s) = analyze(&low, 64, 32, 128);
        assert!(!s.msb);
        assert!((s.mean - 1006.0 / 4095.0).abs() < 0.01, "{}", s.mean);
        // 同一个画面放到高 12 位：认出来，均值一样。
        let high = frame(64, 32, 4, |x, y| (1000 + (x * 7 + y * 3) % 13) as u16);
        let (_, t) = analyze(&high, 64, 32, 128);
        assert!(t.msb);
        assert!((t.mean - s.mean).abs() < 0.001);
    }

    #[test]
    fn counts_clipped_and_gamma() {
        let buf = frame(64, 32, 0, |x, _| if x < 32 { 4095 } else { 0 });
        let (g, s) = analyze(&buf, 64, 32, 128);
        assert!((s.clipped - 0.5).abs() < 0.01);
        assert_eq!(s.max, 4095);
        assert_eq!(g.px[0], 255);
        assert_eq!(*g.px.last().unwrap(), 0);
        // 18% 的灰过了伽马是中间偏上的亮度。
        assert!((115..=120).contains(&gamma()[(0.18 * 4095.0) as usize]));
    }

    #[test]
    fn short_buffer_is_not_a_crash() {
        let buf = frame(64, 32, 0, |_, _| 100);
        let (g, _) = analyze(&buf[..128 * 10], 64, 32, 128);
        assert!(g.height < 32);
        let (g, _) = analyze(&[], 64, 32, 128);
        assert_eq!(g.px.len(), 0);
    }

    #[test]
    fn exposure_moves_lines_first_then_gain() {
        let lim = Limits { lines: (1, 1100), gain: (0, 100) };
        let s = |mean| Stats { mean, clipped: 0.0, msb: false, max: 0 };
        let cur = Exposure { lines: 100, gain: 0 };
        // 太暗：行数翻倍，增益不动。
        assert_eq!(next_exposure(cur, lim, s(0.05)), Exposure { lines: 200, gain: 0 });
        // 差不多：不动。
        assert_eq!(next_exposure(cur, lim, s(0.17)), cur);
        // 太亮：行数减半。
        assert_eq!(next_exposure(cur, lim, s(0.5)), Exposure { lines: 50, gain: 0 });
        // 行数到头了还暗：加增益，一倍是 6 dB，20 格。
        let top = Exposure { lines: 1100, gain: 0 };
        assert_eq!(next_exposure(top, lim, s(0.05)), Exposure { lines: 1100, gain: 20 });
        // 有增益时太亮：先把增益降下来（20 格是 1.995 倍，行数跟着少一点）。
        let hot = next_exposure(Exposure { lines: 1100, gain: 20 }, lim, s(0.5));
        assert_eq!(hot.gain, 0);
        assert!(hot.lines > 1090, "{hot:?}");
        // 过曝多：均值不高也往下调。
        let glare = Stats { mean: 0.15, clipped: 0.2, msb: false, max: 4095 };
        assert!(next_exposure(cur, lim, glare).lines < 100);
    }
}
