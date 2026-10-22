//! 系统 agent 的精简框架（docs/adr/0013）走一遍真的运行时：
//! 系统提示两个回合一样；带日期的记忆下一个回合在回合上下文里；全文记录和账本记下 agent 包和模型。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Config, Event, Registry, Runtime, ToolCall, ToolSpec};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 「这周出差」→ 记一条带日期的；别的话：记下看到的系统提示和回合上下文，回一句。
#[derive(Default)]
struct Scripted {
    systems: Mutex<Vec<String>>,
    contexts: Mutex<Vec<String>>,
}

#[async_trait]
impl Model for Scripted {
    fn name(&self) -> String {
        "scripted".into()
    }
    async fn complete(&self, messages: &[Message], _tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        if let Some(Message::Tool { .. }) = messages.last() {
            return Ok(ModelReply { text: Some("记下了。".into()), ..Default::default() });
        }
        if let Some(Message::System(s)) = messages.first() {
            self.systems.lock().unwrap().push(s.clone());
        }
        if let Some(Message::Context(c)) = messages.iter().rev().find(|m| matches!(m, Message::Context(_))) {
            self.contexts.lock().unwrap().push(c.clone());
        }
        let said = messages.iter().rev().find_map(|m| match m {
            Message::User(t) => Some(t.clone()),
            _ => None,
        });
        if said.as_deref() == Some("这周我去上海出差") {
            return Ok(ModelReply {
                tool_calls: vec![ToolCall {
                    id: "t1".into(),
                    name: "qing.remember".into(),
                    args: serde_json::json!({ "statement": "这周去上海出差", "until": "2999-01-01" }),
                }],
                ..Default::default()
            });
        }
        Ok(ModelReply { text: Some("好。".into()), ..Default::default() })
    }
}

/// 等这个回合走完（大脑发 `Round`）。只做了本地动作的回合不说话，所以不能等 `Say`。
async fn said(rx: &mut tokio::sync::broadcast::Receiver<Event>) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(Event::Round(_)) = rx.recv().await {
                return;
            }
        }
    })
    .await
    .expect("回合没走完");
}

#[tokio::test]
async fn memory_context_transcript_and_ledger_stamp() {
    let dir = std::env::temp_dir().join(format!("qing-frame-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("qing.db");
    let mut cfg = Config::default();
    cfg.storage.path = db.to_string_lossy().into();
    let bus = Bus::new();
    let model = Arc::new(Scripted::default());
    let mut rt = Runtime::new(cfg, model.clone(), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Heard("这周我去上海出差".into()));
    said(&mut rx).await;
    bus.emit(Event::Sleep);
    bus.emit(Event::Heard("我出差几号回来".into()));
    said(&mut rx).await;
    bus.emit(Event::Heard("开灯".into()));
    said(&mut rx).await;

    // 系统提示不变：时间、屏、最近做过的都在回合上下文里。带日期的记忆不常驻。
    let systems = model.systems.lock().unwrap().clone();
    assert_eq!(systems.len(), 3);
    assert!(systems.windows(2).all(|w| w[0] == w[1]), "系统提示变了");
    assert!(!systems[0].contains("现在是") && !systems[0].contains("上海出差"));
    let contexts = model.contexts.lock().unwrap().clone();
    assert!(contexts[0].contains("现在是"));
    assert!(contexts[1].contains("相关的事") && contexts[1].contains("- 这周去上海出差（到 2999-01-01"), "{}", contexts[1]);
    assert!(!contexts[2].contains("相关的事"), "对不上的不带：{}", contexts[2]);

    // 账本：这一行记着 agent 包和模型。
    let store = qcore::store::Store::open(db.to_str().unwrap()).unwrap();
    let e = store.recent(1).unwrap().remove(0);
    assert_eq!(e.capability, "qing.remember");
    assert!(e.agent.as_deref().is_some_and(|a| a.starts_with("qing@")), "{:?}", e.agent);
    assert!(e.model.as_deref().is_some_and(|m| m.starts_with("main:")), "{:?}", e.model);

    // 全文记录：每个回合一个文件，头里有格式版本和 agent 包，中间有输入、上下文、回答、结果。
    let tdir = dir.join("transcripts");
    let mut logs: Vec<_> = std::fs::read_dir(&tdir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
    logs.sort();
    assert_eq!(logs.len(), 3);
    let first: Vec<serde_json::Value> = std::fs::read_to_string(&logs[0]).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let kinds: Vec<&str> = first.iter().map(|l| l["type"].as_str().unwrap()).collect();
    // 记一下是本地动作：做完不再问模型要话，灯闪一下就算说完。
    assert_eq!(kinds, ["head", "input", "system", "context", "reply", "result", "end"], "{first:?}");
    let second = std::fs::read_to_string(&logs[1]).unwrap();
    assert!(second.contains("\"type\":\"said\"") && second.contains("这周去上海出差"));
    assert_eq!(first[0]["v"], qcore::transcript::FORMAT);
    assert!(first[0]["agent"].as_str().unwrap().starts_with("qing@"));
    assert_eq!(std::fs::read_dir(&tdir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("system-")).count(), 1);
    std::fs::remove_dir_all(&dir).ok();
}
