//! Wi‑Fi：连一个 WPA2‑PSK 的、或者没有密码的热点，纯 Rust，不带 wpa_supplicant。
//!
//! 三层：
//! - `nl`：netlink 的封包和 nl80211 的几条命令（找网卡、扫描、连接、装钥匙、放行）。
//! - `wpa`：WPA2 的算法（PBKDF2 算 PMK、PRF 算 PTK、HMAC‑SHA1 做 MIC、AES 解钥匙）和 EAPOL‑Key 帧。
//! - [`connect`]：扫描 → 连接 → 四次握手 → 装钥匙 → 放行。没有密码的连上就完了。之后 DHCP 照旧。
//!
//! 反过来当热点（配网用）在 `crate::ap`，用的也是这两层。
//!
//! 只做 WPA2‑PSK（家里的路由器都是）和没有密码的（酒店、商场）。WPA3、企业认证、WEP、OWE 不做。
//! 编号都从内核头文件 include/uapi/linux/nl80211.h 抄的（7.2；ADR 0078 加的几个对过 7.3）。

use crate::nl80211::Security;
use anyhow::{anyhow, bail, Context, Result};
use std::time::{Duration, Instant};

/// 连哪个热点。
#[derive(Clone)]
pub struct WifiCfg {
    pub ssid: String,
    /// 口令（8 到 63 个字符）。空的是连没有密码的热点。
    pub psk: String,
}

/// /sys/class/net 里第一块无线网卡（有 wireless 目录的）。真网卡在前；内核的模拟网卡（mac80211_hwsim，
/// QEMU 里验握手用的）只有没真的时才用。
pub fn first_wireless() -> Option<String> {
    let mut names: Vec<(bool, String)> = std::fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| std::path::Path::new(&format!("/sys/class/net/{n}/wireless")).exists())
        .map(|n| {
            let dev = std::fs::canonicalize(format!("/sys/class/net/{n}/device")).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            (dev.contains("mac80211_hwsim"), n)
        })
        .collect();
    names.sort();
    names.into_iter().next().map(|(_, n)| n)
}

pub(crate) fn ifindex(ifname: &str) -> Result<u32> {
    let s = std::fs::read_to_string(format!("/sys/class/net/{ifname}/ifindex"))?;
    Ok(s.trim().parse()?)
}

/// 连上之后知道的事。
#[derive(Debug, Clone)]
pub struct Link {
    pub ifname: String,
    pub bssid: [u8; 6],
    pub freq: u32,
    pub signal_dbm: i32,
}

/// 扫一遍附近的网络（不限名字）。同名的几个热点只留信号最强的，信号强的在前；藏起来没名字的不要。
pub fn scan(ifname: &str, timeout: Duration) -> Result<Vec<crate::Network>> {
    Ok(networks(scan_all(ifname, timeout)?))
}

/// 扫一遍，扫到的热点一个不少地给出来（藏起来的、同名的都在），带信息元素原样（ADR 0078）。
pub fn scan_all(ifname: &str, timeout: Duration) -> Result<Vec<nl::Bss>> {
    let deadline = Instant::now() + timeout;
    let idx = ifindex(ifname)?;
    let mut s = nl::Nl80211::open()?;
    // 网卡正忙（刚起来、正在连）时扫描起不来：等一下再试。
    while let Err(e) = s.trigger_scan(idx, "", &[]) {
        if Instant::now() + Duration::from_secs(2) >= deadline {
            return Err(e);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    // 被打断（回 false）也照样读：内核留着上一次的结果。
    // 等超时也读：连着网时网卡每个信道都要离开再回来，SDIO 的 rtw88 十秒扫不完（11-19 RG34XXSP），
    // 内核里已经有的结果照样能用。一个都没有才算扫不了。
    if let Err(e) = s.wait_scan_done(idx, deadline) {
        let found = s.scan_results(idx)?;
        if found.is_empty() {
            return Err(e);
        }
        eprintln!("[wifi] the scan did not finish in {} s, the list may miss some networks", timeout.as_secs());
        remember(&found);
        return Ok(found);
    }
    let found = s.scan_results(idx)?;
    remember(&found);
    Ok(found)
}

/// 每个名字的热点上次在哪几个频率上扫到过。加入时先只扫这几个。
static SEEN_ON: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u32>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// 记下全扫一遍的结果，换掉以前记的。
fn remember(found: &[nl::Bss]) {
    let mut seen = std::collections::BTreeMap::<String, Vec<u32>>::new();
    for b in found.iter().filter(|b| !b.ssid.is_empty()) {
        let on = seen.entry(b.ssid.clone()).or_default();
        if !on.contains(&b.freq) {
            on.push(b.freq);
        }
    }
    // 这一遍没扫到的留着：漏扫常有，多记一个频率只多花几十毫秒。
    SEEN_ON.lock().unwrap().extend(seen);
}

/// 停掉这块网卡正在扫的那一遍。没在扫时内核回错。
pub fn stop_scan(ifname: &str) -> Result<()> {
    nl::Nl80211::open()?.abort_scan(ifindex(ifname)?)
}

/// 内核留着的扫描结果，不重新扫。
pub fn last_scan(ifname: &str) -> Result<Vec<nl::Bss>> {
    nl::Nl80211::open()?.scan_results(ifindex(ifname)?)
}

/// 现在连着的热点（扫描结果里标着连着的那个）和它那头的信号、速率、连了多久。没连着是 None。
/// 驱动不给 station 的（有的固件自己管连接）只有热点那一半。
pub fn link_now(ifname: &str) -> Result<Option<(nl::Bss, Option<crate::nl80211::Station>)>> {
    let idx = ifindex(ifname)?;
    let mut s = nl::Nl80211::open()?;
    // 热点模式（配网）下 station 是连上来的手机：先认扫描结果里「连着的」，再找它的 station。
    let Some(bss) = s.scan_results(idx)?.into_iter().find(|b| b.associated) else { return Ok(None) };
    let sta = s.stations(idx).ok().and_then(|v| v.into_iter().find(|t| t.mac == bss.bssid));
    Ok(Some((bss, sta)))
}

/// 每个信道的忙闲。驱动不给是空的。
pub fn survey(ifname: &str) -> Vec<crate::nl80211::Survey> {
    let r = ifindex(ifname).and_then(|idx| nl::Nl80211::open()?.surveys(idx));
    r.unwrap_or_default()
}

/// 连上以后看着热点的钥匙帧，直到下一次连接或断开（[`LINK_GEN`] 变了）。
/// 换组播钥匙：验过、解开、装上、回第 2 帧。要重新四次握手：就地答完、装上；答不成才断开，让 `keep` 照常重连。
fn watch_keys(ifname: &str, idx: u32, eapol: wpa::Eapol, pmk: [u8; 32], own: [u8; 6], ap: [u8; 6], mut keys: wpa::Keys, link_gen: u64) {
    let mut replay = keys.replay;
    while LINK_GEN.load(std::sync::atomic::Ordering::SeqCst) == link_gen {
        let frame = match eapol.recv_from(Duration::from_secs(1)) {
            Ok(Some((from, f))) if from == ap => f,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("[wifi] cannot receive key frames any more: {e:#}");
                return;
            }
        };
        match wpa::group_rekey(&keys.kck, &keys.kek, &frame, replay) {
            Ok(Some(r)) => {
                let done = nl::Nl80211::open().and_then(|mut s| {
                    s.new_key_group(idx, r.gtk_idx, &r.gtk, &r.rsc)?;
                    s.set_default_key(idx, r.gtk_idx)
                });
                match done.and_then(|_| eapol.send_to(&ap, &r.reply)) {
                    Ok(()) => {
                        replay = r.replay;
                        eprintln!("[wifi] the access point changed the group key, installed");
                    }
                    Err(e) => eprintln!("[wifi] cannot install the new group key: {e:#}"),
                }
            }
            // 别的连接已经开始了（connect_once 先改了 LINK_GEN）：这一帧是那边的，不管，退出。
            Ok(None) if LINK_GEN.load(std::sync::atomic::Ordering::SeqCst) != link_gen => return,
            Ok(None) if wpa::parse(&frame).is_some_and(|k| wpa::is_msg1(&k)) => {
                // 热点重新握手（换单播钥匙，或者网卡的固件自己重新关联了）：就地答完，装上新钥匙。
                // 以前是断开等重连：Kindle PW1 的 ath6kl 连一台家用路由器，一两分钟来一次，网就一直断（11-29 真机）。
                let m1 = wpa::parse(&frame).expect("just parsed");
                let deadline = Instant::now() + Duration::from_secs(10);
                let done = wpa::handshake_from(&eapol, &pmk, own, ap, &m1, deadline).and_then(|k| {
                    // 第 4 帧要用旧钥匙加密发出去，热点收到它才装新钥匙。新钥匙装得太快，网卡（ath6kl 在固件里加密）
                    // 可能拿新钥匙去加密还没发走的第 4 帧，热点解不开，过几秒又从第 1 帧来，几次以后以原因码 15
                    // （四次握手超时）断开（11-29 真机：五次里成了一次）。等一下再装。
                    std::thread::sleep(Duration::from_millis(300));
                    let mut s = nl::Nl80211::open()?;
                    s.new_key_pairwise(idx, &ap, &k.tk)?;
                    s.new_key_group(idx, k.gtk_idx, &k.gtk, &k.gtk_rsc)?;
                    s.set_default_key(idx, k.gtk_idx)?;
                    Ok(k)
                });
                match done {
                    Ok(k) => {
                        replay = k.replay;
                        keys = k;
                        eprintln!("[wifi] the access point started a new handshake, answered, new keys installed");
                    }
                    Err(e) => {
                        eprintln!("[wifi] cannot answer the new handshake ({e:#}): disconnecting, then connecting again");
                        let _ = disconnect(ifname);
                        return;
                    }
                }
            }
            Ok(None) => {
                if let Some((n, m4)) = wpa::message_3_again(&keys.kck, &frame, replay) {
                    replay = n;
                    match eapol.send_to(&ap, &m4) {
                        Ok(()) => eprintln!("[wifi] the access point sent handshake message 3 again, answered"),
                        Err(e) => eprintln!("[wifi] cannot answer the repeated handshake message 3: {e:#}"),
                    }
                }
            }
            Err(e) => eprintln!("[wifi] bad key frame, ignored: {e:#}"),
        }
    }
}

/// 这次连接断开时记一行：原因码（IEEE 802.11 的 reason code）、是热点断的还是本机断的。
fn watch_disconnect(idx: u32, link_gen: u64) {
    let Ok(mut s) = nl::Nl80211::open() else { return };
    while LINK_GEN.load(std::sync::atomic::Ordering::SeqCst) == link_gen {
        if let Some((reason, by_ap)) = s.next_disconnect(idx, Duration::from_secs(1)) {
            if LINK_GEN.load(std::sync::atomic::Ordering::SeqCst) == link_gen {
                eprintln!("[wifi] disconnected: reason code {reason}, {}", if by_ap { "by the access point" } else { "by this device" });
            }
            return;
        }
    }
}

/// 一个名字下面有几种热点时先看哪种：要口令的在前，没有密码的最后。
/// 谁都能开一个同名的、没有密码的热点：不能因为它信号强就把真的那个挡住。
fn rank(s: Security) -> u8 {
    match s {
        Security::Psk => 2,
        Security::Wpa3 | Security::Enterprise | Security::Other => 1,
        Security::Open => 0,
    }
}

/// 扫描结果 → 给人看的网络列表。
pub fn networks(found: Vec<nl::Bss>) -> Vec<crate::Network> {
    let mut out: Vec<crate::Network> = Vec::new();
    for b in found.into_iter().filter(|b| !b.ssid.is_empty()) {
        let dbm = b.signal_mbm / 100;
        match out.iter_mut().find(|n| n.ssid == b.ssid) {
            Some(n) if (rank(n.security), n.signal_dbm) >= (rank(b.security), dbm) => {}
            Some(n) => *n = crate::Network { ssid: b.ssid, signal_dbm: dbm, security: b.security },
            None => out.push(crate::Network { ssid: b.ssid, signal_dbm: dbm, security: b.security }),
        }
    }
    out.sort_by(|a, b| b.signal_dbm.cmp(&a.signal_dbm));
    out
}

/// 同名的两个频段都在时更想连哪个：分越高越好，单位是百分之一 dBm。
/// 5 GHz 信号够用（-70 dBm 以上）就先连它。路由器的 2.4 GHz 常常比 5 GHz 强几 dB，只看信号多半连到 2.4 GHz；
/// 12-27 到 12-29 dragon 的掌机连同一个路由器，2.4 GHz 掉线 21 次，5 GHz 连了 6 小时一次没掉。
fn preference(b: &nl::Bss) -> i32 {
    let good_5ghz = b.freq > 4900 && b.signal_mbm >= -7000;
    b.signal_mbm + if good_5ghz { 10_000 } else { 0 }
}

/// 照名字和加密方式挑一个热点，取信号最强的，5 GHz 优先（[`preference`]）。只有别种加密的同名热点时报错：
/// 有口令的不连没有密码的（那可能是假的），没有密码的也不拿去连要口令的。一个同名的都没有是 None。
fn choose(found: Vec<nl::Bss>, ssid: &str, open: bool) -> Result<Option<nl::Bss>> {
    let want = if open { Security::Open } else { Security::Psk };
    let (good, other): (Vec<_>, Vec<_>) = found.into_iter().filter(|b| b.ssid == ssid).partition(|b| b.security == want);
    match good.into_iter().max_by_key(preference) {
        Some(b) => Ok(Some(b)),
        None if other.is_empty() => Ok(None),
        None if open => bail!("the access point \"{ssid}\" is not an open network, cannot connect without a password"),
        None => bail!("the access point \"{ssid}\" is not WPA2‑PSK (CCMP), cannot connect"),
    }
}

/// 第几次连接。连上时起的看钥匙的线程（[`watch_keys`]）看到它变了就退。
static LINK_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 断开现在连着的热点。本来就没连也算成功。
pub fn disconnect(ifname: &str) -> Result<()> {
    LINK_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut s = nl::Nl80211::open()?;
    match s.disconnect(ifindex(ifname)?) {
        Err(e) if format!("{e:#}").contains("not connected") || format!("{e:#}").contains("os error 107") => Ok(()),
        r => r,
    }
}

/// 开、关网卡的省电。连上时我们关掉它（见 [`connect`] 第 5 步）；这里给调试用：量耗电、看开着还掉不掉包。重连以后又是关的。
pub fn power_save(ifname: &str, on: bool) -> Result<()> {
    nl::Nl80211::open()?.set_power_save(ifindex(ifname)?, on)
}

/// 连一次。握手帧等超时了再来一次：第一帧可能在我们开始听以前就过去了
/// （2026-11-29 Kindle PW1 的 ath6kl 上，开机后第一次连超时，第二次同一个口令就连上）。只多试一次。
/// 看着像口令错的也再试一次：热点没收到我们的第 2 帧，和口令错，在我们这头看是一样的
/// （12-28 dragon 的掌机连 iPhone 热点：口令没错，头两次说口令错，第三次连上）。口令真错时晚几秒才说。
pub fn connect(ifname: &str, cfg: &WifiCfg, timeout: Duration, ask_phone: Option<&(dyn Fn() + Send + Sync)>) -> Result<Link> {
    let started = Instant::now();
    match connect_once(ifname, cfg, timeout, ask_phone) {
        Err(e) if wpa::worth_retry(&format!("{e:#}")) => {
            eprintln!("[wifi] {e:#}, disconnecting and trying once more");
            let _ = disconnect(ifname);
            std::thread::sleep(Duration::from_millis(500));
            connect_once(ifname, cfg, timeout.saturating_sub(started.elapsed()).max(Duration::from_secs(15)), ask_phone)
        }
        r => r,
    }
}

/// 四次握手最多等多久。热点一秒重发一次，发四次就放弃：再等也没有了。
/// 以前一直等到整个过程的时限，口令输错要 80 多秒才说（12-16 dragon 在 Long Mini 上碰到）。
const HANDSHAKE: Duration = Duration::from_secs(8);

/// 关联上以后等第 1 帧多久，等不到就断开、马上重新关联（不再扫描）。最后一遍等满 [`HANDSHAKE`]，留给慢的热点。
/// iPhone 的热点第 1 帧只发一次，关联后马上发，不重发，也不理 EAPOL-Start（iwd 的开发者查的）。没等到就不会再有，
/// 干等 8 秒没用（12-28 dragon 的掌机抓包：六遍都是关联成功，然后什么都没有）。别的热点一秒重发一次，两秒里至少有两次。
const FIRST_FRAME: [Duration; 4] = [Duration::from_secs(2), Duration::from_secs(2), Duration::from_secs(2), HANDSHAKE];

/// iPhone 不肯让我们加入时，请人去手机上打开「个人热点」那一页，再接着试多久。
///
/// iPhone 离开那一页一阵以后，照样答应关联，可是不发握手第 1 帧。同一个热点，12-29 真机上 00:00 加入 14 次全成功，
/// 00:21 加入 14 次全失败，改加入请求的哪一处都没用。苹果的说明也要人停在那一页，直到别的设备连上（support.apple.com/111785）。
/// 苹果自己的设备经蓝牙先叫它（即时热点），所以不受影响。我们叫不了，只能请人打开，打开以后马上连上。
pub const PHONE_WAIT: Duration = Duration::from_secs(60);

/// iPhone 肯发的话，关联后几十毫秒就发第 1 帧。等一秒没有，就重新来。
const PHONE_FRAME: Duration = Duration::from_secs(1);

/// 没等到第 1 帧、热点又是 iPhone 开的，错误后面加上这几个字：屏上的提示认它。
pub const FROM_AN_IPHONE: &str = "this is an iPhone hotspot";

/// 热点是不是 iPhone、iPad 开的：信标里有苹果的厂商元素（00‑17‑F2，类型 6）。
fn from_an_iphone(ies: &[u8]) -> bool {
    crate::nl80211::elements(ies).any(|(id, body)| id == 221 && body.starts_with(&[0x00, 0x17, 0xF2, 0x06]))
}

/// 扫描 → 连接 → 四次握手 → 装钥匙 → 放行。没有密码的连上就放行了。整个过程最多等 `timeout`。
fn connect_once(ifname: &str, cfg: &WifiCfg, timeout: Duration, ask_phone: Option<&(dyn Fn() + Send + Sync)>) -> Result<Link> {
    let open = cfg.psk.is_empty();
    if !open && !(8..=63).contains(&cfg.psk.len()) {
        bail!("the Wi‑Fi password must be 8 to 63 characters");
    }
    let mut deadline = Instant::now() + timeout;
    let idx = ifindex(ifname)?;
    let own = crate::ifconfig::hwaddr(ifname)?;
    let mut s = nl::Nl80211::open()?;
    // 上一次连接看钥匙的线程先停：不然它把这次握手的第 1 帧当成「热点要重新握手」，
    // 把这次连接断掉（11-29 真机：「关联上了，开始握手」紧跟着「热点要重新握手：断开」，再等 20 秒超时）。
    LINK_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    // 1. 扫描。
    let mut bss = find_ap(&mut s, idx, &cfg.ssid, open, deadline)?;
    eprintln!("[wifi] found {}: {} dBm, {} MHz", cfg.ssid, bss.signal_mbm / 100, bss.freq);

    let link = |bss: &nl::Bss| Link { ifname: ifname.to_string(), bssid: bss.bssid, freq: bss.freq, signal_dbm: bss.signal_mbm / 100 };
    // 没有密码的：关联上就能走数据，没有握手和钥匙。
    if open {
        s.connect_open(idx, &cfg.ssid, &bss.bssid, bss.freq)?;
        s.wait_connected(idx, deadline)?;
        eprintln!("[wifi] associated, no password on this network");
        after_connect(&mut s, idx);
        return Ok(link(&bss));
    }

    // 2. 连接：内核管认证和关联；钥匙由我们握手之后装，所以 802.1X 的门先关着。
    // 3. 四次握手。没等到第 1 帧就重新关联。
    let pmk = wpa::pmk(&cfg.psk, cfg.ssid.as_bytes());
    let phone = from_an_iphone(&bss.ies);
    // 请人去动手机了：等到什么时候。
    let mut asked: Option<Instant> = None;
    let mut round = 0;
    let (eapol, keys) = loop {
        let first = if asked.is_some() { PHONE_FRAME } else { FIRST_FRAME[round] };
        let e = match shake(&mut s, idx, &cfg.ssid, &bss, &pmk, own, first, deadline) {
            Ok(done) => break done,
            Err(e) => e,
        };
        // 人动热点的时候，它可能正好重开，关联不上：接着试。走到握手里面的错不再试，那可能是口令不对。
        let why = format!("{e:#}");
        if !wpa::no_first_frame(&why) && (asked.is_none() || why.contains("handshake")) {
            return Err(e);
        }
        round += 1;
        if let (true, Some(ask)) = (phone, ask_phone) {
            let until = *asked.get_or_insert_with(|| {
                eprintln!("[wifi] the iPhone did not send handshake message 1: asking for its Personal Hotspot page, trying for {} s more", PHONE_WAIT.as_secs());
                ask();
                Instant::now() + PHONE_WAIT
            });
            // 时限也放宽：扫描可能已经用掉了大半。
            deadline = deadline.max(until + HANDSHAKE);
            if Instant::now() >= until {
                return Err(e.context(FROM_AN_IPHONE));
            }
        } else {
            if round == FIRST_FRAME.len() || Instant::now() + FIRST_FRAME[0] >= deadline {
                return Err(if phone { e.context(FROM_AN_IPHONE) } else { e });
            }
            eprintln!("[wifi] the access point did not send handshake message 1, associating again (try {} of {})", round + 1, FIRST_FRAME.len());
        }
        disconnect(ifname)?;
        // 把自己断开的那个事件收掉：不然下一遍等关联时把它当成热点断开。
        let _ = s.next_disconnect(idx, Duration::from_millis(300));
        // 人在手机上动过热点，它可能换了信道和地址：再找一遍。只扫已知的频率，零点几秒。
        if asked.is_some() {
            bss = find_ap(&mut s, idx, &cfg.ssid, open, deadline)?;
        }
    };

    // 4. 装钥匙，放行。
    s.new_key_pairwise(idx, &bss.bssid, &keys.tk)?;
    s.new_key_group(idx, keys.gtk_idx, &keys.gtk, &keys.gtk_rsc)?;
    s.set_default_key(idx, keys.gtk_idx)?;
    // 自己管关联的网卡（fullmac，比如 ath6kl）在普通模式下不认这条：门由固件开，钥匙装上就能走数据。
    // ath6kl 的 change_station 不是热点模式就回 EOPNOTSUPP（95）。wpa_supplicant 也不把这条失败当回事。
    match s.set_authorized(idx, &bss.bssid) {
        Err(e) if format!("{e:#}").contains("os error 95") => eprintln!("[wifi] the network card does not know the authorize command, its firmware opens the port"),
        r => r?,
    }
    eprintln!("[wifi] handshake done, keys installed");
    // 5. 关省电，看着什么时候断开。
    let link_gen = after_connect(&mut s, idx);
    // 6. 看着热点后来发的钥匙帧：每小时换组播钥匙（不答就被踢，11-20 真机上整点 10 分掉一次），要重新握手就断开重连。
    let (kname, bssid) = (ifname.to_string(), bss.bssid);
    let _ = std::thread::Builder::new().name("wifi-keys".into()).spawn(move || watch_keys(&kname, idx, eapol, pmk, own, bssid, keys, link_gen));
    Ok(link(&bss))
}

/// 只扫 `on` 这几个频率。只认这一遍真听到的：内核还留着三十秒里的旧结果，热点可能已经不在那里了。
fn find_on(s: &mut nl::Nl80211, idx: u32, ssid: &str, open: bool, on: &[u32], deadline: Instant) -> Result<Option<nl::Bss>> {
    let began = Instant::now();
    s.trigger_scan(idx, ssid, on)?;
    if !s.wait_scan_done(idx, deadline.min(began + Duration::from_secs(3)))? {
        return Ok(None);
    }
    let age = began.elapsed().as_millis() as u32 + 50;
    choose(s.scan_results(idx)?.into_iter().filter(|b| b.seen_ms_ago.is_some_and(|ms| ms <= age)).collect(), ssid, open)
}

/// 扫描，找这个名字的热点，取信号最强的。扫不到就再扫，热点可能刚起来。
/// 先只扫它上次在的频率，零点几秒；全扫一遍要五秒左右（12-28 RG34XXSP），加入的时间大半花在这里。
fn find_ap(s: &mut nl::Nl80211, idx: u32, ssid: &str, open: bool, deadline: Instant) -> Result<nl::Bss> {
    let on = SEEN_ON.lock().unwrap().get(ssid).cloned().unwrap_or_default();
    if !on.is_empty() {
        // 多听几遍：iPhone 的热点有时 307 毫秒才发一次信标（12-28 真机），内核每个信道只停 60 到 110 毫秒。
        for _ in 0..4 {
            match find_on(s, idx, ssid, open, &on, deadline) {
                Ok(Some(b)) => return Ok(b),
                Ok(None) => {}
                Err(e) => eprintln!("[wifi] cannot scan only {on:?} MHz: {e:#}"),
            }
        }
        eprintln!("[wifi] {ssid} did not answer on {on:?} MHz, scanning all channels");
    }
    loop {
        if let Err(e) = s.trigger_scan(idx, ssid, &[]) {
            // 网卡正忙（刚起来、上一次扫描没完）：等一下再来。
            eprintln!("[wifi] {e:#}, scanning again soon");
            std::thread::sleep(Duration::from_secs(2));
            if Instant::now() + Duration::from_secs(3) >= deadline {
                return Err(e);
            }
            continue;
        }
        let done = s.wait_scan_done(idx, deadline)?;
        let found = if done {
            let all = s.scan_results(idx)?;
            remember(&all);
            choose(all, ssid, open)?
        } else {
            None
        };
        match found {
            Some(b) => return Ok(b),
            None if Instant::now() + Duration::from_secs(3) < deadline => {
                std::thread::sleep(Duration::from_secs(2));
            }
            None => bail!("cannot find the access point \"{}\"", ssid),
        }
    }
}

/// 关联一遍，走四次握手，不装钥匙。`first` 是等第 1 帧多久。
#[allow(clippy::too_many_arguments)]
fn shake(s: &mut nl::Nl80211, idx: u32, ssid: &str, bss: &nl::Bss, pmk: &[u8; 32], own: [u8; 6], first: Duration, deadline: Instant) -> Result<(wpa::Eapol, wpa::Keys)> {
    // 每遍开新的 socket：上一遍迟到的第 1 帧不能算到这一遍。
    let eapol = wpa::Eapol::open(idx)?;
    s.connect(idx, ssid, &bss.bssid, bss.freq)?;
    s.wait_connected(idx, deadline)?;
    eprintln!("[wifi] associated, starting the handshake");
    let now = Instant::now();
    match wpa::handshake(&eapol, pmk, own, bss.bssid, deadline.min(now + first), deadline.min(now + HANDSHAKE)) {
        Ok(k) => Ok((eapol, k)),
        Err(e) => {
            // 查为什么没连上要靠这两行：收发了多少（断开以后就没有了），热点在握手中间断开过的话是什么原因码。
            if let Some(c) = s.station_counts(idx) {
                eprintln!("[wifi] handshake failed, link counters: {c}");
            }
            if let Some((reason, by_ap)) = s.next_disconnect(idx, Duration::from_millis(50)) {
                eprintln!("[wifi] disconnected during the handshake: reason {reason}{}", if by_ap { ", by the access point" } else { "" });
            }
            Err(e)
        }
    }
}

/// 连上以后都要做的。返回这是第几次连接（[`LINK_GEN`]）。
fn after_connect(s: &mut nl::Nl80211, idx: u32) -> u64 {
    // 关掉省电：RG34XXSP 的 rtw88（SDIO）省电时闲一阵就收不到包，载波还在，看着像连着（11-20 真机）。
    if let Err(e) = s.set_power_save(idx, false) {
        eprintln!("[wifi] cannot turn off power save: {e:#}");
    }
    let link_gen = LINK_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    // 断开时记下原因码：网卡的固件自己断的时候，日志里只有「网断了」，看不出为什么（11-29 Kindle PW1 一两分钟掉一次）。
    let _ = std::thread::Builder::new().name("wifi-events".into()).spawn(move || watch_disconnect(idx, link_gen));
    link_gen
}

// ---------------------------------------------------------------------------
// netlink / nl80211
// ---------------------------------------------------------------------------

pub mod nl {
    use super::*;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
    // 回复怎么拆在 crate::nl80211（所有平台都编，开发机上能测）。
    pub use crate::nl80211::{attrs, find, parse_ies, rsn_is_ccmp_psk, Bss};
    use crate::nl80211::NLA_F_NESTED;

    const NETLINK_GENERIC: i32 = 16;
    const GENL_ID_CTRL: u16 = 0x10;
    const CTRL_CMD_GETFAMILY: u8 = 3;
    const CTRL_ATTR_FAMILY_ID: u16 = 1;
    const CTRL_ATTR_FAMILY_NAME: u16 = 2;
    const CTRL_ATTR_MCAST_GROUPS: u16 = 7;
    const CTRL_ATTR_MCAST_GRP_NAME: u16 = 1;
    const CTRL_ATTR_MCAST_GRP_ID: u16 = 2;
    const NLM_F_REQUEST: u16 = 1;
    const NLM_F_ACK: u16 = 4;
    const NLM_F_DUMP: u16 = 0x300;
    const NLMSG_ERROR: u16 = 2;
    const NLMSG_DONE: u16 = 3;
    const SOL_NETLINK: i32 = 270;
    const NETLINK_ADD_MEMBERSHIP: i32 = 1;

    // nl80211 的命令和属性（include/uapi/linux/nl80211.h）。
    pub const CMD_SET_KEY: u8 = 10;
    pub const CMD_NEW_KEY: u8 = 11;
    const CMD_GET_STATION: u8 = 17;
    pub const CMD_SET_STATION: u8 = 18;
    pub const CMD_GET_SCAN: u8 = 32;
    pub const CMD_TRIGGER_SCAN: u8 = 33;
    pub const CMD_NEW_SCAN_RESULTS: u8 = 34;
    pub const CMD_SCAN_ABORTED: u8 = 35;
    const CMD_ABORT_SCAN: u8 = 114;
    pub const CMD_CONNECT: u8 = 46;
    pub const CMD_DISCONNECT: u8 = 48;
    const CMD_GET_SURVEY: u8 = 50;
    const CMD_SET_POWER_SAVE: u8 = 61;
    const ATTR_PS_STATE: u16 = 93;
    // 当热点用的（crate::ap）。
    const CMD_SET_INTERFACE: u8 = 6;
    const CMD_START_AP: u8 = 15;
    const CMD_STOP_AP: u8 = 16;
    const CMD_NEW_STATION: u8 = 19;
    const CMD_DEL_STATION: u8 = 20;
    const CMD_REGISTER_FRAME: u8 = 58;
    pub const CMD_FRAME: u8 = 59;
    const ATTR_IFINDEX: u16 = 3;
    const ATTR_MAC: u16 = 6;
    const ATTR_KEY_DATA: u16 = 7;
    const ATTR_KEY_IDX: u16 = 8;
    const ATTR_KEY_CIPHER: u16 = 9;
    const ATTR_KEY_SEQ: u16 = 10;
    const ATTR_KEY_DEFAULT: u16 = 11;
    const ATTR_STA_FLAGS2: u16 = 67;
    const ATTR_WIPHY_FREQ: u16 = 38;
    const ATTR_IE: u16 = 42;
    const ATTR_SCAN_FREQUENCIES: u16 = 44;
    const ATTR_SCAN_SSIDS: u16 = 45;
    const ATTR_SSID: u16 = 52;
    const ATTR_AUTH_TYPE: u16 = 53;
    const ATTR_CONTROL_PORT: u16 = 68;
    const ATTR_PRIVACY: u16 = 70;
    const ATTR_STATUS_CODE: u16 = 72;
    const ATTR_TIMED_OUT: u16 = 65;
    const ATTR_REASON_CODE: u16 = 54;
    const ATTR_DISCONNECTED_BY_AP: u16 = 71;
    const ATTR_CIPHER_SUITES_PAIRWISE: u16 = 73;
    const ATTR_CIPHER_SUITE_GROUP: u16 = 74;
    const ATTR_WPA_VERSIONS: u16 = 75;
    const ATTR_AKM_SUITES: u16 = 76;
    const ATTR_CONTROL_PORT_ETHERTYPE: u16 = 102;
    const ATTR_CONTROL_PORT_NO_ENCRYPT: u16 = 103;
    const ATTR_IFTYPE: u16 = 5;
    const ATTR_BEACON_INTERVAL: u16 = 12;
    const ATTR_DTIM_PERIOD: u16 = 13;
    const ATTR_BEACON_HEAD: u16 = 14;
    const ATTR_BEACON_TAIL: u16 = 15;
    const ATTR_STA_AID: u16 = 16;
    const ATTR_STA_LISTEN_INTERVAL: u16 = 18;
    const ATTR_STA_SUPPORTED_RATES: u16 = 19;
    const ATTR_FRAME: u16 = 51;
    const ATTR_FRAME_MATCH: u16 = 91;
    const ATTR_FRAME_TYPE: u16 = 101;
    const ATTR_KEY_DEFAULT_TYPES: u16 = 110;
    const ATTR_DONT_WAIT_FOR_ACK: u16 = 142;
    const ATTR_PROBE_RESP: u16 = 145;
    const ATTR_SOCKET_OWNER: u16 = 204;
    const IFTYPE_STATION: u32 = 2;
    const IFTYPE_AP: u32 = 3;
    const STA_FLAG_AUTHENTICATED: u32 = 5;
    const STA_FLAG_ASSOCIATED: u32 = 7;
    const KEY_DEFAULT_TYPE_MULTICAST: u16 = 2;
    const AUTHTYPE_OPEN_SYSTEM: u32 = 0;
    const WPA_VERSION_2: u32 = 1 << 1;
    const STA_FLAG_AUTHORIZED: u32 = 1;
    /// CCMP 和 PSK 的套件号（00‑0F‑AC:4、00‑0F‑AC:2），nl80211 要主机序的 u32。
    pub const CIPHER_CCMP: u32 = 0x000F_AC04;
    pub const AKM_PSK: u32 = 0x000F_AC02;
    const ETH_P_PAE: u32 = 0x888E;

    /// 我们给热点看的 RSN 信息元素：WPA2，组播 CCMP，单播 CCMP，认证 PSK。
    pub const RSN_IE: [u8; 22] = [
        0x30, 0x14, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x02, 0x00, 0x00,
    ];

    /// 一条 netlink 消息，边拼边算长度。
    pub struct Msg {
        buf: Vec<u8>,
    }

    impl Msg {
        pub fn new(family: u16, flags: u16, seq: u32, cmd: u8) -> Msg {
            let mut buf = Vec::with_capacity(256);
            buf.extend_from_slice(&0u32.to_ne_bytes()); // 长度，最后填
            buf.extend_from_slice(&family.to_ne_bytes());
            buf.extend_from_slice(&(NLM_F_REQUEST | flags).to_ne_bytes());
            buf.extend_from_slice(&seq.to_ne_bytes());
            buf.extend_from_slice(&0u32.to_ne_bytes()); // pid：内核填
            buf.extend_from_slice(&[cmd, 1, 0, 0]); // genlmsghdr：cmd、version、reserved
            Msg { buf }
        }
        pub fn attr(&mut self, ty: u16, data: &[u8]) -> &mut Msg {
            let len = 4 + data.len();
            self.buf.extend_from_slice(&(len as u16).to_ne_bytes());
            self.buf.extend_from_slice(&ty.to_ne_bytes());
            self.buf.extend_from_slice(data);
            while !self.buf.len().is_multiple_of(4) {
                self.buf.push(0);
            }
            self
        }
        pub fn u32(&mut self, ty: u16, v: u32) -> &mut Msg {
            self.attr(ty, &v.to_ne_bytes())
        }
        pub fn u8(&mut self, ty: u16, v: u8) -> &mut Msg {
            self.attr(ty, &[v])
        }
        pub fn flag(&mut self, ty: u16) -> &mut Msg {
            self.attr(ty, &[])
        }
        /// 嵌套：里面的每一项是 (类型, 数据)。
        pub fn nested(&mut self, ty: u16, items: &[(u16, &[u8])]) -> &mut Msg {
            let mut inner = Vec::new();
            for (t, d) in items {
                inner.extend_from_slice(&((4 + d.len()) as u16).to_ne_bytes());
                inner.extend_from_slice(&t.to_ne_bytes());
                inner.extend_from_slice(d);
                while !inner.len().is_multiple_of(4) {
                    inner.push(0);
                }
            }
            self.attr(ty | NLA_F_NESTED, &inner)
        }
        fn finish(mut self) -> Vec<u8> {
            let len = self.buf.len() as u32;
            self.buf[..4].copy_from_slice(&len.to_ne_bytes());
            self.buf
        }
        /// 属性区（跳过 nlmsghdr 和 genlmsghdr），测试用。
        pub fn payload(&self) -> &[u8] {
            &self.buf[20..]
        }
    }

    /// 收到的一条消息：类型、序号、genl 命令、属性区。
    pub struct Reply {
        pub ty: u16,
        pub seq: u32,
        pub cmd: u8,
        pub attrs: Vec<u8>,
        /// NLMSG_ERROR 里的错误码（0 是 ack）。
        pub error: i32,
    }

    pub struct Nl80211 {
        fd: OwnedFd,
        family: u16,
        seq: u32,
        mcast_scan: u32,
        mcast_mlme: u32,
        /// 等回复时收到的别的事件（扫描完、关联上），先攒着，wait_event 先看它们。
        pending: Vec<Reply>,
    }

    impl Nl80211 {
        pub fn open() -> Result<Nl80211> {
            // SAFETY: 标准的 socket / bind 调用，参数都是我们填的结构。
            let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, NETLINK_GENERIC) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot open netlink");
            }
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
            addr.nl_family = libc::AF_NETLINK as u16;
            let r = unsafe { libc::bind(fd.as_raw_fd(), &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as u32) };
            if r < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot bind netlink");
            }
            let mut s = Nl80211 { fd, family: 0, seq: 1, mcast_scan: 0, mcast_mlme: 0, pending: Vec::new() };
            s.resolve_family()?;
            s.join(s.mcast_scan)?;
            s.join(s.mcast_mlme)?;
            Ok(s)
        }

        fn resolve_family(&mut self) -> Result<()> {
            let mut m = Msg::new(GENL_ID_CTRL, NLM_F_ACK, self.seq, CTRL_CMD_GETFAMILY);
            m.attr(CTRL_ATTR_FAMILY_NAME, b"nl80211\0");
            let replies = self.request(m)?;
            let r = replies.first().ok_or_else(|| anyhow!("the kernel has no nl80211 (is CFG80211 compiled?)"))?;
            let a = attrs(&r.attrs);
            self.family = find(&a, CTRL_ATTR_FAMILY_ID).and_then(|d| d.get(..2)).map(|d| u16::from_ne_bytes([d[0], d[1]])).ok_or_else(|| anyhow!("cannot get the nl80211 family ID"))?;
            if let Some(groups) = find(&a, CTRL_ATTR_MCAST_GROUPS) {
                for (_, g) in attrs(groups) {
                    let ga = attrs(g);
                    let name = find(&ga, CTRL_ATTR_MCAST_GRP_NAME).map(|n| String::from_utf8_lossy(n).trim_end_matches('\0').to_string()).unwrap_or_default();
                    let id = find(&ga, CTRL_ATTR_MCAST_GRP_ID).and_then(|d| d.get(..4)).map(|d| u32::from_ne_bytes([d[0], d[1], d[2], d[3]])).unwrap_or(0);
                    match name.as_str() {
                        "scan" => self.mcast_scan = id,
                        "mlme" => self.mcast_mlme = id,
                        _ => {}
                    }
                }
            }
            Ok(())
        }

        fn join(&self, group: u32) -> Result<()> {
            let r = unsafe { libc::setsockopt(self.fd.as_raw_fd(), SOL_NETLINK, NETLINK_ADD_MEMBERSHIP, &group as *const u32 as *const libc::c_void, 4) };
            if r < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot join an nl80211 multicast group");
            }
            Ok(())
        }

        fn send(&mut self, m: Msg) -> Result<u32> {
            let seq = self.seq;
            self.seq += 1;
            let buf = m.finish();
            let n = unsafe { libc::send(self.fd.as_raw_fd(), buf.as_ptr() as *const libc::c_void, buf.len(), 0) };
            if n < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot send netlink");
            }
            Ok(seq)
        }

        /// 收一条（可能带几条消息），`wait` 内没有就 None。
        fn recv(&self, wait: Duration) -> Result<Option<Vec<Reply>>> {
            let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, wait.as_millis().min(i32::MAX as u128) as i32) };
            if r == 0 {
                return Ok(None);
            }
            let mut buf = vec![0u8; 65536];
            let n = unsafe { libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
            if n < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot receive netlink");
            }
            buf.truncate(n as usize);
            let mut out = Vec::new();
            let mut i = 0;
            while i + 16 <= buf.len() {
                let len = u32::from_ne_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]) as usize;
                let ty = u16::from_ne_bytes([buf[i + 4], buf[i + 5]]);
                let seq = u32::from_ne_bytes([buf[i + 8], buf[i + 9], buf[i + 10], buf[i + 11]]);
                if len < 16 || i + len > buf.len() {
                    break;
                }
                let body = &buf[i + 16..i + len];
                let (cmd, attrs, error) = if ty == NLMSG_ERROR {
                    let e = body.get(..4).map(|d| i32::from_ne_bytes([d[0], d[1], d[2], d[3]])).unwrap_or(0);
                    (0, Vec::new(), e)
                } else if ty == NLMSG_DONE || body.len() < 4 {
                    (0, Vec::new(), 0)
                } else {
                    (body[0], body[4..].to_vec(), 0)
                };
                out.push(Reply { ty, seq, cmd, attrs, error });
                i += (len + 3) & !3;
            }
            Ok(Some(out))
        }

        /// 发一条、收齐回复（到 ack 或 DONE 为止）。回复里只留这条的，别的事件先攒着下次看。
        fn request(&mut self, m: Msg) -> Result<Vec<Reply>> {
            let seq = self.send(m)?;
            let mut got = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    bail!("the kernel did not answer netlink");
                }
                let Some(replies) = self.recv(left)? else { continue };
                for r in replies {
                    if r.seq != seq {
                        self.pending.push(r);
                        continue;
                    }
                    if r.ty == NLMSG_ERROR {
                        if r.error != 0 {
                            let e = std::io::Error::from_raw_os_error(-r.error);
                            bail!("nl80211 refused: {e}");
                        }
                        return Ok(got);
                    }
                    if r.ty == NLMSG_DONE {
                        return Ok(got);
                    }
                    got.push(r);
                }
            }
        }

        fn cmd(&self, flags: u16, cmd: u8) -> Msg {
            Msg::new(self.family, flags, self.seq, cmd)
        }

        /// `freqs` 是只扫哪几个频率（MHz），空的是全扫。`dwell` 是每个频率停多久（单位 1.024 毫秒），0 是照内核的。
        pub fn trigger_scan(&mut self, idx: u32, ssid: &str, freqs: &[u32]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_TRIGGER_SCAN);
            m.u32(ATTR_IFINDEX, idx).nested(ATTR_SCAN_SSIDS, &[(1, ssid.as_bytes())]);
            if !freqs.is_empty() {
                let list: Vec<[u8; 4]> = freqs.iter().map(|f| f.to_ne_bytes()).collect();
                let items: Vec<(u16, &[u8])> = list.iter().enumerate().map(|(i, f)| (i as u16 + 1, &f[..])).collect();
                m.nested(ATTR_SCAN_FREQUENCIES, &items);
            }
            self.request(m).context("cannot start the scan")?;
            Ok(())
        }

        pub fn abort_scan(&mut self, idx: u32) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_ABORT_SCAN);
            m.u32(ATTR_IFINDEX, idx);
            self.request(m).context("cannot stop the scan")?;
            Ok(())
        }

        /// 等自己这块网卡扫描完的事件（scan 组播组；别的网卡的不算）。被打断了回 false，再扫一次就是。
        pub fn wait_scan_done(&mut self, idx: u32, deadline: Instant) -> Result<bool> {
            self.wait_event(deadline, |r| {
                if r.cmd != CMD_NEW_SCAN_RESULTS && r.cmd != CMD_SCAN_ABORTED {
                    return None;
                }
                if event_ifindex(r) != Some(idx) {
                    return None;
                }
                Some(Ok(r.cmd == CMD_NEW_SCAN_RESULTS))
            })
            .context("wait for the scan result")?
        }

        pub fn scan_results(&mut self, idx: u32) -> Result<Vec<Bss>> {
            let mut m = self.cmd(NLM_F_DUMP, CMD_GET_SCAN);
            m.u32(ATTR_IFINDEX, idx);
            Ok(self.request(m)?.iter().filter_map(|r| crate::nl80211::parse_bss(&r.attrs)).collect())
        }

        /// 这块网卡连着的几头（GET_STATION 的 dump）。普通模式下只有热点一个。
        pub fn stations(&mut self, idx: u32) -> Result<Vec<crate::nl80211::Station>> {
            let mut m = self.cmd(NLM_F_DUMP, CMD_GET_STATION);
            m.u32(ATTR_IFINDEX, idx);
            Ok(self.request(m)?.iter().filter_map(|r| crate::nl80211::parse_station(&r.attrs)).collect())
        }

        /// 和热点之间收发了多少，写日志用（[`crate::nl80211::station_counts`]）。
        pub fn station_counts(&mut self, idx: u32) -> Option<String> {
            let mut m = self.cmd(NLM_F_DUMP, CMD_GET_STATION);
            m.u32(ATTR_IFINDEX, idx);
            self.request(m).ok()?.iter().find_map(|r| crate::nl80211::station_counts(&r.attrs))
        }

        /// 每个信道的忙闲（GET_SURVEY 的 dump）。驱动不支持时内核回错。
        pub fn surveys(&mut self, idx: u32) -> Result<Vec<crate::nl80211::Survey>> {
            let mut m = self.cmd(NLM_F_DUMP, CMD_GET_SURVEY);
            m.u32(ATTR_IFINDEX, idx);
            Ok(self.request(m)?.iter().filter_map(|r| crate::nl80211::parse_survey(&r.attrs)).collect())
        }

        pub fn disconnect(&mut self, idx: u32) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_DISCONNECT);
            m.u32(ATTR_IFINDEX, idx);
            self.request(m).context("cannot disconnect")?;
            Ok(())
        }

        pub(crate) fn connect(&mut self, idx: u32, ssid: &str, bssid: &[u8; 6], freq: u32) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_CONNECT);
            m.u32(ATTR_IFINDEX, idx)
                .attr(ATTR_SSID, ssid.as_bytes())
                .attr(ATTR_MAC, bssid)
                .u32(ATTR_WIPHY_FREQ, freq)
                .u32(ATTR_AUTH_TYPE, AUTHTYPE_OPEN_SYSTEM)
                .flag(ATTR_PRIVACY)
                .u32(ATTR_WPA_VERSIONS, WPA_VERSION_2)
                .attr(ATTR_CIPHER_SUITES_PAIRWISE, &CIPHER_CCMP.to_ne_bytes())
                .u32(ATTR_CIPHER_SUITE_GROUP, CIPHER_CCMP)
                .attr(ATTR_AKM_SUITES, &AKM_PSK.to_ne_bytes())
                .attr(ATTR_IE, &RSN_IE)
                // 802.1X 的门我们自己开：握手完了再放行。
                // 不设 CONTROL_PORT_NO_ENCRYPT：设了，装上钥匙以后的握手帧也不加密（mac80211 tx.c 的
                // check_control_port_protocol），换组播钥匙时回的第 2 帧热点不认，回四次就被踢（11-20 真机 10:10）。
                // 四次握手的帧是装钥匙之前发的，本来就不加密。
                .flag(ATTR_CONTROL_PORT)
                .attr(ATTR_CONTROL_PORT_ETHERTYPE, &(ETH_P_PAE as u16).to_ne_bytes());
            self.request(m).context("cannot connect to the access point")?;
            Ok(())
        }

        /// 连一个没有密码的热点。不设 CONTROL_PORT：关联上内核就放行。
        pub fn connect_open(&mut self, idx: u32, ssid: &str, bssid: &[u8; 6], freq: u32) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_CONNECT);
            m.u32(ATTR_IFINDEX, idx).attr(ATTR_SSID, ssid.as_bytes()).attr(ATTR_MAC, bssid).u32(ATTR_WIPHY_FREQ, freq).u32(ATTR_AUTH_TYPE, AUTHTYPE_OPEN_SYSTEM);
            self.request(m).context("cannot connect to the access point")?;
            Ok(())
        }

        /// 等自己这块网卡的关联结果（mlme 组播组的 CONNECT 事件）。
        pub fn wait_connected(&mut self, idx: u32, deadline: Instant) -> Result<()> {
            self.wait_event(deadline, |r| match r.cmd {
                _ if event_ifindex(r) != Some(idx) => None,
                CMD_CONNECT => {
                    let a = attrs(&r.attrs);
                    // 热点一直没答时，内核也给状态码 1，另外带这个标记：那不是热点拒绝。
                    if find(&a, ATTR_TIMED_OUT).is_some() {
                        return Some(Err(anyhow!("timeout, the access point did not answer")));
                    }
                    let status = find(&a, ATTR_STATUS_CODE).and_then(|d| d.get(..2)).map(|d| u16::from_ne_bytes([d[0], d[1]])).unwrap_or(0);
                    Some(if status == 0 { Ok(()) } else { Err(anyhow!("the access point refused the association (status code {status})")) })
                }
                CMD_DISCONNECT => Some(Err(anyhow!("the access point disconnected"))),
                _ => None,
            })
            .context("wait for the association")?
        }

        /// 等一秒，看有没有断开的事件。有就回（原因码，是不是热点断的）。
        pub fn next_disconnect(&mut self, idx: u32, wait: Duration) -> Option<(u16, bool)> {
            self.wait_event(Instant::now() + wait, |r| match r.cmd {
                _ if event_ifindex(r) != Some(idx) => None,
                CMD_DISCONNECT => {
                    let a = attrs(&r.attrs);
                    let reason = find(&a, ATTR_REASON_CODE).and_then(|d| d.get(..2)).map(|d| u16::from_ne_bytes([d[0], d[1]])).unwrap_or(0);
                    Some(Ok((reason, find(&a, ATTR_DISCONNECTED_BY_AP).is_some())))
                }
                _ => None,
            })
            .ok()
            .and_then(|r| r.ok())
        }

        fn wait_event<T>(&mut self, deadline: Instant, mut f: impl FnMut(&Reply) -> Option<Result<T>>) -> Result<Result<T>> {
            // 先看攒下的。
            let pending = std::mem::take(&mut self.pending);
            for r in &pending {
                if let Some(v) = f(r) {
                    return Ok(v);
                }
            }
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    bail!("timeout");
                }
                let Some(replies) = self.recv(left)? else { continue };
                for r in replies {
                    if let Some(v) = f(&r) {
                        return Ok(v);
                    }
                }
            }
        }

        pub fn new_key_pairwise(&mut self, idx: u32, bssid: &[u8; 6], tk: &[u8]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_NEW_KEY);
            m.u32(ATTR_IFINDEX, idx).attr(ATTR_MAC, bssid).attr(ATTR_KEY_DATA, tk).u32(ATTR_KEY_CIPHER, CIPHER_CCMP).u8(ATTR_KEY_IDX, 0);
            self.request(m).context("cannot install the pairwise key")?;
            Ok(())
        }

        pub fn new_key_group(&mut self, idx: u32, key_idx: u8, gtk: &[u8], rsc: &[u8; 6]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_NEW_KEY);
            m.u32(ATTR_IFINDEX, idx).attr(ATTR_KEY_DATA, gtk).u32(ATTR_KEY_CIPHER, CIPHER_CCMP).u8(ATTR_KEY_IDX, key_idx).attr(ATTR_KEY_SEQ, rsc);
            self.request(m).context("cannot install the group key")?;
            Ok(())
        }

        pub fn set_default_key(&mut self, idx: u32, key_idx: u8) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_SET_KEY);
            m.u32(ATTR_IFINDEX, idx).u8(ATTR_KEY_IDX, key_idx).flag(ATTR_KEY_DEFAULT);
            self.request(m).context("cannot make the group key the default")?;
            Ok(())
        }

        /// 省电开、关（NL80211_PS_ENABLED 1、DISABLED 0）。
        pub fn set_power_save(&mut self, idx: u32, on: bool) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_SET_POWER_SAVE);
            m.u32(ATTR_IFINDEX, idx).u32(ATTR_PS_STATE, u32::from(on));
            self.request(m).context("cannot set power save")?;
            Ok(())
        }

        /// 放行：802.1X 的门开了，数据能走了。
        pub fn set_authorized(&mut self, idx: u32, bssid: &[u8; 6]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_SET_STATION);
            // struct nl80211_sta_flag_update { u32 mask; u32 set; }
            let mut flags = Vec::new();
            flags.extend_from_slice(&(1u32 << STA_FLAG_AUTHORIZED).to_ne_bytes());
            flags.extend_from_slice(&(1u32 << STA_FLAG_AUTHORIZED).to_ne_bytes());
            m.u32(ATTR_IFINDEX, idx).attr(ATTR_MAC, bssid).attr(ATTR_STA_FLAGS2, &flags);
            // 有的驱动没有这个命令（ath6kl 这类固件自己管连接的）：密钥装上以后固件自己放行。
            // 说「不支持」（EOPNOTSUPP）算成功，和 wpa_supplicant 一样。2026-11-29 在 Kindle PW1 上碰到。
            match self.request(m) {
                Ok(_) => Ok(()),
                Err(e) if e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|io| io.raw_os_error() == Some(95))) || format!("{e:#}").contains("os error 95") => {
                    eprintln!("[wifi] the driver does not know \"authorize\", assuming that it authorized the port itself");
                    Ok(())
                }
                Err(e) => Err(e).context("cannot authorize the port"),
            }
        }

        // ---- 当热点（crate::ap）----

        /// 网卡换成热点（`ap`），或者换回普通的。换之前网卡要放下来。
        pub fn set_iftype(&mut self, idx: u32, ap: bool) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_SET_INTERFACE);
            m.u32(ATTR_IFINDEX, idx).u32(ATTR_IFTYPE, if ap { IFTYPE_AP } else { IFTYPE_STATION });
            self.request(m).context("cannot change the mode of the network card")?;
            Ok(())
        }

        /// 要内核把这一种管理帧交给这个 socket（`stype` 是帧控制字段的头两个字节，比如认证是 0x00B0）。
        pub fn register_frame(&mut self, idx: u32, stype: u16) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_REGISTER_FRAME);
            m.u32(ATTR_IFINDEX, idx).attr(ATTR_FRAME_TYPE, &stype.to_ne_bytes()).attr(ATTR_FRAME_MATCH, &[]);
            self.request(m).with_context(|| format!("cannot get the management frames {stype:#06x}"))?;
            Ok(())
        }

        /// 开热点：信标的头尾（TIM 内核插在中间）、探测应答的样子、频率；WPA2‑PSK、CCMP。
        /// 这个 socket 关了，内核就把热点关掉（SOCKET_OWNER）。
        pub fn start_ap(&mut self, idx: u32, ssid: &[u8], freq: u32, head: &[u8], tail: &[u8], probe_resp: &[u8]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_START_AP);
            m.u32(ATTR_IFINDEX, idx)
                .attr(ATTR_BEACON_HEAD, head)
                .attr(ATTR_BEACON_TAIL, tail)
                .attr(ATTR_PROBE_RESP, probe_resp)
                .u32(ATTR_BEACON_INTERVAL, 100)
                .u32(ATTR_DTIM_PERIOD, 2)
                .attr(ATTR_SSID, ssid)
                .u32(ATTR_WIPHY_FREQ, freq)
                .u32(ATTR_AUTH_TYPE, AUTHTYPE_OPEN_SYSTEM)
                .flag(ATTR_PRIVACY)
                .u32(ATTR_WPA_VERSIONS, WPA_VERSION_2)
                .attr(ATTR_CIPHER_SUITES_PAIRWISE, &CIPHER_CCMP.to_ne_bytes())
                .u32(ATTR_CIPHER_SUITE_GROUP, CIPHER_CCMP)
                .attr(ATTR_AKM_SUITES, &AKM_PSK.to_ne_bytes())
                .attr(ATTR_CONTROL_PORT_ETHERTYPE, &(ETH_P_PAE as u16).to_ne_bytes())
                .flag(ATTR_CONTROL_PORT_NO_ENCRYPT)
                .flag(ATTR_SOCKET_OWNER);
            self.request(m).context("cannot start the access point")?;
            Ok(())
        }

        pub fn stop_ap(&mut self, idx: u32) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_STOP_AP);
            m.u32(ATTR_IFINDEX, idx);
            self.request(m).context("cannot stop the access point")?;
            Ok(())
        }

        /// 发一个管理帧（不等对方的回执）。
        pub fn send_frame(&mut self, idx: u32, freq: u32, frame: &[u8]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_FRAME);
            m.u32(ATTR_IFINDEX, idx).u32(ATTR_WIPHY_FREQ, freq).attr(ATTR_FRAME, frame).flag(ATTR_DONT_WAIT_FOR_ACK);
            self.request(m).context("cannot send the management frame")?;
            Ok(())
        }

        /// 关联上的一台：内核记下它（认证过、关联过），钥匙装好之前数据不放行。
        pub fn new_station(&mut self, idx: u32, mac: &[u8; 6], aid: u16, listen: u16, rates: &[u8]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_NEW_STATION);
            let bits = (1u32 << STA_FLAG_AUTHENTICATED) | (1u32 << STA_FLAG_ASSOCIATED);
            let mut flags = Vec::new();
            flags.extend_from_slice(&bits.to_ne_bytes());
            flags.extend_from_slice(&bits.to_ne_bytes());
            m.u32(ATTR_IFINDEX, idx)
                .attr(ATTR_MAC, mac)
                .attr(ATTR_STA_AID, &aid.to_ne_bytes())
                .attr(ATTR_STA_LISTEN_INTERVAL, &listen.to_ne_bytes())
                .attr(ATTR_STA_SUPPORTED_RATES, rates)
                .attr(ATTR_STA_FLAGS2, &flags);
            self.request(m).context("cannot register the station that connected")?;
            Ok(())
        }

        pub fn del_station(&mut self, idx: u32, mac: &[u8; 6]) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_DEL_STATION);
            m.u32(ATTR_IFINDEX, idx).attr(ATTR_MAC, mac);
            self.request(m).context("cannot delete the station that left")?;
            Ok(())
        }

        /// 组播钥匙只当组播的默认（单播的默认留空：还没握手的那台，握手帧不能用组播钥匙加密）。
        pub fn set_default_multicast_key(&mut self, idx: u32, key_idx: u8) -> Result<()> {
            let mut m = self.cmd(NLM_F_ACK, CMD_SET_KEY);
            m.u32(ATTR_IFINDEX, idx).u8(ATTR_KEY_IDX, key_idx).flag(ATTR_KEY_DEFAULT).nested(ATTR_KEY_DEFAULT_TYPES, &[(KEY_DEFAULT_TYPE_MULTICAST, &[])]);
            self.request(m).context("cannot make the group key the default")?;
            Ok(())
        }

        /// 等 `wait` 内交上来的一个管理帧（register_frame 要过的）。别的事件扔掉。
        pub fn next_frame(&mut self, idx: u32, wait: Duration) -> Result<Option<Vec<u8>>> {
            let pick = |r: &Reply| (r.cmd == CMD_FRAME && event_ifindex(r) == Some(idx)).then(|| find(&attrs(&r.attrs), ATTR_FRAME).map(<[u8]>::to_vec)).flatten();
            while !self.pending.is_empty() {
                let r = self.pending.remove(0);
                if let Some(f) = pick(&r) {
                    return Ok(Some(f));
                }
            }
            let Some(replies) = self.recv(wait)? else { return Ok(None) };
            let mut first = None;
            for r in replies {
                match (&first, pick(&r)) {
                    (None, Some(f)) => first = Some(f),
                    (Some(_), Some(_)) => self.pending.push(r),
                    _ => {}
                }
            }
            Ok(first)
        }
    }

    /// 事件是哪块网卡的。
    fn event_ifindex(r: &Reply) -> Option<u32> {
        let a = attrs(&r.attrs);
        find(&a, ATTR_IFINDEX).and_then(|d| d.get(..4)).map(|d| u32::from_ne_bytes([d[0], d[1], d[2], d[3]]))
    }
}

// ---------------------------------------------------------------------------
// WPA2：算法和四次握手
// ---------------------------------------------------------------------------

pub mod wpa {
    use super::*;
    use ring::{hmac, pbkdf2};
    use std::num::NonZeroU32;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};

    /// 口令和名字算出 PMK：PBKDF2‑HMAC‑SHA1，4096 轮，32 字节。
    pub fn pmk(passphrase: &str, ssid: &[u8]) -> [u8; 32] {
        let mut out = [0u8; 32];
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA1, NonZeroU32::new(4096).unwrap(), ssid, passphrase.as_bytes(), &mut out);
        out
    }

    fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
        let k = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key);
        let tag = hmac::sign(&k, data);
        let mut out = [0u8; 20];
        out.copy_from_slice(tag.as_ref());
        out
    }

    /// PRF‑384（IEEE 802.11 的 PRF‑n，用 HMAC‑SHA1）：PTK = KCK(16) ‖ KEK(16) ‖ TK(16)。
    pub fn prf384(key: &[u8], label: &[u8], data: &[u8]) -> [u8; 48] {
        let mut out = Vec::with_capacity(60);
        let mut i: u8 = 0;
        while out.len() < 48 {
            let mut m = Vec::with_capacity(label.len() + 1 + data.len() + 1);
            m.extend_from_slice(label);
            m.push(0);
            m.extend_from_slice(data);
            m.push(i);
            out.extend_from_slice(&hmac_sha1(key, &m));
            i += 1;
        }
        let mut r = [0u8; 48];
        r.copy_from_slice(&out[..48]);
        r
    }

    /// PTK：两边的 MAC 和两个随机数各取小的在前。
    pub fn ptk(pmk: &[u8; 32], a: &[u8; 6], b: &[u8; 6], na: &[u8; 32], nb: &[u8; 32]) -> [u8; 48] {
        let mut data = Vec::with_capacity(76);
        let (m1, m2) = if a <= b { (a, b) } else { (b, a) };
        let (n1, n2) = if na <= nb { (na, nb) } else { (nb, na) };
        data.extend_from_slice(m1);
        data.extend_from_slice(m2);
        data.extend_from_slice(n1);
        data.extend_from_slice(n2);
        prf384(pmk, b"Pairwise key expansion", &data)
    }

    /// 握手得到的钥匙。
    pub struct Keys {
        pub tk: [u8; 16],
        pub gtk: Vec<u8>,
        pub gtk_idx: u8,
        pub gtk_rsc: [u8; 6],
        /// 后面换组播钥匙要用：验 MIC、解钥匙，和第 3 帧的重放计数。
        pub kck: [u8; 16],
        pub kek: [u8; 16],
        pub replay: u64,
    }

    /// 换组播钥匙（组钥匙握手）：热点发的第 1 帧解出来的，和要回的第 2 帧。
    pub struct Rekey {
        pub gtk_idx: u8,
        pub gtk: Vec<u8>,
        pub rsc: [u8; 6],
        pub replay: u64,
        pub reply: Vec<u8>,
    }

    /// 这一帧是换组播钥匙的第 1 帧就验、解，拼好第 2 帧。不是这种帧回 None；MIC 不对、重放、解不开报错。
    pub fn group_rekey(kck: &[u8; 16], kek: &[u8; 16], frame: &[u8], last_replay: u64) -> Result<Option<Rekey>> {
        let Some(k) = parse(frame) else { return Ok(None) };
        let want = KI_ACK | KI_MIC | KI_SECURE;
        if k.key_info & KI_PAIRWISE != 0 || k.key_info & want != want {
            return Ok(None);
        }
        if mic(kck, frame) != k.mic {
            bail!("the MIC does not match");
        }
        if k.replay <= last_replay {
            bail!("the replay counter did not increase ({} ≤ {last_replay})", k.replay);
        }
        let plain = if k.key_info & KI_ENCRYPTED != 0 { aes_key_unwrap(kek, &k.data).ok_or_else(|| anyhow!("cannot unwrap the group key"))? } else { k.data.clone() };
        let (gtk_idx, gtk) = find_gtk(&plain).ok_or_else(|| anyhow!("no group key in it"))?;
        let mut reply = build(KI_VERSION_2 | KI_MIC | KI_SECURE, k.replay, &[0u8; 32], &[]);
        sign(kck, &mut reply);
        let mut rsc = [0u8; 6];
        rsc.copy_from_slice(&k.rsc[..6]);
        Ok(Some(Rekey { gtk_idx, gtk, rsc, replay: k.replay, reply }))
    }

    /// 热点重发了第 3 帧：它没收到我们的第 4 帧。验过就拼好第 4 帧和新的重放计数；钥匙不重装（重装会让加密的计数从头来）。
    /// 不回的话热点一直当握手没完，不放行数据。不是这种帧回 None。
    pub fn message_3_again(kck: &[u8; 16], frame: &[u8], last_replay: u64) -> Option<(u64, Vec<u8>)> {
        let k = parse(frame)?;
        let want = KI_PAIRWISE | KI_INSTALL | KI_ACK | KI_MIC;
        if k.key_info & want != want || k.replay <= last_replay || mic(kck, frame) != k.mic {
            return None;
        }
        let mut m4 = build(KI_VERSION_2 | KI_PAIRWISE | KI_MIC | KI_SECURE, k.replay, &[0u8; 32], &[]);
        sign(kck, &mut m4);
        Some((k.replay, m4))
    }

    /// EAPOL 走原始 socket：只收发 0x888E 这一种。
    pub struct Eapol {
        fd: OwnedFd,
        ifindex: u32,
    }

    impl Eapol {
        pub fn open(ifindex: u32) -> Result<Eapol> {
            let proto = (0x888Eu16).to_be() as i32;
            // SAFETY: 标准的 AF_PACKET socket。
            let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, proto) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot open the EAPOL socket");
            }
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let mut addr: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
            addr.sll_family = libc::AF_PACKET as u16;
            addr.sll_protocol = proto as u16;
            addr.sll_ifindex = ifindex as i32;
            let r = unsafe { libc::bind(fd.as_raw_fd(), &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as u32) };
            if r < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot bind the EAPOL socket to the network card");
            }
            Ok(Eapol { fd, ifindex })
        }

        pub fn send_to(&self, dst: &[u8; 6], frame: &[u8]) -> Result<()> {
            let mut addr: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
            addr.sll_family = libc::AF_PACKET as u16;
            addr.sll_protocol = (0x888Eu16).to_be();
            addr.sll_ifindex = self.ifindex as i32;
            addr.sll_halen = 6;
            addr.sll_addr[..6].copy_from_slice(dst);
            let n = unsafe {
                libc::sendto(self.fd.as_raw_fd(), frame.as_ptr() as *const libc::c_void, frame.len(), 0, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as u32)
            };
            if n < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot send the handshake frame");
            }
            Ok(())
        }

        fn recv(&self, deadline: Instant) -> Result<Vec<u8>> {
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    bail!("timeout waiting for a handshake frame");
                }
                let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                let r = unsafe { libc::poll(&mut pfd, 1, left.as_millis().min(i32::MAX as u128) as i32) };
                if r == 0 {
                    continue;
                }
                let mut buf = vec![0u8; 2048];
                let n = unsafe { libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
                if n < 0 {
                    return Err(std::io::Error::last_os_error()).context("cannot receive the handshake frame");
                }
                buf.truncate(n as usize);
                return Ok(buf);
            }
        }
    }

    impl Eapol {
        /// 收一帧和它从哪台来（热点那头用：连上来的不止一台）。`wait` 内没有就 None。
        pub fn recv_from(&self, wait: Duration) -> Result<Option<([u8; 6], Vec<u8>)>> {
            let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, wait.as_millis().min(i32::MAX as u128) as i32) };
            if r <= 0 {
                return Ok(None);
            }
            let mut buf = vec![0u8; 2048];
            let mut from: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t;
            // SAFETY: buf 和 from 都是我们的，长度如实给。
            let n = unsafe { libc::recvfrom(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0, &mut from as *mut _ as *mut libc::sockaddr, &mut len) };
            if n < 0 {
                return Err(std::io::Error::last_os_error()).context("cannot receive the handshake frame");
            }
            buf.truncate(n as usize);
            let mut mac = [0u8; 6];
            mac.copy_from_slice(&from.sll_addr[..6]);
            Ok(Some((mac, buf)))
        }
    }

    /// 握手要的两样：收一帧、发一帧。测试里换成假的热点。
    pub trait Wire {
        fn recv(&self, deadline: Instant) -> Result<Vec<u8>>;
        fn send_to(&self, dst: &[u8; 6], frame: &[u8]) -> Result<()>;
    }

    impl Wire for Eapol {
        fn recv(&self, deadline: Instant) -> Result<Vec<u8>> {
            Eapol::recv(self, deadline)
        }
        fn send_to(&self, dst: &[u8; 6], frame: &[u8]) -> Result<()> {
            Eapol::send_to(self, dst, frame)
        }
    }

    /// EAPOL‑Key 帧的字段（RSN 描述符）。
    #[derive(Debug, Clone, PartialEq)]
    pub struct KeyFrame {
        pub key_info: u16,
        pub key_len: u16,
        pub replay: u64,
        pub nonce: [u8; 32],
        pub rsc: [u8; 8],
        pub mic: [u8; 16],
        pub data: Vec<u8>,
    }

    pub const KI_PAIRWISE: u16 = 0x0008;
    pub const KI_INSTALL: u16 = 0x0040;
    pub const KI_ACK: u16 = 0x0080;
    pub const KI_MIC: u16 = 0x0100;
    pub const KI_SECURE: u16 = 0x0200;
    pub const KI_ENCRYPTED: u16 = 0x1000;
    /// 描述符版本 2：HMAC‑SHA1‑128 做 MIC，AES Key Wrap 包钥匙（CCMP 用这个）。
    pub const KI_VERSION_2: u16 = 0x0002;

    /// 解一帧。不是 EAPOL‑Key（type 3）或不是 RSN 描述符（2）就 None。
    pub fn parse(frame: &[u8]) -> Option<KeyFrame> {
        if frame.len() < 4 + 95 || frame[1] != 3 || frame[4] != 2 {
            return None;
        }
        let b = &frame[4..];
        let key_info = u16::from_be_bytes([b[1], b[2]]);
        let key_len = u16::from_be_bytes([b[3], b[4]]);
        let replay = u64::from_be_bytes(b[5..13].try_into().ok()?);
        let mut nonce = [0u8; 32];
        nonce.copy_from_slice(&b[13..45]);
        let mut rsc = [0u8; 8];
        rsc.copy_from_slice(&b[61..69]);
        let mut mic = [0u8; 16];
        mic.copy_from_slice(&b[77..93]);
        let dlen = u16::from_be_bytes([b[93], b[94]]) as usize;
        let data = b.get(95..95 + dlen)?.to_vec();
        Some(KeyFrame { key_info, key_len, replay, nonce, rsc, mic, data })
    }

    /// 拼一帧（MIC 先空着，`sign` 再填）。
    pub fn build(key_info: u16, replay: u64, nonce: &[u8; 32], data: &[u8]) -> Vec<u8> {
        let body_len = 95 + data.len();
        let mut f = Vec::with_capacity(4 + body_len);
        f.extend_from_slice(&[2, 3]); // EAPOL 版本 2，EAPOL‑Key
        f.extend_from_slice(&(body_len as u16).to_be_bytes());
        f.push(2); // RSN 描述符
        f.extend_from_slice(&key_info.to_be_bytes());
        f.extend_from_slice(&0u16.to_be_bytes()); // key length：答话里写 0
        f.extend_from_slice(&replay.to_be_bytes());
        f.extend_from_slice(nonce);
        f.extend_from_slice(&[0u8; 16]); // IV
        f.extend_from_slice(&[0u8; 8]); // RSC
        f.extend_from_slice(&[0u8; 8]); // ID
        f.extend_from_slice(&[0u8; 16]); // MIC
        f.extend_from_slice(&(data.len() as u16).to_be_bytes());
        f.extend_from_slice(data);
        f
    }

    /// MIC：HMAC‑SHA1 整帧（MIC 位置清零），取前 16 字节。
    pub fn mic(kck: &[u8], frame: &[u8]) -> [u8; 16] {
        let mut z = frame.to_vec();
        z[4 + 77..4 + 93].fill(0);
        let t = hmac_sha1(kck, &z);
        let mut m = [0u8; 16];
        m.copy_from_slice(&t[..16]);
        m
    }

    pub fn sign(kck: &[u8], frame: &mut [u8]) {
        let m = mic(kck, frame);
        frame[4 + 77..4 + 93].copy_from_slice(&m);
    }

    /// 钥匙数据里找 GTK（KDE：dd len 00‑0F‑AC 01 [idx|tx] 00 gtk…）。
    pub fn find_gtk(data: &[u8]) -> Option<(u8, Vec<u8>)> {
        let mut i = 0;
        while i + 2 <= data.len() {
            let (id, len) = (data[i], data[i + 1] as usize);
            let Some(body) = data.get(i + 2..i + 2 + len) else { break };
            if id == 0xdd && body.len() >= 6 && body[..4] == [0x00, 0x0F, 0xAC, 0x01] {
                let idx = body[4] & 0x03;
                return Some((idx, body[6..].to_vec()));
            }
            i += 2 + len;
        }
        None
    }

    /// 四次握手。热点发 1，我们答 2，热点发 3（带组播钥匙），我们答 4。
    /// `first` 是第 1 帧最晚什么时候到，`deadline` 是整个握手的时限。
    pub fn handshake(sock: &impl Wire, pmk: &[u8; 32], own: [u8; 6], ap: [u8; 6], first: Instant, deadline: Instant) -> Result<Keys> {
        // 第 1 帧：带热点的随机数。
        let m1 = loop {
            let f = sock.recv(first).map_err(|e| if Instant::now() >= first { anyhow!("{NO_FIRST_FRAME}") } else { e })?;
            match parse(&f) {
                Some(k) if is_msg1(&k) => break k,
                Some(k) => eprintln!("[wifi] key frame ignored while waiting for handshake message 1: key info {:#06x}", k.key_info),
                None => eprintln!("[wifi] frame ignored while waiting for handshake message 1: {} bytes", f.len()),
            }
        };
        handshake_from(sock, pmk, own, ap, &m1, deadline)
    }

    /// 这一帧是四次握手的第 1 帧（单播、要回、没 MIC）。
    pub fn is_msg1(k: &KeyFrame) -> bool {
        k.key_info & KI_PAIRWISE != 0 && k.key_info & KI_ACK != 0 && k.key_info & KI_MIC == 0
    }

    /// 第 2 帧答了几次，热点还是重发第 1 帧，就算口令不对。
    const ANSWERS: usize = 3;
    /// 同时要过了这么久：有的热点重发得很快，几帧之内还来不及收到我们的第 2 帧，不能就算口令不对。
    const ANSWERS_IN: Duration = Duration::from_millis(1500);

    /// 一直没等到第 1 帧。前半句和等别的帧超时一样：屏上的提示认它。
    const NO_FIRST_FRAME: &str = "timeout waiting for a handshake frame: the access point did not send message 1";

    /// 是不是没等到第 1 帧。
    pub fn no_first_frame(why: &str) -> bool {
        why.contains(NO_FIRST_FRAME)
    }

    /// 握手的这个错值不值得从扫描起再来一次：都可能只是丢了帧。没等到第 1 帧的已经重新关联过几遍，不再来。
    pub fn worth_retry(why: &str) -> bool {
        !no_first_frame(why) && ["timeout waiting for a handshake frame", "handshake message 2", "handshake message 3 after", "MIC of handshake message 3"].iter().any(|k| why.contains(k))
    }

    /// 已经收到第 1 帧，接着握手：连着网时热点重新握手也走这里。
    /// 口令不对时热点不认第 2 帧的 MIC，也不说，只重发第 1 帧。没收到第 2 帧也是重发：所以每次都再答，答够了才算口令不对。
    pub fn handshake_from(sock: &impl Wire, pmk: &[u8; 32], own: [u8; 6], ap: [u8; 6], m1: &KeyFrame, deadline: Instant) -> Result<Keys> {
        let rng = ring::rand::SystemRandom::new();
        let mut snonce = [0u8; 32];
        ring::rand::SecureRandom::fill(&rng, &mut snonce).map_err(|_| anyhow!("cannot get random numbers"))?;
        // 第 2 帧：我们的随机数、我们的 RSN 元素，带 MIC。钥匙从两边的随机数来。
        let answer = |nonce: &[u8; 32], replay: u64| -> Result<[u8; 48]> {
            let ptk = ptk(pmk, &own, &ap, nonce, &snonce);
            let mut m2 = build(KI_VERSION_2 | KI_PAIRWISE | KI_MIC, replay, &snonce, &super::nl::RSN_IE);
            sign(&ptk[..16], &mut m2);
            sock.send_to(&ap, &m2)?;
            Ok(ptk)
        };
        // 每答一次记下那次的钥匙和重放计数：热点重发第 1 帧时可能换随机数，它的第 3 帧却可能是答前一次的
        // （重发的第 1 帧和我们的第 2 帧在路上错过）。只留最后一次的钥匙，MIC 就对不上，口令对也连不上。
        let started = Instant::now();
        let mut tries = vec![(answer(&m1.nonce, m1.replay)?, m1.replay)];
        eprintln!("[wifi] got handshake message 1, sent message 2");
        let mut bad_mic = false;
        // 第 3 帧：验 MIC，解出组播钥匙。
        let (keys, m3) = loop {
            let answers = tries.len();
            let f = match sock.recv(deadline) {
                Err(_) if bad_mic && Instant::now() >= deadline => bail!("the MIC of handshake message 3 does not match"),
                Err(_) if answers > 1 && Instant::now() >= deadline => bail!("no handshake message 3 after {answers} answers: probably a wrong password"),
                f => f?,
            };
            let Some(k) = parse(&f) else { continue };
            if is_msg1(&k) {
                if answers >= ANSWERS && started.elapsed() >= ANSWERS_IN {
                    bail!("the access point did not accept handshake message 2 ({answers} times): probably a wrong password");
                }
                tries.push((answer(&k.nonce, k.replay)?, k.replay));
                eprintln!("[wifi] the access point sent handshake message 1 again, answered ({} times)", tries.len());
                continue;
            }
            if k.key_info & KI_PAIRWISE == 0 || k.key_info & KI_MIC == 0 || k.key_info & KI_INSTALL == 0 {
                continue;
            }
            // 对不上的不收，接着等：热点会重发。热点肯发第 3 帧，就是认了我们的第 2 帧，所以这不说明口令错。
            let Some((keys, first)) = tries.iter().rev().find(|(keys, _)| mic(&keys[..16], &f) == k.mic) else {
                eprintln!("[wifi] the MIC of handshake message 3 does not match, waiting for another one");
                bad_mic = true;
                continue;
            };
            if k.replay <= *first {
                continue;
            }
            break (*keys, k);
        };
        let (kck, kek, tk) = (&keys[..16], &keys[16..32], &keys[32..48]);
        let plain = if m3.key_info & KI_ENCRYPTED != 0 { aes_key_unwrap(kek, &m3.data).ok_or_else(|| anyhow!("cannot unwrap the group key"))? } else { m3.data.clone() };
        let (gtk_idx, gtk) = find_gtk(&plain).ok_or_else(|| anyhow!("no group key in handshake message 3"))?;
        // 第 4 帧：知道了。
        let mut m4 = build(KI_VERSION_2 | KI_PAIRWISE | KI_MIC | KI_SECURE, m3.replay, &[0u8; 32], &[]);
        sign(kck, &mut m4);
        sock.send_to(&ap, &m4)?;
        eprintln!("[wifi] got handshake message 3, sent message 4");
        let mut tk16 = [0u8; 16];
        tk16.copy_from_slice(tk);
        let mut rsc = [0u8; 6];
        rsc.copy_from_slice(&m3.rsc[..6]);
        let (mut kck16, mut kek16) = ([0u8; 16], [0u8; 16]);
        kck16.copy_from_slice(kck);
        kek16.copy_from_slice(kek);
        Ok(Keys { tk: tk16, gtk, gtk_idx, gtk_rsc: rsc, kck: kck16, kek: kek16, replay: m3.replay })
    }

    // ---- AES‑128（只要解一块）和 RFC 3394 Key Unwrap ----

    fn sbox() -> ([u8; 256], [u8; 256]) {
        // 按 FIPS‑197 算 S 盒：求逆再仿射。
        let mut s = [0u8; 256];
        let mut inv = [0u8; 256];
        let (mut p, mut q) = (1u8, 1u8);
        loop {
            // p 乘 3，q 除 3（GF(2^8)）
            p = p ^ (p << 1) ^ if p & 0x80 != 0 { 0x1B } else { 0 };
            q ^= q << 1;
            q ^= q << 2;
            q ^= q << 4;
            if q & 0x80 != 0 {
                q ^= 0x09;
            }
            let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
            s[p as usize] = x ^ 0x63;
            if p == 1 {
                break;
            }
        }
        s[0] = 0x63;
        for (i, v) in s.iter().enumerate() {
            inv[*v as usize] = i as u8;
        }
        (s, inv)
    }

    fn xtime(x: u8) -> u8 {
        (x << 1) ^ if x & 0x80 != 0 { 0x1B } else { 0 }
    }

    fn gmul(a: u8, b: u8) -> u8 {
        let (mut a, mut b, mut r) = (a, b, 0u8);
        while b != 0 {
            if b & 1 != 0 {
                r ^= a;
            }
            a = xtime(a);
            b >>= 1;
        }
        r
    }

    /// 11 个轮密钥。
    fn expand(key: &[u8; 16], s: &[u8; 256]) -> [[u8; 16]; 11] {
        let mut w = [[0u8; 4]; 44];
        for i in 0..4 {
            w[i].copy_from_slice(&key[4 * i..4 * i + 4]);
        }
        let mut rcon = 1u8;
        for i in 4..44 {
            let mut t = w[i - 1];
            if i % 4 == 0 {
                t = [s[t[1] as usize] ^ rcon, s[t[2] as usize], s[t[3] as usize], s[t[0] as usize]];
                rcon = xtime(rcon);
            }
            for j in 0..4 {
                w[i][j] = w[i - 4][j] ^ t[j];
            }
        }
        let mut rk = [[0u8; 16]; 11];
        for (r, k) in rk.iter_mut().enumerate() {
            for c in 0..4 {
                k[4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c]);
            }
        }
        rk
    }

    /// AES‑128 解一块。
    pub fn aes128_decrypt_block(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
        let (s, inv) = sbox();
        let rk = expand(key, &s);
        let mut st = *block;
        for i in 0..16 {
            st[i] ^= rk[10][i];
        }
        for round in (0..10).rev() {
            // InvShiftRows
            let mut t = st;
            for c in 0..4 {
                for r in 0..4 {
                    t[4 * ((c + r) % 4) + r] = st[4 * c + r];
                }
            }
            // InvSubBytes
            for b in t.iter_mut() {
                *b = inv[*b as usize];
            }
            // AddRoundKey
            for i in 0..16 {
                t[i] ^= rk[round][i];
            }
            // InvMixColumns（最后一轮不做）
            if round > 0 {
                for c in 0..4 {
                    let a = [t[4 * c], t[4 * c + 1], t[4 * c + 2], t[4 * c + 3]];
                    t[4 * c] = gmul(a[0], 14) ^ gmul(a[1], 11) ^ gmul(a[2], 13) ^ gmul(a[3], 9);
                    t[4 * c + 1] = gmul(a[0], 9) ^ gmul(a[1], 14) ^ gmul(a[2], 11) ^ gmul(a[3], 13);
                    t[4 * c + 2] = gmul(a[0], 13) ^ gmul(a[1], 9) ^ gmul(a[2], 14) ^ gmul(a[3], 11);
                    t[4 * c + 3] = gmul(a[0], 11) ^ gmul(a[1], 13) ^ gmul(a[2], 9) ^ gmul(a[3], 14);
                }
            }
            st = t;
        }
        st
    }

    /// AES‑128 加一块（热点那头包组播钥匙用）。
    pub fn aes128_encrypt_block(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
        let (s, _) = sbox();
        let rk = expand(key, &s);
        let mut st = *block;
        for i in 0..16 {
            st[i] ^= rk[0][i];
        }
        for (round, k) in rk.iter().enumerate().skip(1) {
            // SubBytes + ShiftRows
            let mut t = [0u8; 16];
            for c in 0..4 {
                for r in 0..4 {
                    t[4 * c + r] = s[st[4 * ((c + r) % 4) + r] as usize];
                }
            }
            // MixColumns（最后一轮不做）
            if round < 10 {
                for c in 0..4 {
                    let a = [t[4 * c], t[4 * c + 1], t[4 * c + 2], t[4 * c + 3]];
                    t[4 * c] = gmul(a[0], 2) ^ gmul(a[1], 3) ^ a[2] ^ a[3];
                    t[4 * c + 1] = a[0] ^ gmul(a[1], 2) ^ gmul(a[2], 3) ^ a[3];
                    t[4 * c + 2] = a[0] ^ a[1] ^ gmul(a[2], 2) ^ gmul(a[3], 3);
                    t[4 * c + 3] = gmul(a[0], 3) ^ a[1] ^ a[2] ^ gmul(a[3], 2);
                }
            }
            for i in 0..16 {
                t[i] ^= k[i];
            }
            st = t;
        }
        st
    }

    /// RFC 3394 的包：明文是 8 的倍数、至少 16 字节，结果多 8 字节。
    pub fn aes_key_wrap(kek: &[u8; 16], plain: &[u8]) -> Vec<u8> {
        assert!(plain.len() >= 16 && plain.len().is_multiple_of(8), "bad length of the key data to wrap");
        let n = plain.len() / 8;
        let mut a = [0xA6u8; 8];
        let mut r: Vec<[u8; 8]> = plain.as_chunks::<8>().0.to_vec();
        for j in 0..6 {
            for i in 1..=n {
                let mut block = [0u8; 16];
                block[..8].copy_from_slice(&a);
                block[8..].copy_from_slice(&r[i - 1]);
                let b = aes128_encrypt_block(kek, &block);
                let t = (n * j + i) as u64;
                a = (u64::from_be_bytes(b[..8].try_into().unwrap()) ^ t).to_be_bytes();
                r[i - 1].copy_from_slice(&b[8..]);
            }
        }
        let mut out = a.to_vec();
        out.extend(r.concat());
        out
    }

    /// RFC 3394 的解包：KEK 16 字节，密文是 8 的倍数、至少 24 字节。校验值对不上就 None。
    pub fn aes_key_unwrap(kek: &[u8], wrapped: &[u8]) -> Option<Vec<u8>> {
        if kek.len() != 16 || wrapped.len() < 24 || !wrapped.len().is_multiple_of(8) {
            return None;
        }
        let mut key = [0u8; 16];
        key.copy_from_slice(kek);
        let n = wrapped.len() / 8 - 1;
        let mut a = [0u8; 8];
        a.copy_from_slice(&wrapped[..8]);
        let mut r: Vec<[u8; 8]> = wrapped[8..].chunks(8).map(|c| { let mut b = [0u8; 8]; b.copy_from_slice(c); b }).collect();
        for j in (0..6).rev() {
            for i in (1..=n).rev() {
                let t = (n * j + i) as u64;
                let mut block = [0u8; 16];
                let at = u64::from_be_bytes(a) ^ t;
                block[..8].copy_from_slice(&at.to_be_bytes());
                block[8..].copy_from_slice(&r[i - 1]);
                let b = aes128_decrypt_block(&key, &block);
                a.copy_from_slice(&b[..8]);
                r[i - 1].copy_from_slice(&b[8..]);
            }
        }
        if a != [0xA6; 8] {
            return None;
        }
        Some(r.concat())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// IEEE 802.11 附录里的 PBKDF2 向量：口令 password、名字 IEEE。
    #[test]
    fn pmk_known_vector() {
        assert_eq!(wpa::pmk("password", b"IEEE").to_vec(), hex("f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"));
    }

    /// FIPS‑197 附录 C.1：AES‑128。
    #[test]
    fn aes128_decrypts_fips_vector() {
        let key: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let ct: [u8; 16] = hex("69c4e0d86a7b0430d8cdb78070b4c55a").try_into().unwrap();
        assert_eq!(wpa::aes128_decrypt_block(&key, &ct).to_vec(), hex("00112233445566778899aabbccddeeff"));
        let pt: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
        assert_eq!(wpa::aes128_encrypt_block(&key, &pt), ct);
    }

    /// RFC 3394 4.1：128 位钥匙包 128 位数据。
    #[test]
    fn key_unwrap_rfc3394() {
        let kek = hex("000102030405060708090A0B0C0D0E0F");
        let wrapped = hex("1FA68B0A8112B447AEF34BD8FB5A7B829D3E862371D2CFE5");
        assert_eq!(wpa::aes_key_unwrap(&kek, &wrapped).unwrap(), hex("00112233445566778899AABBCCDDEEFF"));
        let mut bad = wrapped.clone();
        bad[3] ^= 1;
        assert!(wpa::aes_key_unwrap(&kek, &bad).is_none());
        // 反过来包回去（RFC 3394 4.1 的向量）。
        let plain = hex("00112233445566778899AABBCCDDEEFF");
        assert_eq!(wpa::aes_key_wrap(&kek.clone().try_into().unwrap(), &plain), wrapped);
    }

    /// 帧拼出来再解回来是同一帧；MIC 签了能验。
    #[test]
    fn key_frame_round_trip_and_mic() {
        let nonce = [7u8; 32];
        let mut f = wpa::build(wpa::KI_VERSION_2 | wpa::KI_PAIRWISE | wpa::KI_MIC, 5, &nonce, &nl::RSN_IE);
        let k = wpa::parse(&f).unwrap();
        assert_eq!(k.replay, 5);
        assert_eq!(k.nonce, nonce);
        assert_eq!(k.data, nl::RSN_IE.to_vec());
        let kck = [1u8; 16];
        wpa::sign(&kck, &mut f);
        let k2 = wpa::parse(&f).unwrap();
        assert_eq!(wpa::mic(&kck, &f), k2.mic);
        assert!(wpa::parse(&[0u8; 10]).is_none());
    }

    /// 假的热点：先发排好的第 1 帧，收到第 2 帧就验，`accept` 说认第几次答的，认了就发第 3 帧。
    struct FakeAp {
        pmk: [u8; 32],
        nonces: Vec<[u8; 32]>,
        accept: Option<usize>,
        queue: std::cell::RefCell<std::collections::VecDeque<Vec<u8>>>,
        answers: std::cell::Cell<usize>,
        done: std::cell::Cell<bool>,
    }

    const STA: [u8; 6] = [2; 6];
    const AP: [u8; 6] = [4; 6];

    impl FakeAp {
        fn new(password: &str, nonces: Vec<[u8; 32]>, accept: Option<usize>) -> FakeAp {
            let ki = wpa::KI_VERSION_2 | wpa::KI_PAIRWISE | wpa::KI_ACK;
            let queue = nonces.iter().enumerate().map(|(i, n)| wpa::build(ki, i as u64 + 1, n, &[])).collect();
            FakeAp { pmk: wpa::pmk(password, b"phone"), nonces, accept, queue: std::cell::RefCell::new(queue), answers: Default::default(), done: Default::default() }
        }
    }

    impl wpa::Wire for FakeAp {
        fn recv(&self, deadline: Instant) -> Result<Vec<u8>> {
            if let Some(f) = self.queue.borrow_mut().pop_front() {
                return Ok(f);
            }
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            bail!("timeout waiting for a handshake frame")
        }

        fn send_to(&self, _dst: &[u8; 6], frame: &[u8]) -> Result<()> {
            let k = wpa::parse(frame).unwrap();
            if k.key_info & wpa::KI_SECURE != 0 {
                self.done.set(true);
                return Ok(());
            }
            let n = self.answers.replace(self.answers.get() + 1);
            if self.accept != Some(n) {
                return Ok(());
            }
            let ptk = wpa::ptk(&self.pmk, &AP, &STA, &self.nonces[n], &k.nonce);
            if wpa::mic(&ptk[..16], frame) != k.mic {
                return Ok(()); // 口令不对：热点不说话
            }
            let mut kde = vec![0xdd, 22, 0x00, 0x0F, 0xAC, 0x01, 0x01, 0x00];
            kde.extend_from_slice(&[7u8; 16]);
            let ki = wpa::KI_VERSION_2 | wpa::KI_PAIRWISE | wpa::KI_INSTALL | wpa::KI_ACK | wpa::KI_MIC | wpa::KI_SECURE | wpa::KI_ENCRYPTED;
            let mut m3 = wpa::build(ki, 50, &self.nonces[n], &wpa::aes_key_wrap(&ptk[16..32].try_into().unwrap(), &kde));
            wpa::sign(&ptk[..16], &mut m3);
            // 排在已经在路上的第 1 帧后面。
            self.queue.borrow_mut().push_back(m3);
            Ok(())
        }
    }

    fn shake(ap: &FakeAp) -> Result<wpa::Keys> {
        wpa::handshake(ap, &wpa::pmk("right-password", b"phone"), STA, AP, Instant::now() + Duration::from_millis(100), Instant::now() + Duration::from_millis(100))
    }

    /// 热点换了随机数重发第 1 帧，第 3 帧却是答第一次的：照样连上。
    #[test]
    fn message_3_may_answer_an_earlier_message_1() {
        let ap = FakeAp::new("right-password", vec![[1; 32], [2; 32]], Some(0));
        assert_eq!(shake(&ap).unwrap().gtk, vec![7; 16]);
        assert!(ap.done.get(), "回了第 4 帧");
    }

    /// 连上以后热点重发第 3 帧：回第 4 帧，计数照它的。旧的、MIC 不对的不回。
    #[test]
    fn a_repeated_message_3_gets_message_4_again() {
        let kck = [9u8; 16];
        let ki = wpa::KI_VERSION_2 | wpa::KI_PAIRWISE | wpa::KI_INSTALL | wpa::KI_ACK | wpa::KI_MIC | wpa::KI_SECURE | wpa::KI_ENCRYPTED;
        let mut m3 = wpa::build(ki, 51, &[1; 32], &[0; 24]);
        wpa::sign(&kck, &mut m3);
        let (n, m4) = wpa::message_3_again(&kck, &m3, 50).unwrap();
        assert_eq!((n, wpa::parse(&m4).unwrap().replay), (51, 51));
        assert!(wpa::message_3_again(&kck, &m3, 51).is_none(), "重放的");
        assert!(wpa::message_3_again(&[8; 16], &m3, 50).is_none(), "MIC 不对");
    }

    /// 热点一口气重发好几帧，不能就算口令不对。
    #[test]
    fn a_burst_of_message_1_is_not_a_wrong_password() {
        let ap = FakeAp::new("right-password", vec![[1; 32]; 5], Some(4));
        assert!(shake(&ap).is_ok());
    }

    /// 热点一帧也没发：认得出来，由重新关联来补，不从扫描再来。
    #[test]
    fn a_silent_access_point_is_told_apart() {
        let e = shake(&FakeAp::new("right-password", vec![], None)).err().unwrap().to_string();
        assert!(wpa::no_first_frame(&e), "{e}");
        assert!(e.contains("timeout waiting for a handshake frame"), "屏上的提示认这句");
        assert!(!wpa::worth_retry(&e));
        assert!(wpa::worth_retry("timeout waiting for a handshake frame"));
    }

    /// 口令真错：说得出来，而且会再试一次。
    #[test]
    fn a_wrong_password_is_still_named() {
        let e = shake(&FakeAp::new("other-password", vec![[1; 32]; 3], Some(0))).err().unwrap().to_string();
        assert!(e.contains("probably a wrong password"), "{e}");
        assert!(wpa::worth_retry(&e));
        assert!(!wpa::worth_retry("cannot find the access point \"phone\""));
    }

    /// 同名的两个频段：5 GHz 够强就连它，太弱还是连 2.4 GHz。
    #[test]
    fn a_good_5ghz_twin_wins() {
        let on = |freq: u32, dbm: i32| nl::Bss { freq, ..bss("Home", dbm, Security::Psk) };
        let pick = |found: Vec<nl::Bss>| choose(found, "Home", false).unwrap().unwrap().freq;
        assert_eq!(pick(vec![on(2452, -40), on(5180, -58)]), 5180);
        assert_eq!(pick(vec![on(5180, -76), on(2452, -60)]), 2452);
        assert_eq!(pick(vec![on(5180, -68), on(5745, -50), on(2452, -30)]), 5745, "都是 5 GHz 比信号");
        assert_eq!(pick(vec![on(2452, -60), on(2412, -50)]), 2412);
    }

    /// iPhone 17 的热点 12-28 发的信标，去掉长的。
    #[test]
    fn an_iphone_hotspot_is_known_by_its_beacon() {
        let phone = [1, 2, 0x82, 0x84, 221, 6, 0x00, 0x17, 0xF2, 0x06, 0x01, 0x01, 221, 4, 0x00, 0x10, 0x18, 0x02];
        assert!(from_an_iphone(&phone));
        // 路由器：博通和微软的厂商元素。
        assert!(!from_an_iphone(&[1, 2, 0x82, 0x84, 221, 4, 0x00, 0x10, 0x18, 0x02, 221, 4, 0x00, 0x50, 0xF2, 0x02]));
        // 元素不全、空的。
        assert!(!from_an_iphone(&[221, 9, 0x00, 0x17, 0xF2, 0x06]));
        assert!(!from_an_iphone(&[]));
    }

    fn bss(ssid: &str, dbm: i32, security: Security) -> nl::Bss {
        nl::Bss { bssid: [dbm as u8; 6], freq: 2437, signal_mbm: dbm * 100, ssid: ssid.into(), security, ies: Vec::new(), seen_ms_ago: None, associated: false }
    }

    /// 同名的假热点没有密码、信号更强：存了口令的不连它，列表里也不盖住真的那个。
    #[test]
    fn open_twin_does_not_replace_the_real_network() {
        let both = || vec![bss("home", -70, Security::Psk), bss("home", -30, Security::Open)];
        assert_eq!(choose(both(), "home", false).unwrap().unwrap().signal_mbm, -7000);
        assert_eq!(choose(both(), "home", true).unwrap().unwrap().signal_mbm, -3000);
        for found in [both(), both().into_iter().rev().collect()] {
            let list = networks(found);
            assert_eq!((list.len(), list[0].security, list[0].signal_dbm), (1, Security::Psk, -70));
        }
        let only_open = || vec![bss("home", -30, Security::Open)];
        assert!(choose(only_open(), "home", false).unwrap_err().to_string().contains("not WPA2"));
        assert!(choose(vec![bss("home", -30, Security::Psk)], "home", true).unwrap_err().to_string().contains("not an open network"));
        assert!(choose(only_open(), "cafe", false).unwrap().is_none());
    }

    /// PTK 和两边的先后无关：谁的 MAC、谁的随机数在前都一样。
    #[test]
    fn ptk_is_symmetric() {
        let pmk = wpa::pmk("password", b"IEEE");
        let (a, b) = ([1u8; 6], [2u8; 6]);
        let (na, nb) = ([3u8; 32], [4u8; 32]);
        assert_eq!(wpa::ptk(&pmk, &a, &b, &na, &nb), wpa::ptk(&pmk, &b, &a, &nb, &na));
        assert_ne!(wpa::ptk(&pmk, &a, &b, &na, &nb), wpa::ptk(&pmk, &a, &b, &nb, &nb));
    }

    #[test]
    fn group_rekey_installs_new_key_and_answers() {
        let (kck, kek) = ([1u8; 16], [2u8; 16]);
        let gtk = [7u8; 16];
        // 热点发的第 1 帧：GTK 的 KDE（idx 1）用 KEK 包起来，KCK 签名。
        let mut kde = vec![0xdd, 22, 0x00, 0x0F, 0xAC, 0x01, 0x01, 0x00];
        kde.extend_from_slice(&gtk);
        let data = wpa::aes_key_wrap(&kek, &kde);
        let ki = wpa::KI_VERSION_2 | wpa::KI_ACK | wpa::KI_MIC | wpa::KI_SECURE | wpa::KI_ENCRYPTED;
        let mut m1 = wpa::build(ki, 5, &[0u8; 32], &data);
        m1[4 + 61..4 + 67].copy_from_slice(&[9, 0, 0, 0, 0, 0]); // RSC
        wpa::sign(&kck, &mut m1);
        let r = wpa::group_rekey(&kck, &kek, &m1, 4).unwrap().expect("是换组播钥匙的帧");
        assert_eq!((r.gtk_idx, r.gtk.as_slice(), r.replay, r.rsc), (1, &gtk[..], 5, [9, 0, 0, 0, 0, 0]));
        // 回的第 2 帧：同一个重放计数，MIC 对，不是单播。
        let k = wpa::parse(&r.reply).unwrap();
        assert_eq!(k.replay, 5);
        assert_eq!(k.key_info & wpa::KI_PAIRWISE, 0);
        assert_eq!(wpa::mic(&kck, &r.reply), k.mic);
        // 重放的、MIC 不对的不收。
        assert!(wpa::group_rekey(&kck, &kek, &m1, 5).is_err());
        let mut bad = m1.clone();
        bad[4 + 80] ^= 1;
        assert!(wpa::group_rekey(&kck, &kek, &bad, 4).is_err());
        // 四次握手的第 1 帧不是这种。
        let p1 = wpa::build(wpa::KI_VERSION_2 | wpa::KI_PAIRWISE | wpa::KI_ACK, 6, &[3u8; 32], &[]);
        assert!(wpa::group_rekey(&kck, &kek, &p1, 4).unwrap().is_none());
    }

    #[test]
    fn gtk_kde_is_found() {
        let mut data = vec![0x30, 2, 1, 0]; // 一个别的元素
        data.extend_from_slice(&[0xdd, 6 + 16, 0x00, 0x0F, 0xAC, 0x01, 0x02, 0x00]);
        data.extend_from_slice(&[9u8; 16]);
        let (idx, gtk) = wpa::find_gtk(&data).unwrap();
        assert_eq!(idx, 2);
        assert_eq!(gtk, vec![9u8; 16]);
    }

    #[test]
    fn rsn_ie_and_ssid_are_parsed() {
        let mut ies = vec![0, 4, b'h', b'o', b'm', b'e'];
        ies.extend_from_slice(&nl::RSN_IE);
        let (ssid, rsn) = nl::parse_ies(&ies);
        assert_eq!(ssid, "home");
        assert!(nl::rsn_is_ccmp_psk(rsn.unwrap()));
        // TKIP 单播 + PSK：不连。
        let tkip = hex("0100000fac04 0100 000fac02 0100 000fac02 0000".replace(' ', "").as_str());
        assert!(!nl::rsn_is_ccmp_psk(&tkip));
    }

    /// netlink 属性拼了能拆回来，嵌套也行。
    #[test]
    fn netlink_attrs_round_trip() {
        let mut m = nl::Msg::new(0x1b, 0, 1, 33);
        m.u32(3, 7).attr(52, b"home").nested(45, &[(1, b"home")]);
        let a = nl::attrs(m.payload());
        assert_eq!(nl::find(&a, 3), Some(&7u32.to_ne_bytes()[..]));
        assert_eq!(nl::find(&a, 52), Some(&b"home"[..]));
        let inner = nl::attrs(nl::find(&a, 45).unwrap());
        assert_eq!(nl::find(&inner, 1), Some(&b"home"[..]));
    }
}
