//! 四件事，走完整的总线 → 大脑 → 守门人 → 能力 → 全文记录。样板是装进运行时的 wasm 模块。

mod common;

use qcore::{Bus, Button, Config, Event, RingState, Runtime};
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

/// 收事件，直到谓词满足；三秒收不到就算失败。
async fn until(rx: &mut Receiver<Event>, pred: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut got = Vec::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("等事件超时")
            .expect("总线关了");
        let done = pred(&ev);
        got.push(ev);
        if done {
            return got;
        }
    }
}

fn idle(e: &Event) -> bool {
    matches!(e, Event::Ring(RingState::Idle))
}
fn asked(e: &Event) -> bool {
    matches!(e, Event::Ask(_))
}
fn says(evs: &[Event]) -> Vec<String> {
    evs.iter()
        .filter_map(|e| match e {
            Event::Say(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn four_things() {
    // 存储放在文件里：全文记录跟着它，「最近做过」从记录里读。
    let dir = std::env::temp_dir().join(format!("qing-four-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("qing.db").to_string_lossy().into_owned();
    let mut cfg = Config::default();
    cfg.storage.path = db.clone();
    cfg.guard.confirm_timeout_secs = 1;

    let Some(module) = common::module() else { return };
    let bus = Bus::new();
    let (registry, _procs) = qmcp::connect_all(&common::all(&module), &bus).await.expect("样板装不上");
    let model = qcore::model::from_config(&cfg.model).unwrap();
    let keys = qcore::Keys::new(&bus);
    let mut rt = Runtime::new(cfg, model, registry, bus.clone(), &keys).unwrap();
    let mut rx = bus.subscribe();
    let _mind = rt.spawn();
    until(&mut rx, idle).await; // 开机，灯灭

    // 1. 本地可逆：直接做，灯闪一下，不说话。
    bus.emit(Event::Heard("把灯调到 30%".into()));
    let evs = until(&mut rx, idle).await;
    assert!(evs.iter().any(|e| matches!(e, Event::Blink(_))), "灯该闪一下");
    assert!(says(&evs).is_empty(), "本地动作不该说话：{:?}", says(&evs));

    // 2. 远端可逆：第一次要授权，做了说一句；第二次不再问。
    bus.emit(Event::Heard("明天去北京的航班".into()));
    until(&mut rx, asked).await;
    keys.physical().press(Button::B);
    let evs = until(&mut rx, idle).await;
    assert!(
        says(&evs).iter().any(|s| s.contains("北京")),
        "该说一句查到了什么"
    );

    bus.emit(Event::Heard("后天去上海的航班".into()));
    let evs = until(&mut rx, idle).await;
    assert!(!evs.iter().any(asked), "常设权限之后不该再问");
    assert!(says(&evs).iter().any(|s| s.contains("上海")));

    // 3. 不可逆：必须按确认键，嘴上说“好”不算。
    bus.emit(Event::Heard("点一份咖啡外卖".into()));
    until(&mut rx, asked).await;
    bus.emit(Event::Heard("好".into()));
    let evs = until(&mut rx, |e| matches!(e, Event::Say(_))).await;
    assert!(says(&evs)[0].contains("按键"), "说“好”不算，得提醒按键");
    keys.physical().press(Button::A);
    let evs = until(&mut rx, idle).await;
    assert!(says(&evs).iter().any(|s| s.contains("下单")));

    // 全文记录：做成的四件事都在，新的在前（谁按的键在守门人的日志里，guard.rs 的测试看）。
    let recent = || qcore::transcript::Transcripts::beside(&db, std::sync::Arc::new(|s: &str| s.to_string())).recent(100);
    let acts = recent();
    assert_eq!(acts.iter().map(|a| a.tool.as_str()).collect::<Vec<_>>(), ["order.place", "flight.search", "flight.search", "light.set"]);
    assert!(acts[0].summary.contains("咖啡"), "{:?}", acts[0]);

    // 4. 「撤销」不是操作了（docs/adr/0023）：和别的话一样交给模型，什么都不改回去。
    bus.emit(Event::Heard("撤销".into()));
    let evs = until(&mut rx, idle).await;
    assert!(!says(&evs).iter().any(|s| s.contains("撤")), "{:?}", says(&evs));
    assert_eq!(recent().len(), 4);

    // 没按键：超时后不做。
    bus.emit(Event::Heard("点一份披萨外卖".into()));
    until(&mut rx, asked).await;
    let evs = until(&mut rx, idle).await;
    assert!(says(&evs).iter().any(|s| s.contains("没等到")));
    assert_eq!(recent().len(), 4, "没确认的事没做");

    bus.emit(Event::Quit);
    std::fs::remove_dir_all(&dir).ok();
}
