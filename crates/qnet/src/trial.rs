//! 反复加入同一个热点，比较几种做法各成几次。开发者查「有时连得上、有时连不上」用。
//!
//! 起因：2026-12-28 dragon 的掌机连 iPhone 热点时成时不成，人手一次次试太慢，也数不准。
//! 几种做法一轮一轮交替着来：热点的脾气随时间变，挨个做完一种再做下一种会比错。
//! 每次走完四次握手就断开，不装钥匙，不要地址。做完连回原来的网，结果写在日志里。

use crate::{ifconfig, wifi, WifiCfg};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};

/// 一种做法。
///
/// 12-28 真机上（1.0.36，热点上连着 iPad）比过八种，各 5 次，40 次都没等到第 1 帧，删掉了：
/// 不扫描马上重连、等 5 秒再连、重置网卡、换 MAC、不带 802.11n、发 EAPOL‑Start、RSN 能力位照热点写。
/// 同一天在 1.0.37 上比过七种加入请求，每次旁边都开着监听网卡，28 次全成功，分不出高下。
/// 所以现在比监听网卡：不开、只开着、开着录。请求的改法只留全加上的那种，不开监听网卡。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
    /// 照平常的：扫描，再关联。不开监听网卡。
    Plain,
    /// 旁边开着监听网卡，不多收，不录。
    Awake,
    /// 旁边开着监听网卡，什么都收，录下来。
    Recorded,
    /// 加入请求照 iPad 的加四样：频谱管理和无线测量（带出元素 33、36）、操作类别（59）、
    /// 监听间隔 20、标出基本速率。不开监听网卡。
    All,
}

pub const WAYS: [Way; 4] = [Way::Plain, Way::Awake, Way::Recorded, Way::All];

/// 内核的开关，在补丁 `image/board/rg34xxsp/linux-patches/0165` 里。别的板子没有。
const KERNEL_BITS: &str = "/sys/module/mac80211/parameters/assoc_extra";

impl Way {
    /// 内核的开关要开哪几位。
    fn kernel_bits(self) -> u32 {
        if self == Way::All { 15 } else { 0 }
    }

    fn ask(self) -> wifi::Ask {
        let radio = match self {
            Way::Plain | Way::All => wifi::Radio::Quiet,
            Way::Awake => wifi::Radio::Awake,
            Way::Recorded => wifi::Radio::Recorded,
        };
        wifi::Ask { classes: self == Way::All, reassoc: false, radio }
    }
}

/// 一次的结果：第 1 帧到握手完花了多少毫秒，或者为什么没成。
type Outcome = std::result::Result<u128, String>;

/// 每种做法一行：成几次、一共几次，没成的原因各几次。
pub fn summary(results: &[(Way, Outcome)]) -> Vec<String> {
    WAYS.iter()
        .filter_map(|w| {
            let of: Vec<&Outcome> = results.iter().filter(|(x, _)| x == w).map(|(_, o)| o).collect();
            if of.is_empty() {
                return None;
            }
            let ok = of.iter().filter(|o| o.is_ok()).count();
            let mut why: Vec<(&str, usize)> = Vec::new();
            for e in of.iter().filter_map(|o| o.as_ref().err()) {
                match why.iter_mut().find(|(k, _)| k == e) {
                    Some((_, n)) => *n += 1,
                    None => why.push((e, 1)),
                }
            }
            let why: Vec<String> = why.iter().map(|(e, n)| format!("{n} x {e}")).collect();
            Some(format!("{w:?}: {ok} of {} joined{}{}", of.len(), if why.is_empty() { "" } else { "; failed: " }, why.join(", ")))
        })
        .collect()
}

/// 做 `rounds` 轮，每轮每种做法一次。这时不能有别人动网卡（调的人拿着 [`crate::BUSY`]）。
/// 不管成不成，最后把内核的开关关上，网卡留在断开的样子。
pub(crate) fn run(ifname: &str, cfg: &WifiCfg, rounds: u32) -> Result<Vec<(Way, Outcome)>> {
    let pmk = wifi::wpa::pmk(&cfg.psk, cfg.ssid.as_bytes());
    wifi::new_link();
    let mut results = Vec::new();
    for round in 1..=rounds {
        for way in WAYS {
            let started = Instant::now();
            let out = one(ifname, cfg, &pmk, way);
            let _ = wifi::disconnect(ifname);
            if way.kernel_bits() != 0 {
                let _ = std::fs::write(KERNEL_BITS, "0");
            }
            let out = out.map_err(|e| format!("{e:#}"));
            match &out {
                Ok(ms) => eprintln!("[wifi-trial] round {round}/{rounds} {way:?}: joined, handshake {ms} ms after the association ({} ms in all)", started.elapsed().as_millis()),
                Err(e) => eprintln!("[wifi-trial] round {round}/{rounds} {way:?}: failed, {e} ({} ms in all)", started.elapsed().as_millis()),
            }
            results.push((way, out));
        }
    }
    Ok(results)
}

fn one(ifname: &str, cfg: &WifiCfg, pmk: &[u8; 32], way: Way) -> Result<u128> {
    if way.kernel_bits() != 0 {
        std::fs::write(KERNEL_BITS, way.kernel_bits().to_string()).context("this kernel has no assoc_extra switch")?;
    }
    let deadline = Instant::now() + Duration::from_secs(25);
    let idx = wifi::ifindex(ifname)?;
    let mut s = wifi::nl::Nl80211::open()?;
    let bss = wifi::find_ap(&mut s, idx, &cfg.ssid, false, deadline)?;
    let own = ifconfig::hwaddr(ifname)?;
    let mut associated = Instant::now();
    wifi::shake_once(&mut s, idx, &cfg.ssid, &bss, pmk, own, Duration::from_secs(3), deadline, way.ask(), &mut associated)?;
    Ok(associated.elapsed().as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts_each_way() {
        let r = vec![(Way::Plain, Ok(30)), (Way::All, Err("no message 1".to_string())), (Way::Plain, Err("busy".into())), (Way::All, Err("no message 1".into()))];
        assert_eq!(summary(&r), ["Plain: 1 of 2 joined; failed: 1 x busy", "All: 0 of 2 joined; failed: 2 x no message 1"]);
    }

    #[test]
    fn only_all_changes_the_request() {
        for w in WAYS {
            assert_eq!((w.kernel_bits() != 0, w.ask().classes), (w == Way::All, w == Way::All), "{w:?}");
        }
        assert_eq!(Way::Plain.ask().radio, wifi::Radio::Quiet, "平常的一遍不开监听网卡");
    }
}
