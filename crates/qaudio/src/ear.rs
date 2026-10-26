//! 耳朵：按键之后断句。
//!
//! 平时不听。人按了说话键（运行时发 `wake`）才开始听：按音量找出一句话的起止，把这段录音交出去。
//! 说完一句留一个追问窗口，窗口里不用再按键；窗口过了就回去不听。
//! 断句只看音量：连续响过一小段算开口，连续安静过一小段算说完。没有模型，纯 Rust。
//! 时间全按样本数算，不看表，这样喂文件和喂麦克风行为一样。

use crate::SAMPLE_RATE;
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq)]
pub enum EarEvent {
    /// 切出了一句话的录音（16 kHz 单声道）。识别交给运行时。
    Recorded(Vec<f32>),
    /// 追问窗口过了，回去不听。
    Sleep,
}

#[derive(Debug, Clone)]
pub struct EarConfig {
    /// 按键之后最多等多久开口（秒）。
    pub listen_secs: f32,
    /// 说完一句之后追问窗口（秒）。
    pub follow_up_secs: f32,
    /// 多响算有人说话（RMS，满刻度是 1.0）。环境变量 `QING_VAD_THRESHOLD` 能改。
    pub threshold: f32,
    /// 连续响多久算开口（秒）。
    pub min_speech_secs: f32,
    /// 连续安静多久算说完（秒）。
    pub min_silence_secs: f32,
    /// 一句话最长多久，到了就切（秒）。
    pub max_speech_secs: f32,
}

impl Default for EarConfig {
    fn default() -> Self {
        EarConfig {
            listen_secs: 6.0,
            follow_up_secs: 8.0,
            threshold: std::env::var("QING_VAD_THRESHOLD")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.02),
            min_speech_secs: 0.25,
            min_silence_secs: 0.5,
            max_speech_secs: 15.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// 不听。
    Idle,
    /// 按键之后：断句。
    Listening,
}

pub struct Ear {
    cfg: EarConfig,
    state: State,
    /// 喂进来的样本总数，当钟用。
    clock: u64,
    /// 到这个样本数还没人说话就睡。
    deadline: u64,
    /// 嘴正在说话。
    speaking: bool,
    /// 开口前的最近一小段：切出来的话会掉开头的辅音，补回去。
    pre_roll: VecDeque<f32>,
    /// 正在录的这句话；空着就是还没开口。
    seg: Vec<f32>,
    /// 连续响了多少样本（还没开口时）。
    loud_run: u64,
    /// 连续安静了多少样本（开口之后）。
    quiet_run: u64,
    /// 这次听的时候最大的样本、最响的一帧（RMS）：没听到人说话时看麦克风是没信号还是太小。
    peak: f32,
    loudest: f32,
}

/// 每段话往前补多少（秒）。
const PRE_ROLL_SECS: f32 = 0.3;
/// 判断音量用的一帧（20 ms）。
const FRAME: usize = (SAMPLE_RATE / 50) as usize;

impl Ear {
    pub fn new(cfg: EarConfig) -> Self {
        Ear {
            cfg,
            state: State::Idle,
            clock: 0,
            deadline: 0,
            speaking: false,
            pre_roll: VecDeque::new(),
            seg: Vec::new(),
            loud_run: 0,
            quiet_run: 0,
            peak: 0.0,
            loudest: 0.0,
        }
    }

    /// 这次听的时候麦克风有多响：(最大的样本, 最响的一帧的 RMS)，满刻度是 1.0。按键开始听时清零。
    pub fn level(&self) -> (f32, f32) {
        (self.peak, self.loudest)
    }

    pub fn is_listening(&self) -> bool {
        self.state == State::Listening
    }

    /// 嘴在说话的时候不断句（没有回声消除，别听自己）。
    pub fn set_speaking(&mut self, speaking: bool) {
        if speaking && !self.speaking {
            self.reset_detector();
        }
        self.speaking = speaking;
    }

    /// 按键说话：开始听。
    pub fn wake(&mut self) {
        self.state = State::Listening;
        self.reset_detector();
        self.deadline = self.clock + secs(self.cfg.listen_secs);
        self.peak = 0.0;
        self.loudest = 0.0;
    }

    /// 人说完了（点了「说完了」）：正在录的这句现在交出去，接着是追问窗口，和自己停下一样。
    /// 手里没有正在录的话（那句已经自己断出去了，或者根本没说）：人说的是「不说了」，这次听就结束。
    pub fn done(&mut self) -> Vec<EarEvent> {
        let mut out = Vec::new();
        if self.state == State::Listening && self.seg.len() as u64 > secs(self.cfg.min_speech_secs) {
            out.push(EarEvent::Recorded(std::mem::take(&mut self.seg)));
            self.deadline = self.clock + secs(self.cfg.follow_up_secs);
        } else if self.state == State::Listening {
            self.state = State::Idle;
            out.push(EarEvent::Sleep);
        }
        self.reset_detector();
        out
    }

    /// 不听了：录了一半的不要。
    pub fn sleep(&mut self) {
        self.state = State::Idle;
        self.reset_detector();
    }

    /// 喂一段 16 kHz 单声道样本。
    pub fn push(&mut self, samples: &[f32]) -> Vec<EarEvent> {
        let mut out = Vec::new();
        self.clock += samples.len() as u64;
        if self.state == State::Idle {
            return out;
        }
        if self.speaking {
            return out;
        }
        for frame in samples.chunks(FRAME) {
            let r = rms(frame);
            self.loudest = self.loudest.max(r);
            self.peak = frame.iter().fold(self.peak, |m, s| m.max(s.abs()));
            let loud = r >= self.cfg.threshold;
            if self.seg.is_empty() {
                // 还没开口。
                self.pre_roll.extend(frame.iter().copied());
                let cap = secs(PRE_ROLL_SECS) as usize + secs(self.cfg.min_speech_secs) as usize;
                while self.pre_roll.len() > cap {
                    self.pre_roll.pop_front();
                }
                self.loud_run = if loud { self.loud_run + frame.len() as u64 } else { 0 };
                if self.loud_run >= secs(self.cfg.min_speech_secs) {
                    self.seg = self.pre_roll.drain(..).collect();
                    self.quiet_run = 0;
                }
            } else {
                self.seg.extend_from_slice(frame);
                self.quiet_run = if loud { 0 } else { self.quiet_run + frame.len() as u64 };
                let done = self.quiet_run >= secs(self.cfg.min_silence_secs)
                    || self.seg.len() as u64 >= secs(self.cfg.max_speech_secs);
                if done {
                    out.push(EarEvent::Recorded(std::mem::take(&mut self.seg)));
                    self.loud_run = 0;
                    self.deadline = self.clock + secs(self.cfg.follow_up_secs);
                }
            }
        }
        if self.seg.is_empty() && self.clock >= self.deadline {
            self.state = State::Idle;
            self.reset_detector();
            out.push(EarEvent::Sleep);
        }
        out
    }

    /// 没有更多音频了：正在录的半句话交出去。
    pub fn flush(&mut self) -> Vec<EarEvent> {
        let mut out = Vec::new();
        if self.seg.len() as u64 > secs(self.cfg.min_speech_secs) {
            out.push(EarEvent::Recorded(std::mem::take(&mut self.seg)));
        }
        self.reset_detector();
        out
    }

    fn reset_detector(&mut self) {
        self.pre_roll.clear();
        self.seg.clear();
        self.loud_run = 0;
        self.quiet_run = 0;
    }
}

fn rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()
}

fn secs(s: f32) -> u64 {
    (s * SAMPLE_RATE as f32) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet(s: f32) -> Vec<f32> {
        vec![0.0; secs(s) as usize]
    }
    fn loud(s: f32) -> Vec<f32> {
        (0..secs(s) as usize)
            .map(|i| if i % 2 == 0 { 0.3 } else { -0.3 })
            .collect()
    }
    fn feed(ear: &mut Ear, audio: &[f32]) -> Vec<EarEvent> {
        let mut out = Vec::new();
        for chunk in audio.chunks(FRAME) {
            out.extend(ear.push(chunk));
        }
        out
    }

    /// 没听到人说话也报得出麦克风多响：太小（没到门限）和没信号（全是 0）分得开；按键重新开始听时清零。
    #[test]
    fn level_tells_too_quiet_from_silent() {
        let mut ear = Ear::new(EarConfig { threshold: 0.02, ..EarConfig::default() });
        ear.wake();
        let soft: Vec<f32> = (0..secs(7.0) as usize).map(|i| if i % 2 == 0 { 0.01 } else { -0.01 }).collect();
        let events = feed(&mut ear, &soft);
        assert_eq!(events, vec![EarEvent::Sleep], "太小，没开口就睡");
        let (peak, loudest) = ear.level();
        assert!((peak - 0.01).abs() < 1e-6 && (loudest - 0.01).abs() < 1e-3, "{peak} {loudest}");
        ear.wake();
        assert_eq!(ear.level(), (0.0, 0.0));
        feed(&mut ear, &quiet(7.0));
        assert_eq!(ear.level(), (0.0, 0.0), "没信号就是 0");
    }

    #[test]
    fn idle_ear_ignores_sound() {
        let mut ear = Ear::new(EarConfig::default());
        assert!(feed(&mut ear, &loud(2.0)).is_empty());
        assert!(!ear.is_listening());
    }

    #[test]
    fn two_sentences_then_sleep() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        let mut audio = quiet(1.0);
        audio.extend(loud(1.2));
        audio.extend(quiet(1.0));
        audio.extend(loud(0.8));
        audio.extend(quiet(10.0));
        let events = feed(&mut ear, &audio);
        let recorded: Vec<usize> = events
            .iter()
            .filter_map(|e| match e {
                EarEvent::Recorded(s) => Some(s.len()),
                _ => None,
            })
            .collect();
        assert_eq!(recorded.len(), 2, "{events:?}");
        // 第一句 1.2 秒，加前面补的 0.3 秒和后面 0.5 秒的安静。
        let first = recorded[0] as f32 / SAMPLE_RATE as f32;
        assert!((1.9..2.3).contains(&first), "{first}");
        assert_eq!(events.last(), Some(&EarEvent::Sleep));
        assert!(!ear.is_listening());
    }

    /// 人点了「说完了」：话没停也交出去；点了「取消」：录了一半的不要。
    #[test]
    fn done_hands_over_and_sleep_drops() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        assert!(feed(&mut ear, &loud(1.5)).is_empty(), "还在说，没断句");
        let got = ear.done();
        assert!(matches!(got.as_slice(), [EarEvent::Recorded(s)] if s.len() as f32 / SAMPLE_RATE as f32 > 1.4), "{got:?}");
        assert!(ear.is_listening(), "交出去之后是追问窗口");
        assert_eq!(ear.done(), vec![EarEvent::Sleep], "手里没话了再点：这次听结束");
        assert!(!ear.is_listening());
        ear.wake();
        feed(&mut ear, &loud(1.0));
        ear.sleep();
        assert!(!ear.is_listening());
        assert!(ear.done().is_empty(), "取消了，录的那半句不要");
    }

    #[test]
    fn nobody_speaks_then_sleep() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        let events = feed(&mut ear, &quiet(7.0));
        assert_eq!(events, vec![EarEvent::Sleep]);
    }

    #[test]
    fn short_click_is_not_speech() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        let mut audio = loud(0.1);
        audio.extend(quiet(1.0));
        assert!(feed(&mut ear, &audio).is_empty());
    }

    #[test]
    fn flush_hands_over_the_half_sentence() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        feed(&mut ear, &loud(1.0));
        let events = ear.flush();
        assert!(matches!(events.as_slice(), [EarEvent::Recorded(_)]));
    }
}
