//! 感知进程这头：起 `qsense`，它给的感知信号进总线（ADR 0066）。
//!
//! 协议是一行一条 JSON（见 qsense 的说明）。感知进程被隔离：独立用户、cgroup、没有网络。
//! 画面不出那个进程。这头只收它算出来的几个数，不给它发东西。

use anyhow::{anyhow, Context, Result};
use qcore::config::SenseCfg;
use qcore::{Bus, Event};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};

/// 起感知进程。它退出了只记一行，不再起：摄像头的事等人看日志。
pub fn spawn(cfg: &SenseCfg, bus: Bus) -> Result<u32> {
    let args = match (&cfg.camera, cfg.fake) {
        (_, true) => vec!["--fake".to_string()],
        (Some(dev), false) => vec!["--camera".to_string(), dev.clone()],
        (None, false) => return Err(anyhow!("[sense] 没写 camera，也没写 fake")),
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
    .with_context(|| format!("起不来感知进程 {}", cfg.command))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("没有 stdout"))?;
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            match v["event"].as_str() {
                Some("signal") => bus.emit(Event::Sense(signal(v))),
                Some("ready") => eprintln!("[sense] 就绪：来源 {}", v["source"].as_str().unwrap_or("?")),
                Some("error") => eprintln!("[sense] {}", v["what"].as_str().unwrap_or("?")),
                _ => {}
            }
        }
        let st = child.wait().await;
        eprintln!("[sense] 感知进程退出了：{st:?}");
    });
    Ok(pid)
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
}
