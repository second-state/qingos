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
//!
//! 这些是**参考应用**，不是系统的一部分：系统不认“灯”“航班”这些词。每个能力自己声明
//! 哪些话是找它的（`intents`）、有哪些设置项（`settings`）、结果长什么样（`Outcome.card`，见 docs/FACE.md）。
//! 换一套 App，系统一行不用改。

pub mod real;
pub use qing_app::spoken;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use qing_core::{
    Bus, Capability, Card, Effect, Event, Intent, ListItem, Outcome, Registry, Risk, ToolSpec,
};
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
            intents: vec![
                Intent::new("灯 调到 {brightness:percent}"),
                Intent::with("关灯", json!({ "brightness": 0 })),
                Intent::with("开灯", json!({ "brightness": 100 })),
                Intent::with("灯 关", json!({ "brightness": 0 })),
                Intent::with("灯 开", json!({ "brightness": 100 })),
                Intent::with("灯 一半", json!({ "brightness": 50 })),
                Intent::with("灯 最亮", json!({ "brightness": 100 })),
                Intent::with("灯 暗", json!({ "brightness": 30 })),
                Intent::with("灯 亮", json!({ "brightness": 100 })),
            ],
            settings: vec![],
            briefing: false,
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let now = args["brightness"]
            .as_u64()
            .ok_or_else(|| anyhow!("要有 brightness"))?
            .min(100) as u8;
        let prev = std::mem::replace(&mut *self.level.lock().unwrap(), now);
        // 本地动作：灯闪一下就够了，不出卡、不说话。
        Ok(Outcome::silent(
            json!({ "prev": prev, "now": now }),
            format!("灯 → {now}%"),
            Effect::Reversible,
        ))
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
                    "seconds": { "type": "integer", "minimum": 1, "description": "多少秒后（“十分钟后”这种）" },
                    "at": { "type": "string", "description": "几点，24 小时制 HH:MM（“明天早上八点”就给 08:00）；已经过了就是明天。和 seconds 给一个" },
                    "label": { "type": "string", "description": "到点时说什么" }
                }
            }),
            risk: Risk::Local,
            preview: Some("计时 {seconds} 秒".into()),
            // 长的句式在前：“提醒我三十分钟后去机场”先于“三十分钟后提醒我”。
            intents: vec![
                Intent::new("提醒我 {seconds:duration} 后 {label:text}"),
                Intent::new("{seconds:duration} 后 提醒我 {label:text}"),
                Intent::new("{seconds:duration} 后 提醒我"),
                Intent::new("{seconds:duration} 后 叫我 {label:text}"),
                Intent::new("{seconds:duration} 后 叫我"),
                Intent::new("倒计时 {seconds:duration}"),
                Intent::new("计时 {seconds:duration}"),
            ],
            settings: vec![],
            briefing: false,
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        // 钟点由这里换算：模型算“现在到明早八点几秒”常常算错。
        let at = args["at"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let seconds = match (at, args["seconds"].as_u64()) {
            (Some(at), _) => secs_until(at, chrono::Local::now().naive_local())?,
            (None, Some(s)) => s,
            (None, None) => return Err(anyhow!("要有 seconds 或 at")),
        }
        .max(1);
        let label = args["label"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("时间到")
            .to_string();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let bus = self.bus.clone();
        let fire_label = label.clone();
        let running = self.running.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
            // 到点了就不在“跑着的”里了，这样撤销会说“已经到点了”。
            running.lock().unwrap().remove(&id);
            // 到点了：推一张卡（系统按节奏放；静音只画不念）。
            bus.emit(Event::Pushed(Card::notice(
                "timer",
                format!("计时到了：{fire_label}"),
            )));
        });
        self.running.lock().unwrap().insert(id, handle);
        // 账本里记下提醒的是什么：“把那个航班提醒取消”靠这些字找回来。
        // 按钟点设的就说钟点：“明天 08:00”比“十四小时四十五分一秒后”好懂。
        let when = match at {
            Some(at) => {
                let now = chrono::Local::now();
                let fire = now + chrono::Duration::seconds(seconds as i64);
                let day = if fire.date_naive() == now.date_naive() {
                    "今天"
                } else {
                    "明天"
                };
                format!("{day} {at}")
            }
            None => format!("{}后", spoken::duration(seconds)),
        };
        let summary = if label == "时间到" && at.is_none() {
            format!("计时 {seconds} 秒")
        } else {
            format!("提醒：{label}（{when}）")
        };
        Ok(Outcome::silent(
            json!({ "timer_id": id, "seconds": seconds, "label": label }),
            summary,
            Effect::Reversible,
        ))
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

/// 从 now 到下一个 HH:MM 有几秒；今天已经过了就是明天的。
fn secs_until(at: &str, now: chrono::NaiveDateTime) -> Result<u64> {
    let t = chrono::NaiveTime::parse_from_str(at, "%H:%M")
        .map_err(|_| anyhow!("at 要是 HH:MM，比如 08:00"))?;
    let mut when = now.date().and_time(t);
    if when <= now {
        when += chrono::Duration::days(1);
    }
    Ok((when - now).num_seconds() as u64)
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
            intents: flight_intents(),
            settings: vec![],
            briefing: false,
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
        let list = flights.as_array().cloned().unwrap_or_default();
        let n = list.len();
        // 卡：一班一条。念的话：最早一班，再报最便宜的两班；航班号拆开念，时间用汉字。
        let items: Vec<ListItem> = list
            .iter()
            .map(|f| ListItem {
                primary: f["no"].as_str().unwrap_or("").to_string(),
                secondary: Some(format!(
                    "{} → {}",
                    f["dep"].as_str().unwrap_or(""),
                    f["arr"].as_str().unwrap_or("")
                )),
                badge: Some(format!("¥{}", f["price"].as_u64().unwrap_or(0))),
                key: None
            })
            .collect();
        let mut spoken = match list.first() {
            Some(first) => format!(
                "{date}去{to}最早一班{}，{}起飞，一共{}班",
                spoken::flight_no(first["no"].as_str().unwrap_or("")),
                spoken::clock(first["dep"].as_str().unwrap_or("")),
                spoken::cn_num(n as u64)
            ),
            None => format!("{date}去{to}没有航班"),
        };
        let mut by_price: Vec<&Value> = list.iter().collect();
        by_price.sort_by_key(|f| f["price"].as_u64().unwrap_or(u64::MAX));
        let cheap: Vec<String> = by_price
            .iter()
            .take(2)
            .map(|f| {
                format!(
                    "{}{}块",
                    spoken::flight_no(f["no"].as_str().unwrap_or("")),
                    spoken::cn_num(f["price"].as_u64().unwrap_or(0))
                )
            })
            .collect();
        if cheap.len() == 2 {
            spoken.push_str(&format!("；最便宜的两班是{}，{}", cheap[0], cheap[1]));
        }
        spoken.push('。');
        let card = Card::list("flight", format!("{date}去{to}的航班"), items, spoken);
        Ok(Outcome::with_card(
            json!({ "to": to, "date": date, "flights": flights }),
            format!("查了{date}去{to}的航班，{n} 班"),
            Effect::None,
            card,
        ))
    }
}

/// “明天去上海的航班”“查下周去东京的机票”“去北京的航班”（没说哪天就是今天）。
fn flight_intents() -> Vec<Intent> {
    let mut v = Vec::new();
    for date in ["今天", "明天", "后天", "下周", "下个月", "周末"] {
        for kw in ["航班", "机票"] {
            v.push(Intent::with(
                &format!("{date} 去 {{to:word}} {kw}"),
                json!({ "date": date }),
            ));
        }
    }
    for kw in ["航班", "机票"] {
        v.push(Intent::with(
            &format!("去 {{to:word}} {kw}"),
            json!({ "date": "今天" }),
        ));
    }
    v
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
            intents: vec![Intent::new("里程")],
            settings: vec![],
            briefing: false,
        }
    }

    async fn call(&self, _args: Value) -> Result<Outcome> {
        let miles = 23450u64;
        let card = Card::kv(
            "miles",
            "航空里程",
            vec![
                ("账户".into(), "CA****1234".into()),
                ("里程".into(), miles.to_string()),
            ],
            format!("你的航空里程有{}。", spoken::cn_num(miles)),
        );
        Ok(Outcome::with_card(
            json!({ "account": "CA****1234", "miles": miles }),
            format!("查了航空里程：{miles}"),
            Effect::None,
            card,
        ))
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
            // “订一份上次那家的外卖”：item 会是“上次那家”，模型拿账本里上一次的参数换掉它。
            intents: vec![
                Intent::new("点 {item:word} 外卖"),
                Intent::new("订 {item:word} 外卖"),
                Intent::new("来 {item:word} 外卖"),
            ],
            settings: vec![],
            briefing: false,
        }
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let item = args["item"].as_str().unwrap_or("外卖").to_string();
        let order_id = format!("O{}", chrono_free_id());
        let eta = 35u64;
        let card = Card::text(
            "order",
            format!("下单了：{item}，大约 {eta} 分钟到"),
            format!("下单了，{item}，大约{}分钟到。", spoken::cn_num(eta)),
        );
        Ok(Outcome::with_card(
            json!({ "order_id": order_id, "item": item, "eta_min": eta }),
            format!("点了{item}，{eta} 分钟到"),
            Effect::Permanent,
            card,
        ))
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

    #[test]
    fn at_clock_rolls_to_tomorrow() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 10, 6)
            .unwrap()
            .and_hms_opt(17, 11, 0)
            .unwrap();
        assert_eq!(secs_until("08:00", now).unwrap(), (14 * 60 + 49) * 60);
        assert_eq!(secs_until("18:00", now).unwrap(), 49 * 60);
        assert!(secs_until("八点", now).is_err());
    }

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
