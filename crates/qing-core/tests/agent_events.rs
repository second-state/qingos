//! 装的 agent 订阅事件：事件来了让它想一想，它说的话是一张推的卡，不直接念。

use async_trait::async_trait;
use qing_core::model::{Message, Model, ModelReply};
use qing_core::{Bus, Config, Event, Registry, Runtime, ToolSpec};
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
    cfg.agents.push(qing_core::AgentCfg {
        name: "管家".into(),
        aliases: vec![],
        prompt: "你看家。".into(),
        tools: vec![],
        tokens_per_day: None,
        events: vec!["near".into()],
    });
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Watchful), Registry::new(), bus.clone()).unwrap();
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
