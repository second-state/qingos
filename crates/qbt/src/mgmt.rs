//! 运行时这头：用内核的 mgmt 接口管蓝牙控制器（BlueZ 的 bluetoothd 也只用它）。要 CAP_NET_ADMIN，运行时是 root。
//!
//! 只做从网站装要的几件：开和关、只开低功耗、会变的私有地址、加和撤广播。
//! 包的格式见内核源码 include/net/bluetooth/mgmt.h。
//!
//! 内核注册控制器时会开一下电做初始化，两秒后自己断电（`HCI_AUTO_OFF`）。所以没人开时它是关着的。

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

const AF_BLUETOOTH: i32 = 31;
const BTPROTO_HCI: i32 = 1;
const HCI_DEV_NONE: u16 = 0xffff;
const HCI_CHANNEL_CONTROL: u16 = 3;

const READ_INDEX_LIST: u16 = 0x0003;
const READ_INFO: u16 = 0x0004;
const SET_POWERED: u16 = 0x0005;
const SET_BONDABLE: u16 = 0x0009;
const DISCONNECT: u16 = 0x0014;
const SET_LE: u16 = 0x000D;
const SET_BREDR: u16 = 0x002A;
const SET_PRIVACY: u16 = 0x002F;
const ADD_ADVERTISING: u16 = 0x003E;
const REMOVE_ADVERTISING: u16 = 0x003F;

const EV_CMD_COMPLETE: u16 = 0x0001;
const EV_CMD_STATUS: u16 = 0x0002;

/// mgmt 的状态码里几个要认的。
pub const NOT_SUPPORTED: u8 = 0x0C;
pub const REJECTED: u8 = 0x0B;

/// 广播的开关：能连（bit 0）、一般可发现（bit 1，内核替我们加 flags）。
const ADV_CONNECTABLE: u32 = 1 << 0;
const ADV_DISCOV: u32 = 1 << 1;

#[repr(C)]
struct SockaddrHci {
    family: u16,
    dev: u16,
    channel: u16,
}

/// 一个 mgmt 的连接。
pub struct Mgmt {
    fd: OwnedFd,
}

/// 命令没成：mgmt 回的状态码，或者等不到回应。
#[derive(Debug)]
pub enum Fail {
    Status(u16, u8),
    Io(io::Error),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Fail::Status(op, s) => write!(f, "mgmt command 0x{op:04x} returned status 0x{s:02x}"),
            Fail::Io(e) => write!(f, "mgmt：{e}"),
        }
    }
}

impl std::error::Error for Fail {}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        Fail::Io(e)
    }
}

/// 控制器的几样信息。
#[derive(Debug, Clone)]
pub struct Info {
    pub address: [u8; 6],
    pub version: u8,
    pub manufacturer: u16,
    pub powered: bool,
}

impl Info {
    /// 地址照常见的写法：高位在前，冒号分开。
    pub fn address_text(&self) -> String {
        self.address.iter().rev().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
    }
}

impl Mgmt {
    pub fn open() -> io::Result<Mgmt> {
        // SAFETY: 普通的 socket、bind；fd 交给 OwnedFd 管。
        unsafe {
            let fd = libc::socket(AF_BLUETOOTH, libc::SOCK_RAW | libc::SOCK_CLOEXEC, BTPROTO_HCI);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let a = SockaddrHci { family: AF_BLUETOOTH as u16, dev: HCI_DEV_NONE, channel: HCI_CHANNEL_CONTROL };
            if libc::bind(fd.as_raw_fd(), &a as *const _ as *const libc::sockaddr, std::mem::size_of::<SockaddrHci>() as u32) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Mgmt { fd })
        }
    }

    /// 发一条命令，等它的回应，回带的参数。中间来的别的事件丢掉。
    fn call(&self, op: u16, index: u16, params: &[u8]) -> Result<Vec<u8>, Fail> {
        let mut pkt = Vec::with_capacity(6 + params.len());
        pkt.extend_from_slice(&op.to_le_bytes());
        pkt.extend_from_slice(&index.to_le_bytes());
        pkt.extend_from_slice(&(params.len() as u16).to_le_bytes());
        pkt.extend_from_slice(params);
        // SAFETY: 写一块自己的缓冲。
        let n = unsafe { libc::write(self.fd.as_raw_fd(), pkt.as_ptr() as *const _, pkt.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut buf = vec![0u8; 1024];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("no reply to mgmt command 0x{op:04x}")).into());
            }
            let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: 一个 pollfd。
            let r = unsafe { libc::poll(&mut pfd, 1, left.as_millis() as i32) };
            if r < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e.into());
            }
            if r == 0 {
                continue;
            }
            // SAFETY: 读进自己的缓冲。
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len()) };
            if n < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let b = &buf[..n as usize];
            if b.len() < 9 {
                continue;
            }
            let ev = u16::from_le_bytes([b[0], b[1]]);
            let idx = u16::from_le_bytes([b[2], b[3]]);
            let got_op = u16::from_le_bytes([b[6], b[7]]);
            let status = b[8];
            if idx != index || got_op != op || (ev != EV_CMD_COMPLETE && ev != EV_CMD_STATUS) {
                continue;
            }
            if status != 0 {
                return Err(Fail::Status(op, status));
            }
            return Ok(b[9..].to_vec());
        }
    }

    /// 第一个控制器的编号（hci0 是 0）。没有控制器回 None。
    pub fn first_index(&self) -> Result<Option<u16>, Fail> {
        let r = self.call(READ_INDEX_LIST, HCI_DEV_NONE, &[])?;
        if r.len() < 4 || u16::from_le_bytes([r[0], r[1]]) == 0 {
            return Ok(None);
        }
        Ok(Some(u16::from_le_bytes([r[2], r[3]])))
    }

    pub fn info(&self, index: u16) -> Result<Info, Fail> {
        let r = self.call(READ_INFO, index, &[])?;
        if r.len() < 17 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the controller info is too short").into());
        }
        let mut address = [0u8; 6];
        address.copy_from_slice(&r[..6]);
        let current = u32::from_le_bytes([r[13], r[14], r[15], r[16]]);
        Ok(Info { address, version: r[6], manufacturer: u16::from_le_bytes([r[7], r[8]]), powered: current & 1 == 1 })
    }

    fn set(&self, op: u16, index: u16, on: bool) -> Result<(), Fail> {
        self.call(op, index, &[on as u8]).map(|_| ())
    }

    /// 关电。关了以后连着的都断开，广播也停。
    pub fn power_off(&self, index: u16) -> Result<(), Fail> {
        self.set(SET_POWERED, index, false)
    }

    /// 只开低功耗、不配对、会变的私有地址、开电、广播（从网站装那一页开着时）。
    /// `irk` 是这一次的随机数：地址照它变，下次开再换一个，路过的人认不出是同一台。
    pub fn advertise(&self, index: u16, irk: [u8; 16], adv: &[u8], scan_rsp: &[u8]) -> Result<(), Fail> {
        // 下面几项要在关电时改。
        self.set(SET_POWERED, index, false)?;
        self.set(SET_BONDABLE, index, false)?;
        self.set(SET_LE, index, true)?;
        // 只有低功耗的控制器（QEMU 里假的那个）不认关经典蓝牙：不算错。
        match self.set(SET_BREDR, index, false) {
            Err(Fail::Status(_, s)) if s == NOT_SUPPORTED || s == REJECTED => {}
            r => r?,
        }
        let mut p = vec![1u8];
        p.extend_from_slice(&irk);
        match self.call(SET_PRIVACY, index, &p) {
            Err(Fail::Status(_, s)) if s == NOT_SUPPORTED => {}
            r => {
                r?;
            }
        }
        self.set(SET_POWERED, index, true)?;
        let mut a = vec![1u8];
        a.extend_from_slice(&(ADV_CONNECTABLE | ADV_DISCOV).to_le_bytes());
        a.extend_from_slice(&0u16.to_le_bytes()); // duration：用默认
        a.extend_from_slice(&0u16.to_le_bytes()); // timeout：不自己停，页关了撤
        a.push(adv.len() as u8);
        a.push(scan_rsp.len() as u8);
        a.extend_from_slice(adv);
        a.extend_from_slice(scan_rsp);
        self.call(ADD_ADVERTISING, index, &a).map(|_| ())
    }

    /// 断开一条连接。`addr` 是内核给的原样的 6 个字节，`kind` 是 1（公开地址）或 2（随机地址）。
    /// 蓝牙进程关掉 ATT 的 socket 不会断开连上来的：要这里断。
    pub fn disconnect(&self, index: u16, addr: [u8; 6], kind: u8) -> Result<(), Fail> {
        let mut p = addr.to_vec();
        p.push(kind);
        self.call(DISCONNECT, index, &p).map(|_| ())
    }

    /// 撤掉广播、关电。撤不了（本来就没有广播）不算错，照样关电。
    pub fn stop(&self, index: u16) -> Result<(), Fail> {
        let _ = self.call(REMOVE_ADVERTISING, index, &[0]);
        self.power_off(index)
    }
}
