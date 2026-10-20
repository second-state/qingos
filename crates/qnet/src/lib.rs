//! 底座里的网络。三件事，全是纯 Rust：
//!
//! - [`ifconfig`]：给网卡配地址、拉起来、加默认路由（几个 ioctl）
//! - [`dhcp`]：DHCP 客户端，发现 → 要 → 拿到地址、网关、DNS
//! - [`dns`]：最小的 DNS 解析，查 A 记录
//! - [`sntp`]：时间同步，联网之后把系统时钟拨准
//! - [`wifi`]：连 WPA2‑PSK 的热点（nl80211 扫描、关联，四次握手，装钥匙），不带 wpa_supplicant
//! - [`modem`]：UNO Q 的 Wi‑Fi 跑在 modem 上，modem 要的两个帮手（rmtfs、TFTP）
//!
//! [`bring_up`] 把三件事串起来；[`Resolver`] 让 reqwest 用我们自己的 DNS，
//! 这样镜像里不用 /etc/resolv.conf，也不碰 glibc 的 NSS。

// 底座的网络（网卡、DHCP、路由、mDNS）直接用 Linux 的 ioctl 和 socket 选项。别的系统（Mac 上跑模拟器）
// 只有解析和 HTTP 客户端，联网走系统的。
#[cfg(target_os = "linux")]
pub mod dhcp;
pub mod dns;
pub mod modem;
pub mod sntp;
#[cfg(target_os = "linux")]
pub mod ifconfig;
#[cfg(target_os = "linux")]
pub mod mdns;
#[cfg(target_os = "linux")]
pub mod wifi;
#[cfg(not(target_os = "linux"))]
pub mod mdns {
    pub fn start(_name: &str, _ip: std::net::Ipv4Addr) -> anyhow::Result<()> {
        anyhow::bail!("mDNS 只在 Linux 上")
    }
}

use anyhow::{anyhow, Result};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::RwLock;
use std::time::Duration;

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
            write!(f, " 网关 {gw}")?;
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

/// 现在联着的网。
pub fn current() -> Option<NetInfo> {
    STATE.read().unwrap().clone()
}

/// 连哪个 Wi‑Fi（名字和口令）。None 就只用有线。
#[derive(Clone)]
pub struct WifiCfg {
    pub ssid: String,
    pub psk: String,
}

/// 附近的一个 Wi‑Fi（同名的几个热点算一个）。
#[derive(Debug, Clone, PartialEq)]
pub struct Network {
    pub ssid: String,
    pub signal_dbm: i32,
    /// 是 WPA2‑PSK（CCMP）。别的（开放的、WPA3、企业认证）我们连不了。
    pub wpa2: bool,
}

/// 扫一遍附近的 Wi‑Fi，信号强的在前。没有无线网卡就报错。
#[cfg(target_os = "linux")]
pub async fn scan_wifi(timeout: Duration) -> Result<Vec<Network>> {
    let wl = wifi::first_wireless().ok_or_else(|| anyhow!("没有无线网卡"))?;
    ifconfig::up(&wl)?;
    tokio::task::spawn_blocking(move || wifi::scan(&wl, timeout)).await?
}

#[cfg(not(target_os = "linux"))]
pub async fn scan_wifi(_timeout: Duration) -> Result<Vec<Network>> {
    Err(anyhow!("扫 Wi‑Fi 只在 Linux 上"))
}

/// 用 DHCP 把第一块网卡配好。整个过程最多等 `timeout`。
#[cfg(not(target_os = "linux"))]
pub async fn bring_up(_timeout: Duration, _wifi: Option<WifiCfg>) -> Result<NetInfo> {
    Err(anyhow!("底座的联网只在 Linux 上；这里走系统的网络"))
}

/// 把网卡配好：给了 Wi‑Fi 就先连热点（纯 Rust 的 WPA2 握手），再 DHCP；没给或者没无线网卡就用第一块有线的。
/// 整个过程最多等 `timeout`。开机调一次；屏上换 Wi‑Fi 时再调。
#[cfg(target_os = "linux")]
pub async fn bring_up(timeout: Duration, wifi: Option<WifiCfg>) -> Result<NetInfo> {
    ifconfig::up("lo").ok();
    let started = std::time::Instant::now();
    // UNO Q 的无线网卡要等 modem 起来才有：先起 modem 的两个帮手，让 modem 启动，再等网卡出来。
    let modem = match tokio::task::spawn_blocking(modem::start).await? {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[modem] 起不来：{e:#}");
            false
        }
    };
    let wireless = if wifi.is_some() && modem { wait_wireless(timeout.min(Duration::from_secs(30))).await } else { wifi::first_wireless() };
    let ifname = match (wifi, wireless) {
        (Some(w), Some(wl)) => {
            ifconfig::up(&wl)?;
            // 屏上换网络时 bring_up 会再来一次：先断开现在连着的。
            wifi::disconnect(&wl)?;
            let cfg = wifi::WifiCfg { ssid: w.ssid, psk: w.psk };
            // 连热点是同步的 socket 活，别占住 tokio 的线程。
            let link = tokio::task::spawn_blocking(move || wifi::connect(&wl, &cfg, timeout)).await??;
            eprintln!("[wifi] 连上 {}（{} dBm）", link.ifname, link.signal_dbm);
            link.ifname
        }
        (Some(_), None) => {
            eprintln!("[wifi] 配了 Wi‑Fi，可没有无线网卡；用有线");
            ifconfig::first_interface()?
        }
        (None, _) => ifconfig::first_interface()?,
    };
    let timeout = timeout.saturating_sub(started.elapsed()).max(Duration::from_secs(5));
    ifconfig::up(&ifname)?;
    let mac = ifconfig::hwaddr(&ifname)?;

    let lease = match tokio::time::timeout(timeout, dhcp::obtain(&ifname, mac)).await {
        Ok(Ok(l)) => l,
        // 没有 DHCP（网线直接插电脑上）：给自己一个链路本地地址 169.254.x.y，mDNS 照样叫得出名字，
        // 控制台照样能开；只是上不了外网。地址从 MAC 算，每次一样。
        other => {
            let why = match other {
                Ok(Err(e)) => e.to_string(),
                _ => format!("{timeout:?} 内没拿到地址"),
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
                "{why}；先用链路本地地址 {ip}（只在局域网里能找到它）"
            ));
        }
    };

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
    Ok(info)
}

/// 等无线网卡出来（modem 刚启动时还没有）。
#[cfg(target_os = "linux")]
async fn wait_wireless(wait: Duration) -> Option<String> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        if let Some(w) = wifi::first_wireless() {
            return Some(w);
        }
        if std::time::Instant::now() >= deadline {
            eprintln!("[wifi] modem 起了，{wait:?} 内没等到无线网卡");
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
    let mut last = anyhow!("没有 DNS");
    for server in servers {
        match dns::lookup_a(name, server, Duration::from_secs(3)).await {
            Ok(ips) if !ips.is_empty() => return Ok(ips.into_iter().map(IpAddr::V4).collect()),
            Ok(_) => last = anyhow!("{name} 没有 A 记录"),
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

/// 一个用我们 DNS 的 HTTP 客户端。镜像里没有 /etc/ssl，根证书编在程序里。
pub fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .dns_resolver(std::sync::Arc::new(Resolver))
        .timeout(Duration::from_secs(20))
        .build()?)
}
