//! 记忆：内核自带的两个能力 `qing.remember` / `qing.forget`。
//!
//! 记忆是系统的，不是 app 的：每条带来源（谁说的）和范围（谁能看）。人说的记在共享里；
//! 装的 agent 自己推出来的记在它自己的命名空间里，别的 agent 看不到。守门人把主体放进参数（`_by`），
//! 这里按它定来源和范围。本地可逆：记了能撤（撤销 = 忘掉）。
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
}

#[async_trait]
impl Capability for Remember {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.remember",
            "记住一件事",
            json!({
                "type": "object",
                "properties": {
                    "statement": { "type": "string", "description": "要记住的话，一句：我家在杭州、小明不吃辣" },
                    "until": { "type": "string", "description": "会过期的事写到哪天为止，YYYY-MM-DD：这周出差写到周日。长期的不写" }
                },
                "required": ["statement"]
            }),
        )
        .risk(Risk::Local)
        .intent("记住 {statement:text}")
        .intent("记一下 {statement:text}")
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
        match self.store.remember(st, by, &scope, until.as_deref(), origin)? {
            Remembered::New => {}
            // 不算做了一件事：没有新的一行，也没什么可撤。
            Remembered::Already => return Err(anyhow!("已经记着了：{st}")),
            Remembered::Full { used } => {
                return Err(anyhow!(
                    "常驻记忆满了（{used} / {RESIDENT_MAX_CHARS} 字）。先用 qing.forget 删掉或合并旧的，再记"
                ))
            }
        }
        Ok(Outcome::with_card(
            json!({ "statement": st, "source": by, "scope": scope, "until": until }),
            format!("记住了：{st}"),
            Effect::Reversible,
            Card::text(format!("记住了：{st}"), "记住了。").with_from("qing"),
        ))
    }

    async fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let st = result["statement"]
            .as_str()
            .ok_or_else(|| anyhow!("没记下记了什么"))?;
        let scope = result["scope"].as_str().unwrap_or("shared");
        self.store.forget(st, scope)?;
        Ok(format!("忘了：{st}"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remembers_with_source_and_scope() {
        let store = Arc::new(Store::in_memory().unwrap());
        let r = Remember {
            store: store.clone(),
            device_agent: "qing".into(),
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
        let r = Remember { store: store.clone(), device_agent: "qing".into() };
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
}
