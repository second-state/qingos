//! 调试线的网卡（docs/adr/0055）：USB 口当 USB 设备用时，设备这头多一块网卡（qinit 配的 NCM，叫 usb0）。
//!
//! 给它一个固定的地址，再给电脑发一个同网段的地址。电脑上不用配东西，浏览器开 `http://192.168.7.1/` 就是控制台。
//! 不靠 Wi‑Fi、不靠路由器。这块网卡只通到电脑：不给电脑网关和 DNS，设备自己也不经它上网。

use anyhow::Result;
use std::net::Ipv4Addr;
use std::time::Duration;

/// 设备在调试线上的地址。配网热点用的是 192.168.4.x，不和它撞。
pub const ADDR: Ipv4Addr = Ipv4Addr::new(192, 168, 7, 1);
const MASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 0);

/// 这块网卡是不是 USB 设备控制器那头的（gadget）。USB 主机口上插的网卡不算：那是正经的有线网。
pub fn is_gadget(ifname: &str) -> bool {
    is_gadget_at(std::path::Path::new("/sys/class/net"), ifname)
}

fn is_gadget_at(net: &std::path::Path, ifname: &str) -> bool {
    // 设备在 sysfs 里挂在 .../<控制器>/gadget.0/net/usb0 下面。
    std::fs::read_link(net.join(ifname).join("device")).is_ok_and(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("gadget")))
}

fn find() -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net").ok()?.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| is_gadget(n)).collect();
    names.sort();
    names.into_iter().next()
}

/// 等调试线的网卡出来，配地址，给电脑发地址。没有调试线的板子上等一分钟就回去。正常不返回。
pub async fn serve() -> Result<()> {
    let mut ifname = None;
    for _ in 0..60 {
        ifname = find();
        if ifname.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let Some(ifname) = ifname else { return Ok(()) };
    crate::ifconfig::up(&ifname)?;
    crate::ifconfig::set_addr(&ifname, ADDR, MASK)?;
    eprintln!("[net] debug cable: {ifname} is {ADDR}. Connect a computer and open http://{ADDR}/");
    if let Some(proxy) = crate::dev_proxy() {
        eprintln!("[net] using the network of the computer through the debug cable proxy {proxy} (developer mode)");
        tokio::spawn(host_clock(proxy));
    }
    crate::dhcp::serve(&ifname, ADDR, false).await
}

/// 借电脑的网时对时：问代理现在几点。设备的时钟从 1970 年走起，不对时验不了证书。问到以后每小时再问一次。
async fn host_clock(proxy: String) {
    loop {
        match ask_host_time(&proxy).await {
            Ok(unix) => {
                let t = crate::sntp::set_from_host(unix);
                eprintln!("[net] time from the computer on the debug cable, offset {:+.0} s{}", t.offset_secs, if t.clock_set { ", clock set" } else { ", clock not set" });
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
            // 电脑那头的代理可能还没起：过一会儿再问。
            Err(_) => tokio::time::sleep(Duration::from_secs(5)).await,
        }
    }
}

/// `GET http://qing.time/`，代理自己回，带一个 `X-Unix-Time: <秒>` 的头。走明文：这时候时钟不对，TLS 用不了。
async fn ask_host_time(proxy: &str) -> Result<f64> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = proxy.trim_start_matches("http://").trim_end_matches('/');
    let mut s = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr)).await??;
    s.write_all(b"GET http://qing.time/ HTTP/1.1\r\nHost: qing.time\r\nConnection: close\r\n\r\n").await?;
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf)).await;
    parse_host_time(&String::from_utf8_lossy(&buf)).ok_or_else(|| anyhow::anyhow!("the proxy gave no time"))
}

fn parse_host_time(reply: &str) -> Option<f64> {
    let head = reply.split("\r\n\r\n").next()?;
    let v = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("x-unix-time")).map(|(_, v)| v.trim().to_string()))?;
    // 2025 年以前的不会是真的。
    v.parse::<f64>().ok().filter(|t| *t > 1_735_689_600.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_time_is_read_from_the_header() {
        assert_eq!(parse_host_time("HTTP/1.1 200 OK\r\nX-Unix-Time: 1795860000\r\nContent-Length: 0\r\n\r\n"), Some(1795860000.0));
        assert_eq!(parse_host_time("HTTP/1.1 200 OK\r\nx-unix-time: 12\r\n\r\n"), None, "太早的不要");
        assert_eq!(parse_host_time("HTTP/1.1 502 Bad Gateway\r\n\r\n"), None);
    }

    #[test]
    fn only_the_gadget_side_counts() {
        let d = std::env::temp_dir().join(format!("qing-usbline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (name, target) in [("usb0", "../../../gadget.0"), ("eth1", "../../../1-1:1.0"), ("eth0", "../../cac80000.ethernet")] {
            std::fs::create_dir_all(d.join(name)).unwrap();
            std::os::unix::fs::symlink(target, d.join(name).join("device")).unwrap();
        }
        std::fs::create_dir_all(d.join("lo")).unwrap();
        assert!(is_gadget_at(&d, "usb0"));
        assert!(!is_gadget_at(&d, "eth1"), "主机口上插的 USB 网卡是正经的有线网");
        assert!(!is_gadget_at(&d, "eth0"));
        assert!(!is_gadget_at(&d, "lo"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
