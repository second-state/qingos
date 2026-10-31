//! 擎自己刷 STM32（ADR 0021）：用 MPU 的三根 GPIO 模拟 SWD，写 STM32U5 的闪存。
//!
//! UNO Q 上 MPU 的 TLMM gpio26 接 MCU 的 SWCLK，gpio25 接 SWDIO，gpio38 接复位（出厂系统里 openocd 也这么接）。
//! GPIO 走内核的字符设备（/dev/gpiochipN，v2 接口），不要 libgpiod。
//!
//! 刷的东西和 Arduino 的上传一样：loader 在 0x0800_0000，程序（`*.elf-zsk.bin`）在 0x0810_0000。
//! 先读回来比，一样就不写；不一样就擦了写，写完再读回来比。比完复位，往备份 SRAM 写一个数，loader 认它。
//!
//! 只认 TrustZone 关着（TZEN = 0）的芯片：开着的话非安全的闪存寄存器写不了，报错不刷。

use anyhow::{bail, Context, Result};
use std::time::{Duration, Instant};

/// 三根线。SWDIO 两头都会驱动：读之前换成输入，写之前换成输出。
pub trait Pins {
    fn clk(&mut self, high: bool) -> Result<()>;
    fn dio_out(&mut self, high: bool) -> Result<()>;
    fn dio_in(&mut self) -> Result<bool>;
    /// 拉住复位（低电平）或者放开。
    fn reset(&mut self, asserted: bool) -> Result<()>;
}

// ---- SWD 的一次传输（ADI v5）----

const ACK_OK: u32 = 1;
const ACK_WAIT: u32 = 2;

/// DP 的寄存器。
const DP_ABORT: u8 = 0x0;
const DP_IDR: u8 = 0x0;
const DP_CTRL: u8 = 0x4;
const DP_SELECT: u8 = 0x8;
const DP_RDBUFF: u8 = 0xC;
/// AP0（AHB-AP）的寄存器。
const AP_CSW: u8 = 0x0;
const AP_TAR: u8 = 0x4;
const AP_DRW: u8 = 0xC;
/// 32 位，地址每次加 4，调试访问。
const CSW: u32 = 0xA200_0012;

pub struct Swd<P: Pins> {
    p: P,
    /// 现在 SWDIO 是谁在驱动。
    driving: bool,
}

impl<P: Pins> Swd<P> {
    pub fn new(p: P) -> Self {
        Swd { p, driving: false }
    }

    pub fn into_pins(self) -> P {
        self.p
    }

    fn write_bits(&mut self, mut v: u64, n: u32) -> Result<()> {
        self.driving = true;
        for _ in 0..n {
            self.p.clk(false)?;
            self.p.dio_out(v & 1 == 1)?;
            self.p.clk(true)?;
            v >>= 1;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u32) -> Result<u64> {
        let mut v = 0u64;
        for i in 0..n {
            self.p.clk(false)?;
            if self.p.dio_in()? {
                v |= 1 << i;
            }
            self.p.clk(true)?;
        }
        self.driving = false;
        Ok(v)
    }

    /// 换方向的那一拍：谁都不驱动。
    fn turnaround(&mut self) -> Result<()> {
        self.p.clk(false)?;
        if self.driving {
            self.p.dio_in()?;
            self.driving = false;
        }
        self.p.clk(true)
    }

    /// 线复位，从 JTAG 换到 SWD，再复位，读 DPIDR。
    pub fn connect(&mut self) -> Result<u32> {
        self.write_bits(u64::MAX, 56)?;
        self.write_bits(0xE79E, 16)?;
        self.write_bits(u64::MAX, 56)?;
        self.write_bits(0, 8)?;
        let id = self.dp_read(DP_IDR)?;
        // 清掉以前的错，给调试和系统上电。
        self.dp_write(DP_ABORT, 0x1E)?;
        self.dp_write(DP_CTRL, 0x5000_0000)?;
        let t = Instant::now();
        while self.dp_read(DP_CTRL)? & 0xA000_0000 != 0xA000_0000 {
            if t.elapsed() > Duration::from_millis(200) {
                bail!("调试口没上电");
            }
        }
        self.dp_write(DP_SELECT, 0)?;
        self.ap_write(AP_CSW, CSW)?;
        Ok(id)
    }

    fn transfer(&mut self, ap: bool, read: bool, addr: u8, wdata: u32) -> Result<u32> {
        let a = (addr >> 2) & 3;
        let bits = [ap as u8, read as u8, a & 1, a >> 1];
        let parity = bits.iter().sum::<u8>() & 1;
        let req = 1 | (bits[0] << 1) | (bits[1] << 2) | (bits[2] << 3) | (bits[3] << 4) | (parity << 5) | (1 << 7);
        for _ in 0..100 {
            self.write_bits(req as u64, 8)?;
            self.turnaround()?;
            let ack = self.read_bits(3)? as u32;
            if ack == ACK_WAIT {
                self.turnaround()?;
                continue;
            }
            if ack != ACK_OK {
                self.turnaround()?;
                self.write_bits(0, 8)?;
                // 出错了：清掉 sticky 位，下一次还能用。
                self.dp_write(DP_ABORT, 0x1E).ok();
                bail!("SWD 没应答（ACK {ack:03b}）");
            }
            if read {
                let v = self.read_bits(33)?;
                self.turnaround()?;
                self.write_bits(0, 2)?;
                let data = v as u32;
                if (data.count_ones() & 1) as u64 != v >> 32 {
                    bail!("SWD 读到的校验不对");
                }
                return Ok(data);
            }
            self.turnaround()?;
            let parity = (wdata.count_ones() & 1) as u64;
            self.write_bits(wdata as u64 | parity << 32, 33)?;
            self.write_bits(0, 2)?;
            return Ok(0);
        }
        bail!("SWD 一直让等")
    }

    fn dp_read(&mut self, a: u8) -> Result<u32> {
        self.transfer(false, true, a, 0)
    }
    fn dp_write(&mut self, a: u8, v: u32) -> Result<()> {
        self.transfer(false, false, a, v).map(|_| ())
    }
    fn ap_write(&mut self, a: u8, v: u32) -> Result<()> {
        self.transfer(true, false, a, v).map(|_| ())
    }

    pub fn read32(&mut self, addr: u32) -> Result<u32> {
        self.ap_write(AP_TAR, addr)?;
        self.transfer(true, true, AP_DRW, 0)?; // AP 的读是延后的：值从 RDBUFF 拿
        self.dp_read(DP_RDBUFF)
    }

    pub fn write32(&mut self, addr: u32, v: u32) -> Result<()> {
        self.ap_write(AP_TAR, addr)?;
        self.ap_write(AP_DRW, v)
    }

    /// 连着读。地址自动加 4 只在 1 KB 以内保证，过界重写 TAR。
    pub fn read_block(&mut self, addr: u32, out: &mut [u32]) -> Result<()> {
        let mut i = 0;
        while i < out.len() {
            let a = addr + 4 * i as u32;
            let n = (((a | 0x3FF) + 1 - a) / 4).min((out.len() - i) as u32) as usize;
            self.ap_write(AP_TAR, a)?;
            self.transfer(true, true, AP_DRW, 0)?;
            for k in 0..n {
                out[i + k] = if k + 1 < n { self.transfer(true, true, AP_DRW, 0)? } else { self.dp_read(DP_RDBUFF)? };
            }
            i += n;
        }
        Ok(())
    }

    pub fn write_block(&mut self, addr: u32, data: &[u32]) -> Result<()> {
        let mut i = 0;
        while i < data.len() {
            let a = addr + 4 * i as u32;
            let n = (((a | 0x3FF) + 1 - a) / 4).min((data.len() - i) as u32) as usize;
            self.ap_write(AP_TAR, a)?;
            for k in 0..n {
                self.ap_write(AP_DRW, data[i + k])?;
            }
            i += n;
        }
        Ok(())
    }
}

// ---- STM32U5 ----

const DHCSR: u32 = 0xE000_EDF0;
const DEMCR: u32 = 0xE000_EDFC;
const FLASH: u32 = 0x4002_2000;
const NSKEYR: u32 = FLASH + 0x08;
const NSSR: u32 = FLASH + 0x20;
const NSCR: u32 = FLASH + 0x28;
const OPTR: u32 = FLASH + 0x40;
const SR_BSY: u32 = 1 << 16;
const SR_ERRORS: u32 = 0b1111_1010 | (1 << 13);
const CR_PG: u32 = 1;
const CR_PER: u32 = 1 << 1;
const CR_BKER: u32 = 1 << 11;
const CR_STRT: u32 = 1 << 16;
const CR_LOCK: u32 = 1 << 31;
const BASE: u32 = 0x0800_0000;
const BANK: u32 = 0x10_0000;
const PAGE: u32 = 0x2000;
/// loader 认的：刚刷过（Arduino 的 flash_sketch.cfg 也写这个）。地址是非安全的备份 SRAM。
const UPLOADED: (u32, u32) = (0x4003_6400, 0xCAFF_EEEE);

pub const LOADER_ADDR: u32 = BASE;
pub const SKETCH_ADDR: u32 = BASE + BANK;

/// 一块要刷的：地址和内容。
pub struct Image<'a> {
    pub addr: u32,
    pub data: &'a [u8],
}

fn words(b: &[u8]) -> Vec<u32> {
    // 补到 16 字节（一次写 128 位），补的是擦过的值 0xFF。
    let mut v = b.to_vec();
    v.resize(b.len().div_ceil(16) * 16, 0xFF);
    v.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect()
}

/// 结果：每一块刷了没有。
#[derive(Debug, PartialEq)]
pub struct Flashed {
    pub written: Vec<bool>,
}

/// 连上、停住、比、需要就擦了写，再复位跑起来。`note` 收进度（给日志）。
pub fn flash<P: Pins>(pins: P, images: &[Image], note: &mut dyn FnMut(&str)) -> Result<(Flashed, P)> {
    let mut s = Swd::new(pins);
    // 拉着复位连上，停在复位后的第一条指令：MCU 上跑的程序碰不到闪存。
    s.p.reset(true)?;
    std::thread::sleep(Duration::from_millis(10));
    let id = s.connect().context("连 MCU 的调试口")?;
    note(&format!("调试口连上了（DPIDR {id:08X}）"));
    s.write32(DHCSR, 0xA05F_0003)?;
    let demcr = s.read32(DEMCR)?;
    s.write32(DEMCR, demcr | 1)?;
    s.p.reset(false)?;
    std::thread::sleep(Duration::from_millis(10));
    let t = Instant::now();
    while s.read32(DHCSR)? & (1 << 17) == 0 {
        if t.elapsed() > Duration::from_millis(500) {
            bail!("MCU 停不住");
        }
    }
    if s.read32(OPTR)? & (1 << 31) != 0 {
        bail!("MCU 开着 TrustZone，擎不会刷");
    }

    let mut written = Vec::new();
    for img in images {
        let w = words(img.data);
        let mut now = vec![0u32; w.len()];
        s.read_block(img.addr, &mut now)?;
        if now == w {
            note(&format!("{:#010X} 上的 {} 字节和要刷的一样，不写", img.addr, img.data.len()));
            written.push(false);
            continue;
        }
        note(&format!("{:#010X}：擦了写 {} 字节", img.addr, img.data.len()));
        unlock(&mut s)?;
        let first = (img.addr - BASE) / PAGE;
        let last = (img.addr - BASE + 4 * w.len() as u32 - 1) / PAGE;
        for page in first..=last {
            let bank = if page >= BANK / PAGE { CR_BKER } else { 0 };
            let pnb = (page % (BANK / PAGE)) << 3;
            s.write32(NSCR, CR_PER | bank | pnb)?;
            s.write32(NSCR, CR_PER | bank | pnb | CR_STRT)?;
            wait(&mut s)?;
        }
        s.write32(NSCR, CR_PG)?;
        for (i, q) in w.chunks(4).enumerate() {
            s.write_block(img.addr + 16 * i as u32, q)?;
            if i % 64 == 63 {
                wait(&mut s)?;
            }
        }
        wait(&mut s)?;
        s.write32(NSCR, CR_LOCK)?;
        s.read_block(img.addr, &mut now)?;
        if now != w {
            bail!("{:#010X} 写完读回来不一样", img.addr);
        }
        written.push(true);
    }

    // 复位，跑起来；loader 起来以后告诉它刚刷过。
    let demcr = s.read32(DEMCR)?;
    s.write32(DEMCR, demcr & !1)?;
    s.write32(DHCSR, 0xA05F_0000)?;
    s.p.reset(true)?;
    std::thread::sleep(Duration::from_millis(10));
    s.p.reset(false)?;
    std::thread::sleep(Duration::from_millis(100));
    s.connect()?;
    s.write32(UPLOADED.0, UPLOADED.1)?;
    note("MCU 复位了，跑起来了");
    Ok((Flashed { written }, s.into_pins()))
}

fn unlock<P: Pins>(s: &mut Swd<P>) -> Result<()> {
    if s.read32(NSCR)? & CR_LOCK != 0 {
        s.write32(NSKEYR, 0x4567_0123)?;
        s.write32(NSKEYR, 0xCDEF_89AB)?;
        if s.read32(NSCR)? & CR_LOCK != 0 {
            bail!("闪存解不开锁");
        }
    }
    // 清掉以前留下的错。
    s.write32(NSSR, SR_ERRORS)
}

fn wait<P: Pins>(s: &mut Swd<P>) -> Result<()> {
    let t = Instant::now();
    loop {
        let sr = s.read32(NSSR)?;
        if sr & SR_ERRORS != 0 {
            bail!("闪存报错（NSSR {sr:08X}）");
        }
        if sr & SR_BSY == 0 {
            return Ok(());
        }
        if t.elapsed() > Duration::from_secs(2) {
            bail!("闪存一直忙");
        }
    }
}

/// 开机时调：固件（和同一目录的 loader.bin）跟上次刷的（`record`，状态盘上一份拷贝）一样就什么都不做，
/// 不一样就连上 MCU 比、刷，刷完记下来。回 true 是真的连过 MCU。
#[cfg(target_os = "linux")]
pub fn sync(spec: &str, firmware: &std::path::Path, record: &std::path::Path, note: &mut dyn FnMut(&str)) -> Result<bool> {
    let fw = std::fs::read(firmware).with_context(|| format!("读不了 {}", firmware.display()))?;
    let loader = std::fs::read(firmware.with_file_name("loader.bin")).ok();
    let mut both = fw.clone();
    both.extend(loader.as_deref().unwrap_or_default());
    if std::fs::read(record).ok().as_deref() == Some(&both[..]) {
        return Ok(false);
    }
    let mut images = Vec::new();
    if let Some(l) = &loader {
        images.push(Image { addr: LOADER_ADDR, data: l });
    }
    images.push(Image { addr: SKETCH_ADDR, data: &fw });
    let t = Instant::now();
    let (r, _) = flash(gpio::open(spec)?, &images, note)?;
    note(&format!("对完了（{} 块，写了 {} 块，{:.1} 秒）", r.written.len(), r.written.iter().filter(|w| **w).count(), t.elapsed().as_secs_f32()));
    qcore::write_atomic(record, &both, None).context("记不下刷过的固件")?;
    Ok(true)
}

// ---- Linux 的 GPIO 字符设备（v2）----

#[cfg(target_os = "linux")]
pub mod gpio {
    use super::Pins;
    use anyhow::{bail, Context, Result};
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    const INPUT: u64 = 1 << 2;
    const OUTPUT: u64 = 1 << 3;
    const ATTR_OUTPUT_VALUES: u32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Attr {
        id: u32,
        padding: u32,
        value: u64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ConfigAttr {
        attr: Attr,
        mask: u64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct LineConfig {
        flags: u64,
        num_attrs: u32,
        padding: [u32; 5],
        attrs: [ConfigAttr; 10],
    }
    #[repr(C)]
    struct LineRequest {
        offsets: [u32; 64],
        consumer: [u8; 32],
        config: LineConfig,
        num_lines: u32,
        event_buffer_size: u32,
        padding: [u32; 5],
        fd: i32,
    }
    #[repr(C)]
    struct Values {
        bits: u64,
        mask: u64,
    }
    #[repr(C)]
    struct ChipInfo {
        name: [u8; 32],
        label: [u8; 32],
        lines: u32,
    }

    // musl 的 ioctl 收 c_int，glibc 的收 c_ulong：libc::Ioctl 是对的那个。
    const fn iowr(nr: u32, size: usize) -> libc::Ioctl {
        ((3u32 << 30) | ((size as u32) << 16) | (0xB4 << 8) | nr) as libc::Ioctl
    }
    const GET_CHIPINFO: libc::Ioctl = ((2u32 << 30) | ((std::mem::size_of::<ChipInfo>() as u32) << 16) | (0xB4 << 8) | 0x01) as libc::Ioctl;
    const GET_LINE: libc::Ioctl = iowr(0x07, std::mem::size_of::<LineRequest>());
    const SET_CONFIG: libc::Ioctl = iowr(0x0D, std::mem::size_of::<LineConfig>());
    const GET_VALUES: libc::Ioctl = iowr(0x0E, std::mem::size_of::<Values>());
    const SET_VALUES: libc::Ioctl = iowr(0x0F, std::mem::size_of::<Values>());

    /// 一根线（单独申请，SWDIO 换方向不碰别的线）。
    struct Line(OwnedFd);

    impl Line {
        fn request(chip: &File, offset: u32, flags: u64, high: bool) -> Result<Line> {
            // SAFETY: 全零是这个结构合法的初值。
            let mut r: LineRequest = unsafe { std::mem::zeroed() };
            r.offsets[0] = offset;
            r.consumer[..3].copy_from_slice(b"swd");
            r.num_lines = 1;
            r.config = config(flags, high);
            // SAFETY: GPIO_V2_GET_LINE_IOCTL，r 的布局和内核的 gpio_v2_line_request 一样（测试里对了大小）。
            if unsafe { libc::ioctl(chip.as_raw_fd(), GET_LINE, &mut r) } < 0 {
                return Err(std::io::Error::last_os_error()).context(format!("要不到 GPIO {offset}"));
            }
            // SAFETY: 内核刚给的 fd，归我们。
            Ok(Line(unsafe { OwnedFd::from_raw_fd(r.fd) }))
        }

        fn set_config(&self, flags: u64, high: bool) -> Result<()> {
            let mut c = config(flags, high);
            // SAFETY: GPIO_V2_LINE_SET_CONFIG_IOCTL。
            if unsafe { libc::ioctl(self.0.as_raw_fd(), SET_CONFIG, &mut c) } < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(())
        }

        fn set(&self, high: bool) -> Result<()> {
            let mut v = Values { bits: high as u64, mask: 1 };
            // SAFETY: GPIO_V2_LINE_SET_VALUES_IOCTL。
            if unsafe { libc::ioctl(self.0.as_raw_fd(), SET_VALUES, &mut v) } < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(())
        }

        fn get(&self) -> Result<bool> {
            let mut v = Values { bits: 0, mask: 1 };
            // SAFETY: GPIO_V2_LINE_GET_VALUES_IOCTL。
            if unsafe { libc::ioctl(self.0.as_raw_fd(), GET_VALUES, &mut v) } < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(v.bits & 1 == 1)
        }
    }

    fn config(flags: u64, high: bool) -> LineConfig {
        // SAFETY: 全零合法。
        let mut c: LineConfig = unsafe { std::mem::zeroed() };
        c.flags = flags;
        if flags & OUTPUT != 0 {
            c.num_attrs = 1;
            c.attrs[0] = ConfigAttr { attr: Attr { id: ATTR_OUTPUT_VALUES, padding: 0, value: high as u64 }, mask: 1 };
        }
        c
    }

    pub struct GpioPins {
        clk: Line,
        dio: Line,
        rst: Line,
        dio_is_out: bool,
    }

    /// 按标签找 GPIO 控制器（板子上 TLMM 叫 `500000.pinctrl`），也认 `/dev/gpiochipN`。
    fn open_chip(name: &str) -> Result<File> {
        if name.starts_with('/') {
            return File::open(name).with_context(|| format!("打不开 {name}"));
        }
        for e in std::fs::read_dir("/dev")?.flatten() {
            if !e.file_name().to_string_lossy().starts_with("gpiochip") {
                continue;
            }
            let Ok(f) = File::open(e.path()) else { continue };
            // SAFETY: 全零合法；GPIO_GET_CHIPINFO_IOCTL。
            let mut info: ChipInfo = unsafe { std::mem::zeroed() };
            if unsafe { libc::ioctl(f.as_raw_fd(), GET_CHIPINFO, &mut info) } < 0 {
                continue;
            }
            let label = info.label.split(|&b| b == 0).next().unwrap_or(&[]);
            if label == name.as_bytes() {
                return Ok(f);
            }
        }
        bail!("没有标签是 {name} 的 GPIO 控制器")
    }

    /// `swd` 的写法：`<控制器>:<SWCLK>,<SWDIO>,<复位>`，比如 `500000.pinctrl:26,25,38`。
    pub fn open(spec: &str) -> Result<GpioPins> {
        let (chip, lines) = spec.rsplit_once(':').context("swd 要写成 控制器:时钟,数据,复位")?;
        let n: Vec<u32> = lines.split(',').map(|v| v.trim().parse()).collect::<Result<_, _>>().context("swd 的线号不是数")?;
        let [clk, dio, rst] = n[..] else { bail!("swd 要三根线") };
        let chip = open_chip(chip)?;
        Ok(GpioPins {
            clk: Line::request(&chip, clk, OUTPUT, false)?,
            dio: Line::request(&chip, dio, OUTPUT, true)?,
            rst: Line::request(&chip, rst, OUTPUT, true)?,
            dio_is_out: true,
        })
    }

    impl Pins for GpioPins {
        fn clk(&mut self, high: bool) -> Result<()> {
            self.clk.set(high)
        }
        fn dio_out(&mut self, high: bool) -> Result<()> {
            if !self.dio_is_out {
                self.dio.set_config(OUTPUT, high)?;
                self.dio_is_out = true;
                return Ok(());
            }
            self.dio.set(high)
        }
        fn dio_in(&mut self) -> Result<bool> {
            if self.dio_is_out {
                self.dio.set_config(INPUT, false)?;
                self.dio_is_out = false;
            }
            self.dio.get()
        }
        fn reset(&mut self, asserted: bool) -> Result<()> {
            self.rst.set(!asserted)
        }
    }

    #[cfg(test)]
    #[test]
    fn struct_sizes_match_the_kernel() {
        assert_eq!(std::mem::size_of::<LineRequest>(), 592);
        assert_eq!(std::mem::size_of::<LineConfig>(), 272);
        assert_eq!(std::mem::size_of::<ChipInfo>(), 68);
        assert_eq!(GET_LINE as u32, 0xC250_B407);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// 模拟的 STM32U5：一位一位地照 SWD 的规矩应答，后面是 DP、AP、内存和闪存控制器。
    struct Target {
        // 线上
        clk: bool,
        host_dio: bool,
        host_drives: bool,
        drive: bool,
        ones: u32,
        ready: bool,
        phase: Phase,
        bits: u64,
        n: u32,
        req: u8,
        in_reset: bool,
        // 寄存器
        ctrl: u32,
        tar: u32,
        rdbuff: u32,
        mem: HashMap<u32, u32>,
        halted: bool,
        locked: bool,
        key: u8,
        cr: u32,
        wait_once: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Phase {
        Idle,
        Req,
        Trn1,
        Ack(u32),
        Data,
        Trn2,
        WData,
    }

    impl Target {
        fn new() -> Self {
            Target {
                clk: false,
                host_dio: true,
                host_drives: true,
                drive: true,
                ones: 0,
                ready: false,
                phase: Phase::Idle,
                bits: 0,
                n: 0,
                req: 0,
                in_reset: false,
                ctrl: 0,
                tar: 0,
                rdbuff: 0,
                mem: HashMap::new(),
                halted: false,
                locked: true,
                key: 0,
                cr: 0,
                wait_once: true,
            }
        }

        fn flash(&self, a: u32) -> u32 {
            *self.mem.get(&a).unwrap_or(&0xFFFF_FFFF)
        }

        fn mem_read(&mut self, a: u32) -> u32 {
            match a {
                DHCSR => (self.halted as u32) << 17,
                NSCR => self.cr | (self.locked as u32) << 31,
                NSSR => 0,
                OPTR => 0x1F8E_F8AA & !(1 << 31),
                _ if (BASE..BASE + 2 * BANK).contains(&a) => self.flash(a),
                _ => *self.mem.get(&a).unwrap_or(&0),
            }
        }

        fn mem_write(&mut self, a: u32, v: u32) {
            match a {
                DHCSR => {
                    if v >> 16 == 0xA05F {
                        self.halted = v & 2 != 0;
                    }
                }
                NSKEYR => {
                    self.key = match (self.key, v) {
                        (0, 0x4567_0123) => 1,
                        (1, 0xCDEF_89AB) => {
                            self.locked = false;
                            0
                        }
                        _ => 0,
                    }
                }
                NSCR => {
                    if v & CR_LOCK != 0 {
                        self.locked = true;
                    }
                    if self.locked {
                        return;
                    }
                    self.cr = v & !CR_LOCK & !CR_STRT;
                    if v & CR_STRT != 0 && v & CR_PER != 0 {
                        let page = (v >> 3) & 0x7F;
                        let base = BASE + if v & CR_BKER != 0 { BANK } else { 0 } + page * PAGE;
                        for w in 0..PAGE / 4 {
                            self.mem.remove(&(base + 4 * w));
                        }
                    }
                }
                _ if (BASE..BASE + 2 * BANK).contains(&a) => {
                    assert!(!self.locked && self.cr & CR_PG != 0 && self.halted, "写闪存之前要解锁、开 PG、停住 CPU");
                    let old = self.flash(a);
                    self.mem.insert(a, old & v);
                }
                _ => {
                    self.mem.insert(a, v);
                }
            }
        }

        /// 一次传输结束：做读写。
        fn access(&mut self, ap: bool, read: bool, a: u8, v: u32) -> u32 {
            match (ap, read, a) {
                (false, true, DP_IDR) => 0x0BE1_2477,
                (false, true, DP_CTRL) => self.ctrl | (self.ctrl & 0x5000_0000) << 1,
                (false, true, DP_RDBUFF) => self.rdbuff,
                (false, false, DP_CTRL) => {
                    self.ctrl = v;
                    0
                }
                (false, false, _) => 0,
                (true, false, AP_CSW) => {
                    assert_eq!(v, CSW);
                    0
                }
                (true, false, AP_TAR) => {
                    self.tar = v;
                    0
                }
                (true, false, AP_DRW) => {
                    self.mem_write(self.tar, v);
                    self.tar = self.tar.wrapping_add(4);
                    0
                }
                (true, true, AP_DRW) => {
                    let prev = self.rdbuff;
                    self.rdbuff = self.mem_read(self.tar);
                    self.tar = self.tar.wrapping_add(4);
                    prev
                }
                _ => panic!("没模拟的访问 ap={ap} read={read} {a:#x}"),
            }
        }

        /// 时钟上升沿：收一位或者给出下一位。
        fn rise(&mut self) {
            let bit = self.host_dio;
            if self.host_drives {
                self.ones = if bit { self.ones + 1 } else { 0 };
                if self.ones >= 50 {
                    self.phase = Phase::Idle;
                    self.ready = false;
                    self.drive = true;
                    return;
                }
            }
            // 该目标说话的时候主机还在驱动：不是一次正经的传输（换 SWD 那串字），丢掉。
            if self.host_drives && matches!(self.phase, Phase::Trn1 | Phase::Ack(_) | Phase::Data) {
                self.phase = Phase::Idle;
                self.drive = true;
                return;
            }
            match self.phase {
                Phase::Idle => {
                    if !bit {
                        self.ready = true;
                    } else if self.ready && self.host_drives {
                        self.phase = Phase::Req;
                        self.bits = 1;
                        self.n = 1;
                    }
                }
                Phase::Req => {
                    self.bits |= (bit as u64) << self.n;
                    self.n += 1;
                    if self.n == 8 {
                        self.req = self.bits as u8;
                        self.phase = Phase::Trn1;
                    }
                }
                Phase::Trn1 => {
                    let ack = if self.req & 0x02 != 0 && self.req & 0x18 == 0x18 && self.wait_once {
                        self.wait_once = false;
                        ACK_WAIT
                    } else {
                        ACK_OK
                    };
                    self.bits = ack as u64;
                    self.n = 0;
                    self.drive = ack & 1 == 1;
                    self.phase = Phase::Ack(ack);
                }
                Phase::Ack(ack) => {
                    self.n += 1;
                    if self.n < 3 {
                        self.drive = (ack >> self.n) & 1 == 1;
                        return;
                    }
                    let read = self.req & 0x04 != 0;
                    if ack == ACK_WAIT {
                        self.phase = Phase::Trn2;
                        self.req = 0;
                        return;
                    }
                    if read {
                        let ap = self.req & 0x02 != 0;
                        let a = (self.req >> 1) & 0x0C;
                        let v = self.access(ap, true, a, 0);
                        self.bits = v as u64 | ((v.count_ones() & 1) as u64) << 32;
                        self.n = 0;
                        self.drive = v & 1 == 1;
                        self.phase = Phase::Data;
                    } else {
                        self.phase = Phase::Trn2;
                    }
                }
                Phase::Data => {
                    self.n += 1;
                    if self.n < 33 {
                        self.drive = (self.bits >> self.n) & 1 == 1;
                    } else {
                        self.drive = true;
                        self.phase = Phase::Trn2;
                        self.req = 0;
                    }
                }
                Phase::Trn2 => {
                    if self.req != 0 {
                        self.phase = Phase::WData;
                        self.bits = 0;
                        self.n = 0;
                    } else {
                        self.phase = Phase::Idle;
                    }
                }
                Phase::WData => {
                    self.bits |= (bit as u64) << self.n;
                    self.n += 1;
                    if self.n == 33 {
                        let v = self.bits as u32;
                        assert_eq!((v.count_ones() & 1) as u64, self.bits >> 32, "写的校验位不对");
                        let ap = self.req & 0x02 != 0;
                        let a = (self.req >> 1) & 0x0C;
                        self.access(ap, false, a, v);
                        self.phase = Phase::Idle;
                    }
                }
            }
        }
    }

    impl Pins for Target {
        fn clk(&mut self, high: bool) -> Result<()> {
            if high && !self.clk {
                self.rise();
            }
            self.clk = high;
            Ok(())
        }
        fn dio_out(&mut self, high: bool) -> Result<()> {
            assert!(!self.clk, "数据要在时钟低的时候换");
            self.host_drives = true;
            self.host_dio = high;
            Ok(())
        }
        fn dio_in(&mut self) -> Result<bool> {
            self.host_drives = false;
            Ok(self.drive)
        }
        fn reset(&mut self, asserted: bool) -> Result<()> {
            if self.in_reset && !asserted && self.mem.get(&DEMCR).is_some_and(|v| v & 1 == 1) {
                self.halted = true; // 复位后停在第一条指令
            }
            self.in_reset = asserted;
            Ok(())
        }
    }

    #[test]
    fn connects_reads_and_writes_memory() {
        let mut s = Swd::new(Target::new());
        assert_eq!(s.connect().unwrap(), 0x0BE1_2477);
        s.write32(0x2000_0000, 0xDEAD_BEEF).unwrap();
        assert_eq!(s.read32(0x2000_0000).unwrap(), 0xDEAD_BEEF);
        // 跨 1 KB 边界的连读连写。
        let data: Vec<u32> = (0..600).collect();
        s.write_block(0x2000_0300, &data).unwrap();
        let mut back = vec![0; 600];
        s.read_block(0x2000_0300, &mut back).unwrap();
        assert_eq!(back, data);
    }

    #[test]
    fn flashes_only_what_changed_and_starts_the_mcu() {
        let loader: Vec<u8> = (0..40_000u32).map(|i| (i * 7) as u8).collect();
        let sketch: Vec<u8> = (0..20_001u32).map(|i| (i * 13 + 5) as u8).collect();
        let mut t = Target::new();
        // loader 已经在上面了；程序那块有旧东西。
        for (i, w) in words(&loader).iter().enumerate() {
            t.mem.insert(LOADER_ADDR + 4 * i as u32, *w);
        }
        t.mem.insert(SKETCH_ADDR + 0x4F00, 0x1234_5678); // 程序后面、同一页里
        let imgs = [Image { addr: LOADER_ADDR, data: &loader }, Image { addr: SKETCH_ADDR, data: &sketch }];
        let mut notes = Vec::new();
        let (r, t) = flash(t, &imgs, &mut |m: &str| notes.push(m.to_string())).unwrap();
        assert_eq!(r.written, [false, true], "{notes:?}");
        for (i, w) in words(&sketch).iter().enumerate() {
            assert_eq!(t.flash(SKETCH_ADDR + 4 * i as u32), *w);
        }
        assert_eq!(t.flash(SKETCH_ADDR + 0x4F00), 0xFFFF_FFFF, "同一页里的旧东西擦掉了");
        assert!(t.locked, "刷完锁上");
        assert!(!t.halted, "刷完跑起来");
        assert_eq!(t.mem.get(&UPLOADED.0), Some(&UPLOADED.1));
        // 再刷一次：都一样，什么都不写。
        let (r, _) = flash(t, &imgs, &mut |_: &str| {}).unwrap();
        assert_eq!(r.written, [false, false]);
    }
}
