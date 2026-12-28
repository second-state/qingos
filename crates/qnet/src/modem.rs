//! modem 的两个帮手。UNO Q 的 Wi‑Fi 固件跑在 modem 上；modem 起来要主系统帮两件事：
//!
//! - **rmtfs**：modem 存取自己的数据（eMMC 上 modemst1、modemst2、fsg、fsc 四个分区）。它读不了 eMMC，
//!   请主系统代读。数据经过一块共用内存（内核给成 /dev/qcom_rmtfs_mem1）。我们只读分区，不写：
//!   modem 写的东西留在内存里，重启就没（出厂系统的 rmtfs 也带 -r，一样）。
//! - **TFTP**：modem 要的文件（wlanmdsp.mbn 这些）从固件目录里找了送过去；它自己存的小文件放 /var/qing/modem。
//!
//! 两件事都走 QRTR（高通各处理器之间的通道）；rmtfs 的消息是 QMI 格式（头 7 字节，后面一串 TLV）。
//! 行为照 linux-msm/rmtfs 和 linux-msm/tqftpserv 写。没有这两个，modem 起来 40 秒就被自己的看门狗停掉，
//! Wi‑Fi 也等不到固件（2026-10-20 在出厂系统里停掉它们试过）。
//!
//! [`start`] 发布两个服务，再让 modem 启动。没有 modem（QEMU、别的板子）就什么都不做。
//! 协议的部分（[`qmi`]、[`Rmtfs`]、[`tftp`]）不碰系统，Mac 上也能测。

use std::io;

/// eMMC 的扇区。rmtfs 按扇区读写。
const SECTOR: usize = 512;

// ---------------------------------------------------------------------------
// QMI：头（类型、事务号、消息号、长度）+ TLV
// ---------------------------------------------------------------------------

pub mod qmi {
    pub const REQUEST: u8 = 0;
    pub const RESPONSE: u8 = 2;

    /// 结果码（放在 TLV 2 里）。
    pub const ERR_INTERNAL: u16 = 1;
    pub const ERR_MALFORMED: u16 = 2;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Msg {
        pub kind: u8,
        pub txn: u16,
        pub id: u16,
        pub tlvs: Vec<(u8, Vec<u8>)>,
    }

    impl Msg {
        pub fn parse(b: &[u8]) -> Option<Msg> {
            let le = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
            if b.len() < 7 {
                return None;
            }
            let (kind, txn, id, len) = (b[0], le(1), le(3), le(5) as usize);
            let body = b.get(7..7 + len)?;
            let mut tlvs = Vec::new();
            let mut p = 0;
            while p < body.len() {
                let t = body[p];
                let l = u16::from_le_bytes([*body.get(p + 1)?, *body.get(p + 2)?]) as usize;
                tlvs.push((t, body.get(p + 3..p + 3 + l)?.to_vec()));
                p += 3 + l;
            }
            Some(Msg { kind, txn, id, tlvs })
        }

        pub fn encode(&self) -> Vec<u8> {
            let body: usize = self.tlvs.iter().map(|(_, v)| 3 + v.len()).sum();
            let mut out = Vec::with_capacity(7 + body);
            out.push(self.kind);
            out.extend_from_slice(&self.txn.to_le_bytes());
            out.extend_from_slice(&self.id.to_le_bytes());
            out.extend_from_slice(&(body as u16).to_le_bytes());
            for (t, v) in &self.tlvs {
                out.push(*t);
                out.extend_from_slice(&(v.len() as u16).to_le_bytes());
                out.extend_from_slice(v);
            }
            out
        }

        pub fn get(&self, t: u8) -> Option<&[u8]> {
            self.tlvs.iter().find(|(k, _)| *k == t).map(|(_, v)| v.as_slice())
        }

        pub fn u8(&self, t: u8) -> Option<u8> {
            self.get(t)?.first().copied()
        }

        pub fn u32(&self, t: u8) -> Option<u32> {
            Some(u32::from_le_bytes(self.get(t)?.get(..4)?.try_into().ok()?))
        }

        /// 回一条请求：结果放 TLV 2（成功 0/0，失败 1/错误码），后面跟 `extra`。
        pub fn response(req: &Msg, result: Result<Vec<(u8, Vec<u8>)>, u16>) -> Msg {
            let (res, err, extra) = match result {
                Ok(extra) => (0u16, 0u16, extra),
                Err(e) => (1, e, Vec::new()),
            };
            let mut r = [0u8; 4];
            r[..2].copy_from_slice(&res.to_le_bytes());
            r[2..].copy_from_slice(&err.to_le_bytes());
            let mut tlvs = vec![(2, r.to_vec())];
            tlvs.extend(extra);
            Msg { kind: RESPONSE, txn: req.txn, id: req.id, tlvs }
        }
    }
}

// ---------------------------------------------------------------------------
// rmtfs：替 modem 读写它的分区
// ---------------------------------------------------------------------------

/// rmtfs 的 QMI 服务号、版本、实例。
pub const RMTFS_SERVICE: u32 = 14;
const RMTFS_OPEN: u16 = 1;
const RMTFS_CLOSE: u16 = 2;
const RMTFS_RW_IOVEC: u16 = 3;
const RMTFS_ALLOC_BUFF: u16 = 4;
const RMTFS_GET_DEV_ERROR: u16 = 5;

/// modem 叫的名字 → 分区的卷标。只有这四个是这块芯片用的。
const PARTITIONS: [(&str, &str); 4] =
    [("/boot/modem_fs1", "modemst1"), ("/boot/modem_fs2", "modemst2"), ("/boot/modem_fsc", "fsc"), ("/boot/modem_fsg", "fsg")];
const MAX_CALLERS: usize = 10;
/// modem 写进来的数据最多留这么多（和上游一样）。
const MAX_SHADOW: usize = 16 << 20;

/// 和 modem 共用的那块内存。`addr` 是物理地址：modem 说的位置都是物理地址。
pub trait Shared {
    fn addr(&self) -> u64;
    fn size(&self) -> u64;
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> io::Result<()>;
    fn write_at(&mut self, off: u64, buf: &[u8]) -> io::Result<()>;
}

struct Caller {
    node: u32,
    label: &'static str,
    /// 分区读进来的内容；modem 写的也写在这里，不落盘。
    data: Vec<u8>,
}

/// 读分区：卷标 → 整个分区的内容。
pub type Loader = Box<dyn Fn(&str) -> io::Result<Vec<u8>> + Send>;

pub struct Rmtfs<S: Shared> {
    mem: S,
    load: Loader,
    callers: Vec<Option<Caller>>,
}

impl<S: Shared> Rmtfs<S> {
    pub fn new(mem: S, load: Loader) -> Self {
        Rmtfs { mem, load, callers: (0..MAX_CALLERS).map(|_| None).collect() }
    }

    /// 处理一包请求，返回要回的那包。不是请求、不认识的消息不回。
    pub fn handle(&mut self, node: u32, pkt: &[u8]) -> Option<Vec<u8>> {
        let m = qmi::Msg::parse(pkt)?;
        if m.kind != qmi::REQUEST {
            return None;
        }
        let r = match m.id {
            RMTFS_OPEN => self.open(node, &m),
            RMTFS_CLOSE => self.close(node, &m),
            RMTFS_RW_IOVEC => self.iovec(node, &m),
            RMTFS_ALLOC_BUFF => self.alloc(&m),
            RMTFS_GET_DEV_ERROR => self.caller(node, &m).map(|_| vec![(0x10, vec![0])]),
            other => {
                eprintln!("[modem] rmtfs unknown request {other}");
                return None;
            }
        };
        Some(qmi::Msg::response(&m, r).encode())
    }

    fn open(&mut self, node: u32, m: &qmi::Msg) -> Result<Vec<(u8, Vec<u8>)>, u16> {
        let raw = m.get(1).ok_or(qmi::ERR_MALFORMED)?;
        let path = String::from_utf8_lossy(raw).trim_end_matches('\0').to_string();
        let Some(&(_, label)) = PARTITIONS.iter().find(|(p, _)| *p == path) else {
            eprintln!("[modem] rmtfs wants the unknown partition {path}");
            return Err(qmi::ERR_INTERNAL);
        };
        let id = |i: usize| Ok(vec![(0x10, (i as u32).to_le_bytes().to_vec())]);
        if let Some(i) = self.callers.iter().position(|c| matches!(c, Some(c) if c.node == node && c.label == label)) {
            return id(i);
        }
        let i = self.callers.iter().position(Option::is_none).ok_or(qmi::ERR_INTERNAL)?;
        let data = (self.load)(label).map_err(|e| {
            eprintln!("[modem] rmtfs cannot read partition {label}: {e}");
            qmi::ERR_INTERNAL
        })?;
        eprintln!("[modem] rmtfs opened {path} ({label}, {} bytes)", data.len());
        self.callers[i] = Some(Caller { node, label, data });
        id(i)
    }

    fn caller(&mut self, node: u32, m: &qmi::Msg) -> Result<&mut Caller, u16> {
        let i = m.u32(1).ok_or(qmi::ERR_MALFORMED)? as usize;
        match self.callers.get_mut(i) {
            Some(Some(c)) if c.node == node => Ok(c),
            _ => Err(qmi::ERR_INTERNAL),
        }
    }

    fn close(&mut self, node: u32, m: &qmi::Msg) -> Result<Vec<(u8, Vec<u8>)>, u16> {
        self.caller(node, m)?;
        self.callers[m.u32(1).unwrap_or_default() as usize] = None;
        Ok(Vec::new())
    }

    fn alloc(&mut self, m: &qmi::Msg) -> Result<Vec<(u8, Vec<u8>)>, u16> {
        let size = m.u32(2).ok_or(qmi::ERR_MALFORMED)? as u64;
        if size > self.mem.size() {
            eprintln!("[modem] rmtfs wants {size} bytes, the shared memory has only {}", self.mem.size());
            return Err(qmi::ERR_INTERNAL);
        }
        Ok(vec![(0x10, self.mem.addr().to_le_bytes().to_vec())])
    }

    /// 一串（扇区号，物理地址，扇区数）：读就是分区 → 共用内存，写就是共用内存 → 分区。
    fn iovec(&mut self, node: u32, m: &qmi::Msg) -> Result<Vec<(u8, Vec<u8>)>, u16> {
        let write = m.u8(2).ok_or(qmi::ERR_MALFORMED)? != 0;
        let list = m.get(3).ok_or(qmi::ERR_MALFORMED)?;
        let n = *list.first().ok_or(qmi::ERR_MALFORMED)? as usize;
        let entries = list.get(1..1 + n * 12).ok_or(qmi::ERR_MALFORMED)?;
        let (addr, size) = (self.mem.addr(), self.mem.size());
        // 先借出 mem，再借 caller：两个都是 self 的字段。
        let mem = &mut self.mem;
        let i = m.u32(1).ok_or(qmi::ERR_MALFORMED)? as usize;
        let c = match self.callers.get_mut(i) {
            Some(Some(c)) if c.node == node => c,
            _ => return Err(qmi::ERR_INTERNAL),
        };
        let mut buf = [0u8; SECTOR];
        for e in entries.as_chunks::<12>().0 {
            let word = |k: usize| u32::from_le_bytes(e[k..k + 4].try_into().unwrap()) as u64;
            let (sector, phys, count) = (word(0), word(4), word(8));
            for j in 0..count {
                let at = (sector + j) as usize * SECTOR;
                let p = phys + j * SECTOR as u64;
                if p < addr || p + SECTOR as u64 > addr + size {
                    eprintln!("[modem] rmtfs address {p:#x} is not in the shared memory");
                    return Err(qmi::ERR_INTERNAL);
                }
                let r = if write {
                    mem.read_at(p - addr, &mut buf).map(|_| {
                        if at + SECTOR <= MAX_SHADOW {
                            if c.data.len() < at + SECTOR {
                                c.data.resize(at + SECTOR, 0);
                            }
                            c.data[at..at + SECTOR].copy_from_slice(&buf);
                        }
                    })
                } else {
                    buf.fill(0);
                    if at < c.data.len() {
                        let end = (at + SECTOR).min(c.data.len());
                        buf[..end - at].copy_from_slice(&c.data[at..end]);
                    }
                    mem.write_at(p - addr, &buf)
                };
                if let Err(e) = r {
                    eprintln!("[modem] rmtfs cannot read or write sector {}: {e}", sector + j);
                    return Err(qmi::ERR_INTERNAL);
                }
            }
        }
        Ok(Vec::new())
    }
}

// ---------------------------------------------------------------------------
// TFTP：把 modem 要的文件送过去
// ---------------------------------------------------------------------------

/// TFTP 的 QRTR 服务号。
pub const TFTP_SERVICE: u32 = 4096;

pub mod tftp {
    pub const RRQ: u16 = 1;
    pub const WRQ: u16 = 2;
    pub const DATA: u16 = 3;
    pub const ACK: u16 = 4;
    pub const ERROR: u16 = 5;
    pub const OACK: u16 = 6;

    pub const ERR_NOT_FOUND: u16 = 1;
    pub const ERR_ACCESS: u16 = 2;
    pub const ERR_BAD_OP: u16 = 4;
    pub const ERR_OPTION: u16 = 8;
    /// modem 自己定的「不要了」：读到想要的就停，不算错。
    pub const END_OF_TRANSFER: u16 = 9;

    /// 请求里的选项。`tsize` 只表示问了没有。
    #[derive(Debug, Default, Clone, PartialEq)]
    pub struct Opts {
        pub blksize: Option<usize>,
        pub tsize: bool,
        pub wsize: Option<usize>,
        pub timeoutms: Option<u32>,
        pub rsize: Option<u64>,
        pub seek: Option<u64>,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct Request {
        pub write: bool,
        pub path: String,
        /// 带了选项就先回 OACK。
        pub opts: Option<Opts>,
    }

    fn cstr(b: &[u8]) -> Option<(&str, &[u8])> {
        let n = b.iter().position(|&c| c == 0)?;
        Some((std::str::from_utf8(&b[..n]).ok()?, &b[n + 1..]))
    }

    /// RRQ / WRQ：操作码、文件名、模式，后面一对一对的选项。
    pub fn parse_request(b: &[u8]) -> Result<Request, (u16, &'static str)> {
        let op = u16::from_be_bytes([*b.first().ok_or((ERR_BAD_OP, "empty packet"))?, *b.get(1).ok_or((ERR_BAD_OP, "empty packet"))?]);
        if op != RRQ && op != WRQ {
            return Err((ERR_BAD_OP, "not a read or write request"));
        }
        let (path, rest) = cstr(&b[2..]).ok_or((ERR_BAD_OP, "the file name is incomplete"))?;
        let (mode, mut rest) = cstr(rest).ok_or((ERR_BAD_OP, "the mode is incomplete"))?;
        if !mode.eq_ignore_ascii_case("octet") {
            return Err((ERR_BAD_OP, "only octet is supported"));
        }
        let opts = if rest.is_empty() {
            None
        } else {
            let mut o = Opts::default();
            while !rest.is_empty() {
                let (k, r) = cstr(rest).ok_or((ERR_OPTION, "an option is incomplete"))?;
                let (v, r) = cstr(r).ok_or((ERR_OPTION, "an option is incomplete"))?;
                rest = r;
                let num = |lo: u64, hi: u64| v.parse::<u64>().ok().filter(|n| (lo..=hi).contains(n)).ok_or((ERR_OPTION, "bad option value"));
                match k {
                    "blksize" => o.blksize = Some(num(8, 65464)? as usize),
                    "tsize" => o.tsize = true,
                    "wsize" => o.wsize = Some(num(1, 65535)? as usize),
                    "timeoutms" => o.timeoutms = Some(num(1, 255_000)? as u32),
                    "rsize" => o.rsize = Some(num(1, 100 << 20)?),
                    "seek" => o.seek = Some(num(0, u64::MAX)?),
                    _ => {}
                }
            }
            Some(o)
        };
        Ok(Request { write: op == WRQ, path: path.to_string(), opts })
    }

    /// 文件在哪：固件（只读，在 remoteproc 固件的同一个目录里找），或者 modem 自己存的（可写）。
    #[derive(Debug, PartialEq)]
    pub enum Where {
        Firmware(String),
        Own(String),
    }

    /// modem 说的路径 → 我们的哪个文件。带「..」或空段的不要。
    pub fn translate(path: &str) -> Option<Where> {
        let rest = path.strip_prefix('/').unwrap_or(path);
        if rest.split('/').any(|s| s.is_empty() || s == "..") {
            return None;
        }
        if let Some(f) = path.strip_prefix("/readwrite/") {
            return Some(Where::Own(f.to_string()));
        }
        if path.starts_with("/readonly/firmware/modem_pr") {
            return Some(Where::Firmware(path["/readonly/firmware/".len()..].to_string()));
        }
        ["/readonly/firmware/image/", "/readonly/vendor/firmware_mnt/image/", "/readonly/vendor/firmware/"]
            .iter()
            .find_map(|p| path.strip_prefix(p))
            .map(|f| Where::Firmware(f.to_string()))
    }

    pub fn error(code: u16, msg: &str) -> Vec<u8> {
        let mut b = Vec::with_capacity(5 + msg.len());
        b.extend_from_slice(&ERROR.to_be_bytes());
        b.extend_from_slice(&code.to_be_bytes());
        b.extend_from_slice(msg.as_bytes());
        b.push(0);
        b
    }

    pub fn ack(block: u16) -> Vec<u8> {
        [ACK.to_be_bytes(), block.to_be_bytes()].concat()
    }

    pub fn data(block: u16, bytes: &[u8]) -> Vec<u8> {
        [&DATA.to_be_bytes()[..], &block.to_be_bytes(), bytes].concat()
    }

    /// 回选项：块大小、超时、窗口总回；问了文件大小就回真的大小；rsize、seek 带了才回（和上游一样）。
    pub fn oack(p: &Plan, o: &Opts, file_len: u64) -> Vec<u8> {
        let mut b = OACK.to_be_bytes().to_vec();
        let mut put = |k: &str, v: String| {
            b.extend_from_slice(k.as_bytes());
            b.push(0);
            b.extend_from_slice(v.as_bytes());
            b.push(0);
        };
        put("blksize", p.blksize.to_string());
        put("timeoutms", o.timeoutms.unwrap_or(1000).to_string());
        if o.tsize {
            put("tsize", file_len.to_string());
        }
        put("wsize", p.wsize.to_string());
        if let Some(r) = o.rsize {
            put("rsize", r.to_string());
        }
        if let Some(s) = o.seek {
            put("seek", s.to_string());
        }
        b
    }

    /// 一次读怎么分块。块号从 1 起。
    #[derive(Debug, Clone, PartialEq)]
    pub struct Plan {
        pub blksize: usize,
        pub wsize: usize,
        /// 从文件的哪里开始。
        pub seek: u64,
        /// 一共送多少字节。
        pub total: u64,
        /// 最后一块的块号。
        pub last: u32,
    }

    impl Plan {
        pub fn new(file_len: u64, o: &Opts) -> Plan {
            let blksize = o.blksize.unwrap_or(512);
            let seek = o.seek.unwrap_or(0);
            let mut total = file_len.saturating_sub(seek);
            let last = match o.rsize {
                // 要多少给多少，凑整块时不补空块：modem 收够了自己停。
                Some(r) => {
                    total = total.min(r);
                    total.div_ceil(blksize as u64).max(1) as u32
                }
                // 标准 TFTP：最后一块比块小（可以是空块）才算完。
                None => (total / blksize as u64 + 1) as u32,
            };
            Plan { blksize, wsize: o.wsize.unwrap_or(1), seek, total, last }
        }

        /// 第 `n` 块在文件里的位置和长度。
        pub fn block(&self, n: u32) -> (u64, usize) {
            let start = (n as u64 - 1) * self.blksize as u64;
            let len = self.total.saturating_sub(start).min(self.blksize as u64);
            (self.seek + start, len as usize)
        }

        /// 对方确认到第 `acked` 块，接着送哪几块。空的就是送完了。
        pub fn next(&self, acked: u32) -> std::ops::RangeInclusive<u32> {
            (acked + 1)..=(acked + self.wsize as u32).min(self.last)
        }
    }
}

// ---------------------------------------------------------------------------
// 系统那一侧：QRTR socket、共用内存、分区、remoteproc（只在 Linux 上）
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
pub use sys::start;

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use anyhow::{anyhow, Context, Result};
    use std::fs::File;
    use std::os::unix::fs::FileExt;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const AF_QIPCRTR: i32 = 42;
    /// 每个节点的控制口：服务的发布、查找都发到这里。
    const PORT_CTRL: u32 = 0xffff_fffe;
    const QRTR_TYPE_NEW_SERVER: u32 = 4;
    /// modem 自己存的小文件放这里（状态盘上）。
    const OWN_DIR: &str = "/var/qing/modem";

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Addr {
        family: u16,
        pub node: u32,
        pub port: u32,
    }

    pub struct Qrtr {
        fd: OwnedFd,
    }

    impl Qrtr {
        pub fn open(timeout: Option<Duration>) -> io::Result<Qrtr> {
            // SAFETY: 普通的 socket 调用，结果马上交给 OwnedFd。
            let fd = unsafe { libc::socket(AF_QIPCRTR, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let s = Qrtr { fd: unsafe { OwnedFd::from_raw_fd(fd) } };
            if let Some(t) = timeout {
                let tv = libc::timeval { tv_sec: t.as_secs() as _, tv_usec: t.subsec_micros() as _ };
                unsafe {
                    libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as *const libc::c_void, std::mem::size_of::<libc::timeval>() as u32)
                };
            }
            Ok(s)
        }

        fn local_node(&self) -> io::Result<u32> {
            let mut a = Addr::default();
            let mut len = std::mem::size_of::<Addr>() as u32;
            let r = unsafe { libc::getsockname(self.fd.as_raw_fd(), &mut a as *mut _ as *mut libc::sockaddr, &mut len) };
            if r < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(a.node)
        }

        /// 告诉本机的名字服务：这个 socket 提供某个服务。node、port 内核按发送方填。
        pub fn publish(&self, service: u32, version: u32, instance: u32) -> io::Result<()> {
            let mut p = [0u8; 20];
            p[0..4].copy_from_slice(&QRTR_TYPE_NEW_SERVER.to_le_bytes());
            p[4..8].copy_from_slice(&service.to_le_bytes());
            p[8..12].copy_from_slice(&(instance << 8 | version).to_le_bytes());
            let node = self.local_node()?;
            self.send_to(Addr { family: AF_QIPCRTR as u16, node, port: PORT_CTRL }, &p)
        }

        pub fn connect(&self, mut to: Addr) -> io::Result<()> {
            to.family = AF_QIPCRTR as u16;
            let r = unsafe { libc::connect(self.fd.as_raw_fd(), &to as *const _ as *const libc::sockaddr, std::mem::size_of::<Addr>() as u32) };
            if r < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn send_to(&self, mut to: Addr, b: &[u8]) -> io::Result<()> {
            to.family = AF_QIPCRTR as u16;
            let n = unsafe {
                libc::sendto(self.fd.as_raw_fd(), b.as_ptr() as *const libc::c_void, b.len(), 0, &to as *const _ as *const libc::sockaddr, std::mem::size_of::<Addr>() as u32)
            };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn send(&self, b: &[u8]) -> io::Result<()> {
            let n = unsafe { libc::send(self.fd.as_raw_fd(), b.as_ptr() as *const libc::c_void, b.len(), 0) };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, Addr)> {
            let mut a = Addr::default();
            let mut len = std::mem::size_of::<Addr>() as u32;
            let n = unsafe {
                libc::recvfrom(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0, &mut a as *mut _ as *mut libc::sockaddr, &mut len)
            };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((n as usize, a))
        }
    }

    /// /dev/qcom_rmtfs_mem1：内核的 rmtfs_mem 驱动给的共用内存，pread/pwrite 的偏移从这块的开头算。
    struct SharedMem {
        file: File,
        addr: u64,
        size: u64,
    }

    impl SharedMem {
        fn open() -> Result<SharedMem> {
            let hex = |name: &str| -> Result<u64> {
                let p = format!("/sys/class/rmtfs/qcom_rmtfs_mem1/{name}");
                let s = std::fs::read_to_string(&p).with_context(|| format!("cannot read {p}"))?;
                Ok(u64::from_str_radix(s.trim().trim_start_matches("0x"), 16)?)
            };
            let file = File::options().read(true).write(true).open("/dev/qcom_rmtfs_mem1").context("cannot open /dev/qcom_rmtfs_mem1 (the kernel needs CONFIG_QCOM_RMTFS_MEM)")?;
            Ok(SharedMem { file, addr: hex("phys_addr")?, size: hex("size")? })
        }
    }

    impl Shared for SharedMem {
        fn addr(&self) -> u64 {
            self.addr
        }
        fn size(&self) -> u64 {
            self.size
        }
        fn read_at(&mut self, off: u64, buf: &mut [u8]) -> io::Result<()> {
            self.file.read_exact_at(buf, off)
        }
        fn write_at(&mut self, off: u64, buf: &[u8]) -> io::Result<()> {
            self.file.write_all_at(buf, off)
        }
    }

    /// 按 GPT 卷标找分区（没有 udev，读 /sys/class/block/*/uevent 的 PARTNAME），读出整个分区。
    fn read_partition(label: &str) -> io::Result<Vec<u8>> {
        let mut devs: Vec<String> = std::fs::read_dir("/sys/class/block")?
            .flatten()
            .filter_map(|e| {
                let u = std::fs::read_to_string(e.path().join("uevent")).ok()?;
                u.lines().any(|l| l == format!("PARTNAME={label}")).then(|| e.file_name().to_string_lossy().to_string())
            })
            .collect();
        // 插着 U 盘时可能重名：eMMC 优先。
        devs.sort_by_key(|d| !d.starts_with("mmcblk"));
        let dev = devs.first().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no partition has the label {label}")))?;
        std::fs::read(format!("/dev/{dev}"))
    }

    /// modem 的 remoteproc 目录（modalias 带 -mpss-pas 或 -mss-pil，和上游 rmtfs 一样认）。
    /// modem 存的文件（它自己的状态）：先写临时的、刷盘，再换名。断电不能留半个。
    /// 和 qcore::write_atomic 一样；qnet 在 qcore 下面一层，用不到它。
    fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let dir = path.parent().unwrap_or(Path::new("."));
        let tmp = dir.join(format!(".{}.tmp", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }

    fn find_modem() -> Option<PathBuf> {
        std::fs::read_dir("/sys/class/remoteproc").ok()?.flatten().map(|e| e.path()).find(|p| {
            let m = std::fs::read_to_string(p.join("device/modalias")).unwrap_or_default();
            m.contains("-mpss-pas") || m.contains("-mss-pil")
        })
    }

    /// 固件目录：firmware_class.path（板子上是状态盘的 /var/qing/firmware），再是 /lib/firmware。
    fn firmware_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Ok(p) = std::fs::read_to_string("/sys/module/firmware_class/parameters/path") {
            if !p.trim().is_empty() {
                roots.push(PathBuf::from(p.trim()));
            }
        }
        roots.push(PathBuf::from("/lib/firmware/updates"));
        roots.push(PathBuf::from("/lib/firmware"));
        roots
    }

    /// 只读的文件和 remoteproc 的固件放在一起：qcom/qcm2290/modem.mbn 旁边找 wlanmdsp.mbn。
    fn find_firmware(file: &str) -> Option<PathBuf> {
        let dirs: Vec<PathBuf> = std::fs::read_dir("/sys/class/remoteproc")
            .ok()?
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path().join("firmware")).ok())
            .filter_map(|f| Path::new(f.trim()).parent().map(Path::to_path_buf))
            .collect();
        firmware_roots().iter().flat_map(|r| dirs.iter().map(move |d| r.join(d).join(file))).find(|p| p.is_file())
    }

    /// 发布两个服务，再让 modem 启动。没有 modem 返回 false。再调一次（屏上换网络）什么都不做。
    pub fn start() -> Result<bool> {
        static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let Some(rproc) = find_modem() else {
            return Ok(false);
        };
        if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Ok(true);
        }
        let mem = SharedMem::open()?;
        eprintln!("[modem] shared memory {:#x}, {} KB", mem.addr, mem.size / 1024);
        let rmtfs = Rmtfs::new(mem, Box::new(read_partition));
        let sock = Qrtr::open(None).context("cannot open the QRTR socket (the kernel needs CONFIG_QRTR)")?;
        sock.publish(RMTFS_SERVICE, 1, 0)?;
        std::thread::Builder::new().name("rmtfs".into()).spawn(move || serve_rmtfs(sock, rmtfs))?;
        let sock = Qrtr::open(None)?;
        sock.publish(TFTP_SERVICE, 1, 0)?;
        std::thread::Builder::new().name("tftp".into()).spawn(move || serve_tftp(sock))?;

        let state = std::fs::read_to_string(rproc.join("state")).unwrap_or_default();
        if state.trim() == "offline" {
            std::fs::write(rproc.join("state"), "start").map_err(|e| anyhow!("cannot start the modem: {e}"))?;
            eprintln!("[modem] rmtfs and TFTP are up, the modem started");
        } else {
            // 运行时重起过：modem 还在跑，服务重新发布了它会再来找。
            eprintln!("[modem] rmtfs and TFTP are up, the modem was already running ({})", state.trim());
        }
        Ok(true)
    }

    fn serve_rmtfs(mut sock: Qrtr, mut rmtfs: Rmtfs<SharedMem>) {
        let mut buf = vec![0u8; 4096];
        loop {
            match sock.recv_from(&mut buf) {
                Ok((_, from)) if from.port == PORT_CTRL => {}
                Ok((n, from)) => {
                    if let Some(reply) = rmtfs.handle(from.node, &buf[..n]) {
                        if let Err(e) = sock.send_to(from, &reply) {
                            eprintln!("[modem] rmtfs cannot reply: {e}");
                        }
                    }
                }
                // modem 重启了：重开 socket，重新发布。
                Err(e) if e.raw_os_error() == Some(libc::ENETRESET) => match Qrtr::open(None).and_then(|s| s.publish(RMTFS_SERVICE, 1, 0).map(|_| s)) {
                    Ok(s) => sock = s,
                    Err(e) => {
                        eprintln!("[modem] rmtfs cannot open again: {e}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                },
                Err(e) => {
                    eprintln!("[modem] rmtfs cannot receive: {e}");
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    fn serve_tftp(mut sock: Qrtr) {
        let mut buf = vec![0u8; 4096];
        loop {
            match sock.recv_from(&mut buf) {
                Ok((_, from)) if from.port == PORT_CTRL => {}
                Ok((n, from)) => {
                    let pkt = buf[..n].to_vec();
                    // 每次传送一个线程、一个 socket：块之间要等对方确认。
                    std::thread::spawn(move || {
                        if let Err(e) = transfer(&pkt, from) {
                            eprintln!("[modem] TFTP: {e:#}");
                        }
                    });
                }
                Err(e) if e.raw_os_error() == Some(libc::ENETRESET) => match Qrtr::open(None).and_then(|s| s.publish(TFTP_SERVICE, 1, 0).map(|_| s)) {
                    Ok(s) => sock = s,
                    Err(e) => {
                        eprintln!("[modem] TFTP cannot open again: {e}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                },
                Err(e) => {
                    eprintln!("[modem] TFTP cannot receive: {e}");
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    fn transfer(pkt: &[u8], from: Addr) -> Result<()> {
        if pkt.len() >= 4 && u16::from_be_bytes([pkt[0], pkt[1]]) == tftp::ERROR {
            return Ok(());
        }
        let sock = Qrtr::open(Some(Duration::from_secs(30)))?;
        sock.connect(from)?;
        let req = match tftp::parse_request(pkt) {
            Ok(r) => r,
            Err((code, why)) => {
                sock.send(&tftp::error(code, why))?;
                return Err(anyhow!("bad request: {why}"));
            }
        };
        let file = match tftp::translate(&req.path) {
            Some(tftp::Where::Own(f)) => Some(Path::new(OWN_DIR).join(f)),
            Some(tftp::Where::Firmware(f)) if !req.write => find_firmware(&f),
            _ => None,
        };
        let Some(file) = file else {
            let code = if req.write { tftp::ERR_ACCESS } else { tftp::ERR_NOT_FOUND };
            sock.send(&tftp::error(code, "file not found"))?;
            // modem 会挨个试几个路径，找不到是常事：只记一行。
            eprintln!("[modem] TFTP has no {}", req.path);
            return Ok(());
        };
        if req.write {
            receive(&sock, &req, &file)
        } else {
            send_file(&sock, &req, &file)
        }
    }

    fn send_file(sock: &Qrtr, req: &tftp::Request, path: &Path) -> Result<()> {
        let f = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                sock.send(&tftp::error(tftp::ERR_NOT_FOUND, "file not found"))?;
                eprintln!("[modem] TFTP has no {} ({e})", req.path);
                return Ok(());
            }
        };
        let len = f.metadata()?.len();
        let o = req.opts.clone().unwrap_or_default();
        let plan = tftp::Plan::new(len, &o);
        if plan.last > u16::MAX as u32 {
            sock.send(&tftp::error(tftp::ERR_OPTION, "file too large"))?;
            return Err(anyhow!("{} is too large for the block numbers", path.display()));
        }
        eprintln!("[modem] TFTP sends {} → {} ({} bytes)", req.path, path.display(), plan.total);
        let send_blocks = |acked: u32| -> Result<()> {
            let mut buf = vec![0u8; plan.blksize];
            for n in plan.next(acked) {
                let (off, l) = plan.block(n);
                f.read_exact_at(&mut buf[..l], off)?;
                sock.send(&tftp::data(n as u16, &buf[..l]))?;
            }
            Ok(())
        };
        if req.opts.is_some() {
            sock.send(&tftp::oack(&plan, &o, len))?;
        } else {
            send_blocks(0)?;
        }
        let mut buf = [0u8; 128];
        loop {
            let n = match sock.recv_from(&mut buf) {
                Ok((n, _)) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(anyhow!("{}: no acknowledgement in time", req.path)),
                Err(e) => return Err(e.into()),
            };
            if n < 4 {
                continue;
            }
            let (op, arg) = (u16::from_be_bytes([buf[0], buf[1]]), u16::from_be_bytes([buf[2], buf[3]]));
            match op {
                tftp::ACK if arg as u32 >= plan.last => return Ok(()),
                tftp::ACK => send_blocks(arg as u32)?,
                tftp::ERROR if arg == tftp::END_OF_TRANSFER => return Ok(()),
                tftp::ERROR => return Err(anyhow!("the modem says {} has error {arg}", req.path)),
                _ => {}
            }
        }
    }

    fn receive(sock: &Qrtr, req: &tftp::Request, path: &Path) -> Result<()> {
        let o = req.opts.clone().unwrap_or_default();
        let plan = tftp::Plan::new(0, &o);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut data = Vec::new();
        if req.opts.is_some() {
            sock.send(&tftp::oack(&plan, &o, 0))?;
        } else {
            sock.send(&tftp::ack(0))?;
        }
        let mut buf = vec![0u8; plan.blksize + 4];
        let mut expect: u16 = 1;
        loop {
            let n = match sock.recv_from(&mut buf) {
                Ok((n, _)) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(anyhow!("{}: no data in time", req.path)),
                Err(e) => return Err(e.into()),
            };
            if n < 4 || u16::from_be_bytes([buf[0], buf[1]]) != tftp::DATA {
                continue;
            }
            // 乱序的块不要：modem 等不到确认会重发这一窗。
            if u16::from_be_bytes([buf[2], buf[3]]) != expect {
                continue;
            }
            let payload = &buf[4..n];
            data.extend_from_slice(payload);
            let done = payload.len() < plan.blksize;
            if done || expect as usize % plan.wsize == 0 {
                sock.send(&tftp::ack(expect))?;
            }
            if done {
                write_atomic(path, &data)?;
                eprintln!("[modem] TFTP saves {} → {} ({} bytes)", req.path, path.display(), data.len());
                return Ok(());
            }
            expect = expect.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem(Vec<u8>);
    const BASE: u64 = 0x89b0_1000;

    impl Shared for Mem {
        fn addr(&self) -> u64 {
            BASE
        }
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_at(&mut self, off: u64, buf: &mut [u8]) -> io::Result<()> {
            buf.copy_from_slice(&self.0[off as usize..off as usize + buf.len()]);
            Ok(())
        }
        fn write_at(&mut self, off: u64, buf: &[u8]) -> io::Result<()> {
            self.0[off as usize..off as usize + buf.len()].copy_from_slice(buf);
            Ok(())
        }
    }

    fn req(id: u16, txn: u16, tlvs: Vec<(u8, Vec<u8>)>) -> Vec<u8> {
        qmi::Msg { kind: qmi::REQUEST, txn, id, tlvs }.encode()
    }

    fn reply(r: &mut Rmtfs<Mem>, node: u32, pkt: Vec<u8>) -> qmi::Msg {
        qmi::Msg::parse(&r.handle(node, &pkt).expect("应该回")).unwrap()
    }

    fn ok(m: &qmi::Msg) -> bool {
        m.get(2) == Some(&[0, 0, 0, 0][..])
    }

    /// modemst1 前两个扇区是 0xAA、0xBB，别的分区没有。
    fn rmtfs() -> Rmtfs<Mem> {
        let load: Loader = Box::new(|label| match label {
            "modemst1" => Ok([vec![0xAA; SECTOR], vec![0xBB; SECTOR]].concat()),
            _ => Err(io::Error::new(io::ErrorKind::NotFound, "没有")),
        });
        Rmtfs::new(Mem(vec![0; 8 * SECTOR]), load)
    }

    fn iovec(caller: u32, write: bool, entries: &[(u32, u32, u32)]) -> Vec<(u8, Vec<u8>)> {
        let mut list = vec![entries.len() as u8];
        for (s, p, n) in entries {
            list.extend_from_slice(&s.to_le_bytes());
            list.extend_from_slice(&p.to_le_bytes());
            list.extend_from_slice(&n.to_le_bytes());
        }
        vec![(1, caller.to_le_bytes().to_vec()), (2, vec![write as u8]), (3, list), (4, vec![0])]
    }

    #[test]
    fn qmi_roundtrip() {
        let m = qmi::Msg { kind: 0, txn: 0x1234, id: 3, tlvs: vec![(1, vec![7, 0, 0, 0]), (0x10, vec![])] };
        let b = m.encode();
        assert_eq!(&b[..7], &[0, 0x34, 0x12, 3, 0, 10, 0]);
        assert_eq!(qmi::Msg::parse(&b), Some(m));
        // 长度对不上的不认。
        assert_eq!(qmi::Msg::parse(&b[..b.len() - 1]), None);
    }

    #[test]
    fn open_gives_caller_and_reuses_it() {
        let mut r = rmtfs();
        let m = reply(&mut r, 0, req(1, 5, vec![(1, b"/boot/modem_fs1".to_vec())]));
        assert!(ok(&m));
        assert_eq!((m.kind, m.txn, m.id), (qmi::RESPONSE, 5, 1));
        assert_eq!(m.u32(0x10), Some(0));
        // 同一个节点再开同一个分区，还是那个号。
        let m = reply(&mut r, 0, req(1, 6, vec![(1, b"/boot/modem_fs1\0".to_vec())]));
        assert_eq!(m.u32(0x10), Some(0));
        // 别的分区读不了、不认识的名字：都是失败。
        assert!(!ok(&reply(&mut r, 0, req(1, 7, vec![(1, b"/boot/modem_fs2".to_vec())]))));
        assert!(!ok(&reply(&mut r, 0, req(1, 8, vec![(1, b"/etc/passwd".to_vec())]))));
    }

    #[test]
    fn read_and_write_through_shared_memory() {
        let mut r = rmtfs();
        reply(&mut r, 0, req(1, 1, vec![(1, b"/boot/modem_fs1".to_vec())]));
        let m = reply(&mut r, 0, req(4, 2, vec![(1, 0u32.to_le_bytes().to_vec()), (2, 4096u32.to_le_bytes().to_vec())]));
        assert_eq!(m.get(0x10), Some(&BASE.to_le_bytes()[..]));

        // 读扇区 1 到共用内存第 2 个扇区；扇区 5 在分区外，读出来是零。
        let p = BASE as u32 + 2 * SECTOR as u32;
        assert!(ok(&reply(&mut r, 0, req(3, 3, iovec(0, false, &[(1, p, 1), (5, p + SECTOR as u32, 1)])))));
        assert_eq!(&r.mem.0[2 * SECTOR..3 * SECTOR], &[0xBB; SECTOR][..]);
        assert_eq!(&r.mem.0[3 * SECTOR..4 * SECTOR], &[0; SECTOR][..]);

        // 写：共用内存第 0 扇区 → 分区第 0 扇区，再读回第 4 个扇区的位置。
        r.mem.0[..SECTOR].fill(0x5A);
        assert!(ok(&reply(&mut r, 0, req(3, 4, iovec(0, true, &[(0, BASE as u32, 1)])))));
        assert!(ok(&reply(&mut r, 0, req(3, 5, iovec(0, false, &[(0, p + 2 * SECTOR as u32, 1)])))));
        assert_eq!(&r.mem.0[4 * SECTOR..5 * SECTOR], &[0x5A; SECTOR][..]);
    }

    #[test]
    fn iovec_rejects_bad_caller_and_address() {
        let mut r = rmtfs();
        reply(&mut r, 0, req(1, 1, vec![(1, b"/boot/modem_fs1".to_vec())]));
        // 别的节点不能用这个号。
        assert!(!ok(&reply(&mut r, 1, req(3, 2, iovec(0, false, &[(0, BASE as u32, 1)])))));
        // 地址出了共用内存。
        assert!(!ok(&reply(&mut r, 0, req(3, 3, iovec(0, false, &[(0, BASE as u32 + 8 * SECTOR as u32, 1)])))));
        assert!(!ok(&reply(&mut r, 0, req(3, 4, iovec(0, false, &[(0, BASE as u32 - 1, 1)])))));
        // 太大的缓冲。
        assert!(!ok(&reply(&mut r, 0, req(4, 5, vec![(1, 0u32.to_le_bytes().to_vec()), (2, (1u32 << 20).to_le_bytes().to_vec())]))));
        // 关了以后号就不能用了。
        assert!(ok(&reply(&mut r, 0, req(2, 6, vec![(1, 0u32.to_le_bytes().to_vec())]))));
        assert!(!ok(&reply(&mut r, 0, req(5, 7, vec![(1, 0u32.to_le_bytes().to_vec())]))));
    }

    #[test]
    fn tftp_request_and_options() {
        let r = tftp::parse_request(b"\0\x01/readonly/firmware/image/wlanmdsp.mbn\0octet\0blksize\07680\0tsize\00\0wsize\010\0").unwrap();
        assert!(!r.write);
        assert_eq!(r.path, "/readonly/firmware/image/wlanmdsp.mbn");
        let o = r.opts.unwrap();
        assert_eq!((o.blksize, o.tsize, o.wsize, o.rsize), (Some(7680), true, Some(10), None));
        assert_eq!(tftp::parse_request(b"\0\x01/a\0octet\0").unwrap().opts, None);
        assert!(tftp::parse_request(b"\0\x01/a\0netascii\0").is_err());
        assert!(tftp::parse_request(b"\0\x01/a\0octet\0blksize\04\0").is_err());
        assert!(tftp::parse_request(b"\0\x03/a\0octet\0").is_err());
    }

    #[test]
    fn tftp_translate() {
        use tftp::Where::*;
        assert_eq!(tftp::translate("/readonly/firmware/image/wlanmdsp.mbn"), Some(Firmware("wlanmdsp.mbn".into())));
        assert_eq!(tftp::translate("/readonly/vendor/firmware_mnt/image/wlanmdsp.mbn"), Some(Firmware("wlanmdsp.mbn".into())));
        assert_eq!(tftp::translate("/readonly/vendor/firmware/a.bin"), Some(Firmware("a.bin".into())));
        assert_eq!(tftp::translate("/readonly/firmware/modem_pr/mcfg/x.mbn"), Some(Firmware("modem_pr/mcfg/x.mbn".into())));
        assert_eq!(tftp::translate("/readwrite/server_check.txt"), Some(Own("server_check.txt".into())));
        assert_eq!(tftp::translate("/readwrite/../etc/passwd"), None);
        assert_eq!(tftp::translate("/readwrite//etc/passwd"), None);
        assert_eq!(tftp::translate("/etc/passwd"), None);
    }

    #[test]
    fn tftp_plan_plain() {
        // 不带选项：512 一块，1200 字节是三块，最后一块 176。
        let p = tftp::Plan::new(1200, &tftp::Opts::default());
        assert_eq!(p.last, 3);
        assert_eq!(p.next(0), 1..=1);
        assert_eq!(p.block(3), (1024, 176));
        assert!(p.next(3).is_empty());
        // 正好整块时补一个空块。
        let p = tftp::Plan::new(1024, &tftp::Opts::default());
        assert_eq!((p.last, p.block(3)), (3, (1024, 0)));
    }

    #[test]
    fn tftp_plan_window_seek_rsize() {
        let o = tftp::Opts { blksize: Some(100), wsize: Some(4), seek: Some(50), rsize: Some(250), ..Default::default() };
        let p = tftp::Plan::new(1000, &o);
        assert_eq!((p.total, p.last), (250, 3));
        assert_eq!(p.next(0), 1..=3);
        assert_eq!(p.block(1), (50, 100));
        assert_eq!(p.block(3), (250, 50));
        // rsize 正好整块时不补空块。
        let o = tftp::Opts { blksize: Some(100), rsize: Some(200), ..Default::default() };
        assert_eq!(tftp::Plan::new(1000, &o).last, 2);
        // 文件比 rsize 短：送到文件尾。
        let o = tftp::Opts { blksize: Some(100), rsize: Some(500), ..Default::default() };
        let p = tftp::Plan::new(150, &o);
        assert_eq!((p.total, p.last, p.block(2)), (150, 2, (100, 50)));
    }

    #[test]
    fn tftp_oack_echoes_options() {
        let o = tftp::Opts { blksize: Some(7680), tsize: true, wsize: Some(10), ..Default::default() };
        let p = tftp::Plan::new(3725044, &o);
        assert_eq!(tftp::oack(&p, &o, 3725044), b"\0\x06blksize\07680\0timeoutms\01000\0tsize\03725044\0wsize\010\0".to_vec());
        assert_eq!(tftp::error(1, "x"), b"\0\x05\0\x01x\0".to_vec());
        assert_eq!(tftp::data(2, b"ab"), b"\0\x03\0\x02ab".to_vec());
    }
}
