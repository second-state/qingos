//! 服务端的数据：家庭、成员、设备，每个家庭的计划（提醒、捎话、设置）、回传、照片。
//!
//! 全在一个目录里，JSON 文件，写的时候先写临时文件再换名：
//!   families.json            家庭、成员、设备。口令只存 SHA-256。
//!   <家庭>/plan.json          提醒、捎话、设置、版本号
//!   <家庭>/results.json       设备回传的
//!   <家庭>/photos/ photos.json  照片和说明
//!   <家庭>/sounds/            提前合成的声音
//!   <家庭>/watch.json         提醒过子女的（催过的、离线报过的），重启不重复报

use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Member {
    pub id: String,
    pub name: String,
    /// 口令的 SHA-256。
    pub token: String,
    /// 推到子女手机的地址（Bark：https://api.day.app/<key>）。没有就不推。
    #[serde(default)]
    pub bark: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub token: String,
    pub paired_at: String,
    /// 最后一次来要东西的时间（家庭时区）。
    #[serde(default)]
    pub last_seen: Option<String>,
    #[serde(default)]
    pub last_seen_ts: i64,
    /// 设备报的：同步到第几版、爸妈嘴上加的提醒。
    #[serde(default)]
    pub status: Value,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Family {
    pub id: String,
    pub name: String,
    /// 别的子女加入用的邀请码。
    pub invite: String,
    /// 设备配对用的码：用一次换一个。
    pub pair: String,
    pub members: Vec<Member>,
    #[serde(default)]
    pub devices: Vec<Device>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Reminder {
    pub id: String,
    /// 爸爸 / 妈妈 / 两人。
    pub who: String,
    pub what: String,
    /// HH:MM。
    pub at: String,
    /// daily / once / weekly。
    pub repeat: String,
    /// once 的日期 YYYY-MM-DD。
    #[serde(default)]
    pub date: Option<String>,
    /// weekly 的星期几：1 是星期一，7 是星期日。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<u8>,
    /// false 是只在清单里显示的备忘。
    #[serde(default = "yes")]
    pub remind: bool,
    #[serde(default)]
    pub note: String,
    /// 到点念的那句，提前合成的 WAV 文件名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    /// 哪个子女设的。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

fn yes() -> bool {
    true
}

impl Reminder {
    /// 这一天有没有这条。
    pub fn on(&self, day: &str, weekday: u8) -> bool {
        match self.repeat.as_str() {
            "once" => self.date.as_deref() == Some(day),
            "weekly" => self.days.contains(&weekday),
            _ => true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Message {
    pub id: String,
    pub from: String,
    pub text: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    /// 「稍后提醒」推几分钟。
    pub snooze_minutes: u32,
    /// 家庭时区，"+08:00"。提醒时间、今天是哪天都按它算，不按服务器在哪。
    #[serde(default = "east8")]
    pub timezone: String,
    /// 响过多少分钟没确认就推给子女；0 是不推。
    #[serde(default = "thirty")]
    pub nag_minutes: u32,
}

fn east8() -> String {
    "+08:00".into()
}
fn thirty() -> u32 {
    30
}

impl Default for Settings {
    fn default() -> Self {
        Settings { snooze_minutes: 20, timezone: east8(), nag_minutes: 30 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Plan {
    pub version: u64,
    #[serde(default)]
    pub saved_at: Option<String>,
    #[serde(default)]
    pub reminders: Vec<Reminder>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub messages: Vec<Message>,
}

impl Default for Plan {
    fn default() -> Self {
        Plan { version: 1, saved_at: None, reminders: vec![], settings: Settings::default(), messages: vec![] }
    }
}

/// 设备回传的一条：done / snooze / fired / unconfirmed / seen / message。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    #[serde(default)]
    pub id: String,
    /// 哪一次发生：id@日期@时间。按它和 action 去重。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<String>,
    pub action: String,
    #[serde(default)]
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub received_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct PhotoMeta {
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub by: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Watch {
    /// 催过的发生（响了没人确认，推给过子女）。
    #[serde(default)]
    pub nagged: Vec<String>,
    /// 报过离线的设备。
    #[serde(default)]
    pub offline: Vec<String>,
}

/// 一个家庭的全部：放内存里，改了就写盘。
pub struct Home {
    pub plan: Plan,
    pub results: Vec<Outcome>,
    pub photos: BTreeMap<String, PhotoMeta>,
    pub watch: Watch,
}

pub struct Store {
    pub dir: PathBuf,
    pub families: Vec<Family>,
    pub homes: BTreeMap<String, Home>,
}

pub fn sha(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("系统给不了随机数");
    b
}

pub fn new_token() -> String {
    random_bytes::<32>().iter().map(|b| format!("{b:02x}")).collect()
}

/// 邀请码：六个字符，去掉容易看错的 0 O 1 I L。
pub fn new_invite() -> String {
    const A: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
    random_bytes::<6>().iter().map(|b| A[*b as usize % A.len()] as char).collect()
}

/// 配对码：六个数字，设备屏上好输。
pub fn new_pair() -> String {
    let b = random_bytes::<4>();
    format!("{:06}", u32::from_le_bytes(b) % 1_000_000)
}

pub fn new_id(prefix: &str) -> String {
    let b = random_bytes::<4>();
    format!("{prefix}{}{:02x}{:02x}", Utc::now().timestamp_millis(), b[0], b[1])
}

pub fn tz(s: &Settings) -> FixedOffset {
    parse_tz(&s.timezone).unwrap_or_else(|| FixedOffset::east_opt(8 * 3600).unwrap())
}

pub fn parse_tz(s: &str) -> Option<FixedOffset> {
    let s = s.trim();
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => (1, s),
    };
    let (h, m) = rest.split_once(':').unwrap_or((rest, "0"));
    let secs = sign * (h.parse::<i32>().ok()? * 3600 + m.parse::<i32>().ok()? * 60);
    FixedOffset::east_opt(secs)
}

pub fn local_now(s: &Settings) -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&tz(s))
}

pub fn stamp(t: &DateTime<FixedOffset>) -> String {
    t.format("%Y-%m-%d %H:%M").to_string()
}

fn read<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// 先写临时文件、刷盘，再换名：写到一半断电，旧文件还在。
pub fn write_atomic(p: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension("tmp");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, p)?;
    Ok(())
}

fn write_json<T: Serialize>(p: &Path, v: &T) -> Result<()> {
    write_atomic(p, &serde_json::to_vec_pretty(v)?)
}

/// 照片、声音的名字只留安全的字符。
pub fn safe_name(s: &str) -> String {
    let base = s.rsplit('/').next().unwrap_or(s);
    let n: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    n.trim_start_matches('.').to_string()
}

/// 今天的一条：时间、谁、做什么、现在什么状态。子女端看的就是这个。
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TodayItem {
    pub id: String,
    pub who: String,
    pub what: String,
    pub at: String,
    pub note: String,
    pub remind: bool,
    /// memo 备忘 / waiting 等着 / fired 响了没确认 / snoozed 稍后 / done 已确认完成 / unconfirmed 没有确认。
    pub state: String,
    /// 状态是几点发生的。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_at: Option<String>,
}

impl Store {
    pub fn open(dir: &Path) -> Store {
        let families: Vec<Family> = read(&dir.join("families.json"));
        let mut homes = BTreeMap::new();
        for f in &families {
            let d = dir.join(&f.id);
            let plan: Option<Plan> = std::fs::read(d.join("plan.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
            homes.insert(
                f.id.clone(),
                Home { plan: plan.unwrap_or_default(), results: read(&d.join("results.json")), photos: read(&d.join("photos.json")), watch: read(&d.join("watch.json")) },
            );
        }
        Store { dir: dir.to_path_buf(), families, homes }
    }

    pub fn family_dir(&self, fid: &str) -> PathBuf {
        self.dir.join(safe_name(fid))
    }
    pub fn photos_dir(&self, fid: &str) -> PathBuf {
        self.family_dir(fid).join("photos")
    }
    pub fn sounds_dir(&self, fid: &str) -> PathBuf {
        self.family_dir(fid).join("sounds")
    }

    pub fn save_families(&self) -> Result<()> {
        write_json(&self.dir.join("families.json"), &self.families)
    }
    pub fn save_plan(&self, fid: &str) -> Result<()> {
        write_json(&self.family_dir(fid).join("plan.json"), &self.homes[fid].plan)
    }
    pub fn save_results(&self, fid: &str) -> Result<()> {
        write_json(&self.family_dir(fid).join("results.json"), &self.homes[fid].results)
    }
    pub fn save_photos(&self, fid: &str) -> Result<()> {
        write_json(&self.family_dir(fid).join("photos.json"), &self.homes[fid].photos)
    }
    pub fn save_watch(&self, fid: &str) -> Result<()> {
        write_json(&self.family_dir(fid).join("watch.json"), &self.homes[fid].watch)
    }

    /// 计划改了：版本号加一，写盘。设备按版本号知道要不要拉。
    pub fn bump(&mut self, fid: &str) -> Result<u64> {
        let home = self.homes.get_mut(fid).expect("家庭在");
        home.plan.version += 1;
        home.plan.saved_at = Some(stamp(&local_now(&home.plan.settings)));
        let v = home.plan.version;
        self.save_plan(fid)?;
        Ok(v)
    }

    /// 建一个家庭，建的人是第一个成员。返回（家庭 id，成员 id，口令）。
    pub fn create_family(&mut self, name: &str, me: &str) -> Result<(String, String, String)> {
        let fid = new_id("f");
        let token = new_token();
        let mid = new_id("u");
        let plan = Plan::default();
        let f = Family {
            id: fid.clone(),
            name: name.to_string(),
            invite: new_invite(),
            pair: new_pair(),
            members: vec![Member { id: mid.clone(), name: me.to_string(), token: sha(&token), bark: None }],
            devices: vec![],
            created_at: stamp(&local_now(&plan.settings)),
        };
        self.families.push(f);
        self.homes.insert(fid.clone(), Home { plan, results: vec![], photos: BTreeMap::new(), watch: Watch::default() });
        std::fs::create_dir_all(self.photos_dir(&fid))?;
        self.save_families()?;
        self.save_plan(&fid)?;
        Ok((fid, mid, token))
    }

    /// 拿邀请码加入。返回（家庭 id，成员 id，口令）。
    pub fn join(&mut self, invite: &str, me: &str) -> Option<(String, String, String)> {
        let code = invite.trim().to_ascii_uppercase();
        let f = self.families.iter_mut().find(|f| f.invite == code)?;
        let token = new_token();
        let mid = new_id("u");
        f.members.push(Member { id: mid.clone(), name: me.to_string(), token: sha(&token), bark: None });
        let fid = f.id.clone();
        self.save_families().ok()?;
        Some((fid, mid, token))
    }

    /// 设备拿配对码换口令。配对码用一次就换。
    pub fn pair(&mut self, code: &str, name: &str) -> Option<(String, String, String)> {
        let code = code.trim();
        if code.len() != 6 {
            return None;
        }
        let f = self.families.iter_mut().find(|f| f.pair == code)?;
        let token = new_token();
        let did = new_id("d");
        let now = Utc::now();
        f.devices.push(Device { id: did.clone(), name: name.to_string(), token: sha(&token), paired_at: now.format("%Y-%m-%d %H:%M UTC").to_string(), ..Default::default() });
        f.pair = new_pair();
        let fid = f.id.clone();
        self.save_families().ok()?;
        Some((fid, did, token))
    }

    pub fn member(&self, token: &str) -> Option<(String, String)> {
        let h = sha(token);
        self.families.iter().find_map(|f| f.members.iter().find(|m| m.token == h).map(|m| (f.id.clone(), m.id.clone())))
    }

    pub fn device(&self, token: &str) -> Option<(String, String)> {
        let h = sha(token);
        self.families.iter().find_map(|f| f.devices.iter().find(|d| d.token == h).map(|d| (f.id.clone(), d.id.clone())))
    }

    pub fn family(&self, fid: &str) -> &Family {
        self.families.iter().find(|f| f.id == fid).expect("家庭在")
    }
    pub fn family_mut(&mut self, fid: &str) -> &mut Family {
        self.families.iter_mut().find(|f| f.id == fid).expect("家庭在")
    }

    /// 设备来过：记时间。只在内存里改，每五分钟或别的写盘时一起落。
    pub fn touch_device(&mut self, fid: &str, did: &str) {
        let now = local_now(&self.homes[fid].plan.settings);
        let f = self.family_mut(fid);
        if let Some(d) = f.devices.iter_mut().find(|d| d.id == did) {
            let flush = now.timestamp() - d.last_seen_ts > 300;
            d.last_seen = Some(stamp(&now));
            d.last_seen_ts = now.timestamp();
            if flush {
                let _ = self.save_families();
            }
        }
    }

    pub fn photo_list(&self, fid: &str) -> Vec<Value> {
        let dir = self.photos_dir(fid);
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.retain(|n| {
            let l = n.to_ascii_lowercase();
            l.ends_with(".jpg") || l.ends_with(".jpeg") || l.ends_with(".png")
        });
        names.sort();
        let meta = &self.homes[fid].photos;
        names
            .into_iter()
            .map(|n| {
                let st = std::fs::metadata(dir.join(&n)).ok();
                let size = st.as_ref().map(|s| s.len()).unwrap_or(0);
                let mtime = st.and_then(|s| s.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                let m = meta.get(&n).cloned().unwrap_or_default();
                // 版本标记：同名换了一张，设备才知道要重新下。
                json!({ "name": n, "tag": format!("{size}-{mtime}"), "caption": m.caption, "by": m.by })
            })
            .collect()
    }

    /// 给设备的计划：没看过的捎话才给。
    pub fn device_plan(&self, fid: &str) -> Value {
        let p = &self.homes[fid].plan;
        let msgs: Vec<&Message> = p.messages.iter().filter(|m| m.seen_at.is_none()).collect();
        json!({ "version": p.version, "family": self.family(fid).name, "reminders": p.reminders, "photos": self.photo_list(fid), "settings": p.settings, "messages": msgs })
    }

    /// 设备回传：同一次发生的同一个动作只记一次。返回新记下的（推给子女用）。
    pub fn add_results(&mut self, fid: &str, items: Vec<Outcome>) -> Result<Vec<Outcome>> {
        let now = stamp(&local_now(&self.homes[fid].plan.settings));
        let home = self.homes.get_mut(fid).expect("家庭在");
        let mut seen: HashSet<(String, Option<String>, String)> = home.results.iter().map(|r| (r.id.clone(), r.occurrence.clone(), r.action.clone())).collect();
        let mut added = Vec::new();
        let mut plan_changed = false;
        for mut it in items {
            if it.action == "seen" {
                for m in home.plan.messages.iter_mut() {
                    if m.id == it.id && m.seen_at.is_none() {
                        m.seen_at = Some(if it.at.is_empty() { now.clone() } else { it.at.clone() });
                        plan_changed = true;
                    }
                }
            }
            // 捎话没有 occurrence：按内容和时间去重。
            let dup = if it.action == "message" {
                home.results.iter().any(|r| r.action == "message" && r.text == it.text && r.at == it.at)
            } else {
                seen.contains(&(it.id.clone(), it.occurrence.clone(), it.action.clone()))
            };
            if dup {
                continue;
            }
            it.received_at = now.clone();
            seen.insert((it.id.clone(), it.occurrence.clone(), it.action.clone()));
            home.results.push(it.clone());
            added.push(it);
        }
        // 留最近两千条，够看两三个月。
        if home.results.len() > 2000 {
            let n = home.results.len() - 2000;
            home.results.drain(..n);
        }
        self.save_results(fid)?;
        if plan_changed {
            self.bump(fid)?;
        }
        Ok(added)
    }

    /// 今天的事：每条按回传算出状态。
    pub fn today(&self, fid: &str) -> Vec<TodayItem> {
        let home = &self.homes[fid];
        let now = local_now(&home.plan.settings);
        let day = now.format("%Y-%m-%d").to_string();
        let wd = now.weekday().number_from_monday() as u8;
        let mut rows: Vec<TodayItem> = home
            .plan
            .reminders
            .iter()
            .filter(|r| r.on(&day, wd))
            .map(|r| {
                let prefix = format!("{}@{}@", r.id, day);
                let last = home.results.iter().rev().find(|o| o.occurrence.as_deref().is_some_and(|x| x.starts_with(&prefix)) && ["done", "snooze", "fired", "unconfirmed"].contains(&o.action.as_str()));
                let (state, state_at) = match (r.remind, last) {
                    (false, _) => ("memo", None),
                    (true, None) => ("waiting", None),
                    (true, Some(o)) => (
                        match o.action.as_str() {
                            "done" => "done",
                            "snooze" => "snoozed",
                            "fired" => "fired",
                            _ => "unconfirmed",
                        },
                        Some(o.at.get(11..).unwrap_or(&o.at).to_string()),
                    ),
                };
                TodayItem { id: r.id.clone(), who: r.who.clone(), what: r.what.clone(), at: r.at.clone(), note: r.note.clone(), remind: r.remind, state: state.into(), state_at }
            })
            .collect();
        rows.sort_by(|a, b| a.at.cmp(&b.at));
        rows
    }

    /// 明天的事：设计稿子女端「明早」那几行。还没发生，只有等着和备忘。
    pub fn tomorrow(&self, fid: &str) -> Vec<TodayItem> {
        let home = &self.homes[fid];
        let t = local_now(&home.plan.settings) + Duration::days(1);
        let day = t.format("%Y-%m-%d").to_string();
        let wd = t.weekday().number_from_monday() as u8;
        let mut rows: Vec<TodayItem> = home
            .plan
            .reminders
            .iter()
            .filter(|r| r.on(&day, wd))
            .map(|r| TodayItem { id: r.id.clone(), who: r.who.clone(), what: r.what.clone(), at: r.at.clone(), note: r.note.clone(), remind: r.remind, state: if r.remind { "waiting" } else { "memo" }.into(), state_at: None })
            .collect();
        rows.sort_by(|a, b| a.at.cmp(&b.at));
        rows
    }

    /// 这七天传了几张照片（按文件的修改时间）。
    pub fn photos_this_week(&self, fid: &str) -> usize {
        let week = std::time::SystemTime::now() - std::time::Duration::from_secs(7 * 86400);
        std::fs::read_dir(self.photos_dir(fid))
            .map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t > week)).count())
            .unwrap_or(0)
    }

    /// 响了很久没人确认的：（发生，提醒）。催过的不再给。
    pub fn overdue(&self, fid: &str) -> Vec<(String, Reminder)> {
        let home = &self.homes[fid];
        let mins = home.plan.settings.nag_minutes as i64;
        if mins == 0 {
            return vec![];
        }
        let now = local_now(&home.plan.settings);
        let off = tz(&home.plan.settings);
        let mut out = Vec::new();
        for o in home.results.iter().filter(|o| o.action == "fired") {
            let Some(occ) = &o.occurrence else { continue };
            if home.watch.nagged.contains(occ) {
                continue;
            }
            let answered = home.results.iter().any(|x| x.occurrence.as_ref() == Some(occ) && x.action != "fired");
            if answered {
                continue;
            }
            let Ok(t) = chrono::NaiveDateTime::parse_from_str(&o.at, "%Y-%m-%d %H:%M") else { continue };
            let Some(t) = t.and_local_timezone(off).single() else { continue };
            let late = now - t;
            // 太久以前的（服务端停过、设备补传的）不催：催了也晚了。
            if late >= Duration::minutes(mins) && late < Duration::hours(6) {
                if let Some(r) = home.plan.reminders.iter().find(|r| r.id == o.id) {
                    out.push((occ.clone(), r.clone()));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("family-store-{}", new_token()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn family_join_pair_and_tokens() {
        let dir = tmp();
        let mut s = Store::open(&dir);
        let (fid, _, tok) = s.create_family("我们家", "小明").unwrap();
        assert_eq!(s.member(&tok).unwrap().0, fid);
        assert!(s.member("nope").is_none());
        let invite = s.family(&fid).invite.clone();
        let (fid2, _, tok2) = s.join(&invite.to_lowercase(), "小红").unwrap();
        assert_eq!(fid2, fid);
        assert_ne!(tok, tok2);
        let code = s.family(&fid).pair.clone();
        let (_, _, dtok) = s.pair(&code, "客厅的屏").unwrap();
        assert!(s.device(&dtok).is_some());
        assert!(s.pair(&code, "又一台").is_none(), "配对码用一次就换");
        // 重开：都还在，口令没明文落盘。
        let s2 = Store::open(&dir);
        assert_eq!(s2.families[0].members.len(), 2);
        let raw = std::fs::read_to_string(dir.join("families.json")).unwrap();
        assert!(!raw.contains(&tok));
    }

    #[test]
    fn results_dedupe_and_today_state() {
        let dir = tmp();
        let mut s = Store::open(&dir);
        let (fid, _, _) = s.create_family("家", "我").unwrap();
        let now = local_now(&Settings::default());
        let day = now.format("%Y-%m-%d").to_string();
        let wd = now.weekday().number_from_monday() as u8;
        let other = if wd == 1 { 2 } else { 1 };
        let home = s.homes.get_mut(&fid).unwrap();
        home.plan.reminders = vec![
            Reminder { id: "r1".into(), who: "妈妈".into(), what: "吃药".into(), at: "08:00".into(), repeat: "daily".into(), remind: true, ..Default::default() },
            Reminder { id: "r2".into(), who: "爸爸".into(), what: "复查".into(), at: "09:00".into(), repeat: "weekly".into(), days: vec![other], remind: true, ..Default::default() },
            Reminder { id: "r3".into(), who: "两人".into(), what: "买菜".into(), at: "10:00".into(), repeat: "once".into(), date: Some(day.clone()), remind: false, ..Default::default() },
        ];
        let occ = format!("r1@{day}@08:00");
        let fired = Outcome { id: "r1".into(), occurrence: Some(occ.clone()), action: "fired".into(), at: format!("{day} 08:00"), ..Default::default() };
        let done = Outcome { id: "r1".into(), occurrence: Some(occ.clone()), action: "done".into(), at: format!("{day} 08:03"), ..Default::default() };
        assert_eq!(s.add_results(&fid, vec![fired.clone()]).unwrap().len(), 1);
        let t = s.today(&fid);
        assert_eq!(t.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["r1", "r3"], "每周的不在今天");
        assert_eq!(t[0].state, "fired");
        assert_eq!(t[1].state, "memo");
        assert_eq!(s.add_results(&fid, vec![done.clone(), done.clone(), fired]).unwrap().len(), 1, "重发不重复");
        assert_eq!(s.today(&fid)[0].state, "done");
        assert_eq!(s.today(&fid)[0].state_at.as_deref(), Some("08:03"));
    }

    #[test]
    fn seen_marks_message_and_overdue_nags_once() {
        let dir = tmp();
        let mut s = Store::open(&dir);
        let (fid, _, _) = s.create_family("家", "我").unwrap();
        let now = local_now(&Settings::default());
        let home = s.homes.get_mut(&fid).unwrap();
        home.plan.messages.push(Message { id: "m1".into(), from: "小明".into(), text: "周五回".into(), at: "x".into(), ..Default::default() });
        home.plan.reminders.push(Reminder { id: "r1".into(), who: "妈妈".into(), what: "吃药".into(), at: "08:00".into(), repeat: "daily".into(), remind: true, ..Default::default() });
        let v = home.plan.version;
        s.add_results(&fid, vec![Outcome { id: "m1".into(), action: "seen".into(), at: "2026-10-21 09:00".into(), ..Default::default() }]).unwrap();
        assert_eq!(s.homes[&fid].plan.version, v + 1);
        assert_eq!(s.device_plan(&fid)["messages"].as_array().unwrap().len(), 0);
        let at = stamp(&(now - Duration::minutes(45)));
        let occ = "r1@x@08:00".to_string();
        s.add_results(&fid, vec![Outcome { id: "r1".into(), occurrence: Some(occ.clone()), action: "fired".into(), at, ..Default::default() }]).unwrap();
        assert_eq!(s.overdue(&fid).len(), 1);
        s.homes.get_mut(&fid).unwrap().watch.nagged.push(occ);
        assert!(s.overdue(&fid).is_empty());
    }

    #[test]
    fn names_and_tz() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("我的.jpg"), "__.jpg");
        assert_eq!(parse_tz("+08:00").unwrap().local_minus_utc(), 8 * 3600);
        assert_eq!(parse_tz("-05:30").unwrap().local_minus_utc(), -(5 * 3600 + 1800));
        assert_eq!(new_pair().len(), 6);
    }
}
