//! 鸭子的叫声：在 app 里合成，交给系统放（`host::sound`，ADR 0027）。16 kHz、单声道、16 位的 WAV。2026-11-06 dragon 要的。
//!
//! 照 Microduck 的 sounds：每只鸭子的声音不一样。Microduck 从板子的序列号算；这里第一次起来时随机一个数，
//! 存在数据 `voice` 里（lib.rs）。说「换个声音」再随机一个。
//! 一声「嘎」是一个带鼻音的元音：声带是锯齿波加一点噪声，过两个共振峰（F1、F2）。音高先高后低，嘴（F1）先开后合。
//! 唱歌也用这里的一个音（`Voice::note`），见 sing.rs。
//!
//! 声音有两种叫法（`Style`），同一个种子两种都能出，dragon 定的。
//! 鸭子叫是上面那样。哔哔声是机器人那样：正弦波加一点三次谐波，音高快速滑动，带颤音，不过共振峰。

pub const RATE: u32 = 16_000;

/// 什么时候叫。只为人做的事叫（ADR 0027 第 4 条）：自己打盹、闲逛不叫。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sfx {
    /// 人叫它「叫一声」。
    Quack,
    /// 开机连上了：两声，第二声高。
    Hello,
    /// 被拿起来：往上扬的一声。
    Wheee,
    /// 放回地上：低一点、轻一点的一声。
    Settle,
    /// 摔了：往下掉的一声。
    Ouch,
    /// 爬不起来，喊人：三声，一声比一声低。
    Help,
}

impl Sfx {
    pub fn name(self) -> &'static str {
        match self {
            Sfx::Quack => "叫一声",
            Sfx::Hello => "打招呼",
            Sfx::Wheee => "被拿起来",
            Sfx::Settle => "放回地上",
            Sfx::Ouch => "摔了",
            Sfx::Help => "喊人",
        }
    }
}

/// 声音的叫法。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Quack,
    Beep,
}

impl Style {
    pub fn name(self) -> &'static str {
        match self {
            Style::Quack => "鸭子叫",
            Style::Beep => "哔哔",
        }
    }

    pub fn from_name(name: &str) -> Option<Style> {
        [Style::Quack, Style::Beep].into_iter().find(|s| s.name() == name)
    }
}

/// 一只鸭子的声音：从一个数和叫法算出来，同样的每次一样。
#[derive(Clone, Copy, Debug)]
pub struct Voice {
    pub seed: u32,
    pub style: Style,
    /// 音高（赫兹）。
    f0: f32,
    /// 两个共振峰（赫兹）：F1 跟着嘴开合，F2 定鼻音的颜色。
    f1: f32,
    f2: f32,
    /// 噪声占多少：越大越沙。
    rasp: f32,
    /// 快慢：一声的长短乘它。
    pace: f32,
    /// 哔哔声的音高（赫兹）、颤音几赫兹、颤多少（音高的几成）、三次谐波占多少。
    beep_f0: f32,
    warble_hz: f32,
    warble: f32,
    buzz: f32,
}

impl Voice {
    pub fn new(seed: u32, style: Style) -> Voice {
        let mut r = Rng(seed | 1);
        Voice {
            seed,
            style,
            f0: r.between(380.0, 620.0),
            f1: r.between(800.0, 1100.0),
            f2: r.between(1250.0, 1700.0),
            rasp: r.between(0.05, 0.25),
            pace: r.between(0.85, 1.2),
            beep_f0: r.between(800.0, 1300.0),
            warble_hz: r.between(12.0, 30.0),
            warble: r.between(0.02, 0.06),
            buzz: r.between(0.1, 0.4),
        }
    }

    /// 叫声的音高（赫兹）。
    pub fn f0(&self) -> f32 {
        match self.style {
            Style::Quack => self.f0,
            Style::Beep => self.beep_f0,
        }
    }

    /// 一种叫声，整段 WAV。
    pub fn sfx(&self, s: Sfx) -> Vec<u8> {
        let (f0, p) = (self.f0(), self.pace);
        let mut pcm = vec![];
        if self.style == Style::Beep {
            // 一串短音：往上滑是高兴，往下滑是难过。
            let shape: &[(f32, f32, f32, f32)] = match s {
                Sfx::Quack => &[(1.0, 1.5, 0.07, 1.0), (1.4, 0.9, 0.08, 1.0)],
                Sfx::Hello => &[(0.8, 1.0, 0.07, 1.0), (1.0, 1.25, 0.07, 1.0), (1.25, 1.7, 0.12, 1.0)],
                Sfx::Wheee => &[(0.7, 2.0, 0.55, 1.0)],
                Sfx::Settle => &[(0.8, 0.7, 0.1, 0.6)],
                Sfx::Ouch => &[(1.6, 0.4, 0.35, 1.0)],
                Sfx::Help => &[(1.3, 1.0, 0.12, 1.0), (1.2, 0.9, 0.12, 1.0), (1.1, 0.6, 0.25, 1.0)],
            };
            for (k, (from, to, secs, loud)) in shape.iter().enumerate() {
                if k > 0 {
                    rest(&mut pcm, 0.035 * p);
                }
                self.chirp(&mut pcm, f0 * from, f0 * to, secs * p, *loud, self.warble);
            }
            return wav(&pcm);
        }
        match s {
            Sfx::Quack => self.syllable(&mut pcm, f0 * 1.1, f0 * 0.85, 0.16 * p, 1.0, true),
            Sfx::Hello => {
                self.syllable(&mut pcm, f0 * 1.1, f0 * 0.85, 0.14 * p, 1.0, true);
                rest(&mut pcm, 0.08 * p);
                self.syllable(&mut pcm, f0 * 1.3, f0 * 1.05, 0.16 * p, 1.0, true);
            }
            Sfx::Wheee => self.syllable(&mut pcm, f0 * 0.9, f0 * 1.9, 0.6 * p, 1.0, false),
            Sfx::Settle => self.syllable(&mut pcm, f0 * 0.9, f0 * 0.8, 0.12 * p, 0.6, true),
            Sfx::Ouch => self.syllable(&mut pcm, f0 * 1.3, f0 * 0.6, 0.3 * p, 1.0, true),
            Sfx::Help => {
                for (k, (from, to)) in [(1.3, 1.0), (1.2, 0.9), (1.1, 0.7)].into_iter().enumerate() {
                    if k > 0 {
                        rest(&mut pcm, 0.1 * p);
                    }
                    self.syllable(&mut pcm, f0 * from, f0 * to, 0.16 * p, 1.0, true);
                }
            }
        }
        wav(&pcm)
    }

    /// 唱一个音：`hz` 赫兹，`secs` 秒。音高不滑，嘴开着。
    pub fn note(&self, pcm: &mut Vec<f32>, hz: f32, secs: f32, loud: f32) {
        match self.style {
            Style::Quack => self.syllable(pcm, hz, hz, secs, loud, false),
            // 唱歌颤得轻一点：几只一起唱时音才对得上。
            Style::Beep => self.chirp(pcm, hz, hz, secs, loud, self.warble * 0.3),
        }
    }

    /// 哔一声接在 `pcm` 后面：音高从 `from` 按比例滑到 `to`，颤 `warble`（音高的几成）。
    fn chirp(&self, pcm: &mut Vec<f32>, from: f32, to: f32, secs: f32, loud: f32, warble: f32) {
        use std::f32::consts::TAU;
        let n = (secs * RATE as f32) as usize;
        let mut phase = 0.0f32;
        for i in 0..n {
            let u = i as f32 / n as f32;
            let t = i as f32 / RATE as f32;
            let hz = from * (to / from).powf(u) * (1.0 + warble * (TAU * self.warble_hz * t).sin());
            phase = (phase + hz / RATE as f32).fract();
            // 三次谐波到了采样率的一半附近就不加：不然会混出别的音。
            let buzz = if hz * 3.0 < 7000.0 { self.buzz } else { 0.0 };
            let y = (TAU * phase).sin() + buzz * (3.0 * TAU * phase).sin();
            // 起音 5 毫秒，最后两成慢慢收。
            let attack = (i as f32 / (0.005 * RATE as f32)).min(1.0);
            let release = if u > 0.8 { 0.5 + 0.5 * (std::f32::consts::PI * (u - 0.8) / 0.2).cos() } else { 1.0 };
            pcm.push(y * attack * release * loud);
        }
    }

    /// 一个音节接在 `pcm` 后面：音高从 `from` 滑到 `to`。`quack` 是嘴最后合上（「嘎」），不然一直开着（「啊」）。
    fn syllable(&self, pcm: &mut Vec<f32>, from: f32, to: f32, secs: f32, loud: f32, quack: bool) {
        let n = (secs * RATE as f32) as usize;
        let mut noise = Rng(self.seed ^ 0x5bd1_e995);
        let (mut phase, mut f1, mut f2) = (0.0f32, Svf::default(), Svf::default());
        for i in 0..n {
            let u = i as f32 / n as f32;
            let hz = from + (to - from) * u;
            phase = (phase + hz / RATE as f32).fract();
            let src = (2.0 * phase - 1.0) * (1.0 - self.rasp) + noise.between(-1.0, 1.0) * self.rasp;
            // 嘴：开得快，「嘎」的最后一成合上。
            let open = if quack { (u * 6.0).min(1.0) * (1.0 - ((u - 0.75) * 4.0).clamp(0.0, 1.0) * 0.6) } else { (u * 6.0).min(1.0) };
            let y = f1.band(src, self.f1 * (0.6 + 0.4 * open), 6.0) + 0.6 * f2.band(src, self.f2, 8.0) + 0.1 * src;
            // 起音 10 毫秒，最后三成慢慢收。
            let attack = (i as f32 / (0.01 * RATE as f32)).min(1.0);
            let release = if u > 0.7 { 0.5 + 0.5 * (std::f32::consts::PI * (u - 0.7) / 0.3).cos() } else { 1.0 };
            pcm.push(y * attack * release * loud);
        }
    }
}

/// 停 `secs` 秒。
pub fn rest(pcm: &mut Vec<f32>, secs: f32) {
    pcm.extend(std::iter::repeat_n(0.0, (secs * RATE as f32) as usize));
}

/// 整段的最大值放到满幅的六成，写成 WAV。
pub fn wav(pcm: &[f32]) -> Vec<u8> {
    let peak = pcm.iter().fold(0.0f32, |m, s| m.max(s.abs())).max(1e-6);
    let k = 0.6 * i16::MAX as f32 / peak;
    let n = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + n as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + n).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&n.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&((s * k) as i16).to_le_bytes());
    }
    w
}

/// 共振峰：状态变量滤波器（Chamberlin），取带通。中心频率要在采样率的六分之一以下才稳。
#[derive(Default)]
struct Svf {
    low: f32,
    band: f32,
}

impl Svf {
    fn band(&mut self, x: f32, hz: f32, q: f32) -> f32 {
        let f = 2.0 * (std::f32::consts::PI * hz / RATE as f32).sin();
        self.low += f * self.band;
        let high = x - self.low - self.band / q;
        self.band += f * high;
        self.band
    }
}

/// xorshift：和 idle.rs 的一样。
struct Rng(u32);

impl Rng {
    fn between(&mut self, lo: f32, hi: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        lo + (hi - lo) * (self.0 as f32 / u32::MAX as f32)
    }
}

/// 一个数变成声音的种子：FNV-1a。lib.rs 拿开机时间和第一帧传感器算。
pub fn seed_of(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, b| (h ^ *b as u32).wrapping_mul(0x0100_0193))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WAV 里的样本。
    fn samples(w: &[u8]) -> Vec<i16> {
        w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
    }

    /// 自相关估音高（赫兹）：在 `u`（0 到 1）那里取 40 毫秒，找 150 到 `max` 赫兹里最像的一个周期。
    fn pitch_upto(s: &[i16], u: f32, max: usize) -> f32 {
        let n = RATE as usize / 25;
        let at = ((s.len() as f32 * u) as usize).min(s.len() - n);
        let mid: Vec<f32> = s[at..at + n].iter().map(|x| *x as f32).collect();
        let score = |lag: usize| {
            let (a, b) = (&mid[..mid.len() - lag], &mid[lag..]);
            let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
            let norm = (a.iter().map(|x| x * x).sum::<f32>() * b.iter().map(|y| y * y).sum::<f32>()).sqrt().max(1.0);
            dot / norm
        };
        // 两个周期也一样像：取够像（到最像的九成）的峰里最短的那个。纯正弦在峰旁边也够像，所以要是峰。
        let lags: Vec<(usize, f32)> = (RATE as usize / max..RATE as usize / 150).map(|l| (l, score(l))).collect();
        let best = lags.iter().map(|l| l.1).fold(f32::MIN, f32::max);
        let lag = lags.windows(3).find(|w| w[1].1 >= 0.9 * best && w[1].1 >= w[0].1 && w[1].1 >= w[2].1).map_or(lags[0].0, |w| w[1].0);
        RATE as f32 / lag as f32
    }

    fn pitch(s: &[i16], u: f32) -> f32 {
        pitch_upto(s, u, 1000)
    }

    #[test]
    fn each_duck_sounds_different_and_the_same_every_time() {
        let (a, b) = (Voice::new(1, Style::Quack), Voice::new(2, Style::Quack));
        assert_eq!(a.sfx(Sfx::Quack), Voice::new(1, Style::Quack).sfx(Sfx::Quack), "同一个数每次一样");
        assert_ne!(a.sfx(Sfx::Quack), b.sfx(Sfx::Quack));
        let w = a.sfx(Sfx::Quack);
        assert_eq!((&w[..4], &w[8..12], u32::from_le_bytes(w[24..28].try_into().unwrap())), (&b"RIFF"[..], &b"WAVE"[..], RATE));
        let s = samples(&w);
        let secs = s.len() as f32 / RATE as f32;
        assert!((0.12..0.22).contains(&secs), "一声 0.1 到 0.2 秒：{secs}");
        let peak = s.iter().map(|x| x.unsigned_abs()).max().unwrap();
        assert!((19_000..=19_700).contains(&peak), "放到六成，不削顶：{peak}");
        assert!(s[s.len() - 1].unsigned_abs() < 2000, "收尾不咔一声");
    }

    #[test]
    fn sounds_have_their_shape() {
        let v = Voice::new(7, Style::Quack);
        let len = |s: Sfx| samples(&v.sfx(s)).len() as f32 / RATE as f32;
        assert!(len(Sfx::Hello) > 2.0 * len(Sfx::Settle), "打招呼两声");
        assert!(len(Sfx::Wheee) > 0.45, "拿起来那声长");
        // 往上扬：后半段比前半段高。
        let s = samples(&v.sfx(Sfx::Wheee));
        let (head, tail) = (pitch(&s, 0.15), pitch(&s, 0.6));
        assert!(tail > 1.3 * head, "往上扬：{head} → {tail}");
    }

    #[test]
    fn a_note_sings_at_its_pitch() {
        let v = Voice::new(3, Style::Quack);
        let mut pcm = vec![];
        v.note(&mut pcm, 440.0, 0.5, 1.0);
        let s = samples(&wav(&pcm));
        let p = pitch(&s, 0.4);
        assert!((430.0..450.0).contains(&p), "440 赫兹：{p}");
    }

    #[test]
    fn beeps_are_another_style_of_the_same_duck() {
        let (q, b) = (Voice::new(4, Style::Quack), Voice::new(4, Style::Beep));
        assert_ne!(q.sfx(Sfx::Quack), b.sfx(Sfx::Quack), "同一只鸭子，两种叫法不一样");
        assert_eq!(b.sfx(Sfx::Ouch), Voice::new(4, Style::Beep).sfx(Sfx::Ouch), "同样的每次一样");
        assert_ne!(b.sfx(Sfx::Quack), Voice::new(8, Style::Beep).sfx(Sfx::Quack), "每只鸭子哔得不一样");
        assert!((800.0..1300.0).contains(&b.f0()));
        let s = samples(&b.sfx(Sfx::Wheee));
        let (head, tail) = (pitch_upto(&s, 0.1, 3000), pitch_upto(&s, 0.7, 3000));
        assert!(tail > 1.5 * head, "拿起来往上滑：{head} → {tail}");
        let s = samples(&b.sfx(Sfx::Ouch));
        assert!(pitch_upto(&s, 0.1, 3000) > 1.5 * pitch_upto(&s, 0.7, 3000), "摔了往下掉");
        assert!(s[s.len() - 1].unsigned_abs() < 2000, "收尾不咔一声");
        let mut pcm = vec![];
        b.note(&mut pcm, 440.0, 0.5, 1.0);
        let p = pitch(&samples(&wav(&pcm)), 0.4);
        assert!((425.0..455.0).contains(&p), "唱歌的调不变：440 赫兹，量到 {p}");
    }

    /// 写几段 WAV 给人听：`QING_DUCK_WAVS=目录 cargo test -p duck write_wavs -- --ignored`。
    #[test]
    #[ignore]
    fn write_wavs() {
        let dir = std::env::var("QING_DUCK_WAVS").expect("QING_DUCK_WAVS");
        std::fs::create_dir_all(&dir).unwrap();
        for seed in [1u32, 2, 3] {
            for style in [Style::Quack, Style::Beep] {
                let v = Voice::new(seed, style);
                let who = format!("duck{seed}-{}", style.name());
                for s in [Sfx::Hello, Sfx::Quack, Sfx::Wheee, Sfx::Settle, Sfx::Ouch] {
                    std::fs::write(format!("{dir}/{who}-{}.wav", s.name()), v.sfx(s)).unwrap();
                }
                for song in crate::sing::SONGS {
                    std::fs::write(format!("{dir}/{who}-{}.wav", song.name), song.render(&v)).unwrap();
                }
            }
        }
    }
}
