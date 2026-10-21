//! 四件事，走完整的总线 → 大脑 → 守门人 → 能力 → 账本。样板是装进运行时的 wasm 模块。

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
    let mut cfg = Config::default();
    cfg.storage.path = ":memory:".into();
    cfg.guard.confirm_timeout_secs = 1;

    let Some(module) = common::module() else { return };
    let bus = Bus::new();
    let (registry, _procs) = qmcp::connect_all(&common::all(&module), &bus).await.expect("样板装不上");
    let model = qcore::model::from_config(&cfg.model).unwrap();
    let keys = qcore::Keys::new(&bus);
    let mut rt = Runtime::new(cfg, model, registry, bus.clone(), &keys).unwrap();
    let store = rt.store.clone();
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

    // 账本：外卖那条写着谁按的键。
    let order = store.recent(1).unwrap().remove(0);
    assert_eq!(order.capability, "order.place");
    assert_eq!(order.confirmed_by.as_deref(), Some("user:you"));
    assert_eq!(order.actor, "agent:qing");

    // 4. 撤销：外卖撤不了；灯撤得了，而且是新的一行。
    bus.emit(Event::Heard("撤销".into()));
    let evs = until(&mut rx, idle).await;
    assert!(says(&evs).iter().any(|s| s.contains("撤不了")));

    bus.emit(Event::Heard("把灯调到 80%".into()));
    until(&mut rx, idle).await;
    bus.emit(Event::Heard("撤销".into()));
    let evs = until(&mut rx, idle).await;
    assert!(
        says(&evs).iter().any(|s| s.contains("灯回到 30%")),
        "{:?}",
        says(&evs)
    );
    let undo = store.recent(1).unwrap().remove(0);
    assert!(undo.undo_of.is_some());
    assert_eq!(store.recent(100).unwrap().len(), 6, "账本只追加，六行");

    // 没按键：超时后不做。
    bus.emit(Event::Heard("点一份披萨外卖".into()));
    until(&mut rx, asked).await;
    let evs = until(&mut rx, idle).await;
    assert!(says(&evs).iter().any(|s| s.contains("没等到")));
    assert_eq!(store.recent(100).unwrap().len(), 6, "没确认的事不该记账");

    bus.emit(Event::Quit);
}
