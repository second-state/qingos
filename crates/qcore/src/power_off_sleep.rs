//! 断电睡：睡着时断开处理器的供电，只给内存留电（ADR 0091）。省电，但只有电源键能叫醒。
//!
//! 开机固件和内核做这件事，内核给一个目录 [`DIR`]。没有它的板子、固件旧的板子，照平常那样睡。
//! 上过真机以前默认不开：[`FILE`] 里写了分钟数才用，控制台 /api/debug/suspend 写它。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const DIR: &str = "/sys/kernel/qing_power_off";
/// 平常睡多少分钟以后改成断电睡。dragon 定的是 30（2026-12-31）：30 分钟以内开盖就醒，再久要按电源键。
/// 没有这个文件，或者写着 0，就不用断电睡。
pub const FILE: &str = "/var/qing/power-off-sleep";
/// 真机检查的结果（控制台 /api/debug/suspend 的 power_off）。
pub const CHECK: &str = "/var/qing/power-off-sleep-check.json";

/// 这次开机写过开机固件：醒来要从卡上的固件走，它和正在跑的不是一份。重启以前不断电睡。
static FIRMWARE_WRITTEN: AtomicBool = AtomicBool::new(false);

/// 要写开机固件了。给出以前的值：看过了一样、没写，就拿它改回去。
/// 不能直接改成 `false`：一次开机里装两个升级，第二个的固件和第一个一样，但和正在跑的还是两份。
pub fn firmware_written(yes: bool) -> bool {
    FIRMWARE_WRITTEN.swap(yes, Ordering::SeqCst)
}

/// 内核说的一样东西：status、failures、last_sleep、last_step。没有是空的。
pub fn read(what: &str) -> String {
    std::fs::read_to_string(Path::new(DIR).join(what)).unwrap_or_default().trim().to_string()
}

/// 为什么现在不能断电睡。None 是能。
pub fn not_ready() -> Option<String> {
    refuse(&read("status"), FIRMWARE_WRITTEN.load(Ordering::SeqCst))
}

fn refuse(status: &str, written: bool) -> Option<String> {
    match (status, written) {
        ("", _) => Some("this board has no power-off sleep".into()),
        (_, true) => Some("the boot firmware changed, restart first".into()),
        ("ready" | "armed", _) => None,
        (s, _) => Some(format!("the kernel says {s}")),
    }
}

/// 下一次睡断电（"1"）；试一遍醒来的路但不断电（"test"）；收回（"0"）。请求只管一次。
pub fn arm(what: &str) -> std::io::Result<()> {
    std::fs::write(Path::new(DIR).join("arm"), what)
}

/// 重新数失败的次数。换了固件以后用：旧固件的失败不算新的。
pub fn forget_failures() {
    let _ = std::fs::write(Path::new(DIR).join("failures"), "0");
}

/// 平常睡多少秒以后改成断电睡。None 是不用。
pub fn after() -> Option<u64> {
    minutes(&std::fs::read_to_string(FILE).ok()?).filter(|_| not_ready().is_none())
}

fn minutes(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok().filter(|m| *m > 0).map(|m| m * 60)
}

/// 开机到现在多少秒，睡着的时间也算。
pub fn uptime() -> f64 {
    #[cfg(target_os = "linux")]
    const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
    #[cfg(not(target_os = "linux"))]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: t 是一个完整的 timespec。
    unsafe { libc::clock_gettime(CLOCK, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

/// 睡以前把一大块内存写满算得出来的数，醒来对一遍：断电睡最怕内存悄悄坏几位。
pub struct MemoryCheck {
    words: Vec<u64>,
    seed: u64,
}

/// 每页 512 个数。
const PAGE: usize = 512;

/// 第 `i` 个数（splitmix64）：每一位都会变，挪了位置也看得出来。
fn word(seed: u64, i: u64) -> u64 {
    let mut z = seed.wrapping_add((i + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl MemoryCheck {
    /// 占现在能用的内存的六成。
    pub fn fill(seed: u64) -> MemoryCheck {
        let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let free = info.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().strip_suffix("kB")?.trim().parse::<usize>().ok()).unwrap_or(0);
        MemoryCheck::fill_words(seed, free / 10 * 6 * 1024 / 8)
    }

    fn fill_words(seed: u64, n: usize) -> MemoryCheck {
        MemoryCheck { words: (0..n as u64).map(|i| word(seed, i)).collect(), seed }
    }

    pub fn mib(&self) -> usize {
        self.words.len() * 8 / (1 << 20)
    }

    /// 坏了几页。
    pub fn bad_pages(&self) -> usize {
        self.words.chunks(PAGE).enumerate().filter(|(p, c)| c.iter().enumerate().any(|(i, w)| *w != word(self.seed, (p * PAGE + i) as u64))).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_ready_kernel_with_its_own_firmware() {
        assert_eq!(refuse("ready", false), None);
        for (status, written) in [("", false), ("unsupported", false), ("blocked", false), ("ready", true)] {
            assert!(refuse(status, written).is_some(), "{status} {written}");
        }
        assert_eq!([minutes("30\n"), minutes("0"), minutes("x")], [Some(1800), None, None]);
    }

    #[test]
    fn memory_check_finds_a_changed_bit() {
        let mut m = MemoryCheck::fill_words(7, PAGE * 3 + 5);
        assert_eq!(m.bad_pages(), 0);
        m.words[PAGE + 9] ^= 1 << 40;
        m.words[PAGE * 3 + 4] = 0;
        assert_eq!(m.bad_pages(), 2);
    }
}
