//! 附近的掌机互相装集市的游戏（ADR 0043）。
//!
//! 给的这头：集市的「附近」一栏开着时，[`serve`] 在 [`PORT`] 上回四样东西，只回私有地址来的请求。
//! 拿的这头：[`look`] 问一台附近的掌机有什么，对方的列表新就收下，再对着自己的列表挑能装的。
//! 装走 `Market::install_from`：包从对方拿，sha256 对着自己的列表验。
//!
//! 人自己做的游戏也能给（ADR 0087）：多回两样，`/nearby/own` 和 `/nearby/own/<name>`。
//! 它们没有签名。拿的这头用 [`look_own`] 问，装走 `Market::install_own`，装之前屏上说清楚。

use crate::http::{read_request, Response};
use crate::market::Market;
use anyhow::{bail, Context, Result};
use qcore::apps::AppDirs;
use qcore::market::{Disk, Offer, Own};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

/// 分享服务的端口。和控制台分开，不要口令。
pub const PORT: u16 = 7350;
/// 系统替分享服务回的 mDNS 服务类型。
pub const KIND: &str = "_qing-nearby._tcp";

/// 局域网、链路本地、本机来的地址。别的不回。
pub fn near(ip: IpAddr) -> bool {
    let v4 = match ip {
        IpAddr::V4(v) => v,
        IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(v) => v,
            None => return false,
        },
    };
    v4.is_private() || v4.is_link_local() || v4.is_loopback()
}

/// 开分享服务，一直跑。停就 abort 它的任务：端口跟着关。
pub async fn serve(disk: Disk, dirs: AppDirs) -> Result<()> {
    let l = TcpListener::bind(("0.0.0.0", PORT)).await.with_context(|| format!("cannot open port {PORT}"))?;
    eprintln!("[nearby] nearby handhelds can install from port {PORT}");
    loop {
        let (mut sock, from) = l.accept().await?;
        if !near(from.ip()) {
            continue;
        }
        let (disk, dirs) = (disk.clone(), dirs.clone());
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(60), answer(&disk, &dirs, &mut sock, from)).await;
        });
    }
}

/// 一个请求要的是什么。
#[derive(Debug, PartialEq, Eq)]
enum Ask {
    List,
    Sig,
    Apps,
    Pkg(String),
    /// 人自己做的那些（ADR 0087）。
    Own,
    OwnPkg(String),
}

fn ask_of(method: &str, path: &str) -> Option<Ask> {
    if method != "GET" {
        return None;
    }
    match path.split('?').next().unwrap_or("") {
        "/nearby/list.json" => Some(Ask::List),
        "/nearby/list.json.sig" => Some(Ask::Sig),
        "/nearby/apps" => Some(Ask::Apps),
        "/nearby/own" => Some(Ask::Own),
        p => {
            // 路径里不带扩展名：包的格式归系统，扩展名是产品起的（ADR 0048）。
            if let Some(name) = p.strip_prefix("/nearby/own/") {
                return Own::name_ok(name).then(|| Ask::OwnPkg(name.to_string()));
            }
            let name = p.strip_prefix("/nearby/pkg/")?;
            Own::name_ok(name).then(|| Ask::Pkg(name.to_string()))
        }
    }
}

async fn answer(disk: &Disk, dirs: &AppDirs, sock: &mut TcpStream, from: SocketAddr) -> Result<()> {
    let Some(req) = read_request(sock, |_| false).await? else { return Ok(()) };
    let missing = || Response::text("没有").status(404);
    let resp = match ask_of(&req.method, &req.path) {
        Some(Ask::List) => std::fs::read(disk.dir.join("list.json")).map(|b| Response::bytes(b, "application/json")).unwrap_or_else(|_| missing()),
        Some(Ask::Sig) => std::fs::read(disk.dir.join("list.json.sig")).map(|b| Response::bytes(b, "text/plain")).unwrap_or_else(|_| missing()),
        Some(Ask::Apps) => Response::json(serde_json::json!(disk.shareable())),
        Some(Ask::Pkg(name)) if disk.shareable().iter().any(|o| o.name == name) => match std::fs::read(disk.pkg(&name)) {
            Ok(b) => {
                eprintln!("[nearby] sent {name} to {}", from.ip());
                Response::bytes(b, "application/gzip")
            }
            Err(_) => missing(),
        },
        Some(Ask::Own) => Response::json(serde_json::json!(qcore::apps::own_made(dirs).iter().map(Own::of).collect::<Vec<_>>())),
        Some(Ask::OwnPkg(name)) => match qcore::apps::own_made(dirs).iter().find(|a| a.name == name).map(|a| qcore::apps::pack_installed(std::path::Path::new(&a.dir))) {
            Some(Ok(b)) => {
                eprintln!("[nearby] sent {name} (made here, not signed) to {}", from.ip());
                Response::bytes(b, "application/gzip")
            }
            Some(Err(e)) => {
                eprintln!("[nearby] cannot pack {name}: {e:#}");
                missing()
            }
            None => missing(),
        },
        _ => missing(),
    };
    resp.write(sock).await
}

/// 从附近的一台掌机拿一个路径（`/nearby/` 后面的部分）的字节。
pub async fn fetch(at: SocketAddr, path: &str, max: u64) -> Result<Vec<u8>> {
    if !near(at.ip()) {
        bail!("{at} is not on the local network");
    }
    let resp = qnet::http_client()?.get(format!("http://{at}/nearby/{path}")).send().await.with_context(|| format!("从 {at} 取 {path}"))?.error_for_status().with_context(|| path.to_string())?;
    if resp.content_length().is_some_and(|n| n > max) {
        bail!("{path} is too large");
    }
    let bytes = resp.bytes().await.with_context(|| format!("get {path} from {at}"))?;
    if bytes.len() as u64 > max {
        bail!("{path} is too large");
    }
    Ok(bytes.to_vec())
}

/// 问附近的一台掌机有什么能装的（ADR 0043 第 6 条）。
/// 对方的列表签名对、比自己的新，先收下；再对着自己的列表挑，被挡的不要。
pub async fn look(m: &Market, at: SocketAddr) -> Result<Vec<Offer>> {
    let bytes = fetch(at, "list.json", 8 << 20).await?;
    let sig = String::from_utf8(fetch(at, "list.json.sig", 4096).await?).context("the signature is not text")?;
    let seq = qcore::market::List::parse(&bytes)?.seq;
    if seq > m.disk.seq() {
        m.take(&bytes, &sig).with_context(|| format!("the market list of {at}"))?;
        eprintln!("[nearby] accepted the market list of {at}, seq {seq}");
    }
    let offers: Vec<Offer> = serde_json::from_slice(&fetch(at, "apps", 1 << 20).await?).context("the other side did not send known JSON")?;
    let list = m.disk.list();
    Ok(m.disk.wanted(&offers).into_iter().filter(|o| list.as_ref().and_then(|l| l.app(&o.name)).is_some_and(|e| m.blocked(e).is_none())).collect())
}

/// 问附近的一台掌机上有哪些人自己做的游戏（ADR 0087 第 3 条）。老的系统没有这个路径：算没有。
/// 名字不对的、重名的不要；最多 [`MAX_OWN`] 个。
pub async fn look_own(at: SocketAddr) -> Vec<Own> {
    let Ok(bytes) = fetch(at, "own", 1 << 20).await else { return Vec::new() };
    let mut all: Vec<Own> = serde_json::from_slice(&bytes).unwrap_or_default();
    all.retain(|o| Own::name_ok(&o.name));
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all.dedup_by(|a, b| a.name == b.name);
    all.truncate(MAX_OWN);
    all
}

/// 一台掌机最多列多少个自己做的游戏。
const MAX_OWN: usize = 32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_these_things_are_served() {
        assert_eq!(ask_of("GET", "/nearby/list.json"), Some(Ask::List));
        assert_eq!(ask_of("GET", "/nearby/list.json.sig"), Some(Ask::Sig));
        assert_eq!(ask_of("GET", "/nearby/apps?x=1"), Some(Ask::Apps));
        assert_eq!(ask_of("GET", "/nearby/pkg/sky-fire_2"), Some(Ask::Pkg("sky-fire_2".into())));
        assert_eq!(ask_of("POST", "/nearby/apps"), None);
        assert_eq!(ask_of("GET", "/nearby/pkg/../seq"), None);
        assert_eq!(ask_of("GET", "/nearby/pkg/a/b"), None);
        assert_eq!(ask_of("GET", "/nearby/pkg/"), None);
        assert_eq!(ask_of("GET", "/nearby/pkg/sky.vp"), None, "带点的不认");
        assert_eq!(ask_of("GET", "/nearby/from.json"), None);
        assert_eq!(ask_of("GET", "/nearby/own"), Some(Ask::Own));
        assert_eq!(ask_of("GET", "/nearby/own/my-cat"), Some(Ask::OwnPkg("my-cat".into())));
        assert_eq!(ask_of("GET", "/nearby/own/../x"), None);
        assert_eq!(ask_of("GET", "/nearby/own/"), None);
        assert_eq!(ask_of("GET", "/api/state"), None);
    }

    #[test]
    fn only_nearby_addresses() {
        for ok in ["192.168.1.4", "10.0.2.2", "172.16.0.9", "169.254.3.3", "127.0.0.1", "::ffff:192.168.1.4"] {
            assert!(near(ok.parse().unwrap()), "{ok}");
        }
        for no in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::1"] {
            assert!(!near(no.parse().unwrap()), "{no}");
        }
    }
}
