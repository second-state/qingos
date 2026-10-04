//! OpenAI 兼容后端：OpenAI、DeepSeek、Qwen、本地 Ollama / vLLM 都走这一个。

use super::{Message, Model, ModelReply};
use crate::config::ModelCfg;
use crate::types::{ToolCall, ToolSpec};
use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct OpenAiModel {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl OpenAiModel {
    pub fn new(cfg: &ModelCfg) -> Result<Self> {
        // 局域网 / 本机的（Ollama、vLLM）多半不要 key；云上的必须有。
        let api_key = match cfg.api_key() {
            Ok(k) => k,
            Err(e) if cfg.place() != crate::model::Place::Cloud => {
                let _ = e;
                String::new()
            }
            Err(e) => return Err(e),
        };
        Ok(OpenAiModel {
            client: qing_net::http_client()?,
            base_url: cfg.base_url.trim_end_matches('/').to_string(),
            api_key,
            model: cfg.model.clone(),
        })
    }
}

#[async_trait]
impl Model for OpenAiModel {
    fn name(&self) -> String {
        format!("openai:{}", self.model)
    }

    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply> {
        let mut body = json!({
            "model": self.model,
            "messages": messages.iter().map(to_wire).collect::<Vec<_>>(),
        });
        if !tools.is_empty() {
            body["tools"] = tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect::<Vec<_>>()
                .into();
        }

        let resp: Value = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .context("连不上模型")?
            .error_for_status()
            .context("模型返回错误")?
            .json()
            .await
            .context("模型返回的不是 JSON")?;

        let msg = &resp["choices"][0]["message"];
        let text = msg["content"].as_str().map(str::to_string);
        let tool_calls = msg["tool_calls"]
            .as_array()
            .map(|calls| {
                calls
                    .iter()
                    .filter_map(|c| {
                        let f = &c["function"];
                        let args = f["arguments"]
                            .as_str()
                            .and_then(|s| serde_json::from_str(s).ok())
                            .unwrap_or_else(|| json!({}));
                        Some(ToolCall {
                            id: c["id"].as_str()?.to_string(),
                            name: f["name"].as_str()?.to_string(),
                            args,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let usage = super::Usage {
            input: resp["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
            output: resp["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        };
        Ok(ModelReply {
            text,
            tool_calls,
            usage,
        })
    }
}

fn to_wire(m: &Message) -> Value {
    match m {
        Message::System(s) => json!({ "role": "system", "content": s }),
        Message::User(s) => json!({ "role": "user", "content": s }),
        Message::Assistant { text, tool_calls } => {
            let mut v = json!({ "role": "assistant", "content": text });
            if !tool_calls.is_empty() {
                v["tool_calls"] = tool_calls
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "type": "function",
                            "function": { "name": c.name, "arguments": c.args.to_string() }
                        })
                    })
                    .collect::<Vec<_>>()
                    .into();
            }
            v
        }
        Message::Tool { call_id, content } => {
            json!({ "role": "tool", "tool_call_id": call_id, "content": content })
        }
    }
}
