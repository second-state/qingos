//! `qing.skill`：取一篇 Skill 的全文（ADR 0053）。
//!
//! Skill 是 agent 包里的文字，教 agent 怎么做一类事。系统提示里只放名字和一句说明；
//! 模型要用哪一篇，调这个能力取全文。只读，本地档。包里没有 Skill 就不登记这个能力。

use crate::agent_pack::AgentPack;
use crate::capability::{Capability, Effect, Outcome};
use crate::types::{Risk, ToolSpec};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

pub struct Skill {
    pub pack: Arc<AgentPack>,
}

#[async_trait]
impl Capability for Skill {
    fn spec(&self) -> ToolSpec {
        let names: Vec<&str> = self.pack.skills.iter().map(|s| s.name.as_str()).collect();
        ToolSpec::new(
            "qing.skill",
            "取一篇 Skill 的全文",
            json!({ "type": "object", "properties": { "name": { "type": "string", "enum": names, "description": "Skill 的名字" } }, "required": ["name"] }),
        )
        .risk(Risk::Local)
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let name = args["name"].as_str().map(str::trim).unwrap_or("");
        let skill = self.pack.skills.iter().find(|s| s.name == name).ok_or_else(|| anyhow!("没有「{name}」这篇 Skill"))?;
        Ok(Outcome::silent(json!({ "name": skill.name, "text": skill.body }), format!("看了 Skill：{}", skill.name), Effect::None))
    }
}
