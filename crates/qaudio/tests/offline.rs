//! 音频进程在本机认话（ADR 0078）：用真模型和真录音跑一遍 qaudio。模型不进仓库，先取：
//!
//!   image/get-listen-model.sh
//!   QING_LISTEN_MODEL=$PWD/image/out cargo test -p qaudio --test offline
//!
//! 没给 `QING_LISTEN_MODEL`（image/out 的绝对路径）就跳过。

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 起 qaudio，让它认 `wav`。`model` 是 None 就不给模型。回 `recognized` 那一行。
fn recognize(out: &Path, model: Option<&Path>, wav: &Path) -> serde_json::Value {
    let dir = std::env::temp_dir().join(format!("qaudio-offline-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_qaudio"));
    cmd.args(["--wav", out.join("test/listen.wav").to_str().unwrap(), "--out-dir", dir.to_str().unwrap()]);
    if let Some(m) = model {
        cmd.args(["--offline-model", m.to_str().unwrap()]);
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{}", serde_json::json!({ "cmd": "recognize", "wav": wav })).unwrap();
    let t0 = Instant::now();
    let mut got = serde_json::Value::Null;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap_or_default();
        if v["event"] == "recognized" {
            got = v;
            break;
        }
        if t0.elapsed() > Duration::from_secs(120) {
            break;
        }
    }
    let _ = writeln!(stdin, r#"{{"cmd":"quit"}}"#);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(dir);
    got
}

fn out() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var("QING_LISTEN_MODEL").ok()?);
    p.join("listen/encoder.onnx").exists().then_some(p)
}

/// 认出来的字和 sherpa-onnx 用同一个模型认的一样（2026-12-08 对过）。
#[test]
fn recognizes_a_recording() {
    let Some(out) = out() else { return };
    let wav = out.join("test/listen.wav");
    let v = recognize(&out, Some(&out.join("listen")), &wav);
    assert_eq!(v["text"], "对我做了介绍那么我想说的是大家如果对我的研究感兴趣", "{v}");
    assert_eq!(v["wav"], wav.to_str().unwrap());
}

/// 没给模型、录音读不了：回一行带 error 的，不卡住运行时。
#[test]
fn says_why_when_it_cannot() {
    let Some(out) = out() else { return };
    let v = recognize(&out, None, &out.join("test/listen.wav"));
    assert!(v["error"].as_str().is_some_and(|e| e.contains("没有本机的识别模型")), "{v}");
    let v = recognize(&out, Some(&out.join("listen")), Path::new("/nonexistent.wav"));
    assert!(v["error"].is_string() && v["text"].is_null(), "{v}");
}
