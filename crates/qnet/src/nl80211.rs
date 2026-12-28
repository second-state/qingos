//! nl80211 的回复怎么拆：扫到的热点、连着的热点（station）、每个信道的忙闲（survey）。
//!
//! 只拆字节，不碰 socket，所有平台都编：开发机上能测。收发在 [`crate::wifi`] 的 `nl`（只在 Linux 上）。
//! 编号都从内核头文件 include/uapi/linux/nl80211.h 抄的（主线 7.3）。

/// netlink 属性的类型里，嵌套的标志位。
pub const NLA_F_NESTED: u16 = 0x8000;

// GET_SCAN 的回复：NL80211_ATTR_BSS 里嵌着 enum nl80211_bss。
pub const ATTR_BSS: u16 = 47;
const BSS_BSSID: u16 = 1;
const BSS_FREQUENCY: u16 = 2;
const BSS_CAPABILITY: u16 = 5;
const BSS_INFORMATION_ELEMENTS: u16 = 6;
const BSS_SIGNAL_MBM: u16 = 7;
const BSS_STATUS: u16 = 9;
const BSS_SEEN_MS_AGO: u16 = 10;
const BSS_BEACON_IES: u16 = 11;
/// enum nl80211_bss_status 的 NL80211_BSS_STATUS_ASSOCIATED。
const BSS_STATUS_ASSOCIATED: u32 = 1;

// GET_STATION 的回复：NL80211_ATTR_MAC 是对方，NL80211_ATTR_STA_INFO 里嵌着 enum nl80211_sta_info。
pub const ATTR_MAC: u16 = 6;
pub const ATTR_STA_INFO: u16 = 21;
const STA_INFO_SIGNAL: u16 = 7;
const STA_INFO_TX_BITRATE: u16 = 8;
const STA_INFO_RX_BITRATE: u16 = 14;
const STA_INFO_CONNECTED_TIME: u16 = 16;
const STA_INFO_RX_PACKETS: u16 = 9;
const STA_INFO_TX_PACKETS: u16 = 10;
const STA_INFO_TX_RETRIES: u16 = 11;
const STA_INFO_TX_FAILED: u16 = 12;
const STA_INFO_RX_DROP_MISC: u16 = 28;
const STA_INFO_BEACON_RX: u16 = 29;
// 速率里嵌着 enum nl80211_rate_info：单位都是 100 kbit/s。
const RATE_INFO_BITRATE: u16 = 1;
const RATE_INFO_BITRATE32: u16 = 5;

// GET_SURVEY 的回复：NL80211_ATTR_SURVEY_INFO 里嵌着 enum nl80211_survey_info。
pub const ATTR_SURVEY_INFO: u16 = 84;
const SURVEY_INFO_FREQUENCY: u16 = 1;
const SURVEY_INFO_NOISE: u16 = 2;
const SURVEY_INFO_IN_USE: u16 = 3;
const SURVEY_INFO_TIME: u16 = 4;
const SURVEY_INFO_TIME_BUSY: u16 = 5;

/// 驱动没给信号（只给了 0 到 100 的「质量」）时 [`Bss::signal_mbm`] 的值。
pub const NO_SIGNAL: i32 = -10000;

/// 把属性区拆成 (类型, 数据)。嵌套的标志位去掉。
pub fn attrs(buf: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= buf.len() {
        let len = u16::from_ne_bytes([buf[i], buf[i + 1]]) as usize;
        let ty = u16::from_ne_bytes([buf[i + 2], buf[i + 3]]) & !NLA_F_NESTED;
        if len < 4 || i + len > buf.len() {
            break;
        }
        out.push((ty, &buf[i + 4..i + len]));
        i += (len + 3) & !3;
    }
    out
}

pub fn find<'a>(a: &[(u16, &'a [u8])], ty: u16) -> Option<&'a [u8]> {
    a.iter().find(|(t, _)| *t == ty).map(|(_, d)| *d)
}

fn u32_of(a: &[(u16, &[u8])], ty: u16) -> Option<u32> {
    find(a, ty).and_then(|d| d.get(..4)).map(|d| u32::from_ne_bytes([d[0], d[1], d[2], d[3]]))
}

fn u64_of(a: &[(u16, &[u8])], ty: u16) -> Option<u64> {
    find(a, ty).and_then(|d| d.get(..8)).map(|d| u64::from_ne_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]))
}

/// 一个字节的 dBm（内核放的是 s8）。
fn dbm_of(a: &[(u16, &[u8])], ty: u16) -> Option<i32> {
    find(a, ty).and_then(|d| d.first()).map(|b| *b as i8 as i32)
}

fn mac_of(d: &[u8]) -> Option<[u8; 6]> {
    d.get(..6).map(|d| [d[0], d[1], d[2], d[3], d[4], d[5]])
}

/// MAC 写成 `aa:bb:cc:dd:ee:ff`。
pub fn mac_str(m: &[u8; 6]) -> String {
    m.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

/// 热点用哪种加密。连得了的只有头两种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// WPA2‑PSK（CCMP）：要口令。WPA2、WPA3 都认的热点也算这种。
    Psk,
    /// 没有密码，不加密。
    Open,
    /// 只认 WPA3。
    Wpa3,
    /// 企业认证（802.1X）：要账号。
    Enterprise,
    /// 别的：WEP、WPA 一代、OWE。
    Other,
}

/// 扫到的一个热点。
#[derive(Debug, Clone)]
pub struct Bss {
    pub bssid: [u8; 6],
    pub freq: u32,
    /// 信号，百分之一 dBm。驱动没给是 [`NO_SIGNAL`]。
    pub signal_mbm: i32,
    pub ssid: String,
    pub security: Security,
    /// 信息元素原样：探测响应的，没有就是信标的。
    pub ies: Vec<u8>,
    /// 多少毫秒以前收到的。
    pub seen_ms_ago: Option<u32>,
    /// 本机正连着它。
    pub associated: bool,
}

/// GET_SCAN 回复的属性区 → 一个热点。没有 BSS 或 BSSID 的是 None。
pub fn parse_bss(msg: &[u8]) -> Option<Bss> {
    let a = attrs(msg);
    let b = attrs(find(&a, ATTR_BSS)?);
    let bssid = mac_of(find(&b, BSS_BSSID)?)?;
    let freq = u32_of(&b, BSS_FREQUENCY).unwrap_or(0);
    let signal_mbm = u32_of(&b, BSS_SIGNAL_MBM).map(|v| v as i32).unwrap_or(NO_SIGNAL);
    // 探测响应的元素最全（信标里有的它都有）。被动扫描只收到信标时没有它，用信标的。
    let ies = find(&b, BSS_INFORMATION_ELEMENTS).filter(|d| !d.is_empty()).or_else(|| find(&b, BSS_BEACON_IES)).unwrap_or(&[]).to_vec();
    let (ssid, rsn) = parse_ies(&ies);
    // 能力位的第 4 位（Privacy）：要加密。WEP 只有它，没有元素。驱动没给能力位时当作要加密，不当成没有密码的。
    let privacy = find(&b, BSS_CAPABILITY).and_then(|d| d.get(..2)).is_none_or(|d| u16::from_ne_bytes([d[0], d[1]]) & 0x10 != 0);
    let security = security_of(&ies, rsn, privacy);
    let associated = u32_of(&b, BSS_STATUS) == Some(BSS_STATUS_ASSOCIATED);
    Some(Bss { bssid, freq, signal_mbm, ssid, security, ies, seen_ms_ago: u32_of(&b, BSS_SEEN_MS_AGO), associated })
}

/// 一个一个拆信息元素：编号和内容。最后一个不全就停在那里。
pub fn elements(mut ies: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let (id, len) = (*ies.first()?, *ies.get(1)? as usize);
        let body = ies.get(2..2 + len)?;
        ies = &ies[2 + len..];
        Some((id, body))
    })
}

/// 信息元素：名字（id 0）和 RSN（id 48）。
pub fn parse_ies(ies: &[u8]) -> (String, Option<&[u8]>) {
    let mut ssid = String::new();
    let mut rsn = None;
    for (id, body) in elements(ies) {
        match id {
            // 藏起来的热点，有的发空名字，有的发一串 0：都当没名字。
            0 if body.iter().all(|b| *b == 0) => ssid.clear(),
            0 => ssid = String::from_utf8_lossy(body).to_string(),
            48 => rsn = Some(body),
            _ => {}
        }
    }
    (ssid, rsn)
}

/// 这个热点用哪种加密。`rsn` 是 [`parse_ies`] 给的，`privacy` 是能力位说要加密。
fn security_of(ies: &[u8], rsn: Option<&[u8]>, privacy: bool) -> Security {
    let Some(rsn) = rsn else {
        return if privacy || has_wpa1(ies) { Security::Other } else { Security::Open };
    };
    if rsn_is_ccmp_psk(rsn) {
        return Security::Psk;
    }
    // 认证方式的编号（IEEE 802.11 的 AKM suite）：8、9、24、25 是 WPA3 的 SAE；1、3、5、11、12、13 是 802.1X。
    let akms = rsn_akms(rsn);
    if akms.iter().any(|a| matches!(a, 8 | 9 | 24 | 25)) {
        Security::Wpa3
    } else if akms.iter().any(|a| matches!(a, 1 | 3 | 5 | 11 | 12 | 13)) {
        Security::Enterprise
    } else {
        Security::Other
    }
}

/// 有没有 WPA 一代的元素（id 221，00‑50‑F2，类型 1）。
fn has_wpa1(ies: &[u8]) -> bool {
    let mut i = 0;
    while let Some(head) = ies.get(i..i + 2) {
        let body = ies.get(i + 2..i + 2 + head[1] as usize).unwrap_or(&[]);
        if head[0] == 221 && body.starts_with(&[0x00, 0x50, 0xF2, 0x01]) {
            return true;
        }
        i += 2 + head[1] as usize;
    }
    false
}

/// RSN 元素里的认证方式，只要标准的（00‑0F‑AC）那些的编号。
fn rsn_akms(rsn: &[u8]) -> Vec<u8> {
    let Some(pc) = rsn.get(6..8).map(|d| u16::from_le_bytes([d[0], d[1]]) as usize) else { return Vec::new() };
    let at = 8 + 4 * pc;
    let Some(ac) = rsn.get(at..at + 2).map(|d| u16::from_le_bytes([d[0], d[1]]) as usize) else { return Vec::new() };
    (0..ac).filter_map(|k| rsn.get(at + 2 + 4 * k..at + 6 + 4 * k)).filter(|s| s[..3] == [0x00, 0x0F, 0xAC]).map(|s| s[3]).collect()
}

/// RSN 元素里有没有「单播 CCMP + 认证 PSK」这一组。
pub fn rsn_is_ccmp_psk(rsn: &[u8]) -> bool {
    // version(2) group(4) pairwise_count(2) pairwise(4×n) akm_count(2) akm(4×n)
    if rsn.len() < 8 {
        return false;
    }
    let pc = u16::from_le_bytes([rsn[6], rsn[7]]) as usize;
    let pairwise = (0..pc).filter_map(|k| rsn.get(8 + 4 * k..12 + 4 * k)).any(|s| s == [0x00, 0x0F, 0xAC, 0x04]);
    let ac_at = 8 + 4 * pc;
    let Some(ac) = rsn.get(ac_at..ac_at + 2).map(|d| u16::from_le_bytes([d[0], d[1]]) as usize) else { return false };
    let akm = (0..ac).filter_map(|k| rsn.get(ac_at + 2 + 4 * k..ac_at + 6 + 4 * k)).any(|s| s == [0x00, 0x0F, 0xAC, 0x02]);
    pairwise && akm
}

/// 频率在哪个频段：`"2.4"`、`"5"`、`"6"`。别的（60 GHz、900 MHz）是空的。
pub fn band_of(freq: u32) -> &'static str {
    match freq {
        2400..=2500 => "2.4",
        4900..=5924 => "5",
        5925..=7125 => "6",
        _ => "",
    }
}

/// 连着的那一头（station 模式下是热点）。
#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub mac: [u8; 6],
    pub signal_dbm: Option<i32>,
    /// 最近一个包的速率，Mbit/s。
    pub tx_mbps: Option<f64>,
    pub rx_mbps: Option<f64>,
    pub connected_secs: Option<u32>,
}

/// GET_STATION 回复的属性区 → 一个 station。没有 MAC 的是 None。
pub fn parse_station(msg: &[u8]) -> Option<Station> {
    let a = attrs(msg);
    let mac = mac_of(find(&a, ATTR_MAC)?)?;
    let info = find(&a, ATTR_STA_INFO).map(attrs).unwrap_or_default();
    let rate = |ty: u16| -> Option<f64> {
        let r = attrs(find(&info, ty)?);
        // 32 位的放得下 6.5 Gbit/s 以上；16 位的老内核、老驱动才只给它。
        let v = u32_of(&r, RATE_INFO_BITRATE32).or_else(|| find(&r, RATE_INFO_BITRATE).and_then(|d| d.get(..2)).map(|d| u16::from_ne_bytes([d[0], d[1]]) as u32))?;
        Some(v as f64 / 10.0)
    };
    Some(Station {
        mac,
        signal_dbm: dbm_of(&info, STA_INFO_SIGNAL),
        tx_mbps: rate(STA_INFO_TX_BITRATE),
        rx_mbps: rate(STA_INFO_RX_BITRATE),
        connected_secs: u32_of(&info, STA_INFO_CONNECTED_TIME),
    })
}

/// 和热点之间收发了多少，写日志用的一行（英文）。握手没成时看它：信标在涨、包不涨，是热点没发；都不涨，是我们没收到。
/// 驱动没给的不写。
pub fn station_counts(msg: &[u8]) -> Option<String> {
    let a = attrs(msg);
    let info = attrs(find(&a, ATTR_STA_INFO)?);
    let mut out = Vec::new();
    for (name, ty) in [("rx packets", STA_INFO_RX_PACKETS), ("tx packets", STA_INFO_TX_PACKETS), ("tx retries", STA_INFO_TX_RETRIES), ("tx failed", STA_INFO_TX_FAILED)] {
        if let Some(v) = u32_of(&info, ty) {
            out.push(format!("{name} {v}"));
        }
    }
    for (name, ty) in [("rx dropped", STA_INFO_RX_DROP_MISC), ("beacons", STA_INFO_BEACON_RX)] {
        if let Some(v) = u64_of(&info, ty) {
            out.push(format!("{name} {v}"));
        }
    }
    out.extend(dbm_of(&info, STA_INFO_SIGNAL).map(|v| format!("signal {v} dBm")));
    (!out.is_empty()).then(|| out.join(", "))
}

/// 一个信道的忙闲：网卡在这个信道上待了多久，其中多久空口有信号。
#[derive(Debug, Clone, PartialEq)]
pub struct Survey {
    pub freq: u32,
    pub active_ms: Option<u64>,
    pub busy_ms: Option<u64>,
    pub noise_dbm: Option<i32>,
    /// 网卡现在在这个信道上。
    pub in_use: bool,
}

/// GET_SURVEY 回复的属性区 → 一个信道。没有频率的是 None。
pub fn parse_survey(msg: &[u8]) -> Option<Survey> {
    let a = attrs(msg);
    let s = attrs(find(&a, ATTR_SURVEY_INFO)?);
    Some(Survey {
        freq: u32_of(&s, SURVEY_INFO_FREQUENCY)?,
        active_ms: u64_of(&s, SURVEY_INFO_TIME),
        busy_ms: u64_of(&s, SURVEY_INFO_TIME_BUSY),
        noise_dbm: dbm_of(&s, SURVEY_INFO_NOISE),
        in_use: find(&s, SURVEY_INFO_IN_USE).is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 拼一个属性（带对齐）。
    fn nla(ty: u16, data: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&((4 + data.len()) as u16).to_ne_bytes());
        v.extend_from_slice(&ty.to_ne_bytes());
        v.extend_from_slice(data);
        while v.len() % 4 != 0 {
            v.push(0);
        }
        v
    }

    fn nested(ty: u16, items: &[Vec<u8>]) -> Vec<u8> {
        nla(ty | NLA_F_NESTED, &items.concat())
    }

    const BSSID: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x01, 0x00];

    /// 名字 home、一个 BSS Load（id 11）元素：IE 原样留着，一个字节都不解掉。
    fn ies() -> Vec<u8> {
        vec![0, 4, b'h', b'o', b'm', b'e', 11, 5, 3, 0, 128, 0, 0]
    }

    #[test]
    fn scan_reply_keeps_the_ies_raw() {
        let msg = [
            nla(3, &7u32.to_ne_bytes()),
            nested(
                ATTR_BSS,
                &[
                    nla(BSS_BSSID, &BSSID),
                    nla(BSS_FREQUENCY, &5180u32.to_ne_bytes()),
                    nla(BSS_INFORMATION_ELEMENTS, &ies()),
                    nla(BSS_SIGNAL_MBM, &(-4500i32).to_ne_bytes()),
                    nla(BSS_STATUS, &BSS_STATUS_ASSOCIATED.to_ne_bytes()),
                    nla(BSS_SEEN_MS_AGO, &120u32.to_ne_bytes()),
                    nla(BSS_BEACON_IES, &[0, 1, b'x']),
                ],
            ),
        ]
        .concat();
        let b = parse_bss(&msg).unwrap();
        assert_eq!((mac_str(&b.bssid).as_str(), b.freq, b.signal_mbm, b.ssid.as_str()), ("02:00:00:00:01:00", 5180, -4500, "home"));
        assert_eq!(b.ies, ies(), "探测响应的元素优先，原样");
        assert_eq!((b.seen_ms_ago, b.associated), (Some(120), true));
        assert_eq!(band_of(b.freq), "5");
    }

    #[test]
    fn scan_reply_falls_back_to_beacon_ies_and_missing_fields() {
        let msg = nested(ATTR_BSS, &[nla(BSS_BSSID, &BSSID), nla(BSS_FREQUENCY, &2437u32.to_ne_bytes()), nla(BSS_BEACON_IES, &ies())]);
        let b = parse_bss(&msg).unwrap();
        assert_eq!(b.ies, ies(), "没有探测响应就用信标的");
        assert_eq!((b.signal_mbm, b.seen_ms_ago, b.associated), (NO_SIGNAL, None, false));
        assert_eq!(band_of(b.freq), "2.4");
        assert!(parse_bss(&nested(ATTR_BSS, &[nla(BSS_FREQUENCY, &2437u32.to_ne_bytes())])).is_none(), "没有 BSSID");
        assert!(parse_bss(&nla(3, &7u32.to_ne_bytes())).is_none(), "没有 BSS");
    }

    /// 一个热点的扫描结果：能力位、名字 home，后面接 `more` 里的元素。
    fn bss_with(cap: Option<u16>, more: &[u8]) -> Bss {
        let mut items = vec![nla(BSS_BSSID, &BSSID), nla(BSS_INFORMATION_ELEMENTS, &[&ies()[..], more].concat())];
        if let Some(c) = cap {
            items.push(nla(BSS_CAPABILITY, &c.to_ne_bytes()));
        }
        parse_bss(&nested(ATTR_BSS, &items)).unwrap()
    }

    /// 一个 RSN 元素：CCMP，认证方式是 `akms`。
    fn rsn(akms: &[u8]) -> Vec<u8> {
        let mut b = vec![1, 0, 0, 0x0F, 0xAC, 4, 1, 0, 0, 0x0F, 0xAC, 4, akms.len() as u8, 0];
        akms.iter().for_each(|a| b.extend([0, 0x0F, 0xAC, *a]));
        b.extend([0, 0]);
        [vec![48, b.len() as u8], b].concat()
    }

    #[test]
    fn security_is_read_from_the_elements_and_the_privacy_bit() {
        const ESS: u16 = 1;
        const PRIVACY: u16 = 0x10;
        assert_eq!(bss_with(Some(ESS), &[]).security, Security::Open);
        assert_eq!(bss_with(Some(ESS | PRIVACY), &[]).security, Security::Other, "WEP：只有能力位");
        assert_eq!(bss_with(None, &[]).security, Security::Other, "没给能力位：不当成没有密码的");
        assert_eq!(bss_with(Some(ESS), &[221, 6, 0, 0x50, 0xF2, 1, 1, 0]).security, Security::Other, "WPA 一代");
        assert_eq!(bss_with(Some(ESS), &[221, 6, 0, 0x50, 0xF2, 4, 1, 0]).security, Security::Open, "同一家的 WPS 元素不算加密");
        let p = Some(ESS | PRIVACY);
        assert_eq!(bss_with(p, &rsn(&[2])).security, Security::Psk);
        assert_eq!(bss_with(p, &rsn(&[2, 8])).security, Security::Psk, "WPA2、WPA3 都认的：用 WPA2 连");
        assert_eq!(bss_with(p, &rsn(&[8])).security, Security::Wpa3);
        assert_eq!(bss_with(p, &rsn(&[1])).security, Security::Enterprise);
        assert_eq!(bss_with(p, &rsn(&[18])).security, Security::Other, "OWE");
        assert_eq!(bss_with(Some(ESS), &[48, 2, 1, 0]).security, Security::Other, "截断的 RSN 元素也不当成没有密码的");
    }

    #[test]
    fn hidden_network_has_no_name() {
        assert_eq!(parse_ies(&[0, 0]).0, "");
        assert_eq!(parse_ies(&[0, 4, 0, 0, 0, 0]).0, "", "一串 0 也是藏起来的");
        assert_eq!(parse_ies(&[0, 1, b'x']).0, "x");
    }

    #[test]
    fn station_reply_gives_signal_rates_and_time() {
        let tx = nested(STA_INFO_TX_BITRATE, &[nla(RATE_INFO_BITRATE, &1200u16.to_ne_bytes()), nla(RATE_INFO_BITRATE32, &8667u32.to_ne_bytes())]);
        let rx = nested(STA_INFO_RX_BITRATE, &[nla(RATE_INFO_BITRATE, &540u16.to_ne_bytes())]);
        let info = nested(ATTR_STA_INFO, &[nla(STA_INFO_CONNECTED_TIME, &75u32.to_ne_bytes()), nla(STA_INFO_SIGNAL, &[(-52i8) as u8]), tx, rx]);
        let msg = [nla(3, &7u32.to_ne_bytes()), nla(ATTR_MAC, &BSSID), info].concat();
        let s = parse_station(&msg).unwrap();
        assert_eq!(s, Station { mac: BSSID, signal_dbm: Some(-52), tx_mbps: Some(866.7), rx_mbps: Some(54.0), connected_secs: Some(75) });
        let bare = parse_station(&nla(ATTR_MAC, &BSSID)).unwrap();
        assert_eq!((bare.signal_dbm, bare.tx_mbps, bare.connected_secs), (None, None, None));
        assert!(parse_station(&nla(3, &7u32.to_ne_bytes())).is_none());
    }

    #[test]
    fn station_counts_are_one_line_and_skip_what_is_missing() {
        let info = nested(ATTR_STA_INFO, &[nla(STA_INFO_RX_PACKETS, &3u32.to_ne_bytes()), nla(STA_INFO_TX_FAILED, &1u32.to_ne_bytes()), nla(STA_INFO_BEACON_RX, &80u64.to_ne_bytes()), nla(STA_INFO_SIGNAL, &[(-30i8) as u8])]);
        assert_eq!(station_counts(&info).unwrap(), "rx packets 3, tx failed 1, beacons 80, signal -30 dBm");
        assert!(station_counts(&nla(ATTR_MAC, &BSSID)).is_none());
    }

    #[test]
    fn survey_reply_gives_busy_time() {
        // 64 位的值前面有一个 PAD 属性对齐（nla_put_u64_64bit），拆的时候跳过它。
        let info = nested(
            ATTR_SURVEY_INFO,
            &[
                nla(SURVEY_INFO_FREQUENCY, &5180u32.to_ne_bytes()),
                nla(SURVEY_INFO_NOISE, &[(-92i8) as u8]),
                nla(SURVEY_INFO_IN_USE, &[]),
                nla(10, &[]),
                nla(SURVEY_INFO_TIME, &1000u64.to_ne_bytes()),
                nla(10, &[]),
                nla(SURVEY_INFO_TIME_BUSY, &400u64.to_ne_bytes()),
            ],
        );
        let s = parse_survey(&[nla(3, &7u32.to_ne_bytes()), info].concat()).unwrap();
        assert_eq!(s, Survey { freq: 5180, active_ms: Some(1000), busy_ms: Some(400), noise_dbm: Some(-92), in_use: true });
        let only = parse_survey(&nested(ATTR_SURVEY_INFO, &[nla(SURVEY_INFO_FREQUENCY, &2412u32.to_ne_bytes())])).unwrap();
        assert_eq!(only, Survey { freq: 2412, active_ms: None, busy_ms: None, noise_dbm: None, in_use: false });
        assert!(parse_survey(&nested(ATTR_SURVEY_INFO, &[])).is_none());
    }

    #[test]
    fn bands_by_frequency() {
        assert_eq!([band_of(2412), band_of(2484), band_of(5180), band_of(5885), band_of(5935), band_of(7115), band_of(58320)], ["2.4", "2.4", "5", "5", "6", "6", ""]);
    }
}
