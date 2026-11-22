//! 会话（ADR 0053）：重启以后接着说；回合预算用完时模型收尾；会话太长就压缩。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply, Usage};
use qcore::{Bus, Capability, Config, Effect, Event, Outcome, Registry, Risk, Runtime, ToolCall, ToolSpec};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 只查不改的本地能力：查完模型还要说话，所以回合会接着走。
struct Look(Arc<AtomicUsize>);

#[async_trait]
impl Capability for Look {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("t.look", "看一眼", json!({ "type": "object" })).risk(Risk::Local)
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Outcome::silent(json!({ "seen": "没什么" }), "看了", Effect::None))
    }
}

type Seen = Arc<Mutex<Vec<(Vec<Message>, usize)>>>;

type Reply = Box<dyn Fn(&[Message], usize) -> ModelReply + Send + Sync>;

/// 记下每次看到的消息和给了几个能力。`reply` 决定怎么答。
struct Probe {
    seen: Seen,
    reply: Reply,
}

#[async_trait]
impl Model for Probe {
    fn name(&self) -> String {
        "probe".into()
    }
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        self.seen.lock().unwrap().push((messages.to_vec(), tools.len()));
        Ok((self.reply)(messages, tools.len()))
    }
}

fn runtime(db: &str, reply: impl Fn(&[Message], usize) -> ModelReply + Send + Sync + 'static) -> (Bus, Seen, Arc<AtomicUsize>, Runtime) {
    let mut cfg = Config::default();
    cfg.storage.path = db.into();
    let (seen, done): (Seen, _) = (Default::default(), Arc::new(AtomicUsize::new(0)));
    let reg = Registry::new();
    reg.add(Look(done.clone()));
    let bus = Bus::new();
    let model = Probe { seen: seen.clone(), reply: Box::new(reply) };
    let mut rt = Runtime::new(cfg, Arc::new(model), reg, bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    rt.spawn();
    (bus, seen, done, rt)
}

async fn turn(bus: &Bus, text: &str) -> Vec<String> {
    let mut rx = bus.subscribe();
    bus.emit(Event::Request(text.into()));
    let mut said = vec![];
    tokio::time::timeout(Duration::from_secs(5), async {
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

fn users(messages: &[Message]) -> Vec<String> {
    messages.iter().filter_map(|m| if let Message::User(t) = m { Some(t.clone()) } else { None }).collect()
}

fn say(text: &str) -> ModelReply {
    ModelReply { text: Some(text.into()), ..Default::default() }
}

#[tokio::test]
async fn the_session_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("qing-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("q.db").to_string_lossy().into_owned();
    {
        let (bus, _seen, _done, _rt) = runtime(&db, |_, _| say("记下了，是小白。"));
        tokio::time::sleep(Duration::from_millis(100)).await;
        turn(&bus, "我家的猫叫小白呀").await;
        bus.emit(Event::Quit);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // 重启：内存里什么都没有，前文从盘上的会话记录读。
    let (bus, seen, _done, _rt) = runtime(&db, |_, _| say("叫小白。"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    turn(&bus, "它叫什么来着呀").await;
    let (messages, _) = seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(users(&messages), ["我家的猫叫小白呀", "它叫什么来着呀"], "带上了重启以前的那一句");
    assert!(messages.iter().any(|m| matches!(m, Message::Assistant { text: Some(t), .. } if t.contains("记下了"))), "和那一句的回答");
    bus.emit(Event::Quit);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn when_the_budget_runs_out_the_model_wraps_up() {
    // 给了能力就一直看；不给了才说话。
    let (bus, seen, done, _rt) = runtime(":memory:", |_, tools| {
        if tools == 0 {
            return say("看了好几遍，没看出什么。");
        }
        ModelReply { tool_calls: vec![ToolCall { id: "c".into(), name: "t.look".into(), args: json!({}) }], ..Default::default() }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let said = turn(&bus, "帮我一直看着外面").await;
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 12, "自带的包一个回合最多问十二次");
    assert_eq!(done.load(Ordering::SeqCst), 11, "最后一次不给能力");
    assert_eq!(seen.last().unwrap().1, 0);
    let last = &seen.last().unwrap().0;
    assert!(matches!(last.last(), Some(Message::Context(t)) if t.contains("步数用完了")), "告诉模型为什么没有能力了");
    assert!(seen.iter().any(|(m, _)| m.iter().any(|m| matches!(m, Message::Context(t) if t.contains("还能再做")))), "快用完时提醒过");
    assert_eq!(said, ["看了好几遍，没看出什么。"], "走满了由模型说做到哪了，不是悄悄停下");
    bus.emit(Event::Quit);
}

#[tokio::test]
async fn a_long_session_is_compacted() {
    // 每次都说提示有四万 token：超过自带的包定的三万。写摘要的那次没有回合上下文，认得出来。
    let (bus, seen, _done, _rt) = runtime(":memory:", |messages, _| {
        let summarizing = matches!(messages.first(), Some(Message::System(s)) if s.contains("摘要"));
        let text = if summarizing { "摘要：聊了一二三。" } else { "好。" };
        ModelReply { text: Some(text.into()), usage: Usage { input: 40_000, output: 5, cached: 0 }, ..Default::default() }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    for t in ["第一件事情呀", "第二件事情呀", "第三件事情呀", "第四件事情呀"] {
        turn(&bus, t).await;
    }
    let seen = seen.lock().unwrap();
    // 第四句之前压缩了一次：前三个回合里最早的一个换成摘要，留最近两个。
    let (last, _) = seen.last().unwrap();
    assert_eq!(users(last), ["第二件事情呀", "第三件事情呀", "第四件事情呀"], "摘要前面只留最近两个回合");
    assert!(last.iter().any(|m| matches!(m, Message::Context(t) if t.contains("摘要：聊了一二三"))), "更早的由摘要代替");
    let summaries = seen.iter().filter(|(m, _)| matches!(m.first(), Some(Message::System(s)) if s.contains("摘要"))).count();
    assert_eq!(summaries, 1, "只在第四句之前压缩一次：前面的回合不够多");
    bus.emit(Event::Quit);
}
