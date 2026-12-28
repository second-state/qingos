//! 「网站」那一栏的运行时这头（ADR 0040、0081）：网页经低功耗蓝牙把 app 传到掌机。
//!
//! 页开着时：运行时用 mgmt 开控制器、只开低功耗、用会变的私有地址、广播；起蓝牙进程 `qbt` 听连接。
//! 页关了：停蓝牙进程，撤广播，关控制器。开和关排成一队做，后发的不会抢在前面。
//!
//! 网页传来的东西和集市下的一样验：列表要签名对，包的 sha256 要对上列表，本机码在设备上从 .wasm 编。
//! 要权限的 app 在屏上列出来，人按「安装」才装。

use super::{covers, show, step_of};
use qbt::web::{Error, Step as WebStep};
use qconsole::market::{Market, Step};
use qcore::config::BluetoothCfg;
use qscreen::{MarketHandle, MarketStep, SiteView};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// 屏发来的：开、关这一栏；人对「要权限」的回答。
pub enum Msg {
    Open(bool),
    Answer(bool),
}

/// 起排队做事的那个任务。屏的请求送进回来的这个口子，不等。
pub fn start(m: Arc<Market>, h: MarketHandle, one: Arc<tokio::sync::Mutex<()>>, cfg: BluetoothCfg) -> mpsc::UnboundedSender<Msg> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if let Msg::Open(true) = msg {
                session(&mut rx, &m, &h, &one, &cfg).await;
            }
        }
    });
    tx
}

/// 从 /dev/urandom 拿 n 个字节。拿不到就不开蓝牙。
fn random(n: usize) -> std::io::Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

/// 屏上的六位数。
fn new_code() -> std::io::Result<String> {
    let b = random(4)?;
    Ok(format!("{:06}", u32::from_le_bytes([b[0], b[1], b[2], b[3]]) % 1_000_000))
}

fn say_code(code: &str) {
    // 只在开发者模式下记：QEMU 里的验收脚本从日志里读它。平时屏上才有。
    if qcore::dev_mode() {
        eprintln!("[bt] code {code}");
    }
}

fn fail(h: &MarketHandle, zh: &str, en: &str) {
    let t = if h.en() { en } else { zh };
    h.update(|v| v.site.note = t.to_string());
}

/// 开着这一栏的一段：开蓝牙，等网页，收到就装，直到屏说关。
async fn session(rx: &mut mpsc::UnboundedReceiver<Msg>, m: &Arc<Market>, h: &MarketHandle, one: &Arc<tokio::sync::Mutex<()>>, cfg: &BluetoothCfg) {
    let (code, irk) = match (new_code(), random(16)) {
        (Ok(c), Ok(k)) => (c, k),
        _ => return fail(h, "拿不到随机数，蓝牙没开。", "No random numbers. Bluetooth did not start."),
    };
    h.update(|v| v.site = SiteView::default());
    let name = cfg.name.clone();
    let up = tokio::task::spawn_blocking(move || advertise(&irk, &name)).await;
    if let Err(e) = up.map_err(anyhow::Error::from).and_then(|r| r) {
        eprintln!("[bt] cannot turn on: {e:#}");
        stop().await;
        return fail(h, "蓝牙开不了。细节在日志里。", "Bluetooth did not start. The log has the details.");
    }
    let spawned = qmcp::isolate::spawn(&qmcp::isolate::Spec {
        name: "bt".into(),
        command: cfg.command.clone(),
        args: vec!["--name".into(), cfg.name.clone()],
        uid: cfg.uid,
        memory_mb: cfg.memory_mb,
        // 蓝牙的 socket 只在最初的网络命名空间里有，不能另开一个。它没有 IP 的网可用：设备上不给它地址。
        network: true,
        extra_env: vec![],
        pass_fd: None,
        confine: None,
    });
    let mut child = match spawned {
        Ok(s) => s.child,
        Err(e) => {
            eprintln!("[bt] cannot start the bluetooth process {}: {e:#}", cfg.command);
            stop().await;
            return fail(h, "蓝牙进程起不来。细节在日志里。", "The Bluetooth process did not start. The log has the details.");
        }
    };
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        stop().await;
        return;
    };
    // 往蓝牙进程写的都经这个口子：装的任务也要写装到哪一步。
    let (to_bt, mut out) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut stdin = stdin;
        while let Some(v) = out.recv().await {
            if stdin.write_all(format!("{v}\n").as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let mut code = code;
    let _ = to_bt.send(json!({ "cmd": "code", "code": code }));
    say_code(&code);
    h.update(|v| v.site.code = code.clone());
    eprintln!("[bt] the Web tab is open: advertising");
    let mut lines = BufReader::new(stdout).lines();
    // 等人回答的那个：名字和包。
    let mut asking: Option<(String, Vec<u8>)> = None;
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                None | Some(Msg::Open(false)) => break,
                Some(Msg::Open(true)) => {}
                Some(Msg::Answer(yes)) => {
                    let Some((name, pkg)) = asking.take() else { continue };
                    if yes {
                        install(m, h, one, &to_bt, name, pkg);
                    } else {
                        eprintln!("[bt] the person did not allow {name}");
                        let _ = to_bt.send(json!({ "cmd": "error", "code": Error::Declined as u8, "msg": "declined on the device" }));
                    }
                }
            },
            line = lines.next_line() => {
                let Ok(Some(line)) = line else {
                    eprintln!("[bt] the bluetooth process stopped");
                    fail(h, "蓝牙进程停了。离开这一页再回来。", "The Bluetooth process stopped. Leave this page and come back.");
                    break;
                };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                match v["event"].as_str() {
                    Some("ready") => eprintln!("[bt] the bluetooth process is listening"),
                    Some("error") => eprintln!("[bt] bluetooth process: {}", v["what"].as_str().unwrap_or("?")),
                    Some("connected") => {
                        eprintln!("[bt] a web page connected");
                        h.update(|v| { v.site.connected = true; v.site.opened = false; v.site.done = None; v.site.note.clear(); });
                    }
                    Some("gone") => {
                        eprintln!("[bt] the web page disconnected");
                        // 网页走了，不再问装不装。
                        asking = None;
                        h.update(|v| { v.site.connected = false; v.site.opened = false; v.site.ask = None; });
                    }
                    Some("hello") => {
                        eprintln!("[bt] the web page gave the right code");
                        h.update(|v| v.site.opened = true);
                    }
                    Some("locked") => {
                        // 错满了三次：换一个数，屏上也换。
                        match new_code() {
                            Ok(c) => code = c,
                            Err(_) => break,
                        }
                        eprintln!("[bt] wrong code three times: changed the code");
                        say_code(&code);
                        let _ = to_bt.send(json!({ "cmd": "code", "code": code }));
                        h.update(|v| v.site.code = code.clone());
                    }
                    Some("drop") => {
                        // 错满了的、多出来的连接：蓝牙进程断不了，这里用 mgmt 断。
                        let addr = v["addr"].as_str().unwrap_or("").to_string();
                        let kind = v["type"].as_u64().unwrap_or(0) as u8;
                        tokio::task::spawn_blocking(move || disconnect(&addr, kind));
                    }
                    Some("offer") => {
                        if let Some(ask) = offer(m, h, one, &to_bt, &v) {
                            asking = Some(ask);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    drop(to_bt);
    let _ = child.kill().await;
    writer.abort();
    stop().await;
    eprintln!("[bt] the Web tab is closed: advertising stopped, controller off");
}

/// 网页传齐了一个 app：验列表、找这一项、看要不要权限。要的话回给调的人去等回答。
fn offer(m: &Arc<Market>, h: &MarketHandle, one: &Arc<tokio::sync::Mutex<()>>, to_bt: &mpsc::UnboundedSender<Value>, v: &Value) -> Option<(String, Vec<u8>)> {
    let refuse = |e: Error, why: &str| {
        eprintln!("[bt] not installing what the web page sent: {why}");
        let _ = to_bt.send(json!({ "cmd": "error", "code": e as u8, "msg": why }));
        None
    };
    let name = v["name"].as_str().unwrap_or("").to_string();
    let b = |k: &str| v[k].as_str().and_then(qbt::b64::decode);
    let Some(pkg) = b("pkg") else { return refuse(Error::Order, "bad package") };
    // 网页带了列表：签名对、又比掌机上的新，才收下（和附近的掌机给的一样，ADR 0043）。
    if let (Some(list), Some(sig)) = (b("list"), b("sig")) {
        let Ok(sig) = String::from_utf8(sig) else { return refuse(Error::List, "signature is not text") };
        let seq = match qcore::market::List::parse(&list) {
            Ok(l) => l.seq,
            Err(_) => return refuse(Error::List, "list does not parse"),
        };
        if seq > m.disk.seq() {
            if let Err(e) = m.take(&list, &sig) {
                eprintln!("[bt] refused the list from the web page: {e:#}");
                return refuse(Error::List, "list signature is wrong");
            }
            eprintln!("[bt] took the market list from the web page, seq {seq}");
            show(m, h);
        }
    }
    let e = match m.installable(&name) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("[bt] cannot install {name}: {err:#}");
            return refuse(Error::NotListed, "not in the list, or cannot be installed");
        }
    };
    // 先在这里对一遍 sha256，网页能知道是哪儿错了。装的时候还会再对一遍。
    if qconsole::ota::hex(&Sha256::digest(&pkg)) != e.sha256.to_lowercase() {
        return refuse(Error::Hash, "package sha256 does not match the list");
    }
    let old = m.disk.records().get(&name).map(|r| r.perms.clone());
    let needs_ok = match &old {
        None => e.permissions.any(),
        Some(p) => e.permissions.adds_to(p),
    };
    if needs_ok {
        eprintln!("[bt] {name} needs permissions: waiting for the person");
        let _ = to_bt.send(json!({ "cmd": "step", "step": WebStep::Ask as u8 }));
        h.update(|v| v.site.ask = Some(name.clone()));
        return Some((name, pkg));
    }
    install(m, h, one, to_bt, name, pkg);
    None
}

/// 装：和集市的一样，一次只装一个。在装别的就回「忙」。
fn install(m: &Arc<Market>, h: &MarketHandle, one: &Arc<tokio::sync::Mutex<()>>, to_bt: &mpsc::UnboundedSender<Value>, name: String, pkg: Vec<u8>) {
    let Ok(guard) = one.clone().try_lock_owned() else {
        let _ = to_bt.send(json!({ "cmd": "error", "code": Error::Busy as u8, "msg": "busy installing something else" }));
        return;
    };
    let (m, h, to_bt) = (m.clone(), h.clone(), to_bt.clone());
    tokio::spawn(async move {
        let _one = guard;
        h.update(|v| v.busy = Some((name.clone(), MarketStep::Check, Instant::now())));
        let (h2, n, t2) = (h.clone(), name.clone(), to_bt.clone());
        let step = move |s: Step| {
            h2.update(|v| v.busy = Some((n.clone(), step_of(s), Instant::now())));
            let w = match s {
                Step::Download => WebStep::Received,
                Step::Check => WebStep::Check,
                Step::Prepare => WebStep::Prepare,
                Step::Install => WebStep::Install,
            };
            let _ = t2.send(json!({ "cmd": "step", "step": w as u8 }));
        };
        let r = m.install_bytes(&name, "bluetooth (website)", pkg, &step).await;
        let ok = r.is_ok();
        match r {
            Ok(_) => {
                let _ = to_bt.send(json!({ "cmd": "done" }));
                h.update(|v| { v.site.done = Some(name.clone()); v.site.note.clear(); });
            }
            Err(e) => {
                eprintln!("[bt] installing {name} failed: {e:#}");
                let _ = to_bt.send(json!({ "cmd": "error", "code": Error::Install as u8, "msg": "install failed on the device" }));
                fail(&h, "网页传来的没装上。细节在日志里。", "What the web page sent did not install. The log has the details.");
            }
        }
        show(&m, &h);
        h.done(&name, ok);
        covers(&m, &h).await;
    });
}

#[cfg(target_os = "linux")]
fn advertise(irk: &[u8], name: &str) -> anyhow::Result<()> {
    use anyhow::Context;
    let mut k = [0u8; 16];
    k.copy_from_slice(irk);
    let mg = qbt::mgmt::Mgmt::open().context("cannot open mgmt")?;
    let idx = mg.first_index()?.context("there is no bluetooth controller")?;
    let info = mg.info(idx)?;
    eprintln!("[bt] controller hci{idx}: address {}, version {}, manufacturer {}", info.address_text(), info.version, info.manufacturer);
    mg.advertise(idx, k, &qbt::adv_data(qbt::SERVICE), &qbt::scan_rsp(name))?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn advertise(_irk: &[u8], _name: &str) -> anyhow::Result<()> {
    anyhow::bail!("bluetooth is only on Linux")
}

/// 断开一条连接。地址是蓝牙进程给的 12 位十六进制（内核原样的字节）。
#[cfg(target_os = "linux")]
fn disconnect(addr: &str, kind: u8) {
    let b: Vec<u8> = (0..addr.len() / 2).filter_map(|i| addr.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    let (Ok(a), 1 | 2) = (<[u8; 6]>::try_from(b.as_slice()), kind) else {
        return eprintln!("[bt] bad address to disconnect: {addr}");
    };
    let r = qbt::mgmt::Mgmt::open().map_err(qbt::mgmt::Fail::from).and_then(|mg| match mg.first_index()? {
        Some(idx) => mg.disconnect(idx, a, kind),
        None => Ok(()),
    });
    match r {
        Ok(()) => eprintln!("[bt] disconnected one connection"),
        Err(e) => eprintln!("[bt] cannot disconnect: {e}"),
    }
}

#[cfg(not(target_os = "linux"))]
fn disconnect(_addr: &str, _kind: u8) {}

/// 撤广播、关控制器。出了错只记下：页已经关了。
async fn stop() {
    #[cfg(target_os = "linux")]
    {
        let r = tokio::task::spawn_blocking(|| -> anyhow::Result<()> {
            let mg = qbt::mgmt::Mgmt::open()?;
            if let Some(idx) = mg.first_index()? {
                mg.stop(idx)?;
            }
            Ok(())
        })
        .await;
        if let Ok(Err(e)) = r {
            eprintln!("[bt] cannot turn off the controller: {e:#}");
        }
    }
}
