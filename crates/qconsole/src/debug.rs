//! 调试用，只读：日志和系统现在的样子。板子上没有 shell、没有 adb，开发机用控制台的口令从网上读
//!（`scripts/board-log.sh`），不用回出厂系统。只读白名单里的文件；口令、key 不在里面。

/// 上次开机存在状态盘上的日志（qinit 写的）。
pub const PREV_BOOT_LOG: &str = "/var/qing/log/boot.prev.log";
/// qinit 按天存的日志（`YYYY-MM-DD.log`，UTC），留三十天。
pub const LOG_DIR: &str = "/var/qing/log";

/// 某一天的日志文件。`day` 不是 `YYYY-MM-DD` 就不认：不让它读这个目录以外的东西。
pub fn day_log(day: &str) -> Option<std::path::PathBuf> {
    let ok = day.len() == 10 && day.char_indices().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
    ok.then(|| std::path::Path::new(LOG_DIR).join(format!("{day}.log")))
}

/// 存着哪几天，新的在前。
pub fn log_days() -> Vec<String> {
    let mut days: Vec<String> = std::fs::read_dir(LOG_DIR)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".log").filter(|d| day_log(d).is_some()).map(String::from))
        .collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days
}

/// 最后 `n` 行；`n` 是 0 就全要。
pub fn tail(s: &str, n: usize) -> String {
    if n == 0 {
        return s.to_string();
    }
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// 内核的整个日志缓冲区：klogctl。不是 root 就空。
#[cfg(target_os = "linux")]
pub fn dmesg() -> String {
    // SAFETY: SIZE_BUFFER（10）不碰缓冲区；READ_ALL（3）的缓冲区是我们的。
    let size = unsafe { libc::klogctl(10, std::ptr::null_mut(), 0) }.clamp(64 * 1024, 4 << 20);
    let mut buf = vec![0u8; size as usize];
    let n = unsafe { libc::klogctl(3, buf.as_mut_ptr() as *mut libc::c_char, buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf8_lossy(&buf[..n as usize]).to_string()
}

#[cfg(not(target_os = "linux"))]
pub fn dmesg() -> String {
    String::new()
}

/// 启动参数里测试用的 Wi‑Fi 口令（qing.wifi_psk=）换成星号。
pub fn redact_cmdline(s: &str) -> String {
    s.split_whitespace()
        .map(|kv| match kv.split_once('=') {
            Some((k, _)) if k == "qing.wifi_psk" => format!("{k}=***"),
            _ => kv.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn file(p: &str) -> String {
    std::fs::read_to_string(p).map(|s| s.trim_end().to_string()).unwrap_or_else(|e| format!("(cannot read {p}: {e})"))
}

fn first_lines(s: String, n: usize) -> String {
    s.lines().take(n).collect::<Vec<_>>().join("\n")
}

/// 一个目录下每一项读几个属性：`名字  属性=值 …`。
fn each(dir: &str, attrs: &[&str]) -> String {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return format!("(no {dir})");
    };
    let mut names: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    names.sort();
    names
        .iter()
        .map(|p| {
            let vals: Vec<String> = attrs
                .iter()
                .map(|a| format!("{a}={}", std::fs::read_to_string(p.join(a)).map(|v| v.trim().to_string()).unwrap_or_else(|_| "-".into())))
                .collect();
            format!("{}  {}", p.file_name().unwrap_or_default().to_string_lossy(), vals.join(" "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 「电源」一节下面的说明。AXP717 的电池电流没有刻度：驱动把寄存器 CA/CB 的值原样当 mA 报，
/// 数据手册 V1.2 删了这两个寄存器。真机上充电上限 1024 mA 时读到约 2124，放电时也是正数。
const POWER_NOTE: &str = "\n(The current_now of the AXP717 battery is a raw value. Its unit is unknown, and it is the same for charge and discharge.)";

/// 电源芯片（I2C 地址 0x34，AXP717）在 debugfs 里的寄存器。
fn pmic_registers() -> String {
    let Ok(rd) = std::fs::read_dir("/sys/kernel/debug/regmap") else {
        return "(no /sys/kernel/debug/regmap)".into();
    };
    match rd.flatten().find(|e| e.file_name().to_string_lossy().ends_with("-0034")) {
        Some(e) => file(&e.path().join("registers").to_string_lossy()),
        None => "(no 0x34 in regmap)".into(),
    }
}

/// 设备文件：名字、属主、权限（声卡交给音频进程没有，一眼看出来）。
fn devices(dir: &str) -> String {
    use std::os::unix::fs::MetadataExt;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return format!("(no {dir})");
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some(format!("{}  uid={} mode={:o}", e.file_name().to_string_lossy(), m.uid(), m.mode() & 0o7777))
        })
        .collect();
    out.sort();
    out.join("\n")
}

/// 内核日志（dmesg）的最后 `n` 行：开机以后驱动当场报的错。板子上没有 shell，只能这样看。
/// 只留含这几个词之一的行（不分大小写）。
fn matching(s: &str, words: &[&str]) -> String {
    s.lines().filter(|l| { let l = l.to_lowercase(); words.iter().any(|w| l.contains(w)) }).collect::<Vec<_>>().join("\n")
}

fn kernel_log(n: usize) -> String {
    #[cfg(target_os = "linux")]
    {
        let mut buf = vec![0u8; 1 << 18];
        // SYSLOG_ACTION_READ_ALL：读整个环形缓冲，不清。
        let got = unsafe { libc::klogctl(3, buf.as_mut_ptr().cast(), buf.len() as i32) };
        if got < 0 {
            return format!("cannot read: {}", std::io::Error::last_os_error());
        }
        buf.truncate(got as usize);
        tail(String::from_utf8_lossy(&buf).trim_end(), n)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = n;
        String::new()
    }
}

/// 进程：pid、名字、状态、占的内存。
fn processes() -> String {
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return String::new();
    };
    let mut rows: Vec<(u32, String)> = rd
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let status = std::fs::read_to_string(e.path().join("status")).ok()?;
            let field = |k: &str| status.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string()).unwrap_or_default();
            Some((pid, format!("{pid:>6}  {:<16} {:<12} {}", field("Name:"), field("State:"), field("VmRSS:"))))
        })
        .collect();
    rows.sort();
    rows.into_iter().map(|(_, r)| r).collect::<Vec<_>>().join("\n")
}

/// 系统现在的样子，一段一段：标题和内容。都是只读的文件，读不了就写为什么。
pub fn snapshot() -> Vec<(&'static str, String)> {
    vec![
        ("boot arguments", redact_cmdline(&file("/proc/cmdline"))),
        ("uptime (s)", file("/proc/uptime")),
        ("load", file("/proc/loadavg")),
        ("memory", first_lines(file("/proc/meminfo"), 5)),
        ("mounts", file("/proc/mounts")),
        ("remote processors", each("/sys/class/remoteproc", &["name", "state", "firmware"])),
        ("deferred drivers (devices_deferred)", file("/sys/kernel/debug/devices_deferred")),
        ("sound cards", format!("{}\n{}", file("/proc/asound/cards"), file("/proc/asound/pcm"))),
        ("/dev/snd", devices("/dev/snd")),
        ("network cards", each("/sys/class/net", &["operstate", "carrier", "address"])),
        ("wireless", file("/proc/net/wireless")),
        ("screen", format!("{}\n{}", devices("/dev/dri"), each("/sys/class/drm", &["status", "enabled"]))),
        ("backlight", each("/sys/class/backlight", &["type", "brightness", "max_brightness", "actual_brightness", "bl_power"])),
        ("input devices", file("/proc/bus/input/devices")),
        ("RTC", each("/sys/class/rtc", &["name", "date", "time"])),
        // 插着 USB 电量还掉（11-20 RG34XXSP）：看输入限流、BC1.2 认出的口、电池的电流和充电电流。
        ("power", each("/sys/class/power_supply", &["type", "online", "status", "capacity", "voltage_now", "current_now", "input_current_limit", "voltage_min", "usb_type", "constant_charge_current", "constant_charge_current_max", "health"]) + POWER_NOTE),
        // 耗电（12-14 RG34XXSP）：CPU 降没降频、每一档停了多久（time_in_state）、芯片多热。
        ("CPU frequency", each("/sys/devices/system/cpu/cpufreq", &["scaling_governor", "scaling_cur_freq", "scaling_min_freq", "scaling_max_freq", "scaling_available_frequencies", "stats/time_in_state"])),
        ("temperature", each("/sys/class/thermal", &["type", "temp"])),
        ("power chip registers", pmic_registers()),
        ("GPIO (pins that the kernel uses)", file("/sys/kernel/debug/gpio")),
        // 声卡写不进数据时看 DMA 的中断涨不涨（11-19 RG34XXSP 上没声音）。
        ("interrupts", file("/proc/interrupts")),
        // 放音：DMA 一次都没搬完（中断 0，11-19 RG34XXSP）。看 PCM 的指针动没动、codec 的寄存器、音频时钟、DMA 通道。
        ("playback PCM", format!("{}\n{}", file("/proc/asound/card0/pcm0p/sub0/status"), file("/proc/asound/card0/pcm0p/sub0/hw_params"))),
        ("codec registers", file("/sys/kernel/debug/regmap/5096000.codec/registers")),
        ("audio and DMA clocks", matching(&file("/sys/kernel/debug/clk/clk_summary"), &["audio", "codec", "dma", "mbus", "enable", "clock"])),
        ("DMA channels", file("/sys/kernel/debug/dmaengine/summary")),
        ("kernel log (last 120 lines)", kernel_log(120)),
        ("processes", processes()),
    ]
}

/// 快照排成文字：`== 标题 ==` 再内容。
pub fn snapshot_text() -> String {
    snapshot()
        .into_iter()
        .map(|(t, c)| format!("== {t} ==\n{}\n", if c.trim().is_empty() { "(empty)" } else { c.as_str() }))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmdline_hides_test_psk() {
        assert_eq!(redact_cmdline("quiet qing.wifi=home qing.wifi_psk=secret123 loglevel=4\n"), "quiet qing.wifi=home qing.wifi_psk=*** loglevel=4");
    }

    #[test]
    fn tail_keeps_last_lines() {
        assert_eq!(tail("a\nb\nc", 2), "b\nc");
        assert_eq!(tail("a\nb\nc", 0), "a\nb\nc");
        assert_eq!(tail("a", 5), "a");
    }

    #[test]
    fn snapshot_reads_without_failing() {
        // Mac 上大多读不了：每段都在，写着为什么。
        let s = snapshot_text();
        assert!(s.contains("== remote processors =="));
    }

    #[test]
    fn day_log_takes_only_dates() {
        assert_eq!(day_log("2026-11-04").unwrap(), std::path::Path::new("/var/qing/log/2026-11-04.log"));
        for bad in ["../etc/pw", "2026-11-4", "boot.prev", "2026/11/04", "2026-11-04/../x"] {
            assert!(day_log(bad).is_none(), "{bad}");
        }
    }

}
