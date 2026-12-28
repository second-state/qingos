//! 局域网里同名 app 之间的通道（docs/adr/0029）：清单写了 `lan = true` 的 app 发一段字节，
//! 同一个网段里别的设备上同名的 app 收得到。系统不看内容，不配对，不验来源。
//!
//! 走 UDP 组播（[`GROUP`]，端口默认 [`PORT`]）。开发机上 `QING_LAN_PORT` 换端口，`QING_LAN_IF=127.0.0.1` 只走本机：
//! 仿真里几只鸭子不和真鸭子串，也不看开发机的 Wi‑Fi。包里带发的进程的编号和 app 的名字：
//! 自己发的扔掉，别的 app 的不交。第一个要它的 app 装上时才开 socket；网卡没起来就隔几秒再试。

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::{Mutex, Once};
use std::time::Duration;

/// 组播的组：只在本机构内用的那一段（239.255/16）。
pub const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 81, 81);
pub const PORT: u16 = 7681;
/// 一段内容最长几个字节：一个包装得下，不分片。
pub const MAX: usize = 1200;
/// 收着没取的最多留几段。app 卡住了，旧的先丢。
const INBOX: usize = 32;
const MAGIC: &[u8; 3] = b"QL1";

static SOCK: Mutex<Option<UdpSocket>> = Mutex::new(None);
static INBOXES: Mutex<Option<HashMap<String, VecDeque<Vec<u8>>>>> = Mutex::new(None);
static START: Once = Once::new();

/// 这个进程的编号：认出自己发的。
fn me() -> u64 {
    static ME: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *ME.get_or_init(|| {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        t ^ (std::process::id() as u64).rotate_left(32)
    })
}

fn port() -> u16 {
    std::env::var("QING_LAN_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT)
}

/// 走哪块网卡（它的地址）。不设按路由选。
fn iface() -> Ipv4Addr {
    std::env::var("QING_LAN_IF").ok().and_then(|p| p.parse().ok()).unwrap_or(Ipv4Addr::UNSPECIFIED)
}

/// 包：QL1 | 发的进程 u64 | app 名字的长度 u8 | 名字 | 内容。
fn pack(from: u64, app: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(12 + app.len() + payload.len());
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&from.to_le_bytes());
    b.push(app.len() as u8);
    b.extend_from_slice(app.as_bytes());
    b.extend_from_slice(payload);
    b
}

/// 拆包：不是我们的、是自己发的，回 None。
fn unpack(me: u64, b: &[u8]) -> Option<(&str, &[u8])> {
    let rest = b.strip_prefix(MAGIC)?;
    let from = u64::from_le_bytes(rest.get(..8)?.try_into().ok()?);
    if from == me {
        return None;
    }
    let n = *rest.get(8)? as usize;
    let app = std::str::from_utf8(rest.get(9..9 + n)?).ok()?;
    Some((app, &rest[9 + n..]))
}

/// 收到一个包：交给同名的 app。
fn arrived(b: &[u8]) {
    let Some((app, payload)) = unpack(me(), b) else { return };
    let mut boxes = INBOXES.lock().unwrap();
    let Some(q) = boxes.as_mut().and_then(|m| m.get_mut(app)) else { return };
    if q.len() == INBOX {
        q.pop_front();
    }
    q.push_back(payload.to_vec());
}

/// 开 socket 和收的线程。绑不上（网卡没起来）隔 5 秒再试，只说一次。
fn start() {
    START.call_once(|| {
        let _ = std::thread::Builder::new().name("qing-lan".into()).spawn(|| {
            let mut said = false;
            let sock = loop {
                match qnet::lan::bind(GROUP, port(), iface()) {
                    Ok(s) => break s,
                    Err(e) => {
                        if !std::mem::replace(&mut said, true) {
                            eprintln!("[lan] cannot open multicast ({e}), trying again later");
                        }
                        std::thread::sleep(Duration::from_secs(5));
                    }
                }
            };
            if let Ok(s) = sock.try_clone() {
                *SOCK.lock().unwrap() = Some(s);
            }
            let mut buf = [0u8; 2048];
            while let Ok((n, _)) = sock.recv_from(&mut buf) {
                arrived(&buf[..n]);
            }
        });
    });
}

/// 这个 app 要局域网的通道。
pub(crate) fn claim(app: &str) {
    INBOXES.lock().unwrap().get_or_insert_with(HashMap::new).insert(app.to_string(), VecDeque::new());
    start();
}

/// app 停了。
pub(crate) fn release(app: &str) {
    if let Some(m) = INBOXES.lock().unwrap().as_mut() {
        m.remove(app);
    }
}

/// 发一段。太长、socket 还没开回 false。
pub(crate) fn send(app: &str, payload: &[u8]) -> bool {
    if payload.len() > MAX || app.len() > 255 {
        return false;
    }
    let guard = SOCK.lock().unwrap();
    let Some(sock) = guard.as_ref() else { return false };
    match sock.send_to(&pack(me(), app, payload), SocketAddrV4::new(GROUP, port())) {
        Ok(_) => {
            eprintln!("[lan] {app} sent {} bytes", payload.len());
            true
        }
        Err(e) => {
            eprintln!("[lan] {app} could not send {} bytes: {e}", payload.len());
            false
        }
    }
}

/// 取这个 app 最早收到的一段。
pub(crate) fn take(app: &str) -> Option<Vec<u8>> {
    INBOXES.lock().unwrap().as_mut()?.get_mut(app)?.pop_front()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_go_to_the_same_app_only_and_not_back_to_the_sender() {
        let b = pack(7, "duck", b"hi");
        assert_eq!(unpack(8, &b), Some(("duck", &b"hi"[..])), "别的进程收得到");
        assert_eq!(unpack(7, &b), None, "自己发的扔掉");
        assert_eq!(unpack(8, b"QL1"), None, "截断的不认");
        assert_eq!(unpack(8, b"xxxxxxxxxxxxxxxx"), None, "不是我们的不认");
        claim("lantest");
        arrived(&pack(me() ^ 1, "lantest", b"a"));
        arrived(&pack(me() ^ 1, "other", b"b"));
        arrived(&pack(me(), "lantest", b"c"));
        assert_eq!(take("lantest"), Some(b"a".to_vec()));
        assert_eq!(take("lantest"), None, "别的 app 的、自己发的都不交");
        release("lantest");
        arrived(&pack(me() ^ 1, "lantest", b"d"));
        assert_eq!(take("lantest"), None, "停了就不收");
    }
}
