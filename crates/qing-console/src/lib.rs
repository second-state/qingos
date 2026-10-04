//! 局域网控制台：设备自己起的一个小网页。
//!
//! 手机或电脑连上同一个局域网，打开 `http://<设备地址>/`：看状态、对它说话、看账本、管权限、
//! 选模型填 key。没有框架，HTTP/1.1 自己解析，页面是编进程序里的一个 HTML 文件。
//!
//! 安全：只在局域网；第一次打开要输配对口令（开机随机四位数，印在串口上）；key 写进设备上的文件，
//! 不回显；网页上的三个键算不算实体键由 `[console] keys` 决定——板子上 MCU 接好之后关掉它。

mod http;
pub mod ota;
mod page;

use anyhow::{Context, Result};
use http::{Request, Response};
use qing_core::model::from_config;
use qing_core::{Bus, Button, Config, Event, ModelSlot, RingState, Store};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::broadcast::error::RecvError;

/// 一个进程的样子，给页面看。
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProcInfo {
    pub kind: &'static str,
    pub name: String,
    pub pid: u32,
    pub isolated: bool,
    pub network: bool,
}

/// 控制台要用到的东西。
pub struct Deps {
    pub cfg: Config,
    pub bus: Bus,
    pub store: Arc<Store>,
    pub model: Arc<ModelSlot>,
    pub procs: Vec<ProcInfo>,
    pub bridge: Option<String>,
}

impl Deps {
    /// 让设备说一句（升级的进度）。
    fn presence_say(&self, text: &str) {
        self.bus.emit(Event::Say(text.to_string()));
    }
}

pub struct Console {
    pub addr: String,
    pub code: String,
}

/// 最近发生的事，页面打开时先补上。
struct Live {
    ring: RingState,
    recent: VecDeque<Value>,
}

struct Inner {
    deps: Deps,
    code: String,
    started: Instant,
    live: Mutex<Live>,
}

impl Console {
    pub async fn start(deps: Deps) -> Result<Arc<Console>> {
        let listener = TcpListener::bind(&deps.cfg.console.listen)
            .await
            .with_context(|| format!("控制台监听不了 {}", deps.cfg.console.listen))?;
        let addr = listener.local_addr()?.to_string();
        let code = if deps.cfg.console.code.trim().is_empty() {
            random_code()
        } else {
            deps.cfg.console.code.trim().to_string()
        };
        let inner = Arc::new(Inner {
            deps,
            code: code.clone(),
            started: Instant::now(),
            live: Mutex::new(Live {
                ring: RingState::Idle,
                recent: VecDeque::new(),
            }),
        });

        // 跟着总线记最近的事。
        {
            let inner = inner.clone();
            let mut rx = inner.deps.bus.subscribe();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let mut live = inner.live.lock().unwrap();
                            if let Event::Ring(s) = &ev {
                                live.ring = *s;
                            }
                            if let Some(v) = event_json(&ev) {
                                if live.recent.len() >= 60 {
                                    live.recent.pop_front();
                                }
                                live.recent.push_back(v);
                            }
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            });
        }

        // 接客。
        {
            let inner = inner.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((sock, _)) = listener.accept().await else {
                        continue;
                    };
                    let inner = inner.clone();
                    tokio::spawn(async move {
                        let _ = serve(inner, sock).await;
                    });
                }
            });
        }

        Ok(Arc::new(Console { addr, code }))
    }
}

/// 把总线上的事变成页面认识的 JSON；页面不关心的返回 None。
fn event_json(ev: &Event) -> Option<Value> {
    let ts = chrono_now();
    Some(match ev {
        Event::Ring(s) => json!({"t":"ring","s":ring_name(*s),"ts":ts}),
        Event::Blink => json!({"t":"blink","ts":ts}),
        Event::Say(t) => json!({"t":"say","text":t,"ts":ts}),
        Event::Ask(t) => json!({"t":"ask","text":t,"ts":ts}),
        Event::Heard(t) => json!({"t":"heard","text":t,"ts":ts}),
        Event::Wake(k) => json!({"t":"wake","text":k,"ts":ts}),
        Event::Acted { id, summary } => json!({"t":"acted","id":id,"text":summary,"ts":ts}),
        Event::Button(b) => json!({"t":"button","which":button_name(*b),"ts":ts}),
        Event::Near(on) => json!({"t":"near","on":on,"ts":ts}),
        Event::Notice { source, text } => json!({"t":"notice","source":source,"text":text,"ts":ts}),
        Event::Mute(on) => json!({"t":"mute","on":on,"ts":ts}),
        Event::TimerFired(l) => json!({"t":"timer","text":l,"ts":ts}),
        _ => return None,
    })
}

fn ring_name(s: RingState) -> &'static str {
    match s {
        RingState::Idle => "idle",
        RingState::Listening => "listening",
        RingState::Thinking => "thinking",
        RingState::Working => "working",
        RingState::NeedsYou => "needsyou",
        RingState::Muted => "muted",
    }
}

fn button_name(b: Button) -> &'static str {
    match b {
        Button::A => "A",
        Button::B => "B",
        Button::C => "C",
    }
}

/// 内核的日志：klogctl(SYSLOG_ACTION_READ_ALL)。不是 root 就空。
fn dmesg() -> String {
    let mut buf = vec![0u8; 64 * 1024];
    // SAFETY: 标准调用，缓冲区是我们的。
    let n = unsafe { libc::klogctl(3, buf.as_mut_ptr() as *mut libc::c_char, buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf8_lossy(&buf[..n as usize]).to_string()
}

fn chrono_now() -> String {
    // 不拉 chrono 进来：秒级时间戳够页面排序用。
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    d.as_secs().to_string()
}

/// 四位配对口令。设备进程开机时配置里没写就拿这个生成一个，塞回配置，大脑也能念出来。
pub fn random_code() -> String {
    // 四位数，别是 0000。取自 /dev/urandom，没有就拿时间凑。
    // 只读两个字节：/dev/urandom 没有尽头，std::fs::read 会一直读到内存吃光。
    use std::io::Read;
    let mut b = [0u8; 2];
    let n = match std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)) {
        Ok(()) => u16::from_le_bytes(b) as u32,
        Err(_) => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1234),
    };
    format!("{:04}", 1000 + n % 9000)
}

// ---- 路由 ----

async fn serve(inner: Arc<Inner>, mut sock: tokio::net::TcpStream) -> Result<()> {
    let req = match http::read_request(&mut sock).await? {
        Some(r) => r,
        None => return Ok(()),
    };
    let path = req.path.split('?').next().unwrap_or("").to_string();

    // 页面本身不用口令，口令在页面里输。
    if req.method == "GET" && (path == "/" || path == "/index.html") {
        return Response::html(page::INDEX).write(&mut sock).await;
    }
    if req.method == "POST" && path == "/api/login" {
        let body: Value = req.json().unwrap_or(Value::Null);
        let code = body["code"].as_str().unwrap_or("").trim();
        return if code == inner.code {
            Response::json(json!({"ok":true}))
                .header(
                    "Set-Cookie",
                    &format!("qing={code}; Path=/; SameSite=Strict"),
                )
                .write(&mut sock)
                .await
        } else {
            Response::json(json!({"ok":false,"error":"口令不对"}))
                .status(401)
                .write(&mut sock)
                .await
        };
    }
    if !authorized(&inner, &req) {
        return Response::json(json!({"error":"要先配对"}))
            .status(401)
            .write(&mut sock)
            .await;
    }

    match (req.method.as_str(), path.as_str()) {
        ("GET", "/api/state") => Response::json(state(&inner)).write(&mut sock).await,
        ("GET", "/api/ledger") => {
            let n = req.query("n").and_then(|v| v.parse().ok()).unwrap_or(50);
            let entries = inner.deps.store.recent(n).unwrap_or_default();
            Response::json(json!(entries)).write(&mut sock).await
        }
        ("GET", "/api/grants") => {
            let g = inner.deps.store.grants().unwrap_or_default();
            Response::json(json!(g)).write(&mut sock).await
        }
        ("POST", "/api/grants/revoke") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = match body["id"].as_i64() {
                Some(id) => inner
                    .deps
                    .store
                    .revoke(id, &format!("console:{}", inner.deps.cfg.user.name))
                    .map(|_| json!({"ok":true}))
                    .unwrap_or_else(|e| json!({"ok":false,"error":e.to_string()})),
                None => json!({"ok":false,"error":"要 id"}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("GET", "/api/facts") => {
            let f = inner.deps.store.facts().unwrap_or_default();
            Response::json(json!(f)).write(&mut sock).await
        }
        ("GET", "/api/syslog") => {
            // 开机以来 init 和运行时说的话（/run/qing.log）加内核的（dmesg）。板子上没串口就看这个。
            let runtime = std::fs::read_to_string("/run/qing.log").unwrap_or_default();
            let tail = |s: &str, n: usize| -> String {
                let lines: Vec<&str> = s.lines().collect();
                let start = lines.len().saturating_sub(n);
                lines[start..].join("\n")
            };
            let kernel = dmesg();
            Response::json(json!({ "runtime": tail(&runtime, 300), "kernel": tail(&kernel, 300) }))
                .write(&mut sock)
                .await
        }
        ("GET", "/api/log") => {
            let v: Vec<Value> = inner.live.lock().unwrap().recent.iter().cloned().collect();
            Response::json(json!(v)).write(&mut sock).await
        }
        ("POST", "/api/say") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let text = body["text"].as_str().unwrap_or("").trim().to_string();
            if text.is_empty() {
                return Response::json(json!({"ok":false,"error":"说点什么"}))
                    .status(400)
                    .write(&mut sock)
                    .await;
            }
            inner.deps.bus.emit(Event::Heard(text));
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/key") => {
            if !inner.deps.cfg.console.keys {
                return Response::json(json!({"ok":false,"error":"这台设备只认实体键"}))
                    .status(403)
                    .write(&mut sock)
                    .await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            let b = match body["which"].as_str() {
                Some("A") => Button::A,
                Some("B") => Button::B,
                Some("C") => Button::C,
                _ => {
                    return Response::json(json!({"ok":false,"error":"A、B 或 C"}))
                        .status(400)
                        .write(&mut sock)
                        .await
                }
            };
            inner.deps.bus.emit(Event::Button(b));
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/event") => {
            // 外设接入：局域网里的小设备（门口的 ESP32 摄像头）报一件事，设备念出来。
            // 带口令，和人用的接口一样：POST /api/event {"source":"门口摄像头","text":"门口有人"}
            let body: Value = req.json().unwrap_or(Value::Null);
            let text = body["text"]
                .as_str()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            if text.is_empty() {
                return Response::json(json!({"ok":false,"error":"要 text"}))
                    .status(400)
                    .write(&mut sock)
                    .await;
            }
            let source = body["source"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("外设")
                .to_string();
            inner.deps.bus.emit(Event::Notice { source, text });
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/ota") => {
            // 升级：从网址拿新系统写进另一个槽。慢（下载几十 MB），做完再回。
            let body: Value = req.json().unwrap_or(Value::Null);
            let url = body["url"]
                .as_str()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            if url.is_empty() {
                return Response::json(json!({"ok":false,"error":"要 url"}))
                    .status(400)
                    .write(&mut sock)
                    .await;
            }
            inner.deps.presence_say("开始升级，别断电。");
            let r = match ota::upgrade(&url).await {
                Ok(m) => {
                    inner.deps.presence_say(&m);
                    json!({"ok":true,"message":m,"slot":ota::current_slot()})
                }
                Err(e) => {
                    let m = format!("升级没成：{e:#}");
                    inner.deps.presence_say(&m);
                    json!({"ok":false,"error":m})
                }
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/reboot") => {
            inner.deps.bus.emit(Event::Reboot);
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/channel") => {
            // 消息通道：Bark 的 key 或 ntfy 的话题。只进设备上的记忆，不进配置文件、不进代码。
            let body: Value = req.json().unwrap_or(Value::Null);
            let url = body["url"].as_str().map(str::trim).unwrap_or("");
            let to = body["to"].as_str().map(str::trim).unwrap_or("");
            let store = &inner.deps.store;
            let r = (|| -> Result<()> {
                if !url.is_empty() {
                    if !url.starts_with("https://") && !url.starts_with("http://") {
                        anyhow::bail!("地址要以 https:// 开头");
                    }
                    store.set_setting("message.url", url)?;
                }
                if !to.is_empty() {
                    store.set_setting("message.to", to)?;
                }
                Ok(())
            })();
            let running = inner.deps.procs.iter().any(|p| p.name == "message");
            if r.is_ok() && !running {
                // 开发机：能力就在这个进程里，环境变量改了马上生效。
                if !url.is_empty() {
                    std::env::set_var("QING_MESSAGE_URL", url);
                }
                if !to.is_empty() {
                    std::env::set_var("QING_MESSAGE_TO", to);
                }
            }
            Response::json(match r {
                Ok(()) => json!({"ok":true, "restart": running}),
                Err(e) => json!({"ok":false,"error":e.to_string()}),
            })
            .write(&mut sock)
            .await
        }
        ("POST", "/api/model") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = match apply_model(&inner, &body) {
                Ok(name) => json!({"ok":true,"model":name}),
                Err(e) => json!({"ok":false,"error":e.to_string()}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("GET", "/api/events") => events(inner, sock).await,
        _ => {
            Response::json(json!({"error":"没有这个"}))
                .status(404)
                .write(&mut sock)
                .await
        }
    }
}

fn authorized(inner: &Inner, req: &Request) -> bool {
    if let Some(h) = req.header("x-qing-code") {
        return h.trim() == inner.code;
    }
    if let Some(c) = req.header("cookie") {
        return c
            .split(';')
            .any(|kv| kv.trim().strip_prefix("qing=") == Some(inner.code.as_str()));
    }
    false
}

fn state(inner: &Inner) -> Value {
    let cfg = &inner.deps.cfg;
    let live = inner.live.lock().unwrap();
    let net = qing_net::current().map(|i| i.to_string());
    let has_key = cfg.model.api_key().is_ok();
    json!({
        "device": cfg.device.name,
        "user": cfg.user.name,
        "uptime_secs": inner.started.elapsed().as_secs(),
        "ring": ring_name(live.ring),
        "model": {
            "name": inner.deps.model.name(),
            "backend": inner.deps.store.setting("model.backend").ok().flatten().unwrap_or(cfg.model.backend.clone()),
            "model": inner.deps.store.setting("model.model").ok().flatten().unwrap_or(cfg.model.model.clone()),
            "base_url": inner.deps.store.setting("model.base_url").ok().flatten().unwrap_or(cfg.model.base_url.clone()),
            "has_key": has_key,
            "key_file": cfg.model.api_key_file,
        },
        "net": net,
        "channel": {
            "has_url": inner.deps.store.setting("message.url").ok().flatten().filter(|u| !u.is_empty()).is_some()
                || cfg.capabilities.iter().any(|c| c.name == "message" && c.env.contains_key("QING_MESSAGE_URL"))
                || std::env::var("QING_MESSAGE_URL").map(|v| !v.is_empty()).unwrap_or(false),
            "to": inner.deps.store.setting("message.to").ok().flatten()
                .or_else(|| cfg.capabilities.iter().find(|c| c.name == "message").and_then(|c| c.env.get("QING_MESSAGE_TO").cloned()))
                .or_else(|| std::env::var("QING_MESSAGE_TO").ok())
                .unwrap_or_else(|| "你的手机".into()),
        },
        "senses": cfg.senses.enabled,
        "bridge": inner.deps.bridge,
        "keys": cfg.console.keys,
        "slot": ota::current_slot(),
        "esp": std::path::Path::new("/boot/efi/loader/entries").is_dir(),
        "procs": inner.deps.procs,
        "capabilities": cfg.capabilities.iter().map(|c| json!({"name":c.name,"network":c.network,"memory_mb":c.memory_mb})).collect::<Vec<_>>(),
    })
}

/// 换模型：先把 key 写进文件（有的话），再按新配置造一个模型，成了才换上、才记下来。
fn apply_model(inner: &Inner, body: &Value) -> Result<String> {
    let mut m = inner.deps.cfg.model.clone();
    let store = &inner.deps.store;
    // 已经改过的先叠上，再叠这次的。
    for (k, slot) in [
        ("model.backend", &mut m.backend),
        ("model.model", &mut m.model),
        ("model.base_url", &mut m.base_url),
    ] {
        if let Ok(Some(v)) = store.setting(k) {
            *slot = v;
        }
    }
    let pick = |k: &str| body[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    if let Some(v) = pick("backend") {
        m.backend = v.to_string();
    }
    if let Some(v) = pick("model") {
        m.model = v.to_string();
    }
    if let Some(v) = pick("base_url") {
        m.base_url = v.to_string();
    }
    if let Some(key) = pick("key") {
        write_key(&m.api_key_file, key)?;
        // 文件优先于可能过期的环境变量。
        std::env::remove_var(&m.api_key_env);
    }
    let model = from_config(&m)?;
    inner.deps.model.set(model);
    store.set_setting("model.backend", &m.backend)?;
    store.set_setting("model.model", &m.model)?;
    store.set_setting("model.base_url", &m.base_url)?;
    Ok(inner.deps.model.name())
}

fn write_key(path: &str, key: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("写不了 {path}"))?;
    writeln!(f, "{key}")?;
    Ok(())
}

/// 把控制台里改过的设置叠到配置上。设备进程开机时调一次。
pub fn overlay_settings(cfg: &mut Config, store: &Store) {
    for (k, slot) in [
        ("model.backend", &mut cfg.model.backend),
        ("model.model", &mut cfg.model.model),
        ("model.base_url", &mut cfg.model.base_url),
    ] {
        if let Ok(Some(v)) = store.setting(k) {
            *slot = v;
        }
    }
    // 消息通道：给 message 能力进程的环境变量。开发机上能力在核心进程里跑，就设给自己。
    let url = store
        .setting("message.url")
        .ok()
        .flatten()
        .filter(|v| !v.is_empty());
    let to = store
        .setting("message.to")
        .ok()
        .flatten()
        .filter(|v| !v.is_empty());
    for (key, val) in [("QING_MESSAGE_URL", &url), ("QING_MESSAGE_TO", &to)] {
        let Some(val) = val else { continue };
        match cfg.capabilities.iter_mut().find(|c| c.name == "message") {
            Some(c) => {
                c.env.insert(key.into(), val.clone());
            }
            None => std::env::set_var(key, val),
        }
    }
}

/// SSE：总线上的事一条一条推给页面。
async fn events(inner: Arc<Inner>, mut sock: tokio::net::TcpStream) -> Result<()> {
    let mut rx = inner.deps.bus.subscribe();
    sock.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n",
    )
    .await?;
    // 先把现在的灯环状态给它。
    let first = {
        let live = inner.live.lock().unwrap();
        json!({"t":"ring","s":ring_name(live.ring)})
    };
    sock.write_all(format!("data: {first}\n\n").as_bytes())
        .await?;
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => break,
        };
        if matches!(ev, Event::Quit) {
            break;
        }
        if let Some(v) = event_json(&ev) {
            if sock
                .write_all(format!("data: {v}\n\n").as_bytes())
                .await
                .is_err()
            {
                break;
            }
        }
    }
    Ok(())
}
