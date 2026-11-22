//! 回合不挡事件循环（ADR 0053）：「全部停下」能打断等模型的回合；回合里来的事件做完以后照样处理。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Button, Capability, Config, Effect, Event, Outcome, Registry, Risk, Runtime, ToolCall, ToolSpec};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// 想两秒才回答；人说「慢」就要调能力，别的回一句话。
struct Slow;

#[async_trait]
impl Model for Slow {
    fn name(&self) -> String {
        "slow".into()
    }
    async fn complete(&self, messages: &[Message], _tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        let said = messages.iter().rev().find_map(|m| match m {
            Message::User(t) => Some(t.clone()),
            _ => None,
        });
        if said.as_deref() != Some("慢慢想一想吧") {
            // 上一个回合被停下了，模型要看得到：不然它会接着答那一句。
            let halted = messages.iter().any(|m| matches!(m, Message::Context(t) if t.contains("全部停下")));
            return Ok(ModelReply { text: Some(if halted { "知道停了。" } else { "在。" }.into()), ..Default::default() });
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        Ok(ModelReply { tool_calls: vec![ToolCall { id: "c1".into(), name: "t.move".into(), args: json!({}) }], ..Default::default() })
    }
}

fn runtime() -> (Bus, qcore::KeyPad, Arc<AtomicUsize>, Runtime) {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let done = Arc::new(AtomicUsize::new(0));
    let reg = Registry::new();
    reg.add(Move(done.clone()));
    let bus = Bus::new();
    let keys = qcore::Keys::new(&bus);
    let rt = Runtime::new(cfg, Arc::new(Slow), reg, bus.clone(), &keys).unwrap();
    (bus, keys.physical(), done, rt)
}

/// 等到念出含 `what` 的一句话，返回等了多久。
async fn hear(rx: &mut tokio::sync::broadcast::Receiver<Event>, what: &str, within: Duration) -> Duration {
    let t0 = Instant::now();
    tokio::time::timeout(within, async {
        loop {
            if let Ok(Event::Say(t)) = rx.recv().await {
                if t.contains(what) {
                    return;
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("没等到「{what}」"));
    t0.elapsed()
}

#[tokio::test]
async fn halt_stops_a_turn_that_is_waiting_for_the_model() {
    let (bus, pad, done, mut rt) = runtime();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Request("慢慢想一想吧".into()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    bus.emit(Event::Halt);
    let took = hear(&mut rx, "都停了", Duration::from_secs(1)).await;
    assert!(took < Duration::from_millis(800), "不等模型想完两秒：{took:?}");

    // 模型那两秒过了：它要调的能力没有做。
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert_eq!(done.load(Ordering::SeqCst), 0, "停下以后不做模型要的事");

    // 按键继续，下一句照常。
    pad.press(Button::A);
    hear(&mut rx, "继续", Duration::from_secs(1)).await;
    bus.emit(Event::Request("在吗朋友".into()));
    hear(&mut rx, "知道停了", Duration::from_secs(1)).await;
    bus.emit(Event::Quit);
}

#[tokio::test]
async fn events_during_a_turn_are_handled_after_it() {
    let (bus, _pad, done, mut rt) = runtime();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Request("慢慢想一想吧".into()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    // 回合里来的两样：外设报的事、人的下一句。都不丢，回合做完以后按顺序处理。
    bus.emit(Event::Notice { source: "门铃".into(), text: "有人按门铃".into() });
    bus.emit(Event::Request("在吗朋友".into()));
    hear(&mut rx, "有人按门铃", Duration::from_secs(4)).await;
    hear(&mut rx, "在。", Duration::from_secs(2)).await;
    assert_eq!(done.load(Ordering::SeqCst), 1, "第一个回合照常做完");
    bus.emit(Event::Quit);
}
