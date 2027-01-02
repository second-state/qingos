//! 登录页 Wi‑Fi 的检测：联上网以后，用明文 HTTP 取两个回答固定的地址。
//!
//! 回答对就是通了外网。被重定向，或者回了一页别的，就是网关拦下了请求：这个网要先在网页上登录。
//! 有的网关放行其中一个（12-16）：所以两个都取，有一个被拦就算要登录。
//! 连不上、超时，说不清是哪种（外网断了，或者网关只丢包），不算登录页 Wi‑Fi。

use std::time::Duration;

/// 检测取的地址：安卓用的，苹果用的。不留 google.cn（2026-12-13 dragon 定，ADR 0080 第 7 条）。
pub const URLS: &[&str] = &["http://connectivitycheck.gstatic.com/generate_204", "http://captive.apple.com/hotspot-detect.html"];

/// 苹果的那个回 200，页里有这一段。别的都回空的 204。
const APPLE_OK: &str = "<BODY>Success</BODY>";

/// 检测的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// 回答对：外网通。
    Open,
    /// 网关拦下了取 `via` 的请求：浏览器去登录时也取它。`login` 是网关让去的登录页，没给就是 None。
    Login { via: String, login: Option<String> },
    /// 一个地址都没取到：说不清。
    Unknown(String),
}

/// 检测一次。几个地址同时取，最多等五秒。
pub async fn check() -> Check {
    check_at(URLS).await
}

/// 同上，试的是 `urls`（QEMU 里指到宿主机上的假网关）。
pub async fn check_at(urls: &[&str]) -> Check {
    // 不跟着重定向走：重定向本身就是答案。不走开发用的代理：要看的是设备自己的网。
    let client = match reqwest::Client::builder()
        .dns_resolver(std::sync::Arc::new(crate::Resolver))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(5))
        .build()
    {
        Ok(c) => c,
        Err(e) => return Check::Unknown(format!("{e:#}")),
    };
    let mut tasks = tokio::task::JoinSet::new();
    for (i, url) in urls.iter().enumerate() {
        let (client, url) = (client.clone(), url.to_string());
        tasks.spawn(async move { (i, ask(&client, url).await) });
    }
    let mut got = tasks.join_all().await;
    got.sort_by_key(|g| g.0);
    merge(got.into_iter().map(|g| g.1).collect())
}

/// 这个网里 HTTPS 能不能用：名字、时间、证书、请求都对才算。取的还是 [`URLS`] 那两家，有一个通就行。
/// 新装的系统在连不上更新服务器的网里，靠它证明自己能上网（ADR 0093）。网关换掉的页证书不对，不会算通。
pub async fn https_works() -> bool {
    let mut tasks = tokio::task::JoinSet::new();
    for url in URLS {
        tasks.spawn(async move {
            let r = crate::http_client().ok()?.get(url.replacen("http://", "https://", 1)).send().await.ok()?;
            let status = r.status().as_u16();
            let body = r.bytes().await.ok()?;
            Some(judge(url.to_string(), status, None, &body) == Check::Open)
        });
    }
    tasks.join_all().await.contains(&Some(true))
}

/// 取一个地址。
async fn ask(client: &reqwest::Client, url: String) -> Check {
    match client.get(&url).send().await {
        Ok(r) => {
            crate::sntp::set_from_web(r.headers());
            let status = r.status().as_u16();
            let location = r.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).map(str::to_string);
            match r.bytes().await {
                // 苹果的那页要看内容：断在半路就说不清。别的看状态就够，有的网关长度写错、直接断开。
                Err(e) if url == URLS[1] && status == 200 => Check::Unknown(format!("{url}: {e}")),
                body => judge(url, status, location, &body.unwrap_or_default()),
            }
        }
        Err(e) => Check::Unknown(format!("{url}: {e}")),
    }
}

/// 有一个被拦就要登录。没有被拦的、有一个通就算通：另一个可能只是在这个网里到不了。
fn merge(got: Vec<Check>) -> Check {
    if let Some(login) = got.iter().find(|c| matches!(c, Check::Login { .. })) {
        return login.clone();
    }
    if got.contains(&Check::Open) {
        return Check::Open;
    }
    got.into_iter().next().unwrap_or_else(|| Check::Unknown("no address to try".into()))
}

/// 有的网关回 200 加一页登录的 HTML，有的回 204 却带着内容：只认空的 204，和苹果的那一页。
fn judge(via: String, status: u16, location: Option<String>, body: &[u8]) -> Check {
    match status {
        204 if body.is_empty() => Check::Open,
        200 if via == URLS[1] && String::from_utf8_lossy(body).contains(APPLE_OK) => Check::Open,
        300..=399 => Check::Login { via, login: location.filter(|l| !l.is_empty()) },
        _ => Check::Login { via, login: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 本机起一个只回一次的 HTTP 服务，回 `reply`。
    async fn serve(reply: &'static str) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            s.write_all(reply.as_bytes()).await.unwrap();
        });
        format!("http://{addr}/generate_204")
    }

    #[tokio::test]
    async fn empty_204_is_open() {
        let url = serve("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await;
        assert_eq!(check_at(&[&url]).await, Check::Open);
    }

    #[tokio::test]
    async fn redirect_is_login_with_its_page() {
        let url = serve("HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1/login?x=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        assert_eq!(check_at(&[&url]).await, Check::Login { via: url, login: Some("http://10.0.0.1/login?x=1".into()) });
    }

    #[tokio::test]
    async fn html_page_is_login() {
        let url = serve("HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n<html></html>").await;
        assert_eq!(check_at(&[&url]).await, Check::Login { via: url, login: None });
    }

    /// 网关放行了安卓用的地址，只拦苹果用的（反过来也一样）：要登录，浏览器去被拦的那个。
    #[tokio::test]
    async fn one_blocked_address_is_login() {
        let open = || serve("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        let blocked = || serve("HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        for first in [true, false] {
            let (a, b) = (open().await, blocked().await);
            let urls: [&str; 2] = if first { [&a, &b] } else { [&b, &a] };
            assert_eq!(check_at(&urls).await, Check::Login { via: b.clone(), login: Some("http://10.0.0.1/".into()) });
        }
    }

    #[test]
    fn the_apple_page_is_open_and_any_other_page_there_is_login() {
        let ok = b"<HTML><HEAD><TITLE>Success</TITLE></HEAD><BODY>Success</BODY></HTML>";
        assert_eq!(judge(URLS[1].into(), 200, None, ok), Check::Open);
        assert_eq!(judge(URLS[1].into(), 200, None, b"<html>Login</html>"), Check::Login { via: URLS[1].into(), login: None });
        assert_eq!(judge(URLS[0].into(), 200, None, ok), Check::Login { via: URLS[0].into(), login: None }, "别的地址只认 204");
    }

    #[tokio::test]
    async fn nobody_answers_is_unknown_and_one_answer_is_enough() {
        // 先占一个端口再放掉：连过去被拒。
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/generate_204", l.local_addr().unwrap())
        };
        assert!(matches!(check_at(&[&dead]).await, Check::Unknown(_)));
        let url = serve("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await;
        assert_eq!(check_at(&[&dead, &url]).await, Check::Open, "一个到不了，另一个通");
    }

    #[test]
    fn only_gstatic_and_apple_are_asked() {
        assert_eq!(URLS, ["http://connectivitycheck.gstatic.com/generate_204", "http://captive.apple.com/hotspot-detect.html"]);
    }

    #[test]
    fn non_empty_204_is_login() {
        let login = Check::Login { via: "u".into(), login: None };
        assert_eq!(judge("u".into(), 204, None, b"x"), login);
        assert_eq!(judge("u".into(), 301, Some(String::new()), b""), login);
    }
}
