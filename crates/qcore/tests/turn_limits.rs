//! 回合的兜底（ADR 0053）：回答被截断时里面的调用不做；规矩不许的交回模型，再拦就停。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Capability, Config, Effect, Event, Outcome, Registry, Risk, Runtime, ToolCall, ToolSpec};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 一个本地的能力，数自己被做了几次。
struct Move(Arc<AtomicUsize>);

#[async_trait]
impl Capability for Move {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("t.move", "动一下", json!({ "type": "object" })).risk(Risk::Local)
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Outcome::silent(json!({}), "动了", Effect::Reversible))
    }
}

/// 照剧本一个一个回答，记下每次看到的消息。剧本用完了就回一句话。
struct Script {
    replies: Mutex<Vec<ModelReply>>,
    seen: Arc<Mutex<Vec<Vec<Message>>>>,
}

#[async_trait]
impl Model for Script {
    fn name(&self) -> String {
        "script".into()
    }
    async fn complete(&self, messages: &[Message], _tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        self.seen.lock().unwrap().push(messages.to_vec());
        let mut r = self.replies.lock().unwrap();
        Ok(if r.is_empty() { ModelReply { text: Some("好了。".into()), ..Default::default() } } else { r.remove(0) })
    }
}

fn moves() -> Vec<ToolCall> {
    vec![ToolCall { id: "c1".into(), name: "t.move".into(), args: json!({}) }]
}

struct Rig {
    bus: Bus,
    done: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<Vec<Message>>>>,
    _rt: Runtime,
}

async fn rig(cfg: Config, replies: Vec<ModelReply>) -> Rig {
    let mut cfg = cfg;
    cfg.storage.path = ":memory:".into();
    let (done, seen) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(vec![])));
    let reg = Registry::new();
    reg.add(Move(done.clone()));
    let bus = Bus::new();
    let model = Script { replies: Mutex::new(replies), seen: seen.clone() };
    let mut rt = Runtime::new(cfg, Arc::new(model), reg, bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;
    Rig { bus, done, seen, _rt: rt }
}

/// 说一句，等这个回合走完，返回念出来的话。
async fn turn(bus: &Bus, text: &str) -> Vec<String> {
    let mut rx = bus.subscribe();
    bus.emit(Event::Request(text.into()));
    let mut said = vec![];
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match rx.recv().await {
                Ok(Event::Say(t)) => said.push(t),
                Ok(Event::Round(_)) => return,
                _ => {}
            }
        }
    })
    .await
    .expect("回合没走完");
    said
}

#[tokio::test]
async fn a_truncated_reply_does_not_run_its_calls() {
    let r = rig(Config::default(), vec![ModelReply { tool_calls: moves(), truncated: true, ..Default::default() }]).await;
    let said = turn(&r.bus, "动一下吧").await;
    assert_eq!(r.done.load(Ordering::SeqCst), 0, "截断的回答里的调用不做");
    let seen = r.seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "告诉模型以后再问一次");
    assert!(matches!(seen[1].last(), Some(Message::Context(t)) if t.contains("截断")), "模型看得到为什么");
    assert!(
        seen[1].iter().all(|m| !matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty())),
        "没做的调用不留在消息里：留了就缺结果"
    );
    assert_eq!(said, ["好了。"]);
    r.bus.emit(Event::Quit);
}

#[tokio::test]
async fn truncation_is_retried_twice_then_the_turn_ends() {
    let cut = || ModelReply { tool_calls: moves(), truncated: true, ..Default::default() };
    let r = rig(Config::default(), vec![cut(), cut(), cut()]).await;
    let said = turn(&r.bus, "动一下吧").await;
    assert_eq!(r.done.load(Ordering::SeqCst), 0);
    assert_eq!(r.seen.lock().unwrap().len(), 3, "第一次加重来两次");
    assert_eq!(said.len(), 1, "停下时告诉人：{said:?}");
    r.bus.emit(Event::Quit);
}

#[tokio::test]
async fn a_cut_off_answer_is_continued() {
    let r = rig(
        Config::default(),
        vec![
            ModelReply { text: Some("从前有座山。".into()), truncated: true, ..Default::default() },
            ModelReply { text: Some("山里有座庙。".into()), ..Default::default() },
        ],
    )
    .await;
    let said = turn(&r.bus, "讲个故事吧").await;
    assert_eq!(said, ["从前有座山。", "山里有座庙。"], "半截的先说，接着的后说");
    let seen = r.seen.lock().unwrap();
    assert!(matches!(seen[1].last(), Some(Message::Context(t)) if t.contains("接着")));
    r.bus.emit(Event::Quit);
}

fn with_butler() -> Config {
    let mut cfg = Config::default();
    cfg.agents.push(qcore::AgentCfg {
        name: "管家".into(),
        aliases: vec![],
        prompt: "你看家。".into(),
        tools: vec![],
        tokens_per_day: None,
        events: vec![],
    });
    cfg
}

#[tokio::test]
async fn a_barred_call_goes_back_to_the_model() {
    let r = rig(with_butler(), vec![ModelReply { tool_calls: moves(), ..Default::default() }]).await;
    let said = turn(&r.bus, "管家，帮我动一下吧").await;
    assert_eq!(r.done.load(Ordering::SeqCst), 0, "管家不能用这个能力");
    let seen = r.seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "被规矩拦下以后，模型再说一次");
    assert!(matches!(seen[1].last(), Some(Message::Tool { content, .. }) if content.contains("denied")));
    assert_eq!(said, ["好了。"], "话由模型说，系统不另说一句");
    r.bus.emit(Event::Quit);
}

#[tokio::test]
async fn barred_twice_ends_the_turn() {
    let again = || ModelReply { tool_calls: moves(), ..Default::default() };
    let r = rig(with_butler(), vec![again(), again(), again()]).await;
    let said = turn(&r.bus, "管家，帮我动一下吧").await;
    assert_eq!(r.done.load(Ordering::SeqCst), 0);
    assert_eq!(r.seen.lock().unwrap().len(), 2, "第二次被拦就停，不问第三次");
    assert!(said.iter().any(|s| s.contains("不能")), "告诉人为什么：{said:?}");
    r.bus.emit(Event::Quit);
}

/// 一个没有卡的系统能力（像跑命令）：做了事，结果只有模型看得到。
struct Work(Arc<AtomicUsize>);

#[async_trait]
impl Capability for Work {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("qing.work", "干一件活", json!({ "type": "object" })).risk(Risk::Local)
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Outcome::silent(json!({ "stdout": "1060" }), "干了", Effect::Reversible))
    }
}

/// app 的本地动作做完就收（灯亮了人看得见）。系统能力没有卡的不一样：它是一件事中间的一步，
/// 结果要交回模型，由模型接着做或者告诉人（2026-11-22 真模型：写了脚本、跑了，回合就结束）。
#[tokio::test]
async fn a_system_capability_without_a_card_goes_back_to_the_model() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let (done, seen) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(vec![])));
    let reg = Registry::new();
    reg.add(Work(done.clone()));
    reg.add(Move(Arc::new(AtomicUsize::new(0))));
    let bus = Bus::new();
    let call = |name: &str| ModelReply { tool_calls: vec![ToolCall { id: "c1".into(), name: name.into(), args: json!({}) }], ..Default::default() };
    let model = Script { replies: Mutex::new(vec![call("qing.work"), ModelReply { text: Some("是一千零六十。".into()), ..Default::default() }, call("t.move")]), seen: seen.clone() };
    let mut rt = Runtime::new(cfg, Arc::new(model), reg, bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(turn(&bus, "帮我算一下吧").await, ["是一千零六十。"], "结果交回模型，模型说给人听");
    assert_eq!((done.load(Ordering::SeqCst), seen.lock().unwrap().len()), (1, 2));
    assert!(turn(&bus, "动一下吧").await.is_empty(), "app 的本地动作照旧：做完不说话");
    assert_eq!(seen.lock().unwrap().len(), 3, "也不再问模型");
    bus.emit(Event::Quit);
}
