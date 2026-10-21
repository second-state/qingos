//! 家庭时光屏的服务端：子女在手机（apps/family/ios）或浏览器里设提醒、传照片、捎话；设备来同步，结果回传到这里，
//! 有要紧的推到子女手机上（Bark）。
//!
//!   cargo run --release -p family-server -- [--port 8768] [--host 0.0.0.0] [--data image/out/family-server]
//!
//! 谁能用：子女建一个家庭（`POST /api/family`），别的子女拿邀请码加入（`POST /api/join`），都拿到一个口令。
//! 设备在自己的设置里填服务端地址和六位配对码，第一次同步时换成设备的口令（`POST /family/pair`）。
//! 之后每个请求带 `Authorization: Bearer <口令>`。口令只存散列。
//!
//! 设备用的（设备口令）：
//!   POST /family/pair               {code, name} → {token, family}
//!   GET  /family/plan.json?v=<版本>  提醒、照片名单、捎话、设置；版本没变回 304
//!   GET  /family/photo/<名字>        一张照片
//!   GET  /family/sound/<名字>        一段提前合成的声音（WAV）
//!   POST /family/results            [{id, occurrence, action, at, text?}]，同一条重发不重复记
//!   POST /family/status             {version, at, local}：同步到了哪一版、爸妈嘴上加的提醒
//! 子女用的（成员口令）：
//!   GET  /                          网页
//!   POST /api/family {family_name, me}、POST /api/join {invite_code, me}   不要口令，返回口令
//!   GET  /api/state                 全部：家庭、设备、今天的事、提醒、照片、捎话、回传
//!   POST /api/reminder              加或改一条（有 id 就是改）；POST /api/reminder/delete {id}
//!   POST /api/photo?name=&caption=  正文是 JPEG 或 PNG；GET /api/photo/<名字>；POST /api/photo/delete {name}；POST /api/photo/caption {name, caption}
//!   POST /api/message {text}        捎话给爸妈
//!   POST /api/settings              {snooze_minutes, nag_minutes, timezone}
//!   POST /api/me {name, bark}       自己的称呼、推送地址
//!   POST /api/pair-code             换一个配对码；POST /api/device/delete {id} 解除一台设备

// 处理函数的错误就是回给客户端的 Response，不装箱。
#![allow(clippy::result_large_err)]

mod store;
mod voice;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{local_now, new_id, safe_name, stamp, Message, Outcome, PhotoMeta, Reminder, Store};

const PAGE: &str = include_str!("../index.html");

#[derive(Clone)]
struct App {
    store: Arc<Mutex<Store>>,
    http: reqwest::Client,
    /// 配对码、邀请码猜错的时间：十分钟里错二十次就先不让试。
    misses: Arc<Mutex<Vec<Instant>>>,
}

type Res = Result<Response, Response>;

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

fn ok(v: Value) -> Res {
    Ok(Json(v).into_response())
}

fn bearer(h: &HeaderMap) -> Option<String> {
    let v = h.get(header::AUTHORIZATION)?.to_str().ok()?;
    v.strip_prefix("Bearer ").map(|t| t.trim().to_string())
}

impl App {
    fn new(store: Store) -> App {
        App { store: Arc::new(Mutex::new(store)), http: reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("http"), misses: Arc::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 子女的口令 → （家庭，成员）。
    fn member(&self, h: &HeaderMap) -> Result<(String, String), Response> {
        bearer(h).and_then(|t| self.lock().member(&t)).ok_or_else(|| err(StatusCode::UNAUTHORIZED, "要先登录"))
    }

    /// 设备的口令 → （家庭，设备）。顺手记下设备来过。
    fn device(&self, h: &HeaderMap) -> Result<(String, String), Response> {
        let mut s = self.lock();
        let (fid, did) = bearer(h).and_then(|t| s.device(&t)).ok_or_else(|| err(StatusCode::UNAUTHORIZED, "设备没配对"))?;
        s.touch_device(&fid, &did);
        Ok((fid, did))
    }

    fn too_many_misses(&self) -> bool {
        let mut m = self.misses.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|t| t.elapsed() < Duration::from_secs(600));
        m.len() >= 20
    }

    fn miss(&self) {
        self.misses.lock().unwrap_or_else(|e| e.into_inner()).push(Instant::now());
    }

    /// 推给这个家庭里设了推送地址的子女。发不出去只记一行，不影响别的。
    fn notify(&self, fid: &str, title: String, body: String) {
        let urls: Vec<String> = self.lock().family(fid).members.iter().filter_map(|m| m.bark.clone()).collect();
        for url in urls {
            let http = self.http.clone();
            let (title, body) = (title.clone(), body.clone());
            tokio::spawn(async move {
                let r = http.post(url.trim_end_matches('/')).json(&json!({ "title": title, "body": body, "group": "家庭时光屏" })).send().await;
                if let Err(e) = r {
                    eprintln!("[family-server] 推送没发出去：{e}");
                }
            });
        }
    }
}

// ---------- 家庭和登录 ----------

#[derive(Deserialize)]
struct NewFamily {
    #[serde(default)]
    family_name: String,
    #[serde(default)]
    me: String,
}

async fn create_family(State(app): State<App>, Json(b): Json<NewFamily>) -> Res {
    let me = b.me.trim();
    if me.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "写一下你的称呼"));
    }
    let name = if b.family_name.trim().is_empty() { "我们家" } else { b.family_name.trim() };
    let (fid, mid, token) = app.lock().create_family(name, me).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    eprintln!("[family-server] 新家庭 {name}（{fid}），{me} 建的");
    ok(json!({ "token": token, "family_id": fid, "member_id": mid }))
}

#[derive(Deserialize)]
struct Join {
    #[serde(default)]
    invite_code: String,
    #[serde(default)]
    me: String,
}

async fn join(State(app): State<App>, Json(b): Json<Join>) -> Res {
    if app.too_many_misses() {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, "试错太多次了，十分钟后再试"));
    }
    let me = b.me.trim();
    if me.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "写一下你的称呼"));
    }
    let r = app.lock().join(&b.invite_code, me);
    match r {
        Some((fid, mid, token)) => ok(json!({ "token": token, "family_id": fid, "member_id": mid })),
        None => {
            app.miss();
            Err(err(StatusCode::NOT_FOUND, "邀请码不对"))
        }
    }
}

async fn state(State(app): State<App>, h: HeaderMap) -> Res {
    let (fid, mid) = app.member(&h)?;
    let s = app.lock();
    let f = s.family(&fid);
    let home = &s.homes[&fid];
    let now = local_now(&home.plan.settings);
    let me = f.members.iter().find(|m| m.id == mid).cloned().unwrap_or_default();
    let devices: Vec<Value> = f
        .devices
        .iter()
        .map(|d| {
            let version = d.status["version"].as_u64().unwrap_or(0);
            json!({
                "id": d.id, "name": d.name, "paired_at": d.paired_at, "last_seen": d.last_seen,
                // 设备每分钟来一次：十分钟没来算离线。
                "online": d.last_seen_ts > 0 && now.timestamp() - d.last_seen_ts < 600,
                "version": version, "synced": version >= home.plan.version,
                "local": d.status.get("local").cloned().unwrap_or(json!([])),
            })
        })
        .collect();
    // 老网页看的：第一台设备。
    let legacy = f.devices.first().map(|d| json!({ "version": d.status["version"], "seen_at": d.last_seen })).unwrap_or(json!({}));
    let results: Vec<&Outcome> = home.results.iter().rev().take(100).collect::<Vec<_>>().into_iter().rev().collect();
    let messages: Vec<&Message> = home.plan.messages.iter().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect();
    ok(json!({
        "family": {
            "id": f.id, "name": f.name, "invite_code": f.invite, "pair_code": f.pair,
            "members": f.members.iter().map(|m| json!({ "id": m.id, "name": m.name, "me": m.id == mid, "push": m.bark.is_some() })).collect::<Vec<_>>(),
            "devices": devices,
        },
        "me": { "id": me.id, "name": me.name, "bark": me.bark },
        "version": home.plan.version,
        "saved_at": home.plan.saved_at,
        "reminders": home.plan.reminders,
        "settings": home.plan.settings,
        "photos": s.photo_list(&fid),
        "results": results,
        "messages": messages,
        "today": s.today(&fid),
        "tomorrow": s.tomorrow(&fid),
        "photos_week": s.photos_this_week(&fid),
        "date": now.format("%Y-%m-%d").to_string(),
        "now": stamp(&now),
        "device": legacy,
    }))
}

// ---------- 提醒 ----------

#[derive(Deserialize)]
struct ReminderIn {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    who: String,
    #[serde(default)]
    what: String,
    #[serde(default)]
    at: String,
    #[serde(default)]
    repeat: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    days: Vec<u8>,
    #[serde(default)]
    remind: Option<bool>,
    #[serde(default)]
    note: String,
}

fn valid_hm(s: &str) -> bool {
    chrono::NaiveTime::parse_from_str(s, "%H:%M").is_ok() && s.len() == 5
}

async fn put_reminder(State(app): State<App>, h: HeaderMap, Json(b): Json<ReminderIn>) -> Res {
    let (fid, mid) = app.member(&h)?;
    let what = b.what.trim().to_string();
    if what.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "要做什么不能空"));
    }
    let at = if b.at.is_empty() { "08:00".to_string() } else { b.at.clone() };
    if !valid_hm(&at) {
        return Err(err(StatusCode::BAD_REQUEST, "时间写成 08:30 这样"));
    }
    let who = match b.who.trim() {
        "" => "两人".to_string(),
        w => w.to_string(),
    };
    let repeat = match b.repeat.as_str() {
        "" | "daily" => "daily",
        "once" => "once",
        "weekly" => "weekly",
        _ => return Err(err(StatusCode::BAD_REQUEST, "重复只有每天、某一天、每周")),
    };
    let (by, today, sounds) = {
        let s = app.lock();
        let by = s.family(&fid).members.iter().find(|m| m.id == mid).map(|m| m.name.clone()).unwrap_or_default();
        (by, local_now(&s.homes[&fid].plan.settings).format("%Y-%m-%d").to_string(), s.sounds_dir(&fid))
    };
    let date = match repeat {
        "once" => {
            let d = b.date.clone().filter(|d| !d.is_empty()).unwrap_or(today);
            if chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").is_err() {
                return Err(err(StatusCode::BAD_REQUEST, "日期写成 2026-10-21 这样"));
            }
            Some(d)
        }
        _ => None,
    };
    let mut days: Vec<u8> = if repeat == "weekly" { b.days.iter().copied().filter(|d| (1..=7).contains(d)).collect() } else { vec![] };
    days.sort();
    days.dedup();
    if repeat == "weekly" && days.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "每周哪几天？"));
    }
    let mut r = Reminder {
        id: b.id.clone().filter(|i| !i.is_empty()).unwrap_or_else(|| new_id("r")),
        who,
        what,
        at,
        repeat: repeat.into(),
        date,
        days,
        remind: b.remind.unwrap_or(true),
        note: b.note.trim().to_string(),
        sound: None,
        by,
    };
    // 合成要几秒：不拿着锁合成。
    if r.remind {
        r.sound = voice::synth(&sounds, &voice::reminder_spoken(&r)).await;
    }
    let mut s = app.lock();
    let home = s.homes.get_mut(&fid).expect("家庭在");
    home.plan.reminders.retain(|x| x.id != r.id);
    let id = r.id.clone();
    home.plan.reminders.push(r);
    home.plan.reminders.sort_by(|a, b| (&a.at, &a.id).cmp(&(&b.at, &b.id)));
    let v = s.bump(&fid).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "id": id, "version": v }))
}

#[derive(Deserialize)]
struct ById {
    #[serde(default)]
    id: String,
}

async fn delete_reminder(State(app): State<App>, h: HeaderMap, Json(b): Json<ById>) -> Res {
    let (fid, _) = app.member(&h)?;
    let mut s = app.lock();
    s.homes.get_mut(&fid).expect("家庭在").plan.reminders.retain(|x| x.id != b.id);
    let v = s.bump(&fid).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "version": v }))
}

// ---------- 照片 ----------

#[derive(Deserialize)]
struct PhotoQ {
    #[serde(default)]
    name: String,
    #[serde(default)]
    caption: String,
}

async fn put_photo(State(app): State<App>, h: HeaderMap, Query(q): Query<PhotoQ>, body: Bytes) -> Res {
    let (fid, mid) = app.member(&h)?;
    let ext = if body.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else if body.starts_with(b"\x89PNG") {
        "png"
    } else {
        return Err(err(StatusCode::BAD_REQUEST, "只认 JPEG、PNG"));
    };
    // 名字：给了就用（去掉不安全的字符），没给按时间起。中文名都成了下划线的，也按时间起。
    let mut name = q.name.trim().to_string();
    if name.is_empty() {
        name = h.get("x-name").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    }
    let stem = safe_name(name.rsplit_once('.').map(|(a, _)| a).unwrap_or(&name));
    let stem = if stem.trim_matches('_').is_empty() { new_id("p") } else { stem };
    let name = format!("{stem}.{ext}");
    let mut s = app.lock();
    let dir = s.photos_dir(&fid);
    store::write_atomic(&dir.join(&name), &body).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    let by = s.family(&fid).members.iter().find(|m| m.id == mid).map(|m| m.name.clone()).unwrap_or_default();
    s.homes.get_mut(&fid).expect("家庭在").photos.insert(name.clone(), PhotoMeta { caption: q.caption.trim().to_string(), by });
    let _ = s.save_photos(&fid);
    let v = s.bump(&fid).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "name": name, "version": v }))
}

fn file(dir: std::path::PathBuf, name: &str) -> Res {
    let name = safe_name(name);
    let bytes = std::fs::read(dir.join(&name)).map_err(|_| err(StatusCode::NOT_FOUND, "没有这个"))?;
    let l = name.to_ascii_lowercase();
    let ctype = if l.ends_with(".png") {
        "image/png"
    } else if l.ends_with(".wav") {
        "audio/wav"
    } else {
        "image/jpeg"
    };
    Ok(([(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "private, max-age=86400")], bytes).into_response())
}

async fn get_photo(State(app): State<App>, h: HeaderMap, Path(name): Path<String>) -> Res {
    let (fid, _) = app.member(&h)?;
    let dir = app.lock().photos_dir(&fid);
    file(dir, &name)
}

#[derive(Deserialize)]
struct ByName {
    #[serde(default)]
    name: String,
    #[serde(default)]
    caption: String,
}

async fn delete_photo(State(app): State<App>, h: HeaderMap, Json(b): Json<ByName>) -> Res {
    let (fid, _) = app.member(&h)?;
    let name = safe_name(&b.name);
    let mut s = app.lock();
    let _ = std::fs::remove_file(s.photos_dir(&fid).join(&name));
    s.homes.get_mut(&fid).expect("家庭在").photos.remove(&name);
    let _ = s.save_photos(&fid);
    let v = s.bump(&fid).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "version": v }))
}

async fn caption_photo(State(app): State<App>, h: HeaderMap, Json(b): Json<ByName>) -> Res {
    let (fid, _) = app.member(&h)?;
    let name = safe_name(&b.name);
    let mut s = app.lock();
    let home = s.homes.get_mut(&fid).expect("家庭在");
    home.photos.entry(name).or_default().caption = b.caption.trim().to_string();
    let _ = s.save_photos(&fid);
    let v = s.bump(&fid).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "version": v }))
}

// ---------- 捎话、设置、自己 ----------

#[derive(Deserialize)]
struct MessageIn {
    #[serde(default)]
    text: String,
    #[serde(default)]
    from: String,
}

async fn put_message(State(app): State<App>, h: HeaderMap, Json(b): Json<MessageIn>) -> Res {
    let (fid, mid) = app.member(&h)?;
    let text = b.text.trim().to_string();
    if text.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "话不能空"));
    }
    let (from, sounds, now) = {
        let s = app.lock();
        let me = s.family(&fid).members.iter().find(|m| m.id == mid).map(|m| m.name.clone()).unwrap_or_default();
        let from = if b.from.trim().is_empty() { me } else { b.from.trim().to_string() };
        (from, s.sounds_dir(&fid), stamp(&local_now(&s.homes[&fid].plan.settings)))
    };
    let sound = voice::synth(&sounds, &format!("{from}捎话来：{text}")).await;
    let mut s = app.lock();
    let home = s.homes.get_mut(&fid).expect("家庭在");
    home.plan.messages.push(Message { id: new_id("m"), from, text, at: now, sound, seen_at: None });
    if home.plan.messages.len() > 100 {
        let n = home.plan.messages.len() - 100;
        home.plan.messages.drain(..n);
    }
    let v = s.bump(&fid).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "version": v }))
}

async fn put_settings(State(app): State<App>, h: HeaderMap, Json(b): Json<Value>) -> Res {
    let (fid, _) = app.member(&h)?;
    let mut s = app.lock();
    let st = &mut s.homes.get_mut(&fid).expect("家庭在").plan.settings;
    if let Some(m) = b["snooze_minutes"].as_u64() {
        st.snooze_minutes = m.clamp(1, 120) as u32;
    }
    if let Some(m) = b["nag_minutes"].as_u64() {
        st.nag_minutes = m.min(240) as u32;
    }
    if let Some(t) = b["timezone"].as_str() {
        if store::parse_tz(t).is_none() {
            return Err(err(StatusCode::BAD_REQUEST, "时区写成 +08:00 这样"));
        }
        st.timezone = t.trim().to_string();
    }
    let settings = st.clone();
    s.bump(&fid).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "settings": settings }))
}

async fn put_me(State(app): State<App>, h: HeaderMap, Json(b): Json<Value>) -> Res {
    let (fid, mid) = app.member(&h)?;
    let mut s = app.lock();
    let f = s.family_mut(&fid);
    let m = f.members.iter_mut().find(|m| m.id == mid).expect("成员在");
    if let Some(n) = b["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
        m.name = n.to_string();
    }
    if b.get("bark").is_some() {
        m.bark = b["bark"].as_str().map(str::trim).filter(|u| u.starts_with("http://") || u.starts_with("https://")).map(str::to_string);
    }
    if let Some(n) = b["family_name"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
        f.name = n.to_string();
    }
    s.save_families().map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true }))
}

async fn test_push(State(app): State<App>, h: HeaderMap) -> Res {
    let (fid, _) = app.member(&h)?;
    app.notify(&fid, "家庭时光屏".into(), "推送通了：爸妈确认了、没确认、捎话，都会推到这里。".into());
    ok(json!({ "ok": true }))
}

async fn new_pair_code(State(app): State<App>, h: HeaderMap) -> Res {
    let (fid, _) = app.member(&h)?;
    let mut s = app.lock();
    let code = store::new_pair();
    s.family_mut(&fid).pair = code.clone();
    s.save_families().map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true, "pair_code": code }))
}

async fn delete_device(State(app): State<App>, h: HeaderMap, Json(b): Json<ById>) -> Res {
    let (fid, _) = app.member(&h)?;
    let mut s = app.lock();
    s.family_mut(&fid).devices.retain(|d| d.id != b.id);
    s.save_families().map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true }))
}

// ---------- 设备 ----------

#[derive(Deserialize)]
struct PairIn {
    #[serde(default)]
    code: String,
    #[serde(default)]
    name: String,
}

async fn pair(State(app): State<App>, Json(b): Json<PairIn>) -> Res {
    if app.too_many_misses() {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, "试错太多次了，十分钟后再试"));
    }
    let name = if b.name.trim().is_empty() { "家里的屏" } else { b.name.trim() };
    let r = app.lock().pair(&b.code, name);
    match r {
        Some((fid, did, token)) => {
            let fam = app.lock().family(&fid).name.clone();
            eprintln!("[family-server] {fam} 配对了一台设备 {name}（{did}）");
            app.notify(&fid, name.to_string(), format!("配对好了，{fam}的屏开始同步。"));
            ok(json!({ "token": token, "family": fam, "device_id": did }))
        }
        None => {
            app.miss();
            Err(err(StatusCode::NOT_FOUND, "配对码不对"))
        }
    }
}

async fn plan(State(app): State<App>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Res {
    let (fid, _) = app.device(&h)?;
    let s = app.lock();
    let v = s.homes[&fid].plan.version;
    // 版本没变：不用再传一遍，设备每分钟问一次也不费。
    if q.get("v").and_then(|x| x.parse::<u64>().ok()) == Some(v) {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    ok(s.device_plan(&fid))
}

async fn device_photo(State(app): State<App>, h: HeaderMap, Path(name): Path<String>) -> Res {
    let (fid, _) = app.device(&h)?;
    let dir = app.lock().photos_dir(&fid);
    file(dir, &name)
}

async fn device_sound(State(app): State<App>, h: HeaderMap, Path(name): Path<String>) -> Res {
    let (fid, _) = app.device(&h)?;
    let dir = app.lock().sounds_dir(&fid);
    file(dir, &name)
}

/// 回传里要推给子女的：（标题，正文）。
fn tell_kids(s: &Store, fid: &str, o: &Outcome) -> Option<(String, String)> {
    let home = &s.homes[fid];
    let r = home.plan.reminders.iter().find(|r| r.id == o.id);
    let hm = o.at.get(11..).unwrap_or(&o.at).to_string();
    let title = || r.map(|r| format!("{} · {}", r.who, r.what)).unwrap_or_else(|| "提醒".into());
    match o.action.as_str() {
        "done" => Some((title(), format!("{hm} 已确认完成"))),
        "snooze" => Some((title(), format!("{hm} 按了稍后提醒，{} 分钟后再响", home.plan.settings.snooze_minutes))),
        "unconfirmed" => {
            let at = o.occurrence.as_deref().and_then(|x| x.rsplit('@').next()).unwrap_or("");
            Some((title(), format!("{} {at} 响过，没有确认", o.at.get(..10).unwrap_or(""))))
        }
        "message" => Some(("爸妈捎话".into(), o.text.clone().unwrap_or_default())),
        "seen" => home.plan.messages.iter().find(|m| m.id == o.id).map(|m| ("爸妈看到了".into(), format!("「{}」", m.text))),
        _ => None,
    }
}

async fn results(State(app): State<App>, h: HeaderMap, Json(items): Json<Vec<Outcome>>) -> Res {
    let (fid, _) = app.device(&h)?;
    let pushes: Vec<(String, String)> = {
        let mut s = app.lock();
        let added = s.add_results(&fid, items).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
        added.iter().filter_map(|o| tell_kids(&s, &fid, o)).collect()
    };
    let n = pushes.len();
    for (t, b) in pushes {
        app.notify(&fid, t, b);
    }
    ok(json!({ "ok": true, "told": n }))
}

async fn status(State(app): State<App>, h: HeaderMap, Json(b): Json<Value>) -> Res {
    let (fid, did) = app.device(&h)?;
    let mut s = app.lock();
    if let Some(d) = s.family_mut(&fid).devices.iter_mut().find(|d| d.id == did) {
        d.status = b;
    }
    s.save_families().map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    ok(json!({ "ok": true }))
}

// ---------- 看着：响了没人确认、设备离线 ----------

fn watch_once(app: &App) {
    let mut pushes: Vec<(String, String, String)> = Vec::new();
    {
        let mut s = app.lock();
        let fids: Vec<String> = s.families.iter().map(|f| f.id.clone()).collect();
        for fid in fids {
            let mut changed = false;
            for (occ, r) in s.overdue(&fid) {
                let at = occ.rsplit('@').next().unwrap_or(&r.at).to_string();
                let mins = s.homes[&fid].plan.settings.nag_minutes;
                pushes.push((fid.clone(), format!("{} · {}", r.who, r.what), format!("{at} 响过，{mins} 分钟了还没确认。打个电话问问？")));
                s.homes.get_mut(&fid).expect("家庭在").watch.nagged.push(occ);
                changed = true;
            }
            let now = local_now(&s.homes[&fid].plan.settings).timestamp();
            let devices = s.family(&fid).devices.clone();
            for d in devices {
                let told = s.homes[&fid].watch.offline.contains(&d.id);
                let away = d.last_seen_ts > 0 && now - d.last_seen_ts > 1800;
                let home = s.homes.get_mut(&fid).expect("家庭在");
                if away && !told {
                    home.watch.offline.push(d.id.clone());
                    pushes.push((fid.clone(), d.name.clone(), format!("半个小时没联网了（最后 {}）。断网时提醒照常响，联网后补传。", d.last_seen.clone().unwrap_or_default())));
                    changed = true;
                } else if !away && told {
                    home.watch.offline.retain(|x| x != &d.id);
                    pushes.push((fid.clone(), d.name.clone(), "又连上了。".into()));
                    changed = true;
                }
            }
            let home = s.homes.get_mut(&fid).expect("家庭在");
            if home.watch.nagged.len() > 500 {
                let n = home.watch.nagged.len() - 500;
                home.watch.nagged.drain(..n);
            }
            if changed {
                let _ = s.save_watch(&fid);
            }
        }
    }
    for (fid, t, b) in pushes {
        app.notify(&fid, t, b);
    }
}

fn router(app: App) -> Router {
    Router::new()
        .route("/", get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], PAGE) }))
        .route("/api/family", post(create_family))
        .route("/api/join", post(join))
        .route("/api/state", get(state))
        .route("/api/reminder", post(put_reminder))
        .route("/api/reminder/delete", post(delete_reminder))
        .route("/api/photo", post(put_photo))
        .route("/api/photo/{name}", get(get_photo))
        .route("/api/photo/delete", post(delete_photo))
        .route("/api/photo/caption", post(caption_photo))
        .route("/api/message", post(put_message))
        .route("/api/settings", post(put_settings))
        .route("/api/me", post(put_me))
        .route("/api/push-test", post(test_push))
        .route("/api/pair-code", post(new_pair_code))
        .route("/api/device/delete", post(delete_device))
        .route("/family/pair", post(pair))
        .route("/family/plan.json", get(plan))
        .route("/family/photo/{name}", get(device_photo))
        .route("/family/sound/{name}", get(device_sound))
        .route("/family/results", post(results))
        .route("/family/status", post(status))
        .layer(DefaultBodyLimit::max(12 << 20))
        .with_state(app)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut port = 8768u16;
    let mut host = "0.0.0.0".to_string();
    let mut data = "image/out/family-server".to_string();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => port = args.next().and_then(|p| p.parse().ok()).unwrap_or(port),
            "--host" => host = args.next().unwrap_or(host),
            "--data" => data = args.next().unwrap_or(data),
            _ => anyhow::bail!("不认识 {a}；用法：family-server [--port 8768] [--host 0.0.0.0] [--data 目录]"),
        }
    }
    std::fs::create_dir_all(&data)?;
    let app = App::new(Store::open(std::path::Path::new(&data)));
    let watcher = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            watch_once(&watcher);
        }
    });
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    eprintln!("[family-server] http://{host}:{port}/  数据在 {}", std::fs::canonicalize(&data)?.display());
    axum::serve(listener, router(app)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn app() -> App {
        std::env::set_var("FAMILY_VOICE", "off");
        let d = std::env::temp_dir().join(format!("family-api-{}", store::new_token()));
        App::new(Store::open(&d))
    }

    async fn call(app: &App, method: &str, uri: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri).header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let body = if body.is_null() { Body::empty() } else { Body::from(body.to_string()) };
        let r = router(app.clone()).oneshot(req.body(body).unwrap()).await.unwrap();
        let code = r.status();
        let b = r.into_body().collect().await.unwrap().to_bytes();
        (code, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    /// 一条线：子女建家庭 → 加提醒、捎话 → 设备配对、拉计划 → 回传已完成 → 子女看到今天的状态。
    #[tokio::test]
    async fn kids_to_device_and_back() {
        let app = app();
        let (c, j) = call(&app, "POST", "/api/family", None, json!({ "family_name": "我们家", "me": "小明" })).await;
        assert_eq!(c, StatusCode::OK, "{j}");
        let kid = j["token"].as_str().unwrap().to_string();
        let (c, _) = call(&app, "GET", "/api/state", None, Value::Null).await;
        assert_eq!(c, StatusCode::UNAUTHORIZED);
        let (_, st) = call(&app, "GET", "/api/state", Some(&kid), Value::Null).await;
        let pair_code = st["family"]["pair_code"].as_str().unwrap().to_string();
        let (c, j) = call(&app, "POST", "/api/reminder", Some(&kid), json!({ "who": "妈妈", "what": "吃降压药", "at": "08:30", "note": "饭后" })).await;
        assert_eq!(c, StatusCode::OK, "{j}");
        let rid = j["id"].as_str().unwrap().to_string();
        let (c, _) = call(&app, "POST", "/api/reminder", Some(&kid), json!({ "what": "复查", "repeat": "weekly" })).await;
        assert_eq!(c, StatusCode::BAD_REQUEST, "每周的要给哪几天");
        call(&app, "POST", "/api/message", Some(&kid), json!({ "text": "周五回来吃饭" })).await;

        let (c, _) = call(&app, "POST", "/family/pair", None, json!({ "code": "000000x", "name": "屏" })).await;
        assert_eq!(c, StatusCode::NOT_FOUND);
        let (c, j) = call(&app, "POST", "/family/pair", None, json!({ "code": pair_code, "name": "客厅的屏" })).await;
        assert_eq!(c, StatusCode::OK, "{j}");
        let dev = j["token"].as_str().unwrap().to_string();
        let (c, _) = call(&app, "GET", "/family/plan.json", Some(&kid), Value::Null).await;
        assert_eq!(c, StatusCode::UNAUTHORIZED, "子女的口令不能当设备用");
        let (_, plan) = call(&app, "GET", "/family/plan.json", Some(&dev), Value::Null).await;
        assert_eq!(plan["reminders"][0]["what"], "吃降压药");
        assert_eq!(plan["messages"][0]["from"], "小明");
        let v = plan["version"].as_u64().unwrap();
        let (c, _) = call(&app, "GET", &format!("/family/plan.json?v={v}"), Some(&dev), Value::Null).await;
        assert_eq!(c, StatusCode::NOT_MODIFIED);

        let date = st["date"].as_str().unwrap();
        let occ = format!("{rid}@{date}@08:30");
        let mid = plan["messages"][0]["id"].as_str().unwrap();
        let items = json!([
            { "id": rid, "occurrence": occ, "action": "fired", "at": format!("{date} 08:30") },
            { "id": rid, "occurrence": occ, "action": "done", "at": format!("{date} 08:31") },
            { "id": mid, "action": "seen", "at": format!("{date} 08:32") },
        ]);
        let (_, j) = call(&app, "POST", "/family/results", Some(&dev), items.clone()).await;
        assert_eq!(j["told"], 2, "已完成、看到了推给子女");
        let (_, j) = call(&app, "POST", "/family/results", Some(&dev), items).await;
        assert_eq!(j["told"], 0, "重发不重复");
        call(&app, "POST", "/family/status", Some(&dev), json!({ "version": v, "local": [{ "who": "妈妈", "what": "浇花", "at": "17:00" }] })).await;

        let (_, st) = call(&app, "GET", "/api/state", Some(&kid), Value::Null).await;
        assert_eq!(st["today"][0]["state"], "done");
        assert_eq!(st["tomorrow"][0]["state"], "waiting", "每天的明天也有");
        assert_eq!(st["messages"][0]["seen_at"], format!("{date} 08:32"));
        assert_eq!(st["family"]["devices"][0]["online"], true);
        assert_eq!(st["family"]["devices"][0]["local"][0]["what"], "浇花");
        assert_eq!(st["results"].as_array().unwrap().len(), 3);
        assert_ne!(st["family"]["pair_code"], pair_code, "配对码用过就换");

        // 第二个子女拿邀请码加入，看到同一个家。
        let invite = st["family"]["invite_code"].as_str().unwrap();
        let (_, j) = call(&app, "POST", "/api/join", None, json!({ "invite_code": invite, "me": "小红" })).await;
        let (_, st2) = call(&app, "GET", "/api/state", Some(j["token"].as_str().unwrap()), Value::Null).await;
        assert_eq!(st2["family"]["members"].as_array().unwrap().len(), 2);
        assert_eq!(st2["reminders"][0]["by"], "小明");
    }

    #[tokio::test]
    async fn photos_need_jpeg_or_png() {
        let app = app();
        let (_, j) = call(&app, "POST", "/api/family", None, json!({ "me": "小明" })).await;
        let kid = j["token"].as_str().unwrap().to_string();
        let up = |body: Vec<u8>| {
            let app = app.clone();
            let kid = kid.clone();
            async move {
                let req = Request::post("/api/photo?caption=%E8%A5%BF%E6%B9%96").header("authorization", format!("Bearer {kid}")).body(Body::from(body)).unwrap();
                router(app).oneshot(req).await.unwrap().status()
            }
        };
        assert_eq!(up(b"hello".to_vec()).await, StatusCode::BAD_REQUEST);
        assert_eq!(up(vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]).await, StatusCode::OK);
        let (_, st) = call(&app, "GET", "/api/state", Some(&kid), Value::Null).await;
        assert_eq!(st["photos"][0]["caption"], "西湖");
        let name = st["photos"][0]["name"].as_str().unwrap();
        assert!(name.ends_with(".jpg"));
        let req = Request::get(format!("/api/photo/{name}")).header("authorization", format!("Bearer {kid}")).body(Body::empty()).unwrap();
        assert_eq!(router(app.clone()).oneshot(req).await.unwrap().status(), StatusCode::OK);
    }
}
