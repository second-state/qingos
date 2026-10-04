//! DHCP 客户端。只做 IPv4 的发现 → 要地址 → 拿到，够一台设备联网。
//!
//! 走普通 UDP socket：绑 0.0.0.0:68，绑到网卡上，广播到 255.255.255.255:67。
//! 请求里把 broadcast 位置上，服务器就会广播回复，不用还没有地址的网卡去收单播。

use anyhow::{bail, Context, Result};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::unix::io::AsRawFd;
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

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;

#[derive(Debug, Clone)]
pub struct Lease {
    pub ip: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub server: Ipv4Addr,
    pub lease_secs: u32,
}

/// 在这块网卡上拿一个租约。每一步最多试三次，每次等两秒。
pub async fn obtain(ifname: &str, mac: [u8; 6]) -> Result<Lease> {
    let sock = open(ifname).await?;
    let xid = xid(mac);

    let offer = exchange(&sock, &build(DISCOVER, xid, mac, None, None), xid, OFFER).await?;
    let req = build(REQUEST, xid, mac, Some(offer.ip), Some(offer.server));
    let ack = exchange(&sock, &req, xid, ACK).await?;
    Ok(ack)
}

async fn open(ifname: &str) -> Result<UdpSocket> {
    let std = std::net::UdpSocket::bind("0.0.0.0:68").context("绑不上 68 端口")?;
    let fd = std.as_raw_fd();
    let one: libc::c_int = 1;
    // SAFETY: setsockopt 的标准用法，fd 是刚绑好的 socket。
    unsafe {
        if libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_BROADCAST,
            &one as *const _ as *const _,
            std::mem::size_of::<libc::c_int>() as _,
        ) < 0
        {
            bail!("开不了广播：{}", std::io::Error::last_os_error());
        }
        if libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            ifname.as_ptr() as *const _,
            ifname.len() as _,
        ) < 0
        {
            bail!("绑不到网卡 {ifname}：{}", std::io::Error::last_os_error());
        }
    }
    std.set_nonblocking(true)?;
    Ok(UdpSocket::from_std(std)?)
}

async fn exchange(sock: &UdpSocket, packet: &[u8], xid: u32, want: u8) -> Result<Lease> {
    let server = SocketAddrV4::new(Ipv4Addr::BROADCAST, 67);
    let mut buf = vec![0u8; 1500];
    for attempt in 1..=3 {
        sock.send_to(packet, server)
            .await
            .context("发不出 DHCP 包")?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let got = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await;
            let Ok(Ok((n, _))) = got else { break };
            match parse(&buf[..n], xid) {
                Some((kind, lease)) if kind == want => return Ok(lease),
                Some((NAK, _)) => bail!("DHCP 服务器拒绝了"),
                _ => continue,
            }
        }
        if attempt == 3 {
            bail!("DHCP 等不到回复（类型 {want}）");
        }
    }
    unreachable!()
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
    p.extend_from_slice(&0x8000u16.to_be_bytes()); // flags: 请广播回复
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
}
