//! 问「控制台口令」：设备一个数一个数念出来，全文记录里不记数字（ADR 0080 第 4 条）。

use qcore::{Bus, Config, Event, Registry, Runtime};
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn the_code_is_said_but_not_written_to_the_transcript() {
    let dir = std::env::temp_dir().join(format!("qing-code-said-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.storage.path = dir.join("qing.db").to_string_lossy().into_owned();
    cfg.console.code = "305918".into();
    let bus = Bus::new();
    let keys = qcore::Keys::new(&bus);
    let mut rt = Runtime::new(cfg, Arc::new(qcore::model::mock::MockModel), Registry::new(), bus.clone(), &keys).unwrap();
    let mut rx = bus.subscribe();
    rt.spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;
    bus.emit(Event::Request("控制台口令是多少".into()));
    let said = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(Event::Say(t)) = rx.recv().await {
                return t;
            }
        }
    })
    .await
    .expect("没念");
    assert_eq!(said, format!("{}三 零 五 九 一 八。", qcore::mind::CODE_SAID));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut all = String::new();
    for e in std::fs::read_dir(dir.join("transcripts")).into_iter().flatten().flatten() {
        all += &std::fs::read_to_string(e.path()).unwrap_or_default();
    }
    assert!(all.contains(qcore::mind::CODE_SAID), "记了念过：{all}");
    assert!(!all.contains("三 零 五"), "记录里有口令：{all}");
    let _ = std::fs::remove_dir_all(&dir);
}
