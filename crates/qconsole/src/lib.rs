//! 局域网控制台：设备自己起的一个小网页。
//!
//! 手机或电脑连上同一个局域网，打开 `http://<设备地址>/`：看状态、对它说话、看日志、管权限、
//! 选模型填 key。没有框架，HTTP/1.1 自己解析，页面是编进程序里的一个 HTML 文件。
//!
//! 安全：只在局域网；第一次打开要输配对口令（开机随机六位数，屏上和串口上看，不进日志，ADR 0080）；key 写进设备上的文件，
//! 不回显；网页上的三个键算不算确认由 `[console] keys` 决定——板子上 MCU 接好之后关掉它。

#[macro_use]
extern crate qlog;

mod http;
pub mod debug;
pub mod qdb;
mod mcp;
pub mod market;
pub mod nearby;
pub mod bootfw;
pub mod ota;
pub mod release;
mod page;

use anyhow::{Context, Result};
use http::{Request, Response};
use qcore::{Bus, Button, Config, Event, ModelService, RingState, Store, ToolSpec};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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
    /// 控制台的 A、B、C 算确认时才有（qing.toml 的 `[console] keys`）。
    pub keys: Option<qcore::KeyPad>,
    pub store: Arc<Store>,
    pub model: Arc<ModelService>,
    /// app 以外的进程（音频）。app 从 `apps` 问。
    pub procs: Vec<ProcInfo>,
    pub apps: Arc<qmcp::Apps>,
    pub bridge: Option<String>,
    /// 装着的能力的说明书：设置项从这里来，控制台替它们画。
    pub specs: Vec<ToolSpec>,
    /// 感知进程的开关（ADR 0070）。机型没写 `[sense]` 就没有。
    pub sense: Option<Arc<qmcp::sense::Sense>>,
    /// 屏上现在的样子（PNG）。有屏的设备才有；只在开发者模式下给（/api/screen）。
    pub screen: Option<Arc<dyn Fn() -> Option<Vec<u8>> + Send + Sync>>,
    /// 替人点屏（x, y, 长按）。也只在开发者模式下给（/api/touch）。
    pub touch: Option<Arc<dyn Fn(i32, i32, bool) -> bool + Send + Sync>>,
    /// 替人在屏上开着的键盘里打字，再按「完成」。也只在开发者模式下给（/api/type）。
    pub type_text: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    /// 替人开一个整屏 app（名字）。也只在开发者模式下给（/api/full）。
    pub full: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    /// 替合盖开关报一下（合上是 true）。也只在开发者模式下给（/api/lid）。
    pub lid: Option<Arc<dyn Fn(bool) -> bool + Send + Sync>>,
    /// 替电池报一下（电量百分比、在不在充电）。也只在开发者模式下给（/api/battery）。
    pub battery: Option<Arc<dyn Fn(u8, bool) -> bool + Send + Sync>>,
    /// 手动加一台附近的掌机（地址:端口）。QEMU 不过组播，找不到别的掌机。也只在开发者模式下给（/api/nearby，ADR 0043）。
    pub nearby_peer: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    /// 在屏上问人装不装一个新 app（它的清单），等人按。回 None 是没人按。也只在开发者模式下用（/api/apps/push）。
    pub ask_install: Option<AskInstall>,
    /// 开发者口令对了，在屏上问人开不开开发者模式（docs/adr/0084 第 3 条）。人按了屏上的「开启」才开、重启。没屏的设备没有。
    pub ask_dev: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 调试工具的说明书（`qdb::register` 回的）。开发者模式关着时是空的，MCP 的入口也不开（ADR 0055）。
    pub qdb_tools: Vec<ToolSpec>,
}

impl Deps {
    /// 让设备说一句（升级的进度）。
    fn presence_say(&self, text: &str) {
        self.bus.emit(Event::Say(text.to_string()));
    }
}

pub struct Console {
    pub code: String,
    inner: Arc<Inner>,
    /// 开控制台时在这里接客：屏上的开关是在画屏的线程里按的，不在 tokio 里。
    rt: tokio::runtime::Handle,
    run: Mutex<Option<Running>>,
}

/// 开着的控制台：监听的地址、接客的任务。
struct Running {
    addr: String,
    accept: tokio::task::JoinHandle<()>,
    /// 丢掉它，正连着的请求（包括一直开着的事件流）都断（ADR 0080 第 1 条：关了立刻停）。
    _stop: tokio::sync::watch::Sender<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// 最近发生的事，页面打开时先补上。
struct Live {
    ring: RingState,
    recent: VecDeque<Value>,
}

struct Inner {
    deps: Deps,
    /// 配网页上能改（没屏的设备，docs/adr/0021），所以要锁。
    code: Mutex<String>,
    started: Instant,
    live: Mutex<Live>,
    lock: Mutex<Lockouts>,
}

/// 口令猜错的账，按来源的地址记：一分钟里错五次，这个地址锁一分钟（ADR 0080 第 3 条）。
/// 不锁整台设备：有人在网里乱猜，人从自己的地址照样能进。
#[derive(Default)]
struct Lockout {
    fails: u32,
    first: Option<Instant>,
}

const LOCK_AFTER: u32 = 5;
const LOCK_WINDOW: Duration = Duration::from_secs(60);
/// 最多记这么多个地址：不让换着地址猜的人把账撑大。记满了，挤掉最早记下、没锁着的那条；都锁着才不让新地址试。
const LOCK_ADDRS: usize = 256;

impl Lockout {
    fn locked(&mut self, now: Instant) -> bool {
        match self.first {
            Some(t) if now.duration_since(t) >= LOCK_WINDOW => {
                *self = Lockout::default();
                false
            }
            Some(_) => self.fails >= LOCK_AFTER,
            None => false,
        }
    }
    fn fail(&mut self, now: Instant) {
        if self.locked(now) {
            return;
        }
        self.first.get_or_insert(now);
        self.fails += 1;
    }
    fn expired(&self, now: Instant) -> bool {
        self.first.is_none_or(|t| now.duration_since(t) >= LOCK_WINDOW)
    }
}

/// 每个来源一本账。IPv6 按前 64 位记：一台机器在一个网里能随手换很多个地址，前 64 位换不了。
#[derive(Default)]
struct Lockouts {
    by: std::collections::HashMap<std::net::IpAddr, Lockout>,
}

impl Lockouts {
    fn key(ip: std::net::IpAddr) -> std::net::IpAddr {
        match ip {
            std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => v4.into(),
                None => std::net::Ipv6Addr::from(u128::from(v6) & !((1u128 << 64) - 1)).into(),
            },
            v4 => v4,
        }
    }
    fn locked(&mut self, ip: std::net::IpAddr, now: Instant) -> bool {
        let k = Self::key(ip);
        if let Some(l) = self.by.get_mut(&k) {
            return l.locked(now);
        }
        // 没记过的地址：账满了先清掉过期的；还满，挤掉最早记下、没锁着的那条；都锁着才当锁着。
        // 不挤的话，有人用 256 个地址各错一次，设备的人从自己的地址来也进不去。
        if self.by.len() >= LOCK_ADDRS {
            self.by.retain(|_, l| !l.expired(now));
        }
        if self.by.len() >= LOCK_ADDRS {
            let oldest = self.by.iter_mut().filter_map(|(k, l)| (!l.locked(now)).then_some((*k, l.first))).min_by_key(|(_, first)| *first);
            match oldest {
                Some((k, _)) => {
                    self.by.remove(&k);
                }
                None => return true,
            }
        }
        false
    }
    fn fail(&mut self, ip: std::net::IpAddr, now: Instant) {
        if self.locked(ip, now) {
            return;
        }
        self.by.entry(Self::key(ip)).or_default().fail(now);
    }
    fn ok(&mut self, ip: std::net::IpAddr) {
        self.by.remove(&Self::key(ip));
    }
}

impl Console {
    /// 起控制台。开不开照屏上存的开关，没存过照 `[console] default_on`（ADR 0080 第 1 条）。关着时不监听端口。
    pub async fn start(deps: Deps) -> Result<Arc<Console>> {
        let code = if deps.cfg.console.code.trim().is_empty() {
            random_code()?
        } else {
            deps.cfg.console.code.trim().to_string()
        };
        let on = deps.store.switch(qcore::config::SETTING_CONSOLE, deps.cfg.console.default_on);
        let inner = Arc::new(Inner {
            deps,
            code: Mutex::new(code.clone()),
            started: Instant::now(),
            live: Mutex::new(Live {
                ring: RingState::Idle,
                recent: VecDeque::new(),
            }),
            lock: Mutex::new(Lockouts::default()),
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
                                live.recent.push_back(without_image(v));
                            }
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            });
        }

        let c = Console { code, inner, rt: tokio::runtime::Handle::current(), run: Mutex::new(None) };
        if on {
            c.listen()?;
        }
        Ok(Arc::new(c))
    }

    /// 现在监听的地址（`0.0.0.0:80`）。关着是 None。
    pub fn addr(&self) -> Option<String> {
        self.run.lock().unwrap().as_ref().map(|r| r.addr.clone())
    }

    /// 配置里写的监听地址：关着时给人看的地址照它写。
    pub fn listen_addr(&self) -> &str {
        &self.inner.deps.cfg.console.listen
    }

    pub fn is_on(&self) -> bool {
        self.run.lock().unwrap().is_some()
    }

    /// 开或关，存进设置，重启后照它（ADR 0080 第 1 条）。关：马上不监听，正连着的请求也断。
    pub fn set_on(&self, on: bool) -> Result<()> {
        if on {
            self.listen()?;
        } else {
            self.run.lock().unwrap().take();
            eprintln!("[console] off, not listening any more");
        }
        self.inner.deps.store.set_switch(qcore::config::SETTING_CONSOLE, on)
    }

    /// 开始监听。已经开着就不动。
    fn listen(&self) -> Result<()> {
        let mut run = self.run.lock().unwrap();
        if run.is_some() {
            return Ok(());
        }
        let want = &self.inner.deps.cfg.console.listen;
        let std = match std::net::TcpListener::bind(want) {
            Ok(l) => l,
            // 端口被占（多半是上一个 qing 还没退）：换一个空的端口，地址照样打在终端和屏上，不是只打一行就没控制台。
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                let host = want.rsplit_once(':').map(|(h, _)| h).unwrap_or("0.0.0.0");
                let l = std::net::TcpListener::bind(format!("{host}:0")).with_context(|| format!("the console cannot listen on {want}, and not on a free port"))?;
                eprintln!("[console] {want} is in use, using {}", l.local_addr()?);
                l
            }
            Err(e) => return Err(e).with_context(|| format!("the console cannot listen on {want}")),
        };
        std.set_nonblocking(true)?;
        let addr = std.local_addr()?.to_string();
        let _rt = self.rt.enter();
        let listener = TcpListener::from_std(std)?;
        let (stop, stopped) = tokio::sync::watch::channel(());
        let inner = self.inner.clone();
        let accept = self.rt.spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else {
                    continue;
                };
                let inner = inner.clone();
                let mut stopped = stopped.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        _ = serve(inner, sock) => {}
                        _ = stopped.changed() => {}
                    }
                });
            }
        });
        eprintln!("[console] listening on {addr}");
        *run = Some(Running { addr, accept, _stop: stop });
        Ok(())
    }
}

/// 把总线上的事变成页面认识的 JSON；页面不关心的返回 None。
fn event_json(ev: &Event) -> Option<Value> {
    let ts = chrono_now();
    Some(match ev {
        Event::Ring(s) => json!({"t":"ring","s":ring_name(*s),"ts":ts}),
        Event::Blink(what) => json!({"t":"blink","text":what,"ts":ts}),
        Event::Say(t) => json!({"t":"say","text":t,"ts":ts}),
        // 一段回答先说出来的一句：页把它和后面的 say 接成一段。
        Event::SayPart(t) => json!({"t":"say","text":t,"part":true,"ts":ts}),
        Event::Ask(t) => json!({"t":"ask","text":t,"ts":ts}),
        Event::Heard(t) => json!({"t":"heard","text":t,"ts":ts}),
        Event::Wake(k) => json!({"t":"wake","text":k,"ts":ts}),
        Event::Acted { summary } => json!({"t":"acted","text":summary,"ts":ts}),
        Event::Button(b) => json!({"t":"button","which":button_name(*b),"ts":ts}),
        Event::Near(on) => json!({"t":"near","on":on,"ts":ts}),
        Event::Notice { source, text } => json!({"t":"notice","source":source,"text":text,"ts":ts}),
        Event::Mute(on) => json!({"t":"mute","on":on,"ts":ts}),
        Event::Card(c) => json!({"t":"card","card":card_json(c),"ts":ts}),
        Event::Halt => json!({"t":"halt","ts":ts}),
        Event::Action { from, key, item, card } => json!({"t":"action","from":from,"key":key,"item":item,"card":card,"ts":ts}),
        Event::Resume => json!({"t":"resume","ts":ts}),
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

fn chrono_now() -> String {
    // 不拉 chrono 进来：秒级时间戳够页面排序用。
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    d.as_secs().to_string()
}

/// 人自己设的控制台口令存在这个设置项里，盖过 qing.toml 的（配网页上设，docs/adr/0021）。
pub const SETTING_CODE: &str = "console.code";

/// 人自己设的口令行不行：4 到 8 位数字（大脑念口令只念数字）。
/// 开发者口令对不对（docs/adr/0084 第 3 条）。`hash` 是产品配置里的 `sha256:<十六进制>`。
/// 回 None：没配口令，或者配的写法不对。口令是长的随机串，所以不加盐、不用慢哈希。
fn dev_unlock_ok(hash: &str, password: &str) -> Option<bool> {
    use sha2::{Digest, Sha256};
    let want = hash.trim().strip_prefix("sha256:")?.to_ascii_lowercase();
    if want.len() != 64 || !want.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let got = ota::hex(&Sha256::digest(password.as_bytes()));
    // 逐字节比完，不早退。
    Some(!password.is_empty() && got.bytes().zip(want.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0)
}

fn check_code(code: &str) -> Result<(), &'static str> {
    if (4..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err("the console password must be 4 to 8 digits")
    }
}

/// 六位配对口令（ADR 0080 第 2 条）。设备进程开机时配置里没写就拿这个生成一个，塞回配置，大脑也能念出来。
pub fn random_code() -> Result<String> {
    // 六位数，第一位不是 0。取自 /dev/urandom。读不到就报错，不拿时间凑：时间凑的能猜（ADR 0080 第 2 条）。
    // 只读四个字节：/dev/urandom 没有尽头，std::fs::read 会一直读到内存吃光。
    use std::io::Read;
    let mut b = [0u8; 4];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).context("cannot read /dev/urandom, cannot make a random password")?;
    Ok(format!("{:06}", 100_000 + u32::from_le_bytes(b) % 900_000))
}

/// 比口令：花的时间和哪一位不对无关（ADR 0080 第 3 条）。长度不一样直接不对：长度不是秘密。
fn same_code(given: &str, code: &str) -> bool {
    given.len() == code.len() && given.bytes().zip(code.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

// ---- 路由 ----

async fn serve(inner: Arc<Inner>, mut sock: tokio::net::TcpStream) -> Result<()> {
    // 口令猜错按来源的地址记（ADR 0080 第 3 条）。拿不到地址的连接不接。
    let ip = sock.peer_addr()?.ip();
    let req = match http::read_request(&mut sock, |head| authorized(&inner, head, ip)).await? {
        Some(r) => r,
        None => return Ok(()),
    };
    let path = req.path.split('?').next().unwrap_or("").to_string();

    // 配网热点开着、请求从热点那头来（docs/adr/0021）：不要口令，只能配网。
    if qnet::ap::active() && sock.peer_addr().is_ok_and(|a| qnet::ap::from_ap(a.ip())) {
        return setup(&inner, &req, &path, &mut sock).await;
    }

    // 页面本身不用口令，口令在页面里输。
    if req.method == "GET" && (path == "/" || path == "/index.html") {
        return Response::html(&page::index(&ui_lang(&inner))).write(&mut sock).await;
    }
    if req.method == "POST" && path == "/api/login" {
        let body: Value = req.json().unwrap_or(Value::Null);
        let code = body["code"].as_str().unwrap_or("").trim();
        if inner.lock.lock().unwrap().locked(ip, Instant::now()) {
            return Response::json(json!({"ok":false,"error":"错太多次了，一分钟后再试"}))
                .status(429)
                .write(&mut sock)
                .await;
        }
        let right = same_code(code, &inner.code.lock().unwrap());
        return if right {
            inner.lock.lock().unwrap().ok(ip);
            Response::json(json!({"ok":true}))
                .header(
                    "Set-Cookie",
                    &format!("qing={code}; Path=/; SameSite=Strict"),
                )
                .write(&mut sock)
                .await
        } else {
            inner.lock.lock().unwrap().fail(ip, Instant::now());
            Response::json(json!({"ok":false,"error":"口令不对"}))
                .status(401)
                .write(&mut sock)
                .await
        };
    }
    if !authorized(&inner, &req, ip) {
        return Response::json(json!({"error":"要先配对"}))
            .status(401)
            .write(&mut sock)
            .await;
    }

    match (req.method.as_str(), path.as_str()) {
        ("GET", "/api/state") => Response::json(state(&inner)).write(&mut sock).await,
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
            let f = inner.deps.store.facts_all().unwrap_or_default();
            Response::json(json!(f)).write(&mut sock).await
        }
        ("POST", "/api/facts/forget") => {
            // 人能删任何一条：记忆归人管。
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = match body["id"].as_i64() {
                Some(id) => inner
                    .deps
                    .store
                    .forget_id(id)
                    .map(|_| json!({"ok":true}))
                    .unwrap_or_else(|e| json!({"ok":false,"error":e.to_string()})),
                None => json!({"ok":false,"error":"要 id"}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("GET", "/api/syslog") => {
            // 开机以来 init 和运行时说的话（/run/qing.log）加内核的（dmesg）。板子上没串口就看这个。
            // n=行数（0 是全部，默认 300）；prev=1 是上次开机存在状态盘上的；format=text 给命令行看。
            // day=YYYY-MM-DD 是按天存的那一天（UTC，留三十天）；days=1 列出存着哪几天。
            let n = req.query("n").and_then(|v| v.parse().ok()).unwrap_or(300);
            if req.query("days").as_deref() == Some("1") {
                return Response::text(&debug::log_days().join("\n")).write(&mut sock).await;
            }
            if let Some(day) = req.query("day") {
                let Some(path) = debug::day_log(&day) else {
                    return Response::text("day 要是 YYYY-MM-DD").status(400).write(&mut sock).await;
                };
                let text = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|e| format!("(no log for {day}: {e})"));
                return Response::text(&debug::tail(&text, n)).write(&mut sock).await;
            }
            if req.query("prev").as_deref() == Some("1") {
                let prev = std::fs::read(debug::PREV_BOOT_LOG).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|e| format!("(no log from the previous start: {e})"));
                return Response::text(&debug::tail(&prev, n)).write(&mut sock).await;
            }
            // 按字节读：日志里有半个字（截断、串口乱码）也照样看，不能整段读不出来。
            let runtime = debug::tail(&String::from_utf8_lossy(&std::fs::read("/run/qing.log").unwrap_or_default()), n);
            let kernel = debug::tail(&debug::dmesg(), n);
            if req.query("format").as_deref() == Some("text") {
                return Response::text(&format!("== runtime ==\n{runtime}\n\n== kernel ==\n{kernel}\n")).write(&mut sock).await;
            }
            Response::json(json!({ "runtime": runtime, "kernel": kernel })).write(&mut sock).await
        }
        ("GET", "/api/screen") => {
            // 开发者看真屏：屏上有家里的照片、提醒，所以只在开发者模式下给。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let shot = match inner.deps.screen.clone() {
                Some(f) => tokio::task::spawn_blocking(move || f()).await.ok().flatten(),
                None => None,
            };
            match shot {
                Some(png) => Response::bytes(png, "image/png").write(&mut sock).await,
                None => Response::json(json!({"ok":false,"error":"没有屏，或者屏没画出来"})).status(404).write(&mut sock).await,
            }
        }
        ("GET", "/api/camera") => {
            // 开发者看接上的摄像头好不好用：拍到的是家里，所以只在开发者模式下给。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let w = req.query("w").and_then(|v| v.parse().ok()).unwrap_or(640);
            let h = req.query("h").and_then(|v| v.parse().ok()).unwrap_or(480);
            match tokio::task::spawn_blocking(move || qcore::camera::snapshot(w, h)).await {
                Ok(Ok(jpeg)) if qcore::camera::looks_like_jpeg(&jpeg) => Response::bytes(jpeg, "image/jpeg").write(&mut sock).await,
                Ok(Ok(bad)) => Response::json(json!({"ok":false,"error":format!("拿到 {} 字节，不是完整的 JPEG", bad.len())})).status(502).write(&mut sock).await,
                Ok(Err(e)) => Response::json(json!({"ok":false,"error":why(&inner.deps, &e)})).status(404).write(&mut sock).await,
                Err(e) => Response::json(json!({"ok":false,"error":e.to_string()})).status(500).write(&mut sock).await,
            }
        }
        ("POST", "/api/beep") => {
            // 试音：一秒 440 Hz，和串口的 /beep 一样走卡带声音的路。听喇叭响不响。
            inner.deps.bus.emit(Event::Sound(qcore::card::Sound { mime: "audio/wav".into(), data: qcore::card::base64_encode(&qcore::presence::beep_wav()) }));
            inner.deps.bus.emit(Event::Say("试音".into()));
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("GET", "/api/sense") => {
            // 摄像头的开关（ADR 0070）：{"available": 这台有没有感知进程, "camera": 人开没开, "running": 在不在跑}。
            let camera = inner.deps.store.setting(qcore::config::SETTING_SENSE_CAMERA).ok().flatten().as_deref() != Some("off");
            let running = inner.deps.sense.as_ref().and_then(|s| s.running()).is_some();
            Response::json(json!({"available": inner.deps.sense.is_some(), "camera": camera, "running": running})).write(&mut sock).await
        }
        ("POST", "/api/sense") => {
            // {"camera": false} 关摄像头：停掉感知进程，存下来，开机也不起。{"camera": true} 再开。马上生效。
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = match (&inner.deps.sense, body["camera"].as_bool()) {
                (None, _) => Err(anyhow::anyhow!("这台没有感知进程")),
                (_, None) => Err(anyhow::anyhow!("要写 camera：true 或 false")),
                (Some(s), Some(on)) => inner
                    .deps
                    .store
                    .set_setting(qcore::config::SETTING_SENSE_CAMERA, if on { "on" } else { "off" })
                    .and_then(|_| s.set(on)),
            };
            Response::json(match r {
                Ok(pid) => json!({"ok": true, "running": pid.is_some()}),
                Err(e) => json!({"ok": false, "error": why(&inner.deps, &e)}),
            })
            .write(&mut sock)
            .await
        }
        ("POST", "/api/audio") => {
            // 音频进程用哪块声卡：{"alsa":"1,0","capture":"1,0","mixer":[]}；{"reset":true} 回到 qing.toml。重启生效。
            // 调麦克风：{"gain_db":40,"threshold":0.02,"silence_secs":0.9,"capture_mixer":["名字=值"]}。马上生效，也存下来。
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = set_audio(&inner.deps.store, &body);
            Response::json(match r {
                Ok(tune) => {
                    let restart = ["alsa", "capture", "mixer", "reset"].iter().any(|k| !body[*k].is_null());
                    if let Some(ev) = tune {
                        inner.deps.bus.emit(ev);
                    }
                    json!({"ok":true,"restart":restart})
                }
                Err(e) => json!({"ok":false,"error":e.to_string()}),
            })
            .write(&mut sock)
            .await
        }
        ("POST", "/api/touch") => {
            // 开发者远程点屏：{"x":..,"y":..,"hold":false}，坐标和 /api/screen 的截图对得上。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            let (x, y, hold) = (body["x"].as_i64().unwrap_or(-1) as i32, body["y"].as_i64().unwrap_or(-1) as i32, body["hold"].as_bool().unwrap_or(false));
            let ok = match inner.deps.touch.clone() {
                Some(f) if x >= 0 && y >= 0 => tokio::task::spawn_blocking(move || f(x, y, hold)).await.unwrap_or(false),
                _ => false,
            };
            Response::json(json!({"ok": ok})).write(&mut sock).await
        }
        ("POST", "/api/type") => {
            // 开发者替人在屏上的键盘里打字、按「完成」：{"text":"…"}。QEMU 的验收脚本用它填表（ADR 0079 的网页登录）。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            let ok = match (inner.deps.type_text.clone(), body["text"].as_str()) {
                (Some(f), Some(text)) => f(text),
                _ => false,
            };
            Response::json(json!({"ok": ok})).write(&mut sock).await
        }
        ("POST", "/api/full") => {
            // 开发者远程开一个整屏 app：{"app":"名字"}。QEMU 的验收脚本用（ADR 0030）。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            let app = body["app"].as_str().unwrap_or_default().to_string();
            let ok = match inner.deps.full.clone() {
                Some(f) if !app.is_empty() => f(&app),
                _ => false,
            };
            Response::json(json!({"ok": ok})).write(&mut sock).await
        }
        ("POST", "/api/lid") => {
            // 开发者替合盖开关报一下：{"closed":true}。QEMU 里没有合盖开关，验收脚本用（ADR 0030 第 22 条）。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            let ok = match (inner.deps.lid.clone(), body["closed"].as_bool()) {
                (Some(f), Some(c)) => f(c),
                _ => false,
            };
            Response::json(json!({"ok": ok})).write(&mut sock).await
        }
        ("GET", "/api/debug/suspend") => {
            // 上一次断电睡的检查：醒来写的结果，和内核现在怎么说。`boot` 变了、state 还是 asleep：没醒过来，重新开了机。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            use qcore::power_off_sleep as nap;
            let check: Value = std::fs::read_to_string(nap::CHECK).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            Response::json(json!({
                "ok": true, "check": check, "boot": boot_id(), "not_ready": nap::not_ready(), "status": nap::read("status"),
                "failures": nap::read("failures"), "last_sleep": nap::read("last_sleep"), "last_step": nap::read("last_step"),
                "after_minutes": std::fs::read_to_string(nap::FILE).ok().map(|t| t.trim().to_string()),
            })).write(&mut sock).await
        }
        ("POST", "/api/debug/suspend") => {
            // 开发者试休眠（rg34xxsp，12-15）：先回话，一秒后往 /sys/power/state 写 mem。醒了在日志里说睡了多久。
            // 合盖就睡的逻辑没接上之前，只有这一个入口。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let states = std::fs::read_to_string("/sys/power/state").unwrap_or_default();
            if !states.split_whitespace().any(|s| s == "mem") {
                return Response::json(json!({"ok":false,"error":format!("内核不能休眠：/sys/power/state 是「{}」", states.trim())})).write(&mut sock).await;
            }
            // {"secs":5,"times":50}：用 RTC 的闹钟自己醒，连睡这么多次，数醒不过来的有几次（醒不过来看门狗会重启，日志就断在那一次）。
            // 不写 secs：睡到有人按电源键或开盖。
            let body: Value = req.json().unwrap_or(Value::Null);
            let secs = body["secs"].as_u64();
            let times = body["times"].as_u64().unwrap_or(1).clamp(1, 1000);
            // 查醒来时重启的原因用（12-29）：
            // "test"：freezer、devices、platform、processors、core，走到这一段就回头，不真睡（/sys/power/pm_test）。
            // "unbind"：睡以前先拆下一个设备的驱动，看是不是它：{"bus":"sdio","driver":"rtw_8821cs","device":"mmc1:0001:1"}。拆了要重启才回来。
            // 设备一个一个来，不同时：重启以后才说得清停在哪一个（sleeplog.rs 的 kernel_line）。
            // "async":true 照内核默认的同时来：对照是不是它引起重启。这时记下的设备名不可信，步骤可信。
            let together = body["async"].as_bool().unwrap_or(false);
            // "radio":true 和合盖休眠走一样的路：每次睡以前断开无线网卡，醒来接上，等 "awake" 秒（默认 2）再睡下一次。
            let radio = body["radio"].as_bool().unwrap_or(false);
            let awake = body["awake"].as_u64().unwrap_or(2).clamp(1, 600);
            let test = body["test"].as_str().unwrap_or("none").to_string();
            if !["none", "freezer", "devices", "platform", "processors", "core"].contains(&test.as_str()) {
                return Response::json(json!({"ok":false,"error":"test 不认得"})).status(400).write(&mut sock).await;
            }
            // "lid_power_off":30：合盖平常睡 30 分钟以后改成断电睡，0 是不用。只改设置，不睡。
            if let Some(minutes) = body["lid_power_off"].as_u64() {
                let r = qcore::write_atomic(std::path::Path::new(qcore::power_off_sleep::FILE), minutes.to_string().as_bytes(), None);
                eprintln!("[console] power-off sleep with the lid closed after {minutes} min: {r:?}");
                return Response::json(json!({"ok": r.is_ok(), "not_ready": qcore::power_off_sleep::not_ready()})).write(&mut sock).await;
            }
            // "power_off":"test" 走一遍断电醒来的路，不断电，自己醒；"on" 真的断电，要人按电源键。睡以前写满六成内存，醒来对一遍。
            let power_off = body["power_off"].as_str().map(str::to_string);
            if power_off.as_deref().is_some_and(|p| p != "test" && p != "on") {
                return Response::json(json!({"ok":false,"error":"power_off 不认得"})).status(400).write(&mut sock).await;
            }
            // 和合盖走一样的路：断开网卡再睡。真的断电要人按键醒，一次只睡一回。
            let radio = radio || power_off.is_some();
            let times = if power_off.as_deref() == Some("on") { 1 } else { times };
            if let Some(why) = power_off.as_ref().and_then(|_| qcore::power_off_sleep::not_ready()) {
                return Response::json(json!({"ok":false,"error":format!("不能断电睡：{why}")})).write(&mut sock).await;
            }
            let part = |k: &str| body["unbind"][k].as_str().filter(|v| !v.is_empty() && !v.contains('/') && *v != "." && *v != "..").map(str::to_string);
            let unbind = match (&body["unbind"], part("bus"), part("driver"), part("device")) {
                (Value::Null, ..) => None,
                (_, Some(b), Some(dr), Some(de)) => Some((format!("/sys/bus/{b}/drivers/{dr}/unbind"), de)),
                _ => return Response::json(json!({"ok":false,"error":"unbind 要写 bus、driver、device"})).status(400).write(&mut sock).await,
            };
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if let Some((path, device)) = unbind {
                    match std::fs::write(&path, &device) {
                        Ok(()) => eprintln!("[console] {device} written to {path}"),
                        Err(e) => return eprintln!("[console] cannot write {device} to {path}: {e}"),
                    }
                }
                if let Err(e) = std::fs::write("/sys/power/pm_async", if together { "1" } else { "0" }) {
                    eprintln!("[console] cannot set async suspend: {e}");
                }
                // 分段试时内核默认停 5 秒再回头，看门狗这时没停：缩到 1 秒。
                let _ = std::fs::write("/sys/module/suspend/parameters/pm_test_delay", "1");
                // 没开 PM_DEBUG 的内核没有这个文件：不试分段时不管。
                if let Err(e) = std::fs::write("/sys/power/pm_test", &test) {
                    if test != "none" {
                        return eprintln!("[console] cannot set pm_test to {test}: {e}");
                    }
                }
                for n in 1..=times {
                    #[cfg(target_os = "linux")]
                    // 上一轮的网卡可能还没接好：等它，最多 20 秒。
                    if radio && !(0..20).any(|n| {
                        if n > 0 {
                            std::thread::sleep(std::time::Duration::from_secs(1));
                        }
                        qnet::radio::off()
                    }) {
                        return eprintln!("[console] suspend {n}/{times}: the wireless card is still there, stopping");
                    }
                    if let Some(secs) = secs {
                        // 先清掉旧的闹钟再定新的：还有没到点的闹钟时直接写会报忙。
                        let _ = std::fs::write("/sys/class/rtc/rtc0/wakealarm", "0");
                        if let Err(e) = std::fs::write("/sys/class/rtc/rtc0/wakealarm", format!("+{secs}")) {
                            eprintln!("[console] cannot set the RTC alarm: {e}");
                            return;
                        }
                    }
                    let memory = power_off.as_ref().map(|_| qcore::power_off_sleep::MemoryCheck::fill(n));
                    if let Some(p) = &power_off {
                        // 断了电闹钟叫不醒：清掉，免得醒着时才到点。
                        let _ = std::fs::write("/sys/class/rtc/rtc0/wakealarm", "0");
                        note_check(json!({"state":"asleep","mode":p,"n":n,"times":times,"mib":memory.as_ref().map(|m| m.mib()),"boot":boot_id()}));
                        if let Err(e) = qcore::power_off_sleep::arm(if p == "on" { "1" } else { "test" }) {
                            note_check(json!({"state":"refused","mode":p,"n":n,"error":e.to_string(),"boot":boot_id()}));
                            qnet_radio_on(radio);
                            return eprintln!("[console] cannot turn the power off in this sleep: {e}");
                        }
                    }
                    eprintln!("[console] suspend {n}/{times}: writing mem (test {test}, async {together}, radio {radio})");
                    save_log_now();
                    let t = std::time::SystemTime::now();
                    let slept = std::fs::write("/sys/power/state", "mem");
                    let secs_slept = t.elapsed().map(|d| d.as_secs()).unwrap_or(0);
                    match &slept {
                        Ok(()) => eprintln!("[console] woke up {n}/{times}: {:.0} s passed on the wall clock", t.elapsed().map(|d| d.as_secs_f64()).unwrap_or(0.0)),
                        Err(e) => eprintln!("[console] suspend failed {n}/{times}: {e}"),
                    }
                    if let Some(m) = memory {
                        let bad = m.bad_pages();
                        let last = qcore::power_off_sleep::read("last_sleep");
                        let state = match (&slept, bad, last.as_str()) {
                            (Err(_), ..) => "suspend_failed",
                            (_, 1.., _) => "memory_changed",
                            // 没断成：固件不肯时悄悄退回平常睡。test 走的也是断电那条路，一样要看。
                            (_, _, l) if l != "power-off" => "stayed_on",
                            _ => "ok",
                        };
                        note_check(json!({"state":state,"mode":power_off,"n":n,"times":times,"mib":m.mib(),"bad_pages":bad,"secs":secs_slept,"last_sleep":last,"boot":boot_id()}));
                        eprintln!("[console] power-off sleep {n}/{times}: last sleep {}, memory {} MiB checked, {bad} bad pages", qcore::power_off_sleep::read("last_sleep"), m.mib());
                        save_log_now();
                        if state != "ok" {
                            let _ = qcore::power_off_sleep::arm("0");
                            qnet_radio_on(radio);
                            return eprintln!("[console] the power-off sleep check stops: {state}");
                        }
                    }
                    qnet_radio_on(radio);
                    std::thread::sleep(std::time::Duration::from_secs(awake));
                }
            });
            Response::json(json!({"ok":true,"states":states.trim()})).write(&mut sock).await
        }
        ("POST", "/api/wifi/power_save") => {
            // 开发者临时开、关 Wi‑Fi 省电：{"on":true}。量耗电、看开着掉不掉包（12-14 RG34XXSP）。重连、重启以后回到关。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            #[cfg(target_os = "linux")]
            let (card, set) = (qnet::wifi::first_wireless(), qnet::wifi::power_save as fn(&str, bool) -> Result<()>);
            // 开发机上没有 nl80211。
            #[cfg(not(target_os = "linux"))]
            let (card, set) = (None::<String>, (|_, _| Ok(())) as fn(&str, bool) -> Result<()>);
            let r = match (card, body["on"].as_bool()) {
                (Some(ifname), Some(on)) => match set(&ifname, on) {
                    Ok(()) => {
                        eprintln!("[console] Wi‑Fi power save is {}", if on { "on" } else { "off" });
                        json!({"ok":true,"on":on})
                    }
                    Err(e) => json!({"ok":false,"error":format!("{e:#}")}),
                },
                (None, _) => json!({"ok":false,"error":"没有无线网卡"}),
                (_, None) => json!({"ok":false,"error":"要写 on：true 或 false"}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/nearby") => {
            // 开发者手动加一台附近的掌机：{"addr":"10.0.2.2:7351"}。QEMU 的用户网络不过组播，验收脚本用（ADR 0043）。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            let ok = match (inner.deps.nearby_peer.clone(), body["addr"].as_str()) {
                (Some(f), Some(a)) => f(a),
                _ => false,
            };
            Response::json(json!({"ok": ok})).write(&mut sock).await
        }
        ("POST", "/api/battery") => {
            // 开发者替电池报一下：{"percent":2,"charging":false}。QEMU 里没有电池，验收脚本用（ADR 0030 第 20 条）。
            if !qcore::dev_mode() {
                return Response::json(json!({"ok":false,"error":"要开发者模式"})).status(403).write(&mut sock).await;
            }
            let body: Value = req.json().unwrap_or(Value::Null);
            let percent = body["percent"].as_u64().filter(|p| *p <= 100);
            let ok = match (inner.deps.battery.clone(), percent) {
                (Some(f), Some(p)) => f(p as u8, body["charging"].as_bool().unwrap_or(false)),
                _ => false,
            };
            Response::json(json!({"ok": ok})).write(&mut sock).await
        }
        ("GET", "/api/apps/push") => {
            // 开发机配对时问一下（ADR 0034）：口令对就回 200。不要开发者模式（ADR 0080 第 9 条）。
            let apps: Vec<String> = inner.deps.apps.running().iter().filter(|p| p.full().is_some()).map(|p| p.name.clone()).collect();
            Response::json(json!({"device": inner.deps.cfg.device.name, "apps": apps})).write(&mut sock).await
        }
        ("POST", "/api/apps/push") => {
            // 开发机推来一个整屏 app 的包（ADR 0034）：同名的换掉再打开。不要开发者模式；
            // 不在开发者模式时每次都在屏上问，开发者模式下新的、多要权限的才问（ADR 0080 第 9 条）。
            let d = &inner.deps;
            let push = qdb::PushDeps { apps: d.apps.clone(), ask_install: d.ask_install.clone(), full: d.full.clone() };
            let (status, body) = push_app(&push, &req.body).await;
            Response::json(body).status(status).write(&mut sock).await
        }
        ("GET", "/api/debug") => Response::text(&debug::snapshot_text()).write(&mut sock).await,
        (_, "/mcp") => mcp::serve(&inner.deps, &req, &mut sock).await,
        ("GET", "/api/watch") => {
            // app 的现况（qmcp::watch）：app=名字。给开发机上的人看，app 一秒交几次，这里只给最新一份。
            let app = req.query("app").unwrap_or_default();
            match qmcp::watch::get(&app) {
                Some((watch, age_ms)) => Response::json(json!({ "app": app, "age_ms": age_ms, "watch": watch })).write(&mut sock).await,
                None => Response::json(json!({"ok":false,"error":format!("{app} 没交过现况")})).status(404).write(&mut sock).await,
            }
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
            let Some(keys) = &inner.deps.keys else {
                return Response::json(json!({"ok":false,"error":"这台设备不认网页上的键"}))
                    .status(403)
                    .write(&mut sock)
                    .await;
            };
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
            keys.press(b);
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/stick") => {
            // 摇杆（ADR 0021「人直接控制」）：手机端一秒十次左右 {"app":"duck","axes":[左x,左y,右x,右y]}，-1 到 1。
            // 不进大脑，转给 app；松开时发四个 0。清单没写 stick 的 app 收不到（qmcp 那头挡），全部停下以后也收不到。
            let body: Value = req.json().unwrap_or(Value::Null);
            let app = body["app"].as_str().unwrap_or("").to_string();
            let axes: Option<Vec<f32>> = body["axes"].as_array().filter(|a| a.len() == 4).and_then(|a| a.iter().map(|x| x.as_f64().map(|x| (x as f32).clamp(-1.0, 1.0))).collect());
            let Some(axes) = axes else {
                return Response::json(json!({"ok":false,"error":"axes 要四个数"})).status(400).write(&mut sock).await;
            };
            if !inner.deps.apps.names().contains(&app) {
                return Response::json(json!({"ok":false,"error":format!("没有在跑的 app：{app}")})).status(404).write(&mut sock).await;
            }
            inner.deps.bus.emit(Event::Stick { from: app, axes: [axes[0], axes[1], axes[2], axes[3]] });
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/word") => {
            // 命令词（ADR 0024）：{"word":"坐下"}。和设备上认出来的一样走：「全部停下」是全部停下，别的找一字不差的本地能力。
            // 认命令词的芯片接上以前，开发机和仿真靠它验。
            let body: Value = req.json().unwrap_or(Value::Null);
            let Some(w) = body["word"].as_str().map(str::trim).filter(|w| !w.is_empty()) else {
                return Response::json(json!({"ok":false,"error":"要 word"})).status(400).write(&mut sock).await;
            };
            inner.deps.bus.emit(Event::Word(w.to_string()));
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
        ("GET", "/api/apps") => {
            let dirs = qcore::apps::AppDirs::default();
            let running = inner.deps.apps.names();
            let mut list: Vec<Value> = qcore::apps::installed(&dirs)
                .into_iter()
                .map(|a| {
                    let on = running.contains(&a.name);
                    let mut v = serde_json::to_value(&a).unwrap_or(Value::Null);
                    v["running"] = json!(on);
                    v
                })
                .collect();
            // 不是从 app 目录装的（开发机上 --app 给的）：也列出来，手机端靠 stick 找能开的 app。
            for p in inner.deps.apps.running() {
                if !list.iter().any(|v| v["name"] == p.name.as_str()) {
                    list.push(json!({"name": p.name, "title": p.name, "stick": p.stick, "running": true}));
                }
            }
            Response::json(json!(list)).write(&mut sock).await
        }
        ("POST", "/api/apps/stage") => {
            // 装一个 app，第一步：从网址拿包，解开、校验，给人看清单。人点头了再 /api/apps/install。
            // 和推送一样，不要开发者模式，装的时候在屏上问（ADR 0080 第 9 条）。
            let body: Value = req.json().unwrap_or(Value::Null);
            let url = body["url"].as_str().map(str::trim).unwrap_or("");
            if url.is_empty() {
                return Response::json(json!({"ok":false,"error":"要 url"})).status(400).write(&mut sock).await;
            }
            let dirs = qcore::apps::AppDirs::default();
            let r = async {
                let bytes = qnet::http_client()?.get(url).send().await?.error_for_status()?.bytes().await?;
                let s = qcore::apps::stage_tgz(&dirs, &bytes)?;
                // 不在开发者模式：集市不收的这里也不收，暂存时就说。
                if let Err(e) = outside_dev(qcore::dev_mode(), std::path::Path::new(&s.path)) {
                    qcore::apps::discard(&dirs, &s.id);
                    return Err(e);
                }
                Ok(s)
            }
            .await;
            // 家现在是不是通用家：装带版面的 app 时，「家用它的版面」默认勾不勾（ADR 0008 补记）。
            let home_generic = qcore::layout::Layout::current(Some(&inner.deps.store), inner.deps.cfg.screen.layout.as_ref(), &qcore::apps::AppDirs::default()).is_none();
            let r = match r {
                Ok(s) => json!({"ok":true,"stage":s.id,"app":s.app,"home_generic":home_generic}),
                Err(e) => json!({"ok":false,"error":why(&inner.deps, &e)}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/apps/install") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = install_staged(&inner.deps, &qcore::apps::AppDirs::default(), &qcore::market::Disk::default(), qcore::dev_mode(), &body).await;
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/apps/file") => {
            // 传一个文件给 app（ADR 0028、0061）：app=名字&name=文件名，请求体是文件本身。边收边写进它的数据目录，
            // 收完告诉它（`file` 事件）。只收它清单的 `files` 里写了的那几种。
            let (app, name) = (req.query("app").unwrap_or_default(), req.query("name").map(|n| percent_decode(&n)).unwrap_or_default());
            let r = match receive_file(&req, &mut sock, &app, &name).await {
                Ok((key, size)) => {
                    eprintln!("[console] sent {name} to {app} ({size} bytes)");
                    inner.deps.bus.emit(Event::File { app, key: key.clone(), size });
                    json!({"ok":true,"bytes":size,"key":key})
                }
                Err(e) => json!({"ok":false,"error":why(&inner.deps, &e)}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/apps/uninstall") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let name = body["name"].as_str().unwrap_or("");
            let r = match qcore::apps::uninstall(&qcore::apps::AppDirs::default(), name) {
                Ok(()) => {
                    // 目录删了，再把跑着的停掉：能力和人格立刻拿掉。
                    inner.deps.apps.stop(name);
                    json!({"ok":true})
                }
                Err(e) => json!({"ok":false,"error":why(&inner.deps, &e)}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/dev/unlock") => {
            // 开发者口令（docs/adr/0084 第 3 条）：口令对了只在屏上问，人在设备上按「开启」才开。
            let body: Value = req.json().unwrap_or(Value::Null);
            let pw = body["password"].as_str().unwrap_or("");
            let r = if qcore::dev_mode() {
                json!({"ok":false,"error":"开发者模式已经开着"})
            } else {
                match (&inner.deps.ask_dev, dev_unlock_ok(&inner.deps.cfg.dev.unlock, pw)) {
                    (None, _) | (_, None) => json!({"ok":false,"error":"这台设备不能用口令开开发者模式"}),
                    (_, Some(false)) => {
                        eprintln!("[console] wrong developer password");
                        json!({"ok":false,"error":"口令不对"})
                    }
                    (Some(ask), Some(true)) => {
                        eprintln!("[console] correct developer password, asking on the screen");
                        ask();
                        json!({"ok":true})
                    }
                }
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/dev/lock") => {
            // 关开发者模式（docs/adr/0084 第 2 条）：产品把屏上的那一行拿掉了，在这里关。删开关、重启，不问：关是往安全的方向走。
            let r = if !qcore::dev_mode() {
                json!({"ok":false,"error":"开发者模式没开着"})
            } else {
                match std::fs::remove_file(qcore::DEV_FLAG) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => json!({"ok":false,"error":format!("删不了 {}：{e}", qcore::DEV_FLAG)}),
                    _ => {
                        eprintln!("[console] developer mode turned off in the console, restarting");
                        inner.deps.bus.emit(Event::Reboot);
                        json!({"ok":true})
                    }
                }
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/update/channel") => {
            // 换更新通道（VibePlay ADR 0001 第 2 条）：只在开发者模式下能换，别人只用出厂的通道。
            let body: Value = req.json().unwrap_or(Value::Null);
            let ch = body["channel"].as_str().map(str::trim).unwrap_or("");
            let r = if !qcore::dev_mode() {
                json!({"ok":false,"error":"开发者模式下才能换通道"})
            } else if ch.is_empty() || !ch.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
                json!({"ok":false,"error":"通道名只能有小写字母、数字和 -（比如 beta、stable）"})
            } else {
                match inner.deps.store.set_setting(qcore::config::SETTING_UPDATE_CHANNEL, ch) {
                    Ok(()) => json!({"ok":true,"channel":ch}),
                    Err(e) => json!({"ok":false,"error":why(&inner.deps, &e)}),
                }
            };
            Response::json(r).write(&mut sock).await
        }
        ("GET", "/api/update") | ("POST", "/api/update") => {
            // 自己查更新（ADR 0053 第 5 条）：GET 只查，POST 查到新的就下载、写槽。重启要人点。
            let Some(me) = update_ident(&inner) else {
                return Response::json(json!({"ok":false,"error":"这个镜像没有 [update]，不自己查更新"}))
                    .write(&mut sock)
                    .await;
            };
            let base = inner.deps.cfg.update.url.clone();
            let lang = ui_lang(&inner);
            let install = req.method == "POST";
            let r = match release::fetch(&base, &me).await {
                Err(e) => json!({"ok":false,"error":format!("查不了更新：{}", why(&inner.deps, &e)),"version":me.version,"channel":me.channel}),
                Ok(m) => {
                    let newer = release::newer(&m.version, &me.version);
                    let mut r = json!({
                        "ok": true, "version": me.version, "channel": me.channel,
                        "latest": m.version, "newer": newer, "notes": m.note(&lang), "build": m.build,
                    });
                    if install && newer {
                        match release::install(&base, &m, &inner.deps.bus).await {
                            Ok(msg) => {
                                inner.deps.bus.emit(Event::Notice { source: "升级".into(), text: msg.clone() });
                                r["message"] = json!(msg);
                            }
                            Err(e) => {
                                let msg = format!("升级没成：{}", why(&inner.deps, &e));
                                inner.deps.bus.emit(Event::Notice { source: "升级".into(), text: msg.clone() });
                                r = json!({"ok":false,"error":msg});
                            }
                        }
                    }
                    r
                }
            };
            Response::json(r).write(&mut sock).await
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
            // 升级不念：进度和结果都在屏上的升级页，控制台也回了。念出来没用（2026-10-27 dragon）。
            // 只装比这台新的；镜像没写版本的不装（ADR 0080 第 5 条）。开发者模式下开发的人要退回旧版，什么版本都装。
            let mine = own_version(&inner.deps.cfg);
            let r = match ota::upgrade(&url, &inner.deps.bus, mine, qcore::dev_mode()).await {
                Ok(m) => {
                    // 屏上的升级页靠它换成「写好了」：以前只念不发，屏一直停在「正在升级 · 别断电」（2026-10-26 板子上）。
                    inner.deps.bus.emit(Event::Notice {
                        source: "升级".into(),
                        text: m.clone(),
                    });
                    json!({"ok":true,"message":m,"slot":ota::current_slot()})
                }
                Err(e) => {
                    let m = format!("升级没成：{}", why(&inner.deps, &e));
                    inner.deps.bus.emit(Event::Notice {
                        source: "升级".into(),
                        text: m.clone(),
                    });
                    json!({"ok":false,"error":m})
                }
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/action") => {
            // 手机上点了卡上的动作按钮。
            let body: Value = req.json().unwrap_or(Value::Null);
            let (from, key) = (
                body["from"].as_str().unwrap_or("").to_string(),
                body["key"].as_str().unwrap_or("").to_string(),
            );
            let item = body["item"].as_str().map(str::to_string);
            let card = body["card"].as_str().map(str::to_string);
            if from.is_empty() || key.is_empty() {
                return Response::json(json!({"ok":false,"error":"要 from 和 key"}))
                    .status(400)
                    .write(&mut sock)
                    .await;
            }
            inner.deps.bus.emit(Event::Action { from, key, item, card });
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/call") => {
            // 手机端直接调一个能力（docs/PHONE.md「直接调能力」）：{"tool":"duck.tune","args":{…}}。
            // 交给大脑，大脑交给守门人：权限、问人照旧。要按键的，人在手机端按（/api/key），这里一直等到做完。
            let body: Value = req.json().unwrap_or(Value::Null);
            let name = body["tool"].as_str().unwrap_or("").trim().to_string();
            if name.is_empty() {
                return Response::json(json!({"ok":false,"error":"要 tool"})).status(400).write(&mut sock).await;
            }
            let args = if body["args"].is_object() { body["args"].clone() } else { json!({}) };
            let r = call_tool(&inner.deps, name, args, None).await;
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/halt") => {
            inner.deps.bus.emit(Event::Halt);
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/resume") => {
            inner.deps.bus.emit(Event::Resume);
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/reboot") => {
            inner.deps.bus.emit(Event::Reboot);
            Response::json(json!({"ok":true})).write(&mut sock).await
        }
        ("POST", "/api/language") => {
            // 换设备的语言：{"lang":"zh"|"en"}。只给没屏的设备：有屏的在屏上换，屏和这一页才一致。
            // 页马上换；识别时告诉后端的语言开机才取，所以回 restart。
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = match body["lang"].as_str() {
                _ if inner.deps.cfg.screen.enabled => json!({"ok":false,"error":"这台有屏，在屏上的设置里换语言"}),
                Some(l @ ("zh" | "en")) => match inner.deps.store.set_setting(qcore::config::SETTING_LANGUAGE, l) {
                    Ok(()) => json!({"ok":true,"lang":l,"restart":true}),
                    Err(e) => json!({"ok":false,"error":why(&inner.deps, &e)}),
                },
                _ => json!({"ok":false,"error":"lang 要是 zh 或 en"}),
            };
            Response::json(r).write(&mut sock).await
        }
        ("GET", "/api/settings") => Response::json(settings_json(&inner)).write(&mut sock).await,
        // 所在地（docs/adr/0016）：看、搜地名、设。搜的时候只把人输的几个字发给地名接口。
        ("GET", "/api/place") => Response::json(json!({ "place": qcore::place::current().map(|p| json!({ "label": p.label(), "place": p })) }))
            .write(&mut sock)
            .await,
        ("POST", "/api/place/search") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let q = body["q"].as_str().unwrap_or("").trim().to_string();
            let r = if q.is_empty() {
                json!({ "ok": false, "error": "输个地名" })
            } else {
                match qcore::place::search(&inner.deps.cfg.device.geocode_url, &q).await {
                    Ok(found) => json!({ "ok": true, "found": found.iter().map(|p| json!({ "label": p.label(), "place": p })).collect::<Vec<_>>() }),
                    Err(e) => json!({ "ok": false, "error": why(&inner.deps, &e) }),
                }
            };
            Response::json(r).write(&mut sock).await
        }
        ("POST", "/api/place") => {
            let r = req
                .json()
                .ok()
                .and_then(|v| serde_json::from_value::<qcore::Place>(v).ok())
                .filter(|p| !p.name.trim().is_empty() && (-90.0..=90.0).contains(&p.lat) && (-180.0..=180.0).contains(&p.lon))
                .ok_or_else(|| anyhow::anyhow!("要地名和经纬度"))
                .and_then(|p| qcore::place::save(&inner.deps.store, &p, &format!("console:{}", inner.deps.cfg.user.name), "in the console").map(|_| p));
            Response::json(match r {
                Ok(p) => json!({ "ok": true, "label": p.label() }),
                Err(e) => json!({ "ok": false, "error": why(&inner.deps, &e) }),
            })
            .write(&mut sock)
            .await
        }
        ("GET", "/api/model/usage") => {
            // 模型的账：今天谁用了多少、走的哪个后端、出没出门。
            let rows = inner.deps.store.model_usage_today().unwrap_or_default();
            Response::json(json!({
                "backends": inner.deps.model.backends(),
                "roles": inner.deps.model.roles(),
                "today": rows.iter().map(|(p, b, n, i, o, left)| json!({"principal": p, "backend": b, "calls": n, "input": i, "output": o, "left_device": left})).collect::<Vec<_>>(),
            }))
            .write(&mut sock)
            .await
        }
        ("POST", "/api/settings") => {
            // 能力的设置项（消息发到哪、家在哪个城市……）：只进设备上的记忆，不进配置文件、不进代码。
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = set_setting(&inner, &body);
            Response::json(match r {
                Ok(restart) => json!({"ok":true, "restart": restart}),
                Err(e) => json!({"ok":false,"error":e.to_string()}),
            })
            .write(&mut sock)
            .await
        }
        ("POST", "/api/model") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let r = match apply_model(&inner, &body) {
                Ok(name) => json!({"ok":true,"model":name}),
                Err(e) => json!({"ok":false,"error":why(&inner.deps, &e)}),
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

/// 配网页和它的两个接口：附近的网络、交上要连的 Wi‑Fi。别的路径都给配网页（手机连上热点后会探几个
/// 固定的网址，拿到的不是它们要的，就弹出这一页）。
/// 装开发机推来的包。回状态码和身子：`{"name", "state": "updated" | "installed" | "declined" | "timeout"}`。
/// 只收不要权限的整屏 app：要联网、麦克风这些的，走控制台「装 app」给人看清单。
/// 调一个能力，等它做完：交给大脑，大脑交给守门人，权限、问人照旧。`agent` 有名字时主体是那个外来 agent（ADR 0055）。
pub(crate) async fn call_tool(deps: &Deps, name: String, args: Value, agent: Option<String>) -> Value {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let from = if agent.is_some() { "mcp" } else { "phone" };
    // 先订再发：结果不会比订早到。
    let mut rx = deps.bus.subscribe();
    deps.bus.emit(Event::Call { id, call: qcore::types::ToolCall { id: format!("{from}-{id}"), name, args }, agent });
    let wait = async {
        loop {
            match rx.recv().await {
                Ok(Event::Called { id: got, result }) if got == id => return result,
                Err(RecvError::Closed) => return json!({"ok":false,"error":"设备在关机"}),
                _ => {}
            }
        }
    };
    // 大脑可能正在想别的一轮，守门人等键最多两分钟：给三分钟。
    tokio::time::timeout(std::time::Duration::from_secs(180), wait)
        .await
        .unwrap_or_else(|_| json!({"ok":false,"error":"等了三分钟没做完"}))
}

/// 控制台装 app 的第二步：暂存的包装上、起来。`body`：`stage`，`cancel` 是不装了，`use_layout` 是家用它的版面。
/// 先在屏上问人，和推送一样（ADR 0080 第 9 条）：`dev` 是开发者模式，只问新 app、多要权限的新版；不是就每次都问，
/// 集市不收的也不收。
async fn install_staged(deps: &Deps, dirs: &qcore::apps::AppDirs, market: &qcore::market::Disk, dev: bool, body: &Value) -> Value {
    let stage = body["stage"].as_str().unwrap_or("");
    if body["cancel"].as_bool().unwrap_or(false) {
        qcore::apps::discard(dirs, stage);
        json!({"ok":true})
    } else {
        let app = match qcore::apps::staged(dirs, stage) {
            Ok(a) => a,
            Err(e) => return json!({"ok":false,"error":why(deps, &e)}),
        };
        if let Err(e) = outside_dev(dev, std::path::Path::new(&app.dir)) {
            qcore::apps::discard(dirs, stage);
            return json!({"ok":false,"error":why(deps, &e)});
        }
        if let Some(state) = ask_new(deps.ask_install.clone(), dirs, market, &app, !dev).await {
            qcore::apps::discard(dirs, stage);
            let error = if state == "timeout" { "设备屏上没人按：没装" } else { "设备屏上选了不安装" };
            return json!({"ok":false,"state":state,"error":error});
        }
        // 装之前在用的家：不用它的版面时把这个定住。
        let before = qcore::layout::Layout::current(Some(&deps.store), deps.cfg.screen.layout.as_ref(), dirs);
        match qcore::apps::commit(dirs, stage) {
            // 装完立刻起：能力和人格当场登记，不用重启。
            Ok(a) => {
                left_market(market, &a.name);
                match deps.apps.start_dir(std::path::Path::new(&a.dir)).await {
                    Ok(_) => {
                        if let Some(first) = a.layouts.first() {
                            let use_it = body["use_layout"].as_bool().unwrap_or(before.is_none());
                            if let Err(e) = qcore::layout::Layout::after_install(&deps.store, &a.name, first, use_it, before.as_ref()) {
                                eprintln!("[console] cannot save the layout: {e:#}");
                            }
                        }
                        deps.presence_say(&format!("装好了{}，现在就能用。", a.title));
                        json!({"ok":true,"app":a})
                    }
                    Err(e) => json!({"ok":false,"error":format!("装进去了，起不来：{}", why(deps, &e))}),
                }
            }
            Err(e) => json!({"ok":false,"error":why(deps, &e)}),
        }
    }
}

/// 电脑上装来的 app 要问的先在屏上问人，人按了才装（ADR 0034、ADR 0080 第 9 条）。`always`（不在开发者模式）：每次都问。
/// 开发者模式下问新 app、多要了权限的新版，换掉集市装的、预装的（[`qcore::apps::install_ask`]）。回 None 是可以装；
/// 不装回原因：`declined` 是人选了不装（没有屏也算），`timeout` 是没人按。
async fn ask_new(ask: Option<AskInstall>, dirs: &qcore::apps::AppDirs, market: &qcore::market::Disk, app: &qcore::apps::Installed, always: bool) -> Option<&'static str> {
    let records = market.records();
    let q = qcore::apps::install_ask(dirs, |n| records.contains_key(n), app, always)?;
    let yes = match ask {
        Some(f) => tokio::task::spawn_blocking(move || f(&q)).await.ok().flatten(),
        // 没有屏的设备没法问：不装。
        None => Some(false),
    };
    match yes {
        Some(true) => None,
        Some(false) => Some("declined"),
        None => Some("timeout"),
    }
}

/// 在屏上问人装不装：回 None 是没人按。
pub type AskInstall = Arc<dyn Fn(&qcore::apps::InstallAsk) -> Option<bool> + Send + Sync>;

/// 不在开发者模式时，从电脑装的 app 和集市装的守一样的规矩：集市不收的不装（ADR 0080 第 9 条）。
/// 后装的 app 写了 background、lan_probe、sense 也不算，那由运行时管（`qcore::config`）。
fn outside_dev(dev: bool, dir: &std::path::Path) -> Result<()> {
    if dev {
        return Ok(());
    }
    let m = qcore::config::AppManifest::load(dir).context("包里的清单读不了")?;
    market::refused(&m).context("不在开发者模式")
}

/// 换掉了集市装的 app：它不再是集市的了。去掉记录，集市不再自动换它（ADR 0080 第 9 条）。
fn left_market(market: &qcore::market::Disk, name: &str) {
    if market.records().contains_key(name) {
        if let Err(e) = market.set_record(name, None) {
            eprintln!("[console] cannot remove the market record of {name}: {e:#}");
        }
    }
}

/// 装云上编出来的包（`qing.build`，ADR 0063）：和 `/api/apps/push` 同一条路，
/// 只是本机码由设备从包里的 `.wasm` 编，和集市一样（ADR 0039）。回 `{name, state}`。
pub async fn install_built(deps: &qdb::PushDeps, bytes: &[u8]) -> anyhow::Result<Value> {
    match push_app_with(deps, bytes, true).await {
        (200, v) => Ok(v),
        (_, v) => anyhow::bail!("{}", v["error"].as_str().unwrap_or("装不上")),
    }
}

pub(crate) async fn push_app(deps: &qdb::PushDeps, bytes: &[u8]) -> (u16, Value) {
    push_app_with(deps, bytes, false).await
}

/// `cloud`：云上编出来的包。只差在日志里怎么说：本机码都由设备从 `.wasm` 编。
async fn push_app_with(deps: &qdb::PushDeps, bytes: &[u8], cloud: bool) -> (u16, Value) {
    let dirs = qcore::apps::AppDirs::default();
    let market = qcore::market::Disk::default();
    // 包里的 .cwasm 暂存时就删了：两条路都由设备从 .wasm 编（ADR 0034 第 9 条）。
    let staged = qcore::apps::stage_tgz(&dirs, bytes);
    let s = match staged {
        Ok(s) => s,
        Err(e) => return (400, json!({"error": qcore::said::zh(&e)})),
    };
    let a = &s.app;
    if !qcore::apps::plain_full(&s) {
        qcore::apps::discard(&dirs, &s.id);
        return (400, json!({"error": "推的只能是不要权限的整屏 app。别的在控制台「装 app」里装"}));
    }
    // 先编好再问人：.wasm 坏了当场说。
    {
        let dir = std::path::PathBuf::from(&s.path);
        let built = async {
            let m = qcore::config::AppManifest::load(&dir).context("包里的清单读不了")?;
            let spec = qcore::apps::installed_process(&m, &dir)?;
            let src = spec.wasm_source().context("包里没有 .wasm")?;
            let cwasm = std::path::PathBuf::from(&spec.command);
            tokio::task::spawn_blocking(move || qmcp::wasm::compile(&src, &cwasm)).await.context("编的线程没了")?
        };
        if let Err(e) = built.await {
            qcore::apps::discard(&dirs, &s.id);
            return (400, json!({"error": format!("本机码编不出来：{}", qcore::said::zh(&e))}));
        }
    }
    let name = a.name.clone();
    let known = qcore::apps::installed(&dirs).iter().any(|i| i.name == name);
    // 屏按自己的语言挑名字（清单的 title_zh、title_en）。
    // 不在开发者模式时每次都问（ADR 0080 第 9 条）。
    if let Some(state) = ask_new(deps.ask_install.clone(), &dirs, &market, a, !qcore::dev_mode()).await {
        qcore::apps::discard(&dirs, &s.id);
        return (200, json!({"name": name, "state": state}));
    }
    // 旧的停掉再换：屏上开着它的话，下面打开时换成新的。存档在数据目录里，不动。
    deps.apps.stop(&name);
    let r = match qcore::apps::commit(&dirs, &s.id) {
        Ok(i) => {
            // 记下是推送装的：卡上同名的包以后可以换它。
            let _ = std::fs::write(std::path::Path::new(&i.dir).join(qcore::apps::PUSH_MARK), "");
            left_market(&market, &name);
            deps.apps.start_dir(std::path::Path::new(&i.dir)).await.map(|_| ())
        }
        Err(e) => Err(e),
    };
    if let Err(e) = r {
        return (500, json!({"error": format!("装进去了，起不来：{}", qcore::said::zh(&e))}));
    }
    if let Some(open) = deps.full.clone() {
        open(&name);
    }
    eprintln!("[console] {} {name} ({} bytes), {}", if cloud { "cloud build" } else { "pushed from the development computer" }, bytes.len(), if known { "replaced" } else { "new install" });
    (200, json!({"name": name, "state": if known { "updated" } else { "installed" }}))
}

async fn setup(inner: &Inner, req: &Request, path: &str, sock: &mut tokio::net::TcpStream) -> Result<()> {
    match (req.method.as_str(), path) {
        ("GET", "/api/setup") => {
            let nearby: Vec<Value> = qnet::ap::nearby().into_iter().map(|n| json!({"ssid": n.ssid, "signal_dbm": n.signal_dbm})).collect();
            let mdns = &inner.deps.cfg.net.mdns;
            let local = (!mdns.is_empty()).then(|| format!("http://{mdns}.local/"));
            Response::json(json!({"nearby": nearby, "local": local, "need_code": need_code(inner)})).write(sock).await
        }
        ("POST", "/api/setup") => {
            let body: Value = req.json().unwrap_or(Value::Null);
            let ssid = body["ssid"].as_str().unwrap_or("").trim().to_string();
            let psk = body["psk"].as_str().unwrap_or("").to_string();
            let code = body["code"].as_str().unwrap_or("").trim().to_string();
            let error = if ssid.is_empty() {
                Some("没有 Wi‑Fi 的名字")
            } else if !(8..=63).contains(&psk.len()) {
                Some("口令要 8 到 63 个字符")
            } else if code.is_empty() && need_code(inner) {
                Some("设一个控制台口令")
            } else if let Some(Err(e)) = (!code.is_empty()).then(|| check_code(&code)) {
                Some(e)
            } else if !code.is_empty() && inner.deps.store.set_setting(SETTING_CODE, &code).is_err() {
                Some("控制台口令存不下")
            } else if !qnet::ap::submit(qnet::WifiCfg { ssid, psk }) {
                Some("热点已经不等了")
            } else {
                None
            };
            match error {
                None => {
                    if !code.is_empty() {
                        *inner.code.lock().unwrap() = code;
                    }
                    Response::json(json!({"ok": true})).write(sock).await
                }
                Some(e) => Response::json(json!({"ok": false, "error": e})).status(400).write(sock).await,
            }
        }
        _ => Response::html(&page::setup(&ui_lang(inner))).write(sock).await,
    }
}

/// 配网页上要不要人设控制台命令词：没屏又没人设过，开机随机的命令词谁也看不到。
fn need_code(inner: &Inner) -> bool {
    let set = inner.deps.store.setting(SETTING_CODE).ok().flatten().is_some_and(|c| !c.is_empty());
    !set && inner.deps.cfg.console.code.trim().is_empty() && !inner.deps.cfg.screen.enabled
}

/// 收一个传给 app 的文件（ADR 0061）：请求头后面跟着到的那段在 `req.body`，剩下的 `req.rest` 字节从连接上边读边写盘。
/// 不收的（app 没装、没声明这种文件、放不下）在读之前就回掉。回 app 读它用的 key 和大小。
async fn receive_file(req: &Request, sock: &mut tokio::net::TcpStream, app: &str, name: &str) -> anyhow::Result<(String, u64)> {
    use tokio::io::AsyncReadExt;
    let dirs = qcore::apps::AppDirs::default();
    let Some(inst) = qcore::apps::installed(&dirs).into_iter().find(|a| a.name == app) else {
        anyhow::bail!("没有这个 app：{app}");
    };
    if !inst.accepts(name) {
        anyhow::bail!("{} 不收这种文件{}", inst.title, if inst.files.is_empty() { String::new() } else { format!("（它收 {}）", inst.files.join("、")) });
    }
    let mut up = qmcp::client::Upload::begin(app, name, (req.body.len() + req.rest) as u64)?;
    up.write(&req.body)?;
    let mut left = req.rest;
    let mut buf = vec![0u8; 64 * 1024];
    while left > 0 {
        let want = left.min(buf.len());
        // 对面两分钟一个字节都不来，算断了：不让一条挂着的连接占着半个文件。
        let n = tokio::time::timeout(Duration::from_secs(120), sock.read(&mut buf[..want])).await.map_err(|_| anyhow::anyhow!("传到一半没动静了"))??;
        if n == 0 {
            anyhow::bail!("传到一半断了");
        }
        up.write(&buf[..n])?;
        left -= n;
    }
    up.finish()
}

/// 查询串里的 %XX 换回字节（文件名可以是中文）。不是合法 UTF‑8 的回空串。
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// 请 qinit 马上把日志存到盘上，等它存完，最多五秒（qinit 的 `SAVE_LOG_FILE`）。
fn save_log_now() {
    const FILE: &str = "/run/qing.save-log";
    if std::fs::write(FILE, "").is_err() {
        return;
    }
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if !std::path::Path::new(FILE).exists() {
            return;
        }
    }
    eprintln!("[console] the log was not saved before the suspend");
}

fn authorized(inner: &Inner, req: &Request, ip: std::net::IpAddr) -> bool {
    // MCP 的客户端多半只会带 Authorization：`Bearer <口令>` 也认。
    let given = req
        .header("x-qing-code")
        .map(|h| h.trim().to_string())
        .or_else(|| req.header("authorization").and_then(|h| h.trim().strip_prefix("Bearer ").map(|c| c.trim().to_string())))
        .or_else(|| {
            req.header("cookie").and_then(|c| {
                c.split(';')
                    .find_map(|kv| kv.trim().strip_prefix("qing=").map(str::to_string))
            })
        });
    let Some(given) = given else { return false };
    let mut lock = inner.lock.lock().unwrap();
    let now = Instant::now();
    if lock.locked(ip, now) {
        return false;
    }
    if same_code(&given, &inner.code.lock().unwrap()) {
        lock.ok(ip);
        true
    } else {
        lock.fail(ip, now);
        false
    }
}

/// 这台现在是哪一版：镜像的 `[update] version`。没写是 `None`：QingOS 自己的版本号（Cargo.toml）不随包变，不能拿来比。
fn own_version(cfg: &Config) -> Option<&str> {
    Some(cfg.update.version.trim()).filter(|v| !v.is_empty())
}

/// 设备现在的语言：屏上设置里改过的（存在 store）盖过 qing.toml。屏上一改，控制台下次取状态就跟着变。
fn ui_lang(inner: &Inner) -> String {
    lang(&inner.deps)
}

fn lang(deps: &Deps) -> String {
    deps.store
        .setting(qcore::config::SETTING_LANGUAGE)
        .ok()
        .flatten()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| deps.cfg.device.language.clone())
}

/// 给控制台页看的错误：照界面的语言。日志里另写英文。
fn why(deps: &Deps, e: &anyhow::Error) -> String {
    qcore::said::pick(e, lang(deps).starts_with("en"))
}

/// 这台设备是谁（`[update]`），通道用设置里换过的。
fn update_ident(inner: &Inner) -> Option<release::Ident> {
    release::Ident::current(&inner.deps.cfg.update, &inner.deps.store, qcore::dev_mode())
}

fn state(inner: &Inner) -> Value {
    let cfg = &inner.deps.cfg;
    let live = inner.live.lock().unwrap();
    let net = qnet::current().map(|i| i.to_string());
    let has_key = cfg.model.api_key().is_ok();
    json!({
        "device": cfg.device.name,
        "version": qcore::VERSION,
        // 产品版本和两个仓库的提交（ADR 0053 第 2 条）：人看的是这个。没有 [update] 的镜像是空的。
        "product_version": cfg.update.version,
        "build": cfg.update.build,
        "user": cfg.user.name,
        // 页用哪种语言：`zh` 或 `en`（page::ui_lang）。屏上换了语言，页取状态时跟着换。
        "lang": page::ui_lang(&ui_lang(inner)),
        // 有屏的设备在屏上换语言，页上只显示；没屏的在页上换（/api/language）。
        "screen": cfg.screen.enabled,
        // 开发者模式开着时，页上多一栏开发者用的（看屏、点屏、试音）。
        "dev": qcore::dev_mode(),
        // 能用开发者口令开（docs/adr/0084 第 3 条）：页上给输口令的那一行。
        "dev_unlock": !qcore::dev_mode() && inner.deps.ask_dev.is_some() && !inner.deps.cfg.dev.unlock.is_empty(),
        // 这个镜像自己查更新（有 [update]）时，页上给「查更新」。
        "update": update_ident(inner).map(|me| json!({"version": me.version, "channel": me.channel})),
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
        "time": qnet::sntp::status(),
        // 上面两样是中文的一句话，给老的手机端。页按自己的语言拼下面这两份。
        "net_info": qnet::current().map(|i| json!({
            "ifname": i.ifname, "ip": i.ip.to_string(), "prefix": u32::from(i.mask).count_ones(),
            "gateway": i.gateway.map(|g| g.to_string()), "dns": i.dns.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
        })),
        "clock": qnet::sntp::last().map(|t| json!({"server": t.server, "offset_secs": t.offset_secs, "set": t.clock_set})),
        "audio": cfg.audio.enabled,
        // 声卡开没开（音频进程说的）、Wi‑Fi 信号多强：手机「部件」里系统那几张卡看它。
        "sound_card": qmcp::audio::status(),
        "signal_dbm": qnet::signal_dbm(),
        "bridge": inner.deps.bridge,
        "keys": cfg.console.keys,
        "slot": ota::current_slot(),
        "esp": std::path::Path::new("/boot/efi/loader/entries").is_dir(),
        "procs": proc_infos(inner),
        "capabilities": cfg.capabilities.iter().map(|c| json!({"name":c.name,"network":c.network,"memory_mb":c.memory_mb})).collect::<Vec<_>>(),
    })
}

/// 换模型：先把 key 写进文件（有的话），再按新配置造一个模型，成了才换上、才记下来。
/// 带 `roles`（比如 `["listen"]`）就把这些角色绑到这个后端：识别、合成的后端地址不进仓库，绑定也在设备上做。
fn apply_model(inner: &Inner, body: &Value) -> Result<String> {
    // 不带 name 就是 main。屏上改的也走 ModelService 这一条。
    let pick = |k: &str| body[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let name = inner.deps.model.save_backend(qcore::model::BackendEdit {
        name: pick("name").unwrap_or_else(|| "main".into()),
        backend: pick("backend").unwrap_or_default(),
        model: pick("model").unwrap_or_default(),
        base_url: pick("base_url").unwrap_or_default(),
        key: pick("key"),
        voice: pick("voice"),
    })?;
    for role in body["roles"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        inner.deps.model.bind_role(role, vec![name.clone()])?;
    }
    Ok(name)
}

/// 进程清单：跑着的 app 加上别的进程（音频）。
fn proc_infos(inner: &Inner) -> Vec<ProcInfo> {
    let mut v: Vec<ProcInfo> = inner
        .deps
        .apps
        .running()
        .iter()
        .map(|p| ProcInfo { kind: "app", name: p.name.clone(), pid: p.pid, isolated: p.isolated, network: p.network })
        .collect();
    v.extend(inner.deps.procs.iter().cloned());
    v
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
    // 屏转几度用：屏上设置页存的，盖过 qing.toml。
    // 控制台命令词：人在配网页上设的，盖过 qing.toml。
    if let Some(v) = store.setting(SETTING_CODE).ok().flatten().filter(|v| check_code(v).is_ok()) {
        cfg.console.code = v;
    }
    // 界面的语言：屏上设置页存的，盖过 qing.toml。
    if let Some(v) = store.setting(qcore::config::SETTING_LANGUAGE).ok().flatten().filter(|v| !v.trim().is_empty()) {
        cfg.device.language = v;
    }
    if let Ok(Some(v)) = store.setting("screen.rotate") {
        if let Ok(n) = v.parse::<u32>() {
            cfg.screen.rotate = n;
        }
    }
    // 音频进程用哪块声卡：控制台 /api/audio 存的，盖过 qing.toml。接扩展坞上的 USB 声卡时用。空着就照 qing.toml。
    for (k, slot) in [("audio.alsa", &mut cfg.audio.alsa), ("audio.capture", &mut cfg.audio.capture)] {
        if let Ok(Some(v)) = store.setting(k) {
            if !v.is_empty() {
                *slot = Some(v);
            }
        }
    }
    if let Ok(Some(v)) = store.setting("audio.mixer") {
        if let Ok(m) = serde_json::from_str::<Vec<String>>(&v) {
            cfg.audio.mixer = m;
        }
    }
    // 麦克风调的几样：控制台 /api/audio 存的，盖过 qing.toml。调麦克风不用重出镜像。
    if let Some(v) = store.setting("audio.capture_mixer").ok().flatten().and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok()) {
        cfg.audio.capture_mixer = v;
    }
    if let Some(v) = store.setting("audio.gain_db").ok().flatten().and_then(|v| v.parse::<f32>().ok()) {
        cfg.audio.gain_db = v;
    }
    if let Some(v) = store.setting("audio.threshold").ok().flatten().and_then(|v| v.parse::<f32>().ok()) {
        cfg.audio.threshold = Some(v);
    }
    if let Some(v) = store.setting("audio.silence_secs").ok().flatten().and_then(|v| v.parse::<f32>().ok()) {
        cfg.audio.silence_secs = Some(v);
    }
    if let Some(v) = store.setting("audio.volume").ok().flatten().and_then(|v| v.parse::<u32>().ok()) {
        cfg.audio.volume = v.min(100);
    }
    // 能力的设置项：`cap.<进程>.<环境变量>`。给那个能力进程当环境变量；开发机上能力在核心进程里跑，就设给自己。
    for (key, val) in store.settings_with_prefix("cap.").unwrap_or_default() {
        let Some(rest) = key.strip_prefix("cap.") else {
            continue;
        };
        let Some((proc_name, env)) = rest.split_once('.') else {
            continue;
        };
        if val.is_empty() {
            continue;
        }
        match cfg.capabilities.iter_mut().find(|c| c.name == proc_name) {
            Some(c) => {
                c.env.insert(env.to_string(), val);
            }
            None => std::env::set_var(env, val),
        }
    }
}

/// 设置项里标了 secret 的值（状态盘里的 + 环境变量里的）：出门前要替掉。
pub fn secret_values(specs: &[ToolSpec], store: &Store) -> Vec<String> {
    let mut out = Vec::new();
    for spec in specs {
        let proc_name = proc_of(&spec.name);
        for st in spec.settings.iter().filter(|s| s.kind == "secret") {
            if let Ok(Some(v)) = store.setting(&format!("cap.{proc_name}.{}", st.key)) {
                out.push(v);
            }
            if let Ok(v) = std::env::var(&st.key) {
                out.push(v);
            }
        }
    }
    out.retain(|v| !v.trim().is_empty());
    out
}

/// 一个能力的进程名：约定工具叫 `<进程>.<动作>`（`message.send` 归 `message` 进程）。
fn proc_of(spec_name: &str) -> &str {
    spec_name.split('.').next().unwrap_or(spec_name)
}

/// 设置项按能力分组；密钥不回显，只说有没有。
fn settings_json(inner: &Inner) -> Value {
    let store = &inner.deps.store;
    let cfg = &inner.deps.cfg;
    let mut groups: Vec<Value> = Vec::new();
    for spec in &inner.deps.specs {
        if spec.settings.is_empty() {
            continue;
        }
        let proc_name = proc_of(&spec.name);
        let items: Vec<Value> = spec
            .settings
            .iter()
            .map(|st| {
                let stored = store
                    .setting(&format!("cap.{proc_name}.{}", st.key))
                    .ok()
                    .flatten();
                let from_cfg = cfg
                    .capabilities
                    .iter()
                    .find(|c| c.name == proc_name)
                    .and_then(|c| c.env.get(&st.key).cloned());
                let from_env = std::env::var(&st.key).ok();
                let value = stored.or(from_cfg).or(from_env).filter(|v| !v.is_empty());
                json!({
                    "key": st.key,
                    "label": st.label,
                    "kind": st.kind,
                    "choices": st.choices,
                    "hint": st.hint,
                    "set": value.is_some(),
                    "value": if st.kind == "secret" { Value::Null } else { json!(value) },
                })
            })
            .collect();
        groups.push(json!({ "capability": spec.name, "process": proc_name, "description": spec.description, "items": items }));
    }
    json!(groups)
}

/// 存音频进程用哪块声卡（`audio.alsa`、`audio.capture`、`audio.mixer`）。设备写 `card,dev` 或 auto；空值 = 照 qing.toml。
/// 也存麦克风调的几样（`audio.gain_db`、`audio.threshold`、`audio.silence_secs`、`audio.capture_mixer`）：回一个事件，给音频进程马上用。
fn set_audio(store: &qcore::store::Store, body: &Value) -> Result<Option<Event>> {
    if body["reset"].as_bool() == Some(true) {
        for k in ["audio.alsa", "audio.capture", "audio.mixer", "audio.gain_db", "audio.threshold", "audio.silence_secs", "audio.capture_mixer"] {
            store.set_setting(k, "")?;
        }
        return Ok(None);
    }
    let gain_db = match &body["gain_db"] {
        Value::Null => None,
        v => Some(v.as_f64().filter(|d| (-20.0..=60.0).contains(d)).ok_or_else(|| anyhow::anyhow!("gain_db 是 -20 到 60 的数"))? as f32),
    };
    let threshold = match &body["threshold"] {
        Value::Null => None,
        v => Some(v.as_f64().filter(|t| *t > 0.0 && *t < 1.0).ok_or_else(|| anyhow::anyhow!("threshold 是 0 到 1 之间的数"))? as f32),
    };
    let silence_secs = match &body["silence_secs"] {
        Value::Null => None,
        v => Some(v.as_f64().filter(|s| *s > 0.0 && *s <= 3.0).ok_or_else(|| anyhow::anyhow!("silence_secs 是 0 到 3 秒"))? as f32),
    };
    let capture_mixer = match &body["capture_mixer"] {
        Value::Null => None,
        Value::Array(a) => Some(a.iter().map(|v| v.as_str().filter(|s| s.contains('=')).map(str::to_string).ok_or_else(|| anyhow::anyhow!("capture_mixer 是一串 名字=值"))).collect::<Result<Vec<_>>>()?),
        _ => anyhow::bail!("capture_mixer 是一串 名字=值"),
    };
    let device = |k: &str| -> Result<Option<String>> {
        match body.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => {
                let s = v.as_str().map(str::trim).unwrap_or("");
                // 卡可以写号或名字（qatom,0）：卡号每次开机可能变，名字不变。
                let card_ok = |c: &str| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
                let ok = s.is_empty() || s == "auto" || s.split_once(',').is_some_and(|(c, d)| card_ok(c) && d.parse::<u32>().is_ok());
                if !ok {
                    anyhow::bail!("{k} 要写 card,dev（比如 qatom,0 或 1,0）或 auto");
                }
                Ok(Some(s.to_string()))
            }
        }
    };
    let (alsa, capture) = (device("alsa")?, device("capture")?);
    let mixer = match body.get("mixer") {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => Some(a.iter().map(|v| v.as_str().map(str::to_string).ok_or_else(|| anyhow::anyhow!("mixer 是一串 名字=值"))).collect::<Result<Vec<_>>>()?),
        Some(_) => anyhow::bail!("mixer 是一串 名字=值"),
    };
    if let Some(v) = alsa {
        store.set_setting("audio.alsa", &v)?;
    }
    if let Some(v) = capture {
        store.set_setting("audio.capture", &v)?;
    }
    if let Some(m) = mixer {
        store.set_setting("audio.mixer", &serde_json::to_string(&m)?)?;
    }
    if let Some(d) = gain_db {
        store.set_setting("audio.gain_db", &d.to_string())?;
    }
    if let Some(t) = threshold {
        store.set_setting("audio.threshold", &t.to_string())?;
    }
    if let Some(s) = silence_secs {
        store.set_setting("audio.silence_secs", &s.to_string())?;
    }
    if let Some(m) = &capture_mixer {
        store.set_setting("audio.capture_mixer", &serde_json::to_string(m)?)?;
    }
    Ok((gain_db.is_some() || threshold.is_some() || silence_secs.is_some() || capture_mixer.is_some()).then_some(Event::MicTune { gain_db, threshold, silence_secs, capture_mixer }))
}

/// 存一个设置项。返回要不要重启才生效（能力在单独的进程里跑的时候）。
fn set_setting(inner: &Inner, body: &Value) -> Result<bool> {
    let proc_name = body["process"].as_str().map(str::trim).unwrap_or("");
    let key = body["key"].as_str().map(str::trim).unwrap_or("");
    let value = body["value"].as_str().map(str::trim).unwrap_or("");
    // 只收能力声明过的项，别的键一律不认。
    let spec = inner
        .deps
        .specs
        .iter()
        .find(|s| proc_of(&s.name) == proc_name && s.settings.iter().any(|st| st.key == key))
        .ok_or_else(|| anyhow::anyhow!("没有这个设置项"))?;
    let st = spec.settings.iter().find(|st| st.key == key).unwrap();
    if st.kind == "choice" && !st.choices.iter().any(|c| c == value) {
        anyhow::bail!("只能选：{}", st.choices.join(" / "));
    }
    if st.kind == "secret" && !value.is_empty() && value.len() < 8 {
        anyhow::bail!("太短了");
    }
    inner
        .deps
        .store
        .set_setting(&format!("cap.{proc_name}.{key}"), value)?;
    let running = inner.deps.apps.names().iter().any(|p| *p == proc_name);
    if !running {
        // 开发机：能力就在这个进程里，环境变量改了马上生效。
        if value.is_empty() {
            std::env::remove_var(key);
        } else {
            std::env::set_var(key, value);
        }
    }
    Ok(running)
}

/// 推给页面的图最多多大（base64 的字数）。小图（照片 app 的长边 400）在里面，页面直接画；
/// 门口摄像头那种大图不推，免得页面的连接被它堵住。
const PAGE_IMAGE_MAX: usize = 256 * 1024;

/// 给页面的卡：小图带着数据，大图不带。
fn card_json(c: &qcore::Card) -> Value {
    let mut v = serde_json::to_value(c).unwrap_or(Value::Null);
    if v.get("kind").and_then(|k| k.as_str()) == Some("image") && v["data"].as_str().is_none_or(|d| d.len() > PAGE_IMAGE_MAX) {
        v["data"] = Value::Null;
    }
    v
}

/// 记进最近六十件事里的那一份：图的数据都不留，页面重开时只画标题和说明。
fn without_image(mut v: Value) -> Value {
    if v["card"]["kind"].as_str() == Some("image") {
        v["card"]["data"] = Value::Null;
    }
    v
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

/// 这次开机的编号（内核给的，每次开机都不一样）。
fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string()
}

/// 断电睡的检查走到哪了。睡以前要落到卡上：醒不过来时只剩它。
fn note_check(v: Value) {
    if let Err(e) = qcore::write_atomic(std::path::Path::new(qcore::power_off_sleep::CHECK), v.to_string().as_bytes(), None) {
        eprintln!("[console] cannot save the power-off sleep check: {e}");
    }
}

/// 接上为休眠断开的无线网卡。
fn qnet_radio_on(radio: bool) {
    #[cfg(target_os = "linux")]
    if radio {
        qnet::radio::on();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = radio;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 小图推给页面，大图不推；最近的事里都不留图。
    #[test]
    fn small_images_reach_the_page() {
        let small = qcore::Card::image("t", "image/png", &[7u8; 1000], None, "s");
        let big = qcore::Card::image("t", "image/png", &vec![7u8; 300 * 1024], None, "s");
        assert!(card_json(&small)["data"].is_string());
        assert!(card_json(&big)["data"].is_null());
        let ev = event_json(&Event::Card(small)).unwrap();
        assert!(ev["card"]["data"].is_string());
        assert!(without_image(ev)["card"]["data"].is_null());
    }

    /// 控制台调麦克风：回一个事件给音频进程马上用，也存下来开机叠上；写错的不收；只调麦克风不用重启。
    #[test]
    fn mic_tune_is_live_and_saved() {
        let store = qcore::store::Store::in_memory().unwrap();
        let ev = set_audio(&store, &json!({"gain_db": 40, "capture_mixer": ["Mic Capture Volume=6144"]})).unwrap();
        assert!(matches!(ev, Some(Event::MicTune { gain_db: Some(g), threshold: None, silence_secs: None, capture_mixer: Some(ref m) }) if g == 40.0 && m.len() == 1));
        set_audio(&store, &json!({"threshold": 0.01, "silence_secs": 0.9})).unwrap();
        let mut cfg = Config::default();
        overlay_settings(&mut cfg, &store);
        assert_eq!((cfg.audio.gain_db, cfg.audio.threshold, cfg.audio.silence_secs), (40.0, Some(0.01), Some(0.9)));
        assert!(set_audio(&store, &json!({"silence_secs": 5})).is_err());
        assert_eq!(cfg.audio.capture_mixer, vec!["Mic Capture Volume=6144".to_string()]);
        assert!(set_audio(&store, &json!({"gain_db": 90})).is_err());
        assert!(set_audio(&store, &json!({"threshold": 2})).is_err());
        assert!(set_audio(&store, &json!({"capture_mixer": ["没有等号"]})).is_err());
        assert!(set_audio(&store, &json!({"alsa": "1,0"})).unwrap().is_none(), "换声卡不发事件，要重启");
    }

    /// 控制台换声卡：存下来，开机叠到配置上；写错的不收；reset 回到 qing.toml。
    #[test]
    fn audio_device_settings_overlay_the_config() {
        let store = qcore::store::Store::in_memory().unwrap();
        let board = || {
            let mut c = Config::default();
            c.audio.alsa = Some("0,1".into());
            c.audio.mixer = vec!["HPHL Switch=1".into()];
            c
        };
        set_audio(&store, &json!({"alsa": "1,0", "capture": "1,0", "mixer": []})).unwrap();
        let mut cfg = board();
        overlay_settings(&mut cfg, &store);
        assert_eq!((cfg.audio.alsa.as_deref(), cfg.audio.capture.as_deref()), (Some("1,0"), Some("1,0")));
        assert!(cfg.audio.mixer.is_empty(), "USB 声卡不要板载声卡的混音器控件");

        assert!(set_audio(&store, &json!({"alsa": "hw:1"})).is_err());
        assert!(set_audio(&store, &json!({"mixer": "x"})).is_err());

        set_audio(&store, &json!({"reset": true})).unwrap();
        let mut cfg = board();
        overlay_settings(&mut cfg, &store);
        assert_eq!((cfg.audio.alsa.as_deref(), cfg.audio.capture.as_deref()), (Some("0,1"), None));
        assert_eq!(cfg.audio.mixer, vec!["HPHL Switch=1".to_string()]);
    }

    #[test]
    fn own_console_code_overrides_config() {
        assert!(check_code("4821").is_ok() && check_code("12345678").is_ok());
        assert!(check_code("123").is_err() && check_code("123456789").is_err() && check_code("12a4").is_err());
        let store = qcore::store::Store::in_memory().unwrap();
        let mut cfg = Config::default();
        cfg.console.code = "1111".into();
        overlay_settings(&mut cfg, &store);
        assert_eq!(cfg.console.code, "1111", "没设过就用 qing.toml 的");
        store.set_setting(SETTING_CODE, "4821").unwrap();
        overlay_settings(&mut cfg, &store);
        assert_eq!(cfg.console.code, "4821");
    }

    /// 测试里没有集市装的 app。
    fn no_market() -> qcore::market::Disk {
        qcore::market::Disk { dir: std::env::temp_dir().join("qconsole-no-market") }
    }

    fn deps(default_on: bool, store: Arc<Store>) -> Deps {
        let mut cfg = Config::default();
        cfg.console.listen = "127.0.0.1:0".into();
        cfg.console.default_on = default_on;
        let bus = Bus::new();
        let model: Arc<dyn qcore::model::Model> = Arc::new(qcore::model::mock::MockModel);
        Deps {
            model: ModelService::new(&cfg, model, None),
            apps: qmcp::Apps::new(qcore::Registry::new(), Arc::new(std::sync::RwLock::new(Vec::new())), bus.clone()),
            cfg,
            bus,
            keys: None,
            store,
            procs: Vec::new(),
            bridge: None,
            specs: Vec::new(),
            sense: None,
            screen: None,
            touch: None,
            type_text: None,
            full: None,
            lid: None,
            battery: None,
            nearby_peer: None,
            ask_install: None,
            ask_dev: None,
            qdb_tools: Vec::new(),
        }
    }

    /// 开发者口令（docs/adr/0084 第 3 条）：配置写 sha256 的哈希，对上才算；没配、写法不对都不能用。
    #[test]
    fn dev_unlock_checks_the_sha256() {
        use sha2::Digest;
        let real = format!("sha256:{}", ota::hex(&sha2::Sha256::digest(b"correct horse")));
        assert_eq!(dev_unlock_ok(&real, "correct horse"), Some(true));
        assert_eq!(dev_unlock_ok(&real.to_uppercase().replace("SHA256:", "sha256:"), "correct horse"), Some(true));
        assert_eq!(dev_unlock_ok(&real, "correct horsE"), Some(false));
        assert_eq!(dev_unlock_ok(&real, ""), Some(false));
        assert_eq!(dev_unlock_ok("", "x"), None);
        assert_eq!(dev_unlock_ok("md5:abc", "x"), None);
        assert_eq!(dev_unlock_ok("sha256:abc", "x"), None);
    }

    /// 发一个请求，回状态码。连不上是 None。
    async fn status(addr: &str, req: &str) -> Option<u16> {
        use tokio::io::AsyncReadExt;
        let mut s = tokio::net::TcpStream::connect(addr).await.ok()?;
        s.write_all(req.as_bytes()).await.ok()?;
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.ok()?;
        String::from_utf8_lossy(&out).split_whitespace().nth(1)?.parse().ok()
    }

    #[tokio::test]
    async fn console_off_by_default_does_not_listen_until_switched_on_and_stays_as_saved() {
        let store = Arc::new(Store::in_memory().unwrap());
        let c = Console::start(deps(false, store.clone())).await.unwrap();
        assert!(!c.is_on() && c.addr().is_none(), "default_on = false：开机不监听");
        assert_eq!(c.code.len(), 6);

        c.set_on(true).unwrap();
        let addr = c.addr().expect("开了就监听");
        assert_eq!(status(&addr, "GET / HTTP/1.1\r\n\r\n").await, Some(200));
        let auth = format!("GET /api/state HTTP/1.1\r\nX-Qing-Code: {}\r\n\r\n", c.code);
        assert_eq!(status(&addr, &auth).await, Some(200));
        assert_eq!(store.setting(qcore::config::SETTING_CONSOLE).unwrap().as_deref(), Some("on"));

        c.set_on(false).unwrap();
        assert!(c.addr().is_none());
        tokio::task::yield_now().await;
        assert_eq!(status(&addr, "GET / HTTP/1.1\r\n\r\n").await, None, "关了：端口不再接");
        assert_eq!(store.setting(qcore::config::SETTING_CONSOLE).unwrap().as_deref(), Some("off"));

        // 重启：存着的开关盖过配置。
        let again = Console::start(deps(true, store.clone())).await.unwrap();
        assert!(!again.is_on(), "人关过：配置写默认开也不开");
        store.set_switch(qcore::config::SETTING_CONSOLE, true).unwrap();
        let third = Console::start(deps(false, store)).await.unwrap();
        assert!(third.is_on(), "人开过：配置写默认关也开");
    }

    /// 从电脑装 app 不要开发者模式，每次在屏上问（dragon 12-13 定，ADR 0080 第 9 条）。别的调试入口还要。测试进程里没有 QING_DEV。
    #[tokio::test]
    async fn installing_from_a_computer_needs_no_dev_mode() {
        assert!(!qcore::dev_mode());
        let c = Console::start(deps(true, Arc::new(Store::in_memory().unwrap()))).await.unwrap();
        let addr = c.addr().unwrap();
        let req = |m: &str, path: &str, body: &str| format!("{m} {path} HTTP/1.1\r\nX-Qing-Code: {}\r\nContent-Length: {}\r\n\r\n{body}", c.code, body.len());
        assert_eq!(status(&addr, &req("GET", "/api/apps/push", "")).await, Some(200), "配对");
        assert_eq!(status(&addr, &req("POST", "/api/apps/push", "not a package")).await, Some(400), "推：包坏了，不是 404");
        assert_eq!(status(&addr, &req("POST", "/api/apps/stage", r#"{"url":"http://127.0.0.1:9/x.qpk"}"#)).await, Some(200), "暂存：拿不到包，回 ok false");
        for (m, path) in [("GET", "/api/screen"), ("GET", "/api/camera"), ("POST", "/api/touch"), ("POST", "/api/type"), ("POST", "/api/full")] {
            let got = status(&addr, &req(m, path, "{}")).await;
            assert!(matches!(got, Some(403 | 404)), "{path} 还要开发者模式：{got:?}");
        }
    }

    /// 装新 app 先在屏上问人，人按了才装。已装的同名的不问，照推送的做法。
    #[tokio::test]
    async fn installing_a_new_app_asks_on_the_screen() {
        let root = std::env::temp_dir().join(format!("qconsole-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = qcore::apps::AppDirs { factory: root.join("apps"), user: root.join("var") };
        let src = root.join("src/dial");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("app.toml"), "[app]\nname = \"dial\"\nversion = \"0.1.0\"\ncommand = \"bin/dial.cwasm\"\nnetwork = true\n").unwrap();
        std::fs::write(src.join("bin/dial.wasm"), b"\0asm").unwrap();
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let with = |answer: Option<bool>| {
            let mut d = deps(false, Arc::new(Store::in_memory().unwrap()));
            let n = asked.clone();
            d.ask_install = Some(Arc::new(move |_: &qcore::apps::InstallAsk| {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                answer
            }));
            d
        };
        let names = || qcore::apps::installed(&dirs).into_iter().map(|a| a.name).collect::<Vec<_>>();
        // 人按了「不安装」、没人按、没有屏：都不装，暂存的删掉。
        for d in [with(Some(false)), with(None), deps(false, Arc::new(Store::in_memory().unwrap()))] {
            let st = qcore::apps::stage_dir(&dirs, &src).unwrap();
            let r = install_staged(&d, &dirs, &no_market(), true, &json!({"stage": st.id})).await;
            assert_eq!(r["ok"], false, "{r}");
            assert!(names().is_empty() && !std::path::Path::new(&st.path).exists(), "{r}");
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
        // 人按了「安装」：装上（假的 .wasm 起不来，那是另一回事）。
        let st = qcore::apps::stage_dir(&dirs, &src).unwrap();
        install_staged(&with(Some(true)), &dirs, &no_market(), true, &json!({"stage": st.id})).await;
        assert_eq!(names(), ["dial"]);
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 3);
        // 再装同名的：不问。
        let st = qcore::apps::stage_dir(&dirs, &src).unwrap();
        install_staged(&with(Some(false)), &dirs, &no_market(), true, &json!({"stage": st.id})).await;
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert!(!std::path::Path::new(&st.path).exists(), "换上了");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 换已装的同名 app：新版多要了权限，屏上问；不多要直接换（ADR 0080 第 9 条）。
    #[tokio::test]
    async fn replacing_with_more_permissions_asks_on_the_screen() {
        let root = std::env::temp_dir().join(format!("qconsole-more-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = qcore::apps::AppDirs { factory: root.join("apps"), user: root.join("var") };
        let src = |version: &str, extra: &str| {
            let src = root.join(format!("src/dial-{version}"));
            std::fs::create_dir_all(src.join("bin")).unwrap();
            std::fs::write(src.join("app.toml"), format!("[app]\nname = \"dial\"\nversion = \"{version}\"\ncommand = \"bin/dial.cwasm\"\n{extra}")).unwrap();
            std::fs::write(src.join("bin/dial.wasm"), b"\0asm").unwrap();
            src
        };
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let with = |answer: Option<bool>| {
            let mut d = deps(false, Arc::new(Store::in_memory().unwrap()));
            let n = asked.clone();
            d.ask_install = Some(Arc::new(move |_: &qcore::apps::InstallAsk| {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                answer
            }));
            d
        };
        let count = || asked.load(std::sync::atomic::Ordering::SeqCst);
        let version = || qcore::apps::installed(&dirs).into_iter().find(|a| a.name == "dial").map(|a| a.version);
        let st = qcore::apps::stage_dir(&dirs, &src("0.1.0", "")).unwrap();
        install_staged(&with(Some(true)), &dirs, &no_market(), true, &json!({"stage": st.id})).await;
        assert_eq!((version(), count()), (Some("0.1.0".into()), 1));
        // 新版要联网：按 B、没人按、没有屏，都不换，旧的留着，暂存的删掉。
        let more = src("0.2.0", "network = true\n");
        for d in [with(Some(false)), with(None), deps(false, Arc::new(Store::in_memory().unwrap()))] {
            let st = qcore::apps::stage_dir(&dirs, &more).unwrap();
            let r = install_staged(&d, &dirs, &no_market(), true, &json!({"stage": st.id})).await;
            assert_eq!(r["ok"], false, "{r}");
            assert!(!std::path::Path::new(&st.path).exists(), "{r}");
            assert_eq!(version(), Some("0.1.0".into()), "{r}");
        }
        assert_eq!(count(), 3);
        let st = qcore::apps::stage_dir(&dirs, &more).unwrap();
        install_staged(&with(Some(true)), &dirs, &no_market(), true, &json!({"stage": st.id})).await;
        assert_eq!((version(), count()), (Some("0.2.0".into()), 4));
        // 再一版，权限没多：不问，直接换。
        let st = qcore::apps::stage_dir(&dirs, &src("0.3.0", "network = true\n")).unwrap();
        install_staged(&with(Some(false)), &dirs, &no_market(), true, &json!({"stage": st.id})).await;
        assert_eq!((version(), count()), (Some("0.3.0".into()), 4));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 不在开发者模式：每次都问，同一个再装也问；集市不收的不装（ADR 0080 第 9 条）。
    #[tokio::test]
    async fn outside_dev_mode_every_install_asks() {
        let root = std::env::temp_dir().join(format!("qconsole-nodev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = qcore::apps::AppDirs { factory: root.join("apps"), user: root.join("var") };
        let src = |name: &str, extra: &str| {
            let src = root.join(format!("src/{name}"));
            std::fs::create_dir_all(src.join("bin")).unwrap();
            std::fs::write(src.join("app.toml"), format!("[app]\nname = \"{name}\"\nversion = \"0.1.0\"\ncommand = \"bin/{name}.cwasm\"\n{extra}")).unwrap();
            std::fs::write(src.join(format!("bin/{name}.wasm")), b"\0asm").unwrap();
            src
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let with = |answer: Option<bool>| {
            let mut d = deps(false, Arc::new(Store::in_memory().unwrap()));
            let seen = seen.clone();
            d.ask_install = Some(Arc::new(move |q: &qcore::apps::InstallAsk| {
                seen.lock().unwrap().push((q.replaces.clone(), q.asks.lines(false)));
                answer
            }));
            d
        };
        let dial = src("dial", "network = true\n");
        let names = || qcore::apps::installed(&dirs).into_iter().map(|a| a.name).collect::<Vec<_>>();
        // 新的：按 B 不装；按 A 装上。
        let st = qcore::apps::stage_dir(&dirs, &dial).unwrap();
        install_staged(&with(Some(false)), &dirs, &no_market(), false, &json!({"stage": st.id})).await;
        assert!(names().is_empty());
        let st = qcore::apps::stage_dir(&dirs, &dial).unwrap();
        install_staged(&with(Some(true)), &dirs, &no_market(), false, &json!({"stage": st.id})).await;
        assert_eq!(names(), ["dial"]);
        // 同一个再装：还问，列全部权限；按 B 旧的留着，暂存的删掉。
        let st = qcore::apps::stage_dir(&dirs, &dial).unwrap();
        let r = install_staged(&with(Some(false)), &dirs, &no_market(), false, &json!({"stage": st.id})).await;
        assert_eq!(r["state"], "declined", "{r}");
        assert!(names() == ["dial"] && !std::path::Path::new(&st.path).exists());
        let want = |r: Option<qcore::apps::Replaces>| (r, vec!["上网".to_string()]);
        assert_eq!(*seen.lock().unwrap(), [want(None), want(None), want(Some(qcore::apps::Replaces::Other))]);
        // 集市不收的：MCU、身体、人格，不问就不装。开发者模式下装得上。
        for (name, extra) in [("m", "mcu = true\n"), ("b", "body = true\n"), ("p", "[[agent]]\nname = \"x\"\nprompt = \"y\"\n")] {
            let st = qcore::apps::stage_dir(&dirs, &src(name, extra)).unwrap();
            let r = install_staged(&with(Some(true)), &dirs, &no_market(), false, &json!({"stage": st.id})).await;
            assert!(r["error"].as_str().unwrap_or("").contains("集市不收"), "{name}：{r}");
            assert!(!std::path::Path::new(&st.path).exists());
        }
        assert_eq!(seen.lock().unwrap().len(), 3, "集市不收的没问");
        let st = qcore::apps::stage_dir(&dirs, &src("m", "mcu = true\n")).unwrap();
        install_staged(&with(Some(true)), &dirs, &no_market(), true, &json!({"stage": st.id})).await;
        assert!(names().contains(&"m".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 换集市装的 app：权限没多也问（来源变了）；换上以后去掉集市的记录（ADR 0080 第 9 条）。
    #[tokio::test]
    async fn replacing_a_market_app_asks_and_leaves_the_market() {
        let root = std::env::temp_dir().join(format!("qconsole-mkt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = qcore::apps::AppDirs { factory: root.join("apps"), user: root.join("var") };
        let market = qcore::market::Disk { dir: root.join("market") };
        let src = root.join("src/dial");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("app.toml"), "[app]\nname = \"dial\"\nversion = \"0.1.0\"\ncommand = \"bin/dial.cwasm\"\n").unwrap();
        std::fs::write(src.join("bin/dial.wasm"), b"\0asm").unwrap();
        let st = qcore::apps::stage_dir(&dirs, &src).unwrap();
        qcore::apps::commit(&dirs, &st.id).unwrap();
        market.set_record("dial", Some(qcore::market::Record { version: "0.1.0".into(), ..Default::default() })).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let with = |answer: Option<bool>| {
            let mut d = deps(false, Arc::new(Store::in_memory().unwrap()));
            let seen = seen.clone();
            d.ask_install = Some(Arc::new(move |q: &qcore::apps::InstallAsk| {
                seen.lock().unwrap().push(q.replaces.clone());
                answer
            }));
            d
        };
        let st = qcore::apps::stage_dir(&dirs, &src).unwrap();
        let r = install_staged(&with(Some(false)), &dirs, &market, true, &json!({"stage": st.id})).await;
        assert_eq!(r["state"], "declined", "{r}");
        assert!(market.records().contains_key("dial"), "没换：还是集市的");
        let st = qcore::apps::stage_dir(&dirs, &src).unwrap();
        install_staged(&with(Some(true)), &dirs, &market, true, &json!({"stage": st.id})).await;
        assert!(!market.records().contains_key("dial"), "换上了：集市不再管它");
        assert_eq!(*seen.lock().unwrap(), [Some(qcore::apps::Replaces::Market), Some(qcore::apps::Replaces::Market)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn wrong_codes_lock_only_the_guessing_address() {
        let c = Console::start(deps(true, Arc::new(Store::in_memory().unwrap()))).await.unwrap();
        let addr = c.addr().unwrap();
        for _ in 0..5 {
            assert_eq!(status(&addr, "GET /api/state HTTP/1.1\r\nX-Qing-Code: 000000\r\n\r\n").await, Some(401));
        }
        let right = format!("GET /api/state HTTP/1.1\r\nX-Qing-Code: {}\r\n\r\n", c.code);
        assert_eq!(status(&addr, &right).await, Some(401), "这个地址锁着：对的口令也不认");
        // 人自己的地址不跟着锁。
        let owner: std::net::IpAddr = "192.168.1.23".parse().unwrap();
        assert!(!c.inner.lock.lock().unwrap().locked(owner, Instant::now()));
    }

    #[test]
    fn five_wrong_codes_lock_that_address_for_a_minute() {
        let t0 = Instant::now();
        let (bad, owner): (std::net::IpAddr, std::net::IpAddr) = ("192.168.1.66".parse().unwrap(), "192.168.1.23".parse().unwrap());
        let mut l = Lockouts::default();
        for _ in 0..4 {
            l.fail(bad, t0);
        }
        assert!(!l.locked(bad, t0));
        l.fail(bad, t0);
        assert!(l.locked(bad, t0 + Duration::from_secs(30)));
        assert!(!l.locked(owner, t0 + Duration::from_secs(30)), "别的地址不跟着锁：人照样进得来");
        assert!(!l.locked(bad, t0 + LOCK_WINDOW));
        l.fail(bad, t0 + LOCK_WINDOW);
        l.ok(bad);
        assert!(!l.locked(bad, t0 + LOCK_WINDOW));
    }

    #[test]
    fn ipv6_addresses_in_one_prefix_share_a_lock() {
        let t0 = Instant::now();
        let mut l = Lockouts::default();
        for i in 0..5 {
            l.fail(format!("2001:db8:1:2::{i:x}").parse().unwrap(), t0);
        }
        assert!(l.locked("2001:db8:1:2::ffff".parse().unwrap(), t0), "换后 64 位不算新地址");
        assert!(!l.locked("2001:db8:1:3::1".parse().unwrap(), t0));
        // IPv4 映射成 IPv6 的地址和原来的 IPv4 是同一个。
        for _ in 0..5 {
            l.fail("10.0.0.9".parse().unwrap(), t0);
        }
        assert!(l.locked("::ffff:10.0.0.9".parse().unwrap(), t0));
    }

    /// 账满了：新地址挤掉最早记下、没锁着的那条，能试；记着的锁照旧。都锁着时新地址才不让试，过期了又能试。
    #[test]
    fn full_book_drops_the_oldest_unlocked_address() {
        let t0 = Instant::now();
        let ip = |i: usize| -> std::net::IpAddr { std::net::Ipv4Addr::from(0x0a00_0000 + i as u32).into() };
        let mut l = Lockouts::default();
        for _ in 0..LOCK_AFTER {
            l.fail(ip(0), t0);
        }
        for i in 1..LOCK_ADDRS {
            l.fail(ip(i), t0 + Duration::from_millis(i as u64));
        }
        let me: std::net::IpAddr = "172.16.0.1".parse().unwrap();
        assert!(!l.locked(me, t0 + Duration::from_secs(1)), "账满了，设备的人从自己的地址来照样能试");
        l.fail(me, t0 + Duration::from_secs(1));
        assert_eq!(l.by.len(), LOCK_ADDRS, "挤掉了一条，账没变大");
        assert!(l.by.contains_key(&ip(0)), "锁着的那条不挤");
        assert!(!l.by.contains_key(&ip(1)), "挤掉的是最早记下、没锁着的");
        assert!(l.locked(ip(0), t0 + Duration::from_secs(1)), "锁着的照旧锁着");

        let mut l = Lockouts::default();
        for i in 0..LOCK_ADDRS {
            for _ in 0..LOCK_AFTER {
                l.fail(ip(i), t0);
            }
        }
        assert!(l.locked(me, t0), "都锁着：新地址不让试");
        assert!(!l.locked(me, t0 + LOCK_WINDOW), "过期了清掉，新地址能试");
    }

    #[test]
    fn random_code_is_six_digits() {
        for _ in 0..200 {
            let c = random_code().unwrap();
            assert_eq!(c.len(), 6, "{c}");
            assert!(c.bytes().all(|b| b.is_ascii_digit()) && !c.starts_with('0'), "{c}");
        }
    }

    #[test]
    fn codes_compare_by_every_digit() {
        assert!(same_code("123456", "123456"));
        assert!(!same_code("123450", "123456"));
        assert!(!same_code("023456", "123456"));
        assert!(!same_code("12345", "123456"));
        assert!(!same_code("", "123456"));
    }

    /// 传文件时名字在查询串里，中文是 %XX（ADR 0061）。
    #[test]
    fn file_names_come_percent_encoded() {
        assert_eq!(percent_decode("%E4%B8%89%E4%BD%93%EF%BC%88%E5%85%A8%E9%9B%86%EF%BC%89.epub"), "三体（全集）.epub");
        assert_eq!(percent_decode("plain-name_1.txt"), "plain-name_1.txt");
        assert_eq!(percent_decode("100%.txt"), "100%.txt", "不成对的百分号照原样");
        assert_eq!(percent_decode("%FF%FE"), "", "不是 UTF‑8 的不要");
    }
}
