//! 摸底：在板子上边放边录（家庭时光屏 `.scratch/voice-call/spec.md`「摸底方案」）。不进镜像。
//!
//! ```text
//! probe stimulus.wav 输出目录 [--config /etc/qing.toml] [--play 卡,设备] [--capture 卡,设备] [--mixer 名字=值]...
//! ```
//!
//! 声卡默认照 `--config` 的 `[audio]`：`alsa` 是放音端，`capture` 是录音端（没写就同一个），`mixer` 照设。
//! 控制台 `/api/audio` 存的声卡盖过配置，probe 读不到：板子上放音、录音都走 Atom 时要写 `--play qatom,0`
//!（给了 `--play` 就不设配置里的混音器）。
//! 要先停掉 qaudio，声卡才让得出来。
//!
//! 写到输出目录：
//! - `ref.wav`：送给声卡的测试声（16 kHz），给 `aec run` 当参考；
//! - `mic.wav`：麦克风录到的（转成 16 kHz 单声道）；
//! - `clock.csv`：每次读写完两张卡各自累计的帧数和时间，算实际采样率。

#[path = "common/stimulus.rs"]
mod stimulus;

use anyhow::{bail, Context, Result};
use qaudio::alsa::{self, Direction, Pcm};
use qaudio::wav;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use stimulus::RATE;

const CAPTURE_TRIES: &[(u32, u32)] = &[(16_000, 1), (16_000, 2), (48_000, 1), (48_000, 2), (44_100, 1), (44_100, 2)];
/// 录到的交错样本，和每次读完的（累计帧数，秒）。
type Recorded = (Vec<i16>, Vec<(u64, f64)>);

const PLAYBACK_TRIES: &[(u32, u32)] = &[(48_000, 2), (48_000, 1), (44_100, 2), (44_100, 1), (16_000, 1), (16_000, 2)];

struct Audio {
    play: Option<String>,
    capture: Option<String>,
    mixer: Vec<String>,
}

/// 只读 `[audio]` 里的 `alsa`、`capture`、`mixer`：板子上的配置就这么写，不值得为它带一个 toml 库。
fn read_config(text: &str) -> Audio {
    let mut a = Audio { play: None, capture: None, mixer: Vec::new() };
    let (mut in_audio, mut in_mixer) = (false, false);
    let quoted = |s: &str| s.split('"').nth(1).map(str::to_string);
    for line in text.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') && !in_mixer {
            in_audio = l == "[audio]";
            continue;
        }
        if !in_audio {
            continue;
        }
        if in_mixer {
            a.mixer.extend(quoted(l));
            in_mixer = !l.contains(']');
        } else if let Some((k, v)) = l.split_once('=') {
            match k.trim() {
                "alsa" => a.play = quoted(v),
                "capture" => a.capture = quoted(v),
                "mixer" => {
                    let v = v.trim();
                    a.mixer.extend(v.split(',').filter_map(quoted));
                    in_mixer = v.starts_with('[') && !v.contains(']');
                }
                _ => {}
            }
        }
    }
    a
}

fn open_any(spec: &str, dir: Direction, tries: &[(u32, u32)]) -> Result<Pcm> {
    let (card, dev) = alsa::parse_spec(spec, dir).with_context(|| format!("找不到声卡 {spec}"))?;
    let mut why = Vec::new();
    for &(rate, ch) in tries {
        match Pcm::open(card, dev, dir, rate, ch) {
            Ok(p) => {
                println!("{:?} {spec}（卡 {card} 设备 {dev}）：{rate} Hz × {ch} 声道，period {} 帧", dir, p.period_frames);
                return Ok(p);
            }
            Err(e) => why.push(format!("{rate}×{ch}：{e}")),
        }
    }
    bail!("{spec} 没有能用的参数：{}", why.join("；"))
}

/// 帧数对时间做直线拟合，斜率就是实际采样率。前 2 秒不算（缓冲区在填）。
fn rate_of(points: &[(u64, f64)]) -> Option<f64> {
    let p: Vec<_> = points.iter().filter(|(_, t)| *t > 2.0).collect();
    if p.len() < 10 {
        return None;
    }
    let k = p.len() as f64;
    let (mt, mf) = (p.iter().map(|x| x.1).sum::<f64>() / k, p.iter().map(|x| x.0 as f64).sum::<f64>() / k);
    let num: f64 = p.iter().map(|x| (x.1 - mt) * (x.0 as f64 - mf)).sum();
    let den: f64 = p.iter().map(|x| (x.1 - mt).powi(2)).sum();
    Some(num / den)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        bail!("用法见 examples/probe.rs 开头");
    }
    let (stim_path, out_dir) = (&args[0], PathBuf::from(&args[1]));
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let config = flag("--config").unwrap_or_else(|| "/etc/qing.toml".into());
    let mut audio = match std::fs::read_to_string(&config) {
        Ok(t) => read_config(&t),
        Err(_) => Audio { play: None, capture: None, mixer: Vec::new() },
    };
    if let Some(v) = flag("--play") {
        // 换了卡，配置里的混音器是给原来那块卡的，不设。
        audio.play = Some(v);
        audio.mixer.clear();
    }
    if let Some(v) = flag("--capture") {
        audio.capture = Some(v);
    }
    let extra: Vec<String> =
        args.windows(2).filter(|w| w[0] == "--mixer").map(|w| w[1].clone()).collect();
    if !extra.is_empty() {
        audio.mixer = extra;
    }
    let play = audio.play.clone().unwrap_or_else(|| "auto".into());
    let capture = audio.capture.clone().unwrap_or_else(|| play.clone());
    std::fs::create_dir_all(&out_dir)?;
    println!("声卡：\n{}", std::fs::read_to_string("/proc/asound/cards").unwrap_or_default());

    // 混音器先设：板载声卡不接通路开不了播放端。
    let (pcard, _) = alsa::parse_spec(&play, Direction::Playback).with_context(|| format!("找不到放音端 {play}"))?;
    for m in &audio.mixer {
        match alsa::parse_mixer(m) {
            Some((k, v)) => {
                if let Err(e) = alsa::mixer_set(pcard, k, v) {
                    println!("混音器 {m}：{e:#}");
                }
            }
            None => println!("混音器要写成 名字=值：{m}"),
        }
    }
    let mut spk = open_any(&play, Direction::Playback, PLAYBACK_TRIES)?;
    let mut mic = open_any(&capture, Direction::Capture, CAPTURE_TRIES)?;

    let stim = wav::read(stim_path, RATE)?;
    wav::write(out_dir.join("ref.wav"), &stim, RATE)?;
    let (prate, pch) = (spk.rate, spk.channels as usize);
    let mut out: Vec<i16> = Vec::new();
    for s in wav::resample(&stim, RATE, prate) {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend(std::iter::repeat_n(v, pch));
    }
    // 尾巴 1 秒静音：最后一个扫频的回声也录进来。
    out.extend(std::iter::repeat_n(0, prate as usize * pch));

    let t0 = Instant::now();
    let stop = Arc::new(AtomicBool::new(false));
    let (mrate, mch, mperiod) = (mic.rate, mic.channels as usize, mic.period_frames as usize);
    let stop2 = stop.clone();
    let rec = std::thread::spawn(move || -> Result<Recorded> {
        mic.start()?;
        let mut buf = vec![0i16; mperiod * mch];
        let (mut all, mut ticks, mut frames) = (Vec::new(), Vec::new(), 0u64);
        while !stop2.load(Ordering::Relaxed) {
            let n = mic.read(&mut buf)?;
            all.extend_from_slice(&buf[..n * mch]);
            frames += n as u64;
            ticks.push((frames, t0.elapsed().as_secs_f64()));
        }
        Ok((all, ticks))
    });

    // 放：一个 period 一个 period 写，写完记一次。
    println!("开始放，{:.0} 秒。第 {:.0}–{:.0} 秒请在屏前说话。", stimulus::total_secs(), stimulus::SEGMENTS[2].start, stimulus::SEGMENTS[2].end);
    let step = spk.period_frames as usize * pch;
    let mut pticks = Vec::new();
    let mut written = 0u64;
    let mut said = 0usize;
    for chunk in out.chunks(step) {
        spk.write(chunk)?;
        written += (chunk.len() / pch) as u64;
        pticks.push((written, t0.elapsed().as_secs_f64()));
        let sec = (written / prate as u64) as usize;
        if sec / 30 != said / 30 {
            said = sec;
            let seg = stimulus::SEGMENTS.iter().find(|s| (s.start as usize..s.end as usize).contains(&sec));
            println!("  {sec} 秒{}", seg.map_or(String::new(), |s| format!("（{}）", s.name)));
        }
    }
    spk.drain()?;
    stop.store(true, Ordering::Relaxed);
    let (raw, cticks) = rec.join().unwrap()?;

    let mono: Vec<f32> = raw.chunks(mch).map(|c| c.iter().map(|&v| v as f32 / 32768.0).sum::<f32>() / mch as f32).collect();
    wav::write(out_dir.join("mic.wav"), &wav::resample(&mono, mrate, RATE), RATE)?;

    let mut csv = std::fs::File::create(out_dir.join("clock.csv"))?;
    writeln!(csv, "dev,frames,secs")?;
    for (f, t) in &pticks {
        writeln!(csv, "play,{f},{t:.6}")?;
    }
    for (f, t) in &cticks {
        writeln!(csv, "capture,{f},{t:.6}")?;
    }

    let (pr, cr) = (rate_of(&pticks), rate_of(&cticks));
    if let (Some(pr), Some(cr)) = (pr, cr) {
        let (pp, cp) = ((pr / prate as f64 - 1.0) * 1e6, (cr / mrate as f64 - 1.0) * 1e6);
        println!(
            "按 CPU 的钟量：放音 {pr:.2} Hz（{pp:+.1} ppm），录音 {cr:.2} Hz（{cp:+.1} ppm），两块卡差 {:+.1} ppm",
            pp - cp
        );
    }
    println!("写好了：{}/ref.wav、mic.wav、clock.csv", out_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_board_audio_section() {
        let a = super::read_config(
            "[net]\nalsa = \"no\"\n[audio]\nenabled = true\nalsa = \"ArduinoImolaHPH,1\"   # 板载\nmixer = [\n  \"A B=1\",\n  \"C=LOHIFI\",\n]\nmemory_mb = 1024\n[bridge]\n",
        );
        assert_eq!(a.play.as_deref(), Some("ArduinoImolaHPH,1"));
        assert_eq!(a.capture, None);
        assert_eq!(a.mixer, vec!["A B=1", "C=LOHIFI"]);
    }

    #[test]
    fn reads_the_real_board_config() {
        let a = super::read_config(include_str!("../../../image/machine/desk/qing.toml"));
        assert_eq!(a.play.as_deref(), Some("ArduinoImolaHPH,1"));
        assert_eq!(a.mixer.len(), 9, "{:?}", a.mixer);
        assert!(a.mixer.iter().all(|m| m.contains('=')));
    }
}
