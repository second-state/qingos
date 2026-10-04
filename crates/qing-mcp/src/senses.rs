//! 感官进程这头的桥：起 `qing-sense`，它听到的进总线，总线上要说的话给它。
//!
//! 协议是一行一条 JSON（见 qing-sense 的说明）。感官进程被隔离：独立用户、cgroup、没有网络——
//! 音频进了它就出不去，这是"本地优先"的硬保证。

use anyhow::{anyhow, Context, Result};
use qing_core::config::SensesCfg;
use qing_core::{Bus, Event};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::Mutex;

pub struct SenseProcess {
    pub pid: u32,
    pub isolated: bool,
    _child: Child,
}

impl SenseProcess {
    pub async fn spawn(cfg: &SensesCfg, bus: Bus) -> Result<Arc<Self>> {
        let mut args = vec!["--models".to_string(), cfg.models.clone()];
        for k in &cfg.keywords {
            args.push("--keyword".into());
            args.push(k.clone());
        }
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
        if let Some(t) = &cfg.tts {
            args.push("--tts".into());
            args.push(t.clone());
        }
        let spawned = crate::isolate::spawn(&crate::isolate::Spec {
            name: "sense".into(),
            command: cfg.command.clone(),
            args,
            uid: cfg.uid,
            memory_mb: cfg.memory_mb,
            network: false,
            extra_env: Vec::new(),
        })
        .with_context(|| format!("起不来感官进程 {}", cfg.command))?;
        let crate::isolate::Spawned {
            mut child,
            pid,
            isolated,
        } = spawned;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("没有 stdout"))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("没有 stdin"))?;
        let stdin = Arc::new(Mutex::new(stdin));

        // 它说的：进总线。
        {
            let bus = bus.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    match v["event"].as_str() {
                        Some("wake") => {
                            bus.emit(Event::Wake(v["keyword"].as_str().unwrap_or("").to_string()))
                        }
                        Some("heard") => {
                            if let Some(t) = v["text"].as_str() {
                                bus.emit(Event::Heard(t.to_string()));
                            }
                        }
                        Some("sleep") => bus.emit(Event::Sleep),
                        Some("said") => bus.emit(Event::Said),
                        Some("error") => eprintln!("[sense] {}", v["what"]),
                        Some("saying") => eprintln!("[sense] 开始合成 {} 个字", v["chars"]),
                        Some("synth") => eprintln!(
                            "[sense] 合成 {:.1} 秒的话用了 {} 毫秒",
                            v["secs"].as_f64().unwrap_or(0.0),
                            v["took_ms"]
                        ),
                        Some("played") => eprintln!(
                            "[sense] 放完 {:.1} 秒，用了 {} 毫秒",
                            v["secs"].as_f64().unwrap_or(0.0),
                            v["took_ms"]
                        ),
                        Some("ready") => eprintln!(
                            "[sense] 就绪：麦克风 {}，音箱 {}",
                            v["mic"].as_str().unwrap_or("?"),
                            v["speaker"].as_str().unwrap_or("?")
                        ),
                        _ => {}
                    }
                }
                eprintln!("[sense] 感官进程退出了");
            });
        }
        // 总线上的：给它。
        {
            let mut rx = bus.subscribe();
            let stdin = stdin.clone();
            tokio::spawn(async move {
                loop {
                    let cmd = match rx.recv().await {
                        Ok(Event::Say(t)) | Ok(Event::Ask(t)) => json!({ "cmd": "say", "text": t }),
                        Ok(Event::Wake(src)) if src == "按键" => json!({ "cmd": "wake" }),
                        Ok(Event::Hush) => json!({ "cmd": "hush" }),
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
        Ok(Arc::new(SenseProcess {
            pid,
            isolated,
            _child: child,
        }))
    }
}
