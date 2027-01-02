//! 发布清单（ADR 0053 第 4 条）：一个产品、一个机型、一条通道上最新的那个发布，签过名。
//!
//! 设备取 `<url>/<machine>/<channel>.json` 和 `.json.sig`（签 JSON 的原样字节，base64，和集市列表一样）。
//! 收之前查：签名、`format`、产品、机型、通道一样，`published` 不比上次收下的旧。版本比自己新才装。
//! 出发布的人用 `qing ota release`、`qing ota promote`（qdevice）写它。

use qcore::said::{both, Explain};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

/// 设备认得的清单格式。不认的整份不收。
pub const FORMAT: u32 = 1;

/// 上次收下的清单的 `published`，在状态盘上。旧的清单（别人重放的）不收。
const SEEN: &str = "/var/qing/update-seen";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub format: u32,
    pub product: String,
    pub machine: String,
    pub channel: String,
    /// RFC 3339，UTC，带 Z：`2026-11-21T10:00:00Z`。同一种写法按字符串比就是按时间比。
    pub published: String,
    /// 产品版本。
    pub version: String,
    /// qingos-sdk 的接口版本（`qcore::INTERFACE`）。
    pub interface: String,
    pub build: String,
    pub files: Vec<FileEntry>,
    /// 整卡镜像，给出厂写卡用。设备不读。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Card>,
    /// 说明，按语言：先取界面的语言，没有取 `en`。
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    /// 紧急修复：设备自己查到了就在后台下好、写进另一个槽，等人空着时问重启。不写是 false：
    /// 只在设置的系统页上写「有新版」。旧的设备不认这个字段，照旧。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub urgent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    /// 写进槽里叫什么。
    pub name: String,
    /// 从清单的根（`[update] url`）算。
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Card {
    pub path: String,
    /// `.gz` 本身的。
    pub sha256: String,
    pub size: u64,
    /// 解压以后的整卡镜像的。
    pub extract_sha256: String,
    pub extract_size: u64,
}

impl Manifest {
    /// 取说明：先取 `lang`，没有取 `en`，再没有就空。
    pub fn note(&self, lang: &str) -> &str {
        self.notes.get(lang).or_else(|| self.notes.get("en")).map(String::as_str).unwrap_or("")
    }
}

/// 设备是谁：从 `[update]` 来。
#[derive(Debug, Clone)]
pub struct Ident {
    pub product: String,
    pub machine: String,
    pub channel: String,
    pub version: String,
}

impl Ident {
    pub fn from_cfg(u: &qcore::config::UpdateCfg) -> Option<Ident> {
        if u.url.is_empty() || u.product.is_empty() || u.machine.is_empty() || u.version.is_empty() {
            return None;
        }
        Some(Ident {
            product: u.product.clone(),
            machine: u.machine.clone(),
            channel: if u.channel.is_empty() { "stable".into() } else { u.channel.clone() },
            version: u.version.clone(),
        })
    }

    /// 和 [`Ident::from_cfg`] 一样，频道照存着的设置（开发者模式下在控制台改的）。控制台和屏上的「系统更新」都用它。
    /// `dev` 是这次开机是不是开发者模式：不是就不看存着的通道，只用出厂的（docs/adr/0084 第 1 条）。
    /// 开发者模式关掉以后，留在设置里的 beta 不再管用。
    pub fn current(u: &qcore::config::UpdateCfg, store: &qcore::Store, dev: bool) -> Option<Ident> {
        let mut me = Ident::from_cfg(u)?;
        if !dev {
            return Some(me);
        }
        if let Ok(Some(c)) = store.setting(qcore::config::SETTING_UPDATE_CHANNEL) {
            if !c.trim().is_empty() {
                me.channel = c.trim().to_string();
            }
        }
        Some(me)
    }
}

/// 清单的地址：`<url>/<machine>/<channel>.json`。
pub fn manifest_url(base: &str, machine: &str, channel: &str) -> String {
    format!("{}/{machine}/{channel}.json", base.trim_end_matches('/'))
}

/// 验签名、读、查是不是给这台设备的。`seen` 是上次收下的 `published`。版本新不新另外比（[`newer`]）。
pub fn check(bytes: &[u8], sig_b64: &str, keys: &[Vec<u8>], me: &Ident, seen: Option<&str>) -> Result<Manifest> {
    crate::ota::verify(bytes, sig_b64, keys).said(|| both("the signature of the release manifest is wrong, refused", "发布清单的签名不对，不收"))?;
    let v: serde_json::Value = serde_json::from_slice(bytes).said(|| both("the release manifest is not JSON", "发布清单不是 JSON"))?;
    if v["format"].as_u64() != Some(FORMAT as u64) {
        bail!(both(format!("the release manifest has format {}, this device knows only {FORMAT}: write the card again to update", v["format"]), format!("发布清单的格式是 {}，这台设备只认 {FORMAT}：先重写卡升级", v["format"])));
    }
    let m: Manifest = serde_json::from_value(v).said(|| both("the release manifest does not have all fields", "发布清单少了字段"))?;
    if m.product != me.product || m.machine != me.machine {
        bail!(both(format!("this release is for {} {}, this device is {} {}", m.product, m.machine, me.product, me.machine), format!("这份发布是给 {} 的 {} 的，这台是 {} 的 {}", m.product, m.machine, me.product, me.machine)));
    }
    if m.channel != me.channel {
        bail!(both(format!("this release is in channel {}, this device is in {}", m.channel, me.channel), format!("这份发布在通道 {}，这台在 {}", m.channel, me.channel)));
    }
    if !valid_time(&m.published) {
        bail!(both(format!("bad release time: {} (must be like 2026-11-21T10:00:00Z)", m.published), format!("发布时间的写法不对：{}（要 2026-11-21T10:00:00Z 这样）", m.published)));
    }
    if let Some(seen) = seen.filter(|s| valid_time(s)) {
        if m.published.as_str() < seen {
            bail!(both(format!("this release manifest ({}) is older than the last accepted one ({seen}), refused", m.published), format!("这份发布清单（{}）比上次收下的（{seen}）旧，不收", m.published)));
        }
    }
    parse_version(&m.version).said(|| both(format!("bad version number: {}", m.version), format!("版本号不对：{}", m.version)))?;
    Ok(m)
}

/// `2026-11-21T10:00:00Z`：只认这一种写法，按字符串比才对。
fn valid_time(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

/// semver 的 `主.次.补` 加可选的 `-预发布`。预发布比正式的低（1.0.0-beta.1 < 1.0.0）。
fn parse_version(v: &str) -> Option<([u64; 3], Option<&str>)> {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p)),
        Some(_) => return None,
        None => (v, None),
    };
    let mut n = [0u64; 3];
    let mut it = core.split('.');
    for x in &mut n {
        let part = it.next()?;
        if part.is_empty() || !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *x = part.parse().ok()?;
    }
    if it.next().is_some() {
        return None;
    }
    Some((n, pre))
}

/// 比两个产品版本。写错的当最低。
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    match (parse_version(a), parse_version(b)) {
        (Some((na, pa)), Some((nb, pb))) => na.cmp(&nb).then_with(|| match (pa, pb) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(x), Some(y)) => pre_cmp(x, y),
        }),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

/// 预发布按点分开一段一段比：都是数按数比，不然按字符串比，数比字的低。
fn pre_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.split('.'), b.split('.'));
    loop {
        match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => {
                let o = match (p.parse::<u64>(), q.parse::<u64>()) {
                    (Ok(m), Ok(n)) => m.cmp(&n),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => p.cmp(q),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

/// `version` 比 `mine` 新吗。
pub fn newer(version: &str, mine: &str) -> bool {
    version_cmp(version, mine) == Ordering::Greater
}

/// 现在的 UTC 时间，清单的写法：`2026-11-21T10:00:00Z`。出发布的人用。
pub fn now_utc() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    utc_string(secs)
}

fn utc_string(secs: u64) -> String {
    let (days, rest) = (secs / 86400, secs % 86400);
    // Howard Hinnant 的 civil_from_days。
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

fn read_seen() -> Option<String> {
    std::fs::read_to_string(SEEN).ok().map(|s| s.trim().to_string())
}

fn write_seen(published: &str) {
    let _ = qcore::write_atomic(Path::new(SEEN), published.as_bytes(), None);
}

/// 取清单、验过，返回它（不管新不新）。收下了就记住它的 `published`。
pub async fn fetch(base: &str, me: &Ident) -> Result<Manifest> {
    let url = manifest_url(base, &me.machine, &me.channel);
    let bytes = crate::ota::get_bytes(&url).await?;
    let sig = crate::ota::get_bytes(&format!("{url}.sig")).await.said(|| both("the release manifest has no signature, refused", "发布清单没有签名，不收"))?;
    let keys = crate::ota::load_keys(Path::new(crate::ota::KEYS_DIR));
    let m = check(&bytes, &String::from_utf8_lossy(&sig), &keys, me, read_seen().as_deref())?;
    write_seen(&m.published);
    // 这次开机取到过验过的清单：新装的槽靠它记启动成功（ADR 0069）。开发机上 /run 写不了，不管。
    let _ = std::fs::write(qbootenv::probation::REACHED, m.version.as_bytes());
    Ok(m)
}

/// 更新服务器连不上几次，才改用别的网站证明（ADR 0093）。一分钟一次。
const UNREACHABLE: u32 = 3;

/// 新装的槽（ADR 0069）：一分钟取一次发布清单，取到为止。取到了 qinit 才记启动成功。
/// 有的地方连不上更新服务器，别的网站都能上（ADR 0093）：服务器三次没回答，HTTPS 又能用，也算证明了。
/// 不靠屏上的自动查：没有屏的机型也要证明，而且那个查不到要等一天。不是新装的槽什么都不做。
pub async fn prove_new_slot(u: qcore::config::UpdateCfg, store: std::sync::Arc<qcore::Store>) {
    let slot = crate::ota::current_slot();
    if qbootenv::probation::verdict(Path::new(qbootenv::probation::FILE), &slot) != qbootenv::probation::Verdict::Wait {
        return;
    }
    let Some(me) = Ident::current(&u, &store, qcore::dev_mode()) else { return };
    println!("[ota] new slot {slot}: the update counts as good after it gets the release manifest");
    let mut unreachable = 0;
    loop {
        match fetch(&u.url, &me).await {
            Ok(m) => return println!("[ota] new slot {slot} got the release manifest (latest {})", m.version),
            Err(e) => {
                println!("[ota] new slot {slot} does not have the release manifest yet: {e:#}");
                unreachable = if qnet::no_answer(&e) { unreachable + 1 } else { 0 };
                if unreachable >= UNREACHABLE && qnet::portal::https_works().await {
                    match std::fs::write(qbootenv::probation::REACHED, b"https") {
                        Ok(()) => return println!("[ota] new slot {slot}: the update server does not answer on this network, but HTTPS works. The update counts as good"),
                        Err(e) => println!("[ota] cannot write {}: {e}", qbootenv::probation::REACHED),
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

/// 装一个验过的发布：文件从 `base` 下拿。
pub async fn install(base: &str, m: &Manifest, bus: &qcore::Bus) -> Result<String> {
    let base = base.trim_end_matches('/');
    let wants = m
        .files
        .iter()
        .map(|f| crate::ota::Want {
            name: f.name.clone(),
            url: format!("{base}/{}", f.path.trim_start_matches('/')),
            sha256: f.sha256.clone(),
            size: Some(f.size),
        })
        .collect();
    crate::ota::progress(bus, format!("installing {} {}", m.product, m.version), format!("装 {} {}", m.product, m.version));
    let done = crate::ota::install(wants, bus).await?;
    // 新槽起来以后要取到清单才算成功（ADR 0069）。记不下就照旧：跑满 20 秒算成功，不挡这次升级。
    let new_slot = crate::ota::other_slot(&crate::ota::current_slot());
    if let Err(e) = qbootenv::probation::start(Path::new(qbootenv::probation::FILE), &new_slot) {
        println!("[ota] cannot record that the new slot must get the manifest: {e}");
    }
    Ok(format!("{} {}：{done}", m.product, m.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 连不上才改用别的网站证明；服务器答了错的，说明不了网络不通。
    #[tokio::test]
    async fn only_a_silent_server_counts_as_unreachable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let server = tokio::spawn(async move {
            // 第一个连接回 404，后面的不回答就断开。
            let (mut s, _) = l.accept().await.unwrap();
            let _ = s.read(&mut [0u8; 1024]).await;
            s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            drop(s);
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let _ = s.read(&mut [0u8; 1024]).await;
            }
        });
        assert!(!qnet::no_answer(&fetch(&url, &me()).await.unwrap_err()), "404");
        assert!(qnet::no_answer(&fetch(&url, &me()).await.unwrap_err()), "没回答就断开");
        server.abort();
        let _ = server.await;
        assert!(qnet::no_answer(&fetch(&url, &me()).await.unwrap_err()), "没人听");
        assert!(!qnet::no_answer(&anyhow::anyhow!("the signature of the file list is wrong")));
    }

    fn me() -> Ident {
        Ident { product: "vibeplay".into(), machine: "game".into(), channel: "beta".into(), version: "1.0.0".into() }
    }

    fn sample() -> Manifest {
        Manifest {
            format: 1,
            product: "vibeplay".into(),
            machine: "game".into(),
            channel: "beta".into(),
            published: "2026-11-21T10:00:00Z".into(),
            version: "1.1.0".into(),
            interface: "0.3.0".into(),
            build: "qingos abc · vibeplay def".into(),
            files: vec![FileEntry { name: "Image".into(), path: "files/1.1.0/Image".into(), sha256: "00".into(), size: 1 }],
            card: None,
            notes: [("en".to_string(), "Fixes".to_string()), ("zh".to_string(), "修了".to_string())].into(),
            urgent: false,
        }
    }

    fn signed(m: &serde_json::Value) -> (Vec<u8>, String, Vec<Vec<u8>>) {
        let (sk, pk) = crate::ota::keygen().unwrap();
        let bytes = serde_json::to_vec_pretty(m).unwrap();
        let sig = crate::ota::sign(&bytes, &sk).unwrap();
        (bytes, sig, vec![pk])
    }

    #[test]
    fn a_good_manifest_is_taken() {
        let (b, s, k) = signed(&serde_json::to_value(sample()).unwrap());
        let m = check(&b, &s, &k, &me(), Some("2026-11-20T00:00:00Z")).unwrap();
        assert_eq!(m, sample());
        assert_eq!(m.note("zh"), "修了");
        assert_eq!(m.note("ja"), "Fixes");
        // 同一份再收一次也行（每天查都是同一份）。
        check(&b, &s, &k, &me(), Some("2026-11-21T10:00:00Z")).unwrap();
    }

    #[test]
    fn manifests_for_someone_else_are_refused() {
        let base = serde_json::to_value(sample()).unwrap();
        for (k, v, why) in [
            ("product", r#""family""#, "for family"),
            ("machine", r#""desk""#, "vibeplay desk"),
            ("channel", r#""stable""#, "channel stable"),
            ("format", "2", "format 2"),
            ("published", r#""2026-11-21 10:00""#, "bad release time"),
            ("version", r#""1.1""#, "bad version number"),
        ] {
            let mut m = base.clone();
            m[k] = serde_json::from_str(v).unwrap();
            let (b, s, keys) = signed(&m);
            let e = format!("{:#}", check(&b, &s, &keys, &me(), None).unwrap_err());
            assert!(e.contains(why), "{k}: {e}");
        }
    }

    #[test]
    fn replayed_old_manifest_and_bad_signature_are_refused() {
        let (b, s, k) = signed(&serde_json::to_value(sample()).unwrap());
        let e = check(&b, &s, &k, &me(), Some("2026-11-22T00:00:00Z")).unwrap_err().to_string();
        assert!(e.contains("older than the last accepted"), "{e}");
        let mut changed = b.clone();
        *changed.iter_mut().find(|c| **c == b'1').unwrap() = b'2';
        assert!(check(&changed, &s, &k, &me(), None).is_err());
    }

    #[test]
    fn urgent_is_written_only_when_set() {
        let mut m = sample();
        assert!(!serde_json::to_string(&m).unwrap().contains("urgent"), "不紧急的清单和以前一样");
        m.urgent = true;
        let (b, s, k) = signed(&serde_json::to_value(&m).unwrap());
        assert!(check(&b, &s, &k, &me(), None).unwrap().urgent);
    }

    #[test]
    fn unknown_fields_are_skipped() {
        let mut v = serde_json::to_value(sample()).unwrap();
        v["min_from"] = "1.0.0".into();
        let (b, s, k) = signed(&v);
        check(&b, &s, &k, &me(), None).unwrap();
    }

    #[test]
    fn versions_compare_like_semver() {
        assert!(newer("1.0.1", "1.0.0"));
        assert!(newer("1.10.0", "1.9.9"));
        assert!(newer("1.0.0", "1.0.0-beta.2"));
        assert!(newer("1.0.0-beta.10", "1.0.0-beta.2"));
        assert!(newer("1.0.0-rc.1", "1.0.0-beta.2"));
        assert!(!newer("1.0.0", "1.0.0"));
        assert!(!newer("0.9.0", "1.0.0"));
        assert!(!newer("x", "1.0.0"), "写错的当最低");
        assert!(newer("1.0.0", "x"));
    }

    #[test]
    fn utc_time_is_written_the_manifest_way() {
        assert_eq!(utc_string(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_string(951782400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_string(1795255200), "2026-11-21T10:00:00Z");
        assert!(valid_time(&now_utc()));
    }

    #[test]
    fn ident_needs_the_update_table() {
        let mut u = qcore::config::UpdateCfg::default();
        assert!(Ident::from_cfg(&u).is_none());
        u.url = "https://u/vibeplay".into();
        u.product = "vibeplay".into();
        u.machine = "game".into();
        u.version = "1.0.0".into();
        let me = Ident::from_cfg(&u).unwrap();
        assert_eq!(me.channel, "stable");
        assert_eq!(manifest_url(&u.url, &me.machine, &me.channel), "https://u/vibeplay/game/stable.json");
    }

    /// 存着的通道只在开发者模式下管用（docs/adr/0084 第 1 条）：关了开发者模式，留着的 beta 回到出厂的 stable。
    #[test]
    fn stored_channel_counts_only_in_dev_mode() {
        let u = qcore::config::UpdateCfg { url: "https://u/vibeplay".into(), product: "vibeplay".into(), machine: "game".into(), version: "1.0.0".into(), channel: "stable".into(), build: String::new() };
        let store = qcore::Store::in_memory().unwrap();
        store.set_setting(qcore::config::SETTING_UPDATE_CHANNEL, "beta").unwrap();
        assert_eq!(Ident::current(&u, &store, true).unwrap().channel, "beta");
        assert_eq!(Ident::current(&u, &store, false).unwrap().channel, "stable");
    }
}
