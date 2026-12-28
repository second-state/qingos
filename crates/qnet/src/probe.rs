//! 替 app 探本网段（docs/adr/0064）：网段的检查、限速，UDP 收发、TCP 连接、TCP 收发。
//!
//! 这里只管网络。谁能用、请求的格式、上限在 qmcp 的 `probe`。
//! 本网段由 [`Scope::current`] 定：设备上是联网的结果，开发机上默认只有 127.0.0.1，设了 `QING_PROBE_NET` 才是那个网段。

use anyhow::{anyhow, bail, Result};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// 网段最大到 /20（4096 个地址）。再大不是家里的网。
pub const MIN_PREFIX: u8 = 20;
/// 新连接和发出的 UDP 包，两个之间至少隔多久：一秒合计 500 个。
const PACE: Duration = Duration::from_millis(2);
/// 同时最多几个 TCP 连接。
const MAX_TCP: usize = 64;
/// 一个回包、一次读最多几个字节。
pub const MAX_BYTES: usize = 64 * 1024;
/// 收到一些字节以后，多久没有新的就算读完。
const IDLE: Duration = Duration::from_millis(300);

const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);

/// 收发的是哪一种。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Udp,
    Tcp,
}

/// 本网段：本机地址、前缀、网关、DNS。
#[derive(Clone, Debug)]
pub struct Scope {
    pub ifname: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    /// 开发机上只许 127/8：测试在本机起假服务。
    pub loopback: bool,
}

impl Scope {
    /// 现在的本网段。设备上没联网是 None。
    pub fn current() -> Option<Scope> {
        if let Ok(v) = std::env::var("QING_PROBE_NET") {
            return Scope::parse_dev(&v);
        }
        if let Some(n) = crate::current() {
            return Some(Scope { ifname: n.ifname, ip: n.ip, prefix: u32::from(n.mask).count_ones() as u8, gateway: n.gateway, dns: n.dns, loopback: false });
        }
        // 开发机：没有自己配的网卡。默认只许本机。
        if cfg!(target_os = "linux") && std::path::Path::new("/var/qing").is_dir() {
            return None;
        }
        Some(Scope { ifname: "lo".into(), ip: Ipv4Addr::LOCALHOST, prefix: 32, gateway: None, dns: vec![], loopback: true })
    }

    /// 开发机上的 `QING_PROBE_NET=192.168.1.20/24`：地址是本机的，前缀是网段。127 开头的只许本机。
    fn parse_dev(v: &str) -> Option<Scope> {
        let (ip, prefix) = v.trim().split_once('/')?;
        let ip: Ipv4Addr = ip.parse().ok()?;
        let prefix: u8 = prefix.parse().ok().filter(|p| *p <= 32)?;
        Some(Scope { ifname: "dev".into(), ip, prefix, gateway: None, dns: crate::dns_servers(), loopback: ip.is_loopback() })
    }

    fn mask(&self) -> u32 {
        if self.prefix == 0 {
            0
        } else {
            u32::MAX << (32 - self.prefix as u32)
        }
    }

    /// 地址在不在本网段里。
    pub fn contains(&self, a: Ipv4Addr) -> bool {
        u32::from(a) & self.mask() == u32::from(self.ip) & self.mask()
    }

    /// 本网段的广播地址。
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.ip) | !self.mask())
    }

    /// 本网段里的地址，不含网络地址、广播地址和本机。最多 4096 个。
    pub fn hosts(&self) -> Vec<Ipv4Addr> {
        if self.prefix < MIN_PREFIX || self.loopback {
            return vec![];
        }
        let base = u32::from(self.ip) & self.mask();
        let n = 1u32 << (32 - self.prefix as u32);
        (1..n.saturating_sub(1)).map(|i| Ipv4Addr::from(base + i)).filter(|a| *a != self.ip).collect()
    }

    /// 能不能往这里发（ADR 0064 第 3 条）。不能就说为什么。
    pub fn check(&self, to: SocketAddrV4, proto: Proto) -> std::result::Result<(), String> {
        let a = *to.ip();
        if self.loopback {
            return if a.is_loopback() { Ok(()) } else { Err(format!("{a} is not allowed: a development computer allows only 127.0.0.1 (set QING_PROBE_NET to probe a real network)")) };
        }
        if self.prefix < MIN_PREFIX {
            return Err(format!("the local network /{} is too large to be a home network", self.prefix));
        }
        if proto == Proto::Udp && (to == MDNS || to == SSDP) {
            return Ok(());
        }
        if proto == Proto::Udp && to.port() == 53 && self.dns.contains(&a) {
            return Ok(());
        }
        if proto == Proto::Udp && a == self.broadcast() && to.port() == 137 {
            return Ok(());
        }
        if a.is_loopback() || a == self.ip {
            return Err(format!("{a} is this device, not allowed"));
        }
        if !private(a) {
            return Err(format!("{a} is not a private address"));
        }
        if !self.contains(a) || a == self.broadcast() {
            return Err(format!("{a} is not in the local network {}/{}", self.ip, self.prefix));
        }
        Ok(())
    }

    /// 网卡的 MAC。读不到是空的。
    pub fn mac(&self) -> String {
        std::fs::read_to_string(format!("/sys/class/net/{}/address", self.ifname)).map(|s| s.trim().to_string()).unwrap_or_default()
    }
}

/// 私有地址：10/8、172.16/12、192.168/16、169.254/16。
pub fn private(a: Ipv4Addr) -> bool {
    a.is_private() || a.is_link_local()
}

/// 内核的 ARP 表里本网段的那些：地址和 MAC。只要解析完的。
pub fn arp_table(scope: &Scope) -> Vec<(Ipv4Addr, String)> {
    parse_arp(&std::fs::read_to_string("/proc/net/arp").unwrap_or_default(), scope)
}

fn parse_arp(text: &str, scope: &Scope) -> Vec<(Ipv4Addr, String)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let ip: Ipv4Addr = f.first()?.parse().ok()?;
            let flags = u32::from_str_radix(f.get(2)?.trim_start_matches("0x"), 16).ok()?;
            let mac = f.get(3)?.to_lowercase();
            (flags & 0x2 != 0 && mac != "00:00:00:00:00:00" && (scope.loopback || scope.contains(ip))).then_some((ip, mac))
        })
        .collect()
}

/// 排队：两个新连接或 UDP 包之间至少隔 [`PACE`]。几个 app 共用。
async fn pace() {
    static NEXT: tokio::sync::Mutex<Option<Instant>> = tokio::sync::Mutex::const_new(None);
    let mut next = NEXT.lock().await;
    let now = Instant::now();
    let at = next.map_or(now, |t| t.max(now));
    *next = Some(at + PACE);
    drop(next);
    tokio::time::sleep_until(at.into()).await;
}

fn tcp_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_TCP);
    &SLOTS
}

/// 从一个临时端口发给每个目标，再收 `wait` 内的回包，最多 `max_replies` 个。`wait` 是 0 就只发不收。
pub async fn udp_exchange(to: &[SocketAddrV4], data: &[u8], wait: Duration, max_replies: usize) -> Result<Vec<(SocketAddr, Vec<u8>)>> {
    let sock = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    sock.set_broadcast(true)?;
    sock.set_multicast_ttl_v4(1)?;
    for t in to {
        pace().await;
        // 一个地址发不出去（没有路由、ARP 没回）不影响别的。
        let _ = sock.send_to(data, t).await;
    }
    let mut out = Vec::new();
    if wait.is_zero() {
        return Ok(out);
    }
    let end = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; MAX_BYTES];
    while out.len() < max_replies {
        match tokio::time::timeout_at(end, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, from))) => out.push((from, buf[..n].to_vec())),
            Ok(Err(_)) => continue, // ICMP 报的不可达：不算回包
            Err(_) => break,
        }
    }
    Ok(out)
}

/// 一个端口连上没有。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcpState {
    Open,
    Refused,
    Timeout,
}

impl TcpState {
    pub fn as_str(self) -> &'static str {
        match self {
            TcpState::Open => "open",
            TcpState::Refused => "refused",
            TcpState::Timeout => "timeout",
        }
    }
}

/// 连一下就关。结果和 `to` 一一对上。
pub async fn tcp_probe(to: &[SocketAddrV4], timeout: Duration) -> Vec<TcpState> {
    let mut set = tokio::task::JoinSet::new();
    for (i, t) in to.iter().copied().enumerate() {
        set.spawn(async move {
            let _slot = tcp_slots().acquire().await;
            pace().await;
            let st = match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(t)).await {
                Ok(Ok(_)) => TcpState::Open,
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => TcpState::Refused,
                _ => TcpState::Timeout,
            };
            (i, st)
        });
    }
    let mut out = vec![TcpState::Timeout; to.len()];
    while let Some(r) = set.join_next().await {
        if let Ok((i, st)) = r {
            out[i] = st;
        }
    }
    out
}

/// 一次 TCP 收发的结果。
#[derive(Debug, Default)]
pub struct Exchange {
    /// 每一步读到的。
    pub reads: Vec<Vec<u8>>,
    /// 做了 TLS：协议版本和对方给的证书（DER，第一张是它自己的）。
    pub tls: Option<(String, Vec<Vec<u8>>)>,
    /// 对方关了连接。
    pub closed: bool,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// 连上 `to`，按 `steps` 一步步收发：一步是先发（可以是空的），再读到 `read_max` 字节、对方关、
/// 收到一些以后 300 毫秒没有新的、或者到了总的 `timeout`。`tls` 是真的先做 TLS 握手，不验证书。
pub async fn tcp_exchange(to: SocketAddrV4, tls: bool, steps: &[(Vec<u8>, usize)], timeout: Duration) -> Result<Exchange> {
    let end = tokio::time::Instant::now() + timeout;
    let _slot = tcp_slots().acquire().await;
    pace().await;
    let tcp = tokio::time::timeout_at(end, tokio::net::TcpStream::connect(to)).await.map_err(|_| anyhow!("cannot connect: timeout"))??;
    let mut ex = Exchange::default();
    let mut io: Box<dyn Io> = if tls {
        let name = tokio_rustls::rustls::pki_types::ServerName::IpAddress((*to.ip()).into());
        let s = tokio::time::timeout_at(end, tokio_rustls::TlsConnector::from(any_cert()).connect(name, tcp)).await.map_err(|_| anyhow!("TLS handshake timeout"))?.map_err(|e| anyhow!("TLS handshake failed: {e}"))?;
        let (_, c) = s.get_ref();
        let version = c.protocol_version().map(|v| format!("{v:?}")).unwrap_or_default();
        let certs = c.peer_certificates().unwrap_or_default().iter().map(|d| d.to_vec()).collect();
        ex.tls = Some((version, certs));
        Box::new(s)
    } else {
        Box::new(tcp)
    };
    for (send, read_max) in steps {
        if !send.is_empty() && tokio::time::timeout_at(end, io.write_all(send)).await.map_err(|_| anyhow!("cannot send: timeout"))?.is_err() {
            ex.closed = true;
            break;
        }
        let (got, closed) = read_some(&mut io, (*read_max).min(MAX_BYTES), end).await;
        ex.reads.push(got);
        if closed {
            ex.closed = true;
            break;
        }
    }
    Ok(ex)
}

/// 读到 `max` 字节、对方关、收到一些以后 [`IDLE`] 没有新的、或者到 `end`。回读到的和对方关了没有。
async fn read_some(io: &mut Box<dyn Io>, max: usize, end: tokio::time::Instant) -> (Vec<u8>, bool) {
    let mut got = Vec::new();
    let mut buf = vec![0u8; 4096];
    while got.len() < max {
        let until = if got.is_empty() { end } else { end.min(tokio::time::Instant::now() + IDLE) };
        match tokio::time::timeout_at(until, io.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) => return (got, true),
            Ok(Ok(n)) => got.extend_from_slice(&buf[..n.min(max - got.len())]),
            Err(_) => break,
        }
    }
    (got, false)
}

/// 测速最多几秒（ADR 0078）。
pub const MAX_SPEED_SECS: u64 = 10;
/// 测延迟发几个包、隔多久。
pub const ECHO_COUNT: usize = 40;
const ECHO_GAP: Duration = Duration::from_millis(20);
/// 最后一个包发出以后，再等多久回包。
const ECHO_TAIL: Duration = Duration::from_secs(1);

/// 同一时刻只测一次：两次一起测，量出来的都不对。
fn speed_lock() -> std::result::Result<tokio::sync::MutexGuard<'static, ()>, tokio::sync::TryLockError> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.try_lock()
}

const SPEED_BUSY: &str = "the previous speed test is still running";

/// 测下行：连上测速服务，发 `DOWN 秒数`，它连着发这么多秒。数收到的字节，从第一个字节到最后一个字节记时间。
/// 回（字节数，毫秒）。对方多发也只收到 `secs` 加 5 秒为止。
pub async fn speed_down(to: SocketAddrV4, secs: u64) -> Result<(u64, u64)> {
    let _one = speed_lock().map_err(|_| anyhow!(SPEED_BUSY))?;
    let end = tokio::time::Instant::now() + Duration::from_secs(secs + 5);
    pace().await;
    let mut tcp = tokio::time::timeout_at(end, tokio::net::TcpStream::connect(to)).await.map_err(|_| anyhow!("cannot connect: timeout"))??;
    tcp.write_all(format!("DOWN {secs}\n").as_bytes()).await?;
    let mut buf = vec![0u8; MAX_BYTES];
    let (mut bytes, mut first, mut last) = (0u64, None, None);
    loop {
        match tokio::time::timeout_at(end, tcp.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => {
                let now = Instant::now();
                first.get_or_insert(now);
                last = Some(now);
                bytes += n as u64;
            }
        }
    }
    match (first, last) {
        (Some(f), Some(l)) => Ok((bytes, l.duration_since(f).as_millis() as u64)),
        _ => bail!("the other side sent nothing"),
    }
}

/// 测上行：发 `UP 秒数`，连着发这么多秒，关掉发的一头。测速服务回 `RESULT 字节数 毫秒`：它那边收到的才算数。
pub async fn speed_up(to: SocketAddrV4, secs: u64) -> Result<(u64, u64)> {
    let _one = speed_lock().map_err(|_| anyhow!(SPEED_BUSY))?;
    let end = tokio::time::Instant::now() + Duration::from_secs(secs + 15);
    pace().await;
    let mut tcp = tokio::time::timeout_at(end, tokio::net::TcpStream::connect(to)).await.map_err(|_| anyhow!("cannot connect: timeout"))??;
    tcp.write_all(format!("UP {secs}\n").as_bytes()).await?;
    let chunk = vec![0u8; MAX_BYTES];
    let stop = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < stop {
        match tokio::time::timeout_at(stop, tcp.write_all(&chunk)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => bail!("the connection broke during the send: {e}"),
            Err(_) => break,
        }
    }
    tcp.shutdown().await?;
    let text = String::from_utf8_lossy(&read_line(&mut tcp, end).await).to_string();
    let f: Vec<&str> = text.split_whitespace().collect();
    match (f.first(), f.get(1).and_then(|b| b.parse().ok()), f.get(2).and_then(|m| m.parse().ok())) {
        (Some(&"RESULT"), Some(b), Some(m)) => Ok((b, m)),
        _ => bail!("the other side did not reply RESULT"),
    }
}

/// 读到换行、对方关、或者到 `end`。
async fn read_line(tcp: &mut tokio::net::TcpStream, end: tokio::time::Instant) -> Vec<u8> {
    let mut line = Vec::new();
    let mut buf = [0u8; 256];
    while !line.contains(&b'\n') && line.len() < 1024 {
        match tokio::time::timeout_at(end, tcp.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => line.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
    line
}

/// 测延迟：往回显服务发 [`ECHO_COUNT`] 个 UDP 包，隔 20 毫秒一个。回每个包的来回毫秒，没回的是 None。
/// 包里是「qing」、序号、这一次的记号（取自时钟）：认得出是哪一个，上一次迟到的包不算。
pub async fn udp_echo(to: SocketAddrV4) -> Result<Vec<Option<f64>>> {
    let _one = speed_lock().map_err(|_| anyhow!(SPEED_BUSY))?;
    let sock = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    sock.connect(to).await?;
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().subsec_nanos().to_be_bytes();
    let packet = |i: usize| -> Vec<u8> { [&b"qing"[..], &(i as u32).to_be_bytes(), &nonce].concat() };
    let mut sent: Vec<Option<Instant>> = vec![None; ECHO_COUNT];
    let mut rtt: Vec<Option<f64>> = vec![None; ECHO_COUNT];
    let mut buf = [0u8; 2048];
    let start = tokio::time::Instant::now();
    let mut next = 0;
    let end = start + ECHO_GAP * ECHO_COUNT as u32 + ECHO_TAIL;
    loop {
        let send_at = start + ECHO_GAP * next as u32;
        let until = if next < ECHO_COUNT { send_at } else { end };
        tokio::select! {
            _ = tokio::time::sleep_until(until) => {
                if next >= ECHO_COUNT {
                    break;
                }
                pace().await;
                sent[next] = Some(Instant::now());
                // 一个包发不出去（ARP 还没回）算丢了，接着发。
                let _ = sock.send(&packet(next)).await;
                next += 1;
            }
            r = sock.recv(&mut buf) => {
                let Ok(n) = r else { continue };
                let b = &buf[..n];
                if n < 12 || &b[..4] != b"qing" || b[8..12] != nonce {
                    continue;
                }
                let i = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as usize;
                if let (Some(Some(t)), Some(slot)) = (sent.get(i), rtt.get_mut(i)) {
                    if slot.is_none() {
                        *slot = Some((t.elapsed().as_secs_f64() * 10000.0).round() / 10.0);
                    }
                }
                if next >= ECHO_COUNT && rtt.iter().zip(&sent).all(|(r, s)| r.is_some() || s.is_none()) {
                    break;
                }
            }
        }
    }
    Ok(rtt)
}

/// 不验证书的 TLS：只为读对方的证书和版本。
fn any_cert() -> Arc<tokio_rustls::rustls::ClientConfig> {
    use tokio_rustls::rustls;
    static CFG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .expect("ring supports the default TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
            .with_no_client_auth();
        Arc::new(cfg)
    })
    .clone()
}

/// 什么证书都收。签名照样验：握手本身不能是假的。
#[derive(Debug)]
struct AnyCert(Arc<tokio_rustls::rustls::crypto::CryptoProvider>);

impl tokio_rustls::rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _end: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        _mid: &[tokio_rustls::rustls::pki_types::CertificateDer<'_>],
        _name: &tokio_rustls::rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: tokio_rustls::rustls::pki_types::UnixTime,
    ) -> std::result::Result<tokio_rustls::rustls::client::danger::ServerCertVerified, tokio_rustls::rustls::Error> {
        Ok(tokio_rustls::rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        dss: &tokio_rustls::rustls::DigitallySignedStruct,
    ) -> std::result::Result<tokio_rustls::rustls::client::danger::HandshakeSignatureValid, tokio_rustls::rustls::Error> {
        tokio_rustls::rustls::crypto::verify_tls12_signature(msg, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        dss: &tokio_rustls::rustls::DigitallySignedStruct,
    ) -> std::result::Result<tokio_rustls::rustls::client::danger::HandshakeSignatureValid, tokio_rustls::rustls::Error> {
        tokio_rustls::rustls::crypto::verify_tls13_signature(msg, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<tokio_rustls::rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// 联网的客户端：qmcp 不直接依赖 reqwest。
pub type HttpClient = reqwest::Client;

/// 给局域网的 HTTP 用：不验证书、不跟跳转、十秒超时。只连本网段的地址，调用的人先查。
pub fn lan_http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5))
        .build()?)
}

/// 地址里的主机是不是一个 IPv4 地址，是的话连同端口给出来。局域网的 HTTP 只认地址，不认名字。
pub fn url_target(url: &str) -> Result<SocketAddrV4> {
    let (scheme, rest) = url.split_once("://").ok_or_else(|| anyhow!("bad address: {url}"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| anyhow!("bad port: {url}"))?),
        None => (authority, if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 }),
    };
    match host.parse::<Ipv4Addr>() {
        Ok(ip) => Ok(SocketAddrV4::new(ip, port)),
        Err(_) => bail!("LAN HTTP accepts only an IPv4 address, not a name: {host}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> Scope {
        Scope { ifname: "eth0".into(), ip: Ipv4Addr::new(192, 168, 1, 20), prefix: 24, gateway: Some(Ipv4Addr::new(192, 168, 1, 1)), dns: vec![Ipv4Addr::new(192, 168, 1, 1), Ipv4Addr::new(8, 8, 8, 8)], loopback: false }
    }

    fn at(a: [u8; 4], port: u16) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::from(a), port)
    }

    #[test]
    fn only_private_addresses_in_the_segment() {
        let s = home();
        assert!(s.check(at([192, 168, 1, 30], 22), Proto::Tcp).is_ok());
        assert!(s.check(at([192, 168, 2, 30], 22), Proto::Tcp).is_err(), "别的网段");
        assert!(s.check(at([93, 184, 216, 34], 80), Proto::Tcp).is_err(), "公网");
        assert!(s.check(at([192, 168, 1, 20], 80), Proto::Tcp).is_err(), "本机");
        assert!(s.check(at([127, 0, 0, 1], 80), Proto::Tcp).is_err(), "127");
        assert!(s.check(at([192, 168, 1, 255], 80), Proto::Tcp).is_err(), "广播地址只许 UDP 137");
    }

    #[test]
    fn the_exceptions_are_narrow() {
        let s = home();
        assert!(s.check(at([8, 8, 8, 8], 53), Proto::Udp).is_ok(), "DNS 服务器的 53");
        assert!(s.check(at([8, 8, 8, 8], 53), Proto::Tcp).is_err(), "只许 UDP");
        assert!(s.check(at([8, 8, 8, 8], 443), Proto::Udp).is_err());
        assert!(s.check(at([1, 1, 1, 1], 53), Proto::Udp).is_err(), "不是给的 DNS");
        assert!(s.check(at([224, 0, 0, 251], 5353), Proto::Udp).is_ok());
        assert!(s.check(at([239, 255, 255, 250], 1900), Proto::Udp).is_ok());
        assert!(s.check(at([224, 0, 0, 251], 80), Proto::Udp).is_err());
        assert!(s.check(at([192, 168, 1, 255], 137), Proto::Udp).is_ok());
        assert!(s.check(at([192, 168, 1, 255], 138), Proto::Udp).is_err());
    }

    #[test]
    fn a_big_segment_is_refused() {
        let s = Scope { prefix: 16, ..home() };
        assert!(s.check(at([192, 168, 1, 30], 22), Proto::Tcp).is_err());
        assert!(s.hosts().is_empty());
        assert_eq!(home().hosts().len(), 253);
    }

    #[test]
    fn the_dev_machine_only_allows_localhost() {
        let s = Scope::parse_dev("127.0.0.1/8").unwrap();
        assert!(s.check(at([127, 0, 0, 1], 8080), Proto::Tcp).is_ok());
        assert!(s.check(at([192, 168, 1, 30], 22), Proto::Tcp).is_err());
        assert!(Scope::parse_dev("192.168.1.20/24").unwrap().check(at([192, 168, 1, 30], 22), Proto::Tcp).is_ok());
    }

    #[test]
    fn arp_keeps_complete_entries_in_the_segment() {
        let t = "IP address       HW type     Flags       HW address            Mask     Device\n\
                 192.168.1.1      0x1         0x2         AA:BB:CC:DD:EE:01     *        eth0\n\
                 192.168.1.40     0x1         0x0         00:00:00:00:00:00     *        eth0\n\
                 10.0.0.5         0x1         0x2         aa:bb:cc:dd:ee:02     *        eth1\n";
        assert_eq!(parse_arp(t, &home()), vec![(Ipv4Addr::new(192, 168, 1, 1), "aa:bb:cc:dd:ee:01".to_string())]);
    }

    #[test]
    fn url_target_takes_only_addresses() {
        assert_eq!(url_target("https://192.168.1.5/login").unwrap(), at([192, 168, 1, 5], 443));
        assert_eq!(url_target("http://192.168.1.5:8080/x?y").unwrap(), at([192, 168, 1, 5], 8080));
        assert!(url_target("http://router.lan/").is_err());
    }

    #[tokio::test]
    async fn tcp_probe_and_exchange_on_localhost() {
        let open = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = open.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = open.accept().await {
                tokio::spawn(async move {
                    let _ = s.write_all(b"SSH-2.0-test\r\n").await;
                    let mut b = [0u8; 16];
                    if let Ok(n) = s.read(&mut b).await {
                        let _ = s.write_all(&b[..n]).await;
                    }
                });
            }
        });
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // 关掉了：连会被拒
        let st = tcp_probe(&[at([127, 0, 0, 1], port), at([127, 0, 0, 1], closed)], Duration::from_secs(1)).await;
        assert_eq!(st, vec![TcpState::Open, TcpState::Refused]);
        let ex = tcp_exchange(at([127, 0, 0, 1], port), false, &[(vec![], 64), (b"ping".to_vec(), 64)], Duration::from_secs(3)).await.unwrap();
        assert_eq!(ex.reads, vec![b"SSH-2.0-test\r\n".to_vec(), b"ping".to_vec()]);
    }

    /// 照 wifi_test_server.py 的协议起一个假的测速服务：DOWN 连发、UP 收完回 RESULT、UDP 回显（偶数号的包不回）。
    /// 测速同一时刻只许一个，所以三样在一个测试里按顺序测。
    #[tokio::test]
    async fn speed_against_a_fake_test_server() {
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = tcp.accept().await {
                tokio::spawn(async move {
                    let mut line = Vec::new();
                    let mut b = [0u8; 1];
                    while s.read(&mut b).await.unwrap_or(0) == 1 && b[0] != b'\n' {
                        line.push(b[0]);
                    }
                    let line = String::from_utf8(line).unwrap();
                    let secs: f64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
                    if line.starts_with("DOWN") {
                        let end = Instant::now() + Duration::from_secs_f64(secs);
                        while Instant::now() < end {
                            if s.write_all(&[0u8; 65536]).await.is_err() {
                                return;
                            }
                        }
                    } else {
                        let (mut total, t0) = (0u64, Instant::now());
                        let mut buf = vec![0u8; 65536];
                        while let Ok(n) = s.read(&mut buf).await {
                            if n == 0 {
                                break;
                            }
                            total += n as u64;
                        }
                        let _ = s.write_all(format!("RESULT {total} {}\n", t0.elapsed().as_millis()).as_bytes()).await;
                    }
                });
            }
        });
        let to = at([127, 0, 0, 1], port);
        let (bytes, ms) = speed_down(to, 1).await.unwrap();
        assert!(bytes > 65536 && (500..3000).contains(&ms), "{bytes} 字节 {ms} 毫秒");
        let (bytes, ms) = speed_up(to, 1).await.unwrap();
        assert!(bytes > 65536 && (500..3000).contains(&ms), "{bytes} 字节 {ms} 毫秒");

        let echo = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let uport = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut b = [0u8; 64];
            while let Ok((n, from)) = echo.recv_from(&mut b).await {
                if n >= 8 && b[7] % 2 == 1 {
                    let _ = echo.send_to(&b[..n], from).await;
                }
            }
        });
        let rtt = udp_echo(at([127, 0, 0, 1], uport)).await.unwrap();
        assert_eq!(rtt.len(), ECHO_COUNT);
        assert!(rtt.iter().enumerate().all(|(i, r)| r.is_some() == (i % 2 == 1)), "{rtt:?}");
        assert!(rtt[1].unwrap() < 100.0, "{rtt:?}");
        assert!(speed_down(at([127, 0, 0, 1], std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()), 1).await.is_err(), "关着的端口");
    }

    #[tokio::test]
    async fn udp_exchange_collects_replies() {
        let echo = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut b = [0u8; 64];
            if let Ok((n, from)) = echo.recv_from(&mut b).await {
                let _ = echo.send_to(&b[..n], from).await;
            }
        });
        let r = udp_exchange(&[at([127, 0, 0, 1], port)], b"hi", Duration::from_millis(500), 256).await.unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1, b"hi");
    }
}
