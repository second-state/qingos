//! 系统能力 `qing.build`（docs/adr/0063）：把工作区里一个 app 的源码发到产品配置写的编译服务，拿回包，装上，打开。
//!
//! 包没签名，所以只在开发者模式下登记（dragon 12-04 定），装包走开发机推送的那条路（ADR 0034）。
//! 没登录或者令牌不认时开始登录：屏上一张卡写着码和网址，后台照间隔问，登录好了再来一张卡。

use qcore::said::both;
use crate::workspace::{rel, Workspace, KEEP};
use anyhow::Result;
use async_trait::async_trait;
use qcore::build::{self, BuildCfg, Built, Login, Poll};
use qcore::project::Step;
use qcore::bus::{Bus, Event};
use qcore::capability::{Capability, Effect, Outcome};
use qcore::types::{Risk, ToolSpec};
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 源码打成 tar 最多多大。
const TAR_MAX: usize = 4 << 20;
/// 一次登录最多等多久。GitHub 的设备码 15 分钟过期。
const LOGIN_FOR: Duration = Duration::from_secs(15 * 60);

/// 装一个包：和控制台的 `/api/apps/push` 同一条路。回 `{name, state}`。
pub type InstallFn = Arc<dyn Fn(Vec<u8>) -> Pin<Box<dyn Future<Output = Result<Value>> + Send>> + Send + Sync>;

#[derive(Clone)]
pub struct Build {
    ws: Arc<Workspace>,
    cfg: BuildCfg,
    bus: Bus,
    install: InstallFn,
    /// 正在等人输码的那次登录，什么时候开始的。
    login: Arc<Mutex<Option<(Login, Instant)>>>,
}

impl Build {
    pub fn new(ws: Arc<Workspace>, cfg: BuildCfg, bus: Bus, install: InstallFn) -> Self {
        Build { ws, cfg, bus, install, login: Arc::default() }
    }

    /// 开始登录，后台照间隔问。已经有一次没过期的，就还用它（屏上的码不换）。
    async fn start_login(&self) -> Result<Login> {
        if let Some((l, at)) = self.login.lock().unwrap().clone() {
            if at.elapsed() < LOGIN_FOR {
                return Ok(l);
            }
        }
        let l = build::login_start(&self.cfg).await?;
        *self.login.lock().unwrap() = Some((l.clone(), Instant::now()));
        let (cfg, bus, slot, mine) = (self.cfg.clone(), self.bus.clone(), self.login.clone(), l.clone());
        tokio::spawn(async move {
            let t0 = Instant::now();
            let said = loop {
                tokio::time::sleep(Duration::from_secs(mine.interval)).await;
                if t0.elapsed() > LOGIN_FOR {
                    break both("the sign-in code expired. Build again to get a new one", "登录的码过期了。再编一次会给新的码");
                }
                match build::login_poll(&cfg, &mine.device_code).await {
                    Ok(Poll::Pending) => continue,
                    Ok(Poll::Done { token, login }) => match build::save_token(&cfg, &token) {
                        Ok(()) => break if login.is_empty() { both("signed in", "登录好了，可以编了") } else { both(format!("{login} signed in"), format!("{login} 登录好了，可以编了")) },
                        Err(e) => break both(format!("signed in, but cannot save the token: {e:#}"), format!("登录好了，令牌存不下：{}", qcore::said::zh(&e))),
                    },
                    Err(e) => break both(format!("sign-in failed: {e:#}"), format!("登录没成：{}", qcore::said::zh(&e))),
                }
            };
            eprintln!("[build] {said}");
            let mut slot = slot.lock().unwrap();
            if slot.as_ref().is_some_and(|(l, _)| l.device_code == mine.device_code) {
                *slot = None;
            }
            bus.emit(Event::Card(qcore::card::Card::text(said.zh(), said.zh())));
        });
        Ok(l)
    }

    /// 要登录：给模型的结果加一张写着码和网址的卡。
    async fn need_login(&self, why: &str) -> Result<Outcome> {
        let l = self.start_login().await?;
        let body = format!("{why}。在手机上打开 {}，输入 {}", l.verification_uri, l.user_code);
        let card = qcore::card::Card::text(body.clone(), format!("{why}。屏上有登录的码")).pinned();
        Ok(Outcome::with_card(
            json!({ "need_login": true, "verification_uri": l.verification_uri, "user_code": l.user_code, "next": "屏上有码和网址。人登录好了，屏上会说一声，那时再编" }),
            "要先登录才能编",
            Effect::None,
            card,
        ))
    }
}

/// 头尾各留 `keep` 字节，中间写丢了多少。
fn clip(s: &str, keep: usize) -> String {
    if s.len() <= keep * 2 {
        return s.to_string();
    }
    let head = s.char_indices().take_while(|(i, _)| *i < keep).last().map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
    let from = s.len() - keep;
    let tail = s.char_indices().find(|(i, _)| *i >= from).map(|(i, _)| i).unwrap_or(s.len());
    format!("{}\n……（中间丢了 {} 字节）……\n{}", &s[..head], tail - head, &s[tail..])
}

#[async_trait]
impl Capability for Build {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.build",
            "把工作区里的一个 app 编出来，装上，打开",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "app 的目录，工作区里的相对路径。里面要有 Cargo.toml 和 app.toml。只发 Cargo.toml、Cargo.lock、app.toml、src/、assets/，build.rs 不发" } },
                "required": ["path"]
            }),
        )
        // 源码离开设备：第一次问人，之后按授权做。
        .risk(Risk::Remote)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        if !qcore::dev_mode() {
            anyhow::bail!("编出来的包没签名，只在开发者模式下能装。先开开发者模式");
        }
        self.make(rel(&args)?).await
    }
}

impl Build {
    fn progress(&self, dir: &str, step: Step) {
        self.bus.emit(Event::Progress { dir: dir.to_string(), step });
    }

    /// 编工作区里的一个目录，装上，打开。`qing.build` 和项目页的「退回上一版」共用。
    pub async fn make(&self, path: &str) -> Result<Outcome> {
        let Some(token) = build::read_token(&self.cfg) else {
            return self.need_login("编之前要登录").await;
        };
        self.progress(path, Step::Building);
        let r = self.send(path, token).await;
        if let Err(e) = &r {
            self.progress(path, Step::Failed(qcore::said::zh(e)));
        }
        r
    }

    async fn send(&self, path: &str, token: String) -> Result<Outcome> {
        let tar = self.ws.tar_app(path, TAR_MAX).await?;
        let size = tar.len();
        match build::build(&self.cfg, &token, tar).await? {
            Built::Package(pkg) => {
                let r = (self.install)(pkg).await?;
                let name = r["name"].as_str().unwrap_or("?").to_string();
                let state = r["state"].as_str().unwrap_or("?").to_string();
                eprintln!("[build] {path} ({size} bytes of source) built: {name} {state}");
                let done = matches!(state.as_str(), "installed" | "updated");
                if done {
                    // 玩着改要从前台的 app 找回目录（ADR 0063 第 7 条）。
                    if let Err(e) = qcore::project::Map::default().record(path, &name) {
                        eprintln!("[build] cannot record that {name} comes from {path}: {e:#}");
                    }
                    self.progress(path, Step::Installed(name.clone()));
                } else {
                    self.progress(path, Step::Idle);
                }
                let next = match state.as_str() {
                    "declined" => "人在屏上没让装",
                    "timeout" => "屏上问装不装，没人按",
                    _ => "装好了，已经打开",
                };
                Ok(Outcome::silent(json!({ "ok": done, "app": name, "state": state, "next": next }), format!("编了 {path}：{state}"), Effect::Reversible))
            }
            Built::Failed(log) => {
                eprintln!("[build] {path} did not compile");
                let log = clip(&log, KEEP);
                self.progress(path, Step::Failed(log.clone()));
                Ok(Outcome::silent(json!({ "ok": false, "log": log }), format!("编 {path} 没编过"), Effect::None))
            }
            Built::Unauthorized => {
                build::forget_token(&self.cfg);
                self.progress(path, Step::Idle);
                self.need_login("登录过期了，要重新登录").await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clip;

    #[test]
    fn clip_keeps_head_and_tail() {
        assert_eq!(clip("短的", 100), "短的");
        let s = format!("{}{}{}", "头".repeat(10), "x".repeat(1000), "尾".repeat(10));
        let c = clip(&s, 30);
        assert!(c.starts_with("头头头头头头头头头头"), "{c}");
        assert!(c.ends_with("尾尾尾尾尾尾尾尾尾尾"), "{c}");
        assert!(c.contains("中间丢了"));
    }
}
