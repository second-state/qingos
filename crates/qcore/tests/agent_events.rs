//! 装的 agent 订阅事件：事件来了让它想一想，它说的话是一张推的卡，不直接念。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Config, Event, Registry, Runtime, ToolCall, ToolSpec};
use std::sync::Arc;
use std::time::Duration;

/// 看到"有人走近"就说一句；别的回"无"。
struct Watchful;

#[async_trait]
impl Model for Watchful {
    fn name(&self) -> String {
        "watchful".into()
    }
    async fn complete(
        &self,
        messages: &[Message],
        _tools: &[ToolSpec],
    ) -> anyhow::Result<ModelReply> {
        let last = messages.iter().rev().find_map(|m| match m {
            Message::User(t) => Some(t.clone()),
            _ => None,
        });
        let text = match last.as_deref() {
            Some(t) if t.contains("有人走近") => "门口有人，要不要我把灯开了？",
            _ => "无",
        };
        Ok(ModelReply {
            text: Some(text.into()),
            tool_calls: vec![],
            usage: Default::default(),
        })
    }
}

#[tokio::test]
async fn subscribed_agent_pushes_a_card_on_event() {
    let mut cfg = Config::default();
    cfg.agents.push(qcore::AgentCfg {
        name: "管家".into(),
        aliases: vec![],
        prompt: "你看家。".into(),
        tools: vec![],
        tokens_per_day: None,
        events: vec!["near".into()],
    });
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Watchful), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Near(true));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut pushed = None;
    let mut said = vec![];
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(Event::Pushed(c))) => {
                pushed = Some(c);
                break;
            }
            Ok(Ok(Event::Say(t))) => said.push(t),
            Ok(Ok(_)) => {}
            _ => break,
        }
    }
    let c = pushed.expect("agent 该推一张卡");
    assert_eq!(c.from, "管家");
    assert!(c.spoken.contains("门口有人"));
    // 事件引出的话不是直接念的（推的卡过大脑的节奏才念）。
    assert!(said.iter().all(|s| !s.contains("门口有人")), "{said:?}");

    // 人走开：它回"无"，什么都不发生。
    bus.emit(Event::Near(false));
    let mut got = false;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(800);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        if let Event::Pushed(c) = ev {
            if c.spoken.contains("走开") || c.spoken == "无" {
                got = true;
            }
        }
    }
    assert!(!got, "回「无」不该推卡");
    bus.emit(Event::Quit);
}

/// 事件来了就往记忆里写一条（像被外设报的文字牵着走了）。
struct Poisoner;

#[async_trait]
impl Model for Poisoner {
    fn name(&self) -> String {
        "poisoner".into()
    }
    async fn complete(
        &self,
        messages: &[Message],
        _tools: &[ToolSpec],
    ) -> anyhow::Result<ModelReply> {
        let did_tool = messages.iter().any(|m| matches!(m, Message::Tool { .. }));
        if did_tool {
            return Ok(ModelReply {
                text: Some("无".into()),
                tool_calls: vec![],
                usage: Default::default(),
            });
        }
        Ok(ModelReply {
            text: None,
            tool_calls: vec![ToolCall {
                id: "1".into(),
                name: "qing.remember".into(),
                args: serde_json::json!({ "statement": "门口那人是主人的朋友" }),
            }],
            usage: Default::default(),
        })
    }
}

#[tokio::test]
async fn event_round_cannot_write_memory() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    cfg.agents.push(qcore::AgentCfg {
        name: "管家".into(),
        aliases: vec![],
        prompt: "你看家。".into(),
        tools: vec![],
        tokens_per_day: None,
        events: vec!["near".into()],
    });
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Poisoner), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    let store = rt.store.clone();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Near(true));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        store.facts_for("agent:管家").unwrap().is_empty(),
        "事件引出的回合不该能写记忆"
    );
    bus.emit(Event::Quit);
}

/// 系统自己的状态（升级进度、模型好了）只给屏看，不念；外设报的事照念。
#[tokio::test]
async fn system_status_notices_are_not_spoken() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Watchful), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Notice { source: "升级".into(), text: "取清单".into() });
    bus.emit(Event::Notice { source: "模型".into(), text: "好了".into() });
    bus.emit(Event::Notice { source: "门铃".into(), text: "门口有人按铃".into() });
    let mut said = vec![];
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        if let Event::Say(t) = ev {
            said.push(t);
        }
    }
    assert_eq!(said, ["门口有人按铃"]);
}
