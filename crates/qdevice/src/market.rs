//! 把集市接到屏上：屏发 `MarketReq`，这里叫 `qconsole::market` 去做，做完用 `MarketHandle` 写回屏。
//! 开机一分钟后拉一次列表，以后每天一次；拉完照停用单停 app，自动装不加权限的更新（ADR 0037 第 8、10 条）。

mod site;

use qconsole::market::{Market, Step, Update};
use qconsole::nearby;
use qscreen::{MarketHandle, MarketPeer, MarketReq, MarketStep};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(24 * 3600);
/// 「附近」开着时多久找一次附近的掌机（ADR 0043 第 2 条）。
const LOOK_EVERY: Duration = Duration::from_secs(4);
/// 手动加的附近的掌机（开发者模式下控制台的 /api/nearby）。QEMU 不过组播，靠这个。
static EXTRA: Mutex<Vec<SocketAddr>> = Mutex::new(Vec::new());

/// 手动加一台附近的掌机：地址:端口，要是局域网的地址。
pub fn add_peer(addr: &str) -> bool {
    match addr.trim().parse::<SocketAddr>() {
        Ok(a) if nearby::near(a.ip()) => {
            let mut g = EXTRA.lock().unwrap();
            if !g.contains(&a) {
                g.push(a);
            }
            eprintln!("[nearby] 手动加了一台：{a}");
            true
        }
        _ => false,
    }
}

fn step_of(s: Step) -> MarketStep {
    match s {
        Step::Download => MarketStep::Download,
        Step::Check => MarketStep::Check,
        Step::Prepare => MarketStep::Prepare,
        Step::Install => MarketStep::Install,
    }
}

/// 把状态盘上的列表、记录、谁装不了写到屏上。
fn show(m: &Market, h: &MarketHandle) {
    let list = m.disk.list();
    let records = m.disk.records();
    let blocked = list.iter().flat_map(|l| l.apps.iter()).filter_map(|e| m.blocked(e).map(|b| (e.name.clone(), b))).collect();
    h.update(|v| {
        v.list = list;
        v.records = records;
        v.blocked = blocked;
    });
}

/// 列表里还没画上的封面：拿来交给屏。拿不到就画名字的第一个字。
async fn covers(m: &Market, h: &MarketHandle) {
    let Some(list) = m.disk.list() else { return };
    for e in &list.apps {
        if h.has_cover(&e.name) {
            continue;
        }
        if let Ok(bytes) = m.cover(e).await {
            h.cover(&e.name, &bytes);
        }
    }
}

async fn install(m: &Market, h: &MarketHandle, name: &str, via: &str, peer: Option<SocketAddr>) {
    h.update(|v| v.busy = Some((name.to_string(), MarketStep::Download, Instant::now())));
    let h2 = h.clone();
    let n = name.to_string();
    let step = move |s: Step| h2.update(|v| v.busy = Some((n.clone(), step_of(s), Instant::now())));
    let r = m.install_from(name, via, peer, &step).await;
    if let Err(e) = &r {
        eprintln!("[market] 装 {name} 没成：{e:#}");
    }
    show(m, h);
    h.done(name, r.is_ok());
}

async fn refresh(m: &Market, h: &MarketHandle) {
    h.update(|v| v.refreshing = true);
    let en = h.en();
    let r = m.refresh().await;
    h.update(|v| {
        v.refreshing = false;
        v.note = match (&r, en) {
            (Ok(_), _) => String::new(),
            (Err(_), false) => "拿不到新的集市列表。细节在日志里。".into(),
            (Err(_), true) => "Could not get a new Market list. The log has the details.".into(),
        };
    });
    if let Err(e) = &r {
        eprintln!("[market] 拉列表没成：{e:#}");
    }
    show(m, h);
    covers(m, h).await;
    // 不加权限的更新自动装，app 不在前台时换（ADR 0037 第 8 条）。
    if let Some(list) = m.disk.list() {
        for (name, u) in m.updates(&list) {
            if let Update::Auto(_) = u {
                if h.foreground().as_deref() != Some(name.as_str()) {
                    install(m, h, &name, "集市（自动更新）", None).await;
                }
            }
        }
    }
}

/// 「附近」开着时跑的：分享服务和找附近掌机的循环。关掉就 abort。
struct Near {
    serve: tokio::task::JoinHandle<()>,
    look: tokio::task::JoinHandle<()>,
}

/// mDNS 里替分享服务回时用的名字（`advertise` 按它记）。
#[cfg(target_os = "linux")]
const MDNS_KEY: &str = "qing-nearby";

/// 开「附近」：开分享服务，回 mDNS，每隔一会儿找附近的掌机，问它们有什么能装的（ADR 0043）。
fn near_on(m: &Arc<Market>, h: &MarketHandle, one: &Arc<tokio::sync::Mutex<()>>, me: &str) -> Near {
    let disk = m.disk.clone();
    let serve = tokio::spawn(async move {
        if let Err(e) = nearby::serve(disk).await {
            eprintln!("[nearby] 分享服务停了：{e:#}");
        }
    });
    #[cfg(target_os = "linux")]
    qnet::mdns::advertise(MDNS_KEY, qnet::mdns::Service { kind: nearby::KIND.into(), instance: if me.trim().is_empty() { "QingOS".into() } else { me.trim().chars().take(20).collect() }, port: nearby::PORT, txt: vec!["v=1".into()] });
    let _ = me;
    let (m, h, one) = (m.clone(), h.clone(), one.clone());
    let look = tokio::spawn(async move {
        loop {
            #[cfg(target_os = "linux")]
            let mut found: Vec<(String, SocketAddr)> = tokio::task::spawn_blocking(|| qnet::mdns::browse(nearby::KIND, Duration::from_millis(1500)))
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|(n, a)| (n, SocketAddr::V4(a)))
                .collect();
            #[cfg(not(target_os = "linux"))]
            let mut found: Vec<(String, SocketAddr)> = Vec::new();
            for a in EXTRA.lock().unwrap().iter() {
                if !found.iter().any(|(_, f)| f == a) {
                    found.push((a.to_string(), *a));
                }
            }
            let mut peers = Vec::new();
            for (name, at) in found {
                // 正在装的时候不问：问的时候可能收下新列表。
                let Ok(_one) = one.try_lock() else { continue };
                match nearby::look(&m, at).await {
                    Ok(offers) => peers.push(MarketPeer { name, addr: at.to_string(), apps: offers.into_iter().map(|o| o.name).collect() }),
                    Err(e) => eprintln!("[nearby] 问 {at} 没成：{e:#}"),
                }
            }
            show(&m, &h);
            h.update(|v| v.nearby = peers);
            covers(&m, &h).await;
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
    Near { serve, look }
}

/// 关「附近」。屏叫这个时拿着屏的锁：这里不能碰 `MarketHandle`（找到的掌机由屏自己清）。
fn near_off(n: Near) {
    n.serve.abort();
    n.look.abort();
    #[cfg(target_os = "linux")]
    qnet::mdns::withdraw(MDNS_KEY);
    eprintln!("[nearby] 关了：端口关了，mDNS 撤了");
}

/// 起集市：回屏发请求用的那个函数。`me` 是设备名，附近的掌机看到的就是它。
/// `bt` 是配置的 `[bluetooth]`：有它才有「网站」那一栏（ADR 0080）。
pub fn start(m: Market, h: MarketHandle, me: &str, bt: Option<qcore::config::BluetoothCfg>) -> Arc<dyn Fn(MarketReq) + Send + Sync> {
    let m = Arc::new(m);
    // 一次只做一件：在装的时候点了别的，等装完再做。
    let one = Arc::new(tokio::sync::Mutex::new(()));
    show(&m, &h);
    h.update(|v| v.on = true);
    {
        let (m, h, one) = (m.clone(), h.clone(), one.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            loop {
                {
                    let _one = one.lock().await;
                    refresh(&m, &h).await;
                }
                tokio::time::sleep(EVERY).await;
            }
        });
    }
    let site = bt.map(|cfg| site::start(m.clone(), h.clone(), one.clone(), cfg));
    let rt = tokio::runtime::Handle::current();
    let near: Arc<Mutex<Option<Near>>> = Arc::new(Mutex::new(None));
    let me = me.to_string();
    Arc::new(move |req: MarketReq| {
        let (m, h, one) = (m.clone(), h.clone(), one.clone());
        if let MarketReq::Nearby(on) = req {
            let _rt = rt.enter();
            let mut g = near.lock().unwrap();
            match (on, g.take()) {
                (true, None) => *g = Some(near_on(&m, &h, &one, &me)),
                (true, Some(n)) => *g = Some(n),
                (false, Some(n)) => near_off(n),
                (false, None) => {}
            }
            return;
        }
        // 「网站」那一栏：送进排队的任务，不等。屏叫这个时拿着屏的锁。
        match req {
            MarketReq::Site(on) => {
                if let Some(s) = &site {
                    let _ = s.send(site::Msg::Open(on));
                }
                return;
            }
            MarketReq::SiteAnswer(yes) => {
                if let Some(s) = &site {
                    let _ = s.send(site::Msg::Answer(yes));
                }
                return;
            }
            _ => {}
        }
        rt.spawn(async move {
            let _one = one.lock().await;
            match req {
                MarketReq::Refresh => refresh(&m, &h).await,
                MarketReq::Install(name) => install(&m, &h, &name, "集市", None).await,
                MarketReq::InstallFrom(name, p) => match p.addr.parse::<SocketAddr>() {
                    Ok(at) => install(&m, &h, &name, &format!("附近 {}", p.name), Some(at)).await,
                    Err(_) => eprintln!("[nearby] {} 的地址不对：{}", p.name, p.addr),
                },
                MarketReq::Nearby(_) | MarketReq::Site(_) | MarketReq::SiteAnswer(_) => {}
            }
        });
    })
}
