//! WebSocket 的客户端：通话（ADR 0019）和边听边认、边收边放的合成（ADR 0024）都用。
//! TLS 用和 reqwest 同一套 rustls + ring，不带 C 库（ADR 0015）。域名走这里的 DNS。

use anyhow::{anyhow, bail, Context, Result};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::WebSocketStream;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub type Ws = WebSocketStream<Box<dyn Io>>;

/// 连 `ws://` 或 `wss://`，key 放 `Authorization` 头。`within` 里连不上算失败。
pub async fn connect(url: &str, token: &str, within: Duration) -> Result<Ws> {
    let mut req = url.into_client_request().context("地址不对")?;
    req.headers_mut().insert("authorization", format!("Bearer {token}").parse().context("key 里有不能放进头的字")?);
    let uri = req.uri().clone();
    let host = uri.host().ok_or_else(|| anyhow!("地址里没有主机"))?.to_string();
    let tls = match uri.scheme_str() {
        Some("wss") => true,
        Some("ws") => false,
        _ => bail!("只认 ws:// 和 wss://"),
    };
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });
    let ip = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip,
        Err(_) => *crate::resolve(&host).await?.first().ok_or_else(|| anyhow!("{host} 解析不出地址"))?,
    };
    let fut = async {
        let tcp = tokio::net::TcpStream::connect((ip, port)).await?;
        tcp.set_nodelay(true)?;
        let io: Box<dyn Io> = if tls {
            let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.clone())?;
            Box::new(tokio_rustls::TlsConnector::from(tls_config()?).connect(name, tcp).await?)
        } else {
            Box::new(tcp)
        };
        let (ws, _) = tokio_tungstenite::client_async(req, io).await?;
        anyhow::Ok(ws)
    };
    tokio::time::timeout(within, fut).await.map_err(|_| anyhow!("{within:?} 没连上"))?
}

/// TLS：ring，根证书用 webpki-roots。和 reqwest 那边一样，不读系统的证书。
fn tls_config() -> Result<Arc<tokio_rustls::rustls::ClientConfig>> {
    static CFG: OnceLock<Arc<tokio_rustls::rustls::ClientConfig>> = OnceLock::new();
    if let Some(c) = CFG.get() {
        return Ok(c.clone());
    }
    use tokio_rustls::rustls;
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CFG.get_or_init(|| Arc::new(cfg)).clone())
}
