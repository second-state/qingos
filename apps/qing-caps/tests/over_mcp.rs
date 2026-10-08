//! 样板装成 wasm app：声明过了线还是原样，调用、撤销、计时到点的通知都得通。

mod common;

use qing_core::{Bus, Effect, Event, Risk};
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

async fn next_timer(rx: &mut Receiver<Event>) -> String {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            Ok(Ok(Event::Pushed(c))) => {
                return c.spoken.trim_start_matches("计时到了：").to_string()
            }
            Ok(Ok(_)) => continue,
            _ => panic!("计时通知没过来"),
        }
    }
}

#[tokio::test]
async fn capabilities_over_mcp() {
    let Some(module) = common::module() else { return };
    let bus = Bus::new();
    let mut rx = bus.subscribe();
    let (registry, procs) = qing_mcp::connect_all(&common::all(&module), &bus)
        .await
        .expect("样板装不上");
    assert_eq!(procs.len(), qing_caps::NAMES.len());

    // 说明书过了线还是原样：档、模板都在。
    let order = registry.get("order.place").expect("order.place");
    assert_eq!(order.spec().risk, Risk::Irreversible);
    assert_eq!(
        order.preview(&serde_json::json!({ "item": "咖啡" })),
        "点一份咖啡并付款"
    );

    // 调用和撤销跨进程。
    let light = registry.get("light.set").unwrap();
    let o = light
        .call(serde_json::json!({ "brightness": 30 }))
        .await
        .unwrap();
    assert_eq!(o.effect, Effect::Reversible);
    assert_eq!(o.result["now"], 30);
    let msg = light.undo(&serde_json::json!({}), &o.result).await.unwrap();
    assert!(msg.contains("100"), "{msg}");

    // 撤不了的，那头也说撤不了。
    let o = order
        .call(serde_json::json!({ "item": "咖啡" }))
        .await
        .unwrap();
    assert_eq!(o.effect, Effect::Permanent);
    assert!(order.undo(&serde_json::json!({}), &o.result).await.is_err());

    // 计时在别的进程里到点，通知得回到这边的总线上。
    let timer = registry.get("timer.set").unwrap();
    timer
        .call(serde_json::json!({ "seconds": 1, "label": "泡面" }))
        .await
        .unwrap();
    assert_eq!(next_timer(&mut rx).await, "泡面");
}
