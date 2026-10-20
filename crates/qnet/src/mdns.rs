//! mDNS 应答器：局域网里问 `qing.local` 就报自己的地址。手机浏览器开 http://qing.local/ 就是控制台，
//! 不用去路由器上找 IP。只做这一件事：A 记录；不做服务发现，不做 IPv6。

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};

const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;

/// 起一个线程应答 `<name>.local`。回答里的地址先用 `ip`，之后跟着现在联着的地址走。
pub fn start(name: &str, ip: Ipv4Addr) -> std::io::Result<()> {
    let sock = bind()?;
    // 指明用哪块网卡（按地址）：没有默认路由的时候（链路本地地址）用 ANY 会说没设备。
    sock.join_multicast_v4(&MDNS_GROUP, &ip)?;
    set_multicast_if(&sock, ip);
    let _ = sock.set_multicast_loop_v4(false);
    let fqdn = format!("{}.local", name.trim_end_matches(".local"));
    let labels = encode_name(&fqdn);

    // 上来先喊一声（无人问自答），让已经在听的设备知道。
    let announce = build_answer(0, &labels, ip);
    let _ = sock.send_to(&announce, SocketAddrV4::new(MDNS_GROUP, MDNS_PORT));

    // 两秒醒一次，看地址变没变（屏上换了 Wi‑Fi、开机先拿了链路本地地址后来才联上网）。
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    std::thread::Builder::new()
        .name("qing-mdns".into())
        .spawn(move || {
            let mut ip = ip;
            let mut buf = [0u8; 1500];
            loop {
                // 地址变了：在新地址上重新进组、从新地址发，再喊一声。旧地址已经没了，从它发不出去。
                if let Some(now) = crate::current().map(|i| i.ip).filter(|now| *now != ip) {
                    let _ = sock.join_multicast_v4(&MDNS_GROUP, &now);
                    set_multicast_if(&sock, now);
                    let _ = sock.send_to(&build_answer(0, &labels, now), SocketAddrV4::new(MDNS_GROUP, MDNS_PORT));
                    ip = now;
                }
                let Ok((n, from)) = sock.recv_from(&mut buf) else {
                    continue;
                };
                let pkt = &buf[..n];
                let Some((id, ask)) = asks_for(pkt, &fqdn) else {
                    continue;
                };
                let reply = match ask {
                    Ask::V4 => build_answer(id, &labels, ip),
                    Ask::V6 => build_no_v6(id, &labels, ip),
                };
                // 老式单播查询（源端口不是 5353）要单播回；别的回组播。
                let dst: SocketAddr = if from.port() != MDNS_PORT {
                    from
                } else {
                    SocketAddrV4::new(MDNS_GROUP, MDNS_PORT).into()
                };
                let _ = sock.send_to(&reply, dst);
            }
        })?;
    Ok(())
}

fn bind() -> std::io::Result<UdpSocket> {
    // 5353 要 SO_REUSEADDR，别的 mDNS 程序（开发机上的 avahi）也绑着它。
    // SAFETY: 标准的 socket 选项调用。
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let one: libc::c_int = 1;
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            &one as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as u32,
        );
        let addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as u16,
            sin_port: MDNS_PORT.to_be(),
            sin_addr: libc::in_addr { s_addr: 0 },
            sin_zero: [0; 8],
        };
        if libc::bind(
            fd,
            &addr as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as u32,
        ) < 0
        {
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(e);
        }
        use std::os::unix::io::FromRawFd;
        Ok(UdpSocket::from_raw_fd(fd))
    }
}

fn set_multicast_if(sock: &UdpSocket, ip: Ipv4Addr) {
    use std::os::unix::io::AsRawFd;
    let addr = libc::in_addr {
        s_addr: u32::from(ip).to_be(),
    };
    // SAFETY: 标准的 socket 选项调用。
    unsafe {
        libc::setsockopt(
            sock.as_raw_fd(),
            libc::IPPROTO_IP,
            libc::IP_MULTICAST_IF,
            &addr as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::in_addr>() as u32,
        );
    }
}

fn encode_name(fqdn: &str) -> Vec<u8> {
    let mut v = Vec::new();
    for label in fqdn.split('.').filter(|l| !l.is_empty()) {
        v.push(label.len() as u8);
        v.extend_from_slice(label.as_bytes());
    }
    v.push(0);
    v
}

/// 问的是哪种地址。
#[derive(Debug, PartialEq)]
enum Ask {
    /// A 或 ANY：回 IPv4 地址。
    V4,
    /// AAAA：我们没有 IPv6。不回的话 Mac 要干等 5 秒才只用 IPv4，所以明说没有（RFC 6762 6.1 节）。
    V6,
}

/// 这个包是不是在问我们的名字。是就返回它的 id 和问的哪种。
fn asks_for(pkt: &[u8], fqdn: &str) -> Option<(u16, Ask)> {
    if pkt.len() < 12 {
        return None;
    }
    let id = u16::from_be_bytes([pkt[0], pkt[1]]);
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if flags & 0x8000 != 0 {
        return None; // 是回答，不是问题
    }
    let qd = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let mut off = 12;
    for _ in 0..qd {
        let (name, next) = read_name(pkt, off)?;
        if next + 4 > pkt.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([pkt[next], pkt[next + 1]]);
        off = next + 4;
        if name.eq_ignore_ascii_case(fqdn) {
            match qtype {
                1 | 255 => return Some((id, Ask::V4)),
                28 => return Some((id, Ask::V6)),
                _ => {}
            }
        }
    }
    None
}

/// 读一个名字（支持压缩指针），返回 (名字, 后面的偏移)。
fn read_name(pkt: &[u8], mut off: usize) -> Option<(String, usize)> {
    let mut parts = Vec::new();
    let mut end = None;
    let mut hops = 0;
    loop {
        let len = *pkt.get(off)? as usize;
        if len == 0 {
            off += 1;
            break;
        }
        if len & 0xC0 == 0xC0 {
            let ptr = ((len & 0x3F) << 8) | *pkt.get(off + 1)? as usize;
            if end.is_none() {
                end = Some(off + 2);
            }
            off = ptr;
            hops += 1;
            if hops > 8 {
                return None;
            }
            continue;
        }
        let label = pkt.get(off + 1..off + 1 + len)?;
        parts.push(String::from_utf8_lossy(label).to_string());
        off += 1 + len;
    }
    Some((parts.join("."), end.unwrap_or(off)))
}

fn build_answer(id: u16, labels: &[u8], ip: Ipv4Addr) -> Vec<u8> {
    let mut v = Vec::with_capacity(64);
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&0x8400u16.to_be_bytes()); // 回答，权威
    v.extend_from_slice(&0u16.to_be_bytes()); // 问题 0
    v.extend_from_slice(&1u16.to_be_bytes()); // 回答 1
    v.extend_from_slice(&0u16.to_be_bytes());
    v.extend_from_slice(&0u16.to_be_bytes());
    v.extend_from_slice(labels);
    v.extend_from_slice(&1u16.to_be_bytes()); // A
    v.extend_from_slice(&0x8001u16.to_be_bytes()); // IN，cache-flush
    v.extend_from_slice(&120u32.to_be_bytes()); // TTL
    v.extend_from_slice(&4u16.to_be_bytes());
    v.extend_from_slice(&ip.octets());
    v
}

/// 回 AAAA：一条 NSEC 说「这个名字只有 A」，附加段带上 A。
fn build_no_v6(id: u16, labels: &[u8], ip: Ipv4Addr) -> Vec<u8> {
    let mut v = Vec::with_capacity(96);
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&0x8400u16.to_be_bytes()); // 回答，权威
    v.extend_from_slice(&0u16.to_be_bytes()); // 问题 0
    v.extend_from_slice(&1u16.to_be_bytes()); // 回答 1：NSEC
    v.extend_from_slice(&0u16.to_be_bytes());
    v.extend_from_slice(&1u16.to_be_bytes()); // 附加 1：A
    v.extend_from_slice(labels);
    v.extend_from_slice(&47u16.to_be_bytes()); // NSEC
    v.extend_from_slice(&0x8001u16.to_be_bytes()); // IN，cache-flush
    v.extend_from_slice(&120u32.to_be_bytes());
    // 内容：下一个名字（就是自己）+ 类型位图：窗口 0，长 1 字节，只有 A（类型 1 → 0x40）。
    v.extend_from_slice(&((labels.len() + 3) as u16).to_be_bytes());
    v.extend_from_slice(labels);
    v.extend_from_slice(&[0, 1, 0x40]);
    v.extend_from_slice(labels);
    v.extend_from_slice(&1u16.to_be_bytes()); // A
    v.extend_from_slice(&0x8001u16.to_be_bytes());
    v.extend_from_slice(&120u32.to_be_bytes());
    v.extend_from_slice(&4u16.to_be_bytes());
    v.extend_from_slice(&ip.octets());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut v = vec![0x12, 0x34, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        v.extend_from_slice(&encode_name(name));
        v.extend_from_slice(&qtype.to_be_bytes());
        v.extend_from_slice(&1u16.to_be_bytes());
        v
    }

    #[test]
    fn answers_only_our_name() {
        assert_eq!(asks_for(&query("qing.local", 1), "qing.local"), Some((0x1234, Ask::V4)));
        assert_eq!(asks_for(&query("QING.LOCAL", 255), "qing.local"), Some((0x1234, Ask::V4)));
        assert_eq!(asks_for(&query("other.local", 1), "qing.local"), None);
        assert_eq!(asks_for(&query("qing.local", 28), "qing.local"), Some((0x1234, Ask::V6)));
        assert_eq!(asks_for(&query("qing.local", 16), "qing.local"), None); // TXT 不答
        let ans = build_answer(1, &encode_name("qing.local"), Ipv4Addr::new(10, 0, 2, 15));
        assert_eq!(asks_for(&ans, "qing.local"), None); // 回答不当问题
        assert_eq!(&ans[ans.len() - 4..], &[10, 0, 2, 15]);
    }

    #[test]
    fn no_v6_says_only_a() {
        let labels = encode_name("qing.local");
        let p = build_no_v6(7, &labels, Ipv4Addr::new(192, 168, 1, 34));
        // 头：回答 1、附加 1。
        assert_eq!(&p[4..12], &[0, 0, 0, 1, 0, 0, 0, 1]);
        // NSEC 的类型、长度、位图。
        let at = 12 + labels.len();
        assert_eq!(&p[at..at + 2], &[0, 47]);
        let rdlen = u16::from_be_bytes([p[at + 8], p[at + 9]]) as usize;
        assert_eq!(rdlen, labels.len() + 3);
        assert_eq!(&p[at + 10 + labels.len()..at + 10 + rdlen], &[0, 1, 0x40]);
        // 附加段最后是 A 的地址。
        assert_eq!(&p[p.len() - 4..], &[192, 168, 1, 34]);
        assert_eq!(asks_for(&p, "qing.local"), None);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::time::Duration;

    /// 真的起一个应答器，用单播问一句。
    #[test]
    fn replies_to_a_unicast_query() {
        start("qing-test", Ipv4Addr::new(127, 0, 0, 1)).expect("起不来（5353 被占？）");
        let q = UdpSocket::bind("127.0.0.1:0").unwrap();
        q.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut pkt = vec![0xAB, 0xCD, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        pkt.extend_from_slice(&encode_name("qing-test.local"));
        pkt.extend_from_slice(&[0, 1, 0, 1]);
        q.send_to(&pkt, "127.0.0.1:5353").unwrap();
        let mut buf = [0u8; 512];
        let (n, _) = q.recv_from(&mut buf).expect("没回");
        assert_eq!(&buf[..2], &[0xAB, 0xCD]);
        assert_eq!(&buf[n - 4..n], &[127, 0, 0, 1]);
    }
}
