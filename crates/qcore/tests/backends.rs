//! 两个真模型后端的线上格式：起一个假的 HTTP 服务，看请求对不对、回复能不能解析。

use qcore::config::ModelCfg;
use qcore::model::Message;
use qcore::{Risk, ToolSpec};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// 收一个请求，记下来，按路径回一个固定的 JSON。
async fn fake_server(reply: Value) -> (String, Arc<Mutex<Option<(String, Value)>>>) {
    fake_raw("application/json", reply.to_string()).await
}

/// 收一个请求，记下来，回一段给定的正文。正文分两次写，中间停一下：看一行被切开时读不读得对。
async fn fake_raw(kind: &'static str, out: String) -> (String, Arc<Mutex<Option<(String, Value)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(None));
    let seen2 = seen.clone();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let (head_end, body_len) = loop {
            let n = sock.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..i]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                break (i + 4, len);
            }
        };
        while buf.len() < head_end + body_len {
            let n = sock.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
        }
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
        let body: Value = serde_json::from_slice(&buf[head_end..head_end + body_len]).unwrap();
        *seen2.lock().unwrap() = Some((path, body));
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
        sock.write_all(head.as_bytes()).await.unwrap();
        let cut = out.len() / 2;
        let cut = (cut..out.len()).find(|i| out.is_char_boundary(*i)).unwrap_or(out.len());
        sock.write_all(&out.as_bytes()[..cut]).await.unwrap();
        sock.flush().await.ok();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        sock.write_all(&out.as_bytes()[cut..]).await.unwrap();
        sock.shutdown().await.ok();
    });
    (format!("http://{addr}"), seen)
}

fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "light.set".into(),
        description: "调灯".into(),
        parameters: json!({ "type": "object", "properties": { "brightness": { "type": "integer" } } }),
        risk: Risk::Local,
        preview: None,
        intents: vec![],
        settings: vec![],
        briefing: false,
        page: None,
    }]
}

fn convo() -> Vec<Message> {
    vec![
        Message::System("规矩".into()),
        Message::User("把灯调到 30%".into()),
    ]
}

#[tokio::test]
async fn anthropic_wire_format() {
    std::env::set_var("QING_TEST_KEY", "k");
    let reply = json!({
        "content": [
            { "type": "text", "text": "好" },
            { "type": "tool_use", "id": "toolu_1", "name": "light__set", "input": { "brightness": 30 } }
        ],
        "stop_reason": "tool_use"
    });
    let (url, seen) = fake_server(reply).await;
    let cfg = ModelCfg {
        backends: vec![],
        roles: Default::default(),
        reach: Default::default(),
        voice: String::new(),
        budget: Default::default(),
        max_tokens: 2048,
        backend: "anthropic".into(),
        base_url: url,
        api_key_env: "QING_TEST_KEY".into(),
        api_key_file: "/nonexistent".into(),
        model: "claude-haiku-4-5-20251001".into(),
        listen_language: String::new(),
    };
    let model = qcore::model::from_config(&cfg).unwrap();
    let r = model.complete(&convo(), &tools()).await.unwrap();
    assert_eq!(r.text.as_deref(), Some("好"));
    assert_eq!(r.tool_calls.len(), 1);
    assert_eq!(r.tool_calls[0].name, "light.set");
    assert_eq!(r.tool_calls[0].args["brightness"], 30);

    let (path, body) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(path, "/v1/messages");
    // 系统提示是一段带缓存标记的字（ADR 0013）。
    assert_eq!(body["system"][0]["text"], "规矩");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(body["tools"][0]["name"], "light__set");
    assert!(
        body["tools"][0].get("input_schema").is_some(),
        "Anthropic 叫 input_schema"
    );
}

#[tokio::test]
async fn openai_wire_format() {
    std::env::set_var("QING_TEST_KEY2", "k");
    let reply = json!({
        "choices": [{ "message": {
            "role": "assistant",
            "content": null,
            "tool_calls": [{ "id": "call_1", "type": "function",
                "function": { "name": "light__set", "arguments": "{\"brightness\":30}" } }]
        } }]
    });
    let (url, seen) = fake_server(reply).await;
    let cfg = ModelCfg {
        backends: vec![],
        roles: Default::default(),
        reach: Default::default(),
        voice: String::new(),
        budget: Default::default(),
        max_tokens: 2048,
        backend: "openai".into(),
        base_url: format!("{url}/v1"),
        api_key_env: "QING_TEST_KEY2".into(),
        api_key_file: "/nonexistent".into(),
        model: "gpt-4o-mini".into(),
        listen_language: String::new(),
    };
    let model = qcore::model::from_config(&cfg).unwrap();
    let r = model.complete(&convo(), &tools()).await.unwrap();
    assert!(r.text.is_none());
    assert_eq!(r.tool_calls[0].args["brightness"], 30);

    let (path, body) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(path, "/v1/chat/completions");
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["tools"][0]["function"]["name"], "light__set");
}

/// 识别：multipart 发到 /audio/transcriptions，带 model 和录音，回的 text 去掉空白。
#[tokio::test]
async fn openai_transcription_wire_format() {
    std::env::set_var("QING_TEST_KEY3", "k");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(None::<(String, Vec<u8>)>));
    let seen2 = seen.clone();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let (head_end, len) = loop {
            let n = sock.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                let len = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                break (i + 4, len);
            }
        };
        while buf.len() < head_end + len {
            let n = sock.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
        }
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        *seen2.lock().unwrap() = Some((head, buf[head_end..head_end + len].to_vec()));
        let out = json!({ "text": " 把灯关了 " }).to_string();
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.shutdown().await.ok();
    });
    let cfg = ModelCfg {
        backend: "openai".into(),
        base_url: format!("http://{addr}/v1"),
        api_key_env: "QING_TEST_KEY3".into(),
        api_key_file: "/nonexistent".into(),
        model: "whisper-1".into(),
        ..Default::default()
    };
    let m = qcore::model::from_config(&cfg).unwrap();
    let dir = std::env::temp_dir().join(format!("qing-listen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("heard.wav");
    std::fs::write(&wav, b"RIFF....WAVEfmt ").unwrap();
    assert_eq!(m.transcribe(&wav, "zh").await.unwrap(), "把灯关了");
    let (head, body) = seen.lock().unwrap().take().unwrap();
    assert!(head.starts_with("POST /v1/audio/transcriptions"), "{head}");
    assert!(head.to_ascii_lowercase().contains("multipart/form-data; boundary="));
    let body = String::from_utf8_lossy(&body);
    assert!(body.contains("name=\"model\"\r\n\r\nwhisper-1\r\n"), "{body}");
    assert!(body.contains("name=\"language\"\r\n\r\nzh\r\n"), "说是哪种语言，后端不用猜：{body}");
    assert!(body.contains("filename=\"heard.wav\"") && body.contains("RIFF....WAVEfmt "));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 合成：JSON 发到 /audio/speech，带 model、input、voice、要 WAV；回的字节原样交出去。
#[tokio::test]
async fn openai_speech_wire_format() {
    std::env::set_var("QING_TEST_KEY4", "k");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(None::<(String, Value)>));
    let seen2 = seen.clone();
    let wav: Vec<u8> = b"RIFF".iter().copied().chain(std::iter::repeat(0u8).take(60)).collect();
    let wav2 = wav.clone();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let (head_end, len) = loop {
            let n = sock.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                let len = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                break (i + 4, len);
            }
        };
        while buf.len() < head_end + len {
            let n = sock.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
        }
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let body: Value = serde_json::from_slice(&buf[head_end..head_end + len]).unwrap();
        *seen2.lock().unwrap() = Some((head, body));
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", wav2.len());
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.write_all(&wav2).await.unwrap();
        sock.shutdown().await.ok();
    });
    let cfg = ModelCfg {
        backend: "openai".into(),
        base_url: format!("http://{addr}/v1"),
        api_key_env: "QING_TEST_KEY4".into(),
        api_key_file: "/nonexistent".into(),
        model: "tts-1".into(),
        voice: "alloy".into(),
        ..Default::default()
    };
    let m = qcore::model::from_config(&cfg).unwrap();
    let mut got = Vec::new();
    m.synthesize("你好", &mut |b: &[u8]| got.extend_from_slice(b)).await.unwrap();
    assert_eq!(got, wav);
    let (head, body) = seen.lock().unwrap().take().unwrap();
    assert!(head.starts_with("POST /v1/audio/speech"), "{head}");
    assert_eq!(body, json!({"model": "tts-1", "input": "你好", "voice": "alloy", "response_format": "wav"}));
}

/// 有私事的句子不发去云上合成：报错，不替成 <私事> 再念。没有私事的照常（这里连不上，报的是连不上）。
#[tokio::test]
async fn private_sentences_are_not_sent_out_to_synthesize() {
    std::env::set_var("QING_TEST_KEY5", "k");
    let mut cfg = qcore::config::Config::default();
    cfg.model.backends.push(qcore::config::BackendCfg {
        name: "voice".into(),
        backend: "openai".into(),
        base_url: "https://api.example.invalid/v1".into(),
        api_key_env: "QING_TEST_KEY5".into(),
        api_key_file: String::new(),
        model: "tts-1".into(),
        voice: String::new(),
    });
    cfg.model.roles.insert("speak".into(), qcore::config::Chain(vec!["voice".into()]));
    let svc = qcore::model::ModelService::new(&cfg, Arc::new(qcore::model::mock::MockModel), None);
    svc.mark_private(["朝阳区望京街 8 号".to_string()]);
    let err = svc.speak("user:dragon", "家在朝阳区望京街 8 号。", &mut |_: &[u8]| {}).await.unwrap_err();
    assert!(err.to_string().contains("private"), "{err}");
    let err = svc.speak("user:dragon", "明天晴。", &mut |_: &[u8]| {}).await.unwrap_err();
    assert!(!err.to_string().contains("private"), "{err}");
}

fn sse(events: &[Value]) -> String {
    events.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect::<String>() + "data: [DONE]\n\n"
}

/// 流式回答（ADR 0024）：请求带 stream，字一段段交出来，工具调用拼齐。
#[tokio::test]
async fn openai_stream_wire_format() {
    let body = sse(&[
        json!({ "choices": [{ "delta": { "content": "明天晴。" } }] }),
        json!({ "choices": [{ "delta": { "content": "记得带伞。" } }] }),
        json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "c1", "function": { "name": "light__set", "arguments": "{\"brightness\": 30}" } }] } }] }),
        json!({ "choices": [], "usage": { "prompt_tokens": 50, "completion_tokens": 12 } }),
    ]);
    let (url, seen) = fake_raw("text/event-stream", body).await;
    std::env::set_var("QING_TEST_STREAM_KEY", "k");
    let cfg = ModelCfg { backend: "openai".into(), base_url: url, api_key_env: "QING_TEST_STREAM_KEY".into(), model: "m".into(), ..ModelCfg::default() };
    let m = qcore::model::from_config(&cfg).unwrap();
    let mut pieces = vec![];
    let r = m.complete_stream(&[Message::User("天气".into())], &tools(), &mut |t: &str| pieces.push(t.to_string())).await.unwrap();
    assert_eq!(pieces, ["明天晴。", "记得带伞。"]);
    assert_eq!(r.tool_calls[0].name, "light.set");
    assert_eq!(r.usage.output, 12);
    let (path, req) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(path, "/chat/completions");
    assert_eq!(req["stream"], true);
}

#[tokio::test]
async fn anthropic_stream_wire_format() {
    let body = sse(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 10, "output_tokens": 1 } } }),
        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "好的。" } }),
        json!({ "type": "message_delta", "usage": { "output_tokens": 5 } }),
        json!({ "type": "message_stop" }),
    ]);
    let (url, seen) = fake_raw("text/event-stream", body).await;
    std::env::set_var("QING_TEST_STREAM_KEY", "k");
    let cfg = ModelCfg { backend: "anthropic".into(), base_url: url, api_key_env: "QING_TEST_STREAM_KEY".into(), model: "claude-x".into(), ..ModelCfg::default() };
    let m = qcore::model::from_config(&cfg).unwrap();
    let mut got = String::new();
    let r = m.complete_stream(&[Message::User("开灯".into())], &[], &mut |t: &str| got.push_str(t)).await.unwrap();
    assert_eq!(got, "好的。");
    assert_eq!((r.text.as_deref(), r.usage.output), (Some("好的。"), 5));
    assert_eq!(seen.lock().unwrap().clone().unwrap().1["stream"], true);
}

/// 后端不认 stream，一次给全一个 JSON：照样拿到回答，字交出去，不是空的一轮（2026-11-04 smoke 里假的 Claude 就这样）。
#[tokio::test]
async fn a_stream_answered_whole_still_counts() {
    std::env::set_var("QING_TEST_STREAM_KEY", "k");
    let whole = json!({ "content": [{ "type": "text", "text": "好的。" }, { "type": "tool_use", "id": "t1", "name": "light__set", "input": {} }] });
    let (url, _) = fake_raw("application/json", whole.to_string()).await;
    let cfg = ModelCfg { backend: "anthropic".into(), base_url: url, api_key_env: "QING_TEST_STREAM_KEY".into(), model: "claude-x".into(), ..ModelCfg::default() };
    let m = qcore::model::from_config(&cfg).unwrap();
    let mut got = String::new();
    let r = m.complete_stream(&[Message::User("开灯".into())], &[], &mut |t: &str| got.push_str(t)).await.unwrap();
    assert_eq!((got.as_str(), r.tool_calls[0].name.as_str()), ("好的。", "light.set"));

    let whole = json!({ "choices": [{ "message": { "content": "明天晴。" } }] });
    let (url, _) = fake_raw("application/json", whole.to_string()).await;
    let cfg = ModelCfg { backend: "openai".into(), base_url: url, api_key_env: "QING_TEST_STREAM_KEY".into(), model: "m".into(), ..ModelCfg::default() };
    let m = qcore::model::from_config(&cfg).unwrap();
    let mut got = String::new();
    let r = m.complete_stream(&[Message::User("天气".into())], &[], &mut |t: &str| got.push_str(t)).await.unwrap();
    assert_eq!((got.as_str(), r.text.as_deref()), ("明天晴。", Some("明天晴。")));
}

/// 连不上（端口没人听）算没网：大脑说「网断了」，流式不整段再问。对方回了看不懂的，不算没网。
#[tokio::test]
async fn a_closed_port_counts_as_unreachable() {
    std::env::set_var("QING_TEST_DOWN_KEY", "k");
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let cfg = ModelCfg { backend: "anthropic".into(), base_url: format!("http://{closed}"), api_key_env: "QING_TEST_DOWN_KEY".into(), model: "claude-x".into(), ..ModelCfg::default() };
    let e = qcore::model::from_config(&cfg).unwrap().complete(&[Message::User("开灯".into())], &[]).await.unwrap_err();
    assert!(qcore::model::unreachable(&e), "{e:#}");

    let (url, _) = fake_raw("application/json", "不是 JSON".into()).await;
    let cfg = ModelCfg { base_url: url, ..cfg };
    let e = qcore::model::from_config(&cfg).unwrap().complete(&[Message::User("开灯".into())], &[]).await.unwrap_err();
    assert!(!qcore::model::unreachable(&e), "{e:#}");
}
