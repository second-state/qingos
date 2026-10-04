//! 手：能力的接口和登记簿。
//!
//! M0 里能力和核心在同一个进程；M1 起每个能力是一个 MCP 服务、一个进程。
//! 这个 trait 的形状和 MCP 的 tool 对齐，到时候只换实现，不换接口。

use crate::types::ToolSpec;
use anyhow::{bail, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// 一次调用在世界上留下的痕迹。账本靠它决定能不能撤。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// 只是查了一下，什么都没改。
    None,
    /// 改了，但能改回去。
    Reversible,
    /// 改了，改不回去（钱花了、消息发了）。
    Permanent,
}

impl Effect {
    pub fn as_str(&self) -> &'static str {
        match self {
            Effect::None => "none",
            Effect::Reversible => "reversible",
            Effect::Permanent => "permanent",
        }
    }
    pub fn parse(s: &str) -> Effect {
        match s {
            "reversible" => Effect::Reversible,
            "permanent" => Effect::Permanent,
            _ => Effect::None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Outcome {
    /// 给模型看的结果。
    pub result: Value,
    /// 账本里的那行字。
    pub summary: String,
    pub effect: Effect,
    /// 给人看的：一张卡，带念出来的话。没有就只记账不说话（本地动作）。
    pub card: Option<crate::card::Card>,
}

impl Outcome {
    /// 只记账、不说话的结果（本地动作）。
    pub fn silent(result: Value, summary: impl Into<String>, effect: Effect) -> Self {
        Outcome {
            result,
            summary: summary.into(),
            effect,
            card: None,
        }
    }
    /// 带一张卡的结果。
    pub fn with_card(
        result: Value,
        summary: impl Into<String>,
        effect: Effect,
        card: crate::card::Card,
    ) -> Self {
        Outcome {
            result,
            summary: summary.into(),
            effect,
            card: Some(card),
        }
    }
}

#[async_trait]
pub trait Capability: Send + Sync {
    fn spec(&self) -> ToolSpec;

    /// 要人确认时念给人听的那句话：“点一份咖啡并付款”。默认用说明书里的模板。
    fn preview(&self, args: &Value) -> String {
        self.spec().render_preview(args)
    }

    async fn call(&self, args: Value) -> Result<Outcome>;

    /// 撤销。默认撤不了。返回的字符串是撤销后说的话。
    async fn undo(&self, _args: &Value, _result: &Value) -> Result<String> {
        bail!("不可撤销")
    }
}

/// 登记簿。只有守门人拿着它。
#[derive(Clone, Default)]
pub struct Registry {
    caps: BTreeMap<String, Arc<dyn Capability>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, cap: impl Capability + 'static) -> Self {
        self.add(cap);
        self
    }

    pub fn add(&mut self, cap: impl Capability + 'static) {
        let cap: Arc<dyn Capability> = Arc::new(cap);
        self.caps.insert(cap.spec().name, cap);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Capability>> {
        self.caps.get(name).cloned()
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.caps.values().map(|c| c.spec()).collect()
    }
}
