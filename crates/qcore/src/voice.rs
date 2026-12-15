//! 语音这张脸（issue #2）：按 A 或点旋钮开始听、在听时点旋钮是说完了、追问窗口、按 C 打断或静音、静音开关、有人走近打招呼、
//! 念出卡上的按钮名等于按了它。它和小屏、控制台一样是一张脸，不是大脑。
//!
//! 大脑只收这张脸放行的话（`Request`），出文字和卡。听到的话（`Heard`，来自识别、打字、控制台）先到这里：
//! 静音了不放行；念的是卡上的按钮名就直接发动作；别的交给大脑。
//! 大脑要知道的两件事（静音了没有、人是不是正在说话）在 [`VoiceState`] 里，只读。
//! 放行的那句是不是说出来的也记在那里：本地动作做完大脑只闪灯（`Blink`），说出来的那一轮嘴还要念出来。

use crate::bus::{Bus, Event};
use crate::presence::Presence;
use crate::types::{Button, RingState};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// 这张脸的状态，大脑只读：推的卡人说话时攒着、静音时只画不念。
#[derive(Default)]
pub struct VoiceState {
    muted: AtomicBool,
    awake: AtomicBool,
    /// 最近放行的那句是说出来的（录音认出来的），不是打字、控制台来的。
    pub(crate) spoken: AtomicBool,
}

impl VoiceState {
    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    /// 在追问窗口里：人刚说完，可能还要接着说。
    pub fn awake(&self) -> bool {
        self.awake.load(Ordering::Relaxed)
    }
}

/// 打招呼要的：叫人什么、多近算走近。
pub struct VoiceCfg {
    pub user: String,
    pub near_cm: u32,
}

/// 按住说话键开始的听（`Wake` 的来源）：音频进程照它不断句，松开才交出去。
pub const HOLD: &str = "按住";

pub async fn run(bus: Bus, presence: Presence, state: Arc<VoiceState>, cfg: VoiceCfg) {
    let mut rx = bus.subscribe();
    // 守门人在问：A、C 是给它的（走按键通道），这里不当成开口、静音。
    let mut asking = false;
    // 全部停下：按键是「继续」，大脑管。
    let mut halted = false;
    let mut near = false;
    let mut last_greeting: Option<Instant> = None;
    // 交出去一段录音：下一句听到的话是它认出来的。
    let mut recorded = false;
    // 在给 app 录的那一段（ADR 0018）：A、旋钮是发送，C 是不发了。
    let mut clip: Option<u64> = None;
    // 在打的电话（ADR 0019）：A、说话键不叫醒大脑；旋钮、C 是挂断；静音开关只停麦克风。
    let mut call: Option<u64> = None;
    // 最近几张卡上的动作：念出标签就等于按了（"再提醒我"）。
    let mut actions: VecDeque<(String, crate::card::Action, Option<String>)> = VecDeque::new();
    // 最近几张卡上带 key 的条目：谁的、念什么、key、卡的记号。念出条目就是点了它。
    let mut items: VecDeque<(String, String, String, Option<String>)> = VecDeque::new();
    let set_muted = |on: bool| {
        state.muted.store(on, Ordering::Relaxed);
        presence.ring(if on { RingState::Muted } else { RingState::Idle });
    };
    loop {
        match rx.recv().await {
            Ok(Event::Ring(r)) => asking = r == RingState::NeedsYou,
            Ok(Event::Halt) => halted = true,
            Ok(Event::Record { id, .. }) => {
                if state.muted() {
                    bus.emit(Event::RecordStop { id, send: false });
                    eprintln!("[voice] muted: an app cannot record");
                    bus.emit(Event::Notice { source: "静音".into(), text: "静音中，录不了。按 C 解开。".into() });
                } else {
                    clip = Some(id);
                }
            }
            Ok(Event::Clip { id, .. }) if clip == Some(id) => clip = None,
            Ok(Event::CallStart { id, .. }) => {
                call = Some(id);
                // 静音着开始打：麦克风照样停着，对方的声音照放。
                if state.muted() {
                    bus.emit(Event::CallMute(true));
                }
            }
            Ok(Event::CallEnd { id, .. }) if call == Some(id) => call = None,
            Ok(Event::Button(Button::C)) | Ok(Event::KnobClick) if call.is_some() && !asking && !halted => {
                bus.emit(Event::CallStop { id: call.unwrap() });
            }
            // 通话时不听：对方的话不能让大脑听去。屏上的说话键、A 都不管用。
            Ok(Event::Button(Button::A)) | Ok(Event::Wake(_)) if call.is_some() => {}
            Ok(Event::Mute(on)) if call.is_some() => {
                set_muted(on);
                bus.emit(Event::CallMute(on));
            }
            Ok(Event::Button(Button::A)) | Ok(Event::KnobClick) if clip.is_some() && !asking && !halted => {
                bus.emit(Event::RecordStop { id: clip.unwrap(), send: true });
            }
            Ok(Event::Button(Button::C)) if clip.is_some() && !asking && !halted => {
                bus.emit(Event::RecordStop { id: clip.unwrap(), send: false });
            }
            Ok(Event::Resume) => halted = false,
            Ok(Event::Wake(_)) => {
                if state.muted() {
                    continue;
                }
                state.awake.store(true, Ordering::Relaxed);
                // 嘴上的话不用在这里停：音频进程收到 wake 自己先停再叮，合成那头看到 Wake 也丢掉没念的。
                // 这里另发 Hush 会晚一步到，把叮也停了（2026-10-27）。
                presence.ring(RingState::Listening);
            }
            Ok(Event::Sleep) => {
                state.awake.store(false, Ordering::Relaxed);
                presence.ring(RingState::Idle);
            }
            // 没在问、没停着的时候按 A：按键说话。
            Ok(Event::Button(Button::A)) if !asking && !halted => {
                if !state.muted() {
                    bus.emit(Event::Wake("按键".into()));
                }
            }
            // 按住说话键（ADR 0077 第 6 条）：按下没在听就开始听，这一句不按停顿断句；松开时在听就是说完了。
            // 通话、给 app 录的那段、守门人在问、全部停下、静音时不管。
            Ok(Event::TalkKey(down)) if call.is_none() && clip.is_none() && !asking && !halted && !state.muted() => {
                if down && !state.awake() {
                    bus.emit(Event::Wake(HOLD.into()));
                } else if !down && state.awake() {
                    bus.emit(Event::Done);
                }
            }
            // 点旋钮：没在听就开始听（和 A 一样）；在听就是说完了，和屏上「说完了」一样。
            // 说话放在旋钮上，A 以后可以只管确认（2026-10-27 dragon 定的，A 先照旧）。
            Ok(Event::KnobClick) if !asking && !halted && !state.muted() => {
                bus.emit(if state.awake() { Event::Done } else { Event::Wake("按键".into()) });
            }
            // 在听的时候按 C：取消在听。没在听：静音开关。
            Ok(Event::Button(Button::C)) if !asking && !halted => {
                if state.awake() && !state.muted() {
                    bus.emit(Event::Sleep);
                } else {
                    // 走总线：音频进程要知道（静音时不认唤醒词），屏上的静音也跟着变。下面收到再改状态。
                    bus.emit(Event::Mute(!state.muted()));
                }
            }
            // 物理静音开关：硬件已经把麦克风断了，这里只是把灯和状态对上。
            Ok(Event::Mute(on)) => set_muted(on),
            Ok(Event::Distance(cm)) => {
                let now_near = cm <= cfg.near_cm;
                if now_near != near {
                    near = now_near;
                    bus.emit(Event::Near(near));
                    if near && !state.muted() && !state.awake() {
                        greet(&presence, &cfg.user, &mut last_greeting);
                    }
                }
            }
            Ok(Event::Card(c)) => {
                for a in &c.actions {
                    actions.push_front((c.from.clone(), a.clone(), c.ref_.clone()));
                }
                actions.truncate(9);
                if let crate::card::CardBody::List { items: list, .. } = &c.body {
                    for it in list.iter().filter(|i| i.key.is_some()) {
                        items.push_front((c.from.clone(), it.primary.clone(), it.key.clone().unwrap(), c.ref_.clone()));
                    }
                    items.truncate(30);
                }
            }
            // 命令词：静音了不认（麦克风本来就断了）。「全部停下」和实体键一样；别的交给大脑。
            Ok(Event::Word(w)) if !state.muted() && call.is_none() => {
                if w == crate::intent::HALT_WORD {
                    bus.emit(Event::Halt);
                }
            }
            Ok(Event::Recorded { .. }) => recorded = true,
            Ok(Event::Heard(text)) => {
                let spoken = std::mem::take(&mut recorded);
                if state.muted() {
                    eprintln!("[voice] muted: did not listen");
                    bus.emit(Event::Notice { source: "静音".into(), text: "静音中，没有听。按 C 解开。".into() });
                    continue;
                }
                // 念了某张卡上的动作标签：就是按了那个按钮。
                let t = text.trim().trim_end_matches(['。', '！', '!', '，']);
                if let Some((from, a, r)) = actions.iter().find(|(_, a, _)| a.label == t) {
                    presence.blink(a.label.clone());
                    bus.emit(Event::Action { from: from.clone(), key: a.key.clone(), item: None, card: r.clone() });
                    continue;
                }
                if let Some((from, _, k, r)) = items.iter().find(|(_, p, _, _)| p == t) {
                    presence.blink(t.to_string());
                    bus.emit(Event::Action { from: from.clone(), key: "item".into(), item: Some(k.clone()), card: r.clone() });
                    continue;
                }
                // 先记再放：嘴收到 Request 时读它。
                state.spoken.store(spoken, Ordering::Relaxed);
                bus.emit(Event::Request(text));
            }
            Ok(Event::Quit) | Err(RecvError::Closed) => return,
            _ => {}
        }
    }
}

/// 有人走近：隔了够久就打个招呼（07:00 那个场景）。不说第二遍，不烦人。
fn greet(presence: &Presence, user: &str, last: &mut Option<Instant>) {
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(2 * 3600)) {
        return;
    }
    *last = Some(Instant::now());
    let hour = chrono::Local::now().format("%H").to_string().parse::<u32>().unwrap_or(12);
    let word = match hour {
        5..=10 => "早上好",
        11..=13 => "中午好",
        14..=18 => "下午好",
        _ => "晚上好",
    };
    presence.say(format!("{word}，{user}。"));
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn face() -> (Bus, Arc<VoiceState>, tokio::sync::broadcast::Receiver<Event>) {
        let bus = Bus::new();
        let state = Arc::new(VoiceState::default());
        let rx = bus.subscribe();
        tokio::spawn(run(bus.clone(), Presence::new(bus.clone()), state.clone(), VoiceCfg { user: "dragon".into(), near_cm: 80 }));
        tokio::task::yield_now().await;
        (bus, state, rx)
    }

    /// 等到第一个满足条件的事件；一秒没等到就是 None。
    async fn next(rx: &mut tokio::sync::broadcast::Receiver<Event>, f: impl Fn(&Event) -> bool) -> Option<Event> {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Ok(e) = rx.recv().await {
                    if f(&e) {
                        return e;
                    }
                }
            }
        })
        .await
        .ok()
    }

    #[tokio::test]
    async fn heard_goes_to_the_brain_unless_muted() {
        let (bus, state, mut rx) = face().await;
        bus.emit(Event::Heard("明天天气".into()));
        assert!(matches!(next(&mut rx, |e| matches!(e, Event::Request(_))).await, Some(Event::Request(t)) if t == "明天天气"));
        bus.emit(Event::Button(Button::C));
        assert!(next(&mut rx, |e| matches!(e, Event::Ring(RingState::Muted))).await.is_some());
        assert!(state.muted());
        bus.emit(Event::Heard("关灯".into()));
        assert!(next(&mut rx, |e| matches!(e, Event::Notice { .. })).await.is_some());
    }

    /// 录音认出来的那句记成说出来的；打字来的不算。
    #[tokio::test]
    async fn recorded_heard_is_spoken() {
        let (bus, state, mut rx) = face().await;
        bus.emit(Event::Recorded { wav: String::new(), secs: 1.0 });
        bus.emit(Event::Heard("开灯".into()));
        assert!(next(&mut rx, |e| matches!(e, Event::Request(_))).await.is_some());
        assert!(state.spoken.load(Ordering::Relaxed));
        bus.emit(Event::Heard("关灯".into()));
        assert!(next(&mut rx, |e| matches!(e, Event::Request(_))).await.is_some());
        assert!(!state.spoken.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn saying_a_button_label_presses_it() {
        let (bus, _, mut rx) = face().await;
        bus.emit(Event::Card(crate::card::Card::text("该吃药了", "该吃药了。").with_from("family").with_actions(&[("later", "再提醒我")])));
        bus.emit(Event::Heard("再提醒我。".into()));
        match next(&mut rx, |e| matches!(e, Event::Action { .. } | Event::Request(_))).await {
            Some(Event::Action { from, key, .. }) => assert_eq!((from.as_str(), key.as_str()), ("family", "later")),
            e => panic!("该是动作：{e:?}"),
        }
    }

    /// 点旋钮：没在听是开始听，在听是说完了。
    #[tokio::test]
    async fn knob_click_wakes_then_finishes() {
        let (bus, state, mut rx) = face().await;
        bus.emit(Event::KnobClick);
        assert!(next(&mut rx, |e| matches!(e, Event::Wake(_))).await.is_some());
        assert!(state.awake());
        bus.emit(Event::KnobClick);
        assert!(next(&mut rx, |e| matches!(e, Event::Done)).await.is_some());
    }

    /// 按住说话键（ADR 0077 第 6 条）：按下开始听（来源是「按住」，音频进程不断句），松开是说完了。
    /// 按着时 C（屏上的 B）取消以后再松开：不再交一句。守门人在问时不管。
    #[tokio::test]
    async fn talk_key_holds_to_talk() {
        let (bus, state, mut rx) = face().await;
        bus.emit(Event::TalkKey(true));
        assert!(matches!(next(&mut rx, |e| matches!(e, Event::Wake(_))).await, Some(Event::Wake(w)) if w == HOLD));
        assert!(state.awake());
        bus.emit(Event::TalkKey(true));
        bus.emit(Event::TalkKey(false));
        assert!(matches!(next(&mut rx, |e| matches!(e, Event::Done | Event::Wake(_))).await, Some(Event::Done)), "按着再按不重开，松开交出");
        bus.emit(Event::Sleep);
        bus.emit(Event::TalkKey(true));
        assert!(next(&mut rx, |e| matches!(e, Event::Wake(_))).await.is_some());
        bus.emit(Event::Button(Button::C));
        assert!(next(&mut rx, |e| matches!(e, Event::Sleep)).await.is_some());
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!state.awake());
        bus.emit(Event::TalkKey(false));
        bus.emit(Event::Ring(RingState::NeedsYou));
        bus.emit(Event::TalkKey(true));
        assert!(next(&mut rx, |e| matches!(e, Event::Done | Event::Wake(_))).await.is_none(), "取消以后松开不交；在问时按下不开始听");
    }

    /// 给 app 录的时候：旋钮、A 是发送，C 是不发了，都不叫醒大脑。录完了旋钮回去管听。
    #[tokio::test]
    async fn knob_sends_the_clip_while_recording() {
        let (bus, state, mut rx) = face().await;
        bus.emit(Event::Record { app: "family".into(), id: 7 });
        bus.emit(Event::KnobClick);
        match next(&mut rx, |e| matches!(e, Event::RecordStop { .. } | Event::Wake(_))).await {
            Some(Event::RecordStop { id: 7, send: true }) => {}
            e => panic!("该是发送：{e:?}"),
        }
        bus.emit(Event::Button(Button::C));
        assert!(matches!(next(&mut rx, |e| matches!(e, Event::RecordStop { .. })).await, Some(Event::RecordStop { id: 7, send: false })));
        assert!(!state.awake() && !state.muted(), "C 在录的时候不是静音");
        bus.emit(Event::Clip { id: 7, result: Err("不发了".into()) });
        bus.emit(Event::KnobClick);
        assert!(next(&mut rx, |e| matches!(e, Event::Wake(_))).await.is_some());
    }

    /// 静音时开始录：马上不发了，屏上说静音了。
    #[tokio::test]
    async fn muted_clip_is_dropped() {
        let (bus, _, mut rx) = face().await;
        bus.emit(Event::Mute(true));
        bus.emit(Event::Record { app: "family".into(), id: 8 });
        assert!(matches!(next(&mut rx, |e| matches!(e, Event::RecordStop { .. })).await, Some(Event::RecordStop { id: 8, send: false })));
    }

    /// 守门人在问的时候，A 是确认，不是开口。
    #[tokio::test]
    async fn a_while_asked_is_not_wake() {
        let (bus, state, mut rx) = face().await;
        bus.emit(Event::Ring(RingState::NeedsYou));
        bus.emit(Event::Button(Button::A));
        assert!(next(&mut rx, |e| matches!(e, Event::Wake(_))).await.is_none());
        bus.emit(Event::Ring(RingState::Idle));
        bus.emit(Event::Button(Button::A));
        assert!(next(&mut rx, |e| matches!(e, Event::Wake(_))).await.is_some());
        assert!(next(&mut rx, |e| matches!(e, Event::Ring(RingState::Listening))).await.is_some());
        assert!(state.awake());
    }
}
