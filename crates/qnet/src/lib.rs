//! 底座里的网络。三件事，全是纯 Rust：
//!
//! - [`ifconfig`]：给网卡配地址、拉起来、加默认路由（几个 ioctl）
//! - [`dhcp`]：DHCP 客户端，发现 → 要 → 拿到地址、网关、DNS
//! - [`dns`]：最小的 DNS 解析，查 A 记录
//! - [`sntp`]：时间同步，联网之后把系统时钟拨准
//! - [`wifi`]：连 WPA2‑PSK 的热点（nl80211 扫描、关联，四次握手，装钥匙），不带 wpa_supplicant
//! - [`nl80211`]：nl80211 的回复怎么拆（扫描、station、survey），所有平台都编
//! - [`modem`]：UNO Q 的 Wi‑Fi 跑在 modem 上，modem 要的两个帮手（rmtfs、TFTP）
//! - [`ap`]：配网热点：没有 Wi‑Fi 可连时自己开一个，手机连上来填家里的 Wi‑Fi
//! - [`lan`]：局域网组播的 socket，同名 app 之间传话（ADR 0029）
//! - [`portal`]：联上网以后看这个 Wi‑Fi 要不要先在网页上登录
//! - [`web`]：替浏览器进程取网页（它自己没有网络）
//!
//! [`bring_up`] 把三件事串起来；[`Resolver`] 让 reqwest 用我们自己的 DNS，
//! 这样镜像里不用 /etc/resolv.conf，也不碰 glibc 的 NSS。

// 底座的网络（网卡、DHCP、路由、mDNS）直接用 Linux 的 ioctl 和 socket 选项。别的系统（Mac 上跑模拟器）
// 只有解析和 HTTP 客户端，联网走系统的。
pub mod ap;
#[cfg(target_os = "linux")]
pub mod dhcp;
pub mod dns;
pub mod lan;
pub mod modem;
pub mod nl80211;
pub mod portal;
pub mod web;
pub mod probe;
pub mod sniff;
pub mod sntp;
pub mod ws;
#[cfg(target_os = "linux")]
pub mod ifconfig;
#[cfg(target_os = "linux")]
pub mod usbline;
#[cfg(target_os = "linux")]
pub mod mdns;
#[cfg(target_os = "linux")]
pub mod trial;
#[cfg(target_os = "linux")]
pub mod wifi;
#[cfg(not(target_os = "linux"))]
pub mod mdns {
    pub fn start(_name: &str, _ip: std::net::Ipv4Addr) -> anyhow::Result<()> {
        anyhow::bail!("mDNS works only on Linux")
    }
}

use anyhow::{anyhow, Result};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::RwLock;
use std::time::Duration;

/// 反复加入存过的热点 `ssid`，比较几种做法各成几次（[`trial`]），做完连回原来的网。结果写在日志里。
/// 马上返回：没存过这个热点、没有无线网卡是错。
#[cfg(target_os = "linux")]
pub fn wifi_trial(ssid: &str, rounds: u32, timeout: Duration) -> Result<()> {
    let cfg = KNOWN.lock().unwrap().iter().find(|k| k.ssid == ssid).cloned().ok_or_else(|| anyhow!("{ssid} is not a saved Wi‑Fi network: join it once on the screen first"))?;
    let wl = wifi::first_wireless().ok_or_else(|| anyhow!("no wireless network card"))?;
    tokio::spawn(async move {
        // 先让控制台把话回完。
        tokio::time::sleep(Duration::from_secs(1)).await;
        {
            let _busy = BUSY.lock().await;
            eprintln!("[wifi-trial] joining {} {rounds} rounds, {} ways each round", cfg.ssid, trial::WAYS.len());
            let _ = ifconfig::up(&wl);
            let _ = wifi::disconnect(&wl);
            match tokio::task::spawn_blocking(move || trial::run(&wl, &cfg, rounds)).await {
                Ok(Ok(r)) => trial::summary(&r).iter().for_each(|l| eprintln!("[wifi-trial] {l}")),
                Ok(Err(e)) => eprintln!("[wifi-trial] stopped: {e:#}"),
                Err(e) => eprintln!("[wifi-trial] stopped: {e}"),
            }
        }
        let want = wifi_want();
        match bring_up_known(timeout, want).await {
            Ok(i) => eprintln!("[wifi-trial] done, back online: {i}"),
            Err(e) => eprintln!("[wifi-trial] done, not back online yet: {e:#}"),
        }
    });
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn wifi_trial(_ssid: &str, _rounds: u32, _timeout: Duration) -> Result<()> {
    Err(anyhow!("Wi‑Fi works only on Linux"))
}

/// 联上网之后的样子。
#[derive(Debug, Clone)]
pub struct NetInfo {
    pub ifname: String,
    pub ip: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub lease_secs: u32,
}

impl std::fmt::Display for NetInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}/{}", self.ifname, self.ip, mask_bits(self.mask))?;
        if let Some(gw) = self.gateway {
            write!(f, " gateway {gw}")?;
        }
        if !self.dns.is_empty() {
            let d: Vec<String> = self.dns.iter().map(|d| d.to_string()).collect();
            write!(f, " DNS {}", d.join(","))?;
        }
        Ok(())
    }
}

fn mask_bits(m: Ipv4Addr) -> u32 {
    u32::from(m).count_ones()
}

static STATE: RwLock<Option<NetInfo>> = RwLock::new(None);
/// 想连的 Wi‑Fi（最后一次 bring_up 给的）。掉线了 [`keep`] 照它重连。
#[cfg(target_os = "linux")]
static WANT: std::sync::Mutex<Option<WifiCfg>> = std::sync::Mutex::new(None);
/// 连上过的 Wi‑Fi，最近连的在前（[`set_known`]）。想连的那个附近没有时，[`bring_up_known`] 从这里挑。
#[cfg(target_os = "linux")]
static KNOWN: std::sync::Mutex<Vec<WifiCfg>> = std::sync::Mutex::new(Vec::new());
/// 租约是什么时候拿的：过半就续。
#[cfg(target_os = "linux")]
static LEASED_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// 同一时刻只有一个在配网卡（开机、屏上换网、掉线重连）。
#[cfg(target_os = "linux")]
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 让 Wi‑Fi 歇着（ADR 0091）：合着盖时省电。[`keep`] 照它断开或重连。
static REST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(target_os = "linux")]
static REST_CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// 歇着（`true`）：断开 Wi‑Fi、放下无线网卡，不重连。`false`：拉起来，连回去。有线的网不动。
pub fn rest(on: bool) {
    if REST.swap(on, std::sync::atomic::Ordering::SeqCst) != on {
        #[cfg(target_os = "linux")]
        REST_CHANGED.notify_one();
    }
}

/// 现在联着的网。
pub fn current() -> Option<NetInfo> {
    STATE.read().unwrap().clone()
}

/// 现在连着的 Wi‑Fi 信号多强（dBm，越接近 0 越强）。没连 Wi‑Fi、读不到是 None。读内核的 /proc/net/wireless。
pub fn signal_dbm() -> Option<i32> {
    let ifname = current()?.ifname;
    parse_wireless(&std::fs::read_to_string("/proc/net/wireless").ok()?, &ifname)
}

/// /proc/net/wireless 里这块网卡的信号。头两行是表头，后面一行一块：`wlan0: 0000   54.  -56.  -256 …`。
fn parse_wireless(text: &str, ifname: &str) -> Option<i32> {
    text.lines().skip(2).find_map(|l| {
        let (name, rest) = l.trim().split_once(':')?;
        if name != ifname {
            return None;
        }
        let level: f32 = rest.split_whitespace().nth(2)?.trim_end_matches('.').parse().ok()?;
        Some(level as i32)
    })
}

/// 连哪个 Wi‑Fi（名字和口令）。None 就只用有线。
#[derive(Clone)]
pub struct WifiCfg {
    pub ssid: String,
    /// 空的是没有密码的 Wi‑Fi。这种不存：重启以后要人再选。
    pub psk: String,
}

/// 设连上过的 Wi‑Fi，最近连的在前。开机时和每次存了新的网以后调。
pub fn set_known(known: Vec<WifiCfg>) {
    #[cfg(target_os = "linux")]
    {
        *KNOWN.lock().unwrap() = known;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = known;
}

/// 存过的 Wi‑Fi 的名字（[`set_known`]），最近连的在前。不带口令。
pub fn known_ssids() -> Vec<String> {
    #[cfg(target_os = "linux")]
    return KNOWN.lock().unwrap().iter().map(|k| k.ssid.clone()).collect();
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// 现在想连的 Wi‑Fi 的名字（最后一次 bring_up 给的，或者 [`bring_up_known`] 换成的）。
pub fn wifi_ssid() -> Option<String> {
    #[cfg(target_os = "linux")]
    return WANT.lock().unwrap().as_ref().map(|w| w.ssid.clone());
    #[cfg(not(target_os = "linux"))]
    None
}

/// 现在想连的 Wi‑Fi，带口令：重新连它时用。
pub fn wifi_want() -> Option<WifiCfg> {
    #[cfg(target_os = "linux")]
    return WANT.lock().unwrap().clone();
    #[cfg(not(target_os = "linux"))]
    None
}

/// 现在想连的是一个没有密码的 Wi‑Fi 时，给出它。它没存过（重启就忘），换网没换成时照它退回去。
pub fn wifi_open() -> Option<WifiCfg> {
    wifi_want().filter(|w| w.psk.is_empty())
}

/// 挑一个连：想连的附近有，或者什么都没扫到，就连想连的；不然连附近有的、最近连过的那个。都不在附近还是想连的。
/// 名字和加密方式都对才算有：存了口令的，附近只有一个没有密码的同名热点，不算。
pub fn pick(want: WifiCfg, known: &[WifiCfg], seen: &[Network]) -> WifiCfg {
    let there = |w: &WifiCfg| {
        let security = if w.psk.is_empty() { nl80211::Security::Open } else { nl80211::Security::Psk };
        seen.iter().any(|n| n.ssid == w.ssid && n.security == security)
    };
    if seen.is_empty() || there(&want) {
        return want;
    }
    known.iter().find(|k| there(k)).cloned().unwrap_or(want)
}

/// 开机、掉线重连用：想连的附近没有时，先扫一遍，连附近有的、连上过的那个（[`set_known`]）。
/// 人在屏上选的网走 [`bring_up`]：不换成别的。
#[cfg(target_os = "linux")]
pub async fn bring_up_known(timeout: Duration, want: Option<WifiCfg>) -> Result<NetInfo> {
    let want = match want {
        Some(w) => Some(roam(w).await),
        None => None,
    };
    bring_up(timeout, want).await
}

#[cfg(not(target_os = "linux"))]
pub async fn bring_up_known(timeout: Duration, want: Option<WifiCfg>) -> Result<NetInfo> {
    bring_up(timeout, want).await
}

/// 只记着一个网时不扫（扫一次要好几秒）。没有无线网卡、扫不了，照想连的。
#[cfg(target_os = "linux")]
async fn roam(want: WifiCfg) -> WifiCfg {
    let known = KNOWN.lock().unwrap().clone();
    if !known.iter().any(|k| k.ssid != want.ssid) {
        return want;
    }
    let Some(wl) = wifi::first_wireless() else { return want };
    let scanned = tokio::task::spawn_blocking(move || -> Result<Vec<Network>> {
        ifconfig::up(&wl)?;
        // 连着网时扫得慢（每个信道都要离开再回来）：先断开。反正接着要重连。
        wifi::disconnect(&wl)?;
        wifi::scan(&wl, Duration::from_secs(10))
    })
    .await;
    let seen = match scanned {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => {
            eprintln!("[wifi] cannot scan for networks, connecting to the same one: {e:#}");
            return want;
        }
        Err(_) => return want,
    };
    let old = want.ssid.clone();
    let got = pick(want, &known, &seen);
    if got.ssid != old {
        eprintln!("[wifi] {old} is not nearby, connecting to the known network {}", got.ssid);
    }
    got
}

/// 附近的一个 Wi‑Fi（同名的几个热点算一个）。
#[derive(Debug, Clone, PartialEq)]
pub struct Network {
    pub ssid: String,
    pub signal_dbm: i32,
    /// 用哪种加密。[`nl80211::Security`] 的头两种我们连得了。
    pub security: nl80211::Security,
}

/// 屏上扫附近的网，最多等多久。扫完了马上回，不等满。
/// 连着网时 RG34XXSP 的 rtw88 在内核里一个信道一个信道地扫，扫一两个就回原来的信道停 0.2 秒，照内核的停留时间算全程要十几秒。
/// 5 GHz 排在 2.4 GHz 后面：以前等 10 秒，149 到 165 信道常常来不及扫，开在那里的手机热点列不出来。
pub const SCAN_WAIT: Duration = Duration::from_secs(25);

/// 扫一遍附近的 Wi‑Fi，信号强的在前。没有无线网卡就报错。
#[cfg(target_os = "linux")]
pub async fn scan_wifi(timeout: Duration) -> Result<Vec<Network>> {
    let wl = wifi::first_wireless().ok_or_else(|| anyhow!("no wireless network card"))?;
    ifconfig::up(&wl)?;
    tokio::task::spawn_blocking(move || wifi::scan(&wl, timeout)).await?
}

#[cfg(not(target_os = "linux"))]
pub async fn scan_wifi(_timeout: Duration) -> Result<Vec<Network>> {
    Err(anyhow!("Wi‑Fi scan works only on Linux"))
}

/// 停掉正在扫的那一遍：等着它的 [`scan_wifi`] 马上回来。没在扫、驱动停不了都不算错，那就等它扫完。
#[cfg(target_os = "linux")]
pub async fn stop_scan() {
    let Some(wl) = wifi::first_wireless() else { return };
    let _ = tokio::task::spawn_blocking(move || wifi::stop_scan(&wl)).await;
}

#[cfg(not(target_os = "linux"))]
pub async fn stop_scan() {}

/// 扫一遍附近的 Wi‑Fi，扫到的热点一个不少，带信息元素原样（ADR 0078）。没有无线网卡就报错。
/// 同一时刻只扫一次；上一次扫完不到 [`RESCAN`]，不再扫，直接读内核留着的结果：扫描时网卡要离开自己的信道，扫多了自己的网会卡。
#[cfg(target_os = "linux")]
pub async fn scan_bss(timeout: Duration) -> Result<Vec<nl80211::Bss>> {
    static LAST: tokio::sync::Mutex<Option<std::time::Instant>> = tokio::sync::Mutex::const_new(None);
    let wl = wifi::first_wireless().ok_or_else(|| anyhow!("no wireless network card"))?;
    let mut last = LAST.lock().await;
    if last.is_some_and(|t| t.elapsed() < RESCAN) {
        return tokio::task::spawn_blocking(move || wifi::last_scan(&wl)).await?;
    }
    ifconfig::up(&wl)?;
    let r = tokio::task::spawn_blocking(move || wifi::scan_all(&wl, timeout)).await?;
    *last = Some(std::time::Instant::now());
    r
}

#[cfg(not(target_os = "linux"))]
pub async fn scan_bss(_timeout: Duration) -> Result<Vec<nl80211::Bss>> {
    Err(anyhow!("Wi‑Fi scan works only on Linux"))
}

/// 两次扫描至少隔多久（[`scan_bss`]）。
pub const RESCAN: Duration = Duration::from_secs(10);

/// 现在连着的 Wi‑Fi：热点和它那头的 station（ADR 0078）。没有无线网卡是 Err，没连着是 Ok(None)。
#[cfg(target_os = "linux")]
pub fn wifi_link() -> Result<Option<(nl80211::Bss, Option<nl80211::Station>)>> {
    let wl = wifi::first_wireless().ok_or_else(|| anyhow!("no wireless network card"))?;
    wifi::link_now(&wl)
}

#[cfg(not(target_os = "linux"))]
pub fn wifi_link() -> Result<Option<(nl80211::Bss, Option<nl80211::Station>)>> {
    Err(anyhow!("Wi‑Fi works only on Linux"))
}

/// 无线网卡每个信道的忙闲（ADR 0078）。没有网卡、驱动不给是空的。
pub fn wifi_survey() -> Vec<nl80211::Survey> {
    #[cfg(target_os = "linux")]
    return wifi::first_wireless().map(|wl| wifi::survey(&wl)).unwrap_or_default();
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// 用 DHCP 把第一块网卡配好。整个过程最多等 `timeout`。
#[cfg(not(target_os = "linux"))]
pub async fn bring_up(_timeout: Duration, _wifi: Option<WifiCfg>) -> Result<NetInfo> {
    Err(anyhow!("QingOS manages the network only on Linux. Here the host system does"))
}

/// 把网卡配好：给了 Wi‑Fi 就先连热点（纯 Rust 的 WPA2 握手），再 DHCP；没给或者没无线网卡就用第一块有线的。
/// 整个过程最多等 `timeout`。开机调一次；屏上换 Wi‑Fi 时再调。
#[cfg(target_os = "linux")]
pub async fn bring_up(timeout: Duration, wifi: Option<WifiCfg>) -> Result<NetInfo> {
    let _busy = BUSY.lock().await;
    *WANT.lock().unwrap() = wifi.clone();
    ifconfig::up("lo").ok();
    let started = std::time::Instant::now();
    // UNO Q 的无线网卡要等 modem 起来才有：先起 modem 的两个帮手，让 modem 启动，再等网卡出来。
    let modem = match tokio::task::spawn_blocking(modem::start).await? {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[modem] cannot start: {e:#}");
            false
        }
    };
    // 配了 Wi‑Fi 就等无线网卡出来，出来了马上往下走。UNO Q 要等 modem，最多 30 秒；别的最多 10 秒。
    // SDIO 的网卡要等固件加载完：Long Mini 上开机 1.8 到 3 秒才有。只看一眼的话，晚了半秒就当成没有网卡，
    // 先离线，配网热点再占住网卡 10 分钟（12-10 真机上屏上写没连上，618 秒才连上）。
    let wireless = match (wifi.is_some(), modem) {
        (true, true) => wait_wireless(timeout.min(Duration::from_secs(30))).await,
        (true, false) => wait_wireless(timeout.min(Duration::from_secs(10))).await,
        (false, _) => wifi::first_wireless(),
    };
    let tries = if wifi.is_some() && wireless.is_some() { dhcp::TRIES_WIFI } else { dhcp::TRIES };
    let ifname = match (wifi, wireless) {
        (Some(w), Some(wl)) => {
            ifconfig::up(&wl)?;
            // 屏上换网络时 bring_up 会再来一次：先断开现在连着的。
            wifi::disconnect(&wl)?;
            let cfg = wifi::WifiCfg { ssid: w.ssid, psk: w.psk };
            // 连热点是同步的 socket 活，别占住 tokio 的线程。
            let link = tokio::task::spawn_blocking(move || wifi::connect(&wl, &cfg, timeout)).await??;
            eprintln!("[wifi] connected {} ({} dBm)", link.ifname, link.signal_dbm);
            link.ifname
        }
        (Some(_), None) => {
            eprintln!("[wifi] Wi‑Fi is configured but there is no wireless network card. Using the wired network");
            ifconfig::first_interface()?
        }
        (None, _) => ifconfig::first_interface()?,
    };
    let timeout = timeout.saturating_sub(started.elapsed()).max(Duration::from_secs(tries.iter().sum::<u64>() + 1));
    ifconfig::up(&ifname)?;
    let mac = ifconfig::hwaddr(&ifname)?;

    let lease = match tokio::time::timeout(timeout, dhcp::obtain(&ifname, mac, tries)).await {
        Ok(Ok(l)) => l,
        // 没有 DHCP（网线直接插电脑上）：给自己一个链路本地地址 169.254.x.y，mDNS 照样叫得出名字，
        // 控制台照样能开；只是上不了外网。地址从 MAC 算，每次一样。
        other => {
            let why = match other {
                Ok(Err(e)) => e.to_string(),
                _ => format!("no address in {timeout:?}"),
            };
            let ip = Ipv4Addr::new(169, 254, mac[4].clamp(1, 254), mac[5].clamp(1, 254));
            let mask = Ipv4Addr::new(255, 255, 0, 0);
            ifconfig::set_addr(&ifname, ip, mask)?;
            let info = NetInfo {
                ifname,
                ip,
                mask,
                gateway: None,
                dns: Vec::new(),
                lease_secs: 0,
            };
            *STATE.write().unwrap() = Some(info.clone());
            return Err(anyhow!(
                "{why}. Using the link-local address {ip} for now (visible only on the local network)"
            ));
        }
    };

    apply(ifname, lease)
}

/// 用一个租约：设地址、默认路由，记下来。
#[cfg(target_os = "linux")]
fn apply(ifname: String, lease: dhcp::Lease) -> Result<NetInfo> {
    ifconfig::set_addr(&ifname, lease.ip, lease.mask)?;
    if let Some(gw) = lease.gateway {
        ifconfig::add_default_route(gw)?;
    }
    let info = NetInfo {
        ifname,
        ip: lease.ip,
        mask: lease.mask,
        gateway: lease.gateway,
        dns: lease.dns,
        lease_secs: lease.lease_secs,
    };
    *STATE.write().unwrap() = Some(info.clone());
    *LEASED_AT.lock().unwrap() = Some(std::time::Instant::now());
    Ok(info)
}

/// [`keep`] 看到的变化。
pub enum Change {
    /// 网断了（网卡没有载波：热点没了、网线拔了）。里面是网卡名。
    Lost(String),
    /// 重连上了，或者续租以后地址变了。
    Back(NetInfo),
}

/// 网卡有没有连着（热点关联着，或者网线插着）。
#[cfg(target_os = "linux")]
fn carrier(ifname: &str) -> bool {
    std::fs::read_to_string(format!("/sys/class/net/{ifname}/carrier")).map(|s| s.trim() == "1").unwrap_or(false)
}

/// 一直看着网：每 10 秒看一次网卡。断了就照最后一次的配置重连，间隔 10 秒起、每次翻倍、最多 5 分钟；
/// 开机就没联上的也算断了，一样重试。租约过了一半就续（重新要一次地址）。有变化调 `on`。
/// 只看载波不够：载波在、包却不通也有（11-20 RG34XXSP 上屏写「已连接」，ping 不通，查不了更新）。
/// 所以每 10 秒 ping 一下网关；这次连上以后 ping 通过的网关连着三次（30 秒）不回，就断开，照断了重连。
/// 别人在配网卡（屏上换网）时不插手。设备上开机联网之后调一次，不返回。
#[cfg(target_os = "linux")]
pub async fn keep(timeout: Duration, on: impl Fn(Change)) {
    const TICK: Duration = Duration::from_secs(10);
    const MAX_WAIT: Duration = Duration::from_secs(300);
    // 开机时没联上网就从「断了」算起：之后不管谁把网连上（配网热点、屏上连 Wi‑Fi），都报一次 Back。
    let mut lost = current().filter(|i| i.lease_secs > 0).is_none();
    let mut wait = TICK;
    // 开机没联上：和以前一样先等一轮再重连（开机刚试过）。
    let mut next_try = std::time::Instant::now() + if lost { wait } else { Duration::ZERO };
    // 网关回过 ping 没有（有的网关不回 ping：那就不靠它判断），连着几次没回。
    let (mut gw_answers, mut gw_misses) = (false, 0u32);
    let mut resting = false;
    loop {
        tokio::select! {
            _ = tokio::time::sleep(TICK) => {}
            _ = REST_CHANGED.notified() => {}
        }
        // 歇着（ADR 0091）：断开、放下无线网卡，不重连。不歇了马上重连，不等退避。
        let want_rest = REST.load(std::sync::atomic::Ordering::SeqCst);
        if want_rest && !resting {
            // 别人正在连：等它连完再放下，免得它连上以后网卡一直开着。
            let _busy = BUSY.lock().await;
            // 等的时候可能又打开了。
            if REST.load(std::sync::atomic::Ordering::SeqCst) {
                resting = true;
                if let Some(wl) = wifi::first_wireless() {
                    eprintln!("[net] Wi‑Fi rests, {wl} goes down");
                    let _ = wifi::disconnect(&wl);
                    if let Err(e) = ifconfig::down(&wl) {
                        eprintln!("[net] cannot bring {wl} down: {e:#}");
                    }
                }
            }
        }
        if !want_rest && resting {
            resting = false;
            eprintln!("[net] Wi‑Fi rest is over");
            wait = TICK;
            next_try = std::time::Instant::now();
        }
        if BUSY.try_lock().is_err() {
            continue;
        }
        // 链路本地地址（lease_secs 是 0）不算联上：DHCP 没拿到，接着试。
        let now_up = current().filter(|i| i.lease_secs > 0 && carrier(&i.ifname));
        if let Some(info) = now_up {
            // 断着的时候别处把网连上了：也报一次，屏上的图标、地址才跟着换（11-21 真机上连着网，顶上还是没网）。
            if lost {
                eprintln!("[net] online: {info}");
                on(Change::Back(info.clone()));
            }
            lost = false;
            wait = TICK;
            if let Some(gw) = info.gateway {
                if tokio::task::spawn_blocking(move || ping(gw, Duration::from_secs(2))).await.unwrap_or(false) {
                    gw_answers = true;
                    gw_misses = 0;
                } else if gw_answers {
                    gw_misses += 1;
                    if gw_misses >= 3 {
                        eprintln!("[net] gateway {gw} did not answer ping for 30 s: the carrier is up but no packets pass. Disconnecting and connecting again");
                        (gw_answers, gw_misses) = (false, 0);
                        let _ = wifi::disconnect(&info.ifname);
                        continue;
                    }
                }
            }
            let half = Duration::from_secs(u64::from(info.lease_secs) / 2);
            if LEASED_AT.lock().unwrap().is_some_and(|t| t.elapsed() >= half) {
                match renew(&info.ifname, timeout).await {
                    Ok(new) if new.ip != info.ip => {
                        eprintln!("[net] lease renewed, the address changed: {} → {}", info.ip, new.ip);
                        on(Change::Back(new));
                    }
                    Ok(_) => eprintln!("[net] lease renewed ({})", info.ip),
                    // 续不上不动地址：下一轮再续；租约真到期之前多半能续上。
                    Err(e) => eprintln!("[net] cannot renew the lease: {e:#}"),
                }
            }
            continue;
        }
        if !lost {
            lost = true;
            (gw_answers, gw_misses) = (false, 0);
            let name = current().map(|i| i.ifname).unwrap_or_default();
            eprintln!("[net] offline ({name}), connecting again in {} s", wait.as_secs());
            on(Change::Lost(name));
            next_try = std::time::Instant::now() + if resting { Duration::ZERO } else { wait };
        }
        if resting {
            continue;
        }
        if std::time::Instant::now() < next_try {
            continue;
        }
        let want = WANT.lock().unwrap().clone();
        // 换了地方（掉线是因为离开了原来那个网）：连附近连上过的。
        match bring_up_known(timeout, want).await {
            Ok(info) => {
                eprintln!("[net] online again: {info}");
                lost = false;
                wait = TICK;
                on(Change::Back(info));
            }
            Err(e) => {
                wait = (wait * 2).min(MAX_WAIT);
                next_try = std::time::Instant::now() + wait;
                eprintln!("[net] cannot connect again: {e:#}. Trying again in {} s", wait.as_secs());
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub async fn keep(_timeout: Duration, _on: impl Fn(Change)) {}

/// ping 一下（ICMP echo，原始 socket，要 root）。`wait` 内收到这台回的就是 true。
#[cfg(target_os = "linux")]
fn ping(to: Ipv4Addr, wait: Duration) -> bool {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: 标准的 socket 调用，fd 交给 OwnedFd 关。
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::IPPROTO_ICMP) };
    if fd < 0 {
        return false;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let id = (std::process::id() as u16) ^ 0x5147;
    let pkt = echo_request(id, 1);
    let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    addr.sin_family = libc::AF_INET as libc::sa_family_t;
    addr.sin_addr.s_addr = u32::from_ne_bytes(to.octets());
    let n = unsafe { libc::sendto(fd.as_raw_fd(), pkt.as_ptr() as *const libc::c_void, pkt.len(), 0, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as u32) };
    if n < 0 {
        return false;
    }
    let deadline = std::time::Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        let mut pfd = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut pfd, 1, left.as_millis() as i32) } <= 0 {
            return false;
        }
        let mut buf = [0u8; 1500];
        let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
        if n > 0 && is_echo_reply(&buf[..n as usize], to, id) {
            return true;
        }
    }
}

/// ICMP echo 请求：类型 8，带校验和。
#[cfg(any(target_os = "linux", test))]
fn echo_request(id: u16, seq: u16) -> Vec<u8> {
    let mut p = vec![8, 0, 0, 0];
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(b"qing");
    let sum = inet_checksum(&p);
    p[2..4].copy_from_slice(&sum.to_be_bytes());
    p
}

/// 原始 socket 收到的（带 IP 头）是不是 `from` 回给 `id` 的 echo 回答。
#[cfg(any(target_os = "linux", test))]
fn is_echo_reply(ip: &[u8], from: Ipv4Addr, id: u16) -> bool {
    let Some(&vihl) = ip.first() else { return false };
    let ihl = usize::from(vihl & 0x0f) * 4;
    ip.len() >= ihl + 8 && ip.len() >= 20 && ip[12..16] == from.octets() && ip[ihl] == 0 && ip[ihl + 4..ihl + 6] == id.to_be_bytes()
}

#[cfg(any(target_os = "linux", test))]
fn inet_checksum(b: &[u8]) -> u16 {
    let mut sum: u32 = b.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))).sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// 续租：在同一块网卡上重新要一次地址。
#[cfg(target_os = "linux")]
async fn renew(ifname: &str, timeout: Duration) -> Result<NetInfo> {
    let _busy = BUSY.lock().await;
    let mac = ifconfig::hwaddr(ifname)?;
    let lease = tokio::time::timeout(timeout, dhcp::obtain(ifname, mac, dhcp::TRIES)).await.map_err(|_| anyhow!("not renewed in {timeout:?}"))??;
    apply(ifname.to_string(), lease)
}

/// 等无线网卡出来（modem 刚启动、SDIO 的固件没加载完时还没有）。
#[cfg(target_os = "linux")]
async fn wait_wireless(wait: Duration) -> Option<String> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        if let Some(w) = wifi::first_wireless() {
            return Some(w);
        }
        if std::time::Instant::now() >= deadline {
            eprintln!("[wifi] no wireless network card after {wait:?}");
            return None;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// 给能力进程的环境变量：它们没有我们的内存，用这个找 DNS。
pub fn dns_env() -> Option<String> {
    let dns = dns_servers();
    (!dns.is_empty()).then(|| {
        dns.iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(",")
    })
}

/// 该用哪些 DNS：先看联网结果，再看 QING_DNS 环境变量。都没有就是空，走系统的。
pub fn dns_servers() -> Vec<Ipv4Addr> {
    if let Some(info) = current() {
        if !info.dns.is_empty() {
            return info.dns;
        }
    }
    std::env::var("QING_DNS")
        .ok()
        .map(|s| s.split(',').filter_map(|p| p.trim().parse().ok()).collect())
        .unwrap_or_default()
}

/// 解析一个名字。有自己的 DNS 就用自己的，没有就问系统。
pub async fn resolve(name: &str) -> Result<Vec<IpAddr>> {
    if let Ok(ip) = name.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    let servers = dns_servers();
    if servers.is_empty() {
        let addrs = tokio::net::lookup_host((name, 0)).await?;
        return Ok(addrs.map(|a| a.ip()).collect());
    }
    let mut last = anyhow!("no DNS");
    for server in servers {
        match dns::lookup_a(name, server, Duration::from_secs(3)).await {
            Ok(ips) if !ips.is_empty() => return Ok(ips.into_iter().map(IpAddr::V4).collect()),
            Ok(_) => last = anyhow!("{name} has no A record"),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// 给 reqwest 用的解析器：`Client::builder().dns_resolver(Arc::new(Resolver))`。
#[derive(Clone, Copy, Default)]
pub struct Resolver;

impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let ips = resolve(name.as_str())
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            let addrs: reqwest::dns::Addrs =
                Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}

/// 借电脑的网（docs/adr/0055 的调试线上）：板子的 Wi‑Fi 还没通时，设备经调试线上电脑开的 HTTP 代理出门。
/// 只在开发者模式下认，地址从内核命令行来：`qing.proxy=http://192.168.7.100:8888`。没写、不是开发者模式都是 None。
/// 电脑那头的代理要会 CONNECT，还要在 `GET http://qing.time/` 时回一个 `X-Unix-Time` 头（借网时对时用，见 [`usbline`]）。
pub fn dev_proxy() -> Option<String> {
    static PROXY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    PROXY
        .get_or_init(|| {
            if std::env::var("QING_DEV").as_deref() != Ok("1") {
                return None;
            }
            proxy_in(&std::fs::read_to_string("/proc/cmdline").unwrap_or_default())
        })
        .clone()
}

/// 内核命令行里的 `qing.proxy=`。只认 http:// 开头的。
fn proxy_in(cmdline: &str) -> Option<String> {
    cmdline.split_whitespace().find_map(|kv| kv.strip_prefix("qing.proxy=")).filter(|v| v.starts_with("http://") && v.len() > 7).map(str::to_string)
}

/// 一个用我们 DNS 的 HTTP 客户端。镜像里没有 /etc/ssl，根证书编在程序里。一个请求最多等二十秒。
pub fn http_client() -> Result<reqwest::Client> {
    http_client_waiting(Duration::from_secs(20))
}

/// 同上，一个请求最多等 `total`。
pub fn http_client_waiting(total: Duration) -> Result<reqwest::Client> {
    Ok(builder().timeout(total).build()?)
}

/// 下大文件（升级包）用：不限总时长，30 秒一个字节都没收到才算断。
/// 总共限 20 秒的话，30 MB 的内核要网速一直在 1.5 MB/s 以上才下得完（12-10 Long Mini 上下 Image 超时，升级没成）。
pub fn http_client_download() -> Result<reqwest::Client> {
    Ok(builder().read_timeout(Duration::from_secs(30)).build()?)
}

fn builder() -> reqwest::ClientBuilder {
    let mut b = reqwest::Client::builder()
        .dns_resolver(std::sync::Arc::new(Resolver))
        // Wi‑Fi 掉了，连接的请求石沉大海：五秒连不上就算没网，不等满二十秒。
        .connect_timeout(Duration::from_secs(5));
    // 借电脑的网：名字由代理去查，设备自己不用有 DNS。
    // 设备自己有网（Wi‑Fi 连上了）就不借：拔了调试线代理就没了，不能连着 Wi‑Fi 还上不了网（2026-11-29 Kindle 上）。
    if let Some(p) = dev_proxy() {
        b = b.proxy(reqwest::Proxy::custom(move |_| if own_route(&std::fs::read_to_string("/proc/net/route").unwrap_or_default()) { None } else { Some(p.clone()) }));
    }
    b
}

/// 路由表（/proc/net/route 的样子）里有没有一条默认路由。调试线上的网卡没有默认路由，所以有就是设备自己有网。
fn own_route(table: &str) -> bool {
    table.lines().skip(1).any(|l| {
        let mut f = l.split_whitespace();
        matches!((f.next(), f.next()), (Some(_), Some("00000000")))
    })
}

#[cfg(test)]
mod tests {
    use super::nl80211::Security;

    #[test]
    fn own_default_route_means_no_borrowing() {
        let head = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";
        assert!(!super::own_route(&format!("{head}usb0\t0007A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n")), "只有调试线那一段");
        assert!(super::own_route(&format!("{head}wlan0\t00000000\t0158A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0\nusb0\t0007A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n")));
        assert!(!super::own_route(""));
    }

    #[test]
    fn proxy_comes_from_the_kernel_command_line() {
        assert_eq!(super::proxy_in("console=ttymxc0 qing.dev=1 qing.proxy=http://192.168.7.100:8888 quiet").as_deref(), Some("http://192.168.7.100:8888"));
        assert_eq!(super::proxy_in("qing.dev=1"), None);
        assert_eq!(super::proxy_in("qing.proxy=socks5://x:1"), None, "只认 http 的代理");
        assert_eq!(super::proxy_in("qing.proxy=http://"), None);
    }

    /// ping 的包：校验和对（整包再算一遍是 0），回答认得出是谁回给谁的。
    #[test]
    fn echo_packets() {
        let p = super::echo_request(0x1234, 1);
        assert_eq!(p[0], 8);
        assert_eq!(super::inet_checksum(&p), 0, "带上校验和再算是 0");
        let gw = std::net::Ipv4Addr::new(192, 168, 1, 254);
        let mut reply = vec![0x45, 0, 0, 32, 0, 0, 0, 0, 64, 1, 0, 0, 192, 168, 1, 254, 192, 168, 1, 154];
        reply.extend_from_slice(&[0, 0, 0, 0, 0x12, 0x34, 0, 1]);
        assert!(super::is_echo_reply(&reply, gw, 0x1234));
        assert!(!super::is_echo_reply(&reply, gw, 0x9999), "别人的 id");
        assert!(!super::is_echo_reply(&reply, std::net::Ipv4Addr::new(10, 0, 0, 1), 0x1234), "别的地址回的");
        reply[20] = 3; // 不可达
        assert!(!super::is_echo_reply(&reply, gw, 0x1234));
        assert!(!super::is_echo_reply(&reply[..10], gw, 0x1234), "太短");
    }

    fn w(ssid: &str) -> super::WifiCfg {
        super::WifiCfg { ssid: ssid.into(), psk: format!("{ssid}-psk") }
    }

    /// 11-20 RG34XXSP：在家连过两个网，回到办公室只记得最后一个，连不上。想连的不在附近时，连附近有的、最近连过的。
    #[test]
    fn picks_a_known_network_nearby() {
        let known = [w("home"), w("cafe"), w("office")];
        let net = |ssid: &str, security| super::Network { ssid: ssid.into(), signal_dbm: -50, security };
        let seen = |s: &[&str]| s.iter().map(|x| net(x, Security::Psk)).collect::<Vec<_>>();
        assert_eq!(super::pick(w("home"), &known, &seen(&["office", "other"])).ssid, "office");
        assert_eq!(super::pick(w("home"), &known, &seen(&["office", "cafe"])).psk, "cafe-psk");
        // 想连的在附近：不换。
        assert_eq!(super::pick(w("home"), &known, &seen(&["office", "home"])).ssid, "home");
        // 认得的都不在、什么都没扫到：还是想连的。
        assert_eq!(super::pick(w("home"), &known, &seen(&["other"])).ssid, "home");
        assert_eq!(super::pick(w("home"), &known, &[]).ssid, "home");
        // 附近只有一个同名的、没有密码的（谁都能开）：不算在附近，连别的认得的。
        assert_eq!(super::pick(w("home"), &known, &[net("home", Security::Open), net("cafe", Security::Psk)]).ssid, "cafe");
        // 想连的是没有密码的：附近的同名热点也没有密码才算。
        let open = super::WifiCfg { ssid: "hotel".into(), psk: String::new() };
        assert_eq!(super::pick(open.clone(), &known, &[net("hotel", Security::Open), net("home", Security::Psk)]).ssid, "hotel");
        assert_eq!(super::pick(open, &known, &[net("hotel", Security::Psk), net("home", Security::Psk)]).ssid, "home");
    }

    #[test]
    fn reads_the_signal_of_our_card() {
        let text = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n  wlan0: 0000   54.  -56.  -256        0      0      0      0     12        0\n";
        assert_eq!(super::parse_wireless(text, "wlan0"), Some(-56));
        assert_eq!(super::parse_wireless(text, "eth0"), None);
    }
}
