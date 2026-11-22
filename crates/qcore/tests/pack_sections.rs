//! 产品的差别写在 agent 包里（ADR 0053）：每个回合多带一个能力的结果；系统能力开哪几个。

use async_trait::async_trait;
use qcore::model::{Message, Model, ModelReply};
use qcore::{Bus, Capability, Config, Effect, Event, Outcome, Registry, Risk, Runtime, ToolSpec};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 一个本地的能力：`status` 只读，`bump` 改东西。
struct Cap(&'static str);

#[async_trait]
impl Capability for Cap {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(&format!("work.{}", self.0), "这份作业做到哪了", json!({ "type": "object" })).risk(Risk::Local)
    }
    async fn call(&self, _args: Value) -> anyhow::Result<Outcome> {
        let effect = if self.0 == "status" { Effect::None } else { Effect::Reversible };
        Ok(Outcome::silent(json!({ "page": 3, "of": 5 }), "查了", effect))
    }
}

type Seen = Arc<Mutex<Vec<(Vec<Message>, Vec<String>)>>>;

struct Probe(Seen);

#[async_trait]
impl Model for Probe {
    fn name(&self) -> String {
        "probe".into()
    }
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        self.0.lock().unwrap().push((messages.to_vec(), tools.iter().map(|t| t.name.clone()).collect()));
        Ok(ModelReply { text: Some("好。".into()), ..Default::default() })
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
    std::fs::write(dir.join("agent.toml"), format!("name = \"t\"\nversion = \"1\"\nhost = \"2026-11-22\"\n{extra}")).unwrap();
    dir
}

async fn one_turn(pack: &std::path::Path) -> (Vec<Message>, Vec<String>) {
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    cfg.mind.pack = pack.to_string_lossy().into_owned();
    let seen: Seen = Default::default();
    let reg = Registry::new();
    reg.add(Cap("status"));
    reg.add(Cap("bump"));
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Probe(seen.clone())), reg, bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut rx = bus.subscribe();
    bus.emit(Event::Request("接着做作业吧".into()));
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(Event::Round(_)) = rx.recv().await {
                return;
            }
        }
    })
    .await
    .expect("回合没走完");
    bus.emit(Event::Quit);
    std::fs::remove_dir_all(pack).ok();
    let got = seen.lock().unwrap().last().cloned().unwrap();
    got
}

fn context(messages: &[Message]) -> String {
    messages.iter().filter_map(|m| if let Message::Context(t) = m { Some(t.clone()) } else { None }).collect()
}

#[tokio::test]
async fn the_pack_adds_a_capability_result_to_every_turn() {
    let (messages, _) = one_turn(&pack("from", "[context]\nfrom = [\"work.status\", \"work.bump\", \"work.nothing\"]\n")).await;
    let c = context(&messages);
    assert!(c.contains("这份作业做到哪了（work.status）") && c.contains("\"page\":3"), "只读的本地能力的结果在回合上下文里：{c}");
    assert!(!c.contains("work.bump"), "会改东西的不带：{c}");
    assert!(c.contains("现在是"), "原来的段照旧");
}

#[tokio::test]
async fn the_pack_picks_which_system_capabilities_the_model_sees() {
    let (_, all) = one_turn(&pack("all", "")).await;
    assert!(all.iter().any(|t| t == "qing.remember") && all.iter().any(|t| t == "qing.show"), "没写就全给：{all:?}");
    let (_, some) = one_turn(&pack("some", "[capabilities]\nsystem = [\"show\"]\n")).await;
    assert!(some.iter().any(|t| t == "qing.show"));
    assert!(!some.iter().any(|t| t == "qing.remember" || t == "qing.forget"), "没开的不给模型看：{some:?}");
    assert!(some.iter().any(|t| t == "work.status"), "app 的能力不受影响");
}

/// 先取一篇 Skill，再记一件事进类别，看到两个结果以后说一句。记下每次看到的。
struct Learner(Seen);

#[async_trait]
impl Model for Learner {
    fn name(&self) -> String {
        "learner".into()
    }
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        self.0.lock().unwrap().push((messages.to_vec(), tools.iter().map(|t| t.name.clone()).collect()));
        if matches!(messages.last(), Some(Message::Tool { .. })) {
            return Ok(ModelReply { text: Some("好。".into()), ..Default::default() });
        }
        let call = |id: &str, name: &str, args: Value| qcore::ToolCall { id: id.into(), name: name.into(), args };
        Ok(ModelReply {
            tool_calls: vec![
                call("c1", "qing.skill", json!({ "name": "问清需求" })),
                call("c2", "qing.remember", json!({ "statement": "小明在做火山的小报", "topic": "作业" })),
            ],
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn topics_and_skills_come_from_the_pack() {
    let dir = pack(
        "skills",
        "[[topic]]\nname = \"作业\"\nabout = \"孩子在做的作业\"\n[[topic]]\nname = \"孩子\"\nabout = \"孩子的情况\"\nresident = true\n",
    );
    std::fs::create_dir_all(dir.join("skills/ask")).unwrap();
    std::fs::write(dir.join("skills/ask/SKILL.md"), "+++\nname = \"问清需求\"\nabout = \"孩子说要做作业时怎么问\"\n+++\n一次只问一项。先问做什么。\n").unwrap();

    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    cfg.mind.pack = dir.to_string_lossy().into_owned();
    let seen: Seen = Default::default();
    let bus = Bus::new();
    let mut rt = Runtime::new(cfg, Arc::new(Learner(seen.clone())), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;
    for said in ["我要做一份小报呀", "接着刚才的说吧"] {
        let mut rx = bus.subscribe();
        bus.emit(Event::Request(said.into()));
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
    bus.emit(Event::Quit);
    std::fs::remove_dir_all(&dir).ok();

    let seen = seen.lock().unwrap();
    let system = |i: usize| match &seen[i].0[0] {
        Message::System(s) => s.clone(),
        _ => panic!("第一条该是系统提示"),
    };
    // 第一次：提示里只有目录，没有 Skill 的全文。
    let first = system(0);
    assert!(first.contains("- 问清需求：孩子说要做作业时怎么问"), "Skill 的目录：{first}");
    assert!(!first.contains("一次只问一项"), "全文不在提示里");
    assert!(first.contains("- 作业：孩子在做的作业（0 条，要取）") && first.contains("- 孩子：孩子的情况（上面有全文）"), "类别的目录：{first}");
    assert!(seen[0].1.iter().any(|t| t == "qing.skill") && seen[0].1.iter().any(|t| t == "qing.recall"));
    // 取了全文，记进了类别。
    let results: String = seen[1].0.iter().filter_map(|m| if let Message::Tool { content, .. } = m { Some(content.clone()) } else { None }).collect();
    assert!(results.contains("一次只问一项"), "qing.skill 给了全文：{results}");
    assert!(results.contains("记住了：小明在做火山的小报"), "{results}");
    // 下一个回合：不常驻的类别只多了一条的数，话本身不进提示。
    let later = system(2);
    assert!(later.contains("（1 条，要取）") && !later.contains("- 小明在做火山的小报"), "不常驻的不进提示：{later}");
}
