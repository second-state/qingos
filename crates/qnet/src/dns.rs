//! 最小的 DNS 解析：问一个 A 记录，解析回复，会处理名字压缩。
//! 还有一个只答自己的服务端（[`answer_all`]）：配网热点上什么名字都指到设备，手机就弹出配网页。

use anyhow::{bail, Context, Result};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;
use tokio::net::UdpSocket;

/// 向 `server` 查 `name` 的 IPv4 地址。
pub async fn lookup_a(name: &str, server: Ipv4Addr, timeout: Duration) -> Result<Vec<Ipv4Addr>> {
    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    let id = (std::process::id() as u16) ^ (name.len() as u16).rotate_left(5);
    let query = build(id, name)?;
    sock.send_to(&query, SocketAddrV4::new(server, 53))
        .await
        .with_context(|| format!("cannot send to DNS {server}"))?;
    let mut buf = vec![0u8; 1500];
    let (n, _) = tokio::time::timeout(timeout, sock.recv_from(&mut buf))
        .await
        .map_err(|_| anyhow::anyhow!("no reply from DNS {server}"))??;
    parse(&buf[..n], id)
}

fn build(id: u16, name: &str) -> Result<Vec<u8>> {
    let mut p = Vec::with_capacity(64);
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&0x0100u16.to_be_bytes()); // 标准查询，要递归
    p.extend_from_slice(&1u16.to_be_bytes()); // 一个问题
    p.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            bail!("bad name: {name}");
        }
        p.push(label.len() as u8);
        p.extend_from_slice(label.as_bytes());
    }
    p.push(0);
    p.extend_from_slice(&1u16.to_be_bytes()); // A
    p.extend_from_slice(&1u16.to_be_bytes()); // IN
    Ok(p)
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

/// 跳过一个名字（可能是压缩指针），返回它后面的位置。
fn skip_name(b: &[u8], mut i: usize) -> Option<usize> {
    loop {
        let len = *b.get(i)? as usize;
        if len == 0 {
            return Some(i + 1);
        }
        if len & 0xC0 == 0xC0 {
            return Some(i + 2);
        }
        i += 1 + len;
    }
}

/// 在 `me`:53 上答 DNS：什么名字的 A 记录都是 `me`，别的类型答没有。不返回。
pub async fn answer_all(me: Ipv4Addr) -> Result<()> {
    let sock = UdpSocket::bind(SocketAddrV4::new(me, 53)).await.context("DNS cannot bind to port 53")?;
    let mut buf = vec![0u8; 512];
    loop {
        let (n, from) = sock.recv_from(&mut buf).await?;
        if let Some(r) = answer(&buf[..n], me) {
            sock.send_to(&r, from).await.ok();
        }
    }
}

/// 一个问题的回答。不是标准查询（应答、多个问题、坏包）就 None。
fn answer(q: &[u8], me: Ipv4Addr) -> Option<Vec<u8>> {
    if q.len() < 12 || q[2] & 0x80 != 0 || u16_at(q, 4)? != 1 {
        return None;
    }
    let end = skip_name(q, 12)? + 4;
    let qtype = u16_at(q, end - 4)?;
    let mut r = q.get(..end)?.to_vec();
    r[2] = 0x80 | (q[2] & 0x01); // 应答，照抄「要递归」
    r[3] = 0x80; // 能递归，没出错
    r[6..12].fill(0);
    if qtype == 1 {
        r[7] = 1; // 一条回答
        r.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        r.extend_from_slice(&me.octets());
    }
    Some(r)
}

fn parse(b: &[u8], id: u16) -> Result<Vec<Ipv4Addr>> {
    if u16_at(b, 0) != Some(id) {
        bail!("the ID of the DNS reply does not match");
    }
    let flags = u16_at(b, 2).unwrap_or(0);
    let rcode = flags & 0x000F;
    if rcode == 3 {
        bail!("the domain name does not exist");
    }
    if rcode != 0 {
        bail!("DNS error (rcode {rcode})");
    }
    let qd = u16_at(b, 4).unwrap_or(0) as usize;
    let an = u16_at(b, 6).unwrap_or(0) as usize;
    let mut i = 12;
    for _ in 0..qd {
        i = skip_name(b, i).context("the question section is damaged")? + 4;
    }
    let mut ips = Vec::new();
    for _ in 0..an {
        i = skip_name(b, i).context("the answer section is damaged")?;
        let rtype = u16_at(b, i).context("the answer section is damaged")?;
        let rdlen = u16_at(b, i + 8).context("the answer section is damaged")? as usize;
        let data = b.get(i + 10..i + 10 + rdlen).context("the answer section is damaged")?;
        if rtype == 1 && rdlen == 4 {
            ips.push(Ipv4Addr::new(data[0], data[1], data[2], data[3]));
        }
        i += 10 + rdlen;
    }
    Ok(ips)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compressed_answer() {
        let q = build(0x1234, "example.com").unwrap();
        let mut r = q.clone();
        r[2] = 0x81; // 应答，递归
        r[3] = 0x80;
        r[7] = 2; // 两条回答
                  // 第一条：指针指回问题里的名字（偏移 12），A 记录
        r.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34]);
        // 第二条：CNAME 之类的别管，这里放一条 AAAA 让解析跳过
        r.extend_from_slice(&[0xC0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
        r.extend_from_slice(&[0; 16]);
        let ips = parse(&r, 0x1234).unwrap();
        assert_eq!(ips, vec![Ipv4Addr::new(93, 184, 216, 34)]);
        assert!(parse(&r, 0x9999).is_err());
    }

    /// 只答自己：A 记录都指到设备；AAAA 答没有；我们自己的解析认得这个回答。
    #[test]
    fn answers_everything_with_me() {
        let me = Ipv4Addr::new(192, 168, 4, 1);
        let q = build(0x4242, "captive.apple.com").unwrap();
        assert_eq!(parse(&answer(&q, me).unwrap(), 0x4242).unwrap(), vec![me]);
        let mut q6 = q.clone();
        let at = q6.len() - 3;
        q6[at] = 28;
        let r = answer(&q6, me).unwrap();
        assert!(parse(&r, 0x4242).unwrap().is_empty());
        let mut reply = q.clone();
        reply[2] |= 0x80;
        assert!(answer(&reply, me).is_none(), "应答不再答");
    }

    #[test]
    fn nxdomain_is_an_error() {
        let mut r = build(7, "nope.invalid").unwrap();
        r[2] = 0x81;
        r[3] = 0x83;
        assert!(parse(&r, 7).unwrap_err().to_string().contains("does not exist"));
    }
}
