//! 感知进程（ADR 0066）：摄像头的画面只在这个进程里算，出来的只有感知信号。
//!
//! 运行时起它（qmcp 的 sense.rs），读它的标准输出，一行一条 JSON：
//! - `{"event": "ready", "source": "fake"}`：起来了。
//! - `{"event": "signal", "what": "face", "seen": true, "x": 0.1, "y": -0.2, "size": 0.3, "look": true, "shape": {"browDownLeft": 0.6, ...}}`
//!   看到一张脸：位置 x、y 是 -1 到 1（右、下是正），size 是脸宽占画面宽的几分之几，look 是人在不在看设备，
//!   shape 是表情的系数，0 到 1，名字照 ARKit 的 blendshape。`seen: false` 是脸没了，别的都不带。
//! - `{"event": "error", "what": "..."}`：出错，运行时记一行。
//!
//! 一秒最多 10 条，没变化不发。画面不写盘、不出这个进程；这个进程没有网络（运行时隔离它）。
//!
//! 读摄像头时，开了说一次 `{"event": "ready", "source": "camera", "width": 1920, "height": 1080, "format": "RG12"}`。
//! 摄像头没了（隐私开关断开）说一次 error，回来了再说一次 ready。认脸还没做：现在只取帧、调曝光，不出 `face`。
//!
//!   qsense --fake                     自己编一张脸来来去去（开发机、QEMU）
//!   qsense --camera <视频设备>        读摄像头（ADR 0074）
//!   qsense --check <视频设备> [--pattern N] [--secs S]
//!                                     上板时人看的：每秒打一行帧率、亮度、数据怎么对齐，S 秒后退出（默认 5）。
//!                                     N 不是 0 时传感器出第 N 种测试图，不调曝光。不存画面。运行时的感知进程要先停（控制台关摄像头）。

#[macro_use]
extern crate qlog;

mod camera;
mod raw;
mod v4l2;

use serde_json::{json, Value};
use std::io::Write;
use std::time::{Duration, Instant};

/// 两条信号之间至少隔多久：一秒最多 10 条。
const EVERY: Duration = Duration::from_millis(100);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--fake") {
        say(json!({ "event": "ready", "source": "fake" }));
        run(fake);
    } else if let Some(dev) = value(&args, "--camera") {
        let mut cam = camera::V4l2 { path: dev, pattern: 0 };
        // 认脸以前，帧只用来调曝光。
        camera::serve(&mut cam, true, &mut say, &mut std::thread::sleep, &mut |_, _| true);
    } else if let Some(dev) = value(&args, "--check") {
        let pattern: i32 = value(&args, "--pattern").and_then(|v| v.parse().ok()).unwrap_or(0);
        let secs: u64 = value(&args, "--secs").and_then(|v| v.parse().ok()).unwrap_or(5);
        check(dev, pattern, Duration::from_secs(secs));
    } else {
        eprintln!("usage: qsense --fake | --camera <video device> | --check <video device> [--pattern N] [--secs S]");
        std::process::exit(2);
    }
}

/// `--名字 值` 的值。
fn value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

/// 上板时看摄像头通没通：每秒一行。开不了就打出错在哪，不重试。
fn check(dev: String, pattern: i32, secs: Duration) {
    let mut cam = camera::V4l2 { path: dev, pattern };
    let start = Instant::now();
    let mut last: Option<Instant> = None;
    camera::serve(
        &mut cam,
        pattern == 0,
        &mut |v| {
            println!("{v}");
            if v["event"] == "error" {
                std::process::exit(1);
            }
        },
        &mut std::thread::sleep,
        &mut |f, e| {
            if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                last = Some(Instant::now());
                let s = f.stats;
                println!(
                    "fps {:>2}  mean {:.3}  clipped {:>4.1}%  max {:>4}  aligned {}  exposure {} lines  gain {}  gray {}×{}",
                    f.fps,
                    s.mean,
                    s.clipped * 100.0,
                    s.max,
                    if s.msb { "high 12 bits" } else { "low 12 bits" },
                    e.lines,
                    e.gain,
                    f.gray.width,
                    f.gray.height
                );
            }
            start.elapsed() < secs
        },
    );
}

/// 一行 JSON 到标准输出。写不进去（运行时没了）就退出。
fn say(v: Value) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{v}").and_then(|_| out.flush()).is_err() {
        std::process::exit(0);
    }
}

/// 一张脸：位置、大小、在不在看、表情的系数。
#[derive(Clone, PartialEq)]
struct Face {
    x: f32,
    y: f32,
    size: f32,
    look: bool,
    shape: Vec<(&'static str, f32)>,
}

/// 每拍问一次来源这一刻看到了什么（没有脸是 None），变了才说：脸来了、走了、表情的系数变了 0.05 以上、位置挪了 0.05 以上。
fn run(mut source: impl FnMut(Duration) -> Option<Face>) {
    let start = Instant::now();
    let mut last: Option<Face> = None;
    loop {
        let face = source(start.elapsed());
        if changed(last.as_ref(), face.as_ref()) {
            say(signal(face.as_ref()));
            last = face;
        }
        std::thread::sleep(EVERY);
    }
}

fn changed(a: Option<&Face>, b: Option<&Face>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(a), Some(b)) => {
            let far = |p: f32, q: f32| (p - q).abs() >= 0.05;
            far(a.x, b.x) || far(a.y, b.y) || far(a.size, b.size) || a.look != b.look || a.shape.iter().zip(&b.shape).any(|((_, p), (_, q))| far(*p, *q))
        }
        _ => true,
    }
}

fn signal(face: Option<&Face>) -> Value {
    match face {
        None => json!({ "event": "signal", "what": "face", "seen": false }),
        Some(f) => {
            // 取两位小数。先转 f64：f32 的 0.64 转出来是 0.6399999856948853。
            let r = |v: f32| (v as f64 * 100.0).round() / 100.0;
            let shape: serde_json::Map<String, Value> = f.shape.iter().map(|(k, v)| (k.to_string(), json!(r(*v)))).collect();
            json!({ "event": "signal", "what": "face", "seen": true, "x": r(f.x), "y": r(f.y), "size": r(f.size), "look": f.look, "shape": shape })
        }
    }
}

/// 编出来的脸：12 秒一轮，前 8 秒在，后 4 秒走开。在的时候慢慢左右挪，眉头 4 秒皱一次。
fn fake(t: Duration) -> Option<Face> {
    let s = t.as_secs_f32() % 12.0;
    if s >= 8.0 {
        return None;
    }
    let wave = |period: f32| (std::f32::consts::TAU * s / period).sin();
    let brow = (wave(4.0) * 0.5 + 0.5) * 0.8;
    Some(Face {
        x: wave(8.0) * 0.4,
        y: 0.1,
        size: 0.3,
        look: s < 6.0,
        shape: vec![("browDownLeft", brow), ("browDownRight", brow), ("mouthSmileLeft", 0.1), ("mouthSmileRight", 0.1), ("eyeBlinkLeft", 0.0), ("eyeBlinkRight", 0.0)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_comes_and_goes() {
        assert!(fake(Duration::from_secs(1)).is_some(), "前 8 秒在");
        assert!(fake(Duration::from_secs(9)).is_none(), "后 4 秒走开");
        assert!(fake(Duration::from_secs(13)).is_some(), "下一轮又来");
    }

    #[test]
    fn says_only_on_change() {
        let face = fake(Duration::from_secs(1)).unwrap();
        assert!(changed(None, Some(&face)), "来了");
        assert!(!changed(Some(&face), Some(&face)), "没变不说");
        assert!(changed(Some(&face), None), "走了");
        let mut moved = face.clone();
        moved.shape[0].1 += 0.1;
        assert!(changed(Some(&face), Some(&moved)), "眉头变了");
        let v = signal(Some(&face));
        assert_eq!(v["what"], "face");
        assert!(v["shape"]["browDownLeft"].is_number());
        assert_eq!(signal(None)["seen"], false);
    }
}
