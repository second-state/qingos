//! 大脑：系统 agent 的循环（docs/adr/0013）。
//!
//! 它碰不到能力，只能请守门人办事。一个回合从一个输入开始：人说的一句话，或者一个事件。分三层：
//! - 操作（ops.rs）：问模型之前的事排成一张表，第一个适用的接走这个回合，比如本地意图。
//! - 主循环（turn.rs）：问模型、交给守门人、写回结果、决定停不停。
//! - 拦截点（hooks.rs）：主循环在固定的位置调它们：下一步之前、执行能力前后、回合结束。
//!
//! 提示词在 agent 包里（agent_pack.rs），系统提示和回合上下文分开拼（prompt.rs）。每个回合写一份全文记录。

mod hooks;
mod ops;
pub use ops::CODE_SAID;
mod prompt;
mod show;
mod turn;

use crate::agent_pack::AgentPack;
use crate::bus::{Bus, Event};
use crate::config::Config;
use crate::guard::Guard;
use crate::model::ModelCaller;
use crate::presence::Presence;
use crate::store::ReadOnly;
use crate::transcript::{Transcript, Transcripts};
use crate::types::{Principal, RingState};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::broadcast::{error::RecvError, Receiver};

pub struct Mind {
    cfg: Config,
    /// 装着的人格，和守门人共用一本。装卸 app 时会变。
    agents: crate::config::Agents,
    /// 只能调模型，不能改后端。
    model: ModelCaller,
    guard: Arc<Guard>,
    /// 只读：记忆只有 `qing.remember` 写。
    store: ReadOnly,
    presence: Presence,
    bus: Bus,
    /// 在构造时就订阅，免得起得慢漏掉第一句话。
    rx: Receiver<Event>,
    me: Principal,
    user: Principal,
    /// 上一次调模型没成（额度用完、没 key、网不通）。屏上挂着横条，直到下一次成了。
    model_bad: std::sync::atomic::AtomicBool,
    /// 语音这张脸的状态（静音、在听），只读。
    voice: Arc<crate::voice::VoiceState>,
    /// 屏上前台是哪一页、各 app 最新交的页：提示里告诉模型人眼前是什么（只读，不能按）。
    screen: std::sync::Mutex<Screen>,
    /// 提示词和参数（agent 包）。
    pack: Arc<AgentPack>,
    /// 全文记录放在哪。
    transcripts: Transcripts,
    /// 正在做的那件事要不要停下（「全部停下」）。主循环在等模型、做下一个能力之前看它（ADR 0053）。
    cancel: tokio::sync::watch::Sender<bool>,
    /// 现在做的是整理记忆的回合（ADR 0075）。事一次做一件，所以一个标记够了。
    tidying: std::sync::atomic::AtomicBool,
}

/// 在做的一件事。
type Work<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;

/// 要花时间的一件事。事件循环把它排进队，一次做一件；做的时候照样收事件（ADR 0053）。
enum Job {
    /// 人说的一句话。
    Request(String),
    /// 命令词。
    Word(String),
    /// 手机端直接点的一个能力。
    Call { id: u64, call: crate::types::ToolCall, agent: Option<String> },
    /// 人在屏上点的按钮调的能力（ADR 0062 第 25 条）。
    Tap { id: u64, call: crate::types::ToolCall },
    /// 一个事件：订阅了的 agent 各自想一想。
    Event { kind: &'static str, what: String },
    /// 整理记忆（ADR 0075）。
    Tidy,
}

#[derive(Default)]
struct Screen {
    fore: Option<(String, String)>,
    pages: std::collections::HashMap<(String, String), crate::page::Page>,
}

/// 这些来源的 `Notice` 是系统自己的状态，只给屏看：升级进度（qconsole 的 ota）、模型能不能用（hooks.rs）。
const SCREEN_ONLY: &[&str] = &["升级", "模型"];

impl Mind {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: Config,
        model: ModelCaller,
        guard: Arc<Guard>,
        store: ReadOnly,
        presence: Presence,
        bus: Bus,
        voice: Arc<crate::voice::VoiceState>,
        pack: Arc<AgentPack>,
    ) -> Self {
        let me = Principal::agent(cfg.device.name.clone());
        let user = Principal::user(cfg.user.name.clone());
        let rx = bus.subscribe();
        eprintln!("[mind] agent pack {}", pack.stamp());
        let transcripts = Transcripts::beside(&cfg.storage.path, model.scrubber());
        transcripts.prune();
        Mind {
            model_bad: std::sync::atomic::AtomicBool::new(false),
            agents: std::sync::Arc::new(std::sync::RwLock::new(cfg.agents.clone())),
            cfg,
            model,
            guard,
            store,
            presence,
            bus,
            rx,
            me,
            user,
            voice,
            screen: Default::default(),
            pack,
            transcripts,
            cancel: tokio::sync::watch::Sender::new(false),
            tidying: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub async fn run(mut self) {
        let mut rx = std::mem::replace(&mut self.rx, self.bus.subscribe());
        // 全部停下：安全兜底。停着的时候什么都不做，攒着的卡也不放。
        let mut halted = false;
        // 最后一个 app 放的声音：谁的、放到什么时候（从现在算它的长度）。停只认这段还没放完的。
        let mut playing: Option<(String, std::time::Instant)> = None;
        // app 主动推卡的节奏：每个 app 一小时几张（清单里的 pushes_per_hour），超了只画不念。
        let mut pushes: std::collections::HashMap<
            String,
            std::collections::VecDeque<std::time::Instant>,
        > = Default::default();
        // 免打扰时段、人正在说话时攒下的卡。
        let mut held: std::collections::VecDeque<crate::card::Card> = Default::default();
        // 人刚点过哪个 app 的动作：它几秒内推的卡是回应，不攒。
        let mut last_action: Option<(String, std::time::Instant)> = None;
        self.presence.ring(RingState::Idle);
        // 命令词表（ADR 0024）：起来时发一次，装卸了 app 以后每分钟看一下变没变。
        let mut words = self.words();
        self.bus.emit(Event::Words(words.clone()));
        // 每分钟一下 tick：订阅了的 app 靠它做"开会前十分钟"。时钟没对准（开机还没联网对时）不发，对准了接着发。
        {
            let bus = self.bus.clone();
            tokio::spawn(async move {
                let mut said = false;
                loop {
                    let now = chrono::Local::now();
                    let wait = 60 - now.timestamp() % 60;
                    tokio::time::sleep(std::time::Duration::from_secs(wait as u64)).await;
                    let now = chrono::Local::now();
                    if !crate::clock_ok(now) {
                        if !said {
                            eprintln!("[mind] the clock is not set yet ({}), no ticks before it is", now.format("%Y-%m-%d %H:%M"));
                            said = true;
                        }
                        continue;
                    }
                    bus.emit(Event::Tick(now.to_rfc3339()));
                }
            });
        }
        // 一次做一件事，做的时候照样收事件：屏上的页跟得上，「全部停下」能打断等模型的回合。
        // 做的时候来的别的事件先攒着（`backlog`），做完按原来的顺序处理，和以前排在总线里一样，只是不会丢。
        let mut jobs: std::collections::VecDeque<Job> = Default::default();
        let mut backlog: std::collections::VecDeque<Event> = Default::default();
        // 在做的那件事：是不是人说的一句话，和它的 future。
        let mut running: Option<(bool, Work<'_>)> = None;
        // 给在做的那件事看的事件：守门人等键时要的那几种，由这里转过去。
        let (to_job, _) = tokio::sync::broadcast::channel::<Event>(64);
        loop {
            if running.is_none() && !halted {
                if let Some(job) = jobs.pop_front() {
                    self.cancel.send_replace(false);
                    let person = matches!(job, Job::Request(_));
                    running = Some((person, Box::pin(self.work(job, to_job.subscribe()))));
                }
            }
            let ev = if running.is_none() && !backlog.is_empty() {
                Ok(backlog.pop_front().unwrap())
            } else {
                tokio::select! {
                    _ = async { running.as_mut().unwrap().1.as_mut().await }, if running.is_some() => {
                        let (person, _) = running.take().unwrap();
                        // 做的时候收到了「全部停下」（等键时是守门人收到的）：接着停。
                        if self.guard.take_halt() | *self.cancel.borrow() {
                            halted = true;
                            self.presence.ring(RingState::Muted);
                            self.presence.say("都停了。按一下键继续。");
                        } else if person {
                            self.presence.ring(if self.voice.awake() { RingState::Listening } else { RingState::Idle });
                        }
                        continue;
                    }
                    ev = rx.recv() => ev,
                }
            };
            // 有事在做：只处理不能等的，别的攒着。
            if running.is_some() {
                match ev {
                    // 全部停下：打断在做的事，排着的也不做了。守门人在等键的话，它自己会说「不做」。
                    Ok(Event::Halt) => {
                        self.cancel.send_replace(true);
                        jobs.clear();
                        self.bus.emit(Event::Hush);
                        let _ = to_job.send(Event::Halt);
                    }
                    Ok(Event::Quit) | Err(RecvError::Closed) => break,
                    Ok(e @ (Event::Said | Event::Button(_) | Event::Touch(_))) => {
                        let _ = to_job.send(e);
                    }
                    // 守门人在问：这句话是回答它的（「算了」）。不在问：是下一句，排在后面。
                    Ok(Event::Request(t)) if self.guard.asking() => {
                        let _ = to_job.send(Event::Request(t));
                    }
                    Ok(Event::Page(p)) => {
                        self.screen.lock().unwrap().pages.insert((p.from.clone(), p.ref_.clone()), p);
                    }
                    Ok(Event::Foreground(f)) => self.screen.lock().unwrap().fore = f,
                    Ok(e) => backlog.push_back(e),
                    Err(RecvError::Lagged(n)) => eprintln!("[mind] events arrive too fast, dropped {n}"),
                }
                continue;
            }
            // 停着：只认"继续"（按任何键、控制台）。
            if halted {
                match ev {
                    Ok(Event::Resume) | Ok(Event::Button(_)) => {
                        let by_key = matches!(ev, Ok(Event::Button(_)));
                        halted = false;
                        if by_key {
                            // 告诉语音这张脸：不停了（它停着时不把按键当开口）。
                            self.bus.emit(Event::Resume);
                        }
                        self.presence.ring(if self.voice.muted() {
                            RingState::Muted
                        } else {
                            RingState::Idle
                        });
                        self.presence.say("继续。");
                    }
                    // 停着时说了命令词：人直接要它做，就是继续（和摇杆一样，ADR 0021「人直接控制」）。
                    Ok(Event::Word(w)) if w != crate::intent::HALT_WORD && !self.voice.muted() => {
                        halted = false;
                        self.bus.emit(Event::Resume);
                        self.presence.ring(RingState::Idle);
                        jobs.push_back(Job::Word(w));
                    }
                    // 停着时手机端点的也不做：人要先「继续」。
                    Ok(Event::Call { id, .. }) => {
                        self.bus.emit(Event::Called { id, result: json!({ "ok": false, "error": "全部停下了：先「继续」" }) });
                    }
                    Ok(Event::Quit) | Err(RecvError::Closed) => break,
                    _ => {}
                }
                continue;
            }
            match ev {
                Ok(Event::Halt) => {
                    halted = true;
                    jobs.clear();
                    self.bus.emit(Event::Hush);
                    self.presence.ring(RingState::Muted);
                    self.presence.say("都停了。按一下键继续。");
                }
                // app 推来的卡：按节奏放。一小时超了上限只画不念；免打扰时段和人说话的时候攒着；静音时只画不念。
                Ok(Event::Pushed(card)) => {
                    // 常驻卡：不进卡流，钉在家上，不受每小时上限管。
                    if card.pin {
                        self.bus.emit(Event::Pinned(card));
                        continue;
                    }
                    let limit = self
                        .cfg
                        .capabilities
                        .iter()
                        .find(|c| c.name == card.from)
                        .map(|c| c.pushes_per_hour)
                        .unwrap_or(6) as usize;
                    let q = pushes.entry(card.from.clone()).or_default();
                    let hour_ago = std::time::Instant::now() - std::time::Duration::from_secs(3600);
                    while q.front().map(|t| *t < hour_ago).unwrap_or(false) {
                        q.pop_front();
                    }
                    // 超了不扔：人自己定的提醒也从这里来，扔了就再也看不到（2026-11-04 scripts/soak.sh）。
                    if q.len() >= limit {
                        eprintln!(
                            "[mind] {} pushed {} cards in an hour, this one is shown but not spoken: {}",
                            card.from,
                            q.len(),
                            card.spoken
                        );
                        self.release(card, true);
                        continue;
                    }
                    q.push_back(std::time::Instant::now());
                    let quiet = self.cfg.rhythm.is_quiet(chrono::Local::now().time());
                    // 人刚点了这个 app 的按钮，它推回来的卡是回应：现在就放。
                    let reply = last_action
                        .as_ref()
                        .map(|(from, at)| *from == card.from && at.elapsed() < std::time::Duration::from_secs(10))
                        .unwrap_or(false);
                    // 到点的事不攒：吃药的提醒不能等人说完话、不能等免打扰过了。
                    if !card.urgent && !reply && (quiet || (self.voice.awake() && self.cfg.rhythm.hold_while_talking)) {
                        held.push_back(card);
                    } else {
                        self.release(card, self.voice.muted());
                    }
                }
                // app 放的一段短声音（ADR 0027）：不攒，现在放。静音时丢掉（停着时上面就丢了）。
                Ok(Event::Play { from, sound }) => {
                    if self.voice.muted() {
                        eprintln!("[mind] muted: not playing the sound of {from}");
                    } else {
                        // 16 kHz 单声道 16 位：一秒 32000 字节。base64 四个字变三个字节。前面排着的不算，所以多给 2 秒。
                        let secs = (sound.data.len() * 3 / 4) as f64 / 32000.0 + 2.0;
                        playing = Some((from, std::time::Instant::now() + std::time::Duration::from_secs_f64(secs)));
                        self.bus.emit(Event::Speech(sound));
                    }
                }
                // app 停它自己的声音：闭嘴会连系统说的一起停，所以只在它的那段还可能在放时才停。
                Ok(Event::PlayStop { from }) => match &playing {
                    Some((who, until)) if *who == from && std::time::Instant::now() < *until => {
                        playing = None;
                        eprintln!("[mind] {from} stopped its sound");
                        self.bus.emit(Event::Hush);
                    }
                    _ => eprintln!("[mind] {from} wants to stop its sound, but it plays none"),
                },
                // 每分钟：免打扰过了、人也不在说话，攒着的卡放出来；订阅了 tick 的 agent 想一想。
                Ok(Event::Tick(at)) => {
                    let now = self.words();
                    if now != words {
                        words = now;
                        self.bus.emit(Event::Words(words.clone()));
                    }
                    let quiet = self.cfg.rhythm.is_quiet(chrono::Local::now().time());
                    if !quiet && !self.voice.awake() {
                        while let Some(card) = held.pop_front() {
                            self.release(card, self.voice.muted());
                        }
                    }
                    jobs.push_back(Job::Event { kind: "tick", what: format!("现在是 {at}") });
                }
                Ok(Event::Near(on)) => {
                    jobs.push_back(Job::Event { kind: "near", what: if on { "有人走近了" } else { "人走开了" }.into() });
                }
                Ok(Event::Inner(v)) => {
                    jobs.push_back(Job::Event { kind: "inner", what: crate::inner::say(&v) });
                }
                Ok(Event::Tidy) => jobs.push_back(Job::Tidy),
                Ok(Event::Page(p)) => {
                    self.screen.lock().unwrap().pages.insert((p.from.clone(), p.ref_.clone()), p);
                }
                Ok(Event::Foreground(f)) => self.screen.lock().unwrap().fore = f,
                Ok(Event::Action { from, .. }) => {
                    last_action = Some((from, std::time::Instant::now()));
                }
                Ok(Event::Word(w)) if w != crate::intent::HALT_WORD && !self.voice.muted() => jobs.push_back(Job::Word(w)),
                Ok(Event::Call { id, call, agent }) => jobs.push_back(Job::Call { id, call, agent }),
                Ok(Event::Tap { id, call }) => jobs.push_back(Job::Tap { id, call }),
                // 语音这张脸放行的话（静音、念按钮名它已经处理了）。
                Ok(Event::Request(text)) => jobs.push_back(Job::Request(text)),
                // 系统自己的状态（升级进度、模型能不能用）：屏上画就够了，不念，也不叫 agent 想。
                // 以前都念：合成接上以后，升级每一步都念一遍，模型恢复了念「好了」（2026-10-27 板子上）。
                Ok(Event::Notice { source, .. }) if SCREEN_ONLY.contains(&source.as_str()) => {}
                // 外设报的事：念出来。静音了就只记着不说。订阅了的 agent 也想一想。
                Ok(Event::Notice { source, text }) => {
                    if self.voice.muted() {
                        eprintln!("[mind] muted, notice from {source}: {text}");
                    } else {
                        self.presence.say(text.clone());
                    }
                    jobs.push_back(Job::Event { kind: "notice", what: format!("{source}报：{text}") });
                }
                Ok(Event::Quit) | Err(RecvError::Closed) => break,
                _ => {}
            }
        }
    }

    /// 做一件排着的事。`rx` 是事件循环转过来的那几种事件，守门人等键时用。
    async fn work(&self, job: Job, mut rx: Receiver<Event>) {
        match job {
            Job::Request(text) => {
                self.presence.ring(RingState::Listening);
                self.handle(&text, &mut rx).await;
            }
            Job::Word(w) => self.word(&w, &mut rx).await,
            Job::Call { id, call, agent } => self.direct(id, call, agent, &mut rx).await,
            Job::Tap { id, call } => self.tapped(id, call, &mut rx).await,
            Job::Event { kind, what } => self.agents_on_event(kind, &what, &mut rx).await,
            Job::Tidy => self.tidy(&mut rx).await,
        }
    }

    /// 等到要停下的那一刻。已经要停了就马上回来。
    pub(super) async fn cancelled(&self) {
        let mut rx = self.cancel.subscribe();
        let _ = rx.wait_for(|stop| *stop).await;
    }

    pub(super) fn is_cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    /// 命令词表：本地能力没有槽的句式，加「全部停下」。
    fn words(&self) -> Vec<String> {
        let local: Vec<crate::types::ToolSpec> = self.specs_for(None).into_iter().filter(|s| s.risk == crate::types::Risk::Local).collect();
        crate::intent::words(&local)
    }

    /// 命令词（ADR 0024）：找句式一字不差的本地能力，交给守门人做。不问模型，没网也做得了。
    /// 对不上就不做：认命令词的只认词表里的词，对不上是词表旧了。
    async fn word(&self, w: &str, rx: &mut Receiver<Event>) {
        let local: Vec<crate::types::ToolSpec> = self.specs_for(None).into_iter().filter(|s| s.risk == crate::types::Risk::Local).collect();
        let Some(call) = crate::intent::exact(w, &local) else {
            eprintln!("[mind] the command word \"{w}\" matches no local capability");
            return;
        };
        let mut rec = self.transcripts.start(json!({ "who": self.me.id(), "origin": "person", "agent": self.pack.stamp() }));
        rec.line(json!({ "type": "word", "text": w }));
        rec.line(json!({ "type": "call", "by": "word", "tool": call.name, "args": call.args }));
        let stamp = crate::guard::Stamp { agent: Some(self.pack.stamp()), model: None };
        match self.guard.perform_by(&call, &self.me, &self.user, rx, crate::guard::Origin::Person, &stamp, &Default::default()).await {
            crate::guard::Performed::Done { summary, card, silent, .. } => {
                rec.line(json!({ "type": "result", "tool": call.name, "args": call.args, "summary": summary }));
                match card {
                    Some(c) => self.presence.card(c),
                    None if silent => self.presence.blink(summary),
                    None => {}
                }
            }
            crate::guard::Performed::Denied(why) | crate::guard::Performed::Barred(why) => self.say(&mut rec, why),
            crate::guard::Performed::Failed(err) => self.say(&mut rec, format!("没成：{err}")),
            crate::guard::Performed::Unknown(err) => self.say(&mut rec, format!("不知道做成没有：{err}")),
        }
    }

    /// 手机端直接点的一个能力（docs/PHONE.md「直接调能力」）：人自己做的，日志里没有 agent 和模型。
    /// 结果交回手机端看，不念、不放卡：鸭子没有屏，设置的结果念出来没用。本地的照常闪一下灯。
    async fn direct(&self, id: u64, call: crate::types::ToolCall, agent: Option<String>, rx: &mut Receiver<Event>) {
        // 外来 agent 调的（ADR 0055）：主体是它自己，不是人。授权、日志都记在它名下。
        let actor = agent.map(crate::types::Principal::agent).unwrap_or_else(|| self.user.clone());
        let result = match self.guard.perform(&call, &actor, &self.user, rx, crate::guard::Origin::Person).await {
            crate::guard::Performed::Done { summary, result, silent, .. } => {
                if silent {
                    self.presence.blink(summary.clone());
                }
                json!({ "ok": true, "summary": summary, "result": result })
            }
            crate::guard::Performed::Denied(why) | crate::guard::Performed::Barred(why) => json!({ "ok": false, "error": why }),
            crate::guard::Performed::Failed(err) => json!({ "ok": false, "error": err }),
            crate::guard::Performed::Unknown(err) => json!({ "ok": false, "unknown": true, "error": err }),
        };
        self.bus.emit(Event::Called { id, result });
    }

    /// 人在屏上点了按钮（ADR 0062 第 25 条）：和 agent 调这个能力走同一条路，主体是人。
    /// 守门人不问，日志记一行。能力给的卡照常放；不说话。
    async fn tapped(&self, id: u64, call: crate::types::ToolCall, rx: &mut Receiver<Event>) {
        let result = match self.guard.perform(&call, &self.user, &self.user, rx, crate::guard::Origin::Touch).await {
            crate::guard::Performed::Done { summary, result, card, .. } => {
                if let Some(c) = card {
                    self.presence.card(c);
                }
                json!({ "ok": true, "summary": summary, "result": result })
            }
            crate::guard::Performed::Denied(why) | crate::guard::Performed::Barred(why) => json!({ "ok": false, "error": why }),
            crate::guard::Performed::Failed(err) => json!({ "ok": false, "error": err }),
            crate::guard::Performed::Unknown(err) => json!({ "ok": false, "unknown": true, "error": err }),
        };
        self.bus.emit(Event::Called { id, result });
    }

    /// 一句人说的话：开一份记录，按操作表走，都不适用就问模型。
    async fn handle(&self, text: &str, rx: &mut Receiver<Event>) {
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        // 人说的话接在当前项目的会话后面，没有当前项目是普通会话（ADR 0077 第 5 条）。
        // 普通会话隔得久了开新的（agent 包的 `session_idle`）；项目的会话一直接着。
        let idle = std::time::Duration::from_secs(self.pack.turn.session_idle);
        let key = crate::project::current().unwrap_or_default();
        let mut rec = self.transcripts.start_talk(&key, json!({ "who": self.me.id(), "origin": "person", "agent": self.pack.stamp() }), idle);
        rec.line(json!({ "type": "input", "text": t }));
        let mut ask = ops::Ask { text: t.to_string(), agent: None, me: self.me.clone() };
        for op in ops::OPS {
            let t0 = std::time::Instant::now();
            if let ops::Next::Done = ops::run(*op, self, &mut ask, rx, &mut rec).await {
                rec.line(json!({ "type": "end", "by": op.name() }));
                // 没问模型也是人问的一轮：发 Round，嘴那头念完就结束这次听（不然音频进程要干等一分钟）。
                self.bus.emit(Event::Round(crate::bus::Round {
                    who: self.cfg.device.name.clone(),
                    heard: t.chars().take(60).collect(),
                    outcome: format!("本地做完（{}）", op.name()),
                    took_ms: t0.elapsed().as_millis() as u64,
                    ..Default::default()
                }));
                return;
            }
        }
        let (text, agent, me) = (ask.text.clone(), ask.agent.clone(), ask.me.clone());
        // 出错时 think 自己念了原因。
        let _ = self.think(&text, agent.as_ref(), &me, rx, false, &mut rec).await;
    }

    /// 人格清单换成和守门人共用的那本。
    pub fn with_agents(mut self, agents: crate::config::Agents) -> Self {
        self.agents = agents;
        self
    }

    /// 装的 agent 订阅了这类事件的，各自想一想（docs/ARCHITECTURE.md「节奏与预算」）。
    /// 一个一个来，不并发：守门人一次只问一件事。
    async fn agents_on_event(&self, kind: &str, what: &str, rx: &mut Receiver<Event>) {
        let agents: Vec<crate::config::AgentCfg> = self
            .agents
            .read()
            .unwrap()
            .iter()
            .filter(|a| a.events.iter().any(|e| e == kind))
            .cloned()
            .collect();
        for a in agents {
            let me = Principal::agent(a.name.clone());
            let text = self.pack.text("event", &[("what", what)]);
            let mut rec = self.transcripts.start(json!({ "who": me.id(), "origin": "event", "event": kind, "agent": self.pack.stamp() }));
            rec.line(json!({ "type": "input", "text": text }));
            if let Err(e) = self.think(&text, Some(&a), &me, rx, true, &mut rec).await {
                eprintln!("[mind] {} could not handle event {kind}: {e}", a.name);
            }
        }
    }

    pub(super) fn is_tidying(&self) -> bool {
        self.tidying.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 整理记忆（ADR 0075）：系统 agent 的一个回合，没人在问。只能用记忆的三个能力（守门人拦别的），
    /// 不放卡、不说话。
    async fn tidy(&self, rx: &mut Receiver<Event>) {
        let text = self.pack.text("tidy", &[]);
        let mut rec = self.transcripts.start(json!({ "who": self.me.id(), "origin": "tidy", "agent": self.pack.stamp() }));
        rec.line(json!({ "type": "input", "text": text }));
        self.tidying.store(true, std::sync::atomic::Ordering::Relaxed);
        let r = self.think(&text, None, &self.me, rx, true, &mut rec).await;
        self.tidying.store(false, std::sync::atomic::Ordering::Relaxed);
        match r {
            Ok(()) => eprintln!("[mind] tidied the memory"),
            Err(e) => eprintln!("[mind] cannot tidy the memory: {e}"),
        }
    }

    /// 放一张 app 推的卡：静音只画不念。
    fn release(&self, card: crate::card::Card, muted: bool) {
        if muted {
            self.bus.emit(Event::Card(card));
        } else {
            self.presence.card(card);
        }
    }


    /// 说一句话，也记进这个回合的全文记录。
    fn say(&self, rec: &mut Transcript, text: impl Into<String>) {
        let text = text.into();
        rec.line(json!({ "type": "said", "text": text }));
        self.presence.say(text);
    }

    /// 这个 agent 看得到的说明书：自带的全部，装的只有它那份。
    fn specs_for(&self, agent: Option<&crate::config::AgentCfg>) -> Vec<crate::types::ToolSpec> {
        // 系统能力看 agent 包开了哪几个（ADR 0053）：产品不要的不给模型看。
        // 调试工具（`qdb.`，ADR 0055）只给外来的 `agent:qdb` 用，设备自己的模型看不到。
        // 只在某一页能调的能力（ADR 0062 第 26 条）：那一页在前台时才给模型看。
        let fore = self.screen.lock().unwrap().fore.clone();
        let on_screen = |s: &crate::types::ToolSpec| match &s.page {
            None => true,
            Some(pg) => fore.as_ref().is_some_and(|(app, r)| s.name.split('.').next() == Some(app.as_str()) && r.split('?').next() == Some(pg.as_str())),
        };
        let all: Vec<_> = self.guard.specs().into_iter().filter(|s| self.pack.shows(&s.name) && !s.name.starts_with(crate::guard::QDB_PREFIX) && on_screen(s)).collect();
        match agent {
            None => all,
            Some(a) => all
                .into_iter()
                .filter(|s| a.allows(&s.name) || (s.name.starts_with("qing.") && !crate::web::is_web(&s.name)))
                .collect(),
        }
    }
}
