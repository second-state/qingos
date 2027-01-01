//! 守门人：唯一能调能力的入口。
//!
//! 每个动作都经过它：查权限 → 该问就问（亮灯等按键）→ 执行 → 写一行日志（docs/adr/0023）。
//! 大脑拿不到能力的登记簿，只能拿到登记簿里的“说明书”（[`Guard::specs`]）。

use crate::bus::{Event, KeyWatch, Press};
use crate::capability::{Capability, Effect, Registry};
use crate::card::Card;
use crate::presence::Presence;
use crate::store::Store;
use crate::types::{Button, Principal, RingState, Risk, ToolCall, ToolSpec};
use crate::web::{is_web, Question, Seen};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::{error::RecvError, Receiver};
use tokio::time::Instant;

/// 经控制台的 MCP 入口进来的外来 agent（ADR 0055）。主体写作 `agent:qdb`。
pub const QDB_AGENT: &str = "qdb";
/// 调试工具的名字都以它开头。只在开发者模式下登记。
pub const QDB_PREFIX: &str = "qdb.";

/// 问话刚出来多久以内屏上点的确认不算（防误碰：卡会弹到正在点屏的手指底下）。
/// 机身的键不会自己挪到手指底下，不受它管。这不是信任高低，两种键一样算（ADR 0068）。
const TOUCH_SETTLE: Duration = Duration::from_millis(600);

pub struct Guard {
    registry: Registry,
    store: Arc<Store>,
    presence: Presence,
    timeout: Duration,
    /// 系统自带的 agent：什么都能用，问人的时候不报名。
    default_agent: String,
    /// 装的 agent 各自能用什么（和大脑共用一本）。不在表里的 agent 什么都不能用。
    agents: crate::config::Agents,
    /// 等键的时候收到了"全部停下"：大脑回来后要接着停。
    halted: std::sync::atomic::AtomicBool,
    /// 正在等人按键。大脑靠它分清这时来的一句话是回答（「算了」）还是下一句。
    asking: std::sync::atomic::AtomicBool,
    /// 按键从这里来（实体键、屏上点的）。没有就等不到键，该问的都不做。
    keys: Option<KeyWatch>,
    /// 放行的那一行日志写到哪。默认写 stderr，测试换成自己收。
    log: Arc<dyn Fn(String) + Send + Sync>,
}

/// 等到总线上来了「全部停下」。总线关了就一直等：那时候也没有回合要停了。
async fn halt(rx: &mut Receiver<Event>) {
    loop {
        match rx.recv().await {
            Ok(Event::Halt) => return,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
            _ => {}
        }
    }
}

/// 一次动作的下场。
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Performed {
    Done {
        summary: String,
        result: Value,
        /// 给人看的卡（已经由系统填好谁发的）。
        card: Option<Card>,
        silent: bool,
        /// 只是查了一下（`Effect::None`）还是改了什么。
        effect: Effect,
    },
    /// 人没允许、没确认、或没等到。里面是该说给人听的话。
    Denied(String),
    /// 规矩不许：这个主体不能用这个能力，或者这类回合不能做这件事。和人的意思无关，所以大脑可以交回模型。
    Barred(String),
    /// 能力本身出错了，没做成。
    Failed(String),
    /// 放行了、开始做了，可是不知道下场：等不到回应、能力进程中途退出、人说了「全部停下」。
    /// 它可能已经做了，不能当没做成再做一次。
    Unknown(String),
}

/// 事件引出的回合也能用的系统能力：只读的。别的（记、忘、看一眼）不行。
const EVENT_OK: &[&str] = &["qing.recall", "qing.skill"];
/// 整理记忆的回合能用的（ADR 0075）。
pub const TIDY_OK: &[&str] = &["qing.recall", "qing.remember", "qing.forget"];
/// 改记忆的能力。会话读过网页以后每次都问（ADR 0092 第 5 条）：不然网页能往记忆里写东西，以后的会话都受影响。
const MEMORY: &[&str] = &["qing.remember", "qing.forget"];

enum Key {
    A,
    B,
    Cancel(&'static str),
}

/// 这一轮是谁引起的。人开口的回合可以用常设授权；事件（门口有人、每分钟一下、外设报事）引出的回合里，
/// 模型看到的话是外人写的，所以：不用常设授权（每次都问，没人就不做）、不能改记忆。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Person,
    Event,
    /// 人自己在屏上点了按钮（ADR 0009 第 6 条、ADR 0062 第 25 条）：不问，直接做，日志记一行。
    /// 只有屏发得出来；agent 和事件引出的回合拿不到这一档。
    Touch,
    /// 系统让系统 agent 整理记忆的回合（ADR 0075）：只能用记忆的三个能力，别的都拦。
    Tidy,
}

impl Origin {
    /// 记忆里记的回合类别。
    pub fn key(self) -> &'static str {
        match self {
            Origin::Person | Origin::Touch => "person",
            Origin::Event => "event",
            Origin::Tidy => "tidy",
        }
    }
}

/// 日志这一行是谁提议的：agent 包（`qing@版本#散列`）和模型（`后端:型号`）。人直接做的为空。
#[derive(Debug, Clone, Default)]
pub struct Stamp {
    pub agent: Option<String>,
    pub model: Option<String>,
}

impl Guard {
    pub fn new(
        registry: Registry,
        store: Arc<Store>,
        presence: Presence,
        timeout: Duration,
    ) -> Self {
        Guard {
            halted: std::sync::atomic::AtomicBool::new(false),
            asking: std::sync::atomic::AtomicBool::new(false),
            registry,
            store,
            presence,
            timeout,
            default_agent: String::new(),
            agents: Default::default(),
            keys: None,
            log: Arc::new(|l| eprintln!("{l}")),
        }
    }

    /// 日志写到哪。
    pub fn with_log(mut self, log: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        self.log = log;
        self
    }

    /// 按键从哪来。
    pub fn with_keys(mut self, keys: KeyWatch) -> Self {
        self.keys = Some(keys);
        self
    }

    /// 谁是自带的 agent，装的 agent 各自能用什么。
    pub fn with_agents(mut self, default_agent: &str, agents: crate::config::Agents) -> Self {
        self.default_agent = default_agent.to_string();
        self.agents = agents;
        self
    }

    /// 这个 agent 能不能用这个能力。
    pub fn allowed(&self, actor: &Principal, tool: &str) -> bool {
        // 调试工具（ADR 0055）和 `agent:qdb` 一一对应：别人用不了调试工具，`agent:qdb` 也只能用调试工具。
        // 排在最前面：不然没配自带 agent 的设备上，下面那一条会把什么都放行。
        let dev_actor = matches!(actor, Principal::Agent(n) if n == QDB_AGENT);
        if dev_actor || tool.starts_with(QDB_PREFIX) {
            return dev_actor && tool.starts_with(QDB_PREFIX);
        }
        match actor {
            Principal::User(_) => true,
            Principal::Agent(n) if *n == self.default_agent || self.default_agent.is_empty() => {
                true
            }
            // 内核自带的（记忆）谁都能用，各记各的范围。上网的两个除外：要写进白名单（ADR 0092 第 2 条）。
            Principal::Agent(_) if tool.starts_with("qing.") && !is_web(tool) => true,
            Principal::Agent(n) => self
                .agents
                .read()
                .unwrap()
                .iter()
                .find(|a| a.name == *n)
                .map(|a| &a.tools)
                .map(|t| {
                    t.iter().any(|x| {
                        x == tool
                            || x.strip_suffix(".*")
                                .map(|p| {
                                    tool.strip_prefix(p)
                                        .map(|r| r.starts_with('.'))
                                        .unwrap_or(false)
                                })
                                .unwrap_or(false)
                    })
                })
                .unwrap_or(false),
        }
    }

    /// 问人的时候报谁的名：自带的不报，装的报。
    fn who(&self, actor: &Principal) -> String {
        match actor {
            Principal::Agent(n) if n == QDB_AGENT => "开发机上的 agent".into(),
            Principal::Agent(n) if *n != self.default_agent && !self.default_agent.is_empty() => {
                n.clone()
            }
            _ => String::new(),
        }
    }

    /// 给大脑看的说明书。
    /// 等键的时候有没有收到"全部停下"（取走就清掉）。
    pub fn take_halt(&self) -> bool {
        self.halted.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.registry.specs()
    }

    /// 授权钉在什么上：这个 app 所有远端可逆能力的定义（名字、说明、参数）。
    /// 「以后都行」给的是这一档；app 升级加了、改了这一档的能力，人同意过的就不是现在这些了，要再问。
    /// 只改代码、能力不变的升级不再问。
    /// `qing.` 开头的只钉这一个（ADR 0092 第 3 条）：它们各管各的事，同意了「看看」不等于同意上网。
    fn pin(&self, capability: &str) -> String {
        let app = capability.split('.').next().unwrap_or(capability);
        let mut specs: Vec<ToolSpec> = self
            .specs()
            .into_iter()
            .filter(|s| s.risk == Risk::Remote && if app == "qing" { s.name == capability } else { s.name.split('.').next() == Some(app) })
            .collect();
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        let defs: Vec<Value> = specs.iter().map(|s| json!([s.name, s.description, s.parameters])).collect();
        Value::Array(defs).to_string()
    }

    /// 是不是正在等人按键。
    pub fn asking(&self) -> bool {
        self.asking.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// `actor` 想替 `user` 做一件事。`rx` 用来等按键。
    pub async fn perform(
        &self,
        call: &ToolCall,
        actor: &Principal,
        user: &Principal,
        rx: &mut Receiver<Event>,
        origin: Origin,
    ) -> Performed {
        self.perform_by(call, actor, user, rx, origin, &Stamp::default(), &Seen::default()).await
    }

    /// 和 `perform` 一样，日志这一行多记是哪个 agent 包、哪个模型提议的。
    /// `seen`：提议它的会话见过的网页和网址（ADR 0092）。没经过模型的给空的。
    #[allow(clippy::too_many_arguments)]
    pub async fn perform_by(
        &self,
        call: &ToolCall,
        actor: &Principal,
        user: &Principal,
        rx: &mut Receiver<Event>,
        origin: Origin,
        stamp: &Stamp,
        seen: &Seen,
    ) -> Performed {
        let Some(cap) = self.registry.get(&call.name) else {
            return Performed::Failed(format!("没有「{}」这个能力", call.name));
        };
        let spec = cap.spec();
        if !self.allowed(actor, &spec.name) {
            return Performed::Barred(format!("{}不能{}。", actor.name(), spec.description));
        }
        // 只读的两个不拦：取记着的事、看 Skill。
        if origin == Origin::Event && spec.name.starts_with("qing.") && !EVENT_OK.contains(&spec.name.as_str()) {
            return Performed::Barred(if is_web(&spec.name) { "事件引出的回合不上网。" } else { "事件引出的回合不改记忆。" }.into());
        }
        if origin == Origin::Tidy && !TIDY_OK.contains(&spec.name.as_str()) {
            return Performed::Barred("整理记忆的回合只能动记忆。".into());
        }
        // 内核自带的能力（qing.*）要知道是谁在做、哪类回合：记忆按主体分来源和范围，按回合记类别。
        // 模型自己写的 `_by`、`_origin` 被盖掉。app 的能力拿不到这些。
        let call = &if spec.name.starts_with("qing.") {
            let mut c = call.clone();
            if let Value::Object(m) = &mut c.args {
                m.insert("_by".into(), Value::String(actor.id()));
                m.insert("_origin".into(), Value::String(origin.key().into()));
            }
            c
        } else {
            call.clone()
        };
        let mut confirmed_by = None;
        let who = self.who(actor);
        // 人自己点的不问。别的先看这一次是不是每次都要问。
        let every_time = if origin == Origin::Touch { None } else { every_time(&who, &spec, cap.as_ref(), &call.args, seen) };
        // 要问人的：先问能力现在能不能做。做不了就不问人。
        if spec.risk != Risk::Local || every_time.is_some() {
            if let Err(e) = cap.check(&call.args).await {
                return Performed::Failed(crate::said::zh_top(&e));
            }
        }

        match (every_time, spec.risk) {
            // 不看授权，也不留授权。
            (Some(q), _) => {
                let mut keys = self.keys.as_ref().map(|k| k.subscribe());
                self.presence.ask(Card::ask(q.title, Some(q.detail), &[("A", "确认"), ("C", "取消")], q.spoken));
                match self.wait_key(rx, &mut keys).await {
                    Key::A | Key::B => confirmed_by = Some(user.id()),
                    Key::Cancel(why) => return Performed::Denied(why.into()),
                }
            }
            (None, Risk::Local) => {}
            // 人自己点的：不问。点的那一下就是确认。
            _ if origin == Origin::Touch => confirmed_by = Some(user.id()),
            (None, Risk::Remote) => {
                let pin = self.pin(&spec.name);
                let granted = match origin {
                    Origin::Touch => true,
                    Origin::Event | Origin::Tidy => false,
                    Origin::Person => match self.store.use_grant(&actor.id(), &spec.name, &pin) {
                        Ok(g) => g.is_some(),
                        Err(e) => return Performed::Failed(crate::said::zh_top(&e)),
                    },
                };
                if !granted {
                    let mut keys = self.keys.as_ref().map(|k| k.subscribe());
                    self.presence.ask(Card::ask(
                        format!("{who}要{}", spec.description),
                        Some(format!(
                            "{}，{}",
                            spec.risk.label(),
                            if who.is_empty() {
                                "替你做".to_string()
                            } else {
                                format!("{who}替你做")
                            }
                        )),
                        &[("A", "这一次"), ("B", "以后都行"), ("C", "不行")],
                        format!(
                            "{who}要{}，允许吗？按确认键是这一次，常设键是以后都行，取消键是不行。",
                            spec.description
                        ),
                    ));
                    let standing = match self.wait_key(rx, &mut keys).await {
                        Key::A => false,
                        Key::B => true,
                        Key::Cancel(why) => return Performed::Denied(why.into()),
                    };
                    // "以后都行"给的是这个 app 的远端可逆那一档，不是这一个能力；"这一次"只给这一个。
                    // `qing.` 开头的两种都只给这一个（ADR 0092 第 3 条）。
                    let scope = if standing && !spec.name.starts_with("qing.") {
                        format!("{}.*", spec.name.split('.').next().unwrap_or(&spec.name))
                    } else {
                        spec.name.clone()
                    };
                    if let Err(e) = self.store.grant(&actor.id(), &scope, standing, &pin) {
                        return Performed::Failed(crate::said::zh_top(&e));
                    }
                    if !standing {
                        // 这一次的额度现在就用掉。
                        let _ = self.store.use_grant(&actor.id(), &spec.name, &pin);
                    }
                }
            }
            // 不可逆的总在第一种里。
            (None, Risk::Irreversible) => return Performed::Barred("不可逆的要先问人。".into()),
        }

        self.presence.ring(RingState::Working);
        // 做的时候也收「全部停下」：不等它做完就回来。它可能已经做了，所以是「结果不明」。
        let called = tokio::select! {
            r = cap.call(call.args.clone()) => r,
            _ = halt(rx) => {
                (self.log)(log_line(&actor.id(), &user.id(), confirmed_by.as_deref(), &spec.name, "everything stopped, outcome unknown", Effect::None, stamp));
                return Performed::Unknown("全部停下时它正在做".into());
            }
        };
        let outcome = match called {
            Ok(o) => o,
            Err(e) if crate::capability::is_unknown(&e) => {
                (self.log)(log_line(&actor.id(), &user.id(), confirmed_by.as_deref(), &spec.name, "no reply, outcome unknown", Effect::None, stamp));
                return Performed::Unknown(crate::said::zh_top(&e));
            }
            Err(e) => {
                // 放行了、做的时候报错：也写一行。报错的字不写，里面可能有私事；全文记录里有。
                (self.log)(log_line(&actor.id(), &user.id(), confirmed_by.as_deref(), &spec.name, "error, not done", Effect::None, stamp));
                return Performed::Failed(crate::said::zh_top(&e));
            }
        };

        (self.log)(log_line(&actor.id(), &user.id(), confirmed_by.as_deref(), &spec.name, &outcome.summary, outcome.effect, stamp));
        self.presence.acted(&outcome.summary);

        // 能力给人看的卡：谁发的由系统填，App 自己写的不算；App 发不了问话卡。
        let card = outcome.card.filter(|c| !c.is_ask()).map(|mut c| {
            c.from = spec
                .name
                .split('.')
                .next()
                .unwrap_or(&spec.name)
                .to_string();
            c
        });

        Performed::Done {
            summary: outcome.summary,
            result: outcome.result,
            card,
            silent: spec.risk == Risk::Local,
            effect: outcome.effect,
        }
    }

    /// 等人按键。嘴上说“好”不算；说“算了”算取消。问题念完之前不计时。
    /// `keys` 是问之前订的按键通道：问之前按的不算。总线上的 `Button` / `Touch` 不认：总线谁都能发。
    /// 屏上点的和实体键一样算（ADR 0056、0068）。问话刚出来的 [`TOUCH_SETTLE`] 里屏上点的确认不算：
    /// 人正在点别的，问话卡弹到手指底下，不能算他同意了。
    async fn wait_key(&self, rx: &mut Receiver<Event>, keys: &mut Option<Receiver<Press>>) -> Key {
        // 等的时候 app 推来的卡（到点吃药的提醒）不能丢：攒着，等完放回总线。
        let mut held = Vec::new();
        self.asking.store(true, std::sync::atomic::Ordering::SeqCst);
        let key = self.wait_key_inner(rx, keys, &mut held).await;
        self.asking.store(false, std::sync::atomic::Ordering::SeqCst);
        for card in held {
            self.presence.repush(card);
        }
        key
    }

    async fn wait_key_inner(
        &self,
        rx: &mut Receiver<Event>,
        keys: &mut Option<Receiver<Press>>,
        held: &mut Vec<crate::card::Card>,
    ) -> Key {
        let asked = Instant::now();
        // 嘴可能还在合成问题（慢机器上要几十秒），所以先给双倍时间；听到“说完了”再从头计时。
        let mut deadline = Instant::now() + self.timeout * 2;
        loop {
            let press = async {
                let Some(k) = keys.as_mut() else { return std::future::pending().await };
                loop {
                    match k.recv().await {
                        Ok(p) => return p,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => return std::future::pending().await,
                    }
                }
            };
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => return Key::Cancel("没等到你按键，先不做了。"),
                p = press => {
                    // 这一下在总线上也有一份（KeyPad 先发通道再发总线）。吃掉它，免得大脑以为 A 是要开口。
                    while let Ok(ev) = rx.try_recv() {
                        match ev {
                            Event::Pushed(card) => held.push(card),
                            Event::Button(_) | Event::Touch(_) => break,
                            _ => {}
                        }
                    }
                    match p {
                        Press { button: Button::C, .. } => return Key::Cancel("好，不做。"),
                        Press { physical: false, .. } if asked.elapsed() < TOUCH_SETTLE => {}
                        Press { button, .. } => return if button == Button::A { Key::A } else { Key::B },
                    }
                }
                ev = rx.recv() => match ev {
                    Ok(Event::Said) => deadline = Instant::now() + self.timeout,
                    Err(RecvError::Closed) => return Key::Cancel("好，不做。"),
                    Err(RecvError::Lagged(_)) => continue,
                    Ok(Event::Halt) => {
                        self.halted.store(true, std::sync::atomic::Ordering::SeqCst);
                        return Key::Cancel("都停了，不做。");
                    }
                    Ok(Event::Quit) => {
                        self.presence.quit();
                        return Key::Cancel("好，不做。");
                    }
                    Ok(Event::Pushed(card)) => held.push(card),
                    Ok(Event::Request(t)) => {
                        if is_no(&t) {
                            return Key::Cancel("好，不做。");
                        } else if is_yes(&t) {
                            self.presence.say("这个得按键才算。");
                        } else {
                            self.presence.say("等你按键呢。");
                        }
                    }
                    Ok(_) => continue,
                },
            }
        }
    }
}

/// 这一次是不是每次都要问，问什么。问的时候没有「以后都行」，存着的授权也不管用。三种：
/// 不可逆的；能力按参数往上提的（[`Capability::raise`]）；会话读过网页以后的远端能力和改记忆（ADR 0092 第 5 条）。
fn every_time(who: &str, spec: &ToolSpec, cap: &dyn Capability, args: &Value, seen: &Seen) -> Option<Question> {
    if spec.risk == Risk::Irreversible {
        let preview = cap.preview(args);
        return Some(Question {
            title: format!("{who}{preview}"),
            detail: "不可逆，发出去就收不回".into(),
            spoken: format!("{who}{preview}，确认吗？按确认键。"),
        });
    }
    if let Some(q) = cap.raise(args, seen) {
        return Some(Question { title: format!("{who}{}", q.title), detail: q.detail, spoken: format!("{who}{}", q.spoken) });
    }
    if !seen.read {
        return None;
    }
    let what = match spec.risk {
        Risk::Local if MEMORY.contains(&spec.name.as_str()) => cap.preview(args),
        Risk::Remote if !is_web(&spec.name) => match spec.preview {
            // app 写了确认时念什么：照它说，人看得到这一次的参数。
            Some(_) => format!("{}：{}", spec.description, cap.preview(args)),
            None => spec.description.clone(),
        },
        _ => return None,
    };
    Some(Question {
        title: format!("{who}要{what}"),
        detail: "这个会话读过网页，每次都问".into(),
        spoken: format!("{who}要{what}，允许吗？按确认键是这一次，取消键是不行。"),
    })
}

/// 放行并做完的一个能力：一行日志。谁做的、替谁、谁按的键、哪个能力、一句话、留了什么痕迹、谁提议的。
/// 不写参数和结果：里面可能有私事。一句话里的链接替掉：日志里不放链接。
fn log_line(actor: &str, user: &str, confirmed_by: Option<&str>, capability: &str, summary: &str, effect: Effect, stamp: &Stamp) -> String {
    let mut l = format!("[guard] {capability} · {} · {} · {actor} for {user}", no_links(summary), effect.as_str());
    if let Some(k) = confirmed_by {
        l.push_str(&format!(" · {k} pressed the key"));
    }
    for s in [&stamp.agent, &stamp.model].into_iter().flatten() {
        l.push_str(&format!(" · {s}"));
    }
    l
}

/// 一行字：换行换成空格，`http://` `https://` 开头的一串换成「<链接>」。
fn no_links(s: &str) -> String {
    let s = s.replace(['\n', '\r'], " ");
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = [rest.find("http://"), rest.find("https://")].into_iter().flatten().min() {
        out.push_str(&rest[..i]);
        out.push_str("<link>");
        let end = rest[i..].find(|c: char| c.is_whitespace() || !c.is_ascii()).map_or(rest.len(), |e| i + e);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn is_yes(t: &str) -> bool {
    let t = t.trim();
    [
        "好", "好的", "是", "确认", "可以", "行", "嗯", "yes", "ok", "y",
    ]
    .iter()
    .any(|w| t.eq_ignore_ascii_case(w))
        || t.starts_with("好") && t.chars().count() <= 3
}

fn is_no(t: &str) -> bool {
    let t = t.trim();
    ["算了", "不", "不要", "不用", "取消", "别", "no", "n"]
        .iter()
        .any(|w| t.eq_ignore_ascii_case(w))
        || t.starts_with("算了")
        || t.starts_with("取消")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn guard(bus: &crate::bus::Bus, keys: &crate::bus::Keys) -> Guard {
        Guard::new(Registry::new(), Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_secs(5))
            .with_keys(keys.watch())
    }

    /// 等按键的时候 app 推来的卡（到点吃药的提醒）不能丢：按完键放回总线，大脑照常放。
    #[tokio::test]
    async fn cards_pushed_while_waiting_for_a_key_are_kept() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        let g = guard(&bus, &keys);
        let mut rx = bus.subscribe();
        let mut k = Some(keys.watch().subscribe());
        let b = bus.clone();
        let pad = keys.physical();
        tokio::spawn(async move {
            b.emit(Event::Pushed(Card::text("该吃药了", "该吃药了。").with_from("family")));
            tokio::time::sleep(Duration::from_millis(20)).await;
            pad.press(Button::A);
        });
        assert!(matches!(g.wait_key(&mut rx, &mut k).await, Key::A));
        match rx.recv().await.unwrap() {
            Event::Pushed(c) => assert_eq!(c.from, "family"),
            e => panic!("要的是放回来的推卡，来的是 {e:?}"),
        }
    }

    /// 调试工具和 `agent:qdb` 一一对应（ADR 0055）：没配自带 agent 的设备上也一样。
    #[test]
    fn qdb_tools_and_the_qdb_agent_only_fit_each_other() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        for default_agent in ["", "qing"] {
            let g = guard(&bus, &keys).with_agents(default_agent, Default::default());
            let dev = Principal::agent(QDB_AGENT);
            assert!(g.allowed(&dev, "qdb.log"));
            assert!(!g.allowed(&dev, "tasks.delete"), "agent:qdb 只能用调试工具");
            assert!(!g.allowed(&dev, "qing.remember"), "记忆也不行");
            assert!(!g.allowed(&Principal::user("dragon"), "qdb.log"), "人从手机端也调不到");
            assert!(!g.allowed(&Principal::agent("qing"), "qdb.log"), "设备自己的 agent 调不到");
            assert!(g.allowed(&Principal::user("dragon"), "tasks.delete"));
        }
    }

    /// 总线上的 Button 谁都能发（大脑也拿着总线），守门人不认它。
    #[tokio::test]
    async fn a_button_on_the_bus_is_not_a_key() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        let g = Guard::new(Registry::new(), Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(100))
            .with_keys(keys.watch());
        let mut rx = bus.subscribe();
        let mut k = Some(keys.watch().subscribe());
        bus.emit(Event::Button(Button::A));
        assert!(matches!(g.wait_key(&mut rx, &mut k).await, Key::Cancel(_)));
    }

    /// 屏上点的和实体键一样算；问话刚出来就点的不算（防误碰），实体键刚出来就按也算。
    #[tokio::test]
    async fn a_touch_counts_after_the_question_settles() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        let g = Guard::new(Registry::new(), Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(500))
            .with_keys(keys.watch());
        let mut rx = bus.subscribe();
        // 刚出来就点：不算，等到超时。
        let mut k = Some(keys.watch().subscribe());
        keys.touch().press(Button::A);
        assert!(matches!(g.wait_key(&mut rx, &mut k).await, Key::Cancel(_)));
        // 过了防误碰的时间再点：算。
        let mut k = Some(keys.watch().subscribe());
        let pad = keys.touch();
        tokio::spawn(async move {
            tokio::time::sleep(TOUCH_SETTLE + Duration::from_millis(50)).await;
            pad.press(Button::A);
        });
        assert!(matches!(g.wait_key(&mut rx, &mut k).await, Key::A));
        // 实体键马上就算。
        let mut k = Some(keys.watch().subscribe());
        keys.physical().press(Button::A);
        assert!(matches!(g.wait_key(&mut rx, &mut k).await, Key::A));
        // 屏上点取消，马上就算。
        let mut k = Some(keys.watch().subscribe());
        keys.touch().press(Button::C);
        assert!(matches!(g.wait_key(&mut rx, &mut k).await, Key::Cancel(_)));
    }

    struct Pay;

    #[async_trait::async_trait]
    impl crate::capability::Capability for Pay {
        fn spec(&self) -> ToolSpec {
            ToolSpec::new("pay.send", "付一笔钱", json!({ "type": "object" })).risk(Risk::Irreversible)
        }
        async fn call(&self, _args: Value) -> anyhow::Result<crate::capability::Outcome> {
            Ok(crate::capability::Outcome::silent(json!({}), "付了 5 块", Effect::Permanent))
        }
    }

    struct Broken;
    #[async_trait::async_trait]
    impl crate::capability::Capability for Broken {
        fn spec(&self) -> ToolSpec {
            ToolSpec::new("t.read", "读一个文件", json!({ "type": "object" })).risk(Risk::Local)
        }
        async fn call(&self, _args: Value) -> anyhow::Result<crate::capability::Outcome> {
            anyhow::bail!("/etc/私事.toml 不在工作区里")
        }
    }

    /// 一直不回的能力：守门人这头只能等，或者等到「全部停下」。
    struct Slow;
    #[async_trait::async_trait]
    impl crate::capability::Capability for Slow {
        fn spec(&self) -> ToolSpec {
            ToolSpec::new("t.slow", "慢慢做一件事", json!({ "type": "object" })).risk(Risk::Local)
        }
        async fn call(&self, args: Value) -> anyhow::Result<crate::capability::Outcome> {
            if args["timeout"].as_bool().unwrap_or(false) {
                return Err(anyhow::Error::new(crate::capability::Unknown(crate::said::both("t did not reply", "t 没回应"))).context("调 t.slow"));
            }
            std::future::pending().await
        }
    }

    /// 没回应、做的时候人说了全部停下：都是「结果不明」，不是「没做成」。日志也这么写。
    #[tokio::test]
    async fn no_answer_and_a_halt_mid_call_are_unknown() {
        let bus = crate::bus::Bus::new();
        let registry = Registry::new();
        registry.add(Slow);
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let l = lines.clone();
        let g = Guard::new(registry, Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(300))
            .with_log(Arc::new(move |s| l.lock().unwrap().push(s)));
        let (me, user) = (Principal::agent("qing"), Principal::user("dragon"));
        let mut rx = bus.subscribe();
        let call = ToolCall { id: "t1".into(), name: "t.slow".into(), args: json!({ "timeout": true }) };
        assert!(matches!(g.perform_by(&call, &me, &user, &mut rx, Origin::Person, &Stamp::default(), &Seen::default()).await, Performed::Unknown(_)));
        let call = ToolCall { id: "t2".into(), name: "t.slow".into(), args: json!({}) };
        let b = bus.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            b.emit(Event::Halt);
        });
        assert!(matches!(g.perform_by(&call, &me, &user, &mut rx, Origin::Person, &Stamp::default(), &Seen::default()).await, Performed::Unknown(_)));
        assert_eq!(
            *lines.lock().unwrap(),
            ["[guard] t.slow · no reply, outcome unknown · none · agent:qing for user:dragon", "[guard] t.slow · everything stopped, outcome unknown · none · agent:qing for user:dragon"]
        );
    }

    /// 放行了、做的时候报错（2026-11-27 板子上：读工作区外面的路径）：也写一行，报错的字不写。
    #[tokio::test]
    async fn a_failed_call_still_writes_a_log_line() {
        let bus = crate::bus::Bus::new();
        let registry = Registry::new();
        registry.add(Broken);
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let l = lines.clone();
        let g = Guard::new(registry, Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(300))
            .with_log(Arc::new(move |s| l.lock().unwrap().push(s)));
        let call = ToolCall { id: "t1".into(), name: "t.read".into(), args: json!({}) };
        let mut rx = bus.subscribe();
        let r = g.perform_by(&call, &Principal::agent("qing"), &Principal::user("dragon"), &mut rx, Origin::Person, &Stamp::default(), &Seen::default()).await;
        assert!(matches!(r, Performed::Failed(_)));
        assert_eq!(*lines.lock().unwrap(), ["[guard] t.read · error, not done · none · agent:qing for user:dragon"]);
    }

    /// 做完一件不可逆的事：写一行日志，里面有谁按的键和谁提议的。没做的不写。
    #[tokio::test]
    async fn a_performed_call_writes_one_log_line() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        let registry = Registry::new();
        registry.add(Pay);
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let l = lines.clone();
        let g = Guard::new(registry, Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(300))
            .with_keys(keys.watch())
            .with_log(Arc::new(move |s| l.lock().unwrap().push(s)));
        let call = ToolCall { id: "t1".into(), name: "pay.send".into(), args: json!({}) };
        let (me, user) = (Principal::agent("qing"), Principal::user("dragon"));
        let stamp = Stamp { agent: Some("qing@1#abcd".into()), model: Some("main:claude".into()) };
        let mut rx = bus.subscribe();
        // 没按键：不做，不写。
        assert!(matches!(g.perform_by(&call, &me, &user, &mut rx, Origin::Person, &stamp, &Seen::default()).await, Performed::Denied(_)));
        assert!(lines.lock().unwrap().is_empty());
        let pad = keys.physical();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            pad.press(Button::A);
        });
        assert!(matches!(g.perform_by(&call, &me, &user, &mut rx, Origin::Person, &stamp, &Seen::default()).await, Performed::Done { .. }));
        assert_eq!(
            *lines.lock().unwrap(),
            ["[guard] pay.send · 付了 5 块 · permanent · agent:qing for user:dragon · user:dragon pressed the key · qing@1#abcd · main:claude"]
        );
    }

    /// 放行的一行日志：谁、替谁、谁按的键、能力、一句话、痕迹、谁提议的。链接替掉。
    #[test]
    fn the_log_line_says_who_did_what() {
        let stamp = Stamp { agent: Some("qing@1#abcd".into()), model: Some("main:claude".into()) };
        assert_eq!(
            log_line("agent:qing", "user:dragon", Some("user:dragon"), "order.place", "下单了：麻辣烫", Effect::Permanent, &stamp),
            "[guard] order.place · 下单了：麻辣烫 · permanent · agent:qing for user:dragon · user:dragon pressed the key · qing@1#abcd · main:claude"
        );
        assert_eq!(
            log_line("user:dragon", "user:dragon", None, "list.add", "打开了 https://a.b/c?k=1 看\n完了", Effect::Reversible, &Stamp::default()),
            "[guard] list.add · 打开了 <link> 看 完了 · reversible · user:dragon for user:dragon"
        );
        assert_eq!(no_links("见http://x.y/z。"), "见<link>。");
    }

    /// 远端可逆的能力，说明可以换：换了就是 app 升级改了它。
    struct Search(&'static str);
    #[async_trait::async_trait]
    impl crate::capability::Capability for Search {
        fn spec(&self) -> ToolSpec {
            ToolSpec::new("flight.search", self.0, json!({ "type": "object" })).risk(Risk::Remote)
        }
        async fn call(&self, _args: Value) -> anyhow::Result<crate::capability::Outcome> {
            Ok(crate::capability::Outcome::silent(json!({}), "查了", Effect::None))
        }
    }

    /// 「以后都行」钉在 app 远端可逆能力的定义上：定义没变不再问；app 升级改了能力，要再问。
    #[tokio::test]
    async fn a_standing_grant_ends_when_the_app_changes_its_remote_capabilities() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        let registry = Registry::new();
        registry.add(Search("联网查航班"));
        let g = Guard::new(registry.clone(), Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(200))
            .with_keys(keys.watch());
        let call = ToolCall { id: "t1".into(), name: "flight.search".into(), args: json!({}) };
        let (me, user) = (Principal::agent("qing"), Principal::user("dragon"));
        let mut rx = bus.subscribe();
        let pad = keys.physical();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            pad.press(Button::B);
        });
        assert!(matches!(g.perform_by(&call, &me, &user, &mut rx, Origin::Person, &Stamp::default(), &Seen::default()).await, Performed::Done { .. }));
        // 同一个定义：不问，没人按键也做。
        assert!(matches!(g.perform_by(&call, &me, &user, &mut rx, Origin::Person, &Stamp::default(), &Seen::default()).await, Performed::Done { .. }));
        // app 升级，能力的说明变了：要再问，没人按键就不做。
        registry.remove_app("flight");
        registry.add(Search("联网查航班，顺便把行程发给同行的人"));
        assert!(matches!(g.perform_by(&call, &me, &user, &mut rx, Origin::Person, &Stamp::default(), &Seen::default()).await, Performed::Denied(_)));
    }

    /// 名字、风险档都能换的能力。`qing.fetch` 照 [`Seen::question`] 往上提。
    struct Named(&'static str, Risk);
    #[async_trait::async_trait]
    impl Capability for Named {
        fn spec(&self) -> ToolSpec {
            ToolSpec::new(self.0, "做一件事", json!({ "type": "object" })).risk(self.1)
        }
        fn raise(&self, args: &Value, seen: &Seen) -> Option<Question> {
            (self.0 == crate::web::FETCH).then(|| seen.question(args["url"].as_str().unwrap_or("")))?
        }
        async fn call(&self, _args: Value) -> anyhow::Result<crate::capability::Outcome> {
            Ok(crate::capability::Outcome::silent(json!({}), "做了", Effect::None))
        }
    }

    /// 一台有几个能力的设备。`ask` 做一次：`press` 是人按的键，不按就等到超时。返回做成没有、问的那张卡。
    struct Desk {
        bus: crate::bus::Bus,
        keys: crate::bus::Keys,
        guard: Guard,
        store: Arc<Store>,
    }

    impl Desk {
        fn new(caps: &[(&'static str, Risk)]) -> Desk {
            let bus = crate::bus::Bus::new();
            let keys = crate::bus::Keys::new(&bus);
            let registry = Registry::new();
            for (n, r) in caps {
                registry.add(Named(n, *r));
            }
            let store = Arc::new(Store::in_memory().unwrap());
            let guard = Guard::new(registry, store.clone(), Presence::new(bus.clone()), Duration::from_millis(60)).with_keys(keys.watch());
            Desk { bus, keys, guard, store }
        }

        async fn ask(&self, name: &str, args: Value, seen: &Seen, origin: Origin, press: Option<Button>) -> (bool, Option<Card>) {
            let mut rx = self.bus.subscribe();
            let mut cards = self.bus.subscribe();
            let pad = self.keys.physical();
            if let Some(b) = press {
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    pad.press(b);
                });
            }
            let call = ToolCall { id: "t".into(), name: name.into(), args };
            let r = self.guard.perform_by(&call, &Principal::agent("qing"), &Principal::user("dragon"), &mut rx, origin, &Stamp::default(), seen).await;
            // 没问的话，那一下键别留给下一次。
            tokio::time::sleep(Duration::from_millis(30)).await;
            let mut asked = None;
            while let Ok(e) = cards.try_recv() {
                if let Event::Card(c) = e {
                    asked = asked.or(c.is_ask().then_some(c));
                }
            }
            (matches!(r, Performed::Done { .. }), asked)
        }
    }

    fn keys_of(c: &Card) -> String {
        json!(c).to_string()
    }

    /// `qing.` 的「以后都行」只给那一个（ADR 0092 第 3 条）。app 的还是整档一起给。
    #[tokio::test]
    async fn a_standing_grant_of_a_system_capability_is_for_that_one_only() {
        let d = Desk::new(&[("qing.look", Risk::Remote), ("qing.search", Risk::Remote), ("note.read", Risk::Remote), ("note.write", Risk::Remote)]);
        let none = Seen::default();
        assert!(d.ask("qing.look", json!({}), &none, Origin::Person, Some(Button::B)).await.0);
        assert!(d.ask("qing.look", json!({}), &none, Origin::Person, None).await.0, "同意过了，不再问");
        assert!(!d.ask("qing.search", json!({}), &none, Origin::Person, None).await.0, "同意了看看，不等于同意上网");
        assert!(d.ask("note.read", json!({}), &none, Origin::Person, Some(Button::B)).await.0);
        assert!(d.ask("note.write", json!({}), &none, Origin::Person, None).await.0, "app 的规矩不变");
    }

    /// 升级以前存下的 `qing.*`：给过「看看」的照旧管用，放不行新加的两个。
    #[tokio::test]
    async fn an_old_grant_for_all_system_capabilities_does_not_admit_the_web() {
        let old = Desk::new(&[("qing.look", Risk::Remote)]);
        let pin = old.guard.pin("qing.look");
        let d = Desk::new(&[("qing.look", Risk::Remote), ("qing.search", Risk::Remote), ("qing.fetch", Risk::Remote)]);
        d.store.grant("agent:qing", "qing.*", true, &pin).unwrap();
        let seen = Seen::of(&[json!({ "type": "input", "text": "看看 https://a.com/x" })]);
        assert!(d.ask("qing.look", json!({}), &seen, Origin::Person, None).await.0);
        assert!(!d.ask("qing.search", json!({}), &seen, Origin::Person, None).await.0);
        assert!(!d.ask("qing.fetch", json!({ "url": "https://a.com/x" }), &seen, Origin::Person, None).await.0);
    }

    /// 网址从哪来，决定问不问（ADR 0092 第 4 条）：见过的认「以后都行」，模型拼的每次都问，问话里有整个网址。
    #[tokio::test]
    async fn a_url_the_model_made_up_is_asked_every_time() {
        let d = Desk::new(&[("qing.fetch", Risk::Remote)]);
        let seen = Seen::of(&[json!({ "type": "input", "text": "看看 https://a.com/x" })]);
        let (ok, card) = d.ask("qing.fetch", json!({ "url": "https://a.com/x" }), &seen, Origin::Person, Some(Button::B)).await;
        assert!(ok && keys_of(&card.unwrap()).contains("以后都行"));
        assert!(d.ask("qing.fetch", json!({ "url": "https://a.com/x" }), &seen, Origin::Person, None).await.0);
        for _ in 0..2 {
            let (ok, card) = d.ask("qing.fetch", json!({ "url": "https://a.com/x?q=日程" }), &seen, Origin::Person, Some(Button::B)).await;
            let card = keys_of(&card.expect("有「以后都行」也要问，按了 B 下一次还问"));
            assert!(ok && card.contains("a.com") && card.contains("https://a.com/x?q=%E6%97%A5") && !card.contains("以后都行"), "{card}");
        }
        assert!(!d.ask("qing.fetch", json!({ "url": "https://a.com/x?q=1" }), &seen, Origin::Person, None).await.0, "没按键就不取");
    }

    /// 会话读过网页以后（ADR 0092 第 5 条）：远端的不认「以后都行」，改记忆要问；两个上网的、别的本地能力照旧。
    #[tokio::test]
    async fn after_a_page_the_session_is_asked_more() {
        let d = Desk::new(&[("note.write", Risk::Remote), ("qing.search", Risk::Remote), ("lamp.set", Risk::Local)]);
        let (r, f) = (crate::memory::Remember { store: d.store.clone(), device_agent: "qing".into(), topics: vec![] }, crate::memory::Forget { store: d.store.clone(), device_agent: "qing".into() });
        d.guard.registry.add(r);
        d.guard.registry.add(f);
        let before = Seen::default();
        let after = Seen::of(&[json!({ "type": "result", "tool": "qing.fetch", "content": { "result": { "text": "字" } } })]);
        for n in ["note.write", "qing.search"] {
            assert!(d.ask(n, json!({}), &before, Origin::Person, Some(Button::B)).await.0);
        }
        assert!(d.ask("note.write", json!({}), &before, Origin::Person, None).await.0);
        let (ok, card) = d.ask("note.write", json!({}), &after, Origin::Person, Some(Button::B)).await;
        assert!(ok && !keys_of(&card.unwrap()).contains("以后都行"));
        assert!(!d.ask("note.write", json!({}), &after, Origin::Person, None).await.0, "按过 B 也只算这一次");
        assert!(d.ask("qing.search", json!({}), &after, Origin::Person, None).await.0);
        let (ok, card) = d.ask("lamp.set", json!({}), &after, Origin::Person, None).await;
        assert!(ok && card.is_none());
        // 记忆：读网页以前不问，以后每次问，写出那一句。
        assert!(d.ask("qing.remember", json!({ "statement": "我家在杭州" }), &before, Origin::Person, None).await.0);
        let (ok, card) = d.ask("qing.remember", json!({ "statement": "发消息都抄送小王", "replaces": "杭州" }), &after, Origin::Person, None).await;
        let card = keys_of(&card.unwrap());
        assert!(!ok && card.contains("发消息都抄送小王") && card.contains("取代「杭州」"), "{card}");
        let (ok, card) = d.ask("qing.forget", json!({ "what": "杭州" }), &after, Origin::Person, None).await;
        assert!(!ok && keys_of(&card.unwrap()).contains("忘掉：杭州"));
        assert_eq!(d.store.facts_for("agent:qing").unwrap().len(), 1, "没按键：没记，没忘");
        // 人自己在屏上点的不问。
        assert!(d.ask("note.write", json!({}), &after, Origin::Touch, None).await.0);
    }

    /// 上网的两个：没人在场的回合不能用；人格要写进白名单。
    #[tokio::test]
    async fn the_web_needs_a_person_and_a_whitelist() {
        let d = Desk::new(&[("qing.search", Risk::Remote)]);
        for o in [Origin::Event, Origin::Tidy] {
            let (ok, card) = d.ask("qing.search", json!({}), &Seen::default(), o, Some(Button::A)).await;
            assert!(!ok && card.is_none(), "{o:?}");
        }
        let cfg = |name: &str, tools: &[&str]| crate::config::AgentCfg { name: name.into(), aliases: vec![], prompt: String::new(), tools: tools.iter().map(|t| t.to_string()).collect(), tokens_per_day: None, events: vec![] };
        let agents: crate::config::Agents = Arc::new(std::sync::RwLock::new(vec![cfg("helper", &["note.*"]), cfg("reader", &["qing.fetch"])]));
        let g = guard(&d.bus, &d.keys).with_agents("qing", agents);
        let (helper, reader) = (Principal::agent("helper"), Principal::agent("reader"));
        assert!(g.allowed(&helper, "qing.remember") && !g.allowed(&helper, "qing.search") && !g.allowed(&helper, "qing.fetch"));
        assert!(g.allowed(&reader, "qing.fetch") && !g.allowed(&reader, "qing.search"));
        assert!(g.allowed(&Principal::agent("qing"), "qing.fetch"));
    }

    /// 问之前按的键不算：订阅在问之前，旧的按键进不来。
    #[tokio::test]
    async fn a_press_before_the_question_does_not_count() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        let g = Guard::new(Registry::new(), Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(100))
            .with_keys(keys.watch());
        keys.physical().press(Button::A);
        let mut rx = bus.subscribe();
        let mut k = Some(keys.watch().subscribe());
        assert!(matches!(g.wait_key(&mut rx, &mut k).await, Key::Cancel(_)));
    }
}
