//! 百炼自己的接口（DashScope），只用来上网搜（ADR 0092 第 9 条）。
//! OpenAI 兼容的那个接口不回搜到了哪些网页，这个回（`search_info`）。会搜的型号只能流式问。

use super::{Found, Message, Model, ModelReply, Usage};
use crate::config::ModelCfg;
use crate::said::{both, Explain};
use crate::types::ToolSpec;
use anyhow::{bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

/// 新加坡区。北京区写 `https://dashscope.aliyuncs.com`。
const DEFAULT_URL: &str = "https://dashscope-intl.aliyuncs.com";
const DEFAULT_MODEL: &str = "qwen3.7-plus";
const PATH: &str = "/api/v1/services/aigc/multimodal-generation/generation";

pub struct DashscopeModel {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl DashscopeModel {
    pub fn new(cfg: &ModelCfg) -> Result<Self> {
        let fallback = ModelCfg::default();
        let given = |v: &str, unset: &str, d: &str| if v.is_empty() || v == unset { d.to_string() } else { v.to_string() };
        // 人多半照着对话那个后端抄地址：后面带的路径去掉。
        let url = given(&cfg.base_url, &fallback.base_url, DEFAULT_URL);
        let url = ["/compatible-mode/v1", "/api/v1"].iter().fold(url.trim_end_matches('/'), |u, t| u.strip_suffix(t).unwrap_or(u)).to_string();
        Ok(DashscopeModel {
            client: qnet::http_client_waiting(super::REPLY_WAIT)?,
            base_url: url,
            api_key: cfg.api_key()?,
            model: given(&cfg.model, &fallback.model, DEFAULT_MODEL),
        })
    }
}

fn body(model: &str, query: &str) -> Value {
    json!({
        "model": model,
        "input": { "messages": [{ "role": "user", "content": [{ "text": format!("先上网搜，再用三百字以内说搜到了什么，只说搜到的：{query}") }] }] },
        "parameters": {
            "incremental_output": true,
            "max_tokens": 1500,
            "enable_search": true,
            "search_options": { "search_strategy": "agent", "enable_source": true },
        },
    })
}

/// 流里的一条：回答的字接上，网页和用量换成最新的。
fn feed(f: &mut Found, ev: &Value) -> Result<()> {
    if ev["output"].is_null() && ev["code"].is_string() {
        let why = ev["message"].as_str().unwrap_or("");
        bail!(both(format!("the search backend reports an error: {why}"), format!("搜索的后端报错：{why}")));
    }
    let content = &ev["output"]["choices"][0]["message"]["content"];
    match content {
        Value::String(s) => f.answer.push_str(s),
        Value::Array(a) => a.iter().filter_map(|c| c["text"].as_str()).for_each(|t| f.answer.push_str(t)),
        _ => {}
    }
    if let Some(a) = ev["output"]["search_info"]["search_results"].as_array().filter(|a| !a.is_empty()) {
        f.pages = a.iter().map(|r| (r["title"].as_str().unwrap_or("").to_string(), r["url"].as_str().unwrap_or("").to_string())).collect();
    }
    let n = |k: &str| ev["usage"][k].as_u64();
    if let (Some(input), Some(output)) = (n("input_tokens"), n("output_tokens")) {
        f.usage = Usage { input, output, cached: 0 };
    }
    Ok(())
}

#[async_trait]
impl Model for DashscopeModel {
    fn name(&self) -> String {
        format!("dashscope:{}", self.model)
    }

    async fn complete(&self, _messages: &[Message], _tools: &[ToolSpec]) -> Result<ModelReply> {
        bail!(both("dashscope only searches the web", "dashscope 只做上网搜"))
    }

    async fn search(&self, query: &str) -> Result<Found> {
        let resp = self
            .client
            .post(format!("{}{PATH}", self.base_url))
            .bearer_auth(&self.api_key)
            .header("X-DashScope-SSE", "enable")
            .json(&body(&self.model, query))
            .send()
            .await
            .said(|| both("cannot connect to the search backend", "连不上搜索的后端"))?;
        let mut f = Found::default();
        if let Some(whole) = super::read_sse(resp, |ev| feed(&mut f, &ev)).await? {
            feed(&mut f, &whole)?;
        }
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 照百炼文档的样子回一条流：字是一段段的，网页后来才有。
    #[tokio::test]
    async fn searches_and_collects_the_stream() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://127.0.0.1:{}/compatible-mode/v1", l.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
            while !String::from_utf8_lossy(&got).contains("search_strategy") {
                let n = s.read(&mut buf).await.unwrap();
                assert!(n > 0, "请求没收完");
                got.extend_from_slice(&buf[..n]);
            }
            let ev = |text: &str, pages: Value| format!("id:1\nevent:result\ndata:{}\n\n", json!({ "output": { "choices": [{ "message": { "role": "assistant", "content": [{ "text": text }] } }], "search_info": { "search_results": pages } }, "usage": { "input_tokens": 9, "output_tokens": 3 } }));
            let out = ev("来了", json!([])) + &ev("三百只", json!([{ "index": 1, "title": "鹭", "url": "https://a.com/1" }])) + &ev("。", json!([]));
            s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream;charset=UTF-8\r\nConnection: close\r\n\r\n{out}").as_bytes()).await.unwrap();
            String::from_utf8(got).unwrap()
        });
        let m = DashscopeModel { client: reqwest::Client::builder().no_proxy().build().unwrap(), ..DashscopeModel::new(&ModelCfg { api_key_env: "PATH".into(), base_url: at, model: "qwen3.7-plus".into(), ..Default::default() }).unwrap() };
        let f = m.search("西湖有多少鹭").await.unwrap();
        assert_eq!((f.answer.as_str(), f.pages, f.usage.input), ("来了三百只。", vec![("鹭".to_string(), "https://a.com/1".to_string())], 9));
        let got = server.await.unwrap();
        assert!(got.starts_with(&format!("POST {PATH} ")) && got.contains("西湖有多少鹭") && got.to_lowercase().contains("x-dashscope-sse: enable"), "{got}");
    }

    #[test]
    fn an_error_in_the_stream_is_an_error() {
        assert!(feed(&mut Found::default(), &json!({ "code": "InvalidApiKey", "message": "no" })).is_err());
    }
}
