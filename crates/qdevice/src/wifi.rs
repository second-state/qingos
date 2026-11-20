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
            // 连上了才存：口令写文件（只有 root 能读），名字进设置；再记进连上过的网里。
            let saved = qcore::model::write_key(&net.wifi_psk_file, psk)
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

/// 连上过的网存在口令文件旁边的 wifi-known.json（只有 root 能读）：`[["名字","口令"], …]`，最近连的在前。
/// 恢复出厂时和状态盘上别的文件一起删掉。
fn known_path(net: &NetCfg) -> std::path::PathBuf {
    std::path::Path::new(&net.wifi_psk_file).with_file_name("wifi-known.json")
}

/// 读连上过的网。没有、读不了是空的。
pub fn load_known(net: &NetCfg) -> Vec<qnet::WifiCfg> {
    let Ok(bytes) = std::fs::read(known_path(net)) else { return Vec::new() };
    let pairs: Vec<(String, String)> = serde_json::from_slice(&bytes).unwrap_or_default();
    pairs.into_iter().map(|(ssid, psk)| qnet::WifiCfg { ssid, psk }).collect()
}

fn save_known(net: &NetCfg, known: &[qnet::WifiCfg]) -> anyhow::Result<()> {
    let pairs: Vec<(&str, &str)> = known.iter().map(|w| (w.ssid.as_str(), w.psk.as_str())).collect();
    let path = known_path(net);
    qcore::write_atomic(&path, &serde_json::to_vec(&pairs)?, Some(0o600)).map_err(|e| anyhow::anyhow!("写不了 {}：{e}", path.display()))?;
    qnet::set_known(known.to_vec());
    Ok(())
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
