//! 换一个 Wi‑Fi：连上才存，连不上回到原来那个。不管是谁要换（屏、配网热点，以后是控制台），都走这里。

use qcore::config::{NetCfg, SETTING_WIFI_SSID};
use qcore::{Bus, Event, Store};
use std::time::Duration;

/// 换网的结果。
pub enum Joined {
    /// 连上了。`saved` 是存口令和名字有没有成：成了下次开机连它。
    Ok { info: qnet::NetInfo, saved: anyhow::Result<()> },
    /// 没连上。`why` 是原因（英文，写日志用；给人看的用 [`failed`]）；`back` 是退回去的那个网（名字、地址），没退回去就是 None。
    Failed { why: String, back: Option<(String, qnet::NetInfo)> },
}

/// 连 `ssid`。口令不打印。空口令是连没有密码的：连上了也不存，原来存的那个不动，下次开机还连原来的。
/// 为什么不存：没有密码的热点谁都能开一个同名的，自己连过去会连到假的。
/// iPhone 的热点不肯让我们加入时调一次 `ask_phone`，再接着试一分钟（`qnet::wifi::PHONE_WAIT`）。
/// 没连上、开始往回连时调 `going_back(原因, 原来那个网)`：往回连也要几秒到几十秒，先让人知道没连上。
pub async fn join(net: &NetCfg, store: &Store, ssid: &str, psk: &str, ask_phone: Option<qnet::AskPhone>, going_back: impl Fn(&str, &str)) -> Joined {
    // 连不上时回到原来那个：设置里存的，或者开机配的。
    let mut before = net.clone();
    if let Ok(Some(s)) = store.setting(SETTING_WIFI_SSID) {
        before.wifi_ssid = s;
    }
    let before = qnet::wifi_open().or_else(|| before.wifi().and_then(|(s, p)| p.ok().map(|p| qnet::WifiCfg { ssid: s, psk: p })));
    let timeout = Duration::from_secs(net.timeout_secs.max(20));
    match qnet::bring_up_asking(timeout, Some(qnet::WifiCfg { ssid: ssid.to_string(), psk: psk.to_string() }), ask_phone).await {
        Ok(info) if psk.is_empty() => Joined::Ok { info, saved: Ok(()) },
        Ok(info) => {
            // 连上了才存：口令加密后写文件（只有 root 能读，ADR 0083），名字进设置；再记进连上过的网里。
            let saved = qcore::seal::write(&net.seal_keys(), qcore::config::SEAL_WIFI, std::path::Path::new(&net.wifi_psk_file), psk.as_bytes())
                .and_then(|_| store.set_setting(SETTING_WIFI_SSID, ssid))
                .and_then(|_| remember(net, ssid, psk));
            Joined::Ok { info, saved }
        }
        Err(e) => {
            let why = format!("{e:#}");
            let back = match before.filter(|b| b.ssid != ssid) {
                Some(b) => {
                    let old = b.ssid.clone();
                    going_back(&why, &old);
                    qnet::bring_up(timeout, Some(b)).await.ok().map(|i| (old, i))
                }
                None => None,
            };
            Joined::Failed { why, back }
        }
    }
}

/// 断开，再连现在这个。登录页的会话跟着这次连接，重连才有新的（ADR 0079 第 20 条）。
pub async fn rejoin(net: &NetCfg) -> anyhow::Result<(String, qnet::NetInfo)> {
    let want = qnet::wifi_want().ok_or_else(|| anyhow::anyhow!("no Wi‑Fi network to join again"))?;
    let ssid = want.ssid.clone();
    let info = qnet::bring_up(Duration::from_secs(net.timeout_secs.max(20)), Some(want)).await?;
    Ok((ssid, info))
}

/// 最多记多少个连上过的网。
const KNOWN_MAX: usize = 16;

/// 读连上过的网（`NetCfg::known_file`，加密的：`[["名字","口令"], …]`，最近连的在前）。没有、解不开是空的。
/// 恢复出厂时和状态盘上别的文件一起删掉。
pub fn load_known(net: &NetCfg) -> Vec<qnet::WifiCfg> {
    net.known_wifi().into_iter().map(|(ssid, psk)| qnet::WifiCfg { ssid, psk }).collect()
}

/// 存着口令的网络的名字，给屏看。口令不给屏。
#[cfg(feature = "screen")]
pub fn saved_names(net: &NetCfg) -> Vec<String> {
    load_known(net).into_iter().map(|w| w.ssid).collect()
}

fn save_known(net: &NetCfg, known: &[qnet::WifiCfg]) -> anyhow::Result<()> {
    let pairs: Vec<(&str, &str)> = known.iter().map(|w| (w.ssid.as_str(), w.psk.as_str())).collect();
    qcore::seal::write(&net.seal_keys(), qcore::config::SEAL_WIFI_KNOWN, &net.known_file(), &serde_json::to_vec(&pairs)?)?;
    qnet::set_known(known.to_vec());
    Ok(())
}

/// 开机时先调：加密以前的明文、用状态盘密钥加密而现在读得到芯片编号的，重新加密写回（ADR 0083 第 3、4 条）。
/// 解不开的说一句，不动它：当作没存过。
pub fn seal_at_boot(net: &NetCfg) {
    use qcore::seal::Opened;
    let keys = net.seal_keys();
    for (path, purpose) in [(std::path::PathBuf::from(&net.wifi_psk_file), qcore::config::SEAL_WIFI), (net.known_file(), qcore::config::SEAL_WIFI_KNOWN)] {
        let plain = match qcore::seal::read(&keys, purpose, &path) {
            None | Some(Opened::Sealed { stale: false, .. }) => continue,
            Some(Opened::Foreign(_)) => {
                eprintln!("[wifi] cannot decrypt the password in {} (was the card in another device?): treated as not saved, connect again", path.display());
                continue;
            }
            Some(Opened::Plain(p)) => p,
            Some(Opened::Sealed { plain, .. }) => plain,
        };
        // 旧的口令文件末尾有换行：去掉再存。
        let plain = if purpose == qcore::config::SEAL_WIFI { String::from_utf8_lossy(&plain).trim().as_bytes().to_vec() } else { plain };
        match qcore::seal::write(&keys, purpose, &path, &plain) {
            Ok(()) => eprintln!("[wifi] encrypted {}", path.display()),
            Err(e) => eprintln!("[wifi] cannot encrypt {}: {e:#}", path.display()),
        }
    }
}

/// 记下一个连上了的网，放到最前面（同名的旧口令换掉）。
pub fn remember(net: &NetCfg, ssid: &str, psk: &str) -> anyhow::Result<()> {
    let mut known = load_known(net);
    known.retain(|w| w.ssid != ssid);
    known.insert(0, qnet::WifiCfg { ssid: ssid.to_string(), psk: psk.to_string() });
    known.truncate(KNOWN_MAX);
    save_known(net, &known)
}

/// 开机时：读连上过的网交给 qnet。以前只记一个网的状态盘，把现在那个补进去。
pub fn load_at_boot(net: &NetCfg, current: Option<&qnet::WifiCfg>) {
    let mut known = load_known(net);
    if let Some(c) = current.filter(|c| !known.iter().any(|w| w.ssid == c.ssid)) {
        known.push(c.clone());
        if let Err(e) = save_known(net, &known) {
            eprintln!("[wifi] {e:#}");
        }
    }
    qnet::set_known(known);
}

/// 开不开配网热点：配了 `[net] setup_ap`、用 DHCP、没有屏。有屏的在屏上的 Wi‑Fi 页配：
/// 一块网卡当了热点就扫不了、连不了，屏上的 Wi‑Fi 页就坏了（12-10 Long Mini）。
pub fn wants_setup_ap(net: &NetCfg, has_screen: bool) -> bool {
    net.dhcp && !net.setup_ap.trim().is_empty() && !has_screen
}

/// 配网热点（docs/adr/0021）：Wi‑Fi 没连上就开热点，等手机来填；填了就去连，直到连上。
/// 没屏，用声音报结果：升上去两声是连上了，降下来两声是没连上（热点再开）。连上了返回联网的样子。
pub async fn setup_loop(net: &NetCfg, store: &Store, bus: &Bus) -> Option<qnet::NetInfo> {
    let on_wifi = || qnet::current().is_some_and(|i| i.lease_secs > 0 && std::path::Path::new(&format!("/sys/class/net/{}/wireless", i.ifname)).exists());
    loop {
        if on_wifi() {
            return None;
        }
        match qnet::ap::setup(net.setup_ap.trim(), &net.setup_psk, Duration::from_secs(600)).await {
            Ok(Some(w)) => match join(net, store, &w.ssid, &w.psk, None, |_, _| {}).await {
                Joined::Ok { info, saved } => {
                    if let Err(e) = saved {
                        eprintln!("[ap] connected to {}, but not saved: {e:#}", w.ssid);
                    }
                    tell(bus, true, format!("连上 {} 了", w.ssid));
                    return Some(info);
                }
                Joined::Failed { why, back } => {
                    eprintln!("[ap] cannot connect to {}: {why}", w.ssid);
                    tell(bus, false, format!("没连上 {}，配网热点再开一次", w.ssid));
                    // 回到原来那个网了：不用再配。
                    if let Some((_, info)) = back {
                        return Some(info);
                    }
                }
            },
            // 没人来填。配过 Wi‑Fi 的，让出网卡一分钟：掉线重连（qnet::keep）去试原来那个。
            Ok(None) if net.wifi().is_some() => tokio::time::sleep(Duration::from_secs(60)).await,
            Ok(None) => {}
            Err(e) => {
                eprintln!("[ap] cannot start the setup access point: {e:#}");
                return None;
            }
        }
    }
}

/// 报配网的结果：一串提示音（有没有合成都听得到），再说一句。
fn tell(bus: &Bus, ok: bool, text: String) {
    let hz: &[f32] = if ok { &[523.25, 783.99] } else { &[392.0, 261.63] };
    bus.emit(Event::Sound(qcore::card::Sound { mime: "audio/wav".into(), data: qcore::card::base64_encode(&qcore::presence::tones_wav(hz)) }));
    bus.emit(Event::Say(text));
}

/// iPhone 的热点不肯让我们加入，还在接着试：请人去打开那一页。
#[cfg(feature = "screen")]
pub fn ask_phone(en: bool) -> &'static str {
    if en {
        "On the iPhone, open Settings > Personal Hotspot and stay there. Still trying…"
    } else {
        "在 iPhone 上打开「设置 > 个人热点」，停在那一页。正在接着试…"
    }
}

/// 界面上连不上的提示：说清卡在哪一步（扫描、关联、握手、拿地址），
/// 看屏幕照片就知道往哪查（12-10 同事真机上连不上，屏上只有一句 Could not connect，得等日志）。
/// `why` 是 [`join`] 给的 `Joined::Failed` 的原因：qnet 的英文。认不出的只说没连上，带上 os error 号。
pub fn failed(ssid: &str, why: &str, en: bool) -> String {
    let has = |k: &str| why.contains(k);
    let (e, zh) = if has("8 to 63") {
        ("The Wi‑Fi password must be 8 to 63 characters.".to_string(), "Wi‑Fi 口令要 8 到 63 个字符。".to_string())
    } else if has("cannot find the access point") {
        // 手机离开「个人热点」那一页，热点可能就不广播了（12-27 dragon 的掌机：列表里有，去连时没有了）。
        (
            format!("Could not find {ssid} nearby. For a phone hotspot, keep its hotspot page open."),
            format!("附近扫不到 {ssid}。是手机热点的话，让手机停在热点那一页。"),
        )
    } else if has("not an open network") {
        (format!("{ssid} now needs a password. Scan again."), format!("{ssid} 现在要密码。再扫一遍。"))
    } else if has("not WPA2") {
        (format!("{ssid} does not use WPA2‑PSK. This device can't join it."), format!("{ssid} 不是 WPA2‑PSK，这台设备连不了。"))
    } else if let Some(code) = between(why, "status code ", ")") {
        (format!("{ssid} refused to connect (status {code})."), format!("{ssid} 拒绝了连接（状态码 {code}）。"))
    } else if has("the access point disconnected") {
        (format!("{ssid} dropped the connection. Try again."), format!("{ssid} 断开了连接，再试一次。"))
    } else if has("wait for the association") {
        (format!("{ssid} did not answer. Try again."), format!("{ssid} 没有回应，再试一次。"))
    } else if has("this is an iPhone hotspot") {
        // iPhone 离开「个人热点」那一页一阵以后，不让普通的设备加入（qnet::wifi::PHONE_WAIT）。
        // 不写热点的名字：后面还要接「回到某某了」，掌机的屏上只放得下两行，一行约 53 个字母。
        (
            "Not connected. On the iPhone, stay in Settings > Personal Hotspot and try again.".to_string(),
            "没连上。在 iPhone 上打开「设置 > 个人热点」，停在那一页，再试一次。".to_string(),
        )
    } else if has("timeout waiting for a handshake frame") || has("MIC of handshake message 3") {
        // 热点没发来握手的帧，或者只发了一次，或者它的第 3 帧对不上（它肯发，就是认了我们的口令）：看不出口令对不对，不怪口令（12-27 dragon：口令没错，屏上却让查口令）。
        (format!("{ssid} stopped answering while connecting. The password may be fine. Try again."), format!("{ssid} 连到一半没有回应。口令不一定错，再试一次。"))
    } else if has("handshake") {
        (format!("Could not connect to {ssid}. Is the password right?"), format!("连不上 {ssid}。口令对吗？"))
    } else if has("group key") || has("pairwise key") {
        (format!("Could not set up encryption with {ssid}."), format!("和 {ssid} 配不成加密。"))
    } else if has("DHCP") || has("no address in") || has("raw socket") {
        (format!("Joined {ssid}, but got no IP address from it."), format!("连上了 {ssid}，可是没拿到地址。"))
    } else if let Some(n) = between(why, "os error ", ")") {
        (format!("Could not connect to {ssid} (error {n})."), format!("连不上 {ssid}（错误 {n}）。"))
    } else {
        (format!("Could not connect to {ssid}."), format!("连不上 {ssid}。"))
    };
    if en { e } else { zh }
}

/// `s` 里 `start` 后面、`end` 前面的那段。
fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &s[s.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

#[cfg(test)]
mod tests {
    use super::{failed, wants_setup_ap};

    /// 连上过的网存成密文，读回来一样（ADR 0083）。盘上找不到口令。
    #[test]
    fn known_networks_are_not_stored_in_plain_text() {
        let dir = std::env::temp_dir().join(format!("qing-known-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let net = qcore::config::NetCfg { wifi_psk_file: dir.join("wifi.key").to_string_lossy().into_owned(), ..Default::default() };
        super::remember(&net, "home", "hunter2-password").unwrap();
        let known = super::load_known(&net);
        assert_eq!(known.iter().map(|w| (w.ssid.as_str(), w.psk.as_str())).collect::<Vec<_>>(), [("home", "hunter2-password")]);
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let bytes = std::fs::read(e.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("hunter2-password"), "{} 里有明文", e.path().display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn setup_ap_only_without_a_screen() {
        let mut net = qcore::config::NetCfg { dhcp: true, setup_ap: "Box".into(), ..Default::default() };
        assert!(wants_setup_ap(&net, false));
        assert!(!wants_setup_ap(&net, true));
        net.setup_ap = " ".into();
        assert!(!wants_setup_ap(&net, false));
        net.setup_ap = "Box".into();
        net.dhcp = false;
        assert!(!wants_setup_ap(&net, false));
    }

    /// 左边是 qnet 会报的英文原因。改了 qnet 的字，这里要跟着改。
    #[test]
    fn failed_names_the_step_in_both_languages() {
        for (why, want, zh) in [
            ("the MIC of handshake message 3 does not match", "The password may be fine", "口令不一定错"),
            ("this is an iPhone hotspot: timeout waiting for a handshake frame: the access point did not send message 1", "stay in Settings > Personal Hotspot", "停在那一页"),
            ("timeout waiting for a handshake frame", "The password may be fine", "口令不一定错"),
            ("timeout waiting for a handshake frame: the access point did not send message 1", "The password may be fine", "口令不一定错"),
            ("the access point did not accept handshake message 2 (3 times): probably a wrong password", "Is the password right?", "口令对吗"),
            ("no handshake message 3 after 2 answers: probably a wrong password", "Is the password right?", "口令对吗"),
            ("cannot find the access point \"Cafe\"", "nearby", "扫不到"),
            ("the access point \"Cafe\" is not WPA2‑PSK (CCMP), cannot connect", "WPA2", "WPA2"),
            ("the access point \"Cafe\" is not an open network, cannot connect without a password", "now needs a password", "现在要密码"),
            ("the Wi‑Fi password must be 8 to 63 characters", "8 to 63", "8 到 63"),
            ("no DHCP reply (type 5)", "IP address", "没拿到地址"),
            ("wait for the association: the access point refused the association (status code 17)", "refused to connect (status 17)", "状态码 17"),
            ("wait for the association: the access point disconnected", "dropped the connection", "断开了"),
            ("wait for the association: timeout, the access point did not answer", "did not answer", "没有回应"),
            ("wait for the association: timeout", "did not answer", "没有回应"),
            ("cannot install the group key: nl80211 refused", "encryption", "加密"),
            ("no address in 20s. Using the link-local address 169.254.1.2 for now (visible only on the local network)", "IP address", "没拿到地址"),
            ("cannot open a raw socket: Operation not permitted (os error 1). Using the link-local address 169.254.1.2", "IP address", "没拿到地址"),
            ("cannot connect to the access point: nl80211 refused: Device or resource busy (os error 16)", "(error 16)", "错误 16"),
            ("the kernel did not answer netlink", "Could not connect to Cafe.", "连不上 Cafe"),
        ] {
            let (e, z) = (failed("Cafe", why, true), failed("Cafe", why, false));
            assert!(e.contains(want), "{why} → {e}");
            assert!(z.contains(zh), "{why} → {z}");
            assert!(!e.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{e}");
        }
    }
}
