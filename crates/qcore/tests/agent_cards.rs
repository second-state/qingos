//! agent 发卡（ADR 0009 第 8 条）：模型调 qing.show，屏上多一张固定形状的卡，没有按钮，不进账本；放完还说一句。

use async_trait::async_trait;
use qcore::card::CardBody;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Config, Event, Registry, Runtime, ToolCall, ToolSpec};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 第一轮放一张卡，第二轮说一句；记下看到的工具和工具结果。
struct Shower {
    tools: Mutex<Vec<String>>,
    results: Mutex<Vec<String>>,
}

#[async_trait]
impl Model for Shower {
    fn name(&self) -> String {
        "shower".into()
    }
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        *self.tools.lock().unwrap() = tools.iter().map(|t| t.name.clone()).collect();
        if let Some(Message::Tool { content, .. }) = messages.last() {
            self.results.lock().unwrap().push(content.clone());
            return Ok(ModelReply { text: Some("放在屏上了。".into()), tool_calls: vec![], usage: Default::default() });
        }
        let args = json!({
            "kind": "list",
            "title": "明天",
            "items": [{ "text": "10:00 周例会", "note": "三楼" }, { "text": "" }, { "text": "18:00 接孩子" }],
            "actions": [{ "key": "pay", "label": "付款" }]
        });
        Ok(ModelReply {
            text: None,
            tool_calls: vec![ToolCall { id: "c1".into(), name: "qing.show".into(), args }],
            usage: Default::default(),
        })
    }
}

#[tokio::test]
async fn the_agent_puts_a_card_on_the_screen() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let bus = Bus::new();
    let model = Arc::new(Shower { tools: Mutex::new(vec![]), results: Mutex::new(vec![]) });
    let mut rt = Runtime::new(cfg, model.clone(), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    let store = rt.store.clone();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Heard("明天有什么安排".into()));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let (mut card, mut said) = (None, vec![]);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(Event::Card(c))) => card = Some(c),
            Ok(Ok(Event::Say(t))) => {
                said.push(t);
                break;
            }
            Ok(Ok(_)) => {}
            _ => break,
        }
    }
    let c = card.expect("屏上该多一张卡");
    assert_eq!(c.from, "qing");
    assert!(c.actions.is_empty(), "agent 的卡没有按钮");
    match &c.body {
        CardBody::List { title, items } => {
            assert_eq!(title.as_deref(), Some("明天"));
            assert_eq!(items.len(), 2, "空的条目丢掉");
        }
        b => panic!("该是清单卡：{b:?}"),
    }
    assert_eq!(said, vec!["放在屏上了。".to_string()], "放完还要说一句");
    assert!(model.tools.lock().unwrap().contains(&"qing.show".to_string()));
    assert!(model.results.lock().unwrap()[0].contains("放上屏了"));
    assert!(store.recent(10).unwrap().is_empty(), "放卡不是动作，不进账本");
}
