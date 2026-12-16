//! 核心这头：起能力进程、隔离它、把它的工具登记成本地能力。

use qcore::said::both;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use qcore::{Bus, CapProcess, Capability, Effect, Event, Outcome, Registry, Risk, ToolSpec};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::oneshot;

const FIRST_UID: u32 = 1001;

/// 一个跑着的能力进程。
pub struct McpProcess {
    pub name: String,
    pub pid: u32,
    /// 隔离到位了没有：独立用户、cgroup、网络。开发机上不是 root 就都没有。
    pub isolated: bool,
    /// 清单里要了网络。要网的 app 没有「本地」档：它的动作可能出门。
    pub network: bool,
    /// 清单里的 stick：空的是不收摇杆（ADR 0021「人直接控制」）。
    pub stick: String,
    kind: Kind,
    /// 清单写了 screen = "full"：整屏页（ADR 0030）。
    full_screen: bool,
    /// 停了（卸了）：事件不再转给它，进程杀掉，wasm 实例等最后一个引用没了就释放。
    stopped: std::sync::atomic::AtomicBool,
}

/// 两种 app：自己一个进程（stdio 上说 MCP），或者一个 wasm 模块（运行时进程）。
enum Kind {
    Process(Box<Proc>),
    Wasm(Arc<crate::wasm::WasmApp>),
}

struct Proc {
    child: Mutex<Child>,
    stdin: tokio::sync::Mutex<ChildStdin>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>,
    next_id: AtomicU64,
}

impl McpProcess {
    pub async fn spawn(spec: &CapProcess, uid: u32, bus: Bus) -> Result<Arc<Self>> {
        // app 自己的数据放这：状态盘上 /var/qing/data/<name>，只有它那个用户能写（docs/APP.md「存数据」）。
        let data_dir = app_data_dir(&spec.name, uid);
        // wasm 的 app：不起进程，装成 wasm app。
        if spec.command.ends_with(".wasm") || spec.command.ends_with(".cwasm") {
            let env: std::collections::HashMap<String, String> = spec.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let app = crate::wasm::WasmApp::load(&spec.name, &spec.command, spec.wasm.as_deref().map(std::path::Path::new), spec.network, spec.location, spec.mic, spec.call, spec.mcu, spec.lan, spec.listen, &spec.mdns, crate::full::Format::parse(&spec.frame).unwrap_or_default(), spec.memory_mb, data_dir.clone().map(Into::into), env, bus.clone())?;
            // 身体（ADR 0051）：最后才占，前面哪一步没成，身体都还空着。app 卸了 Drop 放掉。
            if spec.body {
                crate::body::claim(&spec.name).map_err(|e| anyhow::anyhow!("cannot start {}: {e}", spec.name))?;
            }
            let full_screen = spec.screen == "full";
            // 后台收连接、叫人（ADR 0042）：要在 pause 之前定，停着的时候才知道端口留不留。
            if spec.background && spec.listen != 0 {
                app.set_background();
            }
            // 探本网段（ADR 0064）：只有镜像里带的 app 写得进来（装的时候查）。
            if spec.lan_probe {
                app.set_lan_probe();
            }
            // 开始听的声音（ADR 0073）：只有产品配置指定的那个（读配置时查过只给镜像里带的）。
            if spec.listen_sound {
                app.set_listen_sound();
            }
            // 整屏的 app 先停着：屏把它打开到前台才跑（ADR 0030 第 5 条）。普通的 app 现在就跑：写了 listen 的开端口。
            app.pause(full_screen);
            if full_screen {
                app.full().synth(|s| s.set_rate(crate::full::DEVICE_RATE));
            }
            // 画布（ADR 0058）：先登记，框来了才交得上。
            qcore::canvas::allow(&spec.name, spec.canvas);
            if spec.rate_hz > 0 {
                app.every(spec.rate_hz)?;
            }
            let me = Arc::new(McpProcess {
                name: spec.name.clone(),
                pid: std::process::id(),
                isolated: true,
                network: spec.network,
                stick: spec.stick.clone(),
                kind: Kind::Wasm(app),
                full_screen,
                stopped: std::sync::atomic::AtomicBool::new(false),
            });
            Self::forward_events(&me, spec, &bus);
            me.request("initialize", json!({ "protocolVersion": crate::server::PROTOCOL })).await?;
            Self::first_tick(&me, spec);
            return Ok(me);
        }
        // 进程 app 直接调内核，隔离比 wasm 弱：设备上只在开发者模式下起（docs/adr/0010）。
        if !qcore::process_apps_allowed() {
            anyhow::bail!(both(format!("{} is a process app. This device runs only wasm apps (process apps need developer mode)", spec.name), format!("{} 是进程 app，这台设备只跑 wasm app（开发者模式下才能起进程 app）", spec.name)));
        }
        let mut extra_env: Vec<(String, String)> = spec
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if let Some(d) = &data_dir {
            extra_env.push(("QING_DATA_DIR".into(), d.clone()));
        }
        // 时区跟设备走：app 里的"几点"要和屏上的一样（docs/APP.md「存数据」）。
        if let Ok(tz) = std::env::var("TZ") {
            if !tz.is_empty() && !extra_env.iter().any(|(k, _)| k == "TZ") {
                extra_env.push(("TZ".into(), tz));
            }
        }
        let spawned = crate::isolate::spawn(&crate::isolate::Spec {
            name: spec.name.clone(),
            command: spec.command.clone(),
            args: spec.args.clone(),
            uid,
            memory_mb: spec.memory_mb,
            network: spec.network,
            extra_env,
            pass_fd: None,
            confine: None,
        })
        .with_context(|| format!("cannot start the app process {} ({})", spec.name, spec.command))?;
        let crate::isolate::Spawned {
            mut child,
            pid,
            isolated,
        } = spawned;

        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
        let me = Arc::new(McpProcess {
            name: spec.name.clone(),
            pid,
            isolated,
            network: spec.network,
            stick: spec.stick.clone(),
            kind: Kind::Process(Box::new(Proc {
                child: Mutex::new(child),
                stdin: tokio::sync::Mutex::new(stdin),
                pending: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
            })),
            full_screen: false,
            stopped: std::sync::atomic::AtomicBool::new(false),
        });
        tokio::spawn(reader(me.clone(), stdout, bus.clone()));
        Self::forward_events(&me, spec, &bus);

        me.request(
            "initialize",
            json!({
                "protocolVersion": crate::server::PROTOCOL,
                "capabilities": {},
                "clientInfo": { "name": "qing", "version": env!("CARGO_PKG_VERSION") }
            }),
        )
        .await
        .with_context(|| format!("{} does not speak MCP", spec.name))?;
        me.notify("notifications/initialized", json!({})).await?;
        Self::first_tick(&me, spec);
        Ok(me)
    }

    /// 订阅了 tick 的：一起来先给一个，不等下一个整分钟。不然开机后家上空着，最多等一分钟
    /// （2026-10-23 板子上：开机四十多秒家上才有东西）。tick 本来就每分钟来，app 自己认响没响过。
    /// 时钟没对准（开机还没联网对时）不给：等对准了，每分钟的 tick 会来。
    fn first_tick(me: &Arc<Self>, spec: &CapProcess) {
        if !spec.events.iter().any(|e| e == "tick") || !qcore::clock_ok(chrono::Local::now()) {
            return;
        }
        let me = me.clone();
        tokio::spawn(async move {
            let _ = me.notify("notifications/qing/event", json!({ "kind": "tick", "at": chrono::Local::now().to_rfc3339() })).await;
        });
    }

    /// 停：以后的事件不转了，进程杀掉。
    /// 整屏页的状态：清单写了 screen = "full" 的 wasm app 才有（ADR 0030）。
    pub fn full(&self) -> Option<Arc<crate::full::Full>> {
        match &self.kind {
            Kind::Wasm(app) if self.full_screen => Some(app.full().clone()),
            _ => None,
        }
    }

    /// 整屏的 wasm app 本身：存档、读档要它（ADR 0030 第 20 条）。
    pub fn full_app(&self) -> Option<Arc<crate::wasm::WasmApp>> {
        match &self.kind {
            Kind::Wasm(app) if self.full_screen => Some(app.clone()),
            _ => None,
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, std::sync::atomic::Ordering::Relaxed);
        qcore::canvas::allow(&self.name, false);
        match &self.kind {
            Kind::Process(p) => {
                let _ = p.child.lock().unwrap().start_kill();
            }
            Kind::Wasm(app) => app.halt(),
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 事件不用再转了：停了（卸了），或者进程 app 写不进去（进程没了）。
    /// wasm app 一次调用出错（超时、panic）不算：实例已经重建，下一个事件照样给它（2026-10-23 板子上，
    /// 断网时 family 超时一次，之后再也收不到 tick，七个小时没同步）。
    fn gone(&self) -> bool {
        self.is_stopped() || matches!(self.kind, Kind::Process(_))
    }

    /// 它自己卡上的动作、清单里订阅的系统事件，转给它。
    fn forward_events(me: &Arc<Self>, spec: &CapProcess, bus: &Bus) {
        // 它自己的卡上的动作，不用订阅也转给它。要了 MCU 或身体的，「全部停下」也不用订阅（ADR 0021、0051：动作的安全靠停得快）。
        // 清单写了 stick 的，摇杆也转给它。全部停下打断正推着的这一次：人松手（四个 0）以后再推才转（ADR 0021「人直接控制」）。
        {
            let me2 = me.clone();
            let mine = spec.name.clone();
            let halt = spec.mcu || spec.body;
            let stick = !spec.stick.is_empty();
            let sense = spec.sense;
            // driving：上一个转出去的值不是四个 0。held：停下时正推着，等人松手。
            let (mut driving, mut held) = (false, false);
            // 自己的哪一页在屏上。
            let mut shown: Option<String> = None;
            let bus_out = bus.clone();
            let mut rx = bus.subscribe();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(Event::Stick { from, axes }) if stick && held && from == mine => held = axes.iter().any(|a| *a != 0.0),
                        Ok(Event::Stick { from, axes }) if stick && from == mine => {
                            driving = axes.iter().any(|a| *a != 0.0);
                            if let Err(e) = me2.notify("notifications/qing/event", json!({ "kind": "stick", "axes": axes })).await {
                                if me2.gone() {
                                    break;
                                }
                                eprintln!("[app] {mine} did not accept the stick: {e:#}");
                            }
                        }
                        // 感知信号（ADR 0066）：原样加上 kind。
                        Ok(Event::Sense(v)) if sense => {
                            let mut e = v;
                            e["kind"] = json!("sense");
                            if let Err(err) = me2.notify("notifications/qing/event", e).await {
                                if me2.gone() {
                                    break;
                                }
                                eprintln!("[app] {mine} did not accept the sense signal: {err:#}");
                            }
                        }
                        // 系统要一页（ADR 0062 第 21 条）：问 app，交回去。没有这一页、没答上来，交一页「出错」。
                        Ok(Event::PageWant { app, addr }) if app == mine => {
                            let me3 = me2.clone();
                            let (mine2, bus2) = (mine.clone(), bus_out.clone());
                            // 另起一个任务：app 交页时可能在等上一件事做完，不挡后面的事件。
                            tokio::spawn(async move {
                                let got = me3.request("qing/page", json!({ "addr": addr })).await;
                                let page = match got.map(|r| serde_json::from_value::<qcore::page::Page>(r["page"].clone())) {
                                    Ok(Ok(p)) => p.with_from(&mine2),
                                    Ok(Err(_)) => {
                                        let mut p = qcore::page::Page::failed("", "没有这一页。").with_from(&mine2);
                                        p.ref_ = addr.clone();
                                        p
                                    }
                                    Err(e) => {
                                        eprintln!("[app] {mine2} did not supply page {addr}: {e:#}");
                                        let mut p = qcore::page::Page::failed("", "这个 app 现在没有回答。").with_from(&mine2);
                                        p.ref_ = addr.clone();
                                        p
                                    }
                                };
                                bus2.emit(Event::PageFor { asked: addr, page });
                            });
                        }
                        Ok(Event::Position { app, page, name, start, end }) if app == mine => {
                            let p = json!({ "kind": "position", "page": page, "name": name, "para": start.0, "ch": start.1, "end_para": end.0, "end_ch": end.1 });
                            if let Err(e) = me2.notify("notifications/qing/event", p).await {
                                if me2.gone() {
                                    break;
                                }
                                eprintln!("[app] {mine} did not accept the place: {e:#}");
                            }
                        }
                        // 自己的页上屏、离屏（ADR 0062 第 28 条）。
                        Ok(Event::Foreground(f)) => {
                            let now = f.filter(|(a, _)| *a == mine).map(|(_, r)| r);
                            if now != shown {
                                for (page, on) in [(shown.take(), false), (now.clone(), true)] {
                                    let Some(page) = page else { continue };
                                    let _ = me2.notify("notifications/qing/event", json!({ "kind": "screen", "page": page, "on": on })).await;
                                }
                                shown = now;
                            }
                        }
                        Ok(Event::File { app, key, size }) if app == mine => {
                            if let Err(e) = me2.notify("notifications/qing/event", json!({ "kind": "file", "name": key, "size": size })).await {
                                if me2.gone() {
                                    break;
                                }
                                eprintln!("[app] {mine} did not accept the uploaded file {key}: {e:#}");
                            }
                        }
                        Ok(Event::Action { from, key, item, card }) if from == mine => {
                            if let Err(e) = me2
                                .notify(
                                    "notifications/qing/event",
                                    json!({ "kind": "action", "key": key, "item": item, "card": card }),
                                )
                                .await
                            {
                                if me2.gone() {
                                    break;
                                }
                                eprintln!("[app] {mine} did not accept the action {key}: {e:#}");
                            }
                        }
                        Ok(Event::Halt) => {
                            held = std::mem::take(&mut driving);
                            if !halt {
                                continue;
                            }
                            if let Err(e) = me2.notify("notifications/qing/event", json!({ "kind": "halt" })).await {
                                if me2.gone() {
                                    break;
                                }
                                eprintln!("[app] {mine} did not accept the full stop: {e:#}");
                            }
                        }
                        Ok(Event::Quit) | Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            break
                        }
                        _ => {}
                    }
                }
            });
        }
        // 清单里订阅的系统事件转给它。
        if !spec.events.is_empty() {
            let me2 = me.clone();
            let wanted = spec.events.clone();
            let mut rx = bus.subscribe();
            tokio::spawn(async move {
                // 在不在听（ADR 0073）：灯环进出「在听」时各报一次。
                let mut listening = false;
                loop {
                    let ev = match rx.recv().await {
                        Ok(ev) => ev,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    };
                    let p = match &ev {
                        Event::Ring(r) if wanted.iter().any(|w| w == "listen") => match listen_edge(&mut listening, r) {
                            Some(on) => json!({ "kind": "listen", "on": on }),
                            None => continue,
                        },
                        Event::Tick(at) if wanted.iter().any(|w| w == "tick") => {
                            json!({ "kind": "tick", "at": at })
                        }
                        Event::Near(on) if wanted.iter().any(|w| w == "near") => {
                            json!({ "kind": "near", "on": on })
                        }
                        Event::Mute(on) if wanted.iter().any(|w| w == "mute") => {
                            json!({ "kind": "mute", "on": on })
                        }
                        Event::Notice { source, text } if wanted.iter().any(|w| w == "notice") => {
                            json!({ "kind": "notice", "source": source, "text": text })
                        }
                        // 内部信号（ADR 0076）：原样加上 kind。
                        Event::Inner(v) if wanted.iter().any(|w| w == "inner") => {
                            let mut e = v.clone();
                            e["kind"] = json!("inner");
                            e
                        }
                        Event::Quit => break,
                        _ => continue,
                    };
                    if let Err(e) = me2.notify("notifications/qing/event", p).await {
                        if me2.gone() {
                            break;
                        }
                        eprintln!("[app] {} did not accept the event: {e:#}", me2.name);
                    }
                }
            });
        }
    }

    /// 它在 tools/list 里报的全部名字，没过滤（`qing app check` 用）。
    pub async fn tool_names(&self) -> Result<Vec<String>> {
        let r = self.request("tools/list", json!({})).await?;
        Ok(r["tools"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str().map(str::to_string)).collect())
    }

    /// 这个进程提供的工具，已经包成本地能力。
    /// 名字不是 `<app>.` 开头的丢掉：不然它能登记别的 app 的名字，顶掉人家的能力
    /// （docs/research/app-framework-review-2026-10-13.md S3）。
    pub async fn tools(self: &Arc<Self>) -> Result<Vec<RemoteCapability>> {
        let r = self.request("tools/list", json!({})).await?;
        let tools = r["tools"].as_array().cloned().unwrap_or_default();
        Ok(tools
            .iter()
            .filter(|t| {
                let ok = own_tool(&self.name, t["name"].as_str().unwrap_or(""));
                if !ok {
                    eprintln!("[mcp] {} declares {}: the name must start with {}. Dropped", self.name, t["name"], self.name);
                }
                ok
            })
            .map(|t| RemoteCapability::from_json(self.clone(), t))
            .collect())
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        if self.is_stopped() {
            bail!(both(format!("{} has stopped", self.name), format!("{} 已经停了", self.name)));
        }
        match &self.kind {
            Kind::Wasm(app) => {
                // wasm 里是同步的，放到阻塞线程上跑，别占住运行时的线程。
                // app 自己算的时间 wasm.rs 限了；等网络的不限。一直不回的，这里不等了（那条线程等它自己回来）。
                let app = app.clone();
                let m = method.to_string();
                let job = tokio::task::spawn_blocking(move || app.request(&m, params));
                match tokio::time::timeout(Duration::from_secs(2 * crate::wasm::DEADLINE_SECS), job).await {
                    Ok(r) => r?,
                    Err(_) => Err(qcore::capability::Unknown(both(format!("{} did not reply ({method})", self.name), format!("{} 没回应（{method}）", self.name))).into()),
                }
            }
            Kind::Process(p) => {
                let (pending, next_id) = (&p.pending, &p.next_id);
                let id = next_id.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = oneshot::channel();
                pending.lock().unwrap().insert(id, tx);
                self.write(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
                    .await?;
                match tokio::time::timeout(Duration::from_secs(30), rx).await {
                    Ok(Ok(r)) => r,
                    // 请求已经发出去了：退出或者不回，都不知道它做没做。
                    Ok(Err(_)) => Err(qcore::capability::Unknown(both(format!("the app process {} exited", self.name), format!("能力进程 {} 退出了", self.name))).into()),
                    Err(_) => {
                        pending.lock().unwrap().remove(&id);
                        Err(qcore::capability::Unknown(both(format!("the app process {} did not reply", self.name), format!("能力进程 {} 没回应", self.name))).into())
                    }
                }
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        match &self.kind {
            Kind::Wasm(_) => self.request(method, params).await.map(|_| ()),
            Kind::Process(_) => {
                self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
                    .await
            }
        }
    }

    async fn write(&self, msg: Value) -> Result<()> {
        let Kind::Process(p) = &self.kind else {
            bail!("not a process");
        };
        let mut line = msg.to_string();
        line.push('\n');
        let mut stdin = p.stdin.lock().await;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }
}

async fn reader(me: Arc<McpProcess>, stdout: ChildStdout, bus: Bus) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Kind::Process(p) = &me.kind else {
            return;
        };
        if let Some(id) = msg["id"].as_u64() {
            if let Some(tx) = p.pending.lock().unwrap().remove(&id) {
                let r = if let Some(err) = msg.get("error") {
                    Err(anyhow!("{}", err["message"].as_str().unwrap_or("error")))
                } else {
                    Ok(msg["result"].clone())
                };
                let _ = tx.send(r);
            }
        } else if msg["method"] == "notifications/qing/card" {
            // app 推来的卡：名字按进程盖掉，ask 的丢掉，剩下交给大脑按节奏放。
            if let Ok(mut card) = serde_json::from_value::<qcore::Card>(msg["params"].clone()) {
                if card.is_ask() {
                    eprintln!("[mcp] {} pushed an ask card, dropped: an app cannot ask the person", me.name);
                } else {
                    card.from = me.name.clone();
                    bus.emit(Event::Pushed(card));
                }
            }
        }
    }
    // 进程没了：等着的都告诉一声。
    let Kind::Process(p) = &me.kind else {
        return;
    };
    let pending: Vec<_> = p.pending.lock().unwrap().drain().collect();
    for (_, tx) in pending {
        let _ = tx.send(Err(anyhow!("能力进程 {} 退出了", me.name)));
    }
}

/// app 的数据目录：设备上 /var/qing/data/<name>（状态盘），开发机上 <tmp>/qing-data/<name>
/// （app 进程换了用户之后要进得去，所以不放在仓库目录下）。建好、归它的用户。
fn app_data_dir(name: &str, uid: u32) -> Option<String> {
    let dir = data_root().join(name);
    std::fs::create_dir_all(&dir).ok()?;
    if nix::unistd::geteuid().is_root() {
        let _ = nix::unistd::chown(
            &dir,
            Some(nix::unistd::Uid::from_raw(uid)),
            Some(nix::unistd::Gid::from_raw(uid)),
        );
        let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    }
    Some(dir.canonicalize().ok()?.to_string_lossy().into_owned())
}

fn data_root() -> std::path::PathBuf {
    if std::path::Path::new("/var/qing").is_dir() && nix::unistd::geteuid().is_root() {
        std::path::PathBuf::from("/var/qing/data")
    } else {
        std::env::temp_dir().join("qing-data")
    }
}

/// 人传给 app 的文件放进它的数据目录，名字前面加这个（ADR 0028）。app 自己的数据不会被盖掉。
pub const UPLOAD_PREFIX: &str = "in-";

/// 人传给 app 的文件叫什么（ADR 0061）：一个文件名，可以是中文。和数据的 key 一样不能有 `/`、`..`，不能以 `.` 开头；
/// 另外不能有控制字符，加上前缀不超过文件系统的 255 字节。
pub fn upload_name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && !name.contains('/') && !name.contains('\\') && !name.contains("..") && !name.starts_with('.') && !name.chars().any(|c| c.is_control())
}

/// 状态盘上至少留这么多不给传来的文件用：账本、设置、升级还要写。
const UPLOAD_RESERVE: u64 = 16 << 20;

/// 正在收的一个文件（ADR 0028、0061）：控制台边从连接上读边写进来，写完 [`Upload::finish`] 才换成正式的名字。
/// 中途断了、没 finish 就丢掉：临时文件删掉，app 看不到半个文件。
pub struct Upload {
    tmp: std::path::PathBuf,
    path: std::path::PathBuf,
    file: Option<std::fs::File>,
    key: String,
    size: u64,
}

impl Upload {
    /// 开始收：app 要起过（数据目录有了），名字要是一个文件名，盘上要放得下 `total` 字节。
    pub fn begin(app: &str, name: &str, total: u64) -> anyhow::Result<Upload> {
        let plain = |s: &str| !s.is_empty() && s.len() <= 64 && !s.contains('/') && !s.contains("..") && !s.starts_with('.');
        if !plain(app) {
            anyhow::bail!("app 要是一个名字");
        }
        if !upload_name_ok(name) {
            anyhow::bail!("文件名不行：要是一个文件名，不带目录，不以点开头，最长 200 字节");
        }
        let dir = data_root().join(app);
        if !dir.is_dir() {
            anyhow::bail!("{app} 没起过，没有数据目录");
        }
        if let Ok(st) = nix::sys::statvfs::statvfs(&dir) {
            let free = st.blocks_available() as u64 * st.fragment_size() as u64;
            if total.saturating_add(UPLOAD_RESERVE) > free {
                anyhow::bail!("设备上放不下：这个文件 {} MB，还剩 {} MB", total.div_ceil(1 << 20), free >> 20);
            }
        }
        let key = format!("{UPLOAD_PREFIX}{name}");
        // 临时文件以点开头：app 的 data_list 不列它，data_read 也读不到。
        let tmp = dir.join(format!(".{key}.tmp"));
        let file = std::fs::File::create(&tmp)?;
        Ok(Upload { tmp, path: dir.join(&key), file: Some(file), key, size: 0 })
    }

    pub fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        self.size += bytes.len() as u64;
        self.file.as_mut().expect("finish 之后不能再写").write_all(bytes)
    }

    /// 收完了：刷盘，换成正式的名字。回 app 读它用的 key（`in-<名字>`）和大小。
    pub fn finish(mut self) -> anyhow::Result<(String, u64)> {
        let f = self.file.take().expect("只 finish 一次");
        f.sync_all()?;
        drop(f);
        std::fs::rename(&self.tmp, &self.path)?;
        if let Some(d) = self.path.parent().and_then(|d| std::fs::File::open(d).ok()) {
            let _ = d.sync_all();
        }
        Ok((self.key.clone(), self.size))
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

/// 一次给全的文件（小的）：放进 app 的数据目录，叫 `in-<名字>`。回 app 读它用的 key 和大小。
pub fn put_upload(app: &str, name: &str, bytes: &[u8]) -> anyhow::Result<(String, u64)> {
    let mut up = Upload::begin(app, name, bytes.len() as u64)?;
    up.write(bytes)?;
    up.finish()
}

/// 工具名是不是这个 app 的：`<app>.<动作>`，动作不空。
fn own_tool(app: &str, tool: &str) -> bool {
    tool.strip_prefix(app).and_then(|r| r.strip_prefix('.')).is_some_and(|r| !r.is_empty())
}

/// 一个工具算哪一档。app 自己报的档系统核不了，只有一个客观信号：清单要没要网络。
/// 要了网的 app 不能有本地档——本地档不问人、不记出门，可它的动作可能真出门了。
fn risk_of(declared: Option<&str>, read_only: bool, destructive: bool, network: bool) -> Risk {
    match declared {
        Some("local") if network => Risk::Remote,
        Some("local") => Risk::Local,
        Some("remote") => Risk::Remote,
        Some("irreversible") => Risk::Irreversible,
        // 别人的工具：只读的算远端可逆，其余按不可逆对待。
        None if read_only || !destructive => Risk::Remote,
        _ => Risk::Irreversible,
    }
}

/// 别的进程里的一个工具，在这边看起来就是普通能力。
pub struct RemoteCapability {
    proc: Arc<McpProcess>,
    spec: ToolSpec,
    /// 别人的工具不说自己留什么痕迹；按它的提示猜，猜不出就当永久。
    effect_hint: Effect,
}

impl RemoteCapability {
    fn from_json(proc: Arc<McpProcess>, t: &Value) -> Self {
        let qing = &t["_meta"]["qing"];
        let destructive = t["annotations"]["destructiveHint"]
            .as_bool()
            .unwrap_or(true);
        let read_only = t["annotations"]["readOnlyHint"].as_bool().unwrap_or(false);
        let name = t["name"].as_str().unwrap_or("?");
        let risk = risk_of(qing["risk"].as_str(), read_only, destructive, proc.network);
        if proc.network && qing["risk"].as_str() == Some("local") {
            eprintln!("[mcp] {name} declares the local risk but the app uses the network: treated as remote and reversible");
        }
        let effect_hint = if read_only {
            Effect::None
        } else {
            Effect::Permanent
        };
        RemoteCapability {
            proc,
            spec: ToolSpec {
                name: t["name"].as_str().unwrap_or("?").to_string(),
                description: t["description"].as_str().unwrap_or("").to_string(),
                parameters: t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object" })),
                risk,
                preview: qing["preview"].as_str().map(str::to_string),
                // 意图、设置项、简报：都是能力自己声明的，过了这条线原样带过来。
                intents: serde_json::from_value(qing["intents"].clone()).unwrap_or_default(),
                settings: serde_json::from_value(qing["settings"].clone()).unwrap_or_default(),
                briefing: qing["briefing"].as_bool().unwrap_or(false),
                page: qing["page"].as_str().map(str::to_string),
            },
            effect_hint,
        }
    }
}

#[async_trait]
impl Capability for RemoteCapability {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let r = self
            .proc
            .request(
                "tools/call",
                json!({ "name": self.spec.name, "arguments": args }),
            )
            .await?;
        let text = r["content"]
            .as_array()
            .and_then(|c| c.iter().find_map(|p| p["text"].as_str()))
            .unwrap_or("")
            .to_string();
        if r["isError"].as_bool().unwrap_or(false) {
            bail!("{text}");
        }
        if let Some(sc) = r
            .get("structuredContent")
            .filter(|v| v.get("summary").is_some())
        {
            return Ok(Outcome {
                result: sc["result"].clone(),
                summary: sc["summary"].as_str().unwrap_or(&text).to_string(),
                effect: sc["effect"]
                    .as_str()
                    .map(Effect::parse)
                    .unwrap_or(self.effect_hint),
                // 卡：解析不了的（别人的工具随便写的）就当没有。`ask` 卡守门人会丢。
                card: sc
                    .get("card")
                    .and_then(|c| serde_json::from_value(c.clone()).ok()),
            });
        }
        Ok(Outcome {
            result: json!({ "text": text }),
            summary: text,
            effect: self.effect_hint,
            card: None,
        })
    }

    /// 不认 `qing/check` 的 app（旧的、外来的）当能做。
    async fn check(&self, args: &Value) -> Result<()> {
        let Ok(r) = self
            .proc
            .request("qing/check", json!({ "name": self.spec.name, "args": args }))
            .await
        else {
            return Ok(());
        };
        match r["why"].as_str() {
            Some(why) => bail!("{why}"),
            None => Ok(()),
        }
    }
}

/// 按配置把能力进程都起起来，工具登记到一个登记簿里。
pub async fn connect_all(
    procs: &[CapProcess],
    bus: &Bus,
) -> Result<(Registry, Vec<Arc<McpProcess>>)> {
    let mut registry = Registry::new();
    let running = connect_into(&mut registry, procs, bus).await?;
    Ok((registry, running))
}

/// 同上，但登记到已有的登记簿里（开发机：样板在进程里跑，再加几个 app 进程）。
pub async fn connect_into(
    registry: &mut Registry,
    procs: &[CapProcess],
    bus: &Bus,
) -> Result<Vec<Arc<McpProcess>>> {
    let mut running = Vec::new();
    for (i, spec) in procs.iter().enumerate() {
        let uid = spec.uid.unwrap_or(FIRST_UID + i as u32);
        let p = McpProcess::spawn(spec, uid, bus.clone()).await?;
        for cap in p.tools().await? {
            registry.add(cap);
        }
        running.push(p);
    }
    Ok(running)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 手拼的 wasm app：请求长于 200 字节就 trap；短的把调用次数加一，回 `{"result":次数}`（次数一位数）。
    /// 订阅了 tick。第一个 tick 的 at 很长，它 trap、实例重建；第二个 tick 短，照样得送到它手里。
    /// 2026-10-23 板子上：断网时 family 超时一次，转事件的循环就退了，之后七个小时收不到 tick。
    #[cfg(feature = "wasm-compile")]
    #[tokio::test]
    async fn events_keep_coming_after_a_wasm_trap() {
        const COUNT: &str = "0061736d0100000001110360017f017f60027f7f0060027f7f017e03040300010205030100010606017f0141000b072f04066d656d6f727902000a71696e675f616c6c6f6300000971696e675f6672656500010971696e675f63616c6c00020a310305004180100b02000b2600200141c8014b0440000b230041016a2400418a20230041306a3a0000428c8080808080040b0b1301004180200b0c7b22726573756c74223a307d";
        let bytes: Vec<u8> = (0..COUNT.len()).step_by(2).map(|i| u8::from_str_radix(&COUNT[i..i + 2], 16).unwrap()).collect();
        let path = std::env::temp_dir().join(format!("qing-count-{}.wasm", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let spec: CapProcess = serde_json::from_value(json!({ "name": "count", "command": path.to_str().unwrap(), "events": ["tick"] })).unwrap();
        let bus = Bus::new();
        let app = McpProcess::spawn(&spec, 0, bus.clone()).await.unwrap();
        let settle = || tokio::time::sleep(Duration::from_millis(300));
        // 一起来先收到一个 tick（first_tick）：等它过去。
        settle().await;
        assert_eq!(app.request("y", Value::Null).await.unwrap(), json!(3), "initialize、起来的那个 tick、这一次");
        bus.emit(Event::Tick("x".repeat(200)));
        settle().await;
        // trap 之后实例重建，次数从 0 起。
        bus.emit(Event::Tick("x".into()));
        settle().await;
        assert_eq!(app.request("y", Value::Null).await.unwrap(), json!(2), "第二个 tick 送到了（1 次 tick + 这一次）");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn tools_must_carry_the_app_prefix() {
        assert!(own_tool("family", "family.add"));
        assert!(!own_tool("family", "familyx.add"));
        assert!(!own_tool("family", "family."));
        assert!(!own_tool("evil", "family.tell"));
        assert!(!own_tool("evil", "qing.remember"));
    }

    #[test]
    fn network_app_has_no_local_tier() {
        assert_eq!(risk_of(Some("local"), false, true, false), Risk::Local);
        assert_eq!(risk_of(Some("local"), false, true, true), Risk::Remote);
        assert_eq!(risk_of(Some("remote"), false, true, false), Risk::Remote);
        assert_eq!(
            risk_of(Some("irreversible"), true, false, false),
            Risk::Irreversible
        );
        // 别人的 MCP 工具没声明档：只读算远端，其余不可逆。
        assert_eq!(risk_of(None, true, true, true), Risk::Remote);
        assert_eq!(risk_of(None, false, true, true), Risk::Irreversible);
        assert_eq!(
            risk_of(Some("whatever"), true, false, false),
            Risk::Irreversible
        );
    }

    /// 传给 app 的文件（ADR 0061）：名字可以是中文；收完才有正式的名字；半路丢掉不留东西。
    #[test]
    fn upload_lands_whole_or_not_at_all() {
        let app = format!("up-test-{}", std::process::id());
        let dir = data_root().join(&app);
        assert!(Upload::begin(&app, "书.epub", 3).is_err(), "app 没起过（没有数据目录）不收");
        std::fs::create_dir_all(&dir).unwrap();

        let mut up = Upload::begin(&app, "三体（全集）.epub", 6).unwrap();
        up.write(b"abc").unwrap();
        assert!(!dir.join("in-三体（全集）.epub").exists(), "没收完，app 看不到");
        up.write(b"def").unwrap();
        assert_eq!(up.finish().unwrap(), ("in-三体（全集）.epub".to_string(), 6));
        assert_eq!(std::fs::read(dir.join("in-三体（全集）.epub")).unwrap(), b"abcdef");

        let mut up = Upload::begin(&app, "half.txt", 100).unwrap();
        up.write(b"only a part").unwrap();
        drop(up);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["in-三体（全集）.epub"], "断在半路的不留临时文件");

        for bad in ["", ".hidden", "a/b.txt", "..", "a..b", "a\\b", "a\nb", &"长".repeat(70)] {
            assert!(Upload::begin(&app, bad, 1).is_err(), "{bad:?}");
        }
        assert!(Upload::begin(&app, "x.bin", u64::MAX / 2).is_err(), "放不下的在收之前就说");
        assert_eq!(put_upload(&app, "small.txt", b"hi").unwrap(), ("in-small.txt".to_string(), 2));
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// 灯环换了状态：进了「在听」回 Some(true)，出了回 Some(false)，没跨过回 None（ADR 0073 的 listen 事件）。
fn listen_edge(listening: &mut bool, ring: &qcore::RingState) -> Option<bool> {
    let on = *ring == qcore::RingState::Listening;
    (on != *listening).then(|| {
        *listening = on;
        on
    })
}

#[cfg(test)]
mod listen_tests {
    use qcore::RingState;

    #[test]
    fn listen_reports_only_edges() {
        let mut l = false;
        let seen: Vec<_> = [RingState::Idle, RingState::Listening, RingState::Listening, RingState::Thinking, RingState::Idle, RingState::Listening]
            .iter()
            .map(|r| super::listen_edge(&mut l, r))
            .collect();
        assert_eq!(seen, [None, Some(true), None, Some(false), None, Some(true)]);
    }
}
