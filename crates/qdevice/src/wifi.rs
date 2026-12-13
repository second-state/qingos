//! 换一个 Wi‑Fi：连上才存，连不上回到原来那个。不管是谁要换（屏、配网热点，以后是控制台），都走这里。

use qcore::config::{NetCfg, SETTING_WIFI_SSID};
use qcore::{Bus, Event, Store};
use std::time::Duration;

/// 换网的结果。
pub enum Joined {
    /// 连上了。`saved` 是存口令和名字有没有成：成了下次开机连它。
    Ok { info: qnet::NetInfo, saved: anyhow::Result<()> },
    /// 没连上。`why` 是给人看的原因；`back` 是退回去的那个网（名字、地址），没退回去就是 None。
    Failed { why: String, back: Option<(String, qnet::NetInfo)> },
}

/// 连 `ssid`。口令不打印。
pub async fn join(net: &NetCfg, store: &Store, ssid: &str, psk: &str) -> Joined {
    // 连不上时回到原来那个：设置里存的，或者开机配的。
    let mut before = net.clone();
    if let Ok(Some(s)) = store.setting(SETTING_WIFI_SSID) {
        before.wifi_ssid = s;
    }
    let before = before.wifi().and_then(|(s, p)| p.ok().map(|p| qnet::WifiCfg { ssid: s, psk: p }));
    let timeout = Duration::from_secs(net.timeout_secs.max(20));
    match qnet::bring_up(timeout, Some(qnet::WifiCfg { ssid: ssid.to_string(), psk: psk.to_string() })).await {
        Ok(info) => {
            // 连上了才存：口令加密后写文件（只有 root 能读，ADR 0083），名字进设置；再记进连上过的网里。
            let saved = qcore::seal::write(&net.seal_keys(), qcore::config::SEAL_WIFI, std::path::Path::new(&net.wifi_psk_file), psk.as_bytes())
                .and_then(|_| store.set_setting(SETTING_WIFI_SSID, ssid))
                .and_then(|_| remember(net, ssid, psk));
            Joined::Ok { info, saved }
        }
        Err(e) => {
            let mut why = format!("连不上 {ssid}：{e:#}");
            if why.contains("握手") {
                why.push_str("。口令对吗？");
            }
            let back = match before.filter(|b| b.ssid != ssid) {
                Some(b) => {
                    let old = b.ssid.clone();
                    qnet::bring_up(timeout, Some(b)).await.ok().map(|i| (old, i))
                }
                None => None,
            };
            Joined::Failed { why, back }
        }
    }
}

/// 最多记多少个连上过的网。
const KNOWN_MAX: usize = 16;

/// 读连上过的网（`NetCfg::known_file`，加密的：`[["名字","口令"], …]`，最近连的在前）。没有、解不开是空的。
/// 恢复出厂时和状态盘上别的文件一起删掉。
pub fn load_known(net: &NetCfg) -> Vec<qnet::WifiCfg> {
    net.known_wifi().into_iter().map(|(ssid, psk)| qnet::WifiCfg { ssid, psk }).collect()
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
                eprintln!("[wifi] {} 里存的口令解不开（卡换过设备？）：当作没存过，重新连一次", path.display());
                continue;
            }
            Some(Opened::Plain(p)) => p,
            Some(Opened::Sealed { plain, .. }) => plain,
        };
        // 旧的口令文件末尾有换行：去掉再存。
        let plain = if purpose == qcore::config::SEAL_WIFI { String::from_utf8_lossy(&plain).trim().as_bytes().to_vec() } else { plain };
        match qcore::seal::write(&keys, purpose, &path, &plain) {
            Ok(()) => eprintln!("[wifi] {} 加密好了", path.display()),
            Err(e) => eprintln!("[wifi] {} 加密不了：{e:#}", path.display()),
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
            Ok(Some(w)) => match join(net, store, &w.ssid, &w.psk).await {
                Joined::Ok { info, saved } => {
                    if let Err(e) = saved {
                        eprintln!("[ap] 连上 {} 了，可是没存住：{e:#}", w.ssid);
                    }
                    tell(bus, true, format!("连上 {} 了", w.ssid));
                    return Some(info);
                }
                Joined::Failed { why, back } => {
                    eprintln!("[ap] {why}");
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
                eprintln!("[ap] 配网热点开不了：{e:#}");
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

/// 英文界面上连不上的提示：qnet 的原因是中文的，换成一句英文，说清卡在哪一步（扫描、关联、握手、拿地址），
/// 看屏幕照片就知道往哪查（12-10 同事真机上连不上，屏上只有一句 Could not connect，得等日志）。
/// 认不出的只说没连上，带上 os error 号（中文的原因在日志里）。`why` 是 [`join`] 给的 `Joined::Failed` 的原因。
pub fn failed_en(ssid: &str, why: &str) -> String {
    let has = |k: &str| why.contains(k);
    if has("8 到 63") {
        "The Wi‑Fi password must be 8 to 63 characters.".to_string()
    } else if has("扫不到热点") {
        format!("Could not find {ssid} nearby.")
    } else if has("不是 WPA2") {
        format!("{ssid} does not use WPA2‑PSK. This device can't join it.")
    } else if let Some(code) = between(why, "状态码 ", "）") {
        format!("{ssid} refused to connect (status {code}).")
    } else if has("热点断开了") {
        format!("{ssid} dropped the connection. Try again.")
    } else if has("等关联") {
        format!("{ssid} did not answer. Try again.")
    } else if has("握手") || has("MIC") {
        format!("Could not connect to {ssid}. Is the password right?")
    } else if has("钥匙") {
        format!("Could not set up encryption with {ssid}.")
    } else if has("DHCP") || has("没拿到地址") || has("raw socket") {
        format!("Joined {ssid}, but got no IP address from it.")
    } else if let Some(n) = between(why, "os error ", ")") {
        format!("Could not connect to {ssid} (error {n}).")
    } else {
        format!("Could not connect to {ssid}.")
    }
}

/// `s` 里 `start` 后面、`end` 前面的那段。
fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &s[s.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

#[cfg(test)]
mod tests {
    use super::{failed_en, wants_setup_ap};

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

    #[test]
    fn failed_en_has_no_chinese() {
        for (why, want) in [
            ("连不上 Cafe：握手第三帧的 MIC 对不上：口令多半错了。口令对吗？", "Is the password right?"),
            ("连不上 Cafe：等握手帧超时。口令对吗？", "Is the password right?"),
            ("连不上 Cafe：扫不到热点「Cafe」", "nearby"),
            ("连不上 Cafe：热点「Cafe」不是 WPA2‑PSK（CCMP），不会连", "WPA2"),
            ("连不上 Cafe：Wi‑Fi 口令要 8 到 63 个字符", "8 to 63"),
            ("连不上 Cafe：DHCP 等不到回复（类型 5）", "IP address"),
            ("连不上 Cafe：等关联：热点拒绝了关联（状态码 17）", "refused to connect (status 17)"),
            ("连不上 Cafe：等关联：热点断开了", "dropped the connection"),
            ("连不上 Cafe：等关联：超时", "did not answer"),
            ("连不上 Cafe：第三帧里没有组播钥匙", "encryption"),
            ("连不上 Cafe：20s 内没拿到地址；先用链路本地地址 169.254.1.2（只在局域网里能找到它）", "IP address"),
            ("连不上 Cafe：开不了 raw socket：Operation not permitted (os error 1)；先用链路本地地址 169.254.1.2", "IP address"),
            ("连不上 Cafe：连不上热点：nl80211 说不行：Device or resource busy (os error 16)", "(error 16)"),
            ("连不上 Cafe：内核没回 netlink", "Could not connect to Cafe."),
        ] {
            let got = failed_en("Cafe", why);
            assert!(got.contains(want), "{why} → {got}");
            assert!(!got.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{got}");
        }
    }
}
