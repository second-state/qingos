//! 到 MCU 的 app 通道（docs/adr/0021）：清单写了 `mcu = true` 的那个 app 收发帧的内容。
//!
//! 一台设备只有一个 MCU，所以只能有一个 app 要它：后起的那个起不来。
//! 系统不看内容：帧里是什么，是 app 和 MCU 固件之间的事。线由运行时接上（[`connect`]）。

use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::mpsc::UnboundedSender;

/// 收着没取的帧最多留几个。app 卡住了，旧的先丢。
const INBOX: usize = 64;

static OUT: Mutex<Option<UnboundedSender<Vec<u8>>>> = Mutex::new(None);
static IN: Mutex<VecDeque<Vec<u8>>> = Mutex::new(VecDeque::new());
static OWNER: Mutex<Option<String>> = Mutex::new(None);

/// 运行时接上线：app 发的帧从 `out` 出去。
pub fn connect(out: UnboundedSender<Vec<u8>>) {
    *OUT.lock().unwrap() = Some(out);
}

/// MCU 发来一帧（app 的通道）。
pub fn arrived(payload: Vec<u8>) {
    let mut q = IN.lock().unwrap();
    if q.len() == INBOX {
        q.pop_front();
    }
    q.push_back(payload);
}

/// 这个 app 要 MCU。已经归别的 app 了就不给。
pub(crate) fn claim(app: &str) -> Result<(), String> {
    let mut o = OWNER.lock().unwrap();
    match o.as_deref() {
        Some(other) if other != app => Err(format!("the MCU already belongs to {other}: only one app on a device can have it")),
        _ => {
            *o = Some(app.to_string());
            IN.lock().unwrap().clear();
            Ok(())
        }
    }
}

/// app 停了，MCU 空出来。
pub(crate) fn release(app: &str) {
    let mut o = OWNER.lock().unwrap();
    if o.as_deref() == Some(app) {
        *o = None;
    }
}

/// 发一帧。线没接上返回 false。
pub(crate) fn send(payload: Vec<u8>) -> bool {
    OUT.lock().unwrap().as_ref().is_some_and(|tx| tx.send(payload).is_ok())
}

/// 取最早收到的一帧。
pub(crate) fn take() -> Option<Vec<u8>> {
    IN.lock().unwrap().pop_front()
}
