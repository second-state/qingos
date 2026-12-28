//! 时间同步：SNTP 客户端（RFC 4330），纯 Rust。
//!
//! 设备没有电池供电的时钟，开机时的时间不可信。联网之后问一次时间服务器，算出本机时钟和真实时间的差，
//! 把系统时钟拨过去。之后每小时再对一次。日志的时间戳、提醒的时间都靠它。
//! 拨时钟要 root。不是 root（开发机）就只记下偏差，不拨。
//! 拨准了也写进 RTC：下次开机内核从 RTC 读时间，不联网也准（电池放空、RTC 掉电时除外）。

use anyhow::{bail, Context, Result};
use std::net::SocketAddr;
use std::sync::RwLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::UdpSocket;

/// 1900-01-01 到 1970-01-01 的秒数：NTP 时间戳和 Unix 时间戳的差。
const NTP_TO_UNIX: f64 = 2_208_988_800.0;

/// 一次对时的结果。
#[derive(Debug, Clone)]
pub struct TimeSync {
    /// 问的是谁。
    pub server: String,
    /// 本机时钟比真实时间慢多少秒（正数是慢，负数是快）。
    pub offset_secs: f64,
    /// 来回用了多少秒。
    pub delay_secs: f64,
    /// 对时之后的 Unix 时间（秒）。
    pub now_unix: f64,
    /// 系统时钟有没有拨过去。
    pub clock_set: bool,
}

static LAST: RwLock<Option<TimeSync>> = RwLock::new(None);

/// 最近一次对时的结果。没对过就是 None。
pub fn last() -> Option<TimeSync> {
    LAST.read().unwrap().clone()
}

/// 给人看的一句话。
pub fn status() -> String {
    match last() {
        None => "没对过时".into(),
        Some(t) => format!(
            "对过时（{}，差 {:+.3} 秒{}）",
            t.server,
            t.offset_secs,
            if t.clock_set { "" } else { "，时钟没拨" }
        ),
    }
}

/// 问一个服务器，返回偏差。不拨时钟。
pub async fn query(addr: SocketAddr, timeout: Duration) -> Result<(f64, f64)> {
    let sock = UdpSocket::bind(if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?;
    let t1 = unix_now();
    let req = build_request(t1);
    sock.send_to(&req, addr)
        .await
        .with_context(|| format!("cannot send to time server {addr}"))?;
    let mut buf = [0u8; 68];
    let (n, _) = tokio::time::timeout(timeout, sock.recv_from(&mut buf))
        .await
        .map_err(|_| anyhow::anyhow!("no reply from time server {addr}"))??;
    let t4 = unix_now();
    parse_reply(&buf[..n], t1, t4)
}

/// 按顺序试每个服务器，第一个回的就用。算出偏差之后拨系统时钟（要 root；不行就只记下）。
pub async fn sync(servers: &[String], timeout: Duration) -> Result<TimeSync> {
    let mut last_err = anyhow::anyhow!("no time server");
    for server in servers {
        let ips = match crate::resolve(server).await {
            Ok(ips) => ips,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        for ip in ips {
            match query(SocketAddr::new(ip, 123), timeout).await {
                Ok((offset, delay)) => {
                    let now = unix_now() + offset;
                    let clock_set = set_clock(now).is_ok();
                    if clock_set {
                        save_rtc(now);
                    }
                    let r = TimeSync {
                        server: server.clone(),
                        offset_secs: offset,
                        delay_secs: delay,
                        now_unix: now,
                        clock_set,
                    };
                    *LAST.write().unwrap() = Some(r.clone());
                    return Ok(r);
                }
                Err(e) => last_err = e,
            }
        }
    }
    Err(last_err)
}

/// 借电脑的网时（[`crate::dev_proxy`]）NTP 出不去：时间是电脑给的，照它拨。准到一秒上下，够验证书用。
pub fn set_from_host(unix: f64) -> TimeSync {
    let offset = unix - unix_now();
    let clock_set = set_clock(unix).is_ok();
    if clock_set {
        save_rtc(unix);
    }
    let r = TimeSync { server: "调试线上的电脑".into(), offset_secs: offset, delay_secs: 0.0, now_unix: unix, clock_set };
    *LAST.write().unwrap() = Some(r.clone());
    r
}

/// 时钟没对准（早于 2025 年，和 `qcore::clock_ok` 一样）时，照一个网页回答的 `Date` 头拨。
/// 为什么：登录页 Wi‑Fi 登录以前多半对不了时，登录页又常是 HTTPS。时钟在 1970 年，什么证书都验不过。
/// 这个时间是网关说的，不一定准：所以不写 RTC，不算对过时；登录成了马上照 NTP 对。
pub fn set_from_web(headers: &reqwest::header::HeaderMap) {
    if unix_now() >= YEAR_2025 {
        return;
    }
    let Some(unix) = web_time(headers) else { return };
    match set_clock(unix) {
        Ok(()) => eprintln!("[net] the clock was not set, using the time from the web server for now"),
        Err(e) => eprintln!("[net] cannot use the time from the web server: {e:#}"),
    }
}

/// 2025-01-01 00:00 UTC。
const YEAR_2025: f64 = 1_735_689_600.0;

/// `Date` 头里的时间。没有、看不懂、早于 2025 年（网关自己也没对时）都不要。
fn web_time(headers: &reqwest::header::HeaderMap) -> Option<f64> {
    let text = headers.get(reqwest::header::DATE)?.to_str().ok()?;
    let unix = chrono::DateTime::parse_from_rfc2822(text).ok()?.timestamp() as f64;
    (unix >= YEAR_2025).then_some(unix)
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 48 字节的请求：版本 4，客户端模式，发送时间戳填 t1。
fn build_request(t1: f64) -> [u8; 48] {
    let mut p = [0u8; 48];
    p[0] = (4 << 3) | 3;
    p[40..48].copy_from_slice(&to_ntp(t1).to_be_bytes());
    p
}

/// 解析回复，算偏差和来回时间（RFC 4330 第 5 节的公式）。
fn parse_reply(p: &[u8], t1: f64, t4: f64) -> Result<(f64, f64)> {
    if p.len() < 48 {
        bail!("the reply from the time server is too short ({} bytes)", p.len());
    }
    let mode = p[0] & 7;
    if mode != 4 && mode != 2 {
        bail!("bad mode in the reply from the time server ({mode})");
    }
    let stratum = p[1];
    if stratum == 0 {
        bail!("the time server refused (stratum 0)");
    }
    let originate = u64::from_be_bytes(p[24..32].try_into().unwrap());
    if originate != to_ntp(t1) {
        bail!("the reply from the time server is not for this request");
    }
    let t2 = from_ntp(u64::from_be_bytes(p[32..40].try_into().unwrap()));
    let t3 = from_ntp(u64::from_be_bytes(p[40..48].try_into().unwrap()));
    if t3 <= 0.0 {
        bail!("bad time from the time server");
    }
    let offset = ((t2 - t1) + (t3 - t4)) / 2.0;
    let delay = (t4 - t1) - (t3 - t2);
    Ok((offset, delay))
}

/// Unix 秒 → NTP 64 位时间戳（高 32 位秒，低 32 位小数）。
fn to_ntp(unix: f64) -> u64 {
    let ntp = unix + NTP_TO_UNIX;
    let secs = ntp.floor();
    let frac = ((ntp - secs) * 4_294_967_296.0) as u64;
    ((secs as u64) << 32) | (frac & 0xffff_ffff)
}

fn from_ntp(v: u64) -> f64 {
    let secs = (v >> 32) as f64;
    let frac = (v & 0xffff_ffff) as f64 / 4_294_967_296.0;
    secs + frac - NTP_TO_UNIX
}

/// 把系统时钟拨到 `unix` 秒。差不到 0.1 秒就不动。
#[cfg(target_os = "linux")]
fn set_clock(unix: f64) -> Result<()> {
    if (unix - unix_now()).abs() < 0.1 {
        return Ok(());
    }
    let ts = libc::timespec {
        tv_sec: unix.floor() as _,
        tv_nsec: ((unix - unix.floor()) * 1e9) as libc::c_long,
    };
    // SAFETY: timespec 是本地变量，调用期间有效。
    let rc = unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) };
    if rc != 0 {
        bail!("cannot set the clock: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

/// 不是 Linux（开发机）：不碰系统时钟。
#[cfg(not(target_os = "linux"))]
fn set_clock(_unix: f64) -> Result<()> {
    bail!("the clock is set only on Linux")
}

/// 把准的时间写进 RTC。写不进只说一次：UNO Q 的 RTC 只能读（设备树没有 allow-set-time），每小时都会失败。
fn save_rtc(unix: f64) {
    static SAID: std::sync::Once = std::sync::Once::new();
    if let Err(e) = set_rtc(unix) {
        SAID.call_once(|| eprintln!("[net] cannot write the time to the RTC: {e:#}"));
    }
}

/// Linux 的 `struct rtc_time`（linux/rtc.h），和 `struct tm` 的前九项一样。
#[cfg(target_os = "linux")]
#[repr(C)]
struct RtcTime {
    sec: libc::c_int,
    min: libc::c_int,
    hour: libc::c_int,
    mday: libc::c_int,
    mon: libc::c_int,
    year: libc::c_int,
    wday: libc::c_int,
    yday: libc::c_int,
    isdst: libc::c_int,
}

/// RTC 存 UTC：内核开机读它（RTC_HCTOSYS）当 UTC。只准到秒。
#[cfg(target_os = "linux")]
fn set_rtc(unix: f64) -> Result<()> {
    use std::os::fd::AsRawFd;
    // RTC_SET_TIME = _IOW('p', 0x0a, struct rtc_time)
    const RTC_SET_TIME: libc::c_ulong = 0x4024_700a;
    let secs = unix.round() as libc::time_t;
    // SAFETY: 全是整数的结构，全零是合法值；gmtime_r 只写 tm。
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::gmtime_r(&secs, &mut tm) }.is_null() {
        bail!("cannot calculate the UTC time");
    }
    let rt = RtcTime {
        sec: tm.tm_sec,
        min: tm.tm_min,
        hour: tm.tm_hour,
        mday: tm.tm_mday,
        mon: tm.tm_mon,
        year: tm.tm_year,
        wday: tm.tm_wday,
        yday: tm.tm_yday,
        isdst: 0,
    };
    let f = std::fs::File::open("/dev/rtc0").context("cannot open /dev/rtc0")?;
    // SAFETY: rt 是本地变量，调用期间有效；大小和内核的 struct rtc_time 一样（9 个 int）。
    if unsafe { libc::ioctl(f.as_raw_fd(), RTC_SET_TIME as _, &rt) } < 0 {
        bail!("RTC_SET_TIME: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

/// 不是 Linux（开发机）：不碰 RTC。
#[cfg(not(target_os = "linux"))]
fn set_rtc(_unix: f64) -> Result<()> {
    bail!("the RTC is written only on Linux")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_time_is_read_from_the_date_header() {
        let of = |text: &str| {
            let mut h = reqwest::header::HeaderMap::new();
            h.insert(reqwest::header::DATE, text.parse().unwrap());
            web_time(&h)
        };
        assert_eq!(of("Wed, 16 Dec 2026 04:00:00 GMT"), Some(1_797_393_600.0));
        assert_eq!(of("Thu, 01 Jan 1970 00:00:10 GMT"), None, "网关自己也没对时");
        assert_eq!(of("yesterday"), None);
        assert_eq!(web_time(&Default::default()), None);
    }

    #[test]
    fn ntp_timestamp_round_trips() {
        let t = 1_760_000_000.123_456;
        let back = from_ntp(to_ntp(t));
        assert!((back - t).abs() < 1e-6, "{back} vs {t}");
    }

    #[test]
    fn request_has_version_and_mode() {
        let p = build_request(0.0);
        assert_eq!(p[0], 0x23);
        assert_eq!(p.len(), 48);
    }

    /// 服务器的时钟比我们快 100 秒，回复 1 秒才到：偏差应该算出 +100。
    #[test]
    fn offset_from_reply() {
        let t1 = 1000.0;
        let t4 = 1001.0;
        let t2 = 1100.4;
        let t3 = 1100.6;
        let mut p = [0u8; 48];
        p[0] = (4 << 3) | 4;
        p[1] = 2;
        p[24..32].copy_from_slice(&to_ntp(t1).to_be_bytes());
        p[32..40].copy_from_slice(&to_ntp(t2).to_be_bytes());
        p[40..48].copy_from_slice(&to_ntp(t3).to_be_bytes());
        let (offset, delay) = parse_reply(&p, t1, t4).unwrap();
        assert!((offset - 100.0).abs() < 1e-3, "{offset}");
        assert!((delay - 0.8).abs() < 1e-3, "{delay}");
    }

    #[test]
    fn rejects_kiss_of_death_and_wrong_origin() {
        let mut p = [0u8; 48];
        p[0] = (4 << 3) | 4;
        p[1] = 0;
        assert!(parse_reply(&p, 0.0, 0.0).is_err());
        p[1] = 2;
        p[24..32].copy_from_slice(&to_ntp(5.0).to_be_bytes());
        assert!(parse_reply(&p, 0.0, 0.0).is_err());
    }

    /// 本机起一个假的时间服务器，整条路走一遍。
    #[tokio::test]
    async fn query_talks_to_a_server() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 48];
            let (n, from) = server.recv_from(&mut buf).await.unwrap();
            assert_eq!(n, 48);
            let mut reply = [0u8; 48];
            reply[0] = (4 << 3) | 4;
            reply[1] = 1;
            reply[24..32].copy_from_slice(&buf[40..48]);
            let now = to_ntp(unix_now() + 42.0);
            reply[32..40].copy_from_slice(&now.to_be_bytes());
            reply[40..48].copy_from_slice(&now.to_be_bytes());
            server.send_to(&reply, from).await.unwrap();
        });
        let (offset, delay) = query(addr, Duration::from_secs(2)).await.unwrap();
        assert!((offset - 42.0).abs() < 0.5, "{offset}");
        assert!(delay < 1.0);
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// 真的问一次 pool.ntp.org。要联网，所以默认不跑：`cargo test -p qnet -- --ignored`。
    #[tokio::test]
    #[ignore]
    async fn real_server_answers() {
        let r = sync(&["pool.ntp.org".to_string()], Duration::from_secs(5))
            .await
            .unwrap();
        eprintln!("{r:?}");
        assert!(r.offset_secs.abs() < 60.0, "本机时钟差得离谱：{}", r.offset_secs);
    }

    /// 真写一次 /dev/rtc0（写的是现在的时间），再从 sysfs 读回来比。要 root 和 RTC，默认不跑：
    /// `docker run --privileged ... cargo test -p qnet -- --ignored rtc_takes_the_time`。
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn rtc_takes_the_time() {
        let now = unix_now();
        set_rtc(now).unwrap();
        let rd = |f: &str| std::fs::read_to_string(format!("/sys/class/rtc/rtc0/{f}")).unwrap();
        let back = rd("since_epoch").trim().parse::<f64>().unwrap();
        eprintln!("RTC：{} {}", rd("date").trim(), rd("time").trim());
        assert!((back - now).abs() <= 2.0, "RTC 是 {back}，写的是 {now}");
    }
}
