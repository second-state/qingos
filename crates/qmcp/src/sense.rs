//! 感知进程这头：起 `qsense`，它给的感知信号进总线（ADR 0066）。
//!
//! 协议是一行一条 JSON（见 qsense 的说明）。感知进程被隔离：独立用户、cgroup、没有网络。
//! 画面不出那个进程。这头只收它算出来的几个数，不给它发东西。
//! 人能关掉摄像头（ADR 0070）：[`Sense::set`] 停掉或再起这个进程。

use anyhow::{anyhow, Context, Result};
use qcore::config::SenseCfg;
use qcore::{Bus, Event};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::oneshot;

/// 感知进程的开关（ADR 0070）：人关了摄像头就停掉它，摄像头的设备跟着关；开了再起。
pub struct Sense {
    cfg: SenseCfg,
    bus: Bus,
    run: Mutex<Option<Running>>,
}

struct Running {
    pid: u32,
    stop: oneshot::Sender<()>,
    /// 进程已经退出了（自己退的，或者被关了）。
    done: Arc<AtomicBool>,
}

impl Sense {
    pub fn new(cfg: SenseCfg, bus: Bus) -> Arc<Sense> {
        Arc::new(Sense { cfg, bus, run: Mutex::new(None) })
    }

    /// 在跑就回它的 pid。自己退出了算不在跑。
    pub fn running(&self) -> Option<u32> {
        self.run.lock().unwrap().as_ref().filter(|r| !r.done.load(Ordering::SeqCst)).map(|r| r.pid)
    }

    /// 开或关。开着再开、关着再关，什么也不做。开了回 pid。
    pub fn set(&self, on: bool) -> Result<Option<u32>> {
        let mut run = self.run.lock().unwrap();
        let alive = run.take().filter(|r| !r.done.load(Ordering::SeqCst));
        match (on, alive) {
            (true, Some(r)) => {
                let pid = r.pid;
                *run = Some(r);
                Ok(Some(pid))
            }
            (true, None) => {
                let r = start(&self.cfg, self.bus.clone())?;
                let pid = r.pid;
                *run = Some(r);
                Ok(Some(pid))
            }
            (false, Some(r)) => {
                let _ = r.stop.send(());
                Ok(None)
            }
            (false, None) => Ok(None),
        }
    }
}

/// 起感知进程。它自己退出了只记一行，不再起：摄像头的事等人看日志。
fn start(cfg: &SenseCfg, bus: Bus) -> Result<Running> {
    let args = match (&cfg.camera, cfg.fake) {
        (_, true) => vec!["--fake".to_string()],
        (Some(dev), false) => vec!["--camera".to_string(), dev.clone()],
        (None, false) => return Err(anyhow!("[sense] has neither camera nor fake")),
    };
    let crate::isolate::Spawned { mut child, pid, .. } = crate::isolate::spawn(&crate::isolate::Spec {
        name: "sense".into(),
        command: cfg.command.clone(),
        args,
        uid: cfg.uid,
        memory_mb: cfg.memory_mb,
        network: false,
        extra_env: vec![],
        pass_fd: None,
        confine: None,
    })
    .with_context(|| format!("cannot start the sense process {}", cfg.command))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let (stop, mut stopped) = oneshot::channel::<()>();
    let done = Arc::new(AtomicBool::new(false));
    let done2 = done.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        loop {
            tokio::select! {
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
                    let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                    match v["event"].as_str() {
                        Some("signal") => bus.emit(Event::Sense(signal(v))),
                        Some("ready") => eprintln!("[sense] ready: source {}", v["source"].as_str().unwrap_or("?")),
                        Some("error") => eprintln!("[sense] {}", v["what"].as_str().unwrap_or("?")),
                        _ => {}
                    }
                }
                _ = &mut stopped => {
                    let _ = child.kill().await;
                    done2.store(true, Ordering::SeqCst);
                    eprintln!("[sense] the camera is off, stopped the sense process");
                    return;
                }
            }
        }
        let st = child.wait().await;
        done2.store(true, Ordering::SeqCst);
        eprintln!("[sense] the sense process exited: {st:?}");
    });
    Ok(Running { pid, stop, done })
}

/// 去掉协议的字段，剩下的是给 app 的感知信号。
fn signal(mut v: Value) -> Value {
    if let Some(m) = v.as_object_mut() {
        m.remove("event");
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn signal_drops_event() {
        let v = super::signal(serde_json::json!({ "event": "signal", "what": "face", "seen": true }));
        assert_eq!(v, serde_json::json!({ "what": "face", "seen": true }));
    }

    /// 关了就停、没有信号；再开又有信号。用一个一直报脸的脚本当感知进程。
    #[tokio::test]
    async fn switch_stops_and_starts() {
        use qcore::{Bus, Event};
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("qsense-switch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("qsense");
        std::fs::write(&script, "#!/bin/sh\nwhile true; do echo '{\"event\":\"signal\",\"what\":\"face\"}'; sleep 0.05; done\n").unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let cfg = qcore::config::SenseCfg { command: script.display().to_string(), fake: true, ..Default::default() };
        let bus = Bus::new();
        let sense = super::Sense::new(cfg, bus.clone());
        let mut rx = bus.subscribe();
        let next = |rx: &mut tokio::sync::broadcast::Receiver<Event>, secs| {
            let mut rx = rx.resubscribe();
            async move { tokio::time::timeout(Duration::from_secs(secs), async { loop { if let Ok(Event::Sense(_)) = rx.recv().await { return; } } }).await.is_ok() }
        };

        let pid = sense.set(true).unwrap().expect("开了有 pid");
        assert_eq!(sense.set(true).unwrap(), Some(pid), "开着再开是同一个进程");
        assert!(next(&mut rx, 3).await, "开着有感知信号");

        assert_eq!(sense.set(false).unwrap(), None);
        for _ in 0..50 {
            if sense.running().is_none() { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(sense.running(), None, "关了就不在跑");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!next(&mut rx, 1).await, "关了没有感知信号");

        assert!(sense.set(true).unwrap().is_some());
        assert!(next(&mut rx, 3).await, "再开又有");
        sense.set(false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
