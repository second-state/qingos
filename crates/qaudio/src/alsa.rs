//! ALSA PCM，直接走内核的 ioctl，不要 libasound。相当于 tinyalsa 的 Rust 版，只做我们要的：
//! 16 位交错，一个采样率，一个声道数，阻塞读写。
//!
//! 结构体布局照着内核的 sound/asound.h（x86_64 和 aarch64 一样）。

use anyhow::{anyhow, bail, Context, Result};
use std::fs::{File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::Path;

// --- ioctl 号（sound/asound.h） ---
const IOCTL_PVERSION: libc::c_ulong = 0x8004_4100;
const IOCTL_HW_PARAMS: libc::c_ulong = 0xc260_4111;
const IOCTL_SW_PARAMS: libc::c_ulong = 0xc088_4113;
const IOCTL_PREPARE: libc::c_ulong = 0x4140;
const IOCTL_START: libc::c_ulong = 0x4142;
const IOCTL_DROP: libc::c_ulong = 0x4143;
const IOCTL_DRAIN: libc::c_ulong = 0x4144;
const IOCTL_WRITEI_FRAMES: libc::c_ulong = 0x4018_4150;
const IOCTL_READI_FRAMES: libc::c_ulong = 0x8018_4151;

// --- 参数编号 ---
const PARAM_ACCESS: usize = 0;
const PARAM_FORMAT: usize = 1;
const PARAM_SUBFORMAT: usize = 2;
const PARAM_FIRST_INTERVAL: usize = 8;
const PARAM_CHANNELS: usize = 10;
const PARAM_RATE: usize = 11;
const PARAM_PERIOD_SIZE: usize = 13;
const PARAM_PERIODS: usize = 15;
const PARAM_BUFFER_SIZE: usize = 17;

const ACCESS_RW_INTERLEAVED: u32 = 3;
const FORMAT_S16_LE: u32 = 2;
const SUBFORMAT_STD: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct Mask {
    bits: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Interval {
    min: u32,
    max: u32,
    /// openmin:1 openmax:1 integer:1 empty:1
    flags: u32,
}

#[repr(C)]
struct HwParams {
    flags: u32,
    masks: [Mask; 3],
    mres: [Mask; 5],
    intervals: [Interval; 12],
    ires: [Interval; 9],
    rmask: u32,
    cmask: u32,
    info: u32,
    msbits: u32,
    rate_num: u32,
    rate_den: u32,
    fifo_size: u64,
    reserved: [u8; 64],
}

#[repr(C)]
struct SwParams {
    tstamp_mode: i32,
    period_step: u32,
    sleep_min: u32,
    avail_min: u64,
    xfer_align: u64,
    start_threshold: u64,
    stop_threshold: u64,
    silence_threshold: u64,
    silence_size: u64,
    boundary: u64,
    proto: u32,
    tstamp_type: u32,
    reserved: [u8; 56],
}

#[repr(C)]
struct Xferi {
    result: i64,
    buf: *mut libc::c_void,
    frames: u64,
}

const _: () = assert!(std::mem::size_of::<HwParams>() == 608);
const _: () = assert!(std::mem::size_of::<SwParams>() == 136);
const _: () = assert!(std::mem::size_of::<Xferi>() == 24);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Playback,
    Capture,
}

pub struct Pcm {
    file: File,
    dir: Direction,
    pub rate: u32,
    pub channels: u32,
    pub period_frames: u32,
    pub buffer_frames: u32,
}

impl Pcm {
    /// 打开 `/dev/snd/pcmC<card>D<dev><p|c>`，配成 S16_LE、`rate`、`channels`。
    pub fn open(card: u32, dev: u32, dir: Direction, rate: u32, channels: u32) -> Result<Self> {
        let path = format!(
            "/dev/snd/pcmC{card}D{dev}{}",
            if dir == Direction::Playback { 'p' } else { 'c' }
        );
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("cannot open {path}"))?;
        let fd = file.as_raw_fd();

        let mut version: i32 = 0;
        ioctl(
            fd,
            IOCTL_PVERSION,
            &mut version as *mut _ as *mut _,
            "get version",
        )?;

        // 硬件参数：全部先放开，再钉死我们要的。
        // SAFETY: 全零是合法的起点，下面逐字段填。
        let mut hw: HwParams = unsafe { std::mem::zeroed() };
        for m in hw.masks.iter_mut().chain(hw.mres.iter_mut()) {
            m.bits = [u32::MAX; 8];
        }
        for i in hw.intervals.iter_mut().chain(hw.ires.iter_mut()) {
            *i = Interval {
                min: 0,
                max: u32::MAX,
                flags: 0,
            };
        }
        hw.rmask = u32::MAX;
        set_mask(&mut hw, PARAM_ACCESS, ACCESS_RW_INTERLEAVED);
        set_mask(&mut hw, PARAM_FORMAT, FORMAT_S16_LE);
        set_mask(&mut hw, PARAM_SUBFORMAT, SUBFORMAT_STD);
        set_int(&mut hw, PARAM_CHANNELS, channels);
        set_int(&mut hw, PARAM_RATE, rate);
        set_min(&mut hw, PARAM_PERIOD_SIZE, rate / 50); // 20 ms
        set_int(&mut hw, PARAM_PERIODS, 4);
        ioctl(
            fd,
            IOCTL_HW_PARAMS,
            &mut hw as *mut _ as *mut _,
            "set hardware parameters",
        )?;
        let period_frames = get_int(&hw, PARAM_PERIOD_SIZE);
        let buffer_frames = get_int(&hw, PARAM_BUFFER_SIZE);
        let got_rate = get_int(&hw, PARAM_RATE);
        let got_ch = get_int(&hw, PARAM_CHANNELS);
        if got_rate != rate || got_ch != channels {
            bail!("{path} does not support {rate} Hz × {channels} channels (it gave {got_rate} × {got_ch})");
        }

        // SAFETY: 同上。
        let mut sw: SwParams = unsafe { std::mem::zeroed() };
        sw.period_step = 1;
        sw.avail_min = period_frames as u64;
        sw.xfer_align = 1;
        sw.start_threshold = if dir == Direction::Playback {
            period_frames as u64
        } else {
            1
        };
        sw.stop_threshold = buffer_frames as u64;
        sw.silence_threshold = 0;
        sw.silence_size = 0;
        sw.proto = version as u32;
        ioctl(
            fd,
            IOCTL_SW_PARAMS,
            &mut sw as *mut _ as *mut _,
            "set software parameters",
        )?;
        ioctl(fd, IOCTL_PREPARE, std::ptr::null_mut(), "prepare")?;

        Ok(Pcm {
            file,
            dir,
            rate,
            channels,
            period_frames,
            buffer_frames,
        })
    }

    /// 读一帧一帧的交错样本；返回读到的帧数。欠载就重新准备再读。
    pub fn read(&mut self, buf: &mut [i16]) -> Result<usize> {
        if self.dir != Direction::Capture {
            bail!("not a capture device");
        }
        let frames = (buf.len() / self.channels as usize) as u64;
        let mut retries = 0;
        loop {
            let mut x = Xferi {
                result: 0,
                buf: buf.as_mut_ptr() as *mut _,
                frames,
            };
            match ioctl(
                self.file.as_raw_fd(),
                IOCTL_READI_FRAMES,
                &mut x as *mut _ as *mut _,
                "read",
            ) {
                Ok(()) => return Ok(x.result as usize),
                Err(e) if needs_prepare(&e) => {
                    // 欠载（xrun）、休眠醒来：准备好再来。一直不行就报错，由调用处重开：有的录音端一读就错。
                    retries += 1;
                    if retries > 3 {
                        return Err(e);
                    }
                    ioctl(
                        self.file.as_raw_fd(),
                        IOCTL_PREPARE,
                        std::ptr::null_mut(),
                        "prepare again",
                    )?;
                    ioctl(
                        self.file.as_raw_fd(),
                        IOCTL_START,
                        std::ptr::null_mut(),
                        "start again",
                    )
                    .ok();
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn start(&mut self) -> Result<()> {
        ioctl(
            self.file.as_raw_fd(),
            IOCTL_START,
            std::ptr::null_mut(),
            "start",
        )
    }

    /// 写交错样本，阻塞到写完。欠载就重新准备。整机睡过一次就报错（[`slept`]），要关掉重开。
    pub fn write(&mut self, buf: &[i16]) -> Result<()> {
        if self.dir != Direction::Playback {
            bail!("not a playback device");
        }
        let mut off = 0usize;
        let mut retries = 0;
        while off < buf.len() {
            let frames = ((buf.len() - off) / self.channels as usize) as u64;
            let mut x = Xferi {
                result: 0,
                buf: buf[off..].as_ptr() as *mut _,
                frames,
            };
            match ioctl(
                self.file.as_raw_fd(),
                IOCTL_WRITEI_FRAMES,
                &mut x as *mut _ as *mut _,
                "write",
            ) {
                Ok(()) => off += x.result as usize * self.channels as usize,
                // 欠载、流停了：准备好再写。
                Err(e) if needs_prepare(&e) && !slept(&e) => {
                    retries += 1;
                    if retries > 3 {
                        return Err(e);
                    }
                    self.prepare()?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// 放完缓冲区里的再返回，然后准备好下一段。
    pub fn drain(&mut self) -> Result<()> {
        let _ = ioctl(
            self.file.as_raw_fd(),
            IOCTL_DRAIN,
            std::ptr::null_mut(),
            "drain",
        );
        self.prepare()
    }

    /// 立刻停，丢掉没放的，准备好下一段。
    pub fn drop_pending(&mut self) -> Result<()> {
        let _ = ioctl(
            self.file.as_raw_fd(),
            IOCTL_DROP,
            std::ptr::null_mut(),
            "drop",
        );
        self.prepare()
    }

    /// 准备。流还在收尾（EBUSY）就等一会儿再试。
    fn prepare(&mut self) -> Result<()> {
        for _ in 0..20 {
            match ioctl(
                self.file.as_raw_fd(),
                IOCTL_PREPARE,
                std::ptr::null_mut(),
                "prepare",
            ) {
                Err(e) if errno(&e) == Some(libc::EBUSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                r => return r,
            }
        }
        bail!("ALSA stays busy")
    }
}

fn set_mask(hw: &mut HwParams, param: usize, bit: u32) {
    let m = &mut hw.masks[param];
    m.bits = [0; 8];
    m.bits[(bit / 32) as usize] |= 1 << (bit % 32);
}

fn set_int(hw: &mut HwParams, param: usize, v: u32) {
    let i = &mut hw.intervals[param - PARAM_FIRST_INTERVAL];
    i.min = v;
    i.max = v;
    i.flags = 0b100; // integer
}

fn set_min(hw: &mut HwParams, param: usize, v: u32) {
    hw.intervals[param - PARAM_FIRST_INTERVAL].min = v;
}

fn get_int(hw: &HwParams, param: usize) -> u32 {
    hw.intervals[param - PARAM_FIRST_INTERVAL].max
}

fn ioctl(fd: i32, req: libc::c_ulong, arg: *mut libc::c_void, what: &str) -> Result<()> {
    // SAFETY: req 和 arg 指向的结构体是配套的，由调用处保证。
    let r = unsafe { libc::ioctl(fd, req as _, arg) };
    if r < 0 {
        // 留着 io::Error：认是哪种错要看编号。文字不行，设备上是 musl，和开发机的 glibc 写得不一样。
        return Err(anyhow::Error::new(std::io::Error::last_os_error()).context(format!("ALSA {what}")));
    }
    Ok(())
}

/// Linux 的编号。macOS 的 libc 没有这一个，但这里在 Mac 上也要编得过。
const ESTRPIPE: i32 = 86;

fn errno(e: &anyhow::Error) -> Option<i32> {
    e.downcast_ref::<std::io::Error>()?.raw_os_error()
}

/// 重新准备就能接着用的错：欠载（EPIPE）、流停了（EIO，drain 之后会这样）、整机睡过一次（ESTRPIPE）。
fn needs_prepare(e: &anyhow::Error) -> bool {
    matches!(errno(e), Some(libc::EPIPE | libc::EIO | ESTRPIPE))
}

/// 整机睡过一次，流停在睡以前。放音不能只重新准备：rg34xxsp 上准备成功、写进去也收，但声音不走，
/// 过一会儿报 EIO，再准备又说忙（1.0.41 真机，声音四秒后才回来）。关掉重开就好。
/// 推断：内核睡前把 DMA 暂停了，只有关掉流才放开它。
pub fn slept(e: &anyhow::Error) -> bool {
    errno(e) == Some(ESTRPIPE)
}

/// 找第一块能采集 / 能播放的声卡：读 /proc/asound/pcm。返回 (card, dev)。
pub fn find(dir: Direction) -> Option<(u32, u32)> {
    let text = std::fs::read_to_string("/proc/asound/pcm").ok()?;
    let want = if dir == Direction::Capture {
        "capture"
    } else {
        "playback"
    };
    for line in text.lines() {
        // 形如 `00-00: virtio-snd ... : playback 1 : capture 1`
        if !line.contains(want) {
            continue;
        }
        let id = line.split(':').next()?;
        let (card, dev) = id.split_once('-')?;
        return Some((card.trim().parse().ok()?, dev.trim().parse().ok()?));
    }
    None
}

/// 解析配置里的设备写法：`auto`、`0,0`、`1,0`，或者用声卡的名字 `qatom,0`。
/// 卡号每次开机可能不一样（USB 声卡和板载声卡谁先出来不一定，2026-10-26 板子上两次开机就换了），名字不变。
/// 名字对应的声卡还没出来就返回 None，调用的地方会过一会儿再试。
pub fn parse_spec(spec: &str, dir: Direction) -> Option<(u32, u32)> {
    if spec == "auto" || spec.is_empty() {
        return find(dir);
    }
    let (c, d) = spec.split_once(',')?;
    let card = match c.trim().parse() {
        Ok(n) => n,
        Err(_) => card_by_name(&std::fs::read_to_string("/proc/asound/cards").ok()?, c.trim())?,
    };
    Some((card, d.trim().parse().ok()?))
}

/// 在 /proc/asound/cards 的内容里按名字找卡号。行形如 ` 1 [qatom          ]: USB-Audio - qatom`。
fn card_by_name(cards: &str, name: &str) -> Option<u32> {
    cards.lines().find_map(|l| {
        let (num, rest) = l.trim_start().split_once(' ')?;
        let id = rest.trim_start().strip_prefix('[')?.split(']').next()?.trim();
        (id == name).then(|| num.parse().ok()).flatten()
    })
}

pub fn exists() -> bool {
    Path::new("/dev/snd").exists()
}

// --- 混音器（/dev/snd/controlC<n>）：按名字设一个控件 ---
//
// 板载声卡（不是 USB 声卡）开机时通路是断的：要设一串控件，声音才从某个口出来。
// 设哪些由板子的 qing.toml 给（[audio] mixer），这里只按名字设，不认任何板子。

const CTL_IFACE_MIXER: i32 = 2;
const CTL_TYPE_BOOLEAN: i32 = 1;
const CTL_TYPE_INTEGER: i32 = 2;
const CTL_TYPE_ENUMERATED: i32 = 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct ElemId {
    numid: u32,
    iface: i32,
    device: u32,
    subdevice: u32,
    name: [u8; 44],
    index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ElemInfo {
    id: ElemId,
    ty: i32,
    access: u32,
    count: u32,
    owner: i32,
    /// 联合体：整数是 min、max、step（各 8 字节）；选项是 items、item、name[64]。
    value: [u64; 16],
    reserved: [u8; 64],
}

#[repr(C)]
struct ElemValue {
    id: ElemId,
    indirect: u32,
    /// 联合体：整数是 long[128]，选项是 u32[128]。
    value: [u64; 128],
    reserved: [u8; 128],
}

// 布局和 sound/asound.h 对得上（64 位）。
const _: () = assert!(std::mem::size_of::<ElemId>() == 64);
const _: () = assert!(std::mem::size_of::<ElemInfo>() == 272);
const _: () = assert!(std::mem::size_of::<ElemValue>() == 1224);

const fn iowr(nr: u64, size: usize) -> libc::c_ulong {
    ((3u64 << 30) | ((size as u64) << 16) | ((b'U' as u64) << 8) | nr) as libc::c_ulong
}
const IOCTL_CTL_ELEM_INFO: libc::c_ulong = iowr(0x11, std::mem::size_of::<ElemInfo>());
const IOCTL_CTL_ELEM_READ: libc::c_ulong = iowr(0x12, std::mem::size_of::<ElemValue>());
const IOCTL_CTL_ELEM_WRITE: libc::c_ulong = iowr(0x13, std::mem::size_of::<ElemValue>());

fn info_bytes(info: &ElemInfo) -> [u8; 128] {
    let mut b = [0u8; 128];
    for (i, w) in info.value.iter().enumerate() {
        b[i * 8..i * 8 + 8].copy_from_slice(&w.to_ne_bytes());
    }
    b
}

/// 设一个混音器控件：开关写 on/off（或 1/0），数值写数字，选项写选项的名字。每个声道都设成一样。
pub fn mixer_set(card: u32, name: &str, value: &str) -> Result<()> {
    let ctl = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/snd/controlC{card}"))
        .with_context(|| format!("cannot open the mixer of sound card {card}"))?;
    let fd = ctl.as_raw_fd();
    if name.len() >= 44 {
        bail!("the control name is too long: {name}");
    }
    let mut id = ElemId { numid: 0, iface: CTL_IFACE_MIXER, device: 0, subdevice: 0, name: [0; 44], index: 0 };
    id.name[..name.len()].copy_from_slice(name.as_bytes());
    let mut info = ElemInfo { id, ty: 0, access: 0, count: 0, owner: 0, value: [0; 16], reserved: [0; 64] };
    ioctl(fd, IOCTL_CTL_ELEM_INFO, &mut info as *mut _ as *mut libc::c_void, "find control").with_context(|| format!("no control \"{name}\""))?;
    let count = (info.count as usize).min(128);
    let mut v = ElemValue { id: info.id, indirect: 0, value: [0; 128], reserved: [0; 128] };
    match info.ty {
        CTL_TYPE_BOOLEAN => {
            let on = match value {
                "1" | "on" | "true" => 1,
                "0" | "off" | "false" => 0,
                _ => bail!("\"{name}\" is a switch and does not accept \"{value}\""),
            };
            v.value[..count].fill(on);
        }
        CTL_TYPE_INTEGER => {
            let n: i64 = value.parse().with_context(|| format!("\"{name}\" needs a number and does not accept \"{value}\""))?;
            let b = info_bytes(&info);
            let min = i64::from_ne_bytes(b[0..8].try_into().unwrap());
            let max = i64::from_ne_bytes(b[8..16].try_into().unwrap());
            if n < min || n > max {
                bail!("\"{name}\" must be {min} to {max}, not {n}");
            }
            v.value[..count].fill(n as u64);
        }
        CTL_TYPE_ENUMERATED => {
            let items = u32::from_ne_bytes(info_bytes(&info)[0..4].try_into().unwrap());
            let mut found = None;
            for i in 0..items {
                let mut q = info;
                // 问第 i 个选项叫什么：item 在联合体的第 4 字节起。
                q.value[0] = (q.value[0] & 0xffff_ffff) | ((i as u64) << 32);
                ioctl(fd, IOCTL_CTL_ELEM_INFO, &mut q as *mut _ as *mut libc::c_void, "get options")?;
                let b = info_bytes(&q);
                let raw = &b[8..72];
                let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                if &raw[..end] == value.as_bytes() {
                    found = Some(i);
                    break;
                }
            }
            let i = found.ok_or_else(|| anyhow!("\"{name}\" has no option \"{value}\""))?;
            // 选项的值是 u32 数组，和整数共用一块地方。
            for ch in 0..count {
                let w = &mut v.value[ch / 2];
                let shift = (ch % 2) * 32;
                *w = (*w & !(0xffff_ffffu64 << shift)) | ((i as u64) << shift);
            }
        }
        other => bail!("\"{name}\" has type {other}, which is not supported"),
    }
    ioctl(fd, IOCTL_CTL_ELEM_WRITE, &mut v as *mut _ as *mut libc::c_void, "set control").with_context(|| format!("cannot set \"{name}\""))?;
    Ok(())
}

/// 列出声卡的混音器控件和现在的值，一行一个：`名字 = 值`（数值带范围）。控件多于 `max` 个就不列（板载声卡有几百个）。
/// USB 声卡没声音时看它：音量是不是被设到最低、是不是静音了。
pub fn mixer_list(card: u32, max: usize) -> Result<Vec<String>> {
    let ctl = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/snd/controlC{card}"))
        .with_context(|| format!("cannot open the mixer of sound card {card}"))?;
    let fd = ctl.as_raw_fd();
    let mut out = Vec::new();
    // 编号从 1 起，一般连着；连着几个没有就当完了。
    let mut misses = 0;
    for numid in 1u32.. {
        if misses >= 4 {
            break;
        }
        if out.len() > max {
            return Ok(vec![format!("(more than {max} controls, not listed)")]);
        }
        let id = ElemId { numid, iface: 0, device: 0, subdevice: 0, name: [0; 44], index: 0 };
        let mut info = ElemInfo { id, ty: 0, access: 0, count: 0, owner: 0, value: [0; 16], reserved: [0; 64] };
        if ioctl(fd, IOCTL_CTL_ELEM_INFO, &mut info as *mut _ as *mut libc::c_void, "find control").is_err() {
            misses += 1;
            continue;
        }
        misses = 0;
        let end = info.id.name.iter().position(|&c| c == 0).unwrap_or(44);
        let name = String::from_utf8_lossy(&info.id.name[..end]).to_string();
        let mut v = ElemValue { id: info.id, indirect: 0, value: [0; 128], reserved: [0; 128] };
        let count = (info.count as usize).min(8);
        let value = if ioctl(fd, IOCTL_CTL_ELEM_READ, &mut v as *mut _ as *mut libc::c_void, "read control").is_err() {
            "cannot read".to_string()
        } else {
            match info.ty {
                CTL_TYPE_BOOLEAN => v.value[..count].iter().map(|&x| if x != 0 { "on" } else { "off" }).collect::<Vec<_>>().join(","),
                CTL_TYPE_INTEGER => {
                    let b = info_bytes(&info);
                    let (min, max) = (i64::from_ne_bytes(b[0..8].try_into().unwrap()), i64::from_ne_bytes(b[8..16].try_into().unwrap()));
                    let vals: Vec<String> = v.value[..count].iter().map(|&x| (x as i64).to_string()).collect();
                    format!("{} ({min} to {max})", vals.join(","))
                }
                CTL_TYPE_ENUMERATED => (0..count).map(|ch| ((v.value[ch / 2] >> ((ch % 2) * 32)) & 0xffff_ffff).to_string()).collect::<Vec<_>>().join(","),
                other => format!("type {other}"),
            }
        };
        out.push(format!("{name} = {value}"));
    }
    Ok(out)
}

/// 混音器打得开没有（声卡出来了，设备文件也交给了我们）。
pub fn mixer_ready(card: u32) -> bool {
    OpenOptions::new().read(true).write(true).open(format!("/dev/snd/controlC{card}")).is_ok()
}

/// `名字=值` → (名字, 值)。名字里没有等号，值里可以有空格。
pub fn parse_mixer(s: &str) -> Option<(&str, &str)> {
    let (k, v) = s.split_once('=')?;
    let (k, v) = (k.trim(), v.trim());
    (!k.is_empty() && !v.is_empty()).then_some((k, v))
}

#[cfg(test)]
mod mixer_tests {
    use super::*;

    #[test]
    fn card_names_are_looked_up_in_proc_cards() {
        let cards = " 0 [ArduinoImolaHPH]: qcm2290 - Arduino-Imola-HPH-LOUT\n                      Arduino-Imola-1.0\n 1 [qatom          ]: USB-Audio - qatom\n                      Qing qatom at usb-xhci-hcd.1.auto-1.4, full speed\n";
        assert_eq!(super::card_by_name(cards, "qatom"), Some(1));
        assert_eq!(super::card_by_name(cards, "ArduinoImolaHPH"), Some(0));
        assert_eq!(super::card_by_name(cards, "qa"), None);
        assert_eq!(super::parse_spec("2,1", super::Direction::Playback), Some((2, 1)));
    }

    #[test]
    fn mixer_lines() {
        assert_eq!(parse_mixer("RX_CODEC_DMA_RX_0 Audio Mixer MultiMedia2=1"), Some(("RX_CODEC_DMA_RX_0 Audio Mixer MultiMedia2", "1")));
        assert_eq!(parse_mixer("RX_HPH PWR Mode = LOHIFI"), Some(("RX_HPH PWR Mode", "LOHIFI")));
        assert_eq!(parse_mixer("HPHL Switch"), None);
        assert_eq!(parse_mixer("=1"), None);
    }

    /// 按编号认，不按文字：musl 写「I/O error」，glibc 写「Input/output error」。
    #[test]
    fn errors_that_a_prepare_repairs() {
        let e = |n| anyhow::Error::new(std::io::Error::from_raw_os_error(n)).context("ALSA write");
        for n in [libc::EPIPE, libc::EIO, ESTRPIPE] {
            assert!(needs_prepare(&e(n)), "{n}");
        }
        assert!(slept(&e(ESTRPIPE)) && !slept(&e(libc::EPIPE)) && !slept(&e(libc::EIO)));
        assert!(!needs_prepare(&e(libc::ENODEV)), "USB 声卡拔了：要重开");
        assert!(!needs_prepare(&anyhow!("other")));
        assert_eq!(errno(&e(libc::EBUSY)), Some(libc::EBUSY));
    }
}
