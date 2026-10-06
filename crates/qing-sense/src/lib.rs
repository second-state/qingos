//! 感官：耳朵，和放声音的音箱。
//!
//! - [`ear`]：唤醒词 → 断句。喂 16 kHz 单声道的样本进去，吐事件出来。录音交给运行时，识别不在这里。
//! - [`wav`]：读写 WAV、重采样。测试和没有声卡的时候用。
//!
//! 唤醒词和断句在本机跑，模型是 sherpa-onnx 的，加起来几 MB。识别和合成由运行时的模型服务做（docs/adr/0004）。

pub mod alsa;
pub mod ear;
pub mod wav;

use std::path::{Path, PathBuf};

/// 模型目录里各个模型放哪。只有唤醒词和断句两个。
#[derive(Debug, Clone)]
pub struct Models {
    pub root: PathBuf,
}

impl Models {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Models {
            root: root.as_ref().to_path_buf(),
        }
    }
    pub fn kws(&self) -> PathBuf {
        self.root
            .join("sherpa-onnx-kws-zipformer-wenetspeech-3.3M-2024-01-01")
    }
    pub fn vad(&self) -> PathBuf {
        self.root.join("silero_vad.onnx")
    }
    pub fn check(&self) -> anyhow::Result<()> {
        for p in [self.kws(), self.vad()] {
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
