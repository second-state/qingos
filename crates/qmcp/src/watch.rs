//! app 的现况：app 交给系统的最新一份自己的样子（JSON），给开发机上的人看。控制台的 `GET /api/watch?app=名字` 给出去。
//! 只留最新一份，在内存里：不存盘、不进日志、不给模型。一份最长 [`MAX`] 字节。

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

/// 一份最长几个字节。
pub const MAX: usize = 16 * 1024;

static LATEST: LazyLock<Mutex<HashMap<String, (Value, Instant)>>> = LazyLock::new(Default::default);

/// 记下 `app` 最新的一份，换掉上一份。
pub fn set(app: &str, v: Value) {
    LATEST.lock().unwrap().insert(app.to_string(), (v, Instant::now()));
}

/// `app` 最新的一份，和它是多少毫秒前交的。没交过回 None。
pub fn get(app: &str) -> Option<(Value, u64)> {
    LATEST.lock().unwrap().get(app).map(|(v, at)| (v.clone(), at.elapsed().as_millis() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_latest() {
        assert!(get("watch-test").is_none());
        set("watch-test", serde_json::json!({"n": 1}));
        set("watch-test", serde_json::json!({"n": 2}));
        let (v, ms) = get("watch-test").unwrap();
        assert_eq!(v["n"], 2);
        assert!(ms < 1000);
    }
}
