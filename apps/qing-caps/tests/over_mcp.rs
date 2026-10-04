//! 能力分进程：核心和四个 qing-cap 进程之间走 MCP。
//! 不是 root 时没有隔离，但协议、计时通知、撤销都得通。

use qing_core::{Bus, CapProcess, Effect, Event, Risk};
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

fn proc_spec(name: &str) -> CapProcess {
    CapProcess {
        name: name.into(),
        command: env!("CARGO_BIN_EXE_qing-cap").into(),
        args: vec![name.into()],
        memory_mb: 32,
        network: false,
        uid: None,
        env: Default::default(),
        events: vec![],
        pushes_per_hour: 6,
        dir: None,
    }
}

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
    let bus = Bus::new();
    let mut rx = bus.subscribe();
    let specs: Vec<CapProcess> = qing_caps::NAMES.iter().map(|n| proc_spec(n)).collect();
    let (registry, procs) = qing_mcp::connect_all(&specs, &bus)
        .await
        .expect("能力进程起不来");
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
