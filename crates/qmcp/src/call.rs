//! 通话（docs/adr/0019）：替 app 连 WebSocket。
//!
//! - 文字消息是 app 的信令：原样交给 app（`{kind: "call", id, state: "text", text}`），app 用 `call_send` 发文字。
//!   运行时不认信令里的词（boundary-lint）。
//! - 二进制消息是声音的帧：在 WebSocket 和音频进程之间转，不看内容。音频进程那头是一条 unix 数据报 socket（[`audio_socket`]）。
//! - 一个时刻只有一通（全系统）。挂断是正常关连接（1000），服务端把它当成挂了。
//! - 来电：`call_listen` 替 app 挂一条只传文字的连接，断了自己重连。二进制扔掉，开不了声音。
//!   app 能往这条发文字（编号 0）：响铃时人点「不接」要告诉服务端，不必为这个开麦。
//!
//! 给 app 的事件：`open`（连上了）、`text`（来了一条文字）、`end`（结束了，`why` 是为什么）。编号 0 是来电那条连接。

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use qcore::{Bus, Event};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::UnixDatagram;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// 一通最长多久，到了挂断。
const LONGEST: Duration = Duration::from_secs(3600);
/// 多久发一次保活（WebSocket 的 ping）。
const PING: Duration = Duration::from_secs(20);
/// 连不上算失败的时间。
const CONNECT: Duration = Duration::from_secs(10);

/// 通话的编号：全系统不重。
static NEXT: AtomicU64 = AtomicU64::new(0);
/// 正在打的那一通的编号，0 是没在打。
static CALLING: AtomicU64 = AtomicU64::new(0);
/// 音频进程那头的 socket：网上来的帧往这里发。
static AUDIO: OnceLock<Arc<UnixDatagram>> = OnceLock::new();
/// 音频进程发来的帧交给谁：正在打的那一通的连接。没在打是 None。
static TO_NET: Mutex<Option<mpsc::Sender<Vec<u8>>>> = Mutex::new(None);
/// 每个 app 的来电连接：换地址或口令时停掉旧的。
static LISTENS: LazyLock<Mutex<HashMap<String, Listen>>> = LazyLock::new(Default::default);

struct Listen {
    url: String,
    token: String,
    task: tokio::task::AbortHandle,
    /// app 往这条发的文字。
    out: mpsc::UnboundedSender<String>,
    /// 交给哪个 app 实例：卸掉时认得出是不是它的。
    deliver: Deliver,
}

/// 交给 app 的事件。按顺序送（运行时那头排着队）。
pub type Deliver = mpsc::UnboundedSender<Value>;

/// 在打的这一通：app 要发的文字、要挂。
pub enum Out {
    Text(String),
    Stop,
}

/// 占一个编号。已经有一通在打（或者在录一段话，`busy` 说的）就不行，回 None。
pub fn claim(busy: bool) -> Option<u64> {
    if busy {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
    CALLING.compare_exchange(0, id, Ordering::Relaxed, Ordering::Relaxed).ok().map(|_| id)
}

/// 有一通在打。
pub fn busy() -> bool {
    CALLING.load(Ordering::Relaxed) != 0
}

/// 给音频进程的一对 socket：自己这头留下（读它发的帧、往它发帧），回另一头给它（起进程时放到它的 fd 3）。
pub fn audio_socket() -> Result<std::os::unix::net::UnixDatagram> {
    let (mine, theirs) = std::os::unix::net::UnixDatagram::pair().context("建不了通话的 socket")?;
    mine.set_nonblocking(true)?;
    let mine = Arc::new(UnixDatagram::from_std(mine)?);
    if AUDIO.set(mine.clone()).is_err() {
        bail!("通话的 socket 已经有了");
    }
    tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        loop {
            let Ok(n) = mine.recv(&mut buf).await else { return };
            let tx = TO_NET.lock().unwrap().clone();
            if let Some(tx) = tx {
                // 网络卡住了：扔掉这一帧，不等。
                let _ = tx.try_send(buf[..n].to_vec());
            }
        }
    });
    Ok(theirs)
}

/// 打一通：连上、转帧，直到谁挂了。`id` 由 [`claim`] 占好。结束时放开编号、告诉 app 和总线。
pub async fn run(bus: Bus, app: String, id: u64, url: String, token: String, who: String, mut rx: mpsc::UnboundedReceiver<Out>, deliver: Deliver) {
    bus.emit(Event::CallStart { app: app.clone(), id, who: who.clone() });
    // 通了几秒：从对方的第一帧声音算起，响铃的时间不算。运行时不认信令，看不出什么时候接通的。
    let mut heard: Option<Instant> = None;
    let why = match connect(&url, &token).await {
        Err(e) => format!("连不上：{e:#}"),
        Ok(ws) => {
            let _ = deliver.send(json!({ "kind": "call", "id": id, "state": "open" }));
            talk(ws, &bus, id, &mut rx, &deliver, &mut heard).await
        }
    };
    *TO_NET.lock().unwrap() = None;
    let _ = CALLING.compare_exchange(id, 0, Ordering::Relaxed, Ordering::Relaxed);
    eprintln!("[call] {app} 的第 {id} 通结束：{why}");
    bus.emit(Event::CallEnd { app, id, who, secs: heard.map_or(0.0, |t| t.elapsed().as_secs_f64()) });
    let _ = deliver.send(json!({ "kind": "call", "id": id, "state": "end", "why": why }));
}

async fn talk(ws: WebSocketStream<Box<dyn Io>>, bus: &Bus, id: u64, rx: &mut mpsc::UnboundedReceiver<Out>, deliver: &Deliver, heard: &mut Option<Instant>) -> String {
    let (mut sink, mut stream) = ws.split();
    let (ftx, mut frx) = mpsc::channel::<Vec<u8>>(16);
    *TO_NET.lock().unwrap() = Some(ftx);
    let mut events = bus.subscribe();
    let longest = tokio::time::sleep(LONGEST);
    tokio::pin!(longest);
    let mut ping = tokio::time::interval(PING);
    let bye = |why: &'static str| (Message::Close(Some(CloseFrame { code: CloseCode::Normal, reason: why.into() })), why);
    let (last, why) = loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Text(t))) => {
                    let _ = deliver.send(json!({ "kind": "call", "id": id, "state": "text", "text": t.as_str() }));
                }
                Some(Ok(Message::Binary(b))) => {
                    heard.get_or_insert_with(Instant::now);
                    if let Some(a) = AUDIO.get() {
                        let _ = a.try_send(&b);
                    }
                }
                Some(Ok(Message::Close(_))) | None => return "对方关了连接".into(),
                Some(Err(e)) => return format!("断了：{e}"),
                Some(Ok(_)) => {}
            },
            Some(f) = frx.recv() => {
                if let Err(e) = sink.send(Message::Binary(f.into())).await {
                    return format!("发不出去：{e}");
                }
            }
            o = rx.recv() => match o {
                Some(Out::Text(t)) => {
                    if let Err(e) = sink.send(Message::Text(t.into())).await {
                        return format!("发不出去：{e}");
                    }
                }
                Some(Out::Stop) | None => break bye("挂了"),
            },
            ev = events.recv() => match ev {
                Ok(Event::CallStop { id: i }) if i == id => break bye("挂了"),
                Ok(Event::Quit) => break bye("关机"),
                _ => {}
            },
            _ = &mut longest => break bye("打了一个小时"),
            _ = ping.tick() => {
                let _ = sink.send(Message::Ping(Vec::new().into())).await;
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), sink.send(last)).await;
    why.into()
}

/// 替 app 挂一条来电的连接：只收文字，交给 app（编号 0）。断了隔一会儿重连，越隔越久，最长一分钟。
/// 同一个 app 再调：地址和口令一样就不动，不一样就换。
pub fn listen(app: &str, url: String, token: String, deliver: Deliver) {
    let mut all = LISTENS.lock().unwrap();
    if let Some(l) = all.get(app) {
        if l.url == url && l.token == token && !l.task.is_finished() {
            return;
        }
        l.task.abort();
    }
    let (u, t) = (url.clone(), token.clone());
    let name = app.to_string();
    let (out, mut rx) = mpsc::unbounded_channel();
    let deliver2 = deliver.clone();
    let task = tokio::spawn(async move {
        let mut wait = Duration::from_secs(2);
        loop {
            match connect(&u, &t).await {
                Ok(ws) => {
                    wait = Duration::from_secs(2);
                    let why = hear(ws, &mut rx, &deliver).await;
                    eprintln!("[call] {name} 的来电连接断了：{why}");
                }
                Err(e) => eprintln!("[call] {name} 的来电连接连不上：{e:#}"),
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(60));
        }
    });
    all.insert(app.to_string(), Listen { url, token, task: task.abort_handle(), out, deliver: deliver2 });
}

/// app 卸了（或者重装了）：它的来电连接断掉。只断交给这个实例的那条，重装后新实例挂的不动。
pub fn unlisten(app: &str, deliver: &Deliver) {
    let mut all = LISTENS.lock().unwrap();
    if all.get(app).is_some_and(|l| l.deliver.same_channel(deliver)) {
        all.remove(app).unwrap().task.abort();
    }
}

/// 往 app 的来电连接发一条文字。没连着就丢了。
pub fn listen_send(app: &str, text: String) {
    if let Some(l) = LISTENS.lock().unwrap().get(app) {
        let _ = l.out.send(text);
    }
}

async fn hear(ws: WebSocketStream<Box<dyn Io>>, rx: &mut mpsc::UnboundedReceiver<String>, deliver: &Deliver) -> String {
    let (mut sink, mut stream) = ws.split();
    let mut ping = tokio::time::interval(PING);
    loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Text(t))) => {
                    let _ = deliver.send(json!({ "kind": "call", "id": 0, "state": "text", "text": t.as_str() }));
                }
                Some(Ok(Message::Close(_))) | None => return "对方关了连接".into(),
                Some(Err(e)) => return format!("{e}"),
                Some(Ok(_)) => {}
            },
            Some(t) = rx.recv() => {
                if let Err(e) = sink.send(Message::Text(t.into())).await {
                    return format!("{e}");
                }
            }
            _ = ping.tick() => {
                if let Err(e) = sink.send(Message::Ping(Vec::new().into())).await {
                    return format!("{e}");
                }
            }
        }
    }
}

/// 连接底下的流：明文或 TLS。
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// 连 `ws://` 或 `wss://`，口令放 `Authorization` 头。域名走底座的 DNS（qnet）。
async fn connect(url: &str, token: &str) -> Result<WebSocketStream<Box<dyn Io>>> {
    let mut req = url.into_client_request().context("地址不对")?;
    req.headers_mut().insert("authorization", format!("Bearer {token}").parse().context("口令里有不能放进头的字")?);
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
        Err(_) => *qnet::resolve(&host).await?.first().ok_or_else(|| anyhow!("{host} 解析不出地址"))?,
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
    tokio::time::timeout(CONNECT, fut).await.map_err(|_| anyhow!("{CONNECT:?} 没连上"))?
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_call_at_a_time() {
        let a = claim(false).expect("第一通能占");
        assert!(busy());
        assert!(claim(false).is_none(), "在打就不能再打");
        CALLING.store(0, Ordering::Relaxed);
        assert!(claim(true).is_none(), "在录一段话也不行");
        let b = claim(false).unwrap();
        assert_ne!(a, b, "编号不重");
        CALLING.store(0, Ordering::Relaxed);
    }
}
