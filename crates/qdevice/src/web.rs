//! 设备上的网页登录（ADR 0079）：屏上点了「Wi‑Fi 要网页登录」，起浏览器进程去登录页；
//! 它的画面贴进屏上的框，点屏、打的字交给它；每取完一页看一次外网通了没有，通了就关掉它。

use qmcp::browser::{Browser, Cmd, Seen};
use qscreen::{WebHandle, WebReq, WEB_CANVAS};
use std::sync::{Arc, Mutex};

/// 配了 `[browser]`，程序也在。
pub fn installed(cfg: &qcore::Config) -> bool {
    cfg.browser.as_ref().is_some_and(|b| std::path::Path::new(&b.command).is_file())
}

/// 屏要浏览器做的事交到这里。没配 `[browser]`、程序不在：None，屏上照旧说登录不了。
pub fn requests(cfg: &qcore::Config, h: WebHandle) -> Option<Arc<dyn Fn(WebReq) + Send + Sync>> {
    let bcfg = cfg.browser.clone()?;
    if !std::path::Path::new(&bcfg.command).is_file() {
        println!("[browser] the configuration has [browser], but there is no {}: no web sign-in on the device", bcfg.command);
        return None;
    }
    let web = match qnet::web::Web::new(false) {
        Ok(w) => w,
        Err(e) => {
            println!("[browser] cannot start the network for the browser: {e:#}");
            crate::WEB_CAN.store(false, std::sync::atomic::Ordering::SeqCst);
            return None;
        }
    };
    qcore::canvas::allow(WEB_CANVAS, true);
    let fonts = cfg.screen.fonts.clone();
    let running: Arc<Mutex<Option<Browser>>> = Arc::new(Mutex::new(None));
    // 屏的线程拿着屏的锁调过来：这里只排队，不碰屏。事在运行时的一个任务里按顺序做。
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<WebReq>();
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            handle(req, &bcfg, &fonts, &web, &h, &running);
        }
    });
    Some(Arc::new(move |req: WebReq| {
        let _ = tx.send(req);
    }))
}

fn handle(req: WebReq, bcfg: &qcore::config::BrowserCfg, fonts: &[String], web: &qnet::web::Web, h: &WebHandle, running: &Arc<Mutex<Option<Browser>>>) {
    {
        let mut now = running.lock().unwrap();
        let cmd = match req {
            WebReq::Open => {
                // 去的是检测时被拦的那个地址：网关把它引到登录页。记着的登录页地址可能带着过期的会话号。
                let url = crate::LOGIN_VIA.lock().unwrap().clone().unwrap_or_else(|| qnet::portal::URLS[0].to_string());
                let on = seen(h.clone(), running.clone());
                *now = match qmcp::browser::start(bcfg, fonts, h.en(), web.clone(), on) {
                    Ok(b) => {
                        println!("[browser] the browser process started (pid {}, {})", b.pid, if b.isolated { "isolated" } else { "not isolated: the runtime is not root" });
                        Some(b)
                    }
                    Err(e) => {
                        println!("[browser] cannot start the browser process: {e:#}");
                        let en = h.en();
                        h.update(|w| {
                            w.loading = false;
                            w.note = if en { "The browser did not start.".into() } else { "浏览器起不来。".into() };
                        });
                        None
                    }
                };
                Cmd::Open(url)
            }
            WebReq::Close => {
                if now.take().is_some() {
                    println!("[browser] the browser process is closed");
                }
                drop(now);
                // 有的网关放行要几秒：人关页时再测一次。
                recheck(h.clone(), running.clone());
                return;
            }
            WebReq::Back => Cmd::Back,
            WebReq::Size { w, h, scale } => Cmd::Size { w, h, scale },
            WebReq::Touch { x, y, phase } => Cmd::Touch { x, y, phase },
            WebReq::Text(t) => Cmd::Text(t),
            WebReq::Blur => Cmd::Blur,
        };
        if let Some(b) = now.as_ref() {
            b.send(cmd);
        }
    }
}

/// 地址里的主机。屏上和日志里只写它：整个地址里常带着本机的 MAC、会话号。
fn host_of(url: &str) -> String {
    url.split("://").nth(1).and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or_default().to_string()
}

/// 登录成了没有，不看页上写了什么：再测一次外网。通了就关掉浏览器。
fn recheck(h: WebHandle, running: Arc<Mutex<Option<Browser>>>) {
    tokio::spawn(async move {
        if crate::portal_check().await == qnet::portal::Check::Open {
            println!("[browser] web sign-in done: the internet is reachable");
            running.lock().unwrap().take();
            h.close();
            crate::after_login();
        }
    });
}

/// 浏览器交回来的东西怎么办。
fn seen(h: WebHandle, running: Arc<Mutex<Option<Browser>>>) -> Arc<dyn Fn(Seen) + Send + Sync> {
    Arc::new(move |s: Seen| match s {
        Seen::Frame { w, h, rgba } => {
            // 框换了大小、键盘盖着时贴不上：不要紧，框回来时浏览器会再交一帧。
            let _ = qcore::canvas::put(WEB_CANVAS, w, h, &rgba, "");
        }
        Seen::Page { url, title, loading, back } => h.update(|w| {
            w.title = title;
            w.host = host_of(&url);
            w.loading = loading;
            w.back = back;
            if loading {
                w.note.clear();
            }
        }),
        Seen::Input { kind, value } => h.input(&kind, &value),
        Seen::Alert(text) => h.update(|w| w.note = text),
        Seen::Loaded { url, status } => {
            println!("[browser] page loaded: {} ({status})", host_of(&url));
            recheck(h.clone(), running.clone());
        }
        // 读网页的才有。
        Seen::Shown(_) => {}
        Seen::Gone(why) => {
            println!("[browser] {why}");
            running.lock().unwrap().take();
            let en = h.en();
            h.update(|w| {
                w.loading = false;
                w.note = if en { "The browser stopped. Close this page and try again.".into() } else { "浏览器停了。关掉这一页，再试一次。".into() };
            });
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_host_is_shown() {
        assert_eq!(super::host_of("http://10.0.0.1:8080/login?mac=aa:bb&sid=9"), "10.0.0.1:8080");
        assert_eq!(super::host_of("https://portal.example.com"), "portal.example.com");
        assert_eq!(super::host_of("about:blank"), "");
    }
}
