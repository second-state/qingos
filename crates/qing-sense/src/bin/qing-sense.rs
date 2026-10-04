//! 感官进程 `qing-sense`。
//!
//! 由核心起，走 stdio，一行一条 JSON：
//!
//! 它说（stdout）：
//!   {"event":"ready"}
//!   {"event":"wake","keyword":"你好擎"}
//!   {"event":"heard","text":"把灯调到30%"}
//!   {"event":"sleep"}
//!   {"event":"said","text":"..."}
//!
//! 核心说（stdin）：
//!   {"cmd":"say","text":"..."}      合成并播放（或写文件）
//!   {"cmd":"wake"}                  按键说话：当作听到了名字
//!   {"cmd":"quit"}
//!
//! 音频从哪来：`--wav 文件` 当麦克风（测试），以后是 `--alsa 设备`。
//! 声音去哪：`--out-dir 目录` 把合成的话写成 WAV（测试），以后是 ALSA。

use anyhow::{Context, Result};
use qing_sense::ear::{Ear, EarConfig, EarEvent};
use qing_sense::mouth::Mouth;
use qing_sense::{wav, Models, SAMPLE_RATE};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct Args {
    models: PathBuf,
    wav: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    keywords: Vec<String>,
    realtime: bool,
    no_ear: bool,
    transcribe: Option<PathBuf>,
}

fn parse_args() -> Args {
    let mut a = Args {
        models: PathBuf::from("image/out/models"),
        wav: None,
        out_dir: None,
        keywords: Vec::new(),
        realtime: false,
        no_ear: false,
        transcribe: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--models" => a.models = it.next().map(PathBuf::from).unwrap_or(a.models),
            "--wav" => a.wav = it.next().map(PathBuf::from),
            "--out-dir" => a.out_dir = it.next().map(PathBuf::from),
            "--keyword" => a.keywords.extend(it.next()),
            "--realtime" => a.realtime = true,
            "--no-ear" => a.no_ear = true,
            "--transcribe" => a.transcribe = it.next().map(PathBuf::from),
            "-h" | "--help" => {
                println!("qing-sense --models DIR [--wav FILE] [--out-dir DIR] [--keyword 'n ǐ h ǎo q íng @你好擎'] [--realtime] [--no-ear]");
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

fn main() -> Result<()> {
    let args = parse_args();
    let models = Models::new(&args.models);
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
    emit(json!({ "event": "ready", "ear": ear.is_some() }));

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

    // 麦克风：现在只有文件。按 20 ms 一块喂。
    let mic: Vec<f32> = match &args.wav {
        Some(p) => wav::read(p, SAMPLE_RATE).with_context(|| format!("读不了 {}", p.display()))?,
        None => Vec::new(),
    };
    let chunk = (SAMPLE_RATE / 50) as usize;
    let mut pos = 0;
    let mut said_n = 0;
    let t0 = Instant::now();

    loop {
        // 先处理命令。
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd["cmd"].as_str() {
                Some("say") => {
                    let text = speakable(cmd["text"].as_str().unwrap_or(""));
                    if text.is_empty() {
                        continue;
                    }
                    match mouth.say(&text) {
                        Ok(speech) => {
                            if let Some(dir) = &args.out_dir {
                                std::fs::create_dir_all(dir)?;
                                said_n += 1;
                                let path = dir.join(format!("said-{said_n:03}.wav"));
                                wav::write(&path, &speech.samples, speech.sample_rate)?;
                                emit(
                                    json!({ "event": "said", "text": text, "wav": path, "secs": speech.samples.len() as f32 / speech.sample_rate as f32 }),
                                );
                            } else {
                                emit(
                                    json!({ "event": "said", "text": text, "secs": speech.samples.len() as f32 / speech.sample_rate as f32 }),
                                );
                            }
                        }
                        Err(e) => emit(json!({ "event": "error", "what": e.to_string() })),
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

        // 再喂一块音频。
        if let Some(ear) = ear.as_mut() {
            if pos < mic.len() {
                let end = (pos + chunk).min(mic.len());
                for ev in ear.push(&mic[pos..end]) {
                    emit(event_json(ev));
                }
                pos = end;
                if args.realtime {
                    let should = Duration::from_secs_f64(pos as f64 / SAMPLE_RATE as f64);
                    if let Some(wait) = should.checked_sub(t0.elapsed()) {
                        std::thread::sleep(wait);
                    }
                }
                continue;
            } else if args.wav.is_some() && pos == mic.len() {
                for ev in ear.flush() {
                    emit(event_json(ev));
                }
                emit(json!({ "event": "eof" }));
                pos += 1; // 只冲一次
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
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
