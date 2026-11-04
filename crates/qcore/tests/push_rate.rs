//! 一个 app 一小时推卡超了 `pushes_per_hour`：超出的只画不念，不扔掉。人自己定的提醒不能不见了。

use qcore::model::mock::MockModel;
use qcore::{Bus, Card, Config, Event, Registry, Runtime};
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn cards_over_the_hourly_limit_are_drawn_not_spoken() {
    let bus = Bus::new();
    let mut rt = Runtime::new(Config::default(), Arc::new(MockModel), Registry::new(), bus.clone(), &qcore::Keys::new(&bus)).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    for i in 1..=7 {
        bus.emit(Event::Pushed(Card::notice(format!("提醒你：第{i}件")).with_from("timer")));
    }
    let (mut drawn, mut said) = (vec![], vec![]);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        match ev {
            Event::Card(c) => drawn.push(c.spoken),
            Event::Say(t) => said.push(t),
            _ => {}
        }
    }
    assert_eq!(drawn.len(), 7, "七张都画：{drawn:?}");
    assert!(said.iter().any(|s| s.contains("第6件")), "前六张念：{said:?}");
    assert!(!said.iter().any(|s| s.contains("第7件")), "第七张不念：{said:?}");
    bus.emit(Event::Quit);
}
