//! 上次休眠停在哪一步（rg34xxsp，ADR 0091）。
//!
//! 休眠时内存进自刷新，由 SRAM 里的一段程序（h700-suspend-stub，版本在 image/board/rg34xxsp/versions.sh）等唤醒、恢复内存。
//! 恢复不了，它就等看门狗重启整机，内核日志留不下来。它把走到哪一步写在 RTC 的通用寄存器里，重启不清。
//! 开机时读出来写进日志。寄存器的地址和数照它的 `src/stub.h`；换那段程序的版本时核对一遍。
//! 只读，不清：断电以前一直是最后一次休眠的记录，所以每次开机都会说一遍。

/// 寄存器 0x0700_0100 到 0x0700_013f，一个 4 字节。
pub const WORDS: usize = 16;

const fn at(offset: usize) -> usize {
    (offset - 0x100) / 4
}

/// 从寄存器排出一行。没睡过（或者不是那段程序写的数）是 None。
pub fn line(r: &[u32; WORDS]) -> Option<String> {
    let stage = r[at(0x10c)];
    let step = match stage {
        0x10 => "suspend started",
        0x1e => "unexpected memory settings, did not suspend",
        0x20 => "memory goes into self-refresh",
        0x2e => "memory did not go into self-refresh, did not suspend",
        0x30 => "clocks go down",
        0x40 => "asleep, no wake-up seen",
        0x50 => "clocks are up again",
        0x60..=0x68 => "memory starts again",
        0x69 => "memory started, contents not restored yet",
        0x6a => "memory restored",
        0x70 => "firmware part finished well",
        0xe0 => "MEMORY DID NOT START AGAIN",
        0xe1 => "CLOCKS DID NOT START AGAIN",
        0xee => "EXCEPTION in the suspend code",
        _ => return None,
    };
    let mut s = format!("last suspend stopped at 0x{stage:02x}: {step}");
    for (name, offset) in [
        ("wake irq", 0x110),
        ("memory config", 0x114),
        ("waited for", 0x120),
        ("waits", 0x124),
        ("esr", 0x128),
        ("elr", 0x12c),
        ("memory MB", 0x130),
        ("failed register", 0x134),
        ("failure", 0x138),
        ("result", 0x13c),
    ] {
        s += &format!(", {name} 0x{:x}", r[at(offset)]);
    }
    Some(s)
}

/// 只在 H700 上读：别的芯片这个地址上不知道是什么。
pub fn read() -> Option<[u32; WORDS]> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    const RTC: libc::off_t = 0x0700_0000;
    const PAGE: usize = 4096;
    let soc = std::fs::read("/proc/device-tree/compatible").ok()?;
    if !soc.split(|b| *b == 0).any(|c| c == b"allwinner,sun50i-h700") {
        return None;
    }
    // O_SYNC：按设备内存映射，不走缓存。
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_SYNC).open("/dev/mem").ok()?;
    // SAFETY: 只读映射一页寄存器，读完就解开；0x100 加 WORDS 个字在这一页里，按 4 字节对齐。
    unsafe {
        let p = libc::mmap(std::ptr::null_mut(), PAGE, libc::PROT_READ, libc::MAP_SHARED, f.as_raw_fd(), RTC);
        if p == libc::MAP_FAILED {
            return None;
        }
        let base = p.cast::<u8>().add(0x100).cast::<u32>();
        let mut r = [0u32; WORDS];
        for (i, w) in r.iter_mut().enumerate() {
            *w = std::ptr::read_volatile(base.add(i));
        }
        libc::munmap(p, PAGE);
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_where_the_last_suspend_stopped() {
        let mut r = [0u32; WORDS];
        assert_eq!(line(&r), None, "没睡过");
        r[3] = 0xdead_beef;
        assert_eq!(line(&r), None, "别的程序写的数");
        r[3] = 0x70;
        assert!(line(&r).unwrap().contains("finished well"));
        r[3] = 0xe0;
        r[4] = 0x20;
        r[13] = 0x0482_0004;
        r[15] = 0xe0;
        let s = line(&r).unwrap();
        assert!(s.starts_with("last suspend stopped at 0xe0: MEMORY DID NOT START AGAIN, wake irq 0x20,"), "{s}");
        assert!(s.contains("failed register 0x4820004") && s.ends_with("result 0xe0"), "{s}");
    }
}
