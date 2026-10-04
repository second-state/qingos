//! 感官：耳朵和嘴。
//!
//! - [`ear`]：唤醒词 → 断句 → 识别。喂 16 kHz 单声道的样本进去，吐事件出来。
//! - [`mouth`]：文字 → 声音。
//! - [`wav`]：读写 WAV、重采样。测试和没有声卡的时候用。
//!
//! 全在本机跑，音频一个字节都不出门。模型是 sherpa-onnx 的。

pub mod alsa;
pub mod ear;
pub mod mouth;
pub mod wav;

use std::path::{Path, PathBuf};

/// 模型目录里各个模型放哪。
#[derive(Debug, Clone)]
pub struct Models {
    pub root: PathBuf,
    /// 合成模型的目录名；空着就自动挑。
    pub tts_name: Option<String>,
}

impl Models {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Models {
            root: root.as_ref().to_path_buf(),
            tts_name: None,
        }
    }
    pub fn with_tts(mut self, name: Option<String>) -> Self {
        self.tts_name = name.filter(|n| !n.is_empty());
        self
    }
    pub fn kws(&self) -> PathBuf {
        self.root
            .join("sherpa-onnx-kws-zipformer-wenetspeech-3.3M-2024-01-01")
    }
    pub fn vad(&self) -> PathBuf {
        self.root.join("silero_vad.onnx")
    }
    pub fn asr(&self) -> PathBuf {
        self.root
            .join("sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17")
    }
    /// 合成模型：指定了就用指定的；否则有 MeloTTS 用 MeloTTS（自然得多，44.1 kHz，但慢），
    /// 没有退回 aishell3（8 kHz，快，慢机器和虚拟机用它）。
    pub fn tts(&self) -> PathBuf {
        if let Some(n) = &self.tts_name {
            return self.root.join(n);
        }
        let melo = self.root.join("vits-melo-tts-zh_en");
        if melo.exists() {
            melo
        } else {
            self.root.join("vits-icefall-zh-aishell3")
        }
    }
    pub fn check(&self) -> anyhow::Result<()> {
        for p in [self.kws(), self.vad(), self.asr(), self.tts()] {
            if !p.exists() {
                anyhow::bail!("缺模型：{}（跑 image/sherpa/models.sh）", p.display());
            }
        }
        Ok(())
    }
}

/// 耳朵用的采样率。
pub const SAMPLE_RATE: u32 = 16_000;

/// 交叉编到 aarch64 静态链接时，gcc-cross 的 libstdc++.a 带着 NLS，异常文案要 `gettext`，
/// 而链接顺序里没人给它。我们不翻译，原样返回就是。只在那个组合下存在，别处不碰。
#[cfg(all(target_arch = "aarch64", target_feature = "crt-static"))]
#[no_mangle]
pub extern "C" fn gettext(msgid: *const std::ffi::c_char) -> *const std::ffi::c_char {
    msgid
}
