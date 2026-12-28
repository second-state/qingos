//! 按天存的日志（ADR 0023 的前提）：init 和运行时说的话，一天一个文件，存在状态盘上，重启还在。
//!
//! - 文件是 `/var/qing/log/YYYY-MM-DD.log`，按 UTC 分天，每行前面加 UTC 的时分秒。
//! - 先攒在内存里，攒够 [`FLUSH_BYTES`] 或者过了一分钟才写一次：eMMC 不经写。运行时退出、关机、重启前也写一次。
//!   硬件看门狗重启时来不及写，最多丢一分钟。
//! - 留 [`KEEP_DAYS`] 天，一共不超过 [`CAP_BYTES`]：超了从最老的那天删起。
//! - 钟还没对上时（开机是 1970 年）写进 1970 的那个文件；钟对上以后它是最老的，先删。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DIR: &str = "/var/qing/log";
/// 留几天：和回合全文记录一样（ADR 0023）。
pub const KEEP_DAYS: i64 = 30;
/// 日志一共最多多大。
pub const CAP_BYTES: u64 = 64 << 20;
/// 攒够这么多就写。
const FLUSH_BYTES: usize = 32 << 10;
/// 内存里最多攒多少：写不进去（盘满了、没挂上）时不让它一直长。
const MAX_PENDING: usize = 1 << 20;

/// 去掉终端的控制码（`ESC [ … 字母`，颜色、粗细）：日志在网页上看，不在终端上看。
/// 管子一次给的不一定是整段，所以记着在不在一个控制码中间。
#[derive(Default)]
pub struct Plain {
    esc: Esc,
}

#[derive(Default, PartialEq)]
enum Esc {
    #[default]
    Out,
    /// 刚见到 ESC。
    Start,
    /// 在 `[` 后面，等结尾的字母。
    Csi,
}

impl Plain {
    pub fn strip(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        for &b in bytes {
            match self.esc {
                Esc::Out if b == 0x1b => self.esc = Esc::Start,
                Esc::Out => out.push(b),
                Esc::Start if b == b'[' => self.esc = Esc::Csi,
                Esc::Start => {
                    self.esc = Esc::Out;
                    out.push(b);
                }
                Esc::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.esc = Esc::Out;
                    }
                }
            }
        }
        out
    }
}

pub struct DayLog {
    dir: PathBuf,
    /// 还没写的，按天分开：跨了零点，前一天的照样写进前一天。
    pending: Vec<(String, Vec<u8>)>,
    /// 下一个字节是一行的开头：要加时间。管子一次给的不一定是整行。
    line_start: bool,
}

impl DayLog {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        DayLog { dir: dir.into(), pending: Vec::new(), line_start: true }
    }

    /// 记一段。`now` 是 UNIX 秒。攒够了返回 true，该写了。
    pub fn push(&mut self, bytes: &[u8], now: u64) -> bool {
        let (day, hms) = (day_of(now), hms_of(now));
        if self.pending.last().is_none_or(|(d, _)| *d != day) {
            self.pending.push((day, Vec::new()));
        }
        let buf = &mut self.pending.last_mut().unwrap().1;
        for &b in bytes {
            if self.line_start {
                buf.extend_from_slice(hms.as_bytes());
                buf.push(b' ');
            }
            buf.push(b);
            self.line_start = b == b'\n';
        }
        let size: usize = self.pending.iter().map(|(_, b)| b.len()).sum();
        if size > MAX_PENDING {
            // 写不出去：丢最老的。
            self.pending.remove(0);
        }
        size >= FLUSH_BYTES
    }

    /// 攒着的写到盘上。写不进去的留着，下次再写。
    pub fn flush(&mut self) {
        let _ = fs::create_dir_all(&self.dir);
        self.pending.retain(|(day, buf)| {
            let path = self.dir.join(format!("{day}.log"));
            let ok = OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| f.write_all(buf)).is_ok();
            !ok
        });
    }
}

/// 删掉太老的、超了总量的。`today` 是 UNIX 秒。只认 `YYYY-MM-DD.log`，别的文件（boot.log）不动。
pub fn prune(dir: &Path, now: u64, keep_days: i64, cap: u64) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let today = days_of(now);
    let mut days: Vec<(i64, PathBuf, u64)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let d = parse_day(name.strip_suffix(".log")?)?;
            Some((d, e.path(), e.metadata().ok()?.len()))
        })
        .collect();
    days.sort();
    let mut total: u64 = days.iter().map(|(_, _, n)| n).sum();
    for (d, path, n) in days {
        if today - d >= keep_days || total > cap {
            if fs::remove_file(&path).is_ok() {
                total -= n;
            }
        }
    }
}

static LOG: Mutex<Option<DayLog>> = Mutex::new(None);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// init 和运行时说的一段。
pub fn append(bytes: &[u8]) {
    let mut g = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let log = g.get_or_insert_with(|| DayLog::new(DIR));
    if log.push(bytes, now()) {
        log.flush();
    }
}

/// 现在就写：运行时退出、关机、重启前。
pub fn flush() {
    if let Some(log) = LOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        log.flush();
    }
}

/// 一分钟写一次；开机和每过一天删一次老的。
pub fn keep() {
    let mut pruned = None;
    loop {
        let day = days_of(now());
        if pruned != Some(day) {
            prune(Path::new(DIR), now(), KEEP_DAYS, CAP_BYTES);
            pruned = Some(day);
        }
        std::thread::sleep(Duration::from_secs(60));
        flush();
    }
}

/// 1970-01-01 起的第几天。
fn days_of(secs: u64) -> i64 {
    (secs / 86_400) as i64
}

/// UNIX 秒 → `YYYY-MM-DD`（UTC）。
fn day_of(secs: u64) -> String {
    let (y, m, d) = civil(days_of(secs));
    format!("{y:04}-{m:02}-{d:02}")
}

fn hms_of(secs: u64) -> String {
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// 第几天 → 年月日（Howard Hinnant 的 civil_from_days）。
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `YYYY-MM-DD` → 第几天。不是这个样子的回 None。
fn parse_day(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (s[..4].parse().ok()?, s[5..7].parse().ok()?, s[8..].parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // civil 反过来（days_from_civil）。
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-04 09:01:02 UTC。
    const T: u64 = 1_793_782_862;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qinit-daylog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn plain_drops_colors_even_when_a_code_is_split() {
        let mut p = Plain::default();
        assert_eq!(p.strip("\x1b[2m[net] online\x1b[0m\n".as_bytes()), b"[net] online\n");
        let mut out = p.strip(b"a\x1b[9");
        out.extend(p.strip("2m◆ 好\x1b".as_bytes()));
        out.extend(p.strip(b"[0mb"));
        assert_eq!(String::from_utf8(out).unwrap(), "a◆ 好b");
    }

    #[test]
    fn days_and_dates_round_trip() {
        assert_eq!(day_of(0), "1970-01-01");
        assert_eq!(day_of(T), "2026-11-04");
        assert_eq!(hms_of(T), "09:01:02");
        assert_eq!(day_of(951_782_400), "2000-02-29");
        for d in [0, 11_016, days_of(T), 20_000] {
            let s = format!("{}-{:02}-{:02}", civil(d).0, civil(d).1, civil(d).2);
            assert_eq!(parse_day(&s), Some(d), "{s}");
        }
        assert_eq!(parse_day("boot"), None);
        assert_eq!(parse_day("2026-13-01"), None);
    }

    /// 管子给的不是整行：时间只加在一行的开头。跨了零点写进下一天的文件。
    #[test]
    fn lines_get_a_time_and_go_to_their_day() {
        let d = dir("lines");
        let mut log = DayLog::new(&d);
        log.push(b"[mind] hel", T);
        log.push(b"lo\n[voice] x\n", T + 1);
        log.push(b"tomorrow\n", T + 86_400);
        log.flush();
        assert_eq!(fs::read_to_string(d.join("2026-11-04.log")).unwrap(), "09:01:02 [mind] hello\n09:01:03 [voice] x\n");
        assert_eq!(fs::read_to_string(d.join("2026-11-05.log")).unwrap(), "09:01:02 tomorrow\n");
        // 重启以后接着写，不覆盖。
        let mut again = DayLog::new(&d);
        again.push(b"again\n", T + 10);
        again.flush();
        assert!(fs::read_to_string(d.join("2026-11-04.log")).unwrap().ends_with("09:01:12 again\n"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn enough_bytes_ask_for_a_flush() {
        let mut log = DayLog::new(dir("flush"));
        assert!(!log.push(b"short\n", T));
        assert!(log.push(&vec![b'x'; FLUSH_BYTES], T));
    }

    /// 写不进去（目录是个文件）：留着，下次再写。
    #[test]
    fn unwritten_lines_wait_for_the_next_flush() {
        let d = dir("blocked");
        fs::write(&d, b"not a dir").unwrap();
        let mut log = DayLog::new(&d);
        log.push(b"kept\n", T);
        log.flush();
        assert_eq!(log.pending.len(), 1);
        fs::remove_file(&d).unwrap();
        log.flush();
        assert!(log.pending.is_empty());
        assert!(fs::read_to_string(d.join("2026-11-04.log")).unwrap().contains("kept"));
        let _ = fs::remove_dir_all(&d);
    }

    /// 超过 30 天的删；一共超了从最老的删；别的文件不动。
    #[test]
    fn prune_keeps_thirty_days_and_the_cap() {
        let d = dir("prune");
        fs::create_dir_all(&d).unwrap();
        for (name, size) in [("1970-01-01.log", 10), ("2026-10-01.log", 10), ("2026-10-10.log", 10), ("2026-11-03.log", 10), ("2026-11-04.log", 10), ("boot.log", 10)] {
            fs::write(d.join(name), vec![b'x'; size]).unwrap();
        }
        prune(&d, T, KEEP_DAYS, 1 << 20);
        let mut left: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
        left.sort();
        assert_eq!(left, ["2026-10-10.log", "2026-11-03.log", "2026-11-04.log", "boot.log"]);
        prune(&d, T, KEEP_DAYS, 20);
        let mut left: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
        left.sort();
        assert_eq!(left, ["2026-11-03.log", "2026-11-04.log", "boot.log"], "超了总量从最老的删");
        let _ = fs::remove_dir_all(&d);
    }
}
