//! 摸底：回声消除在这块板子上行不行（家庭时光屏 `.scratch/voice-call/spec.md`「摸底方案」）。
//! 不进镜像。用 `sonora`（WebRTC AEC3 的纯 Rust 移植）。
//!
//! ```text
//! aec make 人声.wav stimulus.wav                       做测试声，给 probe 放
//! aec simulate stimulus.wav 近端人声.wav mic.wav       造一段假的麦克风录音：延迟、混响、时钟差、近端人声
//!     [--delay-ms 60] [--ppm 50] [--echo 0.4] [--clean]   --echo 直达回声的增益，--clean 喇叭不失真
//! aec run ref.wav mic.wav out.wav [--near 近端.wav] [--ns] [--no-hpf] [--off]   消回声，按段打印量出来的数
//!     --ns 加降噪；--no-hpf 关掉 AEC 强制的高通（量近端像不像时要关，不然低频的差算成失真）；--off 不消，对照用
//! ```
//!
//! `run` 打印：
//! - 每段麦克风和消完以后的能量，差就是回声压下去多少（只有喇叭在放的段才算 ERLE）；
//! - 每个扫频在麦克风里晚到多少，拟合成两块卡的时钟差（ppm）；
//! - 每 10 ms 一帧用多久。
//!
//! 给了 `--near`（只有 `simulate` 造的才有）：第 3 段近端人声保留得怎样。

#[path = "common/stimulus.rs"]
mod stimulus;

use anyhow::{bail, Context, Result};
use qaudio::wav;
use sonora::config::{EchoCanceller, NoiseSuppression};
use sonora::{AudioProcessing, Config, StreamConfig};
use std::time::Instant;
use stimulus::{RATE, SEGMENTS};

const FRAME: usize = (RATE / 100) as usize; // 10 ms

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let pos: Vec<&String> = {
        let mut v = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a.starts_with("--") {
                if !["--ns", "--clean", "--no-hpf", "--off"].contains(&a.as_str()) {
                    it.next();
                }
            } else {
                v.push(a);
            }
        }
        v
    };
    match pos.first().map(|s| s.as_str()) {
        Some("make") if pos.len() == 3 => make(pos[1], pos[2]),
        Some("simulate") if pos.len() == 4 => simulate(
            pos[1],
            pos[2],
            pos[3],
            flag("--delay-ms").map(|v| v.parse()).transpose()?.unwrap_or(60.0),
            flag("--ppm").map(|v| v.parse()).transpose()?.unwrap_or(50.0),
            flag("--echo").map(|v| v.parse()).transpose()?.unwrap_or(0.4),
            args.iter().any(|a| a == "--clean"),
        ),
        Some("run") if pos.len() == 4 => {
            let has = |f: &str| args.iter().any(|a| a == f);
            run(pos[1], pos[2], pos[3], flag("--near"), has("--ns"), !has("--no-hpf"), has("--off"))
        }
        _ => bail!("用法见 examples/aec.rs 开头"),
    }
}

fn make(speech: &str, out: &str) -> Result<()> {
    let s = wav::read(speech, RATE)?;
    let stim = stimulus::build(&s);
    wav::write(out, &stim, RATE)?;
    println!("测试声 {:.0} 秒，{} 个扫频 → {out}", stimulus::total_secs(), stimulus::chirp_starts().len());
    Ok(())
}

/// 一个确定的伪随机数，造混响和底噪用：每次跑结果一样。
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

fn simulate(stim: &str, near: &str, out: &str, delay_ms: f32, ppm: f32, echo: f32, clean: bool) -> Result<()> {
    let x = wav::read(stim, RATE)?;
    let near = wav::read(near, RATE)?;
    let n = x.len();
    let mut rng = Lcg(7);

    // 喇叭那块卡的时钟快 ppm：同一段声音，麦克风这边录到的样本多一点点。
    let step = 1.0 / (1.0 + ppm as f64 * 1e-6);
    let drifted: Vec<f32> = (0..n)
        .map(|i| {
            let p = i as f64 * step;
            let j = p.floor() as usize;
            let t = (p - j as f64) as f32;
            let a = x.get(j).copied().unwrap_or(0.0);
            let b = x.get(j + 1).copied().unwrap_or(0.0);
            a + (b - a) * t
        })
        .collect();

    // 喇叭有点失真；房间：直达声加 40 个反射，150 ms 里衰减下去。
    let speaker: Vec<f32> = if clean { drifted } else { drifted.iter().map(|&v| (1.5 * v).tanh() / 1.5).collect() };
    let delay = (delay_ms / 1000.0 * RATE as f32) as usize;
    let mut taps = vec![(delay, echo)];
    for _ in 0..40 {
        let d = (rng.next().abs() * 0.15 * RATE as f32) as usize;
        let g = 0.3 * echo * rng.next() * (-(d as f32) / (0.05 * RATE as f32)).exp();
        taps.push((delay + d, g));
    }
    let mut mic = vec![0.0f32; n];
    for &(d, g) in &taps {
        for i in d..n {
            mic[i] += g * speaker[i - d];
        }
    }

    // 第 3 段：近端的人在说。
    let seg = &SEGMENTS[2];
    let r = stimulus::range(seg, 0.0, n);
    let mut near_track = vec![0.0f32; n];
    if !near.is_empty() {
        for (k, i) in r.enumerate() {
            near_track[i] = 0.3 * near[k % near.len()];
        }
    }
    for i in 0..n {
        mic[i] += near_track[i] + 0.001 * rng.next(); // 底噪约 -65 dBFS
    }
    wav::write(out, &mic, RATE)?;
    let near_path = format!("{out}.near.wav");
    wav::write(&near_path, &near_track, RATE)?;
    println!("假的麦克风录音 → {out}（延迟 {delay_ms} ms、时钟差 {ppm} ppm）；近端人声单独 → {near_path}");
    Ok(())
}

fn db(p: f64) -> f64 {
    10.0 * (p.max(1e-20)).log10()
}

fn power(s: &[f32]) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    s.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / s.len() as f64
}

fn run(refp: &str, micp: &str, outp: &str, near: Option<String>, ns: bool, hpf: bool, off: bool) -> Result<()> {
    let r = wav::read(refp, RATE)?;
    let m = wav::read(micp, RATE)?;
    let n = r.len().min(m.len()) / FRAME * FRAME;
    if n < FRAME * 100 {
        bail!("录音太短：{} 秒", n as f32 / RATE as f32);
    }

    let config = Config {
        echo_canceller: (!off).then(|| EchoCanceller {
            enforce_high_pass_filtering: hpf,
            ..Default::default()
        }),
        noise_suppression: ns.then(NoiseSuppression::default),
        ..Default::default()
    };
    let sc = StreamConfig::new(RATE, 1);
    let mut apm = AudioProcessing::builder().config(config).capture_config(sc).render_config(sc).build();

    let mut out = vec![0.0f32; n];
    let mut scratch = vec![0.0f32; FRAME];
    let mut took = Vec::with_capacity(n / FRAME);
    println!("每 10 秒：AEC 自己估的延迟、ERLE");
    for f in 0..n / FRAME {
        let a = f * FRAME;
        let t = Instant::now();
        apm.process_render_f32(&[&r[a..a + FRAME]], &mut [&mut scratch]).context("render")?;
        apm.process_capture_f32(&[&m[a..a + FRAME]], &mut [&mut out[a..a + FRAME]]).context("capture")?;
        took.push(t.elapsed().as_secs_f64() * 1e6);
        if f % 1000 == 999 {
            let s = apm.statistics();
            println!(
                "  {:>4.0} 秒  延迟 {:>4} ms  ERLE {:>5.1} dB",
                (f + 1) as f32 / 100.0,
                s.delay_ms.map_or("-".into(), |v| v.to_string()),
                s.echo_return_loss_enhancement.unwrap_or(f64::NAN)
            );
        }
    }
    wav::write(outp, &out, RATE)?;

    println!("\n每段（前 5 秒不算，滤波器在收敛）：");
    let floor = db(power(&out[stimulus::range(&SEGMENTS[0], 1.0, n)]));
    for seg in SEGMENTS {
        let rg = stimulus::range(seg, if seg.gain == 0.0 { 1.0 } else { 5.0 }, n);
        let (pm, po) = (power(&m[rg.clone()]), power(&out[rg.clone()]));
        if seg.gain == 0.0 {
            println!("  {:<4} 底噪：麦克风 {:>6.1} dBFS，消完 {:>6.1} dBFS", seg.name, db(pm), db(po));
        } else {
            println!(
                "  {:<4} 麦克风 {:>6.1} dBFS，消完 {:>6.1} dBFS，压下去 {:>5.1} dB{}",
                seg.name,
                db(pm),
                db(po),
                db(pm) - db(po),
                if db(po) - floor < 3.0 { "（到底噪了，实际还能更多）" } else { "" }
            );
        }
    }

    if let Some(np) = near {
        let nv = wav::read(&np, RATE)?;
        let rg = stimulus::range(&SEGMENTS[2], 5.0, n.min(nv.len()));
        // 输出和近端真值对齐（输出可能晚几毫秒），看像不像（相关系数）、响度剩多少。
        let near = &nv[rg.clone()];
        let likeness = |x: &[f32]| -> (f64, f64, usize) {
            let mut best = (f64::MIN, 0.0, 0);
            for lag in 0..(RATE as usize / 50) {
                let y = &x[rg.start + lag..rg.end.min(x.len())];
                let k = y.len().min(near.len());
                let (mut xy, mut yy, mut nn) = (0.0f64, 0.0f64, 0.0f64);
                for i in 0..k {
                    xy += near[i] as f64 * y[i] as f64;
                    yy += (y[i] as f64).powi(2);
                    nn += (near[i] as f64).powi(2);
                }
                let rho = xy / (yy * nn).sqrt().max(1e-20);
                if rho > best.0 {
                    best = (rho, (2.0 * db(xy / nn.max(1e-20))).max(-99.0), lag); // 投到近端上的振幅增益
                }
            }
            best
        };
        let (r0, _, _) = likeness(&m);
        let (r1, g1, lag) = likeness(&out);
        println!(
            "\n两边说（有近端的真值）：和近端的相关 消之前 {r0:.2}，消之后 {r1:.2}；近端响度 {:+.1} dB（输出晚 {:.1} ms）",
            g1,
            lag as f32 / RATE as f32 * 1000.0
        );
    }

    drift(&m, n);

    took.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = took.iter().sum::<f64>() / took.len() as f64;
    println!(
        "\n每帧（10 ms）用时：平均 {:.0} µs，p99 {:.0} µs，最长 {:.0} µs（平均占一个核的 {:.1}%）",
        mean,
        took[took.len() * 99 / 100],
        took[took.len() - 1],
        mean / 10_000.0 * 100.0
    );
    Ok(())
}

/// 每个扫频在麦克风里晚到多少（扫频和录音做互相关，取峰），再拟合一条直线：斜率就是时钟差。
fn drift(m: &[f32], n: usize) {
    let c = stimulus::chirp();
    let (lo, hi) = (-(RATE as i64) / 20, (RATE as i64) / 2); // -50 ms … 500 ms
    let mut pts = Vec::new();
    for p in stimulus::chirp_starts() {
        if p + c.len() + hi as usize >= n {
            break;
        }
        let corr = |lag: i64| -> f64 {
            let s = p as i64 + lag;
            if s < 0 {
                return 0.0;
            }
            c.iter().zip(&m[s as usize..]).map(|(a, b)| (*a as f64) * (*b as f64)).sum()
        };
        let (mut best, mut bv) = (lo, f64::MIN);
        for lag in lo..hi {
            let v = corr(lag);
            if v > bv {
                (best, bv) = (lag, v);
            }
        }
        // 抛物线插值到小于一个样本。
        let (y0, y2) = (corr(best - 1), corr(best + 1));
        let den = y0 - 2.0 * bv + y2;
        let frac = if den.abs() > 1e-12 { 0.5 * (y0 - y2) / den } else { 0.0 };
        pts.push((p as f64, best as f64 + frac));
    }
    if pts.len() < 3 {
        println!("\n扫频不够，算不了时钟差");
        return;
    }
    let k = pts.len() as f64;
    let (sx, sy) = pts.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
    let (mx, my) = (sx / k, sy / k);
    let sxy: f64 = pts.iter().map(|(x, y)| (x - mx) * (y - my)).sum();
    let sxx: f64 = pts.iter().map(|(x, _)| (x - mx).powi(2)).sum();
    let slope = sxy / sxx;
    let resid = (pts.iter().map(|(x, y)| (y - (my + slope * (x - mx))).powi(2)).sum::<f64>() / k).sqrt();
    let ms = |s: f64| s / RATE as f64 * 1000.0;
    println!(
        "\n扫频 {} 个：开头晚到 {:.1} ms，结尾 {:.1} ms；时钟差 {:+.1} ppm（拟合残差 {:.2} ms）",
        pts.len(),
        ms(pts[0].1),
        ms(pts[pts.len() - 1].1),
        slope * 1e6,
        ms(resid)
    );
}
