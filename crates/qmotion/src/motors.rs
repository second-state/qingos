//! 电机（ADR 0050）：每一拍发命令、收样子。都不阻塞，不分配内存。
//!
//! - `sim:<主机>:<端口>`：仿真（`sim/robot/`），走 UDP。
//! - `can:<网口>`：真电机，走 SocketCAN，用很多关节电机都认的 MIT 格式。范围写在机器人配置的 `[can]` 里。

use crate::control::{Cmd, Sensed};
use crate::robot::MAX_JOINTS;
use std::io;

pub trait Motors {
    /// 发这一拍的命令。
    fn send(&mut self, cmds: &[Cmd]);
    /// 收到的都读完，留最新的。返回这一拍有没有收到。
    fn recv(&mut self, s: &mut Sensed) -> bool;
}

// ---- 仿真：UDP ----
//
// 运动进程 → 仿真：`QM | n u8 | n ×（q dq kp kd tau，f32）`
// 仿真 → 运动进程：`QS | n u8 | n ×（q dq tau，f32）| 四元数 4 | 角速度 3 | 加速度 3 | 身体的速度 3`
// 都是小端。仿真的电机驱动器 0.1 秒收不到命令就放软，和真的一样。

pub struct Sim {
    sock: std::net::UdpSocket,
}

impl Sim {
    pub fn open(addr: &str) -> io::Result<Sim> {
        let sock = std::net::UdpSocket::bind("0.0.0.0:0")?;
        sock.connect(addr)?;
        sock.set_nonblocking(true)?;
        Ok(Sim { sock })
    }
}

const SIM_CMD: usize = 3 + MAX_JOINTS * 20;
const SIM_STATE: usize = 3 + MAX_JOINTS * 12 + 52;

fn put(buf: &mut [u8], at: &mut usize, x: f32) {
    buf[*at..*at + 4].copy_from_slice(&x.to_le_bytes());
    *at += 4;
}

fn get(buf: &[u8], at: &mut usize) -> f32 {
    let x = f32::from_le_bytes(buf[*at..*at + 4].try_into().unwrap());
    *at += 4;
    x
}

pub fn encode_sim(cmds: &[Cmd], buf: &mut [u8; SIM_CMD]) -> usize {
    buf[0] = b'Q';
    buf[1] = b'M';
    buf[2] = cmds.len() as u8;
    let mut at = 3;
    for c in cmds {
        for x in [c.q, c.dq, c.kp, c.kd, c.tau] {
            put(buf, &mut at, x);
        }
    }
    at
}

pub fn decode_sim(buf: &[u8], s: &mut Sensed) -> bool {
    if buf.len() < 3 || &buf[..2] != b"QS" {
        return false;
    }
    let n = buf[2] as usize;
    if n > MAX_JOINTS || buf.len() != 3 + n * 12 + 52 {
        return false;
    }
    let mut at = 3;
    for j in s.joints.iter_mut().take(n) {
        j.q = get(buf, &mut at);
        j.dq = get(buf, &mut at);
        j.tau = get(buf, &mut at);
    }
    for x in s.imu.quat.iter_mut().chain(s.imu.gyro.iter_mut()).chain(s.imu.acc.iter_mut()).chain(s.imu.lin_vel.iter_mut()) {
        *x = get(buf, &mut at);
    }
    true
}

impl Motors for Sim {
    fn send(&mut self, cmds: &[Cmd]) {
        let mut buf = [0u8; SIM_CMD];
        let n = encode_sim(cmds, &mut buf);
        let _ = self.sock.send(&buf[..n]);
    }

    fn recv(&mut self, s: &mut Sensed) -> bool {
        let mut buf = [0u8; SIM_STATE];
        let mut got = false;
        while let Ok(n) = self.sock.recv(&mut buf) {
            got |= decode_sim(&buf[..n], s);
        }
        got
    }
}

// ---- 真电机：SocketCAN，MIT 格式 ----

/// MIT 格式的范围。每种电机不一样，照电机的手册写。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanCfg {
    /// 每个关节的电机 ID，按关节的顺序。
    pub ids: Vec<u32>,
    pub p_max: f32,
    pub v_max: f32,
    pub t_max: f32,
    #[serde(default = "kp_max")]
    pub kp_max: f32,
    #[serde(default = "kd_max")]
    pub kd_max: f32,
    /// 电机转的方向和关节一样是 1，相反是 -1。不写都是 1。
    #[serde(default)]
    pub dir: Vec<f32>,
    /// 关节在零度时电机的读数（弧度）。不写都是 0。
    #[serde(default)]
    pub offset: Vec<f32>,
}

fn kp_max() -> f32 {
    500.0
}
fn kd_max() -> f32 {
    5.0
}

fn to_uint(x: f32, lo: f32, hi: f32, bits: u32) -> u32 {
    let span = hi - lo;
    let x = x.clamp(lo, hi);
    (((x - lo) * ((1u32 << bits) - 1) as f32) / span).round() as u32
}

fn to_float(x: u32, lo: f32, hi: f32, bits: u32) -> f32 {
    x as f32 * (hi - lo) / ((1u32 << bits) - 1) as f32 + lo
}

impl CanCfg {
    fn dir(&self, i: usize) -> f32 {
        self.dir.get(i).copied().unwrap_or(1.0)
    }
    fn offset(&self, i: usize) -> f32 {
        self.offset.get(i).copied().unwrap_or(0.0)
    }

    /// 关节 `i` 的一条命令：8 个字节。
    pub fn encode(&self, i: usize, c: &Cmd) -> [u8; 8] {
        let d = self.dir(i);
        let p = to_uint(c.q * d + self.offset(i), -self.p_max, self.p_max, 16);
        let v = to_uint(c.dq * d, -self.v_max, self.v_max, 12);
        let kp = to_uint(c.kp, 0.0, self.kp_max, 12);
        let kd = to_uint(c.kd, 0.0, self.kd_max, 12);
        let t = to_uint(c.tau * d, -self.t_max, self.t_max, 12);
        [
            (p >> 8) as u8,
            p as u8,
            (v >> 4) as u8,
            (((v & 0xF) << 4) | (kp >> 8)) as u8,
            kp as u8,
            (kd >> 4) as u8,
            (((kd & 0xF) << 4) | (t >> 8)) as u8,
            t as u8,
        ]
    }

    /// 电机的回话：第一个字节是电机 ID。返回（关节的序号，角度，转速，力）。
    pub fn decode(&self, d: &[u8; 8]) -> Option<(usize, f32, f32, f32)> {
        let i = self.ids.iter().position(|id| *id == d[0] as u32)?;
        let p = ((d[1] as u32) << 8) | d[2] as u32;
        let v = ((d[3] as u32) << 4) | (d[4] as u32 >> 4);
        let t = (((d[4] & 0xF) as u32) << 8) | d[5] as u32;
        let dir = self.dir(i);
        Some((
            i,
            (to_float(p, -self.p_max, self.p_max, 16) - self.offset(i)) * dir,
            to_float(v, -self.v_max, self.v_max, 12) * dir,
            to_float(t, -self.t_max, self.t_max, 12) * dir,
        ))
    }
}

/// 进 MIT 模式、出 MIT 模式的两条特殊命令。
const ENTER: [u8; 8] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFC];
const EXIT: [u8; 8] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFD];

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CanFrame {
    id: u32,
    len: u8,
    _pad: [u8; 3],
    data: [u8; 8],
}

#[repr(C)]
struct SockaddrCan {
    family: u16,
    ifindex: i32,
    _addr: [u8; 16],
}

pub struct Can {
    fd: i32,
    cfg: CanCfg,
}

impl Can {
    pub fn open(ifname: &str, cfg: CanCfg) -> io::Result<Can> {
        let name = std::ffi::CString::new(ifname).map_err(|_| io::Error::other("bad interface name"))?;
        // SAFETY: 都是普通的系统调用，参数是这里建的、活着的值。
        unsafe {
            let ifindex = libc::if_nametoindex(name.as_ptr());
            if ifindex == 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = libc::socket(libc::PF_CAN, libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 1 /* CAN_RAW */);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let addr = SockaddrCan { family: libc::AF_CAN as u16, ifindex: ifindex as i32, _addr: [0; 16] };
            if libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<SockaddrCan>() as u32) < 0 {
                let e = io::Error::last_os_error();
                libc::close(fd);
                return Err(e);
            }
            let can = Can { fd, cfg };
            for id in can.cfg.ids.clone() {
                can.write(id, &ENTER);
            }
            Ok(can)
        }
    }

    fn write(&self, id: u32, data: &[u8; 8]) {
        let f = CanFrame { id, len: 8, _pad: [0; 3], data: *data };
        // SAFETY: f 是一帧 can_frame 的布局，大小 16 字节。
        unsafe {
            libc::write(self.fd, &f as *const _ as *const libc::c_void, std::mem::size_of::<CanFrame>());
        }
    }
}

impl Motors for Can {
    fn send(&mut self, cmds: &[Cmd]) {
        for (i, c) in cmds.iter().enumerate().take(self.cfg.ids.len()) {
            let d = self.cfg.encode(i, c);
            self.write(self.cfg.ids[i], &d);
        }
    }

    fn recv(&mut self, s: &mut Sensed) -> bool {
        let mut got = false;
        loop {
            let mut f = CanFrame::default();
            // SAFETY: 读进一个 16 字节的 can_frame。
            let n = unsafe { libc::read(self.fd, &mut f as *mut _ as *mut libc::c_void, std::mem::size_of::<CanFrame>()) };
            if n != std::mem::size_of::<CanFrame>() as isize {
                return got;
            }
            if let Some((i, q, dq, tau)) = self.cfg.decode(&f.data) {
                s.joints[i] = crate::control::Joint { q, dq, tau };
                got = true;
            }
        }
    }
}

impl Drop for Can {
    fn drop(&mut self) {
        for id in self.cfg.ids.clone() {
            self.write(id, &EXIT);
        }
        // SAFETY: fd 是 open 时开的。
        unsafe {
            libc::close(self.fd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_round_trip() {
        let cmds = [Cmd { q: 0.5, dq: 0.0, kp: 40.0, kd: 1.0, tau: 0.0 }; 3];
        let mut buf = [0u8; SIM_CMD];
        assert_eq!(encode_sim(&cmds, &mut buf), 3 + 3 * 20);
        // 仿真的回话。
        let mut st = vec![b'Q', b'S', 2];
        for x in [0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 9.8, 0.5, 0.0, 0.0] {
            st.extend_from_slice(&x.to_le_bytes());
        }
        let mut s = Sensed::default();
        assert!(decode_sim(&st, &mut s));
        assert_eq!(s.joints[1].q, 0.4);
        assert_eq!(s.imu.acc[2], 9.8);
        assert_eq!(s.imu.lin_vel[0], 0.5);
        assert!(!decode_sim(&st[..st.len() - 1], &mut s));
    }

    fn cfg() -> CanCfg {
        CanCfg { ids: vec![1, 2], p_max: 12.5, v_max: 45.0, t_max: 18.0, kp_max: 500.0, kd_max: 5.0, dir: vec![1.0, -1.0], offset: vec![0.0, 0.3] }
    }

    #[test]
    fn mit_zero_is_the_middle() {
        let d = cfg().encode(0, &Cmd::default());
        // 角度 0 在 16 位的正中，转速、力 0 在 12 位的正中，增益 0 是 0。
        assert_eq!(&d[..2], &[0x80, 0x00]);
        assert_eq!((d[2], d[3] >> 4), (0x80, 0));
        assert_eq!((d[3] & 0xF, d[4], d[5]), (0, 0, 0));
        assert_eq!((d[6] & 0xF, d[7]), (0x8, 0x00));
    }

    #[test]
    fn mit_reply_round_trips_with_dir_and_offset() {
        let c = cfg();
        // 电机 2 报：角度 1.0（电机的读数），转速 0，力 0。
        let p = to_uint(1.0, -12.5, 12.5, 16);
        let v = to_uint(0.0, -45.0, 45.0, 12);
        let t = to_uint(0.0, -18.0, 18.0, 12);
        let d = [2, (p >> 8) as u8, p as u8, (v >> 4) as u8, (((v & 0xF) << 4) | (t >> 8)) as u8, t as u8, 0, 0];
        let (i, q, _, _) = c.decode(&d).unwrap();
        assert_eq!(i, 1);
        assert!((q - (-(1.0 - 0.3))).abs() < 1e-3, "{q}");
        assert!(c.decode(&[9, 0, 0, 0, 0, 0, 0, 0]).is_none());
    }
}
