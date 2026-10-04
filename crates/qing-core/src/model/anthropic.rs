//! Anthropic 后端：Messages API，带工具调用。

use super::{Message, Model, ModelReply};
use crate::config::ModelCfg;
use crate::types::{ToolCall, ToolSpec};
use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

pub const DEFAULT_MODEL: &str = "claude-haiku-4-5-20251001";
const VERSION: &str = "2023-06-01";

pub struct AnthropicModel {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl AnthropicModel {
    pub fn new(cfg: &ModelCfg) -> Result<Self> {
        let api_key = cfg.api_key()?;
        let base_url = if cfg.base_url.contains("openai.com") || cfg.base_url.is_empty() {
            "https://api.anthropic.com".to_string()
        } else {
            cfg.base_url
                .trim_end_matches('/')
                .trim_end_matches("/v1")
                .to_string()
        };
        let model = if cfg.model.starts_with("claude") {
            cfg.model.clone()
        } else {
            DEFAULT_MODEL.into()
        };
        Ok(AnthropicModel {
            client: qing_net::http_client()?,
            base_url,
            api_key,
            model,
        })
    }
}

#[async_trait]
impl Model for AnthropicModel {
    fn name(&self) -> String {
        format!("anthropic:{}", self.model)
    }

    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply> {
        let (system, msgs) = to_wire(messages);
        let mut body = json!({
            "model": self.model,
            "max_tokens": 1024,
            "messages": msgs,
        });
        if let Some(s) = system {
            body["system"] = Value::String(s);
        }
        if !tools.is_empty() {
            body["tools"] = tools
                .iter()
                .map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.parameters }))
                .collect::<Vec<_>>()
                .into();
        }

        let resp: Value = self
            .client
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", VERSION)
            .json(&body)
            .send()
            .await
            .context("连不上模型")?
            .error_for_status()
            .context("模型返回错误")?
            .json()
            .await
            .context("模型返回的不是 JSON")?;

        let mut text = String::new();
        let mut tool_calls = Vec::new();
        for block in resp["content"].as_array().cloned().unwrap_or_default() {
            match block["type"].as_str() {
                Some("text") => text.push_str(block["text"].as_str().unwrap_or("")),
                Some("tool_use") => tool_calls.push(ToolCall {
                    id: block["id"].as_str().unwrap_or("").to_string(),
                    name: block["name"].as_str().unwrap_or("").to_string(),
                    args: block.get("input").cloned().unwrap_or_else(|| json!({})),
                }),
                _ => {}
            }
        }
        let text = (!text.trim().is_empty()).then_some(text);
        let usage = super::Usage {
            input: resp["usage"]["input_tokens"].as_u64().unwrap_or(0),
            output: resp["usage"]["output_tokens"].as_u64().unwrap_or(0),
        };
        Ok(ModelReply {
            text,
            tool_calls,
            usage,
        })
    }
}

/// 我们的消息 → Anthropic 的样子：system 单独放；连续的工具结果合进一条 user 消息。
fn to_wire(messages: &[Message]) -> (Option<String>, Vec<Value>) {
    let mut system = None;
    let mut out: Vec<Value> = Vec::new();
    for m in messages {
        match m {
            Message::System(s) => system = Some(s.clone()),
            Message::User(s) => out.push(json!({ "role": "user", "content": s })),
            Message::Assistant { text, tool_calls } => {
                let mut content = Vec::new();
                if let Some(t) = text.as_ref().filter(|t| !t.trim().is_empty()) {
                    content.push(json!({ "type": "text", "text": t }));
                }
                for c in tool_calls {
                    content.push(
                        json!({ "type": "tool_use", "id": c.id, "name": c.name, "input": c.args }),
                    );
                }
                out.push(json!({ "role": "assistant", "content": content }));
            }
            Message::Tool { call_id, content } => {
                let block =
                    json!({ "type": "tool_result", "tool_use_id": call_id, "content": content });
                match out.last_mut() {
                    Some(last)
                        if last["role"] == "user"
                            && last["content"]
                                .as_array()
                                .map(|a| a.iter().all(|b| b["type"] == "tool_result"))
                                .unwrap_or(false) =>
                    {
                        last["content"].as_array_mut().unwrap().push(block);
                    }
                    _ => out.push(json!({ "role": "user", "content": [block] })),
                }
            }
        }
    }
    (system, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_results_merge_into_one_user_message() {
        let msgs = vec![
            Message::System("规矩".into()),
            Message::User("开灯".into()),
            Message::Assistant {
                text: None,
                tool_calls: vec![
                    ToolCall {
                        id: "a".into(),
                        name: "light.set".into(),
                        args: json!({ "brightness": 100 }),
                    },
                    ToolCall {
                        id: "b".into(),
                        name: "timer.set".into(),
                        args: json!({ "seconds": 5 }),
                    },
                ],
            },
            Message::Tool {
                call_id: "a".into(),
                content: "{}".into(),
            },
            Message::Tool {
                call_id: "b".into(),
                content: "{}".into(),
            },
        ];
        let (system, wire) = to_wire(&msgs);
        assert_eq!(system.as_deref(), Some("规矩"));
        assert_eq!(wire.len(), 3);
        assert_eq!(wire[1]["content"].as_array().unwrap().len(), 2);
        assert_eq!(wire[2]["role"], "user");
        assert_eq!(wire[2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(wire[2]["content"][1]["tool_use_id"], "b");
    }
}
