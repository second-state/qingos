//! 给 tests/one_write.rs 用：往标准错误打一条分好几段的日志。
#[macro_use]
extern crate qlog;

fn main() {
    let (mic, speaker) = (std::env::args().nth(1).unwrap_or_default(), "alsa");
    eprintln!("[audio] ready: microphone {}, speaker {speaker}", mic);
}
