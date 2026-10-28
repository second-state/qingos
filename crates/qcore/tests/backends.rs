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
        let out = reply.to_string();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            out.len(),
            out
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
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
        backend: "anthropic".into(),
        base_url: url,
        api_key_env: "QING_TEST_KEY".into(),
        api_key_file: "/nonexistent".into(),
        model: "claude-haiku-4-5-20251001".into(),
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
        backend: "openai".into(),
        base_url: format!("{url}/v1"),
        api_key_env: "QING_TEST_KEY2".into(),
        api_key_file: "/nonexistent".into(),
        model: "gpt-4o-mini".into(),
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
    assert!(err.to_string().contains("私事"), "{err}");
    let err = svc.speak("user:dragon", "明天晴。", &mut |_: &[u8]| {}).await.unwrap_err();
    assert!(!err.to_string().contains("私事"), "{err}");
}
