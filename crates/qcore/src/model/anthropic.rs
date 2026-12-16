//! Anthropic 后端：Messages API，带工具调用。

use crate::said::{both, Explain};
use super::{Message, Model, ModelReply};
use crate::config::ModelCfg;
use crate::types::{ToolCall, ToolSpec};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};

pub const DEFAULT_MODEL: &str = "claude-haiku-5-5";
const VERSION: &str = "2023-06-01";

pub struct AnthropicModel {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
    max_tokens: u32,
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
            client: qnet::http_client_waiting(crate::model::REPLY_WAIT)?,
            base_url,
            api_key,
            model,
            max_tokens: cfg.max_tokens.max(256),
        })
    }
}

#[async_trait]
impl Model for AnthropicModel {
    fn name(&self) -> String {
        format!("anthropic:{}", self.model)
    }

    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply> {
        let body = request_body(&self.model, self.max_tokens, messages, tools);

        let resp = self
            .client
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", VERSION)
            .json(&body)
            .send()
            .await
            .said(|| both("cannot connect to the model", "连不上模型"))?;
        Ok(reply_of(&super::read_json(resp).await?))
    }

    /// 看图：Messages API 的 image 块（base64）。
    async fn describe(&self, jpeg: &[u8], question: &str) -> Result<String> {
        let body = json!({
            "model": self.model,
            "max_tokens": 512,
            "messages": [{ "role": "user", "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": qtypes::card::base64_encode(jpeg) } },
                { "type": "text", "text": question },
            ] }],
        });
        let resp = self
            .client
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", VERSION)
            .json(&body)
            .send()
            .await
            .said(|| both("cannot connect to the vision backend", "连不上看图后端"))?;
        reply_of(&super::read_json(resp).await?).text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).said(|| both("the vision backend returned no text", "看图后端没回字"))
    }

    /// 流式（`"stream": true`）：文字块的字一到就交出去；工具调用的参数是一段段 JSON，收齐了再解。
    async fn complete_stream(&self, messages: &[Message], tools: &[ToolSpec], on_text: &mut (dyn for<'b> FnMut(&'b str) + Send)) -> Result<ModelReply> {
        let mut body = request_body(&self.model, self.max_tokens, messages, tools);
        body["stream"] = true.into();
        let resp = self
            .client
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", VERSION)
            .json(&body)
            .send()
            .await
            .said(|| both("cannot connect to the model", "连不上模型"))?;
        let mut acc = Stream::default();
        if let Some(whole) = super::read_sse(resp, |ev| acc.feed(&ev, on_text)).await? {
            let r = reply_of(&whole);
            if let Some(t) = &r.text {
                on_text(t);
            }
            return Ok(r);
        }
        Ok(acc.reply())
    }
}

/// 一次给全的回答（Messages API 的 JSON）。
fn reply_of(resp: &Value) -> ModelReply {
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
    let r = ModelReply {
        text,
        tool_calls,
        usage,
        truncated: resp["stop_reason"] == "max_tokens",
        stop: resp["stop_reason"].as_str().unwrap_or("").to_string(),
    };
    if resp["stop_reason"] == "refusal" {
        return super::refused(r);
    }
    r
}

/// 流式回答攒成一个回答。块按 `index` 记：文字块、工具块（id、名字、参数的 JSON 一段段拼起来）。
#[derive(Default)]
struct Stream {
    text: String,
    tools: Vec<(usize, String, String, String)>,
    usage: Value,
    /// `stop_reason` 是 `max_tokens`：回答到上限被截断了。
    truncated: bool,
    /// `stop_reason` 是 `refusal`：拒答了。
    refused: bool,
    /// 收到了结束（`stop_reason` 或 `message_stop`）。没收到流就断了的，调用不做。
    stopped: bool,
    /// `stop_reason` 的原样。
    stop: String,
}

impl Stream {
    fn feed(&mut self, ev: &Value, on_text: &mut (dyn for<'b> FnMut(&'b str) + Send)) -> Result<()> {
        match ev["type"].as_str().unwrap_or("") {
            "message_start" => self.usage = ev["message"]["usage"].clone(),
            "content_block_start" if ev["content_block"]["type"] == "tool_use" => {
                let b = &ev["content_block"];
                let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
                self.tools.push((ev["index"].as_u64().unwrap_or(0) as usize, s("id"), s("name"), String::new()));
            }
            "content_block_delta" => {
                let d = &ev["delta"];
                match d["type"].as_str() {
                    Some("text_delta") => {
                        let t = d["text"].as_str().unwrap_or("");
                        self.text.push_str(t);
                        on_text(t);
                    }
                    Some("input_json_delta") => {
                        let i = ev["index"].as_u64().unwrap_or(0) as usize;
                        if let Some(t) = self.tools.iter_mut().find(|t| t.0 == i) {
                            t.3.push_str(d["partial_json"].as_str().unwrap_or(""));
                        }
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(n) = ev["usage"]["output_tokens"].as_u64() {
                    self.usage["output_tokens"] = n.into();
                }
                let why = &ev["delta"]["stop_reason"];
                if let Some(w) = why.as_str() {
                    self.stop = w.to_string();
                }
                self.stopped |= why.is_string();
                self.truncated |= why == "max_tokens";
                self.refused |= why == "refusal";
            }
            "message_stop" => self.stopped = true,
            "error" => anyhow::bail!(both(format!("error in the model stream: {}", ev["error"]["message"].as_str().unwrap_or("")), format!("模型流里报错：{}", ev["error"]["message"].as_str().unwrap_or("")))),
            _ => {}
        }
        Ok(())
    }

    fn reply(self) -> ModelReply {
        // 参数没拼完（解不开）也算截断：不能拿空的参数去做（ADR 0053）。
        // 流没收到结束就断了（代理掐断、连接断了）也一样：调用的参数可能是半截的，空的也可能是没来得及发。
        let mut truncated = self.truncated || (!self.stopped && !self.tools.is_empty());
        let refused = self.refused;
        let tool_calls = self
            .tools
            .into_iter()
            .map(|(_, id, name, args)| ToolCall {
                id,
                name: super::our_name(&name),
                args: if args.trim().is_empty() {
                    json!({})
                } else {
                    serde_json::from_str(&args).unwrap_or_else(|_| {
                        truncated = true;
                        json!({})
                    })
                },
            })
            .collect();
        let r = ModelReply { text: (!self.text.trim().is_empty()).then_some(self.text), tool_calls, usage: usage_of(&self.usage), truncated, stop: self.stop };
        if refused {
            return super::refused(r);
        }
        r
    }
}

/// 请求体。带两个缓存标记（docs/adr/0013）：Anthropic 按 能力说明 → 系统提示 → 消息 的顺序拼。
/// 一个标在系统提示末尾：前面两块一个任务里不变。一个标在最后一条消息上，跟着回合往后挪。
/// 下一次请求开头一样的部分从缓存读，价格约一折。
/// 前缀不到模型的最低长度（Haiku 4.5 是 4096 token）就不缓存，也不报错。
fn request_body(model: &str, max_tokens: u32, messages: &[Message], tools: &[ToolSpec]) -> Value {
    let (system, mut msgs) = to_wire(messages);
    // 第二个缓存点标在最后一条消息的最后一块：一个回合走好几步时，下一步从缓存读前面几步（不到最低长度就不缓存）。
    if let Some(last) = msgs.last_mut() {
        if let Some(s) = last["content"].as_str().map(str::to_string) {
            last["content"] = json!([{ "type": "text", "text": s }]);
        }
        if let Some(b) = last["content"].as_array_mut().and_then(|a| a.last_mut()) {
            b["cache_control"] = json!({ "type": "ephemeral" });
        }
    }
    let mut body = json!({
        "model": model,
        "max_tokens": max_tokens,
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
        let body = request_body("claude-haiku-4-5", 2048, &[Message::System("规矩".into()), Message::User("开灯".into())], &[]);
        assert_eq!(body["system"][0]["text"], "规矩");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        // 最后一条消息的最后一块也标：只是一句字的，换成块再标。
        assert_eq!(body["messages"][0]["content"][0]["text"], "开灯");
        assert_eq!(body["messages"][0]["content"][0]["cache_control"]["type"], "ephemeral");
        let tool = Message::Tool { call_id: "t1".into(), content: "{}".into() };
        let call = Message::Assistant { text: None, tool_calls: vec![ToolCall { id: "t1".into(), name: "light.set".into(), args: json!({}) }] };
        let body = request_body("m", 2048, &[Message::User("开灯".into()), call, tool], &[]);
        assert!(body["messages"][0]["content"].is_string(), "前面的不标");
        assert_eq!(body["messages"][2]["content"][0]["cache_control"]["type"], "ephemeral");
        let u = usage_of(&json!({ "input_tokens": 300, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 5000, "output_tokens": 20 }));
        assert_eq!((u.input, u.cached, u.output), (5300, 5000, 20));
    }

    /// 流没收到结束就断了、模型拒答：里面的调用都不做。
    #[test]
    fn a_cut_stream_or_a_refusal_runs_no_call() {
        let start = json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "t1", "name": "chat__send", "input": {} } });
        let whole = json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{}" } });
        // 流在调用开头就断了：参数是空的，可没收到结束，不做。
        let mut acc = Stream::default();
        acc.feed(&start, &mut |_: &str| {}).unwrap();
        assert!(acc.reply().truncated);
        // 收到了结束：空参数照常做。
        let mut acc = Stream::default();
        for e in [&start, &whole, &json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" } })] {
            acc.feed(e, &mut |_: &str| {}).unwrap();
        }
        let r = acc.reply();
        assert!(!r.truncated && r.tool_calls.len() == 1);
        // 拒答：调用不做，不当截断，没话就补一句。
        let mut acc = Stream::default();
        for e in [&start, &json!({ "type": "message_delta", "delta": { "stop_reason": "refusal" } }), &json!({ "type": "message_stop" })] {
            acc.feed(e, &mut |_: &str| {}).unwrap();
        }
        let r = acc.reply();
        assert!(r.tool_calls.is_empty() && !r.truncated && r.text.is_some());
        let r = reply_of(&json!({ "stop_reason": "refusal", "content": [{ "type": "tool_use", "id": "t1", "name": "chat__send", "input": { "to": "妈" } }] }));
        assert!(r.tool_calls.is_empty());
    }

    /// 到长度上限被截断：参数只来了半截。标出来，大脑不拿它去做（ADR 0053）。
    #[test]
    fn a_stream_cut_at_max_tokens_is_marked_truncated() {
        let evs = [
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "t1", "name": "light__set", "input": {} } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{\"bright" } }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "max_tokens" }, "usage": { "output_tokens": 1024 } }),
        ];
        let mut acc = Stream::default();
        for e in &evs {
            acc.feed(e, &mut |_: &str| {}).unwrap();
        }
        assert!(acc.reply().truncated);
        // 没说停止原因，可参数解不开：也算。
        let mut acc = Stream::default();
        for e in &evs[..2] {
            acc.feed(e, &mut |_: &str| {}).unwrap();
        }
        assert!(acc.reply().truncated);
        assert!(reply_of(&json!({ "stop_reason": "max_tokens", "content": [] })).truncated);
        assert!(!reply_of(&json!({ "stop_reason": "tool_use", "content": [] })).truncated);
    }

    /// 照 Anthropic 文档里的事件顺序：一段字、一个工具调用（参数分两段来），用量在头尾。
    #[test]
    fn stream_events_make_one_reply() {
        let evs = [
            json!({ "type": "message_start", "message": { "usage": { "input_tokens": 10, "cache_read_input_tokens": 90, "output_tokens": 1 } } }),
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "好的，" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "我来开灯。" } }),
            json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "tool_use", "id": "t1", "name": "light__set", "input": {} } }),
            json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "input_json_delta", "partial_json": "{\"bright" } }),
            json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "input_json_delta", "partial_json": "ness\": 30}" } }),
            json!({ "type": "message_delta", "usage": { "output_tokens": 25 } }),
            json!({ "type": "message_stop" }),
        ];
        let mut acc = Stream::default();
        let mut seen = String::new();
        for e in &evs {
            acc.feed(e, &mut |t: &str| seen.push_str(t)).unwrap();
        }
        let r = acc.reply();
        assert_eq!(seen, "好的，我来开灯。");
        assert_eq!(r.text.as_deref(), Some("好的，我来开灯。"));
        assert_eq!((r.tool_calls[0].name.as_str(), r.tool_calls[0].args["brightness"].as_i64()), ("light.set", Some(30)));
        assert_eq!((r.usage.input, r.usage.cached, r.usage.output), (100, 90, 25));
        let mut acc = Stream::default();
        assert!(acc.feed(&json!({ "type": "error", "error": { "message": "overloaded" } }), &mut |_: &str| {}).is_err());
    }
}
