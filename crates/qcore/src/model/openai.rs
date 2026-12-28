//! OpenAI 兼容后端：OpenAI、DeepSeek、Qwen、本地 Ollama / vLLM 都走这一个。

use crate::said::{both, Explain};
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
    voice: String,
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
            client: qnet::http_client_waiting(crate::model::REPLY_WAIT)?,
            base_url: cfg.base_url.trim_end_matches('/').to_string(),
            api_key,
            model: cfg.model.clone(),
            voice: cfg.voice.clone(),
        })
    }
}

#[async_trait]
impl Model for OpenAiModel {
    fn name(&self) -> String {
        format!("openai:{}", self.model)
    }

    async fn transcribe(&self, wav: &std::path::Path, language: &str) -> Result<String> {
        self.transcribe_wav(wav, language).await
    }

    /// 看图：Chat Completions 的 `image_url`，图放在 data URL 里。百炼的 qwen-vl、OpenAI、Ollama 的看图模型都认。
    async fn describe(&self, jpeg: &[u8], question: &str) -> Result<String> {
        let url = format!("data:image/jpeg;base64,{}", qtypes::card::base64_encode(jpeg));
        let body = json!({
            "model": self.model,
            "messages": [{ "role": "user", "content": [
                { "type": "image_url", "image_url": { "url": url } },
                { "type": "text", "text": question },
            ] }],
        });
        let resp = self.client.post(format!("{}/chat/completions", self.base_url)).bearer_auth(&self.api_key).json(&body).send().await.said(|| both("cannot connect to the vision backend", "连不上看图后端"))?;
        let resp: Value = super::read_json(resp).await?;
        reply_of(&resp).text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).said(|| both("the vision backend returned no text", "看图后端没回字"))
    }

    /// `/audio/speech`：要 WAV。音色没配就不带，后端用它自己的默认。收到一块交一块。
    async fn synthesize(&self, text: &str, out: &mut (dyn for<'b> FnMut(&'b [u8]) + Send)) -> Result<()> {
        let mut body = json!({ "model": self.model, "input": text, "response_format": "wav" });
        if !self.voice.is_empty() {
            body["voice"] = self.voice.clone().into();
        }
        let mut resp = self
            .client
            .post(format!("{}/audio/speech", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .said(|| both("cannot connect to the speech synthesis backend", "连不上合成后端"))?;
        let status = resp.status();
        if !status.is_success() {
            let bytes = resp.bytes().await.unwrap_or_default();
            anyhow::bail!(both(format!("the speech synthesis backend replied {status}: {}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)])), format!("合成后端回 {status}：{}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)]))));
        }
        let mut first = true;
        while let Some(chunk) = resp.chunk().await.said(|| both("the reply of the speech synthesis backend is incomplete", "合成后端的回复读不完"))? {
            if first && !chunk.starts_with(b"RIFF") {
                anyhow::bail!(both("the speech synthesis backend did not return WAV", "合成后端回的不是 WAV"));
            }
            first = false;
            out(&chunk);
        }
        Ok(())
    }

    /// 流式（`"stream": true`）：`delta.content` 一到就交出去；工具调用按 `index` 一段段拼。用量在最后一块（`include_usage`）。
    async fn complete_stream(&self, messages: &[Message], tools: &[ToolSpec], on_text: &mut (dyn for<'b> FnMut(&'b str) + Send)) -> Result<ModelReply> {
        let mut body = self.chat_body(messages, tools);
        body["stream"] = true.into();
        body["stream_options"] = json!({ "include_usage": true });
        let resp = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .said(|| both("cannot connect to the model", "连不上模型"))?;
        let mut acc = Stream::default();
        let whole = super::read_sse(resp, |ev| {
            acc.feed(&ev, on_text);
            Ok(())
        })
        .await?;
        if let Some(whole) = whole {
            let r = reply_of(&whole);
            if let Some(t) = &r.text {
                on_text(t);
            }
            return Ok(r);
        }
        Ok(acc.reply())
    }

    /// 随便问一下后端的地址，连接留在连接池里。回什么都不管。
    async fn warm(&self) {
        if let Ok(resp) = self.client.get(&self.base_url).send().await {
            let _ = resp.bytes().await;
        }
    }

    async fn complete(&self, messages: &[Message], tools: &[ToolSpec]) -> Result<ModelReply> {
        let body = self.chat_body(messages, tools);

        let resp = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .said(|| both("cannot connect to the model", "连不上模型"))?;
        Ok(reply_of(&super::read_json(resp).await?))
    }
}

impl OpenAiModel {
    fn chat_body(&self, messages: &[Message], tools: &[ToolSpec]) -> Value {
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
                            "name": super::wire_name(&t.name),
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect::<Vec<_>>()
                .into();
        }
        body
    }

    /// `/audio/transcriptions`：multipart 表单，一个 file、一个 model、一个 language（空着不带）。reqwest 没开 multipart，自己拼。
    async fn transcribe_wav(&self, wav: &std::path::Path, language: &str) -> Result<String> {
        let audio = std::fs::read(wav).with_context(|| format!("cannot read the recording {}", wav.display()))?;
        let boundary = format!("qing{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let mut body = Vec::with_capacity(audio.len() + 512);
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{}\r\n", self.model).as_bytes());
        if !language.is_empty() {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{language}\r\n").as_bytes());
        }
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"heard.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
        body.extend_from_slice(&audio);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let resp = self
            .client
            .post(format!("{}/audio/transcriptions", self.base_url))
            .bearer_auth(&self.api_key)
            .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
            .body(body)
            .send()
            .await
            .said(|| both("cannot connect to the speech recognition backend", "连不上识别后端"))?;
        let resp: Value = super::read_json(resp).await?;
        resp["text"].as_str().map(|t| t.trim().to_string()).said(|| both("the speech recognition backend returned no text", "识别后端没回 text"))
    }
}

/// 一次给全的回答（Chat Completions 的 JSON）。
fn reply_of(resp: &Value) -> ModelReply {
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
                        name: super::our_name(f["name"].as_str()?),
                        args,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let usage = super::Usage {
        input: resp["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
        output: resp["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        // OpenAI 自己按前缀缓存，不用标记；读了多少在这里。
        cached: resp["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0),
    };
    let r = ModelReply {
        text,
        tool_calls,
        usage,
        truncated: resp["choices"][0]["finish_reason"] == "length",
        stop: resp["choices"][0]["finish_reason"].as_str().unwrap_or("").to_string(),
    };
    if resp["choices"][0]["finish_reason"] == "content_filter" {
        return super::refused(r);
    }
    r
}

/// 流式回答攒成一个回答。
#[derive(Default)]
struct Stream {
    text: String,
    /// 按 `index`：id、名字、参数的 JSON。
    tools: Vec<(u64, String, String, String)>,
    usage: Value,
    /// `finish_reason` 是 `length`：回答到上限被截断了。
    truncated: bool,
    /// `finish_reason` 是 `content_filter`：拒答了。
    refused: bool,
    /// 收到了 `finish_reason`。没收到流就断了的，调用不做。
    stopped: bool,
    /// `finish_reason` 的原样。
    stop: String,
}

impl Stream {
    fn feed(&mut self, ev: &Value, on_text: &mut (dyn for<'b> FnMut(&'b str) + Send)) {
        if ev["usage"].is_object() {
            self.usage = ev["usage"].clone();
        }
        let why = &ev["choices"][0]["finish_reason"];
        if let Some(w) = why.as_str() {
            self.stop = w.to_string();
        }
        self.stopped |= why.is_string();
        self.truncated |= why == "length";
        self.refused |= why == "content_filter";
        let d = &ev["choices"][0]["delta"];
        if let Some(t) = d["content"].as_str().filter(|t| !t.is_empty()) {
            self.text.push_str(t);
            on_text(t);
        }
        for c in d["tool_calls"].as_array().into_iter().flatten() {
            let i = c["index"].as_u64().unwrap_or(0);
            if !self.tools.iter().any(|t| t.0 == i) {
                self.tools.push((i, String::new(), String::new(), String::new()));
            }
            let t = self.tools.iter_mut().find(|t| t.0 == i).unwrap();
            if let Some(id) = c["id"].as_str() {
                t.1.push_str(id);
            }
            t.2.push_str(c["function"]["name"].as_str().unwrap_or(""));
            t.3.push_str(c["function"]["arguments"].as_str().unwrap_or(""));
        }
    }

    fn reply(self) -> ModelReply {
        let u = &self.usage;
        // 参数没拼完（解不开）也算截断：不能拿空的参数去做（ADR 0053）。
        // 流没收到结束就断了也一样：调用的参数可能是半截的。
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
        let r = ModelReply {
            text: (!self.text.trim().is_empty()).then_some(self.text),
            tool_calls,
            truncated,
            stop: self.stop,
            usage: super::Usage {
                input: u["prompt_tokens"].as_u64().unwrap_or(0),
                output: u["completion_tokens"].as_u64().unwrap_or(0),
                cached: u["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0),
            },
        };
        if refused {
            return super::refused(r);
        }
        r
    }
}

fn to_wire(m: &Message) -> Value {
    match m {
        Message::System(s) => json!({ "role": "system", "content": s }),
        Message::Context(s) | Message::User(s) => json!({ "role": "user", "content": s }),
        Message::Assistant { text, tool_calls } => {
            let mut v = json!({ "role": "assistant", "content": text });
            if !tool_calls.is_empty() {
                v["tool_calls"] = tool_calls
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "type": "function",
                            "function": { "name": super::wire_name(&c.name), "arguments": c.args.to_string() }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 照 OpenAI 文档里的块：字分两块，一个工具调用的名字和参数分几块，最后一块只有用量。
    #[test]
    fn stream_chunks_make_one_reply() {
        let chunks = [
            json!({ "choices": [{ "delta": { "role": "assistant", "content": "" } }] }),
            json!({ "choices": [{ "delta": { "content": "明天晴。" } }] }),
            json!({ "choices": [{ "delta": { "content": "记得带伞。" } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "c1", "function": { "name": "timer__set", "arguments": "" } }] } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": "{\"seconds\":" } }] } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": " 60}" } }] } }] }),
            json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
            json!({ "choices": [], "usage": { "prompt_tokens": 50, "completion_tokens": 12, "prompt_tokens_details": { "cached_tokens": 40 } } }),
        ];
        let mut acc = Stream::default();
        let mut seen = String::new();
        for c in &chunks {
            acc.feed(c, &mut |t: &str| seen.push_str(t));
        }
        let r = acc.reply();
        assert_eq!(seen, "明天晴。记得带伞。");
        assert_eq!(r.tool_calls[0].id, "c1");
        assert_eq!((r.tool_calls[0].name.as_str(), r.tool_calls[0].args["seconds"].as_i64()), ("timer.set", Some(60)));
        assert_eq!((r.usage.input, r.usage.output, r.usage.cached), (50, 12, 40));
        assert!(!r.truncated);
        // 没收到 finish_reason 流就断了：调用不做。
        let mut acc = Stream::default();
        for c in &chunks[..6] {
            acc.feed(c, &mut |_: &str| {});
        }
        assert!(acc.reply().truncated);
        // 拒答：调用不做。
        let mut acc = Stream::default();
        for c in chunks[3..6].iter().chain([&json!({ "choices": [{ "delta": {}, "finish_reason": "content_filter" }] })]) {
            acc.feed(c, &mut |_: &str| {});
        }
        let r = acc.reply();
        assert!(r.tool_calls.is_empty() && !r.truncated);
    }
}
