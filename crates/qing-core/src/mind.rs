//! 大脑：把听到的话加上下文问模型，跑工具调用循环。
//!
//! 它碰不到能力，只能请守门人办事。“撤销”和“你刚才做了什么”不经过模型。

use crate::bus::{Bus, Event};
use crate::config::Config;
use crate::guard::{Guard, Performed};
use crate::model::{Message, ModelSlot};
use crate::presence::Presence;
use crate::store::Store;
use crate::types::{Button, Principal, RingState, Risk};
use anyhow::Result;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::broadcast::{error::RecvError, Receiver};

pub struct Mind {
    cfg: Config,
    model: Arc<ModelSlot>,
    guard: Arc<Guard>,
    store: Arc<Store>,
    presence: Presence,
    bus: Bus,
    /// 在构造时就订阅，免得起得慢漏掉第一句话。
    rx: Receiver<Event>,
    me: Principal,
    user: Principal,
}

impl Mind {
    pub fn new(
        cfg: Config,
        model: Arc<ModelSlot>,
        guard: Arc<Guard>,
        store: Arc<Store>,
        presence: Presence,
        bus: Bus,
    ) -> Self {
        let me = Principal::agent(cfg.device.name.clone());
        let user = Principal::user(cfg.user.name.clone());
        let rx = bus.subscribe();
        Mind {
            cfg,
            model,
            guard,
            store,
            presence,
            bus,
            rx,
            me,
            user,
        }
    }

    pub async fn run(mut self) {
        let mut rx = std::mem::replace(&mut self.rx, self.bus.subscribe());
        let mut muted = false;
        // 耳朵在不在追问窗口里。有感官进程时由它的 Wake/Sleep 决定；没有时每句话都算醒着。
        let mut awake = false;
        let mut near = false;
        let mut last_greeting: Option<std::time::Instant> = None;
        self.presence.ring(RingState::Idle);
        loop {
            match rx.recv().await {
                Ok(Event::Wake(_)) => {
                    if muted {
                        continue;
                    }
                    awake = true;
                    // 人开口了，嘴上的话停掉。
                    self.bus.emit(Event::Hush);
                    self.presence.ring(RingState::Listening);
                }
                Ok(Event::Sleep) => {
                    awake = false;
                    self.presence.ring(RingState::Idle);
                }
                Ok(Event::Heard(text)) => {
                    if muted {
                        continue;
                    }
                    self.presence.ring(RingState::Listening);
                    self.handle(&text, &mut rx).await;
                    self.presence.ring(if awake {
                        RingState::Listening
                    } else {
                        RingState::Idle
                    });
                }
                // 没在等确认的时候按 A：按键说话。
                Ok(Event::Button(Button::A)) => {
                    if !muted {
                        self.bus.emit(Event::Wake("按键".into()));
                    }
                }
                Ok(Event::Button(Button::C)) => {
                    muted = !muted;
                    self.presence.ring(if muted {
                        RingState::Muted
                    } else {
                        RingState::Idle
                    });
                }
                // 物理静音开关：硬件已经把麦克风断了，这里只是把灯和状态对上。
                Ok(Event::Mute(on)) => {
                    muted = on;
                    self.presence.ring(if on {
                        RingState::Muted
                    } else {
                        RingState::Idle
                    });
                }
                Ok(Event::Distance(cm)) => {
                    let now_near = cm <= self.cfg.bridge.near_cm;
                    if now_near != near {
                        near = now_near;
                        self.bus.emit(Event::Near(near));
                        if near && !muted && !awake {
                            self.greet(&mut last_greeting);
                        }
                    }
                }
                Ok(Event::TimerFired(label)) => self.presence.say(format!("计时到了：{label}")),
                // 外设报的事：念出来。静音了就只记着不说。
                Ok(Event::Notice { source, text }) => {
                    if muted {
                        eprintln!("[mind] 静音中，{source}说：{text}");
                    } else {
                        self.presence.say(text);
                    }
                }
                Ok(Event::Quit) | Err(RecvError::Closed) => break,
                _ => {}
            }
        }
    }

    async fn handle(&self, text: &str, rx: &mut Receiver<Event>) {
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        if is_undo(t) {
            match self.guard.undo_last(&self.me, &self.user).await {
                Ok(m) => self.presence.say(m),
                Err(e) => self.presence.say(format!("撤不了：{e}")),
            }
            return;
        }
        if is_recap(t) {
            self.recap();
            return;
        }
        // “控制台口令是多少”：念出来，数字一个一个说。板子上没串口看的时候靠这个配对。
        if t.contains("口令") && !self.cfg.console.code.is_empty() {
            let digits: Vec<&str> = self
                .cfg
                .console
                .code
                .chars()
                .map(|c| match c {
                    '0' => "零",
                    '1' => "一",
                    '2' => "二",
                    '3' => "三",
                    '4' => "四",
                    '5' => "五",
                    '6' => "六",
                    '7' => "七",
                    '8' => "八",
                    '9' => "九",
                    _ => "",
                })
                .collect();
            self.presence
                .say(format!("控制台的口令是{}。", digits.join(" ")));
            return;
        }
        // “把那个航班提醒取消”：撤掉最近一个计时，不用撤销别的。
        if t.contains("取消") && (t.contains("提醒") || t.contains("计时") || t.contains("闹钟"))
        {
            match self.store.last_of("timer.set") {
                Ok(Some(entry)) => match self.guard.undo_entry(entry, &self.me, &self.user).await {
                    Ok(m) => self.presence.say(m),
                    Err(e) => self.presence.say(format!("撤不了：{e}")),
                },
                _ => self.presence.say("没有在计时的提醒。"),
            }
            return;
        }
        // “订一份上次那家的外卖”：上次是什么，从账本里找，告诉模型。
        let mut text_for_model = t.to_string();
        if t.contains("上次") && (t.contains("外卖") || t.contains("订") || t.contains("点"))
        {
            match self.store.last_of("order.place") {
                Ok(Some(entry)) => {
                    let item = entry.args["item"].as_str().unwrap_or("外卖").to_string();
                    self.presence.say(format!("上次是{item}。"));
                    text_for_model = format!("{t}（上次那家：{item}）");
                }
                _ => {
                    self.presence.say("账本里没有上次点的外卖。");
                    return;
                }
            }
        }
        let t = text_for_model.as_str();
        // 点名叫某个装的 agent：“让旅行助手查航班”。剩下的话归它，用它的身份和它能用的能力。
        let (agent, t) = self.pick_agent(t);
        let me = match agent {
            Some(a) => Principal::agent(a.name.clone()),
            None => self.me.clone(),
        };
        // 装的 agent 被叫去干它不能干的事：规则能看出来的，直接回绝，不用问模型。
        if let Some(a) = agent {
            let all = self.guard.specs();
            let has_any = |name: &str| all.iter().any(|s| s.name == name);
            let wanted = crate::route::local_call(t, &has_any)
                .or_else(|| crate::route::remote_call(t, &has_any));
            if let Some(call) = wanted {
                if !a.tools.contains(&call.name) {
                    let desc = all
                        .iter()
                        .find(|s| s.name == call.name)
                        .map(|s| s.description.clone())
                        .unwrap_or_default();
                    self.presence.say(format!("{}不能{desc}。", a.name));
                    return;
                }
            }
        }
        // 本地闭环：规则能对上本地可逆的能力，就不上远端。
        let specs = self.specs_for(agent);
        let has = |name: &str| specs.iter().any(|s| s.name == name);
        if let Some(call) = crate::route::local_call(t, &has) {
            let local = specs
                .iter()
                .any(|s| s.name == call.name && s.risk == Risk::Local);
            if local {
                match self.guard.perform(&call, &me, &self.user, rx).await {
                    Performed::Done { silent, .. } => {
                        if silent {
                            self.presence.blink();
                        }
                    }
                    Performed::Denied(why) => self.presence.say(why),
                    Performed::Failed(err) => self.presence.say(format!("没成：{err}")),
                }
                return;
            }
        }
        if let Err(e) = self.think(t, agent, &me, rx).await {
            self.presence.say(format!("出了点问题：{e}"));
        }
    }

    /// 句子开头点了谁的名：“让旅行助手……”“叫旅行助手……”“旅行助手，……”。返回它和剩下的话。
    fn pick_agent<'a>(&'a self, t: &'a str) -> (Option<&'a crate::config::AgentCfg>, &'a str) {
        for a in &self.cfg.agents {
            for name in std::iter::once(&a.name).chain(a.aliases.iter()) {
                for prefix in ["让", "叫", "请", ""] {
                    let head = format!("{prefix}{name}");
                    if let Some(rest) = t.strip_prefix(head.as_str()) {
                        let rest = rest.trim_start_matches(['，', ',', '：', ':', ' ']).trim();
                        if !rest.is_empty() {
                            return (Some(a), rest);
                        }
                    }
                }
            }
        }
        (None, t)
    }

    /// 这个 agent 看得到的说明书：自带的全部，装的只有它那份。
    fn specs_for(&self, agent: Option<&crate::config::AgentCfg>) -> Vec<crate::types::ToolSpec> {
        let all = self.guard.specs();
        match agent {
            None => all,
            Some(a) => all
                .into_iter()
                .filter(|s| a.tools.iter().any(|t| *t == s.name))
                .collect(),
        }
    }

    /// 有人走近：隔了够久就打个招呼（07:00 那个场景）。不说第二遍，不烦人。
    fn greet(&self, last: &mut Option<std::time::Instant>) {
        if let Some(t) = last {
            if t.elapsed() < std::time::Duration::from_secs(2 * 3600) {
                return;
            }
        }
        *last = Some(std::time::Instant::now());
        let hour = chrono::Local::now()
            .format("%H")
            .to_string()
            .parse::<u32>()
            .unwrap_or(12);
        let word = match hour {
            5..=10 => "早上好",
            11..=13 => "中午好",
            14..=18 => "下午好",
            _ => "晚上好",
        };
        self.presence
            .say(format!("{word}，{}。", self.cfg.user.name));
    }

    /// “你刚才做了什么”：读账本，不问模型。
    fn recap(&self) {
        let entries = self.store.recent(5).unwrap_or_default();
        if entries.is_empty() {
            self.presence.say("还什么都没做。");
            return;
        }
        let lines: Vec<String> = entries
            .iter()
            .rev()
            .map(|e| {
                if e.confirmed_by.is_some() && e.undo_of.is_none() {
                    format!("{}（你按键确认的）", e.summary)
                } else {
                    e.summary.clone()
                }
            })
            .collect();
        self.presence.say(format!("刚才：{}。", lines.join("；")));
    }

    async fn think(
        &self,
        text: &str,
        agent: Option<&crate::config::AgentCfg>,
        me: &Principal,
        rx: &mut Receiver<Event>,
    ) -> Result<()> {
        let specs = self.specs_for(agent);
        let mut messages = vec![
            Message::System(self.system_prompt(agent)),
            Message::User(text.to_string()),
        ];
        let mut did_tools = false;
        let mut all_local = true;

        for _round in 0..4 {
            self.presence.ring(RingState::Thinking);
            let reply = self.model.get().complete(&messages, &specs).await?;

            if reply.tool_calls.is_empty() {
                if let Some(t) = reply.text {
                    // 只做了本地动作：灯已经闪过，不说话。
                    if !(did_tools && all_local) {
                        self.presence.say(t);
                    }
                }
                return Ok(());
            }

            messages.push(Message::Assistant {
                text: reply.text.clone(),
                tool_calls: reply.tool_calls.clone(),
            });

            for call in &reply.tool_calls {
                let risk = specs.iter().find(|s| s.name == call.name).map(|s| s.risk);
                if risk != Some(Risk::Local) {
                    all_local = false;
                }
                did_tools = true;

                match self.guard.perform(call, me, &self.user, rx).await {
                    Performed::Done {
                        summary,
                        result,
                        silent,
                        ..
                    } => {
                        if silent {
                            self.presence.blink();
                        }
                        messages.push(Message::Tool {
                            call_id: call.id.clone(),
                            content: json!({
                                "tool": call.name,
                                "args": call.args,
                                "result": result,
                                "summary": summary
                            })
                            .to_string(),
                        });
                    }
                    Performed::Denied(why) => {
                        self.presence.say(why);
                        return Ok(());
                    }
                    Performed::Failed(err) => {
                        self.presence.say(format!("没成：{err}"));
                        return Ok(());
                    }
                }
            }

            // 这一轮只做了本地动作：灯闪过就算说完了，不再问模型要话。
            if all_local {
                return Ok(());
            }
        }
        Ok(())
    }

    fn system_prompt(&self, agent: Option<&crate::config::AgentCfg>) -> String {
        let mut p = match agent {
            None => format!(
                "你是设备「{d}」上的 agent，名字也叫 {d}。使用者是 {u}。\n",
                d = self.cfg.device.name,
                u = self.cfg.user.name
            ),
            Some(a) => format!(
                "你是设备「{d}」上装的 agent「{n}」。使用者是 {u}。{p}\n你只能用给你的这几个工具，别的事说不归你管。\n",
                d = self.cfg.device.name,
                n = a.name,
                u = self.cfg.user.name,
                p = a.prompt.trim()
            ),
        };
        p.push_str(
            "规矩：\n\
             1. 回答一两句话，不念清单。\n\
             2. 要做事就调用工具，不要口头答应。本地动作（灯、计时）做完不用说话。\n\
             3. 不可逆的事（花钱、发出去、开锁）由系统向使用者要实体确认，你不要替他决定，也不要反复追问。\n\
             4. 不知道就说不知道。\n\
             5. 你的话是要念出来的：不用符号、不用缩写、不列清单，数字和时间用汉字说。\n",
        );
        if let Ok(facts) = self.store.facts() {
            if !facts.is_empty() {
                p.push_str("已知事实：\n");
                for (k, v) in facts {
                    p.push_str(&format!("- {k}：{v}\n"));
                }
            }
        }
        // 最近做过的事：“上次那家”“那个提醒”指的是什么，模型自己能对上。
        if let Ok(recent) = self.store.recent(5) {
            if !recent.is_empty() {
                p.push_str("最近做过（新的在前）：\n");
                for e in recent {
                    p.push_str(&format!("- {} {}：{}\n", e.ts, e.capability, e.summary));
                }
            }
        }
        p
    }
}

fn is_undo(t: &str) -> bool {
    ["撤销", "撤回", "撤掉", "undo"]
        .iter()
        .any(|w| t.starts_with(w) || t.eq_ignore_ascii_case(w))
}

fn is_recap(t: &str) -> bool {
    (t.contains("做了什么") || t.contains("干了什么") || t.contains("做过什么"))
        || t.eq_ignore_ascii_case("recap")
}
