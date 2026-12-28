//! 蓝牙进程（ADR 0081）：听低功耗蓝牙上 ATT 的固定信道，跑 GATT 服务和从网站装的消息。
//!
//! 运行时在「从网站装」那一页开着时起它（开电、广播是运行时用 mgmt 做的），页关了停它。
//! 它解析空口上任何人发来的字节，所以单独一个进程：普通用户，不碰状态盘，只和运行时说话。
//!
//! 标准输入，一行一条 JSON（运行时发）：
//! - `{"cmd": "code", "code": "123456"}`：现在的六位数。起来以后第一条就是它；错满三次后运行时换一个再发。
//! - `{"cmd": "step", "step": 2}`：装到了哪一步，转给网页（`web::Step` 的值）。
//! - `{"cmd": "done"}`：装好了。`{"cmd": "error", "code": 7, "msg": "..."}`：没装成（`web::Error` 的值）。
//!
//! 标准输出，一行一条 JSON（运行时收）：
//! - `{"event": "ready"}`：在听了。`{"event": "error", "what": "..."}`：出错。
//! - `{"event": "connected"}`、`{"event": "gone"}`：有一台连上来、断了。
//! - `{"event": "hello"}`：六位数对上了。`{"event": "locked"}`：六位数错满了。
//! - `{"event": "drop", "addr": "<12 位十六进制>", "type": 1}`：请运行时断开这条连接（错满了的、多出来的）。
//!   关掉 ATT 的 socket 不会断开连上来的，断开要 mgmt，蓝牙进程没有这个权能。地址是内核给的原样的字节。
//! - `{"event": "offer", "name": "...", "list": "<base64>", "sig": "<base64>", "pkg": "<base64>"}`：收齐了，list、sig 可以没有。
//!
//!   qbt [--name QingOS]
//!   qbt speed-…               # 量两台掌机之间的速度，见 src/speed.rs

fn main() {
    #[cfg(target_os = "linux")]
    linux::run();
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("qbt runs only on Linux");
        std::process::exit(2);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use qbt::att::Server;
    use qbt::web::{self, Out, Session};
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::sync::mpsc;
    use std::time::Duration;

    const AF_BLUETOOTH: i32 = 31;
    const BTPROTO_L2CAP: i32 = 0;
    const L2CAP_CID_ATT: u16 = 4;
    const BDADDR_LE_PUBLIC: u8 = 1;
    const BDADDR_LE_RANDOM: u8 = 2;

    #[repr(C)]
    struct SockaddrL2 {
        family: u16,
        psm: u16,
        bdaddr: [u8; 6],
        cid: u16,
        bdaddr_type: u8,
    }

    fn say(v: Value) {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    }

    /// 听 ATT 的固定信道。地址是公开的还是随机的（会变的私有地址）各听一个：内核按连接用的地址类型找。
    fn listen(kind: u8) -> std::io::Result<OwnedFd> {
        // SAFETY: socket、bind、listen；fd 交给 OwnedFd。
        unsafe {
            let fd = libc::socket(AF_BLUETOOTH, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, BTPROTO_L2CAP);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let a = SockaddrL2 { family: AF_BLUETOOTH as u16, psm: 0, bdaddr: [0; 6], cid: L2CAP_CID_ATT.to_le(), bdaddr_type: kind };
            if libc::bind(fd.as_raw_fd(), &a as *const _ as *const libc::sockaddr, std::mem::size_of::<SockaddrL2>() as u32) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::listen(fd.as_raw_fd(), 1) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(fd)
        }
    }

    /// 收一条连接：fd 和对方的地址、地址类型。
    fn accept(l: RawFd) -> Option<(OwnedFd, [u8; 6], u8)> {
        let mut a = SockaddrL2 { family: 0, psm: 0, bdaddr: [0; 6], cid: 0, bdaddr_type: 0 };
        let mut len = std::mem::size_of::<SockaddrL2>() as libc::socklen_t;
        // SAFETY: accept4 写进自己的 sockaddr，新 fd 交给 OwnedFd。
        let fd = unsafe { libc::accept4(l, &mut a as *mut _ as *mut libc::sockaddr, &mut len, libc::SOCK_CLOEXEC) };
        // SAFETY: fd 是 accept4 刚给的。
        (fd >= 0).then(|| (unsafe { OwnedFd::from_raw_fd(fd) }, a.bdaddr, a.bdaddr_type))
    }

    /// 请运行时断开这条连接。
    fn drop_link(addr: [u8; 6], kind: u8) {
        let hex: String = addr.iter().map(|b| format!("{b:02x}")).collect();
        say(json!({ "event": "drop", "addr": hex, "type": kind }));
    }

    fn send(fd: RawFd, pdu: &[u8]) {
        // SAFETY: 写一块自己的缓冲。SEQPACKET：一次写是一个 ATT 的包。
        unsafe { libc::send(fd, pdu.as_ptr() as *const _, pdu.len(), libc::MSG_NOSIGNAL) };
    }

    /// 运行时发来的一条命令。
    enum Cmd {
        Code(String),
        Step(u8),
        Done,
        Error(u8, String),
    }

    fn parse(line: &str) -> Option<Cmd> {
        let v: Value = serde_json::from_str(line).ok()?;
        Some(match v["cmd"].as_str()? {
            "code" => Cmd::Code(v["code"].as_str()?.to_string()),
            "step" => Cmd::Step(v["step"].as_u64()? as u8),
            "done" => Cmd::Done,
            "error" => Cmd::Error(v["code"].as_u64().unwrap_or(8) as u8, v["msg"].as_str().unwrap_or("").to_string()),
            _ => return None,
        })
    }

    /// 一条连接：它的 GATT 服务和会话。
    struct Conn {
        fd: OwnedFd,
        peer: ([u8; 6], u8),
        att: Server,
        web: Session,
    }

    impl Conn {
        fn notify(&self, data: &[u8]) {
            if let Some(p) = self.att.notification(data) {
                send(self.fd.as_raw_fd(), &p);
            }
        }
    }

    pub fn run() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        // 量速度（ADR 0092）：不是蓝牙进程平时做的事。
        if args.first().is_some_and(|a| a.starts_with("speed-")) {
            std::process::exit(qbt::speed::command(&args));
        }
        let name = args.iter().position(|a| a == "--name").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "QingOS".into());
        let (tx, rx) = mpsc::channel::<Option<Cmd>>();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if let Some(c) = parse(&line) {
                    if tx.send(Some(c)).is_err() {
                        return;
                    }
                }
            }
            // 运行时没了（或者关了我们的输入）：退出。
            let _ = tx.send(None);
        });
        let listeners: Vec<OwnedFd> = [BDADDR_LE_PUBLIC, BDADDR_LE_RANDOM]
            .into_iter()
            .filter_map(|k| match listen(k) {
                Ok(fd) => Some(fd),
                Err(e) => {
                    say(json!({ "event": "error", "what": format!("听不了 ATT（地址类型 {k}）：{e}") }));
                    None
                }
            })
            .collect();
        if listeners.is_empty() {
            std::process::exit(1);
        }
        say(json!({ "event": "ready" }));
        let mut code = String::new();
        let mut conn: Option<Conn> = None;
        let mut buf = vec![0u8; 2048];
        loop {
            // 运行时的命令。
            loop {
                match rx.try_recv() {
                    Ok(Some(Cmd::Code(c))) => {
                        code = c;
                        if let Some(c) = conn.as_mut() {
                            c.web.set_code(&code);
                        }
                    }
                    Ok(Some(Cmd::Step(n))) => {
                        if let Some(c) = &conn {
                            c.notify(&[b's', n]);
                        }
                    }
                    Ok(Some(Cmd::Done)) => {
                        if let Some(c) = conn.as_mut() {
                            c.notify(b"d");
                            c.web.finished();
                        }
                    }
                    Ok(Some(Cmd::Error(n, msg))) => {
                        if let Some(c) = conn.as_mut() {
                            let e = web::Error::from_u8(n).unwrap_or(web::Error::Install);
                            c.notify(&web::notify_error(e, &msg, c.att.max_notify()));
                            c.web.finished();
                        }
                    }
                    Ok(None) | Err(mpsc::TryRecvError::Disconnected) => std::process::exit(0),
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let mut fds: Vec<libc::pollfd> = listeners.iter().map(|l| libc::pollfd { fd: l.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
            if let Some(c) = &conn {
                fds.push(libc::pollfd { fd: c.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            }
            // SAFETY: 一组 pollfd。等 100 毫秒：运行时的命令在 mpsc 里，要回来看。
            let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, Duration::from_millis(100).as_millis() as i32) };
            if r <= 0 {
                continue;
            }
            for (i, l) in listeners.iter().enumerate() {
                if fds[i].revents & libc::POLLIN == 0 {
                    continue;
                }
                let Some((fd, addr, kind)) = accept(l.as_raw_fd()) else { continue };
                if conn.is_some() {
                    // 一次只和一台说话：后来的断开。
                    drop(fd);
                    drop_link(addr, kind);
                    continue;
                }
                say(json!({ "event": "connected" }));
                conn = Some(Conn { fd, peer: (addr, kind), att: Server::new(&name), web: Session::new(&code) });
            }
            let Some(c) = conn.as_mut() else { continue };
            let Some(p) = fds.last().filter(|p| p.fd == c.fd.as_raw_fd()) else { continue };
            if p.revents == 0 {
                continue;
            }
            // SAFETY: 读进自己的缓冲。
            let n = unsafe { libc::recv(c.fd.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len(), libc::MSG_DONTWAIT) };
            if n <= 0 {
                if n == 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock {
                    say(json!({ "event": "gone" }));
                    conn = None;
                }
                continue;
            }
            let got = c.att.handle(&buf[..n as usize]);
            if let Some(r) = got.reply {
                send(c.fd.as_raw_fd(), &r);
            }
            let Some(frame) = got.write else { continue };
            let was_open = c.web.opened();
            let outs = c.web.feed(&frame, c.att.max_notify());
            if !was_open && c.web.opened() {
                say(json!({ "event": "hello" }));
            }
            let mut drop_it = false;
            for o in outs {
                match o {
                    Out::Notify(n) => c.notify(&n),
                    Out::Offer(o) => say(json!({
                        "event": "offer",
                        "name": o.name,
                        "list": o.list.as_deref().map(qbt::b64::encode),
                        "sig": o.sig.as_deref().map(qbt::b64::encode),
                        "pkg": qbt::b64::encode(&o.pkg),
                    })),
                    Out::Locked => {
                        say(json!({ "event": "locked" }));
                        drop_it = true;
                    }
                }
            }
            if drop_it {
                // 不再和它说话，请运行时断开。
                let (addr, kind) = c.peer;
                drop_link(addr, kind);
                say(json!({ "event": "gone" }));
                conn = None;
            }
        }
    }
}
