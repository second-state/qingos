//! 音频进程认唤醒词（ADR 0071）：用真模型和真录音跑一遍 qaudio。模型不进仓库，先取：
//!
//!   image/get-wake-model.sh
//!   QING_WAKE_MODEL=$PWD/image/out cargo test -p qaudio --test wake
//!
//! 没给 `QING_WAKE_MODEL`（image/out 的绝对路径）就跳过。

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 跑一遍：先发 `cmds`，再等文件放完。回它说的每一行。
fn run(out: &std::path::Path, cmds: &[&str]) -> Vec<String> {
    let dir = tempfile_dir();
    let mut child = Command::new(env!("CARGO_BIN_EXE_qaudio"))
        .args(["--wav", out.join("test/wake.wav").to_str().unwrap(), "--out-dir", dir.to_str().unwrap()])
        .args(["--wake-model", out.join("wake").to_str().unwrap(), "--wake-word", "文森特卡索", "--wake-tokens", "w én s ēn t è k ǎ s uǒ"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for c in cmds {
        writeln!(stdin, "{c}").unwrap();
    }
    let t0 = Instant::now();
    let mut lines = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        let eof = line.contains(r#""event":"eof""#);
        lines.push(line);
        if eof || t0.elapsed() > Duration::from_secs(120) {
            break;
        }
    }
    let _ = writeln!(stdin, r#"{{"cmd":"quit"}}"#);
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(dir);
    lines
}

fn tempfile_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("qaudio-wake-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn model() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var("QING_WAKE_MODEL").ok()?);
    p.join("wake/encoder.onnx").exists().then_some(p)
}

#[test]
fn wakes_on_the_word_and_records_what_follows() {
    let Some(out) = model() else { return };
    let lines = run(&out, &[]);
    let wake = lines.iter().position(|l| l.contains(r#""event":"wake""#) && l.contains("文森特卡索"));
    let rec = lines.iter().position(|l| l.contains(r#""event":"recorded""#));
    assert!(matches!((wake, rec), (Some(w), Some(r)) if w < r), "认到唤醒词以后录了一句：{lines:?}");
}

#[test]
fn muted_does_not_wake() {
    let Some(out) = model() else { return };
    let lines = run(&out, &[r#"{"cmd":"spot","on":false}"#]);
    assert!(lines.iter().all(|l| !l.contains(r#""event":"wake""#) && !l.contains(r#""event":"recorded""#)), "静音时不认：{lines:?}");
}
