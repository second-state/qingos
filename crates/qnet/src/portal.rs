//! 登录页 Wi‑Fi 的检测：联上网以后，用明文 HTTP 取一个固定回 204 的地址。
//!
//! 回 204 就是通了外网。被重定向，或者回了一页别的，就是网关拦下了请求：这个网要先在网页上登录。
//! 连不上、超时，说不清是哪种（外网断了，或者网关只丢包），不算登录页 Wi‑Fi。

use std::time::Duration;

/// 按顺序试的地址。都只回一个空的 204。
/// 先试 gstatic：多数系统用它，google.cn 只在中国大陆还有用。第一个连不上（中国大陆）再试 google.cn（2026-12-13 dragon 定）。
pub const URLS: &[&str] = &["http://connectivitycheck.gstatic.com/generate_204", "http://www.google.cn/generate_204"];

/// 检测的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// 回了 204：外网通。
    Open,
    /// 网关拦下了请求。`login` 是它让去的登录页，没给就是 None。
    Login { login: Option<String> },
    /// 一个地址都没取到：说不清。
    Unknown(String),
}

/// 检测一次。一个地址最多等五秒。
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
    let mut last = String::from("没有地址可试");
    for url in urls {
        match client.get(*url).send().await {
            Ok(r) => {
                let status = r.status().as_u16();
                let location = r.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).map(str::to_string);
                // 有的网关回 200 加一页登录的 HTML，有的回 204 却带着内容：只认空的 204。
                let body = r.bytes().await.map(|b| b.len()).unwrap_or(0);
                return judge(status, location, body);
            }
            Err(e) => last = format!("{url}：{e}"),
        }
    }
    Check::Unknown(last)
}

fn judge(status: u16, location: Option<String>, body: usize) -> Check {
    match status {
        204 if body == 0 => Check::Open,
        300..=399 => Check::Login { login: location.filter(|l| !l.is_empty()) },
        _ => Check::Login { login: None },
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
        assert_eq!(check_at(&[&url]).await, Check::Login { login: Some("http://10.0.0.1/login?x=1".into()) });
    }

    #[tokio::test]
    async fn html_page_is_login() {
        let url = serve("HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n<html></html>").await;
        assert_eq!(check_at(&[&url]).await, Check::Login { login: None });
    }

    #[tokio::test]
    async fn nobody_answers_is_unknown_and_next_url_is_tried() {
        // 先占一个端口再放掉：连过去被拒。
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/generate_204", l.local_addr().unwrap())
        };
        assert!(matches!(check_at(&[&dead]).await, Check::Unknown(_)));
        let url = serve("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await;
        assert_eq!(check_at(&[&dead, &url]).await, Check::Open, "第一个连不上，试第二个");
    }

    #[test]
    fn gstatic_is_tried_before_google_cn() {
        assert!(URLS[0].starts_with("http://connectivitycheck.gstatic.com/"), "{URLS:?}");
        assert!(URLS[1].starts_with("http://www.google.cn/"), "google.cn 留着兜底：{URLS:?}");
    }

    #[test]
    fn non_empty_204_is_login() {
        assert_eq!(judge(204, None, 10), Check::Login { login: None });
        assert_eq!(judge(301, Some(String::new()), 0), Check::Login { login: None });
    }
}
