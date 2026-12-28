//! mDNS 应答器：局域网里问 `qing.local` 就报自己的地址。手机浏览器开 http://qing.local/ 就是控制台，
//! 不用去路由器上找 IP。不做 IPv6。
//!
//! 也替等连的 app 回它的服务（ADR 0035）：[`advertise`] 以后，问这个服务的回 PTR、SRV、TXT、A 四种记录，
//! 地址跟着现在的 Wi‑Fi 走。[`withdraw`] 发一遍 TTL 为 0 的记录，别的设备马上忘掉它。

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Mutex;

/// 一个 app 要系统替它回的服务。
#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    /// 服务的类型，比如 `_vibebuddy-vibeplay._tcp`。
    pub kind: String,
    /// 实例名：一个标签，不带点，最长 63 字节。
    pub instance: String,
    pub port: u16,
    /// TXT 的每一项，`k=v`。
    pub txt: Vec<String>,
}

/// 在回的服务：哪个 app 的。
static SERVICES: Mutex<Vec<(String, Service)>> = Mutex::new(Vec::new());
/// 应答器起来以后：socket、自己的名字（编好的）、现在的地址。没起来（开发机、测试）时服务只记着，不发。
static LIVE: Mutex<Option<Live>> = Mutex::new(None);

struct Live {
    sock: UdpSocket,
    host: Vec<u8>,
    ip: Ipv4Addr,
}

/// 替 `app` 回一个服务。已经在回就换掉：实例名变了，先撤旧的。
pub fn advertise(app: &str, svc: Service) {
    let old = {
        let mut g = SERVICES.lock().unwrap();
        let old = g.iter().position(|(a, _)| a == app).map(|i| g.remove(i).1);
        g.push((app.to_string(), svc.clone()));
        old
    };
    if let Some(o) = old.filter(|o| o.instance != svc.instance || o.kind != svc.kind) {
        send(|host, ip| build_service(0, &o, host, ip, true));
    }
    eprintln!("[mdns] {app} answers {}: instance \"{}\", port {}, {} TXT items", svc.kind, svc.instance, svc.port, svc.txt.len());
    send(|host, ip| build_service(0, &svc, host, ip, false));
}

/// 不再替 `app` 回：发一遍 TTL 为 0 的记录。
pub fn withdraw(app: &str) {
    let old = {
        let mut g = SERVICES.lock().unwrap();
        g.iter().position(|(a, _)| a == app).map(|i| g.remove(i).1)
    };
    if let Some(o) = old {
        eprintln!("[mdns] {app} withdrew {}", o.kind);
        send(|host, ip| build_service(0, &o, host, ip, true));
    }
}

/// 应答器起来了就发一个包（组播）。
fn send(build: impl FnOnce(&[u8], Ipv4Addr) -> Vec<u8>) {
    if let Some(l) = LIVE.lock().unwrap().as_ref() {
        let _ = l.sock.send_to(&build(&l.host, l.ip), SocketAddrV4::new(MDNS_GROUP, MDNS_PORT));
    }
}

fn services() -> Vec<Service> {
    SERVICES.lock().unwrap().iter().map(|(_, s)| s.clone()).collect()
}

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
    if let Ok(s) = sock.try_clone() {
        *LIVE.lock().unwrap() = Some(Live { sock: s, host: labels.clone(), ip });
    }
    for svc in services() {
        let _ = sock.send_to(&build_service(0, &svc, &labels, ip, false), SocketAddrV4::new(MDNS_GROUP, MDNS_PORT));
    }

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
                    if let Some(l) = LIVE.lock().unwrap().as_mut() {
                        l.ip = now;
                    }
                    for svc in services() {
                        let _ = sock.send_to(&build_service(0, &svc, &labels, now, false), SocketAddrV4::new(MDNS_GROUP, MDNS_PORT));
                    }
                }
                let Ok((n, from)) = sock.recv_from(&mut buf) else {
                    continue;
                };
                let pkt = &buf[..n];
                let reply = match asks_for(pkt, &fqdn) {
                    Some((id, Ask::V4)) => build_answer(id, &labels, ip),
                    Some((id, Ask::V6)) => build_no_v6(id, &labels, ip),
                    None => match service_reply(pkt, &services(), &labels, ip) {
                        Some(r) => r,
                        None => continue,
                    },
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

/// 读一个包里所有的问题：名字和类型。是回答、截断了回 None。
fn questions(pkt: &[u8]) -> Option<(u16, Vec<(String, u16)>)> {
    if pkt.len() < 12 || u16::from_be_bytes([pkt[2], pkt[3]]) & 0x8000 != 0 {
        return None;
    }
    let id = u16::from_be_bytes([pkt[0], pkt[1]]);
    let qd = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let (mut off, mut out) = (12, Vec::new());
    for _ in 0..qd {
        let (name, next) = read_name(pkt, off)?;
        let t = pkt.get(next..next + 2)?;
        out.push((name, u16::from_be_bytes([t[0], t[1]])));
        off = next + 4;
    }
    Some((id, out))
}

/// 在局域网里找一种服务（ADR 0043）：发一个老式单播的 PTR 查询（源端口不是 5353，对方单播回），
/// 等 `wait`，回每个实例的名字和地址（回话的来源地址、SRV 的端口）。自己的应答器听不到这个查询。
pub fn browse(kind: &str, wait: std::time::Duration) -> Vec<(String, SocketAddrV4)> {
    let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Vec::new();
    };
    if let Some(ip) = crate::current().map(|i| i.ip) {
        set_multicast_if(&sock, ip);
    }
    let _ = sock.set_multicast_loop_v4(false);
    if sock.send_to(&ptr_query(kind), SocketAddrV4::new(MDNS_GROUP, MDNS_PORT)).is_err() {
        return Vec::new();
    }
    let end = std::time::Instant::now() + wait;
    let (mut out, mut buf) = (Vec::<(String, SocketAddrV4)>::new(), [0u8; 1500]);
    while let Some(left) = end.checked_duration_since(std::time::Instant::now()).filter(|d| !d.is_zero()) {
        let _ = sock.set_read_timeout(Some(left));
        let Ok((n, SocketAddr::V4(from))) = sock.recv_from(&mut buf) else {
            continue;
        };
        for (name, port) in instances(&buf[..n], kind) {
            let at = SocketAddrV4::new(*from.ip(), port);
            if !out.iter().any(|(_, a)| *a == at) {
                out.push((name, at));
            }
        }
    }
    out
}

/// 问一种服务有哪些实例的查询包。
fn ptr_query(kind: &str) -> Vec<u8> {
    let mut v = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    v.extend_from_slice(&encode_name(&format!("{}.local", kind.trim_end_matches(".local"))));
    v.extend_from_slice(&PTR.to_be_bytes());
    v.extend_from_slice(&1u16.to_be_bytes());
    v
}

/// 从一个回话里挑出 `kind` 的实例：实例名（第一个标签）和 SRV 的端口。TTL 是 0 的（撤了的）不算。
fn instances(p: &[u8], kind: &str) -> Vec<(String, u16)> {
    let count = |i: usize| p.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize).unwrap_or(0);
    if p.len() < 12 || count(2) & 0x8000 == 0 {
        return Vec::new();
    }
    let suffix = format!(".{}.local", kind.trim_end_matches(".local")).to_lowercase();
    let mut off = 12;
    for _ in 0..count(4) {
        let Some((_, next)) = read_name(p, off) else { return Vec::new() };
        off = next + 4;
    }
    let mut out = Vec::new();
    for _ in 0..count(6) + count(8) + count(10) {
        let Some((name, next)) = read_name(p, off) else { break };
        let Some(head) = p.get(next..next + 10) else { break };
        let rtype = u16::from_be_bytes([head[0], head[1]]);
        let ttl = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
        let len = u16::from_be_bytes([head[8], head[9]]) as usize;
        let data = next + 10;
        if rtype == SRV && ttl > 0 && name.to_lowercase().ends_with(&suffix) {
            if let Some(port) = p.get(data + 4..data + 6) {
                let instance = name[..name.len() - suffix.len()].to_string();
                out.push((instance, u16::from_be_bytes([port[0], port[1]])));
            }
        }
        off = data + len;
    }
    out
}

const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;
const ANY: u16 = 255;
/// 带主机名的记录（A、SRV）120 秒，别的 75 分钟（RFC 6762 第 10 节）。
const TTL_HOST: u32 = 120;
const TTL_OTHER: u32 = 4500;
/// 服务枚举：问这个名字的，回所有在回的服务类型（RFC 6763 第 9 节）。
const ENUM: &str = "_services._dns-sd._udp.local";

/// 一条记录：名字（编好的）、类型、cache-flush、TTL、内容。
struct Rec {
    name: Vec<u8>,
    rtype: u16,
    flush: bool,
    ttl: u32,
    data: Vec<u8>,
}

impl Rec {
    fn put(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(&self.name);
        v.extend_from_slice(&self.rtype.to_be_bytes());
        v.extend_from_slice(&(if self.flush { 0x8001u16 } else { 1 }).to_be_bytes());
        v.extend_from_slice(&self.ttl.to_be_bytes());
        v.extend_from_slice(&(self.data.len() as u16).to_be_bytes());
        v.extend_from_slice(&self.data);
    }
}

fn kind_name(svc: &Service) -> Vec<u8> {
    encode_name(&format!("{}.local", svc.kind))
}

/// 实例的全名：实例名是一个标签（里面可以有空格、中文），后面接服务类型。
fn instance_name(svc: &Service) -> Vec<u8> {
    let mut v = vec![svc.instance.len() as u8];
    v.extend_from_slice(svc.instance.as_bytes());
    v.extend_from_slice(&kind_name(svc));
    v
}

fn ptr(svc: &Service, gone: bool) -> Rec {
    Rec { name: kind_name(svc), rtype: PTR, flush: false, ttl: if gone { 0 } else { TTL_OTHER }, data: instance_name(svc) }
}

fn srv(svc: &Service, host: &[u8], gone: bool) -> Rec {
    let mut data = vec![0, 0, 0, 0];
    data.extend_from_slice(&svc.port.to_be_bytes());
    data.extend_from_slice(host);
    Rec { name: instance_name(svc), rtype: SRV, flush: true, ttl: if gone { 0 } else { TTL_HOST }, data }
}

fn txt(svc: &Service, gone: bool) -> Rec {
    let mut data = Vec::new();
    for item in &svc.txt {
        data.push(item.len() as u8);
        data.extend_from_slice(item.as_bytes());
    }
    // 没有 TXT 也要有一个空串（RFC 6763 第 6.1 节）。
    if data.is_empty() {
        data.push(0);
    }
    Rec { name: instance_name(svc), rtype: TXT, flush: true, ttl: if gone { 0 } else { TTL_OTHER }, data }
}

fn a(host: &[u8], ip: Ipv4Addr) -> Rec {
    Rec { name: host.to_vec(), rtype: 1, flush: true, ttl: TTL_HOST, data: ip.octets().to_vec() }
}

fn packet(id: u16, answers: &[Rec], extra: &[Rec]) -> Vec<u8> {
    let mut v = Vec::with_capacity(256);
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&0x8400u16.to_be_bytes()); // 回答，权威
    v.extend_from_slice(&0u16.to_be_bytes());
    v.extend_from_slice(&(answers.len() as u16).to_be_bytes());
    v.extend_from_slice(&0u16.to_be_bytes());
    v.extend_from_slice(&(extra.len() as u16).to_be_bytes());
    for r in answers.iter().chain(extra) {
        r.put(&mut v);
    }
    v
}

/// 一个服务的全部：PTR、SRV、TXT，附加 A。`gone` 是撤：TTL 为 0，不带 A（自己的名字还在）。
fn build_service(id: u16, svc: &Service, host: &[u8], ip: Ipv4Addr, gone: bool) -> Vec<u8> {
    let answers = [ptr(svc, gone), srv(svc, host, gone), txt(svc, gone)];
    if gone {
        packet(id, &answers, &[])
    } else {
        packet(id, &answers, &[a(host, ip)])
    }
}

/// 问的是在回的服务：回该回的记录。不是问它们的回 None。
fn service_reply(pkt: &[u8], svcs: &[Service], host: &[u8], ip: Ipv4Addr) -> Option<Vec<u8>> {
    if svcs.is_empty() {
        return None;
    }
    let (id, qs) = questions(pkt)?;
    let (mut answers, mut extra) = (Vec::new(), Vec::new());
    let mut with_a = false;
    for (name, qtype) in qs {
        for svc in svcs {
            let kind = format!("{}.local", svc.kind);
            let inst = format!("{}.{kind}", svc.instance);
            if name.eq_ignore_ascii_case(ENUM) && matches!(qtype, PTR | ANY) {
                answers.push(Rec { name: encode_name(ENUM), rtype: PTR, flush: false, ttl: TTL_OTHER, data: kind_name(svc) });
            } else if name.eq_ignore_ascii_case(&kind) && matches!(qtype, PTR | ANY) {
                answers.push(ptr(svc, false));
                extra.push(srv(svc, host, false));
                extra.push(txt(svc, false));
                with_a = true;
            } else if name.eq_ignore_ascii_case(&inst) {
                if matches!(qtype, SRV | ANY) {
                    answers.push(srv(svc, host, false));
                    with_a = true;
                }
                if matches!(qtype, TXT | ANY) {
                    answers.push(txt(svc, false));
                }
            }
        }
    }
    if answers.is_empty() {
        return None;
    }
    if with_a {
        extra.push(a(host, ip));
    }
    Some(packet(id, &answers, &extra))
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
mod service_tests {
    use super::*;

    fn svc() -> Service {
        Service { kind: "_vibebuddy-vibeplay._tcp".into(), instance: "小黄的掌机".into(), port: 7342, txt: vec!["key=abc".into(), "v=1".into()] }
    }

    fn query(name: &[u8], qtype: u16) -> Vec<u8> {
        let mut v = vec![0x12, 0x34, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        v.extend_from_slice(name);
        v.extend_from_slice(&qtype.to_be_bytes());
        v.extend_from_slice(&1u16.to_be_bytes());
        v
    }

    /// 读一个回答里的记录：名字、类型、TTL、内容。
    fn records(p: &[u8]) -> Vec<(String, u16, u32, Vec<u8>)> {
        let n = (u16::from_be_bytes([p[6], p[7]]) + u16::from_be_bytes([p[8], p[9]]) + u16::from_be_bytes([p[10], p[11]])) as usize;
        let (mut off, mut out) = (12, Vec::new());
        for _ in 0..n {
            let (name, next) = read_name(p, off).unwrap();
            let rtype = u16::from_be_bytes([p[next], p[next + 1]]);
            let ttl = u32::from_be_bytes(p[next + 4..next + 8].try_into().unwrap());
            let len = u16::from_be_bytes([p[next + 8], p[next + 9]]) as usize;
            out.push((name, rtype, ttl, p[next + 10..next + 10 + len].to_vec()));
            off = next + 10 + len;
        }
        out
    }

    #[test]
    fn browsing_gets_ptr_srv_txt_and_a() {
        let host = encode_name("qing.local");
        let ip = Ipv4Addr::new(192, 168, 1, 34);
        let r = service_reply(&query(&encode_name("_vibebuddy-vibeplay._tcp.local"), PTR), &[svc()], &host, ip).expect("要回");
        assert_eq!(&r[..2], &[0x12, 0x34]);
        let recs = records(&r);
        let types: Vec<u16> = recs.iter().map(|r| r.1).collect();
        assert_eq!(types, vec![PTR, SRV, TXT, 1]);
        assert_eq!(recs[0].0, "_vibebuddy-vibeplay._tcp.local");
        assert_eq!(read_name(&recs[0].3, 0).unwrap().0, "小黄的掌机._vibebuddy-vibeplay._tcp.local");
        assert_eq!(&recs[1].3[4..6], &7342u16.to_be_bytes(), "SRV 的端口");
        assert_eq!(read_name(&recs[1].3, 6).unwrap().0, "qing.local", "SRV 指向自己的名字");
        assert_eq!(recs[2].3, b"\x07key=abc\x03v=1".to_vec());
        assert_eq!(recs[3].3, vec![192, 168, 1, 34]);
        assert!(recs.iter().all(|r| r.2 > 0));
    }

    #[test]
    fn browsing_finds_the_instance_and_port() {
        let host = encode_name("qing.local");
        let ip = Ipv4Addr::new(192, 168, 1, 34);
        let s = svc();
        let r = service_reply(&ptr_query(&s.kind), &[s.clone()], &host, ip).expect("browse 发的查询要有人回");
        assert_eq!(instances(&r, &s.kind), vec![("小黄的掌机".to_string(), 7342)]);
        assert!(instances(&r, "_other._tcp").is_empty(), "别的服务不算");
        let gone = build_service(0, &s, &host, ip, true);
        assert!(instances(&gone, &s.kind).is_empty(), "撤了的不算");
        assert!(instances(&ptr_query(&s.kind), &s.kind).is_empty(), "查询不是回话");
        assert!(instances(&r[..r.len() / 2], &s.kind).len() <= 1, "截断的包不出错");
    }

    #[test]
    fn instance_questions_and_enumeration() {
        let host = encode_name("qing.local");
        let ip = Ipv4Addr::new(10, 0, 2, 15);
        let s = svc();
        let r = service_reply(&query(&instance_name(&s), TXT), &[s.clone()], &host, ip).unwrap();
        assert_eq!(records(&r).iter().map(|r| r.1).collect::<Vec<_>>(), vec![TXT]);
        let r = service_reply(&query(&instance_name(&s), SRV), &[s.clone()], &host, ip).unwrap();
        assert_eq!(records(&r).iter().map(|r| r.1).collect::<Vec<_>>(), vec![SRV, 1]);
        let r = service_reply(&query(&encode_name(ENUM), PTR), &[s.clone()], &host, ip).unwrap();
        assert_eq!(read_name(&records(&r)[0].3, 0).unwrap().0, "_vibebuddy-vibeplay._tcp.local");
        assert!(service_reply(&query(&encode_name("_other._tcp.local"), PTR), &[s.clone()], &host, ip).is_none());
        assert!(service_reply(&query(&encode_name("_vibebuddy-vibeplay._tcp.local"), PTR), &[], &host, ip).is_none(), "没在回就不答");
        let empty = Service { txt: vec![], ..s };
        assert_eq!(records(&build_service(0, &empty, &host, ip, false))[2].3, vec![0], "没有 TXT 也有一个空串");
    }

    #[test]
    fn withdrawing_sends_ttl_zero_without_a() {
        let host = encode_name("qing.local");
        let p = build_service(0, &svc(), &host, Ipv4Addr::new(10, 0, 2, 15), true);
        let recs = records(&p);
        assert_eq!(recs.iter().map(|r| r.1).collect::<Vec<_>>(), vec![PTR, SRV, TXT]);
        assert!(recs.iter().all(|r| r.2 == 0));
        advertise("mdns-test", svc());
        assert!(services().contains(&svc()));
        withdraw("mdns-test");
        assert!(!services().contains(&svc()));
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
        // 替 app 回服务（ADR 0035）：问 PTR，回 PTR、SRV、TXT、A；撤了就不回。
        let mut ptr = vec![0x12, 0x21, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        ptr.extend_from_slice(&encode_name("_qing-live._tcp.local"));
        ptr.extend_from_slice(&[0, 12, 0, 1]);
        advertise("live", Service { kind: "_qing-live._tcp".into(), instance: "live-test".into(), port: 7342, txt: vec!["v=1".into()] });
        q.send_to(&ptr, "127.0.0.1:5353").unwrap();
        let (n, _) = q.recv_from(&mut buf).expect("问服务没回");
        let r = &buf[..n];
        assert_eq!(&r[..2], &[0x12, 0x21]);
        assert_eq!(&r[6..8], &[0, 1], "回答 1 条：PTR");
        assert_eq!(&r[10..12], &[0, 3], "附加 3 条：SRV、TXT、A");
        assert!(r.windows(10).any(|w| w == b"\x09live-test"));
        withdraw("live");
        q.send_to(&ptr, "127.0.0.1:5353").unwrap();
        assert!(q.recv_from(&mut buf).is_err(), "撤了就不回");
    }
}
