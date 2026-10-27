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

    /// `/audio/speech`：要 WAV。音色没配就不带，后端用它自己的默认。
    async fn synthesize(&self, text: &str) -> Result<Vec<u8>> {
        let mut body = json!({ "model": self.model, "input": text, "response_format": "wav" });
        if !self.voice.is_empty() {
            body["voice"] = self.voice.clone().into();
        }
        let resp = self
            .client
            .post(format!("{}/audio/speech", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .context("连不上合成后端")?;
        let status = resp.status();
        let bytes = resp.bytes().await.context("合成后端的回复读不完")?;
        if !status.is_success() {
            anyhow::bail!("合成后端回 {status}：{}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)]));
        }
        if bytes.len() < 44 || &bytes[..4] != b"RIFF" {
            anyhow::bail!("合成后端回的不是 WAV（{} 字节）", bytes.len());
        }
        Ok(fix_wav_lengths(bytes.to_vec()))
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

/// 流式出的 WAV（边合成边发）头里不知道总长，RIFF 和 data 的长度填的是占位的最大值（bec 网关的 qwen3-tts，2026-10-27）。
/// 照着它读会读过头报错：按收到的字节数改成真的长度。长度本来就对的不动。
fn fix_wav_lengths(mut w: Vec<u8>) -> Vec<u8> {
    let u32_at = |w: &[u8], i: usize| u32::from_le_bytes(w[i..i + 4].try_into().unwrap()) as usize;
    if w.len() < 12 || &w[8..12] != b"WAVE" {
        return w;
    }
    let mut i = 12;
    while i + 8 <= w.len() {
        let n = u32_at(&w, i + 4);
        if &w[i..i + 4] == b"data" {
            let real = w.len() - (i + 8);
            if n > real {
                w[i + 4..i + 8].copy_from_slice(&(real as u32).to_le_bytes());
            }
            break;
        }
        i += 8 + n + (n & 1);
    }
    let riff = (w.len() - 8) as u32;
    w[4..8].copy_from_slice(&riff.to_le_bytes());
    w
}

#[cfg(test)]
mod tests {
    #[test]
    fn streamed_wav_lengths_are_fixed_to_what_arrived() {
        let mut w = b"RIFF".to_vec();
        w.extend_from_slice(&0x7fff_ffbfu32.to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 1, 0, 0xc0, 0x5d, 0, 0, 0x80, 0xbb, 0, 0, 2, 0, 16, 0]);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&0x7fff_ff9bu32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 2, 0, 3, 0]);
        let f = super::fix_wav_lengths(w.clone());
        assert_eq!(u32::from_le_bytes(f[4..8].try_into().unwrap()) as usize, f.len() - 8);
        assert_eq!(u32::from_le_bytes(f[40..44].try_into().unwrap()), 6);
        let ok = super::fix_wav_lengths(f.clone());
        assert_eq!(ok, f, "长度对的不动");
    }
}
