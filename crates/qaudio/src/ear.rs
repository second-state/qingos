//! 耳朵：按键之后断句。
//!
//! 平时不听。人按了说话键（运行时发 `wake`）才开始听：按音量找出一句话的起止，把这段录音交出去。
//! 交出一句以后先不听，等回答念完（运行时发 `follow`）：回答是问话才开追问窗口，窗口里不用再按键；
//! 不是问话就回去不听，再问要再按（2026-10-27 dragon 定的，和 Siri 一样：一直开窗口会把屋里的聊天当成问题）。
//! 等回答的这几秒不听：识别、想、合成要七八秒，这时屋里的声音会被当成下一句（2026-10-27 板子上答了两次）。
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
    /// 正在说的这句的一小段（开了 [`Ear::set_stream`] 才有）：开口时是开头（带补回去的那一点），之后一段 100 ms。
    /// 一句的几段按顺序都在 `Recorded` 前面。运行时拿去边听边认（ADR 0024）。
    Hearing(Vec<f32>),
}

#[derive(Debug, Clone)]
pub struct EarConfig {
    /// 按键之后最多等多久开口（秒）。
    pub listen_secs: f32,
    /// 回答是问话时，念完之后的追问窗口（秒）。
    pub follow_up_secs: f32,
    /// 交出一句以后最多等回答多久（秒）。回答一直没来（没认出来、出错）就回去不听。
    pub answer_secs: f32,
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
            follow_up_secs: 5.0,
            answer_secs: 60.0,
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
    /// 按键之后、追问窗口里：断句。
    Listening,
    /// 交出一句以后等回答：不听。
    Waiting,
}

pub struct Ear {
    cfg: EarConfig,
    state: State,
    /// 喂进来的样本总数，当钟用。
    clock: u64,
    /// 到这个样本数还没人说话（等回答时：回答还没来）就睡。
    deadline: u64,
    /// 嘴正在说话。
    speaking: bool,
    /// 嘴停了以后到这个样本数还不听：放出去的声音过一会儿才从麦克风回来。
    deaf_until: u64,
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
    /// 最近喂的那一块里最响的一帧（RMS）：屏上的声波。
    last: f32,
    /// 边录边交出去。
    stream: bool,
    /// 还没交出去的那一小段。
    fresh: Vec<f32>,
    /// 喂进来的已经消过回声（插话开着，ADR 0024）：说话时照样断句，停了也不用再聋。
    echo_free: bool,
    /// 人按着说话键（ADR 0077 第 6 条）：不按停顿断句，也不因为还没开口超时，等 `done`。
    hold: bool,
}

/// 按着说话键时一句最长多久（秒）：人一口气说一大段改法，不按 15 秒切。
const HOLD_MAX_SECS: f32 = 60.0;

/// 每段话往前补多少（秒）。
const PRE_ROLL_SECS: f32 = 0.3;
/// 嘴停了以后再聋多久（秒）。放音和录音两头各缓冲 4 个 20 ms 的周期，USB 声卡还有自己的延迟：
/// 提示音写完了，过一两百毫秒才从喇叭出来、回到麦克风（2026-10-29 板子上不说话也量到最大样本 1.0）。
const ECHO_TAIL_SECS: f32 = 0.3;
/// 判断音量用的一帧（20 ms）。
const FRAME: usize = (SAMPLE_RATE / 50) as usize;
/// 边录边交时一段多长：100 ms。
const PIECE: usize = (SAMPLE_RATE / 10) as usize;

impl Ear {
    pub fn new(cfg: EarConfig) -> Self {
        Ear {
            cfg,
            state: State::Idle,
            clock: 0,
            deadline: 0,
            speaking: false,
            deaf_until: 0,
            pre_roll: VecDeque::new(),
            seg: Vec::new(),
            loud_run: 0,
            quiet_run: 0,
            peak: 0.0,
            loudest: 0.0,
            last: 0.0,
            stream: false,
            fresh: Vec::new(),
            echo_free: false,
            hold: false,
        }
    }

    /// 喂进来的声音消过回声了：说话的时候也听。
    pub fn set_echo_free(&mut self, on: bool) {
        self.echo_free = on;
    }

    /// 人插话了（设备在说话时开口）：开始听，`recent` 是消过回声的最近一小段，人已经在说了，直接算开口。
    /// 已经在录一句了（追问窗口里人先开了口）：接着录，不从头来。
    pub fn barge_in(&mut self, recent: &[f32]) -> Vec<EarEvent> {
        if self.state == State::Listening && !self.seg.is_empty() {
            return vec![];
        }
        self.wake();
        self.seg = recent.to_vec();
        if self.stream {
            vec![EarEvent::Hearing(self.seg.clone())]
        } else {
            vec![]
        }
    }

    /// 边录边交出去（`Hearing`）：识别的后端会边听边认时开。
    pub fn set_stream(&mut self, on: bool) {
        self.stream = on;
    }

    /// 这次听的时候麦克风有多响：(最大的样本, 最响的一帧的 RMS)，满刻度是 1.0。按键开始听时清零。
    pub fn level(&self) -> (f32, f32) {
        (self.peak, self.loudest)
    }

    /// 在听人说话时，最近喂的那一块多响（0 到 1，按分贝摆：-50 dB 是 0，-10 dB 是 1）：屏上的声波跟着它动。
    /// 不在听（没按键、等回答、自己在说话、等回声过去）是 None。
    pub fn mic(&self) -> Option<f32> {
        let on = self.state == State::Listening && !self.speaking && self.clock > self.deaf_until;
        on.then(|| if self.last > 0.0 { ((20.0 * self.last.log10() + 50.0) / 40.0).clamp(0.0, 1.0) } else { 0.0 })
    }

    /// 这次听还没结束：在断句，或者在等回答。
    pub fn is_listening(&self) -> bool {
        self.state != State::Idle
    }

    /// 回答念完了：`open`（回答是问话）就开追问窗口，不是就结束这次听。不在等回答（人又按了键、已经睡了）就不管。
    pub fn follow(&mut self, open: bool) -> Vec<EarEvent> {
        if self.state != State::Waiting {
            return vec![];
        }
        self.reset_detector();
        if open {
            self.state = State::Listening;
            self.deadline = self.clock + secs(self.cfg.follow_up_secs);
            vec![]
        } else {
            self.state = State::Idle;
            vec![EarEvent::Sleep]
        }
    }

    /// 交出一句：接着等回答。
    fn hand_over(&mut self, out: &mut Vec<EarEvent>) {
        if self.stream && !self.fresh.is_empty() {
            out.push(EarEvent::Hearing(std::mem::take(&mut self.fresh)));
        }
        out.push(EarEvent::Recorded(std::mem::take(&mut self.seg)));
        self.state = State::Waiting;
        self.reset_detector();
        self.deadline = self.clock + secs(self.cfg.answer_secs);
    }

    /// 改断句的门限（控制台调麦克风时）。
    pub fn set_threshold(&mut self, t: f32) {
        self.cfg.threshold = t;
    }

    /// 停多久算一句说完。下一段起用新的。
    pub fn set_silence_secs(&mut self, s: f32) {
        self.cfg.min_silence_secs = s;
    }

    /// 嘴在说话的时候不断句（没有回声消除，别听自己）。停了以后再聋一小会儿，等回声过去。
    pub fn set_speaking(&mut self, speaking: bool) {
        if self.echo_free {
            return;
        }
        if speaking && !self.speaking {
            self.reset_detector();
        }
        if !speaking && self.speaking {
            self.deaf_until = self.clock + secs(ECHO_TAIL_SECS);
        }
        self.speaking = speaking;
    }

    /// 按键说话：开始听。
    pub fn wake(&mut self) {
        self.hold = false;
        self.state = State::Listening;
        self.reset_detector();
        self.deadline = self.clock + secs(self.cfg.listen_secs);
        self.peak = 0.0;
        self.loudest = 0.0;
    }

    /// 按住说话键开始听（ADR 0077 第 6 条）：停顿不算说完，没开口也不超时，松开（`done`）才交出去。
    pub fn wake_hold(&mut self) {
        self.wake();
        self.hold = true;
    }

    /// 人说完了（点了「说完了」）：正在录的这句现在交出去，接着等回答，和自己停下一样。
    /// 手里没有正在录的话（那句已经自己断出去了，或者根本没说）：人说的是「不说了」，这次听就结束。
    pub fn done(&mut self) -> Vec<EarEvent> {
        self.hold = false;
        let mut out = Vec::new();
        if self.state == State::Listening && self.seg.len() as u64 > secs(self.cfg.min_speech_secs) {
            self.hand_over(&mut out);
        } else if self.state == State::Listening {
            self.state = State::Idle;
            self.reset_detector();
            out.push(EarEvent::Sleep);
        }
        out
    }

    /// 不听了：录了一半的不要。
    pub fn sleep(&mut self) {
        self.hold = false;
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
        if self.state == State::Waiting || self.speaking || self.clock <= self.deaf_until {
            if self.state == State::Waiting && self.clock >= self.deadline {
                self.state = State::Idle;
                out.push(EarEvent::Sleep);
            }
            return out;
        }
        self.last = 0.0;
        for frame in samples.chunks(FRAME) {
            let r = rms(frame);
            self.last = self.last.max(r);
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
                    if self.stream {
                        out.push(EarEvent::Hearing(self.seg.clone()));
                    }
                }
            } else {
                self.seg.extend_from_slice(frame);
                if self.stream {
                    self.fresh.extend_from_slice(frame);
                    if self.fresh.len() >= PIECE {
                        out.push(EarEvent::Hearing(std::mem::take(&mut self.fresh)));
                    }
                }
                self.quiet_run = if loud { 0 } else { self.quiet_run + frame.len() as u64 };
                let done = if self.hold {
                    self.seg.len() as u64 >= secs(HOLD_MAX_SECS)
                } else {
                    self.quiet_run >= secs(self.cfg.min_silence_secs) || self.seg.len() as u64 >= secs(self.cfg.max_speech_secs)
                };
                if done {
                    self.hand_over(&mut out);
                    break;
                }
            }
        }
        if self.seg.is_empty() && self.clock >= self.deadline && !self.hold {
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
            if self.stream && !self.fresh.is_empty() {
                out.push(EarEvent::Hearing(std::mem::take(&mut self.fresh)));
            }
            out.push(EarEvent::Recorded(std::mem::take(&mut self.seg)));
        }
        self.reset_detector();
        out
    }

    fn reset_detector(&mut self) {
        self.pre_roll.clear();
        self.seg.clear();
        self.fresh.clear();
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

    /// 开了边录边交：一句的几段拼起来就是交出去的整句，都在 `Recorded` 前面。
    #[test]
    fn streamed_pieces_add_up_to_the_recording() {
        let mut ear = Ear::new(EarConfig { threshold: 0.1, ..EarConfig::default() });
        ear.set_stream(true);
        ear.wake();
        let mut evs = ear.push(&quiet(0.5));
        evs.extend(ear.push(&loud(1.0)));
        evs.extend(ear.push(&quiet(1.0)));
        let pieces: Vec<f32> = evs.iter().filter_map(|e| if let EarEvent::Hearing(p) = e { Some(p.clone()) } else { None }).flatten().collect();
        let whole = evs.iter().find_map(|e| if let EarEvent::Recorded(r) = e { Some(r.clone()) } else { None }).expect("该交出一句");
        assert_eq!(pieces, whole);
        assert!(matches!(evs.last(), Some(EarEvent::Recorded(_))), "最后一个是整句");
        assert!(evs.iter().filter(|e| matches!(e, EarEvent::Hearing(_))).count() > 5);
    }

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

    /// 按住说话键（ADR 0077 第 6 条）：中间停两秒不断句，十秒不开口也不睡；松开（done）交出整句。
    /// 按着没说话就松开：当没说。
    #[test]
    fn holding_keeps_pauses_and_waits_for_done() {
        let mut ear = Ear::new(EarConfig { threshold: 0.1, min_silence_secs: 0.9, ..EarConfig::default() });
        ear.wake_hold();
        let mut audio = quiet(10.0);
        audio.extend(loud(1.0));
        audio.extend(quiet(2.0));
        audio.extend(loud(1.0));
        audio.extend(quiet(2.0));
        assert!(feed(&mut ear, &audio).is_empty(), "停顿不交，不开口也不睡");
        let got = ear.done();
        let EarEvent::Recorded(r) = &got[0] else { panic!("{got:?}") };
        assert!(r.len() as u64 > secs(5.5), "两段和中间的停顿都在：{}", r.len());
        ear.wake_hold();
        feed(&mut ear, &quiet(3.0));
        assert!(matches!(ear.done().as_slice(), [EarEvent::Sleep]), "没说话就松开：当没说");
        ear.wake();
        let mut audio = loud(1.0);
        audio.extend(quiet(1.0));
        assert!(matches!(feed(&mut ear, &audio).as_slice(), [EarEvent::Recorded(_)]), "按一下的照旧断句");
    }

    /// 提示音放完以后从麦克风回来的那一下：不算开口，也不算进音量。之后说的话照样听。
    #[test]
    fn echo_after_speaking_is_not_heard() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        ear.set_speaking(true);
        feed(&mut ear, &quiet(0.1));
        ear.set_speaking(false);
        let mut audio = loud(0.28);
        audio.extend(quiet(0.5));
        assert!(feed(&mut ear, &audio).is_empty(), "回声不算开口");
        assert_eq!(ear.level(), (0.0, 0.0), "回声不算进音量");
        let mut audio = loud(1.0);
        audio.extend(quiet(1.0));
        let events = feed(&mut ear, &audio);
        assert!(matches!(events.as_slice(), [EarEvent::Recorded(_)]), "{events:?}");
        assert!(ear.level().0 > 0.29);
    }

    /// 声波跟着麦克风：在听时说话响、不说话是 0；没按键、等回答时没有。
    #[test]
    fn mic_follows_the_voice_while_listening() {
        let mut ear = Ear::new(EarConfig { threshold: 0.1, ..EarConfig::default() });
        ear.push(&loud(0.1));
        assert_eq!(ear.mic(), None, "没按键不听");
        ear.wake();
        assert_eq!(ear.mic(), Some(0.0), "按了键还没喂");
        ear.push(&loud(0.1));
        let talk = ear.mic().unwrap();
        assert!(talk > 0.8, "{talk}");
        ear.push(&quiet(0.1));
        assert_eq!(ear.mic(), Some(0.0), "停下来就落回去");
        let soft: Vec<f32> = (0..secs(0.1) as usize).map(|i| if i % 2 == 0 { 0.01 } else { -0.01 }).collect();
        ear.push(&soft);
        let low = ear.mic().unwrap();
        assert!(low > 0.1 && low < talk, "小声也看得出在动：{low}");
        // 说完一句交出去，在等回答：不画。
        let mut audio = loud(1.0);
        audio.extend(quiet(1.0));
        feed(&mut ear, &audio);
        assert_eq!(ear.mic(), None, "等回答");
    }

    #[test]
    fn idle_ear_ignores_sound() {
        let mut ear = Ear::new(EarConfig::default());
        assert!(feed(&mut ear, &loud(2.0)).is_empty());
        assert!(!ear.is_listening());
    }

    /// 交出一句以后等回答：这时屋里的声音不算下一句。回答念完（follow）才开追问窗口，窗口里接着说不用按键。
    #[test]
    fn waits_for_the_answer_then_follows_up() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        let mut audio = quiet(1.0);
        audio.extend(loud(1.2));
        audio.extend(quiet(1.0));
        audio.extend(loud(0.8));
        audio.extend(quiet(3.0));
        let events = feed(&mut ear, &audio);
        let recorded: Vec<usize> = events
            .iter()
            .filter_map(|e| match e {
                EarEvent::Recorded(s) => Some(s.len()),
                _ => None,
            })
            .collect();
        assert_eq!(recorded.len(), 1, "等回答时的声音不是下一句：{events:?}");
        // 第一句 1.2 秒，加前面补的 0.3 秒和后面 0.5 秒的安静。
        let first = recorded[0] as f32 / SAMPLE_RATE as f32;
        assert!((1.9..2.3).contains(&first), "{first}");
        assert!(ear.is_listening(), "还在等回答");
        assert!(ear.follow(true).is_empty(), "回答是问话：开追问窗口");
        let mut audio = loud(0.8);
        audio.extend(quiet(1.0));
        let events = feed(&mut ear, &audio);
        assert!(matches!(events.as_slice(), [EarEvent::Recorded(_)]), "追问窗口里接着说：{events:?}");
        assert!(ear.follow(true).is_empty());
        assert_eq!(feed(&mut ear, &quiet(10.0)), vec![EarEvent::Sleep], "窗口过了没人说话");
        assert!(!ear.is_listening());
        ear.wake();
        feed(&mut ear, &loud(1.0));
        feed(&mut ear, &quiet(1.0));
        assert_eq!(ear.follow(false), vec![EarEvent::Sleep], "回答不是问话：念完就不听了");
        assert!(!ear.is_listening());
    }

    /// 句中停 0.7 秒：默认 0.5 秒切成两句，放到 0.9 秒是一句。
    #[test]
    fn longer_silence_keeps_a_paused_sentence_whole() {
        let mut audio = loud(1.0);
        audio.extend(quiet(0.7));
        audio.extend(loud(1.0));
        audio.extend(quiet(1.5));
        let count = |ear: &mut Ear| feed(ear, &audio).iter().filter(|e| matches!(e, EarEvent::Recorded(_))).count();
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        assert_eq!(count(&mut ear), 1, "默认 0.5 秒：停 0.7 秒就断句，第二半等回答时听不到");
        let mut ear = Ear::new(EarConfig::default());
        ear.set_silence_secs(0.9);
        ear.wake();
        let mut got = feed(&mut ear, &audio);
        got.retain(|e| matches!(e, EarEvent::Recorded(_)));
        let [EarEvent::Recorded(seg)] = got.as_slice() else { panic!("{got:?}") };
        assert!(seg.len() as f32 / SAMPLE_RATE as f32 > 2.5, "两半在一句里");
    }

    /// 回答一直没来（没认出来、出错）：等够了回去不听。不在等回答时 follow 不管用。
    #[test]
    fn no_answer_then_sleep() {
        let mut ear = Ear::new(EarConfig { answer_secs: 5.0, ..EarConfig::default() });
        assert!(ear.follow(true).is_empty());
        assert!(!ear.is_listening(), "没在等回答");
        ear.wake();
        let mut audio = loud(1.0);
        audio.extend(quiet(1.0));
        audio.extend(quiet(5.0));
        let events = feed(&mut ear, &audio);
        assert!(matches!(events.as_slice(), [EarEvent::Recorded(_), EarEvent::Sleep]), "{events:?}");
    }

    /// 人点了「说完了」：话没停也交出去；点了「取消」：录了一半的不要。
    #[test]
    fn done_hands_over_and_sleep_drops() {
        let mut ear = Ear::new(EarConfig::default());
        ear.wake();
        assert!(feed(&mut ear, &loud(1.5)).is_empty(), "还在说，没断句");
        let got = ear.done();
        assert!(matches!(got.as_slice(), [EarEvent::Recorded(s)] if s.len() as f32 / SAMPLE_RATE as f32 > 1.4), "{got:?}");
        assert!(ear.is_listening(), "交出去之后等回答");
        assert!(ear.done().is_empty(), "等回答时再点：接着等");
        ear.follow(true);
        assert_eq!(ear.done(), vec![EarEvent::Sleep], "追问窗口里手里没话再点：这次听结束");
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

    /// 插话：人已经在说了，直接算开口；回声消过了，设备还在说也照样断句。
    #[test]
    fn a_barge_starts_the_sentence_at_once() {
        let mut ear = Ear::new(EarConfig { threshold: 0.02, ..Default::default() });
        ear.set_stream(true);
        ear.set_echo_free(true);
        ear.set_speaking(true);
        let talk = vec![0.1f32; SAMPLE_RATE as usize / 2];
        assert_eq!(ear.barge_in(&talk), vec![EarEvent::Hearing(talk.clone())]);
        let mut events = ear.push(&vec![0.1; SAMPLE_RATE as usize / 2]);
        events.extend(ear.push(&vec![0.0; SAMPLE_RATE as usize]));
        let Some(EarEvent::Recorded(r)) = events.iter().find(|e| matches!(e, EarEvent::Recorded(_))) else { panic!("没交出来：{events:?}") };
        assert!(r.len() >= SAMPLE_RATE as usize, "开头那一段在录音里");
    }
}
