//! QEMU 里验蓝牙用（image/bt-test.sh）。QEMU 没有蓝牙，这个程序两头都假：
//!
//! - 控制器：开 /dev/vhci，内核当它是一块低功耗蓝牙的芯片（只有低功耗，没有经典蓝牙）。
//!   内核发来的命令都回「成了」；运行时开广播以后，它报一条「有人连上来了」。
//! - 网页：连上来以后照 docs/BLUETOOTH.md 当网页说话：找服务、订通知、输六位数、传列表和包、叫装。
//!
//! 六位数、列表、包都从宿主机的 HTTP 拿（验收脚本从运行时的日志里读出六位数放上去）。
//! 结果一行一行印出来，`[bt-fake] ok ...` 或 `[bt-fake] FAIL ...`，验收脚本照着看。
//!
//!   bt-fake <宿主机:端口>          # 测试钩子 qing.exec 起它，在联网之前

fn main() {
    #[cfg(target_os = "linux")]
    linux::run();
    #[cfg(not(target_os = "linux"))]
    eprintln!("bt-fake runs only on Linux");
}

#[cfg(target_os = "linux")]
mod linux {
    use qbt::web::page;
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// 连接的编号。
    const HANDLE: u16 = 0x0040;
    /// 假网页那头的地址：随机的静态地址（最高两位是 1），小端。
    const PEER: [u8; 6] = [0x55, 0x44, 0x33, 0x22, 0x11, 0xc0];
    /// 假网页要的 ATT MTU：L2CAP 的包正好不用拆（247 + 4 = 251，控制器的缓冲是 251）。
    const MTU: u16 = 247;

    fn say(s: &str) {
        println!("[bt-fake] {s}");
        let _ = std::io::stdout().flush();
    }

    /// 控制器给内核的事件。
    enum Ev {
        Up,
        Pdu(Vec<u8>),
        Down,
    }

    struct Hci {
        w: Mutex<std::fs::File>,
    }

    impl Hci {
        fn send(&self, pkt: &[u8]) {
            let _ = self.w.lock().unwrap().write_all(pkt);
        }
        fn event(&self, code: u8, params: &[u8]) {
            let mut p = vec![0x04, code, params.len() as u8];
            p.extend_from_slice(params);
            self.send(&p);
        }
        /// ATT 的一个包，走 L2CAP 的固定信道 4。
        fn att(&self, pdu: &[u8]) {
            let l2 = pdu.len() + 4;
            let mut p = vec![0x02, HANDLE as u8, (HANDLE >> 8) as u8 | 0x20, l2 as u8, (l2 >> 8) as u8, pdu.len() as u8, (pdu.len() >> 8) as u8, 4, 0];
            p.extend_from_slice(pdu);
            self.send(&p);
        }
    }

    /// 回「成了」时状态后面跟几个字节。None 是要回「收到了，在做」的命令。
    fn reply(op: u16, params: &[u8]) -> Option<Vec<u8>> {
        Some(match op {
            0x0401 | 0x0405 | 0x0406 | 0x0419 | 0x041b | 0x041d | 0x200d | 0x2013 | 0x2016 | 0x2032 | 0x2043 => return None,
            // 版本：HCI 4.2，厂商 0x05f1。
            0x1001 => vec![0x08, 0, 0, 0x08, 0xf1, 0x05, 0, 0],
            0x1002 => vec![0; 64],
            // 特性：第 4 字节 0x40 是有低功耗，0x20 是没有经典蓝牙。
            0x1003 => vec![0, 0, 0, 0, 0x60, 0, 0, 0],
            0x1004 => [&[params.first().copied().unwrap_or(0), 0][..], &[0; 8]].concat(),
            0x1005 => vec![0xfb, 0, 0, 8, 0, 0, 0],
            0x1009 => vec![0x01, 0x00, 0x00, 0xa1, 0xb2, 0xc3],
            0x2002 => vec![0xfb, 0, 8],
            0x2003 | 0x201c => vec![0; 8],
            0x2007 | 0x0c58 | 0x0c46 => vec![0],
            0x200f | 0x202a | 0x0c38 => vec![8],
            0x202f => vec![0xfb, 0, 0x48, 0x08, 0xfb, 0, 0x48, 0x08],
            0x2023 => vec![0xfb, 0, 0x48, 0x08],
            0x0c14 => vec![0; 248],
            0x0c0d | 0x0c1b => vec![0; 4],
            0x0c12 | 0x0c25 => vec![0; 2],
            0x0c23 => vec![0; 3],
            0x0c01 | 0x0c03 | 0x0c05 | 0x0c13 | 0x0c16 | 0x0c18 | 0x0c1a | 0x0c20 | 0x0c24 | 0x0c31 | 0x0c33 | 0x0c45 | 0x0c52 | 0x0c56 | 0x0c63 | 0x0c6d | 0x2001 | 0x2005
            | 0x2006 | 0x2008 | 0x2009 | 0x200a | 0x200b | 0x200c | 0x2010 | 0x2011 | 0x2012 | 0x2024 | 0x2027 | 0x2028 | 0x2029 | 0x202d | 0x202e | 0x2031 | 0x2074 => vec![],
            _ => {
                say(&format!("不认的命令 0x{op:04x}：回 32 个 0"));
                vec![0; 32]
            }
        })
    }

    /// 控制器：读内核发来的命令和数据，回事件。`want` 是网页想连：广播开着就报一条连上了。
    fn controller(hci: Arc<Hci>, mut rd: std::fs::File, tx: Sender<Ev>, want: Arc<AtomicBool>) {
        let (mut adv, mut up) = (false, false);
        let mut acl: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; 4096];
        loop {
            let mut p = libc::pollfd { fd: rd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: 一个 pollfd。
            let r = unsafe { libc::poll(&mut p, 1, 100) };
            if r > 0 {
                let Ok(n) = rd.read(&mut buf) else { return };
                let pkt = &buf[..n];
                match pkt.first() {
                    Some(0xff) if n >= 4 => say(&format!("控制器起来了：hci{}", u16::from_le_bytes([pkt[2], pkt[3]]))),
                    Some(0x01) if n >= 4 => {
                        let op = u16::from_le_bytes([pkt[1], pkt[2]]);
                        let params = &pkt[4..];
                        match reply(op, params) {
                            Some(ret) => {
                                let mut e = vec![1, op as u8, (op >> 8) as u8, 0];
                                e.extend_from_slice(&ret);
                                hci.event(0x0e, &e);
                            }
                            None => hci.event(0x0f, &[0, 1, op as u8, (op >> 8) as u8]),
                        }
                        if op == 0x200a {
                            adv = params.first() == Some(&1);
                            say(if adv { "内核开了广播" } else { "内核关了广播" });
                        }
                        if op == 0x0406 {
                            say(&format!("内核断开了连接，原因 0x{:02x}", params.get(2).copied().unwrap_or(0)));
                        }
                        if op == 0x0406 && up {
                            // 内核断开：回「断开了」。
                            hci.event(0x05, &[0, HANDLE as u8, (HANDLE >> 8) as u8, 0x16]);
                            up = false;
                            let _ = tx.send(Ev::Down);
                        }
                    }
                    Some(0x02) if n >= 5 => {
                        let hf = u16::from_le_bytes([pkt[1], pkt[2]]);
                        let data = &pkt[5..];
                        // 每收一个包回一条「发完了」：不回内核就不再发。
                        hci.event(0x13, &[1, HANDLE as u8, (HANDLE >> 8) as u8, 1, 0]);
                        if (hf >> 12) & 3 == 1 {
                            acl.extend_from_slice(data);
                        } else {
                            acl = data.to_vec();
                        }
                        if acl.len() >= 4 {
                            let len = u16::from_le_bytes([acl[0], acl[1]]) as usize;
                            let cid = u16::from_le_bytes([acl[2], acl[3]]);
                            if acl.len() >= 4 + len {
                                if cid == 4 {
                                    let _ = tx.send(Ev::Pdu(acl[4..4 + len].to_vec()));
                                } else {
                                    say(&format!("信道 {cid} 上来了 {len} 字节，不理"));
                                }
                                acl.clear();
                            }
                        }
                    }
                    _ => {}
                }
            }
            if adv && !up && want.swap(false, Ordering::SeqCst) {
                // 有人连上来了：编号、我们是从属（掌机那头是被连的）、网页的随机地址、间隔 30 毫秒、超时 5 秒。
                let mut e = vec![0x01, 0, HANDLE as u8, (HANDLE >> 8) as u8, 0x01, 0x01];
                e.extend_from_slice(&PEER);
                e.extend_from_slice(&[0x18, 0, 0, 0, 0xf4, 0x01, 0]);
                hci.event(0x3e, &e);
                adv = false;
                up = true;
                let _ = tx.send(Ev::Up);
            }
        }
    }

    /// 从宿主机拿一个文件。拿不到给 None。
    fn get(host: &str, path: &str) -> Option<Vec<u8>> {
        let mut s = std::net::TcpStream::connect(host).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        write!(s, "GET /{path} HTTP/1.0\r\nHost: {host}\r\n\r\n").ok()?;
        let mut all = Vec::new();
        s.read_to_end(&mut all).ok()?;
        let at = all.windows(4).position(|w| w == b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&all[..at]);
        head.lines().next()?.contains(" 200 ").then(|| all[at + 4..].to_vec())
    }

    /// 等宿主机放上六位数（和 `old` 不一样的）。
    fn code(host: &str, old: Option<&str>) -> Result<String, String> {
        let end = Instant::now() + Duration::from_secs(300);
        while Instant::now() < end {
            if let Some(b) = get(host, "site/code") {
                let c = String::from_utf8_lossy(&b).trim().to_string();
                if c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit()) && Some(c.as_str()) != old {
                    return Ok(c);
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Err("宿主机没给六位数".into())
    }

    /// 错的六位数：第一位加一。
    fn wrong(code: &str) -> String {
        let mut b = code.as_bytes().to_vec();
        b[0] = b'0' + (b[0] - b'0' + 1) % 10;
        String::from_utf8(b).unwrap()
    }

    /// 假网页。
    struct Page {
        hci: Arc<Hci>,
        rx: Receiver<Ev>,
        want: Arc<AtomicBool>,
        notes: VecDeque<Vec<u8>>,
        h_in: u16,
        h_out: u16,
        mtu: usize,
        host: String,
    }

    type R<T> = Result<T, String>;

    impl Page {
        fn next(&mut self, wait: Duration) -> R<Vec<u8>> {
            match self.rx.recv_timeout(wait) {
                Ok(Ev::Pdu(p)) => Ok(p),
                Ok(Ev::Up) => Err("又连上了一次？".into()),
                Ok(Ev::Down) => Err("断开了".into()),
                Err(RecvTimeoutError::Timeout) => Err("等不到".into()),
                Err(RecvTimeoutError::Disconnected) => Err("控制器停了".into()),
            }
        }

        fn connect(&mut self) -> R<()> {
            self.notes.clear();
            self.want.store(true, Ordering::SeqCst);
            match self.rx.recv_timeout(Duration::from_secs(300)) {
                Ok(Ev::Up) => Ok(()),
                _ => Err("没连上：广播没开？".into()),
            }
        }

        /// 等断开。
        fn down(&mut self, wait: Duration) -> R<()> {
            let end = Instant::now() + wait;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                match self.rx.recv_timeout(left) {
                    Ok(Ev::Down) => return Ok(()),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            Err("没断开".into())
        }

        /// 发一个请求，等它的回应。中间来的通知留着。
        fn ask(&mut self, pdu: &[u8]) -> R<Vec<u8>> {
            self.hci.att(pdu);
            loop {
                let p = self.next(Duration::from_secs(20))?;
                if p.first() == Some(&0x1b) {
                    self.keep(p);
                } else {
                    return Ok(p);
                }
            }
        }

        fn keep(&mut self, p: Vec<u8>) {
            if p.len() >= 3 && u16::from_le_bytes([p[1], p[2]]) == self.h_out {
                self.notes.push_back(p[3..].to_vec());
            }
        }

        /// 下一条通知。
        fn note(&mut self, wait: Duration) -> R<Vec<u8>> {
            if let Some(n) = self.notes.pop_front() {
                return Ok(n);
            }
            let end = Instant::now() + wait;
            loop {
                let left = end.checked_duration_since(Instant::now()).ok_or("等不到通知")?;
                let p = self.next(left)?;
                if p.first() == Some(&0x1b) {
                    self.keep(p);
                    if let Some(n) = self.notes.pop_front() {
                        return Ok(n);
                    }
                }
            }
        }

        /// 找服务、两个特征、订通知：Web Bluetooth 连上以后做的也是这几样。
        fn discover(&mut self) -> R<()> {
            let r = self.ask(&[0x02, MTU as u8, (MTU >> 8) as u8])?;
            if r.first() != Some(&0x03) {
                return Err(format!("MTU 的回应不对：{r:02x?}"));
            }
            self.mtu = u16::from_le_bytes([r[1], r[2]]).min(MTU) as usize;
            let want = qbt::uuid128(qbt::SERVICE);
            let (mut start, mut range) = (1u16, None);
            while range.is_none() {
                let r = self.ask(&[0x10, start as u8, (start >> 8) as u8, 0xff, 0xff, 0x00, 0x28])?;
                if r.first() != Some(&0x11) {
                    return Err("没找到从网站装的服务".into());
                }
                let len = r[1] as usize;
                for e in r[2..].chunks(len) {
                    let (s, end) = (u16::from_le_bytes([e[0], e[1]]), u16::from_le_bytes([e[2], e[3]]));
                    if e[4..] == want {
                        range = Some((s, end));
                    }
                    start = end.saturating_add(1);
                }
            }
            let (s, end) = range.unwrap();
            let mut at = s;
            while at <= end {
                let r = self.ask(&[0x08, at as u8, (at >> 8) as u8, end as u8, (end >> 8) as u8, 0x03, 0x28])?;
                if r.first() != Some(&0x09) {
                    break;
                }
                let len = r[1] as usize;
                for e in r[2..].chunks(len) {
                    let value = u16::from_le_bytes([e[3], e[4]]);
                    if e[5..] == qbt::uuid128(qbt::IN) {
                        self.h_in = value;
                    }
                    if e[5..] == qbt::uuid128(qbt::OUT) {
                        self.h_out = value;
                    }
                    at = value + 1;
                }
            }
            if self.h_in == 0 || self.h_out == 0 {
                return Err("两个特征没找全".into());
            }
            let f = self.h_out + 1;
            let r = self.ask(&[0x04, f as u8, (f >> 8) as u8, end as u8, (end >> 8) as u8])?;
            let cccd = r.get(2..).and_then(|x| x.chunks(4).find(|e| e.len() == 4 && e[2..] == [0x02, 0x29])).map(|e| u16::from_le_bytes([e[0], e[1]])).ok_or("没有订通知的描述")?;
            let r = self.ask(&[0x12, cccd as u8, (cccd >> 8) as u8, 1, 0])?;
            if r.first() != Some(&0x13) {
                return Err("订通知没成".into());
            }
            Ok(())
        }

        /// 写一帧，要回应的那种。
        fn write(&mut self, frame: &[u8]) -> R<()> {
            let mut p = vec![0x12, self.h_in as u8, (self.h_in >> 8) as u8];
            p.extend_from_slice(frame);
            let r = self.ask(&p)?;
            if r.first() != Some(&0x13) {
                return Err(format!("写没成：{r:02x?}"));
            }
            Ok(())
        }

        /// 传一个文件：一帧开头，数据用不要回应的写，看确认的字节数控制窗口，一帧结尾。
        fn file(&mut self, kind: u8, name: &str, bytes: &[u8]) -> R<()> {
            self.write(&page::file(kind, bytes.len() as u32, name))?;
            let chunk = self.mtu - 3 - 5;
            let mut acked = 0u32;
            for (i, c) in bytes.chunks(chunk).enumerate() {
                let off = (i * chunk) as u32;
                while off - acked >= qbt::web::WINDOW {
                    acked = self.ack()?;
                }
                let mut p = vec![0x52, self.h_in as u8, (self.h_in >> 8) as u8];
                p.extend_from_slice(&page::data(off, c));
                self.hci.att(&p);
            }
            self.write(&page::end(kind))?;
            while acked != bytes.len() as u32 {
                acked = self.ack()?;
            }
            Ok(())
        }

        fn ack(&mut self) -> R<u32> {
            let n = self.note(Duration::from_secs(20))?;
            match n.first() {
                Some(b'a') if n.len() == 5 => Ok(u32::from_le_bytes([n[1], n[2], n[3], n[4]])),
                _ => Err(format!("等确认时来了 {}", show(&n))),
            }
        }

        fn fetch(&self, path: &str) -> R<Vec<u8>> {
            get(&self.host, path).ok_or_else(|| format!("宿主机上没有 {path}"))
        }

        /// 叫装，收通知直到装好（d）或出错（e）。收到「等人按」时印一行，验收脚本去按。
        fn install(&mut self, wait: Duration) -> R<Vec<u8>> {
            self.write(&page::install())?;
            let mut steps = Vec::new();
            loop {
                let n = self.note(wait)?;
                match n.first() {
                    Some(b's') if n.len() == 2 => {
                        steps.push(n[1]);
                        if n[1] == qbt::web::Step::Ask as u8 {
                            say("等人在掌机上按「安装」");
                        }
                    }
                    Some(b'd') => return Ok(steps),
                    Some(b'e') => return Err(format!("出错 {}，到了 {steps:?}", show(&n))),
                    _ => {}
                }
            }
        }
    }

    fn show(n: &[u8]) -> String {
        match n.first() {
            Some(b'e') if n.len() >= 2 => format!("e{} {}", n[1], String::from_utf8_lossy(&n[2..])),
            _ => format!("{n:02x?}"),
        }
    }

    fn check(what: &str, r: R<()>) -> bool {
        match r {
            Ok(()) => {
                say(&format!("ok {what}"));
                true
            }
            Err(e) => {
                say(&format!("FAIL {what}：{e}"));
                false
            }
        }
    }

    fn expect_error(p: &mut Page, code: u8) -> R<()> {
        let n = p.note(Duration::from_secs(20))?;
        if n.first() == Some(&b'e') && n.get(1) == Some(&code) {
            Ok(())
        } else {
            Err(format!("要错误 {code}，来了 {}", show(&n)))
        }
    }

    fn cases(p: &mut Page) -> R<()> {
        let code1 = code(&p.host, None)?;
        say(&format!("拿到了六位数 {code1}"));
        check("连上了，找到了服务", p.connect().and_then(|_| p.discover())).then_some(()).ok_or("")?;
        let locked = (|| {
            for _ in 0..3 {
                p.write(&page::hello(&wrong(&code1)))?;
                expect_error(p, qbt::web::Error::Code as u8)?;
            }
            p.down(Duration::from_secs(60))
        })();
        check("六位数错满三次：连接断了", locked).then_some(()).ok_or("")?;
        let code2 = code(&p.host, Some(&code1))?;
        say(&format!("屏上换了六位数 {code2}"));
        check("又连上了", p.connect().and_then(|_| p.discover())).then_some(()).ok_or("")?;
        let r = p.write(&page::hello(&wrong(&code2))).and_then(|_| expect_error(p, qbt::web::Error::Code as u8));
        check("错的六位数不收", r).then_some(()).ok_or("")?;
        let r = p.write(&page::hello(&code2)).and_then(|_| match p.note(Duration::from_secs(20))?.as_slice() {
            [b'h', 1, lo, hi] if u16::from_le_bytes([*lo, *hi]) as usize == p.mtu - 3 => Ok(()),
            n => Err(format!("来了 {}", show(n))),
        });
        check("六位数对了", r).then_some(()).ok_or("")?;
        let web1 = (|| {
            let (list, sig, pkg) = (p.fetch("site/list.json")?, p.fetch("site/list.json.sig")?, p.fetch("site/pkg/web1-1.0.0.qpk")?);
            p.file(b'L', "", &list)?;
            p.file(b'S', "", &sig)?;
            p.file(b'P', "web1", &pkg)?;
            let steps = p.install(Duration::from_secs(120))?;
            if steps != [1, 2, 3, 4] {
                return Err(format!("步骤是 {steps:?}"));
            }
            Ok(())
        })();
        check("带着列表传了 web1，装好了", web1).then_some(()).ok_or("")?;
        let bad = (|| {
            let pkg = p.fetch("site/pkg/bad-1.0.0.qpk")?;
            p.file(b'P', "bad", &pkg)?;
            match p.install(Duration::from_secs(60)) {
                Err(e) if e.starts_with(&format!("出错 e{}", qbt::web::Error::Hash as u8)) => Ok(()),
                r => Err(format!("{r:?}")),
            }
        })();
        check("sha256 对不上列表的不装", bad).then_some(()).ok_or("")?;
        let asks = (|| {
            let pkg = p.fetch("site/pkg/asks-1.0.0.qpk")?;
            p.file(b'P', "asks", &pkg)?;
            let steps = p.install(Duration::from_secs(180))?;
            if steps != [1, 5, 2, 3, 4] {
                return Err(format!("步骤是 {steps:?}"));
            }
            Ok(())
        })();
        check("要权限的 asks：人按了「安装」才装", asks).then_some(()).ok_or("")?;
        Ok(())
    }

    pub fn run() {
        let host = std::env::args().nth(1).unwrap_or_else(|| "10.0.2.2:8791".into());
        let f = match std::fs::OpenOptions::new().read(true).write(true).open("/dev/vhci") {
            Ok(f) => f,
            Err(e) => return say(&format!("FAIL 打不开 /dev/vhci：{e}")),
        };
        let rd = f.try_clone().expect("复制 fd");
        let hci = Arc::new(Hci { w: Mutex::new(f) });
        // 建一个控制器：类型 0 是主控制器。
        hci.send(&[0xff, 0x00]);
        let (tx, rx) = channel();
        let want = Arc::new(AtomicBool::new(false));
        {
            let (hci, want) = (hci.clone(), want.clone());
            std::thread::spawn(move || controller(hci, rd, tx, want));
        }
        let mut p = Page { hci, rx, want, notes: VecDeque::new(), h_in: 0, h_out: 0, mtu: 23, host };
        match cases(&mut p) {
            Ok(()) => say("全部做完"),
            Err(e) if e.is_empty() => say("停了"),
            Err(e) => say(&format!("FAIL {e}")),
        }
        // 控制器留着：内核还会发命令（关广播、关电），要有人回。
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
}
