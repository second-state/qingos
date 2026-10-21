//! 追问窗口：接着说的话带上前几轮；耳朵 Sleep 之后是新话题。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Config, Event, Registry, Runtime, ToolSpec};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 记下每次看到的使用者消息。
struct Recorder(Arc<Mutex<Vec<Vec<String>>>>);

#[async_trait]
impl Model for Recorder {
    fn name(&self) -> String {
        "recorder".into()
    }
    async fn complete(
        &self,
        messages: &[Message],
        _tools: &[ToolSpec],
    ) -> anyhow::Result<ModelReply> {
        let users: Vec<String> = messages
            .iter()
            .filter_map(|m| match m {
                Message::User(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        self.0.lock().unwrap().push(users);
        Ok(ModelReply {
            text: Some("嗯。".into()),
            tool_calls: vec![],
            usage: Default::default(),
        })
    }
}

#[tokio::test]
async fn follow_up_sees_earlier_turns_until_sleep() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let seen = Arc::new(Mutex::new(vec![]));
    let bus = Bus::new();
    let mut rt = Runtime::new(
        cfg,
        Arc::new(Recorder(seen.clone())),
        Registry::new(),
        bus.clone(),
        &qcore::Keys::new(&bus),
    )
    .unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Heard("明天去北京的航班".into()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    bus.emit(Event::Heard("第二班呢".into()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    bus.emit(Event::Sleep);
    tokio::time::sleep(Duration::from_millis(100)).await;
    bus.emit(Event::Heard("今天天气".into()));
    tokio::time::sleep(Duration::from_millis(300)).await;

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(seen[1], vec!["明天去北京的航班", "第二班呢"]);
    assert_eq!(seen[2], vec!["今天天气"]);
    bus.emit(Event::Quit);
}
