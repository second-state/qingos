//! 合成在子女这边做，设备只放文件。先用 Edge 浏览器的朗读接口（`uvx edge-tts`，音色「晓晓」，不要 key；
//! 它不公开，常断），断了退回 macOS 自带的 `say`（婷婷）；两个都没有就不带声音，设备只出文字。
//! 出的是 16 kHz 单声道 16 位的 WAV。`FAMILY_VOICE=off` 关掉（测试用）。

use crate::store::Reminder;
use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::process::Command;

fn voice() -> String {
    std::env::var("FAMILY_VOICE").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "zh-CN-XiaoxiaoNeural".into())
}

pub fn cn_num(n: u32) -> String {
    const D: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    match n {
        0..=9 => D[n as usize].into(),
        10 => "十".into(),
        11..=19 => format!("十{}", D[(n - 10) as usize]),
        _ => format!("{}十{}", D[(n / 10) as usize], if n.is_multiple_of(10) { "" } else { D[(n % 10) as usize] }),
    }
}

pub fn spoken_time(hm: &str) -> String {
    let (h, m) = hm.split_once(':').unwrap_or((hm, "0"));
    let (h, m) = (h.parse().unwrap_or(0), m.parse().unwrap_or(0));
    if m == 0 {
        format!("{}点", cn_num(h))
    } else {
        format!("{}点{}分", cn_num(h), cn_num(m))
    }
}

/// 设备到点念的那句：和 apps/family 的 fire_due 一个样子。
pub fn reminder_spoken(r: &Reminder) -> String {
    let who = if r.who == "两人" { "爸爸妈妈" } else { r.who.as_str() };
    let mut s = format!("{}，{}了，该{}了。", who, spoken_time(&r.at), r.what);
    s.push_str(&r.note);
    s
}

async fn run(cmd: &str, args: &[&str]) -> bool {
    let fut = Command::new(cmd).args(args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    matches!(tokio::time::timeout(std::time::Duration::from_secs(60), fut).await, Ok(Ok(s)) if s.success())
}

fn which(cmd: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
}

/// 合成一句，返回文件名；合成不了返回 None。同一句同一音色只合成一次（名字是散列）。
pub async fn synth(dir: &Path, text: &str) -> Option<String> {
    let v = voice();
    if text.is_empty() || v == "off" {
        return None;
    }
    let h = Sha256::digest(format!("{v}\n{text}").as_bytes());
    let name = format!("{}.wav", h.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>());
    let fp = dir.join(&name);
    if fp.is_file() {
        return Some(name);
    }
    std::fs::create_dir_all(dir).ok()?;
    let out = fp.to_string_lossy().into_owned();
    if which("uvx") && which("ffmpeg") {
        let mp3 = format!("{out}.mp3");
        let ok = run("uvx", &["edge-tts", "--voice", &v, "--text", text, "--write-media", &mp3]).await
            && run("ffmpeg", &["-y", "-loglevel", "error", "-i", &mp3, "-ar", "16000", "-ac", "1", "-sample_fmt", "s16", &out]).await;
        let _ = std::fs::remove_file(&mp3);
        if ok && fp.is_file() {
            return Some(name);
        }
        eprintln!("[family-server] Edge 朗读接口合成不了，退回 say");
    }
    if which("say") && run("say", &["-v", "Tingting", "-o", &out, "--data-format=LEI16@16000", text]).await && fp.is_file() {
        return Some(name);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken() {
        assert_eq!(spoken_time("08:00"), "八点");
        assert_eq!(spoken_time("18:05"), "十八点五分");
        assert_eq!(spoken_time("20:30"), "二十点三十分");
        let r = Reminder { who: "两人".into(), what: "吃药".into(), at: "08:30".into(), note: "饭后".into(), ..Default::default() };
        assert_eq!(reminder_spoken(&r), "爸爸妈妈，八点三十分了，该吃药了。饭后");
    }
}
