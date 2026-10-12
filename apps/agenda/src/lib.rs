//! 日程：擎的第一个 app（docs/APP.md 就是照它写的）。
//!
//! | 能力 | 档 | 干什么 |
//! |---|---|---|
//! | `agenda.list` | 远端可逆 | 今天 / 明天 / 后天有什么安排。简报里也念它 |
//! | `agenda.find` | 远端可逆 | "几点开会"：按关键字找一个安排 |
//!
//! 还有一件不是能力的事：订阅了 `tick`，开会前十分钟推一张卡；卡上有"再提醒我"，点了开始前再推一次。
//!
//! 设置项：`QING_CALENDAR_URL`（iCal / ICS 的私密链接）、`QING_AGENDA_REMIND_MIN`（提前几分钟，默认 10）。
//! 嘴上记的安排（`agenda.add`）存在 app 自己的数据里（local.json），查和提醒时和日历的合在一起；日历本身只读。

mod ics;

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, Timelike};
use qapp::prelude::*;
use std::sync::Mutex;

/// 日历的缓存：十五分钟取一次，查和提醒都用它。
#[derive(Default)]
struct Calendar {
    events: Vec<ics::Event>,
    /// 上次取的时间（Unix 秒）。
    fetched: Option<i64>,
    /// 已经提醒过的（开始时间 + 标题），别提醒两遍。
    reminded: Vec<String>,
    /// 最近提醒的那个安排："再提醒我"针对它。
    last_reminder: Option<ics::Event>,
}

static CAL: Mutex<Option<Calendar>> = Mutex::new(None);

fn with_cal<T>(f: impl FnOnce(&mut Calendar) -> T) -> T {
    let mut g = CAL.lock().unwrap();
    f(g.get_or_insert_with(Calendar::default))
}

/// 嘴上记的一个安排。存成 RFC 3339 的时间，带时区。
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct LocalEvent {
    id: String,
    summary: String,
    start: String,
}

fn local_events() -> Vec<LocalEvent> {
    host::data_read("local.json").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_local(list: &[LocalEvent]) -> Result<()> {
    host::data_write("local.json", &serde_json::to_vec(list)?)
}

fn as_ics(l: &LocalEvent) -> Option<ics::Event> {
    let start = DateTime::parse_from_rfc3339(&l.start).ok()?;
    Some(ics::Event { start, end: None, all_day: false, summary: l.summary.clone(), location: None })
}

/// 日历（远端，缓存十五分钟）加上嘴上记的，按时间排。没配日历地址就只有嘴上记的。
fn refresh(force: bool) -> Result<Vec<ics::Event>> {
    let mut all = refresh_calendar(force)?;
    all.extend(local_events().iter().filter_map(as_ics));
    all.sort_by_key(|e| e.start);
    Ok(all)
}

fn refresh_calendar(force: bool) -> Result<Vec<ics::Event>> {
    let now = host::now().0;
    if !force {
        if let Some(ev) = with_cal(|c| match c.fetched {
            Some(t) if now - t < 15 * 60 => Some(c.events.clone()),
            _ => None,
        }) {
            return Ok(ev);
        }
    }
    let Some(url) = host::setting("QING_CALENDAR_URL").filter(|u| !u.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let text = host::http_get(url.trim())?;
    let events = ics::parse(&text, host::local_now());
    // 对不上的时候好查：拿到多大的日历、里面几条 VEVENT、几条带重复、展开后眼前两个月有几次。
    host::log(&format!(
        "日历 {} 字节，{} 条安排（{} 条重复），往后两个月里 {} 次",
        text.len(),
        text.matches("BEGIN:VEVENT").count(),
        text.matches("\nRRULE").count(),
        events.len()
    ));
    with_cal(|c| {
        c.events = events.clone();
        c.fetched = Some(now);
    });
    Ok(events)
}

fn day_offset(day: &str) -> i64 {
    match day.trim() {
        "明天" => 1,
        "后天" => 2,
        "昨天" => -1,
        _ => 0,
    }
}

fn on_day(events: &[ics::Event], date: NaiveDate) -> Vec<ics::Event> {
    events.iter().filter(|e| e.start.date_naive() == date).cloned().collect()
}

/// "上午十点""下午两点半""晚上八点零五分"。
fn spoken_clock(t: &DateTime<FixedOffset>) -> String {
    let (h, m) = (t.hour(), t.minute());
    let (part, h12) = match h {
        0..=5 => ("凌晨", if h == 0 { 12 } else { h }),
        6..=11 => ("上午", h),
        12 => ("中午", 12),
        13..=17 => ("下午", h - 12),
        _ => ("晚上", h - 12),
    };
    let hour = if h12 == 2 { "两".to_string() } else { spoken::cn_num(h12 as u64) };
    match m {
        0 => format!("{part}{hour}点"),
        30 => format!("{part}{hour}点半"),
        1..=9 => format!("{part}{hour}点零{}分", spoken::cn_num(m as u64)),
        _ => format!("{part}{hour}点{}分", spoken::cn_num(m as u64)),
    }
}

fn item(e: &ics::Event) -> ListItem {
    ListItem {
        primary: if e.all_day { format!("全天  {}", e.summary) } else { format!("{}  {}", e.start.format("%H:%M"), e.summary) },
        secondary: e.location.clone(),
        badge: e.end.filter(|_| !e.all_day).map(|t| format!("到 {}", t.format("%H:%M"))),
        key: None,
        done: false,
        section: None,
    }
}

fn spoken_list(day: &str, events: &[ics::Event]) -> String {
    if events.is_empty() {
        return format!("{day}没有安排。");
    }
    let parts: Vec<String> = events
        .iter()
        .map(|e| if e.all_day { format!("全天{}", e.summary) } else { format!("{}{}", spoken_clock(&e.start), e.summary) })
        .collect();
    let n = if events.len() == 2 { "两".to_string() } else { spoken::cn_num(events.len() as u64) };
    format!("{day}{n}个安排：{}。", parts.join("，"))
}

// ---- 今天有什么安排 ----

struct List;

impl Capability for List {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "agenda.list",
            "联网查日程",
            json!({
                "type": "object",
                "properties": { "day": { "type": "string", "description": "今天 / 明天 / 后天，不写就是今天" } }
            }),
        )
        .risk(Risk::Remote)
        .preview("联网查日程")
        .intent_with("今天 有什么 安排", json!({ "day": "今天" }))
        .intent_with("明天 有什么 安排", json!({ "day": "明天" }))
        .intent_with("后天 有什么 安排", json!({ "day": "后天" }))
        .intent_with("今天 的 日程", json!({ "day": "今天" }))
        .intent_with("明天 的 日程", json!({ "day": "明天" }))
        .intent_with("日程", json!({ "day": "今天" }))
        .setting(SettingSpec::secret("QING_CALENDAR_URL", "日历地址", "iCal / ICS 的私密链接。Google 日历在「设置 → 日历的集成 → 私密地址」"))
        .setting(SettingSpec::text("QING_AGENDA_REMIND_MIN", "开会前几分钟提醒", "默认 10"))
        .briefing()
    }

    fn call(&self, args: Value) -> Result<Outcome> {
        let day = args["day"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("今天").to_string();
        let date = (host::local_now() + chrono::Duration::days(day_offset(&day))).date_naive();
        let events = on_day(&refresh(false)?, date);
        let items: Vec<ListItem> = events.iter().map(item).collect();
        let title = format!("{day} {}月{}日", date.month(), date.day());
        let card = Card::list("agenda", title, items, spoken_list(&day, &events));
        Ok(Outcome::with_card(
            json!({ "day": day, "date": date.to_string(), "events": events.iter().map(ev_json).collect::<Vec<_>>() }),
            format!("查了{day}的日程：{} 个安排", events.len()),
            Effect::None,
            card,
        ))
    }
}

fn ev_json(e: &ics::Event) -> Value {
    json!({
        "start": e.start.to_rfc3339(),
        "end": e.end.map(|t| t.to_rfc3339()),
        "all_day": e.all_day,
        "summary": e.summary,
        "location": e.location,
    })
}

// ---- 记一个安排 ----

struct Add;

impl Capability for Add {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "agenda.add",
            "记一个安排（存在本机，不写进日历）",
            json!({
                "type": "object",
                "properties": {
                    "what": { "type": "string", "description": "什么事：开会、牙医" },
                    "day": { "type": "string", "description": "今天 / 明天 / 后天，不写就是今天" },
                    "hour": { "type": "integer", "description": "几点，0 到 23" },
                    "minute": { "type": "integer", "description": "几分，不写是 0" }
                },
                "required": ["what", "hour"]
            }),
        )
        .risk(Risk::Local)
        .preview("记安排：{what}")
        // 「记一个安排：明天十点开会」「加一个安排十点半牙医」。带天的在前：没说天的，词槽是空的对不上，落到后一条。
        .intent("记 一个 安排 {day:word} {hour:number} 点 {what:text}")
        .intent("记 一个 安排 {hour:number} 点 {what:text}")
        .intent("加 一个 安排 {day:word} {hour:number} 点 {what:text}")
        .intent("加 一个 安排 {hour:number} 点 {what:text}")
    }

    fn call(&self, args: Value) -> Result<Outcome> {
        let mut what = args["what"].as_str().map(str::trim).unwrap_or("").to_string();
        let day = args["day"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("今天").to_string();
        let mut hour = args["hour"].as_u64().ok_or_else(|| anyhow!("几点"))? as u32;
        let mut minute = args["minute"].as_u64().unwrap_or(0) as u32;
        // 「十点半开会」：半落在事情前面。「下午三点」：说了下午、晚上就按 24 小时算。
        if let Some(rest) = what.strip_prefix('半') {
            minute = 30;
            what = rest.trim().to_string();
        }
        if (day.contains("下午") || day.contains("晚上")) && hour < 12 {
            hour += 12;
        }
        if what.is_empty() {
            bail!("什么事");
        }
        if hour > 23 || minute > 59 {
            bail!("时间不对：{hour} 点 {minute} 分");
        }
        let day_word = day.trim_start_matches(['下', '午', '晚', '上', '早']).to_string();
        let now = host::local_now();
        let date = (now + chrono::Duration::days(day_offset(if day_word.is_empty() { "今天" } else { &day_word }))).date_naive();
        let start = date
            .and_hms_opt(hour, minute, 0)
            .and_then(|t| t.and_local_timezone(*now.offset()).single())
            .ok_or_else(|| anyhow!("时间不对"))?;
        let mut list = local_events();
        // 同一秒记两条也不能同 id：撤销是按 id 去的。
        let ev = LocalEvent { id: format!("a{}-{}", host::now().0, list.len()), summary: what.clone(), start: start.to_rfc3339() };
        list.push(ev.clone());
        list.retain(|e| DateTime::parse_from_rfc3339(&e.start).map(|t| t > now - chrono::Duration::days(1)).unwrap_or(false));
        save_local(&list)?;
        let when = if day_word == "明天" || day_word == "后天" { day_word.clone() } else { "今天".to_string() };
        let spoken = format!("记下了，{when}{}{what}。", spoken_clock(&start));
        Ok(Outcome::with_card(
            json!({ "id": ev.id, "summary": what, "start": ev.start }),
            format!("记了安排：{when} {} {what}", start.format("%H:%M")),
            Effect::Reversible,
            Card::kv("agenda", what.clone(), vec![("时间".into(), format!("{when} {}", start.format("%H:%M")))], spoken),
        ))
    }

    fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let id = result["id"].as_str().ok_or_else(|| anyhow!("没记下是哪条"))?;
        let mut list = local_events();
        let before = list.len();
        list.retain(|e| e.id != id);
        if list.len() == before {
            bail!("那条安排已经不在了");
        }
        save_local(&list)?;
        Ok(format!("去掉了安排：{}", result["summary"].as_str().unwrap_or("")))
    }
}

// ---- 几点开会 ----

struct Find;

impl Capability for Find {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "agenda.find",
            "联网查某个安排是几点",
            json!({
                "type": "object",
                "properties": { "what": { "type": "string", "description": "找什么：开会、牙医、小明" } },
                "required": ["what"]
            }),
        )
        .risk(Risk::Remote)
        .preview("联网查日程")
        .intent("几点 {what:text}")
        .intent("{what:word} 是 几点")
    }

    fn call(&self, args: Value) -> Result<Outcome> {
        let what = args["what"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("找什么"))?;
        let needle = what.trim_end_matches(['？', '?', '啊', '呀']).to_string();
        let now = host::local_now();
        let events = refresh(false)?;
        let hit = find(&events, &needle, now);
        let (card, summary, result) = match hit {
            Some(e) => {
                let when = if e.start.date_naive() == now.date_naive() {
                    format!("今天{}", spoken_clock(&e.start))
                } else if e.start.date_naive() == (now + chrono::Duration::days(1)).date_naive() {
                    format!("明天{}", spoken_clock(&e.start))
                } else {
                    format!("{}月{}日{}", spoken::cn_num(e.start.month() as u64), spoken::cn_num(e.start.day() as u64), spoken_clock(&e.start))
                };
                let mut pairs = vec![("时间".to_string(), e.start.format("%m-%d %H:%M").to_string())];
                if let Some(l) = &e.location {
                    pairs.push(("地点".into(), l.clone()));
                }
                let spoken = match &e.location {
                    Some(l) => format!("{}，{when}，在{l}。", e.summary),
                    None => format!("{}，{when}。", e.summary),
                };
                (
                    Card::kv("agenda", e.summary.clone(), pairs, spoken),
                    format!("查了日程：{}在{}", e.summary, e.start.format("%m-%d %H:%M")),
                    json!({ "found": ev_json(e) }),
                )
            }
            None => (
                Card::text("agenda", format!("日程里没有「{needle}」"), format!("日程里没找到{needle}。")),
                format!("查了日程：没有{needle}"),
                json!({ "found": null }),
            ),
        };
        Ok(Outcome::with_card(result, summary, Effect::None, card))
    }
}

/// 还没过去的安排里找一个：标题里有原话的先算，再是原话里有标题的，最后才是"会""医"这种单字对上。
/// 不分先后的话"周例会"会被更早的"早会"抢走。
fn find<'a>(events: &'a [ics::Event], needle: &str, now: DateTime<FixedOffset>) -> Option<&'a ics::Event> {
    let upcoming = || events.iter().filter(move |e| e.end.unwrap_or(e.start) >= now - chrono::Duration::hours(1));
    upcoming()
        .find(|e| e.summary.contains(needle))
        .or_else(|| upcoming().find(|e| needle.contains(&e.summary)))
        .or_else(|| upcoming().find(|e| keyword_hit(&e.summary, needle)))
}

/// "开会"对得上"产品周会"：两个字里有一个在标题里。
fn keyword_hit(summary: &str, needle: &str) -> bool {
    let stems = ["会", "医", "课", "飞", "车", "饭"];
    stems.iter().any(|s| needle.contains(s) && summary.contains(s))
}

// ---- 开会前提醒（订阅 tick）、卡上的动作 ----

fn on_event(ev: &Value) {
    match ev["kind"].as_str() {
        Some("tick") => on_tick(),
        // 人点了"再提醒我"：到开始前一分钟再推一次（没剩那么多就马上）。
        Some("action") if ev["key"] == "snooze" => {
            let Some(e) = with_cal(|c| c.last_reminder.clone()) else { return };
            host::push(Card::notice("agenda", format!("好，{}开始前再提醒。", e.summary)));
            let left = (e.start - host::local_now()).num_seconds().max(0);
            host::after(left.saturating_sub(60).max(3) as u64, &format!("start:{}", e.summary));
        }
        Some("timer") => {
            if let Some(name) = ev["tag"].as_str().and_then(|t| t.strip_prefix("start:")) {
                host::push(Card::notice("agenda", format!("该开始了：{name}")));
            }
        }
        _ => {}
    }
}

fn on_tick() {
    let ahead: i64 = host::setting("QING_AGENDA_REMIND_MIN").and_then(|v| v.trim().parse().ok()).unwrap_or(10);
    let Ok(events) = refresh(false) else { return };
    let now = host::local_now();
    for e in events.iter().filter(|e| !e.all_day) {
        let secs = (e.start - now).num_seconds();
        // 进了提前量就推一次（tick 一分钟一次），还剩几分钟按实际说。
        if secs <= 0 || secs > ahead * 60 {
            continue;
        }
        let left = (secs + 59) / 60;
        let key = format!("{}|{}", e.start.to_rfc3339(), e.summary);
        let seen = with_cal(|c| {
            if c.reminded.contains(&key) {
                true
            } else {
                c.reminded.push(key);
                c.last_reminder = Some(e.clone());
                false
            }
        });
        if seen {
            continue;
        }
        let body = match &e.location {
            Some(l) => format!("{left}分钟后：{}（{l}）", e.summary),
            None => format!("{left}分钟后：{}", e.summary),
        };
        let spoken = match &e.location {
            Some(l) => format!("{}分钟后{}，在{l}。", spoken::cn_num(left as u64), e.summary),
            None => format!("{}分钟后{}。", spoken::cn_num(left as u64), e.summary),
        };
        // 卡上两个动作：知道了（没事）、再提醒我（开始前再推一次）。到点的事：人在说话也不攒，现在就放。
        host::push(Card::notice("agenda", body).with_spoken(spoken).with_actions(&[("ok", "知道了"), ("snooze", "再提醒我")]).urgent());
    }
}

qapp::main!(|app| {
    app.add(List);
    app.add(Find);
    app.add(Add);
    app.on_event(on_event);
});

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn local() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    #[test]
    fn clocks_in_words() {
        let t = |h, m| local().with_ymd_and_hms(2026, 10, 5, h, m, 0).unwrap();
        assert_eq!(spoken_clock(&t(10, 0)), "上午十点");
        assert_eq!(spoken_clock(&t(14, 30)), "下午两点半");
        assert_eq!(spoken_clock(&t(20, 5)), "晚上八点零五分");
        assert_eq!(spoken_clock(&t(12, 15)), "中午十二点十五分");
    }

    #[test]
    fn find_prefers_exact_title() {
        let ev = |d, h, name: &str| ics::Event {
            start: local().with_ymd_and_hms(2026, 10, d, h, 0, 0).unwrap(),
            end: None,
            all_day: false,
            summary: name.into(),
            location: None,
        };
        let events = [ev(7, 9, "早会"), ev(7, 12, "MomentAI周例会")];
        let now = local().with_ymd_and_hms(2026, 10, 6, 17, 0, 0).unwrap();
        assert_eq!(find(&events, "周例会", now).unwrap().summary, "MomentAI周例会");
        assert_eq!(find(&events, "开会", now).unwrap().summary, "早会");
    }

    #[test]
    fn list_spoken() {
        assert_eq!(spoken_list("今天", &[]), "今天没有安排。");
    }
}
