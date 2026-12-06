//! 音频进程：声卡的驱动。耳朵按键之后断句，音箱放运行时给的声音。
//!
//! - [`ear`]：按键 → 断句。喂 16 kHz 单声道的样本进去，吐录音出来。识别不在这里。
//! - [`clip`]：给 app 录的一段话，不断句（docs/adr/0018）。
//! - [`call`]：通话，对方的声音排着放，麦克风的声音消掉回声（docs/adr/0019）。
//! - [`barge`]：插话，设备说话时消掉回声，听人开口没有（ADR 0024）。
//! - [`alsa`]：声卡，直接走内核的 ioctl。
//! - [`wav`]：读写 WAV、重采样。测试和没有声卡的时候用。
//! - [`wake`]：唤醒词，在本机认（docs/adr/0071）。
//!
//! 纯 Rust，没有模型。识别和合成由运行时的模型服务做（docs/adr/0004）。唤醒词去掉了（docs/adr/0007）。

pub mod alsa;
pub mod barge;
pub mod call;
pub mod clip;
pub mod ear;
pub mod wake;
pub mod wav;

/// 耳朵用的采样率。
pub const SAMPLE_RATE: u32 = 16_000;
