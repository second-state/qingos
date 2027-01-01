//! 替浏览器进程取网页（ADR 0079）。浏览器进程自己没有网络：它说要取什么，运行时在这里取，再把回来的东西交给它。
//!
//! 页自己跟重定向、自己带 cookie，所以这里不跟重定向，也不存 cookie。
//!
//! 能连到哪，有两种取法（[`Reach`]）：
//! - 登录页的：网页说去哪就去哪，只拦设备自己（回环地址）。那里有控制台，网页不该碰到。网关在局域网里，所以局域网不拦。
//! - agent 读网页的（ADR 0092 第 6 条）：只连公网。公网的网页指使不了设备去碰路由器和家里别的机器。

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

pub use reqwest::Url;

/// 一个回答的内容最多这么大。登录页用不到这么多；再大的不取完，报错。
pub const MAX_BODY: usize = 16 << 20;

/// 浏览器要取的一个东西。
#[derive(Clone, Debug)]
pub struct Fetch {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// 取的过程里出来的一样东西，按顺序：一个 `Response`，几个 `Data`，一个 `Done`。出错只有一个 `Error`。
#[derive(Clone, Debug, PartialEq)]
pub enum Got {
    Response { status: u16, headers: Vec<(String, String)>, url: String },
    Data(Vec<u8>),
    Done,
    Error(String),
}

/// [`Web::get`] 取来的一个网页。不是 2xx 的没有内容。
#[derive(Clone, Debug)]
pub struct Page {
    /// 跟着重定向最后到的地址。
    pub url: String,
    pub status: u16,
    /// Content-Type。没写是空的。
    pub kind: String,
    pub body: Vec<u8>,
    /// 后面还有，没取。
    pub cut: bool,
}

/// 没取到的原因。
#[derive(Clone, Debug)]
pub enum No {
    /// 不许去的地址。
    Address(String),
    /// 不要的那种内容。
    Kind(String),
    /// 没连上、断了、转来转去。名字指到不许的地方也在这里。
    Net(String),
}

#[derive(Clone)]
pub struct Web {
    client: reqwest::Client,
    reach: Reach,
}

/// 能连到哪。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// 哪都行。只给测试用（假的网关在本机上）。
    Any,
    /// 登录页的：除了设备自己。
    NotSelf,
    /// agent 读网页的：只有公网，只有 80 和 443 端口。
    Public,
    /// 和 `Public` 一样，另外许本机的任何端口：假的网站在本机上。
    #[cfg(test)]
    PublicAndTest,
}

impl Reach {
    /// 一个名字解析出来的地址里，连哪几个。
    /// `Public` 有一个不许的就整个不连：名字一半指公网、一半指局域网，不是正常的网站。IPv6 的不连，去掉。
    fn pick(self, ips: Vec<IpAddr>) -> Result<Vec<IpAddr>, &'static str> {
        let ips: Vec<IpAddr> = match self {
            Reach::Any => ips,
            Reach::NotSelf => ips.into_iter().filter(|ip| !inside(ip)).collect(),
            _ => {
                let v4: Vec<IpAddr> = ips.into_iter().filter(|ip| ip.is_ipv4()).collect();
                if v4.iter().any(|ip| !self.ip(ip)) {
                    return Err("this name points to an address that is not on the public internet, refused");
                }
                v4
            }
        };
        if ips.is_empty() {
            return Err(if self == Reach::NotSelf { "this name points to the device itself, refused" } else { "this name has no address that can be used" });
        }
        Ok(ips)
    }

    fn ip(self, ip: &IpAddr) -> bool {
        match (self, ip) {
            (Reach::Any, _) => true,
            (Reach::NotSelf, ip) => !inside(ip),
            #[cfg(test)]
            (Reach::PublicAndTest, ip) if *ip == IpAddr::V4(Ipv4Addr::LOCALHOST) => true,
            (_, IpAddr::V4(ip)) => public(ip),
            (_, IpAddr::V6(_)) => false,
        }
    }

    fn port(self, port: Option<u16>) -> bool {
        self != Reach::Public || matches!(port, Some(80 | 443))
    }
}

/// 解析名字，查过解析出来的地址再交给连接：连的就是查过的那几个。名字指到不许的地方也拦得住。
#[derive(Clone)]
struct Outside {
    reach: Reach,
    /// 测试用的名字。
    #[cfg(test)]
    names: std::collections::HashMap<String, Vec<IpAddr>>,
}

impl Outside {
    async fn lookup(&self, name: &str) -> anyhow::Result<Vec<IpAddr>> {
        #[cfg(test)]
        if let Some(ips) = self.names.get(name) {
            return Ok(ips.clone());
        }
        crate::resolve(name).await
    }
}

impl reqwest::dns::Resolve for Outside {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let me = self.clone();
        Box::pin(async move {
            let ips = me.lookup(name.as_str()).await.map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            let ips = me.reach.pick(ips)?;
            let addrs: reqwest::dns::Addrs = Box::new(ips.into_iter().map(|ip| std::net::SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}

/// 设备自己。写成 IPv6 的 `::ffff:127.0.0.1` 也是。
fn inside(ip: &IpAddr) -> bool {
    let ip = ip.to_canonical();
    ip.is_loopback() || ip.is_unspecified()
}

/// 不在公网上的 IPv4：本网络、私有、运营商内网、回环、链路本地、留给协议和文档的、组播、保留的（含广播）。
/// 198.18/15 不在里面：家里路由器上的代理常拿它当假地址，拦了就全都上不去。
const NOT_PUBLIC: &[(Ipv4Addr, u32)] = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

fn public(ip: &Ipv4Addr) -> bool {
    !NOT_PUBLIC.iter().any(|(net, bits)| (u32::from(*ip) ^ u32::from(*net)) >> (32 - bits) == 0)
}

/// 这个地址能不能取：只取 http 和 https，只去 `reach` 许的地方。
/// 写成数字的主机名在这里查（连接不为它解析名字），`Url` 已经把 `0x7f.1` 这种写法变成平常的。
fn allowed(url: &str, reach: Reach) -> Result<reqwest::Url, String> {
    let u = reqwest::Url::parse(url).map_err(|e| format!("bad address: {e}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(format!("refused an address with scheme {}", u.scheme()));
    }
    let host = u.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    let name = host.trim_end_matches('.');
    let own = name == "localhost" || name.ends_with(".localhost");
    if host.is_empty() || (own && reach != Reach::Any) {
        return Err("refused an address of the device itself".into());
    }
    if host.parse::<IpAddr>().is_ok_and(|ip| !reach.ip(&ip)) {
        return Err(if reach == Reach::NotSelf { "refused an address of the device itself" } else { "refused an address that is not on the public internet" }.into());
    }
    if !reach.port(u.port_or_known_default()) {
        return Err("refused a port other than 80 and 443".into());
    }
    Ok(u)
}

/// 取网页时最多跟几次重定向。
const MAX_REDIRECTS: usize = 5;

impl Web {
    /// 给登录页用。`local` 是真的才取回环地址：只给测试用（假的网关在本机上）。
    pub fn new(local: bool) -> anyhow::Result<Web> {
        Web::with(Outside {
            reach: if local { Reach::Any } else { Reach::NotSelf },
            #[cfg(test)]
            names: Default::default(),
        })
    }

    /// 给 agent 读网页用：只连公网（ADR 0092 第 6 条）。网页里的图、脚本、接口请求也用这一个取。
    pub fn public() -> anyhow::Result<Web> {
        Web::with(Outside {
            reach: Reach::Public,
            #[cfg(test)]
            names: Default::default(),
        })
    }

    fn with(names: Outside) -> anyhow::Result<Web> {
        let reach = names.reach;
        // 不走开发用的代理：登录页在设备自己的网上；读网页要自己解析名字才查得了地址。
        let client = reqwest::Client::builder()
            .dns_resolver(std::sync::Arc::new(names))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Web { client, reach })
    }

    /// 取一个。出来的东西一样一样交给 `on`。
    pub async fn fetch(&self, f: Fetch, mut on: impl FnMut(Got)) {
        if let Err(e) = self.run(f, &mut on).await {
            on(Got::Error(e));
        }
    }

    /// 这个地址许不许去。只看写着的，名字指到哪要连的时候才知道。
    pub fn may(&self, url: &str) -> Result<(), String> {
        allowed(url, self.reach).map(|_| ())
    }

    /// 取一个网页，跟着重定向走，最多 [`MAX_REDIRECTS`] 次，每次重新查去的地方。只用 GET。
    /// `wanted` 看 Content-Type 要不要，不要的不取内容。比 `max` 大的，后面的不取。
    pub async fn get(&self, url: &str, headers: &[(String, String)], max: usize, wanted: fn(&str) -> bool) -> Result<Page, No> {
        let mut url = url.to_string();
        for _ in 0..=MAX_REDIRECTS {
            allowed(&url, self.reach).map_err(No::Address)?;
            let f = Fetch { method: "GET".into(), url: url.clone(), headers: headers.to_vec(), body: vec![] };
            let mut r = self.open(f).await.map_err(No::Net)?;
            let head = |k: &str| r.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
            if let Some(to) = head("location").filter(|_| matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308)) {
                url = r.url().join(&to).map_err(|e| No::Address(format!("bad address: {e}")))?.to_string();
                continue;
            }
            let mut page = Page { url: r.url().to_string(), status: r.status().as_u16(), kind: head("content-type").unwrap_or_default(), body: vec![], cut: false };
            if !(200..300).contains(&page.status) {
                return Ok(page);
            }
            if !wanted(&page.kind) {
                return Err(No::Kind(page.kind));
            }
            while let Some(chunk) = r.chunk().await.map_err(|e| No::Net(said(&e)))? {
                let room = max - page.body.len();
                page.body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                if chunk.len() > room {
                    page.cut = true;
                    break;
                }
            }
            return Ok(page);
        }
        Err(No::Net("too many redirects".into()))
    }

    async fn run(&self, f: Fetch, on: &mut impl FnMut(Got)) -> Result<(), String> {
        let r = self.open(f).await?;
        // 检测时网关没给时间的，登录页的回答里多半有。读网页时不认：谁的网站都能写这个头。
        if self.reach == Reach::NotSelf {
            crate::sntp::set_from_web(r.headers());
        }
        pass(r, on).await
    }

    /// 查过去的地方，发请求，等到回答的头。
    async fn open(&self, f: Fetch) -> Result<reqwest::Response, String> {
        let url = allowed(&f.url, self.reach)?;
        let method = reqwest::Method::from_bytes(f.method.as_bytes()).map_err(|_| format!("unknown method {}", f.method))?;
        let mut req = self.client.request(method, url);
        for (k, v) in &f.headers {
            // 这几个由连接自己定。
            if !["host", "content-length", "connection", "transfer-encoding"].contains(&k.to_ascii_lowercase().as_str()) {
                req = req.header(k, v);
            }
        }
        if !f.body.is_empty() {
            req = req.body(f.body);
        }
        req.send().await.map_err(|e| said(&e))
    }
}

/// 一个回答一样一样交出去。
async fn pass(mut r: reqwest::Response, on: &mut impl FnMut(Got)) -> Result<(), String> {
    let headers = r.headers().iter().filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string()))).collect();
    on(Got::Response { status: r.status().as_u16(), headers, url: r.url().to_string() });
    let mut total = 0;
    while let Some(chunk) = r.chunk().await.map_err(|e| format!("{e}"))? {
        total += chunk.len();
        if total > MAX_BODY {
            return Err("the content is too large".into());
        }
        on(Got::Data(chunk.to_vec()));
    }
    on(Got::Done);
    Ok(())
}

/// 没连上的原因：最里面那一句说得出为什么（名字指到局域网，被拒了），外面几层只说「出错了」。
fn said(e: &reqwest::Error) -> String {
    let mut at: &dyn std::error::Error = e;
    while let Some(s) = at.source() {
        at = s;
    }
    let (out, why) = (e.to_string(), at.to_string());
    if out.contains(&why) { out } else { format!("{out}: {why}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn only_http_and_never_the_device_itself() {
        assert!(allowed("http://10.0.0.1/login?mac=1", Reach::NotSelf).is_ok());
        assert!(allowed("https://portal.example.com/", Reach::NotSelf).is_ok());
        for bad in ["file:///etc/passwd", "ftp://a/b", "http://127.0.0.1/", "http://localhost:8080/api", "http://[::1]/", "http://0.0.0.0/", "http://a.localhost/", "http://localhost./", "http://[::ffff:127.0.0.1]/", "http://2130706433/", "不是地址"] {
            assert!(allowed(bad, Reach::NotSelf).is_err(), "{bad}");
        }
        assert!(allowed("http://127.0.0.1:1/", Reach::Any).is_ok());
    }

    /// 对着本机的一个假服务器：请求原样到，回答的头（两个 Set-Cookie）和内容原样回来，重定向不跟。
    #[tokio::test]
    async fn fetch_passes_the_request_and_the_answer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let mut got = Vec::new();
            while !String::from_utf8_lossy(&got).contains("room=1208") {
                let n = s.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
            }
            s.write_all(b"HTTP/1.1 302 Found\r\nLocation: /ok\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nContent-Length: 2\r\n\r\nhi").await.unwrap();
            String::from_utf8_lossy(&got).into_owned()
        });
        let web = Web::new(true).unwrap();
        let mut seen = Vec::new();
        let f = Fetch { method: "POST".into(), url: format!("http://127.0.0.1:{port}/auth"), headers: vec![("Cookie".into(), "sid=9".into()), ("Content-Type".into(), "application/x-www-form-urlencoded".into())], body: b"room=1208".to_vec() };
        web.fetch(f, |g| seen.push(g)).await;
        let req = server.await.unwrap().to_ascii_lowercase();
        assert!(req.starts_with("post /auth http/1.1") && req.contains("cookie: sid=9"), "{req}");
        let Got::Response { status, headers, .. } = &seen[0] else { panic!("{seen:?}") };
        assert_eq!(*status, 302);
        assert_eq!(headers.iter().filter(|(k, _)| k == "set-cookie").count(), 2);
        assert_eq!(seen[1..], [Got::Data(b"hi".to_vec()), Got::Done]);
        // 设备上：回环地址不取。
        let mut seen = Vec::new();
        Web::new(false).unwrap().fetch(Fetch { method: "GET".into(), url: format!("http://127.0.0.1:{port}/"), headers: vec![], body: vec![] }, |g| seen.push(g)).await;
        assert!(matches!(seen.as_slice(), [Got::Error(_)]), "{seen:?}");
    }

    fn v4(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// 每一类不在公网上的地址都不取，每段的头和尾；挨着它们的公网地址照取。
    #[test]
    fn public_refuses_every_address_that_is_not_on_the_internet() {
        let bad = [
            "0.0.0.0", "0.255.255.255", "10.0.0.0", "10.255.255.255", "100.64.0.0", "100.127.255.255", "127.0.0.1", "127.255.255.255", "169.254.0.0", "169.254.169.254",
            "172.16.0.0", "172.31.255.255", "192.0.0.1", "192.0.2.1", "192.88.99.1", "192.168.0.0", "192.168.255.255", "198.51.100.1", "203.0.113.1", "224.0.0.1", "239.255.255.255",
            "240.0.0.1", "255.255.255.255",
        ];
        for ip in bad {
            assert!(allowed(&format!("http://{ip}/"), Reach::Public).is_err(), "{ip}");
            assert!(Reach::Public.pick(vec![v4(ip)]).is_err(), "{ip}");
            assert!(Reach::Public.pick(vec![v4("1.1.1.1"), v4(ip)]).is_err(), "有一个不许的，整个不连：{ip}");
        }
        for ip in ["1.1.1.1", "9.255.255.255", "11.0.0.0", "100.63.255.255", "100.128.0.0", "169.253.0.1", "172.15.255.255", "172.32.0.0", "192.167.0.1", "192.169.0.1", "198.18.0.7", "198.19.255.255", "223.255.255.255"] {
            assert!(allowed(&format!("https://{ip}/"), Reach::Public).is_ok(), "{ip}");
            assert_eq!(Reach::Public.pick(vec![v4(ip)]).unwrap(), [v4(ip)]);
        }
    }

    /// 换个写法的地址、IPv6、别的端口也不取。
    #[test]
    fn public_refuses_other_spellings_ipv6_and_ports() {
        for bad in [
            "http://0x7f.1/", "http://3232235777/", "http://0300.0250.1.1/", "http://192.168.257/", "http://localhost/", "http://[::1]/", "http://[::ffff:192.168.1.1]/", "http://[fd00::1]/", "http://[2606:4700::1111]/",
            "http://a.com@192.168.1.1/", "http://example.com:8080/", "https://example.com:22/", "file:///etc/passwd",
        ] {
            assert!(allowed(bad, Reach::Public).is_err(), "{bad}");
        }
        for ok in ["http://example.com/", "https://example.com/", "http://example.com:443/", "https://example.com:80/"] {
            assert!(allowed(ok, Reach::Public).is_ok(), "{ok}");
        }
        // IPv6 的去掉，剩下的照连；只有 IPv6 的不连。
        assert_eq!(Reach::Public.pick(vec![v4("2606:4700::1111"), v4("1.1.1.1")]).unwrap(), [v4("1.1.1.1")]);
        assert!(Reach::Public.pick(vec![v4("2606:4700::1111")]).is_err());
    }

    /// 登录页的取法不变：网关在局域网里，什么端口都有。
    #[test]
    fn the_login_page_still_reaches_the_local_network() {
        for ok in ["http://192.168.1.1/", "http://10.0.0.1:8080/login", "http://100.64.0.1/", "http://[fe80::1]/"] {
            assert!(allowed(ok, Reach::NotSelf).is_ok(), "{ok}");
        }
        assert_eq!(Reach::NotSelf.pick(vec![v4("192.168.1.1"), v4("127.0.0.1")]).unwrap(), [v4("192.168.1.1")]);
        assert!(Reach::NotSelf.pick(vec![v4("127.0.0.1")]).is_err());
        assert_eq!((Web::new(false).unwrap().reach, Web::public().unwrap().reach), (Reach::NotSelf, Reach::Public));
    }

    /// 本机上的假网站：`/<n>` 重定向到 `/<n-1>`，`/0` 是网页，`/to?<地址>` 重定向到那个地址。返回端口和收到过几个请求。
    async fn site() -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let to = match path.strip_prefix("/to?") {
                    Some(u) => Some(u.to_string()),
                    None => path[1..].parse::<u32>().ok().filter(|n| *n > 0).map(|n| (n - 1).to_string()),
                };
                let answer = match to {
                    Some(to) => format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone"),
                    None => "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npage".to_string(),
                };
                let _ = s.write_all(answer.as_bytes()).await;
            }
        });
        (port, hits)
    }

    async fn follow(web: &Web, url: &str) -> Result<Page, No> {
        web.get(url, &[], 100, |k| k != "image/png").await
    }

    fn refused(got: &Result<Page, No>, why: &str) -> bool {
        matches!(got, Err(No::Address(e) | No::Net(e)) if e.contains(why))
    }

    /// 名字指到局域网的，不连，而且说得出为什么。连的时候才查名字，所以真的走一遍。
    #[tokio::test]
    async fn a_name_that_points_to_the_local_network_is_refused() {
        let (port, hits) = site().await;
        let names = [("router.evil.com", vec!["192.168.1.1"]), ("half.evil.com", vec!["1.1.1.1", "10.0.0.1"]), ("me.evil.com", vec!["127.0.0.1"])];
        let names: std::collections::HashMap<String, Vec<IpAddr>> = names.into_iter().map(|(n, ips)| (n.to_string(), ips.into_iter().map(v4).collect())).collect();
        let web = Web::with(Outside { reach: Reach::Public, names: names.clone() }).unwrap();
        for n in ["router", "half", "me"] {
            let got = follow(&web, &format!("http://{n}.evil.com/")).await;
            assert!(refused(&got, "not on the public internet"), "{n}: {got:?}");
        }
        // 登录页的取法：指到设备自己的照旧不连。
        let login = Web::with(Outside { reach: Reach::NotSelf, names: names.clone() }).unwrap();
        assert!(refused(&follow(&login, &format!("http://me.evil.com:{port}/0")).await, "the device itself"));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0, "一个都没连上");
        // 名字真的走了上面那张表：许本机的时候取得到。
        let test = Web::with(Outside { reach: Reach::PublicAndTest, names }).unwrap();
        assert_eq!(follow(&test, &format!("http://me.evil.com:{port}/0")).await.unwrap().body, b"page");
    }

    /// 重定向跟五次，只交出最后的回答；每次重新查，指到局域网、指到别的协议的就停。
    #[tokio::test]
    async fn every_redirect_is_checked_again() {
        let (port, hits) = site().await;
        let names = [("lan.evil.com".to_string(), vec![v4("192.168.1.1")])].into();
        let web = Web::with(Outside { reach: Reach::PublicAndTest, names }).unwrap();
        let at = |p: &str| format!("http://127.0.0.1:{port}{p}");
        let got = follow(&web, &at("/5")).await.unwrap();
        assert_eq!((got.status, got.url, got.body, got.cut), (200, at("/0"), b"page".to_vec(), false));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 6);
        assert!(refused(&follow(&web, &at("/6")).await, "too many redirects"));
        for (to, why) in [("http://192.168.1.1/", "not on the public internet"), ("http://lan.evil.com/", "not on the public internet"), ("//169.254.169.254/meta", "not on the public internet"), ("file:///etc/passwd", "scheme")] {
            let got = follow(&web, &at(&format!("/to?{to}"))).await;
            assert!(refused(&got, why), "{to}: {got:?}");
        }
        // 比上限大的只取前面；不要的那种不取。
        let got = web.get(&at("/0"), &[], 3, |_| true).await.unwrap();
        assert_eq!((got.body, got.cut), (b"pag".to_vec(), true));
        assert!(matches!(web.get(&at("/0"), &[], 3, |_| false).await, Err(No::Kind(_))));
    }
}
