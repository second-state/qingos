//! 七个样板 app，一个 wasm 模块。装成哪个看清单里的名字（`host::name()`）。
//!
//! | 能力 | 档 | 痕迹 |
//! |---|---|---|
//! | `light.set` 调灯 | 本地可逆 | 可撤 |
//! | `timer.set` 计时 | 本地可逆 | 可撤（取消） |
//! | `flight.search` 查航班 | 远端可逆 | 无（只是查） |
//! | `miles.check` 查里程 | 远端可逆 | 无（要的是"用你的账户"：每次都得允许） |
//! | `order.place` 点外卖 | 不可逆 | 撤不了 |
//!
//! 这五个是样板，假的：灯是一个数字，航班是写死的表。真的在 [`real`] 里：
//!
//! | `weather.get` 查天气 | 远端可逆 | Open-Meteo，不要 key |
//! | `message.send` 发消息 | 不可逆 | 一个 webhook（ntfy.sh 之类） |
//!
//! 这些是**参考 app**，不是系统的一部分：系统不认"灯""航班"这些词。每个能力自己声明
//! 哪些话是找它的（`intents`）、有哪些设置项（`settings`）、结果长什么样（`Outcome.card`，见 docs/FACE.md）。

pub mod real;

use qapp::prelude::*;
use std::sync::Mutex;

pub const NAMES: [&str; 7] = ["light", "timer", "flight", "order", "miles", "weather", "message"];

/// 按名字装一个。不认识的名字返回 false。
pub fn add(app: &mut App, name: &str) -> bool {
    match name {
        "light" => app.add(Light::default()),
        "timer" => {
            app.add(Timer);
            // 重启之后接着等、过了点的补一声：host::after 自己记着（qapp），不用这里管。
            app.on_event(timer_event);
        }
        "flight" => app.add(Flight),
        "order" => app.add(Order),
        "miles" => app.add(Miles),
        "weather" => {
            app.add(real::Weather);
            app.on_event(real::weather_event);
        }
        "message" => app.add(real::MessageSend),
        _ => return false,
    }
    true
}

qapp::main!(|app| {
    let name = host::name();
    if !add(app, &name) {
        host::log(&format!("不认识的样板 {name}，能装的：{}", NAMES.join("、")));
    }
});

// ---- 灯 ----

pub struct Light {
    level: Mutex<u8>,
}

impl Default for Light {
    fn default() -> Self {
        Light { level: Mutex::new(100) }
    }
}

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

    fn call(&self, args: Value) -> Result<Outcome> {
        let now = args["brightness"].as_u64().ok_or_else(|| anyhow!("要有 brightness"))?.min(100) as u8;
        let prev = std::mem::replace(&mut *self.level.lock().unwrap(), now);
        // 本地动作：灯闪一下就够了，不出卡、不说话。
        Ok(Outcome::silent(json!({ "prev": prev, "now": now }), format!("灯 → {now}%"), Effect::Reversible))
    }

    fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let prev = result["prev"].as_u64().ok_or_else(|| anyhow!("没记下之前的亮度"))? as u8;
        *self.level.lock().unwrap() = prev;
        Ok(format!("灯回到 {prev}%"))
    }
}

// ---- 计时器 ----

/// 一个计时：到点的时刻（Unix 秒）和到点说什么。存在数据里，重启不丢。
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default)]
struct TimerRec {
    id: u64,
    label: String,
    fire_at: i64,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default)]
struct Timers {
    next: u64,
    items: Vec<TimerRec>,
}

static TIMERS: Mutex<Option<Timers>> = Mutex::new(None);

/// 测试替身的 host 是全局的：用它的测试排着跑（real.rs 的也用这把）。
#[cfg(test)]
static HOST: Mutex<()> = Mutex::new(());

fn timers() -> Timers {
    let mut g = TIMERS.lock().unwrap();
    if g.is_none() {
        *g = Some(host::data_read("timers.json").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    }
    g.clone().unwrap_or_default()
}

fn save_timers(t: &Timers) {
    if let Ok(b) = serde_json::to_vec(t) {
        let _ = host::data_write("timers.json", &b);
    }
    *TIMERS.lock().unwrap() = Some(t.clone());
}

/// 到点了：推一张卡（系统按节奏放；静音只画不念）。取消了的早就不在表里，不会推。
fn fire(id: u64, late: bool) {
    let mut t = timers();
    let Some(pos) = t.items.iter().position(|r| r.id == id) else { return };
    let r = t.items.remove(pos);
    save_timers(&t);
    host::push(Card::notice(fired_text(&r.label, late)));
}

/// 到点说的话。不再写「计时到了：」打头：标签常常自己就是「闹钟时间到了」，连起来说两遍（2026-10-28 板子上）。
fn fired_text(label: &str, late: bool) -> String {
    let text = if label == "时间到" { "计时到了".to_string() } else { format!("提醒你：{label}") };
    if late { format!("{text}（刚才关机时过的点）") } else { text }
}

pub struct Timer;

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
            // 长的句式在前："提醒我三十分钟后去机场"先于"三十分钟后提醒我"。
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

    fn call(&self, args: Value) -> Result<Outcome> {
        let now = host::local_now();
        // 钟点由这里换算：模型算"现在到明早八点几秒"常常算错。
        let at = args["at"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let seconds = match (at, args["seconds"].as_u64()) {
            (Some(at), _) => secs_until(at, now.naive_local())?,
            (None, Some(s)) => s,
            (None, None) => return Err(anyhow!("要有 seconds 或 at")),
        }
        .max(1);
        let label = args["label"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("时间到").to_string();
        let mut t = timers();
        t.next += 1;
        let id = t.next;
        t.items.push(TimerRec { id, label: label.clone(), fire_at: host::now().0 + seconds as i64 });
        save_timers(&t);
        // 到点运行时给一个 timer 事件，记号里带 id。
        host::after(seconds, &format!("timer:{id}"));
        // 账本里记下提醒的是什么："把那个航班提醒取消"靠这些字找回来。
        // 按钟点设的就说钟点："明天 08:00"比"十四小时四十五分一秒后"好懂。
        // 时间放前头：「提醒：闹钟时间到了（今天 16:00）」读着像已经响了（2026-10-28 板子上）。
        let when = match at {
            Some(at) => {
                let fire = now + chrono::Duration::seconds(seconds as i64);
                let day = if fire.date_naive() == now.date_naive() { "今天" } else { "明天" };
                format!("{day} {at} ")
            }
            None => format!("{}后", spoken::duration(seconds)),
        };
        let summary = if label == "时间到" && at.is_none() { format!("计时 {seconds} 秒") } else { format!("{when}提醒你：{label}") };
        Ok(Outcome::silent(json!({ "timer_id": id, "seconds": seconds, "label": label }), summary, Effect::Reversible))
    }

    fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let id = result["timer_id"].as_u64().ok_or_else(|| anyhow!("没有 timer_id"))?;
        let mut t = timers();
        match t.items.iter().position(|r| r.id == id) {
            Some(pos) => {
                t.items.remove(pos);
                save_timers(&t);
                host::cancel(&format!("timer:{id}"));
                Ok("计时取消了".into())
            }
            None => Ok("那个计时已经到点了".into()),
        }
    }
}

fn timer_event(ev: &Value) {
    if ev["kind"] != "timer" {
        return;
    }
    if let Some(id) = ev["tag"].as_str().and_then(|t| t.strip_prefix("timer:")).and_then(|s| s.parse::<u64>().ok()) {
        // 晚了一分钟以上：是关机的时候过的点，起来才补的。
        let late = timers().items.iter().find(|r| r.id == id).is_some_and(|r| host::now().0 - r.fire_at > 60);
        fire(id, late);
    }
}

/// 从 now 到下一个 HH:MM 有几秒；今天已经过了就是明天的。
fn secs_until(at: &str, now: chrono::NaiveDateTime) -> Result<u64> {
    let t = chrono::NaiveTime::parse_from_str(at, "%H:%M").map_err(|_| anyhow!("at 要是 HH:MM，比如 08:00"))?;
    let mut when = now.date().and_time(t);
    if when <= now {
        when += chrono::Duration::days(1);
    }
    Ok((when - now).num_seconds() as u64)
}

// ---- 航班（假数据） ----

pub struct Flight;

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

    fn call(&self, args: Value) -> Result<Outcome> {
        let to = args["to"].as_str().ok_or_else(|| anyhow!("要有目的地"))?.to_string();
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
                secondary: Some(format!("{} → {}", f["dep"].as_str().unwrap_or(""), f["arr"].as_str().unwrap_or(""))),
                badge: Some(format!("¥{}", f["price"].as_u64().unwrap_or(0))),
                key: None,
                done: false,
                section: None,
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
            .map(|f| format!("{}{}块", spoken::flight_no(f["no"].as_str().unwrap_or("")), spoken::cn_num(f["price"].as_u64().unwrap_or(0))))
            .collect();
        if cheap.len() == 2 {
            spoken.push_str(&format!("；最便宜的两班是{}，{}", cheap[0], cheap[1]));
        }
        spoken.push('。');
        let card = Card::list(format!("{date}去{to}的航班"), items, spoken);
        Ok(Outcome::with_card(json!({ "to": to, "date": date, "flights": flights }), format!("查了{date}去{to}的航班，{n} 班"), Effect::None, card))
    }
}

/// "明天去上海的航班""查下周去东京的机票""去北京的航班"（没说哪天就是今天）。
fn flight_intents() -> Vec<Intent> {
    let mut v = Vec::new();
    for date in ["今天", "明天", "后天", "下周", "下个月", "周末"] {
        for kw in ["航班", "机票"] {
            v.push(Intent::with(&format!("{date} 去 {{to:word}} {kw}"), json!({ "date": date })));
        }
    }
    for kw in ["航班", "机票"] {
        v.push(Intent::with(&format!("去 {{to:word}} {kw}"), json!({ "date": "今天" })));
    }
    v
}

// ---- 里程（假的；要的是"用你的账户"这件事本身：每次都得允许，一次性授权就是一次） ----

pub struct Miles;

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

    fn call(&self, _args: Value) -> Result<Outcome> {
        let miles = 23450u64;
        let card = Card::kv(
            "航空里程",
            vec![("账户".into(), "CA****1234".into()), ("里程".into(), miles.to_string())],
            format!("你的航空里程有{}。", spoken::cn_num(miles)),
        );
        Ok(Outcome::with_card(json!({ "account": "CA****1234", "miles": miles }), format!("查了航空里程：{miles}"), Effect::None, card))
    }
}

// ---- 外卖（假下单） ----

pub struct Order;

impl Capability for Order {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "order.place".into(),
            description: "点外卖并付款".into(),
            parameters: json!({
                "type": "object",
                "properties": { "item": { "type": "string", "description": "点什么" } },
                "required": ["item"]
            }),
            risk: Risk::Irreversible,
            preview: Some("点一份{item}并付款".into()),
            // "订一份上次那家的外卖"：item 会是"上次那家"，模型拿账本里上一次的参数换掉它。
            intents: vec![Intent::new("点 {item:word} 外卖"), Intent::new("订 {item:word} 外卖"), Intent::new("来 {item:word} 外卖")],
            settings: vec![],
            briefing: false,
        }
    }

    fn call(&self, args: Value) -> Result<Outcome> {
        let item = args["item"].as_str().unwrap_or("外卖").to_string();
        let order_id = format!("O{}", host::now().0.rem_euclid(100_000));
        let eta = 35u64;
        let card = Card::text(format!("下单了：{item}，大约 {eta} 分钟到"), format!("下单了，{item}，大约{}分钟到。", spoken::cn_num(eta)));
        Ok(Outcome::with_card(json!({ "order_id": order_id, "item": item, "eta_min": eta }), format!("点了{item}，{eta} 分钟到"), Effect::Permanent, card))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_clock_rolls_to_tomorrow() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 10, 6).unwrap().and_hms_opt(17, 11, 0).unwrap();
        assert_eq!(secs_until("08:00", now).unwrap(), (14 * 60 + 49) * 60);
        assert_eq!(secs_until("18:00", now).unwrap(), 49 * 60);
        assert!(secs_until("八点", now).is_err());
    }

    #[test]
    fn light_sets_and_undoes() {
        let l = Light::default();
        let o = l.call(json!({ "brightness": 30 })).unwrap();
        assert_eq!(*l.level.lock().unwrap(), 30);
        assert_eq!(o.effect, Effect::Reversible);
        let msg = l.undo(&json!({}), &o.result).unwrap();
        assert_eq!(*l.level.lock().unwrap(), 100);
        assert!(msg.contains("100"));
    }

    #[test]
    fn order_cannot_be_undone() {
        let o = Order.call(json!({ "item": "咖啡" })).unwrap();
        assert_eq!(o.effect, Effect::Permanent);
        assert!(Order.undo(&json!({}), &o.result).is_err());
    }

    #[test]
    fn fired_text_says_it_once() {
        assert_eq!(fired_text("闹钟时间到了", false), "提醒你：闹钟时间到了");
        assert_eq!(fired_text("时间到", false), "计时到了");
        assert_eq!(fired_text("喝水", true), "提醒你：喝水（刚才关机时过的点）");
    }

    #[test]
    fn timer_persists_and_cancels() {
        // real.rs 的测试会清空 host 的数据：排队，开头自己清干净。
        let _g = HOST.lock().unwrap_or_else(|e| e.into_inner());
        host::test::reset();
        *TIMERS.lock().unwrap() = None;
        let o = Timer.call(json!({ "seconds": 5, "label": "喝水" })).unwrap();
        let id = o.result["timer_id"].as_u64().unwrap();
        // 存下来了：清掉内存里的，再读还在。
        *TIMERS.lock().unwrap() = None;
        assert!(timers().items.iter().any(|r| r.id == id && r.label == "喝水"));
        assert_eq!(Timer.undo(&json!({}), &o.result).unwrap(), "计时取消了");
        assert!(timers().items.is_empty());
        assert_eq!(Timer.undo(&json!({}), &o.result).unwrap(), "那个计时已经到点了");
        // 到点：从表里拿掉。
        let o2 = Timer.call(json!({ "seconds": 1, "label": "泡面" })).unwrap();
        let id2 = o2.result["timer_id"].as_u64().unwrap();
        timer_event(&json!({ "kind": "timer", "tag": format!("timer:{id2}") }));
        assert!(timers().items.is_empty());
        assert!(id2 > id, "编号不回头");
    }
}
