//! 替浏览器进程取网页（ADR 0079）。浏览器进程自己没有网络：它说要取什么，运行时在这里取，再把回来的东西交给它。
//!
//! 页自己跟重定向、自己带 cookie，所以这里不跟重定向，也不存 cookie。
//! 网页说去哪就去哪，只拦一种：设备自己（回环地址）。那里有控制台，网页不该碰到。

use std::net::IpAddr;
use std::time::Duration;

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

#[derive(Clone)]
pub struct Web {
    client: reqwest::Client,
    local: bool,
}

/// 解析名字，去掉回环地址：网页不能靠一个指到 127.0.0.1 的名字碰到设备自己。
#[derive(Clone, Copy)]
struct Outside(bool);

impl reqwest::dns::Resolve for Outside {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let local = self.0;
        Box::pin(async move {
            let ips = crate::resolve(name.as_str()).await.map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            let ips: Vec<IpAddr> = ips.into_iter().filter(|ip| local || !inside(ip)).collect();
            if ips.is_empty() {
                return Err("this name points to the device itself, refused".into());
            }
            let addrs: reqwest::dns::Addrs = Box::new(ips.into_iter().map(|ip| std::net::SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}

fn inside(ip: &IpAddr) -> bool {
    ip.is_loopback() || ip.is_unspecified()
}

/// 这个地址能不能取：只取 http 和 https，不取设备自己。
fn allowed(url: &str, local: bool) -> Result<reqwest::Url, String> {
    let u = reqwest::Url::parse(url).map_err(|e| format!("bad address: {e}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(format!("refused an address with scheme {}", u.scheme()));
    }
    let host = u.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_string();
    let own = host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") || host.parse::<IpAddr>().is_ok_and(|ip| inside(&ip));
    if host.is_empty() || (own && !local) {
        return Err("refused an address of the device itself".into());
    }
    Ok(u)
}

impl Web {
    /// `local` 是真的才取回环地址：只给测试用（假的网关在本机上）。
    pub fn new(local: bool) -> anyhow::Result<Web> {
        // 不走开发用的代理：登录页在设备自己的网上。
        let client = reqwest::Client::builder()
            .dns_resolver(std::sync::Arc::new(Outside(local)))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Web { client, local })
    }

    /// 取一个。出来的东西一样一样交给 `on`。
    pub async fn fetch(&self, f: Fetch, mut on: impl FnMut(Got)) {
        if let Err(e) = self.run(f, &mut on).await {
            on(Got::Error(e));
        }
    }

    async fn run(&self, f: Fetch, on: &mut impl FnMut(Got)) -> Result<(), String> {
        let url = allowed(&f.url, self.local)?;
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
        let mut r = req.send().await.map_err(|e| format!("{e}"))?;
        // 检测时网关没给时间的，登录页的回答里多半有。
        crate::sntp::set_from_web(r.headers());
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn only_http_and_never_the_device_itself() {
        assert!(allowed("http://10.0.0.1/login?mac=1", false).is_ok());
        assert!(allowed("https://portal.example.com/", false).is_ok());
        for bad in ["file:///etc/passwd", "ftp://a/b", "http://127.0.0.1/", "http://localhost:8080/api", "http://[::1]/", "http://0.0.0.0/", "http://a.localhost/", "不是地址"] {
            assert!(allowed(bad, false).is_err(), "{bad}");
        }
        assert!(allowed("http://127.0.0.1:1/", true).is_ok());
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
}
