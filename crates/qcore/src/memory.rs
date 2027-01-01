//! 记忆：内核自带的两个能力 `qing.remember` / `qing.forget`。
//!
//! 记忆是系统的，不是 app 的：每条带来源（谁说的）和范围（谁能看）。人说的记在共享里；
//! 装的 agent 自己推出来的记在它自己的命名空间里，别的 agent 看不到。守门人把主体放进参数（`_by`），
//! 这里按它定来源和范围。本地可逆：记了能忘（`qing.forget`）。
//!
//! 两种（docs/adr/0013）：常驻的每次都进系统提示，有字数上限；带 `until` 的是带日期的，
//! 不常驻，回合里和人说的话对得上才带上，过了那天就不再给 agent 看。忘掉和过期都不删，只标记。

use crate::capability::{Capability, Effect, Outcome};
use crate::card::Card;
use crate::store::{Remembered, Store, RESIDENT_MAX_CHARS};
use crate::types::{Risk, ToolSpec};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

/// 主体 → 它写进哪个范围：人和系统 agent 写共享的，装的 agent 写自己的。
pub fn scope_of(principal: &str, device_agent: &str) -> String {
    if principal.starts_with("user:") || principal == format!("agent:{device_agent}") {
        "shared".into()
    } else {
        principal.to_string()
    }
}

pub struct Remember {
    pub store: Arc<Store>,
    pub device_agent: String,
    /// agent 包里写的类别（ADR 0053）。空的就不分类。
    pub topics: Vec<crate::agent_pack::Topic>,
}

#[async_trait]
impl Capability for Remember {
    fn spec(&self) -> ToolSpec {
        let mut properties = json!({
            "statement": { "type": "string", "description": "要记住的话，一句：我家在杭州、小明不吃辣" },
            "until": { "type": "string", "description": "会过期的事写到哪天为止，YYYY-MM-DD：这周出差写到周日。长期的不写" },
            "replaces": { "type": "string", "description": "这一条取代旧的哪一条：写旧的那句话里的几个字。事情变了才写，比如搬家了" }
        });
        if !self.topics.is_empty() {
            let names: Vec<&str> = self.topics.iter().map(|t| t.name.as_str()).collect();
            properties["topic"] = json!({ "type": "string", "enum": names, "description": "记进哪个类别。对不上哪一类就不写" });
        }
        ToolSpec::new("qing.remember", "记住一件事", json!({ "type": "object", "properties": properties, "required": ["statement"] }))
        .risk(Risk::Local)
        .intent("记住 {statement:text}")
        .intent("记一下 {statement:text}")
    }

    /// 会话读过网页以后要问人（ADR 0092 第 5 条）：写出要记的那句。取代旧的也是改记忆，一起写。
    fn preview(&self, args: &Value) -> String {
        let old = args["replaces"].as_str().map(str::trim).filter(|r| !r.is_empty());
        format!("记住：{}{}", args["statement"].as_str().unwrap_or("").trim(), old.map(|o| format!("（取代「{o}」）")).unwrap_or_default())
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let st = args["statement"]
            .as_str()
            .map(|s| s.trim().trim_start_matches(['：', ':', '，', ',']).trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("记什么"))?;
        let by = args["_by"].as_str().unwrap_or("user:?");
        let origin = args["_origin"].as_str().unwrap_or("");
        let scope = scope_of(by, &self.device_agent);
        let until = match args["until"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(u) => {
                let day = chrono::NaiveDate::parse_from_str(u.get(..10).unwrap_or(u), "%Y-%m-%d")
                    .map_err(|_| anyhow!("until 要写成 YYYY-MM-DD：{u}"))?;
                if day < chrono::Local::now().date_naive() {
                    return Err(anyhow!("until 已经过了：{u}"));
                }
                Some(day.format("%Y-%m-%d").to_string())
            }
        };
        // 类别只认 agent 包里写的。
        let topic = args["topic"].as_str().map(str::trim).filter(|t| !t.is_empty());
        let cap = match topic {
            None => RESIDENT_MAX_CHARS,
            Some(t) => match self.topics.iter().find(|x| x.name == t) {
                Some(x) => x.max_chars(),
                None => return Err(anyhow!("没有「{t}」这个类别。有的是：{}", self.topics.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join("、"))),
            },
        };
        match self.store.remember_in(st, by, &scope, until.as_deref(), origin, topic.unwrap_or(""), cap)? {
            Remembered::New => {
                if let Some(old) = args["replaces"].as_str().map(str::trim).filter(|r| !r.is_empty()) {
                    self.store.supersede(old, &scope, st)?;
                }
            }
            // 不算做了一件事：没有新的一行。
            Remembered::Already => return Err(anyhow!("已经记着了：{st}")),
            Remembered::Full { used } => {
                return Err(anyhow!("这一类记满了（{used} / {cap} 字）。先用 qing.forget 删掉或合并旧的，再记"))
            }
        }
        Ok(Outcome::with_card(
            json!({ "statement": st, "source": by, "scope": scope, "until": until }),
            format!("记住了：{st}"),
            Effect::Reversible,
            Card::text(format!("记住了：{st}"), "记住了。").with_from("qing"),
        ))
    }
}

pub struct Forget {
    pub store: Arc<Store>,
    pub device_agent: String,
}

#[async_trait]
impl Capability for Forget {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.forget",
            "忘掉一件事",
            json!({
                "type": "object",
                "properties": { "what": { "type": "string", "description": "忘掉关于什么的：杭州" } },
                "required": ["what"]
            }),
        )
        .risk(Risk::Local)
        .intent("忘了 {what:text}")
        .intent("忘掉 {what:text}")
        .intent("别记 {what:text}")
    }

    fn preview(&self, args: &Value) -> String {
        format!("忘掉：{}", args["what"].as_str().unwrap_or("").trim())
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let what = args["what"]
            .as_str()
            .map(|s| s.trim().trim_end_matches(['吧', '了']).trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("忘什么"))?;
        let by = args["_by"].as_str().unwrap_or("user:?");
        let scope = scope_of(by, &self.device_agent);
        let n = self.store.forget(what, &scope)?;
        let (summary, spoken) = if n == 0 {
            (
                format!("没有关于{what}的记忆"),
                format!("本来就没记着{what}。"),
            )
        } else {
            (format!("忘了关于{what}的 {n} 条"), "忘了。".to_string())
        };
        Ok(Outcome::with_card(
            json!({ "what": what, "forgot": n }),
            summary.clone(),
            Effect::Permanent,
            Card::text(summary, spoken).with_from("qing"),
        ))
    }
}

/// `qing.recall`：取记着的事（ADR 0053）。提示里只有类别的目录，全文从这里取。只读。
pub struct Recall {
    pub store: Arc<Store>,
    pub device_agent: String,
}

/// 一次最多取几条。
const RECALL_MAX: usize = 50;

#[async_trait]
impl Capability for Recall {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.recall",
            "取记着的事",
            json!({
                "type": "object",
                "properties": {
                    "topic": { "type": "string", "description": "类别的名字：取这一类的全部" },
                    "query": { "type": "string", "description": "几个字：在所有类别里按字面找" }
                }
            }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let pick = |k: &str| args[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        let (topic, query) = (pick("topic"), pick("query"));
        if topic.is_none() && query.is_none() {
            return Err(anyhow!("给类别的名字，或者给几个字"));
        }
        let by = args["_by"].as_str().unwrap_or("user:?");
        // 看得到的范围：共享的加它自己的。人和系统 agent 的「自己的」就是系统 agent 那一份。
        let scope = if scope_of(by, &self.device_agent) == "shared" { format!("agent:{}", self.device_agent) } else { by.to_string() };
        let found = self.store.recall(&scope, topic, query, RECALL_MAX)?;
        self.store.mark_used(&found.iter().map(|f| f.id).collect::<Vec<_>>())?;
        let facts: Vec<Value> = found.iter().map(|f| json!({ "statement": f.statement, "topic": f.topic, "until": f.valid_until, "source": f.source })).collect();
        Ok(Outcome::silent(json!({ "facts": facts }), format!("取了 {} 条记着的事", found.len()), Effect::None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remembers_with_source_and_scope() {
        let store = Arc::new(Store::in_memory().unwrap());
        let r = Remember {
            store: store.clone(),
            device_agent: "qing".into(),
            topics: vec![],
        };
        r.call(json!({ "statement": "我家在杭州", "_by": "user:dragon" }))
            .await
            .unwrap();
        r.call(json!({ "statement": "他喜欢靠窗", "_by": "agent:旅行助手" }))
            .await
            .unwrap();
        let shared = store.facts_for("agent:qing").unwrap();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].source, "user:dragon");
        let mine = store.facts_for("agent:旅行助手").unwrap();
        assert_eq!(mine.len(), 2, "装的 agent 看到共享的加自己的");
        let other = store.facts_for("agent:别人").unwrap();
        assert_eq!(other.len(), 1, "别的 agent 看不到它的");
        let f = Forget {
            store: store.clone(),
            device_agent: "qing".into(),
        };
        let o = f
            .call(json!({ "what": "杭州", "_by": "user:dragon" }))
            .await
            .unwrap();
        assert_eq!(o.result["forgot"], 1);
        assert!(store.facts_for("agent:qing").unwrap().is_empty());
    }

    #[tokio::test]
    async fn until_makes_it_dated_and_bad_dates_are_refused() {
        let store = Arc::new(Store::in_memory().unwrap());
        let r = Remember { store: store.clone(), device_agent: "qing".into(), topics: vec![] };
        let o = r
            .call(json!({ "statement": "这周去上海出差", "until": "2999-01-01", "_by": "user:dragon", "_origin": "person" }))
            .await
            .unwrap();
        assert_eq!(o.result["until"], "2999-01-01");
        assert!(store.facts_for("agent:qing").unwrap().is_empty(), "带日期的不常驻");
        assert_eq!(store.dated_for("agent:qing", "出差", 5).unwrap()[0].origin, "person");
        assert!(r.call(json!({ "statement": "昨天的事", "until": "2000-01-01", "_by": "user:dragon" })).await.is_err());
        assert!(r.call(json!({ "statement": "乱写", "until": "下周", "_by": "user:dragon" })).await.is_err());
        assert!(r.call(json!({ "statement": "这周去上海出差", "until": "2999-01-01", "_by": "agent:qing" })).await.is_err(), "已经记着了");
    }

    fn topics() -> Vec<crate::agent_pack::Topic> {
        #[derive(serde::Deserialize)]
        struct T {
            topic: Vec<crate::agent_pack::Topic>,
        }
        toml::from_str::<T>("[[topic]]\nname = \"家里人\"\nabout = \"谁是谁\"\nresident = true\n[[topic]]\nname = \"吃的\"\nabout = \"口味\"\nmax_chars = 10\n").unwrap().topic
    }

    /// 类别只认包里写的；每一类有自己的上限；取的时候按类别或者按几个字。
    #[tokio::test]
    async fn remembers_into_topics_and_recalls() {
        let store = Arc::new(Store::in_memory().unwrap());
        let r = Remember { store: store.clone(), device_agent: "qing".into(), topics: topics() };
        assert!(r.spec().parameters["properties"]["topic"]["enum"].as_array().unwrap().iter().any(|n| n == "吃的"));
        r.call(json!({ "statement": "小明不吃辣", "topic": "吃的", "_by": "user:dragon" })).await.unwrap();
        r.call(json!({ "statement": "奶奶住在苏州", "topic": "家里人", "_by": "user:dragon" })).await.unwrap();
        r.call(json!({ "statement": "我家在杭州", "_by": "user:dragon" })).await.unwrap();
        let e = r.call(json!({ "statement": "随便", "topic": "天气", "_by": "user:dragon" })).await.unwrap_err();
        assert!(e.to_string().contains("没有「天气」这个类别") && e.to_string().contains("家里人"), "{e}");
        let e = r.call(json!({ "statement": "小红喜欢吃很甜很甜的东西", "topic": "吃的", "_by": "user:dragon" })).await.unwrap_err();
        assert!(e.to_string().contains("记满了"), "这一类的上限是 10 个字：{e}");

        let c = Recall { store: store.clone(), device_agent: "qing".into() };
        let by_topic = c.call(json!({ "topic": "吃的", "_by": "agent:qing" })).await.unwrap();
        assert_eq!(by_topic.result["facts"].as_array().unwrap().len(), 1);
        assert_eq!(by_topic.result["facts"][0]["statement"], "小明不吃辣");
        assert_eq!(by_topic.effect, Effect::None);
        let by_words = c.call(json!({ "query": "苏州", "_by": "agent:qing" })).await.unwrap();
        assert_eq!(by_words.result["facts"][0]["topic"], "家里人");
        assert!(c.call(json!({ "_by": "agent:qing" })).await.is_err(), "类别和字都没给");
    }

    /// 事情变了：新的一条取代旧的。旧的标掉，不删，不再给 agent 看。
    #[tokio::test]
    async fn a_new_fact_replaces_an_old_one() {
        let store = Arc::new(Store::in_memory().unwrap());
        let r = Remember { store: store.clone(), device_agent: "qing".into(), topics: vec![] };
        r.call(json!({ "statement": "我家在杭州", "_by": "user:dragon" })).await.unwrap();
        r.call(json!({ "statement": "我家在上海", "replaces": "我家在", "_by": "user:dragon" })).await.unwrap();
        let now: Vec<String> = store.facts_for("agent:qing").unwrap().into_iter().map(|f| f.statement).collect();
        assert_eq!(now, ["我家在上海"]);
    }
}
