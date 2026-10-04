//! 推理接口。大脑只认这一个 trait，后面接谁都行。

use crate::config::ModelCfg;
use crate::types::{ToolCall, ToolSpec};
use anyhow::{bail, Result};
use async_trait::async_trait;
use std::sync::Arc;

pub mod anthropic;
pub mod mock;
pub mod openai;

/// 对话里的一条消息。内部表示，不绑定任何厂商的格式。
#[derive(Debug, Clone)]
pub enum Message {
    System(String),
    User(String),
    Assistant {
        text: Option<String>,
        tool_calls: Vec<ToolCall>,
    },
    /// 一个工具调用的结果，content 是 JSON 文本。
    Tool {
        call_id: String,
        content: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ModelReply {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
}

#[async_trait]
pub trait Model: Send + Sync {
    fn name(&self) -> String;
    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply>;
}

/// 可以换的模型位：控制台上选了别的模型，大脑下一句话就用新的。
pub struct ModelSlot {
    inner: std::sync::RwLock<Arc<dyn Model>>,
}

impl ModelSlot {
    pub fn new(model: Arc<dyn Model>) -> Arc<Self> {
        Arc::new(ModelSlot {
            inner: std::sync::RwLock::new(model),
        })
    }
    pub fn get(&self) -> Arc<dyn Model> {
        self.inner.read().unwrap().clone()
    }
    pub fn set(&self, model: Arc<dyn Model>) {
        *self.inner.write().unwrap() = model;
    }
    pub fn name(&self) -> String {
        self.get().name()
    }
}

pub fn from_config(cfg: &ModelCfg) -> Result<Arc<dyn Model>> {
    match cfg.backend.as_str() {
        "mock" => Ok(Arc::new(mock::MockModel)),
        "openai" => Ok(Arc::new(openai::OpenAiModel::new(cfg)?)),
        "anthropic" | "claude" => Ok(Arc::new(anthropic::AnthropicModel::new(cfg)?)),
        other => bail!("不认识的模型后端：{other}（可选 mock / openai / anthropic）"),
    }
}
