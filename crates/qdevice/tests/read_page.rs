//! `qing read-page`（ADR 0092 第 7 条）：抽正文的子命令。这里当普通的进程跑，不隔离；隔离的在 QEMU 里验（image/fetch-test.sh）。

use std::io::Write;
use std::process::{Command, Stdio};

fn run(input: &[u8]) -> (Option<i32>, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_qing")).arg("read-page").env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(input).unwrap();
    let o = c.wait_with_output().unwrap();
    (o.status.code(), String::from_utf8(o.stdout).unwrap())
}

#[test]
fn reads_a_page_from_stdin() {
    let (code, out) = run("{\"type\":\"text/html\",\"url\":\"https://a.com/x/\"}\n<title>题</title><p>看<a href=y>这里</a>".as_bytes());
    assert_eq!(code, Some(0));
    for want in [r#""title":"题""#, r#""text":"看这里""#, r#""url":"https://a.com/x/y""#] {
        assert!(out.contains(want), "{out}");
    }
    assert_ne!(run(b"no header").0, Some(0));
}
