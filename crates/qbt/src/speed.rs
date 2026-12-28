//! 量两台掌机之间低功耗蓝牙的速度（ADR 0092「先后」第 2 条）。一台给（广播、听），一台拿（扫描、连），
//! 经 L2CAP 的通道（LE CoC）传 220 KB，打印用时。只在开发者模式下，由控制台的 `POST /api/debug/bt-speed` 起。
//!
//! 分工和做功能时一样，顺便验那一套行不行：
//! - [`run`] 在运行时里（root）：开电、换地址、广播或者扫描、断开。
//! - 听、连、传在另起的 `qbt` 进程里，普通用户，不拿权能。
//!
//! 拿的一方先用内核默认的连接间隔量，再用短的间隔量，各量 [`TIMES`] 次。
//!
//!   qbt speed-run give|take [--hci 0]                             # root，走完整的一遍
//!   qbt speed-give                                                # 普通用户，只听、只给
//!   qbt speed-take --addr <12 位十六进制> --type 2 [--from <地址>]    # 普通用户，连一次、拿一次

use crate::mgmt::{Connection, Fail, Mgmt};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 量速度时广播的服务。和从网站装的不一样：量的时候网页找不到这台。
const SERVICE: &str = "5b0f2c1e-7a54-4d0b-9d57-2f6b1c9e8a31";
/// 通道的 PSM。0x80 到 0xff 的，普通用户能听、能连。
const PSM: u16 = 0x00f1;
/// 传多少：集市里小的包差不多这么大。
const BYTES: usize = 220 * 1024;
/// 每种连接间隔量几次。
const TIMES: usize = 2;
/// 一次收多大（SDU）。
const MTU: u16 = 4096;
/// 给的一方最多开多久。
const GIVE: Duration = Duration::from_secs(600);
/// 扫描最多找多久。
const FIND: Duration = Duration::from_secs(60);
/// 一次最多传多久。ADR 定的线是 30 秒，留长一点，看得到慢多少。
const TRANSFER: Duration = Duration::from_secs(120);

/// 5 秒没消息才算断：内核默认 420 毫秒，和 Wi‑Fi 抢天线时容易断。
const TIMEOUT: u16 = 500;
/// 要量的两种连接间隔，一格 1.25 毫秒。
const CASES: [(&str, Connection); 2] = [
    ("interval 30-50 ms", Connection { min: 24, max: 40, timeout: TIMEOUT }),
    ("interval 7.5-15 ms", Connection { min: 6, max: 12, timeout: TIMEOUT }),
];
/// 给的一方两种都接受，不请对方改。
const ANY: Connection = Connection { min: 6, max: 40, timeout: TIMEOUT };

const AF_BLUETOOTH: i32 = 31;
const BTPROTO_L2CAP: i32 = 0;
const SOL_BLUETOOTH: i32 = 274;
const BT_SNDMTU: i32 = 12;
const BT_RCVMTU: i32 = 13;
const LE_PUBLIC: u8 = 1;

#[repr(C)]
struct SockaddrL2 {
    family: u16,
    psm: u16,
    bdaddr: [u8; 6],
    cid: u16,
    bdaddr_type: u8,
}

/// 量的一方：给，还是拿。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    Give,
    Take,
}

/// 从哪个控制器量、`qbt` 在哪、用哪个用户。
pub struct Setup {
    pub command: String,
    pub uid: u32,
    /// 控制器的编号。None 是第一个。只有一个以上时才要写。
    pub hci: Option<u16>,
}

static RUNNING: AtomicBool = AtomicBool::new(false);

type R<T> = Result<T, String>;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// 量一遍，走到哪一步、结果都打进日志，每一行开头是 `[bt-speed]`。做完关掉控制器。
pub fn run(role: Role, s: &Setup) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return eprintln!("[bt-speed] FAIL: a test already runs on this device");
    }
    if let Err(e) = session(role, s) {
        eprintln!("[bt-speed] FAIL: {e}");
    }
    eprintln!("[bt-speed] end");
    RUNNING.store(false, Ordering::SeqCst);
}

fn session(role: Role, s: &Setup) -> R<()> {
    let mg = Mgmt::open().map_err(|e| format!("cannot open mgmt: {e}"))?;
    let hci = match s.hci {
        Some(n) => n,
        None => mg.first_index().map_err(text)?.ok_or("there is no bluetooth controller")?,
    };
    let info = mg.info(hci).map_err(text)?;
    if info.powered {
        return Err("bluetooth is in use: leave the Web tab of the Market, or restart the device, then try again".into());
    }
    eprintln!("[bt-speed] controller hci{hci}: address {}, version {}, manufacturer {}", info.address_text(), info.version, info.manufacturer);
    let r = match role {
        Role::Give => give(&mg, hci, s),
        Role::Take => take(&mg, hci, info.address, s),
    };
    if let Err(e) = mg.stop(hci) {
        eprintln!("[bt-speed] cannot turn off the controller: {e}");
    }
    r
}

/// 这一次的随机数，私有地址照它变。
fn irk() -> R<[u8; 16]> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(text)?;
    Ok(b)
}

/// 起一个普通用户的 `qbt`，打印的走管道。
fn child(s: &Setup, args: &[&str]) -> Command {
    let mut c = Command::new(&s.command);
    // 给的一方看标准输入：我们没了，它就退出。
    c.args(args).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).uid(s.uid).gid(s.uid);
    c
}

fn give(mg: &Mgmt, hci: u16, s: &Setup) -> R<()> {
    mg.set_connection(hci, ANY).map_err(text)?;
    let mut c = child(s, &["speed-give"]).spawn().map_err(|e| format!("cannot start {}: {e}", s.command))?;
    let out = c.stdout.take().ok_or("no stdout")?;
    let lines = std::thread::spawn(move || {
        for l in io::BufReader::new(out).lines().map_while(Result::ok) {
            eprintln!("[bt-speed] {l}");
        }
    });
    let r = irk().and_then(|k| mg.advertise(hci, k, &crate::adv_data(SERVICE), &crate::scan_rsp("bt-speed")).map_err(text)).and_then(|()| {
        let end = Instant::now() + GIVE;
        eprintln!("[bt-speed] ready to give for {} s: start the other device now", GIVE.as_secs());
        while Instant::now() < end {
            if let Ok(Some(_)) = c.try_wait() {
                return Err("the listening process stopped".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    });
    let _ = c.kill();
    let _ = c.wait();
    let _ = lines.join();
    if let Err(e) = mg.set_connection(hci, Connection::KERNEL) {
        eprintln!("[bt-speed] cannot put the connection settings back: {e}");
    }
    r
}

fn take(mg: &Mgmt, hci: u16, me: [u8; 6], s: &Setup) -> R<()> {
    mg.power_on(hci, irk()?).map_err(text)?;
    eprintln!("[bt-speed] looking for the other device");
    let t = Instant::now();
    let f = mg.find(hci, crate::uuid128(SERVICE), FIND).map_err(text)?;
    let f = f.ok_or(format!("did not find the other device in {} s", FIND.as_secs()))?;
    eprintln!("[bt-speed] found the other device after {:.1} s, signal {} dBm", t.elapsed().as_secs_f64(), f.rssi);
    let (addr, from, kind) = (hex(f.addr), hex(me), f.kind.to_string());
    let mut args = vec!["speed-take", "--addr", &addr, "--type", &kind];
    // 有一个以上的控制器时才要说从哪个连。
    if s.hci.is_some() {
        args.extend(["--from", &from]);
    }
    let mut best: Option<f64> = None;
    let mut worst: Option<f64> = None;
    let mut failed = 0;
    for (what, c) in CASES {
        mg.set_connection_to(hci, &f, c).map_err(text)?;
        for n in 1..=TIMES {
            let out = child(s, &args).output().map_err(|e| format!("cannot start {}: {e}", s.command))?;
            let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
            eprintln!("[bt-speed] {what}, {n}/{TIMES}: {line}");
            match seconds(&line).filter(|_| out.status.success()) {
                Some(t) => {
                    best = Some(best.map_or(t, |b| b.min(t)));
                    worst = Some(worst.map_or(t, |w| w.max(t)));
                }
                None => failed += 1,
            }
            // 连接断干净再量下一次：不然下一次还用这条连接，间隔也还是旧的。
            match mg.disconnect(hci, f.addr, f.kind) {
                Ok(()) | Err(Fail::Status(..)) => {}
                Err(e) => return Err(text(e)),
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    match (best, worst) {
        (Some(b), Some(w)) => eprintln!("[bt-speed] RESULT: {} KB took {b:.1} s at best, {w:.1} s at worst, {failed} of {} failed", BYTES / 1024, CASES.len() * TIMES),
        _ => eprintln!("[bt-speed] RESULT: every transfer failed"),
    }
    Ok(())
}

/// `speed-take` 打印的那一行里的秒数（`… in 12.3 s, …`）。
fn seconds(line: &str) -> Option<f64> {
    line.strip_prefix("got ")?.split(" in ").nth(1)?.split(' ').next()?.parse().ok()
}

fn hex(a: [u8; 6]) -> String {
    a.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 6]> {
    let v = (0..6).map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()?;
    (s.len() == 12).then(|| v.try_into().ok())?
}

/// 传的内容：第 i 个字节是什么两头都算得出，拿的一方逐个对。
fn byte(i: usize) -> u8 {
    (i ^ (i >> 8) ^ (i >> 16)) as u8
}

/// 命令行的几样。回退出码。
pub fn command(args: &[String]) -> i32 {
    let opt = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1));
    let r = match args.first().map(String::as_str) {
        Some("speed-run") => {
            let role = match args.get(1).map(String::as_str) {
                Some("give") => Role::Give,
                Some("take") => Role::Take,
                _ => return usage(),
            };
            let command = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "/bin/qbt".into());
            run(role, &Setup { command, uid: 1060, hci: opt("--hci").and_then(|n| n.parse().ok()) });
            Ok(())
        }
        Some("speed-give") => serve(),
        Some("speed-take") => {
            let (Some(addr), Some(kind)) = (opt("--addr").and_then(|a| unhex(a)), opt("--type").and_then(|n| n.parse().ok())) else { return usage() };
            fetch(addr, kind, opt("--from").and_then(|a| unhex(a)).unwrap_or([0; 6]))
        }
        _ => return usage(),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            println!("FAIL: {e}");
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!("qbt speed-run give|take [--hci N] | speed-give | speed-take --addr HEX --type 1|2 [--from HEX]");
    2
}

fn check(r: i32) -> io::Result<()> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

const ADDR_LEN: libc::socklen_t = std::mem::size_of::<SockaddrL2>() as libc::socklen_t;

/// 一个 L2CAP 的 socket，绑在低功耗的地址上。`psm` 是 0 时内核自己挑一个（连的一方）。
fn socket(from: [u8; 6], kind: u8, psm: u16) -> io::Result<OwnedFd> {
    // SAFETY: socket、bind、setsockopt；fd 交给 OwnedFd。
    unsafe {
        let fd = libc::socket(AF_BLUETOOTH, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, BTPROTO_L2CAP);
        check(fd)?;
        let fd = OwnedFd::from_raw_fd(fd);
        let a = SockaddrL2 { family: AF_BLUETOOTH as u16, psm: psm.to_le(), bdaddr: from, cid: 0, bdaddr_type: kind };
        // 要先绑低功耗的地址类型，内核才用低功耗的通道。
        check(libc::bind(fd.as_raw_fd(), &a as *const _ as *const libc::sockaddr, ADDR_LEN))?;
        check(libc::setsockopt(fd.as_raw_fd(), SOL_BLUETOOTH, BT_RCVMTU, &MTU as *const _ as *const _, 2))?;
        Ok(fd)
    }
}

/// 读、写、连最多等多久。
fn timeouts(fd: &OwnedFd, wait: Duration) -> io::Result<()> {
    let t = libc::timeval { tv_sec: wait.as_secs() as _, tv_usec: 0 };
    for o in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        // SAFETY: 一个 timeval。
        check(unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, o, &t as *const _ as *const _, std::mem::size_of::<libc::timeval>() as u32) })?;
    }
    Ok(())
}

/// 对方一次最多收多少（SDU）。
fn send_mtu(fd: &OwnedFd) -> io::Result<usize> {
    let (mut v, mut len) = (0u16, 2 as libc::socklen_t);
    // SAFETY: 读进自己的两个字节。
    check(unsafe { libc::getsockopt(fd.as_raw_fd(), SOL_BLUETOOTH, BT_SNDMTU, &mut v as *mut _ as *mut _, &mut len) })?;
    Ok(v as usize)
}

fn send(fd: &OwnedFd, b: &[u8]) -> io::Result<()> {
    // SAFETY: 写一块自己的缓冲。一次写是一个 SDU，不会只写一半。
    let n = unsafe { libc::send(fd.as_raw_fd(), b.as_ptr() as *const _, b.len(), libc::MSG_NOSIGNAL) };
    check(n as i32)
}

fn recv(fd: &OwnedFd, b: &mut [u8]) -> io::Result<usize> {
    // SAFETY: 读进自己的缓冲。
    let n = unsafe { libc::recv(fd.as_raw_fd(), b.as_mut_ptr() as *mut _, b.len(), 0) };
    check(n as i32)?;
    Ok(n as usize)
}

/// 给的一方：听，来一个给一个。对方先说要多少字节（u32，小端）。标准输入关了就退出。
fn serve() -> R<()> {
    std::thread::spawn(|| {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        std::process::exit(0);
    });
    // 听一个就够：带 PSM 的通道，内核不分公开和随机的地址，再听一个会说地址被占了。ATT 的固定信道要听两个。
    let l = socket([0; 6], LE_PUBLIC, PSM).map_err(|e| format!("cannot listen on PSM 0x{PSM:02x}: {e}"))?;
    // SAFETY: 自己的 fd。
    check(unsafe { libc::listen(l.as_raw_fd(), 1) }).map_err(text)?;
    say("listening as an ordinary user");
    loop {
        // SAFETY: accept4 不要对方的地址。
        let fd = unsafe { libc::accept4(l.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut(), libc::SOCK_CLOEXEC) };
        if let Err(e) = check(fd) {
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("accept: {e}"));
        }
        // SAFETY: accept4 刚给的。
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        match hand_over(&fd) {
            Ok(n) => say(&format!("gave {n} bytes")),
            Err(e) => say(&format!("a transfer stopped: {e}")),
        }
    }
}

fn say(s: &str) {
    println!("{s}");
    let _ = io::stdout().flush();
}

fn hand_over(fd: &OwnedFd) -> io::Result<usize> {
    timeouts(fd, Duration::from_secs(30))?;
    let mut ask = [0u8; 4];
    if recv(fd, &mut ask)? != 4 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad request"));
    }
    let n = (u32::from_le_bytes(ask) as usize).min(4 << 20);
    let data: Vec<u8> = (0..n).map(byte).collect();
    let mtu = send_mtu(fd)?.clamp(23, MTU as usize);
    for c in data.chunks(mtu) {
        send(fd, c)?;
    }
    // 等对方收完关掉：我们先关，还没发出去的会丢。
    let _ = recv(fd, &mut ask);
    Ok(n)
}

/// 拿的一方：连一次，拿 [`BYTES`]，打印用时。
fn fetch(addr: [u8; 6], kind: u8, from: [u8; 6]) -> R<()> {
    let fd = socket(from, LE_PUBLIC, 0).map_err(|e| format!("socket: {e}"))?;
    timeouts(&fd, Duration::from_secs(30)).map_err(text)?;
    let a = SockaddrL2 { family: AF_BLUETOOTH as u16, psm: PSM.to_le(), bdaddr: addr, cid: 0, bdaddr_type: kind };
    let t = Instant::now();
    // SAFETY: 自己的 sockaddr。
    check(unsafe { libc::connect(fd.as_raw_fd(), &a as *const _ as *const libc::sockaddr, ADDR_LEN) }).map_err(|e| format!("cannot connect after {:.1} s: {e}", t.elapsed().as_secs_f64()))?;
    let connect = t.elapsed();
    let t = Instant::now();
    send(&fd, &(BYTES as u32).to_le_bytes()).map_err(|e| format!("cannot ask: {e}"))?;
    let mut buf = vec![0u8; MTU as usize];
    let mut got = 0;
    let part = |got: usize, why: &str| format!("{why} after {got} of {BYTES} bytes, {:.1} s", t.elapsed().as_secs_f64());
    while got < BYTES {
        let n = recv(&fd, &mut buf).map_err(|e| part(got, &e.to_string()))?;
        if n == 0 {
            return Err(part(got, "the other device disconnected"));
        }
        if buf[..n].iter().enumerate().any(|(i, b)| *b != byte(got + i)) {
            return Err(part(got, "wrong bytes"));
        }
        got += n;
        if t.elapsed() > TRANSFER {
            return Err(part(got, "too slow, stopped"));
        }
    }
    let s = t.elapsed().as_secs_f64();
    println!("got {got} bytes in {s:.1} s, {:.1} KB/s, connected in {:.1} s", got as f64 / 1024.0 / s, connect.as_secs_f64());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_goes_both_ways() {
        let a = [0x00, 0x1a, 0xff, 0x03, 0x04, 0xc0];
        assert_eq!(unhex(&hex(a)), Some(a));
        assert_eq!(unhex("001aff0304"), None);
        assert_eq!(unhex("001aff0304c0ff"), None);
        assert_eq!(unhex("zz1aff0304c0"), None);
    }

    #[test]
    fn reads_the_time_from_the_result_line() {
        assert_eq!(seconds("got 225280 bytes in 12.3 s, 17.9 KB/s, connected in 0.4 s"), Some(12.3));
        assert_eq!(seconds("FAIL: cannot connect after 30.0 s: timed out"), None);
    }
}
