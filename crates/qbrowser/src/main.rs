//! 浏览器进程（ADR 0079）。运行时起它，在标准输入、标准输出上和它说话（消息见库的说明）。
//!
//!   qbrowser --font <字体文件或目录> [--font …] [--en]
//!   qbrowser --read <User-Agent> [--en]                 读网页：交一次内容就停下

use std::io::{BufRead, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use qbrowser::{decode, encode, Browser, In, Out};
use serde_json::Value;

/// 跑页的线程的栈。
const STACK: usize = 16 << 20;

fn main() {
    let mut fonts = Vec::new();
    let mut en = false;
    let mut read = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--font" => fonts.extend(args.next()),
            "--en" => en = true,
            "--read" => read = args.next(),
            _ => {
                eprintln!("usage: qbrowser --font <font file or directory> [--font …] [--en] | --read <User-Agent> [--en]");
                std::process::exit(2);
            }
        }
    }
    let (tx, rx) = mpsc::channel::<In>();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut line = String::new();
        loop {
            line.clear();
            match input.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let Ok(head) = serde_json::from_str::<Value>(&line) else { continue };
            let mut body = vec![0u8; head["len"].as_u64().unwrap_or(0) as usize];
            if input.read_exact(&mut body).is_err() {
                return;
            }
            if let Some(m) = decode(&head, body) {
                if tx.send(m).is_err() {
                    return;
                }
            }
        }
    });

    // 页在自己的线程里跑：栈给足 16 MB，留 1 MB 不让引擎用。
    let page = std::thread::Builder::new().stack_size(STACK).spawn(move || {
        let mut browser = match read.as_ref().map_or_else(|| Browser::new(&fonts, en), |agent| Browser::reader(agent, en)) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("cannot get random numbers from the system: {e}");
                std::process::exit(1);
            }
        };
        browser.stack(STACK - (1 << 20));
        let mut out = std::io::stdout().lock();
        let mut say = |head: Value, body: &[u8]| -> std::io::Result<()> {
            writeln!(out, "{head}")?;
            out.write_all(body)?;
            out.flush()
        };
        if say(serde_json::json!({ "ev": "ready" }), &[]).is_err() {
            return;
        }
        let mut wait: Option<f64> = None;
        loop {
            // 没有定时器就一直等运行时的下一条。运行时关了管道就退出。
            let first = match wait {
                Some(ms) => match rx.recv_timeout(Duration::from_secs_f64(ms / 1000.0)) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                },
            };
            for m in first.into_iter().chain(rx.try_iter()) {
                browser.handle(m);
            }
            let (outs, next) = browser.step();
            wait = next;
            for m in outs {
                let last = matches!(m, Out::Shown { .. });
                let (head, body) = encode(m);
                if say(head, &body).is_err() {
                    return;
                }
                if last {
                    // 页不再动。等运行时关掉：它先看这个进程用了多少内存。
                    while rx.recv().is_ok() {}
                    return;
                }
            }
            if browser.full() {
                eprintln!("this page uses too much memory, stopped");
                std::process::exit(3);
            }
        }
    });
    let _ = page.expect("cannot start the thread").join();
}
