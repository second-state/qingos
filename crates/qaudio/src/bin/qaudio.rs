//! 音频进程 `qaudio`。
//!
//! 由核心起，走 stdio，一行一条 JSON：
//!
//! 它说（stdout）：
//!   {"event":"ready"}
//!   {"event":"device","which":"mic","open":false,"why":"..."}        麦克风（mic）、音箱（speaker）开上了、打不开、断了；变了才说
//!   {"event":"word","text":"坐下"}                                    认命令词的芯片认出的一个词（ADR 0024；芯片还没接上）
//!   {"event":"hearing","pcm":"<base64>"}                              正在说的这句的一小段（16 kHz 单声道 16 位小端），都在 recorded 前面
//!   {"event":"recorded","wav":"/tmp/.../heard-001.wav","secs":2.1}   一句话的录音，识别归运行时
//!   {"event":"sleep"}
//!   {"event":"barge"}                                                 设备在说话时人开口了（开了 --barge）：在放的已经停了，这句在听
//!   {"event":"wake","word":"小糯小糯"}                                  认到唤醒词了（给了 --wake-model）：在放的已经停了，叮过了，在听
//!   {"event":"clip","id":7,"wav":"/tmp/.../clip-001.wav","secs":8.2}   给 app 录的一段（不成是 "error"）
//!   {"event":"said","text":"..."}
//!   {"event":"eof"}                                                   当麦克风的文件（--wav）放完了
//!   {"event":"mic","v":0.42}                                          在听人说话时一秒二十次：麦克风多响（0 到 1，按分贝摆），不听了报一次 0（屏上的声波）
//!   {"event":"level","v":0.42}                                        放着话时一秒二十次：这一小段多响（0 到 1，不算音量旋钮），放完报一次 0（画布的嘴，ADR 0058）
//!   {"event":"call","id":9,"error":"..."}                             通话开不了
//!   {"event":"hangup","id":9,"secs":31.5}                              通话结束了（没有音箱时多一个 "heard"：对方的声音存成的文件）
//!   {"event":"capture_mixer","card":1,"controls":["…=6144"]}           录音卡的混音器设上了（值和卡变了才说）
//!   {"event":"tuned","gain_db":40,"threshold":0.02,"silence_secs":0.9,"capture_mixer":null}  照 tune 调好了
//!
//! 运行时说（stdin）：
//!   {"cmd":"say","text":"...","wav":"..."}   wav 有就放这个文件（声音是 app 的卡带来的，运行时存成文件）；没有就只回 said
//!   {"cmd":"play","wav":"..."}               放运行时合成的一句（speak 角色）。排在前面的后面
//!   {"cmd":"wake"}                           人按了说话键：在放的停掉，叮一声，开始听
//!   {"cmd":"wake","hold":true}               人按住了说话键：同上，可是不按停顿断句，等 done（ADR 0077）
//!   {"cmd":"done"}                           人说完了：正在录的这句现在交出去
//!   {"cmd":"follow","open":true}             回答都交过来了：前面的放完，open 就开追问窗口，不然这次听结束
//!   {"cmd":"volume","level":70}              喇叭音量 0..100（旋钮转的）。没在放就嘀一声，人听得出多响
//!   {"cmd":"tune","gain_db":40,"threshold":0.02,"silence_secs":0.9,"capture_mixer":["Mic Capture Volume=6144"]}
//!                                            调麦克风（控制台设的），马上生效。没写或 null 的项不变
//!   {"cmd":"sleep"}                          不听了：录了一半的不要
//!   {"cmd":"record","id":7}                  给 app 录一段（ADR 0018）：在听的不听了，叮一声开始录，不断句，最长 60 秒
//!   {"cmd":"stop","id":7,"send":true}        停下这一段：send 就交出去，不然扔掉
//!   {"cmd":"call","id":9}                    通话（ADR 0019）：在听的不听了，叮一声，开始。帧走 `--call-fd` 那条
//!   {"cmd":"hangup","id":9}                  挂断
//!   {"cmd":"mute","on":true}                 通话时静音：只停麦克风（发全零的帧），对方的声音照放
//!   {"cmd":"hush"}                           闭嘴
//!   {"cmd":"spot","on":false}                认不认唤醒词。静音时运行时说 false
//!   {"cmd":"listen_sound","wav":"..."}       换开始听的声音（ADR 0073）：app 交的一段，最长 1.5 秒。wav 是 null 换回叮
//!   {"cmd":"words","list":["全部停下","坐下"]}   命令词表：交给认命令词的芯片（ADR 0024；芯片还没接上，先只记日志）
//!   {"cmd":"quit"}
//!
//! 音频从哪来：`--alsa 设备`（auto 或 card,dev；录音端和播放端不同就再给 `--capture 设备`）或 `--wav 文件` 当麦克风（文件从第一次按键开始放）。
//! 声音去哪：`--alsa` 的播放端。录音写到 `--out-dir 目录`（默认临时目录）。
//! 麦克风太小（掌机的 USB 耳机）：`--capture-mixer 名字=值` 在录音卡每次开上时设，`--gain-db` 放大样本，`--threshold` 改门限。
//! 多声道的麦克风（阵列）：`--capture-channel N` 只取第 N 路（从 0 数）；不给是各路平均。
//! 说话的时候耳朵不断句：没有回声消除，别让它听见自己。
//! 给了 `--barge`（插话，ADR 0024）：麦克风的声音先消掉回声再给耳朵，说话时也断句。设备在说话时人开口了，
//! 在放的停掉，直接开始听这句，先说 `{"event":"barge"}`。只在有音箱时有用：回声消除要知道喇叭放了什么。
//! 给了 `--wake-model 目录 --wake-word 名字 --wake-tokens "x iǎo n uò"`（ADR 0071）：没在听的时候一直认唤醒词，认到了和 `wake` 命令一样开始听。
//! 声音只在这个进程里算。说话的时候不认（自己的声音会叫醒自己），开了 `--barge` 就用消过回声的声音认。`--wake-threshold` 改门限。
//! `--listen-sound 文件`（ADR 0073）：开始听人说话时（`wake` 命令、认到唤醒词）放这段，不放叮。给 app 录、打电话照旧叮。
//! 给 app 录的时候：点说话键、「说完了」都是这段录完、交出去；来了要放的声音不放（不然录进去）。
//! 通话的时候：麦克风的声音消掉回声，一帧一帧发到 `--call-fd`；那里来的帧排着放。说话键不管用，来了要放的声音不放。
//! `--call-fd` 是运行时给的一条 unix 数据报 socket（socketpair），一条消息一帧：16 kHz、单声道、16 位小端，20 ms。
//! 整屏 app 的声音（ADR 0030）也走这条：前面多一个字节 `G`，长度是单数。它和要放的话混在一起放，不排队。

#[macro_use]
extern crate qlog;

use anyhow::{Context, Result};
use qaudio::alsa::{self, Direction, Pcm};
use qaudio::barge::{Barge, Far};
use qaudio::call::Call;
use qaudio::clip::Clip;
use qaudio::ear::{Ear, EarConfig, EarEvent};
use qaudio::{wav, SAMPLE_RATE};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

struct Args {
    wav: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    alsa: Option<String>,
    /// 录音端；没给用 `alsa`。
    capture: Option<String>,
    /// 声卡开好以后要设的混音器控件：`名字=值`。
    mixer: Vec<String>,
    /// 录音卡每次开上以后要设的混音器控件（USB 声卡插上时麦克风音量常是最小）。
    capture_mixer: Vec<String>,
    /// 多响算有人说话；没给用 `EarConfig` 的默认。
    threshold: Option<f32>,
    /// 麦克风的数字增益（dB）：麦克风本身太小时放大。
    gain_db: f32,
    /// 停多久算一句说完（秒）；没给用 `EarConfig` 的默认。
    silence_secs: Option<f32>,
    /// 多声道的麦克风只取这一路；没给是各路平均。
    capture_channel: Option<usize>,
    /// 喇叭音量 0..100。
    volume: u32,
    realtime: bool,
    /// 通话的帧走这个文件描述符。
    call_fd: Option<i32>,
    /// 插话（ADR 0024）：说话时也听，消掉回声，人开口就停下来听。
    barge: bool,
    /// 静音这么久就关掉播放端（ADR 0091）。没给是一直开着。
    idle_close: Option<Duration>,
    /// 唤醒词（ADR 0071）：模型的目录、名字、模型认的写法、门限。
    wake_model: Option<PathBuf>,
    wake_word: String,
    wake_tokens: String,
    wake_threshold: f32,
    /// 开始听的声音（ADR 0073）：app 交的一段 WAV。没给是叮。
    listen_sound: Option<PathBuf>,
}

fn parse_args() -> Args {
    let mut a = Args {
        wav: None,
        out_dir: None,
        alsa: None,
        capture: None,
        mixer: Vec::new(),
        capture_mixer: Vec::new(),
        threshold: None,
        gain_db: 0.0,
        silence_secs: None,
        capture_channel: None,
        volume: 100,
        realtime: false,
        call_fd: None,
        barge: false,
        idle_close: None,
        wake_model: None,
        wake_word: String::new(),
        wake_tokens: String::new(),
        wake_threshold: 0.25,
        listen_sound: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--wav" => a.wav = it.next().map(PathBuf::from),
            "--out-dir" => a.out_dir = it.next().map(PathBuf::from),
            "--alsa" => a.alsa = it.next(),
            "--capture" => a.capture = it.next(),
            "--mixer" => a.mixer.extend(it.next()),
            "--capture-mixer" => a.capture_mixer.extend(it.next()),
            "--threshold" => a.threshold = it.next().and_then(|v| v.parse().ok()),
            "--silence-secs" => a.silence_secs = it.next().and_then(|v| v.parse().ok()),
            "--capture-channel" => a.capture_channel = it.next().and_then(|v| v.parse().ok()),
            "--gain-db" => a.gain_db = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0),
            "--volume" => a.volume = it.next().and_then(|v| v.parse().ok()).unwrap_or(100).min(100),
            "--realtime" => a.realtime = true,
            "--call-fd" => a.call_fd = it.next().and_then(|v| v.parse().ok()),
            "--barge" => a.barge = true,
            "--idle-close-secs" => a.idle_close = it.next().and_then(|v| v.parse().ok()).filter(|n| *n > 0).map(Duration::from_secs),
            "--wake-model" => a.wake_model = it.next().map(PathBuf::from),
            "--wake-word" => a.wake_word = it.next().unwrap_or_default(),
            "--wake-tokens" => a.wake_tokens = it.next().unwrap_or_default(),
            "--listen-sound" => a.listen_sound = it.next().map(PathBuf::from),
            "--wake-threshold" => a.wake_threshold = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.25),
            "-h" | "--help" => {
                println!("qaudio [--alsa auto|card,dev] [--capture card,dev] [--mixer name=value]... [--capture-mixer name=value]... [--threshold 0..1] [--gain-db dB] [--silence-secs secs] [--volume 0..100] [--wav FILE] [--out-dir DIR] [--realtime] [--call-fd N] [--barge] [--wake-model DIR --wake-word word --wake-tokens \"x iǎo n uò\" [--wake-threshold 0..1]] [--listen-sound FILE]");
                std::process::exit(0);
            }
            _ => {}
        }
    }
    a
}

/// 放着话时多久报一次多响。
const LEVEL_EVERY: Duration = Duration::from_millis(50);

/// 一段声音多响，0 到 1：均方根放大 4 倍（说话的均方根多在 0.05 到 0.25），封顶 1。
fn loudness(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    let rms = (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
    (rms * 4.0).min(1.0)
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

/// 录音这头能调的：控制台改了马上用（`tune` 命令）。
struct CaptureTune {
    /// 样本乘它（f32 的位）。
    gain: AtomicU32,
    /// 录音卡每次开上设的混音器。
    mixer: Mutex<Vec<String>>,
    /// 混音器改了：开着的卡现在就设一遍。
    mixer_changed: AtomicBool,
}

impl CaptureTune {
    fn new(gain_db: f32, mixer: Vec<String>) -> Arc<Self> {
        Arc::new(CaptureTune { gain: AtomicU32::new(db_gain(gain_db).to_bits()), mixer: Mutex::new(mixer), mixer_changed: AtomicBool::new(false) })
    }
}

/// 分贝换成乘的倍数。
fn db_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// 音箱：把运行时给的声音文件放出去。
enum Speaker {
    None,
    Alsa {
        /// 要放的声音、采样率、第几个。
        tx: mpsc::Sender<(Vec<f32>, u32, u64)>,
        /// 发出去了几个。
        sent: AtomicU64,
        /// 编号比它小的不放了（闭嘴）。只停闭嘴以前发的：闭嘴之后紧跟着的叮不受影响。
        cut: Arc<AtomicU64>,
        busy: Arc<AtomicBool>,
        /// 排在 follow 前面的都放完了：0 还没有，1 结束这次听，2 开追问窗口。
        followed: Arc<AtomicU8>,
        /// 放的时候每个样本乘它（f32 的位）。
        gain: Arc<AtomicU32>,
    },
}

impl Speaker {
    /// 排一段声音。没有音箱就扔掉。
    fn send(&self, samples: Vec<f32>) {
        if let Speaker::Alsa { tx, sent, .. } = self {
            let _ = tx.send((samples, SAMPLE_RATE, sent.fetch_add(1, Ordering::Relaxed)));
        }
    }

    /// 排一个记号：前面的放完了就告诉耳朵回答念完了。记号是空的声音，`open` 放在采样率那一格。
    fn mark(&self, open: bool) {
        if let Speaker::Alsa { tx, sent, .. } = self {
            let _ = tx.send((Vec::new(), open as u32, sent.fetch_add(1, Ordering::Relaxed)));
        }
    }

    /// 闭嘴：在放的和排着的都不要了。
    fn hush(&self) {
        if let Speaker::Alsa { sent, cut, .. } = self {
            cut.store(sent.load(Ordering::Relaxed), Ordering::Relaxed);
        }
    }
}

/// 音量 0..100 换成乘的倍数。按平方走：耳朵对响度是按比例听的，一格一格转下去，小声那头不至于一下就没了。
fn gain_of(volume: u32) -> f32 {
    let v = volume.min(100) as f32 / 100.0;
    v * v
}

fn main() -> Result<()> {
    let args = parse_args();
    let mut ear_cfg = EarConfig::default();
    if let Some(t) = args.threshold {
        ear_cfg.threshold = t;
    }
    if let Some(s) = args.silence_secs {
        ear_cfg.min_silence_secs = s;
    }
    let mut threshold = ear_cfg.threshold;
    let mut ear = Ear::new(ear_cfg);
    // 边说边交：运行时的识别后端会边听边认就用，不会就不管（ADR 0024）。
    ear.set_stream(true);
    // 录音放这里，一句一个文件，运行时拿去识别。
    let out_dir = args
        .out_dir
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("qaudio-{}", std::process::id())));
    std::fs::create_dir_all(&out_dir).with_context(|| format!("cannot create {}", out_dir.display()))?;
    let mut recorded = 0u32;
    // 给 app 录的那一段：编号和录音。
    let mut clip: Option<(u64, Clip)> = None;
    let mut clips = 0u32;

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

    // 正在打的电话：放的线程从这里要对方的帧，读帧的线程往里放，这里把麦克风的声音喂进去。
    let line: Line = Arc::new(Mutex::new(None));
    // 通话的编号、什么时候开始的；没有音箱时对方的声音存在这里。
    let mut call: Option<(u64, Instant)> = None;
    let mut calls = 0u32;
    let heard: Arc<Mutex<Vec<f32>>> = Arc::default();
    let game: Game = Arc::default();
    if let Some(fd) = args.call_fd {
        read_frames(fd, line.clone(), game.clone());
    }

    // 麦克风。
    let tune = CaptureTune::new(args.gain_db, args.capture_mixer.clone());
    let mut mic = match (&args.wav, args.capture.as_ref().or(args.alsa.as_ref())) {
        (Some(p), _) => Mic::File {
            samples: wav::read(p, SAMPLE_RATE)
                .with_context(|| format!("cannot read {}", p.display()))?,
            pos: 0,
            t0: Instant::now(),
            realtime: args.realtime,
        },
        (None, Some(spec)) => Mic::Alsa(open_capture(spec.clone(), tune.clone(), args.capture_channel)),
        _ => Mic::None,
    };

    // 音箱。开了插话，喇叭放的声音同样交一份给回声消除。
    let far = args.barge.then(Far::default);
    let speaker = match &args.alsa {
        Some(spec) => open_playback(spec.clone(), args.mixer.clone(), gain_of(args.volume), line.clone(), far.clone(), game.clone(), args.idle_close),
        None => Speaker::None,
    };
    let mut barge = far.map(|f| Barge::new(f, threshold));
    ear.set_echo_free(barge.is_some());

    emit(json!({
        "event": "ready",
        "mic": match mic { Mic::None => "none", Mic::File { .. } => "file", Mic::Alsa(_) => "alsa" },
        "speaker": match speaker { Speaker::None => "none", Speaker::Alsa { .. } => "alsa" },
        "out_dir": out_dir,
    }));

    let chunk = (SAMPLE_RATE / 50) as usize;
    // 开始听的声音：app 交的，或者系统的叮。
    let mut listen = listen_sound_or_tone(args.listen_sound.as_deref());
    let mut spotting = args.wake_model.clone().map(|dir| {
        let word = qaudio::wake::Word { name: args.wake_word.clone(), tokens: args.wake_tokens.clone(), threshold: args.wake_threshold };
        Spotting::start(dir, word, matches!(mic, Mic::File { realtime: false, .. }))
    });
    let mut eof_sent = false;
    // 在听时报给屏的麦克风多响：上次什么时候报的，报过不是 0 的没有。
    let mut mic_at = Instant::now();
    let mut mic_on = false;

    loop {
        // 先处理命令。
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd["cmd"].as_str() {
                Some("say") => {
                    let text = cmd["text"].as_str().unwrap_or("").trim().to_string();
                    if text.is_empty() {
                        continue;
                    }
                    // 声音由运行时给（合成在那边）。给了文件就放；没给就只告诉它说完了。
                    let sound = match cmd["wav"].as_str() {
                        Some(p) => match wav::read(p, SAMPLE_RATE) {
                            Ok(s) => Some(s),
                            Err(e) => {
                                emit(json!({ "event": "error", "what": format!("cannot read {p}: {e}") }));
                                None
                            }
                        },
                        None => None,
                    };
                    match (sound, &speaker) {
                        (Some(samples), Speaker::Alsa { .. }) if clip.is_none() && call.is_none() => {
                            let secs = samples.len() as f32 / SAMPLE_RATE as f32;
                            speaker.send(samples);
                            emit(json!({ "event": "said", "text": text, "secs": secs }));
                        }
                        _ => emit(json!({ "event": "said", "text": text, "silent": true })),
                    }
                }
                Some("play") => {
                    let Some(p) = cmd["wav"].as_str() else { continue };
                    if clip.is_some() || call.is_some() {
                        continue;
                    }
                    match (wav::read(p, SAMPLE_RATE), &speaker) {
                        (Ok(samples), Speaker::Alsa { .. }) => speaker.send(samples),
                        (Err(e), _) => emit(json!({ "event": "error", "what": format!("cannot read {p}: {e}") })),
                        _ => {}
                    }
                }
                Some("hush") => speaker.hush(),
                Some("listen_sound") => listen = listen_sound_or_tone(cmd["wav"].as_str().map(std::path::Path::new)),
                Some("spot") => {
                    if let Some(sp) = spotting.as_mut() {
                        sp.on = cmd["on"].as_bool().unwrap_or(true);
                    }
                }
                // 认命令词的芯片还没接上（ADR 0024）：先只记下有几个。
                Some("words") => eprintln!("[audio] {} command words, but no chip that recognizes them yet", cmd["list"].as_array().map_or(0, |l| l.len())),
                // 通话时说话键不管用：不然对方的话被大脑听去。
                Some("wake" | "done") if call.is_some() => {}
                Some("wake") => {
                    if let Some(c) = clip.take() {
                        emit(clip_json(c, true, &out_dir, &mut clips));
                    }
                    // 人开口了：在放的停掉，再叮一声，人知道它在听了。放的时候 busy，耳朵不把这一声当成人说的话。
                    // 停和叮在这里按顺序做：以前停是总线上另发的 Hush，晚到一步，把叮也停了（2026-10-27 板子上听不到叮）。
                    speaker.hush();
                    speaker.send(listen.clone());
                    // 按住说话键（ADR 0077 第 6 条）：不断句，松开才交出去。
                    if cmd["hold"] == true {
                        ear.wake_hold();
                    } else {
                        ear.wake();
                    }
                }
                Some("done") if clip.is_some() => emit(clip_json(clip.take().unwrap(), true, &out_dir, &mut clips)),
                Some("done") => {
                    for ev in ear.done() {
                        emit(event_json(ev, &out_dir, &mut recorded, (ear.level().0, ear.level().1, threshold)));
                    }
                }
                // 在放的后面排一个空的当记号，放到它就是回答念完了。没有音箱就是现在。
                Some("follow") => {
                    let open = cmd["open"].as_bool().unwrap_or(false);
                    match &speaker {
                        Speaker::Alsa { .. } => speaker.mark(open),
                        Speaker::None => {
                            for ev in ear.follow(open) {
                                emit(event_json(ev, &out_dir, &mut recorded, (ear.level().0, ear.level().1, threshold)));
                            }
                        }
                    }
                }
                Some("volume") => {
                    if let (Some(level), Speaker::Alsa { busy, gain, .. }) = (cmd["level"].as_u64(), &speaker) {
                        gain.store(gain_of(level as u32).to_bits(), Ordering::Relaxed);
                        if !busy.load(Ordering::Relaxed) && clip.is_none() && call.is_none() {
                            speaker.send(tick_tone());
                        }
                    }
                }
                Some("tune") => {
                    if let Some(db) = cmd["gain_db"].as_f64() {
                        tune.gain.store(db_gain(db as f32).to_bits(), Ordering::Relaxed);
                    }
                    if let Some(t) = cmd["threshold"].as_f64().filter(|t| *t > 0.0 && *t < 1.0) {
                        threshold = t as f32;
                        ear.set_threshold(threshold);
                        if let Some(b) = barge.as_mut() {
                            b.set_threshold(threshold);
                        }
                    }
                    if let Some(s) = cmd["silence_secs"].as_f64().filter(|s| *s > 0.0 && *s <= 3.0) {
                        ear.set_silence_secs(s as f32);
                    }
                    if let Some(list) = cmd["capture_mixer"].as_array() {
                        *tune.mixer.lock().unwrap() = list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
                        tune.mixer_changed.store(true, Ordering::Relaxed);
                    }
                    emit(json!({ "event": "tuned", "gain_db": cmd["gain_db"], "threshold": threshold, "silence_secs": cmd["silence_secs"], "capture_mixer": cmd["capture_mixer"] }));
                }
                Some("sleep") => ear.sleep(),
                Some("record") => {
                    let id = cmd["id"].as_u64().unwrap_or(0);
                    if clip.is_some() {
                        emit(json!({ "event": "clip", "id": id, "error": "a recording is already running" }));
                    } else if call.is_some() {
                        emit(json!({ "event": "clip", "id": id, "error": "a call is active" }));
                    } else if matches!(mic, Mic::None) {
                        emit(json!({ "event": "clip", "id": id, "error": "no microphone" }));
                    } else {
                        // 大脑在听：不听了，录了一半的不要。运行时收到 sleep 把灯和状态放回去。
                        if ear.is_listening() {
                            ear.sleep();
                            emit(json!({ "event": "sleep" }));
                        }
                        speaker.hush();
                        speaker.send(listen_tone());
                        clip = Some((id, Clip::new(CLIP_MAX_SECS)));
                    }
                }
                Some("stop") => {
                    if clip.as_ref().is_some_and(|(id, _)| Some(*id) == cmd["id"].as_u64()) {
                        emit(clip_json(clip.take().unwrap(), cmd["send"].as_bool().unwrap_or(false), &out_dir, &mut clips));
                    }
                }
                Some("call") => {
                    let id = cmd["id"].as_u64().unwrap_or(0);
                    let why = if call.is_some() {
                        Some("a call is already active")
                    } else if clip.is_some() {
                        Some("an app is recording")
                    } else if args.call_fd.is_none() {
                        Some("no channel to carry the sound")
                    } else if matches!(mic, Mic::None) {
                        Some("no microphone")
                    } else {
                        None
                    };
                    if let Some(why) = why {
                        emit(json!({ "event": "call", "id": id, "error": why }));
                        continue;
                    }
                    if ear.is_listening() {
                        ear.sleep();
                        emit(json!({ "event": "sleep" }));
                    }
                    speaker.hush();
                    speaker.send(listen_tone());
                    *lock(&line) = Some(Call::new());
                    call = Some((id, Instant::now()));
                    if matches!(speaker, Speaker::None) {
                        lock(&heard).clear();
                        drain_far(line.clone(), heard.clone());
                    }
                }
                Some("hangup") if call.is_some_and(|(id, _)| Some(id) == cmd["id"].as_u64()) => {
                    let (id, t0) = call.take().unwrap();
                    *lock(&line) = None;
                    let mut ev = json!({ "event": "hangup", "id": id, "secs": t0.elapsed().as_secs_f32() });
                    let far = std::mem::take(&mut *lock(&heard));
                    if matches!(speaker, Speaker::None) && !far.is_empty() {
                        calls += 1;
                        let path = out_dir.join(format!("call-{calls:03}-heard.wav"));
                        match wav::write(&path, &far, SAMPLE_RATE) {
                            Ok(()) => ev["heard"] = json!(path),
                            Err(e) => emit(json!({ "event": "error", "what": format!("cannot save the sound of the other side: {e:#}") })),
                        }
                    }
                    emit(ev);
                }
                Some("mute") => {
                    if let Some(c) = lock(&line).as_mut() {
                        c.muted = cmd["on"].as_bool().unwrap_or(false);
                    }
                }
                Some("quit") => return Ok(()),
                _ => {}
            }
        }

        // 认到唤醒词了：和 `wake` 命令一样。认到以后这边可能已经在听、在录、在打电话了，那就不算。
        if let Some(sp) = spotting.as_mut() {
            while let Ok(word) = sp.found.try_recv() {
                if !sp.on || ear.is_listening() || clip.is_some() || call.is_some() {
                    continue;
                }
                eprintln!("[audio] heard the wake word \"{word}\"");
                emit(json!({ "event": "wake", "word": word }));
                speaker.hush();
                speaker.send(listen.clone());
                ear.wake();
            }
        }

        // 再喂一块音频。说话的时候不断句。
        let speaking =
            matches!(&speaker, Speaker::Alsa { busy, .. } if busy.load(Ordering::Relaxed));
        ear.set_speaking(speaking);
        if let Speaker::Alsa { followed, .. } = &speaker {
            let f = followed.swap(0, Ordering::Relaxed);
            if f != 0 {
                for ev in ear.follow(f == 2) {
                    emit(event_json(ev, &out_dir, &mut recorded, (ear.level().0, ear.level().1, threshold)));
                }
            }
        }
        let got: Option<Vec<f32>> = match &mut mic {
            Mic::None => None,
            // 文件当麦克风：第一次按键才开始放，不然测试录音在没人听的时候就放完了。认唤醒词的时候模型载完就放。
            Mic::File { pos, t0, .. }
                if *pos == 0
                    && !ear.is_listening()
                    && clip.is_none()
                    && call.is_none()
                    && !spotting.as_ref().is_some_and(Spotting::loaded) =>
            {
                *t0 = Instant::now();
                None
            }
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
                        for ev in ear.flush() {
                            emit(event_json(ev, &out_dir, &mut recorded, (ear.level().0, ear.level().1, threshold)));
                        }
                        emit(json!({ "event": "eof" }));
                        eof_sent = true;
                    }
                    None
                }
            }
            Mic::Alsa(rx) => match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(v) => Some(v),
                // 100 ms 没来一块：声卡拔了，采集线程在等它插回来。听着的时候喂 100 ms 静音，
                // 理由和下面没有麦克风一样。
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    (ear.is_listening() || clip.is_some() || call.is_some()).then(|| vec![0.0; (SAMPLE_RATE / 10) as usize])
                }
                // 为什么没了，采集线程已经说过。
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    mic = Mic::None;
                    None
                }
            },
        };
        // 在录、在打电话、没有声音：不认唤醒词。
        if let (Some(sp), true) = (spotting.as_mut(), got.is_none() || clip.is_some() || call.is_some()) {
            sp.feed(&[], false);
        }
        let echo_free = barge.is_some();
        match got {
            Some(samples) if call.is_some() => {
                let frames = lock(&line).as_mut().map(|c| c.near_in(&samples)).unwrap_or_default();
                if let Some(fd) = args.call_fd {
                    for f in frames {
                        send_frame(fd, &f);
                    }
                }
            }
            Some(samples) if clip.is_some() => {
                let (_, c) = clip.as_mut().unwrap();
                if c.push(&samples, speaking) {
                    emit(clip_json(clip.take().unwrap(), true, &out_dir, &mut clips));
                }
            }
            Some(samples) => {
                let samples = match barge.as_mut() {
                    Some(b) => {
                        let (clean, heard) = b.clean(&samples, speaking);
                        if heard {
                            emit(json!({ "event": "barge" }));
                            speaker.hush();
                            for ev in ear.barge_in(&b.recent()) {
                                emit(event_json(ev, &out_dir, &mut recorded, (ear.level().0, ear.level().1, threshold)));
                            }
                        }
                        clean
                    }
                    None => samples,
                };
                // 没在听才认。说话时只认消过回声的声音。
                if let Some(sp) = spotting.as_mut() {
                    sp.feed(&samples, !ear.is_listening() && (!speaking || echo_free));
                }
                for ev in ear.push(&samples) {
                    emit(event_json(ev, &out_dir, &mut recorded, (ear.level().0, ear.level().1, threshold)));
                }
            }
            None => {
                std::thread::sleep(Duration::from_millis(20));
                // 没有麦克风（没配、打不开、断了）：耳朵的钟靠样本走，按墙上的时间喂静音，
                // 追问窗口照样会过完。不然按了 A 就一直停在「听」，灯环也一直是听的样子。
                if matches!(mic, Mic::None) && ear.is_listening() {
                    for ev in ear.push(&vec![0.0; chunk]) {
                        emit(event_json(ev, &out_dir, &mut recorded, (ear.level().0, ear.level().1, threshold)));
                    }
                }
            }
        }
        // 在听：麦克风多响，一秒二十次报给屏画声波。不听了报一次 0。
        match ear.mic() {
            Some(v) if mic_at.elapsed() >= LEVEL_EVERY => {
                mic_at = Instant::now();
                mic_on = true;
                emit(json!({ "event": "mic", "v": (v * 100.0).round() / 100.0 }));
            }
            None if mic_on => {
                mic_on = false;
                emit(json!({ "event": "mic", "v": 0.0 }));
            }
            _ => {}
        }
    }
}

/// 认唤醒词的线程（ADR 0071）：模型在那里载、在那里算。主循环只递样本、收认到的词。
struct Spotting {
    /// 一块样本；None 是从头再来。
    tx: mpsc::SyncSender<Option<Vec<f32>>>,
    found: mpsc::Receiver<String>,
    /// 模型载完了（载好了或载不了）。载完以前不递：不然开机时攒下一堆旧的声音。
    loaded: Arc<AtomicBool>,
    /// 运行时说的：静音时不认。
    on: bool,
    /// 上一块递了。停递的时候让它从头再来，前后两段声音不接在一起。
    fed: bool,
    /// 文件当麦克风、不按真的时间放：样本来得比算得快，等它，不扔。
    wait: bool,
}

impl Spotting {
    fn start(dir: PathBuf, word: qaudio::wake::Word, wait: bool) -> Spotting {
        // 五秒的声音。满了是算不过来，扔掉新来的。等的时候只排一块：认到时文件不能已经放过去好几秒。
        let (tx, rx) = mpsc::sync_channel::<Option<Vec<f32>>>(if wait { 1 } else { 250 });
        let (found_tx, found) = mpsc::channel();
        let loaded = Arc::new(AtomicBool::new(false));
        let done = loaded.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let spotter = qaudio::wake::Spotter::load(&dir, std::slice::from_ref(&word));
            done.store(true, Ordering::Relaxed);
            let mut s = match spotter {
                Ok(s) => s,
                Err(e) => {
                    emit(json!({ "event": "error", "what": format!("cannot load the wake word model ({}): {e:#}", dir.display()) }));
                    return;
                }
            };
            eprintln!("[audio] loaded the model for wake word \"{}\" in {} ms", word.name, t0.elapsed().as_millis());
            for m in rx {
                let Some(samples) = m else {
                    s.reset();
                    continue;
                };
                match s.push(&samples) {
                    Ok(Some(w)) => {
                        if found_tx.send(w).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        emit(json!({ "event": "error", "what": format!("wake word recognition failed: {e:#}") }));
                        s.reset();
                    }
                }
            }
        });
        Spotting { tx, found, loaded, on: true, fed: false, wait }
    }

    fn loaded(&self) -> bool {
        self.loaded.load(Ordering::Relaxed)
    }

    /// 递一块。`ok` 是 false：这块不该认，下回从头再来。
    fn feed(&mut self, samples: &[f32], ok: bool) {
        let ok = ok && self.on && self.loaded();
        if ok {
            let m = Some(samples.to_vec());
            if self.wait {
                let _ = self.tx.send(m);
            } else {
                let _ = self.tx.try_send(m);
            }
        } else if self.fed {
            let _ = self.tx.send(None);
        }
        self.fed = ok;
    }
}

/// 正在打的电话。没在打是 None。
type Line = Arc<Mutex<Option<Call>>>;

/// 整屏 app 的声音：16 kHz，读帧的线程往里放，放的线程取。
type Game = Arc<Mutex<std::collections::VecDeque<f32>>>;

/// 游戏的声音最多排多久。多了扔掉旧的：声音不能比画面晚。
const GAME_MAX: usize = SAMPLE_RATE as usize / 5;

/// 一帧游戏的声音进来：`G` 加上 16 位小端的样本。
fn game_in(game: &Game, frame: &[u8]) {
    let mut q = lock(game);
    q.extend(frame.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c) as f32 / 32768.0));
    let extra = q.len().saturating_sub(GAME_MAX);
    q.drain(..extra);
}

/// 取 `n` 个 16 kHz 的样本，不够补静音。
fn game_take(game: &Game, n: usize) -> Vec<f32> {
    let mut q = lock(game);
    let k = n.min(q.len());
    let mut out: Vec<f32> = q.drain(..k).collect();
    out.resize(n, 0.0);
    out
}

/// 锁上。别的线程拿着锁时崩了，里面的东西照用：声音的状态坏了顶多响一下，不值得把音频进程带崩。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 从 `--call-fd` 读对方的帧，交给正在打的电话。没在打就扔掉。游戏的帧交给放的线程。
fn read_frames(fd: i32, line: Line, game: Game) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: buf 是自己的，长度给对了。
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                emit(json!({ "event": "error", "what": format!("cannot read the call channel: {}", std::io::Error::last_os_error()) }));
                return;
            }
            let n = n as usize;
            if n % 2 == 1 && buf[0] == b'G' {
                game_in(&game, &buf[1..n]);
            } else if let Some(c) = lock(&line).as_mut() {
                c.far_in(&buf[..n]);
            }
        }
    });
}

/// 发一帧给运行时。满了（运行时卡住了）就扔掉这帧，不等：麦克风不能停。
fn send_frame(fd: i32, frame: &[u8]) {
    // SAFETY: frame 是有效的切片。
    unsafe { libc::send(fd, frame.as_ptr().cast(), frame.len(), libc::MSG_DONTWAIT) };
}

/// 没有音箱（开发机上）：按 20 ms 一帧把对方的声音取出来存着，挂了以后写成文件。不取的话排着的帧不走，回声消除也没有参考。
fn drain_far(line: Line, heard: Arc<Mutex<Vec<f32>>>) {
    std::thread::spawn(move || {
        let t0 = Instant::now();
        for n in 1u32.. {
            if let Some(wait) = (Duration::from_millis(20) * n).checked_sub(t0.elapsed()) {
                std::thread::sleep(wait);
            }
            let Some(f) = lock(&line).as_mut().map(|c| c.next_far()) else { return };
            lock(&heard).extend(f);
        }
    });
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
    // 麦克风阵列有的只给多声道（XVF3800 的 6 声道固件）：开它，取一路或平均（mono_of）。
    (16_000, 4),
    (16_000, 6),
    (16_000, 8),
    (48_000, 4),
    (48_000, 6),
    (48_000, 8),
];
/// 播放端关着时多久看一次有没有游戏、通话的声音。
const REST_LOOK: Duration = Duration::from_millis(50);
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
                    "[audio] {} uses {rate} Hz × {ch} channels",
                    if dir == Direction::Capture {
                        "capture"
                    } else {
                        "playback"
                    }
                );
                return Ok(p);
            }
            Err(e) => why.push(format!("{rate}×{ch}: {e:#}")),
        }
    }
    anyhow::bail!("the sound card has no usable parameters: {}", why.join("; "))
}

/// 采集线程：20 ms 一块，转成 16 kHz 单声道 f32。板载声卡和播放一样要等：adsp 起来、播放线程设好混音器（录音通路也在里面）才开得了。
/// USB 声卡什么时候插上都行，拔了再插也行：打不开就两秒试一次，一直试；读断了也两秒后重开。
/// 每次开上都设一遍混音器：USB 声卡插上时控件回到出厂的值。样本乘上增益，削顶在 ±1。两样都照 `tune`，改了马上用。
/// 多声道的取 `channel` 那一路，没给就平均（mono_of）。
fn open_capture(spec: String, tune: Arc<CaptureTune>, channel: Option<usize>) -> mpsc::Receiver<Vec<f32>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut watch = Watch::new("microphone", Instant::now() + BOOT_GRACE);
        // 上次设好的（卡号、值）：一样就不再写日志。插上那会儿开不了时两秒试一次，不该每次都写。
        let mut last_set: Option<(u32, Vec<String>)> = None;
        let mut set_capture = |card: u32| {
            let mixer = tune.mixer.lock().unwrap().clone();
            if !mixer.is_empty() && set_mixer(card, &mixer) && last_set.as_ref() != Some(&(card, mixer.clone())) {
                emit(json!({ "event": "capture_mixer", "card": card, "controls": mixer }));
                last_set = Some((card, mixer));
            }
        };
        loop {
            let mut card_open = 0;
            let mut pcm = loop {
                // 先试单声道 16 kHz；USB 声卡多半只认 48 k 或 44.1 k、双声道，那就开它认的，自己转。
                let opened = alsa::parse_spec(&spec, Direction::Capture)
                    .context("no capture device")
                    .and_then(|(card, dev)| {
                        // 先设再开：内核认 USB 声卡时试音量，可能把卡留在最小（AB13X 就是），一开录就要是设好的音量。
                        set_capture(card);
                        card_open = card;
                        open_any(card, dev, Direction::Capture, CAPTURE_TRIES)
                    })
                    .and_then(|mut p| p.start().map(|_| p));
                match opened {
                    Ok(p) => break p,
                    Err(e) => {
                        if let Some(what) = watch.missing(&e, Instant::now()) {
                            emit(json!({ "event": "error", "what": what }));
                        }
                        std::thread::sleep(RETRY);
                    }
                }
            };
            let native = pcm.rate == SAMPLE_RATE;
            let frames = pcm.period_frames as usize;
            let mut buf = vec![0i16; frames * pcm.channels as usize];
            // 读到第一块才算开上：有的录音端开得了、一读就错（QEMU 的 virtio-snd 没有录音后端）。
            // 开了就算的话，麦克风两秒一开一断，插上的麦克风的屏跟着来回变。
            let mut got = false;
            loop {
                let n = match pcm.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) => {
                        emit(json!({ "event": "error", "what": format!("cannot read the microphone: {e:#}. Opening it again in 2 s") }));
                        break;
                    }
                };
                if !got {
                    got = true;
                    if let Some(what) = watch.opened() {
                        emit(json!({ "event": "error", "what": what }));
                    }
                }
                let mono = mono_of(&buf[..n * pcm.channels as usize], pcm.channels as usize, channel);
                let mut out = if native {
                    mono
                } else {
                    wav::resample(&mono, pcm.rate, SAMPLE_RATE)
                };
                if tune.mixer_changed.swap(false, Ordering::Relaxed) {
                    set_capture(card_open);
                }
                amplify(&mut out, f32::from_bits(tune.gain.load(Ordering::Relaxed)));
                if tx.send(out).is_err() {
                    return;
                }
            }
            drop(pcm);
            if got {
                watch.lost(Instant::now());
            }
            std::thread::sleep(RETRY);
        }
    });
    rx
}

/// 交错的多声道样本变成单声道：给了 `channel` 取那一路，没给或者声卡没那么多路就平均。
fn mono_of(buf: &[i16], ch: usize, channel: Option<usize>) -> Vec<f32> {
    buf.chunks(ch)
        .map(|c| match channel.filter(|&i| i < ch) {
            Some(i) => c[i] as f32 / 32768.0,
            None => c.iter().map(|&s| s as f32 / 32768.0).sum::<f32>() / ch as f32,
        })
        .collect()
}

/// 数字增益：乘上 `gain`，削顶在 ±1。
fn amplify(s: &mut [f32], gain: f32) {
    if gain != 1.0 {
        for x in s {
            *x = (*x * gain).clamp(-1.0, 1.0);
        }
    }
}

/// 声卡打不开时隔多久再试。
const RETRY: Duration = Duration::from_secs(2);
/// 开机后这么久里打不开不说：板载声卡开机后十几秒才出来（adsp 起来以后）。
const BOOT_GRACE: Duration = Duration::from_secs(90);

/// 等声卡时说什么。没有设备只说一次，开上了说一次，等的时候不刷屏。
struct Watch {
    what: &'static str,
    /// 这个时候以前打不开不说。
    quiet_until: Instant,
    /// 说过打不开了。
    told: bool,
    /// 开过，后来断了。
    lost: bool,
    /// 上次告诉运行时的：开着没有。没说过是 None。
    open: Option<bool>,
}

impl Watch {
    fn new(what: &'static str, quiet_until: Instant) -> Self {
        Watch { what, quiet_until, told: false, lost: false, open: None }
    }

    /// 开没开变了就告诉运行时（控制台的 /api/state 看它）。
    fn tell(&mut self, open: bool, why: &str) {
        if self.open != Some(open) {
            self.open = Some(open);
            let which = if self.what == "microphone" { "mic" } else { "speaker" };
            emit(json!({ "event": "device", "which": which, "open": open, "why": why }));
        }
    }

    /// 还在开机等声卡的那一段里。
    fn early(&self, now: Instant) -> bool {
        now < self.quiet_until
    }

    /// 又没打开。该说就给出要说的话。
    fn missing(&mut self, e: &anyhow::Error, now: Instant) -> Option<String> {
        self.tell(false, &format!("{e:#}"));
        if self.told || self.early(now) {
            return None;
        }
        self.told = true;
        Some(format!("cannot open the {}: {e:#}. It opens when you plug it in", self.what))
    }

    /// 开上了。说过打不开或者断过，就给出要说的话。
    fn opened(&mut self) -> Option<String> {
        self.tell(true, "");
        let say = (self.told || self.lost).then(|| format!("{} open", self.what));
        self.told = false;
        self.lost = false;
        say
    }

    /// 开着的断了（拔了，或者读写出错）。再打不开马上说。
    fn lost(&mut self, now: Instant) {
        self.tell(false, "disconnected");
        self.lost = true;
        self.quiet_until = now;
    }
}

/// 开始听的提示音：880 Hz 一声，0.12 秒，头尾各 15 毫秒渐入渐出（不然喇叭会「啪」一下）。
fn listen_tone() -> Vec<f32> {
    tone(0.12)
}

/// 开始听的声音（ADR 0073）：读 app 交的那段。没给、读不了、长过 1.5 秒都用叮，读不了的说一声。
fn listen_sound_or_tone(path: Option<&std::path::Path>) -> Vec<f32> {
    let Some(p) = path else { return listen_tone() };
    match wav::read(p, SAMPLE_RATE) {
        Ok(s) if !s.is_empty() && s.len() <= LISTEN_SOUND_MAX => {
            eprintln!("[audio] the app supplied the listen sound ({:.2} s)", s.len() as f32 / SAMPLE_RATE as f32);
            s
        }
        Ok(s) => {
            emit(json!({ "event": "error", "what": format!("the listen sound must be 0 to 1.5 s, this one is {:.2} s. Using the default", s.len() as f32 / SAMPLE_RATE as f32) }));
            listen_tone()
        }
        Err(e) => {
            emit(json!({ "event": "error", "what": format!("cannot read the listen sound ({}): {e:#}. Using the default", p.display()) }));
            listen_tone()
        }
    }
}

/// 开始听的声音最长多少样本：1.5 秒。
const LISTEN_SOUND_MAX: usize = SAMPLE_RATE as usize * 3 / 2;

/// 880 Hz 的一声，`secs` 秒，两头淡入淡出（不咔一下）。
fn tone(secs: f32) -> Vec<f32> {
    let n = (SAMPLE_RATE as f32 * secs) as usize;
    let fade = (SAMPLE_RATE as f32 * 0.015) as usize;
    (0..n)
        .map(|i| {
            let edge = (i.min(n - 1 - i) as f32 / fade as f32).min(1.0);
            0.3 * edge * (2.0 * std::f32::consts::PI * 880.0 * i as f32 / SAMPLE_RATE as f32).sin()
        })
        .collect()
}

/// 转音量时的嘀一声：短，人听得出现在多响。
fn tick_tone() -> Vec<f32> {
    tone(0.05)
}

fn open_playback(spec: String, mixer: Vec<String>, gain: f32, line: Line, far: Option<Far>, game: Game, idle_close: Option<Duration>) -> Speaker {
    let (tx, rx) = mpsc::channel::<(Vec<f32>, u32, u64)>();
    let cut = Arc::new(AtomicU64::new(0));
    let busy = Arc::new(AtomicBool::new(false));
    let followed = Arc::new(AtomicU8::new(0));
    let gain = Arc::new(AtomicU32::new(gain.to_bits()));
    let (cut2, busy2, followed2, gain2) = (cut.clone(), busy.clone(), followed.clone(), gain.clone());
    // 回声消除要喇叭和参考一直对得上：开着插话时不关。
    let idle_close = idle_close.filter(|_| far.is_none());
    std::thread::spawn(move || {
        // 上一次是没声音自己关的：再开时不再打一遍控件。
        let mut rested = false;
        // 整机睡醒后要重开：到这个时候为止，开不上、写不进去都很快再试，不等 `RETRY`。
        let mut hurry: Option<Instant> = None;
        let mut watch = Watch::new("speaker", Instant::now() + BOOT_GRACE);
        let mut queue: std::collections::VecDeque<(Vec<f32>, u32, u64)> =
            std::collections::VecDeque::new();
        loop {
            // 每次开都重设混音器：USB 声卡拔了再插，控件回到出厂的值。
            let mut mixed = false;
            let mut pcm = loop {
                let opened = alsa::parse_spec(&spec, Direction::Playback).context("no playback device").and_then(|(card, dev)| {
                    // 通路要先接上再开：板载声卡没接通路时开播放端会失败（no backend DAIs enabled）。
                    if !mixed {
                        if !mixer.is_empty() && !alsa::mixer_ready(card) {
                            anyhow::bail!("cannot open the mixer of sound card {card} yet");
                        }
                        set_mixer(card, &mixer);
                        mixed = true;
                        // 控件和现在的值打一份：USB 声卡没声音时看音量是不是最低、是不是静音。控件太多的（板载声卡）不列。
                        if let Some(list) = (!rested).then(|| alsa::mixer_list(card, 32).ok()).flatten() {
                            emit(json!({ "event": "mixer", "card": card, "controls": list }));
                        }
                    }
                    open_any(card, dev, Direction::Playback, PLAYBACK_TRIES)
                });
                match opened {
                    Ok(p) => break p,
                    Err(e) => {
                        let now = Instant::now();
                        if let Some(what) = watch.missing(&e, now) {
                            emit(json!({ "event": "error", "what": what }));
                        }
                        // 开机那一段来的话排着队，声卡出来再放。过了那一段还没有音箱：声音扔掉，
                        // 不然插上时把几个钟头前的话一起放出来；记号照样报，耳朵才知道回答念完了。
                        if !watch.early(now) {
                            while let Ok(item) = rx.try_recv() {
                                queue.push_back(item);
                            }
                            for (samples, rate, n) in queue.drain(..) {
                                if samples.is_empty() && n >= cut2.load(Ordering::Relaxed) {
                                    followed2.store(if rate == 1 { 2 } else { 1 }, Ordering::Relaxed);
                                }
                            }
                        }
                        std::thread::sleep(retry_wait(hurry, now));
                    }
                }
            };
            if let Some(what) = watch.opened() {
                emit(json!({ "event": "error", "what": what }));
            }
            // 流一直开着：没话说就灌静音。不停不启，就没有欠载和重启的事。写不进去（拔了）就关掉重开。
            // 写了 `idle_close` 的机型：静音够久就关掉，codec 和功放跟着断电（ADR 0091）。
            let mut quiet_since = Instant::now();
            rested = false;
            let ch = pcm.channels as usize;
            let step = pcm.period_frames as usize;
            let silence = vec![0i16; step * ch];
            // 连着放的一串（一句回答切成好几段）：放空了才报一次 played。用的时间比声音长，就是中间等过下一段。
            let mut run: Option<(f32, Instant, bool)> = None;
            let mut level_at = Instant::now();
            // 通话时对方的声音 16 kHz 转成声卡的采样率；一通电话一个，块和块接得上。
            let mut up: Option<qaudio::wav::Resampler> = None;
            // 游戏的声音也是 16 kHz：转成声卡的采样率，一直用这一个，块和块接得上。
            let mut game_up = qaudio::wav::Resampler::new(SAMPLE_RATE, pcm.rate);
            let n16 = |frames: usize, rate: u32| frames * SAMPLE_RATE as usize / rate as usize;
            'play: loop {
                while let Ok(item) = rx.try_recv() {
                    queue.push_back(item);
                }
                let Some((samples, rate, n)) = queue.pop_front() else {
                    if let Some((secs, t0, cut)) = run.take() {
                        emit(json!({ "event": "level", "v": 0.0 }));
                        emit(json!({ "event": "played", "secs": secs, "took_ms": t0.elapsed().as_millis() as u64, "cut": cut }));
                    }
                    if lock(&line).is_some() || !lock(&game).is_empty() {
                        quiet_since = Instant::now();
                    } else if idle_close.is_some_and(|d| quiet_since.elapsed() >= d) {
                        rested = true;
                        break 'play;
                    }
                    // 在通话：放对方的一帧（20 ms），写满了会等，放的速度由声卡定。没在通话就灌静音。
                    let call_far = lock(&line).as_mut().map(|c| c.next_far());
                    let written = match call_far {
                        Some(f) => {
                            let f = up.get_or_insert_with(|| qaudio::wav::Resampler::new(SAMPLE_RATE, pcm.rate)).push(&f);
                            let g = f32::from_bits(gain2.load(Ordering::Relaxed));
                            let buf: Vec<i16> = f
                                .iter()
                                .flat_map(|&s| std::iter::repeat_n(((s * g).clamp(-1.0, 1.0) * 32767.0) as i16, ch))
                                .collect();
                            pcm.write(&buf)
                        }
                        None if !lock(&game).is_empty() => {
                            up = None;
                            if let Some(far) = &far {
                                far.push(&vec![0.0; n16(step, pcm.rate)]);
                            }
                            let g = f32::from_bits(gain2.load(Ordering::Relaxed));
                            let f = game_up.push(&game_take(&game, n16(step, pcm.rate)));
                            let buf: Vec<i16> = f
                                .iter()
                                .flat_map(|&s| std::iter::repeat_n(((s * g).clamp(-1.0, 1.0) * 32767.0) as i16, ch))
                                .collect();
                            pcm.write(&buf)
                        }
                        None => {
                            up = None;
                            // 回声消除的参考也是静音，喇叭和参考一直对得上。
                            if let Some(far) = &far {
                                far.push(&vec![0.0; step * SAMPLE_RATE as usize / pcm.rate as usize]);
                            }
                            pcm.write(&silence)
                        }
                    };
                    if let Err(e) = written {
                        emit(json!({ "event": "error", "what": write_failed("cannot write to the speaker", &e, &mut hurry) }));
                        break 'play;
                    }
                    continue;
                };
                let stale = || n < cut2.load(Ordering::Relaxed);
                if stale() {
                    continue;
                }
                if samples.is_empty() {
                    followed2.store(if rate == 1 { 2 } else { 1 }, Ordering::Relaxed);
                    continue;
                }
                busy2.store(true, Ordering::Relaxed);
                run.get_or_insert((0.0, Instant::now(), false));
                let at16 = if far.is_some() { wav::resample(&samples, rate, SAMPLE_RATE) } else { Vec::new() };
                let samples = wav::resample(&samples, rate, pcm.rate);
                let mut cut = false;
                let mut broken = false;
                for (k, frame_chunk) in samples.chunks(step).enumerate() {
                    if stale() {
                        cut = true;
                        break;
                    }
                    let mut buf = Vec::with_capacity(frame_chunk.len() * ch);
                    // 这一小段多响：一秒报二十次，给画布的嘴（ADR 0058）。报的是写进声卡的时候，比真响出来早一个缓冲。
                    if level_at.elapsed() >= LEVEL_EVERY {
                        level_at = Instant::now();
                        emit(json!({ "event": "level", "v": (loudness(frame_chunk) * 100.0).round() / 100.0 }));
                    }
                    // 每一块现读：放着的时候转旋钮，马上听得出来。
                    let g = f32::from_bits(gain2.load(Ordering::Relaxed));
                    // 在玩游戏：游戏的声音叠上去。
                    let mix = if lock(&game).is_empty() { Vec::new() } else { game_up.push(&game_take(&game, n16(frame_chunk.len(), pcm.rate))) };
                    for (i, &s) in frame_chunk.iter().enumerate() {
                        let s = s + mix.get(i).copied().unwrap_or(0.0);
                        let v = ((s * g).clamp(-1.0, 1.0) * 32767.0) as i16;
                        for _ in 0..ch {
                            buf.push(v);
                        }
                    }
                    // 这一块对应的 16 kHz 样本交给回声消除当参考。
                    if let Some(far) = &far {
                        let at = |i: usize| (i as u64 * SAMPLE_RATE as u64 / pcm.rate as u64) as usize;
                        let (a, b) = (at(k * step).min(at16.len()), at(k * step + frame_chunk.len()).min(at16.len()));
                        far.push(&at16[a..b].iter().map(|s| s * g).collect::<Vec<_>>());
                    }
                    if let Err(e) = pcm.write(&buf) {
                        emit(json!({ "event": "error", "what": write_failed("playback failed", &e, &mut hurry) }));
                        broken = true;
                        break;
                    }
                }
                if let Some(r) = run.as_mut() {
                    r.0 += samples.len() as f32 / pcm.rate as f32;
                    r.2 |= cut || broken;
                }
                busy2.store(false, Ordering::Relaxed);
                quiet_since = Instant::now();
                if broken {
                    break 'play;
                }
            }
            if let Some((secs, t0, _)) = run.take() {
                emit(json!({ "event": "played", "secs": secs, "took_ms": t0.elapsed().as_millis() as u64, "cut": true }));
            }
            drop(pcm);
            if rested {
                // 等到有声音要放再开。
                while queue.is_empty() && lock(&line).is_none() && lock(&game).is_empty() {
                    match rx.recv_timeout(REST_LOOK) {
                        Ok(item) => queue.push_back(item),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                continue;
            }
            let now = Instant::now();
            watch.lost(now);
            std::thread::sleep(retry_wait(hurry, now));
        }
    });
    Speaker::Alsa { tx, sent: AtomicU64::new(0), cut, busy, followed, gain }
}

/// 整机睡醒后这么久里，放音的重开都很快再试。
const WAKE_HURRY: Duration = Duration::from_secs(3);
const WAKE_RETRY: Duration = Duration::from_millis(50);

/// 开不上、写不进去以后等多久再开。
fn retry_wait(hurry: Option<Instant>, now: Instant) -> Duration {
    if hurry.is_some_and(|t| now < t) { WAKE_RETRY } else { RETRY }
}

/// 写不进去时说的话。整机睡过一次的，从现在起赶着重开。
fn write_failed(what: &str, e: &anyhow::Error, hurry: &mut Option<Instant>) -> String {
    let now = Instant::now();
    if alsa::slept(e) {
        *hurry = Some(now + WAKE_HURRY);
        return format!("{what} after a suspend: {e:#}. Opening it again now");
    }
    format!("{what}: {e:#}. Opening it again in {} ms", retry_wait(*hurry, now).as_millis())
}

/// 录音落成文件，路径给运行时。
/// `level`：这次听的时候麦克风多响（最大的样本、最响的一帧）和断句的门限，跟着 sleep 一起报：没听到人说话时分得清是没信号还是太小。
fn event_json(ev: EarEvent, out_dir: &std::path::Path, recorded: &mut u32, level: (f32, f32, f32)) -> Value {
    match ev {
        EarEvent::Recorded(samples) => {
            *recorded += 1;
            let path = out_dir.join(format!("heard-{recorded:03}.wav"));
            let secs = samples.len() as f32 / SAMPLE_RATE as f32;
            match wav::write(&path, &samples, SAMPLE_RATE) {
                Ok(()) => json!({ "event": "recorded", "wav": path, "secs": secs }),
                Err(e) => json!({ "event": "error", "what": format!("cannot write the recording {}: {e}", path.display()) }),
            }
        }
        EarEvent::Sleep => json!({ "event": "sleep", "peak": level.0, "loudest": level.1, "threshold": level.2 }),
        EarEvent::Hearing(samples) => json!({ "event": "hearing", "pcm": wav::base64(&wav::pcm16(&samples)) }),
    }
}

/// 给 app 录的一段最长几秒。
const CLIP_MAX_SECS: u32 = 60;

/// 给 app 录的一段完了：`send` 就落成文件、路径给运行时；不然扔掉，告诉它不发了。
fn clip_json((id, c): (u64, Clip), send: bool, out_dir: &std::path::Path, n: &mut u32) -> Value {
    if !send {
        return json!({ "event": "clip", "id": id, "error": "not sent" });
    }
    *n += 1;
    let path = out_dir.join(format!("clip-{n:03}.wav"));
    let secs = c.secs();
    match wav::write(&path, &c.finish(), SAMPLE_RATE) {
        Ok(()) => json!({ "event": "clip", "id": id, "wav": path, "secs": secs }),
        Err(e) => json!({ "event": "clip", "id": id, "error": format!("cannot write the recording {}: {e}", path.display()) }),
    }
}

/// 设混音器：一条一条设，设不上的报出来，接着设下一条。
/// 设一串混音器。都设上了回 true；没设上的报错。
fn set_mixer(card: u32, mixer: &[String]) -> bool {
    let mut ok = true;
    for m in mixer {
        let r = match alsa::parse_mixer(m) {
            Some((name, value)) => alsa::mixer_set(card, name, value),
            None => Err(anyhow::anyhow!("write a mixer setting as name=value: {m}")),
        };
        if let Err(e) = r {
            emit(json!({ "event": "error", "what": format!("mixer: {e:#}") }));
            ok = false;
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::{amplify, game_in, game_take, mono_of, Game, Watch, GAME_MAX};
    use std::time::{Duration, Instant};

    /// 6 声道的阵列：给了声道只取那一路；没给、或者给的超出声道数，平均。
    #[test]
    fn mono_picks_one_channel_or_averages() {
        let buf: Vec<i16> = [0, 16384, 0, 0, 0, 0, 0, -16384, 0, 0, 0, 0].to_vec();
        assert_eq!(mono_of(&buf, 6, Some(1)), vec![0.5, -0.5]);
        assert_eq!(mono_of(&buf, 6, None), vec![0.5 / 6.0, -0.5 / 6.0]);
        assert_eq!(mono_of(&buf, 6, Some(9)), vec![0.5 / 6.0, -0.5 / 6.0]);
    }

    /// 数字增益：30 dB 把 -60 dBFS 的话放到 -30 dBFS 上下，太响的削顶。
    #[test]
    fn gain_amplifies_and_clips() {
        let g = 10f32.powf(30.0 / 20.0);
        let mut s = [0.001, -0.001, 0.5, -0.5];
        amplify(&mut s, g);
        assert!((s[0] - 0.0316).abs() < 0.001 && (s[1] + 0.0316).abs() < 0.001);
        assert_eq!(&s[2..], &[1.0, -1.0]);
        let mut same = [0.3];
        amplify(&mut same, 1.0);
        assert_eq!(same, [0.3]);
    }

    /// 游戏的声音：进来的帧排着，取的时候不够补静音；排太多扔掉旧的。
    #[test]
    fn game_sound_queues_and_drops_old() {
        let g: Game = Default::default();
        game_in(&g, &[0x00, 0x40, 0x00, 0xc0]);
        assert_eq!(game_take(&g, 3), [0.5, -0.5, 0.0]);
        let frame = vec![0u8; GAME_MAX * 2 + 200];
        game_in(&g, &frame);
        assert_eq!(super::lock(&g).len(), GAME_MAX);
    }

    /// 整机睡醒：马上重开，三秒里都快试；别的错照旧等两秒。
    #[test]
    fn the_speaker_opens_again_right_after_a_suspend() {
        let e = |n| anyhow::Error::new(std::io::Error::from_raw_os_error(n)).context("ALSA write");
        let mut hurry = None;
        assert!(super::write_failed("x", &e(libc::ENODEV), &mut hurry).ends_with("in 2000 ms"));
        assert_eq!(hurry, None);
        assert!(super::write_failed("x", &e(86), &mut hurry).ends_with("again now"));
        let end = hurry.unwrap();
        assert_eq!(super::retry_wait(hurry, end - Duration::from_millis(1)), super::WAKE_RETRY);
        assert_eq!(super::retry_wait(hurry, end), super::RETRY);
    }

    /// 等 USB 声卡：没有只说一次，开上说一次；断了再等，又只说一次。
    #[test]
    fn watch_tells_missing_once_and_opened_once() {
        let t0 = Instant::now();
        let mut w = Watch::new("microphone", t0);
        let e = anyhow::anyhow!("no capture device");
        let said = w.missing(&e, t0).unwrap();
        assert!(said.contains("cannot open the microphone") && said.contains("no capture device"), "{said}");
        for _ in 0..100 {
            assert_eq!(w.missing(&e, t0), None);
        }
        assert_eq!(w.opened().as_deref(), Some("microphone open"));
        // 拔了：再打不开马上说一次，插回来再说开了。
        w.lost(t0);
        assert!(w.missing(&e, t0).is_some());
        assert_eq!(w.missing(&e, t0), None);
        assert_eq!(w.opened().as_deref(), Some("microphone open"));
        // 读出错但马上又开上：说一句开了。
        w.lost(t0);
        assert_eq!(w.opened().as_deref(), Some("microphone open"));
    }

    /// 开机那一段（板载声卡还没出来）打不开不说；按时开上也不说。
    #[test]
    fn watch_is_quiet_while_booting() {
        let t0 = Instant::now();
        let mut w = Watch::new("speaker", t0 + Duration::from_secs(90));
        let e = anyhow::anyhow!("no playback device");
        assert!(w.early(t0));
        assert_eq!(w.missing(&e, t0), None);
        assert_eq!(w.opened(), None);
        // 过了那一段还没有：说一次。
        let late = t0 + Duration::from_secs(91);
        assert!(!w.early(late));
        assert!(w.missing(&e, late).is_some());
        assert_eq!(w.missing(&e, late), None);
    }

    /// 提示音：短、有声、头尾是零（不「啪」）。
    #[test]
    fn volume_goes_by_square() {
        assert_eq!(super::gain_of(100), 1.0);
        assert_eq!(super::gain_of(0), 0.0);
        assert!((super::gain_of(50) - 0.25).abs() < 1e-6);
        assert_eq!(super::gain_of(300), 1.0, "超过 100 按 100");
    }

    #[test]
    fn listen_sound_takes_up_to_one_and_a_half_seconds() {
        let dir = std::env::temp_dir().join(format!("qaudio-listen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (short, long) = (dir.join("short.wav"), dir.join("long.wav"));
        qaudio::wav::write(&short, &vec![0.1; 8000], 16_000).unwrap();
        qaudio::wav::write(&long, &vec![0.1; 32_000], 16_000).unwrap();
        assert_eq!(super::listen_sound_or_tone(Some(&short)).len(), 8000, "半秒的照用");
        assert_eq!(super::listen_sound_or_tone(Some(&long)), super::listen_tone(), "两秒的太长，用叮");
        assert_eq!(super::listen_sound_or_tone(Some(&dir.join("none.wav"))), super::listen_tone(), "读不了用叮");
        assert_eq!(super::listen_sound_or_tone(None), super::listen_tone());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn listen_tone_is_short_and_soft_at_the_edges() {
        let t = super::listen_tone();
        assert_eq!(t.len(), 1920);
        assert!(t[0].abs() < 1e-3 && t[t.len() - 1].abs() < 0.02);
        let peak = t.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.25 && peak <= 0.3, "{peak}");
    }
}
