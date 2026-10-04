//! 最小的 DNS 解析：问一个 A 记录，解析回复，会处理名字压缩。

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
        .with_context(|| format!("发不到 DNS {server}"))?;
    let mut buf = vec![0u8; 1500];
    let (n, _) = tokio::time::timeout(timeout, sock.recv_from(&mut buf))
        .await
        .map_err(|_| anyhow::anyhow!("DNS {server} 没回"))??;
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
            bail!("名字不合法：{name}");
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

fn parse(b: &[u8], id: u16) -> Result<Vec<Ipv4Addr>> {
    if u16_at(b, 0) != Some(id) {
        bail!("DNS 回复的 id 不对");
    }
    let flags = u16_at(b, 2).unwrap_or(0);
    let rcode = flags & 0x000F;
    if rcode == 3 {
        bail!("域名不存在");
    }
    if rcode != 0 {
        bail!("DNS 出错（rcode {rcode}）");
    }
    let qd = u16_at(b, 4).unwrap_or(0) as usize;
    let an = u16_at(b, 6).unwrap_or(0) as usize;
    let mut i = 12;
    for _ in 0..qd {
        i = skip_name(b, i).context("问题段坏了")? + 4;
    }
    let mut ips = Vec::new();
    for _ in 0..an {
        i = skip_name(b, i).context("回答段坏了")?;
        let rtype = u16_at(b, i).context("回答段坏了")?;
        let rdlen = u16_at(b, i + 8).context("回答段坏了")? as usize;
        let data = b.get(i + 10..i + 10 + rdlen).context("回答段坏了")?;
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

    #[test]
    fn nxdomain_is_an_error() {
        let mut r = build(7, "nope.invalid").unwrap();
        r[2] = 0x81;
        r[3] = 0x83;
        assert!(parse(&r, 7).unwrap_err().to_string().contains("不存在"));
    }
}
