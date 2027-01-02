//! DHCP 客户端。只做 IPv4 的发现 → 要地址 → 拿到，够一台设备联网。
//! 还有一个最小的服务端（[`serve`]）：配网热点给连上来的手机发地址（crate::ap）。
//!
//! 客户端走 raw socket（AF_PACKET），和 udhcpc 一样：IP、UDP 头自己拼，源地址填 0.0.0.0；
//! 回复不管广播还是单播（发给还没配上的地址）都收得到。普通 UDP socket 两样都做不到：源地址内核会填
//! 别的网卡的（Long Mini 上是调试线的 192.168.7.1），严格的路由器当它是假的，不回；单播回复内核直接丢。
//! 12-10 同事家的路由器 2.4、5 GHz 都握手成功、DHCP 等不到回复。服务端（[`serve`]）有地址，照旧走 UDP。

use anyhow::{bail, Context, Result};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
use std::time::Duration;
use tokio::net::UdpSocket;

const MAGIC: [u8; 4] = [0x63, 0x82, 0x53, 0x63];
const OPT_MASK: u8 = 1;
const OPT_ROUTER: u8 = 3;
const OPT_DNS: u8 = 6;
const OPT_REQUESTED_IP: u8 = 50;
const OPT_LEASE: u8 = 51;
const OPT_MSG_TYPE: u8 = 53;
const OPT_SERVER_ID: u8 = 54;
const OPT_PARAM_REQ: u8 = 55;
const OPT_CLIENT_ID: u8 = 61;
const OPT_END: u8 = 255;
/// 配网页的地址（RFC 8910）：新的手机看到它就直接弹出这一页。
const OPT_CAPTIVE_URL: u8 = 114;

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;
const OFFER_REPLY: u8 = OFFER;

#[derive(Debug, Clone)]
pub struct Lease {
    pub ip: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub server: Ipv4Addr,
    pub lease_secs: u32,
}

/// 每一步问几遍，每遍等几秒：有线的，和续租。
pub const TRIES: &[u64] = &[2, 2, 2];
/// 刚连上 Wi‑Fi 时。12-28 真机：iPhone 热点刚关联上时六秒没答，再连一次是三秒才答。前面问得密，总共等久一点。
pub const TRIES_WIFI: &[u64] = &[1, 1, 2, 3, 4, 5];

/// 在这块网卡上拿一个租约。每一步照 `tries`（[`TRIES`]、[`TRIES_WIFI`]）问。
pub async fn obtain(ifname: &str, mac: [u8; 6], tries: &[u64]) -> Result<Lease> {
    let sock = Raw::open(ifname)?;
    let xid = xid(mac);

    let offer = exchange(&sock, &build(DISCOVER, xid, mac, None, None), xid, OFFER, tries).await?;
    let req = build(REQUEST, xid, mac, Some(offer.ip), Some(offer.server));
    let ack = exchange(&sock, &req, xid, ACK, tries).await?;
    Ok(ack)
}

/// 网卡上收发 IPv4 包的 raw socket（AF_PACKET、SOCK_DGRAM：链路层头内核管，IP 头我们管）。
struct Raw {
    fd: tokio::io::unix::AsyncFd<OwnedFd>,
    ifindex: i32,
}

impl Raw {
    fn open(ifname: &str) -> Result<Raw> {
        let name = std::ffi::CString::new(ifname)?;
        // SAFETY: 标准的 if_nametoindex / socket / bind，参数都是我们填的；fd 交给 OwnedFd，出错时它来关。
        unsafe {
            let ifindex = libc::if_nametoindex(name.as_ptr()) as i32;
            if ifindex == 0 {
                bail!("no network card {ifname}");
            }
            let fd = libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, (libc::ETH_P_IP as u16).to_be() as i32);
            if fd < 0 {
                bail!("cannot open a raw socket: {}", std::io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let addr = link_addr(ifindex, [0; 6]);
            if libc::bind(fd.as_raw_fd(), &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t) < 0 {
                bail!("cannot bind the raw socket to {ifname}: {}", std::io::Error::last_os_error());
            }
            Ok(Raw { fd: tokio::io::unix::AsyncFd::new(fd)?, ifindex })
        }
    }

    /// 把一个 DHCP 包从 0.0.0.0:68 广播到 255.255.255.255:67。
    async fn send(&self, dhcp: &[u8]) -> Result<()> {
        let pkt = ip_udp(dhcp);
        let addr = link_addr(self.ifindex, [0xff; 6]);
        loop {
            let mut guard = self.fd.writable().await?;
            // SAFETY: pkt 和 addr 都活到这次调用结束，长度是它们自己的。
            let r = guard.try_io(|fd| {
                let n = unsafe {
                    libc::sendto(fd.get_ref().as_raw_fd(), pkt.as_ptr() as *const _, pkt.len(), 0, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t)
                };
                if n < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            });
            match r {
                Ok(r) => return r.context("cannot send the DHCP packet"),
                Err(_would_block) => continue,
            }
        }
    }

    /// 收一个发到 68 端口的 UDP 包，返回 UDP 里的内容放在 `buf` 的哪一段。
    async fn recv(&self, buf: &mut [u8]) -> Result<std::ops::Range<usize>> {
        loop {
            let mut guard = self.fd.readable().await?;
            // SAFETY: 往 buf 里读，最多 buf.len() 个字节。
            let r = guard.try_io(|fd| {
                let n = unsafe { libc::recv(fd.get_ref().as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len(), 0) };
                if n < 0 { Err(std::io::Error::last_os_error()) } else { Ok(n as usize) }
            });
            let n = match r {
                Ok(r) => r.context("cannot receive DHCP")?,
                Err(_would_block) => continue,
            };
            if let Some(range) = udp_to_68(&buf[..n]) {
                return Ok(range);
            }
        }
    }
}

fn link_addr(ifindex: i32, mac: [u8; 6]) -> libc::sockaddr_ll {
    // SAFETY: sockaddr_ll 全是整数和字节数组，全零是合法的值。
    let mut a: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    a.sll_family = libc::AF_PACKET as u16;
    a.sll_protocol = (libc::ETH_P_IP as u16).to_be();
    a.sll_ifindex = ifindex;
    a.sll_halen = 6;
    a.sll_addr[..6].copy_from_slice(&mac);
    a
}

/// IP 头 + UDP 头 + `dhcp`：0.0.0.0:68 → 255.255.255.255:67。UDP 校验和填 0（IPv4 允许不算）。
fn ip_udp(dhcp: &[u8]) -> Vec<u8> {
    let udp_len = 8 + dhcp.len();
    let total = 20 + udp_len;
    let mut p = Vec::with_capacity(total);
    p.extend_from_slice(&[0x45, 0x10]); // 版本 4、头 20 字节；TOS：低延迟，udhcpc 也这么填
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&[0, 0, 0, 0]); // id、分片
    p.extend_from_slice(&[64, 17, 0, 0]); // TTL、UDP、校验和（下面填）
    p.extend_from_slice(&[0, 0, 0, 0]); // 源 0.0.0.0
    p.extend_from_slice(&[255, 255, 255, 255]); // 目的
    let sum = checksum(&p);
    p[10..12].copy_from_slice(&sum.to_be_bytes());
    p.extend_from_slice(&68u16.to_be_bytes());
    p.extend_from_slice(&67u16.to_be_bytes());
    p.extend_from_slice(&(udp_len as u16).to_be_bytes());
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(dhcp);
    p
}

/// IP 头的校验和。
fn checksum(b: &[u8]) -> u16 {
    let mut sum: u32 = b.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32).sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// 一个 IPv4 包是不是发到 UDP 68 端口的；是就返回 UDP 内容在包里的位置。分片的不要。
fn udp_to_68(p: &[u8]) -> Option<std::ops::Range<usize>> {
    if p.len() < 20 || p[0] >> 4 != 4 || p[9] != 17 {
        return None;
    }
    // 有后续分片或者不是第一片：DHCP 包不会分片，不认。
    if u16::from_be_bytes([p[6], p[7]]) & 0x3fff != 0 {
        return None;
    }
    let ihl = (p[0] & 0x0f) as usize * 4;
    let total = (u16::from_be_bytes([p[2], p[3]]) as usize).min(p.len());
    let udp = p.get(ihl..total)?;
    if udp.len() < 8 || u16::from_be_bytes([udp[2], udp[3]]) != 68 {
        return None;
    }
    let len = (u16::from_be_bytes([udp[4], udp[5]]) as usize).clamp(8, udp.len());
    Some(ihl + 8..ihl + len)
}

/// 一个 UDP socket：绑 0.0.0.0:`port`、绑到网卡上、能广播。地址可以复用：
/// 同一个端口别的网卡上也可能有人绑（各自绑在自己的网卡上），复用要在 bind 之前设。
async fn open(ifname: &str, port: u16) -> Result<UdpSocket> {
    // SAFETY: 标准的 socket / setsockopt / bind，参数都是我们填的；fd 出错就关掉。
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0);
        if fd < 0 {
            bail!("cannot open UDP: {}", std::io::Error::last_os_error());
        }
        let std = std::net::UdpSocket::from_raw_fd(fd);
        let one: libc::c_int = 1;
        let int = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        for (opt, what) in [(libc::SO_REUSEADDR, "address reuse"), (libc::SO_BROADCAST, "broadcast")] {
            if libc::setsockopt(fd, libc::SOL_SOCKET, opt, &one as *const _ as *const _, int) < 0 {
                bail!("cannot turn on {what}: {}", std::io::Error::last_os_error());
            }
        }
        if libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_BINDTODEVICE, ifname.as_ptr() as *const _, ifname.len() as _) < 0 {
            bail!("cannot bind to network card {ifname}: {}", std::io::Error::last_os_error());
        }
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = port.to_be();
        if libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) < 0 {
            bail!("cannot bind to port {port}: {}", std::io::Error::last_os_error());
        }
        Ok(UdpSocket::from_std(std)?)
    }
}

/// 第 `i` 遍的请求：单播、广播的回复轮着要。
/// 手机热点的广播要攒到信标后面才发，刚连上时容易丢（12-28 真机：握手过了，等 16 秒没等到地址）。
/// 手机和电脑都要单播的，raw socket 也收得到。有的路由器只会广播，所以两样都试。
fn ask_for_reply(packet: &[u8], i: usize) -> Vec<u8> {
    let mut p = packet.to_vec();
    p[10..12].copy_from_slice(&(if i.is_multiple_of(2) { 0u16 } else { 0x8000 }).to_be_bytes());
    p
}

async fn exchange(sock: &Raw, packet: &[u8], xid: u32, want: u8, tries: &[u64]) -> Result<Lease> {
    let mut buf = vec![0u8; 1500];
    for (i, secs) in tries.iter().enumerate() {
        sock.send(&ask_for_reply(packet, i)).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(*secs);
        loop {
            let got = tokio::time::timeout_at(deadline, sock.recv(&mut buf)).await;
            let Ok(Ok(range)) = got else { break };
            match parse(&buf[range], xid) {
                Some((kind, lease)) if kind == want => {
                    if i > 0 {
                        eprintln!("[net] DHCP answered (type {want}) after {} requests, the last one asked for a {} reply", i + 1, if i % 2 == 0 { "unicast" } else { "broadcast" });
                    }
                    return Ok(lease);
                }
                Some((NAK, _)) => bail!("the DHCP server refused"),
                _ => continue,
            }
        }
    }
    bail!("no DHCP reply (type {want})")
}

/// DHCP 服务端：在 `ifname` 上给来要地址的发 `me` 那个 /24 网段里的地址（.100 起，同一台每次一样），
/// `route` 为真时网关和 DNS 都是 `me`（配网热点：手机的流量都引过来）；为假时不给网关和 DNS
/// （调试线，ADR 0055：电脑只多一个网段，上网照旧走它自己的网）。没有续租的记账，不持久，最多 150 台。不返回。
pub async fn serve(ifname: &str, me: Ipv4Addr, route: bool) -> Result<()> {
    let sock = open(ifname, 67).await?;
    let mut given: Vec<[u8; 6]> = Vec::new();
    let mut buf = vec![0u8; 1500];
    loop {
        let (n, _) = sock.recv_from(&mut buf).await.context("cannot receive DHCP")?;
        let Some((kind, mac, asked, server)) = parse_request(&buf[..n]) else { continue };
        // 客户端选了别的服务端：不是给我们的。
        if server.is_some_and(|s| s != me) {
            continue;
        }
        let at = match given.iter().position(|m| *m == mac) {
            Some(i) => i,
            None if given.len() < 150 => {
                given.push(mac);
                given.len() - 1
            }
            None => continue,
        };
        let o = me.octets();
        let ip = Ipv4Addr::new(o[0], o[1], o[2], 100 + at as u8);
        let reply = match kind {
            DISCOVER => OFFER_REPLY,
            REQUEST if asked.is_none_or(|a| a == ip) => ACK,
            REQUEST => NAK,
            _ => continue,
        };
        let out = build_reply(&buf[..n], reply, ip, me, route);
        sock.send_to(&out, SocketAddrV4::new(Ipv4Addr::BROADCAST, 68)).await.context("cannot send DHCP")?;
        // 配网热点上记一行：连上来的手机拿没拿到地址，日志里看得出来（11-27 板子上握手后数据不通，查不到卡在哪）。
        if route {
            let what = match reply {
                OFFER_REPLY => "asked for an address, gave",
                ACK => "confirmed",
                _ => "asked for a wrong address, sent NAK, it must use",
            };
            let m: Vec<String> = mac.iter().map(|b| format!("{b:02x}")).collect();
            eprintln!("[ap] DHCP: {} {what} {ip}", m.join(":"));
        }
    }
}

/// 解一个请求：类型、MAC、要的地址（选项 50 或 ciaddr）、选的服务端（选项 54）。
fn parse_request(b: &[u8]) -> Option<(u8, [u8; 6], Option<Ipv4Addr>, Option<Ipv4Addr>)> {
    if b.len() < 240 || b[0] != 1 || b[236..240] != MAGIC {
        return None;
    }
    let mac: [u8; 6] = b[28..34].try_into().ok()?;
    let ciaddr = ip_at(b, 12).filter(|ip| !ip.is_unspecified());
    let (mut kind, mut asked, mut server) = (0, ciaddr, None);
    let mut i = 240;
    while i + 1 < b.len() && b[i] != OPT_END {
        if b[i] == 0 {
            i += 1;
            continue;
        }
        let val = b.get(i + 2..i + 2 + b[i + 1] as usize)?;
        match b[i] {
            OPT_MSG_TYPE => kind = *val.first()?,
            OPT_REQUESTED_IP => asked = ip_at(val, 0),
            OPT_SERVER_ID => server = ip_at(val, 0),
            _ => {}
        }
        i += 2 + val.len();
    }
    Some((kind, mac, asked, server))
}

fn build_reply(req: &[u8], kind: u8, ip: Ipv4Addr, me: Ipv4Addr, route: bool) -> Vec<u8> {
    let mut p = vec![0u8; 240];
    p[0] = 2; // op: 应答
    p[1] = 1;
    p[2] = 6;
    p[4..8].copy_from_slice(&req[4..8]); // xid
    p[10..12].copy_from_slice(&req[10..12]); // flags
    if kind != NAK {
        p[16..20].copy_from_slice(&ip.octets()); // yiaddr
    }
    p[20..24].copy_from_slice(&me.octets()); // siaddr
    p[28..44].copy_from_slice(&req[28..44]); // chaddr
    p[236..240].copy_from_slice(&MAGIC);
    p.extend_from_slice(&[OPT_MSG_TYPE, 1, kind]);
    p.extend_from_slice(&[OPT_SERVER_ID, 4]);
    p.extend_from_slice(&me.octets());
    if kind != NAK {
        p.extend_from_slice(&[OPT_LEASE, 4]);
        p.extend_from_slice(&3600u32.to_be_bytes());
        p.extend_from_slice(&[OPT_MASK, 4, 255, 255, 255, 0]);
        if route {
            for opt in [OPT_ROUTER, OPT_DNS] {
                p.extend_from_slice(&[opt, 4]);
                p.extend_from_slice(&me.octets());
            }
            let url = format!("http://{me}/");
            p.extend_from_slice(&[OPT_CAPTIVE_URL, url.len() as u8]);
            p.extend_from_slice(url.as_bytes());
        }
    }
    p.push(OPT_END);
    while p.len() < 300 {
        p.push(0);
    }
    p
}

fn xid(mac: [u8; 6]) -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]) ^ t
}

fn build(
    kind: u8,
    xid: u32,
    mac: [u8; 6],
    requested: Option<Ipv4Addr>,
    server: Option<Ipv4Addr>,
) -> Vec<u8> {
    let mut p = Vec::with_capacity(320);
    p.push(1); // op: 请求
    p.push(1); // htype: 以太网
    p.push(6); // hlen
    p.push(0); // hops
    p.extend_from_slice(&xid.to_be_bytes());
    p.extend_from_slice(&0u16.to_be_bytes()); // secs
    p.extend_from_slice(&0x8000u16.to_be_bytes()); // flags: 每遍发之前再定（ask_for_reply）
    p.extend_from_slice(&[0; 16]); // ciaddr yiaddr siaddr giaddr
    p.extend_from_slice(&mac);
    p.extend_from_slice(&[0; 10]); // chaddr 补齐 16
    p.extend_from_slice(&[0; 192]); // sname + file
    p.extend_from_slice(&MAGIC);
    p.extend_from_slice(&[OPT_MSG_TYPE, 1, kind]);
    p.push(OPT_CLIENT_ID);
    p.push(7);
    p.push(1);
    p.extend_from_slice(&mac);
    if let Some(ip) = requested {
        p.push(OPT_REQUESTED_IP);
        p.push(4);
        p.extend_from_slice(&ip.octets());
    }
    if let Some(s) = server {
        p.push(OPT_SERVER_ID);
        p.push(4);
        p.extend_from_slice(&s.octets());
    }
    p.extend_from_slice(&[OPT_PARAM_REQ, 4, OPT_MASK, OPT_ROUTER, OPT_DNS, OPT_LEASE]);
    p.push(OPT_END);
    while p.len() < 300 {
        p.push(0);
    }
    p
}

fn ip_at(b: &[u8], at: usize) -> Option<Ipv4Addr> {
    b.get(at..at + 4)
        .map(|s| Ipv4Addr::new(s[0], s[1], s[2], s[3]))
}

/// 解析一个回复。不是给我们的（xid 不对、不是应答）就返回 None。
fn parse(b: &[u8], xid: u32) -> Option<(u8, Lease)> {
    if b.len() < 240 || b[0] != 2 || b[4..8] != xid.to_be_bytes() || b[236..240] != MAGIC {
        return None;
    }
    let ip = ip_at(b, 16)?;
    let mut kind = 0;
    let mut mask = Ipv4Addr::new(255, 255, 255, 0);
    let mut gateway = None;
    let mut dns = Vec::new();
    let mut server = Ipv4Addr::UNSPECIFIED;
    let mut lease_secs = 3600;

    let mut i = 240;
    while i + 1 < b.len() {
        let code = b[i];
        if code == OPT_END {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        let len = b[i + 1] as usize;
        let val = b.get(i + 2..i + 2 + len)?;
        match code {
            OPT_MSG_TYPE => kind = *val.first()?,
            OPT_MASK => mask = ip_at(val, 0)?,
            OPT_ROUTER => gateway = ip_at(val, 0),
            OPT_DNS => dns = val.chunks_exact(4).filter_map(|c| ip_at(c, 0)).collect(),
            OPT_SERVER_ID => server = ip_at(val, 0)?,
            OPT_LEASE => lease_secs = u32::from_be_bytes(val.try_into().ok()?),
            _ => {}
        }
        i += 2 + len;
    }
    Some((
        kind,
        Lease {
            ip,
            mask,
            gateway,
            dns,
            server,
            lease_secs,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_offer() {
        let mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
        let xid = 0xdeadbeef;
        // 自己拼一个 OFFER，照着 build 的格式。
        let mut p = build(DISCOVER, xid, mac, None, None);
        p[0] = 2; // 应答
        p[16..20].copy_from_slice(&[10, 0, 2, 15]); // yiaddr
                                                    // 把选项换成服务器会给的那些
        p.truncate(240);
        p.extend_from_slice(&[OPT_MSG_TYPE, 1, OFFER]);
        p.extend_from_slice(&[OPT_SERVER_ID, 4, 10, 0, 2, 2]);
        p.extend_from_slice(&[OPT_MASK, 4, 255, 255, 255, 0]);
        p.extend_from_slice(&[OPT_ROUTER, 4, 10, 0, 2, 2]);
        p.extend_from_slice(&[OPT_DNS, 8, 10, 0, 2, 3, 1, 1, 1, 1]);
        p.extend_from_slice(&[OPT_LEASE, 4, 0, 0, 0x0e, 0x10]);
        p.push(OPT_END);
        let (kind, lease) = parse(&p, xid).expect("该能解析");
        assert_eq!(kind, OFFER);
        assert_eq!(lease.ip, Ipv4Addr::new(10, 0, 2, 15));
        assert_eq!(lease.gateway, Some(Ipv4Addr::new(10, 0, 2, 2)));
        assert_eq!(lease.dns.len(), 2);
        assert_eq!(lease.lease_secs, 3600);
        assert!(parse(&p, xid ^ 1).is_none(), "xid 不对就不是给我们的");
    }

    /// 第一遍要单播的回复，第二遍要广播的，别的字节不变。
    #[test]
    fn requests_alternate_between_unicast_and_broadcast_replies() {
        let p = build(DISCOVER, 1, [2, 0, 0, 0, 0, 1], None, None);
        let (a, b) = (ask_for_reply(&p, 0), ask_for_reply(&p, 1));
        assert_eq!((&a[10..12], &b[10..12]), (&[0u8, 0][..], &[0x80u8, 0][..]));
        assert_eq!((&a[..10], &a[12..]), (&b[..10], &b[12..]));
    }

    /// 拼出来的 IP/UDP 包：源 0.0.0.0:68、目的 255.255.255.255:67，IP 头校验和对。
    #[test]
    fn ip_udp_frame() {
        let dhcp = build(DISCOVER, 7, [2, 0, 0, 0, 0, 1], None, None);
        let p = ip_udp(&dhcp);
        assert_eq!(p.len(), 28 + dhcp.len());
        assert_eq!(&p[12..20], &[0, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(checksum(&p[..20]), 0, "带上校验和再算一遍是 0");
        assert_eq!(u16::from_be_bytes([p[22], p[23]]), 67);
        assert_eq!(&p[28..], &dhcp[..]);
        // 我们自己发的包（目的端口 67）收的时候不认。
        assert!(udp_to_68(&p).is_none());
    }

    /// 收到的包：发到 68 端口的取出 UDP 内容，别的不要。
    #[test]
    fn udp_to_68_picks_replies() {
        let mut p = ip_udp(b"hello");
        p[20..24].copy_from_slice(&[0, 67, 0, 68]); // 服务器 67 → 我们 68
        assert_eq!(&p[udp_to_68(&p).unwrap()], b"hello");
        let mut tcp = p.clone();
        tcp[9] = 6;
        assert!(udp_to_68(&tcp).is_none());
        let mut frag = p.clone();
        frag[6] = 0x20; // 还有后续分片
        assert!(udp_to_68(&frag).is_none());
        assert!(udp_to_68(&p[..10]).is_none());
    }

    /// 服务端答的，客户端的 parse 认得。
    #[test]
    fn server_reply_parses() {
        let mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
        let me = Ipv4Addr::new(192, 168, 4, 1);
        let ip = Ipv4Addr::new(192, 168, 4, 100);
        let req = build(REQUEST, 7, mac, Some(ip), Some(me));
        assert_eq!(parse_request(&req), Some((REQUEST, mac, Some(ip), Some(me))));
        let (kind, lease) = parse(&build_reply(&req, ACK, ip, me, true), 7).expect("该能解析");
        assert_eq!(kind, ACK);
        assert_eq!(lease.ip, ip);
        assert_eq!(lease.gateway, Some(me));
        assert_eq!(lease.dns, vec![me]);
        assert_eq!(lease.server, me);
    }
}
