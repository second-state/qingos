//! 守门人：唯一能调能力的入口。
//!
//! 每个动作都经过它：查权限 → 该问就问（亮灯等按键）→ 执行 → 记账。
//! 大脑拿不到能力的登记簿，只能拿到登记簿里的“说明书”（[`Guard::specs`]）。

use crate::bus::{Event, KeyWatch, Press};
use crate::capability::{Effect, Registry};
use crate::card::Card;
use crate::presence::Presence;
use crate::store::{NewEntry, Store};
use crate::types::{Button, Principal, RingState, Risk, ToolCall, ToolSpec};
use anyhow::Result;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::{error::RecvError, Receiver};
use tokio::time::Instant;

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
    /// 按键从这里来（实体键、屏上点的）。没有就等不到键，该问的都不做。
    keys: Option<KeyWatch>,
}

/// 一次动作的下场。
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Performed {
    Done {
        id: i64,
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
    /// 能力本身出错了。
    Failed(String),
}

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
}

impl Origin {
    /// 记忆里记的回合类别。
    pub fn key(self) -> &'static str {
        match self {
            Origin::Person => "person",
            Origin::Event => "event",
        }
    }
}

/// 账本这一行是谁提议的：agent 包（`qing@版本#散列`）和模型（`后端:型号`）。人直接做的为空。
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
            registry,
            store,
            presence,
            timeout,
            default_agent: String::new(),
            agents: Default::default(),
            keys: None,
        }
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
        match actor {
            Principal::User(_) => true,
            Principal::Agent(n) if *n == self.default_agent || self.default_agent.is_empty() => {
                true
            }
            // 内核自带的（记忆）谁都能用，各记各的范围。
            Principal::Agent(_) if tool.starts_with("qing.") => true,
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

    /// `actor` 想替 `user` 做一件事。`rx` 用来等按键。
    pub async fn perform(
        &self,
        call: &ToolCall,
        actor: &Principal,
        user: &Principal,
        rx: &mut Receiver<Event>,
        origin: Origin,
    ) -> Performed {
        self.perform_by(call, actor, user, rx, origin, &Stamp::default()).await
    }

    /// 和 `perform` 一样，账本这一行多记是哪个 agent 包、哪个模型提议的。
    pub async fn perform_by(
        &self,
        call: &ToolCall,
        actor: &Principal,
        user: &Principal,
        rx: &mut Receiver<Event>,
        origin: Origin,
        stamp: &Stamp,
    ) -> Performed {
        let Some(cap) = self.registry.get(&call.name) else {
            return Performed::Failed(format!("没有「{}」这个能力", call.name));
        };
        let spec = cap.spec();
        if !self.allowed(actor, &spec.name) {
            return Performed::Denied(format!("{}不能{}。", actor.name(), spec.description));
        }
        if origin == Origin::Event && spec.name.starts_with("qing.") {
            return Performed::Denied("事件引出的回合不改记忆。".into());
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
        // 要问人的：先问能力现在能不能做。做不了就不问人。
        if spec.risk != Risk::Local {
            if let Err(e) = cap.check(&call.args).await {
                return Performed::Failed(e.to_string());
            }
        }

        match spec.risk {
            Risk::Local => {}
            Risk::Remote => {
                let granted = match origin {
                    Origin::Event => false,
                    Origin::Person => match self.store.use_grant(&actor.id(), &spec.name) {
                        Ok(g) => g.is_some(),
                        Err(e) => return Performed::Failed(e.to_string()),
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
                    let standing = match self.wait_key(rx, &mut keys, true).await {
                        Key::A => false,
                        Key::B => true,
                        Key::Cancel(why) => return Performed::Denied(why.into()),
                    };
                    // "以后都行"给的是这个 app 的远端可逆那一档，不是这一个能力；"这一次"只给这一个。
                    let scope = if standing {
                        format!("{}.*", spec.name.split('.').next().unwrap_or(&spec.name))
                    } else {
                        spec.name.clone()
                    };
                    if let Err(e) = self.store.grant(&actor.id(), &scope, standing) {
                        return Performed::Failed(e.to_string());
                    }
                    if !standing {
                        // 这一次的额度现在就用掉。
                        let _ = self.store.use_grant(&actor.id(), &spec.name);
                    }
                }
            }
            Risk::Irreversible => {
                let preview = cap.preview(&call.args);
                let mut keys = self.keys.as_ref().map(|k| k.subscribe());
                self.presence.ask(Card::ask(
                    format!("{who}{preview}"),
                    Some("不可逆，发出去就收不回".into()),
                    &[("A", "确认"), ("C", "取消")],
                    format!("{who}{preview}，确认吗？按确认键。"),
                ));
                match self.wait_key(rx, &mut keys, false).await {
                    Key::A | Key::B => confirmed_by = Some(user.id()),
                    Key::Cancel(why) => return Performed::Denied(why.into()),
                }
            }
        }

        self.presence.ring(RingState::Working);
        let outcome = match cap.call(call.args.clone()).await {
            Ok(o) => o,
            Err(e) => return Performed::Failed(e.to_string()),
        };

        let entry = NewEntry {
            actor: actor.id(),
            on_behalf_of: user.id(),
            confirmed_by,
            capability: spec.name.clone(),
            args: call.args.clone(),
            result: outcome.result.clone(),
            summary: outcome.summary.clone(),
            effect: outcome.effect,
            undo_of: None,
            agent: stamp.agent.clone(),
            model: stamp.model.clone(),
        };
        let id = match self.store.append(entry) {
            Ok(id) => id,
            Err(e) => return Performed::Failed(format!("记账失败：{e}")),
        };
        self.presence.acted(id, &outcome.summary);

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
            id,
            summary: outcome.summary,
            result: outcome.result,
            card,
            silent: spec.risk == Risk::Local,
            effect: outcome.effect,
        }
    }

    /// 撤销最近一件留了痕迹的事。返回该说的话。
    pub async fn undo_last(&self, actor: &Principal, user: &Principal) -> Result<String> {
        let Some(entry) = self.store.last_effectful(&actor.id())? else {
            return Ok("没有能撤的。".into());
        };
        self.undo_entry(entry, actor, user).await
    }

    /// 撤销指定的一件事（“把那个航班提醒取消”）。
    pub async fn undo_entry(
        &self,
        entry: crate::store::Entry,
        actor: &Principal,
        user: &Principal,
    ) -> Result<String> {
        if entry.effect == Effect::Permanent {
            return Ok(format!("「{}」撤不了，已经发出去了。", entry.summary));
        }
        let Some(cap) = self.registry.get(&entry.capability) else {
            return Ok(format!("「{}」用的能力已经不在了，撤不了。", entry.summary));
        };
        let msg = cap.undo(&entry.args, &entry.result).await?;
        // 撤销没有按键：confirmed_by 只记真按过实体键的，这里不填。
        let id = self.store.append(NewEntry {
            actor: actor.id(),
            on_behalf_of: user.id(),
            confirmed_by: None,
            capability: entry.capability.clone(),
            args: entry.args.clone(),
            result: json!({ "undo_of": entry.id }),
            summary: format!("撤销 #{}：{}", entry.id, msg),
            effect: Effect::Reversible,
            undo_of: Some(entry.id),
            agent: None,
            model: None,
        })?;
        self.presence.acted(id, &format!("撤销 #{}", entry.id));
        Ok(format!("已撤销：{msg}"))
    }

    /// 等人按键。嘴上说“好”不算；说“算了”算取消。问题念完之前不计时。
    /// `keys` 是问之前订的按键通道：问之前按的不算。总线上的 `Button` / `Touch` 不认：总线谁都能发。
    /// `touch_ok`：屏上点的键算不算。"允许吗"算（人在场就行）；不可逆的只认实体键。
    async fn wait_key(&self, rx: &mut Receiver<Event>, keys: &mut Option<Receiver<Press>>, touch_ok: bool) -> Key {
        // 等的时候 app 推来的卡（到点吃药的提醒）不能丢：攒着，等完放回总线。
        let mut held = Vec::new();
        let key = self.wait_key_inner(rx, keys, touch_ok, &mut held).await;
        for card in held {
            self.presence.repush(card);
        }
        key
    }

    async fn wait_key_inner(
        &self,
        rx: &mut Receiver<Event>,
        keys: &mut Option<Receiver<Press>>,
        touch_ok: bool,
        held: &mut Vec<crate::card::Card>,
    ) -> Key {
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
                        Press { button, physical } if physical || touch_ok => {
                            return if button == Button::A { Key::A } else { Key::B };
                        }
                        Press { .. } => self.presence.say("这个不可逆，屏上点不算，要按实体键。"),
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
        assert!(matches!(g.wait_key(&mut rx, &mut k, false).await, Key::A));
        match rx.recv().await.unwrap() {
            Event::Pushed(c) => assert_eq!(c.from, "family"),
            e => panic!("要的是放回来的推卡，来的是 {e:?}"),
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
        assert!(matches!(g.wait_key(&mut rx, &mut k, false).await, Key::Cancel(_)));
    }

    /// 屏上点的：允许吗算，不可逆不算。
    #[tokio::test]
    async fn a_touch_counts_only_where_presence_is_enough() {
        let bus = crate::bus::Bus::new();
        let keys = crate::bus::Keys::new(&bus);
        let g = Guard::new(Registry::new(), Arc::new(Store::in_memory().unwrap()), Presence::new(bus.clone()), Duration::from_millis(100))
            .with_keys(keys.watch());
        let mut rx = bus.subscribe();
        let mut k = Some(keys.watch().subscribe());
        keys.touch().press(Button::A);
        assert!(matches!(g.wait_key(&mut rx, &mut k, true).await, Key::A));
        let mut k = Some(keys.watch().subscribe());
        keys.touch().press(Button::A);
        assert!(matches!(g.wait_key(&mut rx, &mut k, false).await, Key::Cancel(_)));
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
        assert!(matches!(g.wait_key(&mut rx, &mut k, false).await, Key::Cancel(_)));
    }
}
