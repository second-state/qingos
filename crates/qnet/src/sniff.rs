//! 加入热点时旁边开一块监听网卡，录下芯片收到、发出的无线帧，写进日志。只在开发者模式下用。
//!
//! 起因：2026-12-28 dragon 的 iPhone 热点上连着 iPad 时，掌机关联成功，却等不到握手的第 1 帧。
//! 上面几层只看得到「没有」。这里看得到：热点发了没有、发给谁、信标里说没说替我们存着帧。
//! 只写帧头、信标和关联帧里的元素，不写数据帧的内容。别的设备的地址不写，只数有几帧。
//!
//! 怎么拆在前面，不碰 socket，开发机上能测；开网卡、收帧在 [`Tap`]，只在 Linux 上。

/// 监听网卡的名字。找网卡的地方（`first_wireless`、`first_interface`）要跳过它。
pub const NAME: &str = "qtap0";

/// 日志里最多列几帧。
const LINES: usize = 60;

/// 录到的一帧：（开始录以后多少毫秒，带 radiotap 头的帧）。
pub type Frame = (u128, Vec<u8>);

/// radiotap 头里要的几样。
#[derive(Debug, Default, PartialEq)]
struct Radio {
    /// 头有多长，后面是 802.11 帧。
    len: usize,
    fcs: bool,
    bad_fcs: bool,
    rate: String,
    dbm: Option<i8>,
    /// 我们发的帧：Some(热点回执了没有)。
    sent: Option<bool>,
}

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|d| u16::from_le_bytes([d[0], d[1]]))
}

/// radiotap 每一位的（对齐，长度），从第 0 位起（radiotap.org）。后面的用不到。
const FIELDS: [(usize, usize); 22] = [
    (8, 8), (1, 1), (1, 1), (2, 4), (2, 2), (1, 1), (1, 1), (2, 2), (2, 2), (2, 2), (1, 1), (1, 1), (1, 1), (1, 1), (2, 2), (2, 2), (1, 1), (1, 1), (4, 8), (1, 3), (4, 8), (2, 12),
];

fn radio(b: &[u8]) -> Option<Radio> {
    let word = |at: usize| b.get(at..at + 4).map(|d| u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
    let mut r = Radio { len: u16le(b, 2)? as usize, ..Default::default() };
    let present = word(4)?;
    let mut at = 8;
    let mut last = present;
    while last & (1 << 31) != 0 {
        last = word(at)?;
        at += 4;
    }
    for (bit, (align, size)) in FIELDS.iter().enumerate() {
        if present & (1 << bit) == 0 {
            continue;
        }
        at = at.next_multiple_of(*align);
        let f = b.get(at..at + size)?;
        match bit {
            1 => {
                r.fcs = f[0] & 0x10 != 0;
                r.bad_fcs = f[0] & 0x40 != 0;
            }
            2 => r.rate = format!("{}.{} Mb/s", f[0] / 2, (f[0] % 2) * 5),
            5 => r.dbm = Some(f[0] as i8),
            // TX flags：第 0 位是重发到头也没有回执。
            15 => r.sent = Some(f[0] & 1 == 0),
            19 => r.rate = format!("HT MCS {}", f[2]),
            21 => r.rate = format!("VHT MCS {}", f[4] >> 4),
            _ => {}
        }
        at += size;
    }
    (r.len <= b.len()).then_some(r)
}

/// 元素一个个拆开：（编号，内容）。
fn elements(mut b: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 2 && b.len() >= 2 + b[1] as usize {
        out.push((b[0], &b[2..2 + b[1] as usize]));
        b = &b[2 + b[1] as usize..];
    }
    out
}

fn elements_text(b: &[u8]) -> String {
    // 0 是热点的名字，日志里已经有了。
    elements(b).iter().filter(|(id, _)| *id != 0).map(|(id, d)| format!("{id}:{}", d.iter().map(|x| format!("{x:02x}")).collect::<String>())).collect::<Vec<_>>().join(" ")
}

/// 信标的 TIM（元素 5）里，`aid` 那一位是不是 1：热点替它存着帧，等它来取。
fn waiting(tim: &[u8], aid: u16) -> bool {
    // DTIM count、DTIM period、bitmap control（第 1 到 7 位是从第几个字节起，单位两个字节）、位图。
    let Some(ctl) = tim.get(2) else { return false };
    let first = (ctl & 0xfe) as usize;
    let byte = (aid / 8) as usize;
    byte >= first && tim.get(3 + byte - first).is_some_and(|b| b & (1 << (aid % 8)) != 0)
}

fn kind(fc0: u8) -> String {
    match fc0 & 0xfc {
        0x00 => "association request".into(),
        0x10 => "association response".into(),
        0x20 => "reassociation request".into(),
        0x30 => "reassociation response".into(),
        0x40 => "probe request".into(),
        0x50 => "probe response".into(),
        0xa0 => "disassociation".into(),
        0xb0 => "authentication".into(),
        0xc0 => "deauthentication".into(),
        0xd0 => "action".into(),
        0x84 => "block ack request".into(),
        0x94 => "block ack".into(),
        0xa4 => "PS-Poll".into(),
        0xb4 => "RTS".into(),
        0xc4 => "CTS".into(),
        0xd4 => "ACK".into(),
        0x08 => "data".into(),
        0x48 => "null data".into(),
        0x88 => "QoS data".into(),
        0xc8 => "QoS null data".into(),
        x => format!("frame {x:#04x}"),
    }
}

/// 数据帧里是不是握手帧：是就给 EAPOL‑Key 的 key info（不是 Key 帧给 0）。
fn eapol(f: &[u8], qos: bool) -> Option<u16> {
    let b = f.get(if qos { 26 } else { 24 }..)?;
    // LLC/SNAP，类型 888E。
    if b.get(..8)? != [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e] {
        return None;
    }
    let e = &b[8..];
    Some(if e.get(1) == Some(&3) { e.get(5..7).map(|d| u16::from_be_bytes([d[0], d[1]])).unwrap_or(0) } else { 0 })
}

/// 录到的帧写成日志。
pub fn report(frames: &[Frame], me: &[u8; 6], ap: &[u8; 6]) -> Vec<String> {
    let mut out = Vec::new();
    let (mut beacons, mut kept, mut to_others, mut from_others, mut bad, mut hidden) = (0, 0, 0, 0, 0, 0);
    let mut aid = None;
    let mut first_kept = None;
    let mut beacon = None;
    for (ms, raw) in frames {
        let Some(r) = radio(raw) else { continue };
        if r.bad_fcs {
            bad += 1;
            continue;
        }
        let mut f = &raw[r.len..];
        if r.fcs && f.len() >= 4 {
            f = &f[..f.len() - 4];
        }
        if f.len() < 10 {
            continue;
        }
        let to = &f[4..10];
        // 回执和 CTS 只有收的一头。
        let from = f.get(10..16);
        let ours = from == Some(me);
        if !ours && to != me && from != Some(ap) {
            if to == ap {
                from_others += 1;
            }
            continue;
        }
        if f[0] == 0x80 {
            if from != Some(ap) {
                continue;
            }
            beacons += 1;
            let ies = f.get(36..).unwrap_or(&[]);
            if beacon.is_none() {
                beacon = Some(elements_text(ies));
            }
            if let (Some(aid), Some((_, tim))) = (aid, elements(ies).iter().find(|(id, _)| *id == 5)) {
                if waiting(tim, aid) {
                    kept += 1;
                    first_kept.get_or_insert(*ms);
                }
            }
            continue;
        }
        let group = to[0] & 1 != 0;
        if !ours && to != me && !group {
            to_others += 1;
            continue;
        }
        let mut line = format!("+{ms} ms {}: {}", if ours { "sent" } else if group { "to everyone" } else { "to us" }, kind(f[0]));
        let mut add = |s: String| {
            line.push_str(", ");
            line.push_str(&s);
        };
        for (bit, name) in [(0x08, "retry"), (0x10, "power save"), (0x20, "more data"), (0x40, "encrypted")] {
            if f[1] & bit != 0 {
                add(name.into());
            }
        }
        let data = f[0] & 0x0c == 0x08;
        if f[0] & 0x0c != 0x04 {
            if let Some(seq) = u16le(f, 22) {
                add(format!("seq {}", seq >> 4));
            }
        }
        if !r.rate.is_empty() {
            add(r.rate.clone());
        }
        if let Some(d) = r.dbm.filter(|_| !ours) {
            add(format!("{d} dBm"));
        }
        match r.sent.filter(|_| ours) {
            Some(true) => add("acknowledged".into()),
            Some(false) => add("not acknowledged".into()),
            None => {}
        }
        if data && f[1] & 0x40 == 0 {
            if let Some(info) = eapol(f, f[0] & 0x80 != 0) {
                add(format!("EAPOL, key info {info:#06x}"));
            }
        }
        match f[0] {
            0x00 => add(format!("elements {}", elements_text(f.get(28..).unwrap_or(&[])))),
            0x10 => {
                aid = u16le(f, 28).map(|a| a & 0x3fff);
                add(format!("status {}, aid {}, elements {}", u16le(f, 26).unwrap_or(0), aid.unwrap_or(0), elements_text(f.get(30..).unwrap_or(&[]))));
            }
            0xa0 | 0xc0 => add(format!("reason {}", u16le(f, 24).unwrap_or(0))),
            0xd0 => add(format!("category {}, code {}", f.get(24).unwrap_or(&0), f.get(25).unwrap_or(&0))),
            _ => {}
        }
        if out.len() < LINES {
            out.push(line);
        } else {
            hidden += 1;
        }
    }
    if hidden > 0 {
        out.push(format!("{hidden} more frames not listed"));
    }
    out.push(format!("access point beacon elements: {}", beacon.unwrap_or_else(|| "no beacon".into())));
    out.push(format!(
        "{beacons} beacons, {kept} of them say that frames wait for us{}; {to_others} frames to other devices, {from_others} from them, {bad} damaged frames",
        first_kept.map(|ms| format!(" (first at +{ms} ms)")).unwrap_or_default()
    ));
    out
}

#[cfg(target_os = "linux")]
pub use tap::Tap;

#[cfg(target_os = "linux")]
mod tap {
    use super::*;
    use crate::{ifconfig, wifi, wifi::Radio};
    use anyhow::{Context, Result};
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
    use std::time::Instant;

    /// 最多留几帧：信道忙时也不能占太多内存。
    const FRAMES: usize = 4000;
    /// 一帧最多留多少字节：够放下信标和关联帧。
    const BYTES: usize = 700;

    /// 正在录。停下、或者丢掉它，监听网卡就删掉。
    pub struct Tap {
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<Vec<Frame>>>,
        idx: u32,
    }

    impl Tap {
        /// 开发者模式下，照 `radio` 在 `idx` 这块网卡旁边开监听网卡。开不了只写日志，不耽误连网。
        pub(crate) fn start(idx: u32, radio: Radio) -> Option<Tap> {
            if radio == Radio::Quiet || std::env::var("QING_DEV").as_deref() != Ok("1") {
                return None;
            }
            Tap::open(idx, radio == Radio::Recorded).map_err(|e| eprintln!("[wifi-tap] cannot record the radio: {e:#}")).ok()
        }

        fn open(idx: u32, record: bool) -> Result<Tap> {
            let mut s = wifi::nl::Nl80211::open()?;
            // 上次没删掉的。
            if let Ok(old) = wifi::ifindex(NAME) {
                s.del_interface(old)?;
            }
            s.new_monitor(idx, NAME, record)?;
            let idx = wifi::ifindex(NAME)?;
            // 从这里起，出错也要删掉网卡：交给 Drop。
            let mut tap = Tap { stop: Arc::new(AtomicBool::new(false)), thread: None, idx };
            ifconfig::up(NAME)?;
            if !record {
                return Ok(tap);
            }
            let fd = socket(idx)?;
            let stop = tap.stop.clone();
            let began = Instant::now();
            tap.thread = Some(std::thread::Builder::new().name("wifi-tap".into()).spawn(move || {
                let mut got = Vec::new();
                let mut buf = vec![0u8; 4096];
                while !stop.load(Ordering::SeqCst) && got.len() < FRAMES {
                    let mut pfd = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                    // 只等 10 毫秒：握手成了以后要马上装钥匙，不能等这里停下。
                    // SAFETY: pfd 和 buf 都是我们的，长度如实给。
                    if unsafe { libc::poll(&mut pfd, 1, 10) } <= 0 {
                        continue;
                    }
                    let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
                    if n <= 0 {
                        break;
                    }
                    got.push((began.elapsed().as_millis(), buf[..(n as usize).min(BYTES)].to_vec()));
                }
                got
            })?);
            Ok(tap)
        }

        /// 停下，录了的写进日志。
        pub fn finish(mut self, me: &[u8; 6], ap: &[u8; 6]) {
            self.stop.store(true, Ordering::SeqCst);
            let Some(frames) = self.thread.take().map(|t| t.join().unwrap_or_default()) else { return };
            report(&frames, me, ap).iter().for_each(|l| eprintln!("[wifi-tap] {l}"));
        }
    }

    impl Drop for Tap {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            if let Err(e) = wifi::nl::Nl80211::open().and_then(|mut s| s.del_interface(self.idx)) {
                eprintln!("[wifi-tap] cannot remove {NAME}: {e:#}");
            }
        }
    }

    fn socket(idx: u32) -> Result<OwnedFd> {
        let proto = (libc::ETH_P_ALL as u16).to_be();
        // SAFETY: 标准的 AF_PACKET socket，地址结构是我们填的。
        let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, proto as i32) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error()).context("cannot open the monitor socket");
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut addr: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
        addr.sll_family = libc::AF_PACKET as u16;
        addr.sll_protocol = proto;
        addr.sll_ifindex = idx as i32;
        let r = unsafe { libc::bind(fd.as_raw_fd(), &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as u32) };
        if r < 0 {
            return Err(std::io::Error::last_os_error()).context("cannot bind the monitor socket");
        }
        Ok(fd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const AP: [u8; 6] = [2, 0, 0, 0, 0, 2];
    const PAD: [u8; 6] = [2, 0, 0, 0, 0, 3];

    /// radiotap：flags、rate、channel、信号。
    fn rx(frame: Vec<u8>) -> Vec<u8> {
        let mut b = vec![0, 0, 15, 0, 0x2e, 0, 0, 0, 0x00, 12, 0x71, 0x16, 0x40, 0x01, (-43i8) as u8];
        b.extend(frame);
        b
    }

    fn head(fc: [u8; 2], to: [u8; 6], from: [u8; 6], seq: u16) -> Vec<u8> {
        let mut f = vec![fc[0], fc[1], 0, 0];
        f.extend(to);
        f.extend(from);
        f.extend(AP);
        f.extend((seq << 4).to_le_bytes());
        f
    }

    fn beacon(tim: &[u8]) -> Vec<u8> {
        let mut f = head([0x80, 0], [0xff; 6], AP, 1);
        f.extend([0; 12]);
        f.extend([5, tim.len() as u8]);
        f.extend(tim);
        rx(f)
    }

    #[test]
    fn a_waiting_bit_is_found_with_and_without_an_offset() {
        assert!(waiting(&[0, 1, 0, 0b100], 2));
        assert!(!waiting(&[0, 1, 0, 0b010], 2));
        // 从第 2 个字节起：aid 17 在第一个字节的第 1 位。
        assert!(waiting(&[0, 1, 2, 0b10], 17));
        assert!(!waiting(&[0, 1, 2, 0b10], 1));
        assert!(!waiting(&[0, 1], 1));
    }

    #[test]
    fn the_report_shows_who_got_what() {
        let mut resp = head([0x10, 0], ME, AP, 2);
        resp.extend([0x11, 0, 0, 0, 0x02, 0xc0, 1, 1, 0x82]);
        let mut m1 = head([0x88, 0x02], ME, AP, 0);
        m1.extend([0, 0, 0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e, 2, 3, 0, 95, 2, 0, 0x8a]);
        let frames = [
            (1, beacon(&[0, 1, 0, 0b100])),
            (5, rx(resp)),
            (9, rx(m1)),
            (50, beacon(&[0, 1, 0, 0b100])),
            (60, rx(head([0x88, 0x42], PAD, AP, 7))),
            (61, rx(head([0x88, 0x41], AP, PAD, 7))),
            (99, beacon(&[0, 1, 0, 0])),
        ];
        let r = report(&frames, &ME, &AP);
        assert_eq!(r[0], "+5 ms to us: association response, seq 2, 6.0 Mb/s, -43 dBm, status 0, aid 2, elements 1:82");
        assert_eq!(r[1], "+9 ms to us: QoS data, seq 0, 6.0 Mb/s, -43 dBm, EAPOL, key info 0x008a");
        assert_eq!(r[2], "access point beacon elements: 5:00010004");
        assert_eq!(r[3], "3 beacons, 1 of them say that frames wait for us (first at +50 ms); 1 frames to other devices, 1 from them, 0 damaged frames");
        assert_eq!(r.len(), 4);
    }

    #[test]
    fn short_or_broken_frames_do_not_panic() {
        let whole = beacon(&[0, 1, 0, 1]);
        for n in 0..whole.len() {
            report(&[(0, whole[..n].to_vec())], &ME, &AP);
        }
    }
}
