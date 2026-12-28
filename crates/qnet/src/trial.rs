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
/// 现在比的是加入请求：iPad 的能加入，和我们的差在下面几处。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
    /// 照平常的：扫描，再关联。
    Plain,
    /// 能力位加上频谱管理和无线测量。内核跟着带上发射功率（元素 33）和支持的信道（36）。
    Caps,
    /// 带上支持的操作类别（元素 59）。
    Classes,
    /// 监听间隔写 20，我们平常写 5。
    Listen,
    /// 速率里标出哪些是基本速率。
    Basic,
    /// 上面四样都加。
    All,
    /// 发重新关联的请求，不发关联的。
    Reassoc,
}

pub const WAYS: [Way; 7] = [Way::Plain, Way::Caps, Way::Classes, Way::Listen, Way::Basic, Way::All, Way::Reassoc];

/// 内核的开关，在补丁 `image/board/rg34xxsp/linux-patches/0165` 里。别的板子没有。
const KERNEL_BITS: &str = "/sys/module/mac80211/parameters/assoc_extra";

impl Way {
    /// 内核的开关要开哪几位。
    fn kernel_bits(self) -> u32 {
        match self {
            Way::Caps => 1 | 2,
            Way::Listen => 4,
            Way::Basic => 8,
            Way::All => 15,
            Way::Plain | Way::Classes | Way::Reassoc => 0,
        }
    }

    fn ask(self) -> wifi::Ask {
        wifi::Ask { classes: matches!(self, Way::Classes | Way::All), reassoc: self == Way::Reassoc }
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
        let r = vec![(Way::Plain, Ok(30)), (Way::Caps, Err("no message 1".to_string())), (Way::Plain, Err("busy".into())), (Way::Caps, Err("no message 1".into()))];
        assert_eq!(summary(&r), ["Plain: 1 of 2 joined; failed: 1 x busy", "Caps: 0 of 2 joined; failed: 2 x no message 1"]);
    }

    #[test]
    fn all_is_every_change_to_the_request() {
        let each = [Way::Caps, Way::Listen, Way::Basic].iter().fold(0, |a, w| a | w.kernel_bits());
        assert_eq!(Way::All.kernel_bits(), each);
        assert!(Way::All.ask().classes);
        assert_eq!(Way::Plain.kernel_bits(), 0);
    }
}
