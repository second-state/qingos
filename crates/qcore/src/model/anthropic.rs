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
            client: qnet::http_client()?,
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
        let body = request_body(&self.model, messages, tools);

        let resp = self
            .client
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", VERSION)
            .json(&body)
            .send()
            .await
            .context("连不上模型")?;
        let resp: Value = super::read_json(resp).await?;

        let mut text = String::new();
        let mut tool_calls = Vec::new();
        for block in resp["content"].as_array().cloned().unwrap_or_default() {
            match block["type"].as_str() {
                Some("text") => text.push_str(block["text"].as_str().unwrap_or("")),
                Some("tool_use") => tool_calls.push(ToolCall {
                    id: block["id"].as_str().unwrap_or("").to_string(),
                    name: super::our_name(block["name"].as_str().unwrap_or("")),
                    args: block.get("input").cloned().unwrap_or_else(|| json!({})),
                }),
                _ => {}
            }
        }
        let text = (!text.trim().is_empty()).then_some(text);
        let usage = usage_of(&resp["usage"]);
        Ok(ModelReply {
            text,
            tool_calls,
            usage,
        })
    }
}

/// 请求体。系统提示带缓存标记（docs/adr/0013）：Anthropic 按 能力说明 → 系统提示 → 消息 的顺序拼，
/// 标在系统提示末尾，前面两块一个任务里不变，下一次请求从缓存读，价格约一折。
/// 前缀不到模型的最低长度（Haiku 4.5 是 4096 token）就不缓存，也不报错。
fn request_body(model: &str, messages: &[Message], tools: &[ToolSpec]) -> Value {
    let (system, msgs) = to_wire(messages);
    let mut body = json!({
        "model": model,
        "max_tokens": 1024,
        "messages": msgs,
    });
    if let Some(s) = system {
        body["system"] = json!([{ "type": "text", "text": s, "cache_control": { "type": "ephemeral" } }]);
    }
    if !tools.is_empty() {
        body["tools"] = tools
            .iter()
            .map(|t| json!({ "name": super::wire_name(&t.name), "description": t.description, "input_schema": t.parameters }))
            .collect::<Vec<_>>()
            .into();
    }
    body
}

/// 用量：`input_tokens` 只是没走缓存的那部分，三样加起来才是整个提示。
fn usage_of(u: &Value) -> super::Usage {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    super::Usage {
        input: n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
        output: n("output_tokens"),
        cached: n("cache_read_input_tokens"),
    }
}

/// 我们的消息 → Anthropic 的样子：system 单独放；连续的工具结果合进一条 user 消息。
fn to_wire(messages: &[Message]) -> (Option<String>, Vec<Value>) {
    let mut system = None;
    let mut out: Vec<Value> = Vec::new();
    for m in messages {
        match m {
            Message::System(s) => system = Some(s.clone()),
            // 回合上下文和人说的话合成一条 user 消息：上下文一段，话一段。
            Message::Context(s) => out.push(json!({ "role": "user", "content": [{ "type": "text", "text": s }] })),
            Message::User(s) => match out.last_mut() {
                Some(last)
                    if last["role"] == "user"
                        && last["content"].as_array().is_some_and(|a| a.iter().all(|b| b["type"] == "text")) =>
                {
                    last["content"].as_array_mut().unwrap().push(json!({ "type": "text", "text": s }));
                }
                _ => out.push(json!({ "role": "user", "content": s })),
            },
            Message::Assistant { text, tool_calls } => {
                let mut content = Vec::new();
                if let Some(t) = text.as_ref().filter(|t| !t.trim().is_empty()) {
                    content.push(json!({ "type": "text", "text": t }));
                }
                for c in tool_calls {
                    content.push(
                        json!({ "type": "tool_use", "id": c.id, "name": super::wire_name(&c.name), "input": c.args }),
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

    #[test]
    fn context_and_words_go_in_one_user_message() {
        let msgs = vec![Message::System("规矩".into()), Message::Context("现在是十点".into()), Message::User("开灯".into())];
        let (_, wire) = to_wire(&msgs);
        assert_eq!(wire.len(), 1);
        assert_eq!(wire[0]["content"][0]["text"], "现在是十点");
        assert_eq!(wire[0]["content"][1]["text"], "开灯");
    }

    #[test]
    fn system_prompt_carries_a_cache_mark_and_usage_counts_cache() {
        let body = request_body("claude-haiku-4-5", &[Message::System("规矩".into()), Message::User("开灯".into())], &[]);
        assert_eq!(body["system"][0]["text"], "规矩");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        let u = usage_of(&json!({ "input_tokens": 300, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 5000, "output_tokens": 20 }));
        assert_eq!((u.input, u.cached, u.output), (5300, 5000, 20));
    }
}
