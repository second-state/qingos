//! 最近的对话：接着说的话带上前几轮；Sleep 之后也带，两分钟没人说话才清。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Config, Event, Registry, Runtime, ToolSpec};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 记下每次看到的使用者消息，和前几轮的回答有几句。
struct Recorder(Arc<Mutex<Vec<Vec<String>>>>, Arc<Mutex<Vec<usize>>>);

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
        let answers = messages.iter().filter(|m| matches!(m, Message::Assistant { text: Some(_), .. })).count();
        self.1.lock().unwrap().push(answers);
        Ok(ModelReply {
            text: Some("嗯。".into()),
            tool_calls: vec![],
            usage: Default::default(),
        })
    }
}

#[tokio::test]
async fn follow_up_sees_earlier_turns_after_sleep() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let seen = Arc::new(Mutex::new(vec![]));
    let answers = Arc::new(Mutex::new(vec![]));
    let bus = Bus::new();
    let mut rt = Runtime::new(
        cfg,
        Arc::new(Recorder(seen.clone(), answers.clone())),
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
    assert_eq!(seen[2], vec!["明天去北京的航班", "第二班呢", "今天天气"], "Sleep 不清：人再按一下接着说");
    assert_eq!(*answers.lock().unwrap(), vec![0, 1, 2], "前几轮的回答也带上：模型看得到自己答过了");
    bus.emit(Event::Quit);
}

/// 本地意图做完也是一轮（发 Round，嘴那头念完就结束这次听）；长句不走本地意图，交给模型。
#[tokio::test]
async fn local_op_ends_a_round_and_long_text_goes_to_model() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    let seen = Arc::new(Mutex::new(vec![]));
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Recorder(seen.clone(), Arc::default())), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Heard("记住我家在杭州".into()));
    let round = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(Event::Round(r)) = rx.recv().await {
                return r;
            }
        }
    })
    .await
    .expect("本地做完也该有 Round");
    assert!(round.outcome.contains("本地"), "{round:?}");
    assert!(seen.lock().unwrap().is_empty(), "短句本地做，不问模型");

    let long = "记住我刚才跟他说的那个事情其实不是这样的你别当真我们下午再接着聊这个吧好不好";
    assert!(long.chars().count() > 30);
    bus.emit(Event::Heard(long.into()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(seen.lock().unwrap().iter().any(|u| u.iter().any(|t| t == long)), "长句交给模型");
}

/// `local_intents = false`：本地意图整个不走，说的、打的都交给模型。
#[tokio::test]
async fn no_local_intents_when_off() {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    cfg.mind.local_intents = false;
    let seen = Arc::new(Mutex::new(vec![]));
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Recorder(seen.clone(), Arc::default())), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    bus.emit(Event::Heard("记住我家在杭州".into()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(seen.lock().unwrap().iter().any(|u| u.iter().any(|t| t == "记住我家在杭州")), "短句也交给模型");
    bus.emit(Event::Quit);
}
