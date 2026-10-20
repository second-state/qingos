//! 换一个 Wi‑Fi：连上才存，连不上回到原来那个。不管是谁要换（现在是屏，以后是热点配网页、控制台），都走这里。

use qcore::config::{NetCfg, SETTING_WIFI_SSID};
use qcore::Store;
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
            // 连上了才存：口令写文件（只有 root 能读），名字进设置。
            let saved = qcore::model::write_key(&net.wifi_psk_file, psk).and_then(|_| store.set_setting(SETTING_WIFI_SSID, ssid));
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
