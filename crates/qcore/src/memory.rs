//! 记忆：内核自带的两个能力 `qing.remember` / `qing.forget`。
//!
//! 记忆是系统的，不是 app 的：每条带来源（谁说的）和范围（谁能看）。人说的记在共享里；
//! 装的 agent 自己推出来的记在它自己的命名空间里，别的 agent 看不到。守门人把主体放进参数（`_by`），
//! 这里按它定来源和范围。本地可逆：记了能撤（撤销 = 忘掉）。

use crate::capability::{Capability, Effect, Outcome};
use crate::card::Card;
use crate::store::Store;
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
                "properties": { "statement": { "type": "string", "description": "要记住的话，一句：我家在杭州、小明不吃辣" } },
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
        let scope = scope_of(by, &self.device_agent);
        self.store.remember(st, by, &scope)?;
        Ok(Outcome::with_card(
            json!({ "statement": st, "source": by, "scope": scope }),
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
}
