//! 流式回答（ADR 0024）：模型边出字，大脑边切句。前面的句子先说（`SayPart`），最新的一句压着，最后一段走 `Say`。
//! 模型调能力前说的「好的」不念；一次就给全的后端不分着说。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Capability, Config, Effect, Event, Outcome, Registry, Risk, Runtime, ToolCall, ToolSpec};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

struct Sit;

#[async_trait]
impl Capability for Sit {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "t.sit".into(),
            description: "坐下".into(),
            parameters: json!({ "type": "object" }),
            risk: Risk::Local,
            preview: None,
            intents: vec![],
            settings: vec![],
            briefing: false,
            page: None,
        }
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        Ok(Outcome::silent(json!({}), "坐下了", Effect::Reversible))
    }
}

/// 人说「长」：分四段出四句话。说「坐」：先出「好的，马上。」再调能力。
/// `streams` 为假时不覆盖流式那个方法，走默认的：整段一次给。
struct Talker {
    streams: bool,
}

const LONG: [&str; 4] = ["明天北京晴，最高二十度。", "下午可能有一阵雨。", "出门记得带上伞。", "晚上会降温，多穿点。"];

fn reply_to(messages: &[Message]) -> (Vec<&'static str>, Vec<ToolCall>) {
    if let Some(Message::Tool { .. }) = messages.last() {
        return (vec![], vec![]);
    }
    match messages.last() {
        Some(Message::User(t)) if t == "坐" => (vec!["好的，", "马上。"], vec![ToolCall { id: "c1".into(), name: "t.sit".into(), args: json!({}) }]),
        _ => (LONG.to_vec(), vec![]),
    }
}

#[async_trait]
impl Model for Talker {
    fn name(&self) -> String {
        "talker".into()
    }
    async fn complete(&self, messages: &[Message], _tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        let (text, tool_calls) = reply_to(messages);
        Ok(ModelReply { text: (!text.is_empty()).then(|| text.concat()), tool_calls, ..Default::default() })
    }
    async fn complete_stream(&self, messages: &[Message], tools: &[ToolSpec], on_text: &mut (dyn for<'b> FnMut(&'b str) + Send)) -> anyhow::Result<ModelReply> {
        if !self.streams {
            let r = self.complete(messages, tools).await?;
            if let Some(t) = &r.text {
                on_text(t);
            }
            return Ok(r);
        }
        let (text, tool_calls) = reply_to(messages);
        for t in &text {
            on_text(t);
        }
        Ok(ModelReply { text: (!text.is_empty()).then(|| text.concat()), tool_calls, ..Default::default() })
    }
}

/// 说一句，收这一轮总线上说的话：(先说的, 最后说的)。
async fn said(streams: bool, text: &str) -> (Vec<String>, Vec<String>) {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let reg = Registry::new();
    reg.add(Sit);
    let bus = Bus::new();
    let keys = qcore::Keys::new(&bus);
    let mut rt = Runtime::new(cfg, Arc::new(Talker { streams }), reg, bus.clone(), &keys).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;
    bus.emit(Event::Request(text.into()));
    let (mut parts, mut says) = (vec![], vec![]);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match rx.recv().await {
                Ok(Event::SayPart(t)) => parts.push(t),
                Ok(Event::Say(t)) => says.push(t),
                Ok(Event::Round(_)) => return,
                _ => {}
            }
        }
    })
    .await
    .expect("回合没走完");
    (parts, says)
}

#[tokio::test]
async fn early_sentences_are_said_first_and_the_rest_at_the_end() {
    let (parts, says) = said(true, "长").await;
    // 第四段来时，前三句都完整了：最新的（第三句）压着，第二句也留着防后面并句，先说第一句。
    // 真的流一段只有几个字，这样压着只晚一两个字。
    assert_eq!(parts, [LONG[0]]);
    assert_eq!(says, [LONG[1..].concat()]);
}

#[tokio::test]
async fn words_before_a_local_action_are_not_said() {
    let (parts, says) = said(true, "坐").await;
    assert!(parts.is_empty() && says.is_empty(), "先说了：{parts:?} {says:?}");
}

#[tokio::test]
async fn a_whole_answer_at_once_is_said_in_one_piece() {
    let (parts, says) = said(false, "长").await;
    assert!(parts.is_empty());
    assert_eq!(says, [LONG.concat()]);
}
