//! app 放的一段短声音（ADR 0027）：不进卡流、不念，现在就交给音频进程。静音、全部停下时不放。
//! app 能停掉自己还在放的那段；别人的、放完了的不停。

use qcore::card::Sound;
use qcore::model::mock::MockModel;
use qcore::{Bus, Config, Event, Registry, Runtime};
use std::sync::Arc;
use std::time::Duration;

/// 放一段，看半秒里来了什么：几段声音、几张卡、几句话。
async fn play(bus: &Bus) -> (usize, usize, usize) {
    let mut rx = bus.subscribe();
    bus.emit(Event::Play { from: "duck".into(), sound: Sound { mime: "audio/wav".into(), data: "UklGRg==".into() } });
    let (mut speech, mut cards, mut said) = (0, 0, 0);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        match ev {
            Event::Speech(_) => speech += 1,
            Event::Card(_) | Event::Pushed(_) => cards += 1,
            Event::Say(_) => said += 1,
            _ => {}
        }
    }
    (speech, cards, said)
}

/// `from` 要停声音，半秒里大脑闭嘴了没有。
async fn hushes(bus: &Bus, from: &str) -> bool {
    let mut rx = bus.subscribe();
    bus.emit(Event::PlayStop { from: from.into() });
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        if matches!(ev, Event::Hush) {
            return true;
        }
    }
    false
}

#[tokio::test]
async fn app_sound_plays_now_unless_muted_or_halted() {
    let bus = Bus::new();
    let mut rt = Runtime::new(Config::default(), Arc::new(MockModel), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(play(&bus).await, (1, 0, 0), "放了，不出卡、不念");
    assert!(hushes(&bus, "duck").await, "它的声音还在放：停");
    assert!(!hushes(&bus, "duck").await, "停过了：没有在放的，不再闭嘴");
    play(&bus).await;
    assert!(!hushes(&bus, "agenda").await, "别人的声音：不停");
    bus.emit(Event::Mute(true));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(play(&bus).await.0, 0, "静音：不放");
    bus.emit(Event::Mute(false));
    bus.emit(Event::Halt);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(play(&bus).await.0, 0, "全部停下：不放");
    bus.emit(Event::Quit);
}
