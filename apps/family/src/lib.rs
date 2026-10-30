//! 家庭时光屏：子女在远端设提醒、传照片；设备到点提醒爸妈，父母点「已完成」或「稍后提醒」，结果回传。
//!
//! 全部数据在自己的数据里：断网也照常提醒，联网后补传。每分钟一个 tick：到点的提醒推卡、换一张照片、隔几分钟同步一次。
//! 这是第一个只看 docs/APP.md 写的 app，写的时候遇到的问题记在 docs/research/first-app-2026-10-08.md。

use qapp::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

mod phone;

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Reminder {
    id: String,
    /// 爸爸 / 妈妈 / 两人。
    who: String,
    what: String,
    /// HH:MM。
    at: String,
    /// daily / once / weekly。
    repeat: String,
    /// once 的日期 YYYY-MM-DD。
    #[serde(default)]
    date: Option<String>,
    /// weekly 的星期几：1 是星期一，7 是星期日。
    #[serde(default)]
    days: Vec<u8>,
    /// 哪几天点过「已完成」。
    #[serde(default)]
    done: Vec<String>,
    /// 「稍后提醒」推到几点（HH:MM）。
    #[serde(default)]
    snooze: Option<String>,
    /// 到点念的声音：服务端提前合成的 WAV 文件名，同步时下下来存着。没有就只有文字。
    #[serde(default)]
    sound: Option<String>,
    /// 这个人自己嘴上加的（不是子女设的）。
    #[serde(default)]
    local: bool,
    /// 到点要响、要确认；false 是只在清单里显示的备忘。
    #[serde(default = "yes")]
    remind: bool,
    /// 说明，点开条目看。
    #[serde(default)]
    note: String,
}

fn yes() -> bool {
    true
}

impl Default for Reminder {
    fn default() -> Self {
        Reminder { id: String::new(), who: String::new(), what: String::new(), at: String::new(), repeat: String::new(), date: None, days: vec![], done: vec![], snooze: None, sound: None, local: false, remind: true, note: String::new() }
    }
}
impl Reminder {
    /// 这一天（YYYY-MM-DD）有没有这条。
    fn on(&self, day: &str) -> bool {
        match self.repeat.as_str() {
            "once" => self.date.as_deref() == Some(day),
            "weekly" => chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok_and(|d| self.days.contains(&(chrono::Datelike::weekday(&d).number_from_monday() as u8))),
            _ => true,
        }
    }
}

fn twenty() -> u32 {
    20
}

/// 要回传给子女的一条结果。
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Outbox {
    id: String,
    /// 哪一次发生：id@日期@时间。子女端按它去重，重发不会记两条。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    occurrence: Option<String>,
    action: String,
    at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct State {
    reminders: Vec<Reminder>,
    photos: Vec<String>,
    photo_idx: usize,
    outbox: Vec<Outbox>,
    synced_at: Option<String>,
    /// 已经响过的：id@日期@时间，防重。换天时没确认的按它报「没有确认」。
    #[serde(default)]
    fired: Vec<String>,
    /// 「稍后提醒」推几分钟，子女端设置的。
    #[serde(default = "twenty")]
    snooze_minutes: u32,
    /// 同步到了子女端的第几版。
    #[serde(default)]
    plan_version: u64,
    /// 上次 tick 是哪天：换天要结账。
    #[serde(default)]
    last_day: String,
    /// 设备的口令：拿配对码跟服务端换的。没有就不带（本机的假服务端不要）。
    #[serde(default)]
    token: Option<String>,
    /// 口令、待传的是哪个服务端的。设置里换了地址，它们就作废。
    #[serde(default)]
    server: Option<String>,
    /// 试过、不对的配对码：同一个码不再每分钟去试。
    #[serde(default)]
    bad_code: String,
    /// 家庭的名字，配对时服务端给的。
    #[serde(default)]
    family: String,
    /// 每条提醒第一次收到是哪天几点（"YYYY-MM-DD HH:MM"）：那之前已经过了的点不补响（刚加的、改过钟点的）。
    #[serde(default)]
    first_seen: std::collections::BTreeMap<String, String>,
    /// 照片的说明：「名字@版本」→ 子女写的那句。
    #[serde(default)]
    captions: std::collections::BTreeMap<String, String>,
    /// 计划里还没看的捎话：捎话 id → 卡上要的。点「再听一遍」照它再推一次卡。
    #[serde(default)]
    said: std::collections::BTreeMap<String, Said>,
    /// 爸妈录的、还没传出去的语音。和 outbox 分开：一段一个请求，传成一段去一段。
    #[serde(default)]
    voices: Vec<Voice>,
}

/// 爸妈录的一段：屏上起的 id（服务端按它去重）、几点录的、几秒。声音在 app 数据的 `voice-<id>.wav`。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Voice {
    id: String,
    at: String,
    secs: u64,
}

fn voice_key(id: &str) -> String {
    format!("voice-{id}.wav")
}

/// 一条捎话：谁捎的、说的什么、几秒（手机上录的语音才有，没有字）、声音存在哪（app 数据的键）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
struct Said {
    from: String,
    text: String,
    #[serde(default)]
    secs: Option<u64>,
    #[serde(default)]
    sound: Option<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static TICKS: AtomicU64 = AtomicU64::new(0);

fn state() -> State {
    let mut g = STATE.lock().unwrap();
    if g.is_none() {
        *g = Some(host::data_read("state.json").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    }
    g.clone().unwrap_or_default()
}

fn save(s: &State) {
    if let Ok(b) = serde_json::to_vec_pretty(s) {
        let _ = host::data_write("state.json", &b);
    }
    *STATE.lock().unwrap() = Some(s.clone());
}

fn server() -> Option<String> {
    host::setting("QING_FAMILY_SERVER").map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty())
}

/// 子女给的六位配对码：设置里填。换成口令以后就不用了。
fn pair_code() -> Option<String> {
    host::setting("QING_FAMILY_CODE").map(|s| s.chars().filter(|c| c.is_ascii_digit()).collect::<String>()).filter(|s| s.len() == 6)
}

/// 请求服务端：配过对的带上设备口令。
fn call(method: &str, url: &str, body: Option<&[u8]>) -> Result<host::Response> {
    let auth = state().token.map(|t| format!("Bearer {t}"));
    let mut h: Vec<(&str, &str)> = vec![("content-type", "application/json")];
    if let Some(a) = &auth {
        h.push(("authorization", a));
    }
    host::http(method, url, &h, body)
}

/// 同上，发出去就走，回来的在 on_http 里。
fn call_start(method: &str, url: &str, body: Option<&[u8]>, tag: &str) -> u64 {
    let auth = state().token.map(|t| format!("Bearer {t}"));
    let mut h: Vec<(&str, &str)> = vec![("content-type", "application/json")];
    if let Some(a) = &auth {
        h.push(("authorization", a));
    }
    host::http_start(method, url, &h, body, tag)
}

/// 要不要先配对：没口令、设置里有一个没试坏的配对码。
fn want_pair(s: &State) -> Option<String> {
    let code = pair_code()?;
    (s.token.is_none() && s.bad_code != code).then_some(code)
}

fn pair_body(code: &str) -> Vec<u8> {
    json!({ "code": code, "name": "家里的屏" }).to_string().into_bytes()
}

/// 配对的回话：成了存口令；码不对记下，别再试；别的（网不通）下次再试。返回成没成。
fn paired(code: &str, r: &host::Response) -> bool {
    let mut s = state();
    if r.ok() {
        let v: Value = r.json().unwrap_or_default();
        if let Some(t) = v["token"].as_str() {
            s.token = Some(t.to_string());
            s.family = v["family"].as_str().unwrap_or("").to_string();
            // 换了家：上一家的版本号作废。
            s.plan_version = 0;
            save(&s);
            host::log(&format!("配对好了：{}", s.family));
            host::push(Card::notice(format!("配对好了，这是{}的屏", s.family)).with_spoken("配对好了。"));
            return true;
        }
    }
    if r.status == 404 {
        s.bad_code = code.to_string();
        save(&s);
        host::push(Card::notice("配对码不对。请孩子在手机上看一下新的码，到设置里重填。").with_spoken("配对码不对。"));
    }
    false
}

/// 同步前对一下地址：换了服务端（没记过地址的也算：老版本留下的待传不知道是给哪家的），
/// 上一家的口令、坏码、待传的都丢掉，按设置里的配对码重配。
fn bind_server(server: &str) {
    let mut s = state();
    if s.server.as_deref() == Some(server) {
        return;
    }
    host::log(&format!("服务端换成了 {server}：丢掉上一家的口令和 {} 条待传的、{} 段语音", s.outbox.len(), s.voices.len()));
    s.token = None;
    s.bad_code.clear();
    s.outbox.clear();
    for v in s.voices.drain(..) {
        let _ = host::data_delete(&voice_key(&v.id));
    }
    s.plan_version = 0;
    s.server = Some(server.to_string());
    save(&s);
}

/// 服务端说口令不认（设备被解除了）：丢掉口令，等新的配对码。
fn unpaired() {
    let mut s = state();
    if s.token.take().is_some() {
        s.bad_code = pair_code().unwrap_or_default();
        save(&s);
        host::log("服务端不认这台设备了，要重新配对");
        host::push(Card::notice("这块屏和孩子那边断开了。请孩子在手机上给一个新的配对码，到设置里填。").with_spoken("要重新配对。"));
    }
}

fn today() -> String {
    host::local_now().format("%Y-%m-%d").to_string()
}
fn now_hm() -> String {
    host::local_now().format("%H:%M").to_string()
}

/// "08:05" 念成「八点零五分」。
fn spoken_time(hm: &str) -> String {
    let (h, m) = hm.split_once(':').unwrap_or((hm, "0"));
    let h: u64 = h.parse().unwrap_or(0);
    let m: u64 = m.parse().unwrap_or(0);
    if m == 0 {
        format!("{}点", spoken::cn_num(h))
    } else {
        format!("{}点{}分", spoken::cn_num(h), spoken::cn_num(m))
    }
}

/// 数件数：两件，不是二件。
fn count_zh(n: usize) -> String {
    if n == 2 {
        "两".into()
    } else {
        spoken::cn_num(n as u64)
    }
}

fn is_done_today(r: &Reminder) -> bool {
    r.done.iter().any(|d| *d == today())
}

/// 今天的提醒：一张清单卡，条目能点（点了就是做完了）。
fn today_card(s: &State) -> Card {
    let t = today();
    let mut rows: Vec<Reminder> = s.reminders.iter().filter(|r| r.on(&t)).cloned().collect();
    rows.sort_by(|a, b| a.at.cmp(&b.at));
    let items: Vec<ListItem> = rows
        .iter()
        .map(|r| {
            let mut it = ListItem::new(format!("{}  {}", r.at, r.what)).secondary(r.who.clone()).key(r.id.clone());
            if is_done_today(r) {
                it = it.badge("已完成").done();
            } else if let Some(sn) = &r.snooze {
                it = it.badge(format!("推到 {sn}"));
            } else if !r.remind {
                it = it.badge("备忘");
            } else {
                it = it.badge("待提醒");
            }
            it
        })
        .collect();
    // 明天的一段：每天的和明天那天的，让爸妈提前知道。
    let tomorrow = host::local_now() + chrono::Duration::days(1);
    let t2 = tomorrow.format("%Y-%m-%d").to_string();
    let wd = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"][chrono::Datelike::weekday(&tomorrow).num_days_from_monday() as usize];
    let section = format!("明天 {}月{}日 {wd}", chrono::Datelike::month(&tomorrow), chrono::Datelike::day(&tomorrow));
    let mut next_day: Vec<&Reminder> = s.reminders.iter().filter(|r| r.on(&t2)).collect();
    next_day.sort_by(|a, b| a.at.cmp(&b.at));
    let mut items = items;
    for r in next_day {
        let mut it = ListItem::new(format!("{}  {}", r.at, r.what)).secondary(r.who.clone()).key(r.id.clone()).section(section.clone());
        if !r.remind {
            it = it.badge("备忘");
        }
        items.push(it);
    }
    let left: Vec<&Reminder> = rows.iter().filter(|r| !is_done_today(r) && r.remind).collect();
    let spoken = if rows.is_empty() {
        "今天没有提醒。".to_string()
    } else if left.is_empty() {
        format!("今天{}件事都做完了。", count_zh(rows.len()))
    } else {
        let parts: Vec<String> = left.iter().map(|r| format!("{}{}{}", spoken_time(&r.at), r.who, r.what)).collect();
        format!("今天还有{}件：{}。", count_zh(left.len()), parts.join("，"))
    };
    // 给设计稿的字段：接下来的两件（今天还没做的，不够再拿明天的）：t1_time、t1_day（今天 / 明早 / 明天）、t1_who、t1_what、t1_note。
    let hm = now_hm();
    let mut upcoming: Vec<(&str, &Reminder)> = rows.iter().filter(|r| !is_done_today(r) && r.snooze.clone().unwrap_or_else(|| r.at.clone()) >= hm).map(|r| ("今天", r)).collect();
    let mut tomorrow_rows: Vec<&Reminder> = s.reminders.iter().filter(|r| r.on(&t2)).collect();
    tomorrow_rows.sort_by(|a, b| a.at.cmp(&b.at));
    upcoming.extend(tomorrow_rows.into_iter().map(|r| (if r.at.as_str() < "12:00" { "明早" } else { "明天" }, r)));
    let mut card = Card::list("今天的事情", items, spoken);
    for (i, (day, r)) in upcoming.iter().take(2).enumerate() {
        let n = i + 1;
        let at = if *day == "今天" { r.snooze.clone().unwrap_or_else(|| r.at.clone()) } else { r.at.clone() };
        card = card
            .with_field(format!("t{n}_time"), at)
            .with_field(format!("t{n}_day"), *day)
            .with_field(format!("t{n}_who"), r.who.clone())
            .with_field(format!("t{n}_what"), r.what.clone())
            .with_field(format!("t{n}_note"), r.note.clone());
    }
    card.with_ref("today")
        .with_actions(&[("notes", "我的备忘"), ("alarms", "我的闹钟")])
        .pinned()
}

/// 备忘（不响的）或闹钟（每天响的）清单：从今天那页的按钮点开。
fn sub_list(s: &State, notes: bool) -> Card {
    let mut rows: Vec<&Reminder> = s.reminders.iter().filter(|r| if notes { !r.remind } else { r.remind && r.repeat != "once" }).collect();
    rows.sort_by(|a, b| a.at.cmp(&b.at));
    let items: Vec<ListItem> = rows
        .iter()
        .map(|r| {
            let mut it = ListItem::new(format!("{}  {}", r.at, r.what)).secondary(r.who.clone()).key(r.id.clone());
            if notes {
                if let Some(d) = &r.date {
                    it = it.badge(d.clone());
                }
            } else {
                it = it.badge(repeat_label(r));
            }
            it
        })
        .collect();
    let (title, what) = if notes { ("我的备忘", "备忘") } else { ("我的闹钟", "闹钟") };
    let spoken = if rows.is_empty() { format!("没有{what}。") } else { format!("{}个{what}。", count_zh(rows.len())) };
    Card::list(title, items, spoken)
}

/// 每天、每周一三五。
fn repeat_label(r: &Reminder) -> String {
    const WD: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
    match r.repeat.as_str() {
        "weekly" => format!("每周{}", r.days.iter().filter_map(|d| WD.get((*d as usize).wrapping_sub(1))).copied().collect::<Vec<_>>().join("")),
        "once" => r.date.clone().unwrap_or_default(),
        _ => "每天".into(),
    }
}

/// 「今天的事情」那一页现在看的是哪一段：页里往回走归 app（ADR 0009）。
#[derive(Clone, Copy, PartialEq)]
enum Sub {
    Today,
    Notes,
    Alarms,
}

static SUB: Mutex<Sub> = Mutex::new(Sub::Today);
/// 只看谁的：全部、爸爸、妈妈。「两人」的两边都算。
static WHO: Mutex<&str> = Mutex::new("全部");
const WHO_KEYS: [(&str, &str); 3] = [("who:all", "全部"), ("who:dad", "爸爸"), ("who:mom", "妈妈")];

/// 「今天的事情」这一页：app 出界面树，系统画。备忘、闹钟在同一页里换，底下一个「回到今天」。
/// 条目和念的话跟清单卡同一个来源，卡留着给版面的槽和语音用。
fn today_page(s: &State) -> Page {
    let sub = *SUB.lock().unwrap();
    let c = match sub {
        Sub::Today => today_card(s),
        Sub::Notes => sub_list(s, true),
        Sub::Alarms => sub_list(s, false),
    };
    let CardBody::List { title, items } = &c.body else { unreachable!() };
    let who = *WHO.lock().unwrap();
    let items: Vec<&ListItem> = items.iter().filter(|it| who == "全部" || matches!(it.secondary.as_deref(), Some(w) if w == who || w == "两人")).collect();
    let now = host::local_now();
    let wd = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"][chrono::Datelike::weekday(&now).num_days_from_monday() as usize];
    let mut col = vec![
        Node::text(title.clone().unwrap_or_default()).size(Size::Title).tone(Tone::Green).bold(),
        Node::text(format!("{}月{}日 {wd}", chrono::Datelike::month(&now), chrono::Datelike::day(&now))).size(Size::Large).bold(),
    ];
    // 今天那段上面一排：只看谁的。选中的那个凸出来。
    if sub == Sub::Today {
        let opts: Vec<(&str, &str)> = WHO_KEYS.iter().map(|(k, l)| (*l, *k)).collect();
        let sel = WHO_KEYS.iter().find(|(_, l)| *l == who).map(|(k, _)| *k).unwrap_or("who:all");
        col.push(Node::choice(&opts, sel));
    }
    // 按段分框：段名变了另起一框。最多六条，屏放不下更多。
    let mut group: Vec<Node> = Vec::new();
    let mut section: Option<String> = None;
    for it in items.iter().take(6) {
        if it.section != section && !group.is_empty() {
            col.push(Node::group(section.as_deref(), std::mem::take(&mut group)));
        }
        section = it.section.clone();
        let mut n = Node::item(it.primary.clone());
        if let Some(x) = &it.secondary {
            n = n.secondary(x.clone());
        }
        if let Some(x) = &it.badge {
            n = n.badge(x.clone());
        }
        if it.done {
            n = n.done();
        }
        if let Some(k) = &it.key {
            n = n.key(k.clone());
        }
        group.push(n);
    }
    if group.is_empty() && items.is_empty() {
        group.push(Node::text("空的").tone(Tone::Soft));
    }
    if !group.is_empty() {
        col.push(Node::group(section.as_deref(), group));
    }
    col.push(Node::fill());
    col.push(match sub {
        Sub::Today => Node::row(vec![Node::button("我的备忘", "notes").primary(), Node::button("我的闹钟", "alarms")]),
        _ => Node::row(vec![Node::button("回到今天", "back").primary()]),
    });
    Page::new("today", "今天的事情", Node::col(col)).with_spoken(c.spoken.clone())
}

/// 今天的提醒里，还没做、还没到点的下一条。
fn next_reminder(s: &State) -> Option<Reminder> {
    let t = today();
    let hm = now_hm();
    let mut rows: Vec<Reminder> = s
        .reminders
        .iter()
        .filter(|r| r.remind && !is_done_today(r) && r.on(&t))
        .filter(|r| r.snooze.clone().unwrap_or_else(|| r.at.clone()).as_str() >= hm.as_str())
        .cloned()
        .collect();
    rows.sort_by_key(|r| r.snooze.clone().unwrap_or_else(|| r.at.clone()));
    rows.into_iter().next()
}

/// 「下一条提醒」：钉在家上的一张小卡。设计稿主屏要它。
fn next_card(s: &State) -> Card {
    let next = next_reminder(s);
    let (k, v, spoken) = match &next {
        Some(r) => {
            let at = r.snooze.clone().unwrap_or_else(|| r.at.clone());
            (at.clone(), format!("{} {}", r.who, r.what), format!("下一条，{}{}{}。", spoken_time(&at), r.who, r.what))
        }
        None => ("今天".to_string(), "没有要响的了".to_string(), "今天没有要响的了。".to_string()),
    };
    // 给设计稿的字段：几点、谁、做什么。没有下一条时 time 空着，设计稿换一句话。
    let mut c = Card::kv("下一条提醒", vec![(k.clone(), v)], spoken).with_ref("next").pinned();
    match &next {
        Some(r) => {
            c = c.with_field("time", k).with_field("who", r.who.clone()).with_field("what", r.what.clone()).with_field("note", r.note.clone());
        }
        None => c = c.with_field("none", "今天没有要响的了"),
    }
    c
}

/// 提醒卡上两个按钮的字：吃药的说「已经吃了」，别的说「已完成」；「稍后」写几分钟后再提醒。
fn action_labels(r: &Reminder, snooze_minutes: u32) -> (String, String) {
    let done = if r.what.contains('药') { "已经吃了" } else { "已完成" };
    (done.to_string(), format!("{}分钟后提醒", snooze_minutes))
}

/// 「稍后」推几分钟：只看已经读进来的状态，不去读数据（画详情卡时不该动状态）。
fn s_snooze() -> u32 {
    STATE.lock().unwrap().as_ref().map(|s| s.snooze_minutes).unwrap_or(20)
}

/// 点开一条看详情：时间、谁、说明；要确认的带两个按钮。
fn detail_card(r: &Reminder) -> Card {
    let mut pairs = vec![("时间".to_string(), format!("{} {}", repeat_label(r), r.at))];
    if !r.note.is_empty() {
        pairs.push(("说明".to_string(), r.note.clone()));
    }
    let state = if is_done_today(r) {
        "今天已完成"
    } else if let Some(sn) = &r.snooze {
        pairs.push(("推到".to_string(), sn.clone()));
        "等着再响"
    } else if r.remind {
        "到点会响"
    } else {
        "备忘，不响"
    };
    pairs.push(("状态".to_string(), state.to_string()));
    let spoken = format!("{}{}，{}。{}", r.who, r.what, spoken_time(&r.at), if r.note.is_empty() { String::new() } else { r.note.clone() });
    let mut c = Card::kv(format!("{} · {}", r.who, r.what), pairs, spoken).with_ref(r.id.clone());
    if r.remind && !is_done_today(r) {
        let (done, later) = action_labels(r, s_snooze());
        c = c.with_actions(&[("done", &done), ("snooze", &later)]);
    }
    c
}

/// 同步之后、点了之后：家上的几张卡一起换。
fn push_home(s: &State) {
    host::push(today_card(s));
    host::page(today_page(s));
    host::push(next_card(s));
    host::push(contact_card(s));
}

// ---------- 能力 ----------

/// 今天爸妈要做什么。简报：早上打招呼时念。
struct Today;

impl Capability for Today {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("family.today", "看今天的提醒", json!({ "type": "object", "properties": {} }))
            .risk(Risk::Local)
            .intent("今天 有什么 提醒")
            .intent("今天 要做 什么")
            .intent("爸妈 今天")
            .briefing()
    }
    fn call(&self, _args: Value) -> Result<Outcome> {
        let s = state();
        let card = today_card(&s);
        let t = today();
        let hm = now_hm();
        // 给模型的要带状态：现在几点、每条是过了点、做完了、还是等着；哪条是下一条。不然它拿着原始清单自己猜。
        let rows: Vec<Value> = s
            .reminders
            .iter()
            .filter(|r| r.on(&t))
            .map(|r| {
                let at = r.snooze.clone().unwrap_or_else(|| r.at.clone());
                let state = if !r.remind {
                    "备忘，不响"
                } else if is_done_today(r) {
                    "已完成"
                } else if at.as_str() <= hm.as_str() {
                    "过了点，还没做"
                } else {
                    "等着"
                };
                json!({ "who": r.who, "what": r.what, "at": at, "note": r.note, "state": state })
            })
            .collect();
        let next = next_reminder(&s).map(|r| json!({ "who": r.who, "what": r.what, "at": r.snooze.clone().unwrap_or_else(|| r.at.clone()) }));
        let n = rows.len();
        Ok(Outcome::with_card(json!({ "now": hm, "today": rows, "next": next }), format!("看了今天的提醒，{n} 条"), Effect::None, card))
    }
}

/// 农历、干支生肖、节气：本地算，不出门。农历不是系统的事，所以是 app 的一个能力，agent 才答得上「今天农历几号」。
struct LunarCap;

impl Capability for LunarCap {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("family.lunar", "看今天的农历和节气", json!({ "type": "object", "properties": {} }))
            .risk(Risk::Local)
            .intent("农历")
            .intent("今天 农历")
            .intent("什么 节气")
            .intent("几号")
    }
    fn call(&self, _args: Value) -> Result<Outcome> {
        let d = host::local_now().date_naive();
        let card = lunar_card();
        let lunar = qapp::lunar::from_date(d).map(|l| json!({ "month_day": l.month_day(), "year": l.year_name() }));
        let term = qapp::lunar::term_of(d).map(|(name, when)| {
            use chrono::Datelike;
            json!({ "name": name, "date": format!("{}月{}日", when.month(), when.day()), "today": when == d, "line": qapp::lunar::term_line(&name) })
        });
        let summary = card.spoken.clone();
        Ok(Outcome::with_card(json!({ "lunar": lunar, "term": term }), format!("看了农历：{summary}"), Effect::None, card))
    }
}

/// 嘴上加一条：「提醒妈妈八点吃药」。本地可逆：撤销就是去掉。
struct Add;

impl Capability for Add {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "family.add",
            "加一条提醒",
            json!({
                "type": "object",
                "properties": {
                    "who": { "type": "string", "description": "爸爸 / 妈妈 / 两人" },
                    "hour": { "type": "integer", "description": "几点，0 到 23" },
                    "minute": { "type": "integer", "description": "几分，没有就是 0" },
                    "what": { "type": "string", "description": "做什么" }
                },
                "required": ["who", "hour", "what"]
            }),
        )
        .risk(Risk::Local)
        .intent("提醒 {who:word} {hour:number} 点 {what:text}")
        .intent("提醒 {who:word} 每天 {hour:number} 点 {what:text}")
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let who = args["who"].as_str().unwrap_or("两人").trim().to_string();
        let who = match who.as_str() {
            "妈" | "妈妈" | "我妈" | "母亲" => "妈妈".to_string(),
            "爸" | "爸爸" | "我爸" | "父亲" => "爸爸".to_string(),
            "我" | "我们" | "两人" | "俩" => "两人".to_string(),
            other => other.to_string(),
        };
        let hour = args["hour"].as_u64().unwrap_or(8).min(23);
        let minute = args["minute"].as_u64().unwrap_or(0).min(59);
        let what = args["what"].as_str().unwrap_or("").trim().to_string();
        if what.is_empty() {
            bail!("要提醒什么？");
        }
        let id = format!("l{}", host::now().0);
        let r = Reminder {
            id: id.clone(),
            who: who.clone(),
            what: what.clone(),
            at: format!("{hour:02}:{minute:02}"),
            repeat: "daily".into(),
            local: true,
            ..Default::default()
        };
        let mut s = state();
        s.reminders.push(r);
        save(&s);
        let spoken = format!("记下了，每天{}提醒{}{}。", spoken_time(&format!("{hour:02}:{minute:02}")), who, what);
        let card = Card::notice(format!("每天 {hour:02}:{minute:02} 提醒{who}：{what}")).with_spoken(spoken);
        Ok(Outcome::with_card(json!({ "id": id }), format!("加了提醒：{who} {hour:02}:{minute:02} {what}"), Effect::Reversible, card))
    }
    fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let id = result["id"].as_str().unwrap_or("");
        let mut s = state();
        let before = s.reminders.len();
        s.reminders.retain(|r| r.id != id);
        if s.reminders.len() == before {
            bail!("那条提醒已经不在了");
        }
        save(&s);
        Ok("提醒去掉了。".into())
    }
}

/// 同步：拉子女设的计划和照片，把已完成、稍后的结果传回去。远端、可逆（只是读和报告）。
struct Sync;

/// 照片、声音这些文件怎么拿：人等着的（能力调用）当场下；tick 里的发出去就走，回来再存。
#[derive(Clone, Copy, PartialEq)]
enum Fetch {
    Now,
    Later,
}

/// tick 里的一轮同步：还有几个请求没回来、要不要再拉一次计划（捎话的声音刚下好）、哪些文件下不来。
#[derive(Default)]
struct Round {
    inflight: usize,
    started: i64,
    replan: bool,
    failed: Vec<String>,
}

static ROUND: Mutex<Option<Round>> = Mutex::new(None);

fn round<R>(f: impl FnOnce(&mut Round) -> R) -> R {
    let mut g = ROUND.lock().unwrap();
    f(g.get_or_insert_with(Round::default))
}

/// 有这个文件没有：有就 true。没有的话，`Now` 当场下，`Later` 发个请求下次再看。
fn fetch(how: Fetch, server: &str, key: &str, url_path: &str) -> bool {
    if host::data_read(key).is_some() {
        return true;
    }
    match how {
        Fetch::Now => match call("GET", &format!("{server}{url_path}"), None) {
            Ok(r) if r.ok() => host::data_write(key, &r.body).is_ok(),
            _ => false,
        },
        Fetch::Later => {
            if round(|r| r.failed.iter().any(|k| k == key)) {
                return false;
            }
            if call_start("GET", &format!("{server}{url_path}"), None, &format!("get:{key}")) > 0 {
                round(|r| r.inflight += 1);
            }
            false
        }
    }
}

fn sound_key(name: &str) -> String {
    format!("sound-{}", name.replace('/', "_"))
}

/// 拉回来的计划落到本地：提醒、照片、捎话、设置。返回（几条提醒，几张新照片）。
/// 计划里没有了的照片和声音，从数据里删掉（不然换一次图留一张，状态盘会满）。
fn apply_plan(how: Fetch, server: &str, plan: &Value) -> (usize, usize) {
    let mut got = 0;
    let mut photos_new = 0;
    let mut s = state();
    let mut keep: Vec<String> = Vec::new();
    if let Some(list) = plan["reminders"].as_array() {
        // 子女设的以服务端为准；本地嘴上加的留着。
        let mine: Vec<Reminder> = s.reminders.iter().filter(|r| r.local).cloned().collect();
        let mut fresh: Vec<Reminder> = Vec::new();
        for v in list {
            let id = v["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let old = s.reminders.iter().find(|r| r.id == id).cloned();
            // 声音存的是键：还没下好的到点就只有文字。
            let sound = v["sound"].as_str().map(|n| {
                let key = sound_key(n);
                fetch(how, server, &key, &format!("/family/sound/{n}"));
                keep.push(key.clone());
                key
            });
            fresh.push(Reminder {
                id: id.clone(),
                who: v["who"].as_str().unwrap_or("两人").to_string(),
                what: v["what"].as_str().unwrap_or("").to_string(),
                at: v["at"].as_str().unwrap_or("08:00").to_string(),
                repeat: v["repeat"].as_str().unwrap_or("daily").to_string(),
                date: v["date"].as_str().map(str::to_string),
                days: v["days"].as_array().map(|a| a.iter().filter_map(|d| d.as_u64()).map(|d| d as u8).collect()).unwrap_or_default(),
                done: old.as_ref().map(|o| o.done.clone()).unwrap_or_default(),
                snooze: old.and_then(|o| o.snooze),
                sound,
                local: false,
                remind: v["remind"].as_bool().unwrap_or(true),
                note: v["note"].as_str().unwrap_or("").to_string(),
            });
            got += 1;
        }
        fresh.extend(mine);
        // 新来的（或钟点改了的）记下收到的时刻；不在了的忘掉。
        let stamp = format!("{} {}", today(), now_hm());
        let prev = std::mem::take(&mut s.first_seen);
        for r in &fresh {
            let old = s.reminders.iter().find(|o| o.id == r.id);
            let same = old.is_some_and(|o| o.at == r.at);
            let v = if same { prev.get(&r.id).cloned() } else { None };
            s.first_seen.insert(r.id.clone(), v.unwrap_or_else(|| stamp.clone()));
        }
        s.reminders = fresh;
    }
    // 照片：没有的下下来，按「名字@版本」存。同名换了一张，版本变了就重新下；名单里只给名字的（假服务端）版本是空。
    if let Some(ps) = plan["photos"].as_array() {
        let mut names = Vec::new();
        let mut captions = std::collections::BTreeMap::new();
        for p in ps {
            let (name, tag) = match (p.as_str(), p["name"].as_str()) {
                (Some(n), _) => (n.to_string(), String::new()),
                (None, Some(n)) => (n.to_string(), p["tag"].as_str().unwrap_or("").to_string()),
                _ => continue,
            };
            let entry = format!("{name}@{tag}");
            let key = photo_key(&entry);
            captions.insert(entry.clone(), p["caption"].as_str().unwrap_or("").to_string());
            keep.push(key.clone());
            let had = host::data_read(&key).is_some();
            if fetch(how, server, &key, &format!("/family/photo/{name}")) {
                if !had {
                    photos_new += 1;
                }
                names.push(entry);
            }
        }
        s.photos = names;
        s.captions = captions;
    }
    // 子女捎来的话：没看过的每条推一张要人看的卡，点「看到了」回传。推过的记在 fired 里，别重复弹。
    // 带声音的等声音下好再弹（tick 里下好了会再拉一次计划）；下不来的只弹文字。
    // 声音留到爸妈点了「看到了」（计划里没有这条了）：这之前能「再听一遍」。
    if let Some(ms) = plan["messages"].as_array() {
        let mut shown = Vec::new();
        let mut said = std::collections::BTreeMap::new();
        for m in ms {
            let (Some(id), Some(text)) = (m["id"].as_str(), m["text"].as_str()) else { continue };
            let sound = m["sound"].as_str().map(|n| (sound_key(n), n));
            if let Some((k, _)) = &sound {
                keep.push(k.clone());
            }
            let one = Said { from: m["from"].as_str().unwrap_or("孩子").to_string(), text: text.to_string(), secs: m["secs"].as_u64(), sound: sound.as_ref().map(|(k, _)| k.clone()) };
            said.insert(id.to_string(), one.clone());
            let key = format!("msg@{id}");
            if s.fired.contains(&key) {
                continue;
            }
            let have = match &sound {
                None => true,
                Some((k, n)) => fetch(how, server, k, &format!("/family/sound/{n}")),
            };
            let given_up = sound.as_ref().is_some_and(|(k, _)| how == Fetch::Now || round(|r| r.failed.contains(k)));
            if !have && !given_up {
                round(|r| r.replan = true);
                continue;
            }
            host::push(message_card(id, &one, !quiet(&now_hm())));
            shown.push(key);
        }
        s.fired.extend(shown);
        s.said = said;
    }
    if let Some(m) = plan["settings"]["snooze_minutes"].as_u64() {
        s.snooze_minutes = m.clamp(1, 120) as u32;
    }
    s.plan_version = plan["version"].as_u64().unwrap_or(0);
    s.synced_at = Some(now_hm());
    // 同步这段时间里点的结果、录的语音别丢。
    s.outbox = state().outbox;
    s.voices = state().voices;
    save(&s);
    // 计划里没有了的照片和声音：删掉。
    for k in host::data_list() {
        if (k.starts_with("photo-") || k.starts_with("sound-")) && !keep.contains(&k) {
            let _ = host::data_delete(&k);
        }
    }
    // 告诉子女端拿到了第几版：网页上才能分「已保存」和「已同步到设备」。发不出去不算失败。
    // 爸妈嘴上加的也报上去：子女端能看到。
    let local: Vec<Value> = s.reminders.iter().filter(|r| r.local).map(|r| json!({ "who": r.who, "what": r.what, "at": r.at })).collect();
    let status = json!({ "version": s.plan_version, "at": format!("{} {}", today(), now_hm()), "reminders": got, "photos": s.photos.len(), "local": local });
    let body = status.to_string();
    let url = format!("{server}/family/status");
    match how {
        Fetch::Now => {
            let _ = call("POST", &url, Some(body.as_bytes()));
        }
        Fetch::Later => {
            call_start("POST", &url, Some(body.as_bytes()), "status");
        }
    }
    (got, photos_new)
}

/// 人等着的同步（「同步一下」、捎话）：当场做完。返回（几条提醒，几张新照片，回传了几条）。
fn do_sync() -> Result<(usize, usize, usize)> {
    let Some(server) = server() else {
        bail!("还没设服务端地址（QING_FAMILY_SERVER）");
    };
    bind_server(&server);
    // 0. 有配对码还没口令：先配对。
    if let Some(code) = want_pair(&state()) {
        let r = host::http("POST", &format!("{server}/family/pair"), &[("content-type", "application/json")], Some(&pair_body(&code)))?;
        if !paired(&code, &r) {
            bail!("配对没成（{}）", r.status);
        }
    }
    // 1. 先把结果传回去：录的语音一段一段传，再传别的。
    for v in state().voices {
        send_voice(&server, &v, None);
    }
    let pending: Vec<Outbox> = state().outbox.clone();
    let mut sent = 0;
    if !pending.is_empty() {
        // 按结构体的字段顺序发（id、action、at），别过一遍 Value 把键排了序。
        let body = serde_json::to_vec(&pending)?;
        let r = call("POST", &format!("{server}/family/results"), Some(&body))?;
        if r.status == 401 {
            unpaired();
            bail!("服务端不认这台设备，要重新配对");
        }
        if r.ok() {
            sent = pending.len();
            sent_out(sent);
        }
    }
    // 2. 拉计划，落到本地。
    let r = call("GET", &format!("{server}/family/plan.json"), None)?;
    if r.status == 401 {
        unpaired();
        bail!("服务端不认这台设备，要重新配对");
    }
    if !r.ok() {
        bail!("服务端回了 {}", r.status);
    }
    let plan: Value = r.json()?;
    let (got, photos_new) = apply_plan(Fetch::Now, &server, &plan);
    Ok((got, photos_new, sent))
}

/// 传一段语音：`POST /family/voice?id=&at=`，正文是 WAV。`tag` 有就是 tick 里发出去（回来在 on_http），返回发没发出去；
/// 没有就当场传完。声音文件没了（不该有）：这段丢掉。
fn send_voice(server: &str, v: &Voice, tag: Option<&str>) -> bool {
    let Some(wav) = host::data_read(&voice_key(&v.id)) else {
        voice_sent(&v.id, &Err("声音文件没了".into()));
        return false;
    };
    let url = format!("{server}/family/voice?id={}&at={}", v.id, v.at.replace(' ', "%20"));
    let auth = state().token.map(|t| format!("Bearer {t}"));
    let mut h: Vec<(&str, &str)> = vec![("content-type", "audio/wav")];
    if let Some(a) = &auth {
        h.push(("authorization", a));
    }
    match tag {
        Some(tag) => host::http_start("POST", &url, &h, Some(&wav), tag) > 0,
        None => {
            let r = host::http("POST", &url, &h, Some(&wav)).map_err(|e| e.to_string());
            if matches!(&r, Ok(r) if r.status == 401) {
                unpaired();
            }
            voice_sent(&v.id, &r);
            true
        }
    }
}

/// 一段语音传的结果：传上了（服务端重复的也回 2xx）、或者服务端不收（太大、不是 WAV，再传也一样）就去掉；
/// 网不通、服务端出错、口令不认的留着下次再传。
fn voice_sent(id: &str, result: &Result<host::Response, String>) {
    let done = match result {
        Ok(r) if r.status == 401 => false,
        Ok(r) if r.ok() || (400..500).contains(&r.status) => {
            if !r.ok() {
                host::log(&format!("语音 {id}：服务端不收（{}），丢掉", r.status));
            }
            true
        }
        Ok(r) => {
            host::log(&format!("语音 {id}：回了 {}，下次再传", r.status));
            false
        }
        Err(e) => {
            host::log(&format!("语音 {id}：{e}"));
            e == "声音文件没了"
        }
    };
    if done {
        let mut s = state();
        s.voices.retain(|v| v.id != id);
        save(&s);
        let _ = host::data_delete(&voice_key(id));
    }
}

/// 待传的前 n 条传出去了：去掉。传的这段时间里新点的留着。
fn sent_out(n: usize) {
    let mut s = state();
    let n = n.min(s.outbox.len());
    s.outbox.drain(..n);
    save(&s);
}

/// tick 里的同步：只发请求，马上返回。回来的在 `on_http` 里接着做。人这时点按钮不用等网络。
fn start_sync() {
    let Some(server) = server() else {
        host::log("还没设服务端地址（QING_FAMILY_SERVER），不同步");
        return;
    };
    let now = host::now().0;
    // 上一轮还没完（两分钟内）：这次不发。
    let busy = round(|r| r.inflight > 0 && now - r.started < 120);
    if busy {
        return;
    }
    round(|r| *r = Round { started: now, ..Default::default() });
    bind_server(&server);
    // 有配对码还没口令：先配对，回来接着同步。
    if let Some(code) = want_pair(&state()) {
        if host::http_start("POST", &format!("{server}/family/pair"), &[("content-type", "application/json")], Some(&pair_body(&code)), &format!("pair:{code}")) > 0 {
            round(|r| r.inflight += 1);
        }
        return;
    }
    for v in state().voices {
        if send_voice(&server, &v, Some(&format!("voice:{}", v.id))) {
            round(|r| r.inflight += 1);
        }
    }
    let pending = state().outbox;
    if !pending.is_empty() {
        if let Ok(body) = serde_json::to_vec(&pending) {
            let tag = format!("results:{}", pending.len());
            if call_start("POST", &format!("{server}/family/results"), Some(&body), &tag) > 0 {
                round(|r| r.inflight += 1);
            }
        }
    }
    // 带上手里的版本：没变服务端回 304，不用再传一遍。
    let v = state().plan_version;
    if call_start("GET", &format!("{server}/family/plan.json?v={v}"), None, "plan") > 0 {
        round(|r| r.inflight += 1);
    }
}

/// tick 里发出去的请求回来了。
fn on_http(tag: &str, result: Result<host::Response, String>) {
    if tag == "status" {
        return;
    }
    round(|r| r.inflight = r.inflight.saturating_sub(1));
    if let Some(code) = tag.strip_prefix("pair:") {
        match &result {
            Ok(r) if paired(code, r) => {
                round(|r| r.started = 0);
                start_sync();
            }
            Ok(r) => host::log(&format!("配对：回了 {}", r.status)),
            Err(e) => host::log(&format!("配对没成：{e}")),
        }
        return;
    }
    if matches!(&result, Ok(r) if r.status == 401) {
        unpaired();
        return;
    }
    // 计划没变。
    if tag == "plan" && matches!(&result, Ok(r) if r.status == 304) {
        state_synced();
        return;
    }
    let ok = match &result {
        Ok(r) if r.ok() => Some(r),
        Ok(r) => {
            host::log(&format!("同步 {tag}：回了 {}", r.status));
            None
        }
        Err(e) => {
            host::log(&format!("同步 {tag} 没成：{e}"));
            None
        }
    };
    if let Some(id) = tag.strip_prefix("voice:") {
        voice_sent(id, &result);
    } else if let Some(n) = tag.strip_prefix("results:") {
        if ok.is_some() {
            sent_out(n.parse().unwrap_or(0));
        }
    } else if tag == "plan" {
        let plan = ok.and_then(|r| r.json().ok());
        if let (Some(plan), Some(server)) = (plan, server()) {
            apply_plan(Fetch::Later, &server, &plan);
            // 刚同步下来的、已经到点的：现在就响，不等下一个 tick。
            fire_due();
            push_home(&state());
        }
    } else if let Some(key) = tag.strip_prefix("get:") {
        match ok {
            Some(r) if host::data_write(key, &r.body).is_ok() => {
                // 新照片下好了：加进轮换。
                if let Some(entry) = key.strip_prefix("photo-") {
                    let mut s = state();
                    if !s.photos.iter().any(|p| photo_key(p) == key) {
                        s.photos.push(entry.to_string());
                        save(&s);
                        // 第一张：现在就钉上，不等下一次轮换。
                        if s.photos.len() == 1 {
                            rotate_photo(1);
                        }
                    }
                }
            }
            _ => round(|r| r.failed.push(key.to_string())),
        }
    }
    // 这一轮的都回来了，有捎话在等声音：再拉一次计划，这回声音在了（下不来的记在 failed 里，只弹文字）。
    let again = round(|r| r.inflight == 0 && std::mem::take(&mut r.replan));
    if again {
        if let Some(server) = server() {
            if call_start("GET", &format!("{server}/family/plan.json"), None, "plan") > 0 {
                round(|r| r.inflight += 1);
            }
        }
    }
}

/// 问过了、计划没变：记一下同步的时间。
fn state_synced() {
    let mut s = state();
    s.synced_at = Some(now_hm());
    save(&s);
}

/// 存照片用的键：「名字@版本」里的斜杠换掉。
fn photo_key(entry: &str) -> String {
    format!("photo-{}", entry.replace('/', "_"))
}

fn photo_mime(entry: &str) -> &'static str {
    let name = entry.split('@').next().unwrap_or(entry);
    if name.to_ascii_lowercase().ends_with(".png") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

impl Capability for Sync {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("family.sync", "联网同步子女设的提醒和照片", json!({ "type": "object", "properties": {} }))
            .risk(Risk::Remote)
            .preview("联网同步子女设的提醒和照片")
            .intent("同步 一下")
            .intent("同步 提醒")
            .setting(SettingSpec::text("QING_FAMILY_SERVER", "服务端地址", "子女那边的服务器，http://…"))
            .setting(SettingSpec::text("QING_FAMILY_CODE", "配对码", "孩子手机上看到的六位数字"))
    }
    fn call(&self, _args: Value) -> Result<Outcome> {
        let (got, photos, sent) = do_sync()?;
        let card = Card::kv(
            "同步",
            vec![("提醒".into(), format!("{got} 条")), ("新照片".into(), format!("{photos} 张")), ("回传".into(), format!("{sent} 条"))],
            format!("同步好了，{}条提醒，{}张新照片。", spoken::cn_num(got as u64), spoken::cn_num(photos as u64)),
        );
        Ok(Outcome::with_card(json!({ "reminders": got, "photos": photos, "sent": sent }), format!("同步：{got} 条提醒，{photos} 张新照片，回传 {sent} 条"), Effect::None, card))
    }
}

/// 给子女捎句话。发出去就收不回，不可逆：只认实体键。
struct Tell;

impl Capability for Tell {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "family.tell",
            "给子女捎句话",
            json!({ "type": "object", "properties": { "text": { "type": "string", "description": "要说的话" } }, "required": ["text"] }),
        )
        .risk(Risk::Irreversible)
        .preview("给子女捎句话：{text}")
        .intent("告诉 孩子 {text:text}")
        .intent("跟 孩子 说 {text:text}")
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let text = args["text"].as_str().unwrap_or("").trim().to_string();
        if text.is_empty() {
            bail!("说什么？");
        }
        let mut s = state();
        s.outbox.push(Outbox { id: "message".into(), occurrence: None, action: "message".into(), at: format!("{} {}", today(), now_hm()), text: Some(text.clone()) });
        save(&s);
        // 能发就现在发；发不出去留在待传里，下次同步带走。
        let sent = do_sync().is_ok();
        let _ = host::data_write("last-message", format!("{text}（{}）", now_hm()).as_bytes());
        host::push(contact_card(&state()));
        let spoken = if sent { "捎过去了。".to_string() } else { "记下了，联网后捎过去。".to_string() };
        let card = Card::notice(format!("给孩子：{text}")).with_spoken(spoken);
        Ok(Outcome::with_card(json!({ "text": text, "sent": sent }), format!("给子女捎话：{text}"), Effect::Permanent, card))
    }
}

// ---------- 事件：到点提醒、换照片、同步、收动作 ----------

fn on_event(ev: &Value) {
    match ev["kind"].as_str() {
        Some("tick") => {
            let ticks = TICKS.fetch_add(1, Ordering::Relaxed) + 1;
            let at = ev["at"].as_str().unwrap_or("");
            // 一行日志：到点没到点一眼能看出来。每五分钟一行，不刷屏。
            if ticks == 1 || ticks.is_multiple_of(5) {
                let s = state();
                let next: Vec<String> = s.reminders.iter().filter(|r| !is_done_today(r)).map(|r| format!("{}{}", r.snooze.clone().unwrap_or_else(|| r.at.clone()), r.what)).collect();
                host::log(&format!("tick {ticks} {at} 现在 {} · 等着：{}", now_hm(), next.join("，")));
            }
            // 每分钟同步一次：计划没变服务端回 304，不费流量；子女捎的话、改的提醒一分钟内到。
            // 只发请求，回来的在 on_http 里做；人这时点按钮不用等网络。
            start_sync();
            phone::listen();
            close_day();
            fire_due();
            rotate_photo(ticks);
            if ticks == 1 {
                host::push(backdrop_card());
            }
            if ticks == 1 || ticks.is_multiple_of(5) {
                push_home(&state());
                host::push(lunar_card());
            }
        }
        Some("http") => {
            if let qapp::Event::Http { tag, result, .. } = qapp::Event::parse(ev) {
                on_http(&tag, result);
            }
        }
        Some("recorded") => {
            if let qapp::Event::Recorded { id, result, .. } = qapp::Event::parse(ev) {
                on_recorded(id, result);
            }
        }
        Some("call") => {
            if let qapp::Event::Call { id, state } = qapp::Event::parse(ev) {
                phone::on_event(id, state);
            }
        }
        // 录音一直没回来（音频进程没起、重启了）：别一直停在「正在录」。
        Some("timer") if ev["tag"] == "voice-timeout" => {
            if REC.lock().unwrap().take().is_some() {
                host::log("录音没回来，不等了");
                host::push(voice_card("没录上，再点一次「录一段话」"));
            }
        }
        Some("action") => {
            // 「已完成」「稍后提醒」：卡上的按钮，带着提醒的 id；清单上点条目也是已完成。
            let key = ev["key"].as_str().unwrap_or("");
            if key == "item" {
                // 点了清单上的一条：先看详情，按钮在详情卡上。点一下不算做完。
                if let Some(id) = ev["item"].as_str() {
                    if let Some(r) = state().reminders.iter().find(|r| r.id == id) {
                        host::push(detail_card(r));
                    }
                }
                return;
            }
            let Some(id) = ev["card"].as_str() else { return };
            if let Some((_, l)) = WHO_KEYS.iter().find(|(k, _)| *k == key) {
                *WHO.lock().unwrap() = l;
                host::page(today_page(&state()));
                return;
            }
            if key == "notes" || key == "alarms" || key == "back" {
                // 今天那页底下的按钮：在同一页里换成备忘（不响的）、闹钟（每天响的），或者回到今天。
                *SUB.lock().unwrap() = match key {
                    "notes" => Sub::Notes,
                    "alarms" => Sub::Alarms,
                    _ => Sub::Today,
                };
                host::page(today_page(&state()));
                return;
            }
            if key.starts_with("say:") {
                quick_reply(key);
                return;
            }
            if key.starts_with("voice:") {
                on_voice_key(key);
                return;
            }
            if key.starts_with("call:") {
                phone::on_key(key);
                return;
            }
            if key == "replay" {
                if let Some(m) = state().said.get(id) {
                    host::push(message_card(id, m, true));
                }
                return;
            }
            if key == "seen" {
                // 看了子女捎来的话：回传，子女端显示「爸妈看到了」。
                let mut s = state();
                s.outbox.push(Outbox { id: id.to_string(), occurrence: None, action: "seen".into(), at: format!("{} {}", today(), now_hm()), text: None });
                save(&s);
                // 人自己点的：卡上写一句就够，不念（点了再念一遍是多余的）。
                host::push(Card::notice("告诉孩子你看到了").with_spoken(""));
                return;
            }
            let action = if key == "snooze" { "snooze" } else { "done" };
            on_action(id, action);
        }
        _ => {}
    }
}

/// 夜里（22:00 到 7:00）：子女捎来的话只弹卡，不出声，免得吓着睡觉的人。要听点「再听一遍」。
fn quiet(hm: &str) -> bool {
    !("07:00".."22:00").contains(&hm)
}

/// 捎话卡。只有声音没有字的（手机上录的）写「谁发来一段话（几秒）」。`play` 是带上声音、推出来就放。
fn message_card(id: &str, m: &Said, play: bool) -> Card {
    let voice = m.text.is_empty();
    let (body, spoken) = if voice {
        let secs = m.secs.map(|n| format!("（{n} 秒）")).unwrap_or_default();
        (format!("{}发来一段话{secs}", m.from), format!("{}发来一段话", m.from))
    } else {
        (m.text.clone(), format!("{}捎话来：{}", m.from, m.text))
    };
    let bytes = m.sound.as_deref().and_then(host::data_read);
    let seen = if voice { "听到了" } else { "看到了" };
    let mut card = Card::text(body, spoken).with_title(format!("{}捎话", m.from)).with_ref(id.to_string()).urgent();
    card = if bytes.is_some() { card.with_actions(&[("replay", "再听一遍"), ("seen", seen)]) } else { card.with_actions(&[("seen", seen)]) };
    if let Some(b) = bytes.filter(|_| play) {
        card = card.with_sound("audio/wav", &b);
    }
    card
}

/// 到点的提醒：推一张醒目的卡，两个大按钮。
fn fire_due() {
    let hm = now_hm();
    let t = today();
    let mut s = state();
    let due: Vec<Reminder> = s
        .reminders
        .iter()
        .filter(|r| {
            // 到点的，和过了点还没响过的（设备起晚了、刚同步下来）都响。响过一次记在 fired 里。
            let on_day = r.on(&t);
            let at = r.snooze.clone().unwrap_or_else(|| r.at.clone());
            // 今天才收到的、收到时已经过了点的：不补响（稍后提醒推出来的点照响）。
            let late_added = r.snooze.is_none() && s.first_seen.get(&r.id).is_some_and(|f| f.as_str() > format!("{t} {at}").as_str());
            r.remind && on_day && at.as_str() <= hm.as_str() && !is_done_today(r) && !late_added
        })
        .cloned()
        .collect();
    let mut pushed = Vec::new();
    for r in due {
        let at = r.snooze.clone().unwrap_or_else(|| r.at.clone());
        let key = format!("{}@{}@{}", r.id, t, at);
        if s.fired.contains(&key) {
            continue;
        }
        // 响了也回传：子女端看到「响了，还没确认」，久了没人点服务端会推给子女。爸妈自己加的不报。
        if !r.local {
            s.outbox.push(Outbox { id: r.id.clone(), occurrence: Some(key.clone()), action: "fired".into(), at: format!("{t} {hm}"), text: None });
        }
        pushed.push(key);
        host::push(due_card(&r, &at, &hm, s.snooze_minutes));
    }
    if !pushed.is_empty() {
        s.fired.extend(pushed);
        if s.fired.len() > 200 {
            let n = s.fired.len() - 200;
            s.fired.drain(..n);
        }
        save(&s);
    }
}

/// 到点那张卡：`at` 是这次响的钟点（稍后提醒推过就是推到的点），`hm` 是现在。
fn due_card(r: &Reminder, at: &str, hm: &str, snooze_minutes: u32) -> Card {
    let who = if r.who == "两人" { "爸爸妈妈".to_string() } else { r.who.clone() };
    // 过了点才响的（设备起晚了、刚同步下来）要说明是过了点，不装成准点。念的是这次响的钟点，不是原来的。
    let (mut text, mut spoken) = if at == hm {
        (format!("该{}了", r.what), format!("{}，{}了，该{}了。", who, spoken_time(at), r.what))
    } else {
        (format!("{} 的{}过了点，还没做", at, r.what), format!("{}，{}的{}过了点，还没做。", who, spoken_time(at), r.what))
    };
    if !r.note.is_empty() {
        text.push_str(&format!("\n{}", r.note));
        spoken.push_str(&r.note);
    }
    // 按钮的字照设计稿：吃药的是「已经吃了」，「稍后」写清几分钟。人念按钮上的字也算点了。
    let (done, later) = action_labels(r, snooze_minutes);
    // 带标题的文字卡：标题说给谁，第一行说什么，后面是备注。屏上要人的大卡就按这三行画。
    let mut card = Card::text(text, spoken)
        .with_field("time", at.to_string())
        .with_title(format!("给{}的提醒", who))
        .with_ref(r.id.clone())
        .with_actions(&[("done", &done), ("snooze", &later)])
        .urgent();
    // 服务端合成的是原来那个钟点准点的那句。过了点的、稍后再响的说法不一样，没有声音，只有文字
    // （2026-10-23 板子上：19:20 的推到 11:18 再响，念的还是「十九点二十分了」）。
    if at == hm && at == r.at {
        if let Some(bytes) = r.sound.as_deref().and_then(host::data_read) {
            card = card.with_sound("audio/wav", &bytes);
        }
    }
    card
}

/// 人点了：记结果，回传留在待传里，卡换成结果。人自己点的，卡上写就够，不念。
fn on_action(id: &str, action: &str) {
    let mut s = state();
    let Some(r) = s.reminders.iter_mut().find(|r| r.id == id) else {
        return;
    };
    let occurrence = format!("{}@{}@{}", id, today(), r.snooze.clone().unwrap_or_else(|| r.at.clone()));
    let body = if action == "snooze" {
        let later = host::local_now() + chrono::Duration::minutes(s.snooze_minutes as i64);
        let hm = later.format("%H:%M").to_string();
        r.snooze = Some(hm.clone());
        format!("{} 再提醒：{}", hm, r.what)
    } else {
        r.done.push(today());
        r.snooze = None;
        format!("已完成：{}{}", r.who, r.what)
    };
    s.outbox.push(Outbox { id: id.to_string(), occurrence: Some(occurrence), action: action.to_string(), at: format!("{} {}", today(), now_hm()), text: None });
    save(&s);
    host::push(Card::notice(body).with_spoken(""));
    push_home(&s);
}

/// 换天：昨天响过、没点「已完成」的，报一条「没有确认」给子女；推迟的清掉。没确认不能算完成。
fn close_day() {
    let t = today();
    let mut s = state();
    if s.last_day == t {
        return;
    }
    if !s.last_day.is_empty() {
        let yesterday = s.last_day.clone();
        let mut report = Vec::new();
        for key in &s.fired {
            let parts: Vec<&str> = key.splitn(3, '@').collect();
            if parts.len() == 3 && parts[1] == yesterday {
                if let Some(r) = s.reminders.iter().find(|r| r.id == parts[0]) {
                    if !r.done.contains(&yesterday) {
                        report.push(Outbox { id: r.id.clone(), occurrence: Some(key.clone()), action: "unconfirmed".into(), at: format!("{yesterday} 23:59"), text: None });
                    }
                }
            }
        }
        s.outbox.extend(report);
        for r in s.reminders.iter_mut() {
            r.snooze = None;
        }
    }
    s.last_day = t;
    save(&s);
}

/// 农历：爸妈常看。钉在家上，跟着今天的清单一起推。系统不管农历，app 自己算。
fn lunar_card() -> Card {
    let d = host::local_now().date_naive();
    let (mut pairs, mut spoken) = match qapp::lunar::from_date(d) {
        Some(l) => (vec![(l.month_day(), l.year_name())], format!("农历{}，{}。", l.month_day(), l.year_name())),
        None => (vec![("这一年".to_string(), "不在表里".to_string())], String::new()),
    };
    // 节气：今天是就写名字；不是就写下一个和日期。
    if let Some((name, when)) = qapp::lunar::term_of(d) {
        use chrono::Datelike;
        if when == d {
            pairs.push((name.clone(), "今天".into()));
            spoken.push_str(&format!("今天{name}。"));
        } else {
            pairs.push((name.clone(), format!("{}月{}日", when.month(), when.day())));
            spoken.push_str(&format!("{}月{}日{name}。", spoken::cn_num(when.month() as u64), spoken::cn_num(when.day() as u64)));
        }
        // 节气那句话：版面上当辅助文字。
        let line = qapp::lunar::term_line(&name);
        if !line.is_empty() {
            pairs.push(("".into(), line.to_string()));
        }
    }
    let mut c = Card::kv("农历", pairs, spoken).with_ref("lunar").pinned();
    // 给设计稿的字段：农历月日、年、现在的节气，和按季节说的几句（设计稿的右栏和节气那两行）。
    if let Some(l) = qapp::lunar::from_date(d) {
        c = c.with_field("md", l.month_day()).with_field("year", l.year_name());
    }
    if let Some((term, i, _)) = qapp::lunar::term_now(d) {
        let season = qapp::lunar::season_of(i);
        let line2 = match season {
            "春" => "春风拂面，万物生长",
            "夏" => "绿树成荫，日长人闲",
            "秋" => "一叶知秋，万物从容",
            _ => "围炉煮茶，岁月静好",
        };
        c = c
            .with_field("term", term.clone())
            .with_field("line1", format!("{term}至，{season}风起"))
            .with_field("line2", line2)
            .with_field("poem1", format!("{term}{season}意浓"))
            .with_field("poem2", "家常皆安好")
            .with_field("poem3", "人间烟火")
            .with_field("poem4", "日日是好日");
    }
    c
}

/// 「联系家人」：这块屏联系子女的办法是捎话：录一段话，点一句，或者按 A 说「告诉孩子……」（family.tell）。卡上写怎么说、上次捎的是什么。
fn contact_card(s: &State) -> Card {
    let last = s
        .outbox
        .iter()
        .rev()
        .find(|o| o.action == "message")
        .map(|o| format!("{}（{}，还没传出去）", o.text.clone().unwrap_or_default(), o.at))
        .or_else(|| host::data_read("last-message").and_then(|b| String::from_utf8(b).ok()))
        .unwrap_or_else(|| "还没捎过话".into());
    let last = match s.voices.last() {
        Some(v) if v.at > last_at(&s) => format!("一段话（{} 秒，{}，还没传出去）", v.secs, v.at),
        _ => last,
    };
    let pairs = vec![
        ("录一段".to_string(), "点「录一段话」，说完点「发送」".to_string()),
        ("点一句".to_string(), "点下面的，就捎给孩子".to_string()),
        ("上次".to_string(), last),
    ];
    // 配过对了第一个是「打给孩子」：卡上画三个，最后一句只能念出来。
    let mut actions: Vec<(&str, &str)> = if phone::can_call(s) { vec![("call:dial", "打给孩子")] } else { vec![] };
    actions.push(("voice:start", "录一段话"));
    actions.extend(QUICK.iter().map(|(k, t)| (*k, *t)));
    Card::kv("联系家人", pairs, "点「录一段话」，或者点下面一句，我捎给孩子。").with_ref("contact").with_actions(&actions).pinned()
}

/// 待传的字里最后一条是几点的（比语音新的显示字）。
fn last_at(s: &State) -> String {
    s.outbox.iter().rev().find(|o| o.action == "message").map(|o| o.at.clone()).unwrap_or_default()
}

/// 正在给孩子录的那一段的编号（ADR 0018：系统录，录完给一个 recorded 事件）。
static REC: Mutex<Option<u64>> = Mutex::new(None);

/// 「录一段话」「发送」「不发了」。人自己点的，卡上写就够，不念。
fn on_voice_key(key: &str) {
    let rec = *REC.lock().unwrap();
    match (key, rec) {
        ("voice:start", None) => {
            let id = host::record_start("voice");
            if id == 0 {
                host::push(Card::notice("现在录不了。等一下再点。").with_spoken(""));
                return;
            }
            *REC.lock().unwrap() = Some(id);
            host::after(VOICE_MAX_SECS + 15, "voice-timeout");
            // 弹出来、等人点：屏上点完「录一段话」那张卡就收起了，这张要一直在，直到点了「发送」或「不发了」。
            host::push(voice_card("正在录，请说。说完点「发送」，最长一分钟。").with_actions(&[("voice:send", "发送"), ("voice:cancel", "不发了")]).urgent());
        }
        ("voice:send", Some(id)) => host::record_stop(id, true),
        ("voice:cancel", Some(id)) => host::record_stop(id, false),
        _ => {}
    }
}

/// 录音那张卡：记号都是 voice，录好了的那句换掉「正在录」（用旋钮发送时它还在前面）。
fn voice_card(text: &str) -> Card {
    Card::notice(text).with_ref("voice").with_spoken("")
}

/// 一段最长几秒：系统到了自己停（ADR 0018）。
const VOICE_MAX_SECS: u64 = 60;

/// 录完了：够一秒就放进待传，马上同步一次；不发了、太短、没录上就说一声。卡换回「联系家人」。
fn on_recorded(id: u64, result: std::result::Result<Vec<u8>, String>) {
    if *REC.lock().unwrap() != Some(id) {
        return;
    }
    *REC.lock().unwrap() = None;
    host::cancel("voice-timeout");
    // 16 kHz、单声道、16 位：一秒 32000 字节，头 44 字节。
    let note = match result {
        Ok(wav) if wav.len().saturating_sub(44) / 32000 >= 1 => {
            let secs = (wav.len() as u64 - 44 + 16000) / 32000;
            let vid = format!("v{}-{id}", host::now().0);
            if host::data_write(&voice_key(&vid), &wav).is_err() {
                "没存下，再录一次吧".to_string()
            } else {
                let mut s = state();
                s.voices.push(Voice { id: vid, at: format!("{} {}", today(), now_hm()), secs });
                save(&s);
                let _ = host::data_write("last-message", format!("一段话，{secs} 秒（{}）", now_hm()).as_bytes());
                start_sync();
                if secs >= VOICE_MAX_SECS {
                    format!("到一分钟了，已经发给孩子（{secs} 秒）")
                } else {
                    format!("给孩子：一段话（{secs} 秒）")
                }
            }
        }
        Ok(_) => "太短了，没发".to_string(),
        Err(e) if e == "不发了" => "没发".to_string(),
        Err(e) => format!("没录上：{e}"),
    };
    host::push(voice_card(&note));
    host::push(contact_card(&state()));
}

/// 不用录音就能捎的几句：屏上点。卡上只画得下三个按钮，「录一段话」占第一个，最后一句只能念出来（念按钮名等于点它）。
const QUICK: [(&str, &str); 3] = [("say:ok", "我们都好"), ("say:call", "给我打个电话"), ("say:miss", "想你们了")];

/// 点了一句：放进待传，马上同步一次。人自己点的，不用再问，也不念。
fn quick_reply(key: &str) {
    let Some((_, text)) = QUICK.iter().find(|(k, _)| *k == key) else { return };
    let mut s = state();
    s.outbox.push(Outbox { id: "message".into(), occurrence: None, action: "message".into(), at: format!("{} {}", today(), now_hm()), text: Some(text.to_string()) });
    save(&s);
    let _ = host::data_write("last-message", format!("{text}（{}）", now_hm()).as_bytes());
    start_sync();
    host::push(Card::notice(format!("给孩子：{text}")).with_spoken(""));
    host::push(contact_card(&state()));
}

/// 农历优先版面的底图：一幅山水（沈周，公有领域，维基共享）。app 自带，钉成卡，版面当底图。
const BACKDROP: &[u8] = include_bytes!("../assets/backdrop.jpg");

fn backdrop_card() -> Card {
    Card::image("山水", "image/jpeg", BACKDROP, None, "").with_ref("backdrop").pinned()
}

/// 每两分钟换一张照片，钉在家上。
fn rotate_photo(ticks: u64) {
    if ticks.is_multiple_of(2) {
        return;
    }
    let mut s = state();
    if s.photos.is_empty() {
        return;
    }
    let idx = s.photo_idx % s.photos.len();
    let name = s.photos[idx].clone();
    s.photo_idx = idx + 1;
    save(&s);
    if let Some(bytes) = host::data_read(&photo_key(&name)) {
        let caption = s.captions.get(&name).filter(|c| !c.is_empty()).cloned().unwrap_or_else(|| "子女传的".into());
        host::push(Card::image("家里的照片", photo_mime(&name), &bytes, Some(caption), "").with_ref("photo").pinned());
    }
}

qapp::main!(|app| {
    app.add(Today);
    app.add(LunarCap);
    app.add(Add);
    app.add(Sync);
    app.add(Tell);
    app.on_event(on_event);
});

#[cfg(test)]
mod tests {
    use super::*;

    /// tick 里的同步：请求发出去就回，结果一条条回来。计划落地、照片和声音下好、
    /// 带声音的捎话等声音到了才弹、计划里没有了的旧照片删掉。
    /// 数据、假联网、交过的页都是全局的：用它们的测试排队。
    static GLOBALS: Mutex<()> = Mutex::new(());

    /// 爸妈录一段话：点「录一段话」开始，点「发送」交出去；录好的放进待传，同步时一段一个请求传上去。
    /// 断网时留着，联网后补传，传上了就删。「不发了」、不到一秒的不传。
    #[test]
    fn recorded_voice_is_queued_and_uploaded() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        super::qinit();
        qapp::host::test::reset();
        round(|r| *r = Round::default());
        *REC.lock().unwrap() = None;
        std::env::remove_var("QING_FAMILY_CODE");
        std::env::set_var("QING_FAMILY_SERVER", "http://kids");
        host::data_write("state.json", br#"{"reminders": [], "photos": [], "photo_idx": 0, "outbox": [], "server": "http://kids", "plan_version": 3}"#).unwrap();
        *STATE.lock().unwrap() = None;
        let online = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let up: std::sync::Arc<Mutex<Vec<(String, usize)>>> = Default::default();
        let (on, got) = (online.clone(), up.clone());
        qapp::host::test::set_http(move |req| {
            if !on.load(Ordering::Relaxed) {
                anyhow::bail!("连不上");
            }
            let url = req["url"].as_str().unwrap_or("");
            if url.starts_with("http://kids/family/voice?") {
                // 正文是 base64：长度看得出传了多少字节。
                got.lock().unwrap().push((url.to_string(), req["body_b64"].as_str().unwrap_or("").len()));
                return Ok(host::Response { status: 200, body: b"{}".to_vec() });
            }
            Ok(host::Response { status: 304, body: vec![] })
        });
        let tap = |key: &str| on_event(&json!({ "kind": "action", "key": key, "card": "contact" }));
        let wav = |secs: usize| {
            let mut w = b"RIFF".to_vec();
            w.resize(44 + secs * 32000, 0);
            w
        };

        // 点了开始：系统在录；再点开始不会开第二段。
        tap("voice:start");
        let (id, tag) = qapp::host::test::recording().expect("该在录");
        assert_eq!(tag, "voice");
        tap("voice:start");
        tap("voice:send");
        assert_eq!(qapp::host::test::stops(), vec![(id, true)]);
        // 录完了：断着网，留在待传里。
        qapp::host::test::finish_record(Ok(wav(8)));
        while qapp::host::test::pump() > 0 {}
        let s = state();
        assert_eq!(s.voices.len(), 1);
        assert_eq!(s.voices[0].secs, 8);
        let key = voice_key(&s.voices[0].id);
        assert!(host::data_read(&key).is_some());
        assert!(serde_json::to_string(&contact_card(&s)).unwrap().contains("8 秒"), "卡上写着还没传出去的那段");

        // 不发了、太短的：不进待传。
        tap("voice:start");
        let (id2, _) = qapp::host::test::recording().unwrap();
        tap("voice:cancel");
        assert_eq!(qapp::host::test::stops().last(), Some(&(id2, false)));
        qapp::host::test::finish_record(Err("不发了".into()));
        while qapp::host::test::pump() > 0 {}
        tap("voice:start");
        qapp::host::test::finish_record(Ok(wav(0)));
        while qapp::host::test::pump() > 0 {}
        assert_eq!(state().voices.len(), 1);

        // 联网了：下一轮同步传上去，传上了就删。
        online.store(true, Ordering::Relaxed);
        round(|r| *r = Round::default());
        start_sync();
        while qapp::host::test::pump() > 0 {}
        let sent = up.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].0.contains(&format!("id={}", s.voices[0].id)) && sent[0].0.contains("&at=") && !sent[0].0.contains(' '));
        assert_eq!(sent[0].1, (44 + 8 * 32000 + 2) / 3 * 4);
        assert!(state().voices.is_empty());
        assert!(host::data_read(&key).is_none());
    }

    /// 打电话（docs/adr/0019）：tick 时挂着等来电；来电弹卡，点「接听」才开始打，连上了回 accept；
    /// 点「挂断」先说 hangup 再关。打给孩子：连上了发 call。「不接」从等来电的那条说 decline。
    #[test]
    fn calls_are_answered_dialed_and_hung_up() {
        use qapp::host::test as t;
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        super::qinit();
        t::reset();
        phone::reset();
        std::env::set_var("QING_FAMILY_SERVER", "https://kids.example");
        host::data_write("state.json", br#"{"reminders": [], "photos": [], "photo_idx": 0, "outbox": [], "server": "https://kids.example", "token": "dev-1"}"#).unwrap();
        *STATE.lock().unwrap() = None;
        t::set_http(|_| Ok(host::Response { status: 304, body: vec![] }));
        let tap = |key: &str, card: &str| on_event(&json!({ "kind": "action", "key": key, "card": card }));
        let text = |id: u64, v: Value| {
            t::call_event(id, CallState::Text(v.to_string()));
            while t::pump() > 0 {}
        };

        on_event(&json!({ "kind": "tick", "at": "" }));
        assert_eq!(t::listening().as_deref(), Some("wss://kids.example/family/call"));
        assert!(serde_json::to_string(&contact_card(&state())).unwrap().contains("call:dial"), "配过对了能打");

        // 来电：接听。
        text(0, json!({ "t": "ring", "call": "c1", "from": "小明" }));
        tap("call:accept", "call");
        let (id, who) = t::calling().expect("点了接听该在打");
        assert_eq!(who, "小明");
        text(id, json!({ "t": "hello", "call": "c1" }));
        assert_eq!(t::call_sent(), vec![(id, json!({ "t": "accept", "call": "c1" }).to_string())]);
        text(id, json!({ "t": "talking", "call": "c1" }));
        tap("call:hangup", "call");
        assert_eq!(t::call_sent(), vec![(id, json!({ "t": "hangup", "call": "c1" }).to_string())]);
        assert_eq!(t::call_stops(), vec![id]);
        t::call_event(id, CallState::End("挂了".into()));
        while t::pump() > 0 {}
        assert!(t::calling().is_none());

        // 打给孩子：连上了发 call；服务端说没人接，关连接。
        tap("call:dial", "contact");
        let (id2, who) = t::calling().unwrap();
        assert_eq!(who, "孩子");
        text(id2, json!({ "t": "hello" }));
        assert_eq!(t::call_sent(), vec![(id2, json!({ "t": "call" }).to_string())]);
        text(id2, json!({ "t": "ringing", "call": "c2" }));
        text(id2, json!({ "t": "end", "call": "c2", "why": "no-answer" }));
        assert_eq!(t::call_stops(), vec![id, id2]);
        t::call_event(id2, CallState::End("对方关了连接".into()));
        while t::pump() > 0 {}

        // 不接：从等来电的那条说，不开始打。对方不打了的来电点不了接听。
        text(0, json!({ "t": "ring", "call": "c3", "from": "小明" }));
        tap("call:decline", "call");
        assert_eq!(t::call_sent(), vec![(0, json!({ "t": "decline", "call": "c3" }).to_string())]);
        text(0, json!({ "t": "ring", "call": "c4" }));
        text(0, json!({ "t": "end", "call": "c4", "why": "hangup" }));
        tap("call:accept", "call");
        assert!(t::calling().is_none());
    }

    #[test]
    fn tick_sync_runs_on_http_events() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        super::qinit();
        qapp::host::test::reset();
        // 别的测试留下的同步轮次、配对码清掉：这个测试从头同步。
        round(|r| *r = Round::default());
        std::env::remove_var("QING_FAMILY_CODE");
        std::env::set_var("QING_FAMILY_SERVER", "http://kids");
        host::data_write("photo-old.jpg@", b"old").unwrap();
        host::data_write("state.json", b"{}").unwrap();
        *STATE.lock().unwrap() = None;
        qapp::host::test::set_http(|req| {
            let url = req["url"].as_str().unwrap_or("");
            let body: Vec<u8> = match url.split('?').next().unwrap_or(url) {
                "http://kids/family/plan.json" => serde_json::to_vec(&json!({
                    "version": 7,
                    "reminders": [{ "id": "r1", "who": "妈妈", "what": "吃药", "at": "23:59", "sound": "s1.wav" }],
                    "photos": [{ "name": "a.jpg", "tag": "1" }],
                    "messages": [{ "id": "m1", "from": "小明", "text": "周五回来", "sound": "m1.wav" }, { "id": "m2", "from": "小明", "text": "", "sound": "m2.wav", "secs": 3 }]
                }))
                .unwrap(),
                "http://kids/family/photo/a.jpg" => b"jpg".to_vec(),
                "http://kids/family/sound/s1.wav" | "http://kids/family/sound/m1.wav" | "http://kids/family/sound/m2.wav" => b"RIFF".to_vec(),
                "http://kids/family/status" => b"{}".to_vec(),
                _ => return Ok(host::Response { status: 404, body: vec![] }),
            };
            Ok(host::Response { status: 200, body })
        });
        start_sync();
        // 第一轮：计划回来，发出照片、两段声音的请求；捎话等声音。
        assert_eq!(qapp::host::test::pump(), 1);
        assert!(!state().fired.contains(&"msg@m1".to_string()), "声音没到，捎话先不弹");
        // 文件都回来了：再拉一次计划，这回捎话弹出来。
        while qapp::host::test::pump() > 0 {}
        let s = state();
        assert_eq!(s.plan_version, 7);
        assert_eq!(s.reminders[0].sound.as_deref(), Some("sound-s1.wav"));
        assert_eq!(s.photos, vec!["a.jpg@1".to_string()]);
        assert!(s.fired.contains(&"msg@m1".to_string()) && s.fired.contains(&"msg@m2".to_string()));
        assert_eq!(s.said["m2"], Said { from: "小明".into(), text: "".into(), secs: Some(3), sound: Some("sound-m2.wav".into()) }, "录的语音记下了，「再听一遍」用");
        let keys = host::data_list();
        assert!(keys.contains(&"photo-a.jpg@1".to_string()) && keys.contains(&"sound-m1.wav".to_string()));
        assert!(!keys.contains(&"photo-old.jpg@".to_string()), "计划里没有的旧照片删掉了：{keys:?}");
    }

    /// 语音捎话的卡：写谁发来、几秒；有「再听一遍」；`play` 才带声音。字的捎话照旧。
    #[test]
    fn voice_message_card() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        qapp::host::test::reset();
        host::data_write("sound-v.wav", b"RIFFwav").unwrap();
        let v = Said { from: "小明".into(), text: "".into(), secs: Some(12), sound: Some("sound-v.wav".into()) };
        let c = message_card("v", &v, true);
        assert!(matches!(&c.body, qapp::CardBody::Text { body, .. } if body == "小明发来一段话（12 秒）"), "{:?}", c.body);
        let keys: Vec<(&str, &str)> = c.actions.iter().map(|a| (a.key.as_str(), a.label.as_str())).collect();
        assert_eq!(keys, vec![("replay", "再听一遍"), ("seen", "听到了")]);
        assert!(c.sound.is_some() && c.urgent && c.ref_.as_deref() == Some("v"));
        assert!(message_card("v", &v, false).sound.is_none(), "夜里不带声音");
        let t = message_card("t", &Said { from: "小明".into(), text: "周五回来".into(), ..Default::default() }, true);
        assert!(matches!(&t.body, qapp::CardBody::Text { body, .. } if body == "周五回来"));
        assert_eq!(t.actions.len(), 1);
        assert!(quiet("22:00") && quiet("06:59") && !quiet("07:00") && !quiet("21:59"));
    }

    /// 「今天的事情」是 app 交的页（ADR 0009）：点「我的备忘」在同一页里换，「回到今天」换回来。
    #[test]
    fn today_page_switches_in_place() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        qapp::host::test::reset();
        let memo = Reminder { id: "m".into(), who: "两人".into(), what: "小明来吃饭".into(), at: "18:00".into(), repeat: "daily".into(), remind: false, ..Default::default() };
        let pill = Reminder { id: "p".into(), who: "妈妈".into(), what: "吃药".into(), at: "08:00".into(), repeat: "daily".into(), remind: true, ..Default::default() };
        *STATE.lock().unwrap() = Some(State { reminders: vec![memo, pill], ..Default::default() });
        *SUB.lock().unwrap() = Sub::Today;
        push_home(&state());
        let last = || qapp::host::test::pages().pop().expect("交了页");
        let p = last();
        assert_eq!(p.ref_, "today");
        assert!(p.lines().iter().any(|l| l == "08:00  吃药  妈妈  待提醒"), "{:?}", p.lines());
        assert_eq!(p.buttons().iter().map(|b| b.1.as_str()).collect::<Vec<_>>(), ["who:all", "who:dad", "who:mom", "notes", "alarms"]);
        // 只看爸爸的：妈妈的吃药不在，两人的备忘不在今天这段（它不响，但条目在）。
        on_event(&json!({ "kind": "action", "key": "who:dad", "card": "today" }));
        assert!(!last().lines().iter().any(|l| l.contains("吃药")));
        on_event(&json!({ "kind": "action", "key": "who:all", "card": "today" }));
        assert!(p.spoken.contains("八点妈妈吃药"), "没屏也能念");
        on_event(&json!({ "kind": "action", "key": "notes", "card": "today" }));
        let p = last();
        assert_eq!(p.lines()[1], "我的备忘");
        assert!(p.lines().iter().any(|l| l.contains("小明来吃饭")) && !p.lines().iter().any(|l| l.contains("吃药")));
        assert_eq!(p.buttons(), vec![("回到今天".to_string(), "back".to_string())]);
        on_event(&json!({ "kind": "action", "key": "back", "card": "today" }));
        assert_eq!(last().buttons().len(), 5);
    }

    /// 配对：设置里有配对码、没口令，先拿码换口令，之后每个请求带口令；计划没变回 304；服务端不认了就丢口令。
    #[test]
    fn pairs_then_sends_token() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        // 联网回话要交给 on_event：先登记（别的测试先跑过时已经登记了，单独跑时没有）。
        super::qinit();
        qapp::host::test::reset();
        std::env::set_var("QING_FAMILY_SERVER", "http://kids");
        std::env::set_var("QING_FAMILY_CODE", "123 456");
        host::data_write("state.json", b"{}").unwrap();
        *STATE.lock().unwrap() = None;
        round(|r| *r = Round::default());
        static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        SEEN.lock().unwrap().clear();
        qapp::host::test::set_http(|req| {
            let url = req["url"].as_str().unwrap_or("").to_string();
            let auth = req["headers"].as_array().into_iter().flatten().find(|h| h[0] == "authorization").and_then(|h| h[1].as_str()).unwrap_or("").to_string();
            SEEN.lock().unwrap().push(format!("{url} {auth}"));
            let (status, body) = match url.as_str() {
                "http://kids/family/pair" => (200, json!({ "token": "T", "family": "我们家" })),
                "http://kids/family/plan.json?v=0" if auth == "Bearer T" => (200, json!({ "version": 3, "reminders": [] })),
                "http://kids/family/plan.json?v=3" if auth == "Bearer T" => (304, json!(null)),
                "http://kids/family/status" => (200, json!({})),
                _ => (401, json!(null)),
            };
            Ok(host::Response { status, body: if body.is_null() { vec![] } else { body.to_string().into_bytes() } })
        });
        start_sync();
        while qapp::host::test::pump() > 0 {}
        let s = state();
        assert_eq!(s.token.as_deref(), Some("T"), "{:?} {:?}", SEEN.lock().unwrap(), s.bad_code);
        assert_eq!(s.family, "我们家");
        assert_eq!(s.plan_version, 3);
        round(|r| *r = Round::default());
        start_sync();
        while qapp::host::test::pump() > 0 {}
        assert!(SEEN.lock().unwrap().iter().any(|l| l == "http://kids/family/plan.json?v=3 Bearer T"), "{:?}", SEEN.lock().unwrap());
        assert_eq!(state().plan_version, 3, "304 什么都不改");
        // 服务端把这台解除了：401，口令丢掉，同一个码不再去试。
        let mut s = state();
        s.token = Some("old".into());
        save(&s);
        round(|r| *r = Round::default());
        start_sync();
        while qapp::host::test::pump() > 0 {}
        assert!(state().token.is_none());
        assert!(want_pair(&state()).is_none());
        std::env::remove_var("QING_FAMILY_CODE");
    }

    /// 换了服务端地址：上一家的口令、坏码、待传的都丢掉，拿设置里的配对码重新配。没记过地址的（老版本留下的，有没有口令）也一样。
    #[test]
    fn new_server_drops_old_pairing() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        super::qinit();
        qapp::host::test::reset();
        std::env::set_var("QING_FAMILY_SERVER", "http://kids/");
        std::env::set_var("QING_FAMILY_CODE", "123456");
        static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        qapp::host::test::set_http(|req| {
            let url = req["url"].as_str().unwrap_or("").to_string();
            let auth = req["headers"].as_array().into_iter().flatten().find(|h| h[0] == "authorization").and_then(|h| h[1].as_str()).unwrap_or("").to_string();
            SEEN.lock().unwrap().push(format!("{url} {auth}"));
            let (status, body) = match url.as_str() {
                "http://kids/family/pair" => (200, json!({ "token": "T", "family": "我们家" })),
                "http://kids/family/plan.json?v=0" if auth == "Bearer T" => (200, json!({ "version": 3, "reminders": [] })),
                _ => (401, json!(null)),
            };
            Ok(host::Response { status, body: if body.is_null() { vec![] } else { body.to_string().into_bytes() } })
        });
        for (old, token) in [(json!("http://old:8770"), json!("OLD")), (json!(null), json!("OLD")), (json!(null), json!(null))] {
            let s = json!({
                "reminders": [], "photos": [], "photo_idx": 0, "synced_at": null,
                "server": old, "token": token, "bad_code": "123456", "plan_version": 14,
                "outbox": [{ "id": "r1", "action": "fired", "at": "2026-10-26 19:20" }],
            });
            host::data_write("state.json", s.to_string().as_bytes()).unwrap();
            *STATE.lock().unwrap() = None;
            round(|r| *r = Round::default());
            SEEN.lock().unwrap().clear();
            start_sync();
            while qapp::host::test::pump() > 0 {}
            let s = state();
            let seen = SEEN.lock().unwrap().clone();
            assert_eq!(s.token.as_deref(), Some("T"), "{old}: {seen:?}");
            assert_eq!(s.server.as_deref(), Some("http://kids"));
            assert!(s.outbox.is_empty(), "{old}: {:?}", s.outbox);
            assert!(!seen.iter().any(|l| l.contains("/family/results") || l.contains("OLD")), "{old}: {seen:?}");
        }
        std::env::remove_var("QING_FAMILY_CODE");
    }

    /// 每周的只在那几天；响了回传 fired；点一句捎话进待传。
    #[test]
    fn weekly_fired_and_quick_reply() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        qapp::host::test::reset();
        std::env::remove_var("QING_FAMILY_SERVER");
        let r = Reminder { id: "w".into(), who: "爸爸".into(), what: "复查".into(), at: "00:00".into(), repeat: "weekly".into(), days: vec![3], ..Default::default() };
        assert!(r.on("2026-10-21"), "10-21 是星期三");
        assert!(!r.on("2026-10-22"));
        assert_eq!(repeat_label(&Reminder { days: vec![1, 3, 5], ..r.clone() }), "每周一三五");
        let daily = Reminder { id: "d".into(), who: "妈妈".into(), what: "吃药".into(), at: "00:00".into(), repeat: "daily".into(), ..Default::default() };
        *STATE.lock().unwrap() = Some(State { reminders: vec![daily], ..Default::default() });
        fire_due();
        let s = state();
        assert_eq!(s.outbox.len(), 1);
        assert_eq!(s.outbox[0].action, "fired");
        assert_eq!(s.outbox[0].occurrence.as_deref(), Some(format!("d@{}@00:00", today()).as_str()));
        fire_due();
        assert_eq!(state().outbox.len(), 1, "响过的不再响");
        // 今天才收到、收到时已经过了点的：不补响。早就收到的（设备关机错过了）照样补。
        let late = Reminder { id: "late".into(), who: "爸爸".into(), what: "散步".into(), at: "00:00".into(), repeat: "daily".into(), ..Default::default() };
        let old = Reminder { id: "old".into(), ..late.clone() };
        let mut st = State { reminders: vec![late, old], ..Default::default() };
        st.first_seen.insert("late".into(), format!("{} 00:01", today()));
        st.first_seen.insert("old".into(), "2026-01-01 08:00".into());
        *STATE.lock().unwrap() = Some(st);
        fire_due();
        let fired: Vec<String> = state().outbox.iter().filter(|o| o.action == "fired").map(|o| o.id.clone()).collect();
        assert_eq!(fired, ["old"], "刚加的不补响");
        on_event(&json!({ "kind": "action", "key": "say:call", "card": "contact" }));
        let o = state().outbox;
        assert_eq!(o.last().unwrap().text.as_deref(), Some("给我打个电话"));
        assert!(contact_card(&state()).actions.iter().any(|a| a.label == "我们都好"));
    }

    /// 稍后再响的：念这次的钟点，不放服务端合成的那句（那句说的是原来的钟点）。准点响的照放。
    #[test]
    fn snoozed_reminder_speaks_the_new_time() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        qapp::host::test::reset();
        host::data_write("sound-r1.wav", b"RIFF").unwrap();
        let r = Reminder { id: "r1".into(), who: "妈妈".into(), what: "吃降压药".into(), at: "19:20".into(), sound: Some("sound-r1.wav".into()), snooze: Some("11:18".into()), ..Default::default() };
        let c = due_card(&r, "11:18", "11:18", 20);
        assert!(c.spoken.contains("十一点十八分了"), "{}", c.spoken);
        assert!(c.sound.is_none(), "原来那句说的是十九点二十分");
        let on_time = Reminder { snooze: None, ..r };
        let c = due_card(&on_time, "19:20", "19:20", 20);
        assert!(c.spoken.contains("十九点二十分了"), "{}", c.spoken);
        assert!(c.sound.is_some(), "准点的放服务端合成的");
    }

    #[test]
    fn time_is_spoken_in_chinese() {
        assert_eq!(spoken_time("08:00"), "八点");
        assert_eq!(spoken_time("18:05"), "十八点五分");
    }

    #[test]
    fn today_card_items_are_tappable_and_sorted() {
        let s = State {
            reminders: vec![
                Reminder { id: "b".into(), who: "爸爸".into(), what: "量血压".into(), at: "09:00".into(), repeat: "daily".into(), ..Default::default() },
                Reminder { id: "a".into(), who: "妈妈".into(), what: "吃药".into(), at: "08:00".into(), repeat: "daily".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let c = today_card(&s);
        assert!(c.pin);
        let CardBody::List { items, .. } = &c.body else { panic!("要清单卡") };
        assert_eq!(items[0].key.as_deref(), Some("a"));
        assert_eq!(items[1].key.as_deref(), Some("b"));
        assert!(c.spoken.contains("八点妈妈吃药"));
    }

    #[test]
    fn memo_does_not_count_and_detail_has_buttons_only_when_due() {
        let memo = Reminder { id: "m".into(), who: "两人".into(), what: "小明来吃饭".into(), at: "18:00".into(), repeat: "daily".into(), remind: false, note: "带水果".into(), ..Default::default() };
        let s = State { reminders: vec![memo.clone()], ..Default::default() };
        assert!(today_card(&s).spoken.contains("今天没有提醒") || today_card(&s).spoken.contains("都做完了"));
        assert!(detail_card(&memo).actions.is_empty());
        assert!(detail_card(&memo).spoken.contains("带水果"));
        let due = Reminder { id: "d".into(), who: "妈妈".into(), what: "吃药".into(), at: "08:00".into(), repeat: "daily".into(), remind: true, ..Default::default() };
        assert_eq!(detail_card(&due).actions.len(), 2);
        assert!(next_reminder(&State { reminders: vec![memo], ..Default::default() }).is_none());
    }
}
