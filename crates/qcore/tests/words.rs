//! 命令词（ADR 0024）：本地认出来的词。词表是本地能力没有槽的句式加「全部停下」；
//! 一字不差的才做，不问模型；「全部停下」和实体键一样；停着时说了命令词就是继续。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Capability, Config, Effect, Event, Intent, Outcome, Registry, Risk, Runtime, ToolSpec};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 一个本地的能力：调了几次记下来。
struct Sit(Arc<AtomicUsize>);

#[async_trait]
impl Capability for Sit {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "t.sit".into(),
            description: "坐下".into(),
            parameters: json!({ "type": "object" }),
            risk: Risk::Local,
            preview: None,
            intents: vec![
                Intent { pattern: "坐下".into(), args: Value::Null },
                Intent { pattern: "坐 {secs:number} 秒".into(), args: Value::Null },
            ],
            settings: vec![],
            briefing: false,
            page: None,
        }
    }
    async fn check(&self, _args: &Value) -> anyhow::Result<()> {
        Ok(())
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(Outcome::silent(json!({}), "坐下", Effect::Reversible))
    }
}

/// 问了就记一次：命令词不该问模型。
struct Counting(Arc<AtomicUsize>);

#[async_trait]
impl Model for Counting {
    fn name(&self) -> String {
        "counting".into()
    }
    async fn complete(&self, _: &[Message], _: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(ModelReply { text: Some("嗯。".into()), ..Default::default() })
    }
}

async fn until(rx: &mut tokio::sync::broadcast::Receiver<Event>, f: impl Fn(&Event) -> bool) -> Event {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(e) = rx.recv().await {
                if f(&e) {
                    return e;
                }
            }
        }
    })
    .await
    .expect("没等到")
}

#[tokio::test]
async fn words_do_local_capabilities_without_the_model() {
    let (sat, asked) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    // 鸭子关了本地意图（「别往前走」会让它走）。命令词一字不差，照样做。
    cfg.mind.local_intents = false;
    let reg = Registry::new();
    reg.add(Sit(sat.clone()));
    let bus = Bus::new();
    let keys = qcore::Keys::new(&bus);
    let mut rt = Runtime::new(cfg, Arc::new(Counting(asked.clone())), reg, bus.clone(), &keys).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();

    match until(&mut rx, |e| matches!(e, Event::Words(_))).await {
        Event::Words(w) => assert_eq!(w, ["全部停下", "坐下"], "有槽的句式不是命令词"),
        _ => unreachable!(),
    }

    bus.emit(Event::Word("坐下".into()));
    until(&mut rx, |e| matches!(e, Event::Blink(_))).await;
    assert_eq!(sat.load(Ordering::Relaxed), 1);

    bus.emit(Event::Word("坐好".into()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sat.load(Ordering::Relaxed), 1, "对不上的不做");

    bus.emit(Event::Word("全部停下".into()));
    until(&mut rx, |e| matches!(e, Event::Halt)).await;
    bus.emit(Event::Word("坐下".into()));
    until(&mut rx, |e| matches!(e, Event::Resume)).await;
    until(&mut rx, |e| matches!(e, Event::Blink(_))).await;
    assert_eq!(sat.load(Ordering::Relaxed), 2, "停着时说命令词就是继续，接着做");
    assert_eq!(asked.load(Ordering::Relaxed), 0, "命令词不问模型");
}
