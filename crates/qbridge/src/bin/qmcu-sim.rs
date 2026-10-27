//! 模拟 MCU：在 stdio（或一个 socket）上说桥的协议，灯环画成一行字。
//!
//!   qmcu-sim                       stdio：stdin 当串口收，stdout 当串口发；按键从 stderr 这边没法输入，
//!                                       所以主要给自动化用
//!   qmcu-sim --socket PATH         连到 QEMU 的 -serial unix socket，当虚拟机里 /dev/ttyS1 那头的 MCU
//!   qmcu-sim --listen PATH         自己开一个 unix socket 等核心来连（开发机上 qing.toml 里
//!                                       [bridge] serial 指到这个路径）
//!   qmcu-sim ... --script "wait needsyou;press A;wait idle;quit"
//!                                       按脚本动作：wait <state> 等灯环到某个状态，press <A|B|C> 按键，
//!                                       mute <0|1> 拨开关，dist <cm> 报距离，halt 按住旋钮，turn <格> 转旋钮（音量），click 点旋钮，
//!                                       sleep <ms>，quit
//!
//! 它收到的灯环状态打印到 stderr：`[mcu] ring=needsyou`。

use anyhow::{Context, Result};
use qbridge::proto::{ring_from_name, FromMcu, ToMcu};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn main() -> Result<()> {
    let mut socket: Option<String> = None;
    let mut listen: Option<String> = None;
    let mut script: Option<String> = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--socket" => socket = it.next(),
            "--listen" => listen = it.next(),
            "--script" => script = it.next(),
            _ => {}
        }
    }

    let (reader, writer): (Box<dyn Read + Send>, Box<dyn Write + Send>) = match (&socket, &listen) {
        (Some(p), _) => {
            let s = std::os::unix::net::UnixStream::connect(p)
                .with_context(|| format!("连不上 {p}"))?;
            (Box::new(s.try_clone()?), Box::new(s))
        }
        (None, Some(p)) => {
            let _ = std::fs::remove_file(p);
            let l =
                std::os::unix::net::UnixListener::bind(p).with_context(|| format!("开不了 {p}"))?;
            eprintln!("[mcu] 在 {p} 等核心来连");
            let (s, _) = l.accept()?;
            eprintln!("[mcu] 核心连上了");
            (Box::new(s.try_clone()?), Box::new(s))
        }
        (None, None) => (Box::new(std::io::stdin()), Box::new(std::io::stdout())),
    };
    let writer = Arc::new(Mutex::new(writer));

    // 上电问候。核心那头可能还没开机，没人听见也没关系，它起来会问。
    const HELLO: &[u8] = b"HELLO v1 leds=8 buttons=3 knob=1\n";
    {
        let mut w = writer.lock().unwrap();
        w.write_all(HELLO)?;
        w.flush()?;
    }

    // 收线程：核心发来的命令。
    let ring = Arc::new(Mutex::new(String::from("?")));
    {
        let ring = ring.clone();
        let writer = writer.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                let line = line.trim().to_string();
                if let Some(state) = line.strip_prefix("RING ") {
                    if ring_from_name(state).is_some() {
                        *ring.lock().unwrap() = state.to_string();
                        eprintln!("[mcu] ring={state}");
                    }
                } else if line == "BLINK" {
                    eprintln!("[mcu] blink");
                } else if line == "HELLO" {
                    let mut w = writer.lock().unwrap();
                    let _ = w.write_all(HELLO);
                    let _ = w.flush();
                } else if line == "PING" {
                    let mut w = writer.lock().unwrap();
                    let _ = w.write_all(b"PONG\n");
                    let _ = w.flush();
                } else if !line.is_empty() {
                    eprintln!("[mcu] ? {line}");
                }
            }
            eprintln!("[mcu] 线断了");
            std::process::exit(0);
        });
    }

    let send = |s: &str| {
        let mut w = writer.lock().unwrap();
        let _ = w.write_all(s.as_bytes());
        let _ = w.flush();
    };

    match script {
        None => loop {
            std::thread::sleep(Duration::from_secs(3600));
        },
        Some(script) => {
            for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let (verb, arg) = step.split_once(' ').unwrap_or((step, ""));
                match verb {
                    "wait" => {
                        let deadline = Instant::now() + Duration::from_secs(600);
                        while ring.lock().unwrap().as_str() != arg {
                            if Instant::now() > deadline {
                                eprintln!("[mcu] 等不到 ring={arg}");
                                std::process::exit(1);
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        eprintln!("[mcu] 等到了 ring={arg}");
                    }
                    "press" => {
                        send(&format!("BTN {arg} DOWN\n"));
                        std::thread::sleep(Duration::from_millis(80));
                        send(&format!("BTN {arg} UP\n"));
                        eprintln!("[mcu] 按了 {arg}");
                    }
                    "mute" => send(&format!("MUTE {arg}\n")),
                    "dist" => send(&format!("DIST {arg}\n")),
                    "halt" => send("KNOB HOLD\n"),
                    "turn" => send(&format!("KNOB {arg}\n")),
                    "click" => send("KNOB CLICK\n"),
                    "sleep" => {
                        std::thread::sleep(Duration::from_millis(arg.parse().unwrap_or(500)))
                    }
                    "quit" => return Ok(()),
                    _ => eprintln!("[mcu] 不认识的动作：{step}"),
                }
            }
            // 脚本走完了，挂着别断线，免得核心那头报线断。
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
    }
}

#[allow(dead_code)]
fn _types_used(_: FromMcu, _: ToMcu) {}
