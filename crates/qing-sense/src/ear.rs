//! 耳朵：唤醒词 → 断句 → 识别。
//!
//! 平时只跑唤醒词（3.3M 参数，很省）。听到名字之后开始断句，每段话送去识别；
//! 说完一句留一个追问窗口，窗口里不用再叫名字；窗口过了就回去只听名字。
//! 时间全按样本数算，不看表，这样喂文件和喂麦克风行为一样。

use crate::{Models, SAMPLE_RATE};
use anyhow::{anyhow, bail, Result};
use sherpa_rs::sense_voice::{SenseVoiceConfig, SenseVoiceRecognizer};
use sherpa_rs::silero_vad::{SileroVad, SileroVadConfig};
use std::ffi::{CStr, CString};

#[derive(Debug, Clone, PartialEq)]
pub enum EarEvent {
    /// 听到名字了。
    Wake(String),
    /// 听清了一句话。
    Heard(String),
    /// 追问窗口过了，回去只听名字。
    Sleep,
}

#[derive(Debug, Clone)]
pub struct EarConfig {
    /// 唤醒词，sherpa 的格式：`n ǐ h ǎo q íng @你好擎`，一行一个。
    pub keywords: Vec<String>,
    pub keyword_threshold: f32,
    /// 叫了名字之后最多等多久开口（秒）。
    pub listen_secs: f32,
    /// 说完一句之后追问窗口（秒）。
    pub follow_up_secs: f32,
    pub threads: i32,
}

impl Default for EarConfig {
    fn default() -> Self {
        EarConfig {
            keywords: vec!["n ǐ h ǎo q íng @你好擎".into()],
            keyword_threshold: 0.2,
            listen_secs: 6.0,
            follow_up_secs: 8.0,
            threads: 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// 只听名字。
    Idle,
    /// 名字之后：断句、识别。
    Listening,
}

pub struct Ear {
    kws: Kws,
    vad: SileroVad,
    asr: SenseVoiceRecognizer,
    cfg: EarConfig,
    state: State,
    /// 喂进来的样本总数，当钟用。
    clock: u64,
    /// 到这个样本数还没人说话就睡。
    deadline: u64,
    /// 听的时候留一份最近的音频：VAD 切出来的段会掉开头的辅音，补回去。
    recent: Vec<f32>,
    /// 嘴正在说话。
    speaking: bool,
    _keywords_file: tempfile::TempPath,
}

/// 每段话往前补多少（秒）。
const PRE_ROLL_SECS: f32 = 0.3;
/// 最多留多少秒最近的音频。
const RECENT_SECS: f32 = 40.0;

impl Ear {
    pub fn new(models: &Models, cfg: EarConfig) -> Result<Self> {
        let kws_dir = models.kws();
        let keywords_file = tempfile::write(cfg.keywords.join("\n") + "\n")?;
        let kws = Kws::new(
            &kws_dir.join("encoder-epoch-12-avg-2-chunk-16-left-64.onnx"),
            &kws_dir.join("decoder-epoch-12-avg-2-chunk-16-left-64.onnx"),
            &kws_dir.join("joiner-epoch-12-avg-2-chunk-16-left-64.onnx"),
            &kws_dir.join("tokens.txt"),
            keywords_file.as_ref(),
            cfg.keyword_threshold,
            cfg.threads,
        )?;
        let vad = SileroVad::new(
            SileroVadConfig {
                model: models.vad().to_string_lossy().to_string(),
                min_silence_duration: 0.5,
                min_speech_duration: 0.25,
                max_speech_duration: 15.0,
                threshold: std::env::var("QING_VAD_THRESHOLD")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.5),
                sample_rate: SAMPLE_RATE,
                window_size: 512,
                provider: Some("cpu".into()),
                num_threads: Some(1),
                debug: false,
            },
            30.0,
        )
        .map_err(|e| anyhow!("VAD 起不来：{e}"))?;
        let asr_dir = models.asr();
        let asr = SenseVoiceRecognizer::new(SenseVoiceConfig {
            model: asr_dir
                .join("model.int8.onnx")
                .to_string_lossy()
                .to_string(),
            tokens: asr_dir.join("tokens.txt").to_string_lossy().to_string(),
            language: "zh".into(),
            use_itn: true,
            provider: Some("cpu".into()),
            num_threads: Some(cfg.threads),
            debug: false,
        })
        .map_err(|e| anyhow!("识别模型起不来：{e}"))?;
        Ok(Ear {
            kws,
            vad,
            asr,
            cfg,
            state: State::Idle,
            clock: 0,
            deadline: 0,
            recent: Vec::new(),
            speaking: false,
            _keywords_file: keywords_file,
        })
    }

    pub fn is_listening(&self) -> bool {
        self.state == State::Listening
    }

    /// 嘴在说话的时候：只听唤醒词，不断句、不识别（没有回声消除，别听自己）。
    pub fn set_speaking(&mut self, speaking: bool) {
        self.speaking = speaking;
    }

    /// 不断句，整段直接识别。调试和测试用。
    pub fn transcribe(&mut self, samples: &[f32]) -> String {
        self.asr
            .transcribe(SAMPLE_RATE, samples)
            .text
            .trim()
            .to_string()
    }

    /// 像被叫了名字一样开始听（按键说话用）。
    pub fn wake(&mut self) {
        self.enter_listening();
    }

    /// 喂一段 16 kHz 单声道样本。
    pub fn push(&mut self, samples: &[f32]) -> Vec<EarEvent> {
        let mut out = Vec::new();
        self.clock += samples.len() as u64;
        match self.state {
            State::Idle => {
                if let Some(kw) = self.kws.push(samples) {
                    out.push(EarEvent::Wake(kw));
                    self.enter_listening();
                }
            }
            State::Listening if self.speaking => {
                // 自己在说话：只看有没有人叫名字来打断。
                if let Some(kw) = self.kws.push(samples) {
                    out.push(EarEvent::Wake(kw));
                    self.enter_listening();
                }
            }
            State::Listening => {
                self.remember(samples);
                self.vad.accept_waveform(samples.to_vec());
                while !self.vad.is_empty() {
                    let seg = self.vad.front();
                    self.vad.pop();
                    let audio = self.with_pre_roll(&seg.samples);
                    let r = self.asr.transcribe(SAMPLE_RATE, &audio);
                    let text = r.text.trim().to_string();
                    if !text.is_empty() {
                        out.push(EarEvent::Heard(text));
                    }
                    self.deadline = self.clock + secs(self.cfg.follow_up_secs);
                }
                if self.clock >= self.deadline && !self.vad.is_speech() {
                    self.state = State::Idle;
                    self.vad.clear();
                    out.push(EarEvent::Sleep);
                }
            }
        }
        out
    }

    /// 没有更多音频了：把 VAD 里剩下的半句话冲出来。
    pub fn flush(&mut self) -> Vec<EarEvent> {
        let mut out = Vec::new();
        if std::env::var_os("QING_SENSE_DEBUG").is_some() {
            eprintln!(
                "[ear] 喂了 {} 个样本，唤醒词解码 {} 次，状态 {:?}",
                self.clock, self.kws.decodes, self.state
            );
        }
        if self.state == State::Listening {
            self.vad.flush();
            while !self.vad.is_empty() {
                let seg = self.vad.front();
                self.vad.pop();
                let audio = self.with_pre_roll(&seg.samples);
                let text = self
                    .asr
                    .transcribe(SAMPLE_RATE, &audio)
                    .text
                    .trim()
                    .to_string();
                if !text.is_empty() {
                    out.push(EarEvent::Heard(text));
                }
            }
        }
        out
    }

    fn enter_listening(&mut self) {
        self.state = State::Listening;
        self.vad.clear();
        self.kws.reset();
        self.recent.clear();
        self.deadline = self.clock + secs(self.cfg.listen_secs);
    }

    fn remember(&mut self, samples: &[f32]) {
        self.recent.extend_from_slice(samples);
        let cap = secs(RECENT_SECS) as usize;
        if self.recent.len() > cap {
            let drop = self.recent.len() - cap / 2;
            self.recent.drain(..drop);
        }
    }

    /// 在最近的音频里找到这段话，把它前面 0.3 秒接回去。找不到就原样返回。
    fn with_pre_roll(&self, seg: &[f32]) -> Vec<f32> {
        let needle = &seg[..seg.len().min(64)];
        if needle.len() < 16 {
            return seg.to_vec();
        }
        let Some(at) = self.recent.windows(needle.len()).rposition(|w| w == needle) else {
            return seg.to_vec();
        };
        let pre = secs(PRE_ROLL_SECS) as usize;
        let from = at.saturating_sub(pre);
        let mut out = self.recent[from..at].to_vec();
        out.extend_from_slice(seg);
        out
    }
}

fn secs(s: f32) -> u64 {
    (s * SAMPLE_RATE as f32) as u64
}

/// 唤醒词：直接用 sherpa 的 C 接口，流式喂，不收尾，命中就重置。
struct Kws {
    spotter: *const sherpa_rs_sys::SherpaOnnxKeywordSpotter,
    stream: *const sherpa_rs_sys::SherpaOnnxOnlineStream,
    /// 解码过多少次，调试用。
    decodes: u64,
}

impl Kws {
    fn new(
        encoder: &std::path::Path,
        decoder: &std::path::Path,
        joiner: &std::path::Path,
        tokens: &std::path::Path,
        keywords: &std::path::Path,
        threshold: f32,
        threads: i32,
    ) -> Result<Self> {
        let c = |p: &std::path::Path| CString::new(p.to_string_lossy().as_bytes()).unwrap();
        let (encoder, decoder, joiner, tokens, keywords) =
            (c(encoder), c(decoder), c(joiner), c(tokens), c(keywords));
        let provider = CString::new("cpu").unwrap();
        // SAFETY: 全零的配置结构体是合法的起点，下面逐字段填；指针在本函数内有效，
        // sherpa 在 Create 时就把内容拷走了。
        let (spotter, stream) = unsafe {
            let mut cfg: sherpa_rs_sys::SherpaOnnxKeywordSpotterConfig = std::mem::zeroed();
            cfg.feat_config.sample_rate = SAMPLE_RATE as i32;
            cfg.feat_config.feature_dim = 80;
            cfg.model_config.transducer.encoder = encoder.as_ptr();
            cfg.model_config.transducer.decoder = decoder.as_ptr();
            cfg.model_config.transducer.joiner = joiner.as_ptr();
            cfg.model_config.tokens = tokens.as_ptr();
            cfg.model_config.num_threads = threads;
            cfg.model_config.provider = provider.as_ptr();
            cfg.keywords_file = keywords.as_ptr();
            cfg.max_active_paths = 4;
            cfg.keywords_score = 1.0;
            cfg.keywords_threshold = threshold;
            cfg.num_trailing_blanks = 1;
            cfg.model_config.debug = std::env::var_os("QING_SENSE_DEBUG").is_some() as i32;
            let spotter = sherpa_rs_sys::SherpaOnnxCreateKeywordSpotter(&cfg);
            if spotter.is_null() {
                bail!("唤醒词模型起不来");
            }
            let stream = sherpa_rs_sys::SherpaOnnxCreateKeywordStream(spotter);
            if stream.is_null() {
                bail!("唤醒词流起不来");
            }
            (spotter, stream)
        };
        Ok(Kws {
            spotter,
            stream,
            decodes: 0,
        })
    }

    fn push(&mut self, samples: &[f32]) -> Option<String> {
        // SAFETY: spotter 和 stream 由 new 创建、drop 释放，中间一直有效。
        unsafe {
            sherpa_rs_sys::SherpaOnnxOnlineStreamAcceptWaveform(
                self.stream,
                SAMPLE_RATE as i32,
                samples.as_ptr(),
                samples.len() as i32,
            );
            while sherpa_rs_sys::SherpaOnnxIsKeywordStreamReady(self.spotter, self.stream) == 1 {
                sherpa_rs_sys::SherpaOnnxDecodeKeywordStream(self.spotter, self.stream);
                self.decodes += 1;
                let r = sherpa_rs_sys::SherpaOnnxGetKeywordResult(self.spotter, self.stream);
                if r.is_null() {
                    continue;
                }
                if std::env::var_os("QING_SENSE_DEBUG").is_some() && !(*r).json.is_null() {
                    eprintln!("[kws] {}", CStr::from_ptr((*r).json).to_string_lossy());
                }
                let kw = if (*r).keyword.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr((*r).keyword).to_string_lossy().to_string()
                };
                sherpa_rs_sys::SherpaOnnxDestroyKeywordResult(r);
                if !kw.is_empty() {
                    sherpa_rs_sys::SherpaOnnxResetKeywordStream(self.spotter, self.stream);
                    return Some(kw);
                }
            }
        }
        None
    }

    fn reset(&mut self) {
        // SAFETY: 同上。
        unsafe { sherpa_rs_sys::SherpaOnnxResetKeywordStream(self.spotter, self.stream) }
    }
}

impl Drop for Kws {
    fn drop(&mut self) {
        // SAFETY: 只释放一次，释放后不再用。
        unsafe {
            sherpa_rs_sys::SherpaOnnxDestroyOnlineStream(self.stream);
            sherpa_rs_sys::SherpaOnnxDestroyKeywordSpotter(self.spotter);
        }
    }
}

// SAFETY: sherpa 的对象不跨线程共享；我们只在一个线程里用它。
unsafe impl Send for Kws {}

/// 写一个临时文件（关键词列表），进程退出时删掉。不想为这个拉一个 crate。
mod tempfile {
    use std::path::{Path, PathBuf};

    pub struct TempPath(PathBuf);
    impl AsRef<Path> for TempPath {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempPath {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    pub fn write(content: String) -> std::io::Result<TempPath> {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("qing-keywords-{}.txt", std::process::id()));
        std::fs::write(&path, content)?;
        Ok(TempPath(path))
    }
}
