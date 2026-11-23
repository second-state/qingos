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
    eprintln!("[net] 调试线：{ifname} 是 {ADDR}，电脑接上线开 http://{ADDR}/");
    crate::dhcp::serve(&ifname, ADDR, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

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
