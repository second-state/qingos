//! 经历和整理（ADR 0075、0076）：经历进回合上下文；整理的回合只能动记忆，不放卡、不说话。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Capability, Config, Effect, Event, Outcome, Registry, Risk, Runtime, ToolCall, ToolSpec};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 一个本地的能力：整理的回合不该碰到它。
struct Lamp(Arc<AtomicUsize>);

#[async_trait]
impl Capability for Lamp {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("lamp.on", "开灯", json!({ "type": "object" })).risk(Risk::Local)
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Outcome::silent(json!({}), "开了", Effect::Reversible))
    }
}

type Seen = Arc<Mutex<Vec<(Vec<Message>, Vec<String>)>>>;

/// 整理时：第一步合并两条、顺手想开灯；第二步记一条规律；然后回一句话。别的回合只回「好」。
struct Tidier(Seen);

#[async_trait]
impl Model for Tidier {
    fn name(&self) -> String {
        "tidier".into()
    }
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        self.0.lock().unwrap().push((messages.to_vec(), tools.iter().map(|t| t.name.clone()).collect()));
        let tidying = messages.iter().any(|m| matches!(m, Message::User(t) if t.contains("整理记着的事")));
        if !tidying {
            return Ok(ModelReply { text: Some("好。".into()), ..Default::default() });
        }
        let call = |id: &str, name: &str, args: Value| ToolCall { id: id.into(), name: name.into(), args };
        let calls = match messages.iter().filter(|m| matches!(m, Message::Tool { .. })).count() {
            0 => vec![
                call("1", "qing.remember", json!({ "statement": "小明不吃辣，也不吃香菜", "replaces": "小明不吃" })),
                call("2", "lamp.on", json!({})),
            ],
            2 => vec![call("3", "qing.remember", json!({ "statement": "晚上七点左右有人回来" }))],
            _ => return Ok(ModelReply { text: Some("整理好了，合并了两条。".into()), ..Default::default() }),
        };
        Ok(ModelReply { tool_calls: calls, ..Default::default() })
    }
}

/// 照自带的包抄一份，`agent.toml` 后面接上 `extra`。
fn pack(tag: &str, extra: &str) -> std::path::PathBuf {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../agent");
    let dir = std::env::temp_dir().join(format!("qing-pack-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prompts")).unwrap();
    for e in std::fs::read_dir(src.join("prompts")).unwrap().flatten() {
        std::fs::copy(e.path(), dir.join("prompts").join(e.file_name())).unwrap();
    }
    std::fs::write(dir.join("agent.toml"), format!("name = \"t\"\nversion = \"1\"\nhost = \"2026-12-08\"\n{extra}")).unwrap();
    dir
}

fn start(pack: &std::path::Path, seen: &Seen, lamp: &Arc<AtomicUsize>) -> (Bus, Runtime) {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    cfg.mind.pack = pack.to_string_lossy().into_owned();
    let reg = Registry::new();
    reg.add(Lamp(lamp.clone()));
    let bus = Bus::new();
    let rt = Runtime::new(cfg, Arc::new(Tidier(seen.clone())), reg, bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    (bus, rt)
}

async fn round(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Event> {
    let mut got = vec![];
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match rx.recv().await {
                Ok(Event::Round(_)) => return,
                Ok(ev) => got.push(ev),
                Err(_) => {}
            }
        }
    })
    .await
    .expect("回合没走完");
    got
}

#[tokio::test]
async fn tidy_round_only_touches_memory_and_stays_silent() {
    let dir = pack("tidy", "[memory]\nexperience = true\ntidy = true\n");
    let (seen, lamp): (Seen, _) = (Default::default(), Arc::new(AtomicUsize::new(0)));
    let (bus, mut rt) = start(&dir, &seen, &lamp);
    let store = rt.store.clone();
    store.remember("小明不吃辣", "user:dragon", "shared", None, "person").unwrap();
    store.remember("小明不吃香菜", "user:dragon", "shared", None, "person").unwrap();
    store.experienced_at(&chrono::Local::now().format("%Y-%m-%d 19:02:00").to_string(), qcore::experience::NEAR).unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut rx = bus.subscribe();
    bus.emit(Event::Tidy);
    let events = round(&mut rx).await;
    bus.emit(Event::Quit);
    std::fs::remove_dir_all(&dir).ok();

    let facts: Vec<String> = store.facts_for("agent:qing").unwrap().into_iter().map(|f| f.statement).collect();
    assert_eq!(facts, ["小明不吃辣，也不吃香菜", "晚上七点左右有人回来"], "合并了两条，记了一条规律");
    assert_eq!(lamp.load(Ordering::SeqCst), 0, "整理的回合开不了灯");
    let (first, tools) = seen.lock().unwrap().first().cloned().unwrap();
    assert_eq!(tools, ["qing.forget", "qing.recall", "qing.remember"].map(String::from).to_vec(), "只给记忆的三个能力");
    assert!(first.iter().any(|m| matches!(m, Message::User(t) if t.contains("19:02 有人走近了"))), "经历进了整理的提示");
    for ev in &events {
        assert!(!matches!(ev, Event::Card(_) | Event::Pushed(_) | Event::Say(_) | Event::Blink(_)), "整理时不放卡、不说话、灯不闪：{ev:?}");
    }
}

#[tokio::test]
async fn experiences_reach_the_turn_context_only_when_the_pack_says_so() {
    for (tag, extra, want) in [("seen-on", "[memory]\nexperience = true\n", true), ("seen-off", "", false)] {
        let dir = pack(tag, extra);
        let (seen, lamp): (Seen, _) = (Default::default(), Arc::new(AtomicUsize::new(0)));
        let (bus, mut rt) = start(&dir, &seen, &lamp);
        rt.spawn();
        tokio::time::sleep(Duration::from_millis(100)).await;

        let mut rx = bus.subscribe();
        bus.emit(Event::Near(true));
        tokio::time::sleep(Duration::from_millis(100)).await;
        bus.emit(Event::Request("今天怎么样".into()));
        round(&mut rx).await;
        bus.emit(Event::Quit);
        std::fs::remove_dir_all(&dir).ok();

        let (messages, _) = seen.lock().unwrap().last().cloned().unwrap();
        let has = messages.iter().any(|m| matches!(m, Message::Context(t) if t.contains("最近一天的经历") && t.contains("有人走近了")));
        assert_eq!(has, want, "{tag}");
    }
}
