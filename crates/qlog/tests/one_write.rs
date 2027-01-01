//! 一条日志只写一次。数据报的 socket 一次写是一条，收到几条就是写了几次。
#![cfg(unix)]
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixDatagram;
use std::process::Command;

#[test]
fn a_line_is_one_write() {
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    // 测试程序在 target/<档>/deps/ 里，例子在 target/<档>/examples/ 里。
    let exe = std::env::current_exe().unwrap();
    let say = exe.ancestors().map(|d| d.join("examples/say")).find(|p| p.is_file()).expect("no example say");
    assert!(Command::new(say).arg("file").stderr(OwnedFd::from(theirs)).status().unwrap().success());
    let mut buf = [0u8; 256];
    let n = ours.recv(&mut buf).unwrap();
    assert_eq!(std::str::from_utf8(&buf[..n]).unwrap(), "[audio] ready: microphone file, speaker alsa\n");
}
