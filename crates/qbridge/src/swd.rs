//! 擎自己刷 STM32（ADR 0021）：用 MPU 的三根 GPIO 模拟 SWD，写 MCU 的闪存。认两种芯片（[`Chip`]），机型的 `[bridge] mcu_chip` 选。
//!
//! UNO Q 上 MPU 的 TLMM gpio26 接 MCU 的 SWCLK，gpio25 接 SWDIO，gpio38 接复位（出厂系统里 openocd 也这么接）。
//! GPIO 走内核的字符设备（/dev/gpiochipN，v2 接口），不要 libgpiod。
//!
//! 先读回来比，一样就不写；不一样就擦了写，写完再读回来比。比完复位，MCU 跑起来。
//!
//! - STM32U5（UNO Q）：和 Arduino 的上传一样，loader 在 0x0800_0000，程序（`*.elf-zsk.bin`）在 0x0810_0000。
//!   复位后往备份 SRAM 写一个数，loader 认它。只认 TrustZone 关着（TZEN = 0）的：开着的话非安全的闪存寄存器写不了，报错不刷。
//! - STM32G4 的 512 KB 那一类（RM0440 第 3 章的第 3 类：G473、G474、G483、G484；VibeMochi 用 G474CE）：
//!   程序就在 0x0800_0000，没有 loader，不写标记。读保护开着（RDP 不是 0xAA）报错不刷。别的类页的排法不一样，认出来不刷。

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
                bail!("the debug port did not power up");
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
                bail!("no SWD reply (ACK {ack:03b})");
            }
            if read {
                let v = self.read_bits(33)?;
                self.turnaround()?;
                self.write_bits(0, 2)?;
                let data = v as u32;
                if (data.count_ones() & 1) as u64 != v >> 32 {
                    bail!("bad parity on an SWD read");
                }
                return Ok(data);
            }
            self.turnaround()?;
            let parity = (wdata.count_ones() & 1) as u64;
            self.write_bits(wdata as u64 | parity << 32, 33)?;
            self.write_bits(0, 2)?;
            return Ok(0);
        }
        bail!("SWD keeps answering WAIT")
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

// ---- 芯片 ----

const DHCSR: u32 = 0xE000_EDF0;
const DEMCR: u32 = 0xE000_EDFC;
const BASE: u32 = 0x0800_0000;
/// 两种芯片的闪存控制器都在这里，寄存器的偏移不一样（[`Regs`]）。
const FLASH: u32 = 0x4002_2000;
const CR_PG: u32 = 1;
const CR_PER: u32 = 1 << 1;
const CR_BKER: u32 = 1 << 11;
const CR_STRT: u32 = 1 << 16;
const CR_LOCK: u32 = 1 << 31;
const SR_BSY: u32 = 1 << 16;

/// STM32U5：只用非安全的那一套寄存器。一个 bank 1 MB，一页 8 KB。
const U5_BANK: u32 = 0x10_0000;
/// loader 认的：刚刷过（Arduino 的 flash_sketch.cfg 也写这个）。地址是非安全的备份 SRAM。
const UPLOADED: (u32, u32) = (0x4003_6400, 0xCAFF_EEEE);
/// STM32G4：芯片的编号在 DBGMCU_IDCODE 的低 12 位（RM0440 第 47 章），0x469 是第 3 类。
const G4_IDCODE: u32 = 0xE004_2000;
const G4_CAT3: u32 = 0x469;
/// G4 的 FLASH_OPTR：DBANK（第 22 位）是 1 时两个 bank 各 256 KB、一页 2 KB；是 0 时一个 bank、一页 4 KB。
const G4_DBANK: u32 = 1 << 22;

pub const LOADER_ADDR: u32 = BASE;
pub const SKETCH_ADDR: u32 = BASE + U5_BANK;

/// 认得的芯片。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    U5,
    G4,
}

impl Chip {
    /// 机型的 `[bridge] mcu_chip`：`stm32u5`（不写就是它）或 `stm32g4`。
    pub fn parse(s: &str) -> Result<Chip> {
        match s.trim() {
            "" | "stm32u5" => Ok(Chip::U5),
            "stm32g4" => Ok(Chip::G4),
            other => bail!("[bridge] mcu_chip {other} is unknown. Use stm32u5 or stm32g4"),
        }
    }

    /// 程序刷在哪。
    pub fn program_addr(self) -> u32 {
        match self {
            Chip::U5 => SKETCH_ADDR,
            Chip::G4 => BASE,
        }
    }
}

/// 闪存控制器：寄存器在哪，页和 bank 多大，一次写几个字。连上以后照芯片和选项字节定。
#[derive(Clone, Copy)]
struct Regs {
    keyr: u32,
    sr: u32,
    cr: u32,
    /// 这几位是错（写 1 清掉）。
    errors: u32,
    page: u32,
    /// 第二个 bank 从哪起（离 BASE 多远）。只有一个 bank 时比整片还大。
    bank: u32,
    /// 一次写几个 32 位的字：U5 一次 128 位，G4 一次 64 位。
    unit: usize,
}

impl Regs {
    const U5: Regs = Regs {
        keyr: FLASH + 0x08,
        sr: FLASH + 0x20,
        cr: FLASH + 0x28,
        errors: 0b1111_1010 | (1 << 13),
        page: 0x2000,
        bank: U5_BANK,
        unit: 4,
    };

    /// G4 的第 3 类（RM0440 3.7）：KEYR 0x08、SR 0x10、CR 0x14。
    /// 错：OPERR、PROGERR、WRPERR、PGAERR、SIZERR、PGSERR、MISSERR、FASTERR、RDERR。OPTVERR 不算，它说的是选项字节。
    fn g4(dbank: bool) -> Regs {
        Regs {
            keyr: FLASH + 0x08,
            sr: FLASH + 0x10,
            cr: FLASH + 0x14,
            errors: 0b11_1111_1010 | (1 << 14),
            page: if dbank { 0x800 } else { 0x1000 },
            bank: if dbank { 0x4_0000 } else { 0x10_0000 },
            unit: 2,
        }
    }

    /// 擦这一页要写进 CR 的：PER、哪个 bank、bank 里第几页。
    fn erase_bits(&self, page: u32) -> u32 {
        let per_bank = self.bank / self.page;
        let bank = if page >= per_bank { CR_BKER } else { 0 };
        CR_PER | bank | ((page % per_bank) << 3)
    }
}

/// 一块要刷的：地址和内容。
pub struct Image<'a> {
    pub addr: u32,
    pub data: &'a [u8],
}

fn words(b: &[u8]) -> Vec<u32> {
    // 补到 16 字节（U5 一次写 128 位，G4 两次 64 位），补的是擦过的值 0xFF。
    let mut v = b.to_vec();
    v.resize(b.len().div_ceil(16) * 16, 0xFF);
    v.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect()
}

/// 结果：每一块刷了没有。
#[derive(Debug, PartialEq)]
pub struct Flashed {
    pub written: Vec<bool>,
}

/// 停住以后认芯片：对不上、开着保护就不刷。回闪存控制器的样子。
fn check<P: Pins>(s: &mut Swd<P>, chip: Chip) -> Result<Regs> {
    match chip {
        Chip::U5 => {
            if s.read32(FLASH + 0x40)? & (1 << 31) != 0 {
                bail!("TrustZone is on in the MCU. QingOS cannot flash it");
            }
            Ok(Regs::U5)
        }
        Chip::G4 => {
            let id = s.read32(G4_IDCODE)? & 0xFFF;
            if id != G4_CAT3 {
                bail!("the MCU ID is {id:#05X}, not a 512 KB STM32G4 ({G4_CAT3:#05X}). Check [bridge] mcu_chip");
            }
            let optr = s.read32(FLASH + 0x20)?;
            if optr & 0xFF != 0xAA {
                bail!("read protection is on in the MCU (RDP {:#04X}). QingOS cannot flash it", optr & 0xFF);
            }
            Ok(Regs::g4(optr & G4_DBANK != 0))
        }
    }
}

/// 连上、停住、比、需要就擦了写，再复位跑起来。`note` 收进度（给日志）。
pub fn flash<P: Pins>(pins: P, chip: Chip, images: &[Image], note: &mut dyn FnMut(&str)) -> Result<(Flashed, P)> {
    let mut s = Swd::new(pins);
    // 拉着复位连上，停在复位后的第一条指令：MCU 上跑的程序碰不到闪存。
    s.p.reset(true)?;
    std::thread::sleep(Duration::from_millis(10));
    let id = s.connect().context("connect to the MCU debug port")?;
    note(&format!("debug port connected (DPIDR {id:08X})"));
    s.write32(DHCSR, 0xA05F_0003)?;
    let demcr = s.read32(DEMCR)?;
    s.write32(DEMCR, demcr | 1)?;
    s.p.reset(false)?;
    std::thread::sleep(Duration::from_millis(10));
    let t = Instant::now();
    while s.read32(DHCSR)? & (1 << 17) == 0 {
        if t.elapsed() > Duration::from_millis(500) {
            bail!("cannot halt the MCU");
        }
    }
    let r = check(&mut s, chip)?;

    let mut written = Vec::new();
    for img in images {
        let w = words(img.data);
        let mut now = vec![0u32; w.len()];
        s.read_block(img.addr, &mut now)?;
        if now == w {
            note(&format!("{:#010X}: {} bytes are the same, not written", img.addr, img.data.len()));
            written.push(false);
            continue;
        }
        note(&format!("{:#010X}: erasing and writing {} bytes", img.addr, img.data.len()));
        unlock(&mut s, &r)?;
        let first = (img.addr - BASE) / r.page;
        let last = (img.addr - BASE + 4 * w.len() as u32 - 1) / r.page;
        for page in first..=last {
            s.write32(r.cr, r.erase_bits(page))?;
            s.write32(r.cr, r.erase_bits(page) | CR_STRT)?;
            wait(&mut s, &r)?;
        }
        s.write32(r.cr, CR_PG)?;
        for (i, q) in w.chunks(r.unit).enumerate() {
            s.write_block(img.addr + 4 * (r.unit * i) as u32, q)?;
            if i % 64 == 63 {
                wait(&mut s, &r)?;
            }
        }
        wait(&mut s, &r)?;
        s.write32(r.cr, CR_LOCK)?;
        s.read_block(img.addr, &mut now)?;
        if now != w {
            bail!("{:#010X} reads back different after the write", img.addr);
        }
        written.push(true);
    }

    // 复位，跑起来。U5：loader 起来以后告诉它刚刷过。
    let demcr = s.read32(DEMCR)?;
    s.write32(DEMCR, demcr & !1)?;
    s.write32(DHCSR, 0xA05F_0000)?;
    s.p.reset(true)?;
    std::thread::sleep(Duration::from_millis(10));
    s.p.reset(false)?;
    std::thread::sleep(Duration::from_millis(100));
    if chip == Chip::U5 {
        s.connect()?;
        s.write32(UPLOADED.0, UPLOADED.1)?;
    }
    note("the MCU was reset and runs");
    Ok((Flashed { written }, s.into_pins()))
}

fn unlock<P: Pins>(s: &mut Swd<P>, r: &Regs) -> Result<()> {
    if s.read32(r.cr)? & CR_LOCK != 0 {
        s.write32(r.keyr, 0x4567_0123)?;
        s.write32(r.keyr, 0xCDEF_89AB)?;
        if s.read32(r.cr)? & CR_LOCK != 0 {
            bail!("cannot unlock the flash");
        }
    }
    // 清掉以前留下的错。
    s.write32(r.sr, r.errors)
}

fn wait<P: Pins>(s: &mut Swd<P>, r: &Regs) -> Result<()> {
    let t = Instant::now();
    loop {
        let sr = s.read32(r.sr)?;
        if sr & r.errors != 0 {
            bail!("flash error (SR {sr:08X})");
        }
        if sr & SR_BSY == 0 {
            return Ok(());
        }
        if t.elapsed() > Duration::from_secs(2) {
            bail!("the flash stays busy");
        }
    }
}

/// 开机时调：固件（U5 还有同一目录的 loader.bin）跟上次刷的（`record`，状态盘上一份拷贝）一样就什么都不做，
/// 不一样就连上 MCU 比、刷，刷完记下来。回 true 是真的连过 MCU。
#[cfg(target_os = "linux")]
pub fn sync(spec: &str, chip: Chip, firmware: &std::path::Path, record: &std::path::Path, note: &mut dyn FnMut(&str)) -> Result<bool> {
    let fw = std::fs::read(firmware).with_context(|| format!("cannot read {}", firmware.display()))?;
    let loader = if chip == Chip::U5 { std::fs::read(firmware.with_file_name("loader.bin")).ok() } else { None };
    let mut both = fw.clone();
    both.extend(loader.as_deref().unwrap_or_default());
    if std::fs::read(record).ok().as_deref() == Some(&both[..]) {
        return Ok(false);
    }
    let mut images = Vec::new();
    if let Some(l) = &loader {
        images.push(Image { addr: LOADER_ADDR, data: l });
    }
    images.push(Image { addr: chip.program_addr(), data: &fw });
    let t = Instant::now();
    let (r, _) = flash(gpio::open(spec)?, chip, &images, note)?;
    note(&format!("check done ({} blocks, {} written, {:.1} s)", r.written.len(), r.written.iter().filter(|w| **w).count(), t.elapsed().as_secs_f32()));
    qcore::write_atomic(record, &both, None).context("cannot record the flashed firmware")?;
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
    /// 开漏：拉低时驱动，放开时不驱动（控制器不支持时内核换成输入来模拟）。
    const OPEN_DRAIN: u64 = 1 << 6;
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
                return Err(std::io::Error::last_os_error()).context(format!("cannot get GPIO {offset}"));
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
            return File::open(name).with_context(|| format!("cannot open {name}"));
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
        bail!("no GPIO controller has the label {name}")
    }

    /// `swd` 的写法：`<控制器>:<SWCLK>,<SWDIO>,<复位>`，比如 `500000.pinctrl:26,25,38`。
    pub fn open(spec: &str) -> Result<GpioPins> {
        let (chip, lines) = spec.rsplit_once(':').context("write swd as controller:clock,data,reset")?;
        let n: Vec<u32> = lines.split(',').map(|v| v.trim().parse()).collect::<Result<_, _>>().context("an swd line is not a number")?;
        let [clk, dio, rst] = n[..] else { bail!("swd needs three lines") };
        let chip = open_chip(chip)?;
        Ok(GpioPins {
            clk: Line::request(&chip, clk, OUTPUT, false)?,
            dio: Line::request(&chip, dio, OUTPUT, true)?,
            // 复位线开漏：STM32 自己复位（看门狗）时也拉 NRST，推挽的高电平会顶住它。芯片里有上拉。
            rst: Line::request(&chip, rst, OUTPUT | OPEN_DRAIN, true)?,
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

    /// 模拟的 STM32U5 或 G4：一位一位地照 SWD 的规矩应答，后面是 DP、AP、内存和闪存控制器。
    struct Target {
        chip: Chip,
        r: Regs,
        /// G4 的芯片编号和选项字节（RDP、DBANK）。
        idcode: u32,
        optr: u32,
        /// G4 一次写 64 位：先到的那个字等后一个。
        half: Option<(u32, u32)>,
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
            Self::with(Chip::U5, 0, 0x1F8E_F8AA & !(1 << 31))
        }

        /// 出厂的 G474：编号 0x469，RDP 0xAA，两个 bank。
        fn g4() -> Self {
            Self::with(Chip::G4, 0x1000_0469, 0xFBEF_F8AA)
        }

        fn with(chip: Chip, idcode: u32, optr: u32) -> Self {
            let r = match chip {
                Chip::U5 => Regs::U5,
                Chip::G4 => Regs::g4(optr & G4_DBANK != 0),
            };
            Target {
                chip,
                r,
                idcode,
                optr,
                half: None,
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
            let optr = if self.chip == Chip::U5 { FLASH + 0x40 } else { FLASH + 0x20 };
            if a == DHCSR {
                (self.halted as u32) << 17
            } else if a == self.r.cr {
                self.cr | (self.locked as u32) << 31
            } else if a == self.r.sr {
                0
            } else if a == optr {
                self.optr
            } else if a == G4_IDCODE && self.chip == Chip::G4 {
                self.idcode
            } else if (BASE..BASE + 2 * U5_BANK).contains(&a) {
                self.flash(a)
            } else {
                *self.mem.get(&a).unwrap_or(&0)
            }
        }

        fn program(&mut self, a: u32, v: u32) {
            let old = self.flash(a);
            self.mem.insert(a, old & v);
        }

        fn mem_write(&mut self, a: u32, v: u32) {
            if a == DHCSR {
                if v >> 16 == 0xA05F {
                    self.halted = v & 2 != 0;
                }
            } else if a == self.r.keyr {
                self.key = match (self.key, v) {
                    (0, 0x4567_0123) => 1,
                    (1, 0xCDEF_89AB) => {
                        self.locked = false;
                        0
                    }
                    _ => 0,
                }
            } else if a == self.r.cr {
                if v & CR_LOCK != 0 {
                    self.locked = true;
                }
                if self.locked {
                    return;
                }
                self.cr = v & !CR_LOCK & !CR_STRT;
                if v & CR_STRT != 0 && v & CR_PER != 0 {
                    let page = (v >> 3) & 0x7F;
                    let base = BASE + if v & CR_BKER != 0 { self.r.bank } else { 0 } + page * self.r.page;
                    for w in 0..self.r.page / 4 {
                        self.mem.remove(&(base + 4 * w));
                    }
                }
            } else if (BASE..BASE + 2 * U5_BANK).contains(&a) {
                assert!(!self.locked && self.cr & CR_PG != 0 && self.halted, "写闪存之前要解锁、开 PG、停住 CPU");
                if self.chip == Chip::U5 {
                    return self.program(a, v);
                }
                // G4：两个字一次，前一个对齐 8 字节，后一个紧跟着（RM0440 3.3.7）。
                match self.half.take() {
                    None => {
                        assert_eq!(a % 8, 0, "64 位要对齐");
                        self.half = Some((a, v));
                    }
                    Some((a0, v0)) => {
                        assert_eq!(a, a0 + 4, "64 位的后一半要紧跟着");
                        self.program(a0, v0);
                        self.program(a, v);
                    }
                }
            } else {
                self.mem.insert(a, v);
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
        let (r, t) = flash(t, Chip::U5, &imgs, &mut |m: &str| notes.push(m.to_string())).unwrap();
        assert_eq!(r.written, [false, true], "{notes:?}");
        for (i, w) in words(&sketch).iter().enumerate() {
            assert_eq!(t.flash(SKETCH_ADDR + 4 * i as u32), *w);
        }
        assert_eq!(t.flash(SKETCH_ADDR + 0x4F00), 0xFFFF_FFFF, "同一页里的旧东西擦掉了");
        assert!(t.locked, "刷完锁上");
        assert!(!t.halted, "刷完跑起来");
        assert_eq!(t.mem.get(&UPLOADED.0), Some(&UPLOADED.1));
        // 再刷一次：都一样，什么都不写。
        let (r, _) = flash(t, Chip::U5, &imgs, &mut |_: &str| {}).unwrap();
        assert_eq!(r.written, [false, false]);
    }

    #[test]
    fn flashes_a_g4_at_the_start_without_loader_or_mark() {
        let fw: Vec<u8> = (0..5000u32).map(|i| (i * 11 + 3) as u8).collect();
        let mut t = Target::g4();
        t.mem.insert(BASE + 0x1700, 0x1234_5678); // 第 3 页（2 KB 一页）里的旧东西
        t.mem.insert(BASE + 0x1800, 0x0BAD_F00D); // 第 4 页，程序没碰到
        let imgs = [Image { addr: Chip::G4.program_addr(), data: &fw }];
        let mut notes = Vec::new();
        let (r, t) = flash(t, Chip::G4, &imgs, &mut |m: &str| notes.push(m.to_string())).unwrap();
        assert_eq!(r.written, [true], "{notes:?}");
        for (i, w) in words(&fw).iter().enumerate() {
            assert_eq!(t.flash(BASE + 4 * i as u32), *w);
        }
        assert_eq!(t.flash(BASE + 0x1700), 0xFFFF_FFFF, "同一页里的旧东西擦掉了");
        assert_eq!(t.flash(BASE + 0x1800), 0x0BAD_F00D, "下一页不擦");
        assert!(t.locked && !t.halted, "刷完锁上、跑起来");
        assert_eq!(t.mem.get(&UPLOADED.0), None, "G4 不写 loader 的标记");
        let (r, _) = flash(t, Chip::G4, &imgs, &mut |_: &str| {}).unwrap();
        assert_eq!(r.written, [false]);
    }

    #[test]
    fn g4_refuses_the_wrong_chip_and_read_protection() {
        let fw = [1u8; 64];
        let imgs = [Image { addr: BASE, data: &fw }];
        let wrong = Target::with(Chip::G4, 0x1000_0468, 0xFBEF_F8AA);
        let e = flash(wrong, Chip::G4, &imgs, &mut |_: &str| {}).err().unwrap();
        assert!(format!("{e}").contains("0x468"), "{e}");
        let rdp = Target::with(Chip::G4, 0x1000_0469, 0xFBEF_F8BB);
        let e = flash(rdp, Chip::G4, &imgs, &mut |_: &str| {}).err().unwrap();
        assert!(format!("{e}").contains("read protection"), "{e}");
    }

    #[test]
    fn g4_pages_follow_dbank() {
        let two = Regs::g4(true);
        assert_eq!(two.erase_bits(3), CR_PER | 3 << 3);
        assert_eq!(two.erase_bits(128), CR_PER | CR_BKER, "第二个 bank 的第 0 页在 0x0804_0000");
        let one = Regs::g4(false);
        assert_eq!((one.page, one.erase_bits(127)), (0x1000, CR_PER | 127 << 3), "一个 bank 时 4 KB 一页，不用 BKER");
        assert_eq!(Regs::U5.erase_bits(130), CR_PER | CR_BKER | 2 << 3);
    }

    #[test]
    fn chip_names() {
        assert_eq!(Chip::parse("").unwrap(), Chip::U5);
        assert_eq!(Chip::parse("stm32g4").unwrap(), Chip::G4);
        assert!(Chip::parse("stm32f4").is_err());
    }
}
