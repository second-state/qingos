//! 开机固件（SPL + BL31 + U-Boot）跟着升级走，断电也不变砖。只管全志的板子（rg34xxsp）。
//!
//! 卡上放两份，各一段 SPL、一段 FIT（BL31 和 U-Boot）：
//!
//! ```text
//!   8 KiB    SPL A      BROM 先读这份
//!   256 KiB  SPL B      A 的校验和不对，BROM 读这份（H616 的备份位置）
//!   1 MiB    FIT A      SPL A 从这里读
//!   2 MiB    FIT B      SPL B 从这里读
//! ```
//!
//! SPL 不查 FIT 的校验和，所以守一条：校验和对的 SPL，它的 FIT 一定是写完、读回对过的。
//! 换一份的顺序：先把它的 SPL 弄坏（头一个扇区写零）→ 写 FIT → 写 SPL。哪一步断电，另一份都还能起。
//! 先换 B，再换 A。
//!
//! 老的卡（12-15 以前）只有一份：SPL 在 8 KiB，FIT 紧跟着，盖住了 256 KiB。搬到新布局时，
//! 写 SPL A 的那一下（40 KiB）断电就起不来，要重新刷卡。只有这一下，搬过以后没有。
//!
//! 新固件是槽里的 `firmware.bin`（`u-boot-sunxi-with-spl.bin` 原样），SPL 的版本串里带 [`MARK`]：
//! 没带的是老布局编的，不写。

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

pub const SPL_A: u64 = 8 << 10;
pub const SPL_B: u64 = 256 << 10;
pub const FIT_A: u64 = 1 << 20;
pub const FIT_B: u64 = 2 << 20;
/// 一段 FIT 最多这么大（FIT A 后面就是 FIT B）。
const FIT_MAX: usize = 1 << 20;
/// SPL 最多这么大（SPL A 后面就是 SPL B）。
const SPL_MAX: usize = (SPL_B - SPL_A) as usize;
/// 第一个分区最早从这里起：再靠前就和 FIT B 撞了。
const FIRST_PART_MIN: u64 = FIT_B + FIT_MAX as u64;
/// 新布局的 SPL 的版本串里带这个（板子的 build.sh 用 `CONFIG_IDENT_STRING` 写进去）。
pub const MARK: &[u8] = b"qing-split";
const EGON: &[u8] = b"eGON.BT0";
const FIT_MAGIC: [u8; 4] = [0xd0, 0x0d, 0xfe, 0xed];

/// 整块卡。`write` 要落到卡上才回来；`read` 要读卡上的，不读缓存。
pub trait Disk {
    fn read(&mut self, off: u64, buf: &mut [u8]) -> std::io::Result<()>;
    fn write(&mut self, off: u64, data: &[u8]) -> std::io::Result<()>;
}

impl Disk for std::fs::File {
    fn read(&mut self, off: u64, buf: &mut [u8]) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        drop_cache(self);
        self.read_exact_at(buf, off)
    }
    fn write(&mut self, off: u64, data: &[u8]) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.write_all_at(data, off)?;
        self.sync_all()
    }
}

/// 丢掉这块盘的缓存，下一次读就是卡上的。不是块设备（测试里的文件）时不管。
fn drop_cache(f: &std::fs::File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        const BLKFLSBUF: libc::c_ulong = 0x1261;
        // SAFETY: fd 是开着的；BLKFLSBUF 不带参数。
        unsafe { libc::ioctl(f.as_raw_fd(), BLKFLSBUF as _, 0) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = f;
}

/// eGON 头写的长度：魔数对、长度是整扇区、不超过 `max`。
fn egon_len(head: &[u8], max: usize) -> Option<usize> {
    if head.len() < 0x14 || &head[4..12] != EGON {
        return None;
    }
    let len = u32::from_le_bytes(head[0x10..0x14].try_into().unwrap()) as usize;
    (len >= 512 && len.is_multiple_of(512) && len <= max).then_some(len)
}

/// eGON 的校验和（BROM 就查这个）：把校验和那一格当成 0x5F0A6C39，全部按 32 位加起来。
fn egon_sum_ok(spl: &[u8]) -> bool {
    let word = |i: usize| u32::from_le_bytes(spl[i..i + 4].try_into().unwrap());
    let sum = (0..spl.len()).step_by(4).fold(0u32, |s, i| s.wrapping_add(if i == 12 { 0x5F0A_6C39 } else { word(i) }));
    sum == word(12)
}

fn has_mark(spl: &[u8]) -> bool {
    spl.windows(MARK.len()).any(|w| w == MARK)
}

/// 把固件文件切成 SPL 和 FIT，顺带查它是不是新布局编的、放不放得下。
pub fn split(fw: &[u8]) -> Result<(&[u8], &[u8])> {
    let len = egon_len(fw, SPL_MAX.min(fw.len())).context("固件开头不是 SPL（eGON）")?;
    let (spl, fit) = fw.split_at(len);
    if !egon_sum_ok(spl) {
        bail!("固件里 SPL 的校验和不对");
    }
    if !has_mark(spl) {
        bail!("固件是老布局编的（SPL 里没有 {}）：不写", String::from_utf8_lossy(MARK));
    }
    if fit.len() < 4 || fit[..4] != FIT_MAGIC {
        bail!("固件里 SPL 后面不是 FIT");
    }
    if fit.len() > FIT_MAX {
        bail!("FIT 有 {} 字节，放不下（最多 {FIT_MAX}）", fit.len());
    }
    Ok((spl, fit))
}

/// 卡上一份 SPL 的样子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spl {
    /// 校验和不对：BROM 不用它。
    Bad,
    /// 能用，老布局的（FIT 紧跟在后面）。
    Old,
    /// 能用，新布局的。
    Split,
}

fn spl_at(d: &mut dyn Disk, off: u64) -> std::io::Result<Spl> {
    let mut head = [0u8; 512];
    d.read(off, &mut head)?;
    let Some(len) = egon_len(&head, SPL_MAX) else { return Ok(Spl::Bad) };
    let mut spl = vec![0u8; len];
    d.read(off, &mut spl)?;
    Ok(match (egon_sum_ok(&spl), has_mark(&spl)) {
        (false, _) => Spl::Bad,
        (true, false) => Spl::Old,
        (true, true) => Spl::Split,
    })
}

fn same(d: &mut dyn Disk, off: u64, want: &[u8]) -> std::io::Result<bool> {
    let mut got = vec![0u8; want.len()];
    d.read(off, &mut got)?;
    Ok(got == want)
}

/// 写一段，读回来对。
fn put(d: &mut dyn Disk, off: u64, data: &[u8], what: &str) -> Result<()> {
    d.write(off, data).with_context(|| format!("写不了{what}"))?;
    if !same(d, off, data).with_context(|| format!("读不回{what}"))? {
        bail!("{what}写进去再读出来不一样：卡可能坏了");
    }
    Ok(())
}

/// 换一份：先弄坏它的 SPL，再写 FIT，最后写 SPL。另一份得是能用的。已经一样就不动。
fn put_copy(d: &mut dyn Disk, spl_off: u64, fit_off: u64, spl: &[u8], fit: &[u8], name: &str) -> Result<bool> {
    if same(d, spl_off, spl)? && same(d, fit_off, fit)? {
        return Ok(false);
    }
    put(d, spl_off, &[0u8; 512], &format!(" SPL {name} 的头"))?;
    put(d, fit_off, fit, &format!(" FIT {name}"))?;
    put(d, spl_off, spl, &format!(" SPL {name}"))?;
    Ok(true)
}

/// 分区表（MBR）里最靠前的分区从哪起。读不出分区的不写：不知道会不会盖到别人的东西。
fn first_part(d: &mut dyn Disk) -> Result<u64> {
    let mut mbr = [0u8; 512];
    d.read(0, &mut mbr)?;
    if mbr[510..] != [0x55, 0xaa] {
        bail!("卡上没有分区表（MBR）");
    }
    (0..4)
        .map(|i| &mbr[446 + i * 16..462 + i * 16])
        .filter(|e| e[4] != 0)
        .map(|e| u32::from_le_bytes(e[8..12].try_into().unwrap()) as u64 * 512)
        .min()
        .context("分区表是空的")
}

/// 把卡上的开机固件换成 `fw`。返回做了什么；`None` 是已经一样。随时断电都能再跑一次接着做。
pub fn update(d: &mut dyn Disk, fw: &[u8]) -> Result<Option<String>> {
    let (spl, fit) = split(fw)?;
    let first = first_part(d)?;
    if first < FIRST_PART_MIN {
        bail!("第一个分区从 {first} 字节起，两份固件放不下（要 {FIRST_PART_MIN} 以后）");
    }
    let (a, b) = (spl_at(d, SPL_A)?, spl_at(d, SPL_B)?);
    match (a, b) {
        // 老的卡：两段 FIT 先写到空的地方（老的 SPL 不读它们），再换 SPL A，最后写 SPL B（盖掉老的 FIT）。
        (Spl::Old, _) => {
            put(d, FIT_B, fit, " FIT B")?;
            put(d, FIT_A, fit, " FIT A")?;
            // 只有这一下断电会起不来。
            put(d, SPL_A, spl, " SPL A")?;
            put(d, SPL_B, spl, " SPL B")?;
            Ok(Some("搬到了两份的布局".into()))
        }
        // B 坏着（上次换到一半）或者两份都好：A 能起，先换 B 再换 A。
        (Spl::Split, _) => {
            let b = put_copy(d, SPL_B, FIT_B, spl, fit, "B")?;
            let a = put_copy(d, SPL_A, FIT_A, spl, fit, "A")?;
            Ok((a || b).then(|| "两份都换了".into()))
        }
        // A 坏着（上次换到一半），现在是从 B 起来的：先把 A 写好，再换 B。
        (Spl::Bad, Spl::Split) => {
            put_copy(d, SPL_A, FIT_A, spl, fit, "A")?;
            put_copy(d, SPL_B, FIT_B, spl, fit, "B")?;
            Ok(Some("补好了 A，两份都换了".into()))
        }
        (Spl::Bad, _) => bail!("卡上两个位置都没有能用的 SPL：不认识这种卡，不写"),
    }
}

/// 启动分区在哪块盘上：`/proc/mounts` 里挂在 `esp` 的分区，到 `/sys/class/block` 找它的整盘。
fn disk_of(esp: &Path) -> Option<PathBuf> {
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    let dev = mounts.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let (dev, at) = (it.next()?, it.next()?);
        (Path::new(at) == esp).then(|| dev.to_string())
    })?;
    let part = Path::new(&dev).file_name()?.to_owned();
    let sys = std::fs::canonicalize(Path::new("/sys/class/block").join(&part)).ok()?;
    sys.join("partition").exists().then_some(())?;
    Some(Path::new("/dev").join(sys.parent()?.file_name()?))
}

/// 电够不够写：没有电池、在充电、或者不低于 30%（和升级一样）。
fn power_ok() -> bool {
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else { return true };
    dir.flatten()
        .find_map(|e| {
            let p = e.path();
            (std::fs::read_to_string(p.join("type")).ok()?.trim() == "Battery").then_some(())?;
            let percent = std::fs::read_to_string(p.join("capacity")).ok()?.trim().parse::<u8>().ok()?;
            let charging = std::fs::read_to_string(p.join("status")).unwrap_or_default().trim() != "Discharging";
            Some(charging || percent >= 30)
        })
        .unwrap_or(true)
}

/// 这个槽带的固件：`firmware.bin`（两种内存都认，1.0.27 起）。没带就是 None。
/// 1.0.26 的包分两种内存各一份（`firmware-lpddr3.bin`、`firmware-lpddr4.bin`），看这台用的设备树（`FDT_FILE`）。
fn slot_firmware(esp: &Path, slot: &str) -> Option<PathBuf> {
    let both = esp.join(slot).join("firmware.bin");
    if both.is_file() {
        return Some(both);
    }
    let env = qbootenv::Store::find(esp).read().ok()?.ok()?;
    let fdt = env.get("FDT_FILE").filter(|f| !f.is_empty())?;
    let ddr = if fdt.contains("lpddr3") { "lpddr3" } else { "lpddr4" };
    let p = esp.join(slot).join(format!("firmware-{ddr}.bin"));
    p.is_file().then_some(p)
}

/// 卡已经是两份的布局：换的时候哪一步断电都起得来。
fn has_two_copies(d: &mut dyn Disk) -> Result<bool> {
    Ok(spl_at(d, SPL_A)? != Spl::Old && spl_at(d, SPL_B)? != Spl::Old)
}

/// 一次只有一个在写。里面是：这次开机装过升级，卡上的固件归新槽了。
static FOR_NEW_SLOT: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// 把槽里的固件 `file` 写到卡上。`installing`：刚装好的新槽，只写两份布局的卡。
fn write_from(esp: &Path, file: &Path, installing: bool) -> Result<Option<String>> {
    let mut new_slot = FOR_NEW_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if *new_slot && !installing {
        // 装升级时写过新槽的，不拿正在跑的这个槽的旧固件盖回去。
        return Ok(None);
    }
    let fw = std::fs::read(file).with_context(|| format!("读不了 {}", file.display()))?;
    split(&fw)?;
    let dev = disk_of(esp).context("找不到启动分区在哪块盘上")?;
    let mut disk = std::fs::OpenOptions::new().read(true).write(true).open(&dev).with_context(|| format!("打不开 {}", dev.display()))?;
    if installing {
        if !has_two_copies(&mut disk)? {
            bail!("老的卡只有一份固件，等新槽起来以后再搬");
        }
        *new_slot = true;
    }
    // 从动手写起就算换过：写到一半失败的也算。
    written_or_back(|| update(&mut disk, &fw))
}

/// 换固件，同时记着这次开机换过没有（换过的，重启以前不断电睡）。一样、没写的，记号照旧。
fn written_or_back(update: impl FnOnce() -> Result<Option<String>>) -> Result<Option<String>> {
    let before = qcore::power_off_sleep::firmware_written(true);
    let done = update()?;
    match done {
        Some(_) => qcore::power_off_sleep::forget_failures(),
        None => {
            qcore::power_off_sleep::firmware_written(before);
        }
    }
    Ok(done)
}

/// 升级写好了新槽 `slot`：马上换成它带的固件，重启一次就全是新的（ADR 0093）。
/// 换不了不算升级失败：新槽起来、站稳以后 [`settle`] 再换。新槽没站住、退回来了，[`settle`] 换回旧槽的。
pub async fn install(esp: &Path, slot: &str) {
    let Some(file) = slot_firmware(esp, slot) else { return };
    if !power_ok() {
        return println!("[bootfw] the battery is low: the boot firmware of slot {slot} waits until after the restart");
    }
    let esp = esp.to_path_buf();
    match tokio::task::spawn_blocking(move || write_from(&esp, &file, true)).await {
        Ok(Ok(None)) => println!("[bootfw] the boot firmware is the same as the one in new slot {slot}"),
        Ok(Ok(Some(what))) => println!("[bootfw] wrote the boot firmware from new slot {slot}: {what}. The next boot uses it"),
        Ok(Err(e)) => eprintln!("[bootfw] did not write the boot firmware of new slot {slot}, it waits until after the restart: {e:#}"),
        Err(e) => eprintln!("[bootfw] did not write the boot firmware of new slot {slot}: {e}"),
    }
}

/// 开机以后跑一次：这个槽带着固件、和卡上的不一样，就换。平常装升级时已经换好了（[`install`]），这里补没换成的。
/// 等槽站稳了才换（新装的槽还在证明自己时不动：它退回去，固件也不该是它的）；电不够就等。
pub async fn settle() {
    let Some((esp, crate::ota::BootKind::UBoot)) = crate::ota::boot_place() else { return };
    let slot = crate::ota::current_slot();
    let Some(file) = slot_firmware(&esp, &slot) else { return };
    tokio::time::sleep(std::time::Duration::from_secs(120)).await;
    loop {
        let proving = qbootenv::probation::verdict(Path::new(qbootenv::probation::FILE), &slot) == qbootenv::probation::Verdict::Wait;
        if !proving && power_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
    let done = tokio::task::spawn_blocking(move || write_from(&esp, &file, false)).await;
    match done {
        Ok(Ok(None)) => println!("[bootfw] the boot firmware is the same as the one in slot {slot}"),
        Ok(Ok(Some(what))) => println!("[bootfw] wrote the boot firmware from slot {slot}: {what}. The next boot uses it"),
        Ok(Err(e)) => eprintln!("[bootfw] did not write the boot firmware: {e:#}"),
        Err(e) => eprintln!("[bootfw] did not write the boot firmware: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内存里的卡。`stop_at` 次写以后断电：那一次只写进前 `torn` 个字节，后面的写都不成。
    struct Card {
        bytes: Vec<u8>,
        writes: usize,
        stop_at: Option<(usize, usize)>,
    }

    impl Disk for Card {
        fn read(&mut self, off: u64, buf: &mut [u8]) -> std::io::Result<()> {
            buf.copy_from_slice(&self.bytes[off as usize..off as usize + buf.len()]);
            Ok(())
        }
        fn write(&mut self, off: u64, data: &[u8]) -> std::io::Result<()> {
            let off = off as usize;
            if let Some((n, torn)) = self.stop_at {
                if self.writes >= n {
                    if self.writes == n {
                        let k = torn.min(data.len());
                        self.bytes[off..off + k].copy_from_slice(&data[..k]);
                    }
                    self.writes += 1;
                    return Err(std::io::Error::other("断电"));
                }
            }
            self.bytes[off..off + data.len()].copy_from_slice(data);
            self.writes += 1;
            Ok(())
        }
    }

    /// 一份固件：SPL 长 `spl_len`，内容由 `seed` 定；`mark` 是不是新布局的。
    fn firmware(seed: u8, spl_len: usize, fit_len: usize, mark: bool) -> Vec<u8> {
        let mut spl: Vec<u8> = (0..spl_len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
        spl[4..12].copy_from_slice(EGON);
        spl[0x10..0x14].copy_from_slice(&(spl_len as u32).to_le_bytes());
        if mark {
            spl[0x100..0x100 + MARK.len()].copy_from_slice(MARK);
        }
        spl[12..16].copy_from_slice(&0x5F0A_6C39u32.to_le_bytes());
        let sum = (0..spl_len).step_by(4).fold(0u32, |s, i| s.wrapping_add(u32::from_le_bytes(spl[i..i + 4].try_into().unwrap())));
        spl[12..16].copy_from_slice(&sum.to_le_bytes());
        let mut fit: Vec<u8> = (0..fit_len).map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed)).collect();
        fit[..4].copy_from_slice(&FIT_MAGIC);
        [spl, fit].concat()
    }

    fn blank(first_part_mib: u32) -> Vec<u8> {
        let mut c = vec![0u8; 4 << 20];
        c[510] = 0x55;
        c[511] = 0xaa;
        c[446 + 4] = 0x0c;
        c[446 + 8..446 + 12].copy_from_slice(&(first_part_mib * 2048).to_le_bytes());
        c
    }

    /// 老的卡：整份固件写在 8 KiB。
    fn old_card(fw: &[u8]) -> Vec<u8> {
        let mut c = blank(16);
        c[SPL_A as usize..SPL_A as usize + fw.len()].copy_from_slice(fw);
        c
    }

    /// 照 BROM 和 SPL 的做法起一次：返回会跑起来的那份固件（SPL + FIT）。起不来是 None。
    /// `known` 是所有写过的固件：SPL 读到的 FIT 得和它自己那份一字不差才算起得来。
    fn boots(card: &[u8], known: &[&[u8]]) -> Option<usize> {
        for (spl_off, fit_off) in [(SPL_A, FIT_A), (SPL_B, FIT_B)] {
            let at = spl_off as usize;
            let Some(len) = egon_len(&card[at..at + 512], SPL_MAX) else { continue };
            let spl = &card[at..at + len];
            if !egon_sum_ok(spl) {
                continue;
            }
            // BROM 选了这份，不再看别的。
            let fit_at = if has_mark(spl) { fit_off as usize } else { at + len };
            return known.iter().position(|fw| {
                let (s, f) = fw.split_at(len.min(fw.len()));
                s == spl && card[fit_at..fit_at + f.len()] == *f
            });
        }
        None
    }

    #[test]
    fn split_checks_the_file() {
        let fw = firmware(1, 40960, 600_000, true);
        let (spl, fit) = split(&fw).unwrap();
        assert_eq!((spl.len(), fit.len()), (40960, 600_000));
        assert!(split(&firmware(1, 40960, 600_000, false)).is_err(), "老布局编的不写");
        let mut bad = fw.clone();
        bad[2000] ^= 1;
        assert!(split(&bad).is_err(), "SPL 的校验和");
        assert!(split(&firmware(1, 40960, FIT_MAX + 512, true)).is_err(), "FIT 太大");
        assert!(split(&fw[..40960]).is_err(), "没有 FIT");
    }

    #[test]
    fn moves_an_old_card_and_then_updates_it() {
        let old = firmware(1, 40960, 630_000, false);
        let v1 = firmware(2, 40960, 640_000, true);
        let v2 = firmware(3, 45056, 650_000, true);
        let mut card = Card { bytes: old_card(&old), writes: 0, stop_at: None };
        assert_eq!(boots(&card.bytes, &[&old]), Some(0));
        assert!(update(&mut card, &v1).unwrap().is_some());
        assert_eq!(boots(&card.bytes, &[&old, &v1]), Some(1));
        assert_eq!(update(&mut card, &v1).unwrap(), None, "已经一样：不写");
        let before = card.writes;
        assert!(update(&mut card, &v2).unwrap().is_some());
        assert!(card.writes > before);
        assert_eq!(boots(&card.bytes, &[&old, &v1, &v2]), Some(2));
        // 两份都是新的：弄坏 A 也从 B 起得来。
        card.bytes[SPL_A as usize..SPL_A as usize + 512].fill(0);
        assert_eq!(boots(&card.bytes, &[&old, &v1, &v2]), Some(2));
    }

    /// 一次开机里装两个升级：第二个的固件和第一个一样，没写，也还要重启以后才能断电睡。
    #[test]
    fn a_second_install_keeps_the_mark_of_the_first() {
        let mark = || {
            let now = qcore::power_off_sleep::firmware_written(true);
            qcore::power_off_sleep::firmware_written(now);
            now
        };
        written_or_back(|| Ok(None)).unwrap();
        assert!(!mark(), "一样，没写");
        written_or_back(|| Ok(Some("两份都换了".into()))).unwrap();
        assert!(mark());
        written_or_back(|| Ok(None)).unwrap();
        assert!(mark(), "第二个没写，第一个写过");
    }

    /// 装升级时只碰两份布局的卡：老的卡搬过去有一下断电会起不来。
    #[test]
    fn an_install_leaves_an_old_card_alone() {
        let old = firmware(1, 40960, 630_000, false);
        let mut card = Card { bytes: old_card(&old), writes: 0, stop_at: None };
        assert!(!has_two_copies(&mut card).unwrap());
        update(&mut card, &firmware(2, 40960, 640_000, true)).unwrap();
        assert!(has_two_copies(&mut card).unwrap());
        // 换到一半断过电：坏的那份接着换就好。
        card.bytes[SPL_A as usize..SPL_A as usize + 512].fill(0);
        assert!(has_two_copies(&mut card).unwrap());
    }

    #[test]
    fn refuses_cards_it_does_not_know() {
        let v1 = firmware(2, 40960, 640_000, true);
        let mut near = Card { bytes: blank(2), writes: 0, stop_at: None };
        assert!(update(&mut near, &v1).is_err(), "第一个分区太靠前");
        let mut empty = Card { bytes: blank(16), writes: 0, stop_at: None };
        assert!(update(&mut empty, &v1).is_err(), "没有能用的 SPL");
        assert_eq!((near.writes, empty.writes), (0, 0));
    }

    /// 在每一次写上断电，写进去多少都试：卡要么起得来，要么是说好的那一下（老的卡换 SPL A）。再跑一次就能做完。
    fn cut_everywhere(start: &[u8], fw: &[u8], known: &[&[u8]], may_brick_at: Option<usize>) {
        let mut whole = Card { bytes: start.to_vec(), writes: 0, stop_at: None };
        update(&mut whole, fw).unwrap();
        let target = known.iter().position(|k| *k == fw).unwrap();
        for n in 0..whole.writes {
            for torn in [0, 1, 511, 512, 513, 4096, 40959, 300_000] {
                let mut card = Card { bytes: start.to_vec(), writes: 0, stop_at: Some((n, torn)) };
                assert!(update(&mut card, fw).is_err());
                let up = boots(&card.bytes, known);
                if may_brick_at != Some(n) {
                    assert!(up.is_some(), "第 {n} 次写断电（写进 {torn} 字节）以后起不来");
                }
                if up.is_some() {
                    // 起来以后再跑一次：做完，两份都是新的。
                    let mut again = Card { bytes: card.bytes, writes: 0, stop_at: None };
                    update(&mut again, fw).unwrap();
                    assert_eq!(boots(&again.bytes, known), Some(target));
                    again.bytes[SPL_A as usize..SPL_A as usize + 512].fill(0);
                    assert_eq!(boots(&again.bytes, known), Some(target), "第 {n} 次写断电、补完以后 B 不是新的");
                }
            }
        }
    }

    #[test]
    fn power_cut_never_bricks_a_split_card() {
        let v1 = firmware(2, 40960, 640_000, true);
        let v2 = firmware(3, 45056, 650_000, true);
        let v3 = firmware(4, 40960, 620_000, true);
        let mut card = Card { bytes: old_card(&firmware(1, 40960, 630_000, false)), writes: 0, stop_at: None };
        update(&mut card, &v1).unwrap();
        cut_everywhere(&card.bytes, &v2, &[&v1, &v2], None);
        // 换到一半又来了更新的一版：从每一个半截的状态接着换成 v3。
        let mut whole = Card { bytes: card.bytes.clone(), writes: 0, stop_at: None };
        update(&mut whole, &v2).unwrap();
        for n in 0..whole.writes {
            let mut half = Card { bytes: card.bytes.clone(), writes: 0, stop_at: Some((n, 700)) };
            assert!(update(&mut half, &v2).is_err());
            cut_everywhere(&half.bytes, &v3, &[&v1, &v2, &v3], None);
        }
    }

    #[test]
    fn moving_an_old_card_has_one_unsafe_write() {
        let old = firmware(1, 40960, 630_000, false);
        let v1 = firmware(2, 40960, 640_000, true);
        // 写的顺序：FIT B、FIT A、SPL A、SPL B。只有第 2 次（SPL A）断电会起不来。
        cut_everywhere(&old_card(&old), &v1, &[&old, &v1], Some(2));
        // 搬到一半（SPL A 换了，SPL B 还没写）又来了新的一版：也不变砖。
        let mut half = Card { bytes: old_card(&old), writes: 0, stop_at: Some((3, 0)) };
        assert!(update(&mut half, &v1).is_err());
        let v2 = firmware(3, 45056, 650_000, true);
        cut_everywhere(&half.bytes, &v2, &[&old, &v1, &v2], None);
    }
}
