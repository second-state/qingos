//! 身体接口的运行时这头（docs/adr/0049）。
//!
//! 通道 [`frame::BODY`] 上：
//! - 运行时每 `beat_ms` 发一次心跳，带运行时的状态（正常或者停着）。
//! - 对面 `lost_ms` 没心跳，运行时记一行，不再给它发命令。对面那头也看运行时的心跳，断了自己进安全状态。
//! - 总线上的全部停下发给对面。对面 `halt_ack_ms` 内没回「停了」，记一行错。
//! - 对面发来全部停下（它的急停键、它看到的危险），运行时发到总线，回「停了」。
//! - 「做什么」和「目标」从 [`Body::task`]、[`Body::target`] 发。对面停着、没心跳时不发。
//!
//! 对面从来没说过话（比如小黄鸭现在的固件不认通道 2），就当没有身体，什么也不报。

use qcore::said::both;
use anyhow::{bail, Result};
use qbody::{Change, Msg, Progress, State, Watch};
use qcore::config::BodyCfg;
use qcore::{Bus, Event};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// 对面是谁、现在怎样。
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// 对面报的名字和版本。没说过 Hello 是空的。
    pub name: String,
    pub version: String,
    /// 现在有没有对面的心跳。
    pub alive: bool,
    /// 对面心跳里报的状态。
    pub state: Option<State>,
    /// 对面最后一次报的健康（JSON）。
    pub health: Option<String>,
}

struct Inner {
    status: Status,
    watch: Watch,
    /// 运行时自己停着：总线上全部停下了，还没继续。
    halted: bool,
    /// 发了全部停下，等「停了」的时限。
    ack_due: Option<Instant>,
    next_id: u32,
    /// 系统的速度上限（百分之几），对面连上、重连上时再发。
    speed_pct: u8,
}

/// 运行时这头的身体接口。
pub struct Body {
    name: String,
    out: UnboundedSender<Vec<u8>>,
    inner: Mutex<Inner>,
    /// 对面报的「做什么」做到哪了。
    progress: broadcast::Sender<(u32, Progress, String)>,
}

impl Body {
    /// 起身体接口。`out` 出通道 2 的帧内容，`inp` 进对面发来的通道 2 的帧内容。
    pub fn start(
        name: impl Into<String>,
        out: UnboundedSender<Vec<u8>>,
        mut inp: UnboundedReceiver<Vec<u8>>,
        bus: Bus,
        cfg: &BodyCfg,
    ) -> Arc<Self> {
        let body = Arc::new(Body {
            name: name.into(),
            out,
            inner: Mutex::new(Inner {
                status: Status::default(),
                watch: Watch::new(Duration::from_millis(cfg.lost_ms)),
                halted: false,
                ack_due: None,
                next_id: 1,
                speed_pct: qcore::body::SPEED_DEFAULT,
            }),
            progress: broadcast::channel(64).0,
        });
        body.send(&hello());

        // 心跳和时限。
        {
            let body = body.clone();
            let every = Duration::from_millis(cfg.beat_ms.max(1));
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(every);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut seq = 0u32;
                loop {
                    tick.tick().await;
                    if body.out.is_closed() {
                        return;
                    }
                    let now = Instant::now();
                    let state = {
                        let mut i = body.inner.lock().unwrap();
                        if i.watch.check(now) == Some(Change::Lost) {
                            i.status.alive = false;
                            eprintln!("[body] {}: no heartbeat for {} ms, no more commands sent", body.name, i.watch.lost().as_millis());
                        }
                        if i.ack_due.is_some_and(|t| now > t) {
                            i.ack_due = None;
                            eprintln!("[body] {}: sent stop, but no \"stopped\" reply", body.name);
                        }
                        if i.halted {
                            State::Halted
                        } else {
                            State::Ready
                        }
                    };
                    body.send(&Msg::Beat { seq, state });
                    seq = seq.wrapping_add(1);
                }
            });
        }

        // 总线上的全部停下、继续。
        {
            let body = body.clone();
            let mut rx = bus.subscribe();
            let ack = Duration::from_millis(cfg.halt_ack_ms);
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(Event::Halt) => {
                            {
                                let mut i = body.inner.lock().unwrap();
                                i.halted = true;
                                if i.status.alive {
                                    i.ack_due = Some(Instant::now() + ack);
                                }
                            }
                            body.send(&Msg::Halt);
                        }
                        Ok(Event::Resume) => body.inner.lock().unwrap().halted = false,
                        Ok(Event::Quit) | Err(RecvError::Closed) => return,
                        _ => {}
                    }
                }
            });
        }

        // 对面说的。
        {
            let body = body.clone();
            tokio::spawn(async move {
                while let Some(p) = inp.recv().await {
                    match Msg::decode(&p) {
                        Some(m) => body.got(m, &bus),
                        None => eprintln!("[body] {}: unknown frame ({} bytes)", body.name, p.len()),
                    }
                }
            });
        }
        body
    }

    fn got(&self, m: Msg, bus: &Bus) {
        match m {
            Msg::Hello { proto, name, version } => {
                if proto != qbody::msg::PROTO {
                    eprintln!("[body] {}: the other side uses protocol v{proto}, this side uses v{}", self.name, qbody::msg::PROTO);
                }
                eprintln!("[body] {}: the other side is {name} {version}", self.name);
                let mut i = self.inner.lock().unwrap();
                i.status.name = name;
                i.status.version = version;
            }
            Msg::Beat { state, .. } => {
                let came = {
                    let mut i = self.inner.lock().unwrap();
                    let came = i.watch.beat(Instant::now()) == Some(Change::Came);
                    i.status.alive = true;
                    if i.status.state != Some(state) {
                        if i.status.state.is_some() || state != State::Ready {
                            eprintln!("[body] {}: the other side is {}", self.name, state.name());
                        }
                        i.status.state = Some(state);
                    }
                    came
                };
                if came {
                    eprintln!("[body] {}: heartbeat received", self.name);
                    // 对面可能刚起来，没听到开头那句，也不知道系统的上限。
                    self.send(&hello());
                    let speed_pct = self.inner.lock().unwrap().speed_pct;
                    self.send(&Msg::Limits { speed_pct });
                }
            }
            Msg::Halt => {
                eprintln!("[body] {}: the other side asks for a full stop", self.name);
                self.send(&Msg::Halted);
                bus.emit(Event::Halt);
            }
            Msg::Halted => {
                self.inner.lock().unwrap().ack_due = None;
                eprintln!("[body] {}: the other side stopped", self.name);
            }
            Msg::TaskState { id, progress, note } => {
                let what = match progress {
                    Progress::Accepted => "accepted",
                    Progress::Done => "done",
                    Progress::Refused => "refused",
                    Progress::Failed => "failed",
                };
                let sep = if note.is_empty() { "" } else { ": " };
                eprintln!("[body] {}: task {id} {what}{sep}{note}", self.name);
                let _ = self.progress.send((id, progress, note));
            }
            Msg::Health { json } => self.inner.lock().unwrap().status.health = Some(json),
            Msg::Log { text } => eprintln!("[body] {}: {text}", self.name),
            // 只有运行时发这几种。
            Msg::Task { .. } | Msg::Target { .. } | Msg::Limits { .. } => {}
        }
    }

    fn send(&self, m: &Msg) {
        let _ = self.out.send(m.encode());
    }

    /// 能不能发命令：有心跳，两边都没停着。
    fn ready(&self) -> Result<()> {
        let i = self.inner.lock().unwrap();
        if !i.status.alive {
            bail!(both("the body has no heartbeat", "身体没心跳"));
        }
        if i.halted {
            bail!(both("everything is stopped", "全部停下了"));
        }
        Ok(())
    }

    /// 发一个「做什么」。返回它的编号，做到哪了从 [`Body::progress`] 收。
    /// 对面停着时也发：对面收到「做什么」就不再停着。
    pub fn task(&self, name: &str, args: &str) -> Result<u32> {
        self.ready()?;
        let id = {
            let mut i = self.inner.lock().unwrap();
            let id = i.next_id;
            i.next_id = i.next_id.wrapping_add(1).max(1);
            id
        };
        self.send(&Msg::Task {
            id,
            name: name.into(),
            args: args.into(),
        });
        Ok(id)
    }

    /// 发一个「目标」。对面停着时不发：要先有一个「做什么」。
    pub fn target(&self, joints: &[f32]) -> Result<()> {
        self.ready()?;
        if self.inner.lock().unwrap().status.state == Some(State::Halted) {
            bail!(both("the body is stopped. Send a task first", "身体停着，先发一个「做什么」"));
        }
        self.send(&Msg::Target { joints: joints.to_vec() });
        Ok(())
    }

    /// 收「做什么」做到哪了：（编号，进度，一句话）。
    pub fn progress(&self) -> broadcast::Receiver<(u32, Progress, String)> {
        self.progress.subscribe()
    }

    pub fn status(&self) -> Status {
        self.inner.lock().unwrap().status.clone()
    }

    /// 改系统的速度上限（百分之几），马上发给对面。
    pub fn set_speed(&self, pct: u8) {
        self.inner.lock().unwrap().speed_pct = pct;
        self.send(&Msg::Limits { speed_pct: pct });
    }
}

/// 给 app 和守门人用的口子（qcore::body，ADR 0051）。
impl qcore::body::BodyPort for Body {
    fn task(&self, name: &str, args: &str) -> Result<u32> {
        Body::task(self, name, args)
    }
    fn target(&self, joints: &[f32]) -> Result<()> {
        Body::target(self, joints)
    }
    fn set_speed(&self, pct: u8) {
        Body::set_speed(self, pct)
    }
    fn status(&self) -> String {
        let s = self.status();
        format!(
            "{} {}, {}, {}",
            s.name,
            s.version,
            if s.alive { "heartbeat" } else { "no heartbeat" },
            s.state.map(|x| x.name()).unwrap_or("no report")
        )
    }
}

/// 「做到哪了」写成给 app 的 JSON。
pub fn progress_json(id: u32, p: Progress, note: &str) -> Vec<u8> {
    let what = match p {
        Progress::Accepted => "accepted",
        Progress::Done => "done",
        Progress::Refused => "refused",
        Progress::Failed => "failed",
    };
    serde_json::json!({ "id": id, "progress": what, "note": note }).to_string().into_bytes()
}

fn hello() -> Msg {
    Msg::Hello {
        proto: qbody::msg::PROTO,
        name: "qing".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;
    use tokio::time::{sleep, timeout};

    fn cfg() -> BodyCfg {
        BodyCfg {
            link: None,
            beat_ms: 10,
            lost_ms: 60,
            halt_ack_ms: 40,
        }
    }

    /// 起一个身体接口。返回它、对面收到的、对面发的那头。
    fn rig(bus: &Bus) -> (Arc<Body>, UnboundedReceiver<Vec<u8>>, UnboundedSender<Vec<u8>>) {
        let (out_tx, out_rx) = unbounded_channel();
        let (in_tx, in_rx) = unbounded_channel();
        (Body::start("测试", out_tx, in_rx, bus.clone(), &cfg()), out_rx, in_tx)
    }

    async fn next(rx: &mut UnboundedReceiver<Vec<u8>>, want: impl Fn(&Msg) -> bool) -> Msg {
        timeout(Duration::from_secs(2), async {
            loop {
                let m = Msg::decode(&rx.recv().await.unwrap()).unwrap();
                if want(&m) {
                    return m;
                }
            }
        })
        .await
        .expect("等不到")
    }

    fn beat(state: State) -> Vec<u8> {
        Msg::Beat { seq: 0, state }.encode()
    }

    #[tokio::test]
    async fn says_hello_and_beats() {
        let bus = Bus::new();
        let (_b, mut rx, _tx) = rig(&bus);
        assert!(matches!(next(&mut rx, |_| true).await, Msg::Hello { .. }));
        let m = next(&mut rx, |m| matches!(m, Msg::Beat { .. })).await;
        assert_eq!(m, Msg::Beat { seq: 0, state: State::Ready });
        let m = next(&mut rx, |m| matches!(m, Msg::Beat { .. })).await;
        assert_eq!(m, Msg::Beat { seq: 1, state: State::Ready });
    }

    #[tokio::test]
    async fn no_commands_without_heartbeat() {
        let bus = Bus::new();
        let (b, _rx, tx) = rig(&bus);
        assert!(b.task("坐下", "{}").is_err(), "没连上");
        tx.send(beat(State::Ready)).unwrap();
        sleep(Duration::from_millis(20)).await;
        assert!(b.status().alive);
        assert_eq!(b.task("坐下", "{}").unwrap(), 1);
        assert!(b.target(&[0.1, 0.2]).is_ok());
        // 不再发心跳：60 毫秒后算断了。
        sleep(Duration::from_millis(120)).await;
        assert!(!b.status().alive);
        assert!(b.task("坐下", "{}").is_err());
        assert!(b.target(&[0.1]).is_err());
    }

    #[tokio::test]
    async fn halt_goes_to_the_body_and_is_acked() {
        let bus = Bus::new();
        let (b, mut rx, tx) = rig(&bus);
        tx.send(beat(State::Ready)).unwrap();
        sleep(Duration::from_millis(20)).await;
        bus.emit(Event::Halt);
        next(&mut rx, |m| *m == Msg::Halt).await;
        // 运行时的心跳报停着，命令不发。
        next(&mut rx, |m| matches!(m, Msg::Beat { state: State::Halted, .. })).await;
        assert!(b.task("走", "{}").is_err());
        tx.send(Msg::Halted.encode()).unwrap();
        tx.send(beat(State::Halted)).unwrap();
        sleep(Duration::from_millis(20)).await;
        assert!(b.inner.lock().unwrap().ack_due.is_none());
        // 停着的对面不收「目标」。
        bus.emit(Event::Resume);
        sleep(Duration::from_millis(20)).await;
        assert!(b.target(&[0.0]).is_err());
        let id = b.task("站起来", "{}").unwrap();
        assert!(matches!(next(&mut rx, |m| matches!(m, Msg::Task { .. })).await, Msg::Task { id: i, .. } if i == id));
    }

    #[tokio::test]
    async fn halt_without_ack_times_out() {
        let bus = Bus::new();
        let (b, _rx, tx) = rig(&bus);
        let keep = tokio::spawn(async move {
            loop {
                if tx.send(beat(State::Ready)).is_err() {
                    return;
                }
                sleep(Duration::from_millis(10)).await;
            }
        });
        sleep(Duration::from_millis(20)).await;
        bus.emit(Event::Halt);
        sleep(Duration::from_millis(15)).await;
        assert!(b.inner.lock().unwrap().ack_due.is_some());
        sleep(Duration::from_millis(80)).await;
        assert!(b.inner.lock().unwrap().ack_due.is_none(), "时限到了就清掉，记一行");
        keep.abort();
    }

    #[tokio::test]
    async fn body_halt_reaches_the_bus() {
        let bus = Bus::new();
        let mut events = bus.subscribe();
        let (_b, mut rx, tx) = rig(&bus);
        tx.send(Msg::Halt.encode()).unwrap();
        next(&mut rx, |m| *m == Msg::Halted).await;
        let got = timeout(Duration::from_secs(1), async {
            loop {
                if let Ok(Event::Halt) = events.recv().await {
                    return;
                }
            }
        })
        .await;
        assert!(got.is_ok());
    }

    #[tokio::test]
    async fn progress_and_health() {
        let bus = Bus::new();
        let (b, _rx, tx) = rig(&bus);
        let mut p = b.progress();
        tx.send(Msg::Hello { proto: 1, name: "运动进程".into(), version: "0.1.0".into() }.encode()).unwrap();
        tx.send(Msg::Health { json: "{}".into() }.encode()).unwrap();
        tx.send(Msg::TaskState { id: 4, progress: Progress::Done, note: String::new() }.encode()).unwrap();
        assert_eq!(timeout(Duration::from_secs(1), p.recv()).await.unwrap().unwrap(), (4, Progress::Done, String::new()));
        let s = b.status();
        assert_eq!(s.name, "运动进程");
        assert_eq!(s.health.as_deref(), Some("{}"));
    }
}
