//! 身体给哪个 app（docs/adr/0051）：清单写了 `body = true` 的那个。一台设备只给一个，后起的起不来。
//!
//! app 用 `body_task`、`body_target` 发命令，用 `body_recv` 收「做到哪了」。线在 [`qcore::body::port`]。

use std::collections::VecDeque;
use std::sync::Mutex;

/// 收着没取的「做到哪了」最多留几条。
const INBOX: usize = 64;

static OWNER: Mutex<Option<String>> = Mutex::new(None);
static IN: Mutex<VecDeque<Vec<u8>>> = Mutex::new(VecDeque::new());

/// 这个 app 要身体。已经归别的 app 了就不给。
pub(crate) fn claim(app: &str) -> Result<(), String> {
    let mut o = OWNER.lock().unwrap();
    match o.as_deref() {
        Some(other) if other != app => Err(format!("the body already belongs to {other}: only one app on a device can have it")),
        _ => {
            *o = Some(app.to_string());
            IN.lock().unwrap().clear();
            Ok(())
        }
    }
}

/// app 停了，身体空出来。
pub(crate) fn release(app: &str) {
    let mut o = OWNER.lock().unwrap();
    if o.as_deref() == Some(app) {
        *o = None;
    }
}

/// 身体是不是归这个 app。
pub(crate) fn owns(app: &str) -> bool {
    OWNER.lock().unwrap().as_deref() == Some(app)
}

/// 身体报了「做到哪了」（JSON：`{"id":1,"progress":"done","note":""}`）。没有 app 拿着身体就丢掉。
pub fn arrived(json: Vec<u8>) {
    if OWNER.lock().unwrap().is_none() {
        return;
    }
    let mut q = IN.lock().unwrap();
    if q.len() == INBOX {
        q.pop_front();
    }
    q.push_back(json);
}

/// 取最早的一条。
pub(crate) fn take() -> Option<Vec<u8>> {
    IN.lock().unwrap().pop_front()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_owner() {
        assert!(claim("a").is_ok());
        assert!(claim("b").is_err());
        assert!(owns("a") && !owns("b"));
        arrived(b"{}".to_vec());
        assert_eq!(take(), Some(b"{}".to_vec()));
        release("b");
        assert!(owns("a"), "别人放不掉");
        release("a");
        assert!(claim("b").is_ok());
        release("b");
        arrived(b"{}".to_vec());
        assert_eq!(take(), None, "没人拿着就丢掉");
    }
}
