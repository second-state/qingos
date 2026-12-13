//! 等连的测试 app（docs/adr/0035）：整屏页上每个连着的连接画一个方块。
//! 收到一行回同一行；收到 `bye` 关掉那条连接；收到 `random` 回 16 个随机字节的十六进制。
//! 收到 `call 一句话` 就叫人（清单写了 background 才叫得成，ADR 0042），回 `called` 或 `not called`。
//! 起来时把 mDNS 的实例名设成 `echo-test`，TXT 带 `v=1`。
//! 在不在前台（ADR 0080）：收到 `front` 回 1 或 0；收到 `fronts` 回起来时问到的和后来收到的事件，像 `s0 1 0`。

use qapp::full::{self, Frame, H};
use qapp::{host, Conn, Event};
use std::collections::BTreeSet;
use std::sync::Mutex;

pub const BG: u8 = 0;
pub const DOT: u8 = 1;

/// 连着的连接。
static CONNS: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

/// 起来时问到的在不在前台（`s1`、`s0`），后面跟着收到的 front 事件。
static FRONTS: Mutex<String> = Mutex::new(String::new());

/// 一行进来，回什么。`None` 是关掉这条。
pub fn answer(line: &str) -> Option<String> {
    match line {
        "bye" => None,
        "random" => Some(host::random(16).iter().map(|b| format!("{b:02x}")).collect()),
        "front" => Some((full::front() as u8).to_string()),
        "fronts" => Some(FRONTS.lock().unwrap().clone()),
        _ if line.starts_with("call ") => Some(if host::call_person(&line[5..], "") { "called" } else { "not called" }.to_string()),
        _ => Some(line.to_string()),
    }
}

pub fn on(ev: Event) {
    let (id, what) = match ev {
        Event::Conn { id, what } => (id, what),
        Event::Front { on } => {
            FRONTS.lock().unwrap().push_str(if on { " 1" } else { " 0" });
            return;
        }
        _ => return,
    };
    match what {
        Conn::Open { .. } => {
            CONNS.lock().unwrap().insert(id);
        }
        Conn::Line(t) => match answer(&t) {
            Some(back) => {
                host::conn_send(id, &back);
            }
            None => host::conn_close(id),
        },
        Conn::Close => {
            CONNS.lock().unwrap().remove(&id);
        }
    }
}

fn draw() {
    let mut f = Frame::default();
    f.palette[BG as usize] = [0x10, 0x30, 0x18];
    f.palette[DOT as usize] = [0xff, 0xff, 0xff];
    f.clear(BG);
    for (i, _) in CONNS.lock().unwrap().iter().enumerate() {
        f.rect(16 + i as i32 * 24, H as i32 / 2 - 8, 16, 16, DOT);
    }
    f.show();
}

qapp::main!(|app| {
    host::mdns_set("echo-test", &[("v", "1")]);
    *FRONTS.lock().unwrap() = format!("s{}", full::front() as u8);
    app.on(on);
    app.every(draw);
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echoes_closes_on_bye_and_counts() {
        host::test::reset();
        on(Event::Conn { id: 1, what: Conn::Open { peer: "192.168.1.20:5000".into() } });
        on(Event::Conn { id: 1, what: Conn::Line("hello".into()) });
        on(Event::Conn { id: 1, what: Conn::Line("bye".into()) });
        assert_eq!(host::test::conn_sent(), vec![(1, "hello".to_string())]);
        assert_eq!(host::test::conn_closed(), vec![1]);
        assert_eq!(answer("random").unwrap().len(), 32);
        assert_eq!(answer("call Claude needs you").as_deref(), Some("called"));
        assert_eq!(host::test::called(), vec![("Claude needs you".to_string(), String::new())]);
        on(Event::Conn { id: 1, what: Conn::Close });
        assert!(CONNS.lock().unwrap().is_empty());
        *FRONTS.lock().unwrap() = "s0".into();
        on(Event::Front { on: true });
        on(Event::Front { on: false });
        assert_eq!(answer("fronts").as_deref(), Some("s0 1 0"));
        assert_eq!(answer("front").as_deref(), Some("1"), "开发机上一直在前台");
    }
}
