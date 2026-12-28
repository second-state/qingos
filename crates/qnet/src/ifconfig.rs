//! 网卡配置：几个 ioctl，不要 netlink，不要 iproute2。

use anyhow::{anyhow, bail, Context, Result};
use std::net::Ipv4Addr;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};

const RTF_UP: u16 = 0x0001;
const RTF_GATEWAY: u16 = 0x0002;

/// /sys/class/net 里第一块有线网卡（不是 lo，不是无线的）。
pub fn first_interface() -> Result<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .context("no /sys/class/net")?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n != "lo")
        // 无线网卡要先连热点才有用（wifi.rs）：这里只找有线的。
        .filter(|n| !std::path::Path::new(&format!("/sys/class/net/{n}/wireless")).exists())
        // 调试线的网卡（ADR 0055）只通到电脑，不经它上网。
        .filter(|n| !crate::usbline::is_gadget(n))
        .collect();
    names.sort();
    names
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no wired network card"))
}

/// 网卡的 MAC。
pub fn hwaddr(ifname: &str) -> Result<[u8; 6]> {
    let s = std::fs::read_to_string(format!("/sys/class/net/{ifname}/address"))?;
    let bytes: Vec<u8> = s
        .trim()
        .split(':')
        .map(|h| u8::from_str_radix(h, 16))
        .collect::<Result<_, _>>()
        .context("bad MAC format")?;
    bytes.try_into().map_err(|_| anyhow!("bad MAC length"))
}

/// 换网卡的 MAC。网卡要先放下来。
pub fn set_hwaddr(ifname: &str, mac: [u8; 6]) -> Result<()> {
    let fd = control_socket()?;
    let mut req = ifreq(ifname)?;
    // SAFETY: 全零的 sockaddr 是合法值；下面逐字段填。
    let mut sa: libc::sockaddr = unsafe { std::mem::zeroed() };
    sa.sa_family = libc::ARPHRD_ETHER as libc::sa_family_t;
    for (dst, src) in sa.sa_data.iter_mut().zip(mac) {
        *dst = src as libc::c_char;
    }
    req.ifr_ifru.ifru_hwaddr = sa;
    ioctl(&fd, libc::SIOCSIFHWADDR, &mut req as *mut _ as *mut _, "set the MAC address")
}

fn control_socket() -> Result<OwnedFd> {
    // SAFETY: 标准的 socket(2)。
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
    if fd < 0 {
        bail!("cannot open the control socket: {}", std::io::Error::last_os_error());
    }
    // SAFETY: fd 刚由 socket(2) 返回，归我们所有。
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn ifreq(ifname: &str) -> Result<libc::ifreq> {
    if ifname.len() >= libc::IFNAMSIZ {
        bail!("the network card name is too long: {ifname}");
    }
    // SAFETY: ifreq 是普通的 C 结构体，全零是合法值。
    let mut req: libc::ifreq = unsafe { std::mem::zeroed() };
    for (dst, src) in req.ifr_name.iter_mut().zip(ifname.bytes()) {
        *dst = src as libc::c_char;
    }
    Ok(req)
}

fn sockaddr_in(ip: Ipv4Addr) -> libc::sockaddr {
    // SAFETY: 全零的 sockaddr_in 是合法值；下面逐字段填。
    let mut sin: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    sin.sin_family = libc::AF_INET as libc::sa_family_t;
    sin.sin_addr = libc::in_addr {
        s_addr: u32::from(ip).to_be(),
    };
    // SAFETY: sockaddr_in 和 sockaddr 同样大小，这是 socket API 约定的转换。
    unsafe { std::mem::transmute::<libc::sockaddr_in, libc::sockaddr>(sin) }
}

fn ioctl(fd: &OwnedFd, req: libc::c_ulong, arg: *mut libc::c_void, what: &str) -> Result<()> {
    // SAFETY: arg 指向的结构体和 req 对应的 ioctl 是配套的，由调用处保证。
    let r = unsafe { libc::ioctl(fd.as_raw_fd(), req as _, arg) };
    if r < 0 {
        bail!("{what}: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

/// 把网卡放下来（换模式之前要这样，比如换成热点）。
pub fn down(ifname: &str) -> Result<()> {
    let fd = control_socket()?;
    let mut req = ifreq(ifname)?;
    ioctl(&fd, libc::SIOCGIFFLAGS, &mut req as *mut _ as *mut _, "read the network card state")?;
    // SAFETY: 刚用 SIOCGIFFLAGS 填过，ifru_flags 是有效的。
    unsafe {
        req.ifr_ifru.ifru_flags &= !((libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short);
    }
    ioctl(&fd, libc::SIOCSIFFLAGS, &mut req as *mut _ as *mut _, "bring the network card down")
}

/// 把网卡拉起来（IFF_UP）。
pub fn up(ifname: &str) -> Result<()> {
    let fd = control_socket()?;
    let mut req = ifreq(ifname)?;
    ioctl(
        &fd,
        libc::SIOCGIFFLAGS,
        &mut req as *mut _ as *mut _,
        "read the network card state",
    )?;
    // SAFETY: 刚用 SIOCGIFFLAGS 填过，ifru_flags 是有效的。
    unsafe {
        req.ifr_ifru.ifru_flags |= (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
    }
    ioctl(
        &fd,
        libc::SIOCSIFFLAGS,
        &mut req as *mut _ as *mut _,
        "bring the network card up",
    )
}

/// 配地址和掩码。
pub fn set_addr(ifname: &str, ip: Ipv4Addr, mask: Ipv4Addr) -> Result<()> {
    let fd = control_socket()?;
    let mut req = ifreq(ifname)?;
    req.ifr_ifru.ifru_addr = sockaddr_in(ip);
    ioctl(
        &fd,
        libc::SIOCSIFADDR,
        &mut req as *mut _ as *mut _,
        "set the address",
    )?;
    let mut req = ifreq(ifname)?;
    req.ifr_ifru.ifru_addr = sockaddr_in(mask);
    ioctl(
        &fd,
        libc::SIOCSIFNETMASK,
        &mut req as *mut _ as *mut _,
        "set the netmask",
    )
}

/// 默认路由走这个网关。
pub fn add_default_route(gateway: Ipv4Addr) -> Result<()> {
    let fd = control_socket()?;
    // SAFETY: rtentry 是普通的 C 结构体，全零是合法值。
    let mut rt: libc::rtentry = unsafe { std::mem::zeroed() };
    rt.rt_dst = sockaddr_in(Ipv4Addr::UNSPECIFIED);
    rt.rt_genmask = sockaddr_in(Ipv4Addr::UNSPECIFIED);
    rt.rt_gateway = sockaddr_in(gateway);
    rt.rt_flags = RTF_UP | RTF_GATEWAY;
    match ioctl(
        &fd,
        libc::SIOCADDRT,
        &mut rt as *mut _ as *mut _,
        "add the default route",
    ) {
        Err(e) if e.to_string().contains("File exists") => Ok(()),
        r => r,
    }
}
