//! 家庭时光屏：子女在远端设提醒、传照片；设备到点提醒爸妈，父母点「已完成」或「稍后提醒」，结果回传。
//!
//! 全部数据在自己的目录里：断网也照常提醒，联网后补传。每分钟一个 tick：到点的提醒推卡、换一张照片、隔几分钟同步一次。
//! 这是第一个只看 docs/APP.md 写的 app，写的时候遇到的问题记在 docs/research/first-app-2026-10-08.md。

use qing_app::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Reminder {
    id: String,
    /// 爸爸 / 妈妈 / 两人。
    who: String,
    what: String,
    /// HH:MM。
    at: String,
    /// daily / once。
    repeat: String,
    /// once 的日期 YYYY-MM-DD。
    #[serde(default)]
    date: Option<String>,
    /// 哪几天点过「已完成」。
    #[serde(default)]
    done: Vec<String>,
    /// 「稍后提醒」推到几点（HH:MM）。
    #[serde(default)]
    snooze: Option<String>,
    /// 这个人自己嘴上加的（不是子女设的）。
    #[serde(default)]
    local: bool,
}

/// 要回传给子女的一条结果。
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Outbox {
    id: String,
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
    /// 这一分钟已经推过的：id@HH:MM，防重。
    #[serde(default)]
    fired: Vec<String>,
}

struct Shared {
    dir: PathBuf,
    state: Mutex<State>,
}

impl Shared {
    fn load() -> Arc<Shared> {
        let dir = qing_app::data_dir("family");
        let state = std::fs::read(dir.join("state.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Arc::new(Shared {
            dir,
            state: Mutex::new(state),
        })
    }
    fn save(&self, s: &State) {
        if let Ok(b) = serde_json::to_vec_pretty(s) {
            let _ = std::fs::write(self.dir.join("state.json"), b);
        }
    }
    fn server() -> Option<String> {
        std::env::var("QING_FAMILY_SERVER")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
    }
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}
fn now_hm() -> String {
    chrono::Local::now().format("%H:%M").to_string()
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

fn is_done_today(r: &Reminder) -> bool {
    r.done.iter().any(|d| *d == today())
}

/// 今天的提醒：一张清单卡，条目能点（点了就是做完了）。
fn today_card(s: &State) -> Card {
    let t = today();
    let mut rows: Vec<Reminder> = s
        .reminders
        .iter()
        .filter(|r| r.repeat == "daily" || r.date.as_deref() == Some(t.as_str()))
        .cloned()
        .collect();
    rows.sort_by(|a, b| a.at.cmp(&b.at));
    let items: Vec<ListItem> = rows
        .iter()
        .map(|r| {
            let mut it = ListItem::new(format!("{}  {}", r.at, r.what)).secondary(r.who.clone()).key(r.id.clone());
            if is_done_today(r) {
                it = it.badge("已完成");
            } else if let Some(sn) = &r.snooze {
                it = it.badge(format!("推到 {sn}"));
            }
            it
        })
        .collect();
    let left: Vec<&Reminder> = rows.iter().filter(|r| !is_done_today(r)).collect();
    let spoken = if rows.is_empty() {
        "今天没有提醒。".to_string()
    } else if left.is_empty() {
        format!("今天{}件事都做完了。", spoken::cn_num(rows.len() as u64))
    } else {
        let parts: Vec<String> = left.iter().map(|r| format!("{}{}{}", spoken_time(&r.at), r.who, r.what)).collect();
        format!("今天还有{}件：{}。", spoken::cn_num(left.len() as u64), parts.join("，"))
    };
    Card::list("family", format!("今天（{}）", rows.len()), items, spoken).with_ref("today").pinned()
}

// ---------- 能力 ----------

/// 今天爸妈要做什么。简报：早上打招呼时念。
struct Today(Arc<Shared>);

#[async_trait]
impl Capability for Today {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("family.today", "看今天的提醒", json!({ "type": "object", "properties": {} }))
            .risk(Risk::Local)
            .intent("今天 有什么 提醒")
            .intent("今天 要做 什么")
            .intent("爸妈 今天")
            .briefing()
    }
    async fn call(&self, _args: Value) -> Result<Outcome> {
        let s = self.0.state.lock().unwrap().clone();
        let card = today_card(&s);
        let n = s.reminders.len();
        Ok(Outcome::with_card(json!({ "reminders": s.reminders }), format!("看了今天的提醒，{n} 条"), Effect::None, card))
    }
}

/// 嘴上加一条：「提醒妈妈八点吃药」。本地可逆：撤销就是去掉。
struct Add(Arc<Shared>);

#[async_trait]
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
    async fn call(&self, args: Value) -> Result<Outcome> {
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
        let id = format!("l{}", chrono::Local::now().timestamp());
        let r = Reminder {
            id: id.clone(),
            who: who.clone(),
            what: what.clone(),
            at: format!("{hour:02}:{minute:02}"),
            repeat: "daily".into(),
            local: true,
            ..Default::default()
        };
        {
            let mut s = self.0.state.lock().unwrap();
            s.reminders.push(r);
            self.0.save(&s);
        }
        let spoken = format!("记下了，每天{}提醒{}{}。", spoken_time(&format!("{hour:02}:{minute:02}")), who, what);
        let card = Card::notice("family", format!("每天 {hour:02}:{minute:02} 提醒{who}：{what}")).with_spoken(spoken);
        Ok(Outcome::with_card(json!({ "id": id }), format!("加了提醒：{who} {hour:02}:{minute:02} {what}"), Effect::Reversible, card))
    }
    async fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let id = result["id"].as_str().unwrap_or("");
        let mut s = self.0.state.lock().unwrap();
        let before = s.reminders.len();
        s.reminders.retain(|r| r.id != id);
        if s.reminders.len() == before {
            bail!("那条提醒已经不在了");
        }
        self.0.save(&s);
        Ok("提醒去掉了。".into())
    }
}

/// 同步：拉子女设的计划和照片，把已完成、稍后的结果传回去。远端、可逆（只是读和报告）。
struct Sync(Arc<Shared>);

async fn do_sync(shared: &Shared) -> Result<(usize, usize, usize)> {
    let Some(server) = Shared::server() else {
        bail!("还没设服务端地址（QING_FAMILY_SERVER）");
    };
    let http = qing_app::http()?;
    // 1. 先把结果传回去。
    let pending: Vec<Outbox> = shared.state.lock().unwrap().outbox.clone();
    let mut sent = 0;
    if !pending.is_empty() {
        let r = http.post(format!("{server}/family/results")).json(&pending).send().await?;
        if r.status().is_success() {
            sent = pending.len();
            let mut s = shared.state.lock().unwrap();
            s.outbox.clear();
            shared.save(&s);
        }
    }
    // 2. 拉计划。
    let plan: Value = http.get(format!("{server}/family/plan.json")).send().await?.error_for_status()?.json().await?;
    let mut got = 0;
    let mut photos_new = 0;
    let mut s = shared.state.lock().unwrap().clone();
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
            fresh.push(Reminder {
                id: id.clone(),
                who: v["who"].as_str().unwrap_or("两人").to_string(),
                what: v["what"].as_str().unwrap_or("").to_string(),
                at: v["at"].as_str().unwrap_or("08:00").to_string(),
                repeat: v["repeat"].as_str().unwrap_or("daily").to_string(),
                date: v["date"].as_str().map(str::to_string),
                done: old.as_ref().map(|o| o.done.clone()).unwrap_or_default(),
                snooze: old.and_then(|o| o.snooze),
                local: false,
            });
            got += 1;
        }
        fresh.extend(mine);
        s.reminders = fresh;
    }
    // 3. 照片：没有的下下来。
    if let Some(ps) = plan["photos"].as_array() {
        let dir = shared.dir.join("photos");
        let _ = std::fs::create_dir_all(&dir);
        let mut names = Vec::new();
        for p in ps.iter().filter_map(|p| p.as_str()) {
            let path = dir.join(format!("{p}.png"));
            if !path.exists() {
                if let Ok(r) = http.get(format!("{server}/family/photo/{p}")).send().await {
                    if let Ok(b) = r.bytes().await {
                        if std::fs::write(&path, &b).is_ok() {
                            photos_new += 1;
                        }
                    }
                }
            }
            if path.exists() {
                names.push(p.to_string());
            }
        }
        s.photos = names;
    }
    s.synced_at = Some(now_hm());
    {
        let mut cur = shared.state.lock().unwrap();
        // 同步这段时间里点的结果别丢。
        s.outbox = cur.outbox.clone();
        *cur = s;
        shared.save(&cur);
    }
    Ok((got, photos_new, sent))
}

#[async_trait]
impl Capability for Sync {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("family.sync", "联网同步子女设的提醒和照片", json!({ "type": "object", "properties": {} }))
            .risk(Risk::Remote)
            .preview("联网同步子女设的提醒和照片")
            .intent("同步 一下")
            .intent("同步 提醒")
            .setting(SettingSpec::text("QING_FAMILY_SERVER", "服务端地址", "子女那边的服务器，http://…"))
    }
    async fn call(&self, _args: Value) -> Result<Outcome> {
        let (got, photos, sent) = do_sync(&self.0).await?;
        let card = Card::kv(
            "family",
            "同步",
            vec![
                ("提醒".into(), format!("{got} 条")),
                ("新照片".into(), format!("{photos} 张")),
                ("回传".into(), format!("{sent} 条")),
            ],
            format!("同步好了，{}条提醒，{}张新照片。", spoken::cn_num(got as u64), spoken::cn_num(photos as u64)),
        );
        Ok(Outcome::with_card(json!({ "reminders": got, "photos": photos, "sent": sent }), format!("同步：{got} 条提醒，{photos} 张新照片，回传 {sent} 条"), Effect::None, card))
    }
}

/// 给子女捎句话。发出去就收不回，不可逆：只认实体键。
struct Tell(Arc<Shared>);

#[async_trait]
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
    async fn call(&self, args: Value) -> Result<Outcome> {
        let text = args["text"].as_str().unwrap_or("").trim().to_string();
        if text.is_empty() {
            bail!("说什么？");
        }
        {
            let mut s = self.0.state.lock().unwrap();
            s.outbox.push(Outbox {
                id: "message".into(),
                action: "message".into(),
                at: now_hm(),
                text: Some(text.clone()),
            });
            self.0.save(&s);
        }
        // 能发就现在发；发不出去留在待传里，下次同步带走。
        let sent = do_sync(&self.0).await.is_ok();
        let spoken = if sent { "捎过去了。".to_string() } else { "记下了，联网后捎过去。".to_string() };
        let card = Card::notice("family", format!("给孩子：{text}")).with_spoken(spoken);
        Ok(Outcome::with_card(json!({ "text": text, "sent": sent }), format!("给子女捎话：{text}"), Effect::Permanent, card))
    }
}

// ---------- 后台：到点提醒、换照片、同步、收动作 ----------

async fn background(app_bus: Bus, shared: Arc<Shared>) {
    let mut rx = app_bus.subscribe();
    let mut ticks: u64 = 0;
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => break,
        };
        match ev {
            Event::Tick(at) => {
                ticks += 1;
                // 一行日志：到点没到点一眼能看出来（设备上在串口和系统日志里）。
                {
                    let s = shared.state.lock().unwrap();
                    let next: Vec<String> = s.reminders.iter().filter(|r| !is_done_today(r)).map(|r| format!("{}{}", r.snooze.clone().unwrap_or_else(|| r.at.clone()), r.what)).collect();
                    eprintln!("[family] tick {ticks} {at} 现在 {} · 等着：{}", now_hm(), next.join("，"));
                }
                // 刚起来、之后每五分钟：同步一次。失败就算了，下次再来。
                if ticks == 1 || ticks.is_multiple_of(5) {
                    if let Err(e) = do_sync(&shared).await {
                        eprintln!("[family] 同步没成：{e:#}");
                    }
                }
                fire_due(&app_bus, &shared);
                rotate_photo(&app_bus, &shared, ticks);
                if ticks == 1 || ticks.is_multiple_of(5) {
                    let s = shared.state.lock().unwrap().clone();
                    app_bus.emit(Event::Pushed(today_card(&s)));
                }
            }
            Event::Action { key, item, card, .. } => {
                // 「已完成」「稍后提醒」：卡上的按钮，带着提醒的 id；清单上点条目也是已完成。
                let id = match (key.as_str(), item, card) {
                    ("item", Some(i), _) => i,
                    (_, _, Some(c)) => c,
                    _ => continue,
                };
                let action = if key == "snooze" { "snooze" } else { "done" };
                on_action(&app_bus, &shared, &id, action);
            }
            _ => {}
        }
    }
}

/// 到点的提醒：推一张醒目的卡，两个大按钮。
fn fire_due(app_bus: &Bus, shared: &Shared) {
    let hm = now_hm();
    let t = today();
    let mut s = shared.state.lock().unwrap();
    let mut due: Vec<Reminder> = Vec::new();
    for r in &mut s.reminders {
        let on_day = r.repeat == "daily" || r.date.as_deref() == Some(t.as_str());
        let at = r.snooze.clone().unwrap_or_else(|| r.at.clone());
        let key = format!("{}@{}", r.id, hm);
        if on_day && at == hm && !is_done_today(r) && !s_fired_contains(&due, &key) {
            due.push(r.clone());
        }
    }
    let mut pushed = Vec::new();
    for r in due {
        let key = format!("{}@{}", r.id, hm);
        if s.fired.contains(&key) {
            continue;
        }
        pushed.push(key);
        let who = if r.who == "两人" { "爸爸妈妈".to_string() } else { r.who.clone() };
        let card = Card::notice("family", format!("{}，该{}了", who, r.what))
            .with_spoken(format!("{}，{}了，该{}了。", who, spoken_time(&r.at), r.what))
            .with_ref(r.id.clone())
            .with_actions(&[("done", "已完成"), ("snooze", "稍后提醒")])
            .urgent();
        app_bus.emit(Event::Pushed(card));
    }
    if !pushed.is_empty() {
        s.fired.extend(pushed);
        if s.fired.len() > 200 {
            let n = s.fired.len() - 200;
            s.fired.drain(..n);
        }
        shared.save(&s);
    }
}

fn s_fired_contains(due: &[Reminder], key: &str) -> bool {
    due.iter().any(|r| key.starts_with(&format!("{}@", r.id)))
}

/// 人点了：记结果，回传留在待传里，卡换成结果。
fn on_action(app_bus: &Bus, shared: &Shared, id: &str, action: &str) {
    let mut s = shared.state.lock().unwrap();
    let Some(r) = s.reminders.iter_mut().find(|r| r.id == id) else {
        return;
    };
    let (body, spoken) = if action == "snooze" {
        let later = chrono::Local::now() + chrono::Duration::minutes(10);
        let hm = later.format("%H:%M").to_string();
        r.snooze = Some(hm.clone());
        (format!("{} 再提醒：{}", hm, r.what), format!("好，{}再提醒。", spoken_time(&hm)))
    } else {
        r.done.push(today());
        r.snooze = None;
        (format!("已完成：{}{}", r.who, r.what), "记下了。".to_string())
    };
    s.outbox.push(Outbox {
        id: id.to_string(),
        action: action.to_string(),
        at: format!("{} {}", today(), now_hm()),
        text: None,
    });
    shared.save(&s);
    let today = today_card(&s);
    drop(s);
    app_bus.emit(Event::Pushed(Card::notice("family", body).with_spoken(spoken)));
    app_bus.emit(Event::Pushed(today));
}

/// 每两分钟换一张照片，钉在家上。
fn rotate_photo(app_bus: &Bus, shared: &Shared, ticks: u64) {
    if ticks.is_multiple_of(2) {
        return;
    }
    let mut s = shared.state.lock().unwrap();
    if s.photos.is_empty() {
        return;
    }
    let idx = s.photo_idx % s.photos.len();
    let name = s.photos[idx].clone();
    s.photo_idx = idx + 1;
    shared.save(&s);
    drop(s);
    let path = shared.dir.join("photos").join(format!("{name}.png"));
    if let Ok(bytes) = std::fs::read(&path) {
        app_bus.emit(Event::Pushed(Card::image("family", "家里的照片", "image/png", &bytes, Some("子女传的".into()), "").with_ref("photo").pinned()));
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let shared = Shared::load();
    qing_app::run(|app| {
        app.add(Today(shared.clone()));
        app.add(Add(shared.clone()));
        app.add(Sync(shared.clone()));
        app.add(Tell(shared.clone()));
        tokio::spawn(background(app.bus(), shared.clone()));
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
