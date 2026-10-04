//! 四个样板能力，一档一个：
//!
//! | 能力 | 档 | 痕迹 |
//! |---|---|---|
//! | `light.set` 调灯 | 本地可逆 | 可撤 |
//! | `timer.set` 计时 | 本地可逆 | 可撤（取消） |
//! | `flight.search` 查航班 | 远端可逆 | 无（只是查） |
//! | `order.place` 点外卖 | 不可逆 | 撤不了 |
//!
//! 这四个是样板，假的：灯是一个数字，航班是写死的表。真的在 [`real`] 里：
//!
//! | `weather.get` 查天气 | 远端可逆 | Open-Meteo，不要 key |
//! | `message.send` 发消息 | 不可逆 | 一个 webhook（ntfy.sh 之类） |

pub mod real;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use qing_core::{Bus, Capability, Effect, Event, Outcome, Registry, Risk, ToolSpec};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

/// 标准的一套，全放一个登记簿里（开发机上在核心进程里跑）。
pub fn standard(bus: &Bus) -> Registry {
    let mut r = Registry::new();
    for name in NAMES {
        add(&mut r, name, bus);
    }
    r
}

pub const NAMES: [&str; 7] = [
    "light", "timer", "flight", "order", "miles", "weather", "message",
];

/// 按名字登记一个。设备上每个名字是一个进程。
pub fn add(r: &mut Registry, name: &str, bus: &Bus) -> bool {
    match name {
        "light" => r.add(Light::default()),
        "timer" => r.add(Timer::new(bus.clone())),
        "flight" => r.add(Flight),
        "order" => r.add(Order),
        "miles" => r.add(Miles),
        "weather" => r.add(real::Weather),
        "message" => r.add(real::MessageSend),
        _ => return false,
    }
    true
}

// ---- 灯 ----

pub struct Light {
    level: Mutex<u8>,
}

impl Default for Light {
    fn default() -> Self {
        Light {
            level: Mutex::new(100),
        }
    }
}

#[async_trait]
impl Capability for Light {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "light.set".into(),
            description: "调节房间灯的亮度".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "brightness": { "type": "integer", "minimum": 0, "maximum": 100, "description": "0 关，100 最亮" }
                },
                "required": ["brightness"]
            }),
            risk: Risk::Local,
            preview: Some("灯调到 {brightness}%".into()),
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let now = args["brightness"]
            .as_u64()
            .ok_or_else(|| anyhow!("要有 brightness"))?
            .min(100) as u8;
        let prev = std::mem::replace(&mut *self.level.lock().unwrap(), now);
        Ok(Outcome {
            result: json!({ "prev": prev, "now": now }),
            summary: format!("灯 → {now}%"),
            effect: Effect::Reversible,
        })
    }

    async fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let prev = result["prev"]
            .as_u64()
            .ok_or_else(|| anyhow!("没记下之前的亮度"))? as u8;
        *self.level.lock().unwrap() = prev;
        Ok(format!("灯回到 {prev}%"))
    }
}

// ---- 计时器 ----

pub struct Timer {
    bus: Bus,
    next: AtomicU64,
    running: Arc<Mutex<HashMap<u64, JoinHandle<()>>>>,
}

impl Timer {
    pub fn new(bus: Bus) -> Self {
        Timer {
            bus,
            next: AtomicU64::new(1),
            running: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

#[async_trait]
impl Capability for Timer {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "timer.set".into(),
            description: "设一个倒计时，到点提醒".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "seconds": { "type": "integer", "minimum": 1 },
                    "label": { "type": "string", "description": "到点时说什么" }
                },
                "required": ["seconds"]
            }),
            risk: Risk::Local,
            preview: Some("计时 {seconds} 秒".into()),
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let seconds = args["seconds"]
            .as_u64()
            .ok_or_else(|| anyhow!("要有 seconds"))?
            .max(1);
        let label = args["label"].as_str().unwrap_or("时间到").to_string();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let bus = self.bus.clone();
        let fire_label = label.clone();
        let running = self.running.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
            // 到点了就不在“跑着的”里了，这样撤销会说“已经到点了”。
            running.lock().unwrap().remove(&id);
            bus.emit(Event::TimerFired(fire_label));
        });
        self.running.lock().unwrap().insert(id, handle);
        Ok(Outcome {
            result: json!({ "timer_id": id, "seconds": seconds, "label": label }),
            summary: format!("计时 {seconds} 秒"),
            effect: Effect::Reversible,
        })
    }

    async fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let id = result["timer_id"]
            .as_u64()
            .ok_or_else(|| anyhow!("没有 timer_id"))?;
        match self.running.lock().unwrap().remove(&id) {
            Some(h) => {
                h.abort();
                Ok("计时取消了".into())
            }
            None => Ok("那个计时已经到点了".into()),
        }
    }
}

// ---- 航班（假数据） ----

pub struct Flight;

#[async_trait]
impl Capability for Flight {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "flight.search".into(),
            description: "联网查航班".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "description": "目的地城市" },
                    "date": { "type": "string", "description": "哪天，如“明天”或 2026-10-05" }
                },
                "required": ["to"]
            }),
            risk: Risk::Remote,
            preview: Some("查去{to}的航班".into()),
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let to = args["to"]
            .as_str()
            .ok_or_else(|| anyhow!("要有目的地"))?
            .to_string();
        let date = args["date"].as_str().unwrap_or("今天").to_string();
        let flights = json!([
            { "no": "CA1302", "dep": "08:05", "arr": "14:40", "price": 1680 },
            { "no": "MU5102", "dep": "13:20", "arr": "19:55", "price": 1420 },
            { "no": "SQ802",  "dep": "16:45", "arr": "23:10", "price": 2150 }
        ]);
        let n = flights.as_array().map(|a| a.len()).unwrap_or(0);
        Ok(Outcome {
            result: json!({ "to": to, "date": date, "flights": flights }),
            summary: format!("查了{date}去{to}的航班，{n} 班"),
            effect: Effect::None,
        })
    }
}

// ---- 里程（假的；要的是“用你的账户”这件事本身：每次都得允许，一次性授权就是一次） ----

pub struct Miles;

#[async_trait]
impl Capability for Miles {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "miles.check".into(),
            description: "用你的航空账户查里程".into(),
            parameters: json!({ "type": "object", "properties": {} }),
            risk: Risk::Remote,
            preview: Some("用你的航空账户查里程".into()),
        }
    }

    async fn call(&self, _args: Value) -> Result<Outcome> {
        Ok(Outcome {
            result: json!({ "account": "CA****1234", "miles": 23450 }),
            summary: "查了航空里程：23450".into(),
            effect: Effect::None,
        })
    }
}

// ---- 外卖（假下单） ----

pub struct Order;

#[async_trait]
impl Capability for Order {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "order.place".into(),
            description: "点外卖并付款".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "item": { "type": "string", "description": "点什么" }
                },
                "required": ["item"]
            }),
            risk: Risk::Irreversible,
            preview: Some("点一份{item}并付款".into()),
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let item = args["item"].as_str().unwrap_or("外卖").to_string();
        let order_id = format!("O{}", chrono_free_id());
        Ok(Outcome {
            result: json!({ "order_id": order_id, "item": item, "eta_min": 35 }),
            summary: format!("点了{item}，35 分钟到"),
            effect: Effect::Permanent,
        })
    }
}

fn chrono_free_id() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() % 100_000)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn light_sets_and_undoes() {
        let l = Light::default();
        let o = l.call(json!({ "brightness": 30 })).await.unwrap();
        assert_eq!(*l.level.lock().unwrap(), 30);
        assert_eq!(o.effect, Effect::Reversible);
        let msg = l.undo(&json!({}), &o.result).await.unwrap();
        assert_eq!(*l.level.lock().unwrap(), 100);
        assert!(msg.contains("100"));
    }

    #[tokio::test]
    async fn order_cannot_be_undone() {
        let o = Order.call(json!({ "item": "咖啡" })).await.unwrap();
        assert_eq!(o.effect, Effect::Permanent);
        assert!(Order.undo(&json!({}), &o.result).await.is_err());
    }
}
