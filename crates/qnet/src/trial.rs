//! 反复加入同一个热点，比较几种做法各成几次。开发者查「有时连得上、有时连不上」用。
//!
//! 起因：2026-12-28 dragon 的掌机连 iPhone 热点时成时不成，人手一次次试太慢，也数不准。
//! 几种做法一轮一轮交替着来：热点的脾气随时间变，挨个做完一种再做下一种会比错。
//! 每次走完四次握手就断开，不装钥匙，不要地址。做完连回原来的网，结果写在日志里。

use crate::{ifconfig, wifi, WifiCfg};
use anyhow::{anyhow, Result};
use std::time::{Duration, Instant};

/// 一种做法。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
    /// 照 1.0.34：扫描，再关联。
    Scan,
    /// 断开以后马上重新关联，不扫描。
    Quick,
    /// 断开以后等 5 秒再关联，不扫描。
    Wait,
    /// 先把网卡放下、拉起，再扫描、关联。
    Reset,
    /// 同上，再换一个随机的 MAC：看热点是不是记住了这台。
    NewMac,
    /// 关联请求里不带 802.11n。
    NoHt,
    /// 关联上以后主动请热点开始（EAPOL-Start）。
    Start,
    /// RSN 能力位照热点信标里的写（16 个重放计数器）。这种握手走不完：
    /// 没成的原因不是「没发第 1 帧」，就是这种有用。
    RsnCaps,
}

pub const WAYS: [Way; 8] = [Way::Scan, Way::Quick, Way::Wait, Way::Reset, Way::NewMac, Way::NoHt, Way::Start, Way::RsnCaps];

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

/// 随机的 MAC：本地管理、单播。
fn random_mac() -> Result<[u8; 6]> {
    let mut m = [0u8; 6];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut m).map_err(|_| anyhow!("cannot get random numbers"))?;
    m[0] = (m[0] & 0xfc) | 0x02;
    Ok(m)
}

/// 做 `rounds` 轮，每轮每种做法一次。这时不能有别人动网卡（调的人拿着 [`crate::BUSY`]）。
/// 不管成不成，最后把 MAC 换回来，网卡留在断开的样子。
pub(crate) fn run(ifname: &str, cfg: &WifiCfg, rounds: u32) -> Result<Vec<(Way, Outcome)>> {
    let own = ifconfig::hwaddr(ifname)?;
    let pmk = wifi::wpa::pmk(&cfg.psk, cfg.ssid.as_bytes());
    wifi::new_link();
    let mut results = Vec::new();
    for round in 1..=rounds {
        for way in WAYS {
            let started = Instant::now();
            let out = one(ifname, cfg, &pmk, way);
            let _ = wifi::disconnect(ifname);
            if way == Way::NewMac {
                let back = ifconfig::down(ifname).and_then(|_| ifconfig::set_hwaddr(ifname, own));
                ifconfig::up(ifname)?;
                back?;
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
    if matches!(way, Way::Reset | Way::NewMac) {
        ifconfig::down(ifname)?;
        // 换不了 MAC 也要拉起来：不然后面的都做不了。
        let changed = if way == Way::NewMac { random_mac().and_then(|m| ifconfig::set_hwaddr(ifname, m)) } else { Ok(()) };
        ifconfig::up(ifname)?;
        changed?;
    }
    let deadline = Instant::now() + Duration::from_secs(25);
    let idx = wifi::ifindex(ifname)?;
    let mut s = wifi::nl::Nl80211::open()?;
    if way == Way::Wait {
        std::thread::sleep(Duration::from_secs(5));
    }
    let recent = if matches!(way, Way::Quick | Way::Wait) {
        s.scan_results(idx)?.into_iter().find(|b| b.ssid == cfg.ssid && b.security == crate::nl80211::Security::Psk)
    } else {
        None
    };
    // 内核里留着的结果过期了（30 秒）就照样扫。
    let bss = match recent {
        Some(b) => b,
        None => wifi::find_ap(&mut s, idx, &cfg.ssid, false, deadline)?,
    };
    let own = ifconfig::hwaddr(ifname)?;
    let ask = wifi::Ask { no_ht: way == Way::NoHt, start: way == Way::Start, rsn_caps: if way == Way::RsnCaps { 0x000c } else { 0 } };
    let mut associated = Instant::now();
    wifi::shake_once(&mut s, idx, &cfg.ssid, &bss, pmk, own, Duration::from_secs(3), deadline, ask, &mut associated)?;
    Ok(associated.elapsed().as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts_each_way() {
        let r = vec![(Way::Scan, Ok(30)), (Way::Quick, Err("no message 1".to_string())), (Way::Scan, Err("busy".into())), (Way::Quick, Err("no message 1".into()))];
        assert_eq!(summary(&r), ["Scan: 1 of 2 joined; failed: 1 x busy", "Quick: 0 of 2 joined; failed: 2 x no message 1"]);
    }

    #[test]
    fn random_mac_is_local_and_unicast() {
        for _ in 0..50 {
            assert_eq!(random_mac().unwrap()[0] & 0x03, 0x02);
        }
    }
}
