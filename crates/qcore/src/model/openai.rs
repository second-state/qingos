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
            client: qnet::http_client()?,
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
            .context("连不上合成后端")?;
        let status = resp.status();
        if !status.is_success() {
            let bytes = resp.bytes().await.unwrap_or_default();
            anyhow::bail!("合成后端回 {status}：{}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)]));
        }
        let mut first = true;
        while let Some(chunk) = resp.chunk().await.context("合成后端的回复读不完")? {
            if first && !chunk.starts_with(b"RIFF") {
                anyhow::bail!("合成后端回的不是 WAV");
            }
            first = false;
            out(&chunk);
        }
        Ok(())
    }

    /// 随便问一下后端的地址，连接留在连接池里。回什么都不管。
    async fn warm(&self) {
        if let Ok(resp) = self.client.get(&self.base_url).send().await {
            let _ = resp.bytes().await;
        }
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
                            "name": super::wire_name(&t.name),
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect::<Vec<_>>()
                .into();
        }

        let resp = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .context("连不上模型")?;
        let resp: Value = super::read_json(resp).await?;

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
        Ok(ModelReply {
            text,
            tool_calls,
            usage,
        })
    }
}

impl OpenAiModel {
    /// `/audio/transcriptions`：multipart 表单，一个 file、一个 model、一个 language（空着不带）。reqwest 没开 multipart，自己拼。
    async fn transcribe_wav(&self, wav: &std::path::Path, language: &str) -> Result<String> {
        let audio = std::fs::read(wav).with_context(|| format!("读不了录音 {}", wav.display()))?;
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
            .context("连不上识别后端")?;
        let resp: Value = super::read_json(resp).await?;
        resp["text"].as_str().map(|t| t.trim().to_string()).context("识别后端没回 text")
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
