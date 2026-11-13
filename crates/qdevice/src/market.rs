//! 把集市接到屏上：屏发 `MarketReq`，这里叫 `qconsole::market` 去做，做完用 `MarketHandle` 写回屏。
//! 开机一分钟后拉一次列表，以后每天一次；拉完照停用单停 app，自动装不加权限的更新（ADR 0037 第 8、10 条）。

use qconsole::market::{Market, Step, Update};
use qscreen::{MarketHandle, MarketReq, MarketStep};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(24 * 3600);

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

async fn install(m: &Market, h: &MarketHandle, name: &str, via: &str) {
    h.update(|v| v.busy = Some((name.to_string(), MarketStep::Download, Instant::now())));
    let h2 = h.clone();
    let n = name.to_string();
    let step = move |s: Step| h2.update(|v| v.busy = Some((n.clone(), step_of(s), Instant::now())));
    let r = m.install(name, via, &step).await;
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
                    install(m, h, &name, "集市（自动更新）").await;
                }
            }
        }
    }
}

/// 起集市：回屏发请求用的那个函数。
pub fn start(m: Market, h: MarketHandle) -> Arc<dyn Fn(MarketReq) + Send + Sync> {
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
    let rt = tokio::runtime::Handle::current();
    Arc::new(move |req: MarketReq| {
        let (m, h, one) = (m.clone(), h.clone(), one.clone());
        rt.spawn(async move {
            let _one = one.lock().await;
            match req {
                MarketReq::Refresh => refresh(&m, &h).await,
                MarketReq::Install(name) => install(&m, &h, &name, "集市").await,
            }
        });
    })
}
