//! 阿里云百炼的实时接口（ADR 0024）：一条 WebSocket，识别边听边认，合成边收边放。
//! 识别用 `qwen3-asr-flash-realtime` 这类，合成用 `qwen3-tts-flash-realtime` 这类：型号里有 `tts` 的是合成。
//! 地址写到 `.../api-ws/v1/realtime` 为止，型号加在后面。key 放 `Authorization` 头。
//!
//! 识别不用后端的断句（`turn_detection` 为空）：什么时候说完由音频进程定，说完了发 `commit`。
//! 合成用 `commit` 模式：一句一次 `append` 加一次 `commit`，系统自己切句（runtime 的 `sentences`）。
//! 合成的连接用完放回去，下一句接着用，省掉建连接的时间（小智也是一直连着）。空了太久的不用。

use crate::said::{both, Explain};
use super::{Message, Model, ModelReply};
use crate::config::ModelCfg;
use crate::types::ToolSpec;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use qnet::ws::Ws;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Frame;

/// 连不上算失败的时间。
const CONNECT: Duration = Duration::from_secs(5);
/// 一次等后端回话最长多久。
const REPLY: Duration = Duration::from_secs(15);
/// 放回去的连接空了多久就不用了：后端会断空着的连接。
const IDLE: Duration = Duration::from_secs(60);
/// 合成回的声音：16 位单声道，24 kHz（接口只给这个）。
const TTS_RATE: u32 = 24_000;
/// 识别要的声音：16 位单声道，16 kHz，和音频进程录的一样。
const ASR_RATE: u32 = 16_000;
/// 识别时一块发多少：100 ms。
const ASR_CHUNK: usize = ASR_RATE as usize / 10 * 2;

pub struct RealtimeModel {
    url: String,
    api_key: String,
    model: String,
    voice: String,
    /// 空着的连接：合成的已经设好音色，识别的只连上了。
    idle: Mutex<Vec<(Ws, Instant)>>,
}

impl RealtimeModel {
    pub fn new(cfg: &ModelCfg) -> Result<Self> {
        let base = cfg.base_url.trim_end_matches('/');
        if !base.starts_with("wss://") && !base.starts_with("ws://") {
            bail!(both("the address of the Bailian realtime interface must be wss:// (for example wss://dashscope-intl.aliyuncs.com/api-ws/v1/realtime)", "百炼实时接口的地址要是 wss://（比如 wss://dashscope-intl.aliyuncs.com/api-ws/v1/realtime）"));
        }
        Ok(RealtimeModel {
            url: format!("{base}?model={}", cfg.model),
            api_key: cfg.api_key()?,
            model: cfg.model.clone(),
            voice: if cfg.voice.is_empty() { "Cherry".into() } else { cfg.voice.clone() },
            idle: Mutex::new(Vec::new()),
        })
    }

    fn speaks(&self) -> bool {
        self.model.contains("tts")
    }

    /// 拿一条空着的连接；没有就新连一条。合成的连上就设好音色。
    async fn take(&self) -> Result<(Ws, bool)> {
        let reused = {
            let mut idle = self.idle.lock().unwrap();
            idle.retain(|(_, t)| t.elapsed() < IDLE);
            idle.pop().map(|(ws, _)| ws)
        };
        if let Some(ws) = reused {
            return Ok((ws, true));
        }
        let mut ws = qnet::ws::connect(&self.url, &self.api_key, CONNECT).await.said(|| both("cannot connect to Bailian", "连不上百炼"))?;
        wait_for(&mut ws, "session.created").await?;
        if self.speaks() {
            send(
                &mut ws,
                json!({ "type": "session.update", "session": {
                    "mode": "commit", "voice": self.voice, "response_format": "pcm", "sample_rate": TTS_RATE,
                }}),
            )
            .await?;
            wait_for(&mut ws, "session.updated").await?;
        }
        Ok((ws, false))
    }

    fn put_back(&self, ws: Ws) {
        self.idle.lock().unwrap().push((ws, Instant::now()));
    }

    /// 一句话合成一次。WAV 头先发（长度填占位的最大值，runtime 的 `WavPieces` 不信它），再一块一块发声音。
    async fn say_once(&self, ws: &mut Ws, text: &str, out: &mut (dyn for<'b> FnMut(&'b [u8]) + Send), sent: &mut bool) -> Result<()> {
        send(ws, json!({ "type": "input_text_buffer.append", "text": text })).await?;
        send(ws, json!({ "type": "input_text_buffer.commit" })).await?;
        loop {
            let v = next(ws).await?;
            match v["type"].as_str().unwrap_or("") {
                "response.audio.delta" => {
                    let pcm = v["delta"].as_str().and_then(crate::card::base64_decode).context("cannot decode the synthesized sound")?;
                    if !*sent {
                        out(&wav_head(TTS_RATE));
                        *sent = true;
                    }
                    out(&pcm);
                }
                "response.done" => return Ok(()),
                "error" => bail!(both(format!("Bailian speech synthesis error: {}", brief(&v["error"])), format!("百炼合成报错：{}", brief(&v["error"])))),
                _ => {}
            }
        }
    }

    /// 识别一次：先设好（不用后端断句），声音一块一块发，管子关了就 `commit`，等认出来的字。
    async fn hear_once(&self, ws: &mut Ws, audio: &mut mpsc::Receiver<Vec<u8>>, language: &str) -> Result<String> {
        let mut transcription = json!({});
        if !language.is_empty() {
            transcription["language"] = language.into();
        }
        send(
            ws,
            json!({ "type": "session.update", "session": {
                "input_audio_format": "pcm", "sample_rate": ASR_RATE,
                "input_audio_transcription": transcription, "turn_detection": null,
            }}),
        )
        .await?;
        let mut any = false;
        while let Some(pcm) = audio.recv().await {
            for chunk in pcm.chunks(ASR_CHUNK) {
                any = true;
                send(ws, json!({ "type": "input_audio_buffer.append", "audio": crate::card::base64_encode(chunk) })).await?;
            }
        }
        if !any {
            return Ok(String::new());
        }
        send(ws, json!({ "type": "input_audio_buffer.commit" })).await?;
        loop {
            let v = next(ws).await?;
            match v["type"].as_str().unwrap_or("") {
                "conversation.item.input_audio_transcription.completed" => {
                    return Ok(v["transcript"].as_str().unwrap_or("").trim().to_string());
                }
                "conversation.item.input_audio_transcription.failed" => bail!(both(format!("Bailian could not recognize the speech: {}", brief(&v["error"])), format!("百炼没认出来：{}", brief(&v["error"])))),
                "error" => bail!(both(format!("Bailian speech recognition error: {}", brief(&v["error"])), format!("百炼识别报错：{}", brief(&v["error"])))),
                _ => {}
            }
        }
    }
}

#[async_trait]
impl Model for RealtimeModel {
    fn name(&self) -> String {
        format!("realtime:{}", self.model)
    }

    async fn complete(&self, _messages: &[Message], _tools: &[ToolSpec]) -> Result<ModelReply> {
        bail!(both(format!("{} only recognizes and synthesizes speech, it cannot answer", self.name()), format!("{} 只做识别、合成，不会回答", self.name())))
    }

    fn streams(&self) -> bool {
        !self.speaks()
    }

    async fn transcribe(&self, wav: &std::path::Path, language: &str) -> Result<String> {
        let bytes = std::fs::read(wav).with_context(|| format!("cannot read the recording {}", wav.display()))?;
        let pcm = pcm_of(&bytes, ASR_RATE)?;
        let (tx, rx) = mpsc::channel(1);
        tx.send(pcm).await.ok();
        drop(tx);
        self.transcribe_stream(rx, language).await
    }

    async fn transcribe_stream(&self, mut audio: mpsc::Receiver<Vec<u8>>, language: &str) -> Result<String> {
        if self.speaks() {
            bail!(both(format!("{} is a speech synthesis model, it cannot recognize speech", self.name()), format!("{} 是合成的型号，不会识别", self.name())));
        }
        let (mut ws, _) = self.take().await?;
        let r = tokio::time::timeout(Duration::from_secs(120), self.hear_once(&mut ws, &mut audio, language))
            .await
            .map_err(|_| anyhow!(both("the speech recognition did not finish in two minutes", "识别两分钟没完")))?;
        // 一条连接只认一句：识别的会话设一次就定了，不放回去。
        let _ = send(&mut ws, json!({ "type": "session.finish" })).await;
        let _ = ws.close(None).await;
        r
    }

    async fn synthesize(&self, text: &str, out: &mut (dyn for<'b> FnMut(&'b [u8]) + Send)) -> Result<()> {
        if !self.speaks() {
            bail!(both(format!("{} is a speech recognition model, it cannot synthesize speech", self.name()), format!("{} 是识别的型号，不会合成", self.name())));
        }
        let mut sent = false;
        // 放回去的连接可能已经被后端断了：还没出声就换一条新的再试一次。
        for _ in 0..2 {
            let (mut ws, reused) = self.take().await?;
            match self.say_once(&mut ws, text, out, &mut sent).await {
                Ok(()) => {
                    self.put_back(ws);
                    return Ok(());
                }
                Err(e) if reused && !sent => eprintln!("[model] the idle Bailian connection closed, connecting again: {e:#}"),
                Err(e) => return Err(e),
            }
        }
        bail!(both("Bailian speech synthesis failed two times", "百炼合成连了两次都不成"))
    }

    /// 先连上一条放着。识别的下一句、合成的下一句都直接用它。
    async fn warm(&self) {
        if !self.idle.lock().unwrap().is_empty() {
            return;
        }
        match self.take().await {
            Ok((ws, _)) => self.put_back(ws),
            Err(e) => eprintln!("[model] cannot connect to Bailian in advance: {e:#}"),
        }
    }
}

async fn send(ws: &mut Ws, v: Value) -> Result<()> {
    ws.send(Frame::text(v.to_string())).await.said(|| both("cannot send", "发不出去"))
}

/// 下一条后端发来的 JSON。连接断了、等太久都是错。
async fn next(ws: &mut Ws) -> Result<Value> {
    loop {
        let frame = tokio::time::timeout(REPLY, ws.next())
            .await
            .map_err(|_| anyhow!(both(format!("no reply from Bailian in {REPLY:?}"), format!("百炼 {REPLY:?} 没回话"))))?
            .ok_or_else(|| anyhow!(both("Bailian disconnected", "百炼断开了")))?
            .said(|| both("error on the Bailian connection", "百炼的连接出错"))?;
        match frame {
            Frame::Text(t) => return serde_json::from_str(&t).said(|| both("Bailian did not return JSON", "百炼回的不是 JSON")),
            Frame::Close(_) => bail!(both("Bailian disconnected", "百炼断开了")),
            _ => {}
        }
    }
}

async fn wait_for(ws: &mut Ws, kind: &str) -> Result<()> {
    loop {
        let v = next(ws).await?;
        match v["type"].as_str().unwrap_or("") {
            t if t == kind => return Ok(()),
            "error" => bail!(both(format!("Bailian error: {}", brief(&v["error"])), format!("百炼报错：{}", brief(&v["error"])))),
            _ => {}
        }
    }
}

/// 错误里只留代码和说明，最多 200 字。
fn brief(e: &Value) -> String {
    let s = format!("{} {}", e["code"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or(""));
    s.trim().chars().take(200).collect()
}

/// 边收边放的 WAV 头：16 位单声道，长度填占位的最大值。
fn wav_head(rate: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&u32::MAX.to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&rate.to_le_bytes());
    h.extend_from_slice(&(rate * 2).to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&(u32::MAX - 36).to_le_bytes());
    h
}

/// WAV 文件里的声音：要 16 位单声道、给定的采样率。音频进程录的就是这样。
fn pcm_of(wav: &[u8], rate: u32) -> Result<Vec<u8>> {
    if wav.len() < 12 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        bail!("the recording is not WAV");
    }
    let mut i = 12;
    let mut ok = false;
    while i + 8 <= wav.len() {
        let n = u32::from_le_bytes(wav[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = &wav[i + 8..(i + 8 + n).min(wav.len())];
        match &wav[i..i + 4] {
            b"fmt " if body.len() >= 16 => {
                let channels = u16::from_le_bytes([body[2], body[3]]);
                let r = u32::from_le_bytes(body[4..8].try_into().unwrap());
                let bits = u16::from_le_bytes([body[14], body[15]]);
                if channels != 1 || r != rate || bits != 16 {
                    bail!("the recording has {channels} channels, {r} Hz, {bits} bits. It must be mono, {rate} Hz, 16 bits");
                }
                ok = true;
            }
            b"data" if ok => return Ok(body.to_vec()),
            _ => {}
        }
        i += 8 + n + (n & 1);
    }
    bail!("no sound in the recording")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// 假的百炼：照文档里的事件回。识别：收到 commit 回「开灯」。合成：一句回两块声音。
    async fn fake() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = conns.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                    let say = |v: Value| Frame::text(v.to_string());
                    ws.send(say(json!({ "type": "session.created" }))).await.unwrap();
                    let mut audio = 0usize;
                    while let Some(Ok(Frame::Text(t))) = ws.next().await {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        match v["type"].as_str().unwrap() {
                            "session.update" => ws.send(say(json!({ "type": "session.updated" }))).await.unwrap(),
                            "input_audio_buffer.append" => audio += crate::card::base64_decode(v["audio"].as_str().unwrap()).unwrap().len(),
                            "input_audio_buffer.commit" => {
                                let text = if audio > 0 { "开灯" } else { "" };
                                ws.send(say(json!({ "type": "conversation.item.input_audio_transcription.text", "text": "", "stash": "开" }))).await.unwrap();
                                ws.send(say(json!({ "type": "conversation.item.input_audio_transcription.completed", "transcript": text }))).await.unwrap();
                            }
                            "input_text_buffer.commit" => {
                                for _ in 0..2 {
                                    let pcm = crate::card::base64_encode(&[1u8, 0, 2, 0]);
                                    ws.send(say(json!({ "type": "response.audio.delta", "delta": pcm }))).await.unwrap();
                                }
                                ws.send(say(json!({ "type": "response.done" }))).await.unwrap();
                            }
                            "session.finish" => {
                                ws.send(say(json!({ "type": "session.finished" }))).await.unwrap();
                                break;
                            }
                            _ => {}
                        }
                    }
                });
            }
        });
        (format!("ws://{addr}/api-ws/v1/realtime"), conns)
    }

    fn model(url: &str, model: &str) -> RealtimeModel {
        std::env::set_var("QING_TEST_REALTIME_KEY", "k");
        let cfg = ModelCfg {
            backend: "realtime".into(),
            base_url: url.into(),
            api_key_env: "QING_TEST_REALTIME_KEY".into(),
            model: model.into(),
            ..ModelCfg::default()
        };
        RealtimeModel::new(&cfg).unwrap()
    }

    #[tokio::test]
    async fn hears_streamed_audio_after_commit() {
        let (url, _) = fake().await;
        let m = model(&url, "qwen3-asr-flash-realtime");
        assert!(m.streams());
        let (tx, rx) = mpsc::channel(8);
        tx.send(vec![0u8; 6400]).await.unwrap();
        tx.send(vec![0u8; 3200]).await.unwrap();
        drop(tx);
        assert_eq!(m.transcribe_stream(rx, "zh").await.unwrap(), "开灯");
    }

    #[tokio::test]
    async fn hears_a_wav_file() {
        let (url, _) = fake().await;
        let m = model(&url, "qwen3-asr-flash-realtime");
        let mut wav = wav_head(ASR_RATE);
        wav.extend_from_slice(&[0u8; 3200]);
        let path = std::env::temp_dir().join(format!("qing-realtime-{}.wav", std::process::id()));
        std::fs::write(&path, &wav).unwrap();
        assert_eq!(m.transcribe(&path, "zh").await.unwrap(), "开灯");
        let _ = std::fs::remove_file(&path);
    }

    /// 合成：先 WAV 头，再两块声音；第二句用同一条连接。
    #[tokio::test]
    async fn speaks_and_reuses_the_connection() {
        let (url, conns) = fake().await;
        let m = model(&url, "qwen3-tts-flash-realtime");
        assert!(!m.streams());
        for _ in 0..2 {
            let mut got = Vec::new();
            m.synthesize("好的。", &mut |b: &[u8]| got.extend_from_slice(b)).await.unwrap();
            assert_eq!(&got[..4], b"RIFF");
            assert_eq!(&got[44..], &[1, 0, 2, 0, 1, 0, 2, 0]);
        }
        assert_eq!(conns.load(std::sync::atomic::Ordering::Relaxed), 1, "第二句该接着用第一条连接");
    }

    #[test]
    fn wav_must_be_16k_mono_16bit() {
        let mut wav = wav_head(TTS_RATE);
        wav.extend_from_slice(&[0u8; 4]);
        assert!(pcm_of(&wav, ASR_RATE).is_err());
        let mut wav = wav_head(ASR_RATE);
        wav.truncate(44);
        // 占位的长度比文件长：取到文件末尾。
        wav.extend_from_slice(&[7u8; 4]);
        assert_eq!(pcm_of(&wav, ASR_RATE).unwrap(), vec![7u8; 4]);
    }
}
