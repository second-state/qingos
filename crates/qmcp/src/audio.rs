//! 音频进程这头：起 `qaudio`，它听到的进总线，总线上要说的话给它。
//!
//! 协议是一行一条 JSON（见 qaudio 的说明）。音频进程被隔离：独立用户、cgroup、没有网络。
//! 它只做断句：人按 A 之后开始听，一句话的录音交给运行时（总线上的 `Recorded`）。
//! 还给 app 录一段话（ADR 0018）：总线上的 `Record` / `RecordStop` 给它，录完的是 `Clip`。
//! 识别和合成是模型服务 `listen`、`speak` 角色的事（docs/adr/0004），运行时做，音频进程不联网。
//! 声音有两种来路，这里都存成文件让它放：卡带的 `sound`（app 自己合成的），`say` 带路径；
//! 系统合成的一句（`Speech`），`play` 带路径。

use anyhow::{anyhow, Context, Result};
use qcore::config::AudioCfg;
use qcore::{Bus, Event};
use serde_json::{json, Value};
use std::sync::Arc;

/// 声卡现在怎么样：音频进程起没起、麦克风和音箱开没开。控制台的 /api/state 回它。
#[derive(Default)]
struct Devices {
    /// 音频进程在跑。
    running: bool,
    /// (开着没有, 为什么没开)。没配这个设备、还没说过是 None。
    mic: Option<(bool, String)>,
    speaker: Option<(bool, String)>,
}

static DEVICES: std::sync::Mutex<Devices> = std::sync::Mutex::new(Devices { running: false, mic: None, speaker: None });

/// 声卡现在怎么样。没开音频是 running false。
pub fn status() -> Value {
    let d = DEVICES.lock().unwrap();
    let one = |x: &Option<(bool, String)>| x.as_ref().map(|(open, why)| json!({ "open": open, "why": why }));
    json!({ "running": d.running, "mic": one(&d.mic), "speaker": one(&d.speaker) })
}

/// 音频进程说的一条：记下声卡的样子。
fn note_device(v: &Value) {
    let mut d = DEVICES.lock().unwrap();
    match v["event"].as_str() {
        // 就绪时说了配没配：配了的先当还没开，等 device 来。
        Some("ready") => {
            d.running = true;
            let configured = |k: &str| (v[k].as_str() == Some("alsa")).then(|| (false, "还没开".to_string()));
            d.mic = configured("mic");
            d.speaker = configured("speaker");
        }
        Some("device") => {
            let state = Some((v["open"].as_bool().unwrap_or(false), v["why"].as_str().unwrap_or("").to_string()));
            match v["which"].as_str() {
                Some("mic") => d.mic = state,
                Some("speaker") => d.speaker = state,
                _ => {}
            }
        }
        _ => {}
    }
}
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::Mutex;

pub struct AudioProcess {
    pub pid: u32,
    pub isolated: bool,
    /// 进程本身（读它的退出状态的任务也拿着一份）。
    _child: Arc<tokio::sync::Mutex<Option<Child>>>,
}

impl AudioProcess {
    pub async fn spawn(cfg: &AudioCfg, bus: Bus) -> Result<Arc<Self>> {
        let mut args: Vec<String> = Vec::new();
        if let Some(w) = &cfg.wav {
            args.push("--wav".into());
            args.push(w.clone());
            args.push("--realtime".into());
        }
        if let Some(d) = &cfg.out_dir {
            args.push("--out-dir".into());
            args.push(d.clone());
        }
        if let Some(a) = &cfg.alsa {
            args.push("--alsa".into());
            args.push(a.clone());
        }
        if let Some(c) = &cfg.capture {
            args.push("--capture".into());
            args.push(c.clone());
        }
        for m in &cfg.mixer {
            args.push("--mixer".into());
            args.push(m.clone());
        }
        for m in &cfg.capture_mixer {
            args.push("--capture-mixer".into());
            args.push(m.clone());
        }
        if let Some(t) = cfg.threshold {
            args.push("--threshold".into());
            args.push(t.to_string());
        }
        if let Some(s) = cfg.silence_secs {
            args.push("--silence-secs".into());
            args.push(s.to_string());
        }
        if let Some(c) = cfg.capture_channel {
            args.push("--capture-channel".into());
            args.push(c.to_string());
        }
        if cfg.gain_db != 0.0 {
            args.push("--gain-db".into());
            args.push(cfg.gain_db.to_string());
        }
        args.push("--volume".into());
        args.push(cfg.volume.to_string());
        if cfg.barge {
            args.push("--barge".into());
        }
        if cfg.idle_close_secs > 0 {
            args.extend(["--idle-close-secs".into(), cfg.idle_close_secs.to_string()]);
        }
        // 开始听的声音（ADR 0073）：app 上次交的那段。读不了就用系统的叮。
        if let Some(data) = &cfg.listen_wav {
            match sound_file(&qcore::card::Sound { mime: "audio/wav".into(), data: data.clone() }) {
                Ok(p) => args.extend(["--listen-sound".into(), p.display().to_string()]),
                Err(e) => eprintln!("[audio] cannot use the listen sound: {e}"),
            }
        }
        // 唤醒词（ADR 0071）：词和写法都是产品配置给的，这里只传过去。
        let wake = cfg.wake.as_ref().filter(|w| !w.tokens.trim().is_empty());
        if let Some(w) = wake {
            args.extend(["--wake-model".into(), w.model.clone(), "--wake-word".into(), w.word.clone(), "--wake-tokens".into(), w.tokens.clone()]);
            if let Some(t) = w.threshold {
                args.extend(["--wake-threshold".into(), t.to_string()]);
            }
        }
        // 通话的帧（docs/adr/0019）：一对 socket，那头在它的 fd 3。
        let call_fd = crate::call::audio_socket().context("cannot create the call socket")?;
        args.push("--call-fd".into());
        args.push("3".into());
        let spawned = crate::isolate::spawn(&crate::isolate::Spec {
            name: "audio".into(),
            command: cfg.command.clone(),
            args,
            uid: cfg.uid,
            // 唤醒词的模型和推理库在 Linux 上约 30 MB，载入时最高 40 MB（docs/research/wake-word-2026-12-06.md）。
            memory_mb: cfg.memory_mb + if wake.is_some() { 64 } else { 0 },
            network: false,
            // 断句的门限：开发机上调声卡时用。别的环境变量不传（isolate.rs）。
            extra_env: std::env::var("QING_VAD_THRESHOLD").map(|v| vec![("QING_VAD_THRESHOLD".to_string(), v)]).unwrap_or_default(),
            pass_fd: Some(std::os::fd::AsRawFd::as_raw_fd(&call_fd)),
            confine: None,
        })
        .with_context(|| format!("cannot start the audio process {}", cfg.command))?;
        // 它那边已经有了，这边的这一头关掉。
        drop(call_fd);
        let crate::isolate::Spawned {
            mut child,
            pid,
            isolated,
        } = spawned;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
        let child_status: Arc<tokio::sync::Mutex<Option<Child>>> = Arc::new(tokio::sync::Mutex::new(Some(child)));
        let child_for_reader = child_status.clone();
        let stdin = Arc::new(Mutex::new(stdin));

        // 它说的：进总线。
        {
            let bus = bus.clone();
            let child_status = child_for_reader;
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    note_device(&v);
                    match v["event"].as_str() {
                        Some("device") if v["which"] == "mic" => {
                            let open = v["open"].as_bool().unwrap_or(false);
                            eprintln!("[audio] microphone {}", if open { "open" } else { "gone" });
                            bus.emit(Event::Mic(open));
                        }
                        Some("heard") => {
                            if let Some(t) = v["text"].as_str() {
                                bus.emit(Event::Heard(t.to_string()));
                            }
                        }
                        // 认命令词的芯片认出了一个词（ADR 0024）。
                        Some("word") => {
                            if let Some(w) = v["text"].as_str() {
                                eprintln!("[audio] command word: {w}");
                                bus.emit(Event::Word(w.to_string()));
                            }
                        }
                        // 正在说的一小段：运行时边听边认。
                        Some("hearing") => {
                            if let Some(pcm) = v["pcm"].as_str().and_then(qcore::card::base64_decode) {
                                bus.emit(Event::Hearing(pcm));
                            }
                        }
                        // 人插话了：音频进程已经停了在放的、开始听这句。运行时丢掉没念的，和按了说话键一样。
                        Some("barge") => {
                            eprintln!("[audio] the person interrupted");
                            bus.emit(Event::Wake("插话".into()));
                        }
                        // 当麦克风的文件放完了（测试）：验收脚本靠它知道录音放过。
                        Some("eof") => eprintln!("[audio] the file that stands in for the microphone ended"),
                        // 认到唤醒词了：音频进程已经停了在放的、叮过了、在听。和按了说话键一样。
                        Some("wake") => {
                            eprintln!("[audio] heard the wake word \"{}\"", v["word"].as_str().unwrap_or(""));
                            bus.emit(Event::Wake("唤醒词".into()));
                        }
                        // 一句话的录音：交给运行时去识别。
                        Some("recorded") => {
                            let secs = v["secs"].as_f64().unwrap_or(0.0);
                            let wav = v["wav"].as_str().unwrap_or("").to_string();
                            eprintln!("[audio] recorded {secs:.1} s: {wav}");
                            if !wav.is_empty() {
                                bus.emit(Event::Recorded { wav, secs });
                            }
                        }
                        // 给 app 录的一段（ADR 0018）：运行时交给要它的 app。
                        Some("clip") => {
                            let id = v["id"].as_u64().unwrap_or(0);
                            let result = match (v["wav"].as_str(), v["error"].as_str()) {
                                (Some(w), _) => Ok((w.to_string(), v["secs"].as_f64().unwrap_or(0.0))),
                                (None, e) => Err(e.unwrap_or("no recording").to_string()),
                            };
                            eprintln!("[audio] recording {id} for an app: {result:?}");
                            bus.emit(Event::Clip { id, result });
                        }
                        // 通话那头开不了声音：挂掉（docs/adr/0019）。
                        Some("call") => {
                            let id = v["id"].as_u64().unwrap_or(0);
                            eprintln!("[audio] cannot open the sound for call {id}: {}", v["error"]);
                            bus.emit(Event::CallStop { id });
                        }
                        Some("hangup") => eprintln!("[audio] the sound of call {} stopped after {:.1} s{}", v["id"], v["secs"].as_f64().unwrap_or(0.0), v["heard"].as_str().map(|h| format!(", the sound of the other side is in {h}")).unwrap_or_default()),
                        Some("sleep") => {
                            // 麦克风这次多响：没听到人说话时分得清是没信号（全是 0）还是太小（没到门限）。
                            if let (Some(p), Some(l), Some(t)) = (v["peak"].as_f64(), v["loudest"].as_f64(), v["threshold"].as_f64()) {
                                eprintln!("[audio] done listening: peak sample {p:.4}, loudest frame {l:.4}, threshold {t:.4}");
                            }
                            bus.emit(Event::Sleep)
                        }
                        Some("mixer") => eprintln!("[audio] mixer of sound card {}: {}", v["card"], v["controls"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; ")).unwrap_or_default()),
                        // 录音卡的混音器设上了：插上时内核可能把音量留在最小，看得出到底设没设上。
                        Some("capture_mixer") => eprintln!("[audio] capture mixer of sound card {} set: {}", v["card"], v["controls"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; ")).unwrap_or_default()),
                        Some("tuned") => eprintln!("[audio] microphone adjusted: gain {} dB, threshold {:.4}, end of speech {} s, capture mixer {}", v["gain_db"], v["threshold"].as_f64().unwrap_or(0.0), v["silence_secs"], v["capture_mixer"]),
                        // 放着话时多响：给画布 app 的嘴（ADR 0058）。
                        Some("level") => qcore::canvas::set_level(v["v"].as_f64().unwrap_or(0.0) as f32),
                        // 在听时麦克风多响：屏上的声波。
                        Some("mic") => qcore::canvas::set_mic(v["v"].as_f64().unwrap_or(0.0) as f32),
                        Some("said") => bus.emit(Event::Said),
                        Some("error") => eprintln!("[audio] {}", v["what"]),
                        Some("played") => eprintln!(
                            "[audio] played {:.1} s in {} ms (the extra time is the wait for the next part)",
                            v["secs"].as_f64().unwrap_or(0.0),
                            v["took_ms"]
                        ),
                        Some("ready") => eprintln!(
                            "[audio] ready: microphone {}, speaker {}",
                            v["mic"].as_str().unwrap_or("?"),
                            v["speaker"].as_str().unwrap_or("?")
                        ),
                        _ => {}
                    }
                }
                *DEVICES.lock().unwrap() = Devices::default();
                // 怎么退出的：退出码还是信号（SIGILL 这种不会自己留话）。
                match tokio::time::timeout(std::time::Duration::from_secs(3), child_status.lock().await.as_mut().unwrap().wait()).await {
                    Ok(Ok(st)) => {
                        use std::os::unix::process::ExitStatusExt;
                        match (st.code(), st.signal()) {
                            (Some(c), _) => eprintln!("[audio] the audio process exited (exit code {c})"),
                            (None, Some(sig)) => eprintln!("[audio] the audio process exited (signal {sig}{})", match sig { 4 => ", illegal instruction: the CPU does not have the instruction set it was compiled for", 11 => ", segmentation fault", 9 => ", killed (out of memory?)", 6 => ", abort", _ => "" }),
                            _ => eprintln!("[audio] the audio process exited"),
                        }
                    }
                    _ => eprintln!("[audio] the audio process exited"),
                }
            });
        }
        // 总线上的：给它。
        {
            let mut rx = bus.subscribe();
            let stdin = stdin.clone();
            tokio::spawn(async move {
                // 卡带的声音：Sound 紧跟着 Say 来，存成文件等下一句用。上一句的文件在这时删。
                let mut pending: Option<std::path::PathBuf> = None;
                let mut last: Option<std::path::PathBuf> = None;
                // 系统合成的声音：音频进程收到 play 就读进内存，留最近一些文件就够，旧的删。
                // 一句边收边放切成好几段，一下来好几段时音频进程还没读，留少了会删掉它没读的。
                let mut played: std::collections::VecDeque<std::path::PathBuf> = Default::default();
                // 换开始听的声音时写的文件。
                let mut listen_file: Option<std::path::PathBuf> = None;
                loop {
                    let cmd = match rx.recv().await {
                        Ok(Event::Speech(s)) => match sound_file(&s) {
                            Ok(p) => {
                                let cmd = json!({ "cmd": "play", "wav": p });
                                played.push_back(p);
                                while played.len() > 32 {
                                    let _ = std::fs::remove_file(played.pop_front().unwrap());
                                }
                                cmd
                            }
                            Err(e) => {
                                eprintln!("[audio] cannot play the synthesized speech: {e}");
                                continue;
                            }
                        },
                        // 换开始听的声音（ADR 0073）：音频进程收到就读进内存，文件留着也没用。None 是换回叮。
                        Ok(Event::ListenSound(s)) => match s.map(|s| sound_file(&s)).transpose() {
                            Ok(p) => {
                                // 上一回的文件音频进程早读过了：删掉。
                                if let Some(old) = std::mem::replace(&mut listen_file, p.clone()) {
                                    let _ = std::fs::remove_file(old);
                                }
                                json!({ "cmd": "listen_sound", "wav": p })
                            }
                            Err(e) => {
                                eprintln!("[audio] cannot use the listen sound: {e}");
                                continue;
                            }
                        },
                        Ok(Event::Sound(s)) => {
                            match sound_file(&s) {
                                Ok(p) => pending = Some(p),
                                Err(e) => eprintln!("[audio] cannot play the sound of the card: {e}"),
                            }
                            continue;
                        }
                        Ok(Event::Say(t)) | Ok(Event::Ask(t)) => {
                            if let Some(p) = last.take() {
                                let _ = std::fs::remove_file(p);
                            }
                            match pending.take() {
                                Some(p) => {
                                    let cmd = json!({ "cmd": "say", "text": t, "wav": p });
                                    last = Some(p);
                                    cmd
                                }
                                None => json!({ "cmd": "say", "text": t }),
                            }
                        }
                        Ok(Event::Wake(src)) if src == "按键" || src == "屏" => json!({ "cmd": "wake" }),
                        // 按住说话键（ADR 0077 第 6 条）：不断句，松开（done）才交出去。
                        Ok(Event::Wake(src)) if src == qcore::voice::HOLD => json!({ "cmd": "wake", "hold": true }),
                        Ok(Event::Done) => json!({ "cmd": "done" }),
                        Ok(Event::Record { id, .. }) => json!({ "cmd": "record", "id": id }),
                        Ok(Event::RecordStop { id, send }) => json!({ "cmd": "stop", "id": id, "send": send }),
                        Ok(Event::CallStart { id, .. }) => json!({ "cmd": "call", "id": id }),
                        Ok(Event::CallEnd { id, .. }) => json!({ "cmd": "hangup", "id": id }),
                        Ok(Event::CallMute(on)) => json!({ "cmd": "mute", "on": on }),
                        // 静音了不认唤醒词（ADR 0070：关了麦克风，唤醒词一起停）。
                        Ok(Event::Mute(on)) => json!({ "cmd": "spot", "on": !on }),
                        Ok(Event::Answered { asks }) => json!({ "cmd": "follow", "open": asks }),
                        Ok(Event::Volume(level)) => json!({ "cmd": "volume", "level": level }),
                        Ok(Event::MicTune { gain_db, threshold, silence_secs, capture_mixer }) => json!({ "cmd": "tune", "gain_db": gain_db, "threshold": threshold, "silence_secs": silence_secs, "capture_mixer": capture_mixer }),
                        // 人取消了在听（或追问窗口自己过了）：不再录，录了一半的不要。
                        Ok(Event::Sleep) => json!({ "cmd": "sleep" }),
                        Ok(Event::Hush) => json!({ "cmd": "hush" }),
                        Ok(Event::Words(list)) => json!({ "cmd": "words", "list": list }),
                        Ok(Event::Quit) | Err(RecvError::Closed) => json!({ "cmd": "quit" }),
                        _ => continue,
                    };
                    let quit = cmd["cmd"] == "quit";
                    let mut line = cmd.to_string();
                    line.push('\n');
                    let mut w = stdin.lock().await;
                    let _ = w.write_all(line.as_bytes()).await;
                    let _ = w.flush().await;
                    if quit {
                        break;
                    }
                }
            });
        }
        Ok(Arc::new(AudioProcess {
            pid,
            isolated,
            _child: child_status,
        }))
    }
}

/// 卡带的声音写成文件，给音频进程读。它是另一个用户，所以文件谁都能读；放在临时目录，下一句来时删。
fn sound_file(s: &qcore::card::Sound) -> Result<std::path::PathBuf> {
    if s.mime != "audio/wav" {
        anyhow::bail!("only audio/wav is accepted, this is {}", s.mime);
    }
    let bytes = qcore::card::base64_decode(&s.data).ok_or_else(|| anyhow!("the sound data is not base64"))?;
    if bytes.len() < 44 || &bytes[..4] != b"RIFF" {
        anyhow::bail!("not a WAV file");
    }
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("qing-say-{}-{n}.wav", std::process::id()));
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o644).open(&path)?;
        std::io::Write::write_all(&mut f, &bytes)?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sound_file_only_takes_wav() {
        let bad = qcore::card::Sound { mime: "audio/mpeg".into(), data: String::new() };
        assert!(super::sound_file(&bad).is_err());
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&[0u8; 60]);
        let ok = qcore::card::Sound { mime: "audio/wav".into(), data: qcore::card::base64_encode(&wav) };
        let p = super::sound_file(&ok).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), wav);
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;

    /// 就绪时配了的先当没开；device 来了照它；没配的是 null。
    #[test]
    fn tracks_the_sound_card() {
        note_device(&json!({ "event": "ready", "mic": "alsa", "speaker": "none" }));
        assert_eq!(status()["mic"]["open"], false);
        assert!(status()["speaker"].is_null());
        note_device(&json!({ "event": "device", "which": "mic", "open": true, "why": "" }));
        assert_eq!(status()["mic"]["open"], true);
        assert_eq!(status()["running"], true);
        note_device(&json!({ "event": "device", "which": "mic", "open": false, "why": "断了" }));
        assert_eq!(status()["mic"]["why"], "断了");
    }
}
