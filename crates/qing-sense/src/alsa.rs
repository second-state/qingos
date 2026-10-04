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
            .with_context(|| format!("打不开 {path}"))?;
        let fd = file.as_raw_fd();

        let mut version: i32 = 0;
        ioctl(
            fd,
            IOCTL_PVERSION,
            &mut version as *mut _ as *mut _,
            "问版本",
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
            "设硬件参数",
        )?;
        let period_frames = get_int(&hw, PARAM_PERIOD_SIZE);
        let buffer_frames = get_int(&hw, PARAM_BUFFER_SIZE);
        let got_rate = get_int(&hw, PARAM_RATE);
        let got_ch = get_int(&hw, PARAM_CHANNELS);
        if got_rate != rate || got_ch != channels {
            bail!("{path} 不支持 {rate} Hz × {channels} 声道（给的是 {got_rate} × {got_ch}）");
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
            "设软件参数",
        )?;
        ioctl(fd, IOCTL_PREPARE, std::ptr::null_mut(), "准备")?;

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
            bail!("不是采集设备");
        }
        let frames = (buf.len() / self.channels as usize) as u64;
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
                "读",
            ) {
                Ok(()) => return Ok(x.result as usize),
                Err(e)
                    if e.to_string().contains("Broken pipe")
                        || e.to_string().contains("Input/output error") =>
                {
                    // 欠载（xrun）：准备好再来。
                    ioctl(
                        self.file.as_raw_fd(),
                        IOCTL_PREPARE,
                        std::ptr::null_mut(),
                        "重新准备",
                    )?;
                    ioctl(
                        self.file.as_raw_fd(),
                        IOCTL_START,
                        std::ptr::null_mut(),
                        "重新开始",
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
            "开始",
        )
    }

    /// 写交错样本，阻塞到写完。欠载就重新准备。
    pub fn write(&mut self, buf: &[i16]) -> Result<()> {
        if self.dir != Direction::Playback {
            bail!("不是播放设备");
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
                "写",
            ) {
                Ok(()) => off += x.result as usize * self.channels as usize,
                // 欠载（EPIPE）或者流停了（EIO，drain 之后会这样）：准备好再写。
                Err(e)
                    if e.to_string().contains("Broken pipe")
                        || e.to_string().contains("Input/output error") =>
                {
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
            "放完",
        );
        self.prepare()
    }

    /// 立刻停，丢掉没放的，准备好下一段。
    pub fn drop_pending(&mut self) -> Result<()> {
        let _ = ioctl(
            self.file.as_raw_fd(),
            IOCTL_DROP,
            std::ptr::null_mut(),
            "停",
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
                "准备",
            ) {
                Err(e) if e.to_string().contains("resource busy") => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                r => return r,
            }
        }
        bail!("ALSA 一直忙")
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
        return Err(anyhow!("ALSA {what}：{}", std::io::Error::last_os_error()));
    }
    Ok(())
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

/// 解析配置里的设备写法：`auto`、`0,0`、`1,0`。
pub fn parse_spec(spec: &str, dir: Direction) -> Option<(u32, u32)> {
    if spec == "auto" || spec.is_empty() {
        return find(dir);
    }
    let (c, d) = spec.split_once(',')?;
    Some((c.trim().parse().ok()?, d.trim().parse().ok()?))
}

pub fn exists() -> bool {
    Path::new("/dev/snd").exists()
}
