//! 感官进程 `qing-sense`。
//!
//! 由核心起，走 stdio，一行一条 JSON：
//!
//! 它说（stdout）：
//!   {"event":"ready"}
//!   {"event":"wake","keyword":"你好小擎"}
//!   {"event":"heard","text":"把灯调到30%"}
//!   {"event":"sleep"}
//!   {"event":"said","text":"..."}
//!
//! 核心说（stdin）：
//!   {"cmd":"say","text":"..."}      合成并播放（或写文件）
//!   {"cmd":"wake"}                  按键说话：当作听到了名字
//!   {"cmd":"hush"}                  闭嘴
//!   {"cmd":"quit"}
//!
//! 音频从哪来：`--alsa 设备`（auto 或 card,dev）或 `--wav 文件` 当麦克风。
//! 声音去哪：`--alsa` 的播放端，或 `--out-dir 目录` 写成 WAV。
//! 说话的时候耳朵只听唤醒词，不断句：没有回声消除，别让它听见自己。

use anyhow::{Context, Result};
use qing_sense::alsa::{self, Direction, Pcm};
use qing_sense::ear::{Ear, EarConfig, EarEvent};
use qing_sense::mouth::Mouth;
use qing_sense::{wav, Models, SAMPLE_RATE};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

struct Args {
    models: PathBuf,
    wav: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    alsa: Option<String>,
    keywords: Vec<String>,
    realtime: bool,
    no_ear: bool,
    transcribe: Option<PathBuf>,
    tts: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args {
        models: PathBuf::from("image/out/models"),
        wav: None,
        out_dir: None,
        alsa: None,
        keywords: Vec::new(),
        realtime: false,
        no_ear: false,
        transcribe: None,
        tts: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--models" => a.models = it.next().map(PathBuf::from).unwrap_or(a.models),
            "--wav" => a.wav = it.next().map(PathBuf::from),
            "--out-dir" => a.out_dir = it.next().map(PathBuf::from),
            "--alsa" => a.alsa = it.next(),
            "--keyword" => a.keywords.extend(it.next()),
            "--realtime" => a.realtime = true,
            "--no-ear" => a.no_ear = true,
            "--transcribe" => a.transcribe = it.next().map(PathBuf::from),
            "--tts" => a.tts = it.next(),
            "-h" | "--help" => {
                println!("qing-sense --models DIR [--alsa auto|card,dev] [--wav FILE] [--out-dir DIR] [--keyword '…@你好小擎'] [--realtime] [--no-ear] [--transcribe FILE]");
                std::process::exit(0);
            }
            _ => {}
        }
    }
    a
}

fn emit(v: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

/// 麦克风：一块一块 16 kHz 单声道样本。
enum Mic {
    None,
    File {
        samples: Vec<f32>,
        pos: usize,
        t0: Instant,
        realtime: bool,
    },
    Alsa(mpsc::Receiver<Vec<f32>>),
}

/// 音箱：把合成的话放出去。
enum Speaker {
    None,
    Dir {
        dir: PathBuf,
        n: u32,
    },
    Alsa {
        tx: mpsc::Sender<(Vec<f32>, u32)>,
        hush: Arc<AtomicBool>,
        busy: Arc<AtomicBool>,
    },
}

fn main() -> Result<()> {
    let args = parse_args();
    let models = Models::new(&args.models).with_tts(args.tts.clone());
    models.check()?;

    let mut cfg = EarConfig::default();
    if !args.keywords.is_empty() {
        cfg.keywords = args.keywords.clone();
    }
    let mut ear = if args.no_ear {
        None
    } else {
        Some(Ear::new(&models, cfg)?)
    };
    if let Some(p) = &args.transcribe {
        let samples = wav::read(p, SAMPLE_RATE)?;
        let text = ear
            .as_mut()
            .context("--transcribe 要有耳朵")?
            .transcribe(&samples);
        println!("{text}");
        return Ok(());
    }
    let mut mouth = Mouth::new(&models)?;

    // 核心的命令从 stdin 来，放到一个线程里读。
    let (cmd_tx, cmd_rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if cmd_tx.send(v).is_err() {
                    break;
                }
            }
        }
        let _ = cmd_tx.send(json!({ "cmd": "quit" }));
    });

    // 麦克风。
    let mut mic = match (&args.wav, &args.alsa) {
        (Some(p), _) => Mic::File {
            samples: wav::read(p, SAMPLE_RATE)
                .with_context(|| format!("读不了 {}", p.display()))?,
            pos: 0,
            t0: Instant::now(),
            realtime: args.realtime,
        },
        (None, Some(spec)) if ear.is_some() => match open_capture(spec) {
            Ok(rx) => Mic::Alsa(rx),
            Err(e) => {
                emit(json!({ "event": "error", "what": format!("麦克风打不开：{e}") }));
                Mic::None
            }
        },
        _ => Mic::None,
    };

    // 音箱。
    let mut speaker = match (&args.out_dir, &args.alsa) {
        (Some(dir), _) => {
            std::fs::create_dir_all(dir)?;
            Speaker::Dir {
                dir: dir.clone(),
                n: 0,
            }
        }
        (None, Some(spec)) => match open_playback(spec) {
            Ok(s) => s,
            Err(e) => {
                emit(json!({ "event": "error", "what": format!("音箱打不开：{e}") }));
                Speaker::None
            }
        },
        _ => Speaker::None,
    };

    emit(json!({
        "event": "ready",
        "ear": ear.is_some(),
        "mic": match mic { Mic::None => "none", Mic::File { .. } => "file", Mic::Alsa(_) => "alsa" },
        "speaker": match speaker { Speaker::None => "none", Speaker::Dir { .. } => "dir", Speaker::Alsa { .. } => "alsa" },
    }));

    let chunk = (SAMPLE_RATE / 50) as usize;
    let mut eof_sent = false;

    loop {
        // 先处理命令。
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd["cmd"].as_str() {
                Some("say") => {
                    let text = speakable(cmd["text"].as_str().unwrap_or(""));
                    if text.is_empty() {
                        continue;
                    }
                    let t0 = Instant::now();
                    emit(json!({ "event": "saying", "chars": text.chars().count() }));
                    match mouth.say(&text) {
                        Ok(speech) => {
                            let secs = speech.samples.len() as f32 / speech.sample_rate as f32;
                            emit(
                                json!({ "event": "synth", "secs": secs, "took_ms": t0.elapsed().as_millis() as u64 }),
                            );
                            match &mut speaker {
                                Speaker::Dir { dir, n } => {
                                    *n += 1;
                                    let path = dir.join(format!("said-{n:03}.wav"));
                                    wav::write(&path, &speech.samples, speech.sample_rate)?;
                                    emit(
                                        json!({ "event": "said", "text": text, "wav": path, "secs": secs }),
                                    );
                                }
                                Speaker::Alsa { tx, hush, .. } => {
                                    hush.store(false, Ordering::Relaxed);
                                    let _ = tx.send((speech.samples, speech.sample_rate));
                                    emit(json!({ "event": "said", "text": text, "secs": secs }));
                                }
                                Speaker::None => emit(
                                    json!({ "event": "said", "text": text, "secs": secs, "silent": true }),
                                ),
                            }
                        }
                        Err(e) => emit(json!({ "event": "error", "what": e.to_string() })),
                    }
                }
                Some("hush") => {
                    if let Speaker::Alsa { hush, .. } = &speaker {
                        hush.store(true, Ordering::Relaxed);
                    }
                }
                Some("wake") => {
                    if let Some(ear) = ear.as_mut() {
                        ear.wake();
                        emit(json!({ "event": "wake", "keyword": "按键" }));
                    }
                }
                Some("quit") => return Ok(()),
                _ => {}
            }
        }

        // 再喂一块音频。说话的时候只听唤醒词。
        let speaking =
            matches!(&speaker, Speaker::Alsa { busy, .. } if busy.load(Ordering::Relaxed));
        if let Some(ear) = ear.as_mut() {
            ear.set_speaking(speaking);
        }
        let got: Option<Vec<f32>> = match &mut mic {
            Mic::None => None,
            Mic::File {
                samples,
                pos,
                t0,
                realtime,
            } => {
                if *pos < samples.len() {
                    let end = (*pos + chunk).min(samples.len());
                    let out = samples[*pos..end].to_vec();
                    *pos = end;
                    if *realtime {
                        let should = Duration::from_secs_f64(*pos as f64 / SAMPLE_RATE as f64);
                        if let Some(wait) = should.checked_sub(t0.elapsed()) {
                            std::thread::sleep(wait);
                        }
                    }
                    Some(out)
                } else {
                    if !eof_sent {
                        if let Some(ear) = ear.as_mut() {
                            for ev in ear.flush() {
                                emit(event_json(ev));
                            }
                        }
                        emit(json!({ "event": "eof" }));
                        eof_sent = true;
                    }
                    None
                }
            }
            Mic::Alsa(rx) => match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(v) => Some(v),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    emit(json!({ "event": "error", "what": "麦克风没了" }));
                    mic = Mic::None;
                    None
                }
            },
        };
        match (got, ear.as_mut()) {
            (Some(samples), Some(ear)) => {
                for ev in ear.push(&samples) {
                    emit(event_json(ev));
                }
            }
            (None, _) => std::thread::sleep(Duration::from_millis(20)),
            _ => {}
        }
    }
}

/// 采集按这个顺序试：越靠前越省事（不用转）。
const CAPTURE_TRIES: &[(u32, u32)] = &[
    (16_000, 1),
    (16_000, 2),
    (48_000, 1),
    (48_000, 2),
    (44_100, 1),
    (44_100, 2),
    (32_000, 1),
    (32_000, 2),
    (8_000, 1),
];
/// 播放按这个顺序试。
const PLAYBACK_TRIES: &[(u32, u32)] = &[
    (48_000, 2),
    (48_000, 1),
    (44_100, 2),
    (44_100, 1),
    (22_050, 1),
    (22_050, 2),
    (16_000, 1),
    (16_000, 2),
    (8_000, 1),
];

/// 一个一个试，开到为止；都不行就把每个为什么不行都说出来。
fn open_any(card: u32, dev: u32, dir: Direction, tries: &[(u32, u32)]) -> Result<Pcm> {
    let mut why = Vec::new();
    for &(rate, ch) in tries {
        match Pcm::open(card, dev, dir, rate, ch) {
            Ok(p) => {
                eprintln!(
                    "[sense] {} 用 {rate} Hz × {ch} 声道",
                    if dir == Direction::Capture {
                        "采集"
                    } else {
                        "播放"
                    }
                );
                return Ok(p);
            }
            Err(e) => why.push(format!("{rate}×{ch}：{e}")),
        }
    }
    anyhow::bail!("声卡没有一种能用的参数：{}", why.join("；"))
}

/// 采集线程：20 ms 一块，转成 16 kHz 单声道 f32。
fn open_capture(spec: &str) -> Result<mpsc::Receiver<Vec<f32>>> {
    let (card, dev) = alsa::parse_spec(spec, Direction::Capture).context("没有采集设备")?;
    // 先试单声道 16 kHz；USB 声卡多半只认 48 k 或 44.1 k、双声道，那就开它认的，自己转。
    let mut pcm = open_any(card, dev, Direction::Capture, CAPTURE_TRIES)?;
    let native = pcm.rate == SAMPLE_RATE;
    pcm.start()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let frames = pcm.period_frames as usize;
        let mut buf = vec![0i16; frames * pcm.channels as usize];
        loop {
            let n = match pcm.read(&mut buf) {
                Ok(n) => n,
                Err(_) => break,
            };
            let ch = pcm.channels as usize;
            let mono: Vec<f32> = buf[..n * ch]
                .chunks(ch)
                .map(|c| c.iter().map(|&s| s as f32 / 32768.0).sum::<f32>() / ch as f32)
                .collect();
            let out = if native {
                mono
            } else {
                wav::resample(&mono, pcm.rate, SAMPLE_RATE)
            };
            if tx.send(out).is_err() {
                break;
            }
        }
    });
    Ok(rx)
}

/// 播放线程：收到一段话就放，`hush` 为真立刻停。
fn open_playback(spec: &str) -> Result<Speaker> {
    let (card, dev) = alsa::parse_spec(spec, Direction::Playback).context("没有播放设备")?;
    let mut pcm = open_any(card, dev, Direction::Playback, PLAYBACK_TRIES)?;
    let (tx, rx) = mpsc::channel::<(Vec<f32>, u32)>();
    let hush = Arc::new(AtomicBool::new(false));
    let busy = Arc::new(AtomicBool::new(false));
    let (hush2, busy2) = (hush.clone(), busy.clone());
    // 流一直开着：没话说就灌静音。不停不启，就没有欠载和重启的事。
    std::thread::spawn(move || {
        let ch = pcm.channels as usize;
        let step = pcm.period_frames as usize;
        let silence = vec![0i16; step * ch];
        let mut queue: std::collections::VecDeque<(Vec<f32>, u32)> =
            std::collections::VecDeque::new();
        loop {
            while let Ok(item) = rx.try_recv() {
                queue.push_back(item);
            }
            let Some((samples, rate)) = queue.pop_front() else {
                if pcm.write(&silence).is_err() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                continue;
            };
            busy2.store(true, Ordering::Relaxed);
            let t0 = Instant::now();
            let samples = wav::resample(&samples, rate, pcm.rate);
            let mut cut = false;
            for frame_chunk in samples.chunks(step) {
                if hush2.load(Ordering::Relaxed) {
                    cut = true;
                    queue.clear();
                    break;
                }
                let mut buf = Vec::with_capacity(frame_chunk.len() * ch);
                for &s in frame_chunk {
                    let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                    for _ in 0..ch {
                        buf.push(v);
                    }
                }
                if let Err(e) = pcm.write(&buf) {
                    emit(json!({ "event": "error", "what": format!("播放失败：{e}") }));
                    break;
                }
            }
            emit(
                json!({ "event": "played", "secs": samples.len() as f32 / pcm.rate as f32, "took_ms": t0.elapsed().as_millis() as u64, "cut": cut }),
            );
            busy2.store(false, Ordering::Relaxed);
        }
    });
    Ok(Speaker::Alsa { tx, hush, busy })
}

/// 把念不出来的符号去掉：引号、括号、箭头之类。
fn speakable(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !matches!(
                c,
                '「' | '」'
                    | '『'
                    | '』'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '"'
                    | '\''
                    | '《'
                    | '》'
                    | '→'
                    | '·'
                    | '#'
                    | '*'
                    | '`'
            )
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn event_json(ev: EarEvent) -> Value {
    match ev {
        EarEvent::Wake(k) => json!({ "event": "wake", "keyword": k }),
        EarEvent::Heard(t) => json!({ "event": "heard", "text": t }),
        EarEvent::Sleep => json!({ "event": "sleep" }),
    }
}
