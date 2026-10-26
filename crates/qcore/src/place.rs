//! 所在地（docs/adr/0016）：设备放在哪。设备设置里存一份；没有就用配置里的默认值。
//!
//! 运行时开机 [`load`] 一次，人在屏上或控制台设了 [`save`]。app 那头（声明了 `location` 的）从 [`current`] 拿。
//! 地名换经纬度（[`search`]）只在人搜的时候调。

use crate::store::{NewEntry, Store};
use crate::Place;
use anyhow::{Context, Result};
use serde_json::Value;
use std::sync::RwLock;

/// 设置里的键。值是 [`Place`] 的 JSON。
pub const SETTING: &str = "device.place";

/// 现在的所在地。运行时一个进程一份：wasm app 的宿主函数从这里读，换了马上生效。
static CURRENT: RwLock<Option<Place>> = RwLock::new(None);

pub fn current() -> Option<Place> {
    CURRENT.read().ok().and_then(|p| p.clone())
}

fn put(p: Option<Place>) {
    if let Ok(mut c) = CURRENT.write() {
        *c = p;
    }
}

/// 开机读一次：设置里的优先，没有用配置里的默认值。返回读到的。
pub fn load(store: &Store, default: Option<&Place>) -> Option<Place> {
    let stored = store.setting(SETTING).ok().flatten().and_then(|v| serde_json::from_str::<Place>(&v).ok());
    let p = stored.or_else(|| default.cloned());
    put(p.clone());
    p
}

/// 人设了所在地：存进设置、记账、马上生效。`who` 是谁设的（`person:dragon`），`via` 是在哪设的（屏上、控制台）。
pub fn save(store: &Store, p: &Place, who: &str, via: &str) -> Result<()> {
    store.set_setting(SETTING, &serde_json::to_string(p)?)?;
    put(Some(p.clone()));
    store.append(NewEntry {
        actor: who.to_string(),
        on_behalf_of: who.to_string(),
        confirmed_by: None,
        capability: "system.place".into(),
        args: serde_json::to_value(p)?,
        result: serde_json::json!({}),
        summary: format!("{via}设了家在哪：{}", p.label()),
        effect: crate::Effect::None,
        undo_of: None,
        agent: None,
        model: None,
    })?;
    Ok(())
}

/// 搜一个地名：最多五个，人从里面点一个。`base` 是 Open-Meteo 格式的地名接口的根。
/// 发出去的只有人输的这几个字。
pub async fn search(base: &str, q: &str) -> Result<Vec<Place>> {
    let url = format!("{}/v1/search", base.trim_end_matches('/'));
    let v: Value = qnet::http_client()?
        .get(&url)
        .query(&[("name", q.trim()), ("count", "5"), ("language", "zh"), ("format", "json")])
        .send()
        .await
        .context("连不上地名接口")?
        .error_for_status()
        .context("地名接口出错")?
        .json()
        .await
        .context("地名接口回的不是 JSON")?;
    Ok(parse(&v))
}

/// 地名接口的回复 → 几个所在地。没坐标的不要。
fn parse(v: &Value) -> Vec<Place> {
    let s = |r: &Value, k: &str| r[k].as_str().unwrap_or("").to_string();
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Place {
                name: s(r, "name"),
                region: s(r, "admin1"),
                country: s(r, "country"),
                lat: r["latitude"].as_f64()?,
                lon: r["longitude"].as_f64()?,
            })
        })
        .filter(|p| !p.name.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz() -> Place {
        Place { name: "杭州".into(), region: "浙江".into(), country: "中国".into(), lat: 30.29, lon: 120.16 }
    }

    #[test]
    fn parses_open_meteo() {
        let v = serde_json::json!({ "results": [
            { "name": "杭州", "admin1": "浙江", "country": "中国", "latitude": 30.29, "longitude": 120.16 },
            { "name": "没坐标" },
        ]});
        assert_eq!(parse(&v), vec![hz()]);
        assert!(parse(&serde_json::json!({ "generationtime_ms": 0.1 })).is_empty());
    }

    #[test]
    fn label_skips_repeats() {
        assert_eq!(hz().label(), "杭州 · 浙江 · 中国");
        let bj = Place { name: "北京".into(), region: "北京".into(), country: "中国".into(), lat: 39.9, lon: 116.4 };
        assert_eq!(bj.label(), "北京 · 中国");
    }

    /// 设置里的优先，没有用配置的；设了马上生效，记一条账。
    #[test]
    fn stored_wins_and_save_takes_effect() {
        let store = Store::in_memory().unwrap();
        let bj = Place { name: "北京".into(), region: String::new(), country: String::new(), lat: 39.9, lon: 116.4 };
        assert_eq!(load(&store, Some(&bj)), Some(bj.clone()));
        save(&store, &hz(), "person:dragon", "屏上").unwrap();
        assert_eq!(current(), Some(hz()));
        assert_eq!(load(&store, Some(&bj)), Some(hz()));
        let e = store.recent(1).unwrap();
        assert_eq!(e[0].capability, "system.place");
    }
}
