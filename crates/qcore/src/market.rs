//! 集市（ADR 0037）的列表和设备这头的记录。
//!
//! 列表是一个签过名的 JSON（ADR 0038）：这里只解析、比 `seq`、挑语言、比权限。
//! 验签名在 `qconsole::ota::verify`（和升级包共用），下载和装在 qdevice 的 market。
//!
//! 状态盘上的 `/var/qing/market/`：
//! - `list.json`、`list.json.sig`：最后收下的那份列表。没网时集市的页照它画。
//! - `seq`：见过的最大的 `seq`。比它小的列表不收。
//! - `from.json`：哪些 app 是从集市装的，装的是哪个版本、sha256、权限。不在这里的 app 集市不换它。

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 设备认的列表格式。
pub const FORMAT: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    pub format: u32,
    pub seq: u64,
    pub issued: String,
    pub apps: Vec<Entry>,
    pub stopped: Vec<Stop>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    pub version: String,
    /// 要的最低系统版本。空的是不限。
    pub system: String,
    pub author: String,
    pub langs: Vec<String>,
    pub title: BTreeMap<String, String>,
    pub description: BTreeMap<String, String>,
    /// 相对集市地址的路径。
    pub package: String,
    pub sha256: String,
    pub size: u64,
    pub cover: String,
    pub shots: Vec<String>,
    pub permissions: Perms,
}

/// 停用单上的一个 app。`reason` 有 `en`、`zh`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stop {
    pub name: String,
    pub reason: BTreeMap<String, String>,
}

/// app 要的权限：照清单抄（ADR 0038）。`mcu` 和人格不在这里：集市一直不收。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Perms {
    pub network: bool,
    pub hosts: Vec<String>,
    pub location: bool,
    pub mic: bool,
    pub call: bool,
    pub listen: u16,
    pub lan: bool,
    pub mdns: bool,
}

impl Perms {
    /// 清单里要的权限。`hosts` 等第 7 步（ADR 0041）进清单，现在是空的。
    pub fn of(m: &crate::config::AppManifest) -> Perms {
        let a = &m.app;
        Perms {
            network: a.network,
            hosts: Vec::new(),
            location: a.location,
            mic: a.mic,
            call: a.call,
            listen: a.listen,
            lan: a.lan,
            mdns: !a.mdns.is_empty(),
        }
    }

    /// 要不要人按 A：要了任何一样。
    pub fn any(&self) -> bool {
        self.network || self.location || self.mic || self.call || self.listen != 0 || self.lan || self.mdns
    }

    /// 比 `old` 多要了没有。更新时多要了就不自动装（ADR 0037 第 8 条）。
    pub fn adds_to(&self, old: &Perms) -> bool {
        let more = self.added(old);
        more.any() || !more.hosts.is_empty()
    }

    /// 比 `old` 多要的那几样。屏上问更新时只列这些（ADR 0080 第 9 条）。
    pub fn added(&self, old: &Perms) -> Perms {
        Perms {
            network: self.network && !old.network,
            hosts: self.hosts.iter().filter(|h| !old.hosts.contains(h)).cloned().collect(),
            location: self.location && !old.location,
            mic: self.mic && !old.mic,
            call: self.call && !old.call,
            listen: if self.listen != old.listen { self.listen } else { 0 },
            lan: self.lan && !old.lan,
            mdns: self.mdns && !old.mdns,
        }
    }

    /// 装之前屏上列的那几行。
    pub fn lines(&self, en: bool) -> Vec<String> {
        let pick = |zh: &str, e: &str| if en { e.to_string() } else { zh.to_string() };
        let mut out = Vec::new();
        // 只多了几个地址时 `network` 是 false（[`Perms::added`]）：也列。
        if self.network || !self.hosts.is_empty() {
            out.push(match (self.hosts.is_empty(), en) {
                (true, _) => pick("上网", "Internet"),
                (false, false) => format!("上网，只连 {}", self.hosts.join("、")),
                (false, true) => format!("Internet, only {}", self.hosts.join(", ")),
            });
        }
        if self.location {
            out.push(pick("知道设备在哪", "Where the device is"));
        }
        if self.mic {
            out.push(pick("录音", "Record sound"));
        }
        if self.call {
            out.push(pick("打电话", "Make calls"));
        }
        if self.listen != 0 || self.mdns {
            out.push(pick("附近的设备能连它", "Devices nearby can connect to it"));
        }
        if self.lan {
            out.push(pick("和附近的同一个 app 说话", "Talk to the same app nearby"));
        }
        out
    }
}

impl List {
    /// 解析列表的字节。不认的格式整份不收；不认的字段跳过。
    pub fn parse(bytes: &[u8]) -> Result<List> {
        let l: List = serde_json::from_slice(bytes).context("the list is not known JSON")?;
        if l.format != FORMAT {
            bail!("the list has format {}, this device knows only {FORMAT}", l.format);
        }
        Ok(l)
    }

    pub fn app(&self, name: &str) -> Option<&Entry> {
        self.apps.iter().find(|a| a.name == name)
    }

    pub fn stop(&self, name: &str) -> Option<&Stop> {
        self.stopped.iter().find(|s| s.name == name)
    }
}

/// 一个 app 为什么不能从集市装。屏上照界面的语言说。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// 系统比它要的旧：要先升级（它要的版本）。
    System(String),
    /// 系统自带同名的 app。
    Builtin,
    /// 同名的 app 是从卡或开发机装的：集市不换它（ADR 0037 第 8 条）。
    Elsewhere,
}

impl Blocked {
    pub fn text(&self, en: bool) -> String {
        match (self, en) {
            (Blocked::System(v), false) => format!("要先升级系统（要 {v}）"),
            (Blocked::System(v), true) => format!("Update the system first (needs {v})"),
            (Blocked::Builtin, false) => "系统自带同名的 app".into(),
            (Blocked::Builtin, true) => "The system has an app with this name".into(),
            (Blocked::Elsewhere, false) => "同名的 app 是从卡或电脑装的".into(),
            (Blocked::Elsewhere, true) => "An app with this name came from a card or a computer".into(),
        }
    }
}

/// 照界面的语言挑一种：先取界面的，没有取 `en`，再没有取第一种（ADR 0038）。
pub fn pick<'a>(m: &'a BTreeMap<String, String>, lang: &str) -> &'a str {
    let lang = if lang.starts_with("zh") { "zh" } else { "en" };
    m.get(lang).or_else(|| m.get("en")).or_else(|| m.values().next()).map(|s| s.as_str()).unwrap_or("")
}

/// 版本号比大小：按点分开，一段一段比数。`a` 比 `b` 新是 true。
pub fn newer(a: &str, b: &str) -> bool {
    let nums = |s: &str| s.split('.').map(|p| p.trim().parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (x, y) = (nums(a), nums(b));
    for i in 0..x.len().max(y.len()) {
        let (p, q) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if p != q {
            return p > q;
        }
    }
    false
}

/// 从集市装的一个 app：装的是哪个版本。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub version: String,
    pub sha256: String,
    pub author: String,
    pub perms: Perms,
}

/// 一台掌机能给附近掌机的一个 app（ADR 0043 第 3 条，`/nearby/apps` 的一项）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub name: String,
    pub version: String,
    pub sha256: String,
}

/// 一台掌机上人自己做的一个 app（ADR 0087，`/nearby/own` 的一项）。没有签名，收的那头在屏上说清楚。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Own {
    pub name: String,
    pub version: String,
    pub title: String,
    pub title_zh: Option<String>,
    pub title_en: Option<String>,
}

impl Own {
    pub fn of(a: &crate::apps::Installed) -> Own {
        Own { name: a.name.clone(), version: a.version.clone(), title: a.title.clone(), title_zh: a.title_zh.clone(), title_en: a.title_en.clone() }
    }

    /// 名字只有字母、数字、`-`、`_`，不超过 64 个：它要进路径。
    pub fn name_ok(name: &str) -> bool {
        !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }

    /// 这种语言的界面上叫什么。对方写的，最多 40 个字。
    pub fn title_in(&self, en: bool) -> String {
        let own = if en { &self.title_en } else { &self.title_zh };
        let t = own.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| self.title.clone());
        let t: String = t.trim().chars().filter(|c| !c.is_control()).take(40).collect();
        if t.is_empty() { self.name.clone() } else { t }
    }
}

/// 集市在状态盘上的东西。测试里换成临时目录。
#[derive(Debug, Clone)]
pub struct Disk {
    pub dir: PathBuf,
}

impl Default for Disk {
    fn default() -> Self {
        Disk { dir: PathBuf::from("/var/qing/market") }
    }
}

impl Disk {
    /// 见过的最大的 `seq`。没有是 0。
    pub fn seq(&self) -> u64 {
        std::fs::read_to_string(self.dir.join("seq")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
    }

    /// 存下一份验过签名的列表。`seq` 比见过的小就不收（防重放，ADR 0038 第 3 条）。
    /// 一样大的收：同一份列表，或者只带一个 app 的那种。
    pub fn accept(&self, bytes: &[u8], sig: &str) -> Result<List> {
        let l = List::parse(bytes)?;
        let seen = self.seq();
        if l.seq < seen {
            bail!("the seq of the list is {}, older than the last one {seen}, refused", l.seq);
        }
        std::fs::create_dir_all(&self.dir).with_context(|| format!("cannot create {}", self.dir.display()))?;
        // 只带一个 app 的列表不盖掉同一个 seq 的全列表：停用单两份一样，全的那份 app 多。
        let partial = self.list().is_some_and(|old| old.seq == l.seq && old.apps.len() > l.apps.len());
        if !partial {
            write(&self.dir.join("list.json"), bytes)?;
            write(&self.dir.join("list.json.sig"), sig.as_bytes())?;
        }
        write(&self.dir.join("seq"), l.seq.max(seen).to_string().as_bytes())?;
        Ok(l)
    }

    /// 最后收下的那份列表（存的时候验过签名）。
    pub fn list(&self) -> Option<List> {
        List::parse(&std::fs::read(self.dir.join("list.json")).ok()?).ok()
    }

    /// 从集市装的那些。
    pub fn records(&self) -> BTreeMap<String, Record> {
        std::fs::read(self.dir.join("from.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// 记下（`Some`）或去掉（`None`）一个从集市装的 app。
    pub fn set_record(&self, name: &str, r: Option<Record>) -> Result<()> {
        let mut all = self.records();
        match r {
            Some(r) => all.insert(name.to_string(), r),
            None => {
                // 卸了：留着的包也删（ADR 0043 第 5 条）。
                let _ = std::fs::remove_file(self.pkg(name));
                all.remove(name)
            }
        };
        std::fs::create_dir_all(&self.dir)?;
        write(&self.dir.join("from.json"), &serde_json::to_vec_pretty(&all)?)
    }

    /// 从集市装的 app 留着的包（ADR 0043 第 5 条）。附近的掌机从这里拿。
    pub fn pkg(&self, name: &str) -> PathBuf {
        self.dir.join("pkg").join(format!("{name}.{}", crate::apps::PKG_EXT))
    }

    /// 能给附近掌机的：从集市装的、留着包、和列表里同一个版本和 sha256、不在停用单上（ADR 0043 第 4 条）。
    pub fn shareable(&self) -> Vec<Offer> {
        let Some(l) = self.list() else { return Vec::new() };
        self.records()
            .into_iter()
            .filter(|(name, r)| l.stop(name).is_none() && l.app(name).is_some_and(|e| e.version == r.version && e.sha256.eq_ignore_ascii_case(&r.sha256)) && self.pkg(name).is_file())
            .map(|(name, r)| Offer { name, version: r.version, sha256: r.sha256.to_lowercase() })
            .collect()
    }

    /// 附近的掌机给的这些里，哪些能列出来：自己的列表里同一个版本、同一个 sha256，
    /// 不在停用单上，自己没装这个版本（ADR 0043 第 6 条）。装得了装不了（被挡）由集市再查。
    pub fn wanted(&self, offers: &[Offer]) -> Vec<Offer> {
        let Some(l) = self.list() else { return Vec::new() };
        let records = self.records();
        offers
            .iter()
            .filter(|o| l.stop(&o.name).is_none() && l.app(&o.name).is_some_and(|e| e.version == o.version && e.sha256.eq_ignore_ascii_case(&o.sha256)))
            .filter(|o| records.get(&o.name).is_none_or(|r| r.version != o.version))
            .cloned()
            .collect()
    }

    /// 停用单上的名字（最后收下的列表里的）。开机时这些 app 不起。
    pub fn stopped(&self) -> Vec<String> {
        self.list().map(|l| l.stopped.into_iter().map(|s| s.name).collect()).unwrap_or_default()
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, bytes).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))
}

/// sha256 的前 8 个字：日志里写这么多。
pub fn short(sha: &str) -> &str {
    &sha[..sha.len().min(8)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(seq: u64, apps: &[&str], stopped: &[&str]) -> Vec<u8> {
        let apps: Vec<_> = apps.iter().map(|n| serde_json::json!({"name": n, "version": "1.0.0", "title": {"en": n}, "future": 1})).collect();
        let stopped: Vec<_> = stopped.iter().map(|n| serde_json::json!({"name": n, "reason": {"en": "bad", "zh": "坏"}})).collect();
        serde_json::to_vec(&serde_json::json!({"format": 1, "seq": seq, "apps": apps, "stopped": stopped, "later": true})).unwrap()
    }

    fn disk(tag: &str) -> Disk {
        let dir = std::env::temp_dir().join(format!("qing-market-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Disk { dir }
    }

    #[test]
    fn unknown_fields_are_skipped_an_unknown_format_is_not() {
        let l = List::parse(&list(3, &["a"], &[])).unwrap();
        assert_eq!(l.apps[0].name, "a");
        let mut v: serde_json::Value = serde_json::from_slice(&list(3, &["a"], &[])).unwrap();
        v["format"] = 2.into();
        assert!(List::parse(&serde_json::to_vec(&v).unwrap()).is_err());
    }

    #[test]
    fn an_older_seq_is_refused() {
        let d = disk("seq");
        d.accept(&list(5, &["a", "b"], &[]), "sig").unwrap();
        assert!(d.accept(&list(4, &["a", "b"], &["a"]), "sig").is_err(), "旧的重放回来");
        assert_eq!(d.seq(), 5);
        d.accept(&list(6, &["a", "b"], &["a"]), "sig").unwrap();
        assert_eq!(d.stopped(), ["a"]);
        let _ = std::fs::remove_dir_all(&d.dir);
    }

    #[test]
    fn what_to_share_and_what_to_take_from_nearby() {
        let d = disk("near");
        d.accept(&list(2, &["a", "b", "c", "e"], &["c"]), "sig").unwrap();
        let rec = || Some(Record { version: "1.0.0".into(), ..Default::default() });
        for n in ["a", "b", "c"] {
            d.set_record(n, rec()).unwrap();
        }
        std::fs::create_dir_all(d.dir.join("pkg")).unwrap();
        for n in ["a", "c"] {
            std::fs::write(d.pkg(n), b"pkg").unwrap();
        }
        let names = |v: Vec<Offer>| v.into_iter().map(|o| o.name).collect::<Vec<_>>();
        assert_eq!(names(d.shareable()), ["a"], "b 没留包，c 在停用单上");
        let offer = |n: &str, v: &str| Offer { name: n.into(), version: v.into(), sha256: String::new() };
        let got = d.wanted(&[offer("a", "1.0.0"), offer("c", "1.0.0"), offer("d", "1.0.0"), offer("e", "0.9.0"), offer("e", "1.0.0")]);
        assert_eq!(names(got), ["e"], "a 装了这个版本，c 停了，d 不在列表里，e 0.9.0 版本对不上");
        let bad = Offer { sha256: "ff".into(), ..offer("e", "1.0.0") };
        assert!(d.wanted(&[bad]).is_empty(), "sha256 对不上列表");
        d.set_record("a", None).unwrap();
        assert!(!d.pkg("a").exists(), "卸了，包也删");
        let _ = std::fs::remove_dir_all(&d.dir);
    }

    #[test]
    fn a_one_app_list_keeps_the_full_one() {
        let d = disk("one");
        d.accept(&list(7, &["a", "b"], &[]), "sig").unwrap();
        d.accept(&list(7, &["b"], &[]), "sig").unwrap();
        assert_eq!(d.list().unwrap().apps.len(), 2);
        let _ = std::fs::remove_dir_all(&d.dir);
    }

    #[test]
    fn records_are_kept() {
        let d = disk("rec");
        d.set_record("a", Some(Record { version: "1.0.0".into(), ..Default::default() })).unwrap();
        assert_eq!(d.records()["a"].version, "1.0.0");
        d.set_record("a", None).unwrap();
        assert!(d.records().is_empty());
        let _ = std::fs::remove_dir_all(&d.dir);
    }

    #[test]
    fn language_falls_back_to_en_then_the_first() {
        let m: BTreeMap<String, String> = [("en".into(), "Sky".into()), ("zh".into(), "天".into())].into();
        assert_eq!(pick(&m, "zh"), "天");
        assert_eq!(pick(&m, "ja"), "Sky");
        let only: BTreeMap<String, String> = [("zh".into(), "天".into())].into();
        assert_eq!(pick(&only, "en"), "天");
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0.1", "1.0"));
        assert!(!newer("1.0.0", "1.0"));
        assert!(!newer("0.3.0", "0.4.0"));
    }

    #[test]
    fn more_permissions_are_seen() {
        let none = Perms::default();
        let listen = Perms { listen: 9000, ..Default::default() };
        assert!(!none.any() && listen.any());
        assert!(listen.adds_to(&none));
        assert!(!listen.adds_to(&listen));
        assert!(!none.adds_to(&listen), "少要了不算");
        let web = Perms { network: true, hosts: vec!["a.com".into()], ..Default::default() };
        let more = Perms { network: true, hosts: vec!["a.com".into(), "b.com".into()], ..Default::default() };
        assert!(more.adds_to(&web));
        assert_eq!(web.lines(true), ["Internet, only a.com"]);
    }
}
