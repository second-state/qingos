//! 回合怎么收尾：取消确认之后的追问照样能问模型；本地查询和本地没成要模型说一句；
//! 现在做不了的不可逆能力不问人。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Button, Capability, Config, Effect, Event, Outcome, Registry, Risk, Runtime, ToolCall, ToolSpec};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 一个本地的能力：`what` 决定它是改了东西、只是查、还是没成。
struct Act(&'static str, Risk);

#[async_trait]
impl Capability for Act {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: format!("t.{}", self.0),
            description: self.0.into(),
            parameters: json!({ "type": "object" }),
            risk: self.1,
            preview: None,
            intents: vec![],
            settings: vec![],
            briefing: false,
            page: None,
        }
    }
    async fn check(&self, _args: &Value) -> anyhow::Result<()> {
        if self.0 == "busy" {
            anyhow::bail!("舵机在用力");
        }
        Ok(())
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        match self.0 {
            "move" | "send" => Ok(Outcome::silent(json!({}), "动了", Effect::Reversible)),
            "status" => Ok(Outcome::silent(json!({ "battery": 7.4 }), "查了", Effect::None)),
            _ => anyhow::bail!("坐着呢"),
        }
    }
}

/// 人说什么就调同名的能力（`send` 一次调两个）；看到结果就回一句。记下每次看到的消息。
struct Caller(Arc<Mutex<Vec<Vec<Message>>>>);

#[async_trait]
impl Model for Caller {
    fn name(&self) -> String {
        "caller".into()
    }
    async fn complete(&self, messages: &[Message], _tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        self.0.lock().unwrap().push(messages.to_vec());
        if let Some(Message::Tool { .. }) = messages.last() {
            return Ok(ModelReply { text: Some("好了。".into()), ..Default::default() });
        }
        let said = messages.iter().rev().find_map(|m| match m {
            Message::User(t) => Some(t.clone()),
            _ => None,
        });
        if said.as_deref() == Some("断网") {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "读不完").into());
        }
        let call = |id: &str, name: &str| ToolCall { id: id.into(), name: format!("t.{name}"), args: json!({}) };
        let tool_calls = match said.as_deref() {
            Some("move然后move") => vec![call("c1", "move")],
            Some("send") => vec![call("c1", "send"), call("c2", "move")],
            Some(name) => vec![call("c1", name)],
            None => vec![],
        };
        Ok(ModelReply { tool_calls, ..Default::default() })
    }
}

fn runtime(seen: Arc<Mutex<Vec<Vec<Message>>>>) -> (Bus, qcore::KeyPad, Runtime) {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let reg = Registry::new();
    reg.add(Act("move", Risk::Local));
    reg.add(Act("status", Risk::Local));
    reg.add(Act("fail", Risk::Local));
    reg.add(Act("send", Risk::Irreversible));
    reg.add(Act("busy", Risk::Irreversible));
    let bus = Bus::new();
    let keys = qcore::Keys::new(&bus);
    let rt = Runtime::new(cfg, Arc::new(Caller(seen)), reg, bus.clone(), &keys).unwrap();
    (bus, keys.physical(), rt)
}

/// 说一句，等这个回合走完，返回这个回合问了模型几次。
async fn turn(bus: &Bus, seen: &Arc<Mutex<Vec<Vec<Message>>>>, text: &str) -> usize {
    let mut rx = bus.subscribe();
    let before = seen.lock().unwrap().len();
    bus.emit(Event::Request(text.into()));
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(Event::Round(_)) = rx.recv().await {
                return;
            }
        }
    })
    .await
    .expect("回合没走完");
    seen.lock().unwrap().len() - before
}

#[tokio::test]
async fn cancelled_confirm_leaves_every_call_answered() {
    let seen = Arc::new(Mutex::new(vec![]));
    let (bus, pad, mut rt) = runtime(seen.clone());
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Request("send".into()));
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(Event::Ask(_)) = rx.recv().await {
                return;
            }
        }
    })
    .await
    .expect("不可逆的要问");
    pad.press(Button::C);
    tokio::time::sleep(Duration::from_millis(300)).await;

    turn(&bus, &seen, "move").await;
    let last = seen.lock().unwrap().last().cloned().unwrap();
    let asked: Vec<String> = last
        .iter()
        .flat_map(|m| match m {
            Message::Assistant { tool_calls, .. } => tool_calls.iter().map(|c| c.id.clone()).collect(),
            _ => vec![],
        })
        .collect();
    let answered: Vec<String> = last
        .iter()
        .filter_map(|m| match m {
            Message::Tool { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(asked, ["c1", "c2"], "带上了上一轮被取消的两个调用");
    assert_eq!(asked, answered, "每个调用都有结果");
    bus.emit(Event::Quit);
}

#[tokio::test]
async fn local_query_and_local_failure_get_a_reply() {
    let seen = Arc::new(Mutex::new(vec![]));
    let (bus, _pad, mut rt) = runtime(seen.clone());
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(turn(&bus, &seen, "move").await, 1, "本地动作做完就收，不再问模型");
    assert_eq!(turn(&bus, &seen, "status").await, 2, "本地查询要模型把结果说出来");
    assert_eq!(turn(&bus, &seen, "fail").await, 2, "本地没成要模型说一句或者换个做法");
    assert_eq!(turn(&bus, &seen, "move然后move").await, 2, "话里有几步：本地动作做完接着问模型");
    bus.emit(Event::Quit);
}

#[tokio::test]
async fn failed_check_skips_the_confirm() {
    let seen = Arc::new(Mutex::new(vec![]));
    let (bus, _pad, mut rt) = runtime(seen.clone());
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(turn(&bus, &seen, "busy").await, 2, "做不了：模型拿到为什么，说一句");
    while let Ok(e) = rx.try_recv() {
        assert!(!matches!(e, Event::Ask(_)), "做不了的不问人");
    }
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert!(matches!(last.last(), Some(Message::Tool { content, .. }) if content.contains("舵机在用力")));
    bus.emit(Event::Quit);
}

/// 模型调不通：原因在这一轮里念，再发 Round（不然嘴那头当成下一句，还开追问窗口）；Round 带上原因，屏上的项目页照它写。
#[tokio::test]
async fn failed_turn_says_why_before_the_round_ends() {
    let seen = Arc::new(Mutex::new(vec![]));
    let (bus, _pad, mut rt) = runtime(seen.clone());
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Request("断网".into()));
    let (said, failed) = tokio::time::timeout(Duration::from_secs(10), async {
        let mut said = None;
        loop {
            match rx.recv().await {
                Ok(Event::Say(t)) => said = Some(t),
                Ok(Event::Round(r)) => return (said, r.failed),
                _ => {}
            }
        }
    })
    .await
    .expect("回合没走完");
    assert_eq!(said.as_deref(), Some("连不上模型，可能是网断了。"), "原因在 Round 前面念");
    assert_eq!(failed.as_deref(), Some("连不上模型"));
    bus.emit(Event::Quit);
}
